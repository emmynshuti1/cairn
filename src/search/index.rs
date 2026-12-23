//! Optional filename index in SQLite (separate `index.db` file), for folders
//! and whole drives the user chose. It holds names, sizes, dates and file
//! numbers; [`super::live`] keeps it current.
//!
//! Every folder path is stored once (`dirs`) and items refer to it, so an
//! index of millions of files stays small enough to scan quickly. Queries
//! scan the names and then apply the full Rust matcher.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};

use super::query::Query;
use super::walker::skip_dir;
use crate::fs::entry::{classify, Category, Entry, ATTR_REPARSE};

/// Raised when an index has to be built again to be useful.
const FORMAT: i64 = 4;

pub(super) fn open(db: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(db)?;
    c.busy_timeout(Duration::from_secs(20))?;
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA journal_size_limit=16000000;")?;
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != FORMAT {
        // Older indexes have no sizes, dates or file numbers.
        c.execute_batch(&format!("DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS items; DROP TABLE IF EXISTS dirs; DROP TABLE IF EXISTS roots; DROP TABLE IF EXISTS journal; PRAGMA user_version={FORMAT};"))?;
    }
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS dirs(id INTEGER PRIMARY KEY, root TEXT NOT NULL, path TEXT NOT NULL, num INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS items(
            dir INTEGER NOT NULL,
            name TEXT NOT NULL,
            lower TEXT,
            size INTEGER NOT NULL,
            modified INTEGER,
            attrs INTEGER NOT NULL,
            is_dir INTEGER NOT NULL,
            num INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS roots(path TEXT PRIMARY KEY, built INTEGER, count INTEGER);
         CREATE TABLE IF NOT EXISTS journal(volume TEXT PRIMARY KEY, id INTEGER NOT NULL, next INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS mending(volume TEXT PRIMARY KEY, id INTEGER NOT NULL, next INTEGER NOT NULL, root TEXT NOT NULL, dir INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS dirs_path ON dirs(path);
         CREATE INDEX IF NOT EXISTS dirs_num ON dirs(num);
         CREATE INDEX IF NOT EXISTS items_dir ON items(dir);
         CREATE INDEX IF NOT EXISTS items_num ON items(num);",
    )?;
    Ok(c)
}

/// SQLite's LIKE ignores case for ASCII letters only; other names carry a
/// lower-cased copy.
fn lower_copy(name: &str) -> Option<String> {
    if name.is_ascii() { None } else { Some(name.to_lowercase()) }
}

fn to_ms(t: Option<SystemTime>) -> Option<i64> {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64)
}

fn from_ms(v: Option<i64>) -> Option<SystemTime> {
    v.map(|ms| UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64))
}

/// Forgets everything stored for `root`.
fn clear_root(c: &Connection, root: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM items WHERE dir IN (SELECT id FROM dirs WHERE root = ?1)", params![root])?;
    c.execute("DELETE FROM dirs WHERE root = ?1", params![root])?;
    Ok(())
}

/// Returns freed space to the disk when a lot of the file is unused.
fn tidy(c: &Connection) {
    let n = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    if n("PRAGMA freelist_count") * 4 > n("PRAGMA page_count") {
        let _ = c.execute_batch("VACUUM");
    }
    let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
}

const INSERT_DIR: &str = "INSERT INTO dirs(root, path, num) VALUES (?1, ?2, ?3)";
const INSERT_ITEM: &str = "INSERT INTO items(dir, name, lower, size, modified, attrs, is_dir, num) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

/// One item of a folder, as the index stores it.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub attrs: u32,
    /// The file system's number for it (NTFS file reference, inode).
    pub num: u64,
}

impl Item {
    /// Folders to look into; links lead elsewhere or in circles.
    fn descend(&self) -> bool {
        self.is_dir && self.attrs & ATTR_REPARSE == 0 && !skip_dir(&self.name)
    }
}

