use crossbeam::channel::{Receiver, Sender, bounded};
use md5::Context;
use std::{
	fmt::Write,
	fs::{self, File},
	io::{self, Read, Seek, SeekFrom, Write as IoWrite},
	path::Path,
	sync::{
		Arc,
		atomic::{AtomicBool, AtomicUsize, Ordering},
	},
	thread,
	time::Duration,
};

use crate::backup_sets::backup_stats::BackupStats;
use crate::backup_sets::existing_sets::{ExistingSetFile, ExistingSets};
use crate::backup_sets::md5_store::Md5Store;
use crate::dhcopy::copy_folder::CopyConfig;
use crate::disk_space::DiskSpace;

const CHUNK_SIZE: usize = 256 * 1024; // 256KB per chunk
const GLOBAL_MAX_BUFFER: usize = 4 * 1024 * 1024 * 1024; // 4GB across all files
// The per-file queues must not cap read-ahead below the global budget:
// at 32 chunks they held only 8MB, so a single large file could never use
// the 4GB buffer. Size them from the budget instead and let the global
// memory throttle in the reader be the real limit. Each chunk is counted
// twice against the budget (the writer's copy plus the hasher's chunk),
// so the budget holds about 2GB of file data in flight, as
// MAX_IN_FLIGHT_CHUNKS chunks.
pub(crate) const MAX_QUEUE_CHUNKS: usize = GLOBAL_MAX_BUFFER / CHUNK_SIZE;
pub(crate) const MAX_IN_FLIGHT_CHUNKS: usize = GLOBAL_MAX_BUFFER / (2 * CHUNK_SIZE);
const SPARSE_BLOCK_SIZE: usize = 4096; // 4KB blocks for sparse detection (matches typical filesystem block size)

/// Operations sent to the writer thread for sparse-aware file writing.
/// See doc/adr/0005-sparse-file-preservation.md
#[derive(Debug)]
enum WriteOp {
	/// Non-zero data to write
	Data(Arc<Vec<u8>>),
	/// Number of bytes to seek past (creates a hole in sparse file)
	Hole(usize),
}

// Global memory usage counter
static GLOBAL_MEMORY_USAGE: AtomicUsize = AtomicUsize::new(0);

// Struct to hold context for a backup operation
pub struct BackupContext {
	pub existing_sets: ExistingSets,
	pub new_md5_store: Md5Store,
	pub stats: BackupStats,
}

impl BackupContext {
	pub fn new(
		backup_root: &Path,
		existing_sets: ExistingSets,
		session_id: &str,
		total_bytes: u64,
		size_calc_duration: Duration,
		initial_disk_space: Option<DiskSpace>,
	) -> Self {
		BackupContext {
			existing_sets,
			new_md5_store: Md5Store::new(backup_root, session_id),
			stats: BackupStats::new(
				backup_root,
				session_id,
				total_bytes,
				size_calc_duration,
				initial_disk_space,
			),
		}
	}

	pub fn md5_store_estimated_size(&self) -> u64 {
		self.new_md5_store.estimated_size()
	}

	pub fn save_md5_store(&self) -> io::Result<()> {
		self.new_md5_store.save()
	}

	/// Returns the path where the MD5 file will be saved.
	pub fn md5_file_path(&self) -> std::path::PathBuf {
		self.new_md5_store.md5_file_path()
	}

	pub fn save_stats(&self) -> io::Result<()> {
		self.stats.save()
	}

	pub fn print_stats_summary(&self) {
		self.stats.print_summary()
	}
}

/// Space kept free beyond what is about to be written, for directory
/// entries, filesystem metadata and block rounding.
const SPACE_HEADROOM: u64 = 64 * 1024 * 1024;

/// Free space on the backup disk.
/// For testing, set DHB_TEST_AVAILABLE_BYTES to pretend only that many bytes are free.
fn available_space(backup_root: &Path) -> io::Result<u64> {
	if let Ok(bytes) = std::env::var("DHB_TEST_AVAILABLE_BYTES")
		&& let Ok(bytes) = bytes.parse()
	{
		return Ok(bytes);
	}
	Ok(crate::disk_space::get_disk_space(backup_root)?.available)
}

