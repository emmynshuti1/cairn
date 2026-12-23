//! Context menus, command-bar menus and the command palette.

use std::path::PathBuf;

use slint::{ComponentHandle, SharedString};

use cairn::fs::entry::{display_name, Category};
use cairn::fs::jobs::{JobKind, JobSpec};
use cairn::fs::paths::PathFormat;
use cairn::platform::{clipboard, shell};

use super::commands::{self, COMMANDS};
use super::state::Location;
use super::{vec_model, App};
use crate::*;

#[derive(Default)]
pub struct MenuContext {
    pub pane: usize,
    /// Items the menu acts on (selection, a sidebar place, …).
    pub targets: Vec<PathBuf>,
    pub kind: String,
    pub x: f32,
    pub y: f32,
    /// A choice opened another menu in place of this one.
    pub reopened: bool,
    /// Titles of the entries that can be chosen, for the keyboard.
    pub choices: Vec<Option<String>>,
    /// Titles of entries that came without an icon, for the check of itself.
    pub bare: Vec<String>,
}

#[derive(Clone)]
pub enum PaletteAction {
    Command(&'static str),
    Folder(PathBuf),
    Workspace(String),
    File(PathBuf),
}

/// The icon of a command (see Icons.for-menu), 0 for none.
pub fn icon(id: &str) -> i32 {
    // Entries made for one thing: "new-type:docx", "saved-open:Invoices".
    match id.split_once(':') {
        Some(("new-type", ext)) => {
            use cairn::fs::entry::Category::*;
            return match cairn::fs::entry::classify(&format!("x.{ext}")) {
                Image => 57,
                Code => 52,
                Spreadsheet => 58,
                Text | Document => 27,
                Archive => 12,
                _ => 22,
            };
        }
        Some(("new-own", _)) => return 22,
        Some(("saved-open", _)) => return 1,
        Some(("saved-delete", _)) => return 10,
        Some(("path-format", _)) => return 5,
        Some(("term-new", _)) => return 17,
        Some(("term-install", _)) => return 47,
        Some(("term-default", _)) => return 34,
        _ => {}
    }
    match id {
        "open" | "open-workspace" | "archive-extract-all" => 1,
        "open-with" | "open-other-pane" | "open-new-tab" | "new-window" | "terminal-external" | "reveal" | "shell-menu" => 2,
        "quick-look" | "tag-show" | "toggle-hidden" => 3,
        "cut" => 4,
        "copy" | "copy-to" | "copy-to-other" | "copy-path" | "copy-path-as" | "copy-folder-path" | "copy-original-path" | "copy-folder-path-posix" | "copy-folder-path-wsl" | "copy-paths" => 5,
        "paste" | "paste-into" => 6,
        "move-to" | "move-to-other" => 7,
        "shelf-add" | "shelf-copy" | "shelf-move" | "shelf-clear" | "save-workspace" | "overwrite-workspace" => 8,
        "rename" | "batch-rename" => 9,
        "delete" | "delete-permanent" | "recycle-delete" | "delete-workspace" | "recycle-empty" | "remove-recent" | "clear-recent" => 10,
        "menu:tags" | "tags-rename" => 11,
        "compress" | "extract-here" | "extract-each" | "extract-to" | "archive-extract-to" | "archive-extract-selected" => 12,
        "shortcut-here" | "new-shortcut" => 13,
        "pin" | "unpin" => 14,
        "calc-size" => 15,
        "analyze" | "storage" => 16,
        "terminal" | "terminal-here" | "run-command" => 17,
        "properties" | "folder-properties" => 18,
        "search" | "locks" | "open-location" | "filter" | "zoom-reset" => 19,
        "run-as-admin" => 20,
        "new-folder" => 21,
        "menu:new" | "new-file" | "new-in-documents" => 22,
        "menu:sort" | "menu:then" => 23,
        "menu:view" => 24,
        "refresh" => 25,
        "select-all" | "select-none" | "invert-selection" => 26,
        "folder-note" | "templates-folder" => 27,
        "tidy" => 28,
        "undo" | "recycle-restore" | "columns-reset" => 29,
        "toggle-operations" => 30,
        "settings" | "settings-layout" | "term-settings" => 31,
        "duplicates" | "duplicates-here" => 32,
        "toggle-split" | "compare" | "switch-pane" | "switch-pane-back" => 33,
        "save-search" => 34,
        "palette" => 35,
        "menu:group" => 36,
        "home" => 37,
        "open-file" | "address" | "address-alt" => 38,
        "toggle-preview" => 40,
        "back" | "prev-tab" => 41,
        "forward" | "next-tab" => 42,
        "up" | "bookmark-up" => 43,
        "bookmark-down" => 53,
        "new-tab" | "zoom-in" => 44,
        "zoom-out" => 54,
        "read-aloud" => 56,
        "close-tab" | "tags-clear" => 45,
        "toggle-sidebar" => 46,
        "view-columns" | "menu:columns" | "column-fit" | "column-fit-all" => 55,
        "view-grid" | "icons-bigger" | "icons-smaller" => 24,
        "view-list" | "view-details" => 36,
        "terminal-new" | "terminal-next" | "terminal-prev" => 17,
        "find-in-preview" | "preview-goto" => 40,
        "toggle-theme" | "fullscreen" => 31,
        _ => 0,
    }
}

pub fn item(id: &str, title: &str, shortcut: &str) -> MenuEntry {
    MenuEntry { id: id.into(), title: title.into(), shortcut: shortcut.into(), enabled: true, icon: icon(id), ..Default::default() }
}

pub fn sep() -> MenuEntry {
    MenuEntry { separator: true, ..Default::default() }
}

pub fn danger(mut e: MenuEntry) -> MenuEntry {
    e.danger = true;
    e
}

pub fn checked(title: &str, on: bool) -> String {
    if on { format!("✓  {title}") } else { format!("\u{2003}{title}") /* an em space: could be ticked */ }
}

impl App {
    fn sc(&self, id: &str) -> String {
        self.shortcuts.get(id).map(|c| super::commands::shown(c)).unwrap_or_default()
    }

