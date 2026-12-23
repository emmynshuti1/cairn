//! Smaller features that work on the current folder or selection: the New
//! menu, pasting text and pictures as files, the shelf, tidying up, Quick
//! Look, programs that use a file, details columns, Git status, saved
//! searches, folder notes, tag names and finding settings.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use slint::{ComponentHandle, SharedString};

use cairn::db::Db;
use cairn::fs::columns::{Col, TAG_COUNT};
use cairn::fs::entry::{display_name, extension_of, Category, Entry};
use cairn::fs::history::OpKind;
use cairn::fs::jobs::{Effect, JobKind, JobReport, JobSpec};
use cairn::fs::{archive, git, paths, recycle, templates, tidy};
use cairn::platform::{clipboard, fileinfo, shell};
use cairn::search::live;
use cairn::util::plural;

use super::menus::{item, sep};
use super::picker::{Ask, Want};
use super::state::Location;
use super::{post, vec_model, with_app, App, InputPurpose, ToastAction};
use crate::*;

const TAG_DEFAULTS: [&str; TAG_COUNT] = ["Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Grey"];

pub fn tag_names(db: &Db) -> Vec<String> {
    (0..TAG_COUNT).map(|i| db.get(&format!("tag-name-{i}")).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| TAG_DEFAULTS[i].into())).collect()
}

/// A tidy-up that is being looked at.
pub struct TidyPlan {
    dir: PathBuf,
    plan: tidy::Plan,
}

/// What can be found in Settings: title, words that also find it, section.
const SETTINGS: &[(&str, &str, i32)] = &[
    ("Theme and colours", "dark light mode appearance accent look", 0),
    ("Font and text size", "letters bigger smaller", 0),
    ("Background picture", "wallpaper image", 0),
    ("Rounded corners", "shape square", 0),
    ("Folder colour and icons", "system icons", 0),
    ("Zoom", "larger smaller magnify ctrl wheel percent", 8),
    ("High contrast", "accessibility black white vision", 8),
    ("Bold text and larger buttons", "accessibility big touch", 8),
    ("Colours that everyone can tell apart", "colour blind red green accessibility", 8),
    ("Less movement", "animation motion accessibility", 8),
    ("Open with a single click", "double click accessibility", 8),
    ("Read aloud", "speech voice narrator accessibility", 8),
    ("How long messages stay", "toast notification accessibility", 8),
    ("Opening", "splash start animation", 7),
    ("When Cairn opens", "startup maximised window size", 7),
    ("Start page", "home last session folder startup", 7),
    ("Open Cairn from anywhere", "shortcut hotkey win+e default file manager", 2),
    ("Sidebar sections", "quick access drives tools tags left right", 7),
    ("What Home shows", "recent workspaces tips greeting name", 7),
    ("Toolbar buttons", "command bar labels", 7),
    ("Status bar", "bottom", 7),
    ("Hidden files", "show hide", 1),
    ("File extensions", "show hide", 1),
    ("Folders first", "sort order", 1),
    ("Folder sizes", "calculate automatically", 1),
    ("Git status", "repository changes developer", 1),
    ("Filter looks in subfolders", "search deep recursive", 1),
    ("Ask before moving to the Recycle Bin", "delete confirm", 1),
    ("Files that already exist", "conflict replace keep both skip copy", 1),
    ("New folders open as", "view details list grid", 1),
    ("Keyboard shortcuts", "keys chord", 2),
    ("Search index", "drive folders fast live update", 3),
    ("Search threads", "speed", 3),
    ("Terminal shells", "powershell command prompt git bash wsl kali ubuntu cloud", 4),
    ("Terminal colours and font", "scheme", 4),
    ("Previews", "limit size pane", 5),
    ("About Cairn", "version data folder licence", 6),
];

/// Text worth a special file type when it is pasted.
fn pasted_name(text: &str) -> &'static str {
    let t = text.trim();
    let one_line = !t.contains('\n');
    if one_line && (t.starts_with("http://") || t.starts_with("https://")) && !t.contains(' ') {
        "Link.url"
    } else if t.starts_with("<!DOCTYPE html") || t.starts_with("<html") {
        "Pasted page.html"
    } else if t.starts_with("<svg") || (t.starts_with("<?xml") && t.contains("<svg")) {
        "Pasted picture.svg"
    } else if t.starts_with("<?xml") {
        "Pasted data.xml"
    } else if (t.starts_with('{') && t.ends_with('}') || t.starts_with('[') && t.ends_with(']')) && t.contains(':') && t.contains('"') {
        "Pasted data.json"
    } else if t.starts_with("# ") || t.contains("\n## ") {
        "Pasted text.md"
    } else {
        "Pasted text.txt"
    }
}

fn pasted_content(name: &str, text: &str) -> Vec<u8> {
    if name.ends_with(".url") { format!("[InternetShortcut]\r\nURL={}\r\n", text.trim()).into_bytes() } else { text.as_bytes().to_vec() }
}

impl App {
    // ---- New ---------------------------------------------------------------------------

    fn templates_dir(&self) -> PathBuf {
        self.data_dir.join("Templates")
    }

