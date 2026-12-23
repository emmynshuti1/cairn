//! Filesystem engine: listing, watching, operations, rename, history.
//! Contains no UI types.

pub mod archive;
pub mod blocked;
pub mod columns;
pub mod entry;
pub mod foldercmp;
pub mod git;
pub mod history;
pub mod jobs;
pub mod listing;
pub mod paths;
pub mod rar;
pub mod recycle;
pub mod rename;
pub mod templates;
pub mod tidy;
pub mod watcher;
pub mod zip;
pub mod zipcrypt;
