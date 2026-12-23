//! Recycle Bin: send items to it, and restore them for undo.
//!
//! Sending uses SHFileOperationW with FOF_ALLOWUNDO. Restoring reads the
//! `$I` metadata records Windows keeps in `<drive>\$Recycle.Bin\<SID>\` to
//! find the `$R` data file that belongs to an original path, then moves it
//! back — the same thing Explorer's "Restore" does.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::paths;

/// Whether deleting on this path's drive goes to a Recycle Bin. Removable and
/// network drives have none: deleting there is permanent, so callers must
/// ask for explicit confirmation instead of silently destroying data.
#[cfg(windows)]
pub fn has_recycle_bin(path: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::core::PCWSTR;
    let Some(root) = paths::drive_root(path) else { return false };
    let wide = paths::wide_str(&root.to_string_lossy());
    let t = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
    t == 3 // DRIVE_FIXED
}

/// SHFileOperation has error codes of its own besides the usual ones.
#[cfg(windows)]
fn describe_shell_error(code: i32) -> String {
    match code {
        0x78 | 0x05 => "access denied".into(),
        0x7C | 0x02 | 0x03 => "not found".into(),
        0x79 | 0xCE => "path too long".into(),
        0x20 | 0x21 => "in use by another program".into(),
        0x75 | 0x4C7 => "cancelled".into(),
        0x70 => "disk full".into(),
        _ => format!("the Recycle Bin reported error {code:#x}"),
    }
}

/// Sends the given items to the Recycle Bin in one shell operation.
/// Returns Err with a message if the shell reports failure or aborts.
#[cfg(windows)]
pub fn send_to_recycle_bin(items: &[PathBuf]) -> Result<(), String> {
    if crate::dry::held(format!("recycle {} items", items.len())) {
        return Ok(());
    }
    use windows::Win32::UI::Shell::{SHFileOperationW, SHFILEOPSTRUCTW};
    use windows::core::PCWSTR;
    let _held: Vec<_> = items.iter().map(|p| super::watcher::hold(p)).collect();
    if items.is_empty() {
        return Ok(());
    }
    // Long paths go through IFileOperation one by one.
    let (long, short): (Vec<&PathBuf>, Vec<&PathBuf>) = items.iter().partition(|p| p.as_os_str().len() >= 259);
    for p in &long {
        recycle_long_path(p)?;
    }
    let items: Vec<PathBuf> = short.into_iter().cloned().collect();
    if items.is_empty() {
        return Ok(());
    }
    let items = &items[..];
    // Double-NUL-terminated list of NUL-separated paths.
    let mut from: Vec<u16> = Vec::new();
    for p in items {
        use std::os::windows::ffi::OsStrExt;
        from.extend(p.as_os_str().encode_wide());
        from.push(0);
    }
    from.push(0);
    const FO_DELETE: u32 = 3;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR::null(),
        // WANTNUKEWARNING makes the shell ask before deleting permanently if
        // this drive's Recycle Bin is disabled or full — never silent loss.
        fFlags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING,
        ..Default::default()
    };
    let mut r = unsafe { SHFileOperationW(&mut op) };
    // A folder that is being read at this moment is held: tried again, as
    // long as nothing has been moved yet.
    for ms in [80, 200, 400] {
        let again = r != 0 && !op.fAnyOperationsAborted.as_bool() && items.iter().any(|p| p.is_dir()) && items.iter().all(|p| paths::exists_no_follow(p) && !p.parent().is_some_and(super::blocked::blocks));
        if !again {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(ms));
        r = unsafe { SHFileOperationW(&mut op) };
    }
    if r != 0 {
        return Err(describe_shell_error(r));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err("The operation was cancelled.".into());
    }
    Ok(())
}

/// macOS and Linux: the desktop's Trash (see `platform::trash`).
#[cfg(not(windows))]
mod unix {
    use super::*;
    use crate::platform::trash;

