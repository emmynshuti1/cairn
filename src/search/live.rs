//! Keeps the index current while Cairn runs.
//!
//! On NTFS drives Windows writes every change to a journal (the USN change
//! journal), which can be read without administrator rights. It gives the
//! numbers of changed files; Cairn asks for their present path, size and
//! date. Because the journal remembers changes made while Cairn was closed,
//! starting it catches up in moments. Other drives and systems have no such
//! journal: there, folders are checked by their dates every few minutes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::index;

/// Stops updating when dropped.
pub struct LiveIndex {
    stop: Arc<AtomicBool>,
}

impl Drop for LiveIndex {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub enum Event {
    /// The index was changed.
    Updated,
    /// Too much happened since the last time; this root is being built again.
    Rebuilding(PathBuf),
    Rebuilt,
}

impl LiveIndex {
    pub fn start(db: PathBuf, sink: impl Fn(Event) + Send + 'static) -> LiveIndex {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let _ = std::thread::Builder::new().name("cairn-live-index".into()).spawn(move || {
            crate::platform::shell::background_thread();
            run(&db, &s, &sink);
        });
        LiveIndex { stop }
    }
}

fn nap(stop: &AtomicBool, time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run(db: &Path, stop: &AtomicBool, sink: &dyn Fn(Event)) {
    let mut checked: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        let roots: Vec<PathBuf> = index::roots(db).into_iter().map(|r| r.0).filter(|r| r.is_dir()).collect();
        let (journal, dated): (Vec<PathBuf>, Vec<PathBuf>) = roots.into_iter().partition(|r| position(r).is_some());
        let mut updated = false;
        for volume in volumes(&journal) {
            match catch_up(db, &volume, stop) {
                Ok(n) => updated |= n,
                Err(Lost) => {
                    let here: Vec<PathBuf> = journal.iter().filter(|r| volume_of(r).as_ref() == Some(&volume)).cloned().collect();
                    let Some((_, id, next)) = here.first().and_then(|r| position(r)) else { continue };
                    sink(Event::Rebuilding(here[0].clone()));
                    let reaches = |i: u64, n: i64| i == id && oldest(&here[0]).is_some_and(|o| n >= o);
                    let _ = index::mend(db, &volume, &here, (id, next), &reaches, stop);
                    sink(Event::Rebuilt);
                }
            }
        }
        if checked.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
            checked = Some(Instant::now());
            for r in &dated {
                updated |= index::refresh_by_dates(db, r, stop).unwrap_or(false);
            }
        }
        if updated {
            sink(Event::Updated);
        }
        nap(stop, Duration::from_secs(3));
    }
}

/// The journal doesn't reach back far enough.
#[derive(Debug)]
struct Lost;

fn volume_of(path: &Path) -> Option<String> {
    crate::fs::paths::drive_letter(path).map(|l| format!("{}:", l.to_ascii_uppercase()))
}

fn volumes(roots: &[PathBuf]) -> Vec<String> {
    let mut v: Vec<String> = roots.iter().filter_map(|r| volume_of(r)).collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(not(windows))]
pub fn position(_path: &Path) -> Option<(String, u64, i64)> {
    None
}

#[cfg(not(windows))]
pub fn oldest(_path: &Path) -> Option<i64> {
    None
}

#[cfg(not(windows))]
fn catch_up(_db: &Path, _volume: &str, _stop: &AtomicBool) -> Result<bool, Lost> {
    Ok(false)
}

