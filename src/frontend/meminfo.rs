//! Data the OS is holding in memory for the disks, not yet written
//! (ADR-007, Backup disk panel). Linux only: `Dirty` and `Writeback` in
//! /proc/meminfo, "Memory which is waiting to get written back to the disk"
//! and "Memory which is actively being written back to the disk".
//! It covers every disk, not just the backup disk.

/// Bytes waiting to be written to disk, if known on this OS
pub fn unwritten_bytes() -> Option<u64> {
	if !cfg!(target_os = "linux") {
		return None;
	}
	parse(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse(meminfo: &str) -> Option<u64> {
	let field = |name: &str| -> Option<u64> {
		let line = meminfo.lines().find(|line| line.starts_with(name))?;
		let kib: u64 = line[name.len()..]
			.trim()
			.trim_end_matches("kB")
			.trim()
			.parse()
			.ok()?;
		Some(kib * 1024)
	};
	Some(field("Dirty:")? + field("Writeback:")?)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn adds_dirty_and_writeback() {
		let meminfo = "MemTotal:       16303428 kB\n\
			Dirty:              2048 kB\n\
			Writeback:          1024 kB\n\
			WritebackTmp:          7 kB\n";
		assert_eq!(parse(meminfo), Some(3 * 1024 * 1024));
	}

	#[test]
	fn missing_field_is_unknown() {
		assert_eq!(parse("Dirty: 5 kB\n"), None);
	}
}
