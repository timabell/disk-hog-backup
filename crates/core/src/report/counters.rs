//! Counters for the design report (ADR-006, Stats): time, calls and bytes
//! for each operation in the cost model, and counts per file case.
//!
//! Updated from the copy path with relaxed atomics, and read whole as a
//! [`Snapshot`] by the end-of-run report and the live dashboard (ADR-007),
//! so the two can't disagree.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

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

const OPS: usize = Op::ALL.len();
const CASES: usize = FileCase::ALL.len();

#[derive(Default)]
struct OpCounter {
	calls: AtomicU64,
	nanos: AtomicU64,
	bytes: AtomicU64,
}

#[derive(Default)]
struct Tally {
	count: AtomicU64,
	bytes: AtomicU64,
}

impl Tally {
	fn add(&self, bytes: u64) {
		self.count.fetch_add(1, Ordering::Relaxed);
		self.bytes.fetch_add(bytes, Ordering::Relaxed);
	}

	fn load(&self) -> Count {
		Count {
			count: self.count.load(Ordering::Relaxed),
			bytes: self.bytes.load(Ordering::Relaxed),
		}
	}
}

pub struct Counters {
	start: Instant,
	ops: [OpCounter; OPS],
	cases: [Tally; CASES],
	link_cap_copies: Tally,
	under_memory_limit: Tally,
	over_memory_limit: Tally,
}

impl Default for Counters {
	fn default() -> Self {
		Self::new()
	}
}

impl Counters {
	pub fn new() -> Self {
		Counters {
			start: Instant::now(),
			ops: Default::default(),
			cases: Default::default(),
			link_cap_copies: Tally::default(),
			under_memory_limit: Tally::default(),
			over_memory_limit: Tally::default(),
		}
	}

	fn op(&self, op: Op) -> &OpCounter {
		&self.ops[op as usize]
	}

	/// Run `f` as one call of `op`, adding its time
	pub fn time<T>(&self, op: Op, f: impl FnOnce() -> T) -> T {
		let start = Instant::now();
		let result = f();
		self.record(op, start.elapsed(), 0);
		result
	}

	/// Add one call of `op` that took `elapsed` and moved `bytes`
	pub fn record(&self, op: Op, elapsed: Duration, bytes: u64) {
		let counter = self.op(op);
		counter.calls.fetch_add(1, Ordering::Relaxed);
		counter
			.nanos
			.fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
		counter.bytes.fetch_add(bytes, Ordering::Relaxed);
	}

	/// Add time to `op` without counting another call
	pub fn add_time(&self, op: Op, elapsed: Duration) {
		self.op(op)
			.nanos
			.fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
	}

	/// Add bytes to `op` without counting another call
	pub fn add_bytes(&self, op: Op, bytes: u64) {
		self.op(op).bytes.fetch_add(bytes, Ordering::Relaxed);
	}

	/// Re-file writes already counted under `Write` as `Waste`, once the
	/// written copy turns out to be replaced by a link
	pub fn move_writes_to_waste(&self, calls: u64, nanos: u64, bytes: u64) {
		let write = self.op(Op::Write);
		let waste = self.op(Op::Waste);
		for (from, to, n) in [
			(&write.calls, &waste.calls, calls),
			(&write.nanos, &waste.nanos, nanos),
			(&write.bytes, &waste.bytes, bytes),
		] {
			from.fetch_sub(n, Ordering::Relaxed);
			to.fetch_add(n, Ordering::Relaxed);
		}
	}

	/// Bytes moved by `op` so far
	pub fn bytes(&self, op: Op) -> u64 {
		self.op(op).bytes.load(Ordering::Relaxed)
	}

	pub fn add_file_case(&self, case: FileCase, bytes: u64) {
		self.cases[case as usize].add(bytes);
	}

	pub fn add_link_cap_copy(&self, bytes: u64) {
		self.link_cap_copies.add(bytes);
	}

