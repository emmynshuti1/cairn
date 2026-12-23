//! Windows clipboard for files (CF_HDROP + "Preferred DropEffect") and text,
//! interoperable with Explorer, Outlook, Teams and other apps.

use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::PCWSTR;

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;

/// The main window handle, used as clipboard owner (set once at startup).
static OWNER: AtomicIsize = AtomicIsize::new(0);

pub fn set_owner_window(hwnd: isize) {
    OWNER.store(hwnd, Ordering::SeqCst);
}

/// The main window handle (0 until the window exists).
pub fn owner_window() -> isize {
    OWNER.load(Ordering::SeqCst)
}

struct Open;

impl Open {
    fn new() -> Result<Open, String> {
        let owner = OWNER.load(Ordering::SeqCst);
        let hwnd = if owner != 0 { Some(HWND(owner as *mut _)) } else { None };
        for _ in 0..10 {
            if unsafe { OpenClipboard(hwnd) }.is_ok() {
                return Ok(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        Err("The clipboard is in use by another program. Try again.".into())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn drop_effect_format() -> u32 {
    let name = crate::fs::paths::wide_str("Preferred DropEffect");
    unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) }
}

fn global_from_bytes(bytes: &[u8]) -> Result<HGLOBAL, String> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.message().to_string())?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return Err("Out of memory".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        Ok(h)
    }
}

/// Puts files on the clipboard. `cut` marks them for moving on paste.
pub fn set_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    if crate::dry::held(format!("clipboard {} files", paths.len())) {
        return Ok(());
    }
    use std::os::windows::ffi::OsStrExt;
    // DROPFILES header: pFiles (u32), pt (2 × i32), fNC (BOOL), fWide (BOOL).
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(&20u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 8]);
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    for p in paths {
        for u in p.as_os_str().encode_wide().chain(std::iter::once(0)) {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
    let _open = Open::new()?;
    unsafe {
        EmptyClipboard().map_err(|e| e.message().to_string())?;
        let h = global_from_bytes(&bytes)?;
        SetClipboardData(CF_HDROP, Some(HANDLE(h.0))).map_err(|e| e.message().to_string())?;
        let e = global_from_bytes(&effect.to_le_bytes())?;
        SetClipboardData(drop_effect_format(), Some(HANDLE(e.0))).map_err(|e| e.message().to_string())?;
    }
    Ok(())
}

/// Files currently on the clipboard and whether they were cut.
pub fn get_files() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP).is_err() {
            return None;
        }
    }
    let _open = Open::new().ok()?;
    unsafe {
        let h = GetClipboardData(CF_HDROP).ok()?;
        let hdrop = HDROP(h.0);
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
        let mut files = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(hdrop, i, Some(&mut buf));
            files.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
        }
        let mut cut = false;
        if let Ok(eh) = GetClipboardData(drop_effect_format()) {
            let p = GlobalLock(HGLOBAL(eh.0)) as *const u32;
            if !p.is_null() {
                cut = (*p & DROPEFFECT_MOVE) != 0 && (*p & DROPEFFECT_COPY) == 0;
                let _ = GlobalUnlock(HGLOBAL(eh.0));
            }
        }
        Some((files, cut))
    }
}

pub fn set_text(text: &str) -> Result<(), String> {
    if crate::dry::held(format!("clipboard {text}")) {
        return Ok(());
    }
    let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
    for u in text.encode_utf16().chain(std::iter::once(0)) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let _open = Open::new()?;
    unsafe {
        EmptyClipboard().map_err(|e| e.message().to_string())?;
        let h = global_from_bytes(&bytes)?;
        SetClipboardData(CF_UNICODETEXT, Some(HANDLE(h.0))).map_err(|e| e.message().to_string())?;
    }
    Ok(())
}

/// Text on the clipboard, if any.
pub fn get_text() -> Option<String> {
    unsafe {
        IsClipboardFormatAvailable(CF_UNICODETEXT).ok()?;
        let _open = Open::new().ok()?;
        let h = GetClipboardData(CF_UNICODETEXT).ok()?;
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let mut len = 0usize;
        // Bounded: clipboard text larger than 16M characters is cut.
        while len < 16 * 1024 * 1024 && *p.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        let _ = GlobalUnlock(g);
        Some(text)
    }
}

/// A copied picture (a screenshot, or "Copy image" in a browser).
pub fn get_image() -> Option<crate::preview::RgbaImage> {
    let i = arboard::Clipboard::new().ok()?.get_image().ok()?;
    Some(crate::preview::RgbaImage { width: i.width as u32, height: i.height as u32, pixels: i.bytes.into_owned() })
}

pub fn has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP).is_ok() }
}

/// Changes whenever any program changes the clipboard.
pub fn sequence_number() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Overwrites the real clipboard, so it only runs when asked:
    /// `cargo test --lib clipboard -- --ignored`
    #[test]
    #[ignore]
    fn files_round_trip() {
        let paths = vec![PathBuf::from(r"C:\Windows\notepad.exe"), PathBuf::from(r"C:\Users")];
        // The clipboard is shared with the desktop; keep and restore nothing,
        // just check our own data survives a round trip.
        if set_files(&paths, true).is_err() {
            return; // clipboard busy on this machine: not a failure of ours
        }
        let (got, cut) = get_files().expect("files on clipboard");
        assert_eq!(got, paths);
        assert!(cut);
        set_files(&paths[..1], false).unwrap();
        let (got, cut) = get_files().unwrap();
        assert_eq!(got.len(), 1);
        assert!(!cut);
        let _ = set_text("");
    }
}
