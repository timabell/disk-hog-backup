//! Terminal output while a backup runs (ADR-007, Log).
//!
//! The copy code doesn't print. It sends a [`LogRecord`] per file, or a
//! message, into a bounded buffer, and an output thread drains it: it writes
//! the records as buffered lines and redraws the progress display on a timer.
//! If the buffer fills because the terminal can't keep up, the copy waits
//! rather than dropping lines.

pub mod dashboard;
pub mod meminfo;
pub mod plain;

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::backup_sets::backup_stats::BackupStats;
use crate::report::counters::FileCase;

/// Records the buffer holds before the copy waits for the terminal
const BUFFER_RECORDS: usize = 4096;

/// How often the progress display is redrawn
pub const REDRAW_INTERVAL: Duration = Duration::from_millis(200);

/// What happened to one file
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
	Linked,
	Copied,
}

impl Outcome {
	pub fn label(self) -> &'static str {
		match self {
			Outcome::Linked => "linked",
			Outcome::Copied => "copied",
		}
	}
}

/// One file backed up
#[derive(Debug, Clone)]
pub struct FileRecord {
	/// Relative to the source folder
	pub path: PathBuf,
	pub case: FileCase,
	pub outcome: Outcome,
	pub size: u64,
	/// How long the file took
	pub elapsed: Duration,
	/// Where a link came from, or why a copy was needed
	pub detail: String,
}

#[derive(Debug, Clone)]
pub enum LogRecord {
	File(FileRecord),
	/// Anything else worth a line: skipped files, deleted sets, warnings
	Message(String),
}

enum Msg {
	Record(LogRecord),
	Stop,
}

/// Where the copy code sends its log records. Cheap to clone.
#[derive(Clone)]
pub struct Log {
	sender: Option<SyncSender<Msg>>,
}

impl Log {
	/// A log that prints straight to stderr, for use with no output thread
	pub fn direct() -> Self {
		Log { sender: None }
	}

	pub fn file(&self, record: FileRecord) {
		self.send(LogRecord::File(record));
	}

	pub fn message(&self, text: impl Into<String>) {
		self.send(LogRecord::Message(text.into()));
	}

	fn send(&self, record: LogRecord) {
		let record = match &self.sender {
			Some(sender) => match sender.send(Msg::Record(record)) {
				Ok(()) => return,
				// The output thread has finished: print directly
				Err(std::sync::mpsc::SendError(Msg::Record(record))) => record,
				Err(_) => return,
			},
			None => record,
		};
		eprintln!("{}", plain::format_record(&record));
	}
}

/// Draws what the copy code logs, and the progress, on its own thread
pub trait Display: Send {
	/// Show these records, in order
	fn records(&mut self, records: &[LogRecord]);
	/// Redraw the progress (called every [`REDRAW_INTERVAL`])
	fn redraw(&mut self);
	/// The backup has finished copying: leave the terminal tidy
	fn finish(&mut self);
}

/// The running output thread. Stops when finished or dropped, after
/// showing everything logged so far.
pub struct Output {
	log: Log,
	thread: Option<JoinHandle<()>>,
}

impl Output {
	/// Start the output thread for a backup: the dashboard if `dashboard`
	/// and it can be drawn, otherwise plain lines
	pub fn start(stats: &BackupStats, dashboard: Option<Duration>) -> Self {
		let display: Box<dyn Display> = match dashboard
			.and_then(|window| dashboard::Dashboard::on_stderr(stats.clone(), window))
		{
			Some(dashboard) => Box::new(dashboard),
			None => Box::new(plain::PlainDisplay::new(stats.clone())),
		};
		Self::start_with(display)
	}

	/// Whether the dashboard can be shown: only when both stdout and stderr
	/// are terminals, so it never mixes into redirected output
	pub fn dashboard_possible() -> bool {
		use std::io::IsTerminal;
		std::io::stdout().is_terminal() && std::io::stderr().is_terminal()
	}

	pub fn start_with(mut display: Box<dyn Display>) -> Self {
		let (sender, receiver) = sync_channel(BUFFER_RECORDS);
		let thread = std::thread::Builder::new()
			.name("output".into())
			.spawn(move || run(receiver, display.as_mut()))
			.expect("failed to start output thread");
		Output {
			log: Log {
				sender: Some(sender),
			},
			thread: Some(thread),
		}
	}

	pub fn log(&self) -> Log {
		self.log.clone()
	}

	/// Show everything logged so far and stop the thread
	pub fn finish(mut self) {
		self.stop();
	}

	fn stop(&mut self) {
		if let Some(thread) = self.thread.take() {
			if let Some(sender) = &self.log.sender {
				let _ = sender.send(Msg::Stop);
			}
			let _ = thread.join();
		}
	}
}

impl Drop for Output {
	fn drop(&mut self) {
		self.stop();
	}
}

fn run(receiver: Receiver<Msg>, display: &mut dyn Display) {
	let mut batch = Vec::new();
	let mut next_redraw = Instant::now();
	loop {
		let timeout = next_redraw.saturating_duration_since(Instant::now());
		let stop = match receiver.recv_timeout(timeout) {
			Ok(Msg::Record(record)) => {
				batch.push(record);
				// Take everything already waiting, so it's shown in one batch
				let mut stop = false;
				while let Ok(msg) = receiver.try_recv() {
					match msg {
						Msg::Record(record) => batch.push(record),
						Msg::Stop => stop = true,
					}
				}
				stop
			}
			Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => true,
			Err(RecvTimeoutError::Timeout) => false,
		};
		if stop || Instant::now() >= next_redraw {
			if !batch.is_empty() {
				display.records(&batch);
				batch.clear();
			}
			if stop {
				display.finish();
				return;
			}
			display.redraw();
			next_redraw = Instant::now() + REDRAW_INTERVAL;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::{Arc, Mutex};

	#[derive(Default)]
	struct Recording {
		lines: Vec<String>,
		finished: bool,
	}

	struct RecordingDisplay(Arc<Mutex<Recording>>);

	impl Display for RecordingDisplay {
		fn records(&mut self, records: &[LogRecord]) {
			let mut recording = self.0.lock().unwrap();
			for record in records {
				recording.lines.push(plain::format_record(record));
			}
		}
		fn redraw(&mut self) {}
		fn finish(&mut self) {
			self.0.lock().unwrap().finished = true;
		}
	}

	#[test]
	fn every_record_is_shown_in_order_before_finishing() {
		let recording = Arc::new(Mutex::new(Recording::default()));
		let output = Output::start_with(Box::new(RecordingDisplay(recording.clone())));
		let log = output.log();
		for i in 0..10_000 {
			log.message(format!("line {i}"));
		}
		output.finish();

		let recording = recording.lock().unwrap();
		assert!(recording.finished);
		assert_eq!(recording.lines.len(), 10_000);
		assert_eq!(recording.lines[9_999], "line 9999");
	}

	#[test]
	fn logging_after_finishing_still_prints() {
		let recording = Arc::new(Mutex::new(Recording::default()));
		let output = Output::start_with(Box::new(RecordingDisplay(recording.clone())));
		let log = output.log();
		output.finish();
		log.message("after"); // goes to stderr rather than being lost
		assert!(recording.lock().unwrap().lines.is_empty());
	}
}
