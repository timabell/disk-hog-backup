//! The log file saved beside each set: every event's lines, then the
//! summary or the error, and the warnings

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::lines::format_event;
use crate::events::Event;
use crate::frontend::Frontend;
use crate::report::backup_stats::BackupStats;

/// The log file being written for a run. Cheap to clone: the output thread
/// writes the events, and the run writes how it ended.
#[derive(Clone)]
pub(crate) struct LogFile {
	path: PathBuf,
	inner: Arc<Mutex<LogWriter>>,
}

struct LogWriter {
	/// None once finished, so the file is closed (Windows can't rename an
	/// open file)
	out: Option<BufWriter<File>>,
	/// The first write that failed; the rest are skipped
	error: Option<io::Error>,
}

impl LogFile {
	pub fn create(path: &Path) -> io::Result<Self> {
		Ok(LogFile {
			path: path.to_path_buf(),
			inner: Arc::new(Mutex::new(LogWriter {
				out: Some(BufWriter::new(
					File::create(path).map_err(crate::error::about(path.display()))?,
				)),
				error: None,
			})),
		})
	}

	pub fn path(&self) -> &Path {
		&self.path
	}

	/// Write lines. A failure doesn't stop the backup: it's kept, and
	/// returned by [`LogFile::finish`].
	pub fn write(&self, lines: impl IntoIterator<Item = String>) {
		let Ok(mut log) = self.inner.lock() else {
			return;
		};
		let LogWriter { out, error } = &mut *log;
		let Some(out) = out else { return };
		if error.is_some() {
			return;
		}
		for line in lines {
			if let Err(e) = writeln!(out, "{}", line) {
				*error = Some(e);
				return;
			}
		}
	}

	/// Flush and close the file, and say whether every line was written
	pub fn finish(&self) -> io::Result<()> {
		let mut log = self
			.inner
			.lock()
			.map_err(|_| io::Error::other("log file lock poisoned"))?;
		let flushed = match log.out.take() {
			Some(mut out) => out.flush(),
			None => Ok(()),
		};
		match log.error.take() {
			Some(e) => Err(e),
			None => flushed,
		}
	}

	/// Move the file to `path`, once the set it belongs to is complete
	pub fn rename(&mut self, path: &Path) -> io::Result<()> {
		fs::rename(&self.path, path)?;
		self.path = path.to_path_buf();
		Ok(())
	}
}

/// A frontend that also writes every event to the log file
pub(crate) struct Logged {
	pub log: LogFile,
	pub inner: Box<dyn Frontend>,
}

impl Frontend for Logged {
	fn describe(&self) -> String {
		self.inner.describe()
	}
	fn events(&mut self, events: &[Event], stats: &BackupStats) {
		self.log.write(events.iter().flat_map(format_event));
		self.inner.events(events, stats);
	}
	fn redraw(&mut self, stats: &BackupStats) {
		self.inner.redraw(stats);
	}
	fn finish(&mut self, stats: &BackupStats) {
		self.inner.finish(stats);
	}
}