    pub fn new_menu(&self) -> Vec<MenuEntry> {
        let sc = |id: &str| self.shortcuts.get(id).cloned().unwrap_or_default();
        if !matches!(self.pane().tab().location(), Location::Folder(_) | Location::Archive(..)) {
            // Nowhere to create something here: say where it would go.
            return vec![item("new-tab", "Tab", &sc("new-tab")), item("new-window", "Window", ""), sep(), item("new-in-documents", "File in Documents…", "")];
        }
        let mut m = vec![item("new-folder", "Folder", &sc("new-folder"))];
        if matches!(self.pane().tab().location(), Location::Archive(..)) {
            return m;
        }
        m.push(item("new-shortcut", if cfg!(windows) { "Shortcut…" } else { "Link…" }, ""));
        m.push(sep());
        for e in templates::COMMON {
            if let Some(t) = templates::by_ext(e) {
                m.push(item(&format!("new-type:{e}"), t.label, ""));
            }
        }
        let own = templates::own(&self.templates_dir());
        if !own.is_empty() {
            m.push(sep());
            m.extend(own.iter().take(12).enumerate().map(|(i, p)| item(&format!("new-own:{i}"), paths::split_name(&display_name(p), false).0, "")));
        }
        m.extend([sep(), item("new-file", "Other file…", &sc("new-file")), item("templates-folder", "My templates…", "")]);
        m
    }

    /// The dialog with a name and a list of file types.
    pub fn open_new_file(&mut self, ext: Option<&str>) {
        let dir = self.pane().current_folder().or_else(|| shell::known_folder(shell::KnownFolder::Documents));
        let Some(dir) = dir else { return self.error("Open a folder first.") };
        let ui = self.ui();
        let o = ui.global::<NewFileData>();
        let types: Vec<NewType> = templates::TYPES.iter().map(|t| NewType { label: t.label.into(), ext: t.ext.into(), group: t.group.into(), category: t.category().as_i32() }).collect();
        let at = ext.and_then(|e| templates::TYPES.iter().position(|t| t.ext == e)).unwrap_or(self.db.get_i32("new-type", 0).clamp(0, templates::TYPES.len() as i32 - 1) as usize);
        o.set_types(vec_model(types));
        o.set_selected(at as i32);
        o.set_filter("".into());
        o.set_folder(dir.display().to_string().into());
        let name = display_name(&paths::unique_target(&dir, &format!("New {}.{}", templates::TYPES[at].label.to_lowercase().replace('/', " "), templates::TYPES[at].ext), false));
        o.set_name(paths::split_name(&name, false).0.into());
        self.new_file_dir = Some(dir);
        self.new_file_changed();
        ui.global::<Overlays>().set_newfile_visible(true);
        self.window_opened();
    }

    /// The full name: an extension typed by hand wins over the list.
    fn new_file_name(&self) -> String {
        let ui = self.ui();
        let o = ui.global::<NewFileData>();
        let name = o.get_name().trim().to_string();
        let ext = templates::TYPES.get(o.get_selected().max(0) as usize).map(|t| t.ext).unwrap_or("txt");
        let typed = extension_of(&name);
        let known = !typed.is_empty() && (typed == ext || templates::by_ext(&typed).is_some() || o.get_any_ext());
        if known || name.is_empty() { name } else { format!("{name}.{ext}") }
    }

    fn new_file_changed(&mut self) {
        let Some(dir) = self.new_file_dir.clone() else { return };
        let name = self.new_file_name();
        let error = match paths::validate_name(&name) {
            Err(e) => e,
            Ok(()) if paths::exists_no_follow(&dir.join(&name)) => "A file with this name already exists here.".into(),
            Ok(()) => String::new(),
        };
        let ui = self.ui();
        let o = ui.global::<NewFileData>();
        o.set_result(name.into());
        o.set_error(error.into());
    }

    /// The next or previous type the filter leaves over.
    fn new_file_step(&mut self, down: bool) {
        let ui = self.ui();
        let o = ui.global::<NewFileData>();
        let filter = o.get_filter();
        // Rows are 30 high, the first of a group has its title above.
        let (mut shown, mut y, mut group) = (Vec::new(), 0.0, SharedString::default());
        for (i, t) in super::model_vec(&o.get_types()).into_iter().enumerate() {
            if !o.invoke_hit(filter.clone(), format!("{} {} {}", t.label, t.ext, t.group).into()) {
                continue;
            }
            if filter.is_empty() && (i == 0 || group != t.group) {
                y += 26.0;
            }
            group = t.group;
            shown.push((i as i32, y));
            y += 30.0;
        }
        let now = o.get_selected();
        let at = shown.iter().position(|s| s.0 == now);
        let to = match (at, down) {
            (None, _) => 0,
            (Some(n), true) => (n + 1).min(shown.len().saturating_sub(1)),
            (Some(n), false) => n.saturating_sub(1),
        };
        if let Some(&(i, y)) = shown.get(to) {
            o.set_selected(i);
            o.set_shown_at(y * ui.global::<Theme>().get_grow());
            o.set_shown_round(o.get_shown_round() + 1);
            self.new_file_changed();
        }
    }

    fn new_file_action(&mut self, act: &str) {
        if act == "changed" {
            return self.new_file_changed();
        }
        if act == "next" || act == "previous" {
            return self.new_file_step(act == "next");
        }
        let ui = self.ui();
        if act == "ok" {
            let o = ui.global::<NewFileData>();
            if !o.get_error().is_empty() {
                return;
            }
            self.db.set("new-type", &o.get_selected().to_string());
            let (name, dir) = (self.new_file_name(), self.new_file_dir.clone());
            let open = o.get_open_after();
            if let Some(dir) = dir {
                let content = templates::content_for(&name);
                if let Some(p) = self.create_file(&dir, &name, &content) {
                    if open {
                        self.open_file(&p);
                    }
                }
            }
        }
        self.new_file_dir = None;
        ui.global::<Overlays>().set_newfile_visible(false);
        self.request_list_focus();
    }