/// Lists a folder: its own number and its items. One call returns hundreds of
/// items with everything the index needs, without opening the files.
#[cfg(windows)]
pub fn list_dir(dir: &Path) -> Option<(u64, Vec<Item>)> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let w = crate::fs::paths::wide(dir);
    let h = unsafe { CreateFileW(PCWSTR(w.as_ptr()), FILE_LIST_DIRECTORY.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None) }.ok()?;
    let mut out = Vec::new();
    let mut own = 0u64;
    let mut buf = vec![0u64; 8192]; // 64 KB, aligned for the records
    unsafe {
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        if GetFileInformationByHandle(h, &mut i).is_ok() {
            own = (i.nFileIndexHigh as u64) << 32 | i.nFileIndexLow as u64;
        }
        let bytes = buf.len() * 8;
        let mut class = FileIdBothDirectoryRestartInfo;
        while GetFileInformationByHandleEx(h, class, buf.as_mut_ptr() as *mut _, bytes as u32).is_ok() {
            class = FileIdBothDirectoryInfo;
            let b = std::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes);
            let mut at = 0usize;
            while at + 104 <= bytes {
                // FILE_ID_BOTH_DIR_INFO
                let u32at = |o: usize| u32::from_le_bytes(b[at + o..at + o + 4].try_into().unwrap());
                let u64at = |o: usize| u64::from_le_bytes(b[at + o..at + o + 8].try_into().unwrap());
                let name_len = u32at(60) as usize;
                let Some(raw) = b.get(at + 104..at + 104 + name_len) else { break };
                let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let name = String::from_utf16_lossy(&units);
                if name != "." && name != ".." {
                    let attrs = u32at(56);
                    let is_dir = attrs & crate::fs::entry::ATTR_DIRECTORY != 0;
                    let ticks = u64at(24); // last write time
                    out.push(Item { name, is_dir, size: if is_dir { 0 } else { u64at(40) }, modified: ticks.checked_sub(116_444_736_000_000_000).map(|t| UNIX_EPOCH + Duration::from_nanos(t.saturating_mul(100))), attrs, num: u64at(96) });
                }
                let next = u32at(0) as usize;
                if next == 0 {
                    break;
                }
                at += next;
            }
        }
        let _ = CloseHandle(h);
    }
    Some((own, out))
}

#[cfg(not(windows))]
pub fn list_dir(dir: &Path) -> Option<(u64, Vec<Item>)> {
    use std::os::unix::fs::MetadataExt;
    let own = std::fs::metadata(dir).ok()?.ino();
    let items = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            let name = e.file_name().to_string_lossy().into_owned();
            let mut attrs = crate::fs::entry::attributes(&md);
            if name.starts_with('.') {
                attrs |= crate::fs::entry::ATTR_HIDDEN;
            }
            Some(Item { is_dir: md.is_dir(), size: if md.is_dir() { 0 } else { md.len() }, modified: md.modified().ok(), attrs, num: md.ino(), name })
        })
        .collect();
    Some((own, items))
}

/// Lists everything under `top` with a few threads; `sink` gets each folder
/// with its items on the calling thread.
fn walk(top: &Path, cancel: &AtomicBool, mut sink: impl FnMut(PathBuf, u64, Vec<Item>) -> Result<(), String>) -> Result<(), String> {
    let stack = Mutex::new(vec![top.to_path_buf()]);
    let (cv, busy) = (Condvar::new(), AtomicUsize::new(0));
    let stop = AtomicBool::new(false);
    let threads = std::thread::available_parallelism().map(|n| (n.get() / 2).clamp(1, 4)).unwrap_or(2);
    let (tx, rx) = sync_channel::<(PathBuf, u64, Vec<Item>)>(256);
    std::thread::scope(|s| {
        for _ in 0..threads {
            let (tx, stack, cv, busy, stop) = (tx.clone(), &stack, &cv, &busy, &stop);
            s.spawn(move || {
                crate::platform::shell::background_thread();
                loop {
                    let dir = {
                        let mut st = stack.lock().unwrap();
                        loop {
                            if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            if let Some(d) = st.pop() {
                                busy.fetch_add(1, Ordering::SeqCst);
                                break d;
                            }
                            if busy.load(Ordering::SeqCst) == 0 {
                                cv.notify_all();
                                return;
                            }
                            st = cv.wait_timeout(st, Duration::from_millis(50)).unwrap().0;
                        }
                    };
                    if let Some((num, items)) = list_dir(&dir) {
                        let sub: Vec<PathBuf> = items.iter().filter(|i| i.descend()).map(|i| dir.join(&i.name)).collect();
                        if !sub.is_empty() {
                            stack.lock().unwrap().extend(sub);
                        }
                        let _ = tx.send((dir, num, items));
                    }
                    busy.fetch_sub(1, Ordering::SeqCst);
                    cv.notify_all();
                }
            });
        }
        drop(tx);
        let mut result = Ok(());
        for (dir, num, items) in rx {
            if result.is_ok() {
                result = sink(dir, num, items);
                if result.is_err() {
                    stop.store(true, Ordering::Relaxed);
                }
            }
        }
        result
    })?;
    if cancel.load(Ordering::Relaxed) { Err("Cancelled".into()) } else { Ok(()) }
}

fn add_item(stmt: &mut rusqlite::CachedStatement, dir: i64, i: &Item) -> rusqlite::Result<()> {
    stmt.execute(params![dir, i.name, lower_copy(&i.name), i.size as i64, to_ms(i.modified), i.attrs as i64, i.is_dir as i64, i.num as i64]).map(|_| ())
}

