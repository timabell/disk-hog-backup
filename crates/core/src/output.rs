//! The output thread (ADR-007, Log). The engine sends its events through
//! a [`Log`] into a bounded buffer, and this thread hands them to the
//! frontend in batches, and asks it to redraw its progress on a timer. If
//! the buffer fills because the frontend can't keep up, the copy waits
//! rather than dropping events.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::events::{Event, FileRecord};
use crate::frontend::Frontend;
use crate::report::backup_stats::BackupStats;

/// Records the buffer holds before the copy waits for the terminal
const BUFFER_RECORDS: usize = 4096;

/// How often the progress display is redrawn
pub const REDRAW_INTERVAL: Duration = Duration::from_millis(200);

enum Msg {
	Record(Event),
	Stop,
}

/// Where the engine sends its events. Cheap to clone.
#[derive(Clone)]
pub struct Log {
	sender: Option<SyncSender<Msg>>,
}

impl Log {
	/// A log that goes nowhere, for parts of the engine used on their own
	pub fn discard() -> Self {
		Log { sender: None }
	}

	pub fn file(&self, record: FileRecord) {
		self.send(Event::File(record));
	}

	pub fn message(&self, text: impl Into<String>) {
		self.send(Event::Message(text.into()));
	}

	pub fn warning(&self, text: impl Into<String>) {
		self.send(Event::Warning(text.into()));
	}

	pub fn send(&self, event: Event) {
		if let Some(sender) = &self.sender {
			// Only fails once the output thread has stopped, which only
			// happens when the run is over
			let _ = sender.send(Msg::Record(event));
		}
	}
}

/// The running output thread. Stops when finished or dropped, after
/// showing everything logged so far.
pub struct Output {
	log: Log,
	thread: Option<JoinHandle<()>>,
}

impl Output {
	/// Start the output thread, handing events to `frontend`
	pub fn start(mut frontend: Box<dyn Frontend>, stats: BackupStats) -> Self {
		let (sender, receiver) = sync_channel(BUFFER_RECORDS);
		let thread = std::thread::Builder::new()
			.name("output".into())
			.spawn(move || run(receiver, frontend.as_mut(), &stats))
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

	/// Show everything sent so far, finish the frontend and stop the thread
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

fn run(receiver: Receiver<Msg>, frontend: &mut dyn Frontend, stats: &BackupStats) {
	let mut batch = Vec::new();
	let mut next_redraw = Instant::now();
	loop {
		let timeout = next_redraw.saturating_duration_since(Instant::now());
		let stop = match receiver.recv_timeout(timeout) {
			Ok(Msg::Record(record)) => {
				keep(record, &mut batch, stats);
				// Take everything already waiting, so it's shown in one batch
				let mut stop = false;
				while let Ok(msg) = receiver.try_recv() {
					match msg {
						Msg::Record(record) => keep(record, &mut batch, stats),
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
				frontend.events(&batch, stats);
				batch.clear();
			}
			if stop {
				frontend.finish(stats);
				return;
			}
			frontend.redraw(stats);
			next_redraw = Instant::now() + REDRAW_INTERVAL;
		}
	}
}

/// Add an event to the batch for the frontend, noting any warning to repeat
/// at the end of the run
fn keep(event: Event, batch: &mut Vec<Event>, stats: &BackupStats) {
	if let Event::Warning(text) = &event {
		stats.add_warning(text.clone());
	}
	batch.push(event);
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::{Arc, Mutex};

	#[derive(Default)]
	struct Recording {
		messages: Vec<String>,
		finished: bool,
	}

	struct RecordingFrontend(Arc<Mutex<Recording>>);

	impl Frontend for RecordingFrontend {
		fn describe(&self) -> String {
			"recording".to_string()
		}
		fn events(&mut self, events: &[Event], _: &BackupStats) {
			let mut recording = self.0.lock().unwrap();
			for event in events {
				if let Event::Message(text) = event {
					recording.messages.push(text.clone());
				}
			}
		}
		fn redraw(&mut self, _: &BackupStats) {}
		fn finish(&mut self, _: &BackupStats) {
			self.0.lock().unwrap().finished = true;
		}
	}

	#[test]
	fn every_event_is_shown_in_order_before_finishing() {
		let dir = tempfile::tempdir().unwrap();
		let stats = BackupStats::new(&dir.path().join("set"), "set", None);
		let recording = Arc::new(Mutex::new(Recording::default()));
		let output = Output::start(Box::new(RecordingFrontend(recording.clone())), stats);
		let log = output.log();
		for i in 0..10_000 {
			log.message(format!("line {i}"));
		}
		output.finish();

		let recording = recording.lock().unwrap();
		assert!(recording.finished);
		assert_eq!(recording.messages.len(), 10_000);
		assert_eq!(recording.messages[9_999], "line 9999");
	}
}
