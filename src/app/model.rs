//! FileListModel: a Slint `Model` over a Vec<Entry>. Sorting, filtering and
//! selection live here; `row_data` formats a row only when Slint asks for it
//! (i.e. when it is visible), so very large folders stay cheap.
//!
//! ThumbCache: LRU cache of thumbnails/icons, filled by a background thread.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{Image, Model, ModelNotify, ModelTracker, Rgba8Pixel, SharedPixelBuffer, SharedString};

use cairn::fs::columns::{self, Col};
use cairn::fs::entry::{Category, Entry};
use cairn::preview::RgbaImage;
use cairn::search::query::Query;
use cairn::util::{format_datetime, format_size};

use crate::{FileRow, GridLine};

#[derive(Clone)]
pub struct ViewOptions {
    /// Sort columns with their direction (true = ascending), main one first.
    pub sort: Vec<(Col, bool)>,
    /// Items are shown in groups of this column.
    pub group: Option<Col>,
    /// Groups ticked in a column's drop-down; a column without an entry
    /// isn't filtered.
    pub picks: HashMap<Col, HashSet<String>>,
    /// Only files with these extensions (none at all for an empty list).
    pub only: Option<Vec<String>>,
    pub folders_first: bool,
    pub show_hidden: bool,
    pub show_extensions: bool,
    /// What was typed in the filter box.
    pub filter: Option<Query>,
    pub search_mode: bool,
    /// Search results show folders relative to this root.
    pub root: Option<PathBuf>,
    /// Use Windows' own file icons instead of Cairn's category icons.
    pub system_icons: bool,
    /// Grid view requests thumbnails; list views request icons only when
    /// system icons are enabled.
    pub thumbs: ThumbWant,
    /// Columns shown in the details view.
    pub columns: Vec<Col>,
    pub tag_names: Rc<Vec<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThumbWant {
    None,
    SmallIcons,
    Thumbnails,
}

impl Default for ViewOptions {
    fn default() -> Self {
        ViewOptions {
            sort: vec![(Col::Name, true)],
            group: None,
            picks: HashMap::new(),
            only: None,
            folders_first: true,
            show_hidden: false,
            show_extensions: true,
            filter: None,
            search_mode: false,
            root: None,
            system_icons: false,
            thumbs: ThumbWant::None,
            columns: columns::default_layout().into_iter().map(|c| c.0).collect(),
            tag_names: Rc::new(Vec::new()),
        }
    }
}

pub struct FileListModel {
    entries: RefCell<Vec<Entry>>,
    view: RefCell<Vec<usize>>,
    /// First row of each group with its title (empty when not grouped).
    groups: RefCell<Vec<(usize, String)>>,
    grid: RefCell<Vec<GridLine>>,
    grid_cols: Cell<usize>,
    grid_notify: ModelNotify,
    selected: RefCell<HashSet<usize>>,
    focus: Cell<Option<usize>>,
    anchor: Cell<Option<usize>>,
    opts: RefCell<ViewOptions>,
    cut: RefCell<HashSet<PathBuf>>,
    /// Selection that existed when a lasso started (kept when Ctrl was held).
    lasso_base: RefCell<Option<HashSet<usize>>>,
    notify: ModelNotify,
    thumbs: Rc<ThumbCache>,
    /// What came into the open folder with the last refresh, and when: such
    /// rows light up once.
    fresh: RefCell<(HashSet<PathBuf>, Option<Instant>)>,
}

impl FileListModel {
    pub fn new(thumbs: Rc<ThumbCache>) -> Rc<FileListModel> {
        Rc::new(FileListModel {
            entries: RefCell::new(Vec::new()),
            view: RefCell::new(Vec::new()),
            groups: RefCell::new(Vec::new()),
            grid: RefCell::new(Vec::new()),
            grid_cols: Cell::new(1),
            grid_notify: ModelNotify::default(),
            selected: RefCell::new(HashSet::new()),
            focus: Cell::new(None),
            anchor: Cell::new(None),
            opts: RefCell::new(ViewOptions::default()),
            cut: RefCell::new(HashSet::new()),
            lasso_base: RefCell::new(None),
            notify: ModelNotify::default(),
            thumbs,
            fresh: RefCell::default(),
        })
    }

