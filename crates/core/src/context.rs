//! State carried through one backup run's walk of the source

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::backup_sets::existing_sets::ExistingSets;
use crate::backup_sets::md5_store::Md5Store;
use crate::options::BackupOptions;
use crate::output::Log;
use crate::report::backup_stats::BackupStats;

/// Everything the walk needs across files: the sets to link from, the new
/// set's MD5 list, the run's stats and log, and what this run has backed up
pub struct BackupContext {
	pub existing_sets: ExistingSets,
	pub new_md5_store: Md5Store,
	pub stats: BackupStats,
	/// Where to log each file and anything else worth a line
	pub log: Log,
	/// Files already backed up in this run, by content, as paths relative
	/// to the new set, to link duplicates to
	pub(super) this_run: HashMap<[u8; 16], PathBuf>,
	/// Reused for reading files into memory
	pub(super) buffer: Vec<u8>,
}

impl BackupContext {
	pub fn new(
		backup_root: &Path,
		existing_sets: ExistingSets,
		session_id: &str,
		stats: BackupStats,
		log: Log,
	) -> Self {
		BackupContext {
			existing_sets,
			new_md5_store: Md5Store::new(backup_root, session_id),
			stats,
			log,
			this_run: HashMap::new(),
			buffer: Vec::new(),
		}
	}

	pub fn md5_store_estimated_size(&self) -> u64 {
		self.new_md5_store.estimated_size()
	}

	/// Returns the paths of the MD5 list and its checksum
	pub fn save_md5_store(&self) -> io::Result<(PathBuf, PathBuf)> {
		self.new_md5_store.save()
	}

	/// A path that couldn't be read, so isn't backed up
	pub fn skip_inaccessible(&self, path: &Path, what: &str) {
		self.stats.add_inaccessible_file(path.to_path_buf());
		self.log.warning(format!(
			"Permission denied, {} not backed up: {}",
			what,
			path.display()
		));
	}

	/// A file that was deleted between being listed and being read, so
	/// isn't backed up
	pub fn skip_vanished(&self, path: &Path) {
		self.stats.add_vanished_file(path.to_path_buf());
		self.log.warning(format!(
			"Deleted while the backup ran, not backed up: {}",
			path.display()
		));
	}

	/// Returns the path where the MD5 file will be saved.
	pub fn md5_file_path(&self) -> std::path::PathBuf {
		self.new_md5_store.md5_file_path()
	}
}

/// Configuration for copying files into a backup set
pub struct CopyConfig<'a> {
	pub options: &'a BackupOptions,
	/// Folder containing all the backup sets
	pub backup_root: &'a str,
}
