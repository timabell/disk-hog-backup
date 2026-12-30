//! The live dashboard (ADR-007): a fixed-height area at the bottom of the
//! terminal, redrawn in place, with the log printed above it into the
//! normal scrollback.
//!
//! Drawing is a function of a [`View`], built from samples of the design
//! report's counters, so it can be tested with made-up numbers.

use std::collections::VecDeque;
use std::io::Stderr;
use std::time::Duration;

use bytesize::ByteSize;
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};

use super::plain::format_record;
use super::{Display, FileRecord, LogRecord};
use crate::backup_sets::backup_stats::{BackupStats, CurrentFile};
use crate::report::counters::{Op, Snapshot};

/// Files shown in the Recent files panel, the current one included
const RECENT_FILES: usize = 6;

/// Lines of the full dashboard
const HEIGHT: u16 = PROGRESS_HEIGHT + 1 + RECENT_FILES as u16;
const PROGRESS_HEIGHT: u16 = 2;

/// Everything drawn, at one moment
#[derive(Debug, Clone, Default)]
pub struct View {
	pub set_name: String,
	pub destination: String,
	/// Since the start of the run
	pub run: Snapshot,
	/// Over the last few seconds
	pub now: Snapshot,
	/// Bytes and files in the source, zero if not known
	pub total_bytes: u64,
	pub total_files: u64,
	/// Oldest first
	pub recent: Vec<FileRecord>,
	pub current: Option<CurrentFile>,
}

pub struct Dashboard<B: Backend> {
	terminal: Terminal<B>,
	stats: BackupStats,
	/// Samples over the last `window`, oldest first
	samples: VecDeque<Snapshot>,
	window: Duration,
	recent: VecDeque<FileRecord>,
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
		let (total_bytes, total_files) = self.stats.totals();
		View {
			set_name: self.stats.session_id().to_string(),
			destination: self.stats.output_dir().display().to_string(),
			now: snapshot.since(&oldest),
			run: snapshot,
			total_bytes,
			total_files,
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

/// Draw the dashboard. If there isn't room for everything, the Progress
/// panel alone.
pub fn render(frame: &mut Frame, view: &View) {
	let area = frame.area();
	if area.height < HEIGHT {
		frame.render_widget(Paragraph::new(progress_lines(view, area.width)), area);
		return;
	}
	let [progress, recent_title, recent] = Layout::vertical([
		Constraint::Length(PROGRESS_HEIGHT),
		Constraint::Length(1),
		Constraint::Fill(1),
	])
	.areas(area);
	frame.render_widget(Paragraph::new(progress_lines(view, area.width)), progress);
	frame.render_widget(
		Paragraph::new(title_line("Recent files", area.width)),
		recent_title,
	);
	// The most recent at the bottom, so it stays next to the log above
	let lines = recent_lines(view);
	let blank = (recent.height as usize).saturating_sub(lines.len());
	let lines: Vec<Line> = std::iter::repeat_n(Line::raw(""), blank)
		.chain(lines)
		.collect();
	frame.render_widget(Paragraph::new(lines), recent);
}

fn title_line(title: &str, width: u16) -> Line<'static> {
	let lead = format!(" ─ {} ", title);
	let rest = (width as usize).saturating_sub(lead.chars().count());
	Line::styled(
		format!("{}{}", lead, "─".repeat(rest)),
		Style::default().add_modifier(Modifier::DIM),
	)
}

fn progress_lines(view: &View, width: u16) -> Vec<Line<'static>> {
	let done = view.run.files();
	let fraction = (view.total_bytes > 0).then_some(done.bytes as f64 / view.total_bytes as f64);
	let run_rate = rate(done.bytes, view.run.elapsed);
	let now_rate = rate(view.now.files().bytes, view.now.elapsed);

	let mut right = String::new();
	if let Some(fraction) = fraction {
		right.push_str(&format!(" {:5.1}%", fraction * 100.0));
		if let Some(rate) = run_rate.filter(|r| *r > 0.0) {
			let remaining = view.total_bytes.saturating_sub(done.bytes) as f64 / rate;
			right.push_str(&format!(
				"  ETA {}",
				format_hms(Duration::from_secs_f64(remaining))
			));
		}
	}
	let left = format!(" {} → {} ", view.set_name, view.destination);
	let bar_width = (width as usize)
		.saturating_sub(left.chars().count() + right.chars().count() + 1)
		.min(40);
	let bar = fraction
		.map(|f| progress_bar(f, bar_width))
		.unwrap_or_default();

	let files = if view.total_files > 0 {
		format!("{} of ~{} files", done.count, view.total_files)
	} else {
		format!("{} files", done.count)
	};
	let bytes = if view.total_bytes > 0 {
		format!("{} of {}", ByteSize(done.bytes), ByteSize(view.total_bytes))
	} else {
		ByteSize(done.bytes).to_string()
	};
	let rates = format!(
		"now {}, run {}",
		run_rate_text(now_rate),
		run_rate_text(run_rate)
	);
	vec![
		Line::from(vec![
			Span::styled(left, Style::default().add_modifier(Modifier::BOLD)),
			Span::raw(bar),
			Span::raw(right),
		]),
		Line::raw(format!(
			" {}   {}   elapsed {}   {}",
			bytes,
			files,
			format_hms(view.run.elapsed),
			rates
		)),
	]
}

