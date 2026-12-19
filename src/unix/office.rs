//! Microsoft Office automation is Windows-only; LibreOffice is used instead
//! (see `preview::exact`).

use std::path::Path;
use std::time::Duration;

pub fn available(_ext: &str) -> bool {
    false
}

pub fn to_pdf(_path: &Path, _ext: &str, _target: &Path, _timeout: Duration) -> Result<(), String> {
    Err("Microsoft Office can't be used on this system.".into())
}
