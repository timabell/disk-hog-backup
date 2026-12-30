//! The stats file and design report saved with each set

mod common;

use common::{create_test_file, create_tmp_folder, disk_hog_backup_cmd, get_backup_sets};
use std::fs;
use std::io;
use std::path::Path;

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
		.split_once("Design Report (no paths or host name)\n")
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
	// Whether the run used or freed space depends on what else is writing
	// to the disk (e.g. on a CI machine)
	let normalized = Regex::new(r"(?m)^  Backup (?:used: .* additional space|freed: .* space)$")
		.unwrap()
		.replace_all(&normalized, "  Backup used or freed: X");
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
  Size Calc: skipped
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
  Backup used or freed: X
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

/// Each run's log is saved beside its set: every line the backup printed,
/// the summary and the warnings
#[test]
fn test_each_run_saves_its_log_beside_the_set() -> io::Result<()> {
	let source = create_tmp_folder("log_source")?;
	create_test_file(&source, "test.txt", "test content")?;
	let backup_root = create_tmp_folder("log_backups")?;

	let output = disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", "2025-01-01T00:00:00Z")
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.assert()
		.success()
		.get_output()
		.clone();
	let stderr = String::from_utf8_lossy(&output.stderr);

	let log_path = Path::new(&backup_root).join("dhb-set-20250101-000000.log");
	assert!(
		stderr.contains(&format!("Log saved to: {}", log_path.display())),
		"Should say where the log is, got:\n{stderr}"
	);
	let log = fs::read_to_string(&log_path)?;
	assert!(
		log.starts_with(&format!("disk-hog-backup v{}\n", env!("CARGO_PKG_VERSION"))),
		"The log should start with the version, got:\n{log}"
	);
	assert!(
		log.contains("  new       copied       12 B"),
		"The log should have the file's line, got:\n{log}"
	);
	assert!(
		log.contains("test.txt"),
		"The log should name the file, got:\n{log}"
	);
	assert!(
		log.contains("Backup Summary"),
		"The log should end with the summary, got:\n{log}"
	);
	assert!(
		!Path::new(&backup_root)
			.join("wip_dhb-set-20250101-000000.log")
			.exists(),
		"The log should be renamed with the set"
	);
	Ok(())
}
