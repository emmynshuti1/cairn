//! FileListModel: a Slint `Model` over a Vec<Entry>. Sorting, filtering and
//! selection live here; `row_data` formats a row only when Slint asks for it
//! (i.e. when it is visible), so very large folders stay cheap.
//!
//! ThumbCache: LRU cache of thumbnails/icons, filled by a background thread.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{Image, Model, ModelNotify, ModelTracker, Rgba8Pixel, SharedPixelBuffer, SharedString};

use cairn::fs::entry::{Category, Entry};
use cairn::preview::RgbaImage;
use cairn::util::{format_datetime, format_size, natural_cmp};

use crate::FileRow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortCol {
    Name = 0,
    Modified = 1,
    Type = 2,
    Size = 3,
    Created = 4,
    Folder = 5,
}

impl SortCol {
    pub fn from_i32(v: i32) -> SortCol {
        match v {
            1 => SortCol::Modified,
            2 => SortCol::Type,
            3 => SortCol::Size,
            4 => SortCol::Created,
            5 => SortCol::Folder,
            _ => SortCol::Name,
        }
    }
}

#[derive(Clone)]
pub struct ViewOptions {
    pub sort: SortCol,
    pub asc: bool,
    pub folders_first: bool,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub filter: String,
    pub search_mode: bool,
    /// Search results show folders relative to this root.
    pub root: Option<PathBuf>,
    /// Use Windows' own file icons instead of Cairn's category icons.
    pub system_icons: bool,
    /// Grid view requests thumbnails; list views request icons only when
    /// system icons are enabled.
    pub thumbs: ThumbWant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThumbWant {
    None,
    SmallIcons,
    Thumbnails,
}

impl Default for ViewOptions {
    fn default() -> Self {
        ViewOptions { sort: SortCol::Name, asc: true, folders_first: true, show_hidden: false, show_extensions: true, filter: String::new(), search_mode: false, root: None, system_icons: false, thumbs: ThumbWant::None }
    }
}

pub struct FileListModel {
    entries: RefCell<Vec<Entry>>,
    view: RefCell<Vec<usize>>,
    selected: RefCell<HashSet<usize>>,
    focus: Cell<Option<usize>>,
    anchor: Cell<Option<usize>>,
    opts: RefCell<ViewOptions>,
    cut: RefCell<HashSet<PathBuf>>,
    /// Selection that existed when a lasso started (kept when Ctrl was held).
    lasso_base: RefCell<Option<HashSet<usize>>>,
    notify: ModelNotify,
    thumbs: Rc<ThumbCache>,
}

impl FileListModel {
    pub fn new(thumbs: Rc<ThumbCache>) -> Rc<FileListModel> {
        Rc::new(FileListModel {
            entries: RefCell::new(Vec::new()),
            view: RefCell::new(Vec::new()),
            selected: RefCell::new(HashSet::new()),
            focus: Cell::new(None),
            anchor: Cell::new(None),
            opts: RefCell::new(ViewOptions::default()),
            cut: RefCell::new(HashSet::new()),
            lasso_base: RefCell::new(None),
            notify: ModelNotify::default(),
            thumbs,
        })
    }

    // ---- content ------------------------------------------------------------

    /// Replaces all entries. Selection is kept for paths that still exist
    /// (and `select` paths are selected in addition).
    pub fn set_entries(&self, entries: Vec<Entry>, select: &[PathBuf]) {
        let previously: HashSet<PathBuf> = self.selected_entries().into_iter().map(|e| e.path).collect();
        let focused_path = self.focused_entry().map(|e| e.path);
        let mut sel = HashSet::new();
        let mut focus_entry = None;
        for (i, e) in entries.iter().enumerate() {
            if previously.contains(&e.path) || select.iter().any(|s| cairn::fs::paths::eq_ignore_case(s, &e.path)) {
                sel.insert(i);
            }
            if focused_path.as_ref() == Some(&e.path) || select.first().is_some_and(|s| cairn::fs::paths::eq_ignore_case(s, &e.path)) {
                focus_entry = Some(i);
            }
        }
        *self.entries.borrow_mut() = entries;
        *self.selected.borrow_mut() = sel;
        self.rebuild_view();
        self.focus.set(focus_entry.and_then(|ei| self.view.borrow().iter().position(|&x| x == ei)));
        self.anchor.set(self.focus.get());
        self.notify.reset();
    }

