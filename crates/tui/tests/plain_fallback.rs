//! The TUI's end-to-end behaviour that doesn't need a terminal. The
//! backup itself is tested through the plain CLI, which shares it.

use std::fs;

#[test]
fn backs_up_with_plain_lines_when_not_in_a_terminal() {
	let source = tempfile::tempdir().unwrap();
	let backups = tempfile::tempdir().unwrap();
	fs::write(source.path().join("file.txt"), "content").unwrap();

	let output = assert_cmd::Command::new(assert_cmd::cargo::cargo_bin!("disk-hog-backup-tui"))
		.arg("--source")
		.arg(source.path())
		.arg("--destination")
		.arg(backups.path())
		.output()
		.unwrap();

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
	let set = fs::read_dir(backups.path())
		.unwrap()
		.filter_map(Result::ok)
		.find(|e| e.file_type().unwrap().is_dir())
		.expect("a set");
	assert_eq!(
		fs::read_to_string(set.path().join("file.txt")).unwrap(),
		"content"
	);
}
