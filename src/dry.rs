//! Dry mode, for the check that presses every control (`src/app/walk.rs`):
//! whatever would reach outside Cairn (other programs, the clipboard, the
//! registry, the Recycle Bin) is written down instead of done.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static ON: AtomicBool = AtomicBool::new(false);
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn start() {
    ON.store(true, Ordering::SeqCst);
}

/// Whether to leave `what` undone.
pub fn held(what: impl Into<String>) -> bool {
    let on = ON.load(Ordering::Relaxed);
    if on {
        HELD.lock().unwrap().push(what.into());
    }
    on
}

/// What was held back since the last call.
pub fn take() -> Vec<String> {
    std::mem::take(&mut HELD.lock().unwrap())
}
