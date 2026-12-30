//! Running a backup from the command line: the summary or the error at
//! the end, every warning again, and the exit status

use disk_hog_backup_core::backup::backup;
use disk_hog_backup_core::frontend::Frontend;

use crate::args::BackupArgs;
use disk_hog_backup_core::report::log::lines::format_warnings;

/// Back up as `args` say, adding up the source first if `size_check`,
/// showing it with `frontend`, then show how it went:
/// the summary or the error, with every warning repeated at the end, and
/// where the log is.
/// Returns the exit status: 0 for done, 1 for failed.
pub fn run(args: &BackupArgs, size_check: bool, frontend: Box<dyn Frontend>) -> i32 {
	match backup(
		&args.source,
		&args.destination,
		&args.options(size_check),
		frontend,
	) {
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