    pub fn show_menu(&mut self, entries: Vec<MenuEntry>, x: f32, y: f32) {
        self.hide_tip();
        // Drop leading/trailing/double separators.
        let mut clean: Vec<MenuEntry> = Vec::new();
        for e in entries {
            if e.separator && (clean.is_empty() || clean.last().is_some_and(|l| l.separator)) {
                continue;
            }
            clean.push(e);
        }
        while clean.last().is_some_and(|l| l.separator) {
            clean.pop();
        }
        // Ticks have a place of their own, in front of the titles.
        self.menu.bare.clear();
        for e in &mut clean {
            let t = e.title.to_string();
            // An unticked entry stays blank in front; everything else has
            // something there.
            if e.icon == 0 && e.dot == 0 && e.enabled && !e.separator && !t.starts_with(['✓', '\u{2003}']) {
                self.menu.bare.push(t.clone());
            }
            if let Some(rest) = t.strip_prefix('✓') {
                e.checked = true;
                e.title = rest.trim_start().into();
            } else if t.starts_with('\u{2003}') {
                e.title = t.trim_start().into();
                e.icon = 0;
            }
        }
        self.menu.choices = clean.iter().map(|e| (e.enabled && !e.separator).then(|| e.title.to_lowercase())).collect();
        let marks = clean.iter().any(|e| e.icon > 0 || e.checked || e.dot > 0);
        self.menu.x = x;
        self.menu.y = y;
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_menu_entries(vec_model(clean));
        d.set_menu_current(-1);
        d.set_menu_columns(marks);
        d.set_menu_x(x);
        d.set_menu_y(y);
        d.set_menu_visible(true);
        self.window_opened();
    }

    /// The next entry that can be chosen, for the arrow keys (round and round).
    pub fn menu_step(&self, from: i32, dir: i32) -> i32 {
        let n = self.menu.choices.len() as i32;
        let start = if from < 0 && dir < 0 { n } else { from };
        (1..=n).map(|k| (start + dir * k).rem_euclid(n)).find(|&i| self.menu.choices[i as usize].is_some()).unwrap_or(-1)
    }

    /// The next entry that starts with a typed letter.
    pub fn menu_letter(&self, from: i32, letter: &str) -> i32 {
        let n = self.menu.choices.len() as i32;
        let l = letter.to_lowercase();
        (1..=n).map(|k| (from.max(-1) + k).rem_euclid(n)).find(|&i| self.menu.choices[i as usize].as_ref().is_some_and(|t| t.starts_with(&l))).unwrap_or(from)
    }

    pub fn close_menu(&mut self) {
        self.ui().global::<Dialogs>().set_menu_visible(false);
        self.request_list_focus();
    }

