//! disk-hog-backup: a live dashboard of the run in a terminal, or else the
//! plain log of what's backed up, as it happens

mod args;
mod dashboard;
mod meminfo;
mod plain;
mod run;

use std::io::IsTerminal;
use std::time::Duration;

use clap::Parser;
use disk_hog_backup_core::frontend::Frontend;

use args::BackupArgs;
use dashboard::Dashboard;
use plain::PlainFrontend;
use run::run;

#[derive(Parser)]
#[command(about = "A tool for backing up directories", long_about = None)]
#[clap(author, version)]
struct Args {
	#[command(flatten)]
	backup: BackupArgs,

	/// Show the live dashboard even if stdout and stderr aren't both
	/// terminals
	#[arg(long, overrides_with = "no_tui")]
	tui: bool,

	/// Print the plain log instead of the live dashboard, even in a terminal
	#[arg(long, overrides_with = "tui")]
	no_tui: bool,

	/// Add up the size of the source before starting, even without the
	/// dashboard. Only the dashboard shows the percentage and ETA it's for,
	/// but the log and stats file get the total
	#[arg(long, overrides_with = "no_size_check")]
	size_check: bool,

	/// Don't add up the size of the source before starting. Saves time on
	/// large sources, but the dashboard won't show a percentage or ETA
	#[arg(long, overrides_with = "size_check")]
	no_size_check: bool,

	/// Seconds the dashboard's "now" figures are averaged over
	#[arg(long, default_value_t = 5.0)]
	dashboard_window: f64,
}

fn main() {
	let args = Args::parse();
	// The dashboard only in a terminal, so it never mixes into redirected
	// output, unless asked for or against
	let tui = if args.tui {
		true
	} else if args.no_tui {
		false
	} else {
		std::io::stdout().is_terminal() && std::io::stderr().is_terminal()
	};
	let window = Duration::from_secs_f64(args.dashboard_window.max(0.2));
	let (frontend, dashboard): (Box<dyn Frontend>, bool) =
		match tui.then(|| Dashboard::on_stderr(window)).flatten() {
			Some(dashboard) => (Box::new(dashboard), true),
			None => (Box::new(PlainFrontend::new()), false),
		};
	// Only the dashboard shows progress, so by default only it has the
	// source added up first
	let size_check = if args.size_check {
		true
	} else if args.no_size_check {
		false
	} else {
		dashboard
	};
	std::process::exit(run(&args.backup, size_check, frontend));
}
