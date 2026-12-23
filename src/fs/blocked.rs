//! Whether the system's ransomware protection keeps Cairn out of a folder
//! (see `platform::protection`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

static PRETEND: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn blocks(folder: &Path) -> bool {
    if PRETEND.lock().unwrap().as_deref() == Some(folder) {
        return true;
    }
    crate::platform::protection::blocks(folder)
}

/// For tests: treats `folder` as protected, because the real protection is a
/// setting of the whole computer. Only changes what failures are put down to.
pub fn pretend(folder: Option<PathBuf>) {
    *PRETEND.lock().unwrap() = folder;
}
