//! Making room on the backup disk by auto-deleting old sets, just before
//! writing (ADR-004)

use std::io;
use std::path::Path;

use crate::dhcopy::context::BackupContext;
use crate::report::counters::Op;

/// Space kept free beyond what is about to be written, for directory
/// entries, filesystem metadata and block rounding.
const SPACE_HEADROOM: u64 = 64 * 1024 * 1024;

/// Free space on the backup disk.
/// For testing, set DHB_TEST_AVAILABLE_BYTES to pretend only that many bytes are free.
fn available_space(backup_root: &Path) -> io::Result<u64> {
	if let Ok(bytes) = std::env::var("DHB_TEST_AVAILABLE_BYTES")
		&& let Ok(bytes) = bytes.parse()
	{
		return Ok(bytes);
	}
	Ok(crate::disk_space::get_disk_space(backup_root)?.available)
}

/// Make room for `bytes` about to be written to the backup disk by deleting
/// old backup sets (weighted random, see set_manager) until there is enough
/// space. Never deletes the current set or the most recent complete one.
///
/// Fails if the data can't fit and there is nothing left to delete, rather
/// than carrying on to a confusing "no space left" error mid-write.
///
/// See doc/adr/0004-automatic-space-management-and-testing-strategy.md
pub fn ensure_space(
	bytes: u64,
	backup_root: &Path,
	current_backup_set: &Path,
	context: &mut BackupContext,
) -> io::Result<()> {
	use crate::backup_sets::set_manager;

	let wanted = bytes.saturating_add(SPACE_HEADROOM);
	loop {
		let available = context
			.stats
			.counters()
			.time(Op::DstMeta, || available_space(backup_root))?;
		if available >= wanted {
			return Ok(());
		}

		context.log.message(format!(
			"⚠️ Low space on backup disk (need {} plus {} headroom, have {}), auto-deleting old backup...",
			bytesize::ByteSize(bytes),
			bytesize::ByteSize(SPACE_HEADROOM),
			bytesize::ByteSize(available)
		));

		let most_recent = context.existing_sets.most_recent().map(Path::to_path_buf);
		let mut exclude: Vec<&Path> = vec![current_backup_set];
		if let Some(prev) = &most_recent {
			exclude.push(prev.as_path());
		}
		let to_delete = context.stats.counters().time(Op::AutoDelete, || {
			let sets = crate::backup_sets::backup_set::list_backup_sets(backup_root)?;
			let mut rng = rand::rng();
			set_manager::select_set_to_delete(&sets, &mut rng, 2.0, &exclude)
		})?;

		let Some(set) = to_delete else {
			let kept = most_recent
				.as_deref()
				.and_then(Path::file_name)
				.map(|n| n.to_string_lossy().to_string())
				.unwrap_or_default();
			if available >= bytes {
				// Only the headroom is short; it may still fit
				context.log.message(format!(
					"❌ Warning: No backup sets left to auto-delete (keeping most recent {}), continuing",
					kept
				));
				return Ok(());
			}
			return Err(io::Error::new(
				io::ErrorKind::StorageFull,
				format!(
					"Backup disk is full: need {}, have {}, and auto-delete has no backup sets left to delete (the most recent set {} is always kept)",
					bytesize::ByteSize(bytes),
					bytesize::ByteSize(available),
					kept
				),
			));
		};

		context
			.log
			.message(format!("🗑️ Deleting backup set: {}", set.name));
		context
			.stats
			.counters()
			.time(Op::AutoDelete, || set_manager::delete_backup_set(&set.path))?;
		context.stats.add_deleted_set(set.name.clone());
		context.existing_sets.remove_set(&set.path);
		context
			.log
			.message(format!("Deleted backup set {}", set.name));
	}
}
