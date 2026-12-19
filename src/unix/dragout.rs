//! Dragging files into other programs is handled on Windows only for now.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    Cancelled,
    Copied,
    Moved,
}

/// Never true here, so a drag always stays inside Cairn.
pub fn pointer_left_window() -> bool {
    false
}

pub fn drag_out(_owner: isize, _paths: &[PathBuf]) -> Result<DragOutcome, String> {
    Ok(DragOutcome::Cancelled)
}
