//! The run's log: every event as lines of text, as the plain output prints
//! them, and the log file saved beside each set with those lines, the
//! summary or the error, and the warnings.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytesize::ByteSize;

use crate::events::{Event, FileRecord};
use crate::frontend::Frontend;
use crate::report::backup_stats::BackupStats;

/// An event as lines of the log
pub fn format_event(event: &Event) -> Vec<String> {
	match event {
		Event::Program => vec![
			format!("disk-hog-backup v{}", env!("CARGO_PKG_VERSION")),
			format!("License: {}", env!("CARGO_PKG_LICENSE")),
			env!("CARGO_PKG_REPOSITORY").to_string(),
			String::new(),
		],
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

/// The log file being written for a run. Cheap to clone: the output thread
/// writes the events, and the run writes how it ended.
#[derive(Clone)]
pub(crate) struct LogFile {
	path: PathBuf,
	inner: Arc<Mutex<LogWriter>>,
}

struct LogWriter {
	/// None once finished, so the file is closed (Windows can't rename an
	/// open file)
	out: Option<BufWriter<File>>,
	/// The first write that failed; the rest are skipped
	error: Option<io::Error>,
}

impl LogFile {
	pub fn create(path: &Path) -> io::Result<Self> {
		Ok(LogFile {
			path: path.to_path_buf(),
			inner: Arc::new(Mutex::new(LogWriter {
				out: Some(BufWriter::new(
					File::create(path).map_err(crate::error::about(path.display()))?,
				)),
				error: None,
			})),
		})
	}

	pub fn path(&self) -> &Path {
		&self.path
	}

	/// Write lines. A failure doesn't stop the backup: it's kept, and
	/// returned by [`LogFile::finish`].
	pub fn write(&self, lines: impl IntoIterator<Item = String>) {
		let Ok(mut log) = self.inner.lock() else {
			return;
		};
		let LogWriter { out, error } = &mut *log;
		let Some(out) = out else { return };
		if error.is_some() {
			return;
		}
		for line in lines {
			if let Err(e) = writeln!(out, "{}", line) {
				*error = Some(e);
				return;
			}
		}
	}

	/// Flush and close the file, and say whether every line was written
	pub fn finish(&self) -> io::Result<()> {
		let mut log = self
			.inner
			.lock()
			.map_err(|_| io::Error::other("log file lock poisoned"))?;
		let flushed = match log.out.take() {
			Some(mut out) => out.flush(),
			None => Ok(()),
		};
		match log.error.take() {
			Some(e) => Err(e),
			None => flushed,
		}
	}

	/// Move the file to `path`, once the set it belongs to is complete
	pub fn rename(&mut self, path: &Path) -> io::Result<()> {
		fs::rename(&self.path, path)?;
		self.path = path.to_path_buf();
		Ok(())
	}
}

/// A frontend that also writes every event to the log file
pub(crate) struct Logged {
	pub log: LogFile,
	pub inner: Box<dyn Frontend>,
}

impl Frontend for Logged {
	fn describe(&self) -> String {
		self.inner.describe()
	}
	fn events(&mut self, events: &[Event], stats: &BackupStats) {
		self.log.write(events.iter().flat_map(format_event));
		self.inner.events(events, stats);
	}
	fn redraw(&mut self, stats: &BackupStats) {
		self.inner.redraw(stats);
	}
	fn finish(&mut self, stats: &BackupStats) {
		self.inner.finish(stats);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::events::Outcome;
	use crate::report::counters::FileCase;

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
