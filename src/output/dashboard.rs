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
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};

use super::plain::format_record;
use super::{Display, FileRecord, LogRecord};
use crate::backup_sets::backup_stats::{BackupStats, CurrentFile, Skipped};
use crate::report::counters::{FileCase, Op, OpTotals, Snapshot};
use crate::report::design_report::{format_per_call, time_categories, verdict};

/// Files shown in the Recent files panel, the current one included
const RECENT_FILES: usize = 6;

const PROGRESS_HEIGHT: u16 = 2;
/// Lines in the Outcomes and Backup disk panels
const OUTCOMES_HEIGHT: u16 = 7;
/// Time categories shown, the largest first
const TIME_ROWS: usize = 4;
/// Lines in the Time, Calls and Rates panels
const TIME_HEIGHT: u16 = TIME_ROWS as u16;
/// The verdict and the settings
const SUMMARY_HEIGHT: u16 = 2;
const RECENT_HEIGHT: u16 = 1 + RECENT_FILES as u16;

/// Progress and Recent files only
const SMALL_HEIGHT: u16 = PROGRESS_HEIGHT + RECENT_HEIGHT;
/// Every panel
const HEIGHT: u16 =
	PROGRESS_HEIGHT + 1 + OUTCOMES_HEIGHT + 1 + TIME_HEIGHT + SUMMARY_HEIGHT + RECENT_HEIGHT;

/// The operations whose rates are shown
const RATE_OPS: [Op; 3] = [Op::Read, Op::Hash, Op::Write];
/// Time an operation must have taken in the window for its rate to count
/// towards the highest seen; a rate over a few microseconds is noise
const MIN_RATE_TIME: Duration = Duration::from_millis(20);

