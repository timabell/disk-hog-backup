//! Running a backup off the UI thread, and turning what the engine reports
//! into [`Update`]s for the window.
//!
//! The engine calls its frontend for every file, which is far more often
//! than a window needs redrawing, so the log lines are held back and sent
//! with the progress on each redraw.

use std::path::PathBuf;
use std::sync::Arc;

use disk_hog_backup::plain::{format_event, format_progress};
use disk_hog_backup_core::backup::{BackupOptions, BackupResult, backup};
use disk_hog_backup_core::cancel::Cancel;
use disk_hog_backup_core::error::BackupError;
use disk_hog_backup_core::events::{Event, Frontend};
use disk_hog_backup_core::report::backup_stats::BackupStats;

/// How far the run has got
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
	/// Bytes of source files backed up so far
	pub processed: u64,
	/// The source's size, or 0 if it wasn't added up
	pub total: u64,
	/// The same one-line summary the CLI shows
	pub line: String,
	/// The file being backed up now, relative to the source
	pub current: Option<PathBuf>,
}

impl Progress {
	/// 0 to 100, if the source was added up
	pub fn percent(&self) -> Option<f64> {
		(self.total > 0).then(|| (self.processed as f64 / self.total as f64 * 100.0).min(100.0))
	}
}

/// How the run ended
#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
	Done {
		set_path: PathBuf,
		/// The summary and design report, as saved beside the set
		summary: Vec<String>,
		vanished: Vec<PathBuf>,
		inaccessible: Vec<PathBuf>,
	},
	/// Stopped by the user, leaving the `wip_` set
	Cancelled,
	Failed(String),
}

/// What the window is told, in order. The last is always [`Update::Ended`].
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
	/// Log lines, then the progress at the time
	Progress {
		lines: Vec<String>,
		progress: Progress,
	},
	Ended(Ended),
}

/// Back up `source` into `destination` on a thread of its own, passing
/// each update to `send`. Returns at once; `cancel` stops the run after the
/// current file.
pub fn start(
	source: String,
	destination: String,
	options: BackupOptions,
	cancel: Cancel,
	send: impl Fn(Update) + Send + Sync + 'static,
) {
	let send: Sender = Arc::new(send);
	std::thread::Builder::new()
		.name("backup".into())
		.spawn(move || {
			let frontend = Box::new(Window {
				send: send.clone(),
				lines: Vec::new(),
			});
			// The engine has finished with the frontend, and its last
			// update has been sent, by the time `backup` returns
			let result = backup(&source, &destination, &options, frontend, cancel);
			send(Update::Ended(ended_from(result)));
		})
		.expect("failed to start backup thread");
}

fn ended_from(result: Result<BackupResult, BackupError>) -> Ended {
	match result {
		Ok(result) => Ended::Done {
			set_path: result.set_path,
			summary: result.summary,
			vanished: result.vanished,
			inaccessible: result.inaccessible,
		},
		Err(BackupError::Cancelled) => Ended::Cancelled,
		Err(e) => Ended::Failed(e.to_string()),
	}
}

type Sender = Arc<dyn Fn(Update) + Send + Sync>;

/// The frontend: collects log lines, and sends them with the progress on
/// each redraw
struct Window {
	send: Sender,
	lines: Vec<String>,
}

impl Window {
	fn flush(&mut self, stats: &BackupStats) {
		let (total, _) = stats.totals();
		let processed = stats.bytes_processed();
		let progress = Progress {
			processed,
			total,
			line: format_progress(total, processed, stats.elapsed(), stats.live_available()),
			current: stats.current_file().map(|file| file.path),
		};
		(self.send)(Update::Progress {
			lines: std::mem::take(&mut self.lines),
			progress,
		});
	}
}

impl Frontend for Window {
	fn describe(&self) -> String {
		"desktop window".to_string()
	}

	fn events(&mut self, events: &[Event], _stats: &BackupStats) {
		self.lines.extend(events.iter().flat_map(format_event));
	}

	fn redraw(&mut self, stats: &BackupStats) {
		self.flush(stats);
	}

	fn finish(&mut self, stats: &BackupStats) {
		self.flush(stats);
	}
}
