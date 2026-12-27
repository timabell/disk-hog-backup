use std::fs;
use std::io;
use std::path::Path;

use crate::backup_sets::WIP_PREFIX;
use crate::backup_sets::existing_sets::ExistingSets;
use crate::backup_sets::set_namer;
use crate::dhcopy::copy_folder;
use crate::disk_space;
use bytesize::ByteSize;

/// Options controlling how a backup is made
#[derive(Debug, Default, Clone)]
pub struct BackupOptions {
	/// Automatically delete old backup sets if space runs low
	pub auto_delete: bool,
	/// Don't add up the size of the source before starting (no progress
	/// percentage or ETA)
	pub skip_size_check: bool,
	/// Always hash source files instead of trusting a matching size and
	/// mtime to mean a file is unchanged
	pub full_hash: bool,
}

/// Performs a backup from source to destination.
///
/// Creates backup sets with a `wip_` prefix during backup, then renames to the
/// final name upon successful completion. This ensures that incomplete backups
/// (e.g. process killed, out of disk space) are not mistaken for complete sets,
/// which could be a data integrity disaster.
pub fn backup(source: &str, dest: &str, options: &BackupOptions) -> io::Result<String> {
	// Create the backup destination directory if it doesn't exist
	fs::create_dir_all(dest)?;

	// Get disk space at the start of backup
	let initial_disk_space = disk_space::get_disk_space(Path::new(dest))?;
	eprintln!("Target disk space before backup:");
	eprintln!("  Total:     {}", ByteSize(initial_disk_space.total));
	eprintln!("  Available: {}", ByteSize(initial_disk_space.available));
	eprintln!("  Used:      {}", ByteSize(initial_disk_space.used));
	eprintln!();

	// Load the MD5 lists of all existing backup sets to find files to hardlink to.
	// Done before creating anything so a missing/broken MD5 list fails early.
	let existing_sets = ExistingSets::load(Path::new(dest))?;
	if existing_sets.is_empty() {
		eprintln!("No existing backup sets found, all files will be copied.");
	} else {
		eprintln!("Backup sets available for hard-linking (newest first):");
		for set in existing_sets.sets() {
			eprintln!("  {}", set.display());
		}
	}
	eprintln!();

	// Create a new backup set with wip_ prefix (renamed on completion)
	let backup_set_name = set_namer::generate_backup_set_name();
	let wip_backup_set_name = format!("{}{}", WIP_PREFIX, backup_set_name);
	let wip_backup_set_path = Path::new(dest).join(&wip_backup_set_name);
	fs::create_dir_all(&wip_backup_set_path)?;

	eprintln!("Backing up {} into {:?} …", source, wip_backup_set_path);

	// Copy the source folder to the backup set, using hardlinks for unchanged files.
	// Pass the final name (without wip_) as session_id so MD5/stats files use the final name.
	copy_folder::backup_folder(
		source,
		wip_backup_set_path.to_str().unwrap(),
		existing_sets,
		&backup_set_name,
		Some(initial_disk_space),
		copy_folder::CopyConfig {
			options,
			backup_root: dest,
		},
	)?;

	// Make sure everything is really on the disk before the set is marked
	// complete, or unplugging the disk soon after could leave a "complete"
	// set with empty or partial files.
	eprintln!("Flushing writes to the backup disk...");
	sync_filesystem(Path::new(dest))?;

	// Backup completed successfully - rename backup set folder from wip_ to final name
	// (MD5 and stats files already use the final name via session_id)
	let final_backup_set_path = Path::new(dest).join(&backup_set_name);
	fs::rename(&wip_backup_set_path, &final_backup_set_path)?;
	sync_filesystem(Path::new(dest))?;

	Ok(backup_set_name)
}

/// Flush all buffered writes for the filesystem containing `path` to disk.
fn sync_filesystem(path: &Path) -> io::Result<()> {
	rustix::fs::syncfs(fs::File::open(path)?)?;
	Ok(())
}
