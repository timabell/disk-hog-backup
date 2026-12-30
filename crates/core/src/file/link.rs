//! Hardlinking a new set's file to an existing copy, and what to do when
//! that copy can't take another link

use std::fs;
use std::io;
use std::path::Path;
use std::time::Instant;

use crate::report::backup_stats::BackupStats;
use crate::report::counters::Counters;
use crate::report::op::Op;

/// Whether the file at `path` is the copy at `copy`, whose `metadata` is
/// already known
pub(super) fn same_inode(
	copy: &Path,
	metadata: &fs::Metadata,
	path: &Path,
	counters: &Counters,
) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let _ = copy;
		counters
			.time(Op::DstMeta, || fs::metadata(path))
			.is_ok_and(|other| other.dev() == metadata.dev() && other.ino() == metadata.ino())
	}
	#[cfg(not(unix))]
	{
		// std can't tell which file metadata is of on Windows yet
		let _ = metadata;
		counters
			.time(Op::DstMeta, || same_file::is_same_file(copy, path))
			.unwrap_or(false)
	}
}

pub(super) enum LinkAttempt {
	Linked,
	/// The target is gone
	Missing,
	/// The target's inode can't take another link
	LinkCap,
}

/// Link `dst` to `target`. If `replace`, `dst` is an existing copy, replaced
/// only once the link has worked (linked beside it, then renamed over it).
pub(super) fn try_link(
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

/// How linking an unchanged file went
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkOutcome {
	Hardlinked,
	/// The existing copy's inode can't take another link, so it was copied
	LinkLimitReached,
}

// Hardlink `dst` to the existing backed up file `existing`. If that inode has
// reached the filesystem's link limit (e.g. 65000 on ext4, easily hit by
// identical small files such as empty ones), copy it instead.
pub(super) fn link_or_copy(
	existing: &Path,
	dst: &Path,
	stats: &BackupStats,
) -> io::Result<LinkOutcome> {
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

/// Hardlink `dst` to `src` (NTFS has hardlinks too; FAT and exFAT don't,
/// so a backup disk must not use them)
fn create_hardlink(src: &Path, dst: &Path) -> io::Result<()> {
	fs::hard_link(src, dst)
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