	/// Count a file that was read and hashed, by whether it fitted under the
	/// memory limit
	pub fn add_hashed_file_size(&self, bytes: u64, memory_limit: u64) {
		if bytes <= memory_limit {
			self.under_memory_limit.add(bytes);
		} else {
			self.over_memory_limit.add(bytes);
		}
	}

	pub fn snapshot(&self) -> Snapshot {
		Snapshot {
			elapsed: self.start.elapsed(),
			ops: std::array::from_fn(|i| OpTotals {
				calls: self.ops[i].calls.load(Ordering::Relaxed),
				nanos: self.ops[i].nanos.load(Ordering::Relaxed),
				bytes: self.ops[i].bytes.load(Ordering::Relaxed),
			}),
			cases: std::array::from_fn(|i| self.cases[i].load()),
			link_cap_copies: self.link_cap_copies.load(),
			under_memory_limit: self.under_memory_limit.load(),
			over_memory_limit: self.over_memory_limit.load(),
		}
	}
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpTotals {
	pub calls: u64,
	pub nanos: u64,
	pub bytes: u64,
}

impl OpTotals {
	pub fn time(&self) -> Duration {
		Duration::from_nanos(self.nanos)
	}

	/// Average time per call
	pub fn per_call(&self) -> Option<Duration> {
		(self.calls > 0).then(|| Duration::from_nanos(self.nanos / self.calls))
	}

	/// Bytes per second while doing this operation
	pub fn rate(&self) -> Option<f64> {
		(self.nanos > 0 && self.bytes > 0)
			.then(|| self.bytes as f64 / Duration::from_nanos(self.nanos).as_secs_f64())
	}

	fn since(&self, earlier: &OpTotals) -> OpTotals {
		OpTotals {
			calls: self.calls.saturating_sub(earlier.calls),
			nanos: self.nanos.saturating_sub(earlier.nanos),
			bytes: self.bytes.saturating_sub(earlier.bytes),
		}
	}
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
	pub count: u64,
	pub bytes: u64,
}

impl Count {
	fn since(&self, earlier: &Count) -> Count {
		Count {
			count: self.count.saturating_sub(earlier.count),
			bytes: self.bytes.saturating_sub(earlier.bytes),
		}
	}
}

/// The counters at one moment, or the difference between two moments
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
	/// Wall-clock time covered
	pub elapsed: Duration,
	ops: [OpTotals; OPS],
	cases: [Count; CASES],
	pub link_cap_copies: Count,
	pub under_memory_limit: Count,
	pub over_memory_limit: Count,
}

impl Snapshot {
	pub fn op(&self, op: Op) -> OpTotals {
		self.ops[op as usize]
	}

	pub fn case(&self, case: FileCase) -> Count {
		self.cases[case as usize]
	}

	/// Set the time covered, for building made-up snapshots in tests
	pub fn with_elapsed(mut self, elapsed: Duration) -> Self {
		self.elapsed = elapsed;
		self
	}

	/// Set an operation's totals, for building made-up snapshots in tests
	pub fn with_op(mut self, op: Op, totals: OpTotals) -> Self {
		self.ops[op as usize] = totals;
		self
	}

	/// Set a file case's totals, for building made-up snapshots in tests
	pub fn with_case(mut self, case: FileCase, count: Count) -> Self {
		self.cases[case as usize] = count;
		self
	}

	/// What happened between `earlier` and this snapshot
	pub fn since(&self, earlier: &Snapshot) -> Snapshot {
		Snapshot {
			elapsed: self.elapsed.saturating_sub(earlier.elapsed),
			ops: std::array::from_fn(|i| self.ops[i].since(&earlier.ops[i])),
			cases: std::array::from_fn(|i| self.cases[i].since(&earlier.cases[i])),
			link_cap_copies: self.link_cap_copies.since(&earlier.link_cap_copies),
			under_memory_limit: self.under_memory_limit.since(&earlier.under_memory_limit),
			over_memory_limit: self.over_memory_limit.since(&earlier.over_memory_limit),
		}
	}

