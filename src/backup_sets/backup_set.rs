use super::BACKUP_SET_PREFIX;
use std::fs::{self, DirEntry};
use std::io;

/// Returns backup set directories from the destination folder
pub fn backup_sets(dest: &str) -> io::Result<Vec<DirEntry>> {
	let entries: Vec<_> = fs::read_dir(dest)?
		.filter_map(Result::ok)
		.filter(|entry| {
			entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false)
				&& entry
					.file_name()
					.to_string_lossy()
					.starts_with(BACKUP_SET_PREFIX)
		})
		.collect();
	Ok(entries)
}