    pub fn has_recycle_bin(path: &Path) -> bool {
        trash::has_trash(path)
    }
    pub fn send_to_recycle_bin(items: &[PathBuf]) -> Result<(), String> {
        trash::send(items)
    }
    pub fn list_recycled(_path: &Path) -> Vec<RecycledItem> {
        trash::list()
    }
    pub fn list_all() -> Vec<RecycledItem> {
        trash::list()
    }
    pub fn empty_all() -> Result<(), String> {
        trash::empty()
    }
    /// Only Windows has short names.
    pub fn long_path(path: &Path) -> PathBuf {
        path.to_path_buf()
    }
}
#[cfg(not(windows))]
pub use unix::*;

/// One record from a `$I` file.
#[derive(Debug, Clone)]
pub struct RecycledItem {
    pub original: PathBuf,
    pub deleted: SystemTime,
    pub size: u64,
    pub info_file: PathBuf,
    pub data_file: PathBuf,
}

fn filetime_to_system(ft: i64) -> SystemTime {
    // 100-ns ticks since 1601-01-01 UTC.
    let unix_ticks = ft - 116_444_736_000_000_000;
    if unix_ticks <= 0 {
        return UNIX_EPOCH;
    }
    UNIX_EPOCH + Duration::from_nanos(unix_ticks as u64 * 100)
}

/// Parses the contents of a `$I` file (format version 1 or 2).
pub fn parse_info_record(bytes: &[u8]) -> Option<(PathBuf, SystemTime, u64)> {
    if bytes.len() < 28 {
        return None;
    }
    let version = i64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let size = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let time = i64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let name_units: Vec<u16> = match version {
        1 => bytes[24..bytes.len().min(24 + 520)].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect(),
        2 => {
            let len = u32::from_le_bytes(bytes[24..28].try_into().ok()?) as usize;
            let end = (28 + len * 2).min(bytes.len());
            bytes[28..end].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
        }
        _ => return None,
    };
    let end = name_units.iter().position(|&u| u == 0).unwrap_or(name_units.len());
    let name = String::from_utf16_lossy(&name_units[..end]);
    if name.is_empty() {
        return None;
    }
    Some((PathBuf::from(name), filetime_to_system(time), size))
}

/// Lists recycled items on the drive of `path` that the current user can read.
#[cfg(windows)]
pub fn list_recycled(path: &Path) -> Vec<RecycledItem> {
    let mut out = Vec::new();
    let Some(root) = paths::drive_root(path) else { return out };
    let bin = root.join("$Recycle.Bin");
    let Ok(sids) = std::fs::read_dir(&bin) else { return out };
    for sid in sids.flatten() {
        let Ok(files) = std::fs::read_dir(sid.path()) else { continue };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !name.starts_with("$I") {
                continue;
            }
            let Ok(bytes) = std::fs::read(f.path()) else { continue };
            if let Some((original, deleted, size)) = parse_info_record(&bytes) {
                let data_file = sid.path().join(format!("$R{}", &name[2..]));
                out.push(RecycledItem { original, deleted, size, info_file: f.path(), data_file });
            }
        }
    }
    out
}

/// Recycled items on every fixed drive, newest first.
#[cfg(windows)]
pub fn list_all() -> Vec<RecycledItem> {
    let mut out = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", letter as char));
        if has_recycle_bin(&root) {
            out.extend(list_recycled(&root).into_iter().filter(|i| paths::exists_no_follow(&i.data_file)));
        }
    }
    out.sort_by(|a, b| b.deleted.cmp(&a.deleted));
    out
}

/// Restores one item. If something now occupies the original path, the
/// item comes back as "name (2)" instead of overwriting it. Returns the
/// path it was restored to.
pub fn restore_item(item: &RecycledItem) -> Result<PathBuf, String> {
    if crate::dry::held("restore") {
        return Err("held".into());
    }
    let target = if paths::exists_no_follow(&item.original) {
        let parent = item.original.parent().unwrap_or(Path::new("")).to_path_buf();
        paths::unique_target(&parent, &super::entry::display_name(&item.original), item.data_file.is_dir())
    } else {
        item.original.clone()
    };
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(paths::to_long(parent)).map_err(|e| format!("Couldn't recreate the original folder: {e}"))?;
    }
    std::fs::rename(&item.data_file, paths::to_long(&target)).map_err(|e| format!("Couldn't restore \"{}\": {e}", super::entry::display_name(&item.original)))?;
    let _ = std::fs::remove_file(&item.info_file);
    Ok(target)
}

