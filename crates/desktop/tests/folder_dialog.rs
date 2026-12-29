//! Its own test binary, as it changes the environment for the whole process
#![cfg(target_os = "linux")]

use disk_hog_backup_desktop::dialog::{self, Picked};

#[test]
fn a_dialog_that_cannot_open_is_not_mistaken_for_cancel() {
	let no_programs = tempfile::tempdir().unwrap();
	// SAFETY: the only test in this binary, so nothing reads the
	// environment while it changes
	unsafe {
		// No desktop portal to ask, and no zenity to fall back on
		std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
		std::env::set_var("PATH", no_programs.path());
	}
	dialog::catch_errors();

	let picked = pollster::block_on(dialog::pick_folder());

	assert!(matches!(picked, Picked::Failed));
}
