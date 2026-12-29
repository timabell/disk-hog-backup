//! Backing up the source folder into a new set: walking it, skipping what's
//! ignored or unreadable, recreating folders and symlinks, and handing each
//! regular file to copy_file

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use crate::backup::BackupOptions;
use crate::dhcopy::context::BackupContext;
use crate::dhcopy::copy_file::copy_file;
use crate::dhcopy::ignore_patterns::{IgnoreManager, load_ignore_file};
use crate::report::counters::Op;

#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir, symlink_file};

/// Configuration for copying files into a backup set
pub struct CopyConfig<'a> {
	pub options: &'a BackupOptions,
	/// Folder containing all the backup sets
	pub backup_root: &'a str,
}

/// Copy the source folder into the new set at `dest_path`: folders and
/// symlinks are recreated, files backed up one by one with copy_file, and
/// ignored and special paths listed at the end
pub fn copy_folder(
	source_path: &Path,
	dest_path: &Path,
	context: &mut BackupContext,
	copy_config: &CopyConfig,
) -> io::Result<()> {
	// Test hook: read abort limit once at start (env vars don't change during execution)
	let test_abort_after: Option<usize> = std::env::var("DHB_TEST_ABORT_AFTER_FILES")
		.ok()
		.and_then(|s| s.parse().ok());

	let mut ignored_paths = HashSet::new();
	process_directory(
		source_path,
		dest_path,
		context,
		&mut ignored_paths,
		copy_config,
		test_abort_after,
	)?;

	if !ignored_paths.is_empty() {
		context.log.message("");
		context.log.message("Ignored paths summary:");
		let mut sorted_paths: Vec<_> = ignored_paths.iter().collect();
		sorted_paths.sort();
		for path in sorted_paths {
			context.log.message(format!("  {}", path));
		}
		context
			.log
			.message(format!("Total ignored paths: {}", ignored_paths.len()));
	}
	Ok(())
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
			skip_inaccessible(context, current_path, "directory");
			return Ok(());
		}
		Err(e) => return Err(e),
	};

	while let Some(entry) = context
		.stats
		.counters()
		.time(Op::SrcMeta, || entries.next())
	{
		context.cancel.check()?;
		let counters = context.stats.counters();
		let entry = match entry {
			Ok(e) => e,
			Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
				// Entry is inaccessible - log and continue to next entry
				context.log.message(format!(
					"Skipping inaccessible entry in {} (permission denied)",
					current_path.display()
				));
				continue;
			}
			Err(e) => return Err(e),
		};
		let entry_path = entry.path();

		// Check if this entry should be ignored
		if ignore_manager.should_ignore(&entry_path, base_path) {
			context
				.log
				.message(format!("Ignoring: {}", entry_path.display()));
			ignored_paths.insert(entry_path.display().to_string());
			context.stats.add_ignored();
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
				skip_inaccessible(context, &entry_path, "file");
				continue;
			}
			Err(e) => return Err(e),
		};

		// Named pipes (FIFOs), sockets and devices aren't backed up
		if is_special_file(&file_type) {
			context.log.message(format!(
				"Skipping special file: {} (type: {:?})",
				entry_path.display(),
				file_type
			));
			ignored_paths.insert(entry_path.display().to_string());
			continue;
		}

		if file_type.is_symlink() {
			let target = match counters.time(Op::SrcMeta, || fs::read_link(&entry_path)) {
				Ok(t) => t,
				Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
					skip_inaccessible(context, &entry_path, "symlink");
					continue;
				}
				Err(e) => return Err(e),
			};

			let made = counters.time(Op::DstMeta, || {
				#[cfg(unix)]
				return symlink(&target, &entry_dest_path);

				// Whether the link is to a folder, followed from where the
				// link is (a relative target is relative to that)
				#[cfg(windows)]
				if entry_path.is_dir() {
					symlink_dir(&target, &entry_dest_path)
				} else {
					symlink_file(&target, &entry_dest_path)
				}
			});
			match made {
				Ok(()) => {}
				// ERROR_PRIVILEGE_NOT_HELD: Windows only lets administrators,
				// or anyone in Developer Mode, make symlinks
				#[cfg(windows)]
				Err(e) if e.raw_os_error() == Some(1314) => {
					context.log.warning(format!(
						"Symlink not backed up, as Windows needs Developer Mode or an administrator to make one: {}",
						entry_path.display()
					));
				}
				Err(e) => return Err(e),
			}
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
					skip_inaccessible(context, &entry_path, "file");
					continue;
				}
				Err(e) => return Err(e),
			};
			// Back up the file
			if let Err(e) = copy_file(
				&entry_path,
				&metadata,
				&entry_dest_path,
				rel_path,
				context,
				copy_config,
				dest_path,
			) {
				if e.kind() == io::ErrorKind::PermissionDenied {
					skip_inaccessible(context, &entry_path, "file");
					continue;
				}
				return Err(e);
			}

			// Check for test abort after each file (for testing interrupted backups).
			// Set DHB_TEST_ABORT_AFTER_FILES=N to abort after processing N files.
			// Test hook: slow the backup down, so it can be stopped part way
			if let Some(delay) = test_file_delay() {
				std::thread::sleep(delay);
			}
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

/// Whether a file is a named pipe, socket or device, which aren't backed up
pub(super) fn is_special_file(file_type: &fs::FileType) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::FileTypeExt;
		file_type.is_fifo()
			|| file_type.is_socket()
			|| file_type.is_block_device()
			|| file_type.is_char_device()
	}
	#[cfg(not(unix))]
	{
		let _ = file_type;
		false
	}
}

/// Note a path that couldn't be read, to list at the end, and carry on
fn skip_inaccessible(context: &BackupContext, path: &Path, what: &str) {
	context.stats.add_inaccessible_file(path.to_path_buf());
	context.log.message(format!(
		"Skipping inaccessible {} (permission denied): {}",
		what,
		path.display()
	));
}

/// DHB_TEST_FILE_DELAY_MS, read once
fn test_file_delay() -> Option<std::time::Duration> {
	static DELAY: std::sync::OnceLock<Option<std::time::Duration>> = std::sync::OnceLock::new();
	*DELAY.get_or_init(|| {
		std::env::var("DHB_TEST_FILE_DELAY_MS")
			.ok()
			.and_then(|ms| ms.parse().ok())
			.map(std::time::Duration::from_millis)
	})
}
