use crate::disk_space::{DiskIdentity, DiskSpace};
use crate::report::counters::Counters;
use crate::report::design_report::{self, ReportContext};
use crate::report::environment::Environment;
use bytesize::ByteSize;
use chrono::{DateTime, Utc};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod summary;

/// Format duration as HH:MM:SS.mmm
pub fn format_duration(duration: Duration) -> String {
	let total_millis = duration.as_millis();
	let hours = total_millis / 3_600_000;
	let minutes = (total_millis % 3_600_000) / 60_000;
	let seconds = (total_millis % 60_000) / 1_000;
	let millis = total_millis % 1_000;
	format!("{:02}:{:02}:{:02}.{:03}", hours, minutes, seconds, millis)
}

/// What a backup run has done so far, shared between the copy and output
/// threads (cloning shares the same numbers)
#[derive(Clone)]
pub struct BackupStats {
	inner: Arc<BackupStatsInner>,
}

struct BackupStatsInner {
	start_time: Instant,
	start_timestamp: DateTime<Utc>,
	files_hardlinked: AtomicUsize,
	files_copied: AtomicUsize,
	files_link_limit_reached: AtomicUsize, // copied because the inode had too many links
	bytes_hardlinked: AtomicU64,
	bytes_copied: AtomicU64,
	files_hardlinked_moved: AtomicUsize, // hardlinked from different path (moved/renamed)
	bytes_hardlinked_moved: AtomicU64,
	// Sparse file statistics
	sparse_holes_count: AtomicU64, // Number of hole regions detected
	sparse_hole_bytes: AtomicU64,  // Total bytes saved by sparse holes
	/// Directory where stats file is stored (parent of backup set folder)
	output_dir: PathBuf,
	/// Session ID used for naming the stats file (e.g., "dhb-set-20260329-084109")
	session_id: String,
	/// Name of the machine that ran the backup, if it could be determined
	host_name: Option<String>,

	// Design report counters (ADR-006)
	counters: Counters,
	report_inputs: Mutex<Option<ReportInputs>>,

	// Total size and file count of the source (for progress percentage),
	// zero until the size check is done or if it's skipped
	total_bytes: AtomicU64,
	total_files: AtomicU64,

	// Time taken to calculate total size, None if skipped
	size_calc_duration: Mutex<Option<Duration>>,

	// Disk space tracking (mutable, protected by Mutex)
	disk_space: Mutex<DiskSpaceInfo>,

	// Backup set folder, used to look up free space on the target disk
	backup_root: PathBuf,

	// Free space on the target disk for the live progress display, with when
	// it was last looked up. Looking it up lists every mounted disk, so it's
	// only refreshed every LIVE_DISK_SPACE_REFRESH.
	live_available: Mutex<Option<(Instant, Option<u64>)>>,

	// Auto-deleted backup sets (mutable, protected by Mutex)
	deleted_sets: Mutex<Vec<String>>,

	// Disk the backup was written to, to identify rotated disks
	disk_identity: Mutex<Option<DiskIdentity>>,

	// Backup sets that existed on the disk at the start (newest first)
	existing_sets: Mutex<Vec<String>>,

	// Vanished files (disappeared during processing)
	vanished_files: Mutex<Vec<PathBuf>>,

	// Inaccessible files (permission denied during processing)
	inaccessible_files: Mutex<Vec<PathBuf>>,

	// The file being backed up, for the live display
	current_file: Mutex<Option<CurrentFile>>,

	// Paths skipped because a .dhbignore matched them
	ignored: AtomicU64,
}

/// Paths not backed up, by reason
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Skipped {
	pub ignored: u64,
	pub inaccessible: u64,
	pub vanished: u64,
}

impl Skipped {
	pub fn total(&self) -> u64 {
		self.ignored + self.inaccessible + self.vanished
	}
}

/// The file being backed up right now
#[derive(Debug, Clone)]
pub struct CurrentFile {
	/// Relative to the source folder
	pub path: PathBuf,
	pub size: u64,
	/// Source bytes read in the run when this file started, so its own
	/// progress is the run's bytes read since
	pub read_at_start: u64,
}