/// Deletes one recycled item for good (cannot be undone).
pub fn delete_item(item: &RecycledItem) -> Result<(), String> {
    if crate::dry::held("delete for good") {
        return Err("held".into());
    }
    super::jobs::delete_permanently(&item.data_file).map_err(|e| super::listing::short_error(&e))?;
    let _ = std::fs::remove_file(&item.info_file);
    Ok(())
}

/// Empties the Recycle Bin on all drives (cannot be undone).
#[cfg(windows)]
pub fn empty_all() -> Result<(), String> {
    if crate::dry::held("empty the Recycle Bin") {
        return Ok(());
    }
    use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
    use windows::core::PCWSTR;
    const SHERB_NOCONFIRMATION: u32 = 1;
    const SHERB_NOPROGRESSUI: u32 = 2;
    const SHERB_NOSOUND: u32 = 4;
    unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) }.map_err(|e| e.message().to_string())
}

/// Recycles a single item through IFileOperation, which (unlike
/// SHFileOperation) accepts paths longer than 260 characters.
#[cfg(windows)]
pub fn recycle_long_path(path: &Path) -> Result<(), String> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::Shell::{FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FILEOPERATION_FLAGS};
    use windows::core::PCWSTR;
    // The shell parses plain long paths (with long-path support enabled);
    // otherwise fall back to the volume's 8.3 short name for the same item.
    let plain = paths::wide_str(&path.to_string_lossy());
    let short = short_path(path);
    unsafe {
        let item: IShellItem = match SHCreateItemFromParsingName(PCWSTR(plain.as_ptr()), None) {
            Ok(i) => i,
            Err(first) => match &short {
                Some(sp) => {
                    let w = paths::wide_str(&sp.to_string_lossy());
                    SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).map_err(|e| e.message().to_string())?
                }
                None => return Err(first.message().to_string()),
            },
        };
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(|e| e.message().to_string())?;
        let flags = FOF_ALLOWUNDO.0 as u32 | FOF_NOCONFIRMATION.0 as u32 | FOF_SILENT.0 as u32 | FOF_NOERRORUI.0 as u32 | FOFX_RECYCLEONDELETE.0 as u32;
        op.SetOperationFlags(FILEOPERATION_FLAGS(flags)).map_err(|e| e.message().to_string())?;
        op.DeleteItem(&item, None).map_err(|e| e.message().to_string())?;
        op.PerformOperations().map_err(|e| e.message().to_string())?;
        if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
            return Err("The operation was cancelled.".into());
        }
    }
    if paths::exists_no_follow(path) { Err("The item couldn't be moved to the Recycle Bin.".into()) } else { Ok(()) }
}

/// Whether a recorded original path and `original` are the same item. Either
/// may use 8.3 short names: the Recycle Bin usually records the full name of
/// an item recycled through its short one.
fn same_original(recorded: &Path, original: &Path) -> bool {
    if paths::eq_ignore_case(recorded, original) {
        return true;
    }
    let (Some(rp), Some(op), Some(rn), Some(on)) = (recorded.parent(), original.parent(), recorded.file_name(), original.file_name()) else { return false };
    let (r, o) = (rn.to_string_lossy(), on.to_string_lossy());
    let same_name = paths::eq_ignore_case(Path::new(rn), Path::new(on)) || (cfg!(windows) && (is_short_name_of(&r, &o) || is_short_name_of(&o, &r)));
    same_name && (paths::eq_ignore_case(rp, op) || paths::eq_ignore_case(&long_path(rp), &long_path(op)))
}