/// An operation's rate while doing it, if it took long enough to mean
/// something
fn steady_rate(totals: OpTotals) -> Option<f64> {
	totals.rate().filter(|_| totals.time() >= MIN_RATE_TIME)
}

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
	pub skipped: Skipped,
	/// Free space on the backup disk
	pub free: Option<u64>,
	/// Data the OS is holding for the disks, not yet written (Linux only)
	pub unwritten: Option<u64>,
	/// Backup sets on the disk at the start, and those deleted in this run
	pub sets: Vec<String>,
	pub deleted: Vec<String>,
	/// The highest rate seen this run for each of `RATE_OPS`
	pub max_rates: [Option<f64>; 3],
	pub settings: Vec<(&'static str, String)>,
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

/// Draw the dashboard: every panel if there's room, otherwise Progress and
/// Recent files, otherwise Progress alone
pub fn render(frame: &mut Frame, view: &View) {
	let area = frame.area();
	let width = area.width;
	if area.height < SMALL_HEIGHT {
		frame.render_widget(Paragraph::new(progress_lines(view, width)), area);
		return;
	}
	if area.height < HEIGHT {
		let [progress, recent] =
			Layout::vertical([Constraint::Length(PROGRESS_HEIGHT), Constraint::Fill(1)])
				.areas(area);
		frame.render_widget(Paragraph::new(progress_lines(view, width)), progress);
		render_recent(frame, view, recent);
		return;
	}
	let [
		progress,
		outcomes_title,
		outcomes,
		time_title,
		time,
		summary,
		recent,
	] = Layout::vertical([
		Constraint::Length(PROGRESS_HEIGHT),
		Constraint::Length(1),
		Constraint::Length(OUTCOMES_HEIGHT),
		Constraint::Length(1),
		Constraint::Length(TIME_HEIGHT),
		Constraint::Length(SUMMARY_HEIGHT),
		Constraint::Fill(1),
	])
	.areas(area);
	frame.render_widget(Paragraph::new(progress_lines(view, width)), progress);

	let two = Layout::horizontal([Constraint::Percentage(45), Constraint::Fill(1)]);
	let [left, right] = two.areas(outcomes_title);
	frame.render_widget(Paragraph::new(title_line("Outcomes", left.width)), left);
	frame.render_widget(
		Paragraph::new(title_line("Backup disk", right.width)),
		right,
	);
	let [left, right] = two.areas(outcomes);
	frame.render_widget(Paragraph::new(outcome_lines(view)), left);
	frame.render_widget(
		Paragraph::new(column(disk_lines(view), OUTCOMES_HEIGHT)),
		right,
	);

	let three = Layout::horizontal([
		Constraint::Percentage(36),
		Constraint::Percentage(32),
		Constraint::Fill(1),
	]);
	let [left, middle, right] = three.areas(time_title);
	frame.render_widget(
		Paragraph::new(title_line("Time (now / run)", left.width)),
		left,
	);
	frame.render_widget(
		Paragraph::new(title_line("Calls (now)", middle.width)),
		middle,
	);
	frame.render_widget(
		Paragraph::new(title_line("Rates (now / max)", right.width)),
		right,
	);
	let [left, middle, right] = three.areas(time);
	frame.render_widget(Paragraph::new(time_lines(view)), left);
	frame.render_widget(
		Paragraph::new(column(call_lines(view), TIME_HEIGHT)),
		middle,
	);
	frame.render_widget(Paragraph::new(column(rate_lines(view), TIME_HEIGHT)), right);

	frame.render_widget(Paragraph::new(summary_lines(view)), summary);
	render_recent(frame, view, recent);
}

fn render_recent(frame: &mut Frame, view: &View, area: Rect) {
	let [title, list] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
	frame.render_widget(
		Paragraph::new(title_line("Recent files", area.width)),
		title,
	);
	// The most recent at the bottom, so it stays next to the log above
	let lines = recent_lines(view);
	let blank = (list.height as usize).saturating_sub(lines.len());
	let lines: Vec<Line> = std::iter::repeat_n(Line::raw(""), blank)
		.chain(lines)
		.collect();
	frame.render_widget(Paragraph::new(lines), list);
}

fn dim() -> Style {
	Style::default().add_modifier(Modifier::DIM)
}

fn title_line(title: &str, width: u16) -> Line<'static> {
	let lead = format!(" ─ {} ", title);
	let rest = (width as usize).saturating_sub(lead.chars().count());
	Line::styled(format!("{}{}", lead, "─".repeat(rest)), dim())
}

/// Lines of a panel to the right of another, after a separator the
/// panel's full height
fn column(lines: Vec<String>, height: u16) -> Vec<Line<'static>> {
	let blank = (height as usize).saturating_sub(lines.len());
	lines
		.into_iter()
		.chain(std::iter::repeat_n(String::new(), blank))
		.map(|line| Line::from(vec![Span::styled("│ ", dim()), Span::raw(line)]))
		.collect()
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
		format!(
			"{} of ~{} files",
			thousands(done.count),
			thousands(view.total_files)
		)
	} else {
		format!("{} files", thousands(done.count))
	};
	let bytes = if view.total_bytes > 0 {
		format!("{} of {}", ByteSize(done.bytes), ByteSize(view.total_bytes))
	} else {
		ByteSize(done.bytes).to_string()
	};
	vec![
		Line::from(vec![
			Span::styled(left, Style::default().add_modifier(Modifier::BOLD)),
			Span::raw(bar),
			Span::raw(right),
		]),
		Line::raw(format!(
			" {}   {}   elapsed {}   now {}, run {}",
			bytes,
			files,
			format_hms(view.run.elapsed),
			mb_per_sec(now_rate),
			mb_per_sec(run_rate)
		)),
	]
}