/// Builds the index for `root` again. The old one stays searchable until the
/// new one is complete. Returns the number of items.
pub fn rebuild(db: &Path, root: &Path, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> Result<u64, String> {
    let e = |e: rusqlite::Error| e.to_string();
    if !root.is_dir() {
        return Err(format!("\"{}\" isn't available.", root.display()));
    }
    // Changes made while it is being built are caught up with afterwards.
    let mark = super::live::position(root);
    let mut conn = open(db).map_err(e)?;
    let root_s = root.to_string_lossy().to_string();
    let tx = conn.transaction().map_err(e)?;
    clear_root(&tx, &root_s).map_err(e)?;
    let mut count = 0u64;
    let mut shown = 0u64;
    walk(root, cancel, |dir, num, items| {
        let id = tx.prepare_cached(INSERT_DIR).and_then(|mut s| s.insert(params![root_s, dir.to_string_lossy(), num as i64])).map_err(e)?;
        let mut add = tx.prepare_cached(INSERT_ITEM).map_err(e)?;
        for i in &items {
            add_item(&mut add, id, i).map_err(e)?;
        }
        count += items.len() as u64;
        if count - shown >= 20_000 {
            shown = count;
            progress(count);
        }
        Ok(())
    })?;
    if let Some((volume, id, next)) = mark {
        // Another root on the same drive may be behind; the older position
        // counts, unless the journal doesn't reach back to it any more: that
        // would have everything built again and again.
        let oldest = super::live::oldest(root).unwrap_or(0);
        tx.execute("INSERT INTO journal(volume, id, next) VALUES(?1, ?2, ?3) ON CONFLICT(volume) DO UPDATE SET next = CASE WHEN id = excluded.id AND next >= ?4 THEN MIN(next, excluded.next) ELSE excluded.next END, id = excluded.id", params![volume, id as i64, next, oldest]).map_err(e)?;
    }
    tx.execute("INSERT OR REPLACE INTO roots(path, built, count) VALUES (?1, ?2, ?3)", params![root_s, to_ms(Some(SystemTime::now())), count as i64]).map_err(e)?;
    tx.commit().map_err(e)?;
    tidy(&conn);
    progress(count);
    Ok(count)
}

pub fn remove_root(db: &Path, root: &Path) -> Result<(), String> {
    let conn = open(db).map_err(|e| e.to_string())?;
    let r = root.to_string_lossy().to_string();
    clear_root(&conn, &r).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM roots WHERE path = ?1", params![r]).map_err(|e| e.to_string())?;
    tidy(&conn);
    Ok(())
}

/// (root, last brought up to date, item count) for each indexed root.
pub fn roots(db: &Path) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    if !db.is_file() {
        return vec![];
    }
    let Ok(conn) = open(db) else { return vec![] };
    let Ok(mut stmt) = conn.prepare("SELECT path, built, count FROM roots ORDER BY path") else { return vec![] };
    stmt.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), from_ms(r.get(1)?), r.get::<_, i64>(2)? as u64)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

// ---- changes -----------------------------------------------------------------------

/// What happened to one item, by its number.
#[derive(Clone, Debug)]
pub enum Change {
    Gone(u64),
    /// New, changed, renamed or moved: where it is now.
    Here { path: PathBuf, item: Item },
}

fn root_of<'a>(roots: &'a [PathBuf], path: &Path) -> Vec<&'a PathBuf> {
    roots.iter().filter(|r| crate::fs::paths::is_within(path, r) && !crate::fs::paths::eq_ignore_case(path, r)).collect()
}

/// Applies changes in one transaction. Returns the number of items added
/// minus removed.
pub fn apply(conn: &mut Connection, changes: &[Change]) -> Result<i64, String> {
    apply_inner(conn, changes).map_err(|e| e.to_string())
}

fn remove_tree(c: &Connection, dir_path: &str) -> rusqlite::Result<i64> {
    // '/' sorts right after '.', '\' right after '[': a range instead of LIKE
    // uses the index and needs no escaping.
    let sep = std::path::MAIN_SEPARATOR;
    let after = char::from_u32(sep as u32 + 1).unwrap_or('~');
    let prefix = dir_path.trim_end_matches(sep);
    let (lo, hi) = (format!("{prefix}{sep}"), format!("{prefix}{after}"));
    let n = c.execute("DELETE FROM items WHERE dir IN (SELECT id FROM dirs WHERE path = ?1 OR (path >= ?2 AND path < ?3))", params![dir_path, lo, hi])?;
    c.execute("DELETE FROM dirs WHERE path = ?1 OR (path >= ?2 AND path < ?3)", params![dir_path, lo, hi])?;
    Ok(n as i64)
}

/// Removes an item everywhere, with everything inside it.
fn remove_num(c: &Connection, num: u64) -> rusqlite::Result<i64> {
    let dirs: Vec<String> = c.prepare_cached("SELECT path FROM dirs WHERE num = ?1")?.query_map(params![num as i64], |r| r.get(0))?.flatten().collect();
    let mut n = 0;
    for d in dirs {
        n += remove_tree(c, &d)?;
    }
    n += c.prepare_cached("DELETE FROM items WHERE num = ?1")?.execute(params![num as i64])? as i64;
    Ok(n)
}

