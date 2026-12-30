//! Plain output: the log, a line per event, as it happens

use std::io::{BufWriter, Stderr, Write};

use disk_hog_backup_core::events::Event;
use disk_hog_backup_core::frontend::Frontend;
use disk_hog_backup_core::report::backup_stats::BackupStats;
use disk_hog_backup_core::report::log::lines::format_event;

pub struct PlainFrontend {
	out: BufWriter<Stderr>,
}

impl Default for PlainFrontend {
	fn default() -> Self {
		Self::new()
	}
}

impl PlainFrontend {
	pub fn new() -> Self {
		PlainFrontend {
			out: BufWriter::new(std::io::stderr()),
		}
	}
}

impl Frontend for PlainFrontend {
	fn describe(&self) -> String {
		"plain lines".to_string()
	}

	fn events(&mut self, events: &[Event], _stats: &BackupStats) {
		for event in events {
			for line in format_event(event) {
				let _ = writeln!(self.out, "{}", line);
			}
		}
		let _ = self.out.flush();
	}

	fn redraw(&mut self, _stats: &BackupStats) {}

	fn finish(&mut self, _stats: &BackupStats) {
		let _ = self.out.flush();
	}
}
