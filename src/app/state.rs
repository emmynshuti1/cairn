//! Per-pane and per-tab state kept by the controller.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use cairn::analysis::duplicates::DupGroup;
use cairn::analysis::scan::SizeTree;
use cairn::fs::entry::Entry;
use cairn::fs::watcher::Watcher;

use super::model::FileListModel;
use crate::{SearchState, TabKind};

/// Where a tab is. Back/forward history works across all kinds.
#[derive(Clone, Debug, PartialEq)]
pub enum Location {
    Home,
    Folder(PathBuf),
    Search(PathBuf),
    Storage(PathBuf),
    Duplicates(PathBuf),
    Settings,
    RecycleBin,
    /// Inside a ZIP archive: (archive file, folder inside it — "" or "a/b/").
    Archive(PathBuf, String),
}

impl Location {
    pub fn kind(&self) -> TabKind {
        match self {
            Location::Home => TabKind::Home,
            Location::Folder(_) => TabKind::Folder,
            Location::Search(_) => TabKind::Search,
            Location::Storage(_) => TabKind::Storage,
            Location::Duplicates(_) => TabKind::Duplicates,
            Location::Settings => TabKind::Settings,
            Location::RecycleBin => TabKind::Recycle,
            Location::Archive(..) => TabKind::Archive,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Location::Folder(p) | Location::Search(p) | Location::Storage(p) | Location::Duplicates(p) | Location::Archive(p, _) => Some(p),
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Location::Home => "Home".into(),
            Location::Settings => "Settings".into(),
            Location::Folder(p) => cairn::fs::entry::display_name(p),
            Location::Search(p) => format!("Search: {}", cairn::fs::entry::display_name(p)),
            Location::Storage(p) => format!("Storage: {}", cairn::fs::entry::display_name(p)),
            Location::Duplicates(p) => format!("Duplicates: {}", cairn::fs::entry::display_name(p)),
            Location::RecycleBin => "Recycle Bin".into(),
            Location::Archive(p, inner) => {
                let last = inner.trim_end_matches('/').rsplit('/').next().unwrap_or("");
                if last.is_empty() { cairn::fs::entry::display_name(p) } else { last.to_string() }
            }
        }
    }

    /// Compact text form used by sessions and workspaces.
    pub fn encode(&self) -> String {
        match self {
            Location::Home => "home".into(),
            Location::Settings => "settings".into(),
            Location::Folder(p) => format!("folder:{}", p.display()),
            Location::Search(p) => format!("search:{}", p.display()),
            Location::Storage(p) => format!("storage:{}", p.display()),
            Location::Duplicates(p) => format!("dups:{}", p.display()),
            Location::RecycleBin => "recycle".into(),
            Location::Archive(p, inner) => format!("archive:{}|{}", p.display(), inner),
        }
    }

    pub fn decode(s: &str) -> Option<Location> {
        let (k, v) = s.split_once(':').unwrap_or((s, ""));
        let p = || PathBuf::from(v);
        Some(match k {
            "home" => Location::Home,
            "settings" => Location::Settings,
            "folder" => Location::Folder(p()),
            "search" => Location::Search(p()),
            "storage" => Location::Storage(p()),
            "dups" => Location::Duplicates(p()),
            "recycle" => Location::RecycleBin,
            "archive" => {
                let (zip, inner) = v.split_once('|').unwrap_or((v, ""));
                Location::Archive(PathBuf::from(zip), inner.to_string())
            }
            _ => return None,
        })
    }
}

#[derive(Default)]
pub struct SearchData {
    pub state: SearchState,
    pub results: Vec<Entry>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub generation: u64,
}

#[derive(Default)]
pub struct StorageData {
    pub root: String,
    pub tree: Option<SizeTree>,
    pub current: usize,
    pub side_tab: i32,
    pub running: bool,
    pub progress: String,
    pub cancel: Option<Arc<AtomicBool>>,
    pub tile_size: (f32, f32),
    pub generation: u64,
}

#[derive(Default)]
pub struct DupsData {
    pub root: String,
    pub groups: Vec<DupGroup>,
    pub marked: HashSet<(usize, usize)>,
    pub running: bool,
    pub status: String,
    pub cancel: Option<Arc<AtomicBool>>,
    pub has_data: bool,
    pub generation: u64,
}