fn apply_inner(conn: &mut Connection, changes: &[Change]) -> rusqlite::Result<i64> {
    let tx = conn.transaction()?;
    let roots: Vec<PathBuf> = tx.prepare("SELECT path FROM roots")?.query_map([], |r| r.get::<_, String>(0))?.flatten().map(PathBuf::from).collect();
    let mut delta = 0i64;
    let mut touched: HashMap<String, i64> = HashMap::new();
    for c in changes {
        match c {
            Change::Gone(num) => delta -= remove_num(&tx, *num)?,
            Change::Here { path, item } => {
                let within = root_of(&roots, path);
                let skipped = path.components().any(|c| skip_dir(&c.as_os_str().to_string_lossy()));
                let parent = path.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned();
                // Nothing moved: just refresh size, date and attributes.
                let same_place = !within.is_empty()
                    && !skipped
                    && tx
                        .prepare_cached("UPDATE items SET size = ?1, modified = ?2, attrs = ?3 WHERE num = ?4 AND name = ?5 AND dir IN (SELECT id FROM dirs WHERE path = ?6)")?
                        .execute(params![item.size as i64, to_ms(item.modified), item.attrs as i64, item.num as i64, item.name, parent])?
                        >= within.len();
                if same_place {
                    continue;
                }
                delta -= remove_num(&tx, item.num)?;
                if within.is_empty() || skipped {
                    continue;
                }
                for root in within {
                    let root_s = root.to_string_lossy();
                    let dir: Option<i64> = tx.prepare_cached("SELECT id FROM dirs WHERE path = ?1 AND root = ?2")?.query_map(params![parent, root_s], |r| r.get(0))?.flatten().next();
                    // An unknown parent arrives as a change of its own, with
                    // everything in it.
                    let Some(dir) = dir else { continue };
                    add_item(&mut tx.prepare_cached(INSERT_ITEM)?, dir, item)?;
                    let mut added = 1;
                    if item.descend() {
                        added += add_tree(&tx, &root_s, path)?;
                    }
                    delta += added;
                    *touched.entry(root_s.into_owned()).or_default() += added;
                }
            }
        }
    }
    let now = to_ms(Some(SystemTime::now()));
    tx.execute("UPDATE roots SET built = ?1", params![now])?;
    if delta != 0 {
        tx.execute("UPDATE roots SET count = (SELECT COUNT(*) FROM items i JOIN dirs d ON d.id = i.dir WHERE d.root = roots.path)", [])?;
    }
    tx.commit()?;
    Ok(delta)
}

/// Adds a folder that is new to the index with everything in it.
fn add_tree(tx: &Connection, root: &str, top: &Path) -> rusqlite::Result<i64> {
    let mut stack = vec![top.to_path_buf()];
    let mut n = 0;
    while let Some(d) = stack.pop() {
        let Some((num, items)) = list_dir(&d) else { continue };
        let id = tx.prepare_cached(INSERT_DIR)?.insert(params![root, d.to_string_lossy(), num as i64])?;
        for i in &items {
            add_item(&mut tx.prepare_cached(INSERT_ITEM)?, id, i)?;
            if i.descend() {
                stack.push(d.join(&i.name));
            }
        }
        n += items.len() as i64;
    }
    Ok(n)
}

/// How many folders are compared and saved at once while mending.
const MEND: i64 = if cfg!(test) { 1 } else { 400 };

