//! The operations each run's time is split into (ADR-006, Cost model)

/// The operations of ADR-006's cost model, plus the run-level categories
/// that make up the rest of the run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
	/// Source metadata: walking folders, reading `.dhbignore`, `stat`, `open`
	SrcMeta,
	/// Reading file data from the source
	Read,
	/// MD5
	Hash,
	/// Backup disk metadata: `stat`, link, `mkdir`, `chmod`, `utime`, `open`, close
	DstMeta,
	/// Writing file data to the backup disk
	Write,
	/// Writing file data that was then replaced by a link
	Waste,
	/// Flushing to disk before and after completing the set
	FinalSync,
	/// Finding and deleting old sets
	AutoDelete,
}

impl Op {
	pub const ALL: [Op; 8] = [
		Op::SrcMeta,
		Op::Read,
		Op::Hash,
		Op::DstMeta,
		Op::Write,
		Op::Waste,
		Op::FinalSync,
		Op::AutoDelete,
	];

	pub fn label(self) -> &'static str {
		match self {
			Op::SrcMeta => "source metadata",
			Op::Read => "source reads",
			Op::Hash => "hashing",
			Op::DstMeta => "backup disk metadata",
			Op::Write => "backup disk writes",
			Op::Waste => "wasted writes",
			Op::FinalSync => "final sync",
			Op::AutoDelete => "auto-delete",
		}
	}
}
