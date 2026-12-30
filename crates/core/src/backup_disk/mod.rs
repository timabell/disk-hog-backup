//! The disk being backed up to: making room on it, flushing writes to it
//! as they go, and making them durable at the end

pub mod flush;
pub mod make_room;
pub mod sync;
