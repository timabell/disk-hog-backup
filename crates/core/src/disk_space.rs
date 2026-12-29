use std::io;
use std::path::{Path, PathBuf};
use sysinfo::{Disk, Disks};

/// Information about disk space
#[derive(Debug, Clone, Copy)]
pub struct DiskSpace {
	/// Total space in bytes
	pub total: u64,
	/// Available space in bytes
	pub available: u64,
	/// Used space in bytes (total - available)
	pub used: u64,
}

impl DiskSpace {
	/// Create a new DiskSpace instance
	pub fn new(total: u64, available: u64) -> Self {
		DiskSpace {
			total,
			available,
			used: total.saturating_sub(available),
		}
	}

	/// Get the difference in used space compared to another DiskSpace
	pub fn used_difference(&self, other: &DiskSpace) -> i64 {
		self.used as i64 - other.used as i64
	}
}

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

/// Get disk space information for a given path
///
/// On Unix this uses the sysinfo crate, finding the disk that contains the
/// path by matching mount points, using the longest matching prefix to
/// handle nested mounts correctly. On Windows it asks the system about the
/// path itself, which also works for network shares, which aren't mounted
/// volumes.
///
/// # Arguments
/// * `path` - The path to query disk space for (a directory)
///
/// # Returns
/// * `Ok(DiskSpace)` - Disk space information for the filesystem containing the path
/// * `Err(io::Error)` - If the path doesn't exist or no matching disk is found
///
/// # Examples
/// ```no_run
/// use std::path::Path;
/// use disk_hog_backup_core::disk_space::get_disk_space;
///
/// let space = get_disk_space(Path::new("/home/user/backups"))?;
/// println!("Available: {} bytes", space.available);
/// # Ok::<(), std::io::Error>(())
/// ```
#[cfg(not(windows))]
pub fn get_disk_space(path: &Path) -> io::Result<DiskSpace> {
	with_disk_for_path(path, |disk| {
		DiskSpace::new(disk.total_space(), disk.available_space())
	})
}

#[cfg(windows)]
pub fn get_disk_space(path: &Path) -> io::Result<DiskSpace> {
	use std::os::windows::ffi::OsStrExt;
	use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

	let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
	// Available to this user, so quotas are allowed for
	let mut available = 0u64;
	let mut total = 0u64;
	// SAFETY: a NUL-terminated wide string, and pointers to two u64s; the
	// third figure (free to everyone) isn't wanted, so is null
	let ok = unsafe {
		GetDiskFreeSpaceExW(
			wide.as_ptr(),
			&mut available,
			&mut total,
			std::ptr::null_mut(),
		)
	};
	if ok == 0 {
		return Err(io::Error::last_os_error());
	}
	Ok(DiskSpace::new(total, available))
}

/// Details identifying which physical disk a path is on, so that backup
/// sets on rotated disks can be told apart.
#[derive(Debug, Clone)]
pub struct DiskIdentity {
	/// Device name, e.g. /dev/sdb1
	pub device: String,
	pub mount_point: PathBuf,
	pub file_system: String,
	/// Filesystem UUID (Linux only, from /dev/disk/by-uuid)
	pub uuid: Option<String>,
	/// Filesystem label (Linux only, from /dev/disk/by-label)
	pub label: Option<String>,
}

/// Identify the disk containing the given path
pub fn get_disk_identity(path: &Path) -> io::Result<DiskIdentity> {
	with_disk_for_path(path, |disk| {
		let device = disk.name().to_string_lossy().to_string();
		DiskIdentity {
			uuid: find_device_alias(Path::new("/dev/disk/by-uuid"), &device),
			label: find_device_alias(Path::new("/dev/disk/by-label"), &device),
			device,
			mount_point: disk.mount_point().to_path_buf(),
			file_system: disk.file_system().to_string_lossy().to_string(),
		}
	})
}

fn with_disk_for_path<T>(path: &Path, f: impl FnOnce(&Disk) -> T) -> io::Result<T> {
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

/// Find the name of the symlink in `alias_dir` (e.g. /dev/disk/by-uuid) that
/// points at `device`. Returns None if not found or not supported on this OS.
fn find_device_alias(alias_dir: &Path, device: &str) -> Option<String> {
	let device = Path::new(device).canonicalize().ok()?;
	std::fs::read_dir(alias_dir)
		.ok()?
		.filter_map(Result::ok)
		.find(|entry| entry.path().canonicalize().ok().as_deref() == Some(device.as_path()))
		.map(|entry| unescape_udev_name(&entry.file_name().to_string_lossy()))
}

/// udev escapes characters such as spaces in /dev/disk/by-label as \xNN
fn unescape_udev_name(name: &str) -> String {
	let bytes = name.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut i = 0;
	while i < bytes.len() {
		let escaped = bytes
			.get(i..i + 4)
			.filter(|b| b.starts_with(b"\\x"))
			.and_then(|b| std::str::from_utf8(&b[2..]).ok())
			.and_then(|hex| u8::from_str_radix(hex, 16).ok());
		match escaped {
			Some(byte) => {
				out.push(byte);
				i += 4;
			}
			None => {
				out.push(bytes[i]);
				i += 1;
			}
		}
	}
	String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::env;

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
	fn test_get_disk_space_current_dir() -> io::Result<()> {
		let current_dir = env::current_dir()?;
		let space = get_disk_space(&current_dir)?;

		// Basic sanity checks
		assert!(space.total > 0, "Total space should be greater than 0");
		assert!(
			space.available <= space.total,
			"Available space should not exceed total space"
		);
		assert!(
			space.used <= space.total,
			"Used space should not exceed total space"
		);
		assert_eq!(
			space.used,
			space.total - space.available,
			"Used space should equal total minus available"
		);

		Ok(())
	}

	#[test]
	fn test_disk_space_difference() {
		let before = DiskSpace::new(1000, 600); // 400 used
		let after = DiskSpace::new(1000, 500); // 500 used

		assert_eq!(after.used_difference(&before), 100);
		assert_eq!(before.used_difference(&after), -100);
	}

	#[test]
	fn test_disk_space_new() {
		let space = DiskSpace::new(1000, 600);
		assert_eq!(space.total, 1000);
		assert_eq!(space.available, 600);
		assert_eq!(space.used, 400);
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

	#[test]
	fn test_unescape_udev_name() {
		assert_eq!(unescape_udev_name("backup"), "backup");
		assert_eq!(unescape_udev_name("my\\x20backup"), "my backup");
		assert_eq!(unescape_udev_name("bad\\xZZ"), "bad\\xZZ");
	}

	#[test]
	fn test_get_disk_identity_current_dir() -> io::Result<()> {
		let identity = get_disk_identity(&env::current_dir()?)?;
		assert!(!identity.device.is_empty(), "Should find a device name");
		Ok(())
	}

	#[test]
	fn test_disk_space_saturating_sub() {
		// Test edge case where available > total (shouldn't happen but let's be safe)
		let space = DiskSpace::new(100, 200);
		assert_eq!(space.used, 0); // Should saturate to 0, not overflow
	}
}