/// Make room for `bytes` about to be written to the backup disk by deleting
/// old backup sets (weighted random, see set_manager) until there is enough
/// space. Never deletes the current set or the most recent complete one.
///
/// Fails if the data can't fit and there is nothing left to delete, rather
/// than carrying on to a confusing "no space left" error mid-write.
///
/// See doc/adr/0004-automatic-space-management-and-testing-strategy.md
pub fn ensure_space(
	bytes: u64,
	backup_root: &Path,
	current_backup_set: &Path,
	context: &mut BackupContext,
) -> io::Result<()> {
	use crate::backup_sets::set_manager;

	let wanted = bytes.saturating_add(SPACE_HEADROOM);
	loop {
		let available = available_space(backup_root)?;
		if available >= wanted {
			return Ok(());
		}

		context.stats.clear_progress_line();
		eprintln!(
			"⚠️ Low space on backup disk (need {} plus {} headroom, have {}), auto-deleting old backup...",
			bytesize::ByteSize(bytes),
			bytesize::ByteSize(SPACE_HEADROOM),
			bytesize::ByteSize(available)
		);

		let most_recent = context.existing_sets.most_recent().map(Path::to_path_buf);
		let mut exclude: Vec<&Path> = vec![current_backup_set];
		if let Some(prev) = &most_recent {
			exclude.push(prev.as_path());
		}
		let sets = set_manager::list_backup_sets(backup_root)?;
		let mut rng = rand::rng();
		let to_delete = set_manager::select_set_to_delete(&sets, &mut rng, 2.0, &exclude)?;

		let Some(set) = to_delete else {
			let kept = most_recent
				.as_deref()
				.and_then(Path::file_name)
				.map(|n| n.to_string_lossy().to_string())
				.unwrap_or_default();
			if available >= bytes {
				// Only the headroom is short; it may still fit
				eprintln!(
					"❌ Warning: No backup sets left to auto-delete (keeping most recent {}), continuing",
					kept
				);
				context.stats.update_progress_display();
				return Ok(());
			}
			return Err(io::Error::new(
				io::ErrorKind::StorageFull,
				format!(
					"Backup disk is full: need {}, have {}, and auto-delete has no backup sets left to delete (the most recent set {} is always kept)",
					bytesize::ByteSize(bytes),
					bytesize::ByteSize(available),
					kept
				),
			));
		};

		eprintln!("🗑️ Deleting backup set: {}", set.name);
		set_manager::delete_backup_set(&set.path)?;
		context.stats.add_deleted_set(set.name.clone());
		context.existing_sets.remove_set(&set.path);
		eprintln!("Deleted backup set {}", set.name);
		context.stats.update_progress_display();
	}
}

struct StreamPipelineArgs<'a> {
	src_path: &'a Path,
	dst_path: &'a Path,
	/// Path of the file at the same relative path in an existing set, with its hash
	existing_file: Option<(&'a Path, [u8; 16])>,
	/// Hash the file even if size and mtime match the existing copy
	full_hash: bool,
	/// Size of the source file, to size the queues to it
	file_size: u64,
	stats: &'a BackupStats,
}

