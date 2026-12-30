//! Backup sets' names, dhb-set-YYYYMMDD-HHMMSS in UTC: making one, and
//! reading back when a set was made

use chrono::{Datelike, Timelike, Utc};
use std::time::SystemTime;

/// Prefix for backup set folder names
pub const BACKUP_SET_PREFIX: &str = "dhb-set-";

/// Prefix for work-in-progress backup sets.
/// Backup sets are created with this prefix during backup, then renamed to the
/// final name (without this prefix) upon successful completion.
///
/// Safety rationale: Half-finished backups (e.g. process killed, out of disk space)
/// must not be mistaken for complete sets, which could be a data integrity disaster.
/// The wip_ prefix makes incomplete backups visually obvious and excludes them from
/// hardlinking and auto-delete (list_backup_sets() only lists BACKUP_SET_PREFIX folders).
pub const WIP_PREFIX: &str = "wip_";

pub fn generate_name<F>(get_time: F) -> String
where
	F: Fn() -> chrono::DateTime<Utc>,
{
	let time = get_time();
	format!(
		"{}{:04}{:02}{:02}-{:02}{:02}{:02}",
		BACKUP_SET_PREFIX,
		time.year(),
		time.month(),
		time.day(),
		time.hour(),
		time.minute(),
		time.second()
	)
}

/// Generate a backup set name using the current time.
/// For testing, set DHB_TEST_TIMESTAMP env var to an RFC3339 timestamp
/// (e.g., "2025-01-01T00:00:00Z") to use a fixed time instead.
pub fn generate_backup_set_name() -> String {
	if let Ok(timestamp) = std::env::var("DHB_TEST_TIMESTAMP")
		&& let Ok(time) = chrono::DateTime::parse_from_rfc3339(&timestamp)
	{
		return generate_name(|| time.with_timezone(&Utc));
	}
	generate_name(Utc::now)
}

/// When a backup set was made, from its name (dhb-set-YYYYMMDD-HHMMSS, UTC).
/// Filesystem timestamps of set folders are never used: some filesystems
/// don't record creation times, and copying sets to another disk resets
/// them, which made every set look the same age and none deletable (#105).
pub(crate) fn parse_set_name_time(name: &str) -> Option<SystemTime> {
	let timestamp = name.strip_prefix(BACKUP_SET_PREFIX)?;
	let time = chrono::NaiveDateTime::parse_from_str(timestamp, "%Y%m%d-%H%M%S").ok()?;
	Some(time.and_utc().into())
}

#[cfg(test)]
mod tests {
	use super::*;
	use chrono::TimeZone;

	#[test]
	fn test_generates_set_name() {
		let fixed_time = Utc.with_ymd_and_hms(2001, 2, 3, 14, 5, 6).unwrap();
		let name = generate_name(|| fixed_time);
		assert_eq!(name, "dhb-set-20010203-140506");
	}

	#[test]
	fn test_set_time_comes_from_name() {
		let time = parse_set_name_time("dhb-set-20251108-220000").unwrap();
		let expected: SystemTime = chrono::DateTime::parse_from_rfc3339("2025-11-08T22:00:00Z")
			.unwrap()
			.into();
		assert_eq!(time, expected);
		assert!(parse_set_name_time("dhb-set-garbage").is_none());
		assert!(parse_set_name_time("wip_dhb-set-20251108-220000").is_none());
	}
}
