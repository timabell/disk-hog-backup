//! Finding the backup sets in the backup folder

use super::set_name::{BACKUP_SET_PREFIX, parse_set_name_time};
use crate::error::BackupError;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq)]
pub struct BackupSetInfo {
	pub name: String,
	pub path: PathBuf,
	pub created: SystemTime,
	pub size: u64,
}

/// The complete backup sets in `dest`, oldest first: folders named
/// dhb-set-YYYYMMDD-HHMMSS. Unfinished `wip_` sets and anything else are
/// left out. A folder with the set prefix but not a valid date is an error,
/// rather than being skipped or guessed at: it may be a set that was renamed
/// by hand, and it would otherwise silently be neither linked to nor
/// auto-deleted.
pub fn list_backup_sets(dest: &Path) -> io::Result<Vec<BackupSetInfo>> {
	let entries = fs::read_dir(dest).map_err(crate::error::about(dest.display()))?;
	let mut sets = Vec::new();

	for entry in entries {
		let entry = entry?;
		if !entry.file_type()?.is_dir() {
			continue;
		}

		// Sets are dated only by their name. A folder with the set prefix
		// but no valid date is an error rather than being guessed at.
		let name = entry.file_name().to_string_lossy().to_string();
		if !name.starts_with(BACKUP_SET_PREFIX) {
			continue;
		}
		let created = parse_set_name_time(&name).ok_or_else(|| BackupError::SetNameNotADate {
			name: name.clone(),
			backup_root: dest.to_path_buf(),
		})?;

		// Calculate size - will be implemented properly later
		let size = 0;

		sets.push(BackupSetInfo {
			name: name.clone(),
			path: entry.path(),
			created,
			size,
		});
	}

	// Oldest first
	sets.sort_by_key(|s| s.created);

	Ok(sets)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_list_backup_sets_dates_sets_only_by_name() -> io::Result<()> {
		let dir = tempfile::tempdir()?;
		// Created newest first, so filesystem times are the reverse of the names
		for name in ["dhb-set-20260410-011651", "dhb-set-20251108-220000"] {
			fs::create_dir(dir.path().join(name))?;
		}
		fs::create_dir(dir.path().join("wip_dhb-set-20261011-205538"))?;

		let sets = list_backup_sets(dir.path())?;

		let names: Vec<_> = sets.iter().map(|s| s.name.as_str()).collect();
		assert_eq!(
			names,
			["dhb-set-20251108-220000", "dhb-set-20260410-011651"]
		);
		Ok(())
	}

	#[test]
	fn test_list_backup_sets_errors_on_set_without_valid_date() -> io::Result<()> {
		let dir = tempfile::tempdir()?;
		fs::create_dir(dir.path().join("dhb-set-20251108-220000"))?;
		fs::create_dir(dir.path().join("dhb-set-not-a-date"))?;

		let err = list_backup_sets(dir.path()).unwrap_err();

		assert_eq!(err.kind(), io::ErrorKind::InvalidData);
		assert!(err.to_string().contains("dhb-set-not-a-date"));
		Ok(())
	}
}
