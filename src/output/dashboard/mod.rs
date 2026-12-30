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

use super::plain::format_record;
use super::{Display, FileRecord, LogRecord};
use crate::report::backup_stats::BackupStats;
use crate::report::counters::Snapshot;
use render::{HEIGHT, RATE_OPS, RECENT_FILES, steady_rate};

pub struct Dashboard<B: Backend> {
	terminal: Terminal<B>,
	stats: BackupStats,
	/// Samples over the last `window`, oldest first
	samples: VecDeque<Snapshot>,
	window: Duration,
	recent: VecDeque<FileRecord>,
	max_rates: [Option<f64>; 3],
	width: u16,
}

impl Dashboard<CrosstermBackend<Stderr>> {
	/// A dashboard on stderr, or None if the terminal can't be set up
	pub fn on_stderr(stats: BackupStats, window: Duration) -> Option<Self> {
		let backend = CrosstermBackend::new(std::io::stderr());
		Self::new(backend, stats, window)
	}
}

impl<B: Backend> Dashboard<B> {
	pub fn new(backend: B, stats: BackupStats, window: Duration) -> Option<Self> {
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
			stats,
			samples: VecDeque::new(),
			window,
			recent: VecDeque::new(),
			max_rates: [None; 3],
			width,
		})
	}

	fn view(&mut self) -> View {
		let snapshot = self.stats.counters().snapshot();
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
		let (total_bytes, total_files) = self.stats.totals();
		let (sets, deleted) = self.stats.sets();
		View {
			set_name: self.stats.session_id().to_string(),
			destination: self.stats.output_dir().display().to_string(),
			now,
			run: snapshot,
			total_bytes,
			total_files,
			skipped: self.stats.skipped(),
			free: self.stats.live_available(),
			unwritten: super::meminfo::unwritten_bytes(),
			sets,
			deleted,
			max_rates: self.max_rates,
			settings: self.stats.settings(),
			recent: self.recent.iter().cloned().collect(),
			current: self.stats.current_file(),
		}
	}
}

impl<B: Backend + Send> Display for Dashboard<B> {
	fn records(&mut self, records: &[LogRecord]) {
		if let Ok(size) = self.terminal.size() {
			self.width = size.width.max(1);
		}
		let lines: Vec<Line> = records
			.iter()
			.map(|record| Line::raw(format_record(record)))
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

		for record in records {
			if let LogRecord::File(file) = record {
				self.recent.push_back(file.clone());
				if self.recent.len() > RECENT_FILES {
					self.recent.pop_front();
				}
			}
		}
	}

	fn redraw(&mut self) {
		let view = self.view();
		let _ = self.terminal.draw(|frame| render(frame, &view));
	}

	fn finish(&mut self) {
		self.redraw();
		// Leave the dashboard on screen and carry on below it
		let area = self.terminal.get_frame().area();
		let _ = self
			.terminal
			.set_cursor_position((0, area.bottom().saturating_sub(1)));
		let _ = self.terminal.show_cursor();
		let _ = self.terminal.backend_mut().flush();
		eprintln!();
	}
}