/// Brings all `roots` of a drive up to date when its journal doesn't reach
/// back far enough: every folder is listed again and only the differences are
/// written. The index stays searchable. Saved every few hundred folders with
/// how far it got, so closing Cairn costs nothing: the next call goes on
/// there. `mark` is the journal's position now; `reaches` tells whether the
/// journal still reaches back to one from before. An error means "not yet".
pub fn mend(db: &Path, volume: &str, roots: &[PathBuf], mark: (u64, i64), reaches: &dyn Fn(u64, i64) -> bool, cancel: &AtomicBool) -> Result<bool, String> {
    let e = |e: rusqlite::Error| e.to_string();
    let mut conn = open(db).map_err(e)?;
    let mut names: Vec<String> = roots.iter().map(|r| r.to_string_lossy().into_owned()).collect();
    names.sort();
    let saved = conn
        .query_row("SELECT id, next, root, dir FROM mending WHERE volume = ?1", params![volume], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))
        .ok()
        // What was compared before is only right if the changes since are known.
        .filter(|(id, next, root, _)| reaches(*id, *next) && names.contains(root));
    let (mark, mut at_root, mut at_dir) = match saved {
        Some((id, next, root, dir)) => ((id, next), root, dir),
        None => (mark, names.first().cloned().unwrap_or_default(), 0),
    };
    let mut any = false;
    for root_s in &names {
        if *root_s < at_root {
            continue;
        }
        if *root_s != at_root {
            (at_root, at_dir) = (root_s.clone(), 0);
        }
        let root = Path::new(root_s);
        loop {
            if !root.is_dir() {
                return Err(format!("\"{root_s}\" isn't available.")); // unplugged, not empty
            }
            let began = std::time::Instant::now();
            let tx = conn.transaction().map_err(e)?;
            let part: Vec<(i64, String)> = tx.prepare_cached("SELECT id, path FROM dirs WHERE root = ?1 AND id > ?2 ORDER BY id LIMIT ?3").map_err(e)?.query_map(params![root_s, at_dir, MEND], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.flatten().collect();
            let Some(last) = part.last().map(|p| p.0) else { break };
            for (id, dir) in &part {
                any |= mend_dir(&tx, root, root_s, *id, dir)?;
            }
            at_dir = last;
            tx.execute("INSERT OR REPLACE INTO mending(volume, id, next, root, dir) VALUES(?1, ?2, ?3, ?4, ?5)", params![volume, mark.0 as i64, mark.1, root_s, at_dir]).map_err(e)?;
            tx.commit().map_err(e)?;
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            // There is no hurry: the computer has other things to do.
            std::thread::sleep(began.elapsed().min(Duration::from_secs(1)));
        }
    }
    let tx = conn.transaction().map_err(e)?;
    tx.execute("INSERT OR REPLACE INTO journal(volume, id, next) VALUES(?1, ?2, ?3)", params![volume, mark.0 as i64, mark.1]).map_err(e)?;
    tx.execute("DELETE FROM mending WHERE volume = ?1", params![volume]).map_err(e)?;
    for root_s in &names {
        tx.execute("UPDATE roots SET built = ?1, count = (SELECT COUNT(*) FROM items i JOIN dirs d ON d.id = i.dir WHERE d.root = roots.path) WHERE path = ?2", params![to_ms(Some(SystemTime::now())), root_s]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(any)
}

/// Compares one folder of the index with the disk.
fn mend_dir(tx: &Connection, root: &Path, root_s: &str, id: i64, dir: &str) -> Result<bool, String> {
    let e = |e: rusqlite::Error| e.to_string();
    let d = Path::new(dir);
    let Some((num, items)) = list_dir(d) else {
        if std::fs::symlink_metadata(d).is_ok() {
            return Ok(false); // there, but it can't be looked into just now
        }
        if !root.is_dir() {
            return Err(format!("\"{root_s}\" isn't available."));
        }
        remove_tree(tx, dir).map_err(e)?;
        return Ok(true);
    };
    type Row = (i64, i64, Option<i64>, i64, bool, i64);
    let mut old: HashMap<String, Row> = tx
        .prepare_cached("SELECT name, rowid, size, modified, attrs, is_dir, num FROM items WHERE dir = ?1")
        .map_err(e)?
        .query_map(params![id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, i64>(5)? != 0, r.get(6)?))))
        .map_err(e)?
        .flatten()
        .collect();
    let mut fresh: Vec<&Item> = Vec::new();
    let mut any = false;
    for i in &items {
        let now = (i.size as i64, to_ms(i.modified), i.attrs as i64, i.is_dir, i.num as i64);
        match old.get(&i.name) {
            Some(o) if (o.1, o.2, o.3, o.4, o.5) == now => {
                old.remove(&i.name);
            }
            // Same thing with another size, date or number.
            Some(o) if o.4 == i.is_dir => {
                tx.prepare_cached("UPDATE items SET size = ?1, modified = ?2, attrs = ?3, num = ?4 WHERE rowid = ?5").map_err(e)?.execute(params![now.0, now.1, now.2, now.4, o.0]).map_err(e)?;
                old.remove(&i.name);
                any = true;
            }
            _ => fresh.push(i),
        }
    }
    // What is left isn't there any more.
    for (name, o) in &old {
        tx.prepare_cached("DELETE FROM items WHERE rowid = ?1").map_err(e)?.execute(params![o.0]).map_err(e)?;
        if o.4 {
            remove_tree(tx, &d.join(name).to_string_lossy()).map_err(e)?;
        }
    }
    for i in &fresh {
        add_item(&mut tx.prepare_cached(INSERT_ITEM).map_err(e)?, id, i).map_err(e)?;
        if i.descend() {
            add_tree(tx, root_s, &d.join(&i.name)).map_err(e)?;
        }
    }
    tx.prepare_cached("UPDATE dirs SET num = ?1 WHERE id = ?2 AND num <> ?1").map_err(e)?.execute(params![num as i64, id]).map_err(e)?;
    Ok(any || !old.is_empty() || !fresh.is_empty())
}

