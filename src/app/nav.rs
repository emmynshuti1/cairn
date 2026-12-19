//! Navigation: tabs, history, folder listing, address bar, sessions,
//! workspaces, Home data and UI synchronisation for panes.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use slint::{ComponentHandle, SharedString};

use cairn::fs::entry::display_name;
use cairn::fs::listing::ListEvent;
use cairn::fs::paths;
use cairn::util::{format_count, format_size, plural};
use cairn::platform::shell::{self, DriveKind, KnownFolder};

use super::model::{SortCol, ThumbWant};
use super::state::{Location, Pane, Tab};
use super::{post, vec_model, App};
use crate::*;

impl App {
    // ---- pane / tab state → UI ----------------------------------------------

    pub fn sync_pane(&mut self, p: usize) {
        let ui = self.ui();
        let pane = &self.panes[p];
        let tab = pane.tab();
        let loc = tab.location().clone();
        let tabs: Vec<TabInfo> = pane
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| TabInfo {
                title: t.location().title().into(),
                path: t.location().path().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
                kind: t.location().kind(),
                active: i == pane.active,
            })
            .collect();
        let crumbs: Vec<Crumb> = match &loc {
            Location::Folder(path) => crumbs_with_widths(path),
            Location::Archive(zip, inner) => crumbs_with_widths(&archive_virtual_path(zip, inner)),
            _ => vec![],
        };
        let can_up = match &loc {
            Location::Folder(p) => p.parent().is_some(),
            Location::Home | Location::Settings | Location::RecycleBin => false,
            _ => true,
        };
        let count = pane.model.visible_count();
        let state = PaneState {
            tabs: vec_model(tabs),
            active_tab: pane.active as i32,
            kind: loc.kind(),
            title: loc.title().into(),
            path: loc.path().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
            crumbs: vec_model(crumbs),
            can_back: tab.can_back(),
            can_forward: tab.can_forward(),
            can_up,
            loading: pane.loading,
            message: pane.message.as_str().into(),
            message_is_error: pane.message_is_error,
            files: slint::ModelRc::from(pane.model.clone() as std::rc::Rc<dyn slint::Model<Data = FileRow>>),
            view: tab.view,
            sort_col: tab.sort,
            sort_asc: tab.asc,
            count: count as i32,
            selected_count: pane.model.selection_count() as i32,
            status: self.status_text(p).into(),
            filter: tab.filter.as_str().into(),
            focus_row: pane.model.focused_row().map(|r| r as i32).unwrap_or(-1),
            renaming_row: pane.renaming.as_ref().and_then(|r| pane.model.row_of_path(r)).map(|r| r as i32).unwrap_or(-1),
            rename_text: pane.rename_text.as_str().into(),
            rename_sel: pane.rename_sel,
            scroll_token: pane.scroll_token,
        };
        let pd = ui.global::<PaneData>();
        if p == 0 {
            pd.set_left(state);
        } else {
            pd.set_right(state);
        }
        pd.set_active_pane(self.active as i32);
        pd.set_split(self.split);
        self.sync_tool_state(p);
    }

    pub fn sync_all(&mut self) {
        self.sync_pane(0);
        if self.split {
            self.sync_pane(1);
        }
    }

    pub fn status_text(&self, p: usize) -> String {
        let pane = &self.panes[p];
        let loc = pane.tab().location();
        match loc {
            Location::Folder(_) | Location::Search(_) | Location::RecycleBin | Location::Archive(..) => {
                let n = pane.model.visible_count() as u64;
                let total = pane.model.total_entries() as u64;
                let mut s = plural(n, "item", "items");
                if total > n && matches!(loc, Location::Folder(_)) {
                    s.push_str(&format!(" ({} hidden or filtered)", format_count(total - n)));
                }
                let sel = pane.model.selected_entries();
                if !sel.is_empty() {
                    let files: u64 = sel.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                    let dirs: u64 = sel.iter().filter_map(|e| if e.is_dir { e.dir_size } else { None }).sum();
                    s.push_str(&format!("  ·  {} selected", format_count(sel.len() as u64)));
                    if files + dirs > 0 {
                        s.push_str(&format!(" ({})", format_size(files + dirs)));
                    }
                }
                if let (Location::Folder(_), Some((free, total))) = (loc, pane.free_space) {
                    s.push_str(&format!("  ·  {} free of {}", format_size(free), format_size(total)));
                }
                s
            }
            Location::Home => {
                let fixed: Vec<&shell::DriveInfo> = self.drives.iter().filter(|d| d.ready && d.total > 0).collect();
                let free: u64 = fixed.iter().map(|d| d.free).sum();
                format!("{} · {} free in total", plural(fixed.len() as u64, "drive", "drives"), format_size(free))
            }
            _ => String::new(),
        }
    }

    pub fn update_status(&mut self, p: usize) {
        // Cheap partial update (selection changes) without rebuilding tabs.
        self.sync_pane(p);
        if p == self.active {
            self.schedule_preview();
        }
    }

    // ---- navigation -----------------------------------------------------------

    pub fn activate_pane(&mut self, p: usize) {
        if p > 1 || (p == 1 && !self.split) || self.active == p {
            return;
        }
        self.active = p;
        let ui = self.ui();
        ui.global::<PaneData>().set_active_pane(p as i32);
        self.schedule_preview();
    }

    pub fn navigate_to(&mut self, p: usize, loc: Location) {
        // A path inside a ZIP archive (from the breadcrumbs or address bar)
        // opens the archive at that folder.
        let loc = match loc {
            Location::Folder(path) if !path.exists() => match archive_location(&path) {
                Some(a) => a,
                None => Location::Folder(path),
            },
            other => other,
        };
        let loc = match loc {
            Location::Folder(path) => match self.check_folder(&path) {
                Ok(path) => Location::Folder(path),
                Err(msg) => {
                    // Opening a file path from the address bar opens the file.
                    if path.is_file() {
                        self.open_file(&path);
                    } else {
                        self.error(msg);
                    }
                    return;
                }
            },
            other => other,
        };
        self.activate_pane(p);
        self.panes[p].tab_mut().push(loc);
        self.load_location(p);
    }

    /// Folder paths are cleaned and must exist; shortcuts (.lnk) are not
    /// followed here.
    fn check_folder(&self, path: &Path) -> Result<PathBuf, String> {
        let path = paths::clean(path);
        match std::fs::metadata(&path) {
            Ok(md) if md.is_dir() => Ok(path),
            Ok(_) => Err(format!("\"{}\" is a file, not a folder.", display_name(&path))),
            Err(e) => Err(cairn::fs::listing::describe_io_error(&e, &path)),
        }
    }

    pub fn open_location(&mut self, loc: Location, new_tab: bool) {
        let p = self.active;
        if new_tab {
            self.new_tab(p, loc);
        } else {
            self.navigate_to(p, loc);
        }
    }

    pub fn open_in_new_tab(&mut self, p: usize, loc: Location) {
        self.new_tab(p, loc);
    }

    pub fn go_back(&mut self, p: usize) {
        let tab = self.panes[p].tab_mut();
        if tab.can_back() {
            tab.cursor -= 1;
            let child = self.panes[p].tabs[self.panes[p].active].history.get(self.panes[p].tab().cursor + 1).and_then(|l| l.path().map(Path::to_path_buf));
            self.panes[p].pending_select = child.into_iter().collect();
            self.load_location(p);
        }
    }

    pub fn go_forward(&mut self, p: usize) {
        let tab = self.panes[p].tab_mut();
        if tab.can_forward() {
            tab.cursor += 1;
            self.load_location(p);
        }
    }

    pub fn go_up(&mut self, p: usize) {
        let loc = self.panes[p].tab().location().clone();
        let target = match &loc {
            Location::Folder(path) => path.parent().map(Path::to_path_buf),
            Location::Search(path) | Location::Storage(path) | Location::Duplicates(path) => Some(path.clone()),
            Location::Archive(zip, inner) => {
                if inner.is_empty() {
                    self.panes[p].pending_select = vec![zip.clone()];
                    zip.parent().map(Path::to_path_buf)
                } else {
                    let trimmed = inner.trim_end_matches('/');
                    let parent = trimmed.rfind('/').map(|i| trimmed[..=i].to_string()).unwrap_or_default();
                    self.navigate_to(p, Location::Archive(zip.clone(), parent));
                    return;
                }
            }
            _ => None,
        };
        if let Some(t) = target {
            if let Location::Folder(child) = &loc {
                self.panes[p].pending_select = vec![child.clone()];
            }
            self.navigate_to(p, Location::Folder(t));
        }
    }

    pub fn refresh(&mut self, p: usize) {
        match self.panes[p].tab().location().clone() {
            Location::Folder(_) => self.list_current(p, true),
            Location::Home => {
                self.refresh_home();
                std::thread::spawn(|| {
                    let d = shell::list_drives();
                    post(move |app| app.set_drives(d));
                });
            }
            Location::Search(_) => {
                let state = self.panes[p].tab().search.state.clone();
                self.search_run(p, state);
            }
            Location::Storage(_) => {
                let root = self.panes[p].tab().storage.root.clone();
                if !root.is_empty() {
                    self.storage_scan(p, &root);
                }
            }
            Location::Duplicates(_) => {
                let root = self.panes[p].tab().dups.root.clone();
                if !root.is_empty() {
                    self.dups_scan(p, &root);
                }
            }
            Location::Settings => {}
            Location::RecycleBin => self.load_recycle(p),
            Location::Archive(..) => {
                self.panes[p].tab_mut().archive = None;
                self.load_archive(p);
            }
        }
    }

    /// Called whenever a tab's location changes or a tab becomes active.
    pub fn load_location(&mut self, p: usize) {
        let pane = &mut self.panes[p];
        pane.renaming = None;
        pane.message.clear();
        pane.message_is_error = false;
        let loc = pane.tab().location().clone();
        self.hide_tip();
        let pane = &mut self.panes[p];
        // Stop watching anything this pane no longer shows.
        if pane.watched.as_ref() != loc.path().map(Path::to_path_buf).as_ref() || !matches!(loc, Location::Folder(_)) {
            pane.watcher = None;
            pane.watched = None;
        }
        match &loc {
            Location::Folder(path) => {
                // Per-folder view: view mode, sort order and column widths.
                if let Some(v) = self.db.folder_view(path) {
                    let tab = pane.tab_mut();
                    tab.view = v.view;
                    tab.sort = v.sort;
                    tab.asc = v.asc;
                    if p == self.active {
                        let ui = self.ui.upgrade().expect("window");
                        apply_widths(&ui, &v.widths);
                    }
                }
                let pane = &mut self.panes[p];
                let view = pane.tab().view;
                let (sort, asc, filter) = (pane.tab().sort, pane.tab().asc, pane.tab().filter.clone());
                let s = &self.settings;
                let thumbs = if view == 2 { ThumbWant::Thumbnails } else if s.system_icons { ThumbWant::SmallIcons } else { ThumbWant::None };
                let (sh, se, ff) = (s.show_hidden, s.show_extensions, s.folders_first);
                let si = s.system_icons;
                pane.model.set_options(|o| {
                    o.system_icons = si;
                    o.root = None;
                    o.sort = SortCol::from_i32(sort);
                    o.asc = asc;
                    o.filter = filter;
                    o.show_hidden = sh;
                    o.show_extensions = se;
                    o.folders_first = ff;
                    o.search_mode = false;
                    o.thumbs = thumbs;
                });
                if pane.listed.as_ref() != Some(path) {
                    pane.model.clear();
                }
                self.list_current(p, false);
                self.db.touch_recent(path, true);
                let path2 = path.clone();
                std::thread::spawn(move || {
                    let space = shell::disk_space(&path2);
                    post(move |app| {
                        if app.panes[p].tab().folder() == Some(path2.as_path()) {
                            app.panes[p].free_space = space;
                            app.sync_pane(p);
                        }
                    });
                });
            }
            Location::Search(_) => {
                let results = pane.tab().search.results.clone();
                let s = &self.settings;
                let view = pane.tab().view;
                let thumbs = if view == 2 { ThumbWant::Thumbnails } else if s.system_icons { ThumbWant::SmallIcons } else { ThumbWant::None };
                let se = s.show_extensions;
                let (sort, asc) = (pane.tab().sort, pane.tab().asc);
                let si = s.system_icons;
                let root = loc.path().map(Path::to_path_buf);
                pane.model.set_options(|o| {
                    o.system_icons = si;
                    o.root = root;
                    o.search_mode = true;
                    o.filter.clear();
                    o.show_extensions = se;
                    o.thumbs = thumbs;
                    o.sort = SortCol::from_i32(sort);
                    o.asc = asc;
                    o.folders_first = false;
                });
                pane.model.set_entries(results, &[]);
                pane.listed = None;
                pane.loading = false;
                if pane.tab().search.state.scope.is_empty() {
                    let scope = loc.path().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                    pane.tab_mut().search.state.scope = scope.into();
                }
            }
            Location::Storage(path) => {
                pane.model.clear();
                pane.listed = None;
                if pane.tab().storage.root.is_empty() {
                    pane.tab_mut().storage.root = path.to_string_lossy().to_string();
                }
            }
            Location::Duplicates(path) => {
                pane.model.clear();
                pane.listed = None;
                if pane.tab().dups.root.is_empty() {
                    pane.tab_mut().dups.root = path.to_string_lossy().to_string();
                }
            }
            Location::Home => {
                pane.model.clear();
                pane.listed = None;
                self.refresh_home();
            }
            Location::Settings => {
                pane.model.clear();
                pane.listed = None;
                self.prepare_settings();
            }
            Location::RecycleBin | Location::Archive(..) => {
                let view = pane.tab().view;
                let s = &self.settings;
                let thumbs = if view == 2 { ThumbWant::Thumbnails } else if s.system_icons { ThumbWant::SmallIcons } else { ThumbWant::None };
                let (se, si, sh) = (s.show_extensions, s.system_icons, s.show_hidden);
                let (sort, asc, filter) = (pane.tab().sort, pane.tab().asc, pane.tab().filter.clone());
                let recycle = matches!(loc, Location::RecycleBin);
                pane.model.set_options(|o| {
                    o.system_icons = si;
                    o.root = None;
                    o.search_mode = recycle;
                    o.filter = filter;
                    o.show_extensions = se;
                    o.show_hidden = sh || recycle;
                    o.thumbs = if recycle { ThumbWant::None } else { thumbs };
                    o.sort = SortCol::from_i32(sort);
                    o.asc = asc;
                    o.folders_first = true;
                });
                pane.model.clear();
                pane.listed = None;
                pane.loading = true;
                if recycle {
                    self.load_recycle(p);
                } else {
                    self.load_archive(p);
                }
            }
        }
        self.sync_pane(p);
        if p == self.active {
            self.schedule_preview();
        }
    }

    /// Lists the active tab's folder. `keep` keeps the rows visible while the
    /// new listing loads (refresh) instead of clearing.
    pub fn list_current(&mut self, p: usize, keep: bool) {
        let Some(path) = self.panes[p].tab().folder().map(Path::to_path_buf) else { return };
        let id = self.next_request_id(p);
        let pane = &mut self.panes[p];
        pane.req_id = id;
        pane.loading = true;
        let refresh = keep && pane.listed.as_ref() == Some(&path);
        pane.refresh_buffer = if refresh { Some(Vec::new()) } else { None };
        pane.awaiting_first_batch = !refresh;
        if !refresh && pane.listed.as_ref() != Some(&path) {
            pane.model.clear();
        }
        self.loader.request(id, path.clone());
        // Watch the folder for changes made by other programs.
        if self.panes[p].watched.as_ref() != Some(&path) {
            let watch_path = path.clone();
            self.panes[p].watcher = cairn::fs::watcher::Watcher::new(&path, move || {
                let wp = watch_path.clone();
                post(move |app| app.on_folder_changed(p, &wp));
            });
            self.panes[p].watched = Some(path);
        }
    }

    fn on_folder_changed(&mut self, p: usize, path: &Path) {
        if self.panes[p].tab().folder() == Some(path) && self.panes[p].renaming.is_none() {
            self.list_current(p, true);
        }
    }

    pub fn on_list_event(&mut self, ev: ListEvent) {
        let (id, p) = match &ev {
            ListEvent::Batch { id, .. } | ListEvent::Error { id, .. } => (*id, (*id & 1) as usize),
        };
        if self.panes[p].req_id != id {
            return; // stale
        }
        let path = self.panes[p].tab().folder().map(Path::to_path_buf);
        match ev {
            ListEvent::Batch { entries, done, .. } => {
                let pane = &mut self.panes[p];
                if let Some(buf) = pane.refresh_buffer.as_mut() {
                    // Refresh: keep showing the old rows until the listing is complete.
                    buf.extend(entries);
                    if !done {
                        return;
                    }
                    let all = pane.refresh_buffer.take().unwrap_or_default();
                    let select = std::mem::take(&mut pane.pending_select);
                    pane.model.set_entries(all, &select);
                    if !select.is_empty() {
                        pane.scroll_token += 1;
                    }
                } else {
                    let select = if done { std::mem::take(&mut pane.pending_select) } else { pane.pending_select.clone() };
                    if pane.awaiting_first_batch {
                        pane.awaiting_first_batch = false;
                        pane.model.set_entries(entries, &select);
                    } else {
                        pane.model.append_entries(entries);
                        if done && !select.is_empty() {
                            pane.model.select_paths_public(&select);
                        }
                    }
                    if done && !select.is_empty() {
                        pane.scroll_token += 1;
                    }
                }
                if done {
                    pane.loading = false;
                    pane.listed = path.clone();
                    if pane.model.total_entries() == 0 {
                        pane.message = "This folder is empty".into();
                    } else if pane.model.visible_count() == 0 {
                        pane.message = if pane.tab().filter.is_empty() { "Only hidden items — press Ctrl+H to show them".into() } else { "No matches".into() };
                    } else {
                        pane.message.clear();
                    }
                }
                self.sync_pane(p);
                if done && p == self.active {
                    self.schedule_preview();
                    self.start_folder_sizes(p);
                }
            }
            ListEvent::Error { message, .. } => {
                let pane = &mut self.panes[p];
                pane.loading = false;
                pane.model.clear();
                pane.listed = None;
                pane.message = message;
                pane.message_is_error = true;
                self.sync_pane(p);
            }
        }
    }

    // ---- tabs -------------------------------------------------------------------

    pub fn new_tab(&mut self, p: usize, loc: Location) {
        let p = if p == 1 && !self.split { 0 } else { p };
        self.activate_pane(p);
        let view = self.settings.default_view;
        let pane = &mut self.panes[p];
        pane.tabs.push(Tab::new(loc, view));
        pane.active = pane.tabs.len() - 1;
        pane.listed = None;
        self.load_location(p);
    }

    pub fn select_tab(&mut self, p: usize, i: usize) {
        if i >= self.panes[p].tabs.len() {
            return;
        }
        self.activate_pane(p);
        if self.panes[p].active != i {
            self.panes[p].active = i;
            self.panes[p].listed = None;
            self.load_location(p);
        }
    }

    pub fn close_tab(&mut self, p: usize, i: usize) {
        let pane = &mut self.panes[p];
        if i >= pane.tabs.len() {
            return;
        }
        // Stop background work owned by the tab.
        {
            let t = &pane.tabs[i];
            for c in [&t.search.cancel, &t.storage.cancel, &t.dups.cancel].into_iter().flatten() {
                c.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if pane.tabs.len() == 1 {
            // Closing the last tab of the right pane closes the split; the
            // last tab of the left pane becomes Home.
            if p == 1 && self.split {
                self.toggle_split();
                return;
            }
            pane.tabs[0] = Tab::new(Location::Home, self.settings.default_view);
            pane.listed = None;
            self.load_location(p);
            return;
        }
        pane.tabs.remove(i);
        if pane.active >= pane.tabs.len() || pane.active > i || (pane.active == i && i > 0) {
            pane.active = pane.active.saturating_sub(1).min(pane.tabs.len() - 1);
        }
        pane.listed = None;
        self.load_location(p);
    }

    pub fn cycle_tab(&mut self, delta: i32) {
        let p = self.active;
        let n = self.panes[p].tabs.len() as i32;
        let i = (self.panes[p].active as i32 + delta).rem_euclid(n) as usize;
        self.select_tab(p, i);
    }

    pub fn toggle_split(&mut self) {
        self.split = !self.split;
        if self.split {
            // The right pane starts where the left pane is.
            let loc = self.panes[0].tab().location().clone();
            if self.panes[1].tabs.len() == 1 && self.panes[1].tab().location() == &Location::Home {
                self.panes[1].tabs[0] = Tab::new(loc, self.settings.default_view);
            }
            self.panes[1].listed = None;
            self.load_location(1);
        } else {
            self.panes[1].watcher = None;
            self.panes[1].watched = None;
            self.active = 0;
        }
        self.sync_all();
        let ui = self.ui();
        ui.global::<PaneData>().set_split(self.split);
    }

    pub fn open_tool(&mut self, p: usize, kind: TabKind) {
        let base = self.panes[p].tab().location().path().map(Path::to_path_buf).or_else(|| shell::known_folder(KnownFolder::Home)).unwrap_or_else(|| PathBuf::from("C:\\"));
        let loc = match kind {
            TabKind::Home => Location::Home,
            TabKind::Settings => Location::Settings,
            TabKind::Search => Location::Search(base),
            TabKind::Storage => Location::Storage(base),
            TabKind::Duplicates => Location::Duplicates(base),
            TabKind::Folder | TabKind::Archive => Location::Folder(base),
            TabKind::Recycle => Location::RecycleBin,
        };
        // Tools open in a new tab when the current tab is a folder, so the
        // user doesn't lose their place.
        let new_tab = matches!(self.panes[p].tab().location(), Location::Folder(_)) && !matches!(kind, TabKind::Home | TabKind::Folder);
        self.activate_pane(p);
        if new_tab {
            self.new_tab(p, loc);
        } else {
            self.navigate_to(p, loc);
        }
        if kind == TabKind::Search {
            let ui = self.ui();
            let f = ui.global::<FocusRequest>();
            f.set_search_token(f.get_search_token() + 1);
        }
    }

    // ---- address bar ---------------------------------------------------------------

    pub fn address_submitted(&mut self, p: usize, text: &str) {
        let cwd = self.panes[p].tab().location().path().map(Path::to_path_buf);
        let home = shell::known_folder(KnownFolder::Home);
        let env = |name: &str| std::env::var(name).ok();
        self.ui().global::<PaneData>().set_completion_pane(-1);
        match paths::normalize_input(text, cwd.as_deref(), &env, home.as_deref()) {
            Ok(path) => self.navigate_to(p, Location::Folder(path)),
            Err(e) => self.error(e),
        }
    }

    /// Folder completion, computed on a worker (the parent may be slow).
    pub fn address_edited(&mut self, p: usize, text: &str) {
        self.completion_gen += 1;
        let gn = self.completion_gen;
        let cwd = self.panes[p].tab().location().path().map(Path::to_path_buf);
        let home = shell::known_folder(KnownFolder::Home);
        let text = text.to_string();
        std::thread::spawn(move || {
            let env = |name: &str| std::env::var(name).ok();
            let mut out: Vec<String> = Vec::new();
            if text.trim().len() >= 2 {
                if let Ok(path) = paths::normalize_input(&text, cwd.as_deref(), &env, home.as_deref()) {
                    let ends_with_sep = text.ends_with('\\') || text.ends_with('/');
                    let (dir, prefix) = if ends_with_sep { (path.clone(), String::new()) } else { (path.parent().map(Path::to_path_buf).unwrap_or(path.clone()), display_name(&path).to_lowercase()) };
                    if let Ok(rd) = std::fs::read_dir(&dir) {
                        for e in rd.flatten().take(5000) {
                            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                                let name = e.file_name().to_string_lossy().to_string();
                                if name.to_lowercase().starts_with(&prefix) && !name.starts_with('$') {
                                    out.push(dir.join(&name).to_string_lossy().to_string());
                                }
                            }
                        }
                    }
                }
            }
            out.sort_by_key(|s| s.to_lowercase());
            out.truncate(8);
            post(move |app| {
                if app.completion_gen == gn {
                    let ui = app.ui();
                    let pd = ui.global::<PaneData>();
                    pd.set_completions(vec_model(out.into_iter().map(SharedString::from).collect()));
                    pd.set_completion_pane(p as i32);
                }
            });
        });
    }

    // ---- Home and sidebar ---------------------------------------------------------

    pub fn seed_quick_access(&mut self) {
        if self.db.get_bool("seeded-quick-access", false) {
            return;
        }
        let usual = [KnownFolder::Desktop, KnownFolder::Documents, KnownFolder::Downloads, KnownFolder::Pictures, KnownFolder::Music, KnownFolder::Videos];
        let mut places: Vec<PathBuf> = usual.into_iter().filter_map(shell::known_folder).collect();
        if places.is_empty() {
            // A minimal Linux system has none of these folders.
            places.extend(shell::known_folder(KnownFolder::Home));
        }
        for p in places {
            self.db.add_bookmark(&p, &display_name(&p));
        }
        self.db.set_bool("seeded-quick-access", true);
    }

    fn place_kind(path: &Path) -> i32 {
        let known = [
            (KnownFolder::Home, 1),
            (KnownFolder::Desktop, 2),
            (KnownFolder::Documents, 3),
            (KnownFolder::Downloads, 4),
            (KnownFolder::Pictures, 5),
            (KnownFolder::Music, 6),
            (KnownFolder::Videos, 7),
        ];
        for (k, kind) in known {
            if shell::known_folder(k).is_some_and(|p| paths::eq_ignore_case(&p, path)) {
                return kind;
            }
        }
        0
    }

    pub fn refresh_home(&mut self) {
        let ui = self.ui();
        let h = ui.global::<HomeData>();
        let quick: Vec<PlaceItem> = self
            .db
            .bookmarks()
            .into_iter()
            .map(|(path, label)| PlaceItem {
                label: label.into(),
                detail: path.to_string_lossy().to_string().into(),
                kind: Self::place_kind(&path),
                path: path.to_string_lossy().to_string().into(),
                usage: -1.0,
                warn: false,
            })
            .collect();
        h.set_quick(vec_model(quick));
        let now = SystemTime::now();
        let recent: Vec<RecentItem> = self
            .db
            .recent(40, None)
            .into_iter()
            // Network paths are kept without checking: a disconnected share
            // would freeze the window while Windows times out.
            .filter(|r| !shell::is_quick_path(&r.path) || r.path.exists())
            .take(12)
            .map(|r| RecentItem {
                name: display_name(&r.path).into(),
                folder: r.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
                when: cairn::util::format_relative(r.last_used, now).into(),
                category: if r.is_dir { 0 } else { cairn::fs::entry::classify(&display_name(&r.path)).as_i32() },
                is_dir: r.is_dir,
                path: r.path.to_string_lossy().to_string().into(),
            })
            .collect();
        h.set_recent(vec_model(recent));
        let ws: Vec<WorkspaceInfo> = self
            .db
            .workspaces()
            .into_iter()
            .map(|w| {
                let tabs = w.data.lines().filter(|l| l.starts_with("tab|")).count();
                WorkspaceInfo { name: w.name.into(), detail: format!("{} · saved {}", plural(tabs as u64, "tab", "tabs"), cairn::util::format_relative(w.updated, now)).into() }
            })
            .collect();
        h.set_workspaces(vec_model(ws));
        let hour = cairn::util::to_local(now).map(|l| l.hour).unwrap_or(12);
        let hello = if hour < 12 { "Good morning" } else if hour < 18 { "Good afternoon" } else { "Good evening" };
        let name = ui.global::<Prefs>().get_user_name();
        h.set_greeting(if name.trim().is_empty() { hello.into() } else { format!("{hello}, {}", name.trim()).into() });
    }

    pub fn set_drives(&mut self, drives: Vec<shell::DriveInfo>) {
        let ui = self.ui();
        let items: Vec<PlaceItem> = drives
            .iter()
            .map(|d| {
                let usage = d.used_fraction();
                PlaceItem {
                    label: d.display_name().into(),
                    path: d.root.to_string_lossy().to_string().into(),
                    kind: match d.kind {
                        DriveKind::Removable => 9,
                        DriveKind::Network => 10,
                        DriveKind::Optical => 11,
                        _ => 8,
                    },
                    detail: if d.ready && d.total > 0 { format!("{} free of {} · {}", format_size(d.free), format_size(d.total), d.fs) } else { "Not ready".into() }.into(),
                    usage: if d.ready { usage } else { -1.0 },
                    warn: d.ready && d.total > 0 && (d.free as f64) < d.total as f64 * 0.1,
                }
            })
            .collect();
        ui.global::<HomeData>().set_drives(vec_model(items));
        self.drives = drives;
        for p in 0..2 {
            if matches!(self.panes[p].tab().location(), Location::Home) {
                self.sync_pane(p);
            }
        }
    }

    pub fn open_recent(&mut self, path: &Path) {
        if path.is_dir() {
            self.navigate_to(self.active, Location::Folder(path.to_path_buf()));
        } else if path.exists() {
            self.open_file(path);
        } else {
            self.db.remove_recent(path);
            self.refresh_home();
            self.error(format!("\"{}\" no longer exists.", display_name(path)));
        }
    }

    pub fn open_file(&mut self, path: &Path) {
        match shell::open(path) {
            Ok(()) => {
                self.db.touch_recent(path, false);
            }
            Err(e) => self.error(e),
        }
    }

    // ---- sessions and workspaces ------------------------------------------------

    pub fn encode_layout(&self) -> String {
        let mut out = format!("split|{}|{}\n", self.split as u8, self.active);
        for (pi, pane) in self.panes.iter().enumerate() {
            if pi == 1 && !self.split {
                continue;
            }
            out.push_str(&format!("pane|{}|{}\n", pi, pane.active));
            for t in &pane.tabs {
                out.push_str(&format!("tab|{}|{}|{}|{}|{}\n", pi, t.view, t.sort, t.asc as u8, t.location().encode()));
            }
        }
        out
    }

    pub fn apply_layout(&mut self, data: &str) {
        let mut tabs: [Vec<Tab>; 2] = [Vec::new(), Vec::new()];
        let mut actives = [0usize; 2];
        let mut split = false;
        let mut active = 0;
        for line in data.lines() {
            let f: Vec<&str> = line.splitn(6, '|').collect();
            match f.as_slice() {
                ["split", s, a] => {
                    split = *s == "1";
                    active = a.parse().unwrap_or(0);
                }
                ["pane", p, a] => {
                    if let (Ok(p), Ok(a)) = (p.parse::<usize>(), a.parse::<usize>()) {
                        if p < 2 {
                            actives[p] = a;
                        }
                    }
                }
                ["tab", p, view, sort, asc, loc] => {
                    let (Ok(p), Some(loc)) = (p.parse::<usize>(), Location::decode(loc)) else { continue };
                    if p > 1 {
                        continue;
                    }
                    // Skip folders that no longer exist.
                    if let Some(path) = loc.path() {
                        if !path.exists() {
                            continue;
                        }
                    }
                    let mut t = Tab::new(loc, view.parse().unwrap_or(0));
                    t.sort = sort.parse().unwrap_or(0);
                    t.asc = *asc != "0";
                    tabs[p].push(t);
                }
                _ => {}
            }
        }
        for (pi, list) in tabs.into_iter().enumerate() {
            if list.is_empty() {
                continue;
            }
            let pane = &mut self.panes[pi];
            pane.active = actives[pi].min(list.len() - 1);
            pane.tabs = list;
            pane.listed = None;
        }
        self.split = split && self.panes[1].tabs.iter().any(|_| true);
        self.active = if self.split { active.min(1) } else { 0 };
        self.load_location(0);
        if self.split {
            self.load_location(1);
        }
        self.sync_all();
    }

    pub fn restore_session(&mut self, fresh: bool) {
        match self.db.get_i32("start-page", if self.settings.restore_session { 0 } else { 1 }) {
            2 if !fresh => {
                let dir = PathBuf::from(self.db.get("start-folder").unwrap_or_default());
                if dir.is_dir() {
                    self.navigate_to(0, Location::Folder(dir));
                    return;
                }
            }
            1 => return self.load_location(0),
            _ => {}
        }
        if !fresh {
            if let Some(data) = self.db.workspace("__session__") {
                self.apply_layout(&data);
                return;
            }
        }
        self.load_location(0);
    }

    pub fn save_session(&mut self) {
        let data = self.encode_layout();
        self.db.save_workspace("__session__", &data);
    }

    pub fn open_workspace(&mut self, name: &str) {
        match self.db.workspace(name) {
            Some(data) => {
                self.apply_layout(&data);
                self.toast(format!("Opened workspace \"{name}\""), 1, None);
            }
            None => self.error(format!("Workspace \"{name}\" no longer exists.")),
        }
    }

    pub fn save_layout(&mut self) {
        let ui = self.ui();
        let l = ui.global::<LayoutData>();
        self.db.set("layout.sidebar", &l.get_sidebar_width().to_string());
        self.db.set("layout.preview", &l.get_preview_width().to_string());
        self.db.set("layout.split", &l.get_split_ratio().to_string());
        self.db.set_bool("layout.sidebar-visible", l.get_sidebar_visible());
        self.db.set_bool("layout.preview-visible", l.get_preview_visible());
        self.db.set_bool("layout.show-created", l.get_show_created());
        self.db.set("layout.col-name", &l.get_col_name().to_string());
        self.db.set("layout.col-modified", &l.get_col_modified().to_string());
        self.db.set("layout.col-type", &l.get_col_type().to_string());
        self.db.set("layout.col-size", &l.get_col_size().to_string());
        self.db.set("layout.col-created", &l.get_col_created().to_string());
        self.db.set("layout.col-folder", &l.get_col_folder().to_string());
        let p = self.active;
        self.save_folder_view(p);
        if l.get_preview_visible() {
            self.schedule_preview();
        }
    }

    // ---- list view controls ------------------------------------------------------

    pub fn sort_by(&mut self, p: usize, col: i32) {
        let tab = self.panes[p].tab_mut();
        if tab.sort == col {
            tab.asc = !tab.asc;
        } else {
            tab.sort = col;
            // Dates and sizes are most useful newest/largest first.
            tab.asc = !matches!(col, 1 | 3 | 4);
        }
        let (sort, asc) = (tab.sort, tab.asc);
        self.panes[p].model.set_options(|o| {
            o.sort = SortCol::from_i32(sort);
            o.asc = asc;
        });
        self.save_folder_view(p);
        self.sync_pane(p);
    }

    /// Remembers view mode, sort order and column widths for the folder the
    /// pane is showing.
    pub fn save_folder_view(&mut self, p: usize) {
        let Some(folder) = self.panes[p].current_folder() else { return };
        let tab = self.panes[p].tab();
        let ui = self.ui();
        let l = ui.global::<LayoutData>();
        let v = cairn::db::FolderView {
            view: tab.view,
            sort: tab.sort,
            asc: tab.asc,
            widths: vec![l.get_col_name(), l.get_col_modified(), l.get_col_type(), l.get_col_size(), l.get_col_created(), l.get_col_folder()],
        };
        self.db.set_folder_view(&folder, &v);
    }

    pub fn set_view(&mut self, p: usize, view: i32) {
        self.panes[p].tab_mut().view = view;
        let thumbs = if view == 2 { ThumbWant::Thumbnails } else if self.settings.system_icons { ThumbWant::SmallIcons } else { ThumbWant::None };
        self.panes[p].model.set_options(|o| o.thumbs = thumbs);
        self.save_folder_view(p);
        self.sync_pane(p);
    }

    /// Ctrl+wheel, Ctrl+= and Ctrl+-: icon size in the grid view.
    pub fn step_icon_size(&mut self, dir: i32) {
        const SIZES: [f32; 6] = [40.0, 56.0, 72.0, 96.0, 128.0, 176.0];
        let p = self.active;
        if self.panes[p].tab().view != 2 {
            if dir > 0 {
                self.set_view(p, 2);
            }
            return;
        }
        let ui = self.ui();
        let l = ui.global::<LayoutData>();
        let cur = l.get_grid_icon();
        let next = if dir > 0 { SIZES.iter().copied().find(|&s| s > cur + 1.0) } else { SIZES.iter().rev().copied().find(|&s| s < cur - 1.0) };
        if let Some(n) = next {
            l.set_grid_icon(n);
            self.db.set("layout.grid-icon", &n.to_string());
        }
    }

    pub fn filter_changed(&mut self, p: usize, text: &str) {
        self.panes[p].tab_mut().filter = text.to_string();
        let t = text.to_string();
        self.panes[p].model.set_options(|o| o.filter = t);
        let pane = &mut self.panes[p];
        if pane.model.total_entries() > 0 {
            pane.message = if pane.model.visible_count() == 0 { "No matches".into() } else { String::new() };
        }
        self.sync_pane(p);
    }

    pub fn reapply_view_options(&mut self) {
        let s = &self.settings;
        let (sh, se, ff, si) = (s.show_hidden, s.show_extensions, s.folders_first, s.system_icons);
        for p in 0..2 {
            let view = self.panes[p].tab().view;
            let thumbs = if view == 2 { ThumbWant::Thumbnails } else if si { ThumbWant::SmallIcons } else { ThumbWant::None };
            self.panes[p].model.set_options(|o| {
                o.show_hidden = sh;
                o.show_extensions = se;
                o.folders_first = ff;
                o.system_icons = si;
                o.thumbs = thumbs;
            });
        }
        self.sync_all();
    }

    pub fn pane_index_for_folder(&self, path: &Path) -> Vec<usize> {
        (0..2).filter(|&p| (p == 0 || self.split) && self.panes[p].tab().folder().is_some_and(|f| paths::eq_ignore_case(f, path))).collect()
    }

    pub fn refresh_folders(&mut self, folders: &[PathBuf]) {
        for p in 0..2 {
            if p == 1 && !self.split {
                continue;
            }
            if let Some(f) = self.panes[p].tab().folder().map(Path::to_path_buf) {
                if folders.iter().any(|d| paths::eq_ignore_case(d, &f)) {
                    self.list_current(p, true);
                }
            }
        }
    }
}

