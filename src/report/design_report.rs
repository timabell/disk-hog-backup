//! The design report (ADR-006, Stats): environment, settings, workload, time,
//! calls, rates, waste and a verdict, as plain numbers. Safe to paste into a
//! GitHub issue: no file paths and no host name.

use std::time::Duration;

use bytesize::ByteSize;

use super::counters::{FileCase, Op, Snapshot};
use super::environment::Environment;

pub const HEADING: &str = "Design Report (safe to share: no paths or host name)";

/// Everything the report needs besides the counters
pub struct ReportContext<'a> {
	pub environment: &'a Environment,
	/// Every setting in effect, defaults included, as (name, value)
	pub settings: &'a [(&'static str, String)],
	/// Whether there were no earlier sets to link to
	pub first_backup: bool,
}

pub fn format(snapshot: &Snapshot, context: &ReportContext) -> Vec<String> {
	let mut lines = vec![
		HEADING.to_string(),
		"=".repeat(HEADING.len()),
		format!("Tool version: {}", env!("CARGO_PKG_VERSION")),
		String::new(),
	];
	lines.extend(format_environment(context.environment));
	lines.extend(format_settings(context.settings));
	lines.extend(format_workload(snapshot, context.first_backup));
	lines.extend(format_time(snapshot));
	lines.extend(format_calls(snapshot));
	lines.extend(format_rates(snapshot));
	lines.extend(format_waste(snapshot));
	lines.push("Verdict:".to_string());
	lines.push(format!("  {}", verdict(snapshot)));
	lines
}

fn format_environment(env: &Environment) -> Vec<String> {
	vec![
		"Environment:".to_string(),
		format!("  OS:          {}", env.os),
		format!("  CPU:         {}", env.cpu),
		format!(
			"  Memory:      {}",
			env.memory
				.map(|m| ByteSize(m).to_string())
				.unwrap_or_else(|| "unknown".into())
		),
		format!("  Source disk: {}", env.source_disk),
		format!("  Backup disk: {}", env.backup_disk),
		String::new(),
	]
}

