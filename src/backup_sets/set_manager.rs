use super::BACKUP_SET_PREFIX;
use rand::RngExt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq)]
pub struct BackupSetInfo {
	pub name: String,
	pub path: PathBuf,
	pub created: SystemTime,
	pub size: u64,
}

/// List all backup sets in the destination directory with their metadata
pub fn list_backup_sets(dest: &Path) -> io::Result<Vec<BackupSetInfo>> {
	let entries = fs::read_dir(dest)?;
	let mut sets = Vec::new();

	for entry in entries {
		let entry = entry?;
		if !entry.file_type()?.is_dir() {
			continue;
		}

		// Sets are dated only by their name. A folder with the set prefix
		// but no valid date is an error rather than being guessed at.
		let name = entry.file_name().to_string_lossy().to_string();
		if !name.starts_with(BACKUP_SET_PREFIX) {
			continue;
		}
		let created = parse_set_name_time(&name)?;

		// Calculate size - will be implemented properly later
		let size = 0;

		sets.push(BackupSetInfo {
			name: name.clone(),
			path: entry.path(),
			created,
			size,
		});
	}

	// Oldest first
	sets.sort_by_key(|s| s.created);

	Ok(sets)
}

/// When a backup set was made, from its name (dhb-set-YYYYMMDD-HHMMSS, UTC).
/// Filesystem timestamps of set folders are never used: some filesystems
/// don't record creation times, and copying sets to another disk resets
/// them, which made every set look the same age and none deletable (#105).
fn parse_set_name_time(name: &str) -> io::Result<SystemTime> {
	let invalid = || {
		io::Error::new(
			io::ErrorKind::InvalidData,
			format!(
				"'{name}' is not a valid backup set name (expected {BACKUP_SET_PREFIX}YYYYMMDD-HHMMSS)"
			),
		)
	};
	let timestamp = name.strip_prefix(BACKUP_SET_PREFIX).ok_or_else(invalid)?;
	let time =
		chrono::NaiveDateTime::parse_from_str(timestamp, "%Y%m%d-%H%M%S").map_err(|_| invalid())?;
	Ok(time.and_utc().into())
}

/// Calculate the deletion weight for a backup set
/// Higher weight = more likely to be deleted
/// Formula: weight = (1 / time_span_to_previous) ^ exponent
pub fn calculate_deletion_weight(time_span_days: f64, exponent: f64) -> f64 {
	if time_span_days <= 0.0 {
		// Avoid division by zero or negative values
		return 0.0;
	}
	(1.0 / time_span_days).powf(exponent)
}

/// Select one backup set to delete using weighted random distribution
///
/// Implements weighted algorithm from https://en.wikipedia.org/wiki/Backup_rotation_scheme
/// based on time spans between backups: a set's weight is
/// (1 / days since the previous set) ^ exponent, so sets taken soon after
/// another are the most likely to go and the rest stay spread out over time.
/// The oldest set counts its gap from the epoch, so it's almost never picked.
///
/// Returns the selected set, or None if no sets can be deleted.
/// Errors if the weights can't pick between deletable sets, which can't
/// happen with sets dated by their unique names.
/// Preserves all backup sets in `exclude_from_deletion` (typically the current
/// in-progress backup and the previous backup used for hard-linking).
///
/// See doc/adr/0004-automatic-space-management-and-testing-strategy.md
pub fn select_set_to_delete<R: rand::Rng>(
	sets: &[BackupSetInfo],
	rng: &mut R,
	exponent: f64,
	exclude_from_deletion: &[&Path],
) -> io::Result<Option<BackupSetInfo>> {
	// Must preserve at least 1 set for hard-linking
	if sets.len() <= 1 {
		return Ok(None);
	}

	// Calculate time spans and weights for each backup
	let mut weights = Vec::new();
	for i in 0..sets.len() {
		let time_span_days = if i == 0 {
			// First backup: use time since UNIX_EPOCH as a reasonable default
			// This gives very low weight (very unlikely to delete first backup)
			let duration = sets[i]
				.created
				.duration_since(SystemTime::UNIX_EPOCH)
				.unwrap_or_default();
			duration.as_secs_f64() / 86400.0 // Convert to days
		} else {
			// Time span from previous backup
			let duration = sets[i]
				.created
				.duration_since(sets[i - 1].created)
				.unwrap_or_default();
			duration.as_secs_f64() / 86400.0 // Convert to days
		};

		let weight = calculate_deletion_weight(time_span_days, exponent);
		weights.push(weight);
	}

	// Create a pool of deletable sets, excluding any in the exclude list
	let deletable: Vec<(&BackupSetInfo, f64)> = sets
		.iter()
		.zip(weights.iter())
		.filter(|(set, _)| !exclude_from_deletion.contains(&set.path.as_path()))
		.map(|(set, &weight)| (set, weight))
		.collect();

	// Calculate total weight
	let total_weight: f64 = deletable.iter().map(|(_, w)| w).sum();

	if deletable.is_empty() {
		return Ok(None);
	}
	if total_weight <= 0.0 {
		return Err(io::Error::other(format!(
			"Auto-delete could not choose a backup set to delete: every deletable set has zero weight ({})",
			deletable
				.iter()
				.map(|(set, _)| set.name.as_str())
				.collect::<Vec<_>>()
				.join(", ")
		)));
	}

	// Select a random value in [0, total_weight)
	let random_value: f64 = rng.random_range(0.0..total_weight);

	// Find which set this corresponds to
	let mut cumulative = 0.0;
	for (set, weight) in &deletable {
		cumulative += weight;
		if random_value < cumulative {
			return Ok(Some((*set).clone()));
		}
	}

	// Floating point rounding can leave random_value just past the last sum
	Ok(deletable.last().map(|(set, _)| (*set).clone()))
}