    // ---- content ------------------------------------------------------------

    /// Replaces all entries. Selection is kept for paths that still exist
    /// (and `select` paths are selected in addition).
    pub fn set_entries(&self, entries: Vec<Entry>, select: &[PathBuf]) {
        // What has just been made, pasted or renamed is selected instead of
        // what was, not with it: Delete would take both.
        let wanted = |e: &Entry| select.iter().any(|s| cairn::fs::paths::eq_ignore_case(s, &e.path));
        let instead = !select.is_empty() && entries.iter().any(wanted);
        let previously: HashSet<PathBuf> = if instead { HashSet::new() } else { self.selected_entries().into_iter().map(|e| e.path).collect() };
        let focused_path = self.focused_entry().map(|e| e.path).filter(|_| !instead);
        let mut sel = HashSet::new();
        let mut focus_entry = None;
        for (i, e) in entries.iter().enumerate() {
            if previously.contains(&e.path) || wanted(e) {
                sel.insert(i);
            }
            if focused_path.as_ref() == Some(&e.path) || select.first().is_some_and(|s| cairn::fs::paths::eq_ignore_case(s, &e.path)) {
                focus_entry = Some(i);
            }
        }
        self.mark_fresh(&entries);
        *self.entries.borrow_mut() = entries;
        *self.selected.borrow_mut() = sel;
        self.rebuild_view();
        self.focus.set(focus_entry.and_then(|ei| self.view.borrow().iter().position(|&x| x == ei)));
        self.anchor.set(self.focus.get());
        self.notify.reset();
    }

    /// Only for a refresh of the same folder that brought some items, not for
    /// opening another one.
    fn mark_fresh(&self, now: &[Entry]) {
        let before = self.entries.borrow();
        let same = before.first().zip(now.first()).is_some_and(|(a, b)| a.path.parent() == b.path.parent());
        if !same || self.opts.borrow().search_mode {
            self.fresh.take();
            return;
        }
        let known: HashSet<&PathBuf> = before.iter().map(|e| &e.path).collect();
        let new: HashSet<PathBuf> = now.iter().filter(|e| !known.contains(&e.path)).take(201).map(|e| e.path.clone()).collect();
        if new.len() > 200 {
            self.fresh.take();
        } else if !new.is_empty() {
            *self.fresh.borrow_mut() = (new, Some(Instant::now()));
        }
    }

    pub fn is_fresh(&self, path: &Path) -> bool {
        let f = self.fresh.borrow();
        f.1.is_some_and(|at| at.elapsed() < Duration::from_millis(1200)) && f.0.contains(path)
    }

    pub fn append_entries(&self, more: Vec<Entry>) {
        self.entries.borrow_mut().extend(more);
        self.rebuild_view();
        self.notify.reset();
    }

    /// Removes entries, keeping selection and focus of the others.
    pub fn retain(&self, keep: impl Fn(&Entry) -> bool) {
        let all = self.entries.take();
        let kept: Vec<Entry> = all.iter().filter(|e| keep(e)).cloned().collect();
        *self.entries.borrow_mut() = all;
        if kept.len() < self.entries.borrow().len() {
            self.set_entries(kept, &[]);
        }
    }

