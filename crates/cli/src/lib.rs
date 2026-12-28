//! What the command-line frontends share: the options, the plain log, and
//! running a backup. The `disk-hog-backup` binary is these alone; the TUI
//! adds its dashboard.

pub mod args;
pub mod plain;
pub mod run;
