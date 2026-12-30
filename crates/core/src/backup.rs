use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::backup_sets::WIP_PREFIX;
use crate::backup_sets::existing_sets::ExistingSets;
use crate::backup_sets::set_namer;
use crate::dhcopy::context::BackupContext;
use crate::dhcopy::copy_folder::{self, CopyConfig};
use crate::dhcopy::size_check::calculate_total_size;
use crate::dhcopy::space::ensure_space;
use crate::disk_space;
use crate::error::{BackupError, about};
use crate::events::{Event, Frontend, Output};
use crate::report::backup_stats::{BackupStats, ReportInputs};
use crate::report::counters::Op;
use crate::report::environment::Environment;
use crate::report::log::{LogFile, Logged, format_warnings};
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
}

impl Default for BackupOptions {
	fn default() -> Self {
		BackupOptions {
			auto_delete: false,
			skip_size_check: false,
			full_hash: false,
			memory_limit: DEFAULT_MEMORY_LIMIT,
			flush_interval: DEFAULT_FLUSH_INTERVAL,
		}
	}
}

impl BackupOptions {
	/// Every setting in effect, defaults included, for the design report,
	/// with how the frontend shows the run
	pub fn settings(&self, output: &str) -> Vec<(&'static str, String)> {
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
			("output", output.to_string()),
		]
	}
}

/// A completed backup
#[derive(Debug, Clone)]
pub struct BackupResult {
	/// The new set's name, dhb-set-YYYYMMDD-HHMMSS
	pub set_name: String,
	/// The new set's folder
	pub set_path: PathBuf,
	/// The stats file saved beside the set
	pub stats_path: PathBuf,
	/// The stats file's contents: the summary and the design report
	pub summary: Vec<String>,
	/// Every warning logged during the run, in order, to repeat at the end
	pub warnings: Vec<String>,
	/// The run's log, saved beside the set
	pub log_path: PathBuf,
}

/// A backup that failed, with the warnings logged before it did
#[derive(Debug)]
pub struct BackupFailure {
	pub error: BackupError,
	/// Every warning logged before the failure, in order
	pub warnings: Vec<String>,
	/// The run's log, left beside the unfinished set, if it got that far
	pub log_path: Option<PathBuf>,
}

/// What a run has set up, for reporting a failure
struct Started {
	stats: BackupStats,
	log: LogFile,
}

/// Back up `source` into a new set in `dest`, showing the run with
/// `frontend`.
///
/// Creates backup sets with a `wip_` prefix during backup, then renames to the
/// final name upon successful completion. This ensures that incomplete backups
/// (e.g. process killed, out of disk space) are not mistaken for complete sets,
/// which could be a data integrity disaster.
pub fn backup(
	source: &str,
	dest: &str,
	options: &BackupOptions,
	frontend: Box<dyn Frontend>,
) -> Result<BackupResult, Box<BackupFailure>> {
	// Filled in once the run's stats and log exist, for reporting a failure
	let mut started = None;
	run(source, dest, options, frontend, &mut started).map_err(|e| {
		let error = BackupError::from(e);
		let Some(Started { stats, log }) = started else {
			return Box::new(BackupFailure {
				error,
				warnings: vec![],
				log_path: None,
			});
		};
		let mut warnings = stats.warnings();
		log.write(
			format_warnings(&warnings)
				.into_iter()
				.chain([String::new(), format!("Backup failed: {}", error)]),
		);
		if let Err(e) = log.finish() {
			warnings.push(log_not_saved(log.path(), &e));
		}
		Box::new(BackupFailure {
			error,
			warnings,
			log_path: Some(log.path().to_path_buf()),
		})
	})
}

fn log_not_saved(path: &Path, e: &io::Error) -> String {
	format!("Couldn't save all of the log, {}: {}", path.display(), e)
}

