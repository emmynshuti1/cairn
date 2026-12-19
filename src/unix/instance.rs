//! One Cairn window per user: a second start hands its folder to the window
//! that is already open, through a socket in the data folder.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

fn socket(data_dir: &Path) -> PathBuf {
    data_dir.join("cairn.sock")
}

pub fn hand_over(data_dir: &Path, message: &str) -> bool {
    UnixStream::connect(socket(data_dir)).is_ok_and(|mut s| s.write_all(message.as_bytes()).is_ok())
}

pub fn listen(data_dir: &Path, on_message: impl Fn(String) + Send + 'static) {
    let path = socket(data_dir);
    if UnixStream::connect(&path).is_ok() {
        return; // another instance listens
    }
    // Left behind by a crash.
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut m = String::new();
            if s.take(64 * 1024).read_to_string(&mut m).is_ok() {
                on_message(m);
            }
        }
    });
}
