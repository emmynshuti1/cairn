//! Other programs' right-click entries are a Windows feature.

use std::path::PathBuf;

pub fn show(_owner: isize, _paths: &[PathBuf], _extended: bool) -> Result<bool, String> {
    Err("The system menu is only available on Windows. Cairn's own menu has the same file actions.".into())
}
