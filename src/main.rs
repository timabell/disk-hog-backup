use bytesize::ByteSize;
use clap::Parser;
use disk_hog_backup::backup::{BackupOptions, BackupResult, backup};
use disk_hog_backup::events::Frontend;
use disk_hog_backup::frontend::dashboard::Dashboard;
use disk_hog_backup::frontend::plain::PlainFrontend;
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

	/// Files up to this size are read into memory and hashed before being
	/// written, so a file whose content is already backed up is never
	/// written. Larger files are written while being hashed, and replaced by
	/// a link afterwards if the content was already backed up
	#[arg(long, default_value = "64MiB", value_parser = parse_size)]
	memory_limit: u64,

	/// Start writing each copy out to the backup disk every this many bytes,
	/// rather than leaving it all to the OS, so progress shows the disk's
	/// real speed. 0 leaves it to the OS and the sync at the end. Linux only
	#[arg(long, default_value = "256MiB", value_parser = parse_size)]
	flush_interval: u64,

	/// Print plain log lines instead of the live dashboard. The dashboard is
	/// only shown when stdout and stderr are both terminals anyway
	#[arg(long)]
	no_dashboard: bool,

	/// Seconds the dashboard's "now" figures are averaged over
	#[arg(long, default_value_t = 5.0)]
	dashboard_window: f64,
}

fn parse_size(value: &str) -> Result<u64, String> {
	value.parse::<ByteSize>().map(|size| size.as_u64())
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
		memory_limit: args.memory_limit,
		flush_interval: args.flush_interval,
	};
	let window = std::time::Duration::from_secs_f64(args.dashboard_window.max(0.2));
	let frontend: Box<dyn Frontend> = match (!args.no_dashboard)
		.then(|| Dashboard::on_stderr(window))
		.flatten()
	{
		Some(dashboard) => Box::new(dashboard),
		None => Box::new(PlainFrontend::new()),
	};

	match backup(&args.source, &args.destination, &options, frontend) {
		Ok(result) => print_result(&result),
		Err(e) => {
			eprintln!("\nBackup failed: {}", e);
			process::exit(1);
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
