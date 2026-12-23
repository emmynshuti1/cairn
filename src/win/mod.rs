//! Windows-specific integration (shell, thumbnails, metadata, PDF, clipboard,
//! security). Everything here wraps Win32/WinRT calls behind safe functions.

pub mod shell;
pub mod clipboard;
pub mod cloudshell;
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
pub mod shells;
pub mod speech;
pub mod thumbs;
pub mod watcher;
