//! Making everything written to the backup disk durable

use std::io;
use std::path::Path;

/// Flush all buffered writes for the filesystem containing `path` to disk.
#[cfg(target_os = "linux")]
pub(crate) fn sync_filesystem(path: &Path) -> io::Result<()> {
	rustix::fs::syncfs(std::fs::File::open(path)?)?;
	Ok(())
}

/// Flush all buffered writes to disk: there's no syncfs, so every
/// filesystem's
#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn sync_filesystem(_path: &Path) -> io::Result<()> {
	rustix::fs::sync();
	Ok(())
}

/// Windows can only flush a whole volume as an administrator, so this
/// leaves it to the system (eject the disk before unplugging it)
#[cfg(windows)]
pub(crate) fn sync_filesystem(_path: &Path) -> io::Result<()> {
	Ok(())
}