    pub fn row_context(&mut self, p: usize, row: usize, x: f32, y: f32) {
        if p > 1 {
            return; // the open/save dialog has no file menu
        }
        self.activate_pane(p);
        if !self.panes[p].model.is_row_selected(row) {
            self.panes[p].model.select_row(row, false, false);
            self.update_status(p);
        }
        let sel = self.panes[p].model.selected_entries();
        if sel.is_empty() {
            return;
        }
        self.menu.pane = p;
        self.menu.targets = sel.iter().map(|e| e.path.clone()).collect();
        self.menu.kind = "selection".into();
        // Recycle Bin and archive items have their own, smaller menus.
        match self.panes[p].tab().location() {
            Location::RecycleBin => {
                let m = vec![
                    item("recycle-restore", if sel.len() == 1 { "Restore" } else { "Restore items" }, ""),
                    danger(item("recycle-delete", "Delete permanently…", "Delete")),
                    sep(),
                    item("open", "Open a copy to look at it", ""),
                    item("copy-original-path", "Copy original location", ""),
                ];
                self.show_menu(m, x, y);
                return;
            }
            Location::Archive(path, _) => {
                let edit = cairn::fs::archive::detect(path).is_some_and(|k| k.editable());
                let mut m = vec![item("open", "Open", "Enter"), item("quick-look", "Quick Look", "Space"), sep(), item("archive-extract-selected", "Extract next to the archive", ""), item("archive-extract-to", "Extract to…", ""), item("copy", "Copy", &self.sc("copy"))];
                if edit {
                    m.extend([sep(), item("paste", "Paste into the archive", &self.sc("paste")), item("new-folder", "New folder", &self.sc("new-folder"))]);
                    if sel.len() == 1 {
                        m.push(item("rename", "Rename…", &self.sc("rename")));
                    }
                    m.push(danger(item("delete", "Delete from the archive…", &self.sc("delete"))));
                }
                m.extend([sep(), item("copy-path", "Copy path inside archive", "")]);
                self.show_menu(m, x, y);
                return;
            }
            _ => {}
        }
        let one = sel.len() == 1;
        let first = &sel[0];
        let all_dirs = sel.iter().all(|e| e.is_dir);
        let in_search = matches!(self.panes[p].tab().location(), Location::Search(_));
        let mut m = vec![item("open", if one && first.is_dir { "Open" } else { "Open" }, "Enter")];
        if all_dirs {
            m.push(item("open-new-tab", "Open in new tab", ""));
            if self.split {
                m.push(item("open-other-pane", "Open in other pane", ""));
            }
        }
        if one && !first.is_dir {
            m.push(item("open-with", "Open with…", ""));
            if first.category == Category::Executable {
                m.push(item("run-as-admin", "Run as administrator", ""));
            }
        }
        // Matches of the filter in subfolders have a place of their own too.
        if in_search || self.panes[p].deep.active {
            m.push(item("open-location", "Open containing folder", ""));
        }
        m.push(item("quick-look", "Quick Look", "Space"));
        let archives = sel.iter().all(|e| !e.is_dir && e.category == Category::Archive) && cairn::fs::archive::detect(&first.path).is_some();
        if archives {
            m.extend([sep(), item("extract-each", if one { "Extract here" } else { "Extract each here" }, ""), item("extract-to", "Extract to…", "")]);
        }
        m.push(sep());
        m.push(item("cut", "Cut", &self.sc("cut")));
        m.push(item("copy", "Copy", &self.sc("copy")));
        if one && first.is_dir && clipboard::has_files() {
            m.push(item("paste-into", "Paste into folder", ""));
        }
        if self.split {
            m.push(item("copy-to-other", "Copy to other pane", &self.sc("copy-to-other")));
            m.push(item("move-to-other", "Move to other pane", &self.sc("move-to-other")));
        }
        m.push(item("copy-to", "Copy to…", &self.sc("copy-to")));
        m.push(item("move-to", "Move to…", &self.sc("move-to")));
        m.push(item("shelf-add", "Put on the shelf", &self.sc("shelf-add")));
        m.push(sep());
        if one {
            m.push(item("rename", "Rename", &self.sc("rename")));
        } else {
            m.push(item("batch-rename", "Rename items…", &self.sc("batch-rename")));
        }
        m.push(item("delete", "Move to Recycle Bin", &self.sc("delete")));
        m.push(danger(item("delete-permanent", "Delete permanently…", &self.sc("delete-permanent"))));
        m.push(sep());
        m.push(item("menu:tags", "Tags…", ""));
        m.push(item("compress", "Compress…", &self.sc("compress")));
        m.push(item("shortcut-here", if cfg!(windows) { "Create shortcut" } else { "Create link" }, ""));
        m.push(item("copy-path", if one { "Copy path" } else { "Copy paths" }, &self.sc("copy-path")));
        m.push(item("copy-path-as", "Copy path as…", ""));
        if all_dirs {
            let pinned = one && self.db.is_bookmarked(&first.path);
            m.push(item(if pinned { "unpin" } else { "pin" }, if pinned { "Unpin from Quick access" } else { "Pin to Quick access" }, ""));
            m.push(item("calc-size", "Calculate size", ""));
            if one {
                m.push(item("analyze", "Analyse storage", ""));
                m.push(item("terminal-here", "Open terminal here", ""));
            }
        }
        m.push(sep());
        m.push(item("locks", "What's using this?", ""));
        if cfg!(windows) {
            m.push(item("reveal", "Show in Windows Explorer", ""));
            m.push(item("shell-menu", "Windows menu…", "Shift+F10"));
        }
        m.push(item("properties", "Properties", &self.sc("properties")));
        self.show_menu(m, x, y);
    }