/// "C:\\x.zip" + "docs/a/" → "C:\\x.zip\\docs\\a" (a virtual path for crumbs).
pub fn archive_virtual_path(zip: &Path, inner: &str) -> PathBuf {
    let mut p = zip.to_path_buf();
    for seg in inner.split('/').filter(|s| !s.is_empty()) {
        p.push(seg);
    }
    p
}

/// If `path` points inside a ZIP file (e.g. C:\\x.zip\\docs), the archive
/// location for it.
pub fn archive_location(path: &Path) -> Option<Location> {
    let mut cur = path.to_path_buf();
    let mut rest: Vec<String> = Vec::new();
    loop {
        if cur.is_file() {
            if !cairn::fs::zip::is_zip(&cur) {
                return None;
            }
            rest.reverse();
            let inner = if rest.is_empty() { String::new() } else { format!("{}/", rest.join("/")) };
            return Some(Location::Archive(cur, inner));
        }
        let name = cur.file_name()?.to_string_lossy().to_string();
        rest.push(name);
        if !cur.pop() {
            return None;
        }
    }
}

/// Sets the details-view column widths (from a per-folder view record).
pub fn apply_widths(ui: &AppWindow, w: &[f32]) {
    let l = ui.global::<LayoutData>();
    let setters: [fn(&LayoutData, f32); 6] = [
        |l, v| l.set_col_name(v),
        |l, v| l.set_col_modified(v),
        |l, v| l.set_col_type(v),
        |l, v| l.set_col_size(v),
        |l, v| l.set_col_created(v),
        |l, v| l.set_col_folder(v),
    ];
    for (set, &v) in setters.iter().zip(w) {
        if v >= 40.0 {
            set(&l, v);
        }
    }
}

/// Breadcrumbs with an estimated tail width (this crumb + all after it) so the
/// UI can hide leading crumbs that don't fit.
fn crumbs_with_widths(path: &Path) -> Vec<Crumb> {
    let raw = paths::breadcrumbs(path);
    let mut out: Vec<Crumb> = raw.iter().map(|(label, p)| Crumb { label: label.as_str().into(), path: p.to_string_lossy().to_string().into(), tail_width: 0.0 }).collect();
    let mut acc = 0.0f32;
    for (i, c) in out.iter_mut().enumerate().rev() {
        let chars = c.label.chars().count() as f32;
        acc += chars * 7.0 + 22.0 + if i > 0 { 12.0 } else { 0.0 };
        c.tail_width = acc;
    }
    out
}

impl Pane {
    pub fn current_folder(&self) -> Option<PathBuf> {
        self.tab().folder().map(Path::to_path_buf)
    }
}
