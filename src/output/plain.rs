//! Plain output: a line per record, buffered, with the one-line progress
//! display redrawn under them on a timer when stderr is a terminal.

use std::io::{BufWriter, IsTerminal, Stderr, Write};
use std::time::Duration;

use bytesize::ByteSize;

use super::{Display, LogRecord};
use crate::backup_sets::backup_stats::BackupStats;

pub struct PlainDisplay {
	out: BufWriter<Stderr>,
	stats: BackupStats,
	/// Whether to draw the progress display
	terminal: bool,
	/// Whether the progress display is on screen, to be cleared first
	progress_shown: bool,
}

impl PlainDisplay {
	pub fn new(stats: BackupStats) -> Self {
		PlainDisplay {
			out: BufWriter::new(std::io::stderr()),
			stats,
			terminal: std::io::stderr().is_terminal(),
			progress_shown: false,
		}
	}

	fn clear_progress(&mut self) {
		if self.progress_shown {
			let _ = write!(self.out, "\x1b[2K\r");
			self.progress_shown = false;
		}
	}
}

impl Display for PlainDisplay {
	fn records(&mut self, records: &[LogRecord]) {
		self.clear_progress();
		for record in records {
			let _ = writeln!(self.out, "{}", format_record(record));
		}
		if !self.terminal {
			let _ = self.out.flush();
		}
	}

	fn redraw(&mut self) {
		if self.terminal {
			self.clear_progress();
			// A line wider than the terminal wraps, and clearing it would
			// only clear the last row
			let width = ratatui::crossterm::terminal::size()
				.map(|(columns, _)| columns as usize)
				.unwrap_or(80);
			let line = self.stats.progress_line();
			let line = truncate(&line, width.saturating_sub(1));
			let _ = write!(self.out, "{}", line);
			self.progress_shown = true;
		}
		let _ = self.out.flush();
	}

	fn finish(&mut self) {
		if self.terminal {
			self.redraw();
			let _ = writeln!(self.out);
			self.progress_shown = false;
		}
		let _ = self.out.flush();
	}
}

/// A record as one line of the log
pub fn format_record(record: &LogRecord) -> String {
	match record {
		LogRecord::Message(text) => text.clone(),
		LogRecord::File(file) => {
			let detail = if file.detail.is_empty() {
				String::new()
			} else {
				format!(" ({})", file.detail)
			};
			format!(
				"  {:<9} {:<6} {:>10} {:>9}  {}{}",
				file.case.label(),
				file.outcome.label(),
				ByteSize(file.size).to_string(),
				format_elapsed(file.elapsed),
				file.path.display(),
				detail
			)
		}
	}
}

/// How long a file took, to a precision that makes slow ones stand out
pub fn format_elapsed(elapsed: Duration) -> String {
	let secs = elapsed.as_secs_f64();
	if secs < 0.001 {
		format!("{:.0} µs", secs * 1_000_000.0)
	} else if secs < 1.0 {
		format!("{:.1} ms", secs * 1_000.0)
	} else {
		format!("{:.1} s", secs)
	}
}

/// The first `width` characters of `line`
fn truncate(line: &str, width: usize) -> &str {
	match line.char_indices().nth(width) {
		Some((end, _)) => &line[..end],
		None => line,
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn truncates_to_width() {
		assert_eq!(truncate("free: 1 GiB", 4), "free");
		assert_eq!(truncate("µs ok", 2), "µs");
		assert_eq!(truncate("short", 80), "short");
	}

	use super::*;
	use crate::output::{FileRecord, Outcome};
	use crate::report::counters::FileCase;
	use std::path::PathBuf;

	#[test]
	fn file_record_line() {
		let record = LogRecord::File(FileRecord {
			path: PathBuf::from("Pictures/IMG_4410.jpg"),
			case: FileCase::Unchanged,
			outcome: Outcome::Linked,
			size: 4_100_000,
			elapsed: Duration::from_micros(300),
			detail: "from dhb-set-20261221-091500".into(),
		});
		assert_eq!(
			format_record(&record),
			"  unchanged linked    3.9 MiB    300 µs  Pictures/IMG_4410.jpg (from dhb-set-20261221-091500)"
		);
	}

	#[test]
	fn elapsed_precision() {
		assert_eq!(format_elapsed(Duration::from_micros(41)), "41 µs");
		assert_eq!(format_elapsed(Duration::from_micros(41_200)), "41.2 ms");
		assert_eq!(format_elapsed(Duration::from_millis(2_500)), "2.5 s");
	}
}
