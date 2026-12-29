// No console window beside the app on Windows (debug builds keep it, for
// their output)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use disk_hog_backup_desktop::{dialog, ui::App};

fn main() {
	dialog::catch_errors();
	let window = WindowBuilder::new()
		.with_title("disk-hog-backup")
		.with_inner_size(LogicalSize::new(900.0, 720.0));
	dioxus::LaunchBuilder::desktop()
		.with_cfg(Config::new().with_window(window).with_menu(None))
		.launch(App);
}
