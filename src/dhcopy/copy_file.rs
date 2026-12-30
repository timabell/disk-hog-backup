//! Backing up one file (ADR-006): on one thread, reading the source once.
//!
//! - Unchanged files (same size and mtime as the newest earlier copy) are
//!   linked without being read.
//! - Files up to the memory limit are read into memory and hashed, then
//!   linked if the content already exists, or written from memory.
//! - Larger files are read, hashed and written in one pass, and the copy is
//!   replaced by a link afterwards if the content turns out to exist already
//!   (a wasted write, counted in the design report).
//!
//! Content is matched against every earlier set and against files already
//! backed up in this run.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::backup_sets::backup_stats::{BackupStats, CurrentFile};
use crate::backup_sets::existing_sets::{ExistingSetFile, ExistingSets};
use crate::backup_sets::md5_store::Md5Store;
use crate::dhcopy::copy_folder::CopyConfig;
use crate::dhcopy::flush::Flusher;
use crate::disk_space::DiskSpace;
use crate::output::{FileRecord, Log, Outcome};
use crate::report::counters::{Counters, FileCase, Op};

/// Read size for files over the memory limit
const CHUNK_SIZE: usize = 1024 * 1024;
/// Zero blocks of this size are left as holes (matches typical filesystem
/// block size). See doc/adr/0005-sparse-file-preservation.md
const SPARSE_BLOCK_SIZE: usize = 4096;

// Struct to hold context for a backup operation
pub struct BackupContext {
	pub existing_sets: ExistingSets,
	pub new_md5_store: Md5Store,
	pub stats: BackupStats,
	/// Where to log each file and anything else worth a line
	pub log: Log,
	/// Files already backed up in this run, by content, as paths relative
	/// to the new set, to link duplicates to
	this_run: HashMap<[u8; 16], PathBuf>,
	/// Reused for reading files into memory
	buffer: Vec<u8>,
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
			log: Log::direct(),
			this_run: HashMap::new(),
			buffer: Vec::new(),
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

		context.log.message(format!(
			"⚠️ Low space on backup disk (need {} plus {} headroom, have {}), auto-deleting old backup...",
			bytesize::ByteSize(bytes),
			bytesize::ByteSize(SPACE_HEADROOM),
			bytesize::ByteSize(available)
		));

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
				context.log.message(format!(
					"❌ Warning: No backup sets left to auto-delete (keeping most recent {}), continuing",
					kept
				));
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

		context
			.log
			.message(format!("🗑️ Deleting backup set: {}", set.name));
		context
			.stats
			.counters()
			.time(Op::AutoDelete, || set_manager::delete_backup_set(&set.path))?;
		context.stats.add_deleted_set(set.name.clone());
		context.existing_sets.remove_set(&set.path);
		context
			.log
			.message(format!("Deleted backup set {}", set.name));
	}
}

/// An existing copy to link a new file to
struct LinkTarget<'a> {
	path: PathBuf,
	/// Where it came from, for the log
	description: String,
	/// The copy's metadata, if already looked up
	metadata: Option<&'a fs::Metadata>,
	/// When to link only if the copy's mtime and permissions already match
	/// the source
	needs_same_metadata: SameMetadata,
}

/// A copy at another path may belong to a file that's still in the source,
/// and the two share metadata once linked. Changing it for this file would
/// make that one look changed next time, and then this one, and so on. So
/// such a copy is only linked to if its metadata already matches.
enum SameMetadata {
	/// Needed if another file backed up in this run is linked to the same
	/// copy (e.g. two identical files, one of them since touched)
	IfLinkedInThisRun,
	/// A duplicate within this run: the other file is in the source
	Needed,
	/// Needed if the source still has a file at this path (copied rather
	/// than moved)
	IfSourceHas(PathBuf),
}

/// How a file ended up in the new set
enum Placed {
	Linked {
		description: String,
	},
	Copied,
	/// Matching content exists but its inode can't take another link
	LinkCapCopied,
}

