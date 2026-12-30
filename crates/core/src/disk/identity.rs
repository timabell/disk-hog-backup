//! Which physical disk a path is on, so that backup sets on rotated disks
//! can be told apart

use std::io;
use std::path::{Path, PathBuf};

use super::mount::with_disk_for_path;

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
}
