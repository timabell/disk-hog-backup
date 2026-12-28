//! Comparing and copying file metadata (permissions and timestamps). Every
//! hardlink shares one inode, so its metadata is shared with every set
//! linked to it.

use std::fs;
use std::io;
use std::path::Path;

use crate::backup_sets::backup_stats::BackupStats;
use crate::report::counters::Op;

/// Whether linking to a copy with `copy` metadata would leave this file's
/// mtime and permissions as they are in the source
pub(super) fn same_metadata(src: &fs::Metadata, copy: &fs::Metadata) -> bool {
	files_match_by_mtime(src, copy) && src.permissions() == copy.permissions()
}

// Check if modification times match
pub(super) fn files_match_by_mtime(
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
pub(super) fn copy_file_metadata(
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
pub(super) fn sync_hardlink_metadata(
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