pub fn copy_file_with_streaming(
	src_path: &Path,
	dst_path: &Path,
	rel_path: &Path,
	context: &mut BackupContext,
	config: &CopyConfig,
	current_backup_set: &Path,
) -> io::Result<bool> {
	let src_metadata = match src_path.metadata() {
		Ok(m) => m,
		Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
			// File vanished before we could copy it
			context.stats.add_vanished_file(src_path.to_path_buf());
			return Ok(false); // Indicate file was skipped (not hardlinked)
		}
		Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
			// File is inaccessible - propagate error to be handled by caller
			return Err(io::Error::new(
				io::ErrorKind::PermissionDenied,
				format!("Permission denied reading metadata: {}", src_path.display()),
			));
		}
		Err(e) => return Err(e),
	};
	let file_size = src_metadata.len();

	// Just-in-time space check. Unchanged files are hardlinked without
	// writing any data, so don't delete sets to make room for them.
	// Done before the lookup below as it may remove sets from the index.
	if config.options.auto_delete
		&& !get_matching_existing_file(rel_path, &src_metadata, &context.existing_sets).1
	{
		ensure_space(
			file_size,
			Path::new(config.backup_root),
			current_backup_set,
			context,
		)?;
	}

	let (existing_file, _) =
		get_matching_existing_file(rel_path, &src_metadata, &context.existing_sets);
	let existing_path = existing_file.as_ref().map(ExistingSetFile::full_path);

	let (outcome, src_hash) = stream_with_unified_pipeline(StreamPipelineArgs {
		src_path,
		dst_path,
		existing_file: existing_file
			.as_ref()
			.zip(existing_path.as_deref())
			.map(|(prev, path)| (path, prev.md5)),
		full_hash: config.options.full_hash,
		file_size,
		stats: &context.stats,
	})?;

	// If not hardlinked to the same path, look for the same content anywhere
	// in any existing set (moved/renamed files, or content seen before).
	// Skipped if the content was found but its inode is already full of links.
	let mut outcome = outcome;
	let mut moved_from: Option<ExistingSetFile> = None;
	if outcome == LinkOutcome::Copied
		&& let Some(found) = context.existing_sets.find_by_hash(&src_hash)
	{
		let found_full_path = found.full_path();
		if found_full_path.is_file() {
			// Remove the copied file and create hardlink instead
			fs::remove_file(dst_path)?;
			outcome = link_or_copy(&found_full_path, dst_path, &context.stats)?;
			if outcome == LinkOutcome::Hardlinked {
				moved_from = Some(found);
			}
		}
	}
	let hardlinked = outcome == LinkOutcome::Hardlinked;

	if hardlinked {
		// The inode is shared with existing sets, so this updates them too
		sync_hardlink_metadata(src_path, dst_path, &context.stats)?;
		if moved_from.is_some() {
			context.stats.add_file_hardlinked_moved(file_size);
		} else {
			context.stats.add_file_hardlinked(file_size);
		}
	} else {
		copy_file_metadata(src_path, dst_path, &context.stats)?;
		context.stats.add_file_copied(file_size);
	}

	// Clear progress line, print log, then update progress
	context.stats.clear_progress_line();
	if let Some(found) = &moved_from {
		eprintln!(
			"  Hardlinked: {} (same content as {}/{}, MD5: {})",
			dst_path.display(),
			found.set_name(),
			found.rel_path.display(),
			format_md5_hash(src_hash)
		);
	} else if outcome == LinkOutcome::LinkLimitReached {
		eprintln!(
			"  Copied: {} (existing copy has too many hardlinks, MD5: {})",
			dst_path.display(),
			format_md5_hash(src_hash)
		);
	} else if hardlinked && let Some(prev) = &existing_file {
		eprintln!(
			"  Hardlinked: {} (from {}, MD5: {})",
			dst_path.display(),
			prev.set_name(),
			format_md5_hash(src_hash)
		);
	} else if let Some(prev) = &existing_file {
		eprintln!(
			"  Copied: {} (MD5 changed: {} -> {}, compared with {})",
			dst_path.display(),
			format_md5_hash(prev.md5),
			format_md5_hash(src_hash),
			prev.set_name()
		);
	} else {
		eprintln!(
			"  Copied: {} (New, MD5: {})",
			dst_path.display(),
			format_md5_hash(src_hash)
		);
	}
	context.stats.update_progress_display();

	context.new_md5_store.add_hash(rel_path, src_hash);

	Ok(hardlinked)
}

// An existing copy of the file at the same relative path, from any set.
// Prefers a version whose size and mtime match the source so the MD5 can be
// skipped (returned with `true`); otherwise any version, to compare against
// after hashing.
fn get_matching_existing_file<'a>(
	rel_path: &Path,
	src_metadata: &fs::Metadata,
	existing_sets: &'a ExistingSets,
) -> (Option<ExistingSetFile<'a>>, bool) {
	let mut fallback = None;
	for prev in existing_sets.find_by_path(rel_path) {
		let Ok(prev_metadata) = prev.full_path().metadata() else {
			continue;
		};
		if !prev_metadata.is_file() {
			continue;
		}
		if prev_metadata.len() == src_metadata.len()
			&& files_match_by_mtime(src_metadata, &prev_metadata)
		{
			return (Some(prev), true);
		}
		fallback.get_or_insert(prev);
	}
	(fallback, false)
}

// Check if modification times match
fn files_match_by_mtime(
	src_metadata: &std::fs::Metadata,
	prev_metadata: &std::fs::Metadata,
) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let src_mtime = src_metadata.mtime();
		let src_mtime_nsec = src_metadata.mtime_nsec();
		let prev_mtime = prev_metadata.mtime();
		let prev_mtime_nsec = prev_metadata.mtime_nsec();

		src_mtime == prev_mtime && src_mtime_nsec == prev_mtime_nsec
	}

	#[cfg(windows)]
	{
		use std::os::windows::fs::MetadataExt;
		let src_mtime = src_metadata.last_write_time();
		let prev_mtime = prev_metadata.last_write_time();

		src_mtime == prev_mtime
	}
}

