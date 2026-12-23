//! macOS and Linux integration. Same functions as `src/win`, built on what
//! these systems offer; features that only exist on Windows say so instead
//! of failing silently.

pub mod clipboard;
pub mod context_menu;
pub mod dragout;
pub mod fileinfo;
pub mod hotkey;
pub mod instance;
pub mod office;
pub mod props;
pub mod protection;
pub mod pty;
pub mod security;
pub mod shell;
pub mod shells;
pub mod speech;
pub mod thumbs;
pub mod trash;
pub mod watcher;
