//! Paths not backed up, by reason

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
