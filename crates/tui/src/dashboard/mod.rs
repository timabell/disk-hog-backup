//! The live dashboard (ADR-007): a fixed-height area at the bottom of the
//! terminal, redrawn in place, with the log printed above it into the
//! normal scrollback.
//!
//! Drawing is a function of a [`View`], built from samples of the design
//! report's counters, so it can be tested with made-up numbers.

use std::collections::VecDeque;
use std::io::Stderr;
use std::time::Duration;

use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::{Terminal, TerminalOptions, Viewport};

mod render;

pub use render::{View, render};

use disk_hog_backup_core::events::{Event, FileRecord};
use disk_hog_backup_core::frontend::Frontend;
use disk_hog_backup_core::report::backup_stats::BackupStats;
use disk_hog_backup_core::report::counters::Snapshot;
use disk_hog_backup_core::report::log::lines::format_event;
use render::{HEIGHT, RATE_OPS, RECENT_FILES, steady_rate};

pub struct Dashboard<B: Backend> {
	terminal: Terminal<B>,
	/// Samples over the last `window`, oldest first
	samples: VecDeque<Snapshot>,
	window: Duration,
	recent: VecDeque<FileRecord>,
	max_rates: [Option<f64>; 3],
	width: u16,
}

impl Dashboard<CrosstermBackend<Stderr>> {
	/// A dashboard on stderr, or None if stdout and stderr aren't both
	/// terminals (so it never mixes into redirected output), or the
	/// terminal can't be set up
	pub fn on_stderr(window: Duration) -> Option<Self> {
		use std::io::IsTerminal;
		if !(std::io::stdout().is_terminal() && std::io::stderr().is_terminal()) {
			return None;
		}
		let backend = CrosstermBackend::new(std::io::stderr());
		Self::new(backend, window)
	}
}

impl<B: Backend> Dashboard<B> {
	pub fn new(backend: B, window: Duration) -> Option<Self> {
		let terminal = Terminal::with_options(
			backend,
			TerminalOptions {
				viewport: Viewport::Inline(HEIGHT),
			},
		)
		.ok()?;
		let width = terminal.size().ok()?.width;
		Some(Dashboard {
			terminal,
			samples: VecDeque::new(),
			window,
			recent: VecDeque::new(),
			max_rates: [None; 3],
			width,
		})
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
			free: stats.live_available(),
			unwritten: crate::meminfo::unwritten_bytes(),
			sets,
			deleted,
			max_rates: self.max_rates,
			settings: stats.settings(),
			recent: self.recent.iter().cloned().collect(),
			current: stats.current_file(),
		}
	}
}

impl<B: Backend + Send> Frontend for Dashboard<B> {
	fn describe(&self) -> String {
		format!("dashboard, {}s window", self.window.as_secs_f64())
	}

	fn events(&mut self, events: &[Event], _stats: &BackupStats) {
		if let Ok(size) = self.terminal.size() {
			self.width = size.width.max(1);
		}
		let lines: Vec<Line> = events
			.iter()
			.flat_map(format_event)
			.map(Line::raw)
			.collect();
		// Long lines wrap rather than being cut off, so the log stays whole
		let height: usize = lines
			.iter()
			.map(|line| line.width().max(1).div_ceil(self.width as usize))
			.sum();
		let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
		let _ = self
			.terminal
			.insert_before(height.min(u16::MAX as usize) as u16, |buf| {
				ratatui::widgets::Widget::render(paragraph, buf.area, buf);
			});

		for event in events {
			if let Event::File(file) = event {
				self.recent.push_back(file.clone());
				if self.recent.len() > RECENT_FILES {
					self.recent.pop_front();
				}
			}
		}
	}

	fn redraw(&mut self, stats: &BackupStats) {
		let view = self.view(stats);
		let _ = self.terminal.draw(|frame| {
			render(frame, &view);
			// Keep the cursor showing, on the dashboard's last line, so
			// Ctrl-C (which stops the program at once) doesn't leave it
			// hidden
			let area = frame.area();
			frame.set_cursor_position((0, area.bottom().saturating_sub(1)));
		});
	}

	fn finish(&mut self, stats: &BackupStats) {
		// Leave the dashboard on screen and carry on below it
		self.redraw(stats);
		let _ = self.terminal.backend_mut().flush();
		eprintln!();
	}
}
