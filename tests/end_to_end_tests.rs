use assert_cmd::Command;
use disk_hog_backup::backup_sets::backup_set::backup_sets as get_backup_sets;
use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::time;

#[test]
fn test_backup_of_single_text_file() -> io::Result<()> {
	// Set up source directory with a test file
	let source = create_tmp_folder("source")?;
	let test_file = "test.txt";
	let test_content = "Hello, backup!";
	create_test_file(&source, test_file, test_content)?;

	// Create backup destination
	let backup_root = create_tmp_folder("backups")?;

	// Run backup command with named arguments
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Verify backup contents
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	let backed_up_file = backup_set.path().join(test_file);
	assert!(backed_up_file.exists(), "Backup file should exist");

	let original_content = fs::read_to_string(Path::new(&source).join(test_file))?;
	let backup_content = fs::read_to_string(&backed_up_file)?;
	assert_eq!(
		original_content, backup_content,
		"Backup file should have same contents"
	);

	Ok(())
}

#[test]
fn test_metadata_preserved() -> io::Result<()> {
	// Set up source directory with a test file
	let source = create_tmp_folder("source_meta")?;
	let test_file = "metadata_test.txt";
	let test_content = "This file has custom metadata!";

	// Create the test file
	let source_file_path = Path::new(&source).join(test_file);
	fs::write(&source_file_path, test_content)?;

	// Set a specific modification time (30 seconds in the past)
	let now = time::SystemTime::now();
	let thirty_seconds_ago = now - time::Duration::from_secs(30);

	// Set the file's modification time
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;

		// Set file permissions to read-only for owner (0o400)
		let mut perms = fs::metadata(&source_file_path)?.permissions();
		perms.set_mode(0o400);
		fs::set_permissions(&source_file_path, perms)?;
	}

	// Set modification time on all platforms
	fs::set_times(
		&source_file_path,
		fs::FileTimes::new().set_modified(thirty_seconds_ago),
	)?;

	// Get original metadata for later comparison
	let original_metadata = fs::metadata(&source_file_path)?;
	let original_mtime = original_metadata.modified()?;

	// Create backup destination
	let backup_root = create_tmp_folder("backups_meta")?;

	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Find the backup file
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	let backed_up_file = backup_set.path().join(test_file);
	assert!(backed_up_file.exists(), "Backup file should exist");

	// Compare metadata
	let backup_metadata = fs::metadata(&backed_up_file)?;
	let backup_mtime = backup_metadata.modified()?;

	// Verify modification time is preserved
	assert_eq!(
		original_mtime, backup_mtime,
		"Backup file should preserve modification time"
	);

	// Verify file permissions are preserved (Unix only)
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;

		let original_mode = original_metadata.permissions().mode() & 0o777; // Only compare permission bits
		let backup_mode = backup_metadata.permissions().mode() & 0o777;

		assert_eq!(
			original_mode, backup_mode,
			"Backup file should preserve file permissions"
		);
	}

	// Verify file size is preserved
	assert_eq!(
		original_metadata.len(),
		backup_metadata.len(),
		"Backup file should preserve file size"
	);

	Ok(())
}

#[test]
fn test_backup_nested_file() -> Result<(), Box<dyn std::error::Error>> {
	// Create source folder with nested structure
	let source = create_tmp_folder("orig")?;
	let nested_folder = Path::new(&source).join("folder1/folder2/folder3");
	fs::create_dir_all(&nested_folder)?;

	// Create a nested test file
	let nested_file = nested_folder.join("nested.txt");
	fs::write(&nested_file, "nested content")?;

	// Create backup folder
	let dest = create_tmp_folder("backups")?;

	// Run the backup
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&dest)
		.assert()
		.success();

	// Find the backup set folder
	let backup_sets = get_backup_sets(&dest)?;
	assert_eq!(backup_sets.len(), 1, "should create exactly one backup set");
	let backup_set = &backup_sets[0];

	// Check nested file was backed up with folder structure
	let nested_backup = backup_set.path().join("folder1/folder2/folder3/nested.txt");
	assert!(nested_backup.exists(), "nested file should be backed up");
	assert_eq!(fs::read_to_string(&nested_backup)?, "nested content");

	Ok(())
}

#[test]
fn test_backup_empty_nested_folder() -> Result<(), Box<dyn std::error::Error>> {
	// Create source folder with nested empty folders
	let source = create_tmp_folder("orig")?;
	let nested_empty_folder = Path::new(&source).join("empty1/empty2/empty3");
	fs::create_dir_all(&nested_empty_folder)?;

	// Create backup folder
	let dest = create_tmp_folder("backups")?;

	// Run the backup
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&dest)
		.assert()
		.success();

	// Find the backup set folder
	let backup_sets = get_backup_sets(&dest)?;
	assert_eq!(backup_sets.len(), 1, "should create exactly one backup set");
	let backup_set = &backup_sets[0];

	// Check empty nested folders were backed up
	let nested_backup = backup_set.path().join("empty1/empty2/empty3");
	assert!(
		nested_backup.exists(),
		"empty nested folders should be backed up"
	);
	assert!(nested_backup.is_dir(), "should be a directory");

	// Verify the folder is empty
	let dir_contents: Vec<_> = fs::read_dir(&nested_backup)?.collect();
	assert_eq!(dir_contents.len(), 0, "folder should be empty");

	Ok(())
}