/// Whether `short` (such as `QUARTE~1.DOC`) is a name Windows could have made
/// for `long`. A "~" alone proves nothing: `~$report.docx` is an ordinary name.
fn is_short_name_of(short: &str, long: &str) -> bool {
    let split = |n: &str| n.rsplit_once('.').map_or((n.to_uppercase(), String::new()), |(b, e)| (b.to_uppercase(), e.to_uppercase()));
    let clean = |t: &str| -> String { t.chars().filter(|c| !matches!(c, ' ' | '.')).map(|c| if "+,;=[]".contains(c) { '_' } else { c }).collect() };
    let (short_base, short_ext) = split(short);
    let (long_base, long_ext) = split(long);
    let Some((stem, number)) = short_base.split_once('~') else { return false };
    if stem.is_empty() || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) || short_base.chars().count() > 8 {
        return false;
    }
    let (base, ext) = (clean(&long_base), clean(&long_ext));
    if base == long_base && ext == long_ext && base.chars().count() <= 8 && ext.chars().count() <= 3 {
        return false; // Short enough already, so Windows makes no other name.
    }
    // Either the first letters, or one or two letters and a four-digit hash.
    let stem: Vec<char> = stem.chars().collect();
    let hashed = matches!(stem.len(), 5 | 6) && stem[stem.len() - 4..].iter().all(|c| c.is_ascii_hexdigit());
    let starts = |n: usize| base.starts_with(&stem[..n].iter().collect::<String>());
    ext.chars().take(3).eq(short_ext.chars()) && (starts(stem.len()) || (hashed && starts(stem.len() - 4)))
}

/// The 8.3 short form of an existing path, if the volume has short names.
#[cfg(windows)]
pub fn short_path(path: &Path) -> Option<PathBuf> {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    path_form(path, |p, buf| unsafe { GetShortPathNameW(p, Some(buf)) })
}

/// The path with every short name in it written out in full. Parts that no
/// longer exist are kept as they are.
#[cfg(windows)]
pub fn long_path(path: &Path) -> PathBuf {
    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    if !path.to_string_lossy().contains('~') {
        return path.to_path_buf();
    }
    for folder in path.ancestors() {
        if let Some(full) = path_form(folder, |p, buf| unsafe { GetLongPathNameW(p, Some(buf)) }) {
            return match path.strip_prefix(folder) {
                Ok(rest) if !rest.as_os_str().is_empty() => full.join(rest),
                _ => full,
            };
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn path_form(path: &Path, convert: impl Fn(windows::core::PCWSTR, &mut [u16]) -> u32) -> Option<PathBuf> {
    let wide = paths::wide(path);
    let mut buf = vec![0u16; 32_768];
    let n = convert(windows::core::PCWSTR(wide.as_ptr()), &mut buf) as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..n]);
    Some(PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s)))
}

