//! --auto-delete: deleting old sets to make room

mod common;

use common::{
	backup_set_names, create_test_file, create_tmp_folder, disk_hog_backup_cmd, get_backup_sets,
	run_backup_with_space,
};
use std::io;
use std::path::Path;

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
		assert!(
			Path::new(&backup_root)
				.join(format!("{deleted}.log"))
				.exists(),
			"Log of deleted set {deleted} should be kept as a record"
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
