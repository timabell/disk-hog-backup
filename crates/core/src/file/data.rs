//! Reading and hashing file contents, and writing the copy: into memory for
//! small files, in one streamed pass for large ones

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::Instant;

use super::write::{SparseWriter, Written};
use crate::context::CopyConfig;
use crate::report::backup_stats::BackupStats;
use crate::report::counters::Counters;
use crate::report::op::Op;

/// Read size for files over the memory limit
const CHUNK_SIZE: usize = 1024 * 1024;

/// Read a whole file into `buffer`. Returns false if it vanished.
pub(super) fn read_into_memory(
	src_path: &Path,
	buffer: &mut Vec<u8>,
	stats: &BackupStats,
) -> io::Result<bool> {
	let counters = stats.counters();
	let Some(mut file) = open_source(src_path, stats)? else {
		return Ok(false);
	};
	buffer.clear();
	let start = Instant::now();
	let bytes = file.read_to_end(buffer)?;
	counters.record(Op::Read, start.elapsed(), bytes as u64);
	counters.time(Op::SrcMeta, || drop(file));
	Ok(true)
}

/// Open a source file; None if it vanished since it was listed
fn open_source(src_path: &Path, stats: &BackupStats) -> io::Result<Option<File>> {
	match stats.counters().time(Op::SrcMeta, || File::open(src_path)) {
		Ok(file) => Ok(Some(file)),
		Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
		Err(e) => Err(e),
	}
}

/// Copy a large file in one pass, hashing as it goes. Returns the hash and
/// the writes made, or None if the source vanished. On a read error the
/// partial copy is removed.
pub(super) fn stream_copy(
	src_path: &Path,
	dst_path: &Path,
	config: &CopyConfig,
	stats: &BackupStats,
) -> io::Result<Option<([u8; 16], Written)>> {
	let counters = stats.counters();
	let Some(mut src) = open_source(src_path, stats)? else {
		return Ok(None);
	};
	let mut dst = SparseWriter::create(dst_path, config, stats)?;
	let mut hasher = Hasher::new();
	let mut buffer = vec![0; CHUNK_SIZE];

	let result = (|| -> io::Result<()> {
		loop {
			let start = Instant::now();
			let n = src.read(&mut buffer)?;
			counters.record(Op::Read, start.elapsed(), n as u64);
			if n == 0 {
				return Ok(());
			}
			hasher.update(&buffer[..n], counters);
			dst.write(&buffer[..n])?;
		}
	})();
	counters.time(Op::SrcMeta, || drop(src));

	match result.and_then(|()| dst.finish()) {
		Ok(written) => Ok(Some((hasher.finish(), written))),
		Err(e) => {
			// Don't leave a partial copy to be mistaken for a backed up file
			match counters.time(Op::DstMeta, || fs::remove_file(dst_path)) {
				Ok(()) => {}
				Err(remove_err) if remove_err.kind() == io::ErrorKind::NotFound => {}
				Err(remove_err) => return Err(remove_err),
			}
			Err(e)
		}
	}
}

pub(super) fn write_from_memory(
	dst_path: &Path,
	data: &[u8],
	config: &CopyConfig,
	stats: &BackupStats,
) -> io::Result<Written> {
	let mut dst = SparseWriter::create(dst_path, config, stats)?;
	dst.write(data)?;
	dst.finish()
}

/// MD5, fed bytes as they're read. Kept separate so it could be moved to its
/// own thread (ADR-006, Hasher thread).
pub(super) struct Hasher(md5::Context);

impl Hasher {
	pub(super) fn new() -> Self {
		Hasher(md5::Context::new())
	}

	pub(super) fn update(&mut self, data: &[u8], counters: &Counters) {
		let start = Instant::now();
		self.0.consume(data);
		counters.record(Op::Hash, start.elapsed(), data.len() as u64);
	}

	pub(super) fn finish(self) -> [u8; 16] {
		self.0.finalize().0
	}
}