/// What the design report needs besides the counters, known once the run
/// has started
pub struct ReportInputs {
	pub environment: Environment,
	pub settings: Vec<(&'static str, String)>,
	pub first_backup: bool,
}

/// How often the live progress display looks up free space on the target disk
const LIVE_DISK_SPACE_REFRESH: Duration = Duration::from_secs(1);

struct DiskSpaceInfo {
	initial: Option<DiskSpace>,
	final_space: Option<DiskSpace>,
	md5_store_size: Option<u64>,
}

impl BackupStats {
	/// Create a new BackupStats instance for tracking backup statistics.
	/// `backup_root` is the backup set folder path (used to derive output directory).
	/// `session_id` is the final name for the stats file (without wip_ prefix).
	pub fn new(
		backup_root: &Path,
		session_id: &str,
		initial_disk_space: Option<DiskSpace>,
	) -> Self {
		let output_dir = backup_root
			.parent()
			.expect("backup root must have parent directory")
			.to_path_buf();
		BackupStats {
			inner: Arc::new(BackupStatsInner {
				start_time: Instant::now(),
				start_timestamp: Utc::now(),
				files_hardlinked: AtomicUsize::new(0),
				files_copied: AtomicUsize::new(0),
				files_link_limit_reached: AtomicUsize::new(0),
				bytes_hardlinked: AtomicU64::new(0),
				bytes_copied: AtomicU64::new(0),
				files_hardlinked_moved: AtomicUsize::new(0),
				bytes_hardlinked_moved: AtomicU64::new(0),
				sparse_holes_count: AtomicU64::new(0),
				sparse_hole_bytes: AtomicU64::new(0),
				output_dir,
				session_id: session_id.to_string(),
				host_name: sysinfo::System::host_name().ok(),

				counters: Counters::new(),
				report_inputs: Mutex::new(None),

				total_bytes: AtomicU64::new(0),
				total_files: AtomicU64::new(0),
				size_calc_duration: Mutex::new(None),
				disk_space: Mutex::new(DiskSpaceInfo {
					initial: initial_disk_space,
					final_space: None,
					md5_store_size: None,
				}),
				backup_root: backup_root.to_path_buf(),
				live_available: Mutex::new(None),
				deleted_sets: Mutex::new(Vec::new()),
				disk_identity: Mutex::new(None),
				existing_sets: Mutex::new(Vec::new()),
				vanished_files: Mutex::new(Vec::new()),
				inaccessible_files: Mutex::new(Vec::new()),
				current_file: Mutex::new(None),
				ignored: AtomicU64::new(0),
			}),
		}
	}

	/// Track sparse file hole bytes (bytes not written due to zero detection)
	pub fn add_hole_bytes(&self, bytes: u64) {
		self.inner
			.sparse_holes_count
			.fetch_add(1, Ordering::Relaxed);
		self.inner
			.sparse_hole_bytes
			.fetch_add(bytes, Ordering::Relaxed);
	}

	/// Record that a file was hardlinked (no new data written)
	pub fn add_file_hardlinked(&self, file_size: u64) {
		self.inner.files_hardlinked.fetch_add(1, Ordering::Relaxed);
		self.inner
			.bytes_hardlinked
			.fetch_add(file_size, Ordering::Relaxed);
	}

	/// Record that a file was hardlinked from a different path (moved/renamed)
	pub fn add_file_hardlinked_moved(&self, file_size: u64) {
		self.inner
			.files_hardlinked_moved
			.fetch_add(1, Ordering::Relaxed);
		self.inner
			.bytes_hardlinked_moved
			.fetch_add(file_size, Ordering::Relaxed);
	}

	/// Record that a file was copied (new data written)
	/// Record that a file couldn't be hardlinked because the existing copy's
	/// inode has reached the filesystem's link limit
	pub fn add_file_link_limit_reached(&self) {
		self.inner
			.files_link_limit_reached
			.fetch_add(1, Ordering::Relaxed);
	}