/// Back up one regular file. `src_metadata` is the source file's metadata,
/// already looked up by the caller and reused here rather than looked up
/// again (ADR-006, Stat once).
pub fn copy_file(
	src_path: &Path,
	src_metadata: &fs::Metadata,
	dst_path: &Path,
	rel_path: &Path,
	context: &mut BackupContext,
	config: &CopyConfig,
	current_backup_set: &Path,
) -> io::Result<()> {
	let started = Instant::now();
	let file_size = src_metadata.len();
	context.stats.set_current_file(Some(CurrentFile {
		path: rel_path.to_path_buf(),
		size: file_size,
		read_at_start: context.stats.counters().bytes(Op::Read),
	}));

	let (mut existing_file, mut unchanged) = get_matching_existing_file(
		rel_path,
		src_metadata,
		&context.existing_sets,
		context.stats.counters(),
	);

	// Just-in-time space check. Unchanged files are hardlinked without
	// writing any data, so don't delete sets to make room for them.
	// Deleting sets removes them from the index, so look again after.
	if config.options.auto_delete && !unchanged {
		ensure_space(
			file_size,
			Path::new(config.backup_root),
			current_backup_set,
			context,
		)?;
		(existing_file, unchanged) = get_matching_existing_file(
			rel_path,
			src_metadata,
			&context.existing_sets,
			context.stats.counters(),
		);
	}

	// Unchanged: link without reading. Why trusting size and mtime is safe
	// enough: doc/adr/0008-trust-size-and-mtime.md, from
	// https://github.com/timabell/disk-hog-backup/issues/58
	if unchanged
		&& !config.options.full_hash
		&& let Some((prev, prev_metadata)) = &existing_file
	{
		let hash = prev.md5;
		let outcome = link_or_copy(&prev.full_path(), dst_path, &context.stats)?;
		let placed = match outcome {
			LinkOutcome::Hardlinked => {
				sync_hardlink_metadata(
					src_metadata,
					dst_path,
					Some(prev_metadata),
					&context.stats,
				)?;
				Placed::Linked {
					description: format!("from {}", prev.set_name()),
				}
			}
			LinkOutcome::LinkLimitReached => {
				copy_file_metadata(src_metadata, dst_path, &context.stats)?;
				Placed::LinkCapCopied
			}
		};
		finish_file(
			context,
			FileCase::Unchanged,
			&placed,
			FinishedFile {
				rel_path,
				started,
				size: file_size,
				hash,
				detail: None,
			},
		);
		return Ok(());
	}

	let memory_limit = config.options.memory_limit;
	context
		.stats
		.counters()
		.add_hashed_file_size(file_size, memory_limit);

	// Small files: read and hash, then decide
	let (hash, written) = if file_size <= memory_limit {
		let mut buffer = std::mem::take(&mut context.buffer);
		let read = read_into_memory(src_path, &mut buffer, &context.stats);
		let result = match read {
			Ok(true) => {
				let mut hasher = Hasher::new();
				hasher.update(&buffer, context.stats.counters());
				Some((hasher.finish(), None))
			}
			Ok(false) => None, // vanished
			Err(e) => {
				context.buffer = buffer;
				return Err(e);
			}
		};
		context.buffer = buffer;
		match result {
			Some(r) => r,
			None => return Ok(()),
		}
	} else {
		// Large files: read, hash and write in one pass
		match stream_copy(src_path, dst_path, config, &context.stats)? {
			Some((hash, written)) => (hash, Some(written)),
			None => return Ok(()), // vanished
		}
	};

	let (case, targets) = link_targets(
		rel_path,
		hash,
		unchanged,
		existing_file.as_ref(),
		&context.existing_sets,
		&context.this_run,
		Roots {
			source: source_root(src_path, rel_path),
			backup_set: current_backup_set,
		},
	);
	let compared_with = existing_file
		.as_ref()
		.filter(|(prev, _)| prev.md5 != hash)
		.map(|(prev, _)| format!("changed since {}", prev.set_name()));

	let mut placed = Placed::Copied;
	let mut differs_from = None;
	for target in targets {
		let counters = context.stats.counters();
		let target_metadata = match target.metadata {
			Some(metadata) => metadata.clone(),
			None => match counters.time(Op::DstMeta, || fs::metadata(&target.path)) {
				Ok(metadata) => metadata,
				Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
				Err(e) => return Err(e),
			},
		};
		if !same_metadata(src_metadata, &target_metadata) {
			let shared = match &target.needs_same_metadata {
				SameMetadata::Needed => true,
				SameMetadata::IfSourceHas(path) => counters
					.time(Op::SrcMeta, || fs::symlink_metadata(path))
					.is_ok(),
				SameMetadata::IfLinkedInThisRun => {
					context.this_run.get(&hash).is_some_and(|earlier| {
						same_inode(
							&target_metadata,
							&current_backup_set.join(earlier),
							counters,
						)
					})
				}
			};
			if shared {
				differs_from.get_or_insert(target.description);
				continue;
			}
		}
		match try_link(&target.path, dst_path, written.is_some(), &context.stats)? {
			LinkAttempt::Linked => {
				if let Some(written) = written {
					written.wasted(context.stats.counters());
				}
				sync_hardlink_metadata(
					src_metadata,
					dst_path,
					Some(&target_metadata),
					&context.stats,
				)?;
				placed = Placed::Linked {
					description: target.description,
				};
				break;
			}
			LinkAttempt::Missing => continue,
			LinkAttempt::LinkCap => {
				placed = Placed::LinkCapCopied;
				break;
			}
		}
	}

	if !matches!(placed, Placed::Linked { .. }) {
		if written.is_none() {
			write_from_memory(dst_path, &context.buffer, config, &context.stats)?;
		}
		copy_file_metadata(src_metadata, dst_path, &context.stats)?;
	}

	finish_file(
		context,
		case,
		&placed,
		FinishedFile {
			rel_path,
			started,
			size: file_size,
			hash,
			detail: differs_from
				.map(|from| format!("{from}, but its modification time or permissions differ"))
				.or(compared_with),
		},
	);
	Ok(())
}

