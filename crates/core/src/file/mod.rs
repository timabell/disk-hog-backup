//! Backing up one file: whether it's unchanged, linked by content or
//! copied, and doing it

pub mod backup_file;
mod data;
mod find_copies;
mod link;
mod metadata;
mod write;
