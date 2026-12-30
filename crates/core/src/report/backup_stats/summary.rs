//! The summary printed at the end of a run and saved beside the set as
//! `<set>-stats.txt`, with the design report at the end

use super::*;

/// Returns the path to the stats file for a backup set.
/// The stats file is stored in the output directory, named after the session_id.
/// e.g., for output_dir `/dest` and session_id `dhb-set-20260329-084109`,
/// returns `/dest/dhb-set-20260329-084109-stats.txt`
fn get_stats_file_path(output_dir: &Path, session_id: &str) -> PathBuf {
	output_dir.join(format!("{}-stats.txt", session_id))
}

impl BackupStats {
	/// The summary and design report, as saved in the stats file
	pub fn format_summary(&self) -> Vec<String> {
		let elapsed = self.elapsed();
		let end_timestamp = Utc::now();

		// Load all values
		let files_hardlinked = self.inner.files_hardlinked.load(Ordering::Relaxed);
		let files_hardlinked_moved = self.inner.files_hardlinked_moved.load(Ordering::Relaxed);
		let files_copied = self.inner.files_copied.load(Ordering::Relaxed);
		let files_total = files_hardlinked + files_hardlinked_moved + files_copied;

		let bytes_hardlinked = self.inner.bytes_hardlinked.load(Ordering::Relaxed);
		let bytes_hardlinked_moved = self.inner.bytes_hardlinked_moved.load(Ordering::Relaxed);
		let bytes_copied = self.inner.bytes_copied.load(Ordering::Relaxed);
		let bytes_total = bytes_hardlinked + bytes_hardlinked_moved + bytes_copied;

		let sparse_holes_count = self.inner.sparse_holes_count.load(Ordering::Relaxed);
		let sparse_hole_bytes = self.inner.sparse_hole_bytes.load(Ordering::Relaxed);

		let mut lines = vec![
			"Backup Summary".to_string(),
			"==============".to_string(),
			format!("Program: disk-hog-backup {}", env!("CARGO_PKG_VERSION")),
			"Time format: HH:MM:SS.mmm".to_string(),
			"Sizes: bytes (with human-readable shown)".to_string(),
			String::new(),
			format!("Session ID: {}", self.inner.session_id),
			format!(
				"Host: {}",
				self.inner.host_name.as_deref().unwrap_or("unknown")
			),
			String::new(),
			"Time:".to_string(),
			format!(
				"  Started:  {}",
				self.inner
					.start_timestamp
					.format("%Y-%m-%d %H:%M:%S%.3f UTC")
			),
			match self.inner.size_calc_duration.lock().ok().and_then(|d| *d) {
				None => "  Size Calc: skipped".to_string(),
				Some(duration) => format!("  Size Calc: {}", format_duration(duration)),
			},
			format!(
				"  Finished: {}",
				end_timestamp.format("%Y-%m-%d %H:%M:%S%.3f UTC")
			),
			format!("  Duration: {}", format_duration(elapsed)),
			String::new(),
			"Backup Set Stats:".to_string(),
			format!(
				"  Hardlinked:       {} files, {}",
				files_hardlinked,
				ByteSize(bytes_hardlinked)
			),
			format!(
				"  Hardlinked (dedup): {} files, {}",
				files_hardlinked_moved,
				ByteSize(bytes_hardlinked_moved)
			),
			format!(
				"  Copied:           {} files, {}",
				files_copied,
				ByteSize(bytes_copied)
			),
			format!(
				"  Total:            {} files, {}",
				files_total,
				ByteSize(bytes_total)
			),
		];

		let files_link_limit_reached = self.inner.files_link_limit_reached.load(Ordering::Relaxed);
		if files_link_limit_reached > 0 {
			lines.push(String::new());
			lines.push("Hardlink Limit:".to_string());
			lines.push(format!(
				"  Copied instead of hardlinked (existing copy had too many links): {}",
				files_link_limit_reached
			));
		}

		// Add sparse file statistics if any holes were detected
		if sparse_holes_count > 0 {
			lines.push(String::new());
			lines.push("Sparse Files:".to_string());
			lines.push(format!("  Holes detected: {}", sparse_holes_count));
			lines.push(format!(
				"  Bytes saved: {} ({})",
				sparse_hole_bytes,
				ByteSize(sparse_hole_bytes)
			));
		}

		// Add disk space information
		lines.extend(self.format_disk_space_info());

		lines.extend(self.format_disk_identity());
		lines.extend(self.format_existing_sets());

		// Add deleted backup sets information
		if let Ok(deleted_sets) = self.inner.deleted_sets.lock()
			&& !deleted_sets.is_empty()
		{
			lines.push(String::new());
			lines.push("Auto-Deleted Backup Sets:".to_string());
			for set_name in deleted_sets.iter() {
				lines.push(format!("  {}", set_name));
			}
		}

		let report = self.design_report();
		if !report.is_empty() {
			lines.push(String::new());
			lines.extend(report);
		}

		lines
	}

