//! Optional filename index in SQLite (separate `index.db` file). Built only
//! when the user asks; never runs in the background on its own.
//!
//! Every folder path is stored once (`dirs`) and items refer to it, so an
//! index of millions of files stays small enough to scan quickly. Queries
//! scan the names and then apply the full Rust matcher. Indexes made before
//! v0.3 (`files` table) are still searched until they are rebuilt.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};

use super::query::Query;
use super::walker::skip_dir;
use crate::fs::entry::{classify, Category, Entry, ATTR_REPARSE};

fn open(db: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(db)?;
    c.busy_timeout(Duration::from_secs(10))?;
    c.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         CREATE TABLE IF NOT EXISTS dirs(id INTEGER PRIMARY KEY, root TEXT NOT NULL, path TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS items(
            dir INTEGER NOT NULL,
            name TEXT NOT NULL,
            lower TEXT,
            size INTEGER NOT NULL,
            modified INTEGER,
            attrs INTEGER NOT NULL,
            is_dir INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS roots(path TEXT PRIMARY KEY, built INTEGER, count INTEGER);",
    )?;
    Ok(c)
}

fn has_old_table(c: &Connection) -> bool {
    c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='files'", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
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
    if has_old_table(c) {
        let others: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM files WHERE root <> ?1)", params![root], |r| r.get(0))?;
        if others {
            c.execute("DELETE FROM files WHERE root = ?1", params![root])?;
        } else {
            c.execute("DROP TABLE files", [])?;
        }
    }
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

const INSERT_DIR: &str = "INSERT INTO dirs(root, path) VALUES (?1, ?2)";
const INSERT_ITEM: &str = "INSERT INTO items(dir, name, lower, size, modified, attrs, is_dir) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

/// Rebuilds the index for `root`. Reports progress (items indexed) and
/// returns the number of entries, or an error message.
pub fn rebuild(db: &Path, root: &Path, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> Result<u64, String> {
    let mut conn = open(db).map_err(|e| e.to_string())?;
    let root_s = root.to_string_lossy().to_string();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    clear_root(&tx, &root_s).map_err(|e| e.to_string())?;
    let mut count = 0u64;
    {
        let mut add_dir = tx.prepare(INSERT_DIR).map_err(|e| e.to_string())?;
        let mut add = tx.prepare(INSERT_ITEM).map_err(|e| e.to_string())?;
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let id = add_dir.insert(params![root_s, dir.to_string_lossy()]).map_err(|e| e.to_string())?;
            for item in rd.flatten() {
                let Ok(md) = item.metadata() else { continue };
                let attrs = crate::fs::entry::attributes(&md);
                let name = item.file_name().to_string_lossy().into_owned();
                let is_dir = md.is_dir();
                if is_dir && attrs & ATTR_REPARSE == 0 && !skip_dir(&name) {
                    stack.push(item.path());
                }
                add.execute(params![id, name, lower_copy(&name), if is_dir { 0 } else { md.len() as i64 }, to_ms(md.modified().ok()), attrs as i64, is_dir as i64]).map_err(|e| e.to_string())?;
                count += 1;
                if count % 5000 == 0 {
                    progress(count);
                }
            }
        }
    }
    finish(tx, &root_s, count)?;
    tidy(&conn);
    progress(count);
    Ok(count)
}

fn finish(tx: rusqlite::Transaction, root: &str, count: u64) -> Result<(), String> {
    let now = to_ms(Some(SystemTime::now()));
    tx.execute("INSERT OR REPLACE INTO roots(path, built, count) VALUES (?1, ?2, ?3)", params![root, now, count as i64]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Replaces the index for a whole drive with the MFT listing (see
/// [`super::mft`]). Sizes and dates are unknown at this point (stored as 0 /
/// none) and are shown when an item is opened or previewed.
pub fn replace_from_mft(db: &Path, root: &Path, records: &[super::mft::MftRecord], progress: &dyn Fn(u64)) -> Result<u64, String> {
    let resolved = super::mft::resolve(records, root);
    let mut conn = open(db).map_err(|e| e.to_string())?;
    let root_s = root.to_string_lossy().to_string();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    clear_root(&tx, &root_s).map_err(|e| e.to_string())?;
    let mut count = 0u64;
    {
        let mut add_dir = tx.prepare(INSERT_DIR).map_err(|e| e.to_string())?;
        let mut add = tx.prepare(INSERT_ITEM).map_err(|e| e.to_string())?;
        // Parent record number → folder id.
        let mut dirs: HashMap<u64, i64> = HashMap::new();
        for (path, r) in &resolved {
            // The Recycle Bin and system folders aren't places to find files,
            // as in every other search.
            let top = path.strip_prefix(root).ok().and_then(|p| p.components().next()).map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
            if top.starts_with('$') || skip_dir(&top) {
                continue;
            }
            let dir = match dirs.get(&r.parent) {
                Some(d) => *d,
                None => {
                    let parent = path.parent().unwrap_or(root);
                    let id = add_dir.insert(params![root_s, parent.to_string_lossy()]).map_err(|e| e.to_string())?;
                    dirs.insert(r.parent, id);
                    id
                }
            };
            let is_dir = r.attrs & crate::fs::entry::ATTR_DIRECTORY != 0;
            add.execute(params![dir, r.name, lower_copy(&r.name), 0, None::<i64>, r.attrs as i64, is_dir as i64]).map_err(|e| e.to_string())?;
            count += 1;
            if count % 50_000 == 0 {
                progress(count);
            }
        }
    }
    finish(tx, &root_s, count)?;
    tidy(&conn);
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

/// (root, built time, entry count) for each indexed root.
pub fn roots(db: &Path) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    let Ok(conn) = open(db) else { return vec![] };
    let Ok(mut stmt) = conn.prepare("SELECT path, built, count FROM roots ORDER BY path") else { return vec![] };
    stmt.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), from_ms(r.get(1)?), r.get::<_, i64>(2)? as u64)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Searches the index. Content matching (if any) is applied by the caller.
pub fn search(db: &Path, query: &Query, max: usize, cancel: &AtomicBool) -> Result<Vec<Entry>, String> {
    let conn = open(db).map_err(|e| e.to_string())?;
    // The longest plain term and the extensions narrow things down in SQL.
    let escape = |t: &str| t.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let mut patterns: Vec<String> = query.terms.iter().max_by_key(|t| t.len()).map(|t| format!("%{}%", escape(t))).into_iter().collect();
    let mut filter = if patterns.is_empty() { String::from("1") } else { String::from("NAME LIKE ?1 ESCAPE '\\'") };
    if !query.exts.is_empty() {
        let any: Vec<String> = query
            .exts
            .iter()
            .map(|e| {
                patterns.push(format!("%.{}", escape(e)));
                format!("NAME LIKE ?{} ESCAPE '\\'", patterns.len())
            })
            .collect();
        filter.push_str(&format!(" AND ({})", any.join(" OR ")));
    }
    let mut out: Vec<Entry> = Vec::new();
    // Overlapping roots (a drive and a folder on it) list items twice.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut sources = vec![format!("SELECT d.path, i.name, i.size, i.modified, i.attrs, i.is_dir FROM items i JOIN dirs d ON d.id = i.dir WHERE {}", filter.replace("NAME", "COALESCE(i.lower, i.name)"))];
    if has_old_table(&conn) {
        sources.push(format!("SELECT path, NULL, size, modified, attrs, is_dir FROM files WHERE {}", filter.replace("NAME", "name_lower")));
    }
    for sql in sources {
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(&patterns), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)? != 0))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if cancel.load(Ordering::Relaxed) || out.len() >= max {
                return Ok(out);
            }
            let (path, name, size, modified, attrs, is_dir) = row;
            let modified = from_ms(modified);
            let path = match &name {
                Some(n) => Path::new(&path).join(n),
                None => PathBuf::from(path),
            };
            let name = name.unwrap_or_else(|| crate::fs::entry::display_name(&path));
            if !query.matches(&name.to_lowercase(), is_dir, size as u64, modified, attrs as u32) || !seen.insert(path.clone()) {
                continue;
            }
            out.push(Entry {
                category: if is_dir { Category::Folder } else { classify(&name) },
                name,
                path,
                is_dir,
                size: size as u64,
                modified,
                created: None,
                attrs: attrs as u32,
                dir_size: None,
                snippet: String::new(),
                display_folder: None,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::query::parse;

    #[test]
    fn build_and_query() {
        let base = std::env::temp_dir().join(format!("cairn-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("alpha.txt"), b"a").unwrap();
        std::fs::write(root.join("sub").join("beta_alpha.rs"), b"b").unwrap();
        let db = base.join("index.db");
        let cancel = AtomicBool::new(false);
        let n = rebuild(&db, &root, &cancel, &|_| {}).unwrap();
        assert_eq!(n, 3);
        let r = search(&db, &parse("alpha", SystemTime::now()).unwrap(), 100, &cancel).unwrap();
        assert_eq!(r.len(), 2);
        let r = search(&db, &parse("alpha ext:rs", SystemTime::now()).unwrap(), 100, &cancel).unwrap();
        assert_eq!(r.len(), 1);
        // Underscore is literal, not a LIKE wildcard.
        let r = search(&db, &parse("a_a", SystemTime::now()).unwrap(), 100, &cancel).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(roots(&db).len(), 1);
        remove_root(&db, &root).unwrap();
        assert!(search(&db, &parse("alpha", SystemTime::now()).unwrap(), 100, &cancel).unwrap().is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn drive_listings_old_indexes_and_accents() {
        use crate::search::mft::MftRecord;
        let base = std::env::temp_dir().join(format!("cairn-index-mft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db = base.join("index.db");
        let root = Path::new(if cfg!(windows) { "C:\\" } else { "/" });
        // An index as v0.2 wrote it.
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE files(path TEXT PRIMARY KEY, root TEXT NOT NULL, name_lower TEXT NOT NULL, size INTEGER NOT NULL, modified INTEGER, attrs INTEGER NOT NULL, is_dir INTEGER NOT NULL);").unwrap();
        let old = root.join("Old").join("Report.TXT");
        c.execute("INSERT INTO files VALUES (?1, ?2, 'report.txt', 3, NULL, 32, 0)", params![old.to_string_lossy(), root.to_string_lossy()]).unwrap();
        drop(c);
        let no = AtomicBool::new(false);
        let find = |q: &str| -> Vec<PathBuf> { search(&db, &parse(q, SystemTime::now()).unwrap(), 100, &no).unwrap().into_iter().map(|e| e.path).collect() };
        assert_eq!(find("report"), vec![old]);
        // Rebuilding the drive replaces it.
        let rec = |frn, parent, name: &str, attrs| MftRecord { frn, parent, name: name.into(), attrs };
        let recs = [rec(40, 5, "Users", 0x10), rec(41, 40, "Résumé.PDF", 0x20), rec(42, 40, "report_2.txt", 0x20), rec(50, 5, "$Recycle.Bin", 0x16), rec(51, 50, "deleted report.txt", 0x20)];
        assert_eq!(replace_from_mft(&db, root, &recs, &|_| {}).unwrap(), 3);
        assert_eq!(find("report"), vec![root.join("Users").join("report_2.txt")]);
        assert_eq!(find("ext:txt"), vec![root.join("Users").join("report_2.txt")]);
        assert_eq!(find("RÉSUMÉ ext:pdf"), vec![root.join("Users").join("Résumé.PDF")]);
        assert!(!has_old_table(&Connection::open(&db).unwrap()));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Timing with a real drive index: set CAIRN_OLD_INDEX to a v0.2/v0.3.0
    /// `index.db`; a converted copy is written next to it.
    #[test]
    #[ignore]
    fn size_and_speed_on_a_real_index() {
        let Some(old) = std::env::var_os("CAIRN_OLD_INDEX").map(PathBuf::from) else { return };
        let c = Connection::open(&old).unwrap();
        let mut frn: HashMap<PathBuf, u64> = HashMap::new();
        let mut recs = Vec::new();
        let mut q = c.prepare("SELECT path, attrs FROM files").unwrap();
        let all: Vec<(PathBuf, u32)> = q.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, i64>(1)? as u32))).unwrap().flatten().collect();
        frn.insert(PathBuf::from("C:\\"), 5);
        for (i, (p, _)) in all.iter().enumerate() {
            frn.insert(p.clone(), 100 + i as u64);
        }
        for (p, attrs) in &all {
            if let Some(parent) = p.parent().and_then(|x| frn.get(x)) {
                recs.push(super::super::mft::MftRecord { frn: frn[p], parent: *parent, name: crate::fs::entry::display_name(p), attrs: *attrs });
            }
        }
        let db = old.with_file_name("index-new.db");
        let _ = std::fs::remove_file(&db);
        let t = std::time::Instant::now();
        let n = replace_from_mft(&db, Path::new("C:\\"), &recs, &|_| {}).unwrap();
        println!("{n} items written in {:?}, {} MB (was {} MB)", t.elapsed(), std::fs::metadata(&db).unwrap().len() >> 20, std::fs::metadata(&old).unwrap().len() >> 20);
        for words in ["report", "cargo.toml", "ext:docx", "zzzz-not-there"] {
            for (label, d) in [("old", &old), ("new", &db)] {
                let t = std::time::Instant::now();
                let found = search(d, &parse(words, SystemTime::now()).unwrap(), 50_000, &AtomicBool::new(false)).unwrap().len();
                println!("{label} {words}: {found} found in {:?}", t.elapsed());
            }
        }
    }
}
