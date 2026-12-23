//! Folder change notifications for auto-refresh. One watcher per visible
//! folder (at most one per pane). Notifications are debounced so a burst of
//! changes (e.g. a copy of 1 000 files) causes a handful of refreshes rather
//! than thousands.

pub use crate::platform::watcher::{hold, Hold, Watcher};

use std::path::Path;

/// Tries again for half a second when a folder can't be moved or deleted:
/// reading it, by Cairn itself or a virus scanner, holds it for a moment.
/// Files that are in use stay so; for these there is no waiting.
pub fn patiently<T>(path: &Path, mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let folder = cfg!(windows) && path.is_dir();
    for ms in [60, 150, 300] {
        match f() {
            // Access denied, in use, not empty (yet).
            Err(e) if folder && matches!(e.raw_os_error(), Some(5 | 32 | 145)) && !path.parent().is_some_and(super::blocked::blocks) => std::thread::sleep(std::time::Duration::from_millis(ms)),
            r => return r,
        }
    }
    f()
}

/// Moves or renames, with nothing of Cairn's own in the way.
pub fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let _held = hold(from);
    patiently(from, || std::fs::rename(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn folders_that_are_watched_inside_can_be_moved_and_recycled() {
        let d = std::env::temp_dir().join(format!("cairn-watch-in-{}", std::process::id()));
        let deep = d.join("one").join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        let inner = Watcher::new(&deep, || {}).expect("watcher");
        let outer = Watcher::new(&d, || {}).expect("watcher");
        let held = hold(&d.join("one"));
        // Somebody reads the folder again meanwhile.
        let meanwhile = Watcher::new(&deep, || {}).expect("watcher");
        // Only on Windows does watching hold a folder.
        assert_eq!((inner.has_ended(), outer.has_ended(), meanwhile.has_ended()), (cfg!(windows), false, cfg!(windows)));
        std::fs::rename(d.join("one"), d.join("two")).unwrap();
        assert_eq!((inner.has_ended(), outer.has_ended(), meanwhile.has_ended()), (true, false, true));
        drop(held);
        let again = Watcher::new(&d.join("two").join("a"), || {}).expect("watcher");
        crate::fs::recycle::send_to_recycle_bin(&[d.join("two")]).unwrap();
        assert!(!d.join("two").exists());
        drop((inner, outer, meanwhile, again));
        // Nothing of this stays in the Recycle Bin.
        for i in crate::fs::recycle::list_recycled(&d).iter().filter(|i| i.original.starts_with(&d)) {
            crate::fs::recycle::delete_item(i).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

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
