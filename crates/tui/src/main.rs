//! The terminal frontend: a live dashboard of the run under the log, or
//! plain lines when stdout and stderr aren't both terminals

mod dashboard;
mod meminfo;

use clap::Parser;
use disk_hog_backup::args::BackupArgs;
use disk_hog_backup::plain::PlainFrontend;
use disk_hog_backup::run::{print_banner, run};
use disk_hog_backup_core::events::Frontend;
use std::time::Duration;

use dashboard::Dashboard;

#[derive(Parser)]
#[command(
	about = "A tool for backing up directories, with a live dashboard",
	long_about = None
)]
#[clap(author, version)]
struct Args {
	#[command(flatten)]
	backup: BackupArgs,

	/// Seconds the dashboard's "now" figures are averaged over
	#[arg(long, default_value_t = 5.0)]
	dashboard_window: f64,
}

fn main() {
	print_banner(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
	let args = Args::parse();
	let window = Duration::from_secs_f64(args.dashboard_window.max(0.2));
	let frontend: Box<dyn Frontend> = match Dashboard::on_stderr(window) {
		Some(dashboard) => Box::new(dashboard),
		None => Box::new(PlainFrontend::new()),
	};
	std::process::exit(run(&args.backup, frontend));
}
