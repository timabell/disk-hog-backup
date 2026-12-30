//! The live dashboard (ADR-007): a fixed-height area at the bottom of the
//! terminal, redrawn in place. Nothing is printed above it: the last lines
//! of the log, warnings included, are shown in its Log panel, and the log
//! file has them all. Printing above an inline viewport scrolls the screen
//! and redraws the whole dashboard, so in a run of small files, with
//! hundreds of lines a redraw, it flickered.
//!
//! Drawing is a function of a [`View`], built from samples of the design
//! report's counters, so it can be tested with made-up numbers.

use std::collections::VecDeque;
use std::io::{Stderr, Write};
use std::time::Duration;

use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::{Terminal, TerminalOptions, Viewport};

mod render;
mod units;

pub use render::{View, render};

use disk_hog_backup_core::events::Event;
use disk_hog_backup_core::frontend::Frontend;
use disk_hog_backup_core::report::backup_stats::BackupStats;
use disk_hog_backup_core::report::counters::Snapshot;
use disk_hog_backup_core::report::log::lines::format_event;
use render::{HEIGHT, LOG_LINES, RATE_OPS, steady_rate};

pub struct Dashboard<B: Backend + Write> {
	terminal: Terminal<B>,
	/// Samples over the last `window`, oldest first
	samples: VecDeque<Snapshot>,
	window: Duration,
	/// The last lines of the log, oldest first
	log: VecDeque<Line<'static>>,
	max_rates: [Option<f64>; 3],
}

impl Dashboard<CrosstermBackend<Stderr>> {
	/// A dashboard on stderr, or None if the terminal can't be set up
	pub fn on_stderr(window: Duration) -> Option<Self> {
		let backend = CrosstermBackend::new(std::io::stderr());
		Self::new(backend, window)
	}
}

impl<B: Backend + Write> Dashboard<B> {
	pub fn new(backend: B, window: Duration) -> Option<Self> {
		let terminal = Terminal::with_options(
			backend,
			TerminalOptions {
				viewport: Viewport::Inline(HEIGHT),
			},
		)
		.ok()?;
		Some(Dashboard {
			terminal,
			samples: VecDeque::new(),
			window,
			log: VecDeque::new(),
			max_rates: [None; 3],
		})
	}

	/// Draws with `draw` as one update, so the terminal shows the result
	/// all at once, not part-drawn (where it supports synchronized output;
	/// others ignore the codes)
	fn synchronized(&mut self, draw: impl FnOnce(&mut Terminal<B>)) {
		let _ = execute!(self.terminal.backend_mut(), BeginSynchronizedUpdate);
		draw(&mut self.terminal);
		let _ = execute!(self.terminal.backend_mut(), EndSynchronizedUpdate);
	}

	fn view(&mut self, stats: &BackupStats) -> View {
		let snapshot = stats.counters().snapshot();
		self.samples.push_back(snapshot.clone());
		while self
			.samples
			.front()
			.is_some_and(|s| snapshot.elapsed.saturating_sub(s.elapsed) > self.window)
		{
			self.samples.pop_front();
		}
		let oldest = self.samples.front().cloned().unwrap_or_default();
		let now = snapshot.since(&oldest);
		for (max, op) in self.max_rates.iter_mut().zip(RATE_OPS) {
			if let Some(rate) = steady_rate(now.op(op)) {
				*max = Some(max.map_or(rate, |max| max.max(rate)));
			}
		}
		let (total_bytes, total_files) = stats.totals();
		let (sets, deleted) = stats.sets();
		View {
			set_name: stats.session_id().to_string(),
			destination: stats.output_dir().display().to_string(),
			now,
			run: snapshot,
			total_bytes,
			total_files,
			skipped: stats.skipped(),
			warnings: stats.warning_count(),
			free: stats.live_available(),
			unwritten: crate::meminfo::unwritten_bytes(),
			sets,
			deleted,
			max_rates: self.max_rates,
			settings: stats.settings(),
			log: self.log.iter().cloned().collect(),
			current: stats.current_file(),
		}
	}
}

impl<B: Backend + Write + Send> Frontend for Dashboard<B> {
	fn describe(&self) -> String {
		format!("dashboard, {}s window", self.window.as_secs_f64())
	}

	fn events(&mut self, events: &[Event], _stats: &BackupStats) {
		for event in events {
			let style = match event {
				Event::Warning(_) => Style::new().add_modifier(Modifier::BOLD),
				_ => Style::new(),
			};
			// Blank lines separate sections of the plain log; in a panel
			// this small they'd only push lines out of view
			for line in format_event(event).into_iter().filter(|l| !l.is_empty()) {
				self.log.push_back(Line::styled(line, style));
			}
		}
		while self.log.len() > LOG_LINES {
			self.log.pop_front();
		}
	}

	fn redraw(&mut self, stats: &BackupStats) {
		let view = self.view(stats);
		self.synchronized(|terminal| {
			let _ = terminal.draw(|frame| {
				render(frame, &view);
				// Keep the cursor showing, on the dashboard's last line, so
				// Ctrl-C (which stops the program at once) doesn't leave it
				// hidden
				let area = frame.area();
				frame.set_cursor_position((0, area.bottom().saturating_sub(1)));
			});
		});
	}

	fn finish(&mut self, stats: &BackupStats) {
		// Leave the dashboard on screen and carry on below it
		self.redraw(stats);
		let _ = Backend::flush(self.terminal.backend_mut());
		eprintln!();
	}
}
