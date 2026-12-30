use super::md5_line;
use crate::error::{BackupError, about};
use md5::Context as Md5Context;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

pub struct Md5Store {
	hashes: HashMap<PathBuf, [u8; 16]>,
	/// Directory where MD5 files are stored (parent of backup set folder)
	output_dir: PathBuf,
	/// Session ID used for naming the MD5 file (e.g., "dhb-set-20260329-084109")
	session_id: String,
}

/// Returns the path to the MD5 file for a backup set.
/// The MD5 file is stored in the parent directory, named after the backup folder.
/// e.g., for backup_root `/dest/dhb-set-20260329-084109`, returns `/dest/dhb-set-20260329-084109.md5`
fn get_md5_file_path(backup_root: &Path) -> PathBuf {
	let parent = backup_root
		.parent()
		.expect("backup root must have parent directory");
	let folder_name = backup_root
		.file_name()
		.expect("backup root must have a folder name");
	parent.join(format!("{}.md5", folder_name.to_string_lossy()))
}

impl Md5Store {
	/// Create a new MD5 store for a backup session.
	/// `backup_root` is the backup set folder path (used to derive output directory).
	/// `session_id` is the final name for the MD5 file (without wip_ prefix).
	pub fn new(backup_root: &Path, session_id: &str) -> Self {
		let output_dir = backup_root
			.parent()
			.expect("backup root must have parent directory")
			.to_path_buf();
		Md5Store {
			hashes: HashMap::new(),
			output_dir,
			session_id: session_id.to_string(),
		}
	}

	/// Load MD5 hashes from an existing backup set.
	/// Used for reading previous backup's hashes for comparison.
	pub fn load_from_backup(backup_path: &Path) -> io::Result<Self> {
		let folder_name = backup_path
			.file_name()
			.expect("backup path must have a folder name")
			.to_string_lossy()
			.to_string();
		let output_dir = backup_path
			.parent()
			.expect("backup path must have parent directory")
			.to_path_buf();

		let mut store = Md5Store {
			hashes: HashMap::new(),
			output_dir,
			session_id: folder_name,
		};

		let md5_file_path = get_md5_file_path(backup_path);

		// Fail loudly: without the MD5 list nothing can be hardlinked, and silently
		// copying everything instead can fill the disk.
		let file = File::open(&md5_file_path).map_err(|cause| BackupError::NoMd5List {
			set: backup_path.to_path_buf(),
			list: md5_file_path.clone(),
			cause,
		})?;
		let reader = BufReader::new(file);

		for (line_number, line) in reader.lines().enumerate() {
			let line = line?;
			if line.trim().is_empty() || line.starts_with('#') {
				continue;
			}

			let Some((hash, path)) = md5_line::parse(&line) else {
				return Err(io::Error::new(
					io::ErrorKind::InvalidData,
					format!(
						"Invalid line {} in MD5 list {}: {:?}",
						line_number + 1,
						md5_file_path.display(),
						line
					),
				));
			};
			store.hashes.insert(path, hash);
		}

		Ok(store)
	}

	/// Write the list and its checksum, returning both their paths
	pub fn save(&self) -> io::Result<(PathBuf, PathBuf)> {
		let md5_file_path = self.output_dir.join(format!("{}.md5", self.session_id));
		self.write_list(&md5_file_path)
			.map_err(about(md5_file_path.display()))?;

		let checksum_path = Md5Store::create_md5_checksum_of_md5_file(&md5_file_path)
			.map_err(about(format!("{}.md5", md5_file_path.display())))?;

		Ok((md5_file_path, checksum_path))
	}

	/// The list, in `md5sum`'s format
	fn write_list(&self, path: &Path) -> io::Result<()> {
		let mut file = BufWriter::new(File::create(path)?);

		let mut entries: Vec<(&PathBuf, &[u8; 16])> = self.hashes.iter().collect();
		entries.sort_by(|a, b| a.0.cmp(b.0));

		for (path, hash) in entries {
			writeln!(file, "{}", md5_line::format(path, hash))?;
		}

		// Flush explicitly: errors (e.g. disk full) are lost if left to drop
		file.into_inner().map_err(|e| e.into_error())?.sync_all()
	}

	/// Roughly how many bytes `save` will write: one "<hash>  <path>" line
	/// per file. Used to make room on the backup disk before saving.
	pub fn estimated_size(&self) -> u64 {
		self.hashes
			.keys()
			.map(|path| 32 + 2 + path.as_os_str().len() as u64 + 2)
			.sum()
	}

