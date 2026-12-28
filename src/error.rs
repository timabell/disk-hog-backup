//! Why a backup failed, for a frontend to act on

use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::backup_sets::BACKUP_SET_PREFIX;

/// Why a backup failed. Inside the engine these travel as an [`io::Error`]
/// carrying this as its payload, and [`backup`](crate::backup::backup)
/// turns them back into this.
#[derive(Debug)]
pub enum BackupError {
	/// Stopped by the frontend's [`Cancel`](crate::cancel::Cancel); the
	/// unfinished `wip_` set is left behind
	Cancelled,
	/// A folder in the backup folder has the set prefix but its name isn't
	/// a date, so it can't be told apart from other sets
	SetNameNotADate { name: String, backup_root: PathBuf },
	/// A set has no MD5 list beside it, so it can't be linked to
	NoMd5List {
		set: PathBuf,
		list: PathBuf,
		cause: io::Error,
	},
	/// Auto-delete has deleted everything it may and there's still no room
	NothingLeftToDelete {
		needed: u64,
		available: u64,
		/// The most recent set, which is always kept
		kept: String,
	},
	/// Anything else: reading the source, writing the backup disk
	Io(io::Error),
}

impl BackupError {
	/// The closest kind of I/O error, e.g. `StorageFull` for a full disk
	/// whether or not auto-delete tried
	pub fn kind(&self) -> io::ErrorKind {
		match self {
			BackupError::Cancelled => io::ErrorKind::Interrupted,
			BackupError::SetNameNotADate { .. } => io::ErrorKind::InvalidData,
			BackupError::NoMd5List { cause, .. } => cause.kind(),
			BackupError::NothingLeftToDelete { .. } => io::ErrorKind::StorageFull,
			BackupError::Io(e) => e.kind(),
		}
	}
}

impl fmt::Display for BackupError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			BackupError::Cancelled => write!(
				f,
				"Cancelled. The unfinished set's wip_ folder is left on the backup disk"
			),
			BackupError::SetNameNotADate { name, backup_root } => write!(
				f,
				"'{name}' is not a valid backup set name (expected {BACKUP_SET_PREFIX}YYYYMMDD-HHMMSS), in {}. \
				 Rename it to its date, or move it out of the backup folder.",
				backup_root.display()
			),
			BackupError::NoMd5List { set, list, cause } => write!(
				f,
				"Backup set {} has no readable MD5 list at {}: {}. \
				 It is needed for hardlinking. Restore or regenerate it, \
				 or move the set out of the backup folder.",
				set.display(),
				list.display(),
				cause
			),
			BackupError::NothingLeftToDelete {
				needed,
				available,
				kept,
			} => write!(
				f,
				"Backup disk is full: need {}, have {}, and auto-delete has no backup sets left to delete (the most recent set {} is always kept)",
				bytesize::ByteSize(*needed),
				bytesize::ByteSize(*available),
				kept
			),
			BackupError::Io(e) => write!(f, "{e}"),
		}
	}
}

impl std::error::Error for BackupError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			BackupError::NoMd5List { cause, .. } => Some(cause),
			BackupError::Io(e) => Some(e),
			_ => None,
		}
	}
}

impl From<BackupError> for io::Error {
	fn from(e: BackupError) -> Self {
		match e {
			BackupError::Io(e) => e,
			e => io::Error::new(e.kind(), e),
		}
	}
}

impl From<io::Error> for BackupError {
	fn from(e: io::Error) -> Self {
		if e.get_ref().is_some_and(|inner| inner.is::<BackupError>()) {
			let inner = e.into_inner().expect("checked above");
			*inner.downcast::<BackupError>().expect("checked above")
		} else {
			BackupError::Io(e)
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn survives_the_trip_through_io_error() {
		let e: io::Error = BackupError::Cancelled.into();
		assert_eq!(e.kind(), io::ErrorKind::Interrupted);
		assert!(matches!(BackupError::from(e), BackupError::Cancelled));
	}

	#[test]
	fn plain_io_errors_stay_io() {
		let e = io::Error::new(io::ErrorKind::StorageFull, "No space left on device");
		let e = BackupError::from(e);
		assert!(matches!(e, BackupError::Io(_)));
		assert_eq!(e.kind(), io::ErrorKind::StorageFull);
	}
}