    pub fn background_context(&mut self, p: usize, x: f32, y: f32) {
        self.activate_pane(p);
        if p > 1 {
            return;
        }
        if let Location::Archive(path, _) = self.panes[p].tab().location() {
            let edit = cairn::fs::archive::detect(path).is_some_and(|k| k.editable());
            let mut m = vec![item("archive-extract-all", "Extract everything", ""), item("archive-extract-to", "Extract to…", ""), sep()];
            if edit {
                m.extend([item("new-folder", "New folder", &self.sc("new-folder")), item("paste", "Paste into the archive", &self.sc("paste")), sep()]);
            }
            m.extend([item("menu:sort", "Sort by…", ""), item("menu:view", "View…", ""), item("select-all", "Select all", &self.sc("select-all"))]);
            self.menu.pane = p;
            self.menu.targets.clear();
            self.menu.kind = "background".into();
            return self.show_menu(m, x, y);
        }
        let Some(folder) = self.panes[p].current_folder() else { return };
        self.menu.pane = p;
        self.menu.targets = vec![folder.clone()];
        self.menu.kind = "background".into();
        let pinned = self.db.is_bookmarked(&folder);
        let noted = !self.db.note(&folder).is_empty();
        let paste = if clipboard::has_files() || clipboard::get_text().is_none_or(|t| t.trim().is_empty()) { "Paste" } else { "Paste text as a file" };
        let m = vec![
            item("new-folder", "New folder", &self.sc("new-folder")),
            item("menu:new", "New…", ""),
            item("paste", paste, &self.sc("paste")),
            sep(),
            item("menu:sort", "Sort by…", ""),
            item("menu:group", "Group by…", ""),
            item("menu:view", "View…", ""),
            item("refresh", "Refresh", &self.sc("refresh")),
            item("select-all", "Select all", &self.sc("select-all")),
            sep(),
            item("terminal-here", "Open terminal here", ""),
            item("terminal-external", "Open terminal in its own window", ""),
            item("run-command", "Run command here…", &self.sc("run-command")),
            item("copy-folder-path", "Copy folder path", ""),
            item(if pinned { "unpin" } else { "pin" }, if pinned { "Unpin folder from Quick access" } else { "Pin folder to Quick access" }, ""),
            sep(),
            item("tidy", "Tidy up this folder…", ""),
            item("folder-note", if noted { "Edit the folder's note…" } else { "Add a note to this folder…" }, ""),
            item("analyze", "Analyse storage here", ""),
            item("folder-properties", "Folder properties", ""),
        ];
        self.show_menu(m, x, y);
    }

    pub fn place_context(&mut self, path: &str, kind: &str, x: f32, y: f32) {
        self.menu.pane = self.active;
        self.menu.targets = vec![PathBuf::from(path)];
        self.menu.kind = kind.to_string();
        let m = match kind {
            "quick" => vec![
                item("open", "Open", ""),
                item("open-new-tab", "Open in new tab", ""),
                sep(),
                item("bookmark-up", "Move up", ""),
                item("bookmark-down", "Move down", ""),
                item("unpin", "Unpin from Quick access", ""),
                sep(),
                item("terminal-here", "Open terminal here", ""),
                item("properties", "Properties", ""),
            ],
            "drive" => vec![item("open", "Open", ""), item("open-new-tab", "Open in new tab", ""), sep(), item("analyze", "Analyse storage", ""), item("duplicates-here", "Find duplicates", ""), item("terminal-here", "Open terminal here", ""), sep(), item("properties", if cfg!(windows) { "Drive properties (Windows)…" } else { "Properties" }, "")],
            "recent" => vec![item("open", "Open", ""), item("open-location", "Open containing folder", ""), sep(), item("remove-recent", "Remove from Recent", ""), item("copy-path", "Copy path", "")],
            "workspace" => vec![item("open-workspace", "Open workspace", ""), item("overwrite-workspace", "Replace with current tabs", ""), danger(item("delete-workspace", "Delete workspace", ""))],
            "saved-search" => vec![item(&format!("saved-open:{path}"), "Open", ""), danger(item(&format!("saved-delete:{path}"), "Remove from the sidebar", ""))],
            k if k.starts_with("tag-") => vec![item("tag-show", "Show everything with this tag", ""), item("tags-rename", "Rename tags…", "")],
            "storage-dir" | "storage-file" => {
                let mut v = vec![item("open", "Open", ""), item("open-location", "Show in folder", "")];
                v.push(sep());
                v.push(item("delete", "Move to Recycle Bin", ""));
                v.push(item("copy-path", "Copy path", ""));
                v.push(item("properties", "Properties", ""));
                v
            }
            _ => return,
        };
        self.show_menu(m, x, y);
    }

