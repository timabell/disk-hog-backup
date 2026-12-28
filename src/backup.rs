use std::fs;
use std::io;
use std::path::Path;

use crate::backup_sets::WIP_PREFIX;
use crate::backup_sets::existing_sets::ExistingSets;
use crate::backup_sets::set_namer;
use crate::dhcopy::context::BackupContext;
use crate::dhcopy::copy_folder::{self, CopyConfig};
use crate::dhcopy::size_check::calculate_total_size;
use crate::dhcopy::space::ensure_space;
use crate::disk_space::{self, DiskSpace};
use crate::output::{Log, Output};
use crate::report::backup_stats::{BackupStats, ReportInputs};
use crate::report::counters::Op;
use crate::report::environment::Environment;
use bytesize::ByteSize;

/// Default for [`BackupOptions::memory_limit`]
pub const DEFAULT_MEMORY_LIMIT: u64 = 64 * 1024 * 1024;

/// Default for [`BackupOptions::flush_interval`]
pub const DEFAULT_FLUSH_INTERVAL: u64 = 256 * 1024 * 1024;

/// Options controlling how a backup is made
#[derive(Debug, Clone)]
pub struct BackupOptions {
	/// Automatically delete old backup sets if space runs low
	pub auto_delete: bool,
	/// Don't add up the size of the source before starting (no progress
	/// percentage or ETA)
	pub skip_size_check: bool,
	/// Always hash source files instead of trusting a matching size and
	/// mtime to mean a file is unchanged
	pub full_hash: bool,
	/// Files up to this size are read into memory and hashed before
	/// anything is written, so they're never written for nothing. Larger
	/// files are written while they're hashed (ADR-006, Memory + stream).
	pub memory_limit: u64,
	/// Start writing each copy out to the backup disk every this many bytes,
	/// so write rates are the disk's rather than memory's. 0 for never
	/// (only the sync at the end). Linux only.
	pub flush_interval: u64,
	/// Show the live dashboard rather than plain lines, when stdout and
	/// stderr are both terminals
	pub dashboard: bool,
	/// How far back the dashboard looks for "now" values
	pub dashboard_window: std::time::Duration,
}

impl Default for BackupOptions {
	fn default() -> Self {
		BackupOptions {
			auto_delete: false,
			skip_size_check: false,
			full_hash: false,
			memory_limit: DEFAULT_MEMORY_LIMIT,
			flush_interval: DEFAULT_FLUSH_INTERVAL,
			dashboard: true,
			dashboard_window: std::time::Duration::from_secs(5),
		}
	}
}

impl BackupOptions {
	/// Every setting in effect, defaults included, for the design report
	pub fn settings(&self) -> Vec<(&'static str, String)> {
		let on_off = |on: bool| if on { "on" } else { "off" }.to_string();
		vec![
			("full hash", on_off(self.full_hash)),
			("auto-delete", on_off(self.auto_delete)),
			("size check", on_off(!self.skip_size_check)),
			("memory limit", ByteSize(self.memory_limit).to_string()),
			(
				"flush interval",
				if !crate::dhcopy::flush::SUPPORTED {
					"off (not supported on this OS)".to_string()
				} else if self.flush_interval == 0 {
					"off".to_string()
				} else {
					ByteSize(self.flush_interval).to_string()
				},
			),
			(
				"output",
				if self.shows_dashboard() {
					format!("dashboard, {}s window", self.dashboard_window.as_secs_f64())
				} else {
					"plain lines".to_string()
				},
			),
		]
	}

	/// Whether this run shows the dashboard
	pub fn shows_dashboard(&self) -> bool {
		self.dashboard && crate::output::Output::dashboard_possible()
	}
}

