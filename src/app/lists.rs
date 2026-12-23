//! How file lists are shown: view, sort order, groups, columns and their
//! drop-downs, the filter box (with subfolders), tags, and the Sort and View
//! menus of every page.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use slint::{ComponentHandle, Model, SharedString};

use cairn::db::{tag_key, FolderView};
use cairn::fs::columns::{self, Col};
use cairn::fs::entry::Entry;
use cairn::search::{query, walker};
use cairn::util::format_count;

use super::menus::{checked, item, sep};
use super::model::ThumbWant;
use super::state::{ListLook, Location};
use super::{post, vec_model, App};
use crate::*;

/// Matches in subfolders shown at most.
const DEEP_LIMIT: usize = 20_000;

pub const HOME_SORTS: [&str; 5] = ["As arranged", "Name", "Last used", "Type", "Size"];

impl App {
    /// The settings key under which a page keeps its columns.
    fn columns_key(loc: &Location) -> Option<&'static str> {
        match loc {
            Location::Folder(_) => Some("layout.columns"),
            Location::Search(_) => Some("layout.columns.search"),
            Location::RecycleBin => Some("layout.columns.recycle"),
            Location::Archive(..) => Some("layout.columns.archive"),
            _ => None,
        }
    }

    fn default_columns(&self, loc: &Location) -> Vec<(Col, f32)> {
        if let Some(saved) = Self::columns_key(loc).and_then(|k| self.db.get(k)) {
            return columns::parse_layout(&saved);
        }
        let w = |c: Col| (c, c.default_width());
        match loc {
            Location::Search(_) => vec![w(Col::Name), w(Col::Folder), w(Col::Modified), w(Col::Type), w(Col::Size)],
            Location::RecycleBin => vec![w(Col::Name), w(Col::Folder), w(Col::Modified), w(Col::Size), w(Col::Type)],
            _ => columns::default_layout(),
        }
    }

    /// The settings key under which a page that isn't a folder keeps its view.
    fn look_key(loc: &Location) -> Option<&'static str> {
        match loc {
            Location::Search(_) => Some("look.search"),
            Location::RecycleBin => Some("look.recycle"),
            Location::Archive(..) => Some("look.archive"),
            _ => None,
        }
    }

    /// Loads the look a folder was left with. The Recycle Bin, archives and
    /// searches have one of their own, with columns until another is chosen
    /// there: they don't take over the icons of the folder one comes from.
    pub fn load_look(&mut self, p: usize) {
        let loc = self.panes[p].tab().location().clone();
        self.panes[p].columns = self.default_columns(&loc);
        if let Some(key) = Self::look_key(&loc) {
            let saved = self.db.get(key).unwrap_or_default();
            let mut parts = saved.split('|');
            let view = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let sort = parts.next().map(ListLook::parse_sort);
            let group = parts.next().and_then(|g| g.parse().ok()).and_then(Col::from_i32);
            let tab = self.panes[p].tab_mut();
            if tab.folder_look.is_none() {
                tab.folder_look = Some(tab.look.clone());
            }
            tab.look = ListLook { view, sort: sort.unwrap_or_else(|| ListLook::parse_sort("")), group };
        } else if let Some(look) = self.panes[p].tab_mut().folder_look.take() {
            self.panes[p].tab_mut().look = look;
        }
        if let Location::Folder(path) = &loc {
            if let Some(v) = self.db.folder_view(path) {
                let pane = &mut self.panes[p];
                pane.tab_mut().look = ListLook { view: v.view, sort: ListLook::parse_sort(&v.order), group: Col::from_i32(v.group) };
                if v.columns.contains(':') {
                    pane.columns = columns::parse_layout(&v.columns);
                }
            }
        }
    }

    /// Passes the tab's look, filters and the settings on to the list.
    pub fn apply_look(&mut self, p: usize) {
        let pane = &self.panes[p];
        let tab = pane.tab();
        let loc = tab.location();
        let (recycle, search) = (matches!(loc, Location::RecycleBin), matches!(loc, Location::Search(_)));
        let s = &self.settings;
        let thumbs = if recycle {
            ThumbWant::None
        } else if tab.look.view == 2 {
            ThumbWant::Thumbnails
        } else if s.system_icons {
            ThumbWant::SmallIcons
        } else {
            ThumbWant::None
        };
        let mut shown: Vec<Col> = pane.columns.iter().map(|c| c.0).collect();
        if pane.deep.active && !shown.contains(&Col::Folder) {
            shown.insert(1, Col::Folder); // where the matches in subfolders are
        }
        let filter = self.parse_filter(&tab.filter).ok().flatten();
        let root = if search || pane.deep.active { loc.path().map(Path::to_path_buf) } else { None };
        let (sort, group, picks) = (tab.look.sort.clone(), tab.look.group, tab.picks.clone());
        let (si, sh, se, ff, names) = (s.system_icons, s.show_hidden || recycle, s.show_extensions, s.folders_first && !search, self.tag_names.clone());
        pane.model.set_options(|o| {
            o.system_icons = si;
            o.root = root;
            o.sort = sort;
            o.group = group;
            o.picks = picks;
            o.filter = filter;
            o.show_hidden = sh;
            o.show_extensions = se;
            o.folders_first = ff;
            o.search_mode = search || recycle;
            o.thumbs = thumbs;
            o.columns = shown;
            o.tag_names = names;
        });
        self.sync_columns(p);
    }

    /// Updates the header cells, touching only what changed so that dragging
    /// a column edge isn't interrupted.
    pub fn sync_columns(&mut self, p: usize) {
        let pane = &self.panes[p];
        let tab = pane.tab();
        let recycle = matches!(tab.location(), Location::RecycleBin);
        let mut cols = pane.columns.clone();
        if pane.deep.active && !cols.iter().any(|c| c.0 == Col::Folder) {
            cols.insert(1, (Col::Folder, Col::Folder.default_width()));
        }
        let grow = self.grow();
        columns::fill_name(&mut cols, pane.list_width / grow);
        let specs: Vec<ColumnSpec> = cols
            .iter()
            .map(|(c, w)| {
                let at = tab.look.sort.iter().position(|(k, _)| k == c);
                ColumnSpec {
                    id: *c as i32,
                    title: match c {
                        Col::Folder if recycle => "Original location",
                        Col::Modified if recycle => "Date deleted",
                        c => c.title(),
                    }
                    .into(),
                    width: *w * grow,
                    right: c.right_aligned(),
                    sort: at.map(|i| if tab.look.sort[i].1 { 1 } else { 2 }).unwrap_or(0),
                    level: at.map(|i| if tab.look.sort.len() > 1 { i as i32 + 1 } else { 0 }).unwrap_or(0),
                    filtered: tab.picks.contains_key(c),
                }
            })
            .collect();
        let m = &pane.column_specs;
        if m.row_count() != specs.len() || (0..specs.len()).any(|i| m.row_data(i).is_none_or(|r| r.id != specs[i].id)) {
            m.set_vec(specs);
            return;
        }
        for (i, s) in specs.into_iter().enumerate() {
            if m.row_data(i).as_ref() != Some(&s) {
                m.set_row_data(i, s);
            }
        }
    }

    /// Remembers view, sort order, groups and columns for what the pane shows.
    pub fn save_folder_view(&mut self, p: usize) {
        let loc = self.panes[p].tab().location().clone();
        let layout = columns::format_layout(&self.panes[p].columns);
        if let Location::Folder(folder) = &loc {
            let look = &self.panes[p].tab().look;
            let v = FolderView { view: look.view, order: look.sort_text(), group: look.group.map(|c| c as i32).unwrap_or(-1), columns: layout };
            self.db.set_folder_view(folder, &v);
        } else if let Some(k) = Self::columns_key(&loc) {
            self.db.set(k, &layout);
        }
        if let Some(k) = Self::look_key(&loc) {
            let look = &self.panes[p].tab().look;
            self.db.set(k, &format!("{}|{}|{}", look.view, look.sort_text(), look.group.map(|c| c as i32).unwrap_or(-1)));
        }
    }

    fn look_changed(&mut self, p: usize) {
        self.apply_look(p);
        self.save_folder_view(p);
        self.after_filter(p);
        self.start_details(p);
    }

    /// Sorts by a column; `add` keeps the current one and uses this one for
    /// items that are equal in it.
    pub fn sort_by(&mut self, p: usize, col: i32, add: bool) {
        let Some(c) = Col::from_i32(col) else { return };
        let sort = &mut self.panes[p].tab_mut().look.sort;
        let at = sort.iter().position(|(k, _)| *k == c);
        match (add, at) {
            (_, Some(i)) if add || i == 0 => {
                sort[i].1 = !sort[i].1;
                if !add {
                    sort.truncate(1);
                }
            }
            (true, _) => {
                sort.truncate(1);
                sort.push((c, c.ascending_first()));
            }
            _ => *sort = vec![(c, c.ascending_first())],
        }
        self.look_changed(p);
    }

    pub fn set_sort(&mut self, p: usize, c: Col, asc: bool) {
        let sort = &mut self.panes[p].tab_mut().look.sort;
        let second = sort.get(1).copied().filter(|s| s.0 != c);
        *sort = std::iter::once((c, asc)).chain(second).collect();
        self.look_changed(p);
    }

    pub fn set_group(&mut self, p: usize, group: Option<Col>) {
        self.panes[p].tab_mut().look.group = group;
        self.look_changed(p);
    }

    pub fn set_view(&mut self, p: usize, view: i32) {
        // Home has views of its own: cards, list, large cards.
        if matches!(self.panes[p].tab().location(), Location::Home) {
            return self.set_home_view(view);
        }
        self.panes[p].tab_mut().look.view = view;
        self.look_changed(p);
        self.panes[p].peek_path = PathBuf::new();
        self.load_parents(p);
        self.load_peek(p);
    }

    fn set_home_view(&mut self, view: i32) {
        self.settings.home_view = view.clamp(0, 2);
        self.db.set("home-view", &self.settings.home_view.to_string());
        self.ui().global::<HomeData>().set_view(self.settings.home_view);
    }

    /// Bigger and smaller icons, like Explorer: from a list to icons and,
    /// below the smallest icons, back to the list with its columns.
    pub fn step_icon_size(&mut self, dir: i32) {
        const SIZES: [f32; 6] = [40.0, 56.0, 72.0, 96.0, 128.0, 176.0];
        let p = self.active;
        // Nothing to make bigger or smaller: Home, Settings, empty folders.
        let files = matches!(self.panes[p].tab().location(), Location::Folder(_) | Location::Search(_) | Location::Archive(..) | Location::RecycleBin);
        if !files || self.panes[p].model.visible_count() == 0 && self.panes[p].tab().look.view != 2 {
            return;
        }
        if self.panes[p].tab().look.view != 2 {
            if dir > 0 {
                self.set_view(p, 2);
                self.set_icon_size(SIZES[0]);
            }
            return;
        }
        let ui = self.ui();
        let l = ui.global::<LayoutData>();
        let cur = l.get_grid_icon();
        let next = if dir > 0 { SIZES.iter().copied().find(|&s| s > cur + 1.0) } else { SIZES.iter().rev().copied().find(|&s| s < cur - 1.0) };
        match next {
            Some(n) => self.set_icon_size(n),
            None if dir < 0 => self.set_view(p, 0),
            None => {}
        }
    }

    fn set_icon_size(&mut self, size: f32) {
        self.ui().global::<LayoutData>().set_grid_icon(size);
        self.db.set("layout.grid-icon", &size.to_string());
    }

    pub fn grid_cols_changed(&mut self, p: usize, cols: i32) {
        if let Some(pane) = self.panes.get_mut(p) {
            pane.model.set_grid_cols(cols.max(1) as usize);
        }
    }

    // ---- columns ------------------------------------------------------------------

    /// How much wider columns and crumbs are with large text.
    pub fn grow(&self) -> f32 {
        (self.ui().global::<Theme>().get_font_body() / 13.0).max(1.0)
    }

    pub fn list_width(&mut self, p: usize, width: f32) {
        if let Some(pane) = self.panes.get_mut(p).filter(|x| (x.list_width - width).abs() > 0.5) {
            pane.list_width = width;
            self.sync_columns(p);
        }
    }

    pub fn column_width(&mut self, p: usize, id: i32, width: f32, done: bool) {
        let Some(c) = Col::from_i32(id) else { return };
        let width = (width / self.grow()).clamp(50.0, 1200.0);
        if let Some(x) = self.panes[p].columns.iter_mut().find(|x| x.0 == c) {
            x.1 = width;
        }
        self.sync_columns(p);
        if done {
            self.save_folder_view(p);
        }
    }

    /// Moves a column by `dx` pixels, as dragged.
    pub fn column_move(&mut self, p: usize, id: i32, dx: f32) {
        let cols = &mut self.panes[p].columns;
        let Some(i) = cols.iter().position(|c| c.0 as i32 == id).filter(|i| *i > 0) else { return };
        let (mut at, mut left) = (i, dx);
        while left > 0.0 && at + 1 < cols.len() && left > cols[at + 1].1 / 2.0 {
            left -= cols[at + 1].1;
            at += 1;
        }
        while left < 0.0 && at > 1 && -left > cols[at - 1].1 / 2.0 {
            left += cols[at - 1].1;
            at -= 1;
        }
        if at != i {
            let c = cols.remove(i);
            cols.insert(at, c);
            self.apply_look(p);
            self.save_folder_view(p);
            self.sync_pane(p);
        }
    }

    pub fn column_fit(&mut self, p: usize, id: i32) {
        let ids: Vec<Col> = match Col::from_i32(id) {
            Some(c) => vec![c],
            None => self.panes[p].columns.iter().map(|c| c.0).collect(),
        };
        let scale = self.ui().global::<Theme>().get_font_body() / 13.0;
        for c in ids {
            let chars = self.panes[p].model.longest(c).max(c.title().chars().count() + 3) as f32;
            let w = (chars * 7.0 * scale + if c == Col::Name { 56.0 } else { 26.0 }).clamp(60.0, 700.0);
            self.column_width(p, c as i32, w.max(60.0), false);
        }
        self.save_folder_view(p);
    }

    fn column_toggle(&mut self, p: usize, c: Col) {
        let cols = &mut self.panes[p].columns;
        match cols.iter().position(|x| x.0 == c) {
            Some(0) => return,
            Some(i) => {
                cols.remove(i);
            }
            None => cols.push((c, c.default_width())),
        }
        self.apply_look(p);
        self.save_folder_view(p);
        self.sync_pane(p);
        self.start_details(p);
        self.start_git(p);
    }

    /// Right-click on a header: choose and fit columns.
    pub fn header_menu(&mut self, p: usize, id: i32, x: f32, y: f32) {
        self.menu.pane = p;
        self.menu.kind = format!("header:{id}");
        let shown: Vec<Col> = self.panes[p].columns.iter().map(|c| c.0).collect();
        let mut m = vec![item("column-fit", "Size this column to fit", ""), item("column-fit-all", "Size all columns to fit", ""), sep()];
        m.extend(columns::ALL.into_iter().skip(1).map(|c| item(&format!("column:{}", c as i32), &checked(c.title(), shown.contains(&c)), "")));
        m.extend([sep(), item("columns-reset", "Reset columns", "")]);
        self.show_menu(m, x, y);
    }

    /// The drop-down of a column: both sort directions, grouping, and the
    /// groups to show.
    pub fn column_menu(&mut self, p: usize, id: i32, x: f32, y: f32) {
        let Some(c) = Col::from_i32(id) else { return };
        self.hide_tip();
        self.column_menu_for = Some((p, c));
        let (up, down) = c.directions();
        let ui = self.ui();
        let m = ui.global::<ColumnMenu>();
        m.set_title(c.title().into());
        m.set_up(up.into());
        m.set_down(down.into());
        m.set_x(x);
        m.set_y(y);
        m.set_search(SharedString::default());
        m.set_visible(true);
        self.window_opened();
        self.refresh_column_menu();
    }

    fn refresh_column_menu(&mut self) {
        let Some((p, c)) = self.column_menu_for else { return };
        let tab = self.panes[p].tab();
        let ui = self.ui();
        let m = ui.global::<ColumnMenu>();
        m.set_sorted(match tab.look.sort.first() {
            Some((k, asc)) if *k == c => if *asc { 1 } else { 2 },
            _ => 0,
        });
        m.set_grouped(tab.look.group == Some(c));
        let needle = m.get_search().to_lowercase();
        let choices = self.panes[p].model.group_choices(c);
        m.set_any(tab.picks.contains_key(&c));
        let rows: Vec<ColumnChoice> = choices.into_iter().filter(|(l, ..)| needle.is_empty() || l.to_lowercase().contains(&needle)).take(500).map(|(label, n, on)| ColumnChoice { label: label.into(), count: format_count(n as u64).into(), on }).collect();
        m.set_choices(vec_model(rows));
    }

    /// Something was chosen in a column's drop-down.
    pub fn column_menu_action(&mut self, act: &str, label: &str) {
        let Some((p, c)) = self.column_menu_for else { return };
        match act {
            "up" => self.set_sort(p, c, true),
            "down" => self.set_sort(p, c, false),
            "then" => self.sort_by(p, c as i32, true),
            "group" => {
                let g = if self.panes[p].tab().look.group == Some(c) { None } else { Some(c) };
                self.set_group(p, g);
            }
            "pick" => {
                let picks = &mut self.panes[p].tab_mut().picks;
                let set = picks.entry(c).or_default();
                if !set.remove(label) {
                    set.insert(label.to_string());
                }
                if set.is_empty() {
                    picks.remove(&c);
                }
                self.look_changed(p);
            }
            "clear" => {
                self.panes[p].tab_mut().picks.remove(&c);
                self.look_changed(p);
            }
            "search" => {}
            _ => {
                self.ui().global::<ColumnMenu>().set_visible(false);
                self.column_menu_for = None;
                self.request_list_focus();
                return;
            }
        }
        if matches!(act, "pick" | "clear" | "search") {
            self.refresh_column_menu();
        } else {
            self.column_menu_action("close", "");
        }
    }

    // ---- the filter box ----------------------------------------------------------------

    fn parse_filter(&self, text: &str) -> Result<Option<query::Query>, String> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mut q = query::parse(text, SystemTime::now())?;
        q.tag_names = self.tag_names.to_vec();
        Ok(Some(q))
    }

    pub fn filter_changed(&mut self, p: usize, text: &str) {
        self.panes[p].tab_mut().filter = text.to_string();
        match self.panes[p].tab().location() {
            Location::Home => {
                self.refresh_home();
                return self.sync_pane(p);
            }
            Location::Settings => {
                self.find_settings(text);
                return self.sync_pane(p);
            }
            Location::Storage(_) | Location::Duplicates(_) => {
                return self.sync_pane(p);
            }
            _ => {}
        }
        self.stop_deep(p);
        self.apply_look(p);
        self.after_filter(p);
        self.start_deep(p);
        self.sync_pane(p);
    }

    /// Enter in the filter box: pages without files search instead.
    pub fn filter_accepted(&mut self, p: usize, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if matches!(self.panes[p].tab().location(), Location::Home) {
            self.panes[p].tab_mut().filter.clear();
            self.refresh_home();
            let Some(home) = shell_home() else { return };
            self.navigate_to(p, Location::Search(home));
            let state = SearchState { query: text.into(), scope_index: if self.index_ready() { 1 } else { 0 }, ..Default::default() };
            self.search_run(p, state);
        }
    }

    pub fn set_deep(&mut self, p: usize, on: bool) {
        self.settings.deep_filter = on;
        self.db.set_bool("deep-filter", on);
        self.ui().global::<Prefs>().set_deep_filter(on);
        let text = self.panes[p].tab().filter.clone();
        self.filter_changed(p, &text);
    }

    /// Takes the matches from subfolders out of the list again.
    pub fn stop_deep(&mut self, p: usize) {
        let pane = &mut self.panes[p];
        pane.deep.stop();
        pane.deep.truncated = false;
        if std::mem::take(&mut pane.deep.active) {
            pane.deep.results.clear();
            if let Some(dir) = pane.tab().folder().map(Path::to_path_buf) {
                pane.model.retain(|e| e.path.parent() == Some(dir.as_path()));
            }
        }
    }

    /// Looks for the filter text in all subfolders, adding matches as they
    /// are found.
    pub fn start_deep(&mut self, p: usize) {
        let Some(dir) = self.panes[p].tab().folder().map(Path::to_path_buf) else { return };
        let Ok(Some(mut q)) = self.parse_filter(&self.panes[p].tab().filter) else { return };
        if !self.settings.deep_filter {
            return;
        }
        q.include_hidden = self.settings.show_hidden;
        let cancel = Arc::new(AtomicBool::new(false));
        let d = &mut self.panes[p].deep;
        d.cancel = Some(cancel.clone());
        d.running = true;
        let gn = d.generation;
        let params = walker::SearchParams { roots: vec![dir], query: q, content: None, threads: self.settings.search_threads.clamp(1, 8) as usize, max_results: DEEP_LIMIT, tags: Arc::new(self.tags.clone()), skip_top: true };
        std::thread::spawn(move || {
            // Wait for a pause in typing.
            std::thread::sleep(Duration::from_millis(220));
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            walker::run(params, cancel, &move |ev| match ev {
                walker::SearchEvent::Batch(b) => post(move |app| app.deep_batch(p, gn, b)),
                walker::SearchEvent::Progress { .. } => {}
                walker::SearchEvent::Done { truncated, .. } => post(move |app| app.deep_done(p, gn, truncated)),
            });
        });
    }

    fn deep_batch(&mut self, p: usize, gn: u64, mut batch: Vec<Entry>) {
        if self.panes[p].deep.generation != gn {
            return;
        }
        self.decorate(&mut batch);
        let pane = &mut self.panes[p];
        pane.deep.results.extend(batch.iter().cloned());
        if !std::mem::replace(&mut pane.deep.active, true) {
            self.apply_look(p); // shows the Folder column
        }
        self.panes[p].model.append_entries(batch);
        self.after_filter(p);
        self.sync_pane(p);
    }

    fn deep_done(&mut self, p: usize, gn: u64, truncated: bool) {
        let d = &mut self.panes[p].deep;
        if d.generation != gn {
            return;
        }
        (d.running, d.truncated, d.cancel) = (false, truncated, None);
        self.after_filter(p);
        self.sync_pane(p);
    }

    /// The text shown when the filter leaves nothing.
    pub fn after_filter(&mut self, p: usize) {
        let error = self.parse_filter(&self.panes[p].tab().filter).err();
        let pane = &mut self.panes[p];
        if pane.loading || pane.message_is_error {
            return;
        }
        let filtered = !pane.tab().filter.trim().is_empty() || !pane.tab().picks.is_empty();
        pane.message = if let Some(e) = error {
            e
        } else if pane.model.visible_count() > 0 {
            String::new()
        } else if pane.deep.running {
            "Looking in subfolders…".into()
        } else if filtered {
            "No matches".into()
        } else if pane.model.total_entries() > 0 {
            if p > 1 { "No files of this type here".into() } else { "Only hidden items — press Ctrl+H to show them".into() }
        } else {
            pane.message.clone()
        };
        self.sync_pane(p);
    }

    /// Filter part of the status bar.
    pub fn filter_note(&self, p: usize) -> String {
        let d = &self.panes[p].deep;
        match (d.running, d.active) {
            (true, _) => "  ·  looking in subfolders…".into(),
            (false, true) => format!("  ·  {} in subfolders{}", format_count(d.results.len() as u64), if d.truncated { " (first ones only)" } else { "" }),
            _ => String::new(),
        }
    }

    // ---- tags ------------------------------------------------------------------------------

    /// Adds what Cairn knows about items: their tags.
    pub fn decorate(&self, entries: &mut [Entry]) {
        if self.tags.is_empty() {
            return;
        }
        for e in entries {
            e.tags = self.tags.get(&tag_key(&e.path)).copied().unwrap_or(0);
        }
    }

    /// Switches a tag on or off for items (off if all have it).
    pub fn toggle_tag(&mut self, paths: &[PathBuf], index: usize) {
        let bit = 1u8 << index.min(7);
        let keys: Vec<PathBuf> = paths.iter().map(|p| tag_key(p)).collect();
        let on = !keys.iter().all(|k| self.tags.get(k).is_some_and(|m| m & bit != 0));
        self.change_tags(&keys, |m| if on { m | bit } else { m & !bit });
    }

    pub fn clear_tags(&mut self, paths: &[PathBuf]) {
        let keys: Vec<PathBuf> = paths.iter().map(|p| tag_key(p)).collect();
        self.change_tags(&keys, |_| 0);
    }

    fn change_tags(&mut self, keys: &[PathBuf], f: impl Fn(u8) -> u8) {
        for k in keys {
            let m = f(self.tags.get(k).copied().unwrap_or(0));
            self.db.set_tags(k, m);
            if m == 0 { self.tags.remove(k) } else { self.tags.insert(k.clone(), m) };
        }
        self.tags_changed();
    }

    pub fn tags_changed(&mut self) {
        for p in 0..self.panes.len() {
            let tags = &self.tags;
            self.panes[p].model.update_entries(&[Col::Tags], |e| {
                let m = tags.get(&tag_key(&e.path)).copied().unwrap_or(0);
                std::mem::replace(&mut e.tags, m) != m
            });
        }
        self.refresh_tag_list();
    }

    /// Tags in the sidebar, with the number of items that have them.
    pub fn refresh_tag_list(&mut self) {
        let rows: Vec<TagRow> = self
            .tag_names
            .iter()
            .enumerate()
            .map(|(i, n)| TagRow { name: n.as_str().into(), index: i as i32, count: self.tags.values().filter(|m| *m >> i & 1 != 0).count() as i32 })
            .collect();
        let ui = self.ui();
        let h = ui.global::<HomeData>();
        h.set_tags(super::renew(h.get_tags(), rows, |t| t.index));
    }

    /// Everything with a tag, from anywhere, as a search page.
    pub fn show_tagged(&mut self, index: usize) {
        let p = self.active;
        let name = self.tag_names.get(index).cloned().unwrap_or_default();
        let Some(home) = shell_home() else { return };
        let mut found: Vec<Entry> = self.tags.iter().filter(|(_, m)| *m >> index & 1 != 0).filter_map(|(k, _)| super::features::true_entry(k)).collect();
        self.decorate(&mut found);
        found.sort_by(|a, b| cairn::util::natural_cmp(&a.name, &b.name));
        self.new_tab(p, Location::Search(home));
        let n = found.len();
        let tab = self.panes[p].tab_mut();
        tab.search.state = SearchState { query: format!("tag:\"{}\"", name.to_lowercase()).into(), summary: format!("{} tagged \"{name}\", in any folder", cairn::util::plural(n as u64, "item", "items")).into(), scope: "everywhere".into(), ..Default::default() };
        tab.search.results = found.clone();
        self.panes[p].model.set_entries(found, &[]);
        self.panes[p].message = if n == 0 { format!("Nothing is tagged \"{name}\"") } else { String::new() };
        self.sync_pane(p);
    }

    // ---- Sort and View menus -------------------------------------------------------------------

    pub fn sort_menu(&self) -> Vec<MenuEntry> {
        let tab = self.pane().tab();
        let folders = item("folders-first", &checked("Folders first", self.settings.folders_first), "");
        let dir = |asc: bool| [item("sort-asc", &checked("Ascending", asc), ""), item("sort-desc", &checked("Descending", !asc), "")];
        match tab.location() {
            Location::Home => {
                let cur = self.settings.home_sort;
                HOME_SORTS.iter().enumerate().map(|(i, t)| item(&format!("home-sort:{i}"), &checked(t, cur == i as i32), "")).collect()
            }
            Location::Settings => {
                // Settings has no files: these are the defaults for folders.
                let (c, asc) = self.settings.default_look.sort[0];
                let mut m = vec![item("", "New folders are sorted by", "")];
                m[0].enabled = false;
                m.extend([Col::Name, Col::Modified, Col::Type, Col::Size, Col::Created].map(|k| item(&format!("default-sort:{}", k as i32), &checked(k.title(), k == c), "")));
                m.push(sep());
                m.extend([item("default-sort-asc", &checked("Ascending", asc), ""), item("default-sort-desc", &checked("Descending", !asc), ""), sep(), folders]);
                m
            }
            Location::Storage(_) => {
                let (k, asc) = (tab.storage.sort, tab.storage.asc);
                let mut m: Vec<MenuEntry> = ["Size", "Name", "Number of files"].iter().enumerate().map(|(i, t)| item(&format!("storage-sort:{i}"), &checked(t, k == i as i32), "")).collect();
                m.push(sep());
                m.extend([item("storage-asc", &checked("Ascending", asc), ""), item("storage-desc", &checked("Descending", !asc), "")]);
                m
            }
            Location::Duplicates(_) => {
                let (k, asc) = (tab.dups.sort, tab.dups.asc);
                let mut m: Vec<MenuEntry> = ["Space to win back", "File size", "Number of copies", "Name"].iter().enumerate().map(|(i, t)| item(&format!("dups-sort:{i}"), &checked(t, k == i as i32), "")).collect();
                m.push(sep());
                m.extend([item("dups-asc", &checked("Ascending", asc), ""), item("dups-desc", &checked("Descending", !asc), "")]);
                m
            }
            loc => {
                let recycle = matches!(loc, Location::RecycleBin);
                let look = &tab.look;
                let (c, asc) = look.sort[0];
                let mut cols = vec![Col::Name, Col::Modified, Col::Type, Col::Size, Col::Created, Col::Extension, Col::Tags];
                for (k, _) in &self.pane().columns {
                    if !cols.contains(k) {
                        cols.push(*k);
                    }
                }
                let title = |k: Col| match k {
                    Col::Modified if recycle => "Date deleted",
                    Col::Folder if recycle => "Original location",
                    k => k.title(),
                };
                let mut m: Vec<MenuEntry> = cols.iter().map(|k| item(&format!("sort:{}", *k as i32), &checked(title(*k), *k == c), "")).collect();
                m.push(sep());
                m.extend(dir(asc));
                m.push(sep());
                m.push(item("menu:then", &format!("Then by{}…", look.sort.get(1).map(|s| format!(": {}", title(s.0))).unwrap_or_default()), ""));
                m.push(item("menu:group", &format!("Group by{}…", look.group.map(|g| format!(": {}", title(g))).unwrap_or_default()), ""));
                if !matches!(loc, Location::Search(_)) {
                    m.extend([sep(), folders]);
                }
                m
            }
        }
    }

    pub fn group_menu(&self) -> Vec<MenuEntry> {
        let cur = self.pane().tab().look.group;
        let mut m = vec![item("group:-1", &checked("No groups", cur.is_none()), ""), sep()];
        m.extend([Col::Name, Col::Modified, Col::Type, Col::Size, Col::Created, Col::Extension, Col::Tags, Col::Git, Col::Dimensions, Col::Authors, Col::Album].map(|c| item(&format!("group:{}", c as i32), &checked(c.title(), cur == Some(c)), "")));
        m
    }

    pub fn then_menu(&self) -> Vec<MenuEntry> {
        let s = &self.pane().tab().look.sort;
        let cur = s.get(1).map(|x| x.0);
        let mut m = vec![item("then:-1", &checked("Nothing", cur.is_none()), ""), sep()];
        m.extend([Col::Name, Col::Modified, Col::Type, Col::Size, Col::Created, Col::Extension, Col::Tags].into_iter().filter(|c| *c != s[0].0).map(|c| item(&format!("then:{}", c as i32), &checked(c.title(), cur == Some(c)), "")));
        m
    }

    pub fn view_menu(&self) -> Vec<MenuEntry> {
        let ui = self.ui();
        let l = ui.global::<LayoutData>();
        let tab = self.pane().tab();
        let sc = |id: &str| self.shortcuts.get(id).cloned().unwrap_or_default();
        let mut m = match tab.location() {
            Location::Home => {
                let v = self.settings.home_view;
                vec![item("home-view:0", &checked("Cards", v == 0), ""), item("home-view:1", &checked("List", v == 1), ""), item("home-view:2", &checked("Large cards", v == 2), ""), sep(), item("settings-layout", "     Choose what Home shows…", "")]
            }
            Location::Settings => {
                let v = self.settings.default_look.view;
                let mut head = item("", "New folders open as", "");
                head.enabled = false;
                vec![head, item("default-view:0", &checked("Details", v == 0), ""), item("default-view:1", &checked("List", v == 1), ""), item("default-view:2", &checked("Icons", v == 2), ""), item("default-view:3", &checked("Columns", v == 3), "")]
            }
            Location::Storage(_) => {
                let v = tab.storage.view;
                vec![item("storage-view:0", &checked("Map and lists", v == 0), ""), item("storage-view:1", &checked("Map only", v == 1), ""), item("storage-view:2", &checked("Lists only", v == 2), "")]
            }
            Location::Duplicates(_) => {
                let v = tab.dups.compact;
                vec![item("dups-view:0", &checked("With folders", !v), ""), item("dups-view:1", &checked("Compact", v), "")]
            }
            _ => {
                let (v, size) = (tab.look.view, l.get_grid_icon());
                let icons = |lo: f32, hi: f32| v == 2 && size >= lo && size < hi;
                vec![
                    item("icons:176", &checked("Extra large icons", icons(150.0, 999.0)), ""),
                    item("icons:96", &checked("Large icons", icons(90.0, 150.0)), ""),
                    item("icons:72", &checked("Medium icons", icons(60.0, 90.0)), &sc("view-grid")),
                    item("icons:40", &checked("Small icons", icons(0.0, 60.0)), ""),
                    item("view-list", &checked("List", v == 1), &sc("view-list")),
                    item("view-details", &checked("Details", v == 0), &sc("view-details")),
                    item("view-columns", &checked("Columns", v == 3), &sc("view-columns")),
                    sep(),
                    item("menu:columns", "Choose columns…", ""),
                ]
            }
        };
        m.extend([
            sep(),
            item("toggle-hidden", &checked("Hidden files", self.settings.show_hidden), &sc("toggle-hidden")),
            item("toggle-extensions", &checked("File extensions", self.settings.show_extensions), ""),
            item("toggle-compact", &checked("Compact rows", ui.global::<Prefs>().get_compact()), ""),
            sep(),
            item("toggle-preview", &checked("Preview pane", l.get_preview_visible()), &sc("toggle-preview")),
            item("toggle-sidebar", &checked("Sidebar", l.get_sidebar_visible()), &sc("toggle-sidebar")),
            sep(),
            item("zoom-in", "Zoom in", &sc("zoom-in")),
            item("zoom-out", "Zoom out", &sc("zoom-out")),
            item("zoom-reset", &checked("100 %", ui.global::<Prefs>().get_zoom() == 100), &sc("zoom-reset")),
        ]);
        m
    }

    /// Menu choices that belong to lists; returns whether it was one.
    pub fn list_menu_run(&mut self, id: &str, x: f32, y: f32) -> bool {
        let p = self.menu.pane.min(self.panes.len() - 1);
        let (name, value) = id.split_once(':').unwrap_or((id, ""));
        let n: i32 = value.parse().unwrap_or(-1);
        match name {
            "sort" => {
                if let Some(c) = Col::from_i32(n).filter(|c| self.panes[p].tab().look.sort[0].0 != *c) {
                    self.set_sort(p, c, c.ascending_first());
                }
            }
            "sort-asc" | "sort-desc" => {
                let c = self.panes[p].tab().look.sort[0].0;
                self.set_sort(p, c, name == "sort-asc");
            }
            "then" => {
                let sort = &mut self.panes[p].tab_mut().look.sort;
                sort.truncate(1);
                sort.extend(Col::from_i32(n).map(|c| (c, c.ascending_first())));
                self.look_changed(p);
            }
            "group" => self.set_group(p, Col::from_i32(n)),
            "icons" => {
                self.set_icon_size(n as f32);
                self.set_view(p, 2);
            }
            "column" => {
                if let Some(c) = Col::from_i32(n) {
                    self.column_toggle(p, c);
                }
            }
            "column-fit" => {
                let col = self.menu.kind.strip_prefix("header:").and_then(|s| s.parse().ok()).unwrap_or(0);
                self.column_fit(p, col);
            }
            "column-fit-all" => self.column_fit(p, -1),
            "columns-reset" => {
                let loc = self.panes[p].tab().location().clone();
                if let Some(k) = Self::columns_key(&loc) {
                    self.db.remove(k);
                }
                self.panes[p].columns = self.default_columns(&loc);
                self.look_changed(p);
            }
            "menu" => {
                match value {
                    "sort" => self.open_toolbar_menu("sort", x, y),
                    "view" => self.open_toolbar_menu("view", x, y),
                    "new" => self.open_toolbar_menu("new", x, y),
                    "group" => self.show_menu(self.group_menu(), x, y),
                    "then" => self.show_menu(self.then_menu(), x, y),
                    "columns" => self.header_menu(p, 0, x, y),
                    "tags" => {
                        let m = self.tag_menu();
                        self.show_menu(m, x, y);
                    }
                    _ => return false,
                }
                self.menu.reopened = true;
            }
            "home-sort" => {
                self.settings.home_sort = n;
                self.db.set("home-sort", value);
                self.refresh_home();
            }
            "home-view" => {
                self.set_home_view(n);
            }
            "default-sort" => {
                if let Some(c) = Col::from_i32(n) {
                    self.settings.default_look.sort = vec![(c, c.ascending_first())];
                    self.db.set("default-sort", &self.settings.default_look.sort_text());
                }
            }
            "default-sort-asc" | "default-sort-desc" => {
                self.settings.default_look.sort[0].1 = name == "default-sort-asc";
                self.db.set("default-sort", &self.settings.default_look.sort_text());
            }
            "default-view" => {
                self.settings.default_look.view = n;
                self.db.set("default-view", value);
                self.ui().global::<Prefs>().set_default_view(n);
            }
            "storage-sort" | "storage-asc" | "storage-desc" | "storage-view" => {
                let s = &mut self.panes[p].tab_mut().storage;
                match name {
                    "storage-sort" => (s.sort, s.asc) = (n, n == 1),
                    "storage-view" => s.view = n,
                    _ => s.asc = name == "storage-asc",
                }
                self.sync_tool_state(p);
            }
            "dups-sort" | "dups-asc" | "dups-desc" | "dups-view" => {
                let d = &mut self.panes[p].tab_mut().dups;
                match name {
                    "dups-sort" => (d.sort, d.asc) = (n, n == 3),
                    "dups-view" => d.compact = n == 1,
                    _ => d.asc = name == "dups-asc",
                }
                d.resort();
                self.sync_tool_state(p);
            }
            "tag" => {
                let t = std::mem::take(&mut self.menu.targets);
                self.toggle_tag(&t, n.max(0) as usize);
            }
            "tags-clear" => {
                let t = std::mem::take(&mut self.menu.targets);
                self.clear_tags(&t);
            }
            _ => return false,
        }
        true
    }

    /// Tags for the items of the open context menu.
    fn tag_menu(&self) -> Vec<MenuEntry> {
        let have = |i: usize| !self.menu.targets.is_empty() && self.menu.targets.iter().all(|t| self.tags.get(&tag_key(t)).is_some_and(|m| m >> i & 1 != 0));
        let mut m: Vec<MenuEntry> = self.tag_names.iter().enumerate().map(|(i, n)| MenuEntry { dot: i as i32 + 1, ..item(&format!("tag:{i}"), &checked(n, have(i)), "") }).collect();
        m.extend([sep(), item("tags-clear", "Remove all tags", ""), item("tags-rename", "Rename tags…", "")]);
        m
    }

    /// The distinct groups ticked anywhere, for the status bar.
    pub fn picks_note(&self, p: usize) -> String {
        let picks: HashSet<&str> = self.panes[p].tab().picks.keys().map(|c| c.title()).collect();
        if picks.is_empty() {
            return String::new();
        }
        let mut v: Vec<&str> = picks.into_iter().collect();
        v.sort();
        format!("  ·  filtered by {}", v.join(", ").to_lowercase())
    }
}

pub fn shell_home() -> Option<PathBuf> {
    cairn::platform::shell::known_folder(cairn::platform::shell::KnownFolder::Home)
}