/// Whether the file at `path` is the copy with `metadata`
fn same_inode(metadata: &fs::Metadata, path: &Path, counters: &Counters) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		counters
			.time(Op::DstMeta, || fs::metadata(path))
			.is_ok_and(|other| other.dev() == metadata.dev() && other.ino() == metadata.ino())
	}
	#[cfg(not(unix))]
	{
		let _ = (metadata, path, counters);
		false
	}
}

/// The folders being backed up and backed up into
struct Roots<'a> {
	source: &'a Path,
	/// The new set
	backup_set: &'a Path,
}

/// The folder being backed up, from a file in it and its relative path
fn source_root<'a>(src_path: &'a Path, rel_path: &Path) -> &'a Path {
	src_path
		.ancestors()
		.nth(rel_path.components().count())
		.unwrap_or(src_path)
}

/// Whether linking to a copy with `copy` metadata would leave this file's
/// mtime and permissions as they are in the source
fn same_metadata(src: &fs::Metadata, copy: &fs::Metadata) -> bool {
	files_match_by_mtime(src, copy) && src.permissions() == copy.permissions()
}

/// The file case for content `hash` at `rel_path`, and the existing copies it
/// could be linked to, best first
fn link_targets<'a>(
	rel_path: &Path,
	hash: [u8; 16],
	unchanged: bool,
	looked_up: Option<&'a (ExistingSetFile<'a>, fs::Metadata)>,
	existing_sets: &ExistingSets,
	this_run: &HashMap<[u8; 16], PathBuf>,
	roots: Roots,
) -> (FileCase, Vec<LinkTarget<'a>>) {
	let mut targets = vec![];
	let mut case = None;

	// The same path in an earlier set: touched, reverted, or (with
	// --full-hash) unchanged
	for (index, version) in existing_sets.find_by_path(rel_path).enumerate() {
		if version.md5 != hash {
			continue;
		}
		let path = version.full_path();
		let metadata = looked_up
			.filter(|(prev, _)| prev.full_path() == path)
			.map(|(_, metadata)| metadata);
		case.get_or_insert(if index > 0 {
			FileCase::Reverted
		} else if unchanged {
			FileCase::Unchanged
		} else {
			FileCase::Touched
		});
		targets.push(LinkTarget {
			path,
			description: format!("from {}", version.set_name()),
			metadata,
			needs_same_metadata: SameMetadata::IfLinkedInThisRun,
		});
	}

	// Anywhere in an earlier set: moved or renamed
	if let Some(found) = existing_sets.find_by_hash(&hash)
		&& found.rel_path != rel_path
	{
		case.get_or_insert(FileCase::Moved);
		targets.push(LinkTarget {
			path: found.full_path(),
			description: format!(
				"same content as {}/{}",
				found.set_name(),
				found.rel_path.display()
			),
			metadata: None,
			needs_same_metadata: SameMetadata::IfSourceHas(roots.source.join(found.rel_path)),
		});
	}

	// Already backed up in this run
	if let Some(earlier) = this_run.get(&hash) {
		case.get_or_insert(FileCase::Duplicate);
		targets.push(LinkTarget {
			path: roots.backup_set.join(earlier),
			description: format!("same content as {} in this backup", earlier.display()),
			metadata: None,
			needs_same_metadata: SameMetadata::Needed,
		});
	}

	// If a target has gone (e.g. deleted by hand) the next is tried, but the
	// case is decided by the content, not by which link worked
	let case = case.unwrap_or(if looked_up.is_some() {
		FileCase::Changed
	} else {
		FileCase::New
	});
	(case, targets)
}

