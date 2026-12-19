//! Folder change notifications (FindFirstChangeNotificationW).

use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_ATTRIBUTES,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::PCWSTR;

struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}

pub struct Watcher {
    stop: SendHandle,
}

impl Watcher {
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
        std::thread::Builder::new()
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
                    let _ = CloseHandle(stop.0);
                }
            })
            .ok()?;
        Some(Watcher { stop: SendHandle(stop) })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // The thread closes the event handle after it wakes up.
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}
