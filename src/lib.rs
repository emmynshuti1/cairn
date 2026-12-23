//! Cairn engine library: everything that does not depend on the UI.
//! The binary (src/main.rs + src/app) builds the Slint interface on top.

pub mod analysis;
pub mod db;
pub mod dry;
pub mod fs;
pub mod preview;
pub mod search;
pub mod term;
pub mod util;

/// Everything that talks to the operating system directly. Both versions
/// offer the same functions, so the rest of Cairn is identical everywhere.
#[cfg(windows)]
#[path = "win/mod.rs"]
pub mod platform;
#[cfg(not(windows))]
#[path = "unix/mod.rs"]
pub mod platform;
