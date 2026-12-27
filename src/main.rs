use clap::Parser;
use disk_hog_backup::backup::{BackupOptions, backup};
use std::process;

#[derive(Parser)]
#[command(about = "A tool for backing up directories", long_about = None)]
#[clap(author, version)]
struct Args {
	/// Source folder to back up
	#[arg(short, long)]
	source: String,

	/// Destination folder for backups
	#[arg(short, long)]
	destination: String,

	/// Automatically delete old backups if space is low
	#[arg(long)]
	auto_delete: bool,

	/// Skip adding up the size of the source before starting. Saves time on
	/// large sources, but progress won't show a percentage or ETA
	#[arg(long)]
	no_size_check: bool,
	/// Always hash source files to decide whether they changed, instead of
	/// trusting a matching size and modification time
	#[arg(long)]
	full_hash: bool,
}

fn main() {
	println!("{} v{}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
	println!("License: {}", env!("CARGO_PKG_LICENSE"));
	println!("{}", env!("CARGO_PKG_REPOSITORY"));
	println!();

	let args = Args::parse();

	let options = BackupOptions {
		auto_delete: args.auto_delete,
		skip_size_check: args.no_size_check,
		full_hash: args.full_hash,
	};

	match backup(&args.source, &args.destination, &options) {
		Ok(_) => (),
		Err(e) => {
			eprintln!("\nBackup failed: {}", e);
			process::exit(1);
		}
	}
}