    pub fn open_toolbar_menu(&mut self, id: &str, x: f32, y: f32) {
        self.menu.pane = self.active;
        self.menu.targets = self.pane().current_folder().into_iter().collect();
        self.menu.kind = "toolbar".into();
        let m = match id {
            "new" => self.new_menu(),
            "sort" => self.sort_menu(),
            "view" => self.view_menu(),
            "terminal" => vec![
                item("terminal-here", "Open terminal here", ""),
                item("terminal-external", "Open terminal in its own window", ""),
                item("run-command", "Run command here…", &self.sc("run-command")),
                sep(),
                item("copy-folder-path", "Copy folder path", ""),
                item("copy-folder-path-posix", "Copy folder path (Git Bash)", ""),
                item("copy-folder-path-wsl", "Copy folder path (WSL)", ""),
            ],
            "more" => {
                let mut v = vec![item("palette", "Command palette", &self.sc("palette")), sep()];
                if self.ui().global::<LayoutData>().get_bar_tight() {
                    for (id, title) in [("cut", "Cut"), ("copy", "Copy"), ("paste", "Paste"), ("rename", "Rename"), ("delete", "Delete")] {
                        v.push(item(id, title, &self.sc(id)));
                    }
                    v.push(sep());
                }
                v.extend([
                item("select-all", "Select all", &self.sc("select-all")),
                item("select-none", "Select none", ""),
                item("invert-selection", "Invert selection", &self.sc("invert-selection")),
                sep(),
                item("batch-rename", "Rename items…", &self.sc("batch-rename")),
                item("compare", "Compare the two panes…", &self.sc("compare")),
                item("tidy", "Tidy up this folder…", ""),
                item("open-file", "Open file…", &self.sc("open-file")),
                item("calc-size", "Calculate folder sizes", ""),
                item("save-workspace", "Save tabs as workspace…", ""),
                sep(),
                item("search", "Search", &self.sc("search")),
                item("storage", "Analyse storage", ""),
                item("duplicates", "Find duplicates", ""),
                item("toggle-operations", "Operations and history", &self.sc("toggle-operations")),
                item("undo", "Undo last change", &self.sc("undo")),
                sep(),
                item("settings", "Settings", &self.sc("settings")),
                ]);
                v
            }
            _ => return,
        };
        self.show_menu(m, x, y);
    }