/// What's needed to log and record a file once it's in the new set
struct FinishedFile<'a> {
	rel_path: &'a Path,
	started: Instant,
	size: u64,
	hash: [u8; 16],
	/// Why a copy was made, if there's more to say than that it's new
	detail: Option<String>,
}

fn finish_file(context: &mut BackupContext, case: FileCase, placed: &Placed, file: FinishedFile) {
	let stats = &context.stats;
	let counters = stats.counters();
	stats.set_current_file(None);
	counters.add_file_case(case, file.size);
	match placed {
		Placed::Linked { .. } => match case {
			FileCase::Moved | FileCase::Duplicate => stats.add_file_hardlinked_moved(file.size),
			_ => stats.add_file_hardlinked(file.size),
		},
		Placed::Copied => stats.add_file_copied(file.size),
		Placed::LinkCapCopied => {
			counters.add_link_cap_copy(file.size);
			stats.add_file_link_limit_reached();
			stats.add_file_copied(file.size);
		}
	}

	let (outcome, detail) = match placed {
		Placed::Linked { description } => (Outcome::Linked, description.clone()),
		Placed::LinkCapCopied => (
			Outcome::Copied,
			"existing copy has too many hardlinks".to_string(),
		),
		Placed::Copied => (Outcome::Copied, file.detail.unwrap_or_default()),
	};
	context.log.file(FileRecord {
		path: file.rel_path.to_path_buf(),
		case,
		outcome,
		size: file.size,
		elapsed: file.started.elapsed(),
		detail,
	});

	context.new_md5_store.add_hash(file.rel_path, file.hash);
	context
		.this_run
		.entry(file.hash)
		.or_insert_with(|| file.rel_path.to_path_buf());
}

/// Read a whole file into `buffer`. Returns false if it vanished.
fn read_into_memory(
	src_path: &Path,
	buffer: &mut Vec<u8>,
	stats: &BackupStats,
) -> io::Result<bool> {
	let counters = stats.counters();
	let Some(mut file) = open_source(src_path, stats)? else {
		return Ok(false);
	};
	buffer.clear();
	let start = Instant::now();
	let bytes = file.read_to_end(buffer)?;
	counters.record(Op::Read, start.elapsed(), bytes as u64);
	counters.time(Op::SrcMeta, || drop(file));
	Ok(true)
}