pub struct Tab {
    pub history: Vec<Location>,
    pub cursor: usize,
    pub view: i32,
    pub sort: i32,
    pub asc: bool,
    pub filter: String,
    pub search: SearchData,
    pub storage: StorageData,
    pub dups: DupsData,
    /// Recycle Bin items listed in this tab (entries point at their data files).
    pub recycle: Vec<cairn::fs::recycle::RecycledItem>,
    /// Cached archive directory for Archive tabs.
    pub archive: Option<std::sync::Arc<Vec<cairn::fs::zip::ZipEntry>>>,
}

impl Tab {
    pub fn new(loc: Location, view: i32) -> Tab {
        Tab { history: vec![loc], cursor: 0, view, sort: 0, asc: true, filter: String::new(), search: SearchData::default(), storage: StorageData::default(), dups: DupsData::default(), recycle: Vec::new(), archive: None }
    }

    pub fn location(&self) -> &Location {
        &self.history[self.cursor]
    }

    pub fn push(&mut self, loc: Location) {
        if self.location() == &loc {
            return;
        }
        self.history.truncate(self.cursor + 1);
        self.history.push(loc);
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.cursor = self.history.len() - 1;
    }

    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    /// The archive and inner folder, for Archive tabs.
    pub fn archive_dir(&self) -> Option<(&Path, &str)> {
        match self.location() {
            Location::Archive(p, inner) => Some((p, inner)),
            _ => None,
        }
    }

    /// The folder this tab is "in" (for paste, new folder, terminal…).
    pub fn folder(&self) -> Option<&Path> {
        match self.location() {
            Location::Folder(p) => Some(p),
            _ => None,
        }
    }
}

pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub model: Rc<FileListModel>,
    pub req_id: u64,
    pub loading: bool,
    pub message: String,
    pub message_is_error: bool,
    pub watcher: Option<Watcher>,
    pub watched: Option<PathBuf>,
    pub renaming: Option<PathBuf>,
    pub rename_text: String,
    pub rename_sel: i32,
    pub scroll_token: i32,
    pub pending_select: Vec<PathBuf>,
    pub free_space: Option<(u64, u64)>,
    pub listed: Option<PathBuf>,
    /// Refreshes keep the old rows until the new listing is complete;
    /// batches are collected here meanwhile.
    pub refresh_buffer: Option<Vec<cairn::fs::entry::Entry>>,
    /// True until the first batch of a streaming (non-refresh) listing.
    pub awaiting_first_batch: bool,
}

impl Pane {
    pub fn new(model: Rc<FileListModel>, first: Location, view: i32) -> Pane {
        Pane {
            tabs: vec![Tab::new(first, view)],
            active: 0,
            model,
            req_id: 0,
            loading: false,
            message: String::new(),
            message_is_error: false,
            watcher: None,
            watched: None,
            renaming: None,
            rename_text: String::new(),
            rename_sel: 0,
            scroll_token: 0,
            pending_select: Vec::new(),
            free_space: None,
            listed: None,
            refresh_buffer: None,
            awaiting_first_batch: false,
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_round_trip() {
        for loc in [
            Location::Home,
            Location::Settings,
            Location::RecycleBin,
            Location::Folder(PathBuf::from(r"C:\a b")),
            Location::Search(PathBuf::from(r"D:\")),
            Location::Duplicates(PathBuf::from(r"E:\x")),
            Location::Archive(PathBuf::from(r"C:\x.zip"), "docs/".into()),
        ] {
            assert_eq!(Location::decode(&loc.encode()), Some(loc));
        }
    }

    #[test]
    fn history_branches() {
        let mut t = Tab::new(Location::Home, 0);
        t.push(Location::Folder(PathBuf::from(r"C:\a")));
        t.push(Location::Folder(PathBuf::from(r"C:\b")));
        t.cursor = 1;
        t.push(Location::Folder(PathBuf::from(r"C:\c")));
        assert_eq!(t.history.len(), 3);
        assert!(!t.can_forward());
        assert_eq!(t.location(), &Location::Folder(PathBuf::from(r"C:\c")));
    }
}
