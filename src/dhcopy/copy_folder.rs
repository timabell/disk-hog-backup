use bytesize::ByteSize;
use std::collections::HashSet;
use std::fs;
use std::io::{self};
use std::path::Path;

use crate::backup::BackupOptions;
use crate::backup_sets::backup_stats::{BackupStats, ReportInputs};
use crate::backup_sets::existing_sets::ExistingSets;
use crate::dhcopy::streaming_copy::{BackupContext, copy_file_with_streaming, ensure_space};
use crate::report::counters::{Counters, Op};
use crate::report::environment::Environment;

#[cfg(unix)]
use std::os::unix::fs::symlink;

use crate::dhcopy::ignore_patterns::IgnoreManager;
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir, symlink_file};

/// Bytes and files found by walking the source before the backup
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SourceTotals {
	bytes: u64,
	files: u64,
}

/// Calculate the total size and number of files in a directory (respecting
/// ignore patterns)
fn calculate_total_size(source_path: &Path, counters: &Counters) -> io::Result<SourceTotals> {
	let mut totals = SourceTotals::default();
	let ignore_manager = load_ignore_file(source_path, IgnoreManager::new(), counters)?;

	calculate_directory_size_recursive(
		source_path,
		source_path,
		&ignore_manager,
		&mut totals,
		counters,
	)?;

	Ok(totals)
}

/// `inherited` plus the patterns in the folder's own `.dhbignore`, if any
fn load_ignore_file(
	folder: &Path,
	inherited: IgnoreManager,
	counters: &Counters,
) -> io::Result<IgnoreManager> {
	let mut ignore_manager = inherited;
	let ignore_file = folder.join(".dhbignore");
	if counters.time(Op::SrcMeta, || ignore_file.exists()) {
		counters.time(Op::SrcMeta, || {
			ignore_manager.load_patterns_from_file(&ignore_file)
		})?;
	}
	Ok(ignore_manager)
}