/// Open a source file; None if it vanished since it was listed
fn open_source(src_path: &Path, stats: &BackupStats) -> io::Result<Option<File>> {
	match stats.counters().time(Op::SrcMeta, || File::open(src_path)) {
		Ok(file) => Ok(Some(file)),
		Err(e) if e.kind() == io::ErrorKind::NotFound => {
			stats.add_vanished_file(src_path.to_path_buf());
			Ok(None)
		}
		Err(e) => Err(e),
	}
}

/// Copy a large file in one pass, hashing as it goes. Returns the hash and
/// the writes made, or None if the source vanished. On a read error the
/// partial copy is removed.
fn stream_copy(
	src_path: &Path,
	dst_path: &Path,
	config: &CopyConfig,
	stats: &BackupStats,
) -> io::Result<Option<([u8; 16], Written)>> {
	let counters = stats.counters();
	let Some(mut src) = open_source(src_path, stats)? else {
		return Ok(None);
	};
	let mut dst = SparseWriter::create(dst_path, config, stats)?;
	let mut hasher = Hasher::new();
	let mut buffer = vec![0; CHUNK_SIZE];

	let result = (|| -> io::Result<()> {
		loop {
			let start = Instant::now();
			let n = src.read(&mut buffer)?;
			counters.record(Op::Read, start.elapsed(), n as u64);
			if n == 0 {
				return Ok(());
			}
			hasher.update(&buffer[..n], counters);
			dst.write(&buffer[..n])?;
		}
	})();
	counters.time(Op::SrcMeta, || drop(src));

	match result.and_then(|()| dst.finish()) {
		Ok(written) => Ok(Some((hasher.finish(), written))),
		Err(e) => {
			// Don't leave a partial copy to be mistaken for a backed up file
			match counters.time(Op::DstMeta, || fs::remove_file(dst_path)) {
				Ok(()) => {}
				Err(remove_err) if remove_err.kind() == io::ErrorKind::NotFound => {}
				Err(remove_err) => return Err(remove_err),
			}
			Err(e)
		}
	}
}

fn write_from_memory(
	dst_path: &Path,
	data: &[u8],
	config: &CopyConfig,
	stats: &BackupStats,
) -> io::Result<Written> {
	let mut dst = SparseWriter::create(dst_path, config, stats)?;
	dst.write(data)?;
	dst.finish()
}

/// MD5, fed bytes as they're read. Kept separate so it could be moved to its
/// own thread (ADR-006, Hasher thread).
struct Hasher(md5::Context);

impl Hasher {
	fn new() -> Self {
		Hasher(md5::Context::new())
	}

	fn update(&mut self, data: &[u8], counters: &Counters) {
		let start = Instant::now();
		self.0.consume(data);
		counters.record(Op::Hash, start.elapsed(), data.len() as u64);
	}

	fn finish(self) -> [u8; 16] {
		self.0.finalize().0
	}
}

/// Writes a new copy, leaving holes where the data is all zeros so sparse
/// files stay sparse. See doc/adr/0005-sparse-file-preservation.md
struct SparseWriter<'a> {
	file: File,
	/// Logical length so far, holes included
	position: u64,
	written: Written,
	flusher: Flusher,
	stats: &'a BackupStats,
}

impl<'a> SparseWriter<'a> {
	fn create(dst_path: &Path, config: &CopyConfig, stats: &'a BackupStats) -> io::Result<Self> {
		let file = stats
			.counters()
			.time(Op::DstMeta, || File::create(dst_path))?;
		Ok(SparseWriter {
			file,
			position: 0,
			written: Written::default(),
			flusher: Flusher::new(config.options.flush_interval),
			stats,
		})
	}