fn run(
	source: &str,
	dest: &str,
	options: &BackupOptions,
	frontend: Box<dyn Frontend>,
	started: &mut Option<Started>,
) -> io::Result<BackupResult> {
	let source_path = Path::new(source);
	let backup_root = Path::new(dest);
	fs::create_dir_all(backup_root).map_err(about(backup_root.display()))?;
	let initial_disk_space =
		disk_space::get_disk_space(backup_root).map_err(about(backup_root.display()))?;

	// Load the MD5 lists of all existing backup sets to find files to hardlink to.
	// Done before creating anything so a missing/broken MD5 list fails early.
	let existing_sets = ExistingSets::load(backup_root)?;

	// The final name (without wip_) is the session id, so the MD5 list and
	// stats files are named for the complete set
	let set_name = set_namer::generate_backup_set_name();
	let wip_set_path = backup_root.join(format!("{}{}", WIP_PREFIX, set_name));

	// Look up the environment first, then create the stats, so the run's
	// counters cover the size check but not the lookups
	let report_inputs = ReportInputs {
		environment: Environment::detect(source_path, backup_root),
		settings: options.settings(&frontend.describe()),
		first_backup: existing_sets.is_empty(),
	};
	let disk_identity = disk_space::get_disk_identity(backup_root);
	let stats = BackupStats::new(&wip_set_path, &set_name, Some(initial_disk_space));
	stats.set_report_inputs(report_inputs);
	stats.set_existing_sets(
		existing_sets
			.sets()
			.iter()
			.map(|set| {
				set.file_name()
					.unwrap_or_default()
					.to_string_lossy()
					.to_string()
			})
			.collect(),
	);

	// The log is named like the set: wip_ until the set is complete
	let log_file = LogFile::create(&backup_root.join(format!("{}{}.log", WIP_PREFIX, set_name)))?;
	*started = Some(Started {
		stats: stats.clone(),
		log: log_file.clone(),
	});

	// From here everything goes to the frontend and the log, through the
	// output thread. If the backup fails, dropping it shows everything sent
	// first.
	let frontend = Box::new(Logged {
		log: log_file.clone(),
		inner: frontend,
	});
	let output = Output::start(frontend, stats.clone());
	let log = output.log();
	log.send(Event::Program);
	log.send(Event::DiskSpaceBefore(initial_disk_space));
	log.send(Event::ExistingSets(existing_sets.sets().to_vec()));
	match disk_identity {
		Ok(identity) => stats.set_disk_identity(identity),
		Err(e) => log.warning(format!("could not identify backup disk: {}", e)),
	}

	fs::create_dir_all(&wip_set_path).map_err(about(wip_set_path.display()))?;
	log.send(Event::SetStarted {
		source: source_path.to_path_buf(),
		set: wip_set_path.clone(),
	});
	let mut context = BackupContext::new(
		&wip_set_path,
		existing_sets,
		&set_name,
		stats.clone(),
		log.clone(),
	);
	let copy_config = CopyConfig {
		options,
		backup_root: dest,
	};
	copy_into_set(source_path, &wip_set_path, &mut context, &copy_config)?;

	// Make sure everything is really on the disk before the set is marked
	// complete, or unplugging the disk soon after could leave a "complete"
	// set with empty or partial files.
	log.send(Event::Flushing);
	let counters = stats.counters();
	counters
		.time(Op::FinalSync, || sync_filesystem(backup_root))
		.map_err(about(backup_root.display()))?;

	// Backup completed successfully - rename backup set folder from wip_ to final name
	// (MD5 and stats files already use the final name via session_id)
	let set_path = backup_root.join(&set_name);
	counters
		.time(Op::DstMeta, || fs::rename(&wip_set_path, &set_path))
		.map_err(about(format!(
			"renaming {} to {}",
			wip_set_path.display(),
			set_path.display()
		)))?;
	counters
		.time(Op::FinalSync, || sync_filesystem(backup_root))
		.map_err(about(backup_root.display()))?;

	// Stats last, so they include the final sync
	if let Ok(final_disk_space) = disk_space::get_disk_space(backup_root) {
		stats.set_final_disk_space(final_disk_space);
	}
	let stats_path = stats.save()?;
	log.send(Event::StatsSaved(stats_path.clone()));
	output.finish();

	// How the run ended, then the log takes the set's name too
	let summary = stats.format_summary();
	let mut warnings = stats.warnings();
	let mut log_file = log_file;
	log_file.write(
		std::iter::once(String::new())
			.chain(summary.iter().cloned())
			.chain(format_warnings(&warnings)),
	);
	let log_path = backup_root.join(format!("{}.log", set_name));
	if let Err(e) = log_file.finish().and_then(|()| log_file.rename(&log_path)) {
		warnings.push(log_not_saved(log_file.path(), &e));
	}

	Ok(BackupResult {
		set_name,
		set_path,
		stats_path,
		summary,
		warnings,
		log_path: log_file.path().to_path_buf(),
	})
}

/// Copy the source into the new set, then save the set's MD5 list
fn copy_into_set(
	source_path: &Path,
	dest_path: &Path,
	context: &mut BackupContext,
	copy_config: &CopyConfig,
) -> io::Result<()> {
	let backup_root = Path::new(copy_config.backup_root);

	// Calculate total size for progress tracking (0 = unknown)
	if copy_config.options.skip_size_check {
		context.log.send(Event::SizeCheckSkipped);
	} else {
		context.log.send(Event::SizeCheckStarted);
		let size_calc_start = std::time::Instant::now();
		let totals = calculate_total_size(source_path, context.stats.counters())?;
		let elapsed = size_calc_start.elapsed();
		context.log.send(Event::SizeChecked {
			bytes: totals.bytes,
			files: totals.files,
			elapsed,
		});
		context
			.stats
			.set_size_check(totals.bytes, totals.files, elapsed);
	}

	copy_folder::copy_folder(source_path, dest_path, context, copy_config)?;

	// The MD5 list can be hundreds of MB; without it the set is unusable
	if copy_config.options.auto_delete {
		ensure_space(
			context.md5_store_estimated_size(),
			backup_root,
			dest_path,
			context,
		)?;
	}
	let (list, checksum) = context.save_md5_store()?;
	if let Ok(md5_metadata) = fs::metadata(&list) {
		context.stats.set_md5_store_size(md5_metadata.len());
	}
	context.log.send(Event::Md5Saved { list, checksum });
	Ok(())
}

/// Flush all buffered writes for the filesystem containing `path` to disk.
#[cfg(target_os = "linux")]
fn sync_filesystem(path: &Path) -> io::Result<()> {
	rustix::fs::syncfs(fs::File::open(path)?)?;
	Ok(())
}

/// Flush all buffered writes to disk: there's no syncfs, so every
/// filesystem's
#[cfg(all(unix, not(target_os = "linux")))]
fn sync_filesystem(_path: &Path) -> io::Result<()> {
	rustix::fs::sync();
	Ok(())
}

/// Windows can only flush a whole volume as an administrator, so this
/// leaves it to the system (eject the disk before unplugging it)
#[cfg(windows)]
fn sync_filesystem(_path: &Path) -> io::Result<()> {
	Ok(())
}