/// Performs a backup from source to destination.
///
/// Creates backup sets with a `wip_` prefix during backup, then renames to the
/// final name upon successful completion. This ensures that incomplete backups
/// (e.g. process killed, out of disk space) are not mistaken for complete sets,
/// which could be a data integrity disaster.
pub fn backup(source: &str, dest: &str, options: &BackupOptions) -> io::Result<String> {
	// Create the backup destination directory if it doesn't exist
	fs::create_dir_all(dest)?;

	// Get disk space at the start of backup
	let initial_disk_space = disk_space::get_disk_space(Path::new(dest))?;
	eprintln!("Target disk space before backup:");
	eprintln!("  Total:     {}", ByteSize(initial_disk_space.total));
	eprintln!("  Available: {}", ByteSize(initial_disk_space.available));
	eprintln!("  Used:      {}", ByteSize(initial_disk_space.used));
	eprintln!();

	// Load the MD5 lists of all existing backup sets to find files to hardlink to.
	// Done before creating anything so a missing/broken MD5 list fails early.
	let existing_sets = ExistingSets::load(Path::new(dest))?;
	if existing_sets.is_empty() {
		eprintln!("No existing backup sets found, all files will be copied.");
	} else {
		eprintln!("Backup sets available for hard-linking (newest first):");
		for set in existing_sets.sets() {
			eprintln!("  {}", set.display());
		}
	}
	eprintln!();

	// Create a new backup set with wip_ prefix (renamed on completion)
	let backup_set_name = set_namer::generate_backup_set_name();
	let wip_backup_set_name = format!("{}{}", WIP_PREFIX, backup_set_name);
	let wip_backup_set_path = Path::new(dest).join(&wip_backup_set_name);
	fs::create_dir_all(&wip_backup_set_path)?;

	eprintln!("Backing up {} into {:?} …", source, wip_backup_set_path);

	// Copy the source folder to the backup set, using hardlinks for unchanged files.
	// Pass the final name (without wip_) as session_id so MD5/stats files use the final name.
	let stats = copy_into_set(
		Path::new(source),
		&wip_backup_set_path,
		existing_sets,
		&backup_set_name,
		initial_disk_space,
		&copy_folder::CopyConfig {
			options,
			backup_root: dest,
		},
	)?;

	// Make sure everything is really on the disk before the set is marked
	// complete, or unplugging the disk soon after could leave a "complete"
	// set with empty or partial files.
	eprintln!("Flushing writes to the backup disk...");
	let counters = stats.counters();
	counters.time(Op::FinalSync, || sync_filesystem(Path::new(dest)))?;

	// Backup completed successfully - rename backup set folder from wip_ to final name
	// (MD5 and stats files already use the final name via session_id)
	let final_backup_set_path = Path::new(dest).join(&backup_set_name);
	counters.time(Op::DstMeta, || {
		fs::rename(&wip_backup_set_path, &final_backup_set_path)
	})?;
	counters.time(Op::FinalSync, || sync_filesystem(Path::new(dest)))?;

	// Stats last, so they include the final sync
	if let Ok(final_disk_space) = disk_space::get_disk_space(Path::new(dest)) {
		stats.set_final_disk_space(final_disk_space);
	}
	stats.save()?;
	stats.print_summary();
	stats.print_vanished_files();
	stats.print_inaccessible_files();

	Ok(backup_set_name)
}

/// Copy the source into the new set, with the output thread running, then
/// save the set's MD5 list. Returns the stats, for the caller to save once
/// the set is complete.
fn copy_into_set(
	source_path: &Path,
	dest_path: &Path,
	existing_sets: ExistingSets,
	session_id: &str,
	initial_disk_space: DiskSpace,
	copy_config: &CopyConfig,
) -> io::Result<BackupStats> {
	let backup_root = Path::new(copy_config.backup_root);
	eprintln!(
		"backing up folder {} into {}",
		source_path.display(),
		dest_path.display()
	);

	// Look up the environment first, then create the backup context, so the
	// run's counters cover the size check but not the lookups
	let existing_set_names = existing_sets
		.sets()
		.iter()
		.map(|set| {
			set.file_name()
				.unwrap_or_default()
				.to_string_lossy()
				.to_string()
		})
		.collect();
	let report_inputs = ReportInputs {
		environment: Environment::detect(source_path, backup_root),
		settings: copy_config.options.settings(),
		first_backup: existing_sets.is_empty(),
	};
	let disk_identity = disk_space::get_disk_identity(backup_root);

	let mut context = BackupContext::new(
		dest_path,
		existing_sets,
		session_id,
		Some(initial_disk_space),
	);
	context.stats.set_existing_sets(existing_set_names);
	context.stats.set_report_inputs(report_inputs);
	match disk_identity {
		Ok(identity) => context.stats.set_disk_identity(identity),
		Err(e) => eprintln!("Warning: could not identify backup disk: {}", e),
	}

	// Calculate total size for progress tracking (0 = unknown)
	if copy_config.options.skip_size_check {
		eprintln!("Skipping total size calculation, progress will not show an ETA");
	} else {
		eprintln!("Calculating total size...");
		let size_calc_start = std::time::Instant::now();
		let totals = calculate_total_size(source_path, context.stats.counters())?;
		let size_calc_duration = size_calc_start.elapsed();
		eprintln!(
			"Total size: {} ({} bytes, {} files) - calculated in {:.2}s",
			ByteSize(totals.bytes),
			totals.bytes,
			totals.files,
			size_calc_duration.as_secs_f64()
		);
		context
			.stats
			.set_size_check(totals.bytes, totals.files, size_calc_duration);
	}

	// From here the log goes through the output thread, until the copying is
	// done (or fails: dropping it shows everything logged first)
	let output = Output::start(
		&context.stats,
		copy_config
			.options
			.shows_dashboard()
			.then_some(copy_config.options.dashboard_window),
	);
	context.log = output.log();
	copy_folder::copy_folder(source_path, dest_path, &mut context, copy_config)?;
	output.finish();
	context.log = Log::direct();

	// The MD5 list can be hundreds of MB; without it the set is unusable
	if copy_config.options.auto_delete {
		ensure_space(
			context.md5_store_estimated_size(),
			backup_root,
			dest_path,
			&mut context,
		)?;
	}
	context.save_md5_store()?;
	if let Ok(md5_metadata) = fs::metadata(context.md5_file_path()) {
		context.stats.set_md5_store_size(md5_metadata.len());
	}

	Ok(context.stats)
}

/// Flush all buffered writes for the filesystem containing `path` to disk.
fn sync_filesystem(path: &Path) -> io::Result<()> {
	rustix::fs::syncfs(fs::File::open(path)?)?;
	Ok(())
}
