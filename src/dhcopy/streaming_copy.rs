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
use crate::report::counters::{Counters, FileCase, Op};

const CHUNK_SIZE: usize = 256 * 1024; // 256KB per chunk
const MAX_QUEUE_CHUNKS: usize = 32; // Limit read-ahead to 32 chunks per file
const GLOBAL_MAX_BUFFER: usize = 4 * 1024 * 1024 * 1024; // 4GB across all files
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
		initial_disk_space: Option<DiskSpace>,
	) -> Self {
		BackupContext {
			existing_sets,
			new_md5_store: Md5Store::new(backup_root, session_id),
			stats: BackupStats::new(backup_root, session_id, initial_disk_space),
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
		let available = context
			.stats
			.counters()
			.time(Op::DstMeta, || available_space(backup_root))?;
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
		let to_delete = context.stats.counters().time(Op::AutoDelete, || {
			let sets = set_manager::list_backup_sets(backup_root)?;
			let mut rng = rand::rng();
			set_manager::select_set_to_delete(&sets, &mut rng, 2.0, &exclude)
		})?;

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
		context
			.stats
			.counters()
			.time(Op::AutoDelete, || set_manager::delete_backup_set(&set.path))?;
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
	let counters = context.stats.counters();
	let src_metadata = match counters.time(Op::SrcMeta, || src_path.metadata()) {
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
		&& !get_matching_existing_file(rel_path, &src_metadata, &context.existing_sets, counters).1
	{
		ensure_space(
			file_size,
			Path::new(config.backup_root),
			current_backup_set,
			context,
		)?;
	}

	let (existing_file, unchanged) = get_matching_existing_file(
		rel_path,
		&src_metadata,
		&context.existing_sets,
		context.stats.counters(),
	);
	let existing_path = existing_file.as_ref().map(ExistingSetFile::full_path);

	let (outcome, src_hash, written) = stream_with_unified_pipeline(StreamPipelineArgs {
		src_path,
		dst_path,
		existing_file: existing_file
			.as_ref()
			.zip(existing_path.as_deref())
			.map(|(prev, path)| (path, prev.md5)),
		full_hash: config.options.full_hash,
		stats: &context.stats,
	})?;

	// If not hardlinked to the same path, look for the same content anywhere
	// in any existing set (moved/renamed files, or content seen before).
	// Skipped if the content was found but its inode is already full of links.
	let counters = context.stats.counters();
	let mut outcome = outcome;
	let mut moved_from: Option<ExistingSetFile> = None;
	if outcome == LinkOutcome::Copied
		&& let Some(found) = context.existing_sets.find_by_hash(&src_hash)
	{
		let found_full_path = found.full_path();
		if counters.time(Op::DstMeta, || found_full_path.is_file()) {
			// Remove the copied file and create hardlink instead
			counters.time(Op::DstMeta, || fs::remove_file(dst_path))?;
			written.wasted(counters);
			outcome = link_or_copy(&found_full_path, dst_path, &context.stats)?;
			if outcome == LinkOutcome::Hardlinked {
				moved_from = Some(found);
			}
		}
	}
	let hardlinked = outcome == LinkOutcome::Hardlinked;

	let case = if unchanged && !config.options.full_hash {
		FileCase::Unchanged
	} else if let Some(found) = &moved_from {
		if found.rel_path == rel_path {
			FileCase::Reverted
		} else {
			FileCase::Moved
		}
	} else if let Some(prev) = existing_file.as_ref().filter(|prev| prev.md5 == src_hash) {
		if prev.md5 == newest_hash_at(&context.existing_sets, rel_path).unwrap_or(prev.md5) {
			if unchanged {
				FileCase::Unchanged
			} else {
				FileCase::Touched
			}
		} else {
			FileCase::Reverted
		}
	} else if existing_file.is_some() {
		FileCase::Changed
	} else {
		FileCase::New
	};
	counters.add_file_case(case, file_size);
	if outcome == LinkOutcome::LinkLimitReached {
		counters.add_link_cap_copy(file_size);
	}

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

/// The content of the newest copy at this path, in any set
fn newest_hash_at(existing_sets: &ExistingSets, rel_path: &Path) -> Option<[u8; 16]> {
	existing_sets.find_by_path(rel_path).next().map(|f| f.md5)
}

// An existing copy of the file at the same relative path, from any set.
// Prefers a version whose size and mtime match the source so the MD5 can be
// skipped (returned with `true`); otherwise any version, to compare against
// after hashing.
fn get_matching_existing_file<'a>(
	rel_path: &Path,
	src_metadata: &fs::Metadata,
	existing_sets: &'a ExistingSets,
	counters: &Counters,
) -> (Option<ExistingSetFile<'a>>, bool) {
	let mut fallback = None;
	for prev in existing_sets.find_by_path(rel_path) {
		let Ok(prev_metadata) = counters.time(Op::DstMeta, || prev.full_path().metadata()) else {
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
	let counters = stats.counters();
	let src_metadata = match counters.time(Op::SrcMeta, || fs::metadata(src_path)) {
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
		counters.time(Op::DstMeta, || fs::set_permissions(dst_path, permissions))?;
	}

	// Copy file timestamps
	let times = fs::FileTimes::new()
		.set_accessed(src_metadata.accessed()?)
		.set_modified(src_metadata.modified()?);
	counters.time(Op::DstMeta, || fs::set_times(dst_path, times))?;

	Ok(())
}

// Bring a hardlinked file's metadata (permissions, timestamps) in line with
// the source, changing only what differs. The inode is shared with every
// set linked to it, so this deliberately updates those too.
fn sync_hardlink_metadata(src_path: &Path, dst_path: &Path, stats: &BackupStats) -> io::Result<()> {
	let counters = stats.counters();
	let src_metadata = match counters.time(Op::SrcMeta, || fs::metadata(src_path)) {
		Ok(m) => m,
		Err(ref e) if e.kind() == io::ErrorKind::NotFound => {
			stats.add_vanished_file(src_path.to_path_buf());
			return Ok(());
		}
		Err(e) => return Err(e),
	};
	let dst_metadata = counters.time(Op::DstMeta, || fs::metadata(dst_path))?;

	#[cfg(unix)]
	if src_metadata.permissions() != dst_metadata.permissions() {
		counters.time(Op::DstMeta, || {
			fs::set_permissions(dst_path, src_metadata.permissions())
		})?;
	}

	if !files_match_by_mtime(&src_metadata, &dst_metadata) {
		let times = fs::FileTimes::new()
			.set_accessed(src_metadata.accessed()?)
			.set_modified(src_metadata.modified()?);
		counters.time(Op::DstMeta, || fs::set_times(dst_path, times))?;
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
	let counters = stats.counters();
	match counters.time(Op::DstMeta, || link(existing, dst)) {
		Ok(()) => Ok(LinkOutcome::Hardlinked),
		Err(e) if e.kind() == io::ErrorKind::TooManyLinks => {
			stats.add_file_link_limit_reached();
			let start = std::time::Instant::now();
			let bytes = fs::copy(existing, dst)?;
			counters.record(Op::Write, start.elapsed(), bytes);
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
	let counters = stats.counters();
	let src_metadata = match counters.time(Op::SrcMeta, || src_path.metadata()) {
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
	let prev_metadata = counters.time(Op::DstMeta, || prev_path.metadata())?;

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
fn stream_with_unified_pipeline(
	args: StreamPipelineArgs,
) -> io::Result<(LinkOutcome, [u8; 16], Written)> {
	let StreamPipelineArgs {
		src_path,
		dst_path,
		existing_file,
		full_hash,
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
		return Ok((
			link_or_copy(prev_p, dst_path, stats)?,
			prev_md5,
			Written::default(),
		));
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
	let (writer_tx, writer_rx) = bounded::<Result<WriteOp, io::Error>>(MAX_QUEUE_CHUNKS);
	let (hasher_tx, hasher_rx) = bounded::<Result<Arc<Vec<u8>>, io::Error>>(MAX_QUEUE_CHUNKS);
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
	let hasher_handle = thread::spawn(move || hasher_thread(hasher_rx, md5_tx, &hasher_stats));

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
	}

	// Wait for writer to finish
	let written = writer_handle
		.join()
		.unwrap_or_else(|_| Err(io::Error::other("Writer thread panicked")))?;

	// If files match, create a hardlink instead of keeping the written copy
	if files_match && let Some(prev) = prev_path {
		let counters = stats.counters();
		// Remove the destination file that was created
		if counters.time(Op::DstMeta, || dst_path.exists()) {
			counters.time(Op::DstMeta, || fs::remove_file(dst_path))?;
		}
		written.wasted(counters);
		// Create a hardlink instead
		return Ok((
			link_or_copy(prev, dst_path, stats)?,
			src_hash,
			Written::default(),
		));
	}

	Ok((LinkOutcome::Copied, src_hash, written))
}

/// Writes to one destination file, counted under `Write` as they happen and
/// moved to `Waste` if the copy is then replaced by a link
#[derive(Debug, Default, Clone, Copy)]
struct Written {
	calls: u64,
	nanos: u64,
	bytes: u64,
}

impl Written {
	fn add(&mut self, counters: &Counters, elapsed: Duration, bytes: u64) {
		counters.record(Op::Write, elapsed, bytes);
		self.calls += 1;
		self.nanos += elapsed.as_nanos() as u64;
		self.bytes += bytes;
	}

	/// The copy these writes made was thrown away
	fn wasted(self, counters: &Counters) {
		counters.move_writes_to_waste(self.calls, self.nanos, self.bytes);
	}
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
	let counters = stats.counters();
	let mut file = match counters.time(Op::SrcMeta, || File::open(src_path)) {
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
		counters.record(Op::Read, start.elapsed(), bytes_read as u64);

		if bytes_read == 0 {
			break; // EOF
		}

		// Create a chunk wrapped in Arc for the hasher (needs full data for MD5)
		let chunk = Arc::new(buffer[..bytes_read].to_vec());

		// Memory throttle (if any)
		while global_memory.load(Ordering::SeqCst) + bytes_read > GLOBAL_MAX_BUFFER {
			thread::sleep(Duration::from_millis(10));
		}

		// Update global memory usage (counts once, will be decremented by writer)
		global_memory.fetch_add(bytes_read, Ordering::SeqCst);

		// Convert chunk to sparse-aware WriteOps and send to writer
		let write_ops = chunk_to_write_ops(&chunk);
		for op in write_ops {
			if writer_tx.send(Ok(op)).is_err() {
				// Writer closed (likely due to error) - stop reading gracefully
				// Writer's error will propagate through its join
				return Ok(());
			}
		}

		// Send to hasher channel (gets full chunk for correct MD5)
		if hasher_tx.send(Ok(chunk)).is_err() {
			// Hasher closed (likely due to error from reader) - stop reading gracefully
			// Hasher's error will propagate through its join
			return Ok(());
		}
	}

	Ok(())
}

// Hasher thread: receives chunks and computes MD5
fn hasher_thread(
	data_rx: Receiver<Result<Arc<Vec<u8>>, io::Error>>,
	md5_tx: Sender<Result<[u8; 16], io::Error>>,
	stats: &BackupStats,
) -> io::Result<[u8; 16]> {
	let mut context = Context::new();

	for result in data_rx {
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

		let start = std::time::Instant::now();
		context.consume(&*chunk);
		stats
			.counters()
			.record(Op::Hash, start.elapsed(), chunk.len() as u64);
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
) -> io::Result<Written> {
	let counters = stats.counters();
	let mut file = counters.time(Op::DstMeta, || File::create(dst_path))?;
	let mut file_position: u64 = 0; // Track logical file position for set_len
	let mut cancelled = false;
	let mut written = Written::default();

	for result in data_rx {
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
			continue;
		}

		match op {
			WriteOp::Data(chunk) => {
				let start = std::time::Instant::now();
				file.write_all(&chunk)?;
				let chunk_len = chunk.len();
				written.add(counters, start.elapsed(), chunk_len as u64);
				file_position += chunk_len as u64;
				global_memory.fetch_sub(chunk_len, Ordering::SeqCst);
			}
			WriteOp::Hole(size) => {
				file.seek(SeekFrom::Current(size as i64))?;
				file_position += size as u64;
				stats.add_hole_bytes(size as u64);
				global_memory.fetch_sub(size, Ordering::SeqCst);
			}
		}
	}

	if cancelled {
		// Clean up cancelled file
		counters.time(Op::DstMeta, || drop(file));
		if counters.time(Op::DstMeta, || dst_path.exists()) {
			counters.time(Op::DstMeta, || fs::remove_file(dst_path))?;
		}
		return Ok(written);
	}

	// Set final file length to handle trailing holes
	// (seeking past end of file doesn't set the file size until we write or set_len)
	counters.time(Op::DstMeta, || file.set_len(file_position))?;
	counters.time(Op::DstMeta, || drop(file));

	Ok(written)
}

#[cfg(test)]
mod link_or_copy_tests {
	use super::*;
	use tempfile::tempdir;

	fn stats_for(dir: &Path) -> BackupStats {
		BackupStats::new(&dir.join("set"), "set", None)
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
	fn other_link_errors_still_fail() {
		let dir = tempdir().unwrap();
		let stats = stats_for(dir.path());

		let denied = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
		let result =
			link_or_copy_with(denied, &dir.path().join("a"), &dir.path().join("b"), &stats);

		assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
	}
}