    pub fn append_entries(&self, more: Vec<Entry>) {
        self.entries.borrow_mut().extend(more);
        self.rebuild_view();
        self.notify.reset();
    }

    pub fn clear(&self) {
        self.entries.borrow_mut().clear();
        self.selected.borrow_mut().clear();
        self.view.borrow_mut().clear();
        self.focus.set(None);
        self.anchor.set(None);
        self.notify.reset();
    }

    pub fn set_options(&self, f: impl FnOnce(&mut ViewOptions)) {
        let focused = self.focused_entry_index();
        f(&mut self.opts.borrow_mut());
        self.rebuild_view();
        self.focus.set(focused.and_then(|ei| self.view.borrow().iter().position(|&x| x == ei)));
        self.notify.reset();
    }

    pub fn set_cut(&self, paths: HashSet<PathBuf>) {
        *self.cut.borrow_mut() = paths;
        self.notify.reset();
    }

    pub fn total_entries(&self) -> usize {
        self.entries.borrow().len()
    }

    pub fn visible_count(&self) -> usize {
        self.view.borrow().len()
    }

    pub fn entry_at(&self, row: usize) -> Option<Entry> {
        let v = self.view.borrow();
        let ei = *v.get(row)?;
        self.entries.borrow().get(ei).cloned()
    }

    pub fn path_at(&self, row: usize) -> Option<PathBuf> {
        let v = self.view.borrow();
        let ei = *v.get(row)?;
        self.entries.borrow().get(ei).map(|e| e.path.clone())
    }

    pub fn row_of_path(&self, path: &Path) -> Option<usize> {
        let entries = self.entries.borrow();
        self.view.borrow().iter().position(|&ei| cairn::fs::paths::eq_ignore_case(&entries[ei].path, path))
    }

    /// Updates a folder's computed size.
    pub fn set_dir_size(&self, path: &Path, size: u64) {
        let mut found = None;
        {
            let mut entries = self.entries.borrow_mut();
            for (i, e) in entries.iter_mut().enumerate() {
                if e.is_dir && cairn::fs::paths::eq_ignore_case(&e.path, path) {
                    e.dir_size = Some(size);
                    found = Some(i);
                }
            }
        }
        if let Some(ei) = found {
            if let Some(row) = self.view.borrow().iter().position(|&x| x == ei) {
                self.notify.row_changed(row);
            }
        }
    }

    pub fn refresh_path(&self, path: &Path) {
        if let Some(row) = self.row_of_path(path) {
            self.notify.row_changed(row);
        }
    }

    pub fn entries_snapshot(&self) -> Vec<Entry> {
        self.entries.borrow().clone()
    }

    fn rebuild_view(&self) {
        let opts = self.opts.borrow();
        let entries = self.entries.borrow();
        let filter = opts.filter.to_lowercase();
        let mut idx: Vec<usize> = (0..entries.len())
            .filter(|&i| {
                let e = &entries[i];
                (opts.show_hidden || opts.search_mode || !(e.is_hidden() || e.is_system())) && (filter.is_empty() || e.name.to_lowercase().contains(&filter))
            })
            .collect();
        let key_cmp = |a: &Entry, b: &Entry| -> std::cmp::Ordering {
            use std::cmp::Ordering;
            let primary = match opts.sort {
                SortCol::Name => natural_cmp(&a.name, &b.name),
                SortCol::Modified => a.modified.cmp(&b.modified),
                SortCol::Created => a.created.cmp(&b.created),
                SortCol::Size => a.effective_size().unwrap_or(0).cmp(&b.effective_size().unwrap_or(0)),
                SortCol::Type => a.kind_label().to_lowercase().cmp(&b.kind_label().to_lowercase()),
                SortCol::Folder => {
                    let pa = a.path.parent().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
                    let pb = b.path.parent().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
                    pa.cmp(&pb)
                }
            };
            let primary = if primary == Ordering::Equal && opts.sort != SortCol::Name { natural_cmp(&a.name, &b.name) } else { primary };
            if opts.asc { primary } else { primary.reverse() }
        };
        idx.sort_by(|&a, &b| {
            let (ea, eb) = (&entries[a], &entries[b]);
            if opts.folders_first && ea.is_dir != eb.is_dir {
                return eb.is_dir.cmp(&ea.is_dir);
            }
            key_cmp(ea, eb)
        });
        drop(entries);
        drop(opts);
        *self.view.borrow_mut() = idx;
    }