	pub fn add_hash(&mut self, rel_path: &Path, hash: [u8; 16]) {
		self.hashes.insert(rel_path.to_path_buf(), hash);
	}

	pub fn get_hash(&self, rel_path: &Path) -> Option<&[u8; 16]> {
		self.hashes.get(rel_path)
	}

	/// Returns the path where the MD5 file will be saved.
	pub fn md5_file_path(&self) -> PathBuf {
		self.output_dir.join(format!("{}.md5", self.session_id))
	}

	/// Consume the store, yielding (relative path, hash) entries
	pub fn into_entries(self) -> impl Iterator<Item = (PathBuf, [u8; 16])> {
		self.hashes.into_iter()
	}
}

impl Md5Store {
	fn create_md5_checksum_of_md5_file(md5_file_path: &Path) -> io::Result<PathBuf> {
		// The checksum file is named after the md5 file with .md5 appended
		// e.g., dhb-set-test.md5 -> dhb-set-test.md5.md5
		let md5_file_name = md5_file_path
			.file_name()
			.expect("md5 file path must have a file name")
			.to_string_lossy();
		let md5_checksum_path = md5_file_path.with_file_name(format!("{}.md5", md5_file_name));

		let md5_content = std::fs::read(md5_file_path)?;

		let mut hasher = Md5Context::new();
		hasher.consume(&md5_content);
		let result = hasher.finalize();

		let mut file = File::create(&md5_checksum_path)?;
		writeln!(
			file,
			"{}",
			md5_line::format(Path::new(md5_file_name.as_ref()), &result.0)
		)?;

		Ok(md5_checksum_path)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Write;
	use tempfile::tempdir;

	#[test]
	fn test_md5_store_save_and_load() {
		let temp_dir = tempdir().unwrap();
		let backup_path = temp_dir.path().join("dhb-set-test");
		std::fs::create_dir(&backup_path).unwrap();

		let mut store = Md5Store::new(&backup_path, "dhb-set-test");

		let hash1 = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
		let hash2 = [16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1];

		store.add_hash(Path::new("file1.txt"), hash1);
		store.add_hash(Path::new("dir/file2.txt"), hash2);

		store.save().unwrap();

		// MD5 files should be in parent directory, named after backup folder
		let md5_file = temp_dir.path().join("dhb-set-test.md5");
		let md5_checksum = temp_dir.path().join("dhb-set-test.md5.md5");
		assert!(md5_file.exists(), "MD5 file should exist in parent dir");
		assert!(
			md5_checksum.exists(),
			"MD5 checksum file should exist in parent dir"
		);

		// Verify the checksum file format: 32-char hash + 2 spaces + filename + newline
		let content = std::fs::read_to_string(&md5_checksum).unwrap();
		let md5_filename = "dhb-set-test.md5";
		assert!(
			content.ends_with(&format!("  {}\n", md5_filename)),
			"MD5 checksum file should be in md5sum compatible format"
		);
		assert_eq!(
			content.len(),
			32 + 2 + md5_filename.len() + 1,
			"MD5 checksum file should contain a 32-character hash, two spaces, the filename, and a newline"
		);

		let loaded_store = Md5Store::load_from_backup(&backup_path).unwrap();

		assert_eq!(loaded_store.get_hash(Path::new("file1.txt")), Some(&hash1));
		assert_eq!(
			loaded_store.get_hash(Path::new("dir/file2.txt")),
			Some(&hash2)
		);
		assert_eq!(loaded_store.get_hash(Path::new("nonexistent.txt")), None);

		assert_eq!(loaded_store.get_hash(Path::new("file1.txt")), Some(&hash1));
		assert_ne!(loaded_store.get_hash(Path::new("file1.txt")), Some(&hash2));
	}

	#[test]
	fn test_md5_store_with_invalid_data() {
		let temp_dir = tempdir().unwrap();
		let backup_path = temp_dir.path().join("dhb-set-test");
		std::fs::create_dir(&backup_path).unwrap();
		// MD5 file is in parent directory, named after backup folder
		let md5_file_path = temp_dir.path().join("dhb-set-test.md5");

		{
			let mut file = File::create(&md5_file_path).unwrap();
			writeln!(file, "# Comment line").unwrap();
			writeln!(file).unwrap();
			writeln!(file, "0102030405060708090a0b0c0d0e0f10  valid_file.txt").unwrap();
			writeln!(file, "invalid_hash  file_with_invalid_hash.txt").unwrap();
			writeln!(file, "0102030405060708090a0b0c0d0e0f10").unwrap();
		}

		let err = Md5Store::load_from_backup(&backup_path)
			.err()
			.expect("Invalid MD5 list should fail to load");
		assert_eq!(err.kind(), io::ErrorKind::InvalidData);
		assert!(
			err.to_string().contains("line 4"),
			"Error should give the line number: {}",
			err
		);
	}

	#[test]
	fn test_md5_store_missing_file_is_an_error() {
		let temp_dir = tempdir().unwrap();
		let backup_path = temp_dir.path().join("dhb-set-test");
		std::fs::create_dir(&backup_path).unwrap();

		let err = Md5Store::load_from_backup(&backup_path)
			.err()
			.expect("Missing MD5 list should fail to load");
		assert!(
			err.to_string().contains("dhb-set-test"),
			"Error should name the set: {}",
			err
		);
	}

	#[test]
	fn test_md5_checksum_of_md5_file() {
		let temp_dir = tempdir().unwrap();
		let backup_path = temp_dir.path().join("dhb-set-test");
		std::fs::create_dir(&backup_path).unwrap();

		let mut store = Md5Store::new(&backup_path, "dhb-set-test");

		let hash = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
		store.add_hash(Path::new("file.txt"), hash);

		store.save().unwrap();

		// MD5 files are in parent directory, named after backup folder
		let md5_file_path = temp_dir.path().join("dhb-set-test.md5");
		let md5_checksum_path = temp_dir.path().join("dhb-set-test.md5.md5");

		assert!(md5_file_path.exists(), "MD5 file should exist");
		assert!(md5_checksum_path.exists(), "MD5 checksum file should exist");

		let md5_content = std::fs::read(&md5_file_path).unwrap();
		let mut hasher = Md5Context::new();
		hasher.consume(&md5_content);
		let result = hasher.finalize();

		let expected_hash = format!("{:x}", result);

		let checksum_content = std::fs::read_to_string(&md5_checksum_path).unwrap();
		let actual_hash = checksum_content.split("  ").next().unwrap();

		assert_eq!(
			expected_hash, actual_hash,
			"MD5 checksum should match the actual hash of the MD5 file"
		);
	}

	// Windows filenames can't hold newlines, and a backslash separates folders
	#[cfg(unix)]
	#[test]
	fn test_special_characters_in_filenames() {
		let temp_dir = tempdir().unwrap();
		let backup_path = temp_dir.path().join("dhb-set-test");
		std::fs::create_dir(&backup_path).unwrap();

		let mut store = Md5Store::new(&backup_path, "dhb-set-test");

		let hash1 = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
		let path1 = PathBuf::from("file\nwith\nnewlines.txt");

		let hash2 = [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17];
		let path2 = PathBuf::from("file\\with\\backslashes.txt");

		let hash3 = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18];
		let path3 = PathBuf::from("file\rwith\rcarriage\rreturns.txt");

		// Add hashes to the store
		store.add_hash(&path1, hash1);
		store.add_hash(&path2, hash2);
		store.add_hash(&path3, hash3);

		// Save the store
		store.save().unwrap();

		// Define expected content using a raw string
		let expected_content = r#"\0102030405060708090a0b0c0d0e0f10  file\nwith\nnewlines.txt
\030405060708090a0b0c0d0e0f101112  file\rwith\rcarriage\rreturns.txt
\02030405060708090a0b0c0d0e0f1011  file\\with\\backslashes.txt
"#;

		// Read the actual content - MD5 file is in parent directory
		let md5_file_path = temp_dir.path().join("dhb-set-test.md5");
		let actual_content = std::fs::read_to_string(&md5_file_path).unwrap();

		// Assert that the content matches
		assert_eq!(expected_content, actual_content);

		// Load the store from backup
		let loaded_store = Md5Store::load_from_backup(&backup_path).unwrap();

		// Verify that the hashes are correctly loaded
		assert_eq!(
			loaded_store.get_hash(&path1),
			Some(&hash1),
			"Failed to find hash for path with newlines"
		);
		assert_eq!(
			loaded_store.get_hash(&path2),
			Some(&hash2),
			"Failed to find hash for path with backslashes"
		);
		assert_eq!(
			loaded_store.get_hash(&path3),
			Some(&hash3),
			"Failed to find hash for path with carriage returns"
		);
	}
}