	pub fn add_file_copied(&self, file_size: u64) {
		self.inner.files_copied.fetch_add(1, Ordering::Relaxed);
		self.inner
			.bytes_copied
			.fetch_add(file_size, Ordering::Relaxed);
	}

	/// Get total number of files processed (copied + hardlinked + hardlinked_moved)
	pub fn files_processed(&self) -> usize {
		self.inner.files_copied.load(Ordering::Relaxed)
			+ self.inner.files_hardlinked.load(Ordering::Relaxed)
			+ self.inner.files_hardlinked_moved.load(Ordering::Relaxed)
	}

	/// Name of the set being written, e.g. dhb-set-20261228-091500
	pub fn session_id(&self) -> &str {
		&self.inner.session_id
	}

	/// Folder holding the backup sets
	pub fn output_dir(&self) -> &Path {
		&self.inner.output_dir
	}

	/// Note the file now being backed up (None when done), for the live
	/// display. One write per file.
	pub fn set_current_file(&self, file: Option<CurrentFile>) {
		if let Ok(mut current) = self.inner.current_file.lock() {
			*current = file;
		}
	}

	pub fn current_file(&self) -> Option<CurrentFile> {
		self.inner.current_file.lock().ok().and_then(|c| c.clone())
	}

	/// Record a path skipped because a .dhbignore matched it
	pub fn add_ignored(&self) {
		self.inner.ignored.fetch_add(1, Ordering::Relaxed);
	}

	/// Paths not backed up so far, by reason
	pub fn skipped(&self) -> Skipped {
		let len = |list: &Mutex<Vec<PathBuf>>| list.lock().map(|l| l.len() as u64).unwrap_or(0);
		Skipped {
			ignored: self.inner.ignored.load(Ordering::Relaxed),
			inaccessible: len(&self.inner.inaccessible_files),
			vanished: len(&self.inner.vanished_files),
		}
	}

	/// The settings in effect, as in the design report
	pub fn settings(&self) -> Vec<(&'static str, String)> {
		self.inner
			.report_inputs
			.lock()
			.ok()
			.and_then(|inputs| inputs.as_ref().map(|i| i.settings.clone()))
			.unwrap_or_default()
	}

	/// Backup sets on the disk at the start (newest first), and those
	/// auto-deleted since
	pub fn sets(&self) -> (Vec<String>, Vec<String>) {
		let existing = self
			.inner
			.existing_sets
			.lock()
			.map(|s| s.clone())
			.unwrap_or_default();
		let deleted = self
			.inner
			.deleted_sets
			.lock()
			.map(|s| s.clone())
			.unwrap_or_default();
		(existing, deleted)
	}

	/// Get the current elapsed time since backup started
	pub fn elapsed(&self) -> Duration {
		self.inner.start_time.elapsed()
	}

	/// Record the result of adding up the source before the backup
	pub fn set_size_check(&self, total_bytes: u64, total_files: u64, duration: Duration) {
		self.inner.total_bytes.store(total_bytes, Ordering::Relaxed);
		self.inner.total_files.store(total_files, Ordering::Relaxed);
		if let Ok(mut size_calc_duration) = self.inner.size_calc_duration.lock() {
			*size_calc_duration = Some(duration);
		}
	}

	/// Bytes and files in the source, zero if not known
	pub fn totals(&self) -> (u64, u64) {
		(
			self.inner.total_bytes.load(Ordering::Relaxed),
			self.inner.total_files.load(Ordering::Relaxed),
		)
	}

	/// The design report counters (ADR-006), for the copy code to update
	pub fn counters(&self) -> &Counters {
		&self.inner.counters
	}

	pub fn set_report_inputs(&self, inputs: ReportInputs) {
		if let Ok(mut report_inputs) = self.inner.report_inputs.lock() {
			*report_inputs = Some(inputs);
		}
	}

