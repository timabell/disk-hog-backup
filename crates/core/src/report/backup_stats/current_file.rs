//! The file being backed up right now, for progress

use std::path::PathBuf;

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
