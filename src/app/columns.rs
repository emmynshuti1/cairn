//! The column view: what stands before and after the pane's own list.

use std::path::{Path, PathBuf};

use cairn::fs::entry::{classify, display_name, Category};

use super::state::Location;
use super::{post, vec_model, App};
use crate::*;

/// Number of the column view among the views (details, list, icons, columns).
pub const VIEW: i32 = 3;
/// More folders up than this are a click away on the first column.
const MAX_BEFORE: usize = 8;
const MAX_ITEMS: usize = 4000;

#[derive(Clone, PartialEq)]
struct Item {
    name: String,
    path: PathBuf,
    category: Category,
    is_dir: bool,
    dimmed: bool,
}

/// The items of a folder in the order of the lists: folders first, by name.
fn read(dir: &Path, hidden: bool, extensions: bool) -> Result<Vec<Item>, String> {
    let mut v: Vec<Item> = Vec::new();
    for e in std::fs::read_dir(cairn::fs::paths::to_long(dir)).map_err(|e| cairn::fs::listing::describe_io_error(&e, dir))?.flatten().take(MAX_ITEMS * 4) {
        let Ok(md) = e.metadata() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let x = cairn::fs::entry::Entry::from_metadata(dir.join(&name), name, &md);
        let dimmed = x.is_hidden() || x.is_system();
        if dimmed && !hidden {
            continue;
        }
        let shown = if extensions || x.is_dir { x.name.clone() } else { cairn::fs::paths::split_name(&x.name, false).0.to_string() };
        v.push(Item { category: if x.is_dir { Category::Folder } else { classify(&x.name) }, name: shown, path: x.path, is_dir: x.is_dir, dimmed });
    }
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| cairn::util::natural_cmp(&a.name, &b.name)));
    v.truncate(MAX_ITEMS);
    Ok(v)
}

fn column(path: &Path, items: Result<Vec<Item>, String>, current: Option<&Path>) -> SideColumn {
    let (items, note) = match items {
        Ok(v) if v.is_empty() => (v, "This folder is empty".to_string()),
        Ok(v) => (v, String::new()),
        Err(e) => (Vec::new(), e),
    };
    let at = current.and_then(|c| items.iter().position(|i| cairn::fs::paths::eq_ignore_case(&i.path, c)));
    SideColumn {
        path: path.to_string_lossy().to_string().into(),
        title: display_name(path).into(),
        current: at.map(|i| i as i32).unwrap_or(-1),
        note: note.into(),
        items: vec_model(items.into_iter().map(|i| SideEntry { name: i.name.into(), path: i.path.to_string_lossy().to_string().into(), category: i.category as i32, is_dir: i.is_dir, dimmed: i.dimmed }).collect()),
    }
}

impl App {
    pub fn in_columns(&self, p: usize) -> bool {
        p < 2 && self.panes[p].tab().look.view == VIEW && matches!(self.panes[p].tab().location(), Location::Folder(_))
    }

    /// Reads the folders above the open one.
    pub fn load_parents(&mut self, p: usize) {
        if !self.in_columns(p) {
            if !self.panes[p].parents.is_empty() {
                self.panes[p].parents.clear();
                self.panes[p].peek = SideColumn::default();
            }
            return;
        }
        let Some(here) = self.panes[p].current_folder() else { return };
        let (hidden, ext) = (self.settings.show_hidden, self.settings.show_extensions);
        std::thread::spawn(move || {
            let chain: Vec<&Path> = here.ancestors().take(MAX_BEFORE + 1).collect();
            // From the outermost folder to the one around the open one.
            let read: Vec<(PathBuf, Result<Vec<Item>, String>, PathBuf)> = chain.windows(2).rev().map(|w| (w[1].to_path_buf(), read(w[1], hidden, ext), w[0].to_path_buf())).collect();
            post(move |app| {
                if !app.in_columns(p) || app.panes[p].current_folder().as_deref() != Some(&here) {
                    return;
                }
                app.panes[p].parents = read.into_iter().map(|(dir, items, next)| column(&dir, items, Some(&next))).collect();
                app.sync_pane(p);
            });
        });
    }

    /// Looks into the selected folder.
    pub fn load_peek(&mut self, p: usize) {
        if !self.in_columns(p) {
            return;
        }
        let sel = self.panes[p].model.selected_entries();
        let wanted = match sel.as_slice() {
            [one] if one.is_dir => one.path.clone(),
            _ => PathBuf::new(),
        };
        if self.panes[p].peek_path == wanted {
            return;
        }
        self.panes[p].peek_path = wanted.clone();
        if wanted.as_os_str().is_empty() {
            self.panes[p].peek = SideColumn::default();
            return;
        }
        let (hidden, ext) = (self.settings.show_hidden, self.settings.show_extensions);
        std::thread::spawn(move || {
            let items = read(&wanted, hidden, ext);
            post(move |app| {
                if app.panes[p].peek_path != wanted {
                    return; // something else was selected meanwhile
                }
                app.panes[p].peek = column(&wanted, items, None);
                app.sync_pane(p);
            });
        });
    }

    /// A click in a column beside the open folder.
    pub fn column_open(&mut self, p: usize, path: PathBuf, is_dir: bool) {
        self.activate_pane(p);
        if is_dir {
            return self.navigate_to(p, Location::Folder(path));
        }
        let Some(dir) = path.parent().map(Path::to_path_buf) else { return };
        self.panes[p].pending_select = vec![path];
        self.navigate_to(p, Location::Folder(dir));
    }

    /// → opens the selected folder with its first item selected.
    pub fn column_enter(&mut self, p: usize) {
        let sel = self.panes[p].model.selected_entries();
        let [one] = sel.as_slice() else { return };
        if one.is_dir {
            let first = std::fs::read_dir(&one.path).is_ok().then(|| read(&one.path, self.settings.show_hidden, true).ok().and_then(|v| v.first().map(|i| i.path.clone()))).flatten();
            self.panes[p].pending_select = first.into_iter().collect();
            self.navigate_to(p, Location::Folder(one.path.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_come_first_and_the_way_is_marked() {
        let d = std::env::temp_dir().join(format!("cairn-columns-{}", std::process::id()));
        for f in ["b", "a10", "a2"] {
            std::fs::create_dir_all(d.join(f)).unwrap();
        }
        std::fs::write(d.join("1.txt"), "x").unwrap();
        let items = read(&d, false, false).unwrap();
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["a2", "a10", "b", "1"]);
        assert_eq!(column(&d, Ok(items), Some(&d.join("b"))).current, 2);
        assert!(read(&d.join("missing"), false, true).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
