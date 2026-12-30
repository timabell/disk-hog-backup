//! How a run is shown: the dashboard only in a terminal, or else the plain
//! log. The dashboard itself needs a terminal, so it's tested by its
//! drawing, in the binary.

mod common;

use common::{create_test_file, create_tmp_folder, disk_hog_backup_cmd, get_backup_sets};
use std::fs;
use std::io;

#[test]
fn test_shows_the_plain_log_when_not_in_a_terminal() -> io::Result<()> {
	let source = create_tmp_folder("plain_source")?;
	let backup_root = create_tmp_folder("plain_backups")?;
	create_test_file(&source, "file.txt", "content")?;

	let output = disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&backup_root)
		.output()?;

	assert!(output.status.success());
	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(
		stderr.contains("  new       copied") && stderr.contains("file.txt"),
		"should log each file as plain lines, got:\n{stderr}"
	);
	assert!(
		stderr
			.lines()
			.any(|line| line.starts_with("  output") && line.ends_with("plain lines")),
		"the design report should say how it was shown, got:\n{stderr}"
	);
	let set = get_backup_sets(&backup_root)?[0].path();
	assert_eq!(fs::read_to_string(set.join("file.txt"))?, "content");
	Ok(())
}