    /// Creates a file that doesn't exist yet, remembers it for undo and
    /// selects it.
    pub fn create_file(&mut self, dir: &Path, name: &str, content: &[u8]) -> Option<PathBuf> {
        use std::io::Write;
        let path = dir.join(name);
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(paths::to_long(&path)).and_then(|mut f| f.write_all(content));
        match made {
            Ok(()) => {
                self.record(OpKind::NewFile, format!("Created file \"{name}\""), vec![Effect::Created(path.clone())]);
                self.select_after_refresh(dir, path.clone());
                Some(path)
            }
            Err(e) => {
                self.error_in(dir, cairn::fs::listing::describe_create_error(&e, &path));
                None
            }
        }
    }

    /// Creates a common type at once and lets its name be typed in the list.
    fn new_of_type(&mut self, name: &str, content: Vec<u8>) {
        let Some(dir) = self.pane().current_folder() else { return };
        let name = display_name(&paths::unique_target(&dir, name, false));
        if let Some(p) = self.create_file(&dir, &name, &content) {
            self.rename_when_listed = Some(p);
        }
    }

    /// Called after a listing: starts the name box of a file just created.
    pub fn rename_new_item(&mut self, p: usize) {
        let Some(path) = self.rename_when_listed.clone() else { return };
        if self.panes[p].model.row_of_path(&path).is_some() {
            self.rename_when_listed = None;
            self.panes[p].model.select_paths_public(&[path]);
            if p == self.active {
                self.begin_rename();
            }
        }
    }

    fn new_shortcut(&mut self) {
        let Some(dir) = self.pane().current_folder() else { return };
        self.pick(Ask::new(Want::File, "Which file should the shortcut open?", "Create shortcut"), move |a, v| a.make_shortcuts(&v, &dir));
    }

    fn make_shortcuts(&mut self, targets: &[PathBuf], dir: &Path) {
        let mut made = Vec::new();
        for t in targets {
            let name = display_name(t).replace(['\\', ':', '/'], "");
            let name = if cfg!(windows) { format!("{} - Shortcut.lnk", paths::split_name(&name, t.is_dir()).0) } else { format!("Link to {name}") };
            let link = paths::unique_target(dir, &name, false);
            match fileinfo::create_shortcut(&link, t) {
                Ok(()) => made.push(link),
                Err(e) => return self.error_in(dir, format!("The shortcut couldn't be made: {e}.")),
            }
        }
        let Some(first) = made.first().cloned() else { return };
        self.record(OpKind::NewFile, format!("Created {}", plural(made.len() as u64, "shortcut", "shortcuts")), made.into_iter().map(Effect::Created).collect());
        self.select_after_refresh(dir, first);
    }

    /// Text or a picture on the clipboard becomes a file.
    pub fn paste_as_file(&mut self, dir: PathBuf) {
        if let Some(text) = clipboard::get_text().filter(|t| !t.trim().is_empty()) {
            let name = pasted_name(&text);
            let free = display_name(&paths::unique_target(&dir, name, false));
            if self.create_file(&dir, &free, &pasted_content(name, &text)).is_some() {
                let id = self.history.first().map(|h| h.id).unwrap_or(0);
                self.toast(format!("The copied text is now \"{free}\""), 1, Some(("Undo", ToastAction::Undo(id))));
            }
            return;
        }
        std::thread::spawn(move || {
            let png = clipboard::get_image().and_then(|img| {
                let mut out = std::io::Cursor::new(Vec::new());
                image::RgbaImage::from_raw(img.width, img.height, img.pixels)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
                Some(out.into_inner())
            });
            post(move |app| match png {
                Some(data) => {
                    let free = display_name(&paths::unique_target(&dir, "Pasted picture.png", false));
                    if app.create_file(&dir, &free, &data).is_some() {
                        let id = app.history.first().map(|h| h.id).unwrap_or(0);
                        app.toast(format!("The copied picture is now \"{free}\""), 1, Some(("Undo", ToastAction::Undo(id))));
                    }
                }
                None => app.toast("The clipboard has nothing to paste here.", 0, None),
            });
        });
    }

    // ---- commands ----------------------------------------------------------------------------