fn outcome_lines(view: &View) -> Vec<Line<'static>> {
	let run = &view.run;
	let sum = |cases: &[FileCase]| {
		cases.iter().fold((0, 0), |(count, bytes), &case| {
			let c = run.case(case);
			(count + c.count, bytes + c.bytes)
		})
	};
	let row = |label: &str, (count, bytes): (u64, u64), outcome: &str| {
		format!(
			" {:<18} {:>9} {:>11}  {}",
			label,
			thousands(count),
			ByteSize(bytes).to_string(),
			outcome
		)
	};
	let waste = run.op(Op::Waste);
	let skipped = view.skipped;
	let reasons: Vec<String> = [
		(skipped.ignored, "ignored"),
		(skipped.inaccessible, "inaccessible"),
		(skipped.vanished, "vanished"),
	]
	.into_iter()
	.filter(|(count, _)| *count > 0)
	.map(|(count, reason)| format!("{} {}", thousands(count), reason))
	.collect();
	let skipped_line = if reasons.is_empty() {
		" skipped            none".to_string()
	} else {
		format!(" skipped            {}", reasons.join(", "))
	};
	let link_cap = run.link_cap_copies;
	let mut waste_line = format!(
		" {:<18} {:>9} {:>11}  ",
		"wasted writes",
		"",
		ByteSize(waste.bytes).to_string()
	);
	if link_cap.count > 0 {
		waste_line.push_str(&format!("link cap: {} copied", thousands(link_cap.count)));
	}
	[
		row("unchanged", sum(&[FileCase::Unchanged]), "linked"),
		row(
			"new content",
			sum(&[FileCase::New, FileCase::Changed]),
			"copied",
		),
		row("touched", sum(&[FileCase::Touched]), "linked"),
		row(
			"moved or reverted",
			sum(&[FileCase::Moved, FileCase::Reverted]),
			"linked",
		),
		row("duplicate", sum(&[FileCase::Duplicate]), "linked"),
		waste_line,
		skipped_line,
	]
	.into_iter()
	.map(Line::raw)
	.collect()
}

fn disk_lines(view: &View) -> Vec<String> {
	let written = view.run.op(Op::Write).bytes + view.run.op(Op::Waste).bytes;
	let free = view
		.free
		.map(|free| ByteSize(free).to_string())
		.unwrap_or_else(|| "?".into());
	let mut lines = vec![format!(
		"free {}   written this run {}",
		free,
		ByteSize(written)
	)];
	if let Some(unwritten) = view.unwritten {
		lines.push(format!(
			"unwritten in memory {} (OS, all disks)",
			ByteSize(unwritten)
		));
	}
	lines.push(String::new());
	lines.push(format!("writing {}", view.set_name));
	let sets = match (view.sets.iter().min(), view.sets.iter().max()) {
		(Some(oldest), Some(newest)) => format!(
			"sets {} ({} … {})",
			view.sets.len(),
			set_date(oldest),
			set_date(newest)
		),
		_ => "sets 0 (first backup)".to_string(),
	};
	lines.push(sets);
	lines.push(if view.deleted.is_empty() {
		"deleted this run: none".to_string()
	} else {
		format!("deleted this run: {}", view.deleted.join(", "))
	});
	lines
}

/// The date of a set from its name, dhb-set-YYYYMMDD-HHMMSS
fn set_date(name: &str) -> String {
	let digits = name.strip_prefix("dhb-set-").unwrap_or(name);
	match digits.get(0..8) {
		Some(d) if d.chars().all(|c| c.is_ascii_digit()) => {
			format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8])
		}
		_ => name.to_string(),
	}
}

fn time_lines(view: &View) -> Vec<Line<'static>> {
	let now = time_categories(&view.now);
	let run = time_categories(&view.run);
	let mut rows: Vec<(&str, f64, f64)> = now
		.iter()
		.zip(&run)
		.map(|((label, now_time), (_, run_time))| {
			(
				*label,
				view.now.share(*now_time) * 100.0,
				view.run.share(*run_time) * 100.0,
			)
		})
		.filter(|(_, now, run)| *now >= 0.5 || *run >= 0.5)
		.collect();
	rows.sort_by(|a, b| (b.1.max(b.2)).total_cmp(&a.1.max(a.2)));
	rows.truncate(TIME_ROWS);
	rows.into_iter()
		.map(|(label, now, run)| Line::raw(format!(" {:<20} {:>3.0}% / {:>3.0}%", label, now, run)))
		.collect()
}