	fn write(&mut self, data: &[u8]) -> io::Result<()> {
		for region in sparse_regions(data) {
			match region {
				Region::Data(range) => {
					let start = Instant::now();
					self.file.write_all(&data[range.clone()])?;
					self.written
						.add(self.stats.counters(), start.elapsed(), range.len() as u64);
					self.position += range.len() as u64;
					let start = Instant::now();
					if self.flusher.after_write(&self.file, self.position)? {
						// Waiting for the backup disk to take earlier writes
						self.written
							.add_time(self.stats.counters(), start.elapsed());
					}
				}
				Region::Hole(len) => {
					self.file.seek(SeekFrom::Current(len as i64))?;
					self.stats.add_hole_bytes(len as u64);
					self.position += len as u64;
				}
			}
		}
		Ok(())
	}

	/// Set the length (seeking past the end doesn't, for trailing holes) and
	/// close the file
	fn finish(self) -> io::Result<Written> {
		let counters = self.stats.counters();
		counters.time(Op::DstMeta, || self.file.set_len(self.position))?;
		counters.time(Op::DstMeta, || drop(self.file));
		Ok(self.written)
	}
}

#[derive(Debug, PartialEq, Eq)]
enum Region {
	Data(std::ops::Range<usize>),
	Hole(usize),
}

/// Split data into runs of non-zero and all-zero blocks
fn sparse_regions(data: &[u8]) -> Vec<Region> {
	let mut regions: Vec<Region> = Vec::new();
	for (index, block) in data.chunks(SPARSE_BLOCK_SIZE).enumerate() {
		let start = index * SPARSE_BLOCK_SIZE;
		let end = start + block.len();
		let zero = block.iter().all(|&b| b == 0);
		match (regions.last_mut(), zero) {
			(Some(Region::Hole(len)), true) => *len += block.len(),
			(Some(Region::Data(range)), false) => range.end = end,
			(_, true) => regions.push(Region::Hole(block.len())),
			(_, false) => regions.push(Region::Data(start..end)),
		}
	}
	regions
}

/// Writes to one new copy, counted under `Write` as they happen and moved to
/// `Waste` if the copy is then replaced by a link
#[derive(Debug, Default, Clone, Copy)]
struct Written {
	calls: u64,
	nanos: u64,
	bytes: u64,
}

impl Written {
	fn add(&mut self, counters: &Counters, elapsed: std::time::Duration, bytes: u64) {
		counters.record(Op::Write, elapsed, bytes);
		self.calls += 1;
		self.nanos += elapsed.as_nanos() as u64;
		self.bytes += bytes;
	}

	/// Time spent on the writes without another call, e.g. flushing
	fn add_time(&mut self, counters: &Counters, elapsed: std::time::Duration) {
		counters.add_time(Op::Write, elapsed);
		self.nanos += elapsed.as_nanos() as u64;
	}

	/// The copy these writes made was thrown away
	fn wasted(self, counters: &Counters) {
		counters.move_writes_to_waste(self.calls, self.nanos, self.bytes);
	}
}

enum LinkAttempt {
	Linked,
	/// The target is gone
	Missing,
	/// The target's inode can't take another link
	LinkCap,
}

/// Link `dst` to `target`. If `replace`, `dst` is an existing copy, replaced
/// only once the link has worked (linked beside it, then renamed over it).
fn try_link(
	target: &Path,
	dst: &Path,
	replace: bool,
	stats: &BackupStats,
) -> io::Result<LinkAttempt> {
	let counters = stats.counters();
	let link_path = if replace {
		let mut name = dst.file_name().unwrap_or_default().to_os_string();
		name.push(".dhb-link");
		dst.with_file_name(name)
	} else {
		dst.to_path_buf()
	};
	match counters.time(Op::DstMeta, || create_hardlink(target, &link_path)) {
		Ok(()) => {}
		Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LinkAttempt::Missing),
		Err(e) if e.kind() == io::ErrorKind::TooManyLinks => return Ok(LinkAttempt::LinkCap),
		Err(e) => return Err(e),
	}
	if replace {
		counters.time(Op::DstMeta, || fs::rename(&link_path, dst))?;
	}
	Ok(LinkAttempt::Linked)
}