// Helper function to copy file metadata (timestamps, permissions)
// Note: Takes BackupStats to track vanished files
fn copy_file_metadata(src_path: &Path, dst_path: &Path, stats: &BackupStats) -> io::Result<()> {
	let src_metadata = match fs::metadata(src_path) {
		Ok(m) => m,
		Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
			// File vanished after copy - file was modified during backup
			stats.add_vanished_file(src_path.to_path_buf());
			return Ok(());
		}
		Err(e) => return Err(e),
	};

	// Copy file permissions
	#[cfg(unix)]
	{
		let permissions = src_metadata.permissions();
		fs::set_permissions(dst_path, permissions)?;
	}

	// Copy file timestamps
	let times = fs::FileTimes::new()
		.set_accessed(src_metadata.accessed()?)
		.set_modified(src_metadata.modified()?);
	fs::set_times(dst_path, times)?;

	Ok(())
}

// Bring a hardlinked file's metadata (permissions, timestamps) in line with
// the source, changing only what differs. The inode is shared with every
// set linked to it, so this deliberately updates those too.
fn sync_hardlink_metadata(src_path: &Path, dst_path: &Path, stats: &BackupStats) -> io::Result<()> {
	let src_metadata = match fs::metadata(src_path) {
		Ok(m) => m,
		Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
			stats.add_vanished_file(src_path.to_path_buf());
			return Ok(());
		}
		Err(e) => return Err(e),
	};
	let dst_metadata = fs::metadata(dst_path)?;

	#[cfg(unix)]
	if src_metadata.permissions() != dst_metadata.permissions() {
		fs::set_permissions(dst_path, src_metadata.permissions())?;
	}

	if !files_match_by_mtime(&src_metadata, &dst_metadata) {
		let times = fs::FileTimes::new()
			.set_accessed(src_metadata.accessed()?)
			.set_modified(src_metadata.modified()?);
		fs::set_times(dst_path, times)?;
	}

	Ok(())
}

// Helper function to format MD5 hash as a hex string
fn format_md5_hash(hash: [u8; 16]) -> String {
	hash.iter().fold(String::new(), |mut output, b| {
		let _ = write!(output, "{:02x}", b);
		output
	})
}

/// How a file ended up in the new backup set
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkOutcome {
	Hardlinked,
	Copied,
	/// Matching content exists but its inode can't take another link
	LinkLimitReached,
}

// Hardlink `dst` to the existing backed up file `existing`. If that inode has
// reached the filesystem's link limit (e.g. 65000 on ext4, easily hit by
// identical small files such as empty ones), copy it instead.
fn link_or_copy(existing: &Path, dst: &Path, stats: &BackupStats) -> io::Result<LinkOutcome> {
	link_or_copy_with(create_hardlink, existing, dst, stats)
}

fn link_or_copy_with(
	link: impl FnOnce(&Path, &Path) -> io::Result<()>,
	existing: &Path,
	dst: &Path,
	stats: &BackupStats,
) -> io::Result<LinkOutcome> {
	match link(existing, dst) {
		Ok(()) => Ok(LinkOutcome::Hardlinked),
		Err(e) if e.kind() == io::ErrorKind::TooManyLinks => {
			stats.add_file_link_limit_reached();
			fs::copy(existing, dst)?;
			Ok(LinkOutcome::LinkLimitReached)
		}
		Err(e) => Err(e),
	}
}

// Helper function to create a hardlink (or copy on non-Unix platforms)
fn create_hardlink(src: &Path, dst: &Path) -> io::Result<()> {
	#[cfg(unix)]
	{
		fs::hard_link(src, dst)
	}

	#[cfg(not(unix))]
	{
		fs::copy(src, dst)?;
		Ok(())
	}
}

/// How a source file's metadata differs from its copy in an existing set
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetadataChange {
	/// Same size and mtime
	None,
	Size,
	/// Same size, different mtime
	Mtime,
}

fn compare_metadata(
	src_path: &Path,
	prev_path: &Path,
	stats: &BackupStats,
) -> io::Result<MetadataChange> {
	let src_metadata = match src_path.metadata() {
		Ok(m) => m,
		Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
			// File vanished during hardlink check - track and return error
			stats.add_vanished_file(src_path.to_path_buf());
			return Err(io::Error::new(
				io::ErrorKind::NotFound,
				"Source file vanished",
			));
		}
		Err(ref e) if e.kind() == io::ErrorKind::PermissionDenied => {
			// File is inaccessible - propagate error to be handled by caller
			return Err(io::Error::new(
				io::ErrorKind::PermissionDenied,
				format!("Permission denied reading metadata: {}", src_path.display()),
			));
		}
		Err(e) => return Err(e),
	};
	let prev_metadata = prev_path.metadata()?;

	Ok(if src_metadata.len() != prev_metadata.len() {
		MetadataChange::Size
	} else if !files_match_by_mtime(&src_metadata, &prev_metadata) {
		MetadataChange::Mtime
	} else {
		MetadataChange::None
	})
}