    // ---- selection ----------------------------------------------------------

    pub fn selected_entries(&self) -> Vec<Entry> {
        let entries = self.entries.borrow();
        let sel = self.selected.borrow();
        // In view order, so operations follow what the user sees.
        self.view.borrow().iter().filter(|i| sel.contains(i)).map(|&i| entries[i].clone()).collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries().into_iter().map(|e| e.path).collect()
    }

    pub fn is_row_selected(&self, row: usize) -> bool {
        self.view.borrow().get(row).is_some_and(|ei| self.selected.borrow().contains(ei))
    }

    pub fn focused_row(&self) -> Option<usize> {
        self.focus.get()
    }

    fn focused_entry_index(&self) -> Option<usize> {
        self.focus.get().and_then(|r| self.view.borrow().get(r).copied())
    }

    pub fn focused_entry(&self) -> Option<Entry> {
        let ei = self.focused_entry_index()?;
        self.entries.borrow().get(ei).cloned()
    }

    /// Notifies only rows whose selection or focus changed (a full reset
    /// would recreate every visible row and drop inline-rename focus).
    fn notify_changes(&self, before_sel: &HashSet<usize>, before_focus: Option<usize>) {
        let after = self.selected.borrow();
        let changed: Vec<usize> = before_sel.symmetric_difference(&after).copied().collect();
        drop(after);
        if changed.len() > 64 {
            self.notify.reset();
            return;
        }
        let view = self.view.borrow();
        let mut rows: HashSet<usize> = HashSet::new();
        if !changed.is_empty() {
            let set: HashSet<usize> = changed.into_iter().collect();
            for (row, ei) in view.iter().enumerate() {
                if set.contains(ei) {
                    rows.insert(row);
                }
            }
        }
        rows.extend(before_focus);
        rows.extend(self.focus.get());
        drop(view);
        for r in rows {
            self.notify.row_changed(r);
        }
    }

    /// Click / keyboard selection semantics shared by mouse and keys.
    pub fn select_row(&self, row: usize, ctrl: bool, shift: bool) {
        let len = self.view.borrow().len();
        if row >= len {
            return;
        }
        let before = self.selected.borrow().clone();
        let before_focus = self.focus.get();
        let ei = self.view.borrow()[row];
        if shift {
            let anchor = self.anchor.get().unwrap_or(row).min(len - 1);
            let (a, b) = if anchor <= row { (anchor, row) } else { (row, anchor) };
            let view = self.view.borrow();
            let mut sel = self.selected.borrow_mut();
            if !ctrl {
                sel.clear();
            }
            for r in a..=b {
                sel.insert(view[r]);
            }
        } else if ctrl {
            let mut sel = self.selected.borrow_mut();
            if !sel.remove(&ei) {
                sel.insert(ei);
            }
            self.anchor.set(Some(row));
        } else {
            let mut sel = self.selected.borrow_mut();
            sel.clear();
            sel.insert(ei);
            self.anchor.set(Some(row));
        }
        self.focus.set(Some(row));
        self.notify_changes(&before, before_focus);
    }

    /// Moves the keyboard cursor (without changing the anchor when `shift`).
    pub fn move_focus(&self, to: usize, ctrl: bool, shift: bool) {
        let len = self.view.borrow().len();
        if len == 0 {
            return;
        }
        let to = to.min(len - 1);
        if ctrl && !shift {
            // Ctrl+arrows move the cursor without selecting.
            let before = self.selected.borrow().clone();
            let before_focus = self.focus.get();
            self.focus.set(Some(to));
            self.notify_changes(&before, before_focus);
        } else {
            self.select_row(to, false, shift);
        }
    }

    /// Ctrl+Space: toggle the item under the cursor.
    pub fn toggle_focused(&self) {
        if let Some(r) = self.focus.get() {
            self.select_row(r, true, false);
        }
    }

    pub fn select_all(&self) {
        let view = self.view.borrow().clone();
        *self.selected.borrow_mut() = view.into_iter().collect();
        self.notify.reset();
    }

    pub fn select_none(&self) {
        let before = self.selected.borrow().clone();
        let before_focus = self.focus.get();
        self.selected.borrow_mut().clear();
        self.notify_changes(&before, before_focus);
    }

