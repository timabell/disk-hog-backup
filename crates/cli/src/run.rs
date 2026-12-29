//! Running a backup from the command line: Ctrl-C, the summary at the
//! end, and the exit status

use disk_hog_backup_core::backup::{BackupResult, backup};
use disk_hog_backup_core::cancel::Cancel;
use disk_hog_backup_core::error::BackupError;
use disk_hog_backup_core::events::Frontend;

use crate::args::BackupArgs;

/// The program's name, version, licence and home, before anything else
pub fn print_banner(name: &str, version: &str) {
	println!("{} v{}", name, version);
	println!("License: {}", env!("CARGO_PKG_LICENSE"));
	println!("{}", env!("CARGO_PKG_REPOSITORY"));
	println!();
}

/// Back up as `args` say, showing it with `frontend`, then show how it went.
/// Returns the exit status: 0 for done, 1 for failed, 130 for cancelled.
pub fn run(args: &BackupArgs, frontend: Box<dyn Frontend>) -> i32 {
	match backup(
		&args.source,
		&args.destination,
		&args.options(),
		frontend,
		stop_on_ctrl_c(),
	) {
		Ok(result) => {
			print_result(&result);
			0
		}
		Err(BackupError::Cancelled) => {
			eprintln!(
				"\nBackup cancelled. The unfinished set's wip_ folder is left on the backup disk."
			);
			EXIT_CANCELLED
		}
		Err(e) => {
			eprintln!("\nBackup failed: {}", e);
			1
		}
	}
}

/// The usual exit status for a program stopped with Ctrl-C (128 + SIGINT)
pub const EXIT_CANCELLED: i32 = 130;

/// The first Ctrl-C stops the backup after the current file, leaving the
/// terminal tidy; a second stops it at once
fn stop_on_ctrl_c() -> Cancel {
	let cancel = Cancel::new();
	ctrl_c::install(cancel.clone());
	cancel
}

/// Through the C runtime's `signal`, which on Windows is called for Ctrl-C
/// too (on a thread of its own)
mod ctrl_c {
	use disk_hog_backup_core::cancel::Cancel;
	use std::sync::OnceLock;

	static CANCEL: OnceLock<Cancel> = OnceLock::new();

	pub fn install(cancel: Cancel) {
		if CANCEL.set(cancel).is_err() {
			return;
		}
		install_handler();
	}

	fn install_handler() {
		let handler: extern "C" fn(libc::c_int) = on_sigint;
		// SAFETY: the handler only does async-signal-safe things: an atomic
		// load and store, signal(2), write(2) and _exit(2)
		unsafe {
			libc::signal(libc::SIGINT, handler as libc::sighandler_t);
		}
	}

	extern "C" fn on_sigint(_: libc::c_int) {
		// Windows resets the handler each time it's called
		#[cfg(windows)]
		install_handler();
		let Some(cancel) = CANCEL.get() else { return };
		if cancel.is_cancelled() {
			// Show the cursor, in case the dashboard hid it
			let show_cursor = b"\x1b[?25h\n";
			// SAFETY: write(2) and _exit(2) are async-signal-safe
			unsafe {
				libc::write(2, show_cursor.as_ptr().cast(), show_cursor.len() as _);
				libc::_exit(super::EXIT_CANCELLED);
			}
		}
		cancel.cancel();
	}
}
/// The summary, and warnings about what wasn't backed up
fn print_result(result: &BackupResult) {
	eprintln!();
	for line in &result.summary {
		eprintln!("{}", line);
	}
	if !result.vanished.is_empty() {
		eprintln!("\nWarning: The following paths vanished during processing");
		for path in &result.vanished {
			eprintln!("{}", path.display());
		}
	}
	if !result.inaccessible.is_empty() {
		eprintln!(
			"\nWarning: The following {} paths were inaccessible (permission denied):",
			result.inaccessible.len()
		);
		for path in &result.inaccessible {
			eprintln!("  {}", path.display());
		}
	}
}