	/// Files done, of every case
	pub fn files(&self) -> Count {
		self.cases.iter().fold(Count::default(), |total, c| Count {
			count: total.count + c.count,
			bytes: total.bytes + c.bytes,
		})
	}

	/// Time in all measured operations together
	pub fn measured(&self) -> Duration {
		Duration::from_nanos(self.ops.iter().map(|o| o.nanos).sum())
	}

	/// Time not in any measured operation: hash lookups, the MD5 list,
	/// terminal output and the rest. Zero if operations overlapped (threads).
	pub fn other(&self) -> Duration {
		self.elapsed.saturating_sub(self.measured())
	}

	/// Share of the wall-clock time spent on `time`
	pub fn share(&self, time: Duration) -> f64 {
		if self.elapsed.is_zero() {
			0.0
		} else {
			time.as_secs_f64() / self.elapsed.as_secs_f64()
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn time_counts_a_call() {
		let counters = Counters::new();
		let value = counters.time(Op::DstMeta, || 42);
		counters.record(Op::Read, Duration::from_millis(2), 100);
		counters.add_bytes(Op::Read, 50);

		let snapshot = counters.snapshot();
		assert_eq!(value, 42);
		assert_eq!(snapshot.op(Op::DstMeta).calls, 1);
		assert_eq!(snapshot.op(Op::Read).calls, 1);
		assert_eq!(snapshot.op(Op::Read).bytes, 150);
		assert_eq!(
			snapshot.op(Op::Read).per_call(),
			Some(Duration::from_millis(2))
		);
	}

	#[test]
	fn wasted_writes_move_from_write_to_waste() {
		let counters = Counters::new();
		counters.record(Op::Write, Duration::from_nanos(300), 30);
		counters.record(Op::Write, Duration::from_nanos(100), 10);
		counters.move_writes_to_waste(1, 300, 30);

		let snapshot = counters.snapshot();
		assert_eq!(
			snapshot.op(Op::Write),
			OpTotals {
				calls: 1,
				nanos: 100,
				bytes: 10
			}
		);
		assert_eq!(
			snapshot.op(Op::Waste),
			OpTotals {
				calls: 1,
				nanos: 300,
				bytes: 30
			}
		);
	}

	#[test]
	fn difference_between_snapshots() {
		let earlier = Snapshot::default()
			.with_elapsed(Duration::from_secs(10))
			.with_op(
				Op::Read,
				OpTotals {
					calls: 5,
					nanos: 1_000,
					bytes: 500,
				},
			)
			.with_case(FileCase::New, Count { count: 1, bytes: 9 });
		let later = Snapshot::default()
			.with_elapsed(Duration::from_secs(15))
			.with_op(
				Op::Read,
				OpTotals {
					calls: 7,
					nanos: 3_000,
					bytes: 800,
				},
			)
			.with_case(
				FileCase::New,
				Count {
					count: 3,
					bytes: 20,
				},
			);

		let now = later.since(&earlier);
		assert_eq!(now.elapsed, Duration::from_secs(5));
		assert_eq!(
			now.op(Op::Read),
			OpTotals {
				calls: 2,
				nanos: 2_000,
				bytes: 300
			}
		);
		assert_eq!(
			now.case(FileCase::New),
			Count {
				count: 2,
				bytes: 11
			}
		);
	}

	#[test]
	fn other_is_the_unmeasured_remainder() {
		let snapshot = Snapshot::default()
			.with_elapsed(Duration::from_secs(10))
			.with_op(
				Op::DstMeta,
				OpTotals {
					calls: 1,
					nanos: 6_000_000_000,
					bytes: 0,
				},
			);
		assert_eq!(snapshot.other(), Duration::from_secs(4));
		assert!((snapshot.share(snapshot.op(Op::DstMeta).time()) - 0.6).abs() < 1e-9);
	}
}