fn call_lines(view: &View) -> Vec<String> {
	[(Op::SrcMeta, "src meta"), (Op::DstMeta, "dst meta")]
		.into_iter()
		.map(|(op, label)| {
			let totals = view.now.op(op);
			let per_sec = rate(totals.calls, view.now.elapsed).unwrap_or(0.0);
			format!(
				"{:<9} {:>7}/s  {}",
				label,
				thousands(per_sec.round() as u64),
				totals.per_call().map(format_per_call).unwrap_or_default()
			)
		})
		.collect()
}

fn rate_lines(view: &View) -> Vec<String> {
	RATE_OPS
		.iter()
		.zip(view.max_rates)
		.map(|(&op, max)| {
			let label = match op {
				Op::Read => "read",
				Op::Hash => "hash",
				_ => "write",
			};
			format!(
				"{:<6} {:>5} / {} MB/s",
				label,
				mb(steady_rate(view.now.op(op))),
				mb(max)
			)
		})
		.collect()
}

fn summary_lines(view: &View) -> Vec<Line<'static>> {
	let settings = view
		.settings
		.iter()
		.filter(|(name, _)| *name != "output")
		.map(|(name, value)| format!("{name} {value}"))
		.collect::<Vec<_>>()
		.join(", ");
	vec![
		Line::raw(format!(" verdict (now): {}", verdict(&view.now))),
		Line::styled(format!(" settings: {settings}"), dim()),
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
			dim(),
		));
	}
	let skip = lines.len().saturating_sub(RECENT_FILES);
	lines.into_iter().skip(skip).collect()
}