    pub fn invert_selection(&self) {
        let view = self.view.borrow().clone();
        let mut sel = self.selected.borrow_mut();
        let new: HashSet<usize> = view.into_iter().filter(|i| !sel.contains(i)).collect();
        *sel = new;
        drop(sel);
        self.notify.reset();
    }

    /// Selects exactly `paths` (used after a streamed listing completes).
    pub fn select_paths_public(&self, paths: &[PathBuf]) {
        let before = self.selected.borrow().clone();
        let before_focus = self.focus.get();
        let entries = self.entries.borrow();
        let mut sel = HashSet::new();
        let mut first_row = None;
        for (row, &ei) in self.view.borrow().iter().enumerate() {
            if paths.iter().any(|p| cairn::fs::paths::eq_ignore_case(p, &entries[ei].path)) {
                sel.insert(ei);
                first_row.get_or_insert(row);
            }
        }
        drop(entries);
        *self.selected.borrow_mut() = sel;
        if first_row.is_some() {
            self.focus.set(first_row);
            self.anchor.set(first_row);
        }
        self.notify_changes(&before, before_focus);
    }

    pub fn selection_count(&self) -> usize {
        let sel = self.selected.borrow();
        if sel.is_empty() {
            return 0;
        }
        self.view.borrow().iter().filter(|i| sel.contains(i)).count()
    }

    pub fn lasso_begin(&self, additive: bool) {
        let base = if additive { self.selected.borrow().clone() } else { HashSet::new() };
        *self.lasso_base.borrow_mut() = Some(base);
    }

    /// Selection = lasso base ∪ the given view rows.
    pub fn lasso_set(&self, rows: &[usize]) {
        let base = self.lasso_base.borrow().clone().unwrap_or_default();
        let before = self.selected.borrow().clone();
        let before_focus = self.focus.get();
        let view = self.view.borrow();
        let mut sel = base;
        for &r in rows {
            if let Some(&ei) = view.get(r) {
                sel.insert(ei);
            }
        }
        drop(view);
        *self.selected.borrow_mut() = sel;
        if let Some(&last) = rows.last() {
            if last < self.view.borrow().len() {
                self.focus.set(Some(last));
            }
        }
        self.notify_changes(&before, before_focus);
    }

    pub fn lasso_end(&self) {
        *self.lasso_base.borrow_mut() = None;
    }

    /// Type-ahead: first row after the cursor whose name starts with `prefix`.
    pub fn find_prefix(&self, prefix: &str) -> Option<usize> {
        let p = prefix.to_lowercase();
        let entries = self.entries.borrow();
        let view = self.view.borrow();
        let start = self.focus.get().map(|f| f + if p.chars().count() == 1 { 1 } else { 0 }).unwrap_or(0);
        (0..view.len()).map(|k| (start + k) % view.len()).find(|&r| entries[view[r]].name.to_lowercase().starts_with(&p))
    }
}

fn to_image(img: &RgbaImage) -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(img.width, img.height);
    buf.make_mut_bytes().copy_from_slice(&img.pixels);
    Image::from_rgba8(buf)
}

pub fn rgba_to_image(img: &RgbaImage) -> Image {
    to_image(img)
}

impl Model for FileListModel {
    type Data = FileRow;