#[test]
fn test_backup_set_naming() -> Result<(), Box<dyn std::error::Error>> {
	// Create test folders
	let source = create_tmp_folder("orig")?;
	let dest = create_tmp_folder("backups")?;

	// Record time just before backup
	let before_backup = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp(), 0)
		.unwrap()
		.naive_utc();

	// Run backup and capture output
	let output = disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&dest)
		.output()?;

	// Record time just after backup
	let after_backup = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp(), 0)
		.unwrap()
		.naive_utc();

	assert!(output.status.success(), "backup command should succeed");

	// Extract set name from stderr (all output goes to stderr for progress display)
	let stderr = String::from_utf8(output.stderr)?;
	let set_name = stderr
		.lines()
		.find(|line| line.contains("backing up") && line.contains("into"))
		.and_then(|line| {
			// Extract the path after "into"
			line.split("into").nth(1)
		})
		.and_then(|path| {
			// Extract last path component
			Path::new(path.trim())
				.file_name()
				.and_then(|s| s.to_str())
				.map(|s| s.trim_matches('"'))
		})
		.ok_or("Could not find set name in output")?;

	// During backup, the set name has wip_ prefix (format: wip_dhb-set-YYYYMMDD-HHMMSS)
	assert!(
		set_name.starts_with("wip_dhb-set-"),
		"set name during backup should start with wip_dhb-set-, got: {}",
		set_name
	);
	let datetime_str = &set_name[12..]; // Skip "wip_dhb-set-"
	let backup_time = chrono::NaiveDateTime::parse_from_str(datetime_str, "%Y%m%d-%H%M%S")?;

	// Verify timestamp is within the execution window (allowing for second rollover)
	assert!(
		backup_time >= before_backup && backup_time <= after_backup,
		"backup timestamp {} should be between {} and {}",
		backup_time,
		before_backup,
		after_backup
	);

	// Verify the final folder exists on disk (wip_ prefix removed after completion)
	let final_set_name = set_name.strip_prefix("wip_").unwrap();
	let backup_folder = Path::new(&dest).join(final_set_name);
	assert!(
		backup_folder.exists(),
		"backup folder {} should exist on disk (wip_ prefix removed after completion)",
		backup_folder.display()
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_backup_with_symlinks() -> io::Result<()> {
	// Set up source directory with a test file and symlinks
	let source = create_tmp_folder("source")?;

	// Create a real file
	let test_file = "test.txt";
	let test_content = "Hello, backup!";
	create_test_file(&source, test_file, test_content)?;

	// Create a symlink to the file
	let symlink_path = Path::new(&source).join("link_to_test.txt");
	std::os::unix::fs::symlink(Path::new(&source).join(test_file), &symlink_path)?;

	// Create a symlink to a directory
	let target_dir = Path::new(&source).join("target_dir");
	fs::create_dir(&target_dir)?;
	create_test_file(target_dir.to_str().unwrap(), "target.txt", "target content")?;

	let dir_symlink_path = Path::new(&source).join("link_to_dir");
	std::os::unix::fs::symlink(&target_dir, &dir_symlink_path)?;

	// Create backup destination
	let backup_root = create_tmp_folder("backups")?;

	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Get the backup set directory
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	// Verify file symlink
	let backed_up_symlink = backup_set.path().join("link_to_test.txt");
	assert!(backed_up_symlink.exists(), "Backup symlink should exist");
	assert!(
		backed_up_symlink.is_symlink(),
		"Should be a symlink in backup"
	);

	let symlink_target = fs::read_link(&backed_up_symlink)?;
	assert_eq!(
		symlink_target,
		Path::new(&source).join(test_file),
		"Symlink should point to original target"
	);

	// Verify directory symlink
	let backed_up_dir_symlink = backup_set.path().join("link_to_dir");
	assert!(
		backed_up_dir_symlink.exists(),
		"Backup dir symlink should exist"
	);
	assert!(
		backed_up_dir_symlink.is_symlink(),
		"Should be a symlink in backup"
	);

	let dir_symlink_target = fs::read_link(&backed_up_dir_symlink)?;
	assert_eq!(
		dir_symlink_target, target_dir,
		"Directory symlink should point to original target"
	);

	Ok(())
}

#[cfg(windows)]
#[test]
fn test_backup_with_windows_symlinks() -> io::Result<()> {
	// Set up source directory with a test file and symlinks
	let source = create_tmp_folder("source")?;

	// Create a real file
	let test_file = "test.txt";
	let test_content = "Hello, backup!";
	create_test_file(&source, test_file, test_content)?;

	// Create a symlink to the file
	let symlink_path = Path::new(&source).join("link_to_test.txt");
	std::os::windows::fs::symlink_file(Path::new(&source).join(test_file), &symlink_path)?;

	// Create a symlink to a directory
	let target_dir = Path::new(&source).join("target_dir");
	fs::create_dir(&target_dir)?;
	create_test_file(
		&target_dir.to_str().unwrap(),
		"target.txt",
		"target content",
	)?;

	let dir_symlink_path = Path::new(&source).join("link_to_dir");
	std::os::windows::fs::symlink_dir(&target_dir, &dir_symlink_path)?;

	// Create backup destination
	let backup_root = create_tmp_folder("backups")?;

	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Get the backup set directory
	let backup_sets = fs::read_dir(&backup_root)?;
	let backup_set = backup_sets
		.filter_map(Result::ok)
		.next()
		.expect("Should have created a backup set");

	// Verify file symlink
	let backed_up_symlink = backup_set.path().join("link_to_test.txt");
	assert!(backed_up_symlink.exists(), "Backup symlink should exist");
	assert!(
		backed_up_symlink.is_symlink(),
		"Should be a symlink in backup"
	);

	let symlink_target = fs::read_link(&backed_up_symlink)?;
	assert_eq!(
		symlink_target,
		Path::new(&source).join(test_file),
		"Symlink should point to original target"
	);

	// Verify directory symlink
	let backed_up_dir_symlink = backup_set.path().join("link_to_dir");
	assert!(
		backed_up_dir_symlink.exists(),
		"Backup dir symlink should exist"
	);
	assert!(
		backed_up_dir_symlink.is_symlink(),
		"Should be a symlink in backup"
	);

	let dir_symlink_target = fs::read_link(&backed_up_dir_symlink)?;
	assert_eq!(
		dir_symlink_target, target_dir,
		"Directory symlink should point to original target"
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_hardlinking_in_second_backup_set() -> Result<(), Box<dyn std::error::Error>> {
	// Set up source directory with two test files
	let source = create_tmp_folder("source")?;

	// Create two test files
	let file1 = "file1.txt";
	let file2 = "file2.txt";
	let content1 = "This is file 1 content";
	let content2 = "This is file 2 content";
	create_test_file(&source, file1, content1)?;
	create_test_file(&source, file2, content2)?;

	// Create backup destination
	let backup_root = create_tmp_folder("backups")?;

	// First backup
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-12-25T23:45:55Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Find the first backup set
	let backup_sets = get_backup_sets(&backup_root)?;
	assert_eq!(backup_sets.len(), 1, "Should create exactly one backup set");
	let first_backup_set = &backup_sets[0];

	// Verify first backup files exist
	let first_backup_file1 = first_backup_set.path().join(file1);
	let first_backup_file2 = first_backup_set.path().join(file2);
	assert!(
		first_backup_file1.exists(),
		"First backup file1 should exist"
	);
	assert!(
		first_backup_file2.exists(),
		"First backup file2 should exist"
	);

	// Modify file1 in source
	let modified_content = "This is file 1 with modified content";
	create_test_file(&source, file1, modified_content)?;

	// Second backup
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-12-26T14:30:22Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Find the second backup set
	let mut backup_sets = get_backup_sets(&backup_root)?;
	assert_eq!(backup_sets.len(), 2, "Should now have two backup sets");
	backup_sets.sort_by_key(|entry| entry.file_name());
	let second_backup_set = &backup_sets[1];

	// Get paths to the second backup files
	let second_backup_file1 = second_backup_set.path().join(file1);
	let second_backup_file2 = second_backup_set.path().join(file2);

	// Verify both files exist in second backup
	assert!(
		second_backup_file1.exists(),
		"Second backup file1 should exist"
	);
	assert!(
		second_backup_file2.exists(),
		"Second backup file2 should exist"
	);

	// Verify file1 content was updated
	let second_backup_file1_content = fs::read_to_string(&second_backup_file1)?;
	assert_eq!(
		second_backup_file1_content, modified_content,
		"File1 in second backup should have modified content"
	);

	// Verify file2 content is unchanged
	let second_backup_file2_content = fs::read_to_string(&second_backup_file2)?;
	assert_eq!(
		second_backup_file2_content, content2,
		"File2 in second backup should have original content"
	);

	// Check if file2 is hardlinked (same inode) between backups
	let first_inode = get_inode(&first_backup_file2)?;
	let second_inode = get_inode(&second_backup_file2)?;
	assert_eq!(
		first_inode, second_inode,
		"Unmodified file2 should be hardlinked (same inode) between backup sets"
	);

	// Check that file1 is NOT hardlinked (different inodes) between backups
	let first_inode = get_inode(&first_backup_file1)?;
	let second_inode = get_inode(&second_backup_file1)?;
	assert_ne!(
		first_inode, second_inode,
		"Modified file1 should NOT be hardlinked (different inodes) between backup sets"
	);

	Ok(())
}

#[cfg(unix)]
fn get_inode(path: &Path) -> io::Result<u64> {
	use std::os::unix::fs::MetadataExt;
	let metadata = fs::metadata(path)?;
	Ok(metadata.ino())
}

#[test]
fn test_dhbignore_functionality() -> io::Result<()> {
	// Arrange
	let source = create_tmp_folder("source_ignore")?;
	let destination = create_tmp_folder("backups_ignore")?;

	create_test_file(
		&source,
		".dhbignore",
		r#"
# This comment should be ignored without error
# Format roughly based on https://git-scm.com/docs/gitignore

# wildcards
*.tmp
*temp*
bad*news
nope-*

# match exact file or folder at any depth
evil

# match only folders when trailing slash present, at any depth
build/
snowflake/
bing*bong/

# absolute paths - only match at root level
alpha/beta
alpha/delta/
/gamma
/root-file.txt
/nested/absolute/specific-file.txt

# negation: ignore log and then exclude one file from that
*.log
!important.log

"#,
	)?;

	let ignored_files = vec![
		"ignore-me.tmp",
		"nested/ignore-me.tmp",
		"nope-1234",
		"nope-456/bar.txt",
		"evil",
		"nested/foo/evil",
		"nested/folder/snowflake/ice.txt",
		"nested/evil/monkey.txt",
		"build/output.txt",
		"nested/build/output.txt",
		"nested/really/deeply/build/output.txt",
		"bing-bang-bong/something.txt",
		"alpha/beta/foo.txt",
		"alpha/delta/foo.txt",
		"gamma/foo.txt",
		"root-file.txt",
		"nested/absolute/specific-file.txt",
		"unimportant.log",
	];
	for path in &ignored_files {
		create_test_file(&source, path, "ignored file")?;
	}

	let kept_files = vec![
		"dont-ignore-me.txt",
		"nested/not-evil/monkey.txt",
		"nested/inner/build",
		"nested/alpha/beta/foo.txt",
		"nested/alpha/delta/foo.txt",
		"nested/gamma/foo.txt",
		"nested/really/deeply/foo.txt",
		"nested/file/snowflake",
		"nested/root-file.txt",
		"specific-file.txt",
		"nested/specific-file.txt",
		"not-root/nested/absolute/specific-file.txt",
		"important.log",
	];
	for path in &kept_files {
		create_test_file(&source, path, "kept file")?;
	}

	// Act
	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&destination)
		.assert()
		.success();

	// Assert
	// Find the backup set
	let backup_sets = get_backup_sets(&destination)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	for path in ignored_files {
		assert!(
			!backup_set.path().join(path).exists(),
			"'{}' should be ignored",
			path
		);
	}
	for path in kept_files {
		assert!(
			backup_set.path().join(path).exists(),
			"'{}' should be kept",
			path
		);
	}

	Ok(())
}

#[test]
fn test_dhbignore_character_classes() -> io::Result<()> {
	// Arrange
	let source = create_tmp_folder("source_ignore_brackets")?;
	let destination = create_tmp_folder("backups_ignore_brackets")?;

	create_test_file(
		&source,
		".dhbignore",
		r#"
.local/share/[Tt]rash*
report[0-9].txt
[!a]x.dat
"#,
	)?;

	let ignored_files = vec![
		".local/share/Trash/files/deleted.txt",
		".local/share/trash-foo/deleted.txt",
		"report1.txt",
		"nested/report9.txt",
		"bx.dat",
	];
	for path in &ignored_files {
		create_test_file(&source, path, "ignored file")?;
	}

	let kept_files = vec![
		".local/share/Xrash/kept.txt",
		".local/share/keep.txt",
		"nested/.local/share/Trash/kept.txt",
		"reportA.txt",
		"ax.dat",
	];
	for path in &kept_files {
		create_test_file(&source, path, "kept file")?;
	}

	// Act
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&destination)
		.assert()
		.success();

	// Assert
	let backup_sets = get_backup_sets(&destination)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	for path in ignored_files {
		assert!(
			!backup_set.path().join(path).exists(),
			"'{}' should be ignored",
			path
		);
	}
	for path in kept_files {
		assert!(
			backup_set.path().join(path).exists(),
			"'{}' should be kept",
			path
		);
	}

	Ok(())
}

#[test]
fn test_backup_of_hidden_file() -> io::Result<()> {
	// Set up source directory with a hidden file
	let source = create_tmp_folder("source_hidden")?;

	// Create a hidden file in the source directory
	fs::write(
		Path::new(&source).join(".hidden_file"),
		"hidden file content",
	)?;

	// Create backup destination
	let backup_root = create_tmp_folder("backups_hidden")?;

	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Find the backup set
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	// Check that the hidden file was backed up
	let hidden_file_path = backup_set.path().join(".hidden_file");
	assert!(hidden_file_path.exists(), "Hidden file should be backed up");

	// Check the content of the hidden file
	let content = fs::read_to_string(hidden_file_path)?;
	assert_eq!(
		content, "hidden file content",
		"Hidden file content should match"
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_backup_skips_special_files() -> io::Result<()> {
	use std::process::Command as StdCommand;

	// Set up source directory
	let source = create_tmp_folder("source_special")?;

	// Create a regular file
	let regular_file = "regular.txt";
	let regular_content = "This is a regular file";
	create_test_file(&source, regular_file, regular_content)?;

	// Create a named pipe (FIFO)
	let fifo_path = Path::new(&source).join("test_fifo");
	let fifo_path_str = fifo_path.to_str().unwrap();

	// Use mkfifo to create the named pipe
	StdCommand::new("mkfifo")
		.arg(fifo_path_str)
		.status()
		.expect("Failed to create named pipe");

	assert!(fifo_path.exists(), "Named pipe should exist");

	// Create backup destination
	let backup_root = create_tmp_folder("backups_special")?;

	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Verify backup contents
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	// Regular file should be backed up
	let backed_up_regular = backup_set.path().join(regular_file);
	assert!(
		backed_up_regular.exists(),
		"Regular file should be backed up"
	);

	// FIFO should NOT be backed up
	let backed_up_fifo = backup_set.path().join("test_fifo");
	assert!(!backed_up_fifo.exists(), "FIFO should not be backed up");

	Ok(())
}

#[cfg(not(unix))]
#[test]
fn test_backup_skips_special_files() -> io::Result<()> {
	// This test is Unix-specific, so just pass on non-Unix platforms
	Ok(())
}

fn disk_hog_backup_cmd() -> Command {
	Command::new(assert_cmd::cargo::cargo_bin!("disk-hog-backup"))
}

pub fn create_tmp_folder(prefix: &str) -> io::Result<String> {
	let random_suffix: u32 = rand::random();
	let dir = env::temp_dir().join(format!("dhb-{}-{}", prefix, random_suffix));
	fs::create_dir_all(&dir)?;
	println!("Created temp folder: {}", dir.to_string_lossy());
	Ok(dir.to_string_lossy().into_owned())
}

pub fn create_test_file(base_folder: &str, path: &str, contents: &str) -> io::Result<()> {
	// create folder if missing:
	let path = Path::new(base_folder).join(path);
	fs::create_dir_all(path.parent().unwrap())?;
	// create file
	let mut file = fs::File::create(path)?;
	// write contents
	io::Write::write_all(&mut file, contents.as_bytes())?;
	Ok(())
}

#[test]
fn test_backup_stats_functionality() -> io::Result<()> {
	use regex::Regex;

	// Set up source directory with a simple test file
	let source = create_tmp_folder("stats_source")?;
	create_test_file(&source, "test.txt", "test content")?;

	// Create backup destination
	let backup_root = create_tmp_folder("stats_backups")?;

	// Run backup
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Get the backup set directory
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set_path = backup_sets[0].path();
	// Stats file is in parent directory, named after backup folder
	let backup_set_name = backup_set_path.file_name().unwrap().to_string_lossy();
	let stats_file = Path::new(&backup_root).join(format!("{}-stats.txt", backup_set_name));
	let stats_content = fs::read_to_string(&stats_file)?;

	// The design report comes last, and depends on the machine and timings;
	// check its deterministic parts separately
	let (summary, design_report) = stats_content
		.split_once("Design Report (safe to share: no paths or host name)\n")
		.expect("Stats should end with the design report");
	for section in [
		"Environment:",
		"Settings:",
		"Time (of ",
		"Calls:",
		"Rates (while doing each):",
		"Waste (written, then replaced by a link):",
		"Verdict:",
	] {
		assert!(
			design_report.contains(section),
			"Design report should have {section}:\n{design_report}"
		);
	}
	assert!(
		design_report.contains(
			"\nWorkload: first backup\n  file case                   files            bytes\n  unchanged                       0                0\n  new                             1               12\n"
		),
		"Design report should count the new file:\n{design_report}"
	);
	for private in [&source, &backup_root] {
		assert!(
			!design_report.contains(private.as_str()),
			"Design report should hold no paths:\n{design_report}"
		);
	}

	// Normalize timestamps and durations using regex
	let normalized = summary.trim_end().to_string();

	// Normalize version
	let normalized = Regex::new(r"disk-hog-backup \d+\.\d+\.\d+(?:-git)?")
		.unwrap()
		.replace_all(&normalized, "disk-hog-backup VERSION");

	// Normalize timestamps
	let normalized = Regex::new(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3} UTC")
		.unwrap()
		.replace_all(&normalized, "YYYY-MM-DD HH:MM:SS.mmm UTC");

	// Normalize durations
	let normalized = Regex::new(r"\d{2}:\d{2}:\d{2}\.\d{3}")
		.unwrap()
		.replace_all(&normalized, "HH:MM:SS.mmm");

	// Normalize session IDs
	let normalized = Regex::new(r"dhb-set-\d{8}-\d{6}")
		.unwrap()
		.replace_all(&normalized, "dhb-set-YYYYMMDD-HHMMSS");

	// Normalize disk space numbers only in Disk Space section lines
	// Match patterns like "123.4 GB", "45 MB", "6.7 KB", "89 B" or binary units like "123.4 GiB", "45 MiB", "6.7 KiB"
	let normalized = Regex::new(
		r"(\d+(?:\.\d+)?) ((?:GiB|MiB|KiB|GB|MB|KB|B)) (used|total|available|additional space)",
	)
	.unwrap()
	.replace_all(&normalized, "X.X XB $3");
	// Also normalize the MD5 store line which ends with just the size
	let normalized = Regex::new(r"(MD5 store:\s+)\d+(?:\.\d+)? (?:GiB|MiB|KiB|GB|MB|KB|B)")
		.unwrap()
		.replace_all(&normalized, "${1}X.X XB");

	// Normalize the host name (depends on the machine running the tests)
	let host_name = sysinfo::System::host_name()
		.ok()
		.unwrap_or_else(|| "unknown".to_string());
	let normalized = normalized.replace(&format!("\nHost: {}\n", host_name), "\nHost: HOSTNAME\n");

	// Normalize backup disk details (depend on the machine running the tests)
	let normalized = Regex::new(r"(?m)^(  (?:Device|Mount point|Filesystem|UUID|Label):\s+).*$")
		.unwrap()
		.replace_all(&normalized, "${1}X");

	// Strip trailing whitespace from each line
	let mut normalized = normalized
		.lines()
		.map(|line| Regex::new(r"\s+$").unwrap().replace(line, "").to_string())
		.collect::<Vec<_>>()
		.join("\n");

	// Add trailing newline to match file format
	normalized.push('\n');

	let expected_stats = r"Backup Summary
==============
Program: disk-hog-backup VERSION
Time format: HH:MM:SS.mmm
Sizes: bytes (with human-readable shown)

Session ID: dhb-set-YYYYMMDD-HHMMSS
Host: HOSTNAME

Time:
  Started:  YYYY-MM-DD HH:MM:SS.mmm UTC
  Size Calc: HH:MM:SS.mmm
  Finished: YYYY-MM-DD HH:MM:SS.mmm UTC
  Duration: HH:MM:SS.mmm

Backup Set Stats:
  Hardlinked:       0 files, 0 B
  Hardlinked (dedup): 0 files, 0 B
  Copied:           1 files, 12 B
  Total:            1 files, 12 B

Disk Space:
  Initial:    X.X XB used of X.X XB total (X.X XB available)
  Final:      X.X XB used of X.X XB total (X.X XB available)
  Backup used: X.X XB additional space
  MD5 store:   X.X XB

Backup Disk:
  Device:      X
  Mount point: X
  Filesystem:  X
  UUID:        X
  Label:       X

Existing Backup Sets on Disk: 0 (newest first)
";

	assert_eq!(
		&normalized, expected_stats,
		"Stats file should match exactly"
	);

	Ok(())
}

#[test]
fn test_backup_with_directory_symlink_loop() -> io::Result<()> {
	// This test verifies that the backup doesn't infinite loop when
	// encountering directory symlinks that create cycles

	let source = create_tmp_folder("symlink_loop_source")?;

	// Create a real file in the root
	create_test_file(&source, "root_file.txt", "root content")?;

	// Create a subdirectory with a file
	let subdir = Path::new(&source).join("subdir");
	fs::create_dir(&subdir)?;
	create_test_file(
		subdir.to_str().unwrap(),
		"subdir_file.txt",
		"subdir content",
	)?;

	// Create a symlink in subdir that points back to the parent directory
	// This creates a cycle: source -> subdir -> link_to_parent -> source
	let symlink_to_parent = subdir.join("link_to_parent");
	std::os::unix::fs::symlink(&source, &symlink_to_parent)?;

	// Create backup destination
	let backup_root = create_tmp_folder("symlink_loop_backups")?;

	// Run backup command - should complete without infinite loop
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Get the backup set directory
	let backup_sets = get_backup_sets(&backup_root)?;
	assert_eq!(backup_sets.len(), 1, "Should have exactly one backup set");
	let backup_set = &backup_sets[0];

	// Verify the real files were backed up
	let backed_up_root_file = backup_set.path().join("root_file.txt");
	assert!(
		backed_up_root_file.exists(),
		"Root file should be backed up"
	);
	assert_eq!(
		fs::read_to_string(&backed_up_root_file)?,
		"root content",
		"Root file content should match"
	);

	let backed_up_subdir_file = backup_set.path().join("subdir/subdir_file.txt");
	assert!(
		backed_up_subdir_file.exists(),
		"Subdir file should be backed up"
	);
	assert_eq!(
		fs::read_to_string(&backed_up_subdir_file)?,
		"subdir content",
		"Subdir file content should match"
	);

	// Verify the symlink was created as a symlink (not followed)
	let backed_up_symlink = backup_set.path().join("subdir/link_to_parent");
	assert!(backed_up_symlink.exists(), "Symlink should exist in backup");
	assert!(
		backed_up_symlink.is_symlink(),
		"Should be a symlink, not a directory"
	);

	println!("✓ Directory symlink loop test passed!");
	println!("  Symlink was preserved, not followed");
	println!("  No infinite loop occurred");

	Ok(())
}

#[test]
fn test_hardlinking_optimization() -> Result<(), Box<dyn std::error::Error>> {
	// Set up source directory with test files
	let source = create_tmp_folder("hardlink_opt_source")?;

	create_test_file(&source, "unchanged.txt", "unchanged")?;
	create_test_file(&source, "size_change.txt", "original")?;
	create_test_file(&source, "mtime_change.txt", "content")?;
	create_test_file(&source, "content_change.txt", "original")?;

	// Create backup destination
	let backup_root = create_tmp_folder("hardlink_opt_backups")?;

	// First backup
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-12-28T08:15:33Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Modify files in different ways
	// unchanged.txt - leave alone (should be trusted via mtime)
	// size_change.txt - change size (should increment size_changed)
	create_test_file(&source, "size_change.txt", "different length content")?;
	// mtime_change.txt - touch only (should increment mtime_changed, but hardlink)
	let mtime_path = Path::new(&source).join("mtime_change.txt");
	let content = fs::read_to_string(&mtime_path)?;
	fs::write(&mtime_path, content)?;
	// content_change.txt - change content same length (should increment mtime_changed and content_changed)
	create_test_file(&source, "content_change.txt", "MODIFIED")?;

	// Second backup
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-12-29T19:42:11Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Get second backup stats
	let mut backup_sets = get_backup_sets(&backup_root)?;
	backup_sets.sort_by_key(|entry| entry.file_name());
	// Stats file is in parent directory, named after backup folder
	let backup_set_path = backup_sets[1].path();
	let backup_set_name = backup_set_path.file_name().unwrap().to_string_lossy();
	let stats =
		fs::read_to_string(Path::new(&backup_root).join(format!("{}-stats.txt", backup_set_name)))?;

	// Verify we got one of each type
	println!("Stats:\n{}", stats);
	assert_eq!(workload_count(&stats, "new"), 0, "Second backup");
	assert_eq!(workload_count(&stats, "unchanged"), 1, "unchanged.txt");
	assert_eq!(
		workload_count(&stats, "touched"),
		1,
		"mtime_change.txt has the same content"
	);
	assert_eq!(
		workload_count(&stats, "changed"),
		2,
		"size_change.txt and content_change.txt"
	);
	assert!(
		stats.contains("Hardlinked:       2 files"),
		"Should hardlink 2 files (unchanged.txt, mtime_change.txt)"
	);
	assert!(
		stats.contains("Copied:           2 files"),
		"Should copy 2 files (size_change.txt, content_change.txt)"
	);

	Ok(())
}

/// Files of one case in the design report's workload, from a stats file
fn workload_count(stats: &str, case: &str) -> u64 {
	let workload = stats
		.split_once("\nWorkload: ")
		.expect("Stats should have a workload")
		.1;
	let row = workload
		.lines()
		.find(|line| line.split_whitespace().next() == Some(case))
		.unwrap_or_else(|| panic!("No {case} row in workload:\n{workload}"));
	row.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn test_disk_space_reporting() -> io::Result<()> {
	// Set up source directory with test files
	let source = create_tmp_folder("disk_space_source")?;
	create_test_file(&source, "file1.txt", "test content 1")?;
	create_test_file(&source, "file2.txt", "test content 2")?;

	// Create backup destination
	let backup_root = create_tmp_folder("disk_space_backups")?;

	// Run backup command and capture output
	let output = disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.output()?;

	// Check that the command succeeded
	assert!(output.status.success(), "Backup command should succeed");

	// Convert stderr to string (all output goes to stderr)
	let stderr = String::from_utf8_lossy(&output.stderr);

	// Verify initial disk space reporting
	assert!(
		stderr.contains("Target disk space before backup:"),
		"Should report disk space before backup"
	);
	assert!(stderr.contains("Total:"), "Should report total disk space");
	assert!(
		stderr.contains("Available:"),
		"Should report available disk space"
	);
	assert!(stderr.contains("Used:"), "Should report used disk space");

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_hardlink_for_moved_file() -> Result<(), Box<dyn std::error::Error>> {
	// When a file is moved/renamed between backups, it should be hardlinked
	// to the previous backup's version (same content, different path)

	let source = create_tmp_folder("moved_file_source")?;
	let backup_root = create_tmp_folder("moved_file_backups")?;

	// Create a file at original location
	let original_content = "This file will be moved";
	create_test_file(&source, "original/file.txt", original_content)?;

	// First backup
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-12-30T06:22:48Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Get the first backup set path
	let backup_sets = get_backup_sets(&backup_root)?;
	assert_eq!(backup_sets.len(), 1, "Should have exactly one backup set");
	let first_backup = backup_sets[0].path();
	let first_backup_file = first_backup.join("original/file.txt");
	assert!(first_backup_file.exists(), "First backup file should exist");

	// Move the file in source (rename path, same content)
	fs::create_dir_all(Path::new(&source).join("new_location"))?;
	fs::rename(
		Path::new(&source).join("original/file.txt"),
		Path::new(&source).join("new_location/renamed.txt"),
	)?;
	fs::remove_dir(Path::new(&source).join("original"))?;

	// Second backup
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-12-31T21:08:17Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	// Find the second backup set
	let mut backup_sets = get_backup_sets(&backup_root)?;
	backup_sets.sort_by_key(|entry| entry.file_name());
	assert_eq!(backup_sets.len(), 2, "Should have exactly two backup sets");
	let second_backup = backup_sets[1].path();
	let second_backup_file = second_backup.join("new_location/renamed.txt");

	// Verify the moved file exists with correct content
	assert!(
		second_backup_file.exists(),
		"Moved file should exist in second backup"
	);
	assert_eq!(
		fs::read_to_string(&second_backup_file)?,
		original_content,
		"Content should match"
	);

	// Verify the file is hardlinked to the first backup (same inode = same physical file)
	let first_inode = get_inode(&first_backup_file)?;
	let second_inode = get_inode(&second_backup_file)?;
	assert_eq!(
		first_inode, second_inode,
		"Moved file should be hardlinked (same inode) to previous backup - content matches, just path changed"
	);

	Ok(())
}

#[test]
fn test_auto_delete_flag() -> io::Result<()> {
	// Set up source directory with test files
	let source = create_tmp_folder("auto_delete_source")?;
	create_test_file(&source, "file.txt", "test content")?;

	// Create backup destination
	let backup_root = create_tmp_folder("auto_delete_backups")?;

	// Run backup command WITH --auto-delete flag
	let output = disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--auto-delete")
		.output()?;

	// Check that the command succeeded
	assert!(
		output.status.success(),
		"Backup with auto-delete should succeed"
	);

	// Verify backup was created
	let sets = get_backup_sets(&backup_root)?;
	assert_eq!(sets.len(), 1, "Should have created one backup set");

	// Note: This test doesn't trigger actual disk-full conditions
	// Just-in-time deletion messaging would only appear if disk space was actually low
	// Per ADR-004, we accept the testing gap for E2E disk exhaustion scenarios

	Ok(())
}

/// Runs a backup at a fixed time, optionally pretending the backup disk only
/// has `available_bytes` free (with auto-delete on)
fn run_backup_with_space(
	source: &str,
	backup_root: &str,
	timestamp: &str,
	available_bytes: Option<u64>,
) -> io::Result<std::process::Output> {
	let mut cmd = disk_hog_backup_cmd();
	cmd.arg("--source")
		.arg(source)
		.arg("--destination")
		.arg(backup_root)
		.env("DHB_TEST_TIMESTAMP", timestamp);
	if let Some(bytes) = available_bytes {
		cmd.arg("--auto-delete")
			.env("DHB_TEST_AVAILABLE_BYTES", bytes.to_string());
	}
	cmd.output()
}

fn backup_set_names(backup_root: &str) -> io::Result<Vec<String>> {
	let mut names: Vec<String> = get_backup_sets(backup_root)?
		.iter()
		.map(|e| e.file_name().to_string_lossy().to_string())
		.collect();
	names.sort();
	Ok(names)
}

/// https://github.com/timabell/disk-hog-backup/issues/105
#[test]
fn test_auto_delete_deletes_old_sets_then_fails_clearly_when_still_full() -> io::Result<()> {
	let source = create_tmp_folder("auto_delete_full_source")?;
	let backup_root = create_tmp_folder("auto_delete_full_backups")?;
	for (content, timestamp) in [
		("v1", "2025-01-01T00:00:00Z"),
		("v2", "2025-06-01T00:00:00Z"),
		("v3", "2026-01-01T00:00:00Z"),
	] {
		create_test_file(&source, "file.txt", content)?;
		let output = run_backup_with_space(&source, &backup_root, timestamp, None)?;
		assert!(output.status.success());
	}

	// Changed file needs space, and the disk has none
	create_test_file(&source, "file.txt", "v4")?;
	let output = run_backup_with_space(&source, &backup_root, "2026-02-01T00:00:00Z", Some(0))?;

	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(!output.status.success(), "Backup should fail when full");
	assert!(
		stderr.contains("auto-delete has no backup sets left to delete"),
		"Should explain why it failed, got: {stderr}"
	);
	assert_eq!(
		backup_set_names(&backup_root)?,
		["dhb-set-20260101-000000"],
		"All but the most recent set should have been deleted"
	);
	for deleted in ["dhb-set-20250101-000000", "dhb-set-20250601-000000"] {
		assert!(
			!Path::new(&backup_root)
				.join(format!("{deleted}.md5"))
				.exists(),
			"MD5 list of deleted set {deleted} should be removed"
		);
	}
	Ok(())
}

#[test]
fn test_auto_delete_keeps_sets_when_only_unchanged_files_need_space() -> io::Result<()> {
	let source = create_tmp_folder("auto_delete_unchanged_source")?;
	let backup_root = create_tmp_folder("auto_delete_unchanged_backups")?;
	create_test_file(&source, "big.txt", &"x".repeat(10_000))?;
	for timestamp in ["2025-01-01T00:00:00Z", "2025-06-01T00:00:00Z"] {
		let output = run_backup_with_space(&source, &backup_root, timestamp, None)?;
		assert!(output.status.success());
	}

	// Enough for the MD5 list and headroom, not for copying big.txt.
	// It's unchanged so will be hardlinked, needing no space.
	let headroom = 64 * 1024 * 1024;
	let output = run_backup_with_space(
		&source,
		&backup_root,
		"2026-01-01T00:00:00Z",
		Some(headroom + 1000),
	)?;

	assert!(
		output.status.success(),
		"stderr: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	assert_eq!(
		backup_set_names(&backup_root)?,
		[
			"dhb-set-20250101-000000",
			"dhb-set-20250601-000000",
			"dhb-set-20260101-000000"
		],
		"No sets should be deleted to make room for hardlinks"
	);
	Ok(())
}

#[cfg(unix)]
#[test]
fn test_sparse_file_preservation() -> io::Result<()> {
	// Small files are written from memory; larger ones are streamed
	for memory_limit in ["64MiB", "64KiB"] {
		check_sparse_file_preservation(memory_limit)?;
	}
	Ok(())
}

fn check_sparse_file_preservation(memory_limit: &str) -> io::Result<()> {
	use std::io::{Seek, SeekFrom, Write};
	use std::os::unix::fs::MetadataExt;

	// Create source folder
	let source = create_tmp_folder("sparse_source")?;

	// Create a sparse file by writing data, seeking past a hole, then writing more data
	let sparse_file_path = Path::new(&source).join("sparse.bin");
	{
		let mut file = fs::File::create(&sparse_file_path)?;
		// Write 4KB of data at the start
		file.write_all(&[0xAA; 4096])?;
		// Seek past 1MB hole (don't write zeros)
		file.seek(SeekFrom::Current(1024 * 1024))?;
		// Write 4KB of data after the hole
		file.write_all(&[0xBB; 4096])?;
	}

	// Verify source file is sparse
	let src_metadata = fs::metadata(&sparse_file_path)?;
	let src_apparent_size = src_metadata.len();
	let src_blocks = src_metadata.blocks();
	let src_actual_size = src_blocks * 512;

	assert_eq!(
		src_apparent_size,
		4096 + 1024 * 1024 + 4096,
		"Source apparent size should be 4KB + 1MB + 4KB"
	);
	assert!(
		src_actual_size < src_apparent_size,
		"Source file should be sparse (actual {} < apparent {})",
		src_actual_size,
		src_apparent_size
	);

	// Create backup destination
	let backup_root = create_tmp_folder("sparse_backups")?;

	// Run backup
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--memory-limit")
		.arg(memory_limit)
		.assert()
		.success();

	// Find the backup set
	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	// Verify backup file exists and content matches
	let backed_up_file = backup_set.path().join("sparse.bin");
	assert!(backed_up_file.exists(), "Backup file should exist");

	// Verify content matches
	let src_content = fs::read(&sparse_file_path)?;
	let dst_content = fs::read(&backed_up_file)?;
	assert_eq!(src_content, dst_content, "File content should match");

	// Verify backup file is also sparse
	let dst_metadata = fs::metadata(&backed_up_file)?;
	let dst_apparent_size = dst_metadata.len();
	let dst_blocks = dst_metadata.blocks();
	let dst_actual_size = dst_blocks * 512;

	assert_eq!(
		dst_apparent_size, src_apparent_size,
		"Backup apparent size should match source"
	);
	assert!(
		dst_actual_size < dst_apparent_size,
		"Backup file should be sparse (actual {} < apparent {})",
		dst_actual_size,
		dst_apparent_size
	);

	// Verify hole was preserved (not just any sparse file, but similar sparseness)
	// Allow some variance due to filesystem block size differences
	let sparseness_ratio = dst_actual_size as f64 / src_actual_size as f64;
	assert!(
		sparseness_ratio < 2.0,
		"Backup sparseness should be similar to source (ratio: {})",
		sparseness_ratio
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_sparse_file_trailing_zeros() -> io::Result<()> {
	// Test that files with trailing zeros (hole at end) are handled correctly
	use std::io::{Seek, SeekFrom, Write};
	use std::os::unix::fs::MetadataExt;

	let source = create_tmp_folder("sparse_trailing_source")?;

	// Create file with data followed by trailing hole
	let sparse_file_path = Path::new(&source).join("trailing_sparse.bin");
	{
		let mut file = fs::File::create(&sparse_file_path)?;
		// Write 4KB of data at the start
		file.write_all(&[0xCC; 4096])?;
		// Seek to create 512KB trailing hole
		file.seek(SeekFrom::Current(512 * 1024))?;
		// Set file length without writing (creates trailing hole)
		file.set_len(4096 + 512 * 1024)?;
	}

	// Verify source is sparse with correct size
	let src_metadata = fs::metadata(&sparse_file_path)?;
	let expected_size = 4096 + 512 * 1024;
	assert_eq!(src_metadata.len(), expected_size as u64);
	assert!(
		src_metadata.blocks() * 512 < src_metadata.len(),
		"Source should be sparse"
	);

	let backup_root = create_tmp_folder("sparse_trailing_backups")?;

	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets.first().expect("Should have a backup set");
	let backed_up_file = backup_set.path().join("trailing_sparse.bin");

	// Verify backup has correct file size (trailing hole preserved)
	let dst_metadata = fs::metadata(&backed_up_file)?;
	assert_eq!(
		dst_metadata.len(),
		expected_size as u64,
		"Backup file size should match (trailing hole preserved)"
	);

	// Verify content matches
	let src_content = fs::read(&sparse_file_path)?;
	let dst_content = fs::read(&backed_up_file)?;
	assert_eq!(src_content, dst_content, "File content should match");

	// Verify backup is sparse
	assert!(
		dst_metadata.blocks() * 512 < dst_metadata.len(),
		"Backup should be sparse"
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_sparse_file_all_zeros() -> io::Result<()> {
	// Test that a file entirely of zeros becomes sparse in backup
	use std::os::unix::fs::MetadataExt;

	let source = create_tmp_folder("sparse_zeros_source")?;

	// Create a file of all zeros (64KB)
	let zeros_file_path = Path::new(&source).join("all_zeros.bin");
	fs::write(&zeros_file_path, vec![0u8; 64 * 1024])?;

	// Note: The source file won't be sparse since we wrote zeros
	// But the backup should be sparse since we detect zero blocks

	let backup_root = create_tmp_folder("sparse_zeros_backups")?;

	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets.first().expect("Should have a backup set");
	let backed_up_file = backup_set.path().join("all_zeros.bin");

	let dst_metadata = fs::metadata(&backed_up_file)?;

	// Verify file size is correct
	assert_eq!(dst_metadata.len(), 64 * 1024, "File size should be 64KB");

	// Verify backup is sparse (all zeros detected and written as hole)
	assert!(
		dst_metadata.blocks() * 512 < dst_metadata.len(),
		"Backup of all-zeros file should be sparse (blocks: {}, apparent: {})",
		dst_metadata.blocks() * 512,
		dst_metadata.len()
	);

	// Verify content is all zeros
	let content = fs::read(&backed_up_file)?;
	assert!(
		content.iter().all(|&b| b == 0),
		"Content should be all zeros"
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_non_sparse_file_unchanged() -> io::Result<()> {
	// Test that files with no zeros are backed up normally (no regression)

	let source = create_tmp_folder("non_sparse_source")?;

	// Create a file with no zeros (random-ish data)
	let data: Vec<u8> = (0..64 * 1024)
		.map(|i| ((i * 7 + 13) % 255 + 1) as u8)
		.collect();
	let file_path = Path::new(&source).join("no_zeros.bin");
	fs::write(&file_path, &data)?;

	let backup_root = create_tmp_folder("non_sparse_backups")?;

	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	let backup_sets = get_backup_sets(&backup_root)?;
	let backup_set = backup_sets.first().expect("Should have a backup set");
	let backed_up_file = backup_set.path().join("no_zeros.bin");

	// Verify content matches exactly
	let backed_up_content = fs::read(&backed_up_file)?;
	assert_eq!(data, backed_up_content, "Content should match exactly");

	// File without zeros should not be sparse
	let dst_metadata = fs::metadata(&backed_up_file)?;
	assert_eq!(dst_metadata.len(), 64 * 1024, "File size should be 64KB");

	// With no zero blocks, file should not be sparse
	// (blocks * 512 should be >= file size, accounting for filesystem overhead)
	// We don't assert non-sparseness as some filesystems may compress, but content must match

	Ok(())
}

#[test]
fn test_interrupted_backup_leaves_wip_folder() -> io::Result<()> {
	// Test that an interrupted backup leaves a wip_ folder (not renamed to final name).
	// This ensures users can identify incomplete backups.

	let source = create_tmp_folder("interrupted_source")?;
	create_test_file(&source, "file1.txt", "content 1")?;
	create_test_file(&source, "file2.txt", "content 2")?;
	create_test_file(&source, "file3.txt", "content 3")?;

	let backup_root = create_tmp_folder("interrupted_backups")?;

	// Set env var to abort after 1 file
	let output = disk_hog_backup_cmd()
		.env("DHB_TEST_ABORT_AFTER_FILES", "1")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.output()?;

	// Backup should have failed
	assert!(
		!output.status.success(),
		"Backup should fail when test abort is triggered"
	);

	// Verify wip_ folder exists (incomplete backup)
	let wip_entries: Vec<_> = fs::read_dir(&backup_root)?
		.filter_map(Result::ok)
		.filter(|e| e.file_name().to_string_lossy().starts_with("wip_"))
		.collect();
	assert!(
		!wip_entries.is_empty(),
		"Interrupted backup should leave wip_ folder"
	);

	// Verify no completed backup exists
	let backup_sets = get_backup_sets(&backup_root)?;
	assert!(
		backup_sets.is_empty(),
		"Should not have any completed backup sets after interruption"
	);

	Ok(())
}

fn run_backup_at(source: &str, backup_root: &str, timestamp: &str) -> assert_cmd::assert::Assert {
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", timestamp)
		.arg("--source")
		.arg(source)
		.arg("--destination")
		.arg(backup_root)
		.assert()
}

#[test]
fn test_duplicates_within_one_backup_are_linked() -> io::Result<()> {
	let source = create_tmp_folder("dup_source")?;
	let backup_root = create_tmp_folder("dup_backups")?;
	create_test_file(&source, "a/photo.jpg", "same picture")?;
	create_test_file(&source, "b/copy of photo.jpg", "same picture")?;
	create_test_file(&source, "other.txt", "different")?;
	// Copied keeping the mtime, like cp -p
	set_mtime(&source, "a/photo.jpg", 1_700_000_000)?;
	set_mtime(&source, "b/copy of photo.jpg", 1_700_000_000)?;

	run_backup_at(&source, &backup_root, "2026-02-01T10:00:00Z").success();

	let set = Path::new(&backup_root).join("dhb-set-20260201-100000");
	assert_eq!(
		get_inode(&set.join("a/photo.jpg"))?,
		get_inode(&set.join("b/copy of photo.jpg"))?,
		"Identical files in one backup should share a copy"
	);
	assert_eq!(
		fs::read_to_string(set.join("b/copy of photo.jpg"))?,
		"same picture"
	);
	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260201-100000-stats.txt"))?;
	assert_eq!(workload_count(&stats, "duplicate"), 1);
	assert_eq!(workload_count(&stats, "new"), 2);
	Ok(())
}

fn set_mtime(base_folder: &str, path: &str, secs: u64) -> io::Result<()> {
	fs::File::options()
		.write(true)
		.open(Path::new(base_folder).join(path))?
		.set_modified(time::SystemTime::UNIX_EPOCH + time::Duration::from_secs(secs))
}

#[test]
fn test_copies_with_different_mtimes_stay_unchanged() -> io::Result<()> {
	// Linking the copies would make them share one mtime, so one would
	// always look changed, and fixing it would break the other
	let source = create_tmp_folder("dup_mtime_source")?;
	let backup_root = create_tmp_folder("dup_mtime_backups")?;
	create_test_file(&source, "original.txt", "same content")?;
	create_test_file(&source, "copy.txt", "same content")?;
	set_mtime(&source, "original.txt", 1_700_000_000)?;
	set_mtime(&source, "copy.txt", 1_800_000_000)?;

	run_backup_at(&source, &backup_root, "2026-04-01T10:00:00Z").success();
	run_backup_at(&source, &backup_root, "2026-04-02T10:00:00Z").success();

	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260402-100000-stats.txt"))?;
	assert_eq!(
		workload_count(&stats, "unchanged"),
		2,
		"Both should be unchanged on the next backup:\n{stats}"
	);
	let set = Path::new(&backup_root).join("dhb-set-20260402-100000");
	for (name, secs) in [("original.txt", 1_700_000_000), ("copy.txt", 1_800_000_000)] {
		assert_eq!(
			fs::metadata(set.join(name))?.modified()?,
			time::SystemTime::UNIX_EPOCH + time::Duration::from_secs(secs),
			"{name} should keep its own mtime"
		);
	}
	Ok(())
}

#[test]
fn test_touching_one_of_two_linked_duplicates_settles() -> io::Result<()> {
	let source = create_tmp_folder("dup_touch_source")?;
	let backup_root = create_tmp_folder("dup_touch_backups")?;
	create_test_file(&source, "a.txt", "same content")?;
	create_test_file(&source, "b.txt", "same content")?;
	set_mtime(&source, "a.txt", 1_700_000_000)?;
	set_mtime(&source, "b.txt", 1_700_000_000)?;
	run_backup_at(&source, &backup_root, "2026-05-01T10:00:00Z").success();

	// One copy changes mtime; the two can no longer share an inode
	set_mtime(&source, "b.txt", 1_800_000_000)?;
	run_backup_at(&source, &backup_root, "2026-05-02T10:00:00Z").success();
	run_backup_at(&source, &backup_root, "2026-05-03T10:00:00Z").success();

	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260503-100000-stats.txt"))?;
	assert_eq!(
		workload_count(&stats, "unchanged"),
		2,
		"Both should be unchanged once settled:\n{stats}"
	);
	Ok(())
}

#[test]
fn test_large_files_whose_content_exists_are_linked() -> io::Result<()> {
	// Over the memory limit a file is written while it's hashed, then
	// replaced by a link if its content turns out to be backed up already
	let source = create_tmp_folder("large_source")?;
	let backup_root = create_tmp_folder("large_backups")?;
	let content = "large file content ".repeat(1000);
	create_test_file(&source, "videos/clip.mp4", &content)?;
	create_test_file(&source, "videos/clip copy.mp4", &content)?;
	set_mtime(&source, "videos/clip.mp4", 1_700_000_000)?;
	set_mtime(&source, "videos/clip copy.mp4", 1_700_000_000)?;

	let backup = |timestamp: &str| {
		disk_hog_backup_cmd()
			.env("DHB_TEST_TIMESTAMP", timestamp)
			.arg("--source")
			.arg(&source)
			.arg("--destination")
			.arg(&backup_root)
			.arg("--memory-limit")
			.arg("1KiB")
			.assert()
			.success()
	};
	backup("2026-03-01T10:00:00Z");

	// Rename the folder, so the files can only be found by content
	fs::rename(
		Path::new(&source).join("videos"),
		Path::new(&source).join("films"),
	)?;
	backup("2026-03-02T10:00:00Z");

	let first = Path::new(&backup_root).join("dhb-set-20260301-100000");
	let second = Path::new(&backup_root).join("dhb-set-20260302-100000");
	let original = get_inode(&first.join("videos/clip.mp4"))?;
	assert_eq!(
		get_inode(&first.join("videos/clip copy.mp4"))?,
		original,
		"Large duplicate within one backup should be linked"
	);
	for name in ["films/clip.mp4", "films/clip copy.mp4"] {
		assert_eq!(
			get_inode(&second.join(name))?,
			original,
			"Moved large file {name} should be linked"
		);
		assert_eq!(fs::read_to_string(second.join(name))?, content);
	}
	let leftovers: Vec<_> = fs::read_dir(second.join("films"))?
		.map(|e| e.unwrap().file_name())
		.filter(|n| !n.to_string_lossy().ends_with(".mp4"))
		.collect();
	assert!(
		leftovers.is_empty(),
		"No temporary files left: {leftovers:?}"
	);

	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260302-100000-stats.txt"))?;
	assert_eq!(workload_count(&stats, "moved"), 2);
	assert!(
		stats.contains(&format!("\n  {} bytes", content.len() * 2)),
		"Both copies should be counted as wasted writes:\n{stats}"
	);
	Ok(())
}

#[test]
fn test_backup_with_frequent_flushes() -> io::Result<()> {
	let source = create_tmp_folder("flush_source")?;
	let backup_root = create_tmp_folder("flush_backups")?;
	let content: String = (0..20_000).map(|i| format!("{i},")).collect();
	create_test_file(&source, "streamed.txt", &content)?;
	create_test_file(&source, "small.txt", "small")?;

	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--memory-limit")
		.arg("4KiB")
		.arg("--flush-interval")
		.arg("8KiB")
		.assert()
		.success();

	let set = get_backup_sets(&backup_root)?[0].path();
	assert_eq!(fs::read_to_string(set.join("streamed.txt"))?, content);
	assert_eq!(fs::read_to_string(set.join("small.txt"))?, "small");
	Ok(())
}

#[test]
fn test_fails_early_when_existing_set_has_no_md5_list() -> io::Result<()> {
	// Without the MD5 list we can't hardlink, so we'd silently copy everything.
	let source = create_tmp_folder("no_md5_source")?;
	let backup_root = create_tmp_folder("no_md5_backups")?;
	create_test_file(&source, "file.txt", "content")?;

	run_backup_at(&source, &backup_root, "2026-01-01T10:00:00Z").success();
	fs::remove_file(Path::new(&backup_root).join("dhb-set-20260101-100000.md5"))?;

	let output = run_backup_at(&source, &backup_root, "2026-01-02T10:00:00Z")
		.failure()
		.get_output()
		.clone();
	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(
		stderr.contains("dhb-set-20260101-100000"),
		"Error should name the set missing its MD5 list, got:\n{}",
		stderr
	);
	assert!(
		stderr.contains("MD5 list"),
		"Error should explain the MD5 list is missing, got:\n{}",
		stderr
	);

	// Early: nothing should have been written for the new backup
	let leftovers: Vec<_> = fs::read_dir(&backup_root)?
		.filter_map(Result::ok)
		.map(|e| e.file_name().to_string_lossy().to_string())
		.filter(|n| n.contains("20260102"))
		.collect();
	assert!(
		leftovers.is_empty(),
		"Should fail before creating anything for the new set, found {:?}",
		leftovers
	);

	Ok(())
}

#[cfg(unix)]
#[test]
fn test_hardlinks_from_older_set_not_just_latest() -> Result<(), Box<dyn std::error::Error>> {
	// A file missing from the latest set but present in an older one should be linked
	let source = create_tmp_folder("older_set_source")?;
	let other_source = create_tmp_folder("older_set_other_source")?;
	let backup_root = create_tmp_folder("older_set_backups")?;
	create_test_file(&source, "photos/pic.jpg", "picture content")?;
	create_test_file(&source, "renamed/before.txt", "moved content")?;
	create_test_file(&other_source, "unrelated.txt", "unrelated")?;

	run_backup_at(&source, &backup_root, "2026-01-01T10:00:00Z").success();
	// Latest set doesn't contain the files at all
	run_backup_at(&other_source, &backup_root, "2026-01-02T10:00:00Z").success();

	// Move one file so it can only be found by content
	fs::create_dir_all(Path::new(&source).join("elsewhere"))?;
	fs::rename(
		Path::new(&source).join("renamed/before.txt"),
		Path::new(&source).join("elsewhere/after.txt"),
	)?;

	let output = run_backup_at(&source, &backup_root, "2026-01-03T10:00:00Z")
		.success()
		.get_output()
		.clone();
	let stderr = String::from_utf8_lossy(&output.stderr);

	let first_set = Path::new(&backup_root).join("dhb-set-20260101-100000");
	let third_set = Path::new(&backup_root).join("dhb-set-20260103-100000");
	assert_eq!(
		get_inode(&first_set.join("photos/pic.jpg"))?,
		get_inode(&third_set.join("photos/pic.jpg"))?,
		"Same path in older set should be hardlinked"
	);
	assert_eq!(
		get_inode(&first_set.join("renamed/before.txt"))?,
		get_inode(&third_set.join("elsewhere/after.txt"))?,
		"Moved file found in older set should be hardlinked"
	);

	// Output should say which set it linked from
	let pic_line = stderr
		.lines()
		.find(|l| l.contains(" linked ") && l.contains("pic.jpg"))
		.unwrap_or_else(|| panic!("No hardlink line for pic.jpg in:\n{}", stderr));
	assert!(
		pic_line.contains("dhb-set-20260101-100000"),
		"Hardlink output should name the source set: {}",
		pic_line
	);
	let moved_line = stderr
		.lines()
		.find(|l| l.contains(" linked ") && l.contains("after.txt"))
		.unwrap_or_else(|| panic!("No hardlink line for after.txt in:\n{}", stderr));
	assert!(
		moved_line.contains("dhb-set-20260101-100000"),
		"Hardlink output should name the source set: {}",
		moved_line
	);

	// Stats should list the sets on this disk and which disk it was
	// (sets live on rotated disks)
	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260103-100000-stats.txt"))?;
	println!("Stats:\n{}", stats);
	assert!(stats.contains("Existing Backup Sets on Disk: 2"));
	assert!(stats.contains("  dhb-set-20260102-100000\n  dhb-set-20260101-100000\n"));
	assert!(stats.contains("Backup Disk:"));
	assert!(stats.contains("  UUID:"));
	Ok(())
}

#[cfg(unix)]
#[test]
fn test_hardlinked_file_metadata_matches_source() -> Result<(), Box<dyn std::error::Error>> {
	// Matching content is always hardlinked; the shared inode's metadata is
	// updated to match the source being backed up
	use std::os::unix::fs::PermissionsExt;

	let source = create_tmp_folder("hardlink_meta_source")?;
	let backup_root = create_tmp_folder("hardlink_meta_backups")?;
	create_test_file(&source, "chmodded.txt", "chmodded content")?;
	create_test_file(&source, "old/moved.txt", "moved content")?;
	let chmodded = Path::new(&source).join("chmodded.txt");
	fs::set_permissions(&chmodded, fs::Permissions::from_mode(0o644))?;

	run_backup_at(&source, &backup_root, "2026-01-01T10:00:00Z").success();

	// Permissions change only (mtime untouched, so the mtime+size shortcut applies)
	fs::set_permissions(&chmodded, fs::Permissions::from_mode(0o600))?;
	// Move, change permissions and mtime
	fs::create_dir_all(Path::new(&source).join("new"))?;
	let moved = Path::new(&source).join("new/moved.txt");
	fs::rename(Path::new(&source).join("old/moved.txt"), &moved)?;
	fs::set_permissions(&moved, fs::Permissions::from_mode(0o640))?;
	let new_mtime = time::SystemTime::UNIX_EPOCH + time::Duration::from_secs(1_700_000_000);
	fs::File::options()
		.write(true)
		.open(&moved)?
		.set_modified(new_mtime)?;

	run_backup_at(&source, &backup_root, "2026-01-02T10:00:00Z").success();

	let first_set = Path::new(&backup_root).join("dhb-set-20260101-100000");
	let second_set = Path::new(&backup_root).join("dhb-set-20260102-100000");

	let backed_up = second_set.join("chmodded.txt");
	assert_eq!(
		get_inode(&first_set.join("chmodded.txt"))?,
		get_inode(&backed_up)?,
		"Same content should be hardlinked"
	);
	assert_eq!(
		fs::metadata(&backed_up)?.permissions().mode() & 0o777,
		0o600,
		"Hardlinked file should have the source's permissions"
	);

	let backed_up = second_set.join("new/moved.txt");
	assert_eq!(
		get_inode(&first_set.join("old/moved.txt"))?,
		get_inode(&backed_up)?,
		"Moved file with same content should be hardlinked"
	);
	assert_eq!(
		fs::metadata(&backed_up)?.permissions().mode() & 0o777,
		0o640,
		"Hardlinked moved file should have the source's permissions"
	);
	assert_eq!(
		fs::metadata(&backed_up)?.modified()?,
		new_mtime,
		"Hardlinked moved file should have the source's mtime"
	);
	Ok(())
}

#[test]
fn test_no_size_check_skips_size_calculation() -> io::Result<()> {
	// https://github.com/timabell/disk-hog-backup/issues/84
	let source = create_tmp_folder("no_size_check_source")?;
	let backup_root = create_tmp_folder("no_size_check_backups")?;
	create_test_file(&source, "file.txt", "content")?;

	let output = disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2026-01-01T10:00:00Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--no-size-check")
		.output()?;
	assert!(output.status.success());
	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(
		!stderr.contains("Calculating total size"),
		"Size calculation should be skipped:\n{}",
		stderr
	);

	let set = Path::new(&backup_root).join("dhb-set-20260101-100000");
	assert_eq!(fs::read_to_string(set.join("file.txt"))?, "content");
	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260101-100000-stats.txt"))?;
	assert!(stats.contains("Size Calc: skipped"), "Stats:\n{}", stats);
	Ok(())
}

#[test]
fn test_full_hash_detects_change_hidden_by_restored_mtime() -> Result<(), Box<dyn std::error::Error>>
{
	// Content changed but size and mtime are the same as the backed up copy,
	// so only hashing can tell it changed.
	// https://github.com/timabell/disk-hog-backup/issues/85
	let source = create_tmp_folder("full_hash_source")?;
	let backup_root = create_tmp_folder("full_hash_backups")?;
	create_test_file(&source, "sneaky.txt", "original")?;
	let sneaky = Path::new(&source).join("sneaky.txt");

	run_backup_at(&source, &backup_root, "2026-01-01T10:00:00Z").success();

	let mtime = fs::metadata(&sneaky)?.modified()?;
	fs::write(&sneaky, "MODIFIED")?; // same length
	fs::File::options()
		.write(true)
		.open(&sneaky)?
		.set_modified(mtime)?;

	// Default: matching size and mtime are trusted, so the stale copy is linked
	run_backup_at(&source, &backup_root, "2026-01-02T10:00:00Z").success();
	let first = Path::new(&backup_root).join("dhb-set-20260101-100000/sneaky.txt");
	let second = Path::new(&backup_root).join("dhb-set-20260102-100000/sneaky.txt");
	assert_eq!(get_inode(&first)?, get_inode(&second)?);
	assert_eq!(fs::read_to_string(&second)?, "original");

	// --full-hash: the changed content is noticed and copied
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2026-01-03T10:00:00Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--full-hash")
		.assert()
		.success();
	let third = Path::new(&backup_root).join("dhb-set-20260103-100000/sneaky.txt");
	assert_ne!(get_inode(&first)?, get_inode(&third)?);
	assert_eq!(fs::read_to_string(&third)?, "MODIFIED");

	Ok(())
}

#[test]
fn test_full_hash_still_hardlinks_unchanged_files() -> Result<(), Box<dyn std::error::Error>> {
	let source = create_tmp_folder("full_hash_unchanged_source")?;
	let backup_root = create_tmp_folder("full_hash_unchanged_backups")?;
	create_test_file(&source, "same.txt", "unchanged content")?;

	run_backup_at(&source, &backup_root, "2026-01-01T10:00:00Z").success();
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2026-01-02T10:00:00Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--full-hash")
		.assert()
		.success();

	let first = Path::new(&backup_root).join("dhb-set-20260101-100000/same.txt");
	let second = Path::new(&backup_root).join("dhb-set-20260102-100000/same.txt");
	assert_eq!(get_inode(&first)?, get_inode(&second)?);

	Ok(())
}

/// Whether the tests are running as root, which can read files regardless of
/// their permissions so permission-denied cases can't be set up.
#[cfg(unix)]
fn running_as_root() -> bool {
	fs::read_to_string("/proc/self/status")
		.ok()
		.and_then(|status| {
			status
				.lines()
				.find(|line| line.starts_with("Uid:"))
				.and_then(|line| line.split_whitespace().nth(2).map(|euid| euid == "0"))
		})
		.unwrap_or(false)
}

/// Restores a path's permissions when dropped so temp folders can be cleaned
/// up even if the test fails part way through.
#[cfg(unix)]
struct RestorePermissions(std::path::PathBuf, u32);

#[cfg(unix)]
impl Drop for RestorePermissions {
	fn drop(&mut self) {
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(self.1));
	}
}

/// Regression test for https://github.com/timabell/disk-hog-backup/issues/89
/// Unreadable files and folders are skipped and reported, and the rest of the
/// backup still completes.
#[cfg(unix)]
#[test]
fn test_backup_skips_inaccessible_files_and_folders() -> io::Result<()> {
	use std::os::unix::fs::PermissionsExt;

	assert!(
		!running_as_root(),
		"This test can't run as root: root can read files regardless of their permissions, so unreadable files can't be set up. Run the tests as an ordinary user."
	);

	let source = create_tmp_folder("source_inaccessible")?;
	create_test_file(&source, "readable.txt", "readable")?;
	create_test_file(&source, "unreadable.txt", "secret")?;
	create_test_file(&source, "locked/hidden.txt", "hidden")?;
	create_test_file(&source, "open/nested.txt", "nested")?;

	let unreadable_file = Path::new(&source).join("unreadable.txt");
	let locked_dir = Path::new(&source).join("locked");
	fs::set_permissions(&unreadable_file, fs::Permissions::from_mode(0o000))?;
	let _restore_file = RestorePermissions(unreadable_file.clone(), 0o644);
	fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000))?;
	let _restore_dir = RestorePermissions(locked_dir.clone(), 0o755);

	let backup_root = create_tmp_folder("backups_inaccessible")?;
	let output = run_backup_at(&source, &backup_root, "2025-01-01T00:00:00Z")
		.success()
		.get_output()
		.clone();
	let stderr = String::from_utf8_lossy(&output.stderr);

	let backup_set = Path::new(&backup_root).join("dhb-set-20250101-000000");
	assert_eq!(
		fs::read_to_string(backup_set.join("readable.txt"))?,
		"readable"
	);
	assert_eq!(
		fs::read_to_string(backup_set.join("open/nested.txt"))?,
		"nested"
	);

	assert!(
		!backup_set.join("unreadable.txt").exists(),
		"Unreadable file should not be in the backup"
	);
	assert!(
		!backup_set.join("locked/hidden.txt").exists(),
		"Contents of unreadable folder should not be in the backup"
	);

	let warning = stderr
		.split("paths were inaccessible (permission denied)")
		.nth(1)
		.unwrap_or_else(|| panic!("Should warn about inaccessible paths, got:\n{}", stderr));
	assert!(
		warning.contains(&unreadable_file.display().to_string()),
		"Should list the unreadable file, got:\n{}",
		warning
	);
	assert!(
		warning.contains(&locked_dir.display().to_string()),
		"Should list the unreadable folder, got:\n{}",
		warning
	);

	Ok(())
}

#[test]
fn test_nested_dhbignore_files() -> io::Result<()> {
	// Arrange
	let source = create_tmp_folder("source_nested_ignore")?;
	let destination = create_tmp_folder("backups_nested_ignore")?;

	create_test_file(
		&source,
		".dhbignore",
		r#"
*.root-ignored
*.log
"#,
	)?;
	create_test_file(
		&source,
		"sub/.dhbignore",
		r#"
# applies anywhere within sub/
*.sub-ignored
cache/
# relative to sub/, not the source root
/local-only.txt
deeper/specific.txt
# re-include something the root ignores
!keep.log
"#,
	)?;

	let ignored_files = vec![
		// root patterns still apply in subdirectories
		"a.root-ignored",
		"sub/a.root-ignored",
		"sub/deeper/a.root-ignored",
		"other/a.root-ignored",
		"unimportant.log",
		"sub/unimportant.log",
		// nested patterns apply within their subtree
		"sub/a.sub-ignored",
		"sub/deeper/a.sub-ignored",
		"sub/cache/thing.txt",
		"sub/deeper/cache/thing.txt",
		// anchored nested patterns are relative to their .dhbignore
		"sub/local-only.txt",
		"sub/deeper/specific.txt",
	];
	for path in &ignored_files {
		create_test_file(&source, path, "ignored file")?;
	}

	let kept_files = vec![
		// nested patterns don't apply to the parent or siblings
		"a.sub-ignored",
		"other/a.sub-ignored",
		"cache-not-dir/thing.txt",
		"other/cache/thing.txt",
		// anchored nested patterns don't apply elsewhere
		"local-only.txt",
		"sub/deeper/local-only.txt",
		"other/local-only.txt",
		"deeper/specific.txt",
		"sub/other/deeper/specific.txt",
		// nested negation overrides root pattern within its subtree only
		"sub/keep.log",
		"sub/deeper/keep.log",
	];
	for path in &kept_files {
		create_test_file(&source, path, "kept file")?;
	}
	create_test_file(&source, "keep.log", "ignored at root")?;

	// Act
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&destination)
		.assert()
		.success();

	// Assert
	let backup_sets = get_backup_sets(&destination)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	assert!(
		!backup_set.path().join("keep.log").exists(),
		"'keep.log' at the root should still be ignored by the root *.log"
	);
	assert!(
		backup_set.path().join("sub/.dhbignore").exists(),
		"the nested .dhbignore itself should be backed up"
	);
	for path in ignored_files {
		assert!(
			!backup_set.path().join(path).exists(),
			"'{}' should be ignored",
			path
		);
	}
	for path in kept_files {
		assert!(
			backup_set.path().join(path).exists(),
			"'{}' should be kept",
			path
		);
	}

	Ok(())
}