    pub fn clear(&self) {
        self.entries.borrow_mut().clear();
        self.selected.borrow_mut().clear();
        self.rebuild_view();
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

    pub fn set_only(&self, exts: Option<Vec<String>>) {
        self.set_options(|o| o.only = exts);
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

    /// Changes entries in place (tags, Git state, details). `f` returns
    /// whether it changed something. The order is kept unless the list is
    /// sorted, grouped or filtered by one of `affected`.
    pub fn update_entries(&self, affected: &[Col], mut f: impl FnMut(&mut Entry) -> bool) {
        let changed: HashSet<usize> = self.entries.borrow_mut().iter_mut().enumerate().filter_map(|(i, e)| f(e).then_some(i)).collect();
        if changed.is_empty() {
            return;
        }
        let matters = {
            let o = self.opts.borrow();
            o.sort.iter().any(|(c, _)| affected.contains(c)) || o.group.is_some_and(|c| affected.contains(&c)) || affected.iter().any(|c| o.picks.contains_key(c)) || o.filter.as_ref().is_some_and(|q| !q.tags.is_empty())
        };
        if matters {
            let focused = self.focused_entry_index();
            self.rebuild_view();
            self.focus.set(focused.and_then(|ei| self.view.borrow().iter().position(|&x| x == ei)));
            self.notify.reset();
            return;
        }
        let rows: Vec<usize> = self.view.borrow().iter().enumerate().filter(|(_, ei)| changed.contains(ei)).map(|(r, _)| r).collect();
        rows.into_iter().for_each(|r| self.notify.row_changed(r));
    }

    fn passes(e: &Entry, o: &ViewOptions, now: std::time::SystemTime, skip: Option<Col>) -> bool {
        (o.show_hidden || o.search_mode || !(e.is_hidden() || e.is_system()))
            && o.filter.as_ref().is_none_or(|q| q.matches_entry(e))
            && (e.is_dir || o.only.as_ref().is_none_or(|x| x.contains(&e.extension())))
            && o.picks.iter().all(|(c, set)| Some(*c) == skip || set.contains(&columns::group(e, *c, now, &o.tag_names).1))
    }

    fn rebuild_view(&self) {
        let opts = self.opts.borrow();
        let entries = self.entries.borrow();
        let now = std::time::SystemTime::now();
        let mut idx: Vec<usize> = (0..entries.len()).filter(|&i| Self::passes(&entries[i], &opts, now, None)).collect();
        // Group keys are worked out once, not at every comparison.
        let keys: HashMap<usize, (i32, String)> = match opts.group {
            Some(c) => idx.iter().map(|&i| (i, columns::group(&entries[i], c, now, &opts.tag_names))).collect(),
            None => HashMap::new(),
        };
        let group_down = opts.group.is_some_and(|g| opts.sort.first().is_some_and(|(c, asc)| *c == g && !asc));
        idx.sort_by(|&a, &b| {
            use std::cmp::Ordering;
            let (ea, eb) = (&entries[a], &entries[b]);
            if opts.group.is_some() {
                let (ka, kb) = (&keys[&a], &keys[&b]);
                let o = ka.0.cmp(&kb.0).then_with(|| cairn::util::natural_cmp(&ka.1, &kb.1));
                // Date groups count upwards into the past: newest first.
                let dates = matches!(opts.group, Some(Col::Modified | Col::Created | Col::Accessed));
                let o = if group_down != dates { o.reverse() } else { o };
                if o != Ordering::Equal {
                    return o;
                }
            }
            if opts.folders_first && ea.is_dir != eb.is_dir {
                return eb.is_dir.cmp(&ea.is_dir);
            }
            for &(c, asc) in &opts.sort {
                let o = columns::compare(ea, eb, c);
                if o != Ordering::Equal {
                    return if asc { o } else { o.reverse() };
                }
            }
            columns::compare(ea, eb, Col::Name)
        });
        let mut groups: Vec<(usize, String)> = Vec::new();
        if opts.group.is_some() {
            for (row, i) in idx.iter().enumerate() {
                let label = &keys[i].1;
                if groups.last().is_none_or(|(_, l)| l != label) {
                    groups.push((row, label.clone()));
                }
            }
        }
        drop(entries);
        drop(opts);
        *self.view.borrow_mut() = idx;
        *self.groups.borrow_mut() = groups;
        self.rebuild_grid();
    }

    /// Title of the group that starts at `row`, with its number of items.
    fn group_at(&self, row: usize) -> Option<(String, usize)> {
        let groups = self.groups.borrow();
        let i = groups.binary_search_by_key(&row, |g| g.0).ok()?;
        let end = groups.get(i + 1).map(|g| g.0).unwrap_or(self.view.borrow().len());
        Some((groups[i].1.clone(), end - row))
    }

    /// Number of group titles above `row`, its own included.
    pub fn headers_until(&self, row: usize) -> usize {
        self.groups.borrow().partition_point(|g| g.0 <= row)
    }

    /// Rows between two heights of the list (for rubber-band selection).
    pub fn rows_between(&self, y0: f32, y1: f32, row_h: f32, head_h: f32) -> Vec<usize> {
        let n = self.view.borrow().len();
        let top = |r: usize| r as f32 * row_h + self.headers_until(r) as f32 * head_h;
        let first = {
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if top(mid) + row_h <= y0 { lo = mid + 1 } else { hi = mid }
            }
            lo
        };
        (first..n).take_while(|&r| top(r) < y1).collect()
    }

    /// The choices of a column's drop-down: (label, number of items, ticked).
    /// Items left out by this column's own ticks are still counted.
    pub fn group_choices(&self, c: Col) -> Vec<(String, usize, bool)> {
        let o = self.opts.borrow();
        let now = std::time::SystemTime::now();
        let mut found: HashMap<(i32, String), usize> = HashMap::new();
        for e in self.entries.borrow().iter().filter(|e| Self::passes(e, &o, now, Some(c))) {
            *found.entry(columns::group(e, c, now, &o.tag_names)).or_default() += 1;
        }
        let mut v: Vec<_> = found.into_iter().collect();
        v.sort_by(|a, b| a.0.0.cmp(&b.0.0).then_with(|| cairn::util::natural_cmp(&a.0.1, &b.0.1)));
        v.into_iter().map(|((_, label), n)| { let on = o.picks.get(&c).is_some_and(|p| p.contains(&label)); (label, n, on) }).collect()
    }

    /// The longest text of a column among the first few thousand rows.
    pub fn longest(&self, c: Col) -> usize {
        let o = self.opts.borrow();
        let entries = self.entries.borrow();
        self.view.borrow().iter().take(5000).map(|&i| columns::text(&entries[i], c, &o.tag_names).chars().count()).max().unwrap_or(0)
    }

    // ---- grid lines ---------------------------------------------------------

    pub fn set_grid_cols(&self, cols: usize) {
        if self.grid_cols.replace(cols.max(1)) != cols.max(1) {
            self.rebuild_grid();
        }
    }

    /// The grid is drawn line by line; groups start on a new line.
    fn rebuild_grid(&self) {
        let n = self.view.borrow().len();
        let cols = self.grid_cols.get().max(1);
        let mut starts: Vec<usize> = self.groups.borrow().iter().map(|g| g.0).collect();
        if starts.is_empty() {
            starts.push(0);
        }
        let mut lines = Vec::new();
        let mut above = 0;
        for (i, &s) in starts.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(n);
            let mut at = s;
            while at < end {
                let head = if at == s { self.group_at(s) } else { None };
                let (title, size) = head.unwrap_or_default();
                above += (at == s && size > 0) as i32;
                lines.push(GridLine { start: at as i32, count: (end - at).min(cols) as i32, group: title.into(), group_count: size as i32, above });
                at += cols;
            }
        }
        *self.grid.borrow_mut() = lines;
        self.grid_notify.reset();
    }