// Unified streaming pipeline that reads the file once, computes MD5, and potentially copies
// Returns (outcome, src_hash)
fn stream_with_unified_pipeline(args: StreamPipelineArgs) -> io::Result<(LinkOutcome, [u8; 16])> {
	let StreamPipelineArgs {
		src_path,
		dst_path,
		existing_file,
		full_hash,
		file_size,
		stats,
	} = args;
	let prev_path = existing_file.map(|(path, _)| path);

	let change = match existing_file {
		Some((prev_p, _)) => Some(compare_metadata(src_path, prev_p, stats)?),
		None => None,
	};

	// See: https://github.com/timabell/disk-hog-backup/issues/58
	// Optimization: if size and mtime match, trust that the file is unchanged,
	// skip the MD5 and hardlink immediately. --full-hash turns this off.
	if !full_hash
		&& change == Some(MetadataChange::None)
		&& let Some((prev_p, prev_md5)) = existing_file
	{
		return Ok((link_or_copy(prev_p, dst_path, stats)?, prev_md5));
	}

	match change {
		None => stats.add_file_new(),
		Some(MetadataChange::Size) => stats.add_file_size_changed(),
		Some(MetadataChange::Mtime) => stats.add_file_mtime_changed(),
		Some(MetadataChange::None) => {} // only hashed because of --full-hash
	}
	// A different size means different content, so don't compare MD5
	let size_changed = change == Some(MetadataChange::Size);

	// Only set expected_md5 if size didn't change
	let expected_md5 = if !size_changed {
		existing_file.map(|(_, md5)| md5)
	} else {
		None
	};

	// Create bounded channels
	// Use Arc to share chunks between writer and hasher without cloning data
	// Channels carry Result to propagate I/O errors from threads
	// Writer receives WriteOp for sparse-aware writing, hasher receives raw chunks
	// Size the queues to the file: a bounded channel preallocates its
	// slots, and a small file should not pay for 16384 of them. The byte
	// budget in the reader remains the real limit for large files.
	let queue_chunks = (file_size as usize / CHUNK_SIZE + 2).min(MAX_QUEUE_CHUNKS);
	let (writer_tx, writer_rx) = bounded::<Result<WriteOp, io::Error>>(queue_chunks);
	let (hasher_tx, hasher_rx) = bounded::<Result<Arc<Vec<u8>>, io::Error>>(queue_chunks);
	let (md5_tx, md5_rx) = bounded::<Result<[u8; 16], io::Error>>(1);

	let global_memory = &GLOBAL_MEMORY_USAGE;
	let cancel_write = Arc::new(AtomicBool::new(false));

	// Start reader thread
	let src_path_clone = src_path.to_path_buf();
	let reader_stats = stats.clone();
	let reader_handle = thread::spawn(move || {
		reader_thread(
			&src_path_clone,
			writer_tx,
			hasher_tx,
			global_memory,
			&reader_stats,
		)
	});

	// Start hasher thread
	let hasher_stats = stats.clone();
	let hasher_handle =
		thread::spawn(move || hasher_thread(hasher_rx, md5_tx, global_memory, &hasher_stats));

	// Start writer thread
	let dst_path_clone = dst_path.to_path_buf();
	let writer_stats = stats.clone();
	let cancel_write_writer = Arc::clone(&cancel_write);
	let writer_handle = thread::spawn(move || {
		writer_thread(
			&dst_path_clone,
			writer_rx,
			cancel_write_writer,
			global_memory,
			&writer_stats,
		)
	});

	// Wait for reader to complete
	let reader_result = reader_handle
		.join()
		.unwrap_or_else(|_| Err(io::Error::other("Reader thread panicked")));

	// Wait for hasher to complete and get MD5
	let hasher_result = hasher_handle
		.join()
		.unwrap_or_else(|_| Err(io::Error::other("Hasher thread panicked")));

	// Receive computed MD5 from channel (hasher already sent it)
	let md5_result = md5_rx
		.recv()
		.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "MD5 channel closed"))
		.and_then(|md5| md5);

	let (src_hash, computed_md5) = match reader_result
		.and(hasher_result)
		.and_then(|src_hash| md5_result.map(|computed_md5| (src_hash, computed_md5)))
	{
		Ok(hashes) => hashes,
		Err(e) => {
			// The source couldn't be read (e.g. permission denied). Wait for the
			// writer to stop, then remove the partial copy so it isn't mistaken
			// for a backed up file.
			let _ = writer_handle.join();
			match fs::remove_file(dst_path) {
				Ok(()) => {}
				Err(ref remove_err) if remove_err.kind() == io::ErrorKind::NotFound => {}
				Err(remove_err) => return Err(remove_err),
			}
			return Err(e);
		}
	};

	// Compare with expected MD5 and decide on cancellation
	let files_match = expected_md5 == Some(computed_md5);

	if files_match {
		// Signal writer to cancel remaining buffered writes
		cancel_write.store(true, Ordering::SeqCst);
	} else if expected_md5.is_some() {
		// Had a previous file but hash changed (and size was same)
		stats.add_file_hash_changed();
	}

	// Wait for writer to finish
	writer_handle
		.join()
		.unwrap_or_else(|_| Err(io::Error::other("Writer thread panicked")))?;

	// If files match, create a hardlink instead of keeping the written copy
	if files_match && let Some(prev) = prev_path {
		// Remove the destination file that was created
		if dst_path.exists() {
			fs::remove_file(dst_path)?;
		}
		// Create a hardlink instead
		return Ok((link_or_copy(prev, dst_path, stats)?, src_hash));
	}

	Ok((LinkOutcome::Copied, src_hash))
}