fn format_settings(settings: &[(&'static str, String)]) -> Vec<String> {
	let mut lines = vec!["Settings:".to_string()];
	let width = settings
		.iter()
		.map(|(name, _)| name.len())
		.max()
		.unwrap_or(0);
	for (name, value) in settings {
		lines.push(format!("  {:<width$}  {}", name, value, width = width));
	}
	lines.push(String::new());
	lines
}

fn format_workload(snapshot: &Snapshot, first_backup: bool) -> Vec<String> {
	let mut lines = vec![
		format!(
			"Workload: {}",
			if first_backup {
				"first backup"
			} else {
				"later backup"
			}
		),
		format!("  {:<24} {:>8} {:>16}", "file case", "files", "bytes"),
	];
	let mut row = |label: &str, count: u64, bytes: u64| {
		lines.push(format!("  {:<24} {:>8} {:>16}", label, count, bytes));
	};
	for case in FileCase::ALL {
		let c = snapshot.case(case);
		row(case.label(), c.count, c.bytes);
	}
	let total = snapshot.files();
	row("total", total.count, total.bytes);
	let c = snapshot.under_memory_limit;
	row("hashed, under mem limit", c.count, c.bytes);
	let c = snapshot.over_memory_limit;
	row("hashed, over mem limit", c.count, c.bytes);
	let c = snapshot.link_cap_copies;
	row("copied (link cap)", c.count, c.bytes);
	lines.push(String::new());
	lines
}

fn format_time(snapshot: &Snapshot) -> Vec<String> {
	let mut lines = vec![format!(
		"Time (of {:.3}s run):",
		snapshot.elapsed.as_secs_f64()
	)];
	for (label, time) in time_categories(snapshot) {
		lines.push(format!(
			"  {:<22} {:>12.3}s {:>6.1}%",
			label,
			time.as_secs_f64(),
			snapshot.share(time) * 100.0
		));
	}
	if snapshot.measured() > snapshot.elapsed {
		lines.push(
			"  (operations overlapped on several threads, so these add up to more than the run)"
				.to_string(),
		);
	}
	lines.push(String::new());
	lines
}

/// Each time category with its time, Other last
pub fn time_categories(snapshot: &Snapshot) -> Vec<(&'static str, Duration)> {
	let mut categories: Vec<_> = Op::ALL
		.iter()
		.map(|&op| (op.label(), snapshot.op(op).time()))
		.collect();
	categories.push(("other", snapshot.other()));
	categories
}

/// The cost model's operations, the ones with calls worth averaging
const CALL_OPS: [Op; 6] = [
	Op::SrcMeta,
	Op::Read,
	Op::Hash,
	Op::DstMeta,
	Op::Write,
	Op::Waste,
];

fn format_calls(snapshot: &Snapshot) -> Vec<String> {
	let mut lines = vec![format!(
		"{:<24} {:>12} {:>12}",
		"Calls:", "calls", "avg/call"
	)];
	for op in CALL_OPS {
		let totals = snapshot.op(op);
		lines.push(format!(
			"  {:<22} {:>12} {:>12}",
			op.label(),
			totals.calls,
			totals.per_call().map(format_per_call).unwrap_or_default()
		));
	}
	lines.push(String::new());
	lines
}

fn format_rates(snapshot: &Snapshot) -> Vec<String> {
	let mut lines = vec!["Rates (while doing each):".to_string()];
	for op in [Op::Read, Op::Hash, Op::Write] {
		lines.push(format!(
			"  {:<22} {:>12}",
			op.label(),
			snapshot
				.op(op)
				.rate()
				.map(format_rate)
				.unwrap_or_else(|| "-".into())
		));
	}
	lines.push(String::new());
	lines
}

fn format_waste(snapshot: &Snapshot) -> Vec<String> {
	let waste = snapshot.op(Op::Waste);
	vec![
		"Waste (written, then replaced by a link):".to_string(),
		format!("  {} bytes ({})", waste.bytes, ByteSize(waste.bytes)),
		String::new(),
	]
}

/// The largest time category, and the most the next design options could
/// save (ADR-006, Concurrency), in words
pub fn verdict(snapshot: &Snapshot) -> String {
	let Some((largest, time)) = time_categories(snapshot)
		.into_iter()
		.max_by_key(|(_, time)| *time)
		.filter(|(_, time)| !time.is_zero())
	else {
		return "nothing measured yet".to_string();
	};
	let pct = |time: Duration| snapshot.share(time) * 100.0;
	format!(
		"mostly {} ({:.0}% of the time); a hasher thread could save at most {:.0}%, two threads at most {:.0}%",
		largest,
		pct(time),
		pct(hasher_thread_saving(snapshot)),
		pct(two_threads_saving(snapshot)),
	)
}

/// A hasher thread overlaps hashing with the memory copies of reads and writes
pub fn hasher_thread_saving(snapshot: &Snapshot) -> Duration {
	let data = snapshot.op(Op::Read).time()
		+ snapshot.op(Op::Write).time()
		+ snapshot.op(Op::Waste).time();
	snapshot.op(Op::Hash).time().min(data)
}

/// Two threads overlap the source's work with the backup disk's
pub fn two_threads_saving(snapshot: &Snapshot) -> Duration {
	let source = snapshot.op(Op::SrcMeta).time() + snapshot.op(Op::Read).time();
	let backup_disk = snapshot.op(Op::DstMeta).time()
		+ snapshot.op(Op::Write).time()
		+ snapshot.op(Op::Waste).time();
	source.min(backup_disk)
}

/// Time per call, in µs below a millisecond (the cache answering) and in ms
/// above (the disk answering)
pub fn format_per_call(time: Duration) -> String {
	let micros = time.as_secs_f64() * 1_000_000.0;
	if micros < 1_000.0 {
		format!("{:.1} µs", micros)
	} else {
		format!("{:.2} ms", micros / 1_000.0)
	}
}

pub fn format_rate(bytes_per_sec: f64) -> String {
	format!("{:.1} MB/s", bytes_per_sec / 1_000_000.0)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::report::counters::{Count, OpTotals};

	fn secs(op: Op, secs: u64, calls: u64, bytes: u64) -> (Op, OpTotals) {
		(
			op,
			OpTotals {
				calls,
				nanos: secs * 1_000_000_000,
				bytes,
			},
		)
	}

	fn snapshot(elapsed: u64, ops: &[(Op, OpTotals)]) -> Snapshot {
		ops.iter().fold(
			Snapshot::default().with_elapsed(Duration::from_secs(elapsed)),
			|s, &(op, totals)| s.with_op(op, totals),
		)
	}

	#[test]
	fn verdict_names_the_largest_category_and_savings() {
		let s = snapshot(
			100,
			&[
				secs(Op::DstMeta, 60, 1000, 0),
				secs(Op::SrcMeta, 10, 1000, 0),
				secs(Op::Read, 5, 10, 500),
				secs(Op::Hash, 8, 10, 500),
				secs(Op::Write, 7, 10, 500),
			],
		);
		assert_eq!(
			verdict(&s),
			"mostly backup disk metadata (60% of the time); a hasher thread could save at most 8%, two threads at most 15%"
		);
	}

	#[test]
	fn verdict_can_be_other() {
		let s = snapshot(10, &[secs(Op::Hash, 1, 1, 1)]);
		assert!(verdict(&s).starts_with("mostly other (90%"));
	}

	#[test]
	fn verdict_with_nothing_measured() {
		assert_eq!(verdict(&Snapshot::default()), "nothing measured yet");
	}

	#[test]
	fn per_call_switches_to_milliseconds_for_disk_seeks() {
		assert_eq!(format_per_call(Duration::from_nanos(40_000)), "40.0 µs");
		assert_eq!(format_per_call(Duration::from_micros(2_900)), "2.90 ms");
	}

	#[test]
	fn report_has_every_section() {
		let s = snapshot(10, &[secs(Op::Read, 2, 4, 2_000_000)]).with_case(
			FileCase::New,
			Count {
				count: 4,
				bytes: 2_000_000,
			},
		);
		let env = Environment::default();
		let settings = [("full hash", "off".to_string())];
		let lines = format(
			&s,
			&ReportContext {
				environment: &env,
				settings: &settings,
				first_backup: true,
			},
		);
		let text = lines.join("\n");
		for section in [
			"Environment:",
			"Settings:",
			"Workload: first backup",
			"Time (of 10.000s run):",
			"Calls:",
			"Rates (while doing each):",
			"Waste",
			"Verdict:",
		] {
			assert!(text.contains(section), "missing {section} in:\n{text}");
		}
		assert!(text.contains("  full hash  off"), "{text}");
		let read_rate = lines
			.iter()
			.skip_while(|l| !l.starts_with("Rates"))
			.find(|l| l.contains("source reads"))
			.unwrap();
		assert!(read_rate.ends_with(" 1.0 MB/s"), "{read_rate}");
	}
}
