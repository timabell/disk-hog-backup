//! Every event as lines of text, as the plain output prints them and the
//! log file saves them

use std::time::Duration;

use bytesize::ByteSize;

use crate::events::{Event, FileRecord};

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

#[cfg(test)]
mod tests {
	use super::*;
	use crate::events::Outcome;
	use crate::report::counters::FileCase;
	use std::path::PathBuf;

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
