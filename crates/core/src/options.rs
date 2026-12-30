//! The options a backup is made with, and their defaults

use bytesize::ByteSize;

/// Default for [`BackupOptions::memory_limit`]
pub const DEFAULT_MEMORY_LIMIT: u64 = 64 * 1024 * 1024;

/// Default for [`BackupOptions::flush_interval`]
pub const DEFAULT_FLUSH_INTERVAL: u64 = 256 * 1024 * 1024;

/// Options controlling how a backup is made
#[derive(Debug, Clone)]
pub struct BackupOptions {
	/// Automatically delete old backup sets if space runs low
	pub auto_delete: bool,
	/// Don't add up the size of the source before starting (no progress
	/// percentage or ETA)
	pub skip_size_check: bool,
	/// Always hash source files instead of trusting a matching size and
	/// mtime to mean a file is unchanged
	pub full_hash: bool,
	/// Files up to this size are read into memory and hashed before
	/// anything is written, so they're never written for nothing. Larger
	/// files are written while they're hashed (ADR-006, Memory + stream).
	pub memory_limit: u64,
	/// Start writing each copy out to the backup disk every this many bytes,
	/// so write rates are the disk's rather than memory's. 0 for never
	/// (only the sync at the end). Linux only.
	pub flush_interval: u64,
}

impl Default for BackupOptions {
	fn default() -> Self {
		BackupOptions {
			auto_delete: false,
			skip_size_check: false,
			full_hash: false,
			memory_limit: DEFAULT_MEMORY_LIMIT,
			flush_interval: DEFAULT_FLUSH_INTERVAL,
		}
	}
}

impl BackupOptions {
	/// Every setting in effect, defaults included, for the design report,
	/// with how the frontend shows the run
	pub fn settings(&self, output: &str) -> Vec<(&'static str, String)> {
		let on_off = |on: bool| if on { "on" } else { "off" }.to_string();
		vec![
			("full hash", on_off(self.full_hash)),
			("auto-delete", on_off(self.auto_delete)),
			("size check", on_off(!self.skip_size_check)),
			("memory limit", ByteSize(self.memory_limit).to_string()),
			(
				"flush interval",
				if !crate::backup_disk::flush::SUPPORTED {
					"off (not supported on this OS)".to_string()
				} else if self.flush_interval == 0 {
					"off".to_string()
				} else {
					ByteSize(self.flush_interval).to_string()
				},
			),
			("output", output.to_string()),
		]
	}
}