fn progress_bar(fraction: f64, width: usize) -> String {
	let filled = ((fraction.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
	format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

fn rate(amount: u64, elapsed: Duration) -> Option<f64> {
	(!elapsed.is_zero()).then_some(amount as f64 / elapsed.as_secs_f64())
}

fn mb(rate: Option<f64>) -> String {
	match rate {
		Some(rate) => format!("{:.0}", rate / 1_000_000.0),
		None => "-".to_string(),
	}
}

fn mb_per_sec(rate: Option<f64>) -> String {
	match rate {
		Some(_) => format!("{} MB/s", mb(rate)),
		None => "-".to_string(),
	}
}

fn thousands(n: u64) -> String {
	let digits = n.to_string();
	let mut out = String::new();
	for (i, c) in digits.chars().enumerate() {
		if i > 0 && (digits.len() - i) % 3 == 0 {
			out.push(',');
		}
		out.push(c);
	}
	out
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
	use crate::report::counters::Count;
	use ratatui::backend::TestBackend;
	use std::path::PathBuf;

	fn op(secs: f64, calls: u64, bytes: u64) -> OpTotals {
		OpTotals {
			calls,
			nanos: (secs * 1e9) as u64,
			bytes,
		}
	}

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
			.with_case(
				FileCase::New,
				Count {
					count: 2_104,
					bytes: 13_700_000_000,
				},
			)
			.with_op(Op::Read, op(20.0, 10, 5_000_000_000))
			.with_op(Op::Write, op(100.0, 10, 13_900_000_000))
			.with_op(Op::DstMeta, op(574.0, 200_000, 0));
		let now = Snapshot::default()
			.with_elapsed(Duration::from_secs(5))
			.with_case(
				FileCase::New,
				Count {
					count: 3,
					bytes: 470_000_000,
				},
			)
			.with_op(Op::SrcMeta, op(0.05, 11_550, 0))
			.with_op(Op::DstMeta, op(3.55, 1_550, 0))
			.with_op(Op::Write, op(0.9, 100, 90_000_000));
		View {
			set_name: "dhb-set-20261228-091500".into(),
			destination: "/media/backup".into(),
			run,
			now,
			total_bytes: 760_600_000_000,
			total_files: 330_000,
			skipped: Skipped {
				ignored: 9,
				inaccessible: 3,
				vanished: 0,
			},
			free: Some(1_210_000_000_000),
			unwritten: Some(1_900_000_000),
			sets: vec![
				"dhb-set-20261221-091500".into(),
				"dhb-set-20250301-091500".into(),
			],
			deleted: vec!["dhb-set-20250214-091500".into()],
			max_rates: [Some(520e6), None, Some(138e6)],
			settings: vec![
				("memory limit", "64.0 MiB".into()),
				("output", "dashboard, 5s window".into()),
			],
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

	fn assert_shows(screen: &str, expected: &[&str]) {
		for text in expected {
			assert!(screen.contains(text), "missing {text:?} in\n{screen}");
		}
	}

	#[test]
	fn shows_every_panel() {
		let screen = draw(&view(), 110, HEIGHT);
		assert_shows(
			&screen,
			&[
				// Progress
				"dhb-set-20261228-091500 → /media/backup",
				" 56.0%  ETA ",
				"183,308 of ~330,000 files",
				"elapsed 00:14:58",
				"now 94 MB/s, run 474 MB/s",
				// Outcomes
				"unchanged            181,204   384.0 GiB  linked",
				"new content            2,104    12.8 GiB  copied",
				"skipped            9 ignored, 3 inaccessible",
				// Backup disk and sets
				"free 1.1 TiB   written this run 12.9 GiB",
				"unwritten in memory 1.8 GiB",
				"sets 2 (2025-03-01 … 2026-12-21)",
				"deleted this run: dhb-set-20250214-091500",
				// Time, largest first
				"backup disk metadata  71% /  64%",
				// Calls: µs when cached, ms when the disk answers
				"src meta    2,310/s  4.3 µs",
				"dst meta      310/s  2.29 ms",
				// Rates
				"read       - / 520 MB/s",
				"write    100 / 138 MB/s",
				"verdict (now): mostly backup disk metadata (71% of the time)",
				"settings: memory limit 64.0 MiB",
				"Recent files",
				"unchanged linked    3.9 MiB    300 µs  Pictures/2026/12/IMG_4410.jpg",
			],
		);
		assert!(!screen.contains("dashboard, 5s window"), "{screen}");
		// The file in progress is last, with how far through it is
		let last = screen.lines().last().unwrap();
		assert!(last.contains("(62%)  Videos/2026/holiday.mp4"), "{screen}");
	}

	#[test]
	fn smaller_terminal_shows_progress_and_recent_files() {
		let screen = draw(&view(), 100, SMALL_HEIGHT);
		assert_shows(&screen, &["ETA", "Recent files", "holiday.mp4"]);
		assert!(!screen.contains("Outcomes"), "{screen}");
	}

	#[test]
	fn small_terminal_shows_progress_alone() {
		let screen = draw(&view(), 80, 3);
		assert_shows(&screen, &["ETA"]);
		assert!(!screen.contains("Recent files"), "{screen}");
	}

	#[test]
	fn unknown_total_shows_no_percentage() {
		let view = View {
			total_bytes: 0,
			total_files: 0,
			..view()
		};
		let screen = draw(&view, 100, SMALL_HEIGHT);
		assert!(!screen.contains("ETA"), "{screen}");
		assert_shows(&screen, &["183,308 files"]);
	}

	#[test]
	fn first_backup_has_no_sets() {
		let view = View {
			sets: vec![],
			deleted: vec![],
			unwritten: None,
			..view()
		};
		let screen = draw(&view, 110, HEIGHT);
		assert_shows(
			&screen,
			&["sets 0 (first backup)", "deleted this run: none"],
		);
		assert!(!screen.contains("unwritten"), "{screen}");
	}

	#[test]
	fn thousands_separators() {
		assert_eq!(thousands(0), "0");
		assert_eq!(thousands(999), "999");
		assert_eq!(thousands(1_000), "1,000");
		assert_eq!(thousands(1_234_567), "1,234,567");
	}
}