/// Check if a block is all zeros (for sparse file detection)
fn is_zero_block(block: &[u8]) -> bool {
	block.iter().all(|&b| b == 0)
}

/// Convert a chunk into WriteOp messages, coalescing contiguous regions.
/// Scans the chunk in SPARSE_BLOCK_SIZE blocks and emits Data for non-zero
/// regions and Hole for zero regions.
fn chunk_to_write_ops(chunk: &[u8]) -> Vec<WriteOp> {
	let mut ops = Vec::new();
	let mut offset = 0;

	while offset < chunk.len() {
		let remaining = chunk.len() - offset;
		let block_size = remaining.min(SPARSE_BLOCK_SIZE);
		let block = &chunk[offset..offset + block_size];

		if is_zero_block(block) {
			// Start of zero region - find how far it extends
			let hole_start = offset;
			offset += block_size;
			while offset < chunk.len() {
				let remaining = chunk.len() - offset;
				let block_size = remaining.min(SPARSE_BLOCK_SIZE);
				let block = &chunk[offset..offset + block_size];
				if is_zero_block(block) {
					offset += block_size;
				} else {
					break;
				}
			}
			ops.push(WriteOp::Hole(offset - hole_start));
		} else {
			// Start of data region - find how far it extends
			let data_start = offset;
			offset += block_size;
			while offset < chunk.len() {
				let remaining = chunk.len() - offset;
				let block_size = remaining.min(SPARSE_BLOCK_SIZE);
				let block = &chunk[offset..offset + block_size];
				if !is_zero_block(block) {
					offset += block_size;
				} else {
					break;
				}
			}
			ops.push(WriteOp::Data(Arc::new(chunk[data_start..offset].to_vec())));
		}
	}

	ops
}

