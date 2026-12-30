//! What had happened to each file since the last backup (ADR-006,
//! Workload)

/// What had happened to a file since the last backup (ADR-006, Workload)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCase {
	/// Same size and mtime as the copy at the same path
	Unchanged,
	/// Content not found anywhere, and the path wasn't in any set
	New,
	/// Content not found anywhere, at a path that was in a set (changed in place)
	Changed,
	/// Same content as the newest copy at the same path, but a new mtime
	Touched,
	/// Same content as a copy at a different path
	Moved,
	/// Same content as an older copy at the same path
	Reverted,
	/// Same content as a file already backed up in this run
	Duplicate,
}

impl FileCase {
	pub const ALL: [FileCase; 7] = [
		FileCase::Unchanged,
		FileCase::New,
		FileCase::Changed,
		FileCase::Touched,
		FileCase::Moved,
		FileCase::Reverted,
		FileCase::Duplicate,
	];

	pub fn label(self) -> &'static str {
		match self {
			FileCase::Unchanged => "unchanged",
			FileCase::New => "new",
			FileCase::Changed => "changed",
			FileCase::Touched => "touched",
			FileCase::Moved => "moved",
			FileCase::Reverted => "reverted",
			FileCase::Duplicate => "duplicate",
		}
	}
}
