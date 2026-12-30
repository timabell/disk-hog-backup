//! Helpers shared by the end-to-end tests. Each test file is its own crate
//! and uses only some of them.
#![allow(dead_code)]

use assert_cmd::Command;
use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::time;

/// Which file on disk `path` is: two paths with equal identities are hard
/// links to the same file (the same inode on Unix, file index on Windows)
pub fn file_identity(path: &Path) -> io::Result<same_file::Handle> {
	same_file::Handle::from_path(path)
}

pub fn disk_hog_backup_cmd() -> Command {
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

/// Files of one case in the design report's workload, from a stats file
pub fn workload_count(stats: &str, case: &str) -> u64 {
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

/// Runs a backup at a fixed time, optionally pretending the backup disk only
/// has `available_bytes` free (with auto-delete on)
pub fn run_backup_with_space(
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

pub fn backup_set_names(backup_root: &str) -> io::Result<Vec<String>> {
	let mut names: Vec<String> = get_backup_sets(backup_root)?
		.iter()
		.map(|e| e.file_name().to_string_lossy().to_string())
		.collect();
	names.sort();
	Ok(names)
}

pub fn run_backup_at(
	source: &str,
	backup_root: &str,
	timestamp: &str,
) -> assert_cmd::assert::Assert {
	disk_hog_backup_cmd()
		.env("DHB_TEST_TIMESTAMP", timestamp)
		.arg("--source")
		.arg(source)
		.arg("--destination")
		.arg(backup_root)
		.assert()
}

pub fn set_mtime(base_folder: &str, path: &str, secs: u64) -> io::Result<()> {
	fs::File::options()
		.write(true)
		.open(Path::new(base_folder).join(path))?
		.set_modified(time::SystemTime::UNIX_EPOCH + time::Duration::from_secs(secs))
}

/// Whether the tests are running as root, which can read files regardless of
/// their permissions so permission-denied cases can't be set up.
#[cfg(unix)]
pub fn running_as_root() -> bool {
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
pub struct RestorePermissions(pub std::path::PathBuf, pub u32);

#[cfg(unix)]
impl Drop for RestorePermissions {
	fn drop(&mut self) {
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(self.1));
	}
}

/// The backup set folders in `backup_root` (dhb-set-…), in no particular order
pub fn get_backup_sets(backup_root: &str) -> io::Result<Vec<fs::DirEntry>> {
	Ok(fs::read_dir(backup_root)?
		.filter_map(Result::ok)
		.filter(|entry| {
			entry.file_type().is_ok_and(|t| t.is_dir())
				&& entry.file_name().to_string_lossy().starts_with("dhb-set-")
		})
		.collect())
}
