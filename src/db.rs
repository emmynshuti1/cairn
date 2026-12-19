//! SQLite persistence: settings, Quick access, recent items, workspaces,
//! shortcut overrides, operation history and indexed folders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::fs::history::{decode_effects, encode_effects, OpKind, OpRecord};

/// Where Cairn keeps its data:
/// 1. `CAIRN_DATA_DIR` environment variable (explicit override);
/// 2. `<exe dir>\data` when a `cairn.portable` file sits next to the exe;
/// 3. development builds: the project's `.devdata` folder;
/// 4. `%APPDATA%\Cairn` (macOS: `~/Library/Application Support/Cairn`,
///    Linux: `~/.local/share/cairn`).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CAIRN_DATA_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("cairn.portable").exists() {
                return dir.join("data");
            }
        }
    }
    #[cfg(debug_assertions)]
    if let Some(d) = option_env!("CAIRN_DEV_DATA_DIR") {
        return PathBuf::from(d);
    }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Cairn"));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Cairn"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))).map(|d| d.join("cairn"));
    base.unwrap_or_else(|| PathBuf::from(".cairn"))
}

/// The form of a path used to look up tags and notes: on Windows and macOS
/// names that differ only in case are the same file.
pub fn tag_key(p: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p.to_path_buf() }
}

fn ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

fn from_ms(v: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(v.max(0) as u64)
}

pub struct Db {
    conn: Connection,
}

pub struct RecentEntry {
    pub path: PathBuf,
    pub is_dir: bool,
    pub last_used: SystemTime,
}

/// View settings remembered for one folder.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderView {
    pub view: i32,
    /// Sort order, like "1-,0+" (column number and direction).
    pub order: String,
    /// Column the items are grouped by, -1 for none.
    pub group: i32,
    /// Columns and widths, see [`crate::fs::columns::parse_layout`].
    pub columns: String,
}