// An existing copy of the file at the same relative path, from any set,
// with its metadata. Looks at the newest version first, so an unchanged file
// costs one lookup on the backup disk; older versions are only looked at if
// that misses. Prefers a version whose size and mtime match the source so the
// MD5 can be skipped (returned with `true`); otherwise the newest version, to
// compare against after hashing.
fn get_matching_existing_file<'a>(
	rel_path: &Path,
	src_metadata: &fs::Metadata,
	existing_sets: &'a ExistingSets,
	counters: &Counters,
) -> (Option<(ExistingSetFile<'a>, fs::Metadata)>, bool) {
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
			return (Some((prev, prev_metadata)), true);
		}
		fallback.get_or_insert((prev, prev_metadata));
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

// Give a new copy the source's permissions and timestamps, as they were
// when the source was looked up before copying
fn copy_file_metadata(
	src_metadata: &fs::Metadata,
	dst_path: &Path,
	stats: &BackupStats,
) -> io::Result<()> {
	let counters = stats.counters();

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
// `dst_metadata` is the linked inode's metadata if already known; it's only
// looked up if not.
fn sync_hardlink_metadata(
	src_metadata: &fs::Metadata,
	dst_path: &Path,
	dst_metadata: Option<&fs::Metadata>,
	stats: &BackupStats,
) -> io::Result<()> {
	let counters = stats.counters();
	let looked_up;
	let dst_metadata = match dst_metadata {
		Some(metadata) => metadata,
		None => {
			looked_up = counters.time(Op::DstMeta, || fs::metadata(dst_path))?;
			&looked_up
		}
	};

	#[cfg(unix)]
	if src_metadata.permissions() != dst_metadata.permissions() {
		counters.time(Op::DstMeta, || {
			fs::set_permissions(dst_path, src_metadata.permissions())
		})?;
	}

	if !files_match_by_mtime(src_metadata, dst_metadata) {
		let times = fs::FileTimes::new()
			.set_accessed(src_metadata.accessed()?)
			.set_modified(src_metadata.modified()?);
		counters.time(Op::DstMeta, || fs::set_times(dst_path, times))?;
	}

	Ok(())
}

/// How linking an unchanged file went
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkOutcome {
	Hardlinked,
	/// The existing copy's inode can't take another link, so it was copied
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
			let start = Instant::now();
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

#[cfg(test)]
mod tests {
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

	#[test]
	fn sparse_regions_coalesce_blocks() {
		let mut data = vec![0u8; SPARSE_BLOCK_SIZE * 5 + 10];
		data[SPARSE_BLOCK_SIZE * 2] = 1; // third block has data
		data[SPARSE_BLOCK_SIZE * 3 + 1] = 1; // and the fourth
		let end = data.len();
		data[end - 1] = 1; // short last block

		assert_eq!(
			sparse_regions(&data),
			vec![
				Region::Hole(SPARSE_BLOCK_SIZE * 2),
				Region::Data(SPARSE_BLOCK_SIZE * 2..SPARSE_BLOCK_SIZE * 4),
				Region::Hole(SPARSE_BLOCK_SIZE),
				Region::Data(SPARSE_BLOCK_SIZE * 5..end),
			]
		);
		assert!(sparse_regions(&[]).is_empty());
	}

	#[test]
	fn replacing_a_copy_with_a_link_keeps_the_copy_if_the_target_is_gone() {
		let dir = tempdir().unwrap();
		let dst = dir.path().join("dst");
		fs::write(&dst, "copy").unwrap();
		let stats = stats_for(dir.path());

		let attempt = try_link(&dir.path().join("gone"), &dst, true, &stats).unwrap();

		assert!(matches!(attempt, LinkAttempt::Missing));
		assert_eq!(fs::read_to_string(&dst).unwrap(), "copy");
	}
}
