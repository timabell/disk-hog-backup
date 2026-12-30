//! Finding the existing copies a file could be linked to: at the same path
//! in an earlier set, anywhere in an earlier set, or earlier in this run,
//! best first, and which case that makes the file

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::backup_sets::existing_sets::{ExistingSetFile, ExistingSets};
use crate::file::metadata::files_match_by_mtime;
use crate::report::counters::Counters;
use crate::report::file_case::FileCase;
use crate::report::op::Op;

/// An existing copy to link a new file to
pub(super) struct LinkTarget<'a> {
	pub(super) path: PathBuf,
	/// Where it came from, for the log
	pub(super) description: String,
	/// The copy's metadata, if already looked up
	pub(super) metadata: Option<&'a fs::Metadata>,
	/// When to link only if the copy's mtime and permissions already match
	/// the source
	pub(super) needs_same_metadata: SameMetadata,
}

/// A copy at another path may belong to a file that's still in the source,
/// and the two share metadata once linked. Changing it for this file would
/// make that one look changed next time, and then this one, and so on. So
/// such a copy is only linked to if its metadata already matches.
pub(super) enum SameMetadata {
	/// Needed if another file backed up in this run is linked to the same
	/// copy (e.g. two identical files, one of them since touched)
	IfLinkedInThisRun,
	/// A duplicate within this run: the other file is in the source
	Needed,
	/// Needed if the source still has a file at this path (copied rather
	/// than moved)
	IfSourceHas(PathBuf),
}

/// The folders being backed up and backed up into
pub(super) struct Roots<'a> {
	pub(super) source: &'a Path,
	/// The new set
	pub(super) backup_set: &'a Path,
}

/// The folder being backed up, from a file in it and its relative path
pub(super) fn source_root<'a>(src_path: &'a Path, rel_path: &Path) -> &'a Path {
	src_path
		.ancestors()
		.nth(rel_path.components().count())
		.unwrap_or(src_path)
}

/// The file case for content `hash` at `rel_path`, and the existing copies it
/// could be linked to, best first
pub(super) fn link_targets<'a>(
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

/// An existing copy of the file at the same relative path, from any set,
/// with its metadata. Looks at the newest version first, so an unchanged file
/// costs one lookup on the backup disk; older versions are only looked at if
/// that misses. Prefers a version whose size and mtime match the source so the
/// MD5 can be skipped (returned with `true`); otherwise the newest version, to
/// compare against after hashing.
pub(super) fn get_matching_existing_file<'a>(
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
