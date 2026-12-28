//! The plain command-line frontend: a streamed log of what's backed up,
//! and a progress line when run in a terminal

use clap::Parser;
use disk_hog_backup::args::BackupArgs;
use disk_hog_backup::plain::PlainFrontend;
use disk_hog_backup::run::{print_banner, run};

#[derive(Parser)]
#[command(about = "A tool for backing up directories", long_about = None)]
#[clap(author, version)]
struct Args {
	#[command(flatten)]
	backup: BackupArgs,
}

fn main() {
	print_banner(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
	let args = Args::parse();
	std::process::exit(run(&args.backup, Box::new(PlainFrontend::new())));
}
