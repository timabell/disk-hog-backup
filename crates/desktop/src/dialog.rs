//! The system's folder dialog.
//!
//! rfd returns no folder both when the dialog is cancelled and when it
//! couldn't be shown (on Linux, when the desktop portal fails and zenity
//! isn't there either), and says why only through the `log` crate. So its
//! errors are caught here, printed, and used to tell the two apart.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

pub enum Picked {
	Folder(PathBuf),
	Cancelled,
	/// The dialog couldn't be shown
	Failed,
}

static FAILED: AtomicBool = AtomicBool::new(false);

struct RfdErrors;

impl log::Log for RfdErrors {
	fn enabled(&self, metadata: &log::Metadata) -> bool {
		metadata.level() <= log::Level::Error && metadata.target().starts_with("rfd")
	}

	fn log(&self, record: &log::Record) {
		if self.enabled(record.metadata()) {
			FAILED.store(true, Ordering::Relaxed);
			eprintln!("Folder dialog: {}", record.args());
		}
	}

	fn flush(&self) {}
}

/// Catch the dialog's errors. Call once, before the first dialog.
pub fn catch_errors() {
	if log::set_logger(&RfdErrors).is_ok() {
		log::set_max_level(log::LevelFilter::Error);
	}
}

pub async fn pick_folder() -> Picked {
	FAILED.store(false, Ordering::Relaxed);
	match rfd::AsyncFileDialog::new().pick_folder().await {
		Some(folder) => Picked::Folder(folder.path().to_path_buf()),
		None if FAILED.swap(false, Ordering::Relaxed) => Picked::Failed,
		None => Picked::Cancelled,
	}
}
