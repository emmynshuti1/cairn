//! Reading aloud with the system's own voice: `say` on a Mac, Speech
//! Dispatcher on Linux.

use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

static SPEAKING: Mutex<Option<Child>> = Mutex::new(None);

/// Says `text`; an empty text stops. False: there is no voice.
pub fn say(text: &str) -> bool {
    if crate::dry::held(format!("say {text}")) {
        return true;
    }
    let mut now = SPEAKING.lock().unwrap();
    if let Some(mut c) = now.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let mac = cfg!(target_os = "macos");
    if !mac {
        let _ = Command::new("spd-say").arg("--cancel").stderr(Stdio::null()).status();
    }
    if text.is_empty() {
        return true;
    }
    // The text goes in through a pipe: a file name can't be taken for an option.
    let mut c = Command::new(if mac { "say" } else { "spd-say" });
    if !mac {
        c.arg("--pipe-mode");
    }
    match c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            use std::io::Write;
            if let Some(mut i) = child.stdin.take() {
                let _ = i.write_all(text.as_bytes());
            }
            *now = Some(child);
            true
        }
        Err(_) => false,
    }
}
