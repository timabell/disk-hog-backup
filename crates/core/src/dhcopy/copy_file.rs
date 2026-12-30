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
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::backup_sets::existing_sets::{ExistingSetFile, ExistingSets};
use crate::dhcopy::context::BackupContext;
use crate::dhcopy::copy_folder::CopyConfig;
use crate::dhcopy::data::{Hasher, read_into_memory, stream_copy, write_from_memory};
use crate::dhcopy::link::{LinkAttempt, LinkOutcome, link_or_copy, same_inode, try_link};
use crate::dhcopy::metadata::{
	copy_file_metadata, files_match_by_mtime, same_metadata, sync_hardlink_metadata,
};
use crate::dhcopy::space::ensure_space;
use crate::events::{FileRecord, Outcome};
use crate::report::backup_stats::CurrentFile;
use crate::report::counters::{Counters, FileCase, Op};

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
			None => {
				context.skip_vanished(src_path);
				return Ok(());
			}
		}
	} else {
		// Large files: read, hash and write in one pass
		match stream_copy(src_path, dst_path, config, &context.stats)? {
			Some((hash, written)) => (hash, Some(written)),
			None => {
				context.skip_vanished(src_path);
				return Ok(());
			}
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
							&target.path,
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
