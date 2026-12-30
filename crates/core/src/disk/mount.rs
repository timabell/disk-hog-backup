//! Finding the mounted disk a path is on

use std::io;
use std::path::{Path, PathBuf};
use sysinfo::{Disk, Disks};

/// Find the mount point with the longest match for the given path.
///
/// When multiple mount points could match a path (e.g., both / and /mnt/backup match
/// /mnt/backup/files), we must select the longest one to get the correct disk.
/// This ensures we check space on the actual target disk, not a parent mount.
///
/// # Arguments
///
/// * `mount_points` - Iterator of mount point paths to search
/// * `path` - The canonical path to match against mount points
///
/// # Returns
///
/// Returns the longest matching mount point, or None if no mount point matches.
fn find_longest_matching_mount<'a, I>(mount_points: I, path: &Path) -> Option<&'a Path>
where
	I: Iterator<Item = &'a Path>,
{
	mount_points
		.filter(|mount| path.starts_with(mount))
		.max_by_key(|mount| mount.as_os_str().len())
}

/// Find the disk with the longest matching mount point for the given path.
fn find_disk_for_path<'a>(disks: impl Iterator<Item = &'a Disk>, path: &Path) -> Option<&'a Disk> {
	let disks: Vec<_> = disks.collect();
	let mount_points: Vec<_> = disks.iter().map(|d| d.mount_point()).collect();

	find_longest_matching_mount(mount_points.iter().copied(), path)?;

	disks
		.into_iter()
		.filter(|disk| path.starts_with(disk.mount_point()))
		.max_by_key(|disk| disk.mount_point().as_os_str().len())
}

pub(super) fn with_disk_for_path<T>(path: &Path, f: impl FnOnce(&Disk) -> T) -> io::Result<T> {
	// Get all mounted disks
	let disks = Disks::new_with_refreshed_list()
		.map_err(|e| io::Error::other(format!("Failed to list disks: {e:?}")))?;

	// Canonicalize the path to resolve symlinks and make it absolute
	let canonical_path = without_verbatim_prefix(path.canonicalize()?);

	let disk = find_disk_for_path(disks.iter(), &canonical_path).ok_or_else(|| {
		io::Error::new(
			io::ErrorKind::NotFound,
			format!("No disk found for path: {:?}", path),
		)
	})?;

	Ok(f(disk))
}

/// On Windows, `canonicalize` gives `\\?\C:\...`, which doesn't start with
/// the `C:\` that disks are mounted at: make it `C:\...`
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
	use std::path::{Component, Prefix};
	let mut components = path.components();
	match components.next() {
		Some(Component::Prefix(prefix)) => match prefix.kind() {
			Prefix::VerbatimDisk(letter) => {
				let mut plain = PathBuf::from(format!("{}:\\", letter as char));
				plain.extend(components.filter(|c| !matches!(c, Component::RootDir)));
				plain
			}
			_ => path,
		},
		_ => path,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[cfg(windows)]
	#[test]
	fn verbatim_paths_are_matched_to_their_drive() {
		assert_eq!(
			without_verbatim_prefix(PathBuf::from(r"\\?\C:\Users\me\backups")),
			PathBuf::from(r"C:\Users\me\backups")
		);
		assert_eq!(
			without_verbatim_prefix(PathBuf::from(r"\\?\D:\")),
			PathBuf::from(r"D:\")
		);
	}

	#[test]
	fn test_find_longest_matching_mount() {
		// Simulate typical backup scenario: root disk and external USB drive
		let mounts = [Path::new("/"), Path::new("/media/backup-drive")];

		// Backup to external drive should match the external mount
		let result = find_longest_matching_mount(
			mounts.iter().copied(),
			Path::new("/media/backup-drive/backups/2024-01-15"),
		);
		assert_eq!(result, Some(Path::new("/media/backup-drive")));

		// Backup to home directory should match root
		let result =
			find_longest_matching_mount(mounts.iter().copied(), Path::new("/home/user/backups"));
		assert_eq!(result, Some(Path::new("/")));

		// Multiple nested external mounts
		let nested_mounts = [
			Path::new("/"),
			Path::new("/mnt"),
			Path::new("/mnt/external-hdd"),
		];
		let result = find_longest_matching_mount(
			nested_mounts.iter().copied(),
			Path::new("/mnt/external-hdd/backups/photos"),
		);
		assert_eq!(result, Some(Path::new("/mnt/external-hdd")));

		// Empty mounts
		let empty: Vec<&Path> = vec![];
		let result = find_longest_matching_mount(empty.iter().copied(), Path::new("/home/backups"));
		assert_eq!(result, None);
	}
}
