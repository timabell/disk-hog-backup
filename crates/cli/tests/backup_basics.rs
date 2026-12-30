//! Backing up files, folders and symlinks, what is skipped, and how a run starts and ends

mod common;

#[cfg(unix)]
use common::{RestorePermissions, running_as_root};
use common::{
	create_test_file, create_tmp_folder, disk_hog_backup_cmd, get_backup_sets, run_backup_at,
};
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

	// Extract set name from stderr, where all the output goes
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
	create_test_file(target_dir.to_str().unwrap(), "target.txt", "target content")?;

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

// Making symlinks on Windows needs Developer Mode or an administrator
#[cfg(unix)]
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

#[test]
fn test_fails_early_when_a_set_folder_name_is_not_a_date() -> io::Result<()> {
	// A set renamed by hand would otherwise be neither linked to nor
	// auto-deleted, without a word
	let source = create_tmp_folder("bad_set_name_source")?;
	let backup_root = create_tmp_folder("bad_set_name_backups")?;
	create_test_file(&source, "file.txt", "content")?;
	run_backup_at(&source, &backup_root, "2026-01-01T10:00:00Z").success();
	fs::rename(
		Path::new(&backup_root).join("dhb-set-20260101-100000"),
		Path::new(&backup_root).join("dhb-set-before-reinstall"),
	)?;

	let output = run_backup_at(&source, &backup_root, "2026-01-02T10:00:00Z")
		.failure()
		.get_output()
		.clone();
	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(
		stderr.contains("'dhb-set-before-reinstall' is not a valid backup set name"),
		"Error should name the folder, got:\n{stderr}"
	);
	let leftovers: Vec<_> = fs::read_dir(&backup_root)?
		.filter_map(Result::ok)
		.map(|e| e.file_name().to_string_lossy().to_string())
		.filter(|n| n.contains("20260102"))
		.collect();
	assert!(
		leftovers.is_empty(),
		"Should fail before creating anything for the new set, found {leftovers:?}"
	);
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

	// Repeated after the summary, so they aren't lost in the scrollback
	let after_summary = stderr
		.split("Backup Summary")
		.nth(1)
		.unwrap_or_else(|| panic!("Should show the summary, got:\n{}", stderr));
	let warnings = after_summary
		.split("Warnings (2):")
		.nth(1)
		.unwrap_or_else(|| panic!("Should list 2 warnings at the end, got:\n{}", stderr));
	assert!(
		warnings.contains(&format!(
			"Permission denied, file not backed up: {}",
			unreadable_file.display()
		)),
		"Should list the unreadable file, got:\n{}",
		warnings
	);
	assert!(
		warnings.contains(&format!(
			"Permission denied, directory not backed up: {}",
			locked_dir.display()
		)),
		"Should list the unreadable folder, got:\n{}",
		warnings
	);

	Ok(())
}

