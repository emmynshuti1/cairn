//! Folder change notifications for auto-refresh. One watcher per visible
//! folder (at most one per pane). Notifications are debounced so a burst of
//! changes (e.g. a copy of 1 000 files) causes a handful of refreshes rather
//! than thousands.

pub use crate::platform::watcher::Watcher;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn notices_new_files() {
        let dir = std::env::temp_dir().join(format!("cairn-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let w = Watcher::new(&dir, move || {
            h.fetch_add(1, Ordering::SeqCst);
        })
        .expect("watcher");
        std::thread::sleep(Duration::from_millis(50));
        for i in 0..20 {
            std::fs::write(dir.join(format!("{i}.txt")), b"x").unwrap();
        }
        let start = Instant::now();
        while hits.load(Ordering::SeqCst) == 0 && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let n = hits.load(Ordering::SeqCst);
        assert!(n >= 1, "expected a notification");
        assert!(n < 20, "notifications should be debounced, got {n}");
        drop(w);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
