//! Filesystem engine: listing, watching, operations, rename, history.
//! Contains no UI types.

pub mod entry;
pub mod history;
pub mod jobs;
pub mod listing;
pub mod paths;
pub mod recycle;
pub mod rename;
pub mod watcher;
pub mod zip;
