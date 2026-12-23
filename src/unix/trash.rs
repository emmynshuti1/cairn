//! The Trash on macOS and Linux. Linux uses the FreeDesktop layout, so items
//! show up in (and can be restored from) every other file manager. macOS
//! keeps files in ~/.Trash; the original location is noted in Cairn's data
//! folder because the system offers no way to read its own note.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::shell::home;
use crate::fs::paths;
use crate::fs::recycle::RecycledItem;

fn dirs() -> (PathBuf, PathBuf) {
    if cfg!(target_os = "macos") {
        (home().join(".Trash"), home().join("Library/Application Support/Cairn/trash"))
    } else {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".local/share"));
        (data.join("Trash/files"), data.join("Trash/info"))
    }
}

/// Items on the home volume go to the Trash. Elsewhere moving them there
/// would mean copying, so deleting asks for permission instead.
pub fn has_trash(path: &Path) -> bool {
    paths::same_volume(path, &home())
}

fn encode(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().iter().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(b) { (*b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn decode(s: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    std::ffi::OsString::from_vec(out).into()
}

pub fn send(items: &[PathBuf]) -> Result<(), String> {
    if crate::dry::held(format!("recycle {} items", items.len())) {
        return Ok(());
    }
    let (files, info) = dirs();
    for d in [&files, &info] {
        std::fs::create_dir_all(d).map_err(|e| format!("The Trash can't be used: {e}"))?;
    }
    let now = crate::util::to_local(SystemTime::now());
    let date = now.map(|l| format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", l.year, l.month, l.day, l.hour, l.minute, l.second)).unwrap_or_default();
    for p in items {
        let name = crate::fs::entry::display_name(p);
        let mut n = 1;
        // Creating the note first reserves the name.
        let (target, note) = loop {
            let candidate = if n == 1 {
                name.clone()
            } else {
                let (stem, ext) = paths::split_name(&name, p.is_dir());
                format!("{stem} {n}{ext}")
            };
            let note = info.join(format!("{candidate}.trashinfo"));
            let target = files.join(&candidate);
            let text = format!("[Trash Info]\nPath={}\nDeletionDate={date}\n", encode(p));
            let free = !paths::exists_no_follow(&target);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&note) {
                Ok(mut f) if free => {
                    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string())?;
                    break (target, note);
                }
                Ok(_) => {
                    let _ = std::fs::remove_file(&note);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
            n += 1;
        };
        if let Err(e) = std::fs::rename(p, &target) {
            let _ = std::fs::remove_file(&note);
            return Err(format!("\"{name}\" couldn't be moved to the Trash: {e}"));
        }
    }
    Ok(())
}

fn parse_date(s: &str) -> Option<SystemTime> {
    let n: Vec<u16> = s.trim().split(['-', 'T', ':']).filter_map(|p| p.parse().ok()).collect();
    let [y, mo, d, h, mi, se] = n[..] else { return None };
    crate::util::from_local(y, mo, d, h, mi, se)
}

pub fn list() -> Vec<RecycledItem> {
    let (files, info) = dirs();
    let mut out = Vec::new();
    for f in std::fs::read_dir(&files).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let info_file = info.join(format!("{name}.trashinfo"));
        let note = std::fs::read_to_string(&info_file).unwrap_or_default();
        let field = |k: &str| note.lines().find_map(|l| l.strip_prefix(k));
        let md = f.metadata().ok();
        // Items put there by the Finder have no note: offer the desktop.
        let original = field("Path=").map(decode).unwrap_or_else(|| home().join("Desktop").join(&name));
        let deleted = field("DeletionDate=").and_then(parse_date).or_else(|| md.as_ref().and_then(|m| m.modified().ok())).unwrap_or(UNIX_EPOCH);
        out.push(RecycledItem { original, deleted, size: md.map(|m| if m.is_dir() { 0 } else { m.len() }).unwrap_or(0), info_file, data_file: f.path() });
    }
    out.sort_by(|a, b| b.deleted.cmp(&a.deleted));
    out
}

pub fn empty() -> Result<(), String> {
    if crate::dry::held("empty the Trash") {
        return Ok(());
    }
    for i in list() {
        crate::fs::jobs::delete_permanently(&i.data_file).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&i.info_file);
    }
    Ok(())
}

/// Dates are stored in whole seconds.
pub const CLOCK_TOLERANCE: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_survive_encoding() {
        let p = Path::new("/home/a/My file é 100%.txt");
        assert_eq!(decode(&encode(p)), p);
    }
}
