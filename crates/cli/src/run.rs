//! Running a backup from the command line: the summary or the error at
//! the end, every warning again, and the exit status

use disk_hog_backup_core::backup::backup;
use disk_hog_backup_core::events::Frontend;

use crate::args::BackupArgs;
use disk_hog_backup_core::report::log::format_warnings;

/// The program's name, version, licence and home, before anything else
pub fn print_banner(name: &str, version: &str) {
	println!("{} v{}", name, version);
	println!("License: {}", env!("CARGO_PKG_LICENSE"));
	println!("{}", env!("CARGO_PKG_REPOSITORY"));
	println!();
}

/// Back up as `args` say, showing it with `frontend`, then show how it went:
/// the summary or the error, with every warning repeated at the end, and
/// where the log is.
/// Returns the exit status: 0 for done, 1 for failed.
pub fn run(args: &BackupArgs, frontend: Box<dyn Frontend>) -> i32 {
	match backup(&args.source, &args.destination, &args.options(), frontend) {
		Ok(result) => {
			eprintln!();
			for line in &result.summary {
				eprintln!("{}", line);
			}
			print_warnings(&result.warnings);
			eprintln!("\nLog saved to: {}", result.log_path.display());
			0
		}
		Err(failure) => {
			print_warnings(&failure.warnings);
			eprintln!("\nBackup failed: {}", failure.error);
			if let Some(log_path) = &failure.log_path {
				eprintln!("Log saved to: {}", log_path.display());
			}
			1
		}
	}
}

/// Every warning from the run, so none are lost in the scrollback
fn print_warnings(warnings: &[String]) {
	for line in format_warnings(warnings) {
		eprintln!("{}", line);
	}
}