    /// The row at a height of the list, its group's title included.
    pub fn row_at(&self, y: f32, row_h: f32, head_h: f32) -> usize {
        let groups = self.groups.borrow();
        // Where a row begins: the titles of the groups before its own.
        let begins = |r: usize| r as f32 * row_h + groups.partition_point(|g| g.0 < r) as f32 * head_h;
        last_that(self.view.borrow().len(), |r| begins(r) <= y)
    }

    /// The same for the lines of the grid.
    pub fn line_at(&self, y: f32, tile_h: f32, head_h: f32) -> usize {
        let grid = self.grid.borrow();
        last_that(grid.len(), |l| l as f32 * tile_h + (grid[l].above - !grid[l].group.is_empty() as i32) as f32 * head_h <= y)
    }

    fn grid_line_of(&self, row: usize) -> usize {
        self.grid.borrow().partition_point(|l| l.start as usize <= row).saturating_sub(1)
    }

    /// The item above or below `row` in the grid.
    pub fn grid_step(&self, row: usize, down: bool) -> usize {
        let line = self.grid_line_of(row);
        let grid = self.grid.borrow();
        let Some(cur) = grid.get(line) else { return row };
        let x = row - cur.start as usize;
        let next = if down { grid.get(line + 1) } else { line.checked_sub(1).and_then(|l| grid.get(l)) };
        next.map(|l| l.start as usize + x.min(l.count as usize - 1)).unwrap_or(row)
    }