pub struct Workspace {
    pub name: String,
    pub data: String,
    pub updated: SystemTime,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS bookmarks(path TEXT PRIMARY KEY, label TEXT NOT NULL, position INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS recent(path TEXT PRIMARY KEY, is_dir INTEGER NOT NULL, last_used INTEGER NOT NULL, uses INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE IF NOT EXISTS workspaces(name TEXT PRIMARY KEY, data TEXT NOT NULL, updated INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS shortcuts(command TEXT PRIMARY KEY, chord TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS op_history(id INTEGER PRIMARY KEY AUTOINCREMENT, time INTEGER NOT NULL, kind TEXT NOT NULL,
                 summary TEXT NOT NULL, effects TEXT NOT NULL, undone INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS index_roots(path TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS folder_views(path TEXT PRIMARY KEY COLLATE NOCASE, view INTEGER NOT NULL, sort INTEGER NOT NULL,
                 asc INTEGER NOT NULL, widths TEXT NOT NULL, updated INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS tags(path TEXT PRIMARY KEY, mask INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS notes(path TEXT PRIMARY KEY, text TEXT NOT NULL, updated INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS saved_searches(name TEXT PRIMARY KEY, data TEXT NOT NULL, position INTEGER NOT NULL);",
        )?;
        // Columns added in 0.4; an error means they are already there.
        for c in ["second TEXT NOT NULL DEFAULT ''", "grouping INTEGER NOT NULL DEFAULT -1"] {
            let _ = conn.execute(&format!("ALTER TABLE folder_views ADD COLUMN {c}"), []);
        }
        Ok(Db { conn })
    }

    pub fn open_in_memory() -> rusqlite::Result<Db> {
        Self::open(Path::new(":memory:"))
    }

    // ---- settings ---------------------------------------------------------

    pub fn get(&self, key: &str) -> Option<String> {
        self.conn.query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn set(&self, key: &str, value: &str) {
        let _ = self.conn.execute("INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value]);
    }

    pub fn remove(&self, key: &str) {
        let _ = self.conn.execute("DELETE FROM settings WHERE key = ?1", params![key]);
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        self.get(key).map(|v| v == "1" || v == "true").unwrap_or(default)
    }

    pub fn get_i32(&self, key: &str, default: i32) -> i32 {
        self.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    pub fn get_f32(&self, key: &str, default: f32) -> f32 {
        self.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    pub fn set_bool(&self, key: &str, v: bool) {
        self.set(key, if v { "1" } else { "0" });
    }

    // ---- bookmarks (Quick access) -----------------------------------------

    pub fn bookmarks(&self) -> Vec<(PathBuf, String)> {
        let Ok(mut stmt) = self.conn.prepare("SELECT path, label FROM bookmarks ORDER BY position, label") else { return vec![] };
        stmt.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, String>(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn has_bookmarks_table_rows(&self) -> bool {
        self.conn.query_row("SELECT COUNT(*) FROM bookmarks", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
    }

    pub fn add_bookmark(&self, path: &Path, label: &str) {
        let pos: i64 = self.conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM bookmarks", [], |r| r.get(0)).unwrap_or(0);
        let _ = self.conn.execute("INSERT OR IGNORE INTO bookmarks(path, label, position) VALUES(?1, ?2, ?3)", params![path.to_string_lossy(), label, pos]);
    }

    pub fn remove_bookmark(&self, path: &Path) {
        let _ = self.conn.execute("DELETE FROM bookmarks WHERE lower(path) = lower(?1)", params![path.to_string_lossy()]);
    }

    pub fn is_bookmarked(&self, path: &Path) -> bool {
        self.conn.query_row("SELECT 1 FROM bookmarks WHERE lower(path) = lower(?1)", params![path.to_string_lossy()], |_| Ok(())).optional().ok().flatten().is_some()
    }

    /// Moves a bookmark one position up (-1) or down (+1).
    pub fn move_bookmark(&self, path: &Path, delta: i32) {
        let list = self.bookmarks();
        let Some(i) = list.iter().position(|(p, _)| crate::fs::paths::eq_ignore_case(p, path)) else { return };
        let j = i as i32 + delta;
        if j < 0 || j as usize >= list.len() {
            return;
        }
        let mut order: Vec<PathBuf> = list.into_iter().map(|(p, _)| p).collect();
        order.swap(i, j as usize);
        for (pos, p) in order.iter().enumerate() {
            let _ = self.conn.execute("UPDATE bookmarks SET position = ?1 WHERE path = ?2", params![pos as i64, p.to_string_lossy()]);
        }
    }

    // ---- recent -----------------------------------------------------------

    pub fn touch_recent(&self, path: &Path, is_dir: bool) {
        let _ = self.conn.execute(
            "INSERT INTO recent(path, is_dir, last_used, uses) VALUES(?1, ?2, ?3, 1)
             ON CONFLICT(path) DO UPDATE SET last_used = excluded.last_used, uses = uses + 1",
            params![path.to_string_lossy(), is_dir as i64, ms(SystemTime::now())],
        );
        // Keep the table small.
        let _ = self.conn.execute("DELETE FROM recent WHERE path NOT IN (SELECT path FROM recent ORDER BY last_used DESC LIMIT 200)", []);
    }

    pub fn recent(&self, limit: usize, dirs: Option<bool>) -> Vec<RecentEntry> {
        let sql = match dirs {
            Some(true) => "SELECT path, is_dir, last_used FROM recent WHERE is_dir = 1 ORDER BY last_used DESC LIMIT ?1",
            Some(false) => "SELECT path, is_dir, last_used FROM recent WHERE is_dir = 0 ORDER BY last_used DESC LIMIT ?1",
            None => "SELECT path, is_dir, last_used FROM recent ORDER BY last_used DESC LIMIT ?1",
        };
        let Ok(mut stmt) = self.conn.prepare(sql) else { return vec![] };
        stmt.query_map(params![limit as i64], |r| Ok(RecentEntry { path: PathBuf::from(r.get::<_, String>(0)?), is_dir: r.get::<_, i64>(1)? != 0, last_used: from_ms(r.get(2)?) }))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn remove_recent(&self, path: &Path) {
        let _ = self.conn.execute("DELETE FROM recent WHERE lower(path) = lower(?1)", params![path.to_string_lossy()]);
    }

    pub fn clear_recent(&self) {
        let _ = self.conn.execute("DELETE FROM recent", []);
    }

    // ---- workspaces -------------------------------------------------------

    pub fn workspaces(&self) -> Vec<Workspace> {
        let Ok(mut stmt) = self.conn.prepare("SELECT name, data, updated FROM workspaces WHERE name NOT LIKE '\\_\\_%' ESCAPE '\\' ORDER BY updated DESC") else { return vec![] };
        stmt.query_map([], |r| Ok(Workspace { name: r.get(0)?, data: r.get(1)?, updated: from_ms(r.get(2)?) })).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn workspace(&self, name: &str) -> Option<String> {
        self.conn.query_row("SELECT data FROM workspaces WHERE name = ?1", params![name], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn save_workspace(&self, name: &str, data: &str) {
        let _ = self.conn.execute(
            "INSERT INTO workspaces(name, data, updated) VALUES(?1, ?2, ?3) ON CONFLICT(name) DO UPDATE SET data = excluded.data, updated = excluded.updated",
            params![name, data, ms(SystemTime::now())],
        );
    }

    pub fn delete_workspace(&self, name: &str) {
        let _ = self.conn.execute("DELETE FROM workspaces WHERE name = ?1", params![name]);
    }

    // ---- shortcuts --------------------------------------------------------

    pub fn shortcut_overrides(&self) -> HashMap<String, String> {
        let Ok(mut stmt) = self.conn.prepare("SELECT command, chord FROM shortcuts") else { return HashMap::new() };
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn set_shortcut(&self, command: &str, chord: &str) {
        let _ = self.conn.execute("INSERT INTO shortcuts(command, chord) VALUES(?1, ?2) ON CONFLICT(command) DO UPDATE SET chord = excluded.chord", params![command, chord]);
    }

    pub fn reset_shortcut(&self, command: &str) {
        let _ = self.conn.execute("DELETE FROM shortcuts WHERE command = ?1", params![command]);
    }

    // ---- history ----------------------------------------------------------

    pub fn add_history(&self, time: SystemTime, kind: OpKind, summary: &str, effects: &[crate::fs::jobs::Effect]) -> u64 {
        let _ = self.conn.execute(
            "INSERT INTO op_history(time, kind, summary, effects) VALUES(?1, ?2, ?3, ?4)",
            params![ms(time), kind.code(), summary, encode_effects(effects)],
        );
        let id = self.conn.last_insert_rowid() as u64;
        let _ = self.conn.execute("DELETE FROM op_history WHERE id NOT IN (SELECT id FROM op_history ORDER BY id DESC LIMIT 200)", []);
        id
    }

    pub fn history(&self, limit: usize) -> Vec<OpRecord> {
        let Ok(mut stmt) = self.conn.prepare("SELECT id, time, kind, summary, effects, undone FROM op_history ORDER BY id DESC LIMIT ?1") else { return vec![] };
        stmt.query_map(params![limit as i64], |r| {
            Ok(OpRecord {
                id: r.get::<_, i64>(0)? as u64,
                time: from_ms(r.get(1)?),
                kind: OpKind::from_code(&r.get::<_, String>(2)?),
                summary: r.get(3)?,
                effects: decode_effects(&r.get::<_, String>(4)?),
                undone: r.get::<_, i64>(5)? != 0,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn mark_undone(&self, id: u64) {
        let _ = self.conn.execute("UPDATE op_history SET undone = 1 WHERE id = ?1", params![id as i64]);
    }

    // ---- per-folder views ------------------------------------------------

    pub fn folder_view(&self, path: &Path) -> Option<FolderView> {
        self.conn
            .query_row("SELECT view, sort, asc, widths, second, grouping FROM folder_views WHERE path = ?1", params![path.to_string_lossy()], |r| {
                let (sort, asc, second): (i32, bool, String) = (r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(4)?);
                let first = format!("{sort}{}", if asc { '+' } else { '-' });
                Ok(FolderView { view: r.get(0)?, order: if second.is_empty() { first } else { format!("{first},{second}") }, group: r.get(5)?, columns: r.get(3)? })
            })
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_folder_view(&self, path: &Path, v: &FolderView) {
        let (first, second) = v.order.split_once(',').unwrap_or((&v.order, ""));
        let sort: i32 = first.trim_end_matches(['+', '-']).parse().unwrap_or(0);
        let _ = self.conn.execute(
            "INSERT INTO folder_views(path, view, sort, asc, widths, updated, second, grouping) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(path) DO UPDATE SET view = excluded.view, sort = excluded.sort, asc = excluded.asc, widths = excluded.widths, updated = excluded.updated, second = excluded.second, grouping = excluded.grouping",
            params![path.to_string_lossy(), v.view, sort, !first.ends_with('-') as i64, v.columns, ms(SystemTime::now()), second, v.group],
        );
        // Remember at most 5,000 folders.
        let _ = self.conn.execute("DELETE FROM folder_views WHERE path NOT IN (SELECT path FROM folder_views ORDER BY updated DESC LIMIT 5000)", []);
    }

    // ---- tags ---------------------------------------------------------------

    /// All tagged items: path in lower case (as compared on this system) → colours.
    pub fn tags(&self) -> HashMap<PathBuf, u8> {
        let Ok(mut stmt) = self.conn.prepare("SELECT path, mask FROM tags") else { return HashMap::new() };
        stmt.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, i64>(1)? as u8))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    /// `path` must be in the form of [`tag_key`].
    pub fn set_tags(&self, path: &Path, mask: u8) {
        let p = path.to_string_lossy();
        let _ = if mask == 0 {
            self.conn.execute("DELETE FROM tags WHERE path = ?1", params![p])
        } else {
            self.conn.execute("INSERT INTO tags(path, mask) VALUES(?1, ?2) ON CONFLICT(path) DO UPDATE SET mask = excluded.mask", params![p, mask as i64])
        };
    }

    // ---- folder notes ---------------------------------------------------------

    pub fn note(&self, folder: &Path) -> String {
        self.conn.query_row("SELECT text FROM notes WHERE path = ?1", params![tag_key(folder).to_string_lossy()], |r| r.get(0)).optional().ok().flatten().unwrap_or_default()
    }

    pub fn set_note(&self, folder: &Path, text: &str) {
        let p = tag_key(folder).to_string_lossy().into_owned();
        let _ = if text.trim().is_empty() {
            self.conn.execute("DELETE FROM notes WHERE path = ?1", params![p])
        } else {
            self.conn.execute("INSERT INTO notes(path, text, updated) VALUES(?1, ?2, ?3) ON CONFLICT(path) DO UPDATE SET text = excluded.text, updated = excluded.updated", params![p, text.trim(), ms(SystemTime::now())])
        };
    }

    /// Tags and notes follow an item that was renamed or moved, together with
    /// everything inside it.
    pub fn move_marks(&self, from: &Path, to: &Path) {
        let (from, to) = (tag_key(from), tag_key(to));
        for table in ["tags", "notes"] {
            let Ok(mut stmt) = self.conn.prepare(&format!("SELECT path FROM {table}")) else { continue };
            let hits: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(0)).map(|it| it.flatten().filter(|p| Path::new(p).starts_with(&from)).collect()).unwrap_or_default();
            for old in hits {
                let rest = Path::new(&old).strip_prefix(&from).unwrap_or(Path::new("")).to_path_buf();
                let new = if rest.as_os_str().is_empty() { to.clone() } else { to.join(rest) };
                let _ = self.conn.execute(&format!("UPDATE OR REPLACE {table} SET path = ?1 WHERE path = ?2"), params![new.to_string_lossy(), old]);
            }
        }
    }

    // ---- saved searches ---------------------------------------------------------

    pub fn saved_searches(&self) -> Vec<(String, String)> {
        let Ok(mut stmt) = self.conn.prepare("SELECT name, data FROM saved_searches ORDER BY position, name") else { return vec![] };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn save_search(&self, name: &str, data: &str) {
        let _ = self.conn.execute(
            "INSERT INTO saved_searches(name, data, position) VALUES(?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM saved_searches)) ON CONFLICT(name) DO UPDATE SET data = excluded.data",
            params![name, data],
        );
    }

    pub fn delete_search(&self, name: &str) {
        let _ = self.conn.execute("DELETE FROM saved_searches WHERE name = ?1", params![name]);
    }

    // ---- index roots ------------------------------------------------------

    pub fn index_roots(&self) -> Vec<PathBuf> {
        let Ok(mut stmt) = self.conn.prepare("SELECT path FROM index_roots ORDER BY path") else { return vec![] };
        stmt.query_map([], |r| Ok(PathBuf::from(r.get::<_, String>(0)?))).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn add_index_root(&self, path: &Path) {
        let _ = self.conn.execute("INSERT OR IGNORE INTO index_roots(path) VALUES(?1)", params![path.to_string_lossy()]);
    }

    pub fn remove_index_root(&self, path: &Path) {
        let _ = self.conn.execute("DELETE FROM index_roots WHERE path = ?1", params![path.to_string_lossy()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::jobs::Effect;

    #[test]
    fn settings_bookmarks_recent_workspaces() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.get_i32("theme", 0), 0);
        db.set("theme", "2");
        assert_eq!(db.get_i32("theme", 0), 2);
        db.set_bool("hidden", true);
        assert!(db.get_bool("hidden", false));

        db.add_bookmark(Path::new(r"C:\A"), "A");
        db.add_bookmark(Path::new(r"C:\B"), "B");
        assert!(db.is_bookmarked(Path::new(r"c:\a")));
        db.move_bookmark(Path::new(r"C:\B"), -1);
        assert_eq!(db.bookmarks()[0].1, "B");
        db.remove_bookmark(Path::new(r"C:\B"));
        assert_eq!(db.bookmarks().len(), 1);

        db.touch_recent(Path::new(r"C:\x.txt"), false);
        db.touch_recent(Path::new(r"C:\dir"), true);
        assert_eq!(db.recent(10, None).len(), 2);
        assert_eq!(db.recent(10, Some(true)).len(), 1);
        db.clear_recent();
        assert!(db.recent(10, None).is_empty());

        db.save_workspace("Work", "data1");
        db.save_workspace("__session__", "session");
        assert_eq!(db.workspaces().len(), 1, "internal workspaces are hidden");
        assert_eq!(db.workspace("__session__").as_deref(), Some("session"));
        db.delete_workspace("Work");
        assert!(db.workspaces().is_empty());
    }

    #[test]
    fn folder_views() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.folder_view(Path::new(r"C:\x")).is_none());
        let v = FolderView { view: 2, order: "3-,0+".into(), group: 1, columns: "0:300,3:90".into() };
        db.set_folder_view(Path::new(r"C:\X"), &v);
        assert_eq!(db.folder_view(Path::new(r"c:\x")), Some(v));
        // A view saved by an older version.
        db.conn.execute("INSERT INTO folder_views(path, view, sort, asc, widths, updated) VALUES('C:\\old', 1, 1, 0, '300,150,120,90,150,260', 1)", []).unwrap();
        let old = db.folder_view(Path::new(r"C:\old")).unwrap();
        assert_eq!((old.order.as_str(), old.group, old.view), ("1-", -1, 1));
    }

    #[test]
    fn tags_notes_and_searches() {
        let db = Db::open_in_memory().unwrap();
        let base = Path::new(if cfg!(windows) { r"C:\Work" } else { "/work" });
        let key = |p: PathBuf| tag_key(&p);
        db.set_tags(&key(base.join("plan.txt")), 0b101);
        db.set_tags(&key(base.join("sub").join("a.txt")), 1);
        db.set_note(base, "  Ask before deleting ");
        assert_eq!(db.note(base), "Ask before deleting");
        // Renaming the folder takes everything along; a similar name stays.
        db.set_tags(&key(base.with_file_name("Work2").join("x")), 2);
        let new = base.with_file_name("Projects");
        db.move_marks(base, &new);
        let t = db.tags();
        assert_eq!((t.get(&key(new.join("plan.txt"))), t.get(&key(new.join("sub").join("a.txt")))), (Some(&0b101), Some(&1)));
        assert_eq!((t.get(&key(base.with_file_name("Work2").join("x"))), t.len()), (Some(&2), 3));
        assert_eq!((db.note(&new).as_str(), db.note(base).as_str()), ("Ask before deleting", ""));
        db.set_tags(&key(new.join("plan.txt")), 0);
        assert_eq!(db.tags().len(), 2);
        db.save_search("Big files", "q=size:>1gb");
        db.save_search("Big files", "q=size:>2gb");
        assert_eq!(db.saved_searches(), vec![("Big files".to_string(), "q=size:>2gb".to_string())]);
        db.delete_search("Big files");
        assert!(db.saved_searches().is_empty());
    }

    #[test]
    fn history_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_history(SystemTime::now(), OpKind::Rename, "Renamed a", &[Effect::Moved { from: PathBuf::from(r"C:\a"), to: PathBuf::from(r"C:\b") }]);
        let h = db.history(10);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].id, id);
        assert_eq!(h[0].kind, OpKind::Rename);
        assert!(!h[0].undone);
        db.mark_undone(id);
        assert!(db.history(10)[0].undone);
    }
}
