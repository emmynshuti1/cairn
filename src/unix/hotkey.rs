//! System-wide shortcuts belong to the desktop settings on macOS and Linux.
//! Assign one there to the command `cairn`.

pub const SUPPORTED: bool = false;

pub fn current() -> Option<String> {
    None
}

pub fn set(_chord: &str) -> Result<(), String> {
    Err("Set this in your system's keyboard settings, with the command \"cairn\".".into())
}

pub fn win_e_taken() -> bool {
    false
}

pub fn take_win_e(_on: bool) -> Result<(), String> {
    Err("This is a Windows shortcut.".into())
}
