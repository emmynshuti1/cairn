//! Clipboard on macOS and Linux (text and file lists).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// Kept open: on Linux the program that copied has to serve the data.
static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
/// Files that were cut in Cairn; the system formats can't express that.
static CUT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static SEQUENCE: AtomicU32 = AtomicU32::new(1);

pub fn set_owner_window(_handle: isize) {}

pub fn owner_window() -> isize {
    0
}

fn with<R>(f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>) -> Result<R, String> {
    let mut g = CLIPBOARD.lock().map_err(|_| "The clipboard is busy.")?;
    if g.is_none() {
        *g = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    f(g.as_mut().expect("just set")).map_err(|e| e.to_string())
}

pub fn set_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    if crate::dry::held(format!("clipboard {} files", paths.len())) {
        return Ok(());
    }
    let list: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
    with(|c| c.set().file_list(&list))?;
    if let Ok(mut g) = CUT.lock() {
        *g = if cut { paths.to_vec() } else { vec![] };
    }
    SEQUENCE.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// The copied files and whether they were cut.
pub fn get_files() -> Option<(Vec<PathBuf>, bool)> {
    let files = with(|c| c.get().file_list()).ok().filter(|f| !f.is_empty())?;
    let cut = CUT.lock().map(|g| *g == files).unwrap_or(false);
    Some((files, cut))
}

pub fn set_text(text: &str) -> Result<(), String> {
    if crate::dry::held(format!("clipboard {text}")) {
        return Ok(());
    }
    with(|c| c.set_text(text.to_string()))?;
    SEQUENCE.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

pub fn get_text() -> Option<String> {
    with(|c| c.get_text()).ok()
}

/// A copied picture (a screenshot, or "Copy image" in a browser).
pub fn get_image() -> Option<crate::preview::RgbaImage> {
    let i = arboard::Clipboard::new().ok()?.get_image().ok()?;
    Some(crate::preview::RgbaImage { width: i.width as u32, height: i.height as u32, pixels: i.bytes.into_owned() })
}

pub fn has_files() -> bool {
    get_files().is_some()
}

pub fn sequence_number() -> u32 {
    SEQUENCE.load(Ordering::SeqCst)
}
