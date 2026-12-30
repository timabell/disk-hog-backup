//! Hardlinking unchanged, moved and duplicate files to existing copies

mod common;

use common::{
	create_test_file, create_tmp_folder, disk_hog_backup_cmd, file_identity, get_backup_sets,
	run_backup_at, set_mtime, workload_count,
};
use std::fs;
use std::io;
use std::path::Path;
use std::time;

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
	let first_inode = file_identity(&first_backup_file2)?;
	let second_inode = file_identity(&second_backup_file2)?;
	assert_eq!(
		first_inode, second_inode,
		"Unmodified file2 should be hardlinked (same inode) between backup sets"
	);

	// Check that file1 is NOT hardlinked (different inodes) between backups
	let first_inode = file_identity(&first_backup_file1)?;
	let second_inode = file_identity(&second_backup_file1)?;
	assert_ne!(
		first_inode, second_inode,
		"Modified file1 should NOT be hardlinked (different inodes) between backup sets"
	);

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
	let first_inode = file_identity(&first_backup_file)?;
	let second_inode = file_identity(&second_backup_file)?;
	assert_eq!(
		first_inode, second_inode,
		"Moved file should be hardlinked (same inode) to previous backup - content matches, just path changed"
	);

	Ok(())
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
		file_identity(&set.join("a/photo.jpg"))?,
		file_identity(&set.join("b/copy of photo.jpg"))?,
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
	let original = file_identity(&first.join("videos/clip.mp4"))?;
	assert_eq!(
		file_identity(&first.join("videos/clip copy.mp4"))?,
		original,
		"Large duplicate within one backup should be linked"
	);
	for name in ["films/clip.mp4", "films/clip copy.mp4"] {
		assert_eq!(
			file_identity(&second.join(name))?,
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
		file_identity(&first_set.join("photos/pic.jpg"))?,
		file_identity(&third_set.join("photos/pic.jpg"))?,
		"Same path in older set should be hardlinked"
	);
	assert_eq!(
		file_identity(&first_set.join("renamed/before.txt"))?,
		file_identity(&third_set.join("elsewhere/after.txt"))?,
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
		file_identity(&first_set.join("chmodded.txt"))?,
		file_identity(&backed_up)?,
		"Same content should be hardlinked"
	);
	assert_eq!(
		fs::metadata(&backed_up)?.permissions().mode() & 0o777,
		0o600,
		"Hardlinked file should have the source's permissions"
	);

	let backed_up = second_set.join("new/moved.txt");
	assert_eq!(
		file_identity(&first_set.join("old/moved.txt"))?,
		file_identity(&backed_up)?,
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
	assert_eq!(file_identity(&first)?, file_identity(&second)?);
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
	assert_ne!(file_identity(&first)?, file_identity(&third)?);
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
	assert_eq!(file_identity(&first)?, file_identity(&second)?);

	Ok(())
}
