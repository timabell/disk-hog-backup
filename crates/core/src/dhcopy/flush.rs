//! Background flushes (ADR-006, Flushing).
//!
//! The OS holds written data in memory and writes it to the disk later, so
//! without flushing, write times and the progress rate measure memory, not
//! the backup disk. Every `interval` bytes of a copy, this starts writing out
//! the range just written without waiting for it, and waits for the range
//! before, which has had a whole interval to finish. That keeps the disk busy
//! while the next range is read and hashed, and stops unwritten data
//! building up.
//!
//! Linux only, using `sync_file_range`. It's "not suitable for data
//! integrity operations", which is fine here: it's only for pacing and honest
//! rates, and the `syncfs` at the end of the set makes it durable.
//!
//! # Why it's here, and when to consider removing it
//!
//! It isn't needed for safety: a set only gets its final name after a
//! `syncfs` before and after the rename, whether or not this ran. It buys:
//!
//! - **Honest progress.** Without it the copy runs at memory speed until
//!   unwritten data reaches the kernel's limit (`dirty_ratio`, often about
//!   20% of memory), then slows suddenly, so the rate and ETA are wrong for
//!   the first several GB.
//! - **No long pause at the end.** Unwritten data doesn't pile up, so the
//!   final "Flushing writes to the backup disk…" step is short.
//!
//! Not `fsync` or `fdatasync`, because they wait for the disk. With one
//! copy thread, nothing is read or hashed while they wait, and they also
//! write metadata and flush the drive's cache, which is slow when repeated
//! across many files. `SYNC_FILE_RANGE_WRITE` starts the write-out and
//! returns, so the disk writes while the next range is read and hashed
//! (ADR-006, Flushing).
//!
//! Without it, Linux still starts writing on its own once unwritten data
//! reaches `dirty_background_ratio` (about 10% of memory), so backups work
//! just as well, only with over-optimistic progress early on and a longer
//! final flush. The benefit was reasoned rather than measured.
//!
//! It costs the crate's only `unsafe` call, its `libc` dependency, this
//! file and `--flush-interval`. Consider removing it if design reports
//! from real runs with `--flush-interval 0` show rates no less honest and a
//! final sync no longer than with the default, or if it's ever found to
//! slow backups down.

use std::fs::File;
use std::io;

/// Whether background flushes work on this OS
pub const SUPPORTED: bool = cfg!(target_os = "linux");

#[derive(Debug, PartialEq, Eq)]
enum FlushOp {
	/// Start writing out this range (offset, length) without waiting
	Start(u64, u64),
	/// Wait for this range to be on the disk
	Wait(u64, u64),
}

pub struct Flusher {
	/// Bytes between flushes, 0 for none
	interval: u64,
	/// Ranges started so far
	started: u64,
}

impl Flusher {
	pub fn new(interval: u64) -> Self {
		Flusher {
			interval: if SUPPORTED { interval } else { 0 },
			started: 0,
		}
	}

	/// Call after writing up to `position`. Returns whether it flushed
	/// anything.
	pub fn after_write(&mut self, file: &File, position: u64) -> io::Result<bool> {
		let ops = self.plan(position);
		for op in &ops {
			match *op {
				FlushOp::Start(offset, len) => start_write_out(file, offset, len)?,
				FlushOp::Wait(offset, len) => wait_for_write_out(file, offset, len)?,
			}
		}
		Ok(!ops.is_empty())
	}

	fn plan(&mut self, position: u64) -> Vec<FlushOp> {
		let mut ops = vec![];
		if self.interval == 0 {
			return ops;
		}
		while position >= (self.started + 1) * self.interval {
			let range = self.started;
			ops.push(FlushOp::Start(range * self.interval, self.interval));
			if range > 0 {
				ops.push(FlushOp::Wait((range - 1) * self.interval, self.interval));
			}
			self.started += 1;
		}
		ops
	}
}

#[cfg(target_os = "linux")]
fn sync_file_range(file: &File, offset: u64, len: u64, flags: libc::c_uint) -> io::Result<()> {
	use std::os::fd::AsRawFd;
	let to_off = |n: u64| libc::off64_t::try_from(n).map_err(io::Error::other);
	// SAFETY: the descriptor is open for as long as `file` is borrowed, and
	// sync_file_range only reads its arguments.
	let result =
		unsafe { libc::sync_file_range(file.as_raw_fd(), to_off(offset)?, to_off(len)?, flags) };
	if result == 0 {
		Ok(())
	} else {
		Err(io::Error::last_os_error())
	}
}

#[cfg(target_os = "linux")]
fn start_write_out(file: &File, offset: u64, len: u64) -> io::Result<()> {
	sync_file_range(file, offset, len, libc::SYNC_FILE_RANGE_WRITE)
}

#[cfg(target_os = "linux")]
fn wait_for_write_out(file: &File, offset: u64, len: u64) -> io::Result<()> {
	sync_file_range(
		file,
		offset,
		len,
		libc::SYNC_FILE_RANGE_WAIT_BEFORE
			| libc::SYNC_FILE_RANGE_WRITE
			| libc::SYNC_FILE_RANGE_WAIT_AFTER,
	)
}

#[cfg(not(target_os = "linux"))]
fn start_write_out(_file: &File, _offset: u64, _len: u64) -> io::Result<()> {
	Ok(())
}

#[cfg(not(target_os = "linux"))]
fn wait_for_write_out(_file: &File, _offset: u64, _len: u64) -> io::Result<()> {
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[cfg(target_os = "linux")]
	#[test]
	fn starts_each_range_and_waits_for_the_one_before() {
		let mut flusher = Flusher::new(100);
		assert_eq!(flusher.plan(99), vec![]);
		assert_eq!(flusher.plan(100), vec![FlushOp::Start(0, 100)]);
		assert_eq!(flusher.plan(150), vec![]);
		// A big write can cross more than one boundary
		assert_eq!(
			flusher.plan(320),
			vec![
				FlushOp::Start(100, 100),
				FlushOp::Wait(0, 100),
				FlushOp::Start(200, 100),
				FlushOp::Wait(100, 100),
			]
		);
	}

	#[test]
	fn zero_interval_never_flushes() {
		let mut flusher = Flusher::new(0);
		assert_eq!(flusher.plan(u64::MAX), vec![]);
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn flushes_a_real_file() {
		use std::io::Write;
		let dir = tempfile::tempdir().unwrap();
		let mut file = File::create(dir.path().join("f")).unwrap();
		file.write_all(&[1u8; 8192]).unwrap();
		let mut flusher = Flusher::new(4096);
		assert!(flusher.after_write(&file, 8192).unwrap());
	}
}
