//! Writing a new copy: leaving holes where the data is all zeros
//! (ADR-005), with background flushes (ADR-006), and counting the writes

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Instant;

use crate::backup_disk::flush::Flusher;
use crate::context::CopyConfig;
use crate::report::backup_stats::BackupStats;
use crate::report::counters::Counters;
use crate::report::op::Op;

/// Zero blocks of this size are left as holes (matches typical filesystem
/// block size). See doc/adr/0005-sparse-file-preservation.md
const SPARSE_BLOCK_SIZE: usize = 4096;

/// Writes a new copy, leaving holes where the data is all zeros so sparse
/// files stay sparse. See doc/adr/0005-sparse-file-preservation.md
pub(super) struct SparseWriter<'a> {
	file: File,
	/// Logical length so far, holes included
	position: u64,
	written: Written,
	flusher: Flusher,
	stats: &'a BackupStats,
}

impl<'a> SparseWriter<'a> {
	pub(super) fn create(
		dst_path: &Path,
		config: &CopyConfig,
		stats: &'a BackupStats,
	) -> io::Result<Self> {
		let file = stats
			.counters()
			.time(Op::DstMeta, || File::create(dst_path))?;
		Ok(SparseWriter {
			file,
			position: 0,
			written: Written::default(),
			flusher: Flusher::new(config.options.flush_interval),
			stats,
		})
	}

	pub(super) fn write(&mut self, data: &[u8]) -> io::Result<()> {
		for region in sparse_regions(data) {
			match region {
				Region::Data(range) => {
					let start = Instant::now();
					self.file.write_all(&data[range.clone()])?;
					self.written
						.add(self.stats.counters(), start.elapsed(), range.len() as u64);
					self.position += range.len() as u64;
					let start = Instant::now();
					if self.flusher.after_write(&self.file, self.position)? {
						// Waiting for the backup disk to take earlier writes
						self.written
							.add_time(self.stats.counters(), start.elapsed());
					}
				}
				Region::Hole(len) => {
					self.file.seek(SeekFrom::Current(len as i64))?;
					self.stats.add_hole_bytes(len as u64);
					self.position += len as u64;
				}
			}
		}
		Ok(())
	}

	/// Set the length (seeking past the end doesn't, for trailing holes) and
	/// close the file
	pub(super) fn finish(self) -> io::Result<Written> {
		let counters = self.stats.counters();
		counters.time(Op::DstMeta, || self.file.set_len(self.position))?;
		counters.time(Op::DstMeta, || drop(self.file));
		Ok(self.written)
	}
}

#[derive(Debug, PartialEq, Eq)]
enum Region {
	Data(std::ops::Range<usize>),
	Hole(usize),
}

/// Split data into runs of non-zero and all-zero blocks
fn sparse_regions(data: &[u8]) -> Vec<Region> {
	let mut regions: Vec<Region> = Vec::new();
	for (index, block) in data.chunks(SPARSE_BLOCK_SIZE).enumerate() {
		let start = index * SPARSE_BLOCK_SIZE;
		let end = start + block.len();
		let zero = block.iter().all(|&b| b == 0);
		match (regions.last_mut(), zero) {
			(Some(Region::Hole(len)), true) => *len += block.len(),
			(Some(Region::Data(range)), false) => range.end = end,
			(_, true) => regions.push(Region::Hole(block.len())),
			(_, false) => regions.push(Region::Data(start..end)),
		}
	}
	regions
}

/// Writes to one new copy, counted under `Write` as they happen and moved to
/// `Waste` if the copy is then replaced by a link
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Written {
	calls: u64,
	nanos: u64,
	bytes: u64,
}

impl Written {
	fn add(&mut self, counters: &Counters, elapsed: std::time::Duration, bytes: u64) {
		counters.record(Op::Write, elapsed, bytes);
		self.calls += 1;
		self.nanos += elapsed.as_nanos() as u64;
		self.bytes += bytes;
	}

	/// Time spent on the writes without another call, e.g. flushing
	fn add_time(&mut self, counters: &Counters, elapsed: std::time::Duration) {
		counters.add_time(Op::Write, elapsed);
		self.nanos += elapsed.as_nanos() as u64;
	}

	/// The copy these writes made was thrown away
	pub(super) fn wasted(self, counters: &Counters) {
		counters.move_writes_to_waste(self.calls, self.nanos, self.bytes);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn sparse_regions_coalesce_blocks() {
		let mut data = vec![0u8; SPARSE_BLOCK_SIZE * 5 + 10];
		data[SPARSE_BLOCK_SIZE * 2] = 1; // third block has data
		data[SPARSE_BLOCK_SIZE * 3 + 1] = 1; // and the fourth
		let end = data.len();
		data[end - 1] = 1; // short last block

		assert_eq!(
			sparse_regions(&data),
			vec![
				Region::Hole(SPARSE_BLOCK_SIZE * 2),
				Region::Data(SPARSE_BLOCK_SIZE * 2..SPARSE_BLOCK_SIZE * 4),
				Region::Hole(SPARSE_BLOCK_SIZE),
				Region::Data(SPARSE_BLOCK_SIZE * 5..end),
			]
		);
		assert!(sparse_regions(&[]).is_empty());
	}
}
