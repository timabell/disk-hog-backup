//! Plain output: a line per event, buffered, with a one-line progress
//! display redrawn under them on a timer when stderr is a terminal.

use std::io::{BufWriter, IsTerminal, Stderr, Write};
use std::time::Duration;

use bytesize::ByteSize;

use disk_hog_backup_core::events::{Event, FileRecord, Frontend};
use disk_hog_backup_core::report::backup_stats::{BackupStats, format_duration};

pub struct PlainFrontend {
	out: BufWriter<Stderr>,
	/// Whether to draw the progress display
	terminal: bool,
	/// Whether the progress display is on screen, to be cleared first
	progress_shown: bool,
}

impl Default for PlainFrontend {
	fn default() -> Self {
		Self::new()
	}
}

impl PlainFrontend {
	pub fn new() -> Self {
		PlainFrontend {
			out: BufWriter::new(std::io::stderr()),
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

impl Frontend for PlainFrontend {
	fn describe(&self) -> String {
		"plain lines".to_string()
	}

	fn events(&mut self, events: &[Event], _stats: &BackupStats) {
		self.clear_progress();
		for event in events {
			for line in format_event(event) {
				let _ = writeln!(self.out, "{}", line);
			}
		}
		if !self.terminal {
			let _ = self.out.flush();
		}
	}

	fn redraw(&mut self, stats: &BackupStats) {
		if self.terminal {
			self.clear_progress();
			// A line wider than the terminal wraps, and clearing it would
			// only clear the last row
			let width = terminal_width().unwrap_or(80);
			let line = format_progress(
				stats.totals().0,
				stats.bytes_processed(),
				stats.elapsed(),
				stats.live_available(),
			);
			let line = truncate(&line, width.saturating_sub(1));
			let _ = write!(self.out, "{}", line);
			self.progress_shown = true;
		}
		let _ = self.out.flush();
	}

	fn finish(&mut self, stats: &BackupStats) {
		if self.terminal {
			self.redraw(stats);
			let _ = writeln!(self.out);
			self.progress_shown = false;
		}
		let _ = self.out.flush();
	}
}

/// The terminal's width in columns, if stderr is one
fn terminal_width() -> Option<usize> {
	#[cfg(unix)]
	{
		rustix::termios::tcgetwinsize(std::io::stderr())
			.ok()
			.map(|size| size.ws_col as usize)
			.filter(|&columns| columns > 0)
	}
	#[cfg(not(unix))]
	{
		None
	}
}

/// An event as lines of the log
pub fn format_event(event: &Event) -> Vec<String> {
	match event {
		Event::DiskSpaceBefore(space) => vec![
			"Target disk space before backup:".to_string(),
			format!("  Total:     {}", ByteSize(space.total)),
			format!("  Available: {}", ByteSize(space.available)),
			format!("  Used:      {}", ByteSize(space.used)),
			String::new(),
		],
		Event::ExistingSets(sets) if sets.is_empty() => vec![
			"No existing backup sets found, all files will be copied.".to_string(),
			String::new(),
		],
		Event::ExistingSets(sets) => {
			let mut lines =
				vec!["Backup sets available for hard-linking (newest first):".to_string()];
			lines.extend(sets.iter().map(|set| format!("  {}", set.display())));
			lines.push(String::new());
			lines
		}
		Event::SetStarted { source, set } => vec![format!(
			"backing up folder {} into {}",
			source.display(),
			set.display()
		)],
		Event::SizeCheckSkipped => {
			vec!["Skipping total size calculation, progress will not show an ETA".to_string()]
		}
		Event::SizeCheckStarted => vec!["Calculating total size...".to_string()],
		Event::SizeChecked {
			bytes,
			files,
			elapsed,
		} => vec![format!(
			"Total size: {} ({} bytes, {} files) - calculated in {:.2}s",
			ByteSize(*bytes),
			bytes,
			files,
			elapsed.as_secs_f64()
		)],
		Event::File(file) => vec![format_file(file)],
		Event::Message(text) => vec![text.clone()],
		Event::Warning(text) => vec![format!("Warning: {}", text)],
		Event::Md5Saved { list, checksum } => vec![
			String::new(),
			format!("MD5 hashes saved to: {}", list.display()),
			format!("MD5 checksum saved to: {}", checksum.display()),
		],
		Event::Flushing => vec!["Flushing writes to the backup disk...".to_string()],
		Event::StatsSaved(path) => vec![format!("Backup Statistics saved to: {}", path.display())],
	}
}

/// The warnings repeated at the end of a run, if there were any
pub fn format_warnings(warnings: &[String]) -> Vec<String> {
	if warnings.is_empty() {
		return vec![];
	}
	let mut lines = vec![String::new(), format!("Warnings ({}):", warnings.len())];
	lines.extend(warnings.iter().map(|warning| format!("  {}", warning)));
	lines
}

/// A file backed up, as one line of the log
pub fn format_file(file: &FileRecord) -> String {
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

/// The one-line progress display: bytes done of the total, rate, times
/// and, if known, free space on the backup disk
pub fn format_progress(
	total_bytes: u64,
	processed: u64,
	elapsed: Duration,
	available: Option<u64>,
) -> String {
	let free_str = available
		.map(|bytes| format!(" | Free: {}", ByteSize(bytes)))
		.unwrap_or_default();
	let processed_gb = processed as f64 / 1_000_000_000.0;
	let total_gb = total_bytes as f64 / 1_000_000_000.0;
	let elapsed_str = format_duration(elapsed);

	// bytes per second
	let rate = processed as f64 / elapsed.as_secs_f64();

	if total_bytes > 0 && processed > 0 {
		let percentage = (processed as f64 / total_bytes as f64) * 100.0;
		let rate_str = format_rate(rate);

		// Calculate remaining time and ETA
		let remaining_bytes = total_bytes.saturating_sub(processed);
		let remaining_secs = remaining_bytes as f64 / rate;
		let remaining = Duration::from_secs_f64(remaining_secs);
		let remaining_str = format_duration(remaining);

		// Calculate ETA timestamp in local time
		let eta_timestamp = chrono::Local::now() + chrono::Duration::from_std(remaining).unwrap();
		let eta_str = eta_timestamp.format("%H:%M:%S").to_string();

		format!(
			"Progress: {:.2}GB of {:.2}GB ({:.1}%) @ {} | Time: elapsed {}, remaining {}, ETA {}{}",
			processed_gb,
			total_gb,
			percentage,
			rate_str,
			elapsed_str,
			remaining_str,
			eta_str,
			free_str
		)
	} else if total_bytes > 0 {
		let percentage = (processed as f64 / total_bytes as f64) * 100.0;
		format!(
			"Progress: {:.2}GB of {:.2}GB ({:.1}%) | Time: {}{}",
			processed_gb, total_gb, percentage, elapsed_str, free_str
		)
	} else if processed > 0 {
		// Total unknown (--no-size-check), so no percentage or ETA
		format!(
			"Progress: {:.2}GB processed @ {} | Time: elapsed {}{}",
			processed_gb,
			format_rate(rate),
			elapsed_str,
			free_str
		)
	} else {
		format!(
			"Progress: {:.2}GB processed - {}{}",
			processed_gb, elapsed_str, free_str
		)
	}
}

fn format_rate(bytes_per_sec: f64) -> String {
	if bytes_per_sec >= 1_000_000_000.0 {
		format!("{:.2}GB/s", bytes_per_sec / 1_000_000_000.0)
	} else if bytes_per_sec >= 1_000_000.0 {
		format!("{:.2}MB/s", bytes_per_sec / 1_000_000.0)
	} else if bytes_per_sec >= 1_000.0 {
		format!("{:.2}KB/s", bytes_per_sec / 1_000.0)
	} else {
		format!("{:.0}B/s", bytes_per_sec)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use disk_hog_backup_core::events::{FileRecord, Outcome};
	use disk_hog_backup_core::report::counters::FileCase;
	use std::path::PathBuf;

	#[test]
	fn test_format_progress_display_with_rate_and_eta() {
		// Full progress display: has total, has processed
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 500_000_000; // 500 MB
		let elapsed = Duration::from_secs(2);

		let result = format_progress(total_bytes, processed, elapsed, None);
		// Rate: 500MB / 2s = 250MB/s
		// Remaining: 500MB at 250MB/s = 2s
		// ETA will be current time + 2s (we can't test exact time, just format)
		assert!(result.starts_with("Progress: 0.50GB of 1.00GB (50.0%) @ 250.00MB/s | Time: elapsed 00:00:02.000, remaining 00:00:02.000, ETA "));
	}

	#[test]
	fn test_format_progress_display_no_processed_yet() {
		// Has total but no processed data yet
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 0;
		let elapsed = Duration::from_secs(1);

		let result = format_progress(total_bytes, processed, elapsed, None);
		assert_eq!(
			result,
			"Progress: 0.00GB of 1.00GB (0.0%) | Time: 00:00:01.000"
		);
	}

	#[test]
	fn test_format_progress_display_no_total() {
		// No total size known, just show processed
		let total_bytes: u64 = 0;
		let processed: u64 = 500_000_000; // 500 MB
		let elapsed = Duration::from_secs(1);

		let result = format_progress(total_bytes, processed, elapsed, None);
		assert_eq!(
			result,
			"Progress: 0.50GB processed @ 500.00MB/s | Time: elapsed 00:00:01.000"
		);
	}

	#[test]
	fn test_format_progress_display_no_total_nothing_processed() {
		let result = format_progress(0, 0, Duration::from_secs(1), None);
		assert_eq!(result, "Progress: 0.00GB processed - 00:00:01.000");
	}

	#[test]
	fn test_format_progress_display_with_free_space() {
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 0;
		let elapsed = Duration::from_secs(1);
		let available = Some(2 * 1024 * 1024 * 1024); // 2 GiB

		let result = format_progress(total_bytes, processed, elapsed, available);
		assert_eq!(
			result,
			"Progress: 0.00GB of 1.00GB (0.0%) | Time: 00:00:01.000 | Free: 2.0 GiB"
		);
	}

	#[test]
	fn test_format_progress_display_with_rate_and_free_space() {
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 500_000_000; // 500 MB
		let elapsed = Duration::from_secs(2);
		let available = Some(1024 * 1024); // 1 MiB

		let result = format_progress(total_bytes, processed, elapsed, available);
		assert!(result.starts_with("Progress: 0.50GB of 1.00GB (50.0%) @ 250.00MB/s"));
		assert!(
			result.ends_with(" | Free: 1.0 MiB"),
			"Free space should be shown last, got: {}",
			result
		);
	}

	#[test]
	fn test_format_progress_display_processed_more_than_expected() {
		// Reproduces https://github.com/timabell/disk-hog-backup/issues/83
		// processed > total (files grew during backup)
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 1_500_000_000; // 1.5 GB (more than total!)
		let elapsed = Duration::from_secs(1);

		let result = format_progress(total_bytes, processed, elapsed, None);
		// Should show 150% and 0 remaining time (saturating_sub gives 0)
		// Rate: 1.5GB / 1s = 1.5GB/s
		// Remaining: 0 bytes (saturating_sub)
		assert!(result.starts_with("Progress: 1.50GB of 1.00GB (150.0%) @ 1.50GB/s | Time: elapsed 00:00:01.000, remaining 00:00:00.000, ETA "));
	}

	#[test]
	fn truncates_to_width() {
		assert_eq!(truncate("free: 1 GiB", 4), "free");
		assert_eq!(truncate("µs ok", 2), "µs");
		assert_eq!(truncate("short", 80), "short");
	}

	#[test]
	fn file_record_line() {
		let record = FileRecord {
			path: PathBuf::from("Pictures/IMG_4410.jpg"),
			case: FileCase::Unchanged,
			outcome: Outcome::Linked,
			size: 4_100_000,
			elapsed: Duration::from_micros(300),
			detail: "from dhb-set-20261221-091500".into(),
		};
		assert_eq!(
			format_file(&record),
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