    /// Commands of this module; returns whether `id` was one.
    pub fn feature_command(&mut self, id: &str) -> bool {
        match id {
            "shelf-add" => {
                let v = self.selected_paths();
                self.shelf_add(v);
            }
            "shelf-copy" => self.shelf_drop(JobKind::Copy),
            "shelf-move" => self.shelf_drop(JobKind::Move),
            "shelf-clear" => {
                self.shelf.clear();
                self.sync_shelf();
            }
            "compare" => self.open_compare(),
            "tidy" => self.open_tidy(),
            "quick-look" => self.quick_look(),
            "locks" => {
                let v = self.selected_paths();
                self.show_locks(v);
            }
            "folder-note" => self.open_note(),
            "save-search" => self.save_search(),
            "compress" => {
                let v = self.selected_paths();
                if !v.is_empty() {
                    self.open_pack(v);
                }
            }
            "extract-here" => {
                let v: Vec<PathBuf> = self.selected_paths().into_iter().filter(|p| archive::detect(p).is_some()).collect();
                self.extract_files(v, None);
            }
            "open-file" => {
                self.pick(Ask::new(Want::Files, "Open", "Open"), |a, v| {
                    for p in v.iter().take(20) {
                        a.open_file(p);
                    }
                });
            }
            "copy-to" | "move-to" => {
                let v = self.selected_paths();
                if v.is_empty() {
                    return true;
                }
                let kind = if id == "copy-to" { JobKind::Copy } else { JobKind::Move };
                let title = format!("{} {} to…", if kind == JobKind::Copy { "Copy" } else { "Move" }, if v.len() == 1 { format!("\"{}\"", display_name(&v[0])) } else { format!("{} items", v.len()) });
                let ok = if kind == JobKind::Copy { "Copy here" } else { "Move here" };
                self.pick(Ask::new(Want::Folder, &title, ok), move |a, to| {
                    if let Some(d) = to.into_iter().next() {
                        let policy = a.conflict_policy();
                        a.submit_job(JobSpec::new(kind, v, Some(d), policy));
                    }
                });
            }
            "new-window" => {
                if let Ok(exe) = std::env::current_exe() {
                    if !cairn::dry::held("new window") {
                        let _ = std::process::Command::new(exe).arg("--new-window").spawn();
                    }
                }
            }
            "archive-extract-to" => {
                let all = self.selection().is_empty();
                self.pick(Ask::new(Want::Folder, "Extract to…", "Extract here"), move |a, to| {
                    let Some((zip, inner)) = a.pane().tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return };
                    let wanted: Vec<String> = if all { vec![] } else { a.selection().into_iter().map(|e| format!("{inner}{}", e.name)).collect() };
                    if let Some(d) = to.into_iter().next() {
                        let stem = paths::split_name(&display_name(&zip), false).0.trim_end_matches(".tar").to_string();
                        let dest = paths::unique_target(&d, &stem, true);
                        a.run_extract(zip, wanted, if all { String::new() } else { inner }, dest, true);
                    }
                });
            }
            _ => return false,
        }
        true
    }

    /// Menu choices with the items the menu was opened for.
    pub fn feature_menu_run(&mut self, id: &str) -> bool {
        let targets = self.menu.targets.clone();
        if let Some(e) = id.strip_prefix("new-type:") {
            if let Some(t) = templates::by_ext(e) {
                self.new_of_type(&format!("New {}.{}", t.label.to_lowercase(), t.ext), t.content());
            }
            return true;
        }
        if let Some(i) = id.strip_prefix("new-own:").and_then(|i| i.parse::<usize>().ok()) {
            if let Some(p) = templates::own(&self.templates_dir()).get(i) {
                match std::fs::read(p) {
                    Ok(data) => self.new_of_type(&display_name(p), data),
                    Err(e) => self.error(cairn::fs::listing::describe_io_error(&e, p)),
                }
            }
            return true;
        }
        if let Some(name) = id.strip_prefix("saved-open:") {
            self.open_saved_search(name);
            return true;
        }
        if let Some(name) = id.strip_prefix("saved-delete:") {
            self.db.delete_search(name);
            self.refresh_home();
            return true;
        }
        match id {
            "new-shortcut" => self.new_shortcut(),
            "new-in-documents" => self.open_new_file(None),
            "templates-folder" => {
                let d = self.templates_dir();
                let _ = std::fs::create_dir_all(&d);
                let p = self.active;
                self.new_tab(p, Location::Folder(d));
                self.toast("Files you put in this folder appear in the New menu.", 0, None);
            }
            "extract-each" => self.extract_files(targets, None),
            "extract-to" => {
                self.pick(Ask::new(Want::Folder, "Extract to…", "Extract here"), move |a, to| a.extract_files(targets, to.into_iter().next()));
            }
            "compress" => self.open_pack(targets),
            "shortcut-here" => {
                if let Some(d) = targets.first().and_then(|t| t.parent()).map(Path::to_path_buf) {
                    self.make_shortcuts(&targets, &d);
                }
            }
            "tags-rename" => self.open_tag_names(),
            "settings-layout" => {
                self.ui().global::<Prefs>().set_section(7);
                let p = self.active;
                self.open_tool(p, TabKind::Settings);
            }
            "shelf-add" => self.shelf_add(targets),
            "locks" => self.show_locks(targets),
            "tag-show" => {
                let i = self.menu.kind.strip_prefix("tag-").and_then(|i| i.parse().ok()).unwrap_or(0);
                self.show_tagged(i);
            }
            _ => return false,
        }
        true
    }

    // ---- the shelf ---------------------------------------------------------------------------------

    pub fn shelf_add(&mut self, items: Vec<PathBuf>) {
        let before = self.shelf.len();
        for i in items {
            if !self.shelf.contains(&i) {
                self.shelf.push(i);
            }
        }
        if self.shelf.len() == before {
            return self.toast("Select files or folders to put on the shelf.", 0, None);
        }
        self.sync_shelf();
        if before == 0 {
            self.toast("On the shelf. Collect more from any folder, then copy or move them all at once.", 0, None);
        }
    }

    fn shelf_drop(&mut self, kind: JobKind) {
        self.shelf.retain(|p| paths::exists_no_follow(p));
        let Some(dest) = self.pane().current_folder() else { return self.toast("Open the folder where the items should go.", 0, None) };
        if self.shelf.is_empty() {
            self.sync_shelf();
            return self.toast("The shelf is empty. Ctrl+Shift+S puts the selected items on it.", 0, None);
        }
        let policy = self.conflict_policy();
        let items = std::mem::take(&mut self.shelf);
        self.submit_job(JobSpec::new(kind, items, Some(dest), policy));
        self.sync_shelf();
    }

    pub fn sync_shelf(&mut self) {
        let rows: Vec<ShelfRow> = self
            .shelf
            .iter()
            .map(|p| {
                let dir = p.is_dir();
                ShelfRow { name: display_name(p).into(), path: p.display().to_string().into(), category: if dir { 0 } else { cairn::fs::entry::classify(&display_name(p)).as_i32() } }
            })
            .collect();
        let ui = self.ui();
        let ops = ui.global::<OpsData>();
        ops.set_shelf(super::renew(ops.get_shelf(), rows, |r| r.path.clone()));
    }

    fn shelf_remove(&mut self, i: usize) {
        if i < self.shelf.len() {
            self.shelf.remove(i);
            self.sync_shelf();
        }
    }

    // ---- tidy up -----------------------------------------------------------------------------------

    fn open_tidy(&mut self) {
        let Some(dir) = self.pane().current_folder() else { return self.toast("Open the folder to tidy up first.", 0, None) };
        self.tidy = Some(TidyPlan { dir: dir.clone(), plan: Default::default() });
        let ui = self.ui();
        let d = ui.global::<TidyData>();
        d.set_folder(display_name(&dir).into());
        d.set_ways(vec_model(tidy::By::ALL.iter().map(|b| SharedString::from(b.1)).collect()));
        self.tidy_changed();
        ui.global::<Overlays>().set_tidy_visible(true);
        self.window_opened();
    }

    fn tidy_changed(&mut self) {
        let ui = self.ui();
        let d = ui.global::<TidyData>();
        let Some(t) = &mut self.tidy else { return };
        let keep = if d.get_keep_recent() { 7 } else { 0 };
        let pane = &self.panes[self.active];
        t.plan = tidy::plan(&pane.model.entries_snapshot(), &t.dir, tidy::By::from_index(d.get_way()), keep, SystemTime::now());
        let n = tidy::count(&t.plan);
        let rows: Vec<TidyRow> = t
            .plan
            .iter()
            .map(|(folder, files)| {
                let names: Vec<String> = files.iter().take(4).map(|f| display_name(f)).collect();
                TidyRow { folder: folder.as_str().into(), count: plural(files.len() as u64, "file", "files").into(), sample: if files.len() > 4 { format!("{}, …", names.join(", ")) } else { names.join(", ") }.into(), exists: t.dir.join(folder).is_dir() }
            })
            .collect();
        d.set_rows(vec_model(rows));
        d.set_count(n as i32);
        d.set_summary(if n == 0 { "There are no files to move here.".into() } else { format!("{} go into {}. Folders stay where they are.", plural(n as u64, "file", "files"), plural(t.plan.len() as u64, "folder", "folders")) }.into());
    }

    fn tidy_action(&mut self, act: &str) {
        match act {
            "changed" => return self.tidy_changed(),
            "ok" => {
                self.ui().global::<Overlays>().set_tidy_visible(false);
                return self.tidy_confirmed();
            }
            _ => self.tidy = None,
        }
        self.ui().global::<Overlays>().set_tidy_visible(false);
        self.request_list_focus();
    }

    /// Moves the files. They stay on the same drive, so this takes a moment
    /// at most, and undo moves everything back.
    pub fn tidy_confirmed(&mut self) {
        let Some(t) = self.tidy.take() else { return };
        std::thread::spawn(move || {
            let mut effects = Vec::new();
            let mut problems = Vec::new();
            for (folder, files) in &t.plan {
                let sub = t.dir.join(folder);
                if !sub.is_dir() {
                    match std::fs::create_dir(&sub) {
                        Ok(()) => effects.push(Effect::Created(sub.clone())),
                        Err(e) => {
                            problems.push(cairn::fs::listing::describe_create_error(&e, &sub));
                            continue;
                        }
                    }
                }
                for f in files {
                    let to = paths::unique_target(&sub, &display_name(f), false);
                    match std::fs::rename(f, &to) {
                        Ok(()) => effects.push(Effect::Moved { from: f.clone(), to }),
                        Err(e) => problems.push(format!("\"{}\": {}", display_name(f), cairn::fs::listing::short_error(&e))),
                    }
                }
            }
            post(move |app| {
                let n = effects.iter().filter(|e| matches!(e, Effect::Moved { .. })).count() as u64;
                if effects.is_empty() {
                    return app.error_in(&t.dir, problems.first().cloned().unwrap_or_else(|| "There was nothing to tidy up.".into()));
                }
                let text = format!("Tidied up {} in \"{}\"", plural(n, "file", "files"), display_name(&t.dir));
                let id = app.record(OpKind::Move, text.clone(), effects);
                app.refresh_folders(&[t.dir]);
                match problems.first() {
                    None => app.toast(text, 1, Some(("Undo", ToastAction::Undo(id)))),
                    Some(p) => app.toast(format!("{text}; {} couldn't be moved: {p}", problems.len()), 2, Some(("Undo", ToastAction::Undo(id)))),
                }
            });
        });
    }

    // ---- Quick Look ----------------------------------------------------------------------------------

    /// Space: a large preview over the window that follows the selection.
    pub fn quick_look(&mut self) {
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        if o.get_quick_visible() {
            o.set_quick_visible(false);
            if let Some((pane, zoom)) = self.quick_look_restore.take() {
                ui.global::<LayoutData>().set_preview_visible(pane);
                ui.global::<PreviewData>().set_zoom(zoom);
            }
            return self.request_list_focus();
        }
        if self.pane().model.selection_count() == 0 {
            return self.toast("Select a file to look at it.", 0, None);
        }
        // One preview at a time: the pane makes room for the large one.
        let l = ui.global::<LayoutData>();
        self.quick_look_restore = Some((l.get_preview_visible(), ui.global::<PreviewData>().get_zoom()));
        l.set_preview_visible(false);
        ui.global::<PreviewData>().set_zoom(0.0);
        o.set_quick_visible(true);
        self.window_opened();
        self.request_list_focus();
        self.update_preview();
    }

    /// Keys while a window of this module is open. None: not handled here.
    pub fn overlay_key(&mut self, text: &str, chord: &str, ctrl: bool, shift: bool, alt: bool) -> Option<bool> {
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        let d = ui.global::<Dialogs>();
        // Tab goes through the buttons of the window in front.
        if chord == "Tab" || chord == "Shift+Tab" {
            return self.any_modal().then_some(false);
        }
        if d.get_confirm_visible() || d.get_input_visible() || d.get_menu_visible() || o.get_password_visible() {
            return None;
        }
        if ui.global::<ColumnMenu>().get_visible() {
            if chord == "Escape" {
                self.column_menu_action("close", "");
            }
            return Some(true);
        }
        if o.get_quick_visible() {
            let key = chord.rsplit('+').next().unwrap_or("");
            return Some(match key {
                "Escape" | "Space" => {
                    self.quick_look();
                    true
                }
                "Up" | "Down" | "Left" | "Right" | "Home" | "End" | "PageUp" | "PageDown" => {
                    // In lists, left and right do what up and down do.
                    let grid = self.pane().tab().look.view == 2;
                    let chord = if grid { chord } else { match key { "Left" => "Up", "Right" => "Down", _ => chord } };
                    self.list_key(self.active, text, chord, false, false, false)
                }
                "Return" => {
                    self.quick_look();
                    let p = self.active;
                    self.list_key(p, text, "Return", false, false, false)
                }
                _ => false,
            });
        }
        if o.get_picker_visible() {
            return Some(self.picker_key(text, chord, ctrl, shift, alt));
        }
        if o.get_any() {
            if chord == "Escape" {
                o.invoke_escape();
            }
            return Some(true);
        }
        None
    }

    /// Escape, or a click beside a window of this module.
    pub fn close_overlay(&mut self) {
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        if o.get_props_visible() {
            ui.global::<PropsData>().invoke_close();
        } else if o.get_compare_visible() {
            ui.global::<CompareData>().invoke_action("close".into());
        } else if o.get_tidy_visible() {
            self.tidy_action("cancel");
        } else if o.get_newfile_visible() {
            self.new_file_action("cancel");
        } else if o.get_pack_visible() {
            o.invoke_pack_result(false);
        } else {
            o.set_locks_visible(false);
            o.set_note_visible(false);
            o.set_tagnames_visible(false);
            self.request_list_focus();
        }
    }

    pub fn typing_ahead(&self) -> String {
        let ta = self.preview.typeahead.borrow();
        if ta.1.elapsed().as_millis() > 900 { String::new() } else { ta.0.clone() }
    }

    // ---- what uses a file? -------------------------------------------------------------------------------

    pub fn show_locks(&mut self, items: Vec<PathBuf>) {
        if items.is_empty() {
            return;
        }
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        o.set_locks_title(if items.len() == 1 { format!("What's using \"{}\"?", display_name(&items[0])) } else { format!("What's using these {} items?", items.len()) }.into());
        o.set_locks_note("Looking…".into());
        o.set_locks(vec_model(vec![]));
        o.set_locks_visible(true);
        self.window_opened();
        std::thread::spawn(move || {
            let r = fileinfo::users(&items);
            post(move |app| {
                let ui = app.ui();
                let o = ui.global::<Overlays>();
                match r {
                    Ok(list) if list.is_empty() => o.set_locks_note("No program has it open. You can rename, move or delete it.".into()),
                    Ok(list) => {
                        o.set_locks_note("Close the file in these programs to rename, move or delete it:".into());
                        o.set_locks(vec_model(list.into_iter().map(|u| MetaRow { key: u.name.into(), value: format!("{} · process {}", u.kind, u.pid).into() }).collect()));
                    }
                    Err(e) => o.set_locks_note(format!("This couldn't be found out: {e}").into()),
                }
            });
        });
    }

    /// After a job: names the program that kept files from being changed.
    pub fn explain_locks(&mut self, r: &JobReport) {
        let locked: Vec<PathBuf> = r.failures.iter().filter(|f| f.message.contains("in use")).map(|f| f.source.clone()).take(50).collect();
        if locked.is_empty() {
            return;
        }
        let id = r.id;
        std::thread::spawn(move || {
            let mut names: Vec<String> = fileinfo::users(&locked).unwrap_or_default().into_iter().map(|u| u.name).filter(|n| !n.is_empty()).collect();
            names.sort();
            names.dedup();
            if names.is_empty() {
                return;
            }
            post(move |app| {
                let what = if locked.len() == 1 { format!("\"{}\"", display_name(&locked[0])) } else { format!("{} items", locked.len()) };
                app.toast(format!("{what} can't be changed while {} uses it. Close it there, then try again.", names.join(" and ")), 2, Some(("Try again", ToastAction::Retry(id))));
            });
        });
    }

    // ---- details and Git in lists ---------------------------------------------------------------------------

    /// Fills columns that need the files to be read, in the background.
    pub fn start_details(&mut self, p: usize) {
        let pane = &mut self.panes[p];
        if let Some(c) = pane.details_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let look = &pane.tab().look;
        let wanted = pane.columns.iter().map(|c| c.0).chain(look.sort.iter().map(|s| s.0)).chain(look.group).any(Col::needs_reading);
        if !wanted || !matches!(pane.tab().location(), Location::Folder(_) | Location::Search(_)) {
            return;
        }
        let media = |c: Category| matches!(c, Category::Image | Category::Video | Category::Audio | Category::Document | Category::Spreadsheet | Category::Presentation | Category::Pdf);
        // Files that are only in the cloud would be downloaded by reading them.
        let todo: Vec<(PathBuf, Category)> = pane.model.entries_snapshot().into_iter().filter(|e| !e.is_dir && e.details.is_empty() && media(e.category) && cairn::fs::entry::cloud_state(e.attrs) != 1).take(20_000).map(|e| (e.path, e.category)).collect();
        if todo.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        pane.details_cancel = Some(cancel.clone());
        std::thread::spawn(move || {
            shell::background_thread();
            cairn::platform::thumbs::com_init(true);
            for part in todo.chunks(32) {
                let found: std::collections::HashMap<PathBuf, Vec<(Col, String)>> = part
                    .iter()
                    .take_while(|_| !cancel.load(Ordering::Relaxed))
                    .map(|(path, cat)| {
                        let mut v = cairn::platform::props::columns(path, *cat);
                        if *cat == Category::Image && !v.iter().any(|x| x.0 == Col::Dimensions) {
                            if let Some((w, h)) = cairn::preview::image_dimensions(path) {
                                v.push((Col::Dimensions, format!("{w} × {h}")));
                            }
                        }
                        (path.clone(), v)
                    })
                    .filter(|(_, v)| !v.is_empty())
                    .collect();
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let c = cancel.clone();
                post(move |app| {
                    if !c.load(Ordering::Relaxed) {
                        app.panes[p].model.update_entries(&[Col::Dimensions, Col::Length, Col::Title, Col::Authors, Col::Taken, Col::Album, Col::Pages], |e| match found.get(&e.path) {
                            Some(v) => {
                                e.details = v.clone();
                                true
                            }
                            None => false,
                        });
                    }
                });
            }
        });
    }

    /// Reads the Git state of the listed files in the background.
    pub fn start_git(&mut self, p: usize) {
        if let Some(c) = self.panes[p].git_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let Some(dir) = self.panes[p].current_folder().filter(|d| self.settings.git_status && p < 2 && recycle::has_recycle_bin(d)) else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.panes[p].git_cancel = Some(cancel.clone());
        std::thread::spawn(move || {
            shell::background_thread();
            let s = git::status(&dir, &cancel);
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            post(move |app| {
                if app.panes[p].current_folder().as_ref() != Some(&dir) {
                    return;
                }
                let s = s.unwrap_or_default();
                app.panes[p].git_branch = s.summary();
                app.panes[p].model.update_entries(&[Col::Git], |e| {
                    let g = if e.path.parent() == Some(dir.as_path()) { s.items.get(&e.name).copied().unwrap_or(0) } else { 0 };
                    std::mem::replace(&mut e.git, g) != g
                });
                app.sync_pane(p);
            });
        });
    }

    // ---- saved searches ------------------------------------------------------------------------------------------

    fn save_search(&mut self) {
        let Some(root) = self.pane().tab().location().path().filter(|_| matches!(self.pane().tab().location(), Location::Search(_))).map(Path::to_path_buf) else {
            return self.toast("Search for something first, then save the search.", 0, None);
        };
        let s = &self.pane().tab().search.state;
        if s.query.trim().is_empty() && s.content.trim().is_empty() && s.type_filter + s.size_filter + s.date_filter == 0 {
            return self.toast("Search for something first, then save the search.", 0, None);
        }
        let data = super::tools::encode_search(s, &root);
        let name = if s.query.trim().is_empty() { "My search".to_string() } else { s.query.trim().chars().take(40).collect() };
        self.ask_input(InputPurpose::SaveSearch(data), "Save this search", "Name shown in the sidebar", &name, "Save", -1);
    }

    pub fn open_saved_search(&mut self, name: &str) {
        let Some((_, data)) = self.db.saved_searches().into_iter().find(|s| s.0 == name) else { return };
        let (state, root) = super::tools::decode_search(&data);
        if !root.is_dir() {
            return self.error(format!("The folder of this search isn't available: {}", root.display()));
        }
        let p = self.active;
        self.new_tab(p, Location::Search(root));
        self.search_run(p, state);
    }

    // ---- folder notes, tag names -------------------------------------------------------------------------------------

    fn open_note(&mut self) {
        let Some(dir) = self.pane().current_folder() else { return self.toast("Open the folder the note is for.", 0, None) };
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        o.set_note_folder(display_name(&dir).into());
        o.set_note_text(self.db.note(&dir).into());
        self.note_for = Some(dir);
        o.set_note_visible(true);
        self.window_opened();
    }

    fn note_result(&mut self, ok: bool, text: &str) {
        self.ui().global::<Overlays>().set_note_visible(false);
        if let Some(dir) = self.note_for.take().filter(|_| ok) {
            self.db.set_note(&dir, text);
            self.sync_all();
        }
        self.request_list_focus();
    }

    fn open_tag_names(&mut self) {
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        o.set_tag_names(vec_model(self.tag_names.iter().map(SharedString::from).collect()));
        o.set_tagnames_visible(true);
        self.window_opened();
    }

    fn rename_tag(&mut self, i: i32, name: &str) {
        self.db.set(&format!("tag-name-{i}"), name.trim());
        self.tag_names = std::rc::Rc::new(tag_names(&self.db));
        for p in 0..self.panes.len() {
            self.apply_look(p);
        }
        self.refresh_tag_list();
    }

    /// Tags follow items that Cairn moves or renames.
    pub fn follow_moves(&mut self, effects: &[Effect]) {
        let moves: Vec<(&PathBuf, &PathBuf)> = effects.iter().filter_map(|e| if let Effect::Moved { from, to } = e { Some((from, to)) } else { None }).collect();
        if moves.is_empty() {
            return;
        }
        for (from, to) in &moves {
            self.db.move_marks(from, to);
        }
        if !self.tags.is_empty() {
            self.tags = self.db.tags();
            self.tags_changed();
        }
    }

    // ---- settings, index ----------------------------------------------------------------------------------------------

    pub fn find_settings(&mut self, text: &str) {
        let words: Vec<String> = text.to_lowercase().split_whitespace().map(String::from).collect();
        let hits: Vec<SettingHit> = if words.is_empty() {
            vec![]
        } else {
            let by_name = SETTINGS.iter().filter(|(t, k, _)| words.iter().all(|w| t.to_lowercase().contains(w) || k.contains(w.as_str()))).map(|(t, k, s)| SettingHit { title: (*t).into(), detail: (*k).into(), section: *s });
            let keys = super::commands::COMMANDS.iter().filter(|c| words.iter().all(|w| c.title.to_lowercase().contains(w))).take(8).map(|c| SettingHit { title: format!("Shortcut: {}", c.title).into(), detail: self.shortcuts.get(c.id).cloned().unwrap_or_default().into(), section: 2 });
            by_name.chain(keys).collect()
        };
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        p.set_finding(!words.is_empty());
        p.set_found(vec_model(hits));
    }

    pub fn index_ready(&self) -> bool {
        !self.db.index_roots().is_empty()
    }

    /// Keeps the index current while Cairn runs.
    pub fn start_live_index(&mut self) {
        self.index_watch = None;
        if self.no_background || !self.db.get_bool("index-live", true) || self.db.index_roots().is_empty() {
            return;
        }
        let db = self.data_dir.join("index.db");
        self.index_watch = Some(live::LiveIndex::start(db, |ev| {
            post(move |app| {
                app.index_running = matches!(ev, live::Event::Rebuilding(_));
                app.refresh_index_rows();
            })
        }));
    }
}

