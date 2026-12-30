//! The backup engine. It doesn't print or read input: a frontend passes a
//! [`frontend::Frontend`] to [`backup::backup`] and is told what happens.

pub mod backup;
pub mod backup_disk;
pub mod backup_sets;
pub mod context;
pub mod disk_space;
pub mod error;
pub mod events;
pub mod file;
pub mod frontend;
pub mod options;
pub mod output;
pub mod report;
pub mod source;