    /// (lines, group titles) above the line of `row`, for scrolling to it.
    pub fn grid_position(&self, row: usize) -> (usize, usize) {
        let line = self.grid_line_of(row);
        (line, self.grid.borrow().iter().take(line).filter(|l| !l.group.is_empty()).count())
    }

    /// Items in a rectangle of the grid: heights in pixels, columns by number.
    pub fn grid_between(&self, y0: f32, y1: f32, c0: usize, c1: usize, tile_h: f32, head_h: f32) -> Vec<usize> {
        let mut y = 0.0;
        let mut out = Vec::new();
        for l in self.grid.borrow().iter() {
            let top = y + if l.group.is_empty() { 0.0 } else { head_h };
            y = top + tile_h;
            if y > y0 && top < y1 {
                out.extend((c0..=c1).filter(|c| *c < l.count as usize).map(|c| l.start as usize + c));
            }
        }
        out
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
        let size = e.effective_size().map(format_size).unwrap_or_default();
        let grid = opts.thumbs == ThumbWant::Thumbnails;
        let mut thumb = if grid && wants_thumbnail(e.category) { self.thumbs.get_or_request(&e.path, ThumbKind::Thumbnail) } else { Image::default() };
        // Programs and shortcuts always show their own icon; everything else
        // only when the user chose the system's icons.
        if thumb.size().width == 0 && (opts.system_icons || has_own_icon(e)) && !e.path.as_os_str().is_empty() {
            thumb = self.thumbs.get_or_request(&e.path, if grid { ThumbKind::LargeIcon } else { ThumbKind::Icon });
        }
        let folder = if let Some(f) = &e.display_folder {
            f.clone()
        } else if opts.search_mode || opts.root.is_some() {
            let parent = e.path.parent().unwrap_or(Path::new(""));
            match opts.root.as_deref().and_then(|r| parent.strip_prefix(r).ok()) {
                Some(rel) if rel.as_os_str().is_empty() => "(this folder)".to_string(),
                Some(rel) => rel.display().to_string(),
                None => parent.to_string_lossy().to_string(),
            }
        } else {
            String::new()
        };
        let cells: Vec<SharedString> = opts
            .columns
            .iter()
            .skip(1)
            .map(|c| if *c == Col::Folder { folder.as_str().into() } else { columns::text(e, *c, &opts.tag_names).into() })
            .collect();
        let (group, group_count) = self.group_at(row).unwrap_or_default();
        Some(FileRow {
            cells: crate::app::vec_model(cells),
            group: group.into(),
            group_count: group_count as i32,
            above: self.headers_until(row) as i32,
            tags: e.tags as i32,
            git: e.git as i32,
            name: SharedString::from(name),
            kind_label: e.kind_label().into(),
            size: size.into(),
            modified: format_datetime(e.modified).into(),
            folder: folder.into(),
            snippet: e.snippet.as_str().into(),
            category: e.category.as_i32(),
            thumb,
            is_dir: e.is_dir,
            selected: self.selected.borrow().contains(&ei),
            dimmed: e.is_hidden() || self.cut.borrow().contains(&e.path),
            focused: self.focus.get() == Some(row),
            cloud: cairn::fs::entry::cloud_state(e.attrs),
            fresh: self.is_fresh(&e.path),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// The last of `n` things in a row for which `holds`; it does for the first
/// ones and not for the others. 0 if it does for none.
pub fn last_that(n: usize, holds: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if holds(mid) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo.saturating_sub(1)
}

/// The grid's lines as a Slint model.
pub struct GridModel(pub Rc<FileListModel>);

impl Model for GridModel {
    type Data = GridLine;
    fn row_count(&self) -> usize {
        self.0.grid.borrow().len()
    }
    fn row_data(&self, row: usize) -> Option<GridLine> {
        self.0.grid.borrow().get(row).cloned()
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.0.grid_notify
    }
}

fn wants_thumbnail(cat: Category) -> bool {
    matches!(cat, Category::Image | Category::Video | Category::Pdf | Category::Document | Category::Presentation | Category::Spreadsheet | Category::Font | Category::Code | Category::Text)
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
            capacity: 400,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[(&str, bool)], group: Option<Col>) -> Rc<FileListModel> {
        let m = FileListModel::new(ThumbCache::new(|_| {}));
        m.set_options(|o| o.group = group);
        let entries = names.iter().map(|(n, d)| Entry { name: n.to_string(), path: PathBuf::from(format!("C:/t/{n}")), is_dir: *d, category: cairn::fs::entry::classify(n), ..Default::default() }).collect();
        m.set_entries(entries, &[]);
        m
    }

    /// Rows with group titles: what is at a height is what is drawn there.
    #[test]
    fn rows_lie_where_they_are_drawn() {
        let many: Vec<(String, bool)> = (0..200).map(|i| (format!("{} file {i:03}.{}", ['a', 'b', 'k', 'z'][i % 4], ["txt", "png", "rs"][i % 3]), false)).collect();
        let names: Vec<(&str, bool)> = many.iter().map(|(n, d)| (n.as_str(), *d)).collect();
        for group in [None, Some(Col::Extension), Some(Col::Name)] {
            let m = list(&names, group);
            let (row_h, head_h) = (29.0, 30.0);
            let mut y = 0.0;
            for r in 0..m.visible_count() {
                let row = m.row_data(r).unwrap();
                let own = !row.group.is_empty() as i32;
                // The place the list gives it in Slint.
                assert_eq!(r as f32 * row_h + (row.above - own) as f32 * head_h, y);
                let high = row_h + own as f32 * head_h;
                assert_eq!((m.row_at(y, row_h, head_h), m.row_at(y + high - 1.0, row_h, head_h)), (r, r));
                y += high;
            }
            assert_eq!(m.row_at(-50.0, row_h, head_h), 0);
            assert_eq!(m.row_at(y + 5000.0, row_h, head_h), m.visible_count() - 1);
            m.set_grid_cols(7);
            let g = GridModel(m.clone());
            let mut y = 0.0;
            for l in 0..g.row_count() {
                let line = g.row_data(l).unwrap();
                let own = !line.group.is_empty() as i32;
                assert_eq!(l as f32 * 126.0 + (line.above - own) as f32 * head_h, y);
                assert_eq!(m.line_at(y, 126.0, head_h), l);
                y += 126.0 + own as f32 * head_h;
                assert_eq!(m.line_at(y - 1.0, 126.0, head_h), l);
            }
        }
        assert_eq!(last_that(0, |_| true), 0);
    }
}
