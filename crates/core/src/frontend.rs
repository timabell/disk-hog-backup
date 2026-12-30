//! A user interface for a backup run, which the engine reports to

use crate::events::Event;
use crate::report::backup_stats::BackupStats;

/// A user interface for a backup run. Its methods are called on the output
/// thread, in order, with the run's stats to sample for progress.
pub trait Frontend: Send {
	/// How this frontend shows the run, for the design report's settings
	fn describe(&self) -> String;
	/// Show these events, in order
	fn events(&mut self, events: &[Event], stats: &BackupStats);
	/// Redraw the progress (called every [`REDRAW_INTERVAL`](crate::output::REDRAW_INTERVAL))
	fn redraw(&mut self, stats: &BackupStats);
	/// The run is over, or has failed: leave the screen tidy
	fn finish(&mut self, stats: &BackupStats);
}

/// A frontend that shows nothing
pub struct Silent;

impl Frontend for Silent {
	fn describe(&self) -> String {
		"none".to_string()
	}
	fn events(&mut self, _: &[Event], _: &BackupStats) {}
	fn redraw(&mut self, _: &BackupStats) {}
	fn finish(&mut self, _: &BackupStats) {}
}