/// Brings a root up to date without a change journal: folders whose date is
/// newer than the index are listed again. Finds every new, renamed and
/// deleted item; sizes of files edited in place stay as they were.
pub fn refresh_by_dates(db: &Path, root: &Path, cancel: &AtomicBool) -> Result<bool, String> {
    let e = |e: rusqlite::Error| e.to_string();
    let mut conn = open(db).map_err(e)?;
    let root_s = root.to_string_lossy().into_owned();
    let built: Option<i64> = conn.query_row("SELECT built FROM roots WHERE path = ?1", params![root_s], |r| r.get(0)).map_err(e)?;
    let since = from_ms(built).unwrap_or(UNIX_EPOCH).checked_sub(Duration::from_secs(3)).unwrap_or(UNIX_EPOCH);
    let started = SystemTime::now();
    let dirs: Vec<(i64, PathBuf)> = conn.prepare("SELECT id, path FROM dirs WHERE root = ?1").map_err(e)?.query_map(params![root_s], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?)))).map_err(e)?.flatten().collect();
    if !root.is_dir() {
        return Ok(false); // an unplugged drive isn't an empty one
    }
    let mut stale = Vec::new();
    for (id, d) in dirs {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        match std::fs::metadata(&d).and_then(|m| m.modified()) {
            Ok(m) if m < since => {}
            _ => stale.push((id, d)),
        }
    }
    if stale.is_empty() {
        conn.execute("UPDATE roots SET built = ?1 WHERE path = ?2", params![to_ms(Some(started)), root_s]).map_err(e)?;
        return Ok(false);
    }
    let tx = conn.transaction().map_err(e)?;
    let r = (|| -> rusqlite::Result<()> {
        for (id, d) in stale {
            let Some((_, items)) = list_dir(&d) else {
                remove_tree(&tx, &d.to_string_lossy())?;
                continue;
            };
            let old: HashSet<String> = tx.prepare_cached("SELECT name FROM items WHERE dir = ?1 AND is_dir = 1")?.query_map(params![id], |r| r.get(0))?.flatten().collect();
            tx.prepare_cached("DELETE FROM items WHERE dir = ?1")?.execute(params![id])?;
            for i in &items {
                add_item(&mut tx.prepare_cached(INSERT_ITEM)?, id, i)?;
                if i.descend() && !old.contains(&i.name) {
                    add_tree(&tx, &root_s, &d.join(&i.name))?;
                }
            }
            let now: HashSet<&str> = items.iter().filter(|i| i.is_dir).map(|i| i.name.as_str()).collect();
            for gone in old.iter().filter(|n| !now.contains(n.as_str())) {
                remove_tree(&tx, &d.join(gone).to_string_lossy())?;
            }
        }
        tx.execute("UPDATE roots SET built = ?1, count = (SELECT COUNT(*) FROM items i JOIN dirs d ON d.id = i.dir WHERE d.root = roots.path) WHERE path = ?2", params![to_ms(Some(started)), root_s])?;
        Ok(())
    })();
    r.and_then(|_| tx.commit()).map_err(e)?;
    Ok(true)
}

// ---- searching -----------------------------------------------------------------------

