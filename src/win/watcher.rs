//! Folder change notifications (FindFirstChangeNotificationW).
//!
//! Watching holds a handle on the folder, and Windows doesn't move, rename
//! or delete a folder while something inside it is held. So every operation
//! has a `hold` on its folder: that ends the watching inside it, and nothing
//! in it is watched anew until the operation is over.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_ATTRIBUTES,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::core::PCWSTR;

struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}

struct Watch {
    path: PathBuf,
    stop: SendHandle,
    thread: Mutex<Option<JoinHandle<()>>>,
    ended: Arc<AtomicBool>,
}

impl Watch {
    /// Returns when the folder is no longer held.
    fn end(&self) {
        let mut thread = self.thread.lock().unwrap();
        if let Some(t) = thread.take() {
            use std::os::windows::io::AsRawHandle;
            // Not `join`: when the program closes, Windows has already ended
            // the thread, and there is no result to collect.
            unsafe {
                let _ = SetEvent(self.stop.0);
                WaitForSingleObject(HANDLE(t.as_raw_handle()), 5000);
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end();
        unsafe {
            let _ = CloseHandle(self.stop.0);
        }
    }
}

static ALL: Mutex<Vec<Weak<Watch>>> = Mutex::new(Vec::new());

/// What is being moved or deleted right now.
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// As long as this exists, nothing in the folder is watched.
pub struct Hold(PathBuf);

impl Drop for Hold {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap();
        if let Some(i) = held.iter().position(|p| *p == self.0) {
            held.swap_remove(i);
        }
    }
}

fn is_held(path: &Path) -> bool {
    HELD.lock().unwrap().iter().any(|h| crate::fs::paths::is_within(path, h))
}

/// Stops watching `path` and everything inside it, so that it can be moved
/// or deleted. The watchers then say that they have ended, and so does every
/// new one until this is dropped.
#[must_use]
pub fn hold(path: &Path) -> Hold {
    HELD.lock().unwrap().push(path.to_path_buf());
    let inside: Vec<Arc<Watch>> = ALL.lock().unwrap().iter().filter_map(Weak::upgrade).filter(|w| crate::fs::paths::is_within(&w.path, path)).collect();
    for w in inside {
        w.end();
    }
    Hold(path.to_path_buf())
}

pub struct Watcher(Arc<Watch>);

impl Watcher {
    /// Whether changes are no longer noticed: the folder is gone, or
    /// something was done to it or to a folder around it.
    pub fn has_ended(&self) -> bool {
        self.0.ended.load(Ordering::SeqCst)
    }

    /// Starts watching `path` (not recursive). `on_change` runs on the watcher
    /// thread at most every ~400 ms while changes keep arriving.
    pub fn new(path: &Path, on_change: impl Fn() + Send + 'static) -> Option<Watcher> {
        let wide = crate::fs::paths::wide(path);
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_ATTRIBUTES;
        let change = unsafe { FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, filter) }.ok()?;
        let stop = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(h) => h,
            Err(_) => {
                unsafe {
                    let _ = FindCloseChangeNotification(change);
                }
                return None;
            }
        };
        let change = SendHandle(change);
        let stop_thread = SendHandle(stop);
        let ended = Arc::new(AtomicBool::new(false));
        let ended_thread = ended.clone();
        let thread = std::thread::Builder::new()
            .name("cairn-watcher".into())
            .spawn(move || {
                let change = change;
                let stop = stop_thread;
                let handles = [change.0, stop.0];
                let mut dirty_since: Option<Instant> = None;
                loop {
                    let timeout = if dirty_since.is_some() { 150 } else { 0xFFFF_FFFF };
                    let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
                    if r == WAIT_OBJECT_0 {
                        if dirty_since.is_none() {
                            dirty_since = Some(Instant::now());
                        }
                        if unsafe { FindNextChangeNotification(change.0) }.is_err() {
                            break;
                        }
                    } else if r.0 == WAIT_OBJECT_0.0 + 1 {
                        break; // stop requested
                    } else if r == WAIT_TIMEOUT {
                        // Quiet for 150 ms (or 400 ms of continuous changes): notify.
                        if let Some(t) = dirty_since {
                            if t.elapsed() >= Duration::from_millis(150) {
                                on_change();
                                dirty_since = None;
                            }
                        }
                    } else {
                        break;
                    }
                    if let Some(t) = dirty_since {
                        if t.elapsed() >= Duration::from_millis(400) {
                            on_change();
                            dirty_since = None;
                        }
                    }
                }
                unsafe {
                    let _ = FindCloseChangeNotification(change.0);
                }
                ended_thread.store(true, Ordering::SeqCst);
            })
            .ok()?;
        let watch = Arc::new(Watch { path: path.to_path_buf(), stop: SendHandle(stop), thread: Mutex::new(Some(thread)), ended });
        let mut all = ALL.lock().unwrap();
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(&watch));
        drop(all);
        // Entered in the list first and asked then: whichever comes first, an
        // operation that begins just now finds this one, or this finds it.
        if is_held(path) {
            watch.end();
        }
        Some(Watcher(watch))
    }
}