    fn row_count(&self) -> usize {
        self.view.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<FileRow> {
        let ei = *self.view.borrow().get(row)?;
        let entries = self.entries.borrow();
        let e = entries.get(ei)?;
        let opts = self.opts.borrow();
        // Like Explorer, shortcuts never show ".lnk"/".url": the arrow on the
        // icon says what they are.
        let name = if !e.is_dir && !e.name.starts_with('.') && (!opts.show_extensions || e.category == Category::Shortcut) {
            match e.name.rfind('.') {
                Some(i) if i > 0 => e.name[..i].to_string(),
                _ => e.name.clone(),
            }
        } else {
            e.name.clone()
        };
        let size = if e.is_dir {
            e.dir_size.map(format_size).unwrap_or_default()
        } else {
            format_size(e.size)
        };
        let grid = opts.thumbs == ThumbWant::Thumbnails;
        let mut thumb = if grid && wants_thumbnail(e.category) { self.thumbs.get_or_request(&e.path, ThumbKind::Thumbnail) } else { Image::default() };
        // Programs and shortcuts always show their own icon; everything else
        // only when the user chose the system's icons.
        if thumb.size().width == 0 && (opts.system_icons || has_own_icon(e)) && !e.path.as_os_str().is_empty() {
            thumb = self.thumbs.get_or_request(&e.path, if grid { ThumbKind::LargeIcon } else { ThumbKind::Icon });
        }
        let folder = if let Some(f) = &e.display_folder {
            f.clone()
        } else if opts.search_mode {
            let parent = e.path.parent().unwrap_or(Path::new(""));
            match opts.root.as_deref().and_then(|r| parent.strip_prefix(r).ok()) {
                Some(rel) if rel.as_os_str().is_empty() => "(search folder)".to_string(),
                Some(rel) => format!("…\\{}", rel.display()),
                None => parent.to_string_lossy().to_string(),
            }
        } else {
            String::new()
        };
        Some(FileRow {
            name: SharedString::from(name),
            kind_label: e.kind_label().into(),
            size: size.into(),
            modified: format_datetime(e.modified).into(),
            created: format_datetime(e.created).into(),
            folder: folder.into(),
            snippet: e.snippet.as_str().into(),
            category: e.category.as_i32(),
            thumb,
            is_dir: e.is_dir,
            selected: self.selected.borrow().contains(&ei),
            dimmed: e.is_hidden() || self.cut.borrow().contains(&e.path),
            focused: self.focus.get() == Some(row),
            cloud: cairn::fs::entry::cloud_state(e.attrs),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn wants_thumbnail(cat: Category) -> bool {
    matches!(cat, Category::Image | Category::Video | Category::Pdf | Category::Document | Category::Presentation | Category::Spreadsheet | Category::Font)
}

/// Files whose icon is part of their identity: programs, shortcuts, icons.
fn has_own_icon(e: &Entry) -> bool {
    !e.is_dir && (matches!(e.category, Category::Shortcut) || matches!(e.extension().as_str(), "exe" | "msi" | "scr" | "appref-ms" | "desktop" | "appimage"))
        || e.is_dir && e.name.ends_with(".app")
}

// ---- Thumbnail cache --------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ThumbKind {
    Thumbnail,
    Icon,
    /// High-resolution icon for the grid.
    LargeIcon,
}

pub struct ThumbRequest {
    pub path: PathBuf,
    pub kind: ThumbKind,
}

/// UI-thread cache of decoded thumbnails. Misses are queued to a worker
/// (`requester`); results arrive through `insert`.
pub struct ThumbCache {
    images: RefCell<HashMap<(PathBuf, ThumbKind), Option<Image>>>,
    order: RefCell<VecDeque<(PathBuf, ThumbKind)>>,
    pending: RefCell<HashSet<(PathBuf, ThumbKind)>>,
    icon_by_ext: RefCell<HashMap<(String, ThumbKind), Option<Image>>>,
    requester: Box<dyn Fn(ThumbRequest)>,
    capacity: usize,
}

impl ThumbCache {
    pub fn new(requester: impl Fn(ThumbRequest) + 'static) -> Rc<ThumbCache> {
        Rc::new(ThumbCache {
            images: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            pending: RefCell::new(HashSet::new()),
            icon_by_ext: RefCell::new(HashMap::new()),
            requester: Box::new(requester),
            capacity: 600,
        })
    }

    /// Per-file icons are needed for programs/shortcuts/icons; everything else
    /// shares one icon per extension.
    fn icon_key(path: &Path) -> Option<String> {
        let ext = cairn::fs::entry::extension_of(&path.to_string_lossy());
        // Names without an extension may be folders, which can have their own
        // icons too.
        if matches!(ext.as_str(), "" | "exe" | "lnk" | "ico" | "url" | "appref-ms" | "msi" | "scr" | "desktop" | "app" | "appimage") || (path.is_dir()) { None } else { Some(ext) }
    }

    pub fn get_or_request(&self, path: &Path, kind: ThumbKind) -> Image {
        let key = (path.to_path_buf(), kind);
        if let Some(img) = self.images.borrow().get(&key) {
            return img.clone().unwrap_or_default();
        }
        if kind != ThumbKind::Thumbnail {
            let ext = cairn::fs::entry::extension_of(&path.to_string_lossy());
            if let Some(img) = self.icon_by_ext.borrow().get(&(ext, kind)) {
                // Folders can look like "name.ext"; they are cached by path.
                if Self::icon_key(path).is_some() {
                    return img.clone().unwrap_or_default();
                }
            }
        }
        if self.pending.borrow_mut().insert(key.clone()) {
            (self.requester)(ThumbRequest { path: key.0, kind });
        }
        Image::default()
    }

    pub fn insert(&self, path: PathBuf, kind: ThumbKind, img: Option<RgbaImage>) {
        let key = (path.clone(), kind);
        self.pending.borrow_mut().remove(&key);
        let image = img.as_ref().map(to_image);
        if kind != ThumbKind::Thumbnail {
            if let Some(ext) = Self::icon_key(&path) {
                self.icon_by_ext.borrow_mut().insert((ext, kind), image);
                return;
            }
        }
        let mut images = self.images.borrow_mut();
        let mut order = self.order.borrow_mut();
        images.insert(key.clone(), image);
        order.push_back(key);
        while order.len() > self.capacity {
            if let Some(old) = order.pop_front() {
                images.remove(&old);
            }
        }
    }

    /// A request the worker dropped (too many queued): allow asking again.
    pub fn insert_unserved(&self, path: PathBuf, kind: ThumbKind) {
        self.pending.borrow_mut().remove(&(path, kind));
    }

}


// ---- Lazy preview models ----------------------------------------------------

/// Text preview rows read on demand from a line index (see
/// cairn::preview::textdoc), highlighted per line.
pub struct TextDocModel {
    file: RefCell<std::fs::File>,
    index: std::sync::Arc<cairn::preview::textdoc::TextIndex>,
    lang: cairn::preview::highlight::Lang,
    cache: RefCell<HashMap<usize, crate::CodeLine>>,
}

impl TextDocModel {
    pub fn new(path: &Path, index: std::sync::Arc<cairn::preview::textdoc::TextIndex>, lang: cairn::preview::highlight::Lang) -> Option<Rc<TextDocModel>> {
        let file = std::fs::File::open(path).ok()?;
        Some(Rc::new(TextDocModel { file: RefCell::new(file), index, lang, cache: RefCell::new(HashMap::new()) }))
    }
}

impl Model for TextDocModel {
    type Data = crate::CodeLine;
    fn row_count(&self) -> usize {
        self.index.lines()
    }
    fn row_data(&self, row: usize) -> Option<crate::CodeLine> {
        if row >= self.index.lines() {
            return None;
        }
        if let Some(c) = self.cache.borrow().get(&row) {
            return Some(c.clone());
        }
        let text = cairn::preview::textdoc::read_line(&mut self.file.borrow_mut(), &self.index, row, 400);
        let mut state = cairn::preview::highlight::State::default();
        let toks = cairn::preview::highlight::highlight_line(&text, self.lang, &mut state);
        let line = crate::CodeLine {
            number: row as i32 + 1,
            tokens: crate::app::vec_model(toks.into_iter().map(|(k, t)| crate::CodeToken { text: t.into(), kind: k as i32 }).collect()),
        };
        let mut cache = self.cache.borrow_mut();
        if cache.len() > 2000 {
            cache.clear();
        }
        cache.insert(row, line.clone());
        Some(line)
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &()
    }
}

/// Hex dump of a whole file, 16 bytes per row, read on demand.
pub struct HexModel {
    file: RefCell<std::fs::File>,
    rows: usize,
}

impl HexModel {
    pub fn new(path: &Path) -> Option<Rc<HexModel>> {
        let file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        Some(Rc::new(HexModel { file: RefCell::new(file), rows: len.div_ceil(16) as usize }))
    }
}

impl Model for HexModel {
    type Data = crate::CodeLine;
    fn row_count(&self) -> usize {
        self.rows
    }
    fn row_data(&self, row: usize) -> Option<crate::CodeLine> {
        if row >= self.rows {
            return None;
        }
        let s = cairn::preview::textdoc::hex_line(&mut self.file.borrow_mut(), row as u64);
        let (offset, rest) = s.split_at(10.min(s.len()));
        let (hex, ascii) = rest.split_once(" |").unwrap_or((rest, ""));
        Some(crate::CodeLine {
            number: 0,
            tokens: crate::app::vec_model(vec![
                crate::CodeToken { text: offset.into(), kind: 3 },
                crate::CodeToken { text: hex.into(), kind: 0 },
                crate::CodeToken { text: format!(" |{ascii}").into(), kind: 5 },
            ]),
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &()
    }
}