	/// Save the statistics to a formatted text file alongside the backup folder
	/// Returns the file's path
	pub fn save(&self) -> io::Result<PathBuf> {
		let stats_path = get_stats_file_path(&self.inner.output_dir, &self.inner.session_id);
		let write = || -> io::Result<()> {
			let mut file = File::create(&stats_path)?;
			for line in self.format_summary() {
				writeln!(file, "{}", line)?;
			}
			Ok(())
		};
		write().map_err(crate::error::about(stats_path.display()))?;

		Ok(stats_path)
	}

	fn format_disk_identity(&self) -> Vec<String> {
		let Ok(identity) = self.inner.disk_identity.lock() else {
			return vec![];
		};
		let Some(identity) = identity.as_ref() else {
			return vec![];
		};
		let unknown = || "unknown".to_string();
		vec![
			String::new(),
			"Backup Disk:".to_string(),
			format!("  Device:      {}", identity.device),
			format!("  Mount point: {}", identity.mount_point.display()),
			format!("  Filesystem:  {}", identity.file_system),
			format!(
				"  UUID:        {}",
				identity.uuid.clone().unwrap_or_else(unknown)
			),
			format!(
				"  Label:       {}",
				identity.label.clone().unwrap_or_else(unknown)
			),
		]
	}

	fn format_existing_sets(&self) -> Vec<String> {
		let Ok(existing_sets) = self.inner.existing_sets.lock() else {
			return vec![];
		};
		let mut lines = vec![
			String::new(),
			format!(
				"Existing Backup Sets on Disk: {} (newest first)",
				existing_sets.len()
			),
		];
		for name in existing_sets.iter() {
			lines.push(format!("  {}", name));
		}
		lines
	}

	/// Format disk space information as strings
	fn format_disk_space_info(&self) -> Vec<String> {
		if let Ok(info) = self.inner.disk_space.lock() {
			let mut lines = vec![];

			if let Some(initial) = info.initial {
				lines.push(String::new());
				lines.push("Disk Space:".to_string());
				lines.push(format!(
					"  Initial:    {} used of {} total ({} available)",
					ByteSize(initial.used),
					ByteSize(initial.total),
					ByteSize(initial.available)
				));

				if let Some(final_space) = info.final_space {
					let space_used = final_space.used_difference(&initial);
					lines.push(format!(
						"  Final:      {} used of {} total ({} available)",
						ByteSize(final_space.used),
						ByteSize(final_space.total),
						ByteSize(final_space.available)
					));
					if space_used >= 0 {
						lines.push(format!(
							"  Backup used: {} additional space",
							ByteSize(space_used as u64)
						));
					} else {
						lines.push(format!(
							"  Backup freed: {} space",
							ByteSize((-space_used) as u64)
						));
					}
					if let Some(md5_size) = info.md5_store_size {
						lines.push(format!("  MD5 store:   {}", ByteSize(md5_size)));
					}
				}
			}

			lines
		} else {
			vec![]
		}
	}
}

/// Format duration as HH:MM:SS.mmm
fn format_duration(duration: Duration) -> String {
	let total_millis = duration.as_millis();
	let hours = total_millis / 3_600_000;
	let minutes = (total_millis % 3_600_000) / 60_000;
	let seconds = (total_millis % 60_000) / 1_000;
	let millis = total_millis % 1_000;
	format!("{:02}:{:02}:{:02}.{:03}", hours, minutes, seconds, millis)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_format_duration() {
		assert_eq!(format_duration(Duration::from_millis(0)), "00:00:00.000");
		assert_eq!(format_duration(Duration::from_millis(123)), "00:00:00.123");
		assert_eq!(
			format_duration(Duration::from_millis(65_123)),
			"00:01:05.123"
		);
		assert_eq!(
			format_duration(Duration::from_millis(3_665_123)),
			"01:01:05.123"
		);
	}
}
