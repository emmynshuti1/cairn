//! Only Windows has Controlled folder access.

use std::path::Path;

pub fn is_on() -> bool {
    false
}

pub fn blocks(_folder: &Path) -> bool {
    false
}

pub fn open_settings() -> Result<(), String> {
    Err("This computer has no such setting.".into())
}