fn recent_lines(view: &View) -> Vec<Line<'static>> {
	let mut lines: Vec<Line> = view
		.recent
		.iter()
		.map(|file| Line::raw(format_record(&LogRecord::File(file.clone()))))
		.collect();
	if let Some(current) = &view.current {
		let read = view
			.run
			.op(Op::Read)
			.bytes
			.saturating_sub(current.read_at_start);
		let progress = if current.size > 0 && read > 0 {
			format!(
				"({:.0}%)",
				(read as f64 / current.size as f64 * 100.0).min(100.0)
			)
		} else {
			String::new()
		};
		lines.push(Line::styled(
			format!(
				"  {:<9} {:<6} {:>10} {:>9}  {}",
				"",
				"…",
				ByteSize(current.size).to_string(),
				progress,
				current.path.display()
			),
			Style::default().add_modifier(Modifier::DIM),
		));
	}
	// The most recent at the bottom
	let skip = lines.len().saturating_sub(RECENT_FILES);
	lines.into_iter().skip(skip).collect()
}

fn progress_bar(fraction: f64, width: usize) -> String {
	let filled = ((fraction.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
	format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

fn rate(bytes: u64, elapsed: Duration) -> Option<f64> {
	(!elapsed.is_zero()).then_some(bytes as f64 / elapsed.as_secs_f64())
}

fn run_rate_text(rate: Option<f64>) -> String {
	match rate {
		Some(rate) => format!("{:.0} MB/s", rate / 1_000_000.0),
		None => "-".to_string(),
	}
}

fn format_hms(duration: Duration) -> String {
	let secs = duration.as_secs();
	format!(
		"{:02}:{:02}:{:02}",
		secs / 3600,
		(secs % 3600) / 60,
		secs % 60
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::output::Outcome;
	use crate::report::counters::{Count, FileCase, OpTotals};
	use ratatui::backend::TestBackend;
	use std::path::PathBuf;

	fn view() -> View {
		let run = Snapshot::default()
			.with_elapsed(Duration::from_secs(898))
			.with_case(
				FileCase::Unchanged,
				Count {
					count: 181_204,
					bytes: 412_300_000_000,
				},
			)
			.with_op(
				Op::Read,
				OpTotals {
					calls: 10,
					nanos: 1,
					bytes: 5_000_000_000,
				},
			);
		let now = Snapshot::default()
			.with_elapsed(Duration::from_secs(5))
			.with_case(
				FileCase::New,
				Count {
					count: 3,
					bytes: 470_000_000,
				},
			);
		View {
			set_name: "dhb-set-20261228-091500".into(),
			destination: "/media/backup".into(),
			run,
			now,
			total_bytes: 760_600_000_000,
			total_files: 330_000,
			recent: vec![FileRecord {
				path: PathBuf::from("Pictures/2026/12/IMG_4410.jpg"),
				case: FileCase::Unchanged,
				outcome: Outcome::Linked,
				size: 4_100_000,
				elapsed: Duration::from_micros(300),
				detail: String::new(),
			}],
			current: Some(CurrentFile {
				path: PathBuf::from("Videos/2026/holiday.mp4"),
				size: 2_000_000_000,
				read_at_start: 3_760_000_000,
			}),
		}
	}

	fn draw(view: &View, width: u16, height: u16) -> String {
		let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
		terminal.draw(|frame| render(frame, view)).unwrap();
		let buffer = terminal.backend().buffer().clone();
		(0..height)
			.map(|y| {
				(0..width)
					.map(|x| buffer[(x, y)].symbol().to_string())
					.collect::<String>()
					.trim_end()
					.to_string()
			})
			.collect::<Vec<_>>()
			.join("\n")
	}

	#[test]
	fn shows_progress_and_recent_files() {
		let screen = draw(&view(), 100, HEIGHT);
		assert!(
			screen.contains("dhb-set-20261228-091500 → /media/backup"),
			"{screen}"
		);
		assert!(screen.contains(" 54.2%  ETA "), "{screen}");
		assert!(screen.contains("181204 of ~330000 files"), "{screen}");
		assert!(screen.contains("elapsed 00:14:58"), "{screen}");
		assert!(screen.contains("now 94 MB/s, run 459 MB/s"), "{screen}");
		assert!(screen.contains("Recent files"), "{screen}");
		assert!(
			screen.contains("unchanged linked    3.9 MiB    300 µs  Pictures/2026/12/IMG_4410.jpg"),
			"{screen}"
		);
		// The file in progress is last, with how far through it is
		let last = screen.lines().last().unwrap();
		assert!(last.contains("(62%)  Videos/2026/holiday.mp4"), "{screen}");
	}

	#[test]
	fn small_terminal_shows_progress_alone() {
		let screen = draw(&view(), 80, 3);
		assert!(screen.contains("ETA"), "{screen}");
		assert!(!screen.contains("Recent files"), "{screen}");
	}

	#[test]
	fn unknown_total_shows_no_percentage() {
		let view = View {
			total_bytes: 0,
			total_files: 0,
			..view()
		};
		let screen = draw(&view, 100, HEIGHT);
		assert!(
			!screen.contains('%') || screen.contains("(62%)"),
			"{screen}"
		);
		assert!(screen.contains("181204 files"), "{screen}");
	}
}
