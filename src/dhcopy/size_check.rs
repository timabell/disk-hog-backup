//! Adding up the source before the backup, so progress can show a
//! percentage and an ETA (skipped with --no-size-check)

use crate::cancel::Cancel;
use std::fs;
use std::io;
use std::path::Path;

use crate::dhcopy::copy_folder::is_special_file;
use crate::dhcopy::ignore_patterns::{IgnoreManager, load_ignore_file};
use crate::report::counters::{Counters, Op};

/// Bytes and files found by walking the source before the backup
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SourceTotals {
	pub bytes: u64,
	pub files: u64,
}

/// Calculate the total size and number of files in a directory (respecting
/// ignore patterns)
pub fn calculate_total_size(
	source_path: &Path,
	counters: &Counters,
	cancel: &Cancel,
) -> io::Result<SourceTotals> {
	let mut totals = SourceTotals::default();
	let ignore_manager = load_ignore_file(source_path, IgnoreManager::new(), counters)?;

	calculate_directory_size_recursive(
		source_path,
		source_path,
		&ignore_manager,
		&mut totals,
		counters,
		cancel,
	)?;

	Ok(totals)
}

/// Recursively calculate directory size
fn calculate_directory_size_recursive(
	base_path: &Path,
	current_path: &Path,
	ignore_manager: &IgnoreManager,
	totals: &mut SourceTotals,
	counters: &Counters,
	cancel: &Cancel,
) -> io::Result<()> {
	// Unreadable folders and entries are skipped here; the backup itself
	// reports them as inaccessible when it gets to them.
	let mut entries = match counters.time(Op::SrcMeta, || fs::read_dir(current_path)) {
		Ok(entries) => entries,
		Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(()),
		Err(e) => return Err(e),
	};
	while let Some(entry) = counters.time(Op::SrcMeta, || entries.next()) {
		cancel.check()?;
		let entry = match entry {
			Ok(entry) => entry,
			Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => continue,
			Err(e) => return Err(e),
		};
		let entry_path = entry.path();

		// Skip ignored paths
		if ignore_manager.should_ignore(&entry_path, base_path) {
			continue;
		}

		// The type comes with the directory listing on most filesystems
		let file_type = counters.time(Op::SrcMeta, || entry.file_type())?;

		if is_special_file(&file_type) {
			continue;
		}

		if file_type.is_symlink() {
			// Skip symlinks (we don't count their target size)
			continue;
		} else if file_type.is_dir() {
			let local_ignore_manager =
				load_ignore_file(&entry_path, ignore_manager.clone(), counters)?;

			// Recurse into directory
			calculate_directory_size_recursive(
				base_path,
				&entry_path,
				&local_ignore_manager,
				totals,
				counters,
				cancel,
			)?;
		} else {
			// Regular file - add its size
			if let Ok(metadata) = counters.time(Op::SrcMeta, || entry.metadata()) {
				totals.bytes += metadata.len();
				totals.files += 1;
			}
		}
	}

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::tempdir;

	#[test]
	fn test_calculate_total_size() -> io::Result<()> {
		let temp_dir = tempdir()?;
		let source = temp_dir.path();

		// Create some test files
		fs::write(source.join("file1.txt"), "hello")?; // 5 bytes
		fs::write(source.join("file2.txt"), "world!!")?; // 7 bytes
		fs::create_dir(source.join("subdir"))?;
		fs::write(source.join("subdir/file3.txt"), "test")?; // 4 bytes

		let total = calculate_total_size(source, &Counters::new(), &Cancel::new())?;
		assert_eq!(
			total,
			SourceTotals {
				bytes: 16,
				files: 3
			},
			"Should add up the size and count of all files"
		);

		Ok(())
	}

	#[test]
	fn test_calculate_total_size_respects_ignore() -> io::Result<()> {
		let temp_dir = tempdir()?;
		let source = temp_dir.path();

		// Create test files
		fs::write(source.join("keep.txt"), "keep")?; // 4 bytes
		fs::write(source.join("ignore.log"), "ignore this")?; // 11 bytes (should be ignored)

		// Create .dhbignore to ignore .log files
		fs::write(source.join(".dhbignore"), "*.log\n")?; // 6 bytes

		let total = calculate_total_size(source, &Counters::new(), &Cancel::new())?.bytes;
		// Total should be: keep.txt (4) + .dhbignore (6) = 10
		// ignore.log should be excluded
		assert_eq!(
			total, 10,
			"Should count keep.txt and .dhbignore but not ignore.log"
		);

		Ok(())
	}
}