    pub fn menu_run(&mut self, id: &str) {
        self.ui().global::<Dialogs>().set_menu_visible(false);
        if self.term_menu_run(id) {
            return;
        }
        if self.list_menu_run(id, self.menu.x, self.menu.y) || self.feature_menu_run(id) {
            if !std::mem::take(&mut self.menu.reopened) {
                self.menu.kind.clear();
                self.request_list_focus();
            }
            return;
        }
        let targets = std::mem::take(&mut self.menu.targets);
        let first = targets.first().cloned();
        let p = self.menu.pane;
        let (x, y) = (self.menu.x, self.menu.y);
        match id {
            "open" if matches!(self.panes[p].tab().location(), Location::RecycleBin) => {
                for t in targets.iter().filter(|t| t.is_file()).take(10) {
                    self.open_file(t);
                }
            }
            "open" => {
                if self.menu.kind == "selection" {
                    let sel = self.panes[p].model.selected_entries();
                    if sel.len() == 1 {
                        self.open_entry(p, &sel[0]);
                    } else {
                        for e in sel.iter().filter(|e| !e.is_dir).take(20) {
                            self.open_file(&e.path);
                        }
                    }
                } else if let Some(t) = first {
                    if t.is_dir() {
                        self.navigate_to(p, Location::Folder(t));
                    } else {
                        self.open_file(&t);
                    }
                }
            }
            "open-new-tab" => {
                for t in targets.iter().filter(|t| t.is_dir()).take(10) {
                    self.new_tab(p, Location::Folder(t.clone()));
                }
            }
            "open-other-pane" => {
                if let Some(t) = first {
                    self.navigate_to(1 - p, Location::Folder(t));
                }
            }
            "open-with" => {
                if let Some(t) = first {
                    if let Err(e) = shell::open_with(&t) {
                        self.error(e);
                    }
                }
            }
            "run-as-admin" => {
                if let Some(t) = first {
                    if let Err(e) = shell::run_as_admin(&t) {
                        self.error(e);
                    }
                }
            }
            "open-location" => {
                if let Some(t) = first {
                    if let Some(parent) = t.parent() {
                        self.panes[p].pending_select = vec![t.clone()];
                        let loc = Location::Folder(parent.to_path_buf());
                        if matches!(self.panes[p].tab().location(), Location::Folder(_)) {
                            self.navigate_to(p, loc);
                        } else {
                            self.new_tab(p, loc);
                            self.panes[p].pending_select = vec![t];
                        }
                    }
                }
            }
            "paste-into" => self.paste(first),
            "copy-path" => {
                if self.menu.kind == "selection" {
                    self.copy_paths(PathFormat::Windows);
                } else if let Some(t) = first {
                    let _ = clipboard::set_text(&t.to_string_lossy());
                    self.toast(format!("Copied {}", t.display()), 1, None);
                }
            }
            "copy-path-as" => {
                self.menu.targets = targets;
                let m = [PathFormat::Windows, PathFormat::Quoted, PathFormat::Posix, PathFormat::Wsl, PathFormat::Uri, PathFormat::Escaped, PathFormat::NameOnly]
                    .iter()
                    .map(|f| item(&format!("path-format:{}", *f as u8), f.label(), ""))
                    .collect();
                self.show_menu(m, x, y);
                return;
            }
            id if id.starts_with("path-format:") => {
                let fmt = match id.trim_start_matches("path-format:") {
                    "1" => PathFormat::Quoted,
                    "2" => PathFormat::Posix,
                    "3" => PathFormat::Wsl,
                    "4" => PathFormat::Uri,
                    "5" => PathFormat::Escaped,
                    "6" => PathFormat::NameOnly,
                    _ => PathFormat::Windows,
                };
                let text = targets.iter().map(|t| cairn::fs::paths::format_path(t, fmt)).collect::<Vec<_>>().join("\r\n");
                match clipboard::set_text(&text) {
                    Ok(()) => self.toast(format!("Copied {}", if targets.len() == 1 { text } else { format!("{} paths", targets.len()) }), 1, None),
                    Err(e) => self.error(e),
                }
            }
            "copy-folder-path" | "copy-folder-path-posix" | "copy-folder-path-wsl" => {
                if let Some(t) = first {
                    let fmt = match id {
                        "copy-folder-path-posix" => PathFormat::Posix,
                        "copy-folder-path-wsl" => PathFormat::Wsl,
                        _ => PathFormat::Windows,
                    };
                    let text = cairn::fs::paths::format_path(&t, fmt);
                    let _ = clipboard::set_text(&text);
                    self.toast(format!("Copied {text}"), 1, None);
                }
            }
            "pin" => {
                for t in targets.iter().filter(|t| t.is_dir()) {
                    self.db.add_bookmark(t, &display_name(t));
                }
                self.refresh_home();
                self.toast("Pinned to Quick access", 1, None);
            }
            "unpin" => {
                for t in &targets {
                    self.db.remove_bookmark(t);
                }
                self.refresh_home();
            }
            "bookmark-up" | "bookmark-down" => {
                if let Some(t) = first {
                    self.db.move_bookmark(&t, if id == "bookmark-up" { -1 } else { 1 });
                    self.refresh_home();
                }
            }
            "analyze" => {
                if let Some(t) = first {
                    self.new_tab(p, Location::Storage(t.clone()));
                    self.storage_scan(p, &t.to_string_lossy());
                }
            }
            "duplicates-here" => {
                if let Some(t) = first {
                    self.new_tab(p, Location::Duplicates(t));
                }
            }
            "terminal-here" => {
                if let Some(t) = first {
                    self.term_open_here(t);
                }
            }
            "properties" if self.menu.kind == "selection" => self.open_properties(targets),
            "properties" => {
                if let Some(t) = first {
                    if self.menu.kind == "drive" {
                        if let Err(e) = shell::properties(&t) {
                            self.error(e);
                        }
                    } else {
                        self.open_properties(vec![t]);
                    }
                }
            }
            "shell-menu" => {
                let owner = clipboard::owner_window();
                let paths = if targets.is_empty() { self.selected_paths() } else { targets.clone() };
                // Items must share a folder for the shell to build one menu.
                let parent = paths.first().and_then(|p| p.parent().map(|x| x.to_path_buf()));
                let same: Vec<PathBuf> = paths.into_iter().filter(|p| p.parent().map(|x| x.to_path_buf()) == parent).collect();
                let (_, shift) = shell::modifier_keys();
                match cairn::platform::context_menu::show(owner, &same, shift) {
                    Ok(true) => {
                        if let Some(dir) = parent {
                            self.refresh_folders(&[dir]);
                        }
                    }
                    Ok(false) => {}
                    Err(e) => self.error(e),
                }
            }
            "copy-original-path" => {
                let items: Vec<String> = self.pane().tab().recycle.iter().filter(|i| targets.contains(&i.data_file)).map(|i| i.original.to_string_lossy().to_string()).collect();
                if !items.is_empty() {
                    let _ = clipboard::set_text(&items.join("\r\n"));
                    self.toast("Copied the original location", 1, None);
                }
            }
            "folder-properties" => {
                if let Some(t) = first {
                    self.open_properties(vec![t]);
                }
            }
            "remove-recent" => {
                if let Some(t) = first {
                    self.db.remove_recent(&t);
                    self.refresh_home();
                }
            }
            "open-workspace" => {
                if let Some(t) = first {
                    self.open_workspace(&t.to_string_lossy());
                }
            }
            "overwrite-workspace" => {
                if let Some(t) = first {
                    let data = self.encode_layout();
                    self.db.save_workspace(&t.to_string_lossy(), &data);
                    self.refresh_home();
                    self.toast("Workspace updated", 1, None);
                }
            }
            "delete-workspace" => {
                if let Some(t) = first {
                    self.db.delete_workspace(&t.to_string_lossy());
                    self.refresh_home();
                }
            }
            "delete" if self.menu.kind.starts_with("storage") => {
                self.delete_paths(targets, false);
            }
            "folders-first" => {
                self.settings.folders_first = !self.settings.folders_first;
                self.db.set_bool("folders-first", self.settings.folders_first);
                self.ui().global::<Prefs>().set_folders_first(self.settings.folders_first);
                self.reapply_view_options();
            }
            "toggle-extensions" => {
                self.settings.show_extensions = !self.settings.show_extensions;
                self.db.set_bool("show-extensions", self.settings.show_extensions);
                self.ui().global::<Prefs>().set_show_extensions(self.settings.show_extensions);
                self.reapply_view_options();
            }
            "toggle-compact" => {
                let ui = self.ui();
                let pr = ui.global::<Prefs>();
                pr.set_compact(!pr.get_compact());
                self.setting_changed("compact");
            }
            "copy-to-other" | "move-to-other" if self.menu.kind == "selection" => {
                let other = 1 - p;
                if let Some(dest) = self.panes[other].current_folder() {
                    let kind = if id == "copy-to-other" { JobKind::Copy } else { JobKind::Move };
                    self.submit_job(JobSpec::new(kind, targets, Some(dest), self.conflict_policy()));
                }
            }
            "delete" | "delete-permanent" if self.menu.kind == "selection" => {
                self.delete_paths(targets, id == "delete-permanent");
            }
            other => {
                // Everything else is a regular command acting on the selection.
                let cmd = other.to_string();
                self.run_command(&cmd);
            }
        }
        self.menu.kind.clear();
        self.request_list_focus();
    }