// Reader thread: reads source file in chunks and sends to both writer and hasher
fn reader_thread(
	src_path: &Path,
	writer_tx: Sender<Result<WriteOp, io::Error>>,
	hasher_tx: Sender<Result<Arc<Vec<u8>>, io::Error>>,
	global_memory: &AtomicUsize,
	stats: &BackupStats,
) -> io::Result<()> {
	let mut file = match File::open(src_path) {
		Ok(f) => f,
		Err(e) => {
			// Track vanished files, send other errors to channels
			if e.kind() == io::ErrorKind::NotFound {
				stats.add_vanished_file(src_path.to_path_buf());
			} else {
				// Send non-NotFound error to both channels
				// Recreate error because io::Error doesn't implement Clone
				let kind = e.kind();
				let msg = e.to_string();
				let _ = writer_tx.send(Err(io::Error::new(kind, msg.clone())));
				let _ = hasher_tx.send(Err(io::Error::new(kind, msg)));
			}
			return Ok(()); // Exit thread gracefully
		}
	};
	let mut buffer = vec![0; CHUNK_SIZE];

	loop {
		// 1. Time read I/O
		let start = std::time::Instant::now();
		let bytes_read = match file.read(&mut buffer) {
			Ok(n) => n,
			Err(e) => {
				// Send error to both channels and exit thread
				// Recreate error because io::Error doesn't implement Clone
				let kind = e.kind();
				let msg = e.to_string();
				let _ = writer_tx.send(Err(io::Error::new(kind, msg.clone())));
				let _ = hasher_tx.send(Err(io::Error::new(kind, msg)));
				return Ok(()); // Exit thread gracefully
			}
		};
		stats.add_reader_io_time(start.elapsed().as_nanos() as u64);

		if bytes_read == 0 {
			break; // EOF
		}

		// Track source bytes read
		stats.add_source_read(bytes_read as u64);

		// Create a chunk wrapped in Arc for the hasher (needs full data for MD5)
		let chunk = Arc::new(buffer[..bytes_read].to_vec());

		// 2. Time memory throttle (if any)
		let throttle_start = std::time::Instant::now();
		let mut throttled = false;
		while global_memory.load(Ordering::SeqCst) + 2 * bytes_read > GLOBAL_MAX_BUFFER {
			throttled = true;
			thread::sleep(Duration::from_millis(10));
		}
		if throttled {
			let throttle_time = throttle_start.elapsed().as_nanos() as u64;
			stats.add_memory_throttle_time(throttle_time);
			stats.inc_memory_throttle_count();
		}

		// Update global memory usage: counted twice, once for the writer's
		// copy of the data and once for the hasher's chunk. The writer and
		// the hasher each decrement it as they consume their copy, so the
		// budget bounds the total queued memory whichever of them lags.
		global_memory.fetch_add(2 * bytes_read, Ordering::SeqCst);

		// 3. Sample queue depths before send
		stats.sample_writer_queue_depth(writer_tx.len() as u64);
		stats.sample_hasher_queue_depth(hasher_tx.len() as u64);

		// 4. Convert chunk to sparse-aware WriteOps and send to writer
		let start = std::time::Instant::now();
		let write_ops = chunk_to_write_ops(&chunk);
		for op in write_ops {
			if writer_tx.send(Ok(op)).is_err() {
				// Writer closed (likely due to error) - stop reading gracefully
				// Writer's error will propagate through its join
				return Ok(());
			}
		}
		stats.add_reader_send_writer_time(start.elapsed().as_nanos() as u64);

		// 5. Time send to hasher channel (gets full chunk for correct MD5)
		let start = std::time::Instant::now();
		if hasher_tx.send(Ok(chunk)).is_err() {
			// Hasher closed (likely due to error from reader) - stop reading gracefully
			// Hasher's error will propagate through its join
			return Ok(());
		}
		stats.add_reader_send_hasher_time(start.elapsed().as_nanos() as u64);
	}

	Ok(())
}

// Hasher thread: receives chunks and computes MD5
fn hasher_thread(
	data_rx: Receiver<Result<Arc<Vec<u8>>, io::Error>>,
	md5_tx: Sender<Result<[u8; 16], io::Error>>,
	global_memory: &AtomicUsize,
	stats: &BackupStats,
) -> io::Result<[u8; 16]> {
	let mut context = Context::new();

	// Track receive time by iterating manually
	let mut recv_start = std::time::Instant::now();

	for result in data_rx {
		// 1. Time blocked on receive
		stats.add_hasher_recv_time(recv_start.elapsed().as_nanos() as u64);

		// Handle errors from reader
		let chunk = match result {
			Ok(chunk) => chunk,
			Err(e) => {
				// Propagate error to MD5 channel and return from thread
				// Recreate error because io::Error doesn't implement Clone
				let kind = e.kind();
				let msg = e.to_string();
				let _ = md5_tx.send(Err(io::Error::new(kind, msg.clone())));
				return Err(io::Error::new(kind, msg));
			}
		};

		stats.add_hashed(chunk.len() as u64);

		// 2. Time MD5 hashing
		let start = std::time::Instant::now();
		context.consume(&*chunk);
		// Release this chunk's share of the global memory budget
		global_memory.fetch_sub(chunk.len(), Ordering::SeqCst);
		stats.add_hasher_hash_time(start.elapsed().as_nanos() as u64);

		// Reset for next iteration
		recv_start = std::time::Instant::now();
	}

	let digest = context.finalize();

	md5_tx
		.send(Ok(digest.0))
		.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "MD5 channel closed"))?;

	Ok(digest.0)
}