/// Searches the index, in `within` only if given. Content matching (if any)
/// is applied by the caller.
pub fn search(db: &Path, query: &Query, within: Option<&Path>, max: usize, cancel: &AtomicBool) -> Result<Vec<Entry>, String> {
    let conn = open(db).map_err(|e| e.to_string())?;
    // The longest plain term and the extensions narrow things down in SQL.
    let escape = |t: &str| t.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let mut patterns: Vec<String> = query.terms.iter().max_by_key(|t| t.len()).map(|t| format!("%{}%", escape(t))).into_iter().collect();
    const NAME: &str = "COALESCE(i.lower, i.name)";
    let mut filter = if patterns.is_empty() { String::from("1") } else { format!("{NAME} LIKE ?1 ESCAPE '\\'") };
    if !query.exts.is_empty() {
        let any: Vec<String> = query
            .exts
            .iter()
            .map(|e| {
                patterns.push(format!("%.{}", escape(e)));
                format!("{NAME} LIKE ?{} ESCAPE '\\'", patterns.len())
            })
            .collect();
        filter.push_str(&format!(" AND ({})", any.join(" OR ")));
    }
    for (limit, op) in [(query.min_size, ">="), (query.max_size, "<=")] {
        if let Some(n) = limit {
            filter.push_str(&format!(" AND i.size {op} {}", n.min(i64::MAX as u64)));
        }
    }
    let mut out: Vec<Entry> = Vec::new();
    // Overlapping roots (a drive and a folder on it) list items twice.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let sql = format!("SELECT d.path, i.name, i.size, i.modified, i.attrs, i.is_dir FROM items i JOIN dirs d ON d.id = i.dir WHERE {filter}");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(&patterns), |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)? != 0)))
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        if cancel.load(Ordering::Relaxed) || out.len() >= max {
            return Ok(out);
        }
        let (dir, name, size, modified, attrs, is_dir) = row;
        let modified = from_ms(modified);
        if !query.matches(&name.to_lowercase(), is_dir, size as u64, modified, attrs as u32) || within.is_some_and(|w| !crate::fs::paths::is_within(Path::new(&dir), w)) {
            continue;
        }
        let path = Path::new(&dir).join(&name);
        if !seen.insert(path.clone()) {
            continue;
        }
        out.push(Entry { category: if is_dir { Category::Folder } else { classify(&name) }, name, path, is_dir, size: size as u64, modified, attrs: attrs as u32, ..Default::default() });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::query::parse;

    static NO: AtomicBool = AtomicBool::new(false);

    fn base(tag: &str) -> PathBuf {
        let b = std::env::temp_dir().join(format!("cairn-index-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(b.join("root").join("sub")).unwrap();
        // Full names, as the change journal reports them.
        crate::fs::recycle::long_path(&b)
    }

    fn find(db: &Path, q: &str) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = search(db, &parse(q, SystemTime::now()).unwrap(), None, 100, &NO).unwrap().into_iter().map(|e| e.path).collect();
        v.sort();
        v
    }

    #[test]
    fn build_and_query() {
        let b = base("query");
        let root = b.join("root");
        std::fs::write(root.join("alpha.txt"), b"abc").unwrap();
        std::fs::write(root.join("sub").join("beta_alpha.rs"), b"b").unwrap();
        std::fs::write(root.join("sub").join("Résumé.PDF"), vec![0u8; 5000]).unwrap();
        let db = b.join("index.db");
        assert_eq!(rebuild(&db, &root, &NO, &|_| {}).unwrap(), 4);
        assert_eq!(find(&db, "alpha").len(), 2);
        assert_eq!(find(&db, "alpha ext:rs").len(), 1);
        assert_eq!(find(&db, "RÉSUMÉ ext:pdf"), [root.join("sub").join("Résumé.PDF")]);
        // Underscore is literal, not a LIKE wildcard.
        assert_eq!(find(&db, "a_a").len(), 1);
        // Sizes and dates are known.
        assert_eq!(find(&db, "size:>2kb"), [root.join("sub").join("Résumé.PDF")]);
        assert_eq!(find(&db, "modified:<1h ext:txt").len(), 1);
        let only = |dir: &Path| search(&db, &parse("alpha", SystemTime::now()).unwrap(), Some(dir), 100, &NO).unwrap().len();
        assert_eq!((only(&root.join("sub")), only(&root)), (1, 2));
        assert_eq!(roots(&db).len(), 1);
        remove_root(&db, &root).unwrap();
        assert!(find(&db, "alpha").is_empty() && roots(&db).is_empty());
        std::fs::remove_dir_all(&b).unwrap();
    }

    /// The change as [`super::super::live`] would report it.
    fn here(path: &Path) -> Change {
        let name = crate::fs::entry::display_name(path);
        let (_, items) = list_dir(path.parent().unwrap()).unwrap();
        Change::Here { path: path.into(), item: items.into_iter().find(|i| i.name == name).unwrap() }
    }

    fn num(path: &Path) -> u64 {
        match here(path) {
            Change::Here { item, .. } => item.num,
            _ => 0,
        }
    }

    #[test]
    fn changes_are_applied() {
        let b = base("apply");
        let (root, db) = (b.join("root"), b.join("index.db"));
        std::fs::write(root.join("one.txt"), b"1").unwrap();
        std::fs::write(root.join("sub").join("two.txt"), b"2").unwrap();
        rebuild(&db, &root, &NO, &|_| {}).unwrap();
        let mut c = open(&db).unwrap();
        // A new file, and an edited one.
        std::fs::write(root.join("new.txt"), b"new").unwrap();
        std::fs::write(root.join("one.txt"), vec![b'x'; 3000]).unwrap();
        assert_eq!(apply(&mut c, &[here(&root.join("new.txt")), here(&root.join("one.txt"))]).unwrap(), 1);
        assert_eq!(find(&db, "new").len(), 1);
        assert_eq!(find(&db, "size:>2kb"), [root.join("one.txt")]);
        // A renamed folder takes its content along.
        std::fs::rename(root.join("sub"), root.join("moved")).unwrap();
        apply(&mut c, &[here(&root.join("moved"))]).unwrap();
        assert_eq!(find(&db, "two"), [root.join("moved").join("two.txt")]);
        // A folder moved in from elsewhere arrives complete, one moved out goes.
        std::fs::create_dir_all(b.join("outside").join("deep")).unwrap();
        std::fs::write(b.join("outside").join("deep").join("three.txt"), b"3").unwrap();
        std::fs::rename(b.join("outside"), root.join("inside")).unwrap();
        apply(&mut c, &[here(&root.join("inside"))]).unwrap();
        assert_eq!(find(&db, "three"), [root.join("inside").join("deep").join("three.txt")]);
        std::fs::rename(root.join("inside"), b.join("outside")).unwrap();
        apply(&mut c, &[here(&b.join("outside"))]).unwrap();
        assert!(find(&db, "three").is_empty());
        // Deleted, reported twice.
        let n = num(&root.join("moved"));
        std::fs::remove_dir_all(root.join("moved")).unwrap();
        apply(&mut c, &[Change::Gone(n), Change::Gone(n)]).unwrap();
        assert!(find(&db, "two").is_empty());
        assert_eq!(roots(&db)[0].2, 2);
        drop(c);
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn refreshes_by_folder_dates() {
        let b = base("dates");
        let (root, db) = (b.join("root"), b.join("index.db"));
        std::fs::write(root.join("sub").join("old.txt"), b"1").unwrap();
        rebuild(&db, &root, &NO, &|_| {}).unwrap();
        std::fs::remove_file(root.join("sub").join("old.txt")).unwrap();
        std::fs::create_dir_all(root.join("sub").join("fresh")).unwrap();
        std::fs::write(root.join("sub").join("fresh").join("new.txt"), b"1").unwrap();
        assert!(refresh_by_dates(&db, &root, &NO).unwrap());
        assert!(find(&db, "old").is_empty());
        assert_eq!(find(&db, "new").len(), 1);
        assert_eq!(roots(&db)[0].2, 3);
        std::fs::remove_dir_all(&b).unwrap();
    }

    /// Every kind of difference is found, however often it is interrupted.
    #[test]
    fn mending_goes_on_where_it_stopped() {
        let b = base("mend");
        let (root, db) = (b.join("root"), b.join("index.db"));
        for d in ["gone/deep", "renamed", "stays/a", "stays/b"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["gone/deep/lost.txt", "renamed/along.txt", "stays/a/grows.txt", "stays/b/same.txt", "stays/b/deleted.txt"] {
            std::fs::write(root.join(f), b"1").unwrap();
        }
        rebuild(&db, &root, &NO, &|_| {}).unwrap();
        std::fs::remove_dir_all(root.join("gone")).unwrap();
        std::fs::rename(root.join("renamed"), root.join("stays").join("elsewhere")).unwrap();
        std::fs::write(root.join("stays/a/grows.txt"), vec![b'x'; 5000]).unwrap();
        std::fs::remove_file(root.join("stays/b/deleted.txt")).unwrap();
        std::fs::create_dir_all(root.join("new/deep")).unwrap();
        std::fs::write(root.join("new/deep/found.txt"), b"1").unwrap();
        // Closed after every folder: one more is compared each time.
        let (stop, roots_) = (AtomicBool::new(true), [root.clone()]);
        let mut rounds = 0;
        while mend(&db, "X:", &roots_, (7, 100 + rounds), &|id, next| id == 7 && next == 100, &stop).is_err() {
            rounds += 1;
            assert!(rounds < 40, "it never ends");
            // Searching works all the time.
            assert_eq!(find(&db, "same").len(), 1);
        }
        assert!(rounds >= 5);
        assert_eq!(find(&db, "grows size:>4kb"), [root.join("stays").join("a").join("grows.txt")]);
        assert_eq!(find(&db, "along"), [root.join("stays").join("elsewhere").join("along.txt")]);
        assert_eq!(find(&db, "found"), [root.join("new").join("deep").join("found.txt")]);
        assert!(find(&db, "lost").is_empty() && find(&db, "deleted").is_empty() && find(&db, "gone").is_empty());
        // As if it had been built anew.
        let mended = (find(&db, "ext:txt"), roots(&db)[0].2);
        let c = open(&db).unwrap();
        assert_eq!(c.query_row("SELECT id, next FROM journal WHERE volume = 'X:'", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap(), (7, 100));
        let dirs = |c: &Connection| c.query_row("SELECT COUNT(*) FROM dirs", [], |r| r.get::<_, i64>(0)).unwrap();
        let had = dirs(&c);
        rebuild(&db, &root, &NO, &|_| {}).unwrap();
        assert_eq!((find(&db, "ext:txt"), roots(&db)[0].2, dirs(&c)), (mended.0, mended.1, had));
        // Nothing to do the second time.
        assert_eq!(mend(&db, "X:", &roots_, (7, 200), &|_, _| true, &NO), Ok(false));
        drop(c);
        std::fs::remove_dir_all(&b).unwrap();
    }

    /// Indexes from before version 0.4 are dropped, not misread.
    #[test]
    fn old_indexes_are_replaced() {
        let b = base("old");
        let db = b.join("index.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE dirs(id INTEGER PRIMARY KEY, root TEXT, path TEXT); CREATE TABLE items(dir INTEGER, name TEXT); CREATE TABLE roots(path TEXT PRIMARY KEY, built INTEGER, count INTEGER); INSERT INTO roots VALUES('C:\\', 1, 1);").unwrap();
        drop(c);
        assert!(roots(&db).is_empty());
        assert_eq!(rebuild(&db, &b.join("root"), &NO, &|_| {}).unwrap(), 1);
        std::fs::remove_dir_all(&b).unwrap();
    }
}
