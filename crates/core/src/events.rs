//! What a backup run tells its frontend (ADR-007, Log): one [`Event`] per
//! file and one for each step of the run. The engine doesn't print; the
//! [`crate::output`] thread hands events to the [`crate::frontend::Frontend`].

use std::path::PathBuf;
use std::time::Duration;

use crate::disk::space::DiskSpace;
use crate::report::counters::FileCase;

/// What happened to one file
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
	Linked,
	Copied,
}

impl Outcome {
	pub fn label(self) -> &'static str {
		match self {
			Outcome::Linked => "linked",
			Outcome::Copied => "copied",
		}
	}
}

/// One file backed up
#[derive(Debug, Clone)]
pub struct FileRecord {
	/// Relative to the source folder
	pub path: PathBuf,
	pub case: FileCase,
	pub outcome: Outcome,
	pub size: u64,
	/// How long the file took
	pub elapsed: Duration,
	/// Where a link came from, or why a copy was needed
	pub detail: String,
}

/// Something that happened during a run, in order
#[derive(Debug, Clone)]
pub enum Event {
	/// The program's name, version, licence and home, first, so the log
	/// says what made it
	Program,
	/// The backup disk's space before anything is written
	DiskSpaceBefore(DiskSpace),
	/// The complete sets that files can be linked to, newest first
	ExistingSets(Vec<PathBuf>),
	/// The new set has been created (with its `wip_` name) and copying starts
	SetStarted { source: PathBuf, set: PathBuf },
	/// Adding up the source was skipped (no percentage or ETA)
	SizeCheckSkipped,
	/// Adding up the source has started
	SizeCheckStarted,
	/// The source's size, and how long it took to add up
	SizeChecked {
		bytes: u64,
		files: u64,
		elapsed: Duration,
	},
	/// One file backed up
	File(FileRecord),
	/// Anything else worth a line: skipped files, deleted sets
	Message(String),
	/// Something went wrong but the backup carries on, such as a file that
	/// couldn't be backed up. Each is repeated at the end of the run.
	Warning(String),
	/// The new set's MD5 list and its checksum have been written
	Md5Saved { list: PathBuf, checksum: PathBuf },
	/// Waiting for everything to reach the backup disk
	Flushing,
	/// The run's stats file has been written
	StatsSaved(PathBuf),
}
