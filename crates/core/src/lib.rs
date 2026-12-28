//! The backup engine. It doesn't print or read input: a frontend passes a
//! [`events::Frontend`] to [`backup::backup`] and is told what happens.

pub mod backup;
pub mod backup_sets;
pub mod cancel;
pub mod dhcopy;
pub mod disk_space;
pub mod error;
pub mod events;
pub mod report;
