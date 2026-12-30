//! The command-line options every frontend shares

use bytesize::ByteSize;
use disk_hog_backup_core::options::BackupOptions;

/// What to back up, where, and how
#[derive(clap::Args, Debug)]
pub struct BackupArgs {
	/// Source folder to back up
	#[arg(short, long)]
	pub source: String,

	/// Destination folder for backups
	#[arg(short, long)]
	pub destination: String,

	/// Automatically delete old backups if space is low
	#[arg(long)]
	pub auto_delete: bool,

	/// Skip adding up the size of the source before starting. Saves time on
	/// large sources, but progress won't show a percentage or ETA
	#[arg(long)]
	pub no_size_check: bool,

	/// Always hash source files to decide whether they changed, instead of
	/// trusting a matching size and modification time
	#[arg(long)]
	pub full_hash: bool,

	/// Files up to this size are read into memory and hashed before being
	/// written, so a file whose content is already backed up is never
	/// written. Larger files are written while being hashed, and replaced by
	/// a link afterwards if the content was already backed up
	#[arg(long, default_value = "64MiB", value_parser = parse_size)]
	pub memory_limit: u64,

	/// Start writing each copy out to the backup disk every this many bytes,
	/// rather than leaving it all to the OS, so progress shows the disk's
	/// real speed. 0 leaves it to the OS and the sync at the end. Linux only
	#[arg(long, default_value = "256MiB", value_parser = parse_size)]
	pub flush_interval: u64,
}

impl BackupArgs {
	pub fn options(&self) -> BackupOptions {
		BackupOptions {
			auto_delete: self.auto_delete,
			skip_size_check: self.no_size_check,
			full_hash: self.full_hash,
			memory_limit: self.memory_limit,
			flush_interval: self.flush_interval,
		}
	}
}

fn parse_size(value: &str) -> Result<u64, String> {
	value.parse::<ByteSize>().map(|size| size.as_u64())
}
