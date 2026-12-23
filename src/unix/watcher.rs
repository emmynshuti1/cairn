//! Folder change notifications by checking the folder once a second. Works
//! the same on every file system, including network mounts that send no
//! events, and costs next to nothing for the one or two folders on screen.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub struct Watcher {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

/// Changes when items are added, removed, renamed, resized or edited.
fn signature(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let stamp = |t: std::io::Result<SystemTime>| t.ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos());
    stamp(std::fs::metadata(path).and_then(|m| m.modified())).hash(&mut h);
    // Edits inside files don't touch the folder's own date.
    for e in std::fs::read_dir(path).into_iter().flatten().flatten().take(2000) {
        if let Ok(m) = e.metadata() {
            (m.len(), stamp(m.modified())).hash(&mut h);
        }
    }
    h.finish()
}

/// Watching doesn't keep a folder from being moved or deleted here.
pub struct Hold;

#[must_use]
pub fn hold(_path: &Path) -> Hold {
    Hold
}

impl Watcher {
    /// Whether the folder is no longer there: deleted, or it or a folder
    /// around it was moved.
    pub fn has_ended(&self) -> bool {
        !self.path.is_dir()
    }

    pub fn new(path: &Path, on_change: impl Fn() + Send + 'static) -> Option<Watcher> {
        if !path.is_dir() {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let watched = path.to_path_buf();
        let (flag, path) = (stop.clone(), path.to_path_buf());
        let mut last = signature(&path);
        std::thread::Builder::new()
            .name("cairn-watcher".into())
            .spawn(move || {
                let mut tick = 0u32;
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                    tick += 1;
                    if tick % 5 != 0 {
                        continue;
                    }
                    let now = signature(&path);
                    if now != last {
                        last = now;
                        on_change();
                    }
                }
            })
            .ok()?;
        Some(Watcher { path: watched, stop })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