/// Restores the most recent recycled copy of `original` that was deleted no
/// earlier than `not_before` (minus a small clock tolerance).
pub fn restore(original: &Path, not_before: SystemTime) -> Result<(), String> {
    if paths::exists_no_follow(original) {
        return Err(format!("Something already exists at \"{}\".", original.display()));
    }
    let threshold = not_before.checked_sub(Duration::from_secs(10)).unwrap_or(UNIX_EPOCH);
    let candidate = list_recycled(original)
        .into_iter()
        .filter(|i| same_original(&i.original, original) && i.deleted >= threshold && paths::exists_no_follow(&i.data_file))
        // The very same name wins over one that is only a possible short form.
        .max_by_key(|i| (i.original.file_name().map(|n| n.to_ascii_lowercase()) == original.file_name().map(|n| n.to_ascii_lowercase()), i.deleted))
        .ok_or_else(|| format!("\"{}\" is no longer in the Recycle Bin.", super::entry::display_name(original)))?;
    if let Some(parent) = original.parent() {
        std::fs::create_dir_all(paths::to_long(parent)).map_err(|e| format!("Couldn't recreate the original folder: {e}"))?;
    }
    std::fs::rename(&candidate.data_file, original).map_err(|e| format!("Couldn't restore \"{}\": {e}", original.display()))?;
    let _ = std::fs::remove_file(&candidate.info_file);
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn v2_record(path: &str, size: u64, ft: i64) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&2i64.to_le_bytes());
        b.extend_from_slice(&size.to_le_bytes());
        b.extend_from_slice(&ft.to_le_bytes());
        let units: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        b.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b
    }

    #[test]
    fn parses_v2_records() {
        let ft = 116_444_736_000_000_000i64 + 1_700_000_000i64 * 10_000_000;
        let rec = v2_record(r"C:\Users\Ada\notes.txt", 1234, ft);
        let (p, t, s) = parse_info_record(&rec).unwrap();
        assert_eq!(p, PathBuf::from(r"C:\Users\Ada\notes.txt"));
        assert_eq!(s, 1234);
        assert_eq!(t, UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    }

    /// A path longer than MAX_PATH still goes to the Recycle Bin.
    #[test]
    fn recycles_long_paths() {
        let base = std::env::temp_dir().join(format!("cairn-long-{}", std::process::id()));
        if !has_recycle_bin(&base) {
            return;
        }
        let mut dir = base.clone();
        while dir.as_os_str().len() < 280 {
            dir = dir.join("a-rather-long-folder-name-for-testing");
        }
        std::fs::create_dir_all(paths::to_long(&dir)).unwrap();
        let f = dir.join("deep.txt");
        std::fs::write(paths::to_long(&f), b"x").unwrap();
        assert!(f.as_os_str().len() > 260);
        crate::platform::thumbs::com_init(true);
        send_to_recycle_bin(&[f.clone()]).expect("recycle long path");
        assert!(!paths::exists_no_follow(&paths::to_long(&f)));
        // Leave nothing behind in the user's Recycle Bin.
        for item in list_all().into_iter().filter(|i| i.original.to_string_lossy().contains(&format!("cairn-long-{}", std::process::id()))) {
            let _ = delete_item(&item);
        }
        let _ = std::fs::remove_dir_all(paths::to_long(&base));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_info_record(&[0u8; 10]).is_none());
        let mut bad = v2_record("x", 1, 0);
        bad[0] = 9;
        assert!(parse_info_record(&bad).is_none());
    }

    /// Real round trip through the Windows Recycle Bin, on the temp folder's
    /// drive (normally C:). Skipped where that drive has no Recycle Bin.
    #[test]
    fn recycle_and_restore_round_trip() {
        let dir = std::env::temp_dir().join(format!("cairn-recycle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        if !has_recycle_bin(&dir) {
            return;
        }
        let file = dir.join("restore-me.txt");
        std::fs::write(&file, b"precious").unwrap();
        let before = SystemTime::now();
        send_to_recycle_bin(&[file.clone()]).unwrap();
        assert!(!file.exists());
        restore(&file, before).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"precious");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder opened by its 8.3 short name (as in `%TEMP%` when the user
    /// name is long): the Recycle Bin records the full name instead.
    #[test]
    fn restores_into_a_folder_opened_by_its_short_name() {
        let dir = std::env::temp_dir().join(format!("cairn recycle with a long name {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let short = short_path(&dir).filter(|s| !paths::eq_ignore_case(s, &dir));
        if let (true, Some(short)) = (has_recycle_bin(&dir), short) {
            for (recycled_as, restored_as) in [(&short, &short), (&short, &dir), (&dir, &short)] {
                std::fs::write(dir.join("keep me safe.txt"), b"precious").unwrap();
                let before = SystemTime::now();
                send_to_recycle_bin(&[recycled_as.join("keep me safe.txt")]).unwrap();
                restore(&restored_as.join("keep me safe.txt"), before).unwrap();
                assert_eq!(std::fs::read(dir.join("keep me safe.txt")).unwrap(), b"precious");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Office's lock files contain a "~" like short names do, and must never
    /// come back under another file's name.
    #[test]
    fn a_tilde_in_a_name_matches_only_that_file() {
        let d = Path::new(r"C:\nonexistent-cairn");
        let same = |recorded: &str, original: &str| same_original(&d.join(recorded), &d.join(original));
        assert!(same("Report.docx", "report.DOCX"));
        assert!(!same("~$report.docx", "report.docx"));
        assert!(!same("notes~old.txt", "photo.txt"));
        assert!(!same("PHOTOS~1.TXT", "quarterly report.txt"));
        assert!(!same("QUARTE~1.TXT", "quarterly report.docx"));
        assert!(same("QUARTE~1.DOC", "quarterly report.docx"));
        assert!(same("QU3F2A~1.DOC", "quarterly report.docx"));
        assert!(!same("PHOTO~1.TXT", "photo.txt"));
        assert!(!same("QUARTE~1", "quarterly report.docx"));
    }
}