	/// The design report, safe to share. Empty until the inputs are set.
	pub fn design_report(&self) -> Vec<String> {
		let Ok(inputs) = self.inner.report_inputs.lock() else {
			return vec![];
		};
		let Some(inputs) = inputs.as_ref() else {
			return vec![];
		};
		design_report::format(
			&self.inner.counters.snapshot(),
			&ReportContext {
				environment: &inputs.environment,
				settings: &inputs.settings,
				first_backup: inputs.first_backup,
			},
		)
	}

	/// Set the final disk space after backup completion
	pub fn set_final_disk_space(&self, disk_space: DiskSpace) {
		if let Ok(mut info) = self.inner.disk_space.lock() {
			info.final_space = Some(disk_space);
		}
	}

	/// Set the MD5 store file size
	pub fn set_md5_store_size(&self, size: u64) {
		if let Ok(mut info) = self.inner.disk_space.lock() {
			info.md5_store_size = Some(size);
		}
	}

	pub fn set_disk_identity(&self, identity: DiskIdentity) {
		if let Ok(mut disk_identity) = self.inner.disk_identity.lock() {
			*disk_identity = Some(identity);
		}
	}

	/// Record the backup sets that existed on the disk at the start (newest first)
	pub fn set_existing_sets(&self, sets: Vec<String>) {
		if let Ok(mut existing_sets) = self.inner.existing_sets.lock() {
			*existing_sets = sets;
		}
	}

	pub fn add_deleted_set(&self, set_name: String) {
		if let Ok(mut deleted_sets) = self.inner.deleted_sets.lock() {
			deleted_sets.push(set_name);
		}
	}

	/// Record that a file vanished during processing
	pub fn add_vanished_file(&self, path: PathBuf) {
		if let Ok(mut vanished_files) = self.inner.vanished_files.lock() {
			vanished_files.push(path);
		}
	}

	/// Print warning about vanished files (call after stats summary)
	pub fn print_vanished_files(&self) {
		if let Ok(vanished) = self.inner.vanished_files.lock()
			&& !vanished.is_empty()
		{
			eprintln!("\nWarning: The following paths vanished during processing");
			for path in vanished.iter() {
				eprintln!("{}", path.display());
			}
		}
	}

	/// Record that a file was inaccessible due to permission denied
	pub fn add_inaccessible_file(&self, path: PathBuf) {
		if let Ok(mut inaccessible_files) = self.inner.inaccessible_files.lock() {
			inaccessible_files.push(path);
		}
	}

	/// Print warning about inaccessible files (call after stats summary)
	pub fn print_inaccessible_files(&self) {
		if let Ok(inaccessible) = self.inner.inaccessible_files.lock()
			&& !inaccessible.is_empty()
		{
			eprintln!(
				"\nWarning: The following {} paths were inaccessible (permission denied):",
				inaccessible.len()
			);
			for path in inaccessible.iter() {
				eprintln!("  {}", path.display());
			}
		}
	}

	/// Bytes of source files backed up so far, linked or copied
	pub fn bytes_processed(&self) -> u64 {
		self.inner.bytes_copied.load(Ordering::Relaxed)
			+ self.inner.bytes_hardlinked.load(Ordering::Relaxed)
			+ self.inner.bytes_hardlinked_moved.load(Ordering::Relaxed)
	}