#[cfg(windows)]
pub use win::{oldest, position};
#[cfg(windows)]
use win::catch_up;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::fs::entry::ATTR_DIRECTORY;
    use crate::fs::paths::wide_str;
    use crate::search::index::{Change, Item};
    use rusqlite::{params, OptionalExtension};
    use std::collections::HashSet;
    use std::time::UNIX_EPOCH;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FileIdType, GetFileInformationByHandle, GetFinalPathNameByHandleW, OpenFileById, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_TRAVERSE, OPEN_EXISTING,
    };
    use windows::Win32::System::Ioctl::{FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, READ_USN_JOURNAL_DATA_V1, USN_JOURNAL_DATA_V0};
    use windows::Win32::System::IO::DeviceIoControl;

    /// How many changed items are looked up and saved at once.
    const PORTION: usize = if cfg!(test) { 1 } else { 20_000 };

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn open_root(volume: &str) -> Option<Handle> {
        let w = wide_str(&format!("{volume}\\"));
        unsafe { CreateFileW(PCWSTR(w.as_ptr()), FILE_TRAVERSE.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None) }.ok().map(Handle)
    }

    fn query(h: &Handle) -> Option<USN_JOURNAL_DATA_V0> {
        let mut j = USN_JOURNAL_DATA_V0::default();
        let mut got = 0u32;
        unsafe { DeviceIoControl(h.0, FSCTL_QUERY_USN_JOURNAL, None, 0, Some(&mut j as *mut _ as *mut _), size_of::<USN_JOURNAL_DATA_V0>() as u32, Some(&mut got), None) }.ok()?;
        Some(j)
    }

    /// (volume, journal id, next entry) for the drive of `path`, if it has a
    /// journal that can be read.
    pub fn position(path: &Path) -> Option<(String, u64, i64)> {
        let volume = volume_of(path)?;
        let j = query(&open_root(&volume)?)?;
        Some((volume, j.UsnJournalID, j.NextUsn))
    }

    /// The first entry the journal of that drive still has.
    pub fn oldest(path: &Path) -> Option<i64> {
        Some(query(&open_root(&volume_of(path)?)?)?.FirstUsn)
    }

    /// The present path and data of a file number; None if it is gone, Err if
    /// it can't be looked at.
    fn resolve(root: &Handle, num: u64) -> Result<Option<(PathBuf, Item)>, ()> {
        let id = FILE_ID_DESCRIPTOR { dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: FileIdType, Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: num as i64 } };
        let h = match unsafe { OpenFileById(root.0, &id, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT) } {
            Ok(h) => Handle(h),
            Err(e) => return if e.code().0 as u32 & 0xFFFF == 5 { Err(()) } else { Ok(None) },
        };
        let mut buf = vec![0u16; 1024];
        let mut n = unsafe { GetFinalPathNameByHandleW(h.0, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        if n > buf.len() {
            buf = vec![0u16; n + 1];
            n = unsafe { GetFinalPathNameByHandleW(h.0, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        }
        if n == 0 || n > buf.len() {
            return Ok(None);
        }
        let text = String::from_utf16_lossy(&buf[..n]);
        let path = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(h.0, &mut i) }.map_err(|_| ())?;
        let is_dir = i.dwFileAttributes & ATTR_DIRECTORY != 0;
        let ticks = (i.ftLastWriteTime.dwHighDateTime as u64) << 32 | i.ftLastWriteTime.dwLowDateTime as u64;
        let item = Item {
            name: crate::fs::entry::display_name(&path),
            is_dir,
            size: if is_dir { 0 } else { (i.nFileSizeHigh as u64) << 32 | i.nFileSizeLow as u64 },
            modified: ticks.checked_sub(116_444_736_000_000_000).map(|t| UNIX_EPOCH + Duration::from_nanos(t.saturating_mul(100))),
            attrs: i.dwFileAttributes,
            num,
        };
        Ok(Some((path, item)))
    }

    /// Reads what changed since last time and applies it. Returns whether
    /// anything did.
    pub fn catch_up(db: &Path, volume: &str, stop: &AtomicBool) -> Result<bool, Lost> {
        let Some(root) = open_root(volume) else { return Ok(false) };
        let Some(j) = query(&root) else { return Ok(false) };
        let Ok(mut conn) = index::open(db) else { return Ok(false) };
        let saved: Option<(i64, i64)> = conn.query_row("SELECT id, next FROM journal WHERE volume = ?1", params![volume], |r| Ok((r.get(0)?, r.get(1)?))).optional().unwrap_or(None);
        let Some((id, mut next)) = saved.filter(|(id, next)| *id == j.UsnJournalID as i64 && *next >= j.FirstUsn) else { return Err(Lost) };
        if next >= j.NextUsn {
            return Ok(false);
        }
        let own = [db.to_path_buf(), db.with_extension("db-wal"), db.with_extension("db-shm"), db.with_extension("db-journal")];
        let mut any = false;
        let mut buf = vec![0u64; 16 * 1024];
        // In portions, each saved with how far it goes: after days without
        // Cairn there is much to do, and it may be closed at any moment.
        let mut more = true;
        while more && next < j.NextUsn && !stop.load(Ordering::Relaxed) {
            // One entry per file however often it changed.
            let mut changed: Vec<u64> = Vec::new();
            let mut seen: HashSet<u64> = HashSet::new();
            while next < j.NextUsn && changed.len() < PORTION && !stop.load(Ordering::Relaxed) {
                let ask = READ_USN_JOURNAL_DATA_V1 { StartUsn: next, ReasonMask: u32::MAX, ReturnOnlyOnClose: 0, Timeout: 0, BytesToWaitFor: 0, UsnJournalID: j.UsnJournalID, MinMajorVersion: 2, MaxMajorVersion: 2 };
                let mut got = 0u32;
                let size = buf.len() * 8;
                let r = unsafe { DeviceIoControl(root.0, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, Some(&ask as *const _ as *const _), size_of::<READ_USN_JOURNAL_DATA_V1>() as u32, Some(buf.as_mut_ptr() as *mut _), size as u32, Some(&mut got), None) };
                if r.is_err() {
                    return Err(Lost); // the place was overwritten meanwhile
                }
                let b = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, got as usize) };
                let after = if b.len() < 8 { next } else { i64::from_le_bytes(b[..8].try_into().unwrap()) };
                if after <= next {
                    more = false; // nothing to be had just now
                    break;
                }
                for num in numbers(&b[8..]) {
                    if seen.insert(num) {
                        changed.push(num);
                    }
                }
                next = after;
            }
            // Folders first, so that new files find theirs. A folder that
            // comes in a later portion brings everything in it along.
            let mut changes: Vec<Change> = changed
                .into_iter()
                .filter_map(|num| match resolve(&root, num) {
                    Ok(Some((path, item))) => Some(Change::Here { path, item }),
                    Ok(None) => Some(Change::Gone(num)),
                    Err(()) => None,
                })
                .collect();
            changes.sort_by_key(|c| match c {
                Change::Gone(_) => 0,
                Change::Here { path, item } if item.is_dir => path.components().count(),
                Change::Here { .. } => usize::MAX,
            });
            changes.retain(|c| !matches!(c, Change::Here { path, .. } if own.contains(path)));
            if !changes.is_empty() && index::apply(&mut conn, &changes).is_err() {
                return Ok(any); // tried again next time
            }
            any |= !changes.is_empty();
            let _ = conn.execute("UPDATE journal SET next = ?1 WHERE volume = ?2 AND id = ?3", params![next, volume, id]);
        }
        Ok(any)
    }

    /// File numbers in a buffer of USN_RECORD_V2 entries.
    pub fn numbers(b: &[u8]) -> Vec<u64> {
        let mut v = Vec::new();
        let mut at = 0usize;
        while at + 60 <= b.len() {
            let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
            if len < 60 || at + len > b.len() {
                break;
            }
            if u16::from_le_bytes(b[at + 4..at + 6].try_into().unwrap()) == 2 {
                v.push(u64::from_le_bytes(b[at + 8..at + 16].try_into().unwrap()));
            }
            at += len;
        }
        v
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::search::query::parse;
        use std::time::SystemTime;

        #[test]
        fn damaged_buffers_are_safe() {
            let mut r = vec![0u8; 64];
            r[0] = 64;
            r[4] = 2;
            r[8] = 42;
            assert_eq!(numbers(&r), [42]);
            assert!(numbers(&r[..40]).is_empty());
            r[0] = 200;
            assert!(numbers(&r).is_empty());
        }

        /// Real changes on this drive show up through its journal, without
        /// administrator rights.
        #[test]
        fn follows_real_changes() {
            let base = std::env::temp_dir().join(format!("cairn-live-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("root").join("sub")).unwrap();
            let base = crate::fs::recycle::long_path(&base);
            let (root, db) = (base.join("root"), base.join("index.db"));
            let Some((volume, ..)) = position(&root) else {
                println!("this drive has no journal; skipped");
                return;
            };
            let no = AtomicBool::new(false);
            std::fs::write(root.join("before.txt"), b"1").unwrap();
            index::rebuild(&db, &root, &no, &|_| {}).unwrap();
            std::fs::write(root.join("sub").join("created.txt"), vec![1u8; 4000]).unwrap();
            std::fs::rename(root.join("before.txt"), root.join("after.txt")).unwrap();
            std::fs::create_dir(root.join("dir")).unwrap();
            std::fs::write(root.join("dir").join("inner.txt"), b"1").unwrap();
            assert!(catch_up(&db, &volume, &no).unwrap());
            let find = |q: &str| index::search(&db, &parse(q, SystemTime::now()).unwrap(), None, 100, &no).unwrap().into_iter().map(|e| e.path).collect::<Vec<_>>();
            assert_eq!(find("created size:>3kb"), [root.join("sub").join("created.txt")]);
            assert_eq!(find("after"), [root.join("after.txt")]);
            assert!(find("before").is_empty());
            assert_eq!(find("inner"), [root.join("dir").join("inner.txt")]);
            std::fs::remove_dir_all(root.join("dir")).unwrap();
            catch_up(&db, &volume, &no).unwrap();
            assert!(find("inner").is_empty() && find("dir").is_empty());
            // A journal that was started over can't be continued.
            index::open(&db).unwrap().execute("UPDATE journal SET id = id + 1", []).unwrap();
            assert!(catch_up(&db, &volume, &no).is_err());
            // Nor one that has forgotten the place. Built again, it goes on
            // from now, not from there.
            let set = |next: i64| index::open(&db).unwrap().execute("UPDATE journal SET id = id - 1, next = ?1", params![next]).unwrap();
            if oldest(&root).unwrap() > 0 {
                set(oldest(&root).unwrap() - 1);
                assert!(catch_up(&db, &volume, &no).is_err());
                index::rebuild(&db, &root, &no, &|_| {}).unwrap();
                assert!(catch_up(&db, &volume, &no).is_ok());
            }
            std::fs::remove_dir_all(&base).unwrap();
        }
    }
}