/// A failed backup still lists the warnings from before it failed, with the
/// error
#[cfg(unix)]
#[test]
fn test_failed_backup_lists_its_warnings_with_the_error() -> io::Result<()> {
	use std::os::unix::fs::PermissionsExt;

	assert!(
		!running_as_root(),
		"This test can't run as root: root can read files regardless of their permissions, so unreadable files can't be set up. Run the tests as an ordinary user."
	);

	let source = create_tmp_folder("source_failed_warnings")?;
	create_test_file(&source, "readable.txt", "readable")?;
	create_test_file(&source, "unreadable.txt", "secret")?;
	let unreadable_file = Path::new(&source).join("unreadable.txt");
	fs::set_permissions(&unreadable_file, fs::Permissions::from_mode(0o000))?;
	let _restore_file = RestorePermissions(unreadable_file.clone(), 0o644);

	// The set's folder can be written to, but the backup folder can't, so
	// the backup fails at the end, saving the MD5 list beside the set
	let backup_root = create_tmp_folder("backups_failed_warnings")?;
	fs::create_dir(Path::new(&backup_root).join("wip_dhb-set-20250101-000000"))?;
	let log = Path::new(&backup_root).join("wip_dhb-set-20250101-000000.log");
	fs::write(&log, "")?;
	fs::set_permissions(&backup_root, fs::Permissions::from_mode(0o555))?;
	let _restore_root = RestorePermissions(backup_root.clone().into(), 0o755);

	let output = run_backup_at(&source, &backup_root, "2025-01-01T00:00:00Z")
		.failure()
		.get_output()
		.clone();
	let stderr = String::from_utf8_lossy(&output.stderr);

	let end = stderr
		.split("Warnings (1):")
		.nth(1)
		.unwrap_or_else(|| panic!("Should list the warning at the end, got:\n{}", stderr));
	let (warnings, error) = end
		.split_once("Backup failed:")
		.unwrap_or_else(|| panic!("Should give the error after the warnings, got:\n{}", stderr));
	assert!(
		warnings.contains(&format!(
			"Permission denied, file not backed up: {}",
			unreadable_file.display()
		)),
		"Should list the unreadable file, got:\n{}",
		stderr
	);
	let md5_list = Path::new(&backup_root).join("dhb-set-20250101-000000.md5");
	assert!(
		error.contains(&format!("{}: Permission denied", md5_list.display())),
		"Should say which file it couldn't write, and why, got:\n{}",
		stderr
	);

	// The unfinished set's log ends the same way
	let log = fs::read_to_string(&log)?;
	let log_end = log
		.split("Warnings (1):")
		.nth(1)
		.unwrap_or_else(|| panic!("The log should list the warning, got:\n{}", log));
	assert!(
		log_end.contains(&format!(
			"Backup failed: {}: Permission denied",
			md5_list.display()
		)),
		"The log should end with the error, got:\n{}",
		log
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
fn test_plain_output_doesnt_add_up_the_source_first() -> io::Result<()> {
	// Only the dashboard shows a percentage and ETA, so only it needs the
	// total (https://github.com/timabell/disk-hog-backup/issues/84)
	let source = create_tmp_folder("no_size_check_source")?;
	let backup_root = create_tmp_folder("no_size_check_backups")?;
	create_test_file(&source, "file.txt", "content")?;

	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2026-01-01T10:00:00Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success();

	let set = Path::new(&backup_root).join("dhb-set-20260101-100000");
	assert_eq!(fs::read_to_string(set.join("file.txt"))?, "content");
	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260101-100000-stats.txt"))?;
	assert!(stats.contains("Size Calc: skipped"), "Stats:\n{}", stats);
	Ok(())
}

#[test]
fn test_size_check_adds_up_the_source_first() -> io::Result<()> {
	let source = create_tmp_folder("size_check_source")?;
	let backup_root = create_tmp_folder("size_check_backups")?;
	create_test_file(&source, "file.txt", "content")?;
	create_test_file(&source, "sub/other.txt", "more")?;

	let output = disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2026-01-01T10:00:00Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.arg("--size-check")
		.output()?;
	assert!(output.status.success());
	let stderr = String::from_utf8_lossy(&output.stderr);
	let added_up = stderr.find("Total size: 11 B (11 bytes, 2 files)");
	let first_file = stderr.find("  new       copied");
	assert!(
		added_up.is_some() && added_up < first_file,
		"The source should be added up before anything is backed up:\n{}",
		stderr
	);

	let stats =
		fs::read_to_string(Path::new(&backup_root).join("dhb-set-20260101-100000-stats.txt"))?;
	assert!(
		regex::Regex::new(r"Size Calc: \d\d:\d\d:\d\d\.\d{3}")
			.unwrap()
			.is_match(&stats),
		"Stats:\n{}",
		stats
	);
	Ok(())
}

#[cfg(unix)]
#[test]
fn test_ctrl_c_stops_at_once_leaving_the_wip_set() -> io::Result<()> {
	use std::io::{BufRead, BufReader, Read};
	use std::os::unix::process::ExitStatusExt;
	use std::process::{Command, Stdio};

	let source = create_tmp_folder("ctrl_c_source")?;
	let backup_root = create_tmp_folder("ctrl_c_backups")?;
	for i in 0..100 {
		create_test_file(&source, &format!("file{i:03}.txt"), &format!("content {i}"))?;
	}

	let mut child = Command::new(assert_cmd::cargo::cargo_bin!("disk-hog-backup"))
		.args(["--source", &source, "--destination", &backup_root])
		.env("DHB_TEST_FILE_DELAY_MS", "50")
		.stderr(Stdio::piped())
		.spawn()?;
	let mut stderr = BufReader::new(child.stderr.take().expect("piped"));
	let mut seen = String::new();
	let mut line = String::new();
	while stderr.read_line(&mut line)? > 0 {
		seen.push_str(&line);
		if line.contains(" copied ") {
			break;
		}
		line.clear();
	}
	let killed = Command::new("kill")
		.args(["-INT", &child.id().to_string()])
		.status()?;
	assert!(killed.success());
	stderr.read_to_string(&mut seen)?;
	let status = child.wait()?;

	// Stopped by the signal itself, which shells report as 130
	assert_eq!(status.signal(), Some(libc::SIGINT), "output:\n{seen}");
	let copied = seen.lines().filter(|l| l.contains(" copied ")).count();
	assert!(copied < 100, "should stop part way, copied {copied}");
	let names: Vec<String> = fs::read_dir(&backup_root)?
		.map(|e| e.map(|e| e.file_name().to_string_lossy().to_string()))
		.collect::<io::Result<_>>()?;
	assert!(
		names.iter().any(|n| n.starts_with("wip_dhb-set-")),
		"the unfinished set should be left: {names:?}"
	);
	assert!(
		get_backup_sets(&backup_root)?.is_empty(),
		"no set should be completed: {names:?}"
	);
	Ok(())
}