	/// Free space on the target disk, looked up at most once per
	/// LIVE_DISK_SPACE_REFRESH as the progress display is redrawn often.
	pub fn live_available(&self) -> Option<u64> {
		let mut cached = self.inner.live_available.lock().ok()?;
		match *cached {
			Some((looked_up, available)) if looked_up.elapsed() < LIVE_DISK_SPACE_REFRESH => {
				available
			}
			_ => {
				let available = crate::disk_space::get_disk_space(&self.inner.backup_root)
					.ok()
					.map(|space| space.available);
				*cached = Some((Instant::now(), available));
				available
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::thread;
	use tempfile::tempdir;

	#[test]
	fn test_backup_stats_creation() {
		let temp_dir = tempdir().unwrap();
		let stats = BackupStats::new(temp_dir.path(), "test-session-id", None);

		assert_eq!(stats.inner.files_hardlinked.load(Ordering::Relaxed), 0);
		assert_eq!(stats.inner.files_copied.load(Ordering::Relaxed), 0);
		assert_eq!(stats.inner.bytes_hardlinked.load(Ordering::Relaxed), 0);
		assert_eq!(stats.inner.bytes_copied.load(Ordering::Relaxed), 0);
	}

	#[test]
	fn test_adding_file_statistics() {
		let temp_dir = tempdir().unwrap();
		let stats = BackupStats::new(temp_dir.path(), "test-session-id", None);

		stats.add_file_hardlinked(1024 * 1024); // 1 MB hardlinked

		stats.add_file_copied(2 * 1024 * 1024); // 2 MB copied

		assert_eq!(stats.inner.files_hardlinked.load(Ordering::Relaxed), 1);
		assert_eq!(stats.inner.files_copied.load(Ordering::Relaxed), 1);
		assert_eq!(
			stats.inner.bytes_hardlinked.load(Ordering::Relaxed),
			1024 * 1024
		);
		assert_eq!(
			stats.inner.bytes_copied.load(Ordering::Relaxed),
			2 * 1024 * 1024
		);
	}

	#[test]
	fn test_thread_safety() {
		let temp_dir = tempdir().unwrap();
		let stats = BackupStats::new(temp_dir.path(), "test-session-id", None);

		let threads: Vec<_> = (0..10)
			.map(|_| {
				let stats_clone = stats.clone();
				thread::spawn(move || {
					for _ in 0..100 {
						stats_clone.add_file_hardlinked(512);
						stats_clone.add_file_copied(512);
					}
				})
			})
			.collect();

		for t in threads {
			t.join().unwrap();
		}

		assert_eq!(stats.inner.files_hardlinked.load(Ordering::Relaxed), 1000);
		assert_eq!(stats.inner.files_copied.load(Ordering::Relaxed), 1000);
	}

	#[test]
	fn test_save_stats_format() {
		let temp_dir = tempdir().unwrap();
		let backup_path = temp_dir.path().join("dhb-set-20250929-131320");
		std::fs::create_dir(&backup_path).unwrap();
		let stats = BackupStats::new(&backup_path, "dhb-set-20250929-131320", None);

		// Add some data
		stats.add_file_hardlinked(3 * 1024 * 1024 * 1024); // 3 GB hardlinked
		stats.add_file_copied(2 * 1024 * 1024 * 1024); // 2 GB copied

		// Sleep briefly to get non-zero timing
		thread::sleep(Duration::from_millis(10));

		// Save stats
		stats.save().unwrap();

		// Stats file is in parent directory, named after backup folder
		let stats_path = temp_dir.path().join("dhb-set-20250929-131320-stats.txt");
		assert!(stats_path.exists(), "Stats file should exist in parent dir");
		let contents = std::fs::read_to_string(stats_path).unwrap();

		// Verify key sections exist
		assert!(contents.contains("Backup Summary"));
		assert!(contents.contains("Session ID: dhb-set-20250929-131320"));
		let expected_host = sysinfo::System::host_name()
			.ok()
			.unwrap_or_else(|| "unknown".to_string());
		assert!(contents.contains(&format!("\nHost: {}\n", expected_host)));
		assert!(contents.contains("Time:"));
		assert!(contents.contains("Backup Set Stats:"));

		// Verify data is present
		assert!(contents.contains("Hardlinked:       1 files"));
		assert!(contents.contains("Copied:           1 files"));
		assert!(contents.contains("Total:            2 files"));
	}

	#[test]
	fn test_format_duration() {
		assert_eq!(format_duration(Duration::from_millis(0)), "00:00:00.000");
		assert_eq!(format_duration(Duration::from_millis(123)), "00:00:00.123");
		assert_eq!(
			format_duration(Duration::from_millis(65_123)),
			"00:01:05.123"
		);
		assert_eq!(
			format_duration(Duration::from_millis(3_665_123)),
			"01:01:05.123"
		);
	}
}
