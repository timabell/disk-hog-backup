//! Stopping a backup from the frontend

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::BackupError;

/// Ask a running backup to stop. Cheap to clone: keep one and give the
/// backup another. The backup checks it between files and stops with
/// [`BackupError::Cancelled`], leaving the unfinished `wip_` set.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
	pub fn new() -> Self {
		Self::default()
	}

	/// Ask the backup to stop. Safe to call from a signal handler's thread.
	pub fn cancel(&self) {
		self.0.store(true, Ordering::Relaxed);
	}

	pub fn is_cancelled(&self) -> bool {
		self.0.load(Ordering::Relaxed)
	}

	/// An error to stop with, if cancelled
	pub(crate) fn check(&self) -> io::Result<()> {
		if self.is_cancelled() {
			Err(BackupError::Cancelled.into())
		} else {
			Ok(())
		}
	}
}