/// Recursively calculate directory size
fn calculate_directory_size_recursive(
	base_path: &Path,
	current_path: &Path,
	ignore_manager: &IgnoreManager,
	totals: &mut SourceTotals,
	counters: &Counters,
) -> io::Result<()> {
	// Unreadable folders and entries are skipped here; the backup itself
	// reports them as inaccessible when it gets to them.
	let mut entries = match counters.time(Op::SrcMeta, || fs::read_dir(current_path)) {
		Ok(entries) => entries,
		Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(()),
		Err(e) => return Err(e),
	};
	while let Some(entry) = counters.time(Op::SrcMeta, || entries.next()) {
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

		// Skip special files on Unix
		#[cfg(unix)]
		{
			use std::os::unix::fs::FileTypeExt;
			if file_type.is_fifo()
				|| file_type.is_socket()
				|| file_type.is_block_device()
				|| file_type.is_char_device()
			{
				continue;
			}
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

/// Configuration for copying files into a backup set
pub struct CopyConfig<'a> {
	pub options: &'a BackupOptions,
	/// Folder containing all the backup sets
	pub backup_root: &'a str,
}

/// Performs a backup of a folder with MD5-based hardlinking optimization.
/// Returns the stats, for the caller to save once the set is complete.
pub fn backup_folder(
	source: &str,
	dest: &str,
	existing_sets: ExistingSets,
	session_id: &str,
	initial_disk_space: Option<crate::disk_space::DiskSpace>,
	copy_config: CopyConfig,
) -> io::Result<BackupStats> {
	// Test hook: read abort limit once at start (env vars don't change during execution)
	let test_abort_after: Option<usize> = std::env::var("DHB_TEST_ABORT_AFTER_FILES")
		.ok()
		.and_then(|s| s.parse().ok());

	eprintln!("backing up folder {} into {}", source, dest);

	// Look up the environment first, then create the backup context, so the
	// run's counters cover the size check but not the lookups
	let source_path = Path::new(source);
	let dest_path = Path::new(dest);
	let existing_set_names = existing_sets
		.sets()
		.iter()
		.map(|set| {
			set.file_name()
				.unwrap_or_default()
				.to_string_lossy()
				.to_string()
		})
		.collect();
	let report_inputs = ReportInputs {
		environment: Environment::detect(source_path, Path::new(copy_config.backup_root)),
		settings: copy_config.options.settings(),
		first_backup: existing_sets.is_empty(),
	};
	let disk_identity = crate::disk_space::get_disk_identity(Path::new(copy_config.backup_root));

	let mut context = BackupContext::new(dest_path, existing_sets, session_id, initial_disk_space);
	context.stats.set_existing_sets(existing_set_names);
	context.stats.set_report_inputs(report_inputs);
	match disk_identity {
		Ok(identity) => context.stats.set_disk_identity(identity),
		Err(e) => eprintln!("Warning: could not identify backup disk: {}", e),
	}

	// Calculate total size for progress tracking (0 = unknown)
	if copy_config.options.skip_size_check {
		eprintln!("Skipping total size calculation, progress will not show an ETA");
	} else {
		eprintln!("Calculating total size...");
		let size_calc_start = std::time::Instant::now();
		let totals = calculate_total_size(source_path, context.stats.counters())?;
		let size_calc_duration = size_calc_start.elapsed();
		eprintln!(
			"Total size: {} ({} bytes, {} files) - calculated in {:.2}s",
			ByteSize(totals.bytes),
			totals.bytes,
			totals.files,
			size_calc_duration.as_secs_f64()
		);
		context
			.stats
			.set_size_check(totals.bytes, totals.files, size_calc_duration);
	}

	// Track ignored paths
	let mut ignored_paths = HashSet::new();

	// Process the files and directories using our custom ignore implementation
	process_directory(
		source_path,
		dest_path,
		&mut context,
		&mut ignored_paths,
		&copy_config,
		test_abort_after,
	)?;

	// Output summary of ignored paths
	if !ignored_paths.is_empty() {
		context.stats.clear_progress_line();
		eprintln!("\nIgnored paths summary:");
		let mut sorted_paths: Vec<_> = ignored_paths.iter().collect();
		sorted_paths.sort();
		for path in sorted_paths {
			eprintln!("  {}", path);
		}
		eprintln!("Total ignored paths: {}", ignored_paths.len());
	}

	// Clear the progress display before showing final summary
	context.stats.clear_progress_display();

	// The MD5 list can be hundreds of MB; without it the set is unusable
	if copy_config.options.auto_delete {
		ensure_space(
			context.md5_store_estimated_size(),
			Path::new(copy_config.backup_root),
			dest_path,
			&mut context,
		)?;
	}
	context.save_md5_store()?;

	// Capture MD5 store file size
	let md5_store_path = context.md5_file_path();
	if let Ok(md5_metadata) = fs::metadata(&md5_store_path) {
		context.stats.set_md5_store_size(md5_metadata.len());
	}

	Ok(context.stats)
}

/// Process a directory using our custom ignore implementation
fn process_directory(
	source_path: &Path,
	dest_path: &Path,
	context: &mut BackupContext,
	ignored_paths: &mut HashSet<String>,
	copy_config: &CopyConfig,
	test_abort_after: Option<usize>,
) -> io::Result<()> {
	let counters = context.stats.counters();
	// Create the destination directory if it doesn't exist
	counters.time(Op::DstMeta, || fs::create_dir_all(dest_path))?;

	// Load ignore patterns
	let ignore_manager = load_ignore_file(source_path, IgnoreManager::new(), counters)?;

	// Process the directory recursively
	process_directory_recursive(
		source_path,
		source_path,
		dest_path,
		context,
		&ignore_manager,
		ignored_paths,
		copy_config,
		test_abort_after,
	)
}

/// Recursively process a directory, respecting ignore patterns
#[allow(clippy::too_many_arguments)]
fn process_directory_recursive(
	base_path: &Path,
	current_path: &Path,
	dest_path: &Path,
	context: &mut BackupContext,
	ignore_manager: &IgnoreManager,
	ignored_paths: &mut HashSet<String>,
	copy_config: &CopyConfig,
	test_abort_after: Option<usize>,
) -> io::Result<()> {
	// Read the directory entries
	let mut entries = match context
		.stats
		.counters()
		.time(Op::SrcMeta, || fs::read_dir(current_path))
	{
		Ok(entries) => entries,
		Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
			// Directory is inaccessible - log and continue
			context
				.stats
				.add_inaccessible_file(current_path.to_path_buf());
			context.stats.clear_progress_line();
			eprintln!(
				"Skipping inaccessible directory (permission denied): {}",
				current_path.display()
			);
			context.stats.update_progress_display();
			return Ok(());
		}
		Err(e) => return Err(e),
	};

	while let Some(entry) = context
		.stats
		.counters()
		.time(Op::SrcMeta, || entries.next())
	{
		let counters = context.stats.counters();
		let entry = match entry {
			Ok(e) => e,
			Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
				// Entry is inaccessible - log and continue to next entry
				context.stats.clear_progress_line();
				eprintln!(
					"Skipping inaccessible entry in {} (permission denied)",
					current_path.display()
				);
				context.stats.update_progress_display();
				continue;
			}
			Err(e) => return Err(e),
		};
		let entry_path = entry.path();

		// Check if this entry should be ignored
		if ignore_manager.should_ignore(&entry_path, base_path) {
			context.stats.clear_progress_line();
			eprintln!("Ignoring: {}", entry_path.display());
			context.stats.update_progress_display();
			ignored_paths.insert(entry_path.display().to_string());
			continue;
		}

		// Get the relative path from the base directory
		let rel_path = entry_path
			.strip_prefix(base_path)
			.expect("Entry should be prefixed by base path");

		// Construct the destination path
		let entry_dest_path = dest_path.join(rel_path);

		// The type comes with the directory listing on most filesystems, so
		// this usually needs no call to the disk
		let file_type = match counters.time(Op::SrcMeta, || entry.file_type()) {
			Ok(ft) => ft,
			Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
				context
					.stats
					.add_inaccessible_file(entry_path.to_path_buf());
				context.stats.clear_progress_line();
				eprintln!(
					"Skipping inaccessible file (permission denied): {}",
					entry_path.display()
				);
				context.stats.update_progress_display();
				continue;
			}
			Err(e) => return Err(e),
		};

		// Skip named pipes (FIFOs) and other special files
		#[cfg(unix)]
		{
			use std::os::unix::fs::FileTypeExt;
			if file_type.is_fifo()
				|| file_type.is_socket()
				|| file_type.is_block_device()
				|| file_type.is_char_device()
			{
				context.stats.clear_progress_line();
				eprintln!(
					"Skipping special file: {} (type: {:?})",
					entry_path.display(),
					file_type
				);
				context.stats.update_progress_display();
				ignored_paths.insert(entry_path.display().to_string());
				continue;
			}
		}

		if file_type.is_symlink() {
			let target = match counters.time(Op::SrcMeta, || fs::read_link(&entry_path)) {
				Ok(t) => t,
				Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
					context
						.stats
						.add_inaccessible_file(entry_path.to_path_buf());
					context.stats.clear_progress_line();
					eprintln!(
						"Skipping inaccessible symlink (permission denied): {}",
						entry_path.display()
					);
					context.stats.update_progress_display();
					continue;
				}
				Err(e) => return Err(e),
			};

			counters.time(Op::DstMeta, || {
				#[cfg(unix)]
				return symlink(&target, &entry_dest_path);

				#[cfg(windows)]
				if target.is_dir() {
					symlink_dir(&target, &entry_dest_path)
				} else {
					symlink_file(&target, &entry_dest_path)
				}
			})?;
		} else if file_type.is_dir() {
			// Create the directory in the destination
			counters.time(Op::DstMeta, || fs::create_dir_all(&entry_dest_path))?;

			// The parent's ignore patterns plus any in this directory
			let local_ignore_manager =
				load_ignore_file(&entry_path, ignore_manager.clone(), counters)?;

			// Process this directory recursively
			process_directory_recursive(
				base_path,
				&entry_path,
				dest_path,
				context,
				&local_ignore_manager,
				ignored_paths,
				copy_config,
				test_abort_after,
			)?;
		} else {
			// The one lookup of the source file's metadata, reused for the
			// rest of the backup of this file. The parent folder was created
			// on the way in.
			let metadata = match counters.time(Op::SrcMeta, || entry.metadata()) {
				Ok(m) => m,
				Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
					// File vanished between directory scan and processing
					context.stats.add_vanished_file(entry_path.to_path_buf());
					continue;
				}
				Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
					// File is inaccessible
					context
						.stats
						.add_inaccessible_file(entry_path.to_path_buf());
					context.stats.clear_progress_line();
					eprintln!(
						"Skipping inaccessible file (permission denied): {}",
						entry_path.display()
					);
					context.stats.update_progress_display();
					continue;
				}
				Err(e) => return Err(e),
			};
			let file_size = metadata.len();
			context.stats.clear_progress_line();
			eprintln!(
				"Processing: {} ({})",
				entry_path.display(),
				ByteSize(file_size)
			);
			context.stats.update_progress_display();

			// Copy the file with streaming
			if let Err(e) = copy_file_with_streaming(
				&entry_path,
				&metadata,
				&entry_dest_path,
				rel_path,
				context,
				copy_config,
				dest_path,
			) {
				if e.kind() == io::ErrorKind::PermissionDenied {
					context
						.stats
						.add_inaccessible_file(entry_path.to_path_buf());
					context.stats.clear_progress_line();
					eprintln!(
						"Skipping inaccessible file (permission denied): {}",
						entry_path.display()
					);
					context.stats.update_progress_display();
					continue;
				}
				return Err(e);
			}

			// Check for test abort after each file (for testing interrupted backups).
			// Set DHB_TEST_ABORT_AFTER_FILES=N to abort after processing N files.
			if let Some(limit) = test_abort_after {
				let files_processed = context.stats.files_processed();
				if files_processed >= limit {
					return Err(io::Error::other(format!(
						"Test abort triggered after {} files",
						files_processed
					)));
				}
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

		let total = calculate_total_size(source, &Counters::new())?;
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

		let total = calculate_total_size(source, &Counters::new())?.bytes;
		// Total should be: keep.txt (4) + .dhbignore (6) = 10
		// ignore.log should be excluded
		assert_eq!(
			total, 10,
			"Should count keep.txt and .dhbignore but not ignore.log"
		);

		Ok(())
	}
}
