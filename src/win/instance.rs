//! One Cairn window per user: a second start hands its folder to the window
//! that is already open and leaves. Uses a named pipe only this user can
//! write to.

use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

/// Copies with their own data folder (portable, tests) don't share windows.
fn pipe_name(data_dir: &Path) -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let key = format!("{user}|{}", data_dir.to_string_lossy().to_lowercase());
    format!(r"\\.\pipe\cairn-{:016x}", xxhash_rust::xxh3::xxh3_64(key.as_bytes()))
}

/// Sends `message` to a running Cairn. False when none is running.
pub fn hand_over(data_dir: &Path, message: &str) -> bool {
    let Ok(mut pipe) = std::fs::OpenOptions::new().write(true).open(pipe_name(data_dir)) else { return false };
    // Lets the other window come to the front.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    pipe.write_all(message.as_bytes()).is_ok()
}

/// Receives messages from later starts. Does nothing if another instance
/// already listens.
pub fn listen(data_dir: &Path, on_message: impl Fn(String) + Send + 'static) {
    let name = crate::fs::paths::wide_str(&pipe_name(data_dir));
    std::thread::Builder::new()
        .name("cairn-instance".into())
        .spawn(move || {
            let mut first = true;
            loop {
                let mode = PIPE_ACCESS_INBOUND | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { Default::default() };
                let h = unsafe { CreateNamedPipeW(PCWSTR(name.as_ptr()), mode, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 64 * 1024, 0, None) };
                if h == INVALID_HANDLE_VALUE {
                    return;
                }
                first = false;
                // Closes the pipe when dropped.
                let mut file = unsafe { std::fs::File::from_raw_handle(h.0) };
                let connected = match unsafe { ConnectNamedPipe(h, None) } {
                    Ok(()) => true,
                    Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
                };
                let mut buf = Vec::new();
                if connected && Read::by_ref(&mut file).take(64 * 1024).read_to_end(&mut buf).is_ok() || !buf.is_empty() {
                    on_message(String::from_utf8_lossy(&buf).into_owned());
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn second_start_reaches_the_first() {
        let dir = std::env::temp_dir().join(format!("cairn-instance-{}", std::process::id()));
        assert!(!hand_over(&dir, "nobody"), "nothing is listening yet");
        let (tx, rx) = std::sync::mpsc::channel();
        listen(&dir, move |m| {
            let _ = tx.send(m);
        });
        for m in [r"C:\Users\Ada é", ""] {
            let mut sent = false;
            for _ in 0..100 {
                sent = hand_over(&dir, m);
                if sent {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(sent);
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), m);
        }
    }
}