/// Delete a backup set: its folder and its MD5 list files, which can be
/// hundreds of MB. The small stats file is kept as a record of the set.
pub fn delete_backup_set(set_path: &Path) -> io::Result<()> {
	fs::remove_dir_all(set_path)?;
	if let (Some(parent), Some(name)) = (set_path.parent(), set_path.file_name()) {
		let name = name.to_string_lossy();
		for hashfile in [format!("{name}.md5"), format!("{name}.md5.md5")] {
			match fs::remove_file(parent.join(hashfile)) {
				Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
				_ => {}
			}
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use rand::SeedableRng;
	use rand_chacha::ChaCha8Rng;
	use std::time::Duration;

	fn days_ago(days: u64) -> SystemTime {
		SystemTime::now() - Duration::from_secs(days * 86400)
	}

	#[test]
	fn test_calculate_deletion_weight() {
		// Larger time span = smaller weight (less likely to delete)
		let weight_large_span = calculate_deletion_weight(10.0, 2.0);
		let weight_small_span = calculate_deletion_weight(1.0, 2.0);
		assert!(weight_large_span < weight_small_span);

		// Weight with time_span=10, exp=2 should be (1/10)^2 = 0.01
		assert!((weight_large_span - 0.01).abs() < 0.001);

		// Weight with time_span=1, exp=2 should be (1/1)^2 = 1.0
		assert!((weight_small_span - 1.0).abs() < 0.001);
	}

	#[test]
	fn test_exponent_affects_distribution() {
		// Higher exponent = more uniform distribution = preserves old backups better
		let weight_exp_1 = calculate_deletion_weight(10.0, 1.0);
		let weight_exp_3 = calculate_deletion_weight(10.0, 3.0);

		// With exp=1: weight = 1/10 = 0.1
		// With exp=3: weight = (1/10)^3 = 0.001
		// Lower weight means less likely to delete
		assert!(weight_exp_3 < weight_exp_1);

		assert!((weight_exp_1 - 0.1).abs() < 0.001);
		assert!((weight_exp_3 - 0.001).abs() < 0.0001);
	}

	#[test]
	fn test_weight_zero_or_negative_time_span() {
		// Should handle edge cases gracefully
		assert_eq!(calculate_deletion_weight(0.0, 2.0), 0.0);
		assert_eq!(calculate_deletion_weight(-1.0, 2.0), 0.0);
	}

	#[test]
	fn test_preserve_at_least_one_set() {
		let sets = vec![BackupSetInfo {
			name: "dhb-set-20240101-000000".to_string(),
			path: PathBuf::from("/tmp/dhb-set-20240101-000000"),
			created: days_ago(30),
			size: 5000,
		}];

		let mut rng = ChaCha8Rng::seed_from_u64(42);
		let result = select_set_to_delete(&sets, &mut rng, 2.0, &[]).unwrap();

		// Never delete the last (only) set
		assert!(result.is_none());
	}

	#[test]
	fn test_weighted_random_selection() {
		let sets = vec![
			BackupSetInfo {
				name: "dhb-set-20240101-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240101-000000"),
				created: days_ago(30),
				size: 1000,
			},
			BackupSetInfo {
				name: "dhb-set-20240102-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240102-000000"),
				created: days_ago(20),
				size: 2000,
			},
			BackupSetInfo {
				name: "dhb-set-20240103-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240103-000000"),
				created: days_ago(10),
				size: 1500,
			},
		];

		let mut rng = ChaCha8Rng::seed_from_u64(42);
		let result = select_set_to_delete(&sets, &mut rng, 2.0, &[]).unwrap();

		// Should select exactly one set
		assert!(result.is_some());
		let selected = result.unwrap();

		// Can select any of the sets since we're not excluding any
		assert!(sets.iter().any(|s| s.name == selected.name));
	}

	#[test]
	fn test_preserve_most_recent_backup() {
		let sets = vec![
			BackupSetInfo {
				name: "dhb-set-20240101-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240101-000000"),
				created: days_ago(30),
				size: 1000,
			},
			BackupSetInfo {
				name: "dhb-set-20240102-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240102-000000"),
				created: days_ago(20),
				size: 2000,
			},
			BackupSetInfo {
				name: "dhb-set-20240103-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240103-000000"),
				created: days_ago(10),
				size: 1500,
			},
		];

		let mut rng = ChaCha8Rng::seed_from_u64(42);
		// Exclude the most recent to test preservation
		let most_recent = &sets[sets.len() - 1];
		let exclude = vec![most_recent.path.as_path()];
		let result = select_set_to_delete(&sets, &mut rng, 2.0, &exclude).unwrap();

		// Most recent set should never be selected since it's excluded
		assert!(result.is_some());
		assert_ne!(result.unwrap().name, most_recent.name);
	}

	#[test]
	fn test_set_time_comes_from_name() {
		let time = parse_set_name_time("dhb-set-20251108-220000").unwrap();
		let expected: SystemTime = chrono::DateTime::parse_from_rfc3339("2025-11-08T22:00:00Z")
			.unwrap()
			.into();
		assert_eq!(time, expected);
		assert!(parse_set_name_time("dhb-set-garbage").is_err());
		assert!(parse_set_name_time("wip_dhb-set-20251108-220000").is_err());
	}

	#[test]
	fn test_list_backup_sets_dates_sets_only_by_name() -> io::Result<()> {
		let dir = tempfile::tempdir()?;
		// Created newest first, so filesystem times are the reverse of the names
		for name in ["dhb-set-20260410-011651", "dhb-set-20251108-220000"] {
			fs::create_dir(dir.path().join(name))?;
		}
		fs::create_dir(dir.path().join("wip_dhb-set-20261011-205538"))?;

		let sets = list_backup_sets(dir.path())?;

		let names: Vec<_> = sets.iter().map(|s| s.name.as_str()).collect();
		assert_eq!(
			names,
			["dhb-set-20251108-220000", "dhb-set-20260410-011651"]
		);
		Ok(())
	}

	#[test]
	fn test_list_backup_sets_errors_on_set_without_valid_date() -> io::Result<()> {
		let dir = tempfile::tempdir()?;
		fs::create_dir(dir.path().join("dhb-set-20251108-220000"))?;
		fs::create_dir(dir.path().join("dhb-set-not-a-date"))?;

		let err = list_backup_sets(dir.path()).unwrap_err();

		assert_eq!(err.kind(), io::ErrorKind::InvalidData);
		assert!(err.to_string().contains("dhb-set-not-a-date"));
		Ok(())
	}

	#[test]
	fn test_errors_when_weights_are_all_zero() {
		// Set names are unique so this can't happen; if it does, fail loudly
		// rather than silently deleting nothing as before (#105)
		let sets = vec![
			BackupSetInfo {
				name: "a".to_string(),
				path: PathBuf::from("/tmp/a"),
				created: SystemTime::UNIX_EPOCH,
				size: 0,
			},
			BackupSetInfo {
				name: "b".to_string(),
				path: PathBuf::from("/tmp/b"),
				created: SystemTime::UNIX_EPOCH,
				size: 0,
			},
		];
		let mut rng = ChaCha8Rng::seed_from_u64(42);
		let exclude = [Path::new("/tmp/b")];

		let result = select_set_to_delete(&sets, &mut rng, 2.0, &exclude);

		assert!(result.is_err());
	}

	#[test]
	fn test_delete_backup_set_removes_md5_lists_and_keeps_stats() -> io::Result<()> {
		let dir = tempfile::tempdir()?;
		let set = dir.path().join("dhb-set-20251108-220000");
		fs::create_dir(&set)?;
		fs::write(set.join("file.txt"), "x")?;
		for hashfile in [
			"dhb-set-20251108-220000.md5",
			"dhb-set-20251108-220000.md5.md5",
		] {
			fs::write(dir.path().join(hashfile), "x")?;
		}
		let stats = dir.path().join("dhb-set-20251108-220000-stats.txt");
		fs::write(&stats, "x")?;

		delete_backup_set(&set)?;

		let remaining: Vec<_> = fs::read_dir(dir.path())?
			.map(|e| e.unwrap().file_name().to_string_lossy().to_string())
			.collect();
		assert_eq!(remaining, ["dhb-set-20251108-220000-stats.txt"]);
		Ok(())
	}

	#[test]
	fn test_selects_one_set() {
		let sets = vec![
			BackupSetInfo {
				name: "dhb-set-20240101-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240101-000000"),
				created: days_ago(30),
				size: 1000,
			},
			BackupSetInfo {
				name: "dhb-set-20240102-000000".to_string(),
				path: PathBuf::from("/tmp/dhb-set-20240102-000000"),
				created: days_ago(20),
				size: 2000,
			},
		];

		let mut rng = ChaCha8Rng::seed_from_u64(42);
		let result = select_set_to_delete(&sets, &mut rng, 2.0, &[]).unwrap();

		// Should select exactly one
		assert!(result.is_some());
	}
}
