//! Running a backup from the command line: the summary at the end, and
//! the exit status

use disk_hog_backup_core::backup::{BackupResult, backup};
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
/// Returns the exit status: 0 for done, 1 for failed.
pub fn run(args: &BackupArgs, frontend: Box<dyn Frontend>) -> i32 {
	match backup(&args.source, &args.destination, &args.options(), frontend) {
		Ok(result) => {
			print_result(&result);
			0
		}
		Err(e) => {
			eprintln!("\nBackup failed: {}", e);
			1
		}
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