pub fn wire(ui: &AppWindow) {
    ui.global::<NewFileData>().on_action(|act| with_app(move |a| a.new_file_action(&act)));
    ui.global::<NewFileData>().on_hit(|f, text| f.to_lowercase().split_whitespace().all(|w| text.to_lowercase().contains(w)));
    ui.global::<TidyData>().on_action(|act| with_app(move |a| a.tidy_action(&act)));
    let o = ui.global::<Overlays>();
    o.on_escape(|| with_app(|a| a.close_overlay()));
    o.on_note_result(|ok, text| with_app(move |a| a.note_result(ok, &text)));
    o.on_tag_renamed(|i, name| with_app(move |a| a.rename_tag(i, &name)));
    let b = ui.global::<Bridge>();
    b.on_shelf_remove(|i| with_app(move |a| a.shelf_remove(i.max(0) as usize)));
    b.on_open_tag(|i| with_app(move |a| a.show_tagged(i.max(0) as usize)));
    b.on_open_search(|name| with_app(move |a| a.open_saved_search(&name)));
}

/// Entry for a path that may be written in lower case.
pub fn true_entry(p: &Path) -> Option<Entry> {
    let real = p.canonicalize().ok().map(|c| PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").replace(r"UNC\", r"\\")));
    Entry::from_path(real.as_deref().unwrap_or(p)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_text_gets_a_fitting_type() {
        for (text, name) in [
            ("https://example.com/a?b=1", "Link.url"),
            ("see https://example.com", "Pasted text.txt"),
            ("{\"a\": 1}", "Pasted data.json"),
            ("[1, 2]", "Pasted text.txt"),
            ("<!DOCTYPE html><html></html>", "Pasted page.html"),
            ("<svg xmlns=\"x\"/>", "Pasted picture.svg"),
            ("# Plan\n\n- one", "Pasted text.md"),
            ("hello", "Pasted text.txt"),
        ] {
            assert_eq!(pasted_name(text), name, "{text}");
        }
        assert_eq!(pasted_content("Link.url", " https://e.com\n"), b"[InternetShortcut]\r\nURL=https://e.com\r\n");
    }

    #[test]
    fn settings_sections_exist() {
        assert!(SETTINGS.iter().all(|s| (0..=8).contains(&s.2)));
    }
}