    // ---- command palette ----------------------------------------------------------

    pub fn open_palette(&mut self) {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_palette_query(SharedString::default());
        d.set_palette_selected(0);
        d.set_palette_visible(true);
        self.window_opened();
        self.palette_filter("");
    }

    /// Commands, places, recent items and, with an index, every file.
    pub fn palette_filter(&mut self, query: &str) {
        let query = query.trim();
        let mut scored: Vec<(i32, PaletteItem, PaletteAction)> = Vec::new();
        let used: Vec<String> = self.db.get("palette-used").unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(String::from).collect();
        for c in COMMANDS.iter().filter(|c| c.id != "palette" && !c.id.ends_with("-alt")) {
            if let Some(s) = commands::fuzzy_score(query, c.title) {
                let shortcut = self.shortcuts.get(c.id).cloned().unwrap_or_default();
                let recent = used.iter().position(|u| u == c.id);
                // What was used last comes first.
                let bonus = recent.map(|i| 40 - 4 * i as i32).unwrap_or(0);
                let detail = if recent.is_some() && query.is_empty() { "Used recently" } else { "" };
                scored.push((s + 5 + bonus, PaletteItem { title: c.title.into(), detail: detail.into(), shortcut: shortcut.into(), icon: icon(c.id), category: -1 }, PaletteAction::Command(c.id)));
            }
        }
        let place = |title: &str, path: &std::path::Path, note: &str, category: i32| PaletteItem { title: title.into(), detail: path.to_string_lossy().to_string().into(), shortcut: note.into(), icon: 0, category };
        if !query.is_empty() {
            for (path, label) in self.db.bookmarks() {
                if let Some(s) = commands::fuzzy_score(query, &label) {
                    scored.push((s + 8, place(&label, &path, "Quick access", 0), PaletteAction::Folder(path)));
                }
            }
            for r in self.db.recent(60, None) {
                let name = display_name(&r.path);
                if let Some(s) = commands::fuzzy_score(query, &name) {
                    let category = if r.is_dir { 0 } else { cairn::fs::entry::classify(&name) as i32 };
                    let action = if r.is_dir { PaletteAction::Folder(r.path.clone()) } else { PaletteAction::File(r.path.clone()) };
                    scored.push((s + 6, place(&name, &r.path, "Recent", category), action));
                }
            }
            for w in self.db.workspaces() {
                if let Some(s) = commands::fuzzy_score(query, &w.name) {
                    let i = PaletteItem { title: w.name.clone().into(), detail: "Workspace".into(), shortcut: SharedString::default(), icon: icon("save-workspace"), category: -1 };
                    scored.push((s + 5, i, PaletteAction::Workspace(w.name)));
                }
            }
        }
        if query.is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase())));
        } else {
            // Loose matches only help when nothing has the text in its name.
            let q = query.to_lowercase();
            let exact = |t: &str| t.to_lowercase().contains(&q);
            if scored.iter().any(|x| exact(&x.1.title)) {
                scored.retain(|x| exact(&x.1.title));
            }
            // What starts with the text, or has a word that does, comes first.
            let starts = |t: &str| t.to_lowercase().split(|ch: char| !ch.is_alphanumeric()).any(|w| w.starts_with(&q));
            scored.sort_by(|a, b| starts(&b.1.title).cmp(&starts(&a.1.title)).then(b.0.cmp(&a.0)));
            // Files from the index follow, so this stays short.
            scored.truncate(if self.index_ready() { 6 } else { 14 });
        }
        self.show_palette(scored.into_iter().map(|(_, i, a)| (i, a)).collect(), true);
        self.palette_files(query);
    }

    fn show_palette(&mut self, items: Vec<(PaletteItem, PaletteAction)>, to_top: bool) {
        self.palette = items.iter().map(|(_, a)| a.clone()).collect();
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_palette_items(vec_model(items.into_iter().map(|(i, _)| i).collect()));
        if to_top {
            d.set_palette_selected(0);
        }
    }

    /// Files and folders anywhere on the computer, from the index.
    fn palette_files(&mut self, query: &str) {
        use std::sync::atomic::{AtomicBool, Ordering};
        if let Some(c) = self.palette_search.take() {
            c.store(true, Ordering::Relaxed);
        }
        let ready = self.index_ready();
        self.ui().global::<Dialogs>().set_palette_note(if ready { SharedString::default() } else { "Index a drive in Settings → Search & index to find every file here.".into() });
        if query.chars().count() < 2 || !ready {
            return;
        }
        let Ok(q) = cairn::search::query::parse(query, std::time::SystemTime::now()) else { return };
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        self.palette_search = Some(cancel.clone());
        let (db, asked) = (self.data_dir.join("index.db"), query.to_string());
        std::thread::spawn(move || {
            // Typing goes on: only the last text is looked for.
            std::thread::sleep(std::time::Duration::from_millis(120));
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok(mut found) = cairn::search::index::search(&db, &q, None, 400, &cancel) else { return };
            let lower = asked.to_lowercase();
            // Names that start with the text, then short paths.
            found.sort_by_key(|e| {
                let n = e.name.to_lowercase();
                (n != lower && !n.starts_with(&format!("{lower}.")), !n.starts_with(&lower), e.path.components().count(), n.len())
            });
            found.truncate(40);
            super::post(move |app| {
                use slint::Model;
                let ui = app.ui();
                let d = ui.global::<Dialogs>();
                if cancel.load(Ordering::Relaxed) || !d.get_palette_visible() {
                    return;
                }
                let mut all: Vec<(PaletteItem, PaletteAction)> = d.get_palette_items().iter().zip(app.palette.iter().cloned()).collect();
                for e in found {
                    if app.palette.iter().any(|a| matches!(a, PaletteAction::File(p) | PaletteAction::Folder(p) if *p == e.path)) {
                        continue;
                    }
                    let folder = e.path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                    let i = PaletteItem { title: e.name.as_str().into(), detail: folder.into(), shortcut: SharedString::default(), icon: 0, category: e.category as i32 };
                    all.push((i, if e.is_dir { PaletteAction::Folder(e.path) } else { PaletteAction::File(e.path) }));
                }
                app.show_palette(all, false);
            });
        });
    }

    /// `show`: goes to the folder of a file instead of opening it (Ctrl+Enter).
    pub fn palette_run(&mut self, index: i32, show: bool) {
        let action = self.palette.get(index.max(0) as usize).cloned();
        self.palette_close();
        match action {
            Some(PaletteAction::Command(id)) => {
                let mut used: Vec<String> = self.db.get("palette-used").unwrap_or_default().split(',').filter(|s| !s.is_empty() && *s != id).map(String::from).collect();
                used.insert(0, id.to_string());
                used.truncate(6);
                self.db.set("palette-used", &used.join(","));
                self.run_command(id)
            }
            Some(PaletteAction::Folder(p) | PaletteAction::File(p)) if show => {
                if let Some(d) = p.parent().map(std::path::Path::to_path_buf) {
                    let a = self.active;
                    self.panes[a].pending_select = vec![p];
                    self.navigate_to(a, Location::Folder(d));
                }
            }
            Some(PaletteAction::Folder(p)) => self.navigate_to(self.active, Location::Folder(p)),
            Some(PaletteAction::File(p)) => self.open_file(&p),
            Some(PaletteAction::Workspace(w)) => self.open_workspace(&w),
            None => {}
        }
    }

    pub fn palette_close(&mut self) {
        self.ui().global::<Dialogs>().set_palette_visible(false);
        self.request_list_focus();
    }
}

