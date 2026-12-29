//! What the window shows, and how each [`Update`] changes it. Kept apart
//! from the components so it can be tested without a window.

use std::collections::VecDeque;

use crate::run::{Ended, Progress, Update};

/// Log lines kept for the window; older ones are still in the stats file
pub const LOG_LINES: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
	/// Choosing what to back up
	#[default]
	Setup,
	Running,
	/// Asked to stop, waiting for the current file
	Stopping,
	Ended(Ended),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
	pub phase: Phase,
	/// The most recent [`LOG_LINES`] lines, oldest first
	pub log: VecDeque<String>,
	pub progress: Option<Progress>,
}

impl Model {
	/// A run has started: forget the last one
	pub fn start(&mut self) {
		*self = Model {
			phase: Phase::Running,
			..Model::default()
		};
	}

	pub fn stopping(&mut self) {
		if self.phase == Phase::Running {
			self.phase = Phase::Stopping;
		}
	}

	pub fn is_running(&self) -> bool {
		matches!(self.phase, Phase::Running | Phase::Stopping)
	}

	pub fn apply(&mut self, update: Update) {
		match update {
			Update::Progress { lines, progress } => {
				self.log.extend(lines);
				let excess = self.log.len().saturating_sub(LOG_LINES);
				self.log.drain(..excess);
				self.progress = Some(progress);
			}
			Update::Ended(ended) => self.phase = Phase::Ended(ended),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn lines(range: std::ops::Range<usize>) -> Update {
		Update::Progress {
			lines: range.map(|n| n.to_string()).collect(),
			progress: Progress::default(),
		}
	}

	#[test]
	fn keeps_only_the_latest_log_lines() {
		let mut model = Model::default();
		model.start();
		model.apply(lines(0..LOG_LINES));
		model.apply(lines(LOG_LINES..LOG_LINES + 10));
		assert_eq!(model.log.len(), LOG_LINES);
		assert_eq!(model.log.front().unwrap(), "10");
		assert_eq!(model.log.back().unwrap(), &(LOG_LINES + 9).to_string());
	}

	#[test]
	fn starting_again_forgets_the_last_run() {
		let mut model = Model::default();
		model.start();
		model.apply(lines(0..3));
		model.apply(Update::Ended(Ended::Cancelled));
		assert!(!model.is_running());
		model.start();
		assert_eq!(model.phase, Phase::Running);
		assert!(model.log.is_empty());
		assert_eq!(model.progress, None);
	}

	#[test]
	fn stopping_only_while_running() {
		let mut model = Model::default();
		model.stopping();
		assert_eq!(model.phase, Phase::Setup);
		model.start();
		model.stopping();
		assert_eq!(model.phase, Phase::Stopping);
		assert!(model.is_running());
	}
}
