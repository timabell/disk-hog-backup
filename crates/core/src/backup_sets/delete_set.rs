//! Deleting a backup set, for auto-delete

use std::fs;
use std::io;
use std::path::Path;

/// Delete a backup set: its folder and its MD5 list files, which can be
/// hundreds of MB. The stats file and the log are kept as a record of the
/// set.
pub fn delete_backup_set(set_path: &Path) -> io::Result<()> {
	fs::remove_dir_all(set_path)?;
	if let (Some(parent), Some(name)) = (set_path.parent(), set_path.file_name()) {
		let name = name.to_string_lossy();
		for hashfile in [format!("{name}.md5"), format!("{name}.md5.md5")] {
			match fs::remove_file(parent.join(hashfile)) {
				Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
				_ => {}
			}
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_delete_backup_set_removes_md5_lists_and_keeps_stats_and_log() -> io::Result<()> {
		let dir = tempfile::tempdir()?;
		let set = dir.path().join("dhb-set-20251108-220000");
		fs::create_dir(&set)?;
		fs::write(set.join("file.txt"), "x")?;
		for hashfile in [
			"dhb-set-20251108-220000.md5",
			"dhb-set-20251108-220000.md5.md5",
		] {
			fs::write(dir.path().join(hashfile), "x")?;
		}
		for record in [
			"dhb-set-20251108-220000-stats.txt",
			"dhb-set-20251108-220000.log",
		] {
			fs::write(dir.path().join(record), "x")?;
		}

		delete_backup_set(&set)?;

		let mut remaining: Vec<_> = fs::read_dir(dir.path())?
			.map(|e| e.unwrap().file_name().to_string_lossy().to_string())
			.collect();
		remaining.sort();
		assert_eq!(
			remaining,
			[
				"dhb-set-20251108-220000-stats.txt",
				"dhb-set-20251108-220000.log"
			]
		);
		Ok(())
	}
}