// Writer thread: receives WriteOps and writes them to destination (sparse-aware)
fn writer_thread(
	dst_path: &Path,
	data_rx: Receiver<Result<WriteOp, io::Error>>,
	cancel_write: Arc<AtomicBool>,
	global_memory: &AtomicUsize,
	stats: &BackupStats,
) -> io::Result<()> {
	let mut file = File::create(dst_path)?;
	let mut file_position: u64 = 0; // Track logical file position for set_len
	let mut cancelled = false;

	// Track receive time by iterating manually
	let mut recv_start = std::time::Instant::now();

	for result in data_rx {
		// 1. Time blocked on receive
		stats.add_writer_recv_time(recv_start.elapsed().as_nanos() as u64);

		// Handle errors from reader
		let op = match result {
			Ok(op) => op,
			Err(e) => {
				// Error from reader - propagate
				return Err(e);
			}
		};

		// Get size for memory accounting (needed whether cancelled or not)
		let op_size = match &op {
			WriteOp::Data(chunk) => chunk.len(),
			WriteOp::Hole(size) => *size,
		};

		// Check cancellation flag (but continue draining for memory accounting)
		if cancel_write.load(Ordering::SeqCst) {
			cancelled = true;
		}

		if cancelled {
			// Just decrement memory, don't write
			global_memory.fetch_sub(op_size, Ordering::SeqCst);
			recv_start = std::time::Instant::now();
			continue;
		}

		// 2. Handle WriteOp (time I/O)
		let start = std::time::Instant::now();
		match op {
			WriteOp::Data(chunk) => {
				file.write_all(&chunk)?;
				let chunk_len = chunk.len();
				file_position += chunk_len as u64;
				stats.add_writer_io_time(start.elapsed().as_nanos() as u64);
				stats.add_target_written(chunk_len as u64);
				global_memory.fetch_sub(chunk_len, Ordering::SeqCst);
			}
			WriteOp::Hole(size) => {
				file.seek(SeekFrom::Current(size as i64))?;
				file_position += size as u64;
				stats.add_writer_io_time(start.elapsed().as_nanos() as u64);
				stats.add_hole_bytes(size as u64);
				global_memory.fetch_sub(size, Ordering::SeqCst);
			}
		}

		// Reset for next iteration
		recv_start = std::time::Instant::now();
	}

	if cancelled {
		// Clean up cancelled file
		drop(file);
		if dst_path.exists() {
			fs::remove_file(dst_path)?;
		}
		return Ok(());
	}

	// Set final file length to handle trailing holes
	// (seeking past end of file doesn't set the file size until we write or set_len)
	file.set_len(file_position)?;

	Ok(())
}

#[cfg(test)]
mod link_or_copy_tests {
	use super::*;
	use tempfile::tempdir;

	fn stats_for(dir: &Path) -> BackupStats {
		BackupStats::new(&dir.join("set"), "set", 0, Duration::ZERO, None)
	}

	#[test]
	fn copies_when_link_limit_reached() {
		let dir = tempdir().unwrap();
		let existing = dir.path().join("existing");
		let dst = dir.path().join("dst");
		fs::write(&existing, "content").unwrap();
		let stats = stats_for(dir.path());

		let too_many_links = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::TooManyLinks));
		let outcome = link_or_copy_with(too_many_links, &existing, &dst, &stats).unwrap();

		assert_eq!(outcome, LinkOutcome::LinkLimitReached);
		assert_eq!(fs::read_to_string(&dst).unwrap(), "content");
	}

	#[test]
	fn memory_accounting_balances_after_copy() {
		// The reader counts each chunk twice against GLOBAL_MAX_BUFFER
		// (writer copy + hasher chunk) and each consumer releases its
		// share. If a release is lost the counter leaks towards the
		// budget and later readers stall in the throttle loop, so a
		// multi-chunk copy must return the counter to its start value.
		let dir = tempdir().unwrap();
		let src = dir.path().join("src");
		let dst = dir.path().join("dst");
		let data: Vec<u8> = (0..4 * CHUNK_SIZE + 123).map(|i| (i % 251) as u8).collect();
		fs::write(&src, &data).unwrap();
		let stats = stats_for(dir.path());

		let before = GLOBAL_MEMORY_USAGE.load(Ordering::SeqCst);
		let (outcome, _hash) = stream_with_unified_pipeline(StreamPipelineArgs {
			src_path: &src,
			dst_path: &dst,
			existing_file: None,
			full_hash: false,
			file_size: data.len() as u64,
			stats: &stats,
		})
		.unwrap();
		assert_eq!(outcome, LinkOutcome::Copied);
		assert_eq!(fs::read(&dst).unwrap(), data);

		// The counter is a shared static; poll briefly in case another
		// test is mid-copy, but a leak would never drain.
		let deadline = std::time::Instant::now() + Duration::from_secs(5);
		while GLOBAL_MEMORY_USAGE.load(Ordering::SeqCst) != before
			&& std::time::Instant::now() < deadline
		{
			thread::sleep(Duration::from_millis(10));
		}
		assert_eq!(GLOBAL_MEMORY_USAGE.load(Ordering::SeqCst), before);
	}

	#[test]
	fn other_link_errors_still_fail() {
		let dir = tempdir().unwrap();
		let stats = stats_for(dir.path());

		let denied = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
		let result =
			link_or_copy_with(denied, &dir.path().join("a"), &dir.path().join("b"), &stats);

		assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
	}
}
