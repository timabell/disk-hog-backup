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

/// Returns the path to the stats file for a backup set.
/// The stats file is stored in the output directory, named after the session_id.
/// e.g., for output_dir `/dest` and session_id `dhb-set-20260329-084109`,
/// returns `/dest/dhb-set-20260329-084109-stats.txt`
fn get_stats_file_path(output_dir: &Path, session_id: &str) -> PathBuf {
	output_dir.join(format!("{}-stats.txt", session_id))
}

/// Statistics for a backup operation, designed to be thread-safe for parallel processing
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

	/// Format duration as HH:MM:SS.mmm
	fn format_duration(duration: Duration) -> String {
		let total_millis = duration.as_millis();
		let hours = total_millis / 3_600_000;
		let minutes = (total_millis % 3_600_000) / 60_000;
		let seconds = (total_millis % 60_000) / 1_000;
		let millis = total_millis % 1_000;
		format!("{:02}:{:02}:{:02}.{:03}", hours, minutes, seconds, millis)
	}

	/// Format the backup summary as a vector of lines
	fn format_summary(&self) -> Vec<String> {
		let elapsed = self.elapsed();
		let end_timestamp = Utc::now();

		// Load all values
		let files_hardlinked = self.inner.files_hardlinked.load(Ordering::Relaxed);
		let files_hardlinked_moved = self.inner.files_hardlinked_moved.load(Ordering::Relaxed);
		let files_copied = self.inner.files_copied.load(Ordering::Relaxed);
		let files_total = files_hardlinked + files_hardlinked_moved + files_copied;

		let bytes_hardlinked = self.inner.bytes_hardlinked.load(Ordering::Relaxed);
		let bytes_hardlinked_moved = self.inner.bytes_hardlinked_moved.load(Ordering::Relaxed);
		let bytes_copied = self.inner.bytes_copied.load(Ordering::Relaxed);
		let bytes_total = bytes_hardlinked + bytes_hardlinked_moved + bytes_copied;

		let sparse_holes_count = self.inner.sparse_holes_count.load(Ordering::Relaxed);
		let sparse_hole_bytes = self.inner.sparse_hole_bytes.load(Ordering::Relaxed);

		let mut lines = vec![
			"Backup Summary".to_string(),
			"==============".to_string(),
			format!("Program: disk-hog-backup {}", env!("CARGO_PKG_VERSION")),
			"Time format: HH:MM:SS.mmm".to_string(),
			"Sizes: bytes (with human-readable shown)".to_string(),
			String::new(),
			format!("Session ID: {}", self.inner.session_id),
			format!(
				"Host: {}",
				self.inner.host_name.as_deref().unwrap_or("unknown")
			),
			String::new(),
			"Time:".to_string(),
			format!(
				"  Started:  {}",
				self.inner
					.start_timestamp
					.format("%Y-%m-%d %H:%M:%S%.3f UTC")
			),
			match self.inner.size_calc_duration.lock().ok().and_then(|d| *d) {
				None => "  Size Calc: skipped".to_string(),
				Some(duration) => format!("  Size Calc: {}", Self::format_duration(duration)),
			},
			format!(
				"  Finished: {}",
				end_timestamp.format("%Y-%m-%d %H:%M:%S%.3f UTC")
			),
			format!("  Duration: {}", Self::format_duration(elapsed)),
			String::new(),
			"Backup Set Stats:".to_string(),
			format!(
				"  Hardlinked:       {} files, {}",
				files_hardlinked,
				ByteSize(bytes_hardlinked)
			),
			format!(
				"  Hardlinked (dedup): {} files, {}",
				files_hardlinked_moved,
				ByteSize(bytes_hardlinked_moved)
			),
			format!(
				"  Copied:           {} files, {}",
				files_copied,
				ByteSize(bytes_copied)
			),
			format!(
				"  Total:            {} files, {}",
				files_total,
				ByteSize(bytes_total)
			),
		];

		let files_link_limit_reached = self.inner.files_link_limit_reached.load(Ordering::Relaxed);
		if files_link_limit_reached > 0 {
			lines.push(String::new());
			lines.push("Hardlink Limit:".to_string());
			lines.push(format!(
				"  Copied instead of hardlinked (existing copy had too many links): {}",
				files_link_limit_reached
			));
		}

		// Add sparse file statistics if any holes were detected
		if sparse_holes_count > 0 {
			lines.push(String::new());
			lines.push("Sparse Files:".to_string());
			lines.push(format!("  Holes detected: {}", sparse_holes_count));
			lines.push(format!(
				"  Bytes saved: {} ({})",
				sparse_hole_bytes,
				ByteSize(sparse_hole_bytes)
			));
		}

		// Add disk space information
		lines.extend(self.format_disk_space_info());

		lines.extend(self.format_disk_identity());
		lines.extend(self.format_existing_sets());

		// Add deleted backup sets information
		if let Ok(deleted_sets) = self.inner.deleted_sets.lock()
			&& !deleted_sets.is_empty()
		{
			lines.push(String::new());
			lines.push("Auto-Deleted Backup Sets:".to_string());
			for set_name in deleted_sets.iter() {
				lines.push(format!("  {}", set_name));
			}
		}

		let report = self.design_report();
		if !report.is_empty() {
			lines.push(String::new());
			lines.extend(report);
		}

		lines
	}

	/// Save the statistics to a formatted text file alongside the backup folder
	pub fn save(&self) -> io::Result<()> {
		let stats_path = get_stats_file_path(&self.inner.output_dir, &self.inner.session_id);
		let mut file = File::create(&stats_path)?;

		for line in self.format_summary() {
			writeln!(file, "{}", line)?;
		}

		eprintln!("Backup Statistics saved to: {}", stats_path.display());

		Ok(())
	}

	/// Print a summary of the statistics to console
	pub fn print_summary(&self) {
		eprintln!();
		for line in self.format_summary() {
			eprintln!("{}", line);
		}
	}

	/// `available` is the free space on the target disk, if known
	fn format_progress_display(
		total_bytes: u64,
		processed: u64,
		elapsed: Duration,
		available: Option<u64>,
	) -> String {
		let free_str = available
			.map(|bytes| format!(" | Free: {}", ByteSize(bytes)))
			.unwrap_or_default();
		let processed_gb = processed as f64 / 1_000_000_000.0;
		let total_gb = total_bytes as f64 / 1_000_000_000.0;
		let elapsed_str = Self::format_duration(elapsed);

		// bytes per second
		let rate = processed as f64 / elapsed.as_secs_f64();

		if total_bytes > 0 && processed > 0 {
			let percentage = (processed as f64 / total_bytes as f64) * 100.0;
			let rate_str = Self::format_rate(rate);

			// Calculate remaining time and ETA
			let remaining_bytes = total_bytes.saturating_sub(processed);
			let remaining_secs = remaining_bytes as f64 / rate;
			let remaining = Duration::from_secs_f64(remaining_secs);
			let remaining_str = Self::format_duration(remaining);

			// Calculate ETA timestamp in local time
			let eta_timestamp =
				chrono::Local::now() + chrono::Duration::from_std(remaining).unwrap();
			let eta_str = eta_timestamp.format("%H:%M:%S").to_string();

			format!(
				"Progress: {:.2}GB of {:.2}GB ({:.1}%) @ {} | Time: elapsed {}, remaining {}, ETA {}{}",
				processed_gb,
				total_gb,
				percentage,
				rate_str,
				elapsed_str,
				remaining_str,
				eta_str,
				free_str
			)
		} else if total_bytes > 0 {
			let percentage = (processed as f64 / total_bytes as f64) * 100.0;
			format!(
				"Progress: {:.2}GB of {:.2}GB ({:.1}%) | Time: {}{}",
				processed_gb, total_gb, percentage, elapsed_str, free_str
			)
		} else if processed > 0 {
			// Total unknown (--no-size-check), so no percentage or ETA
			format!(
				"Progress: {:.2}GB processed @ {} | Time: elapsed {}{}",
				processed_gb,
				Self::format_rate(rate),
				elapsed_str,
				free_str
			)
		} else {
			format!(
				"Progress: {:.2}GB processed - {}{}",
				processed_gb, elapsed_str, free_str
			)
		}
	}

	fn format_rate(bytes_per_sec: f64) -> String {
		if bytes_per_sec >= 1_000_000_000.0 {
			format!("{:.2}GB/s", bytes_per_sec / 1_000_000_000.0)
		} else if bytes_per_sec >= 1_000_000.0 {
			format!("{:.2}MB/s", bytes_per_sec / 1_000_000.0)
		} else if bytes_per_sec >= 1_000.0 {
			format!("{:.2}KB/s", bytes_per_sec / 1_000.0)
		} else {
			format!("{:.0}B/s", bytes_per_sec)
		}
	}

	/// The one-line progress display: bytes done of the total, rate, times
	/// and free space
	pub fn progress_line(&self) -> String {
		let processed = self.inner.bytes_copied.load(Ordering::Relaxed)
			+ self.inner.bytes_hardlinked.load(Ordering::Relaxed)
			+ self.inner.bytes_hardlinked_moved.load(Ordering::Relaxed);
		Self::format_progress_display(
			self.inner.total_bytes.load(Ordering::Relaxed),
			processed,
			self.elapsed(),
			self.live_available(),
		)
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

	fn format_disk_identity(&self) -> Vec<String> {
		let Ok(identity) = self.inner.disk_identity.lock() else {
			return vec![];
		};
		let Some(identity) = identity.as_ref() else {
			return vec![];
		};
		let unknown = || "unknown".to_string();
		vec![
			String::new(),
			"Backup Disk:".to_string(),
			format!("  Device:      {}", identity.device),
			format!("  Mount point: {}", identity.mount_point.display()),
			format!("  Filesystem:  {}", identity.file_system),
			format!(
				"  UUID:        {}",
				identity.uuid.clone().unwrap_or_else(unknown)
			),
			format!(
				"  Label:       {}",
				identity.label.clone().unwrap_or_else(unknown)
			),
		]
	}

	fn format_existing_sets(&self) -> Vec<String> {
		let Ok(existing_sets) = self.inner.existing_sets.lock() else {
			return vec![];
		};
		let mut lines = vec![
			String::new(),
			format!(
				"Existing Backup Sets on Disk: {} (newest first)",
				existing_sets.len()
			),
		];
		for name in existing_sets.iter() {
			lines.push(format!("  {}", name));
		}
		lines
	}

	/// Format disk space information as strings
	fn format_disk_space_info(&self) -> Vec<String> {
		if let Ok(info) = self.inner.disk_space.lock() {
			let mut lines = vec![];

			if let Some(initial) = info.initial {
				lines.push(String::new());
				lines.push("Disk Space:".to_string());
				lines.push(format!(
					"  Initial:    {} used of {} total ({} available)",
					ByteSize(initial.used),
					ByteSize(initial.total),
					ByteSize(initial.available)
				));

				if let Some(final_space) = info.final_space {
					let space_used = final_space.used_difference(&initial);
					lines.push(format!(
						"  Final:      {} used of {} total ({} available)",
						ByteSize(final_space.used),
						ByteSize(final_space.total),
						ByteSize(final_space.available)
					));
					if space_used >= 0 {
						lines.push(format!(
							"  Backup used: {} additional space",
							ByteSize(space_used as u64)
						));
					} else {
						lines.push(format!(
							"  Backup freed: {} space",
							ByteSize((-space_used) as u64)
						));
					}
					if let Some(md5_size) = info.md5_store_size {
						lines.push(format!("  MD5 store:   {}", ByteSize(md5_size)));
					}
				}
			}

			lines
		} else {
			vec![]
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
		assert_eq!(
			BackupStats::format_duration(Duration::from_millis(0)),
			"00:00:00.000"
		);
		assert_eq!(
			BackupStats::format_duration(Duration::from_millis(123)),
			"00:00:00.123"
		);
		assert_eq!(
			BackupStats::format_duration(Duration::from_millis(65_123)),
			"00:01:05.123"
		);
		assert_eq!(
			BackupStats::format_duration(Duration::from_millis(3_665_123)),
			"01:01:05.123"
		);
	}

	#[test]
	fn test_format_progress_display_with_rate_and_eta() {
		// Full progress display: has total, has processed
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 500_000_000; // 500 MB
		let elapsed = Duration::from_secs(2);

		let result = BackupStats::format_progress_display(total_bytes, processed, elapsed, None);
		// Rate: 500MB / 2s = 250MB/s
		// Remaining: 500MB at 250MB/s = 2s
		// ETA will be current time + 2s (we can't test exact time, just format)
		assert!(result.starts_with("Progress: 0.50GB of 1.00GB (50.0%) @ 250.00MB/s | Time: elapsed 00:00:02.000, remaining 00:00:02.000, ETA "));
	}

	#[test]
	fn test_format_progress_display_no_processed_yet() {
		// Has total but no processed data yet
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 0;
		let elapsed = Duration::from_secs(1);

		let result = BackupStats::format_progress_display(total_bytes, processed, elapsed, None);
		assert_eq!(
			result,
			"Progress: 0.00GB of 1.00GB (0.0%) | Time: 00:00:01.000"
		);
	}

	#[test]
	fn test_format_progress_display_no_total() {
		// No total size known, just show processed
		let total_bytes: u64 = 0;
		let processed: u64 = 500_000_000; // 500 MB
		let elapsed = Duration::from_secs(1);

		let result = BackupStats::format_progress_display(total_bytes, processed, elapsed, None);
		assert_eq!(
			result,
			"Progress: 0.50GB processed @ 500.00MB/s | Time: elapsed 00:00:01.000"
		);
	}

	#[test]
	fn test_format_progress_display_no_total_nothing_processed() {
		let result = BackupStats::format_progress_display(0, 0, Duration::from_secs(1), None);
		assert_eq!(result, "Progress: 0.00GB processed - 00:00:01.000");
	}

	#[test]
	fn test_format_progress_display_with_free_space() {
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 0;
		let elapsed = Duration::from_secs(1);
		let available = Some(2 * 1024 * 1024 * 1024); // 2 GiB

		let result =
			BackupStats::format_progress_display(total_bytes, processed, elapsed, available);
		assert_eq!(
			result,
			"Progress: 0.00GB of 1.00GB (0.0%) | Time: 00:00:01.000 | Free: 2.0 GiB"
		);
	}

	#[test]
	fn test_format_progress_display_with_rate_and_free_space() {
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 500_000_000; // 500 MB
		let elapsed = Duration::from_secs(2);
		let available = Some(1024 * 1024); // 1 MiB

		let result =
			BackupStats::format_progress_display(total_bytes, processed, elapsed, available);
		assert!(result.starts_with("Progress: 0.50GB of 1.00GB (50.0%) @ 250.00MB/s"));
		assert!(
			result.ends_with(" | Free: 1.0 MiB"),
			"Free space should be shown last, got: {}",
			result
		);
	}

	#[test]
	fn test_format_progress_display_processed_more_than_expected() {
		// Reproduces https://github.com/timabell/disk-hog-backup/issues/83
		// processed > total (files grew during backup)
		let total_bytes: u64 = 1_000_000_000; // 1 GB
		let processed: u64 = 1_500_000_000; // 1.5 GB (more than total!)
		let elapsed = Duration::from_secs(1);

		let result = BackupStats::format_progress_display(total_bytes, processed, elapsed, None);
		// Should show 150% and 0 remaining time (saturating_sub gives 0)
		// Rate: 1.5GB / 1s = 1.5GB/s
		// Remaining: 0 bytes (saturating_sub)
		assert!(result.starts_with("Progress: 1.50GB of 1.00GB (150.0%) @ 1.50GB/s | Time: elapsed 00:00:01.000, remaining 00:00:00.000, ETA "));
	}
}
