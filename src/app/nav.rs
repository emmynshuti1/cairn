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

use super::state::{ListLook, Location, Pane, Tab};
use super::{post, renew, vec_model, App};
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
            Location::Folder(path) => crumbs_with_widths(path, self.grow()),
            Location::Archive(zip, inner) => crumbs_with_widths(&archive_virtual_path(zip, inner), self.grow()),
            _ => vec![],
        };
        let can_up = match &loc {
            Location::Folder(p) => p.parent().is_some(),
            Location::Home | Location::Settings | Location::RecycleBin => false,
            _ => true,
        };
        let count = pane.model.visible_count();
        let pd = ui.global::<PaneData>();
        let shown = match p {
            0 => pd.get_left(),
            1 => pd.get_right(),
            _ => pd.get_picker(),
        };
        let state = PaneState {
            tabs: renew(shown.tabs, tabs, |_| ()),
            active_tab: pane.active as i32,
            kind: loc.kind(),
            title: loc.title().into(),
            path: loc.path().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
            crumbs: renew(shown.crumbs, crumbs, |c| c.path.clone()),
            can_back: tab.can_back(),
            can_forward: tab.can_forward(),
            can_up,
            loading: pane.loading,
            message: pane.message.as_str().into(),
            message_is_error: pane.message_is_error,
            files: slint::ModelRc::from(pane.model.clone() as std::rc::Rc<dyn slint::Model<Data = FileRow>>),
            grid_lines: slint::ModelRc::from(pane.grid.clone() as std::rc::Rc<dyn slint::Model<Data = GridLine>>),
            columns: slint::ModelRc::from(pane.column_specs.clone() as std::rc::Rc<dyn slint::Model<Data = ColumnSpec>>),
            // Only folders have columns around them.
            view: if tab.look.view == super::columns::VIEW && !self.in_columns(p) { 1 } else { tab.look.view },
            parents: renew(shown.parents, pane.parents.clone(), |_| ()),
            peek: pane.peek.clone(),
            grouped: tab.look.group.is_some(),
            focus_headers: pane.model.focused_row().map(|r| pane.model.headers_until(r) as i32).unwrap_or(0),
            focus_line: pane.model.focused_row().map(|r| pane.model.grid_position(r).0 as i32).unwrap_or(0),
            focus_line_headers: pane.model.focused_row().map(|r| pane.model.grid_position(r).1 as i32).unwrap_or(0),
            total_headers: pane.model.headers_until(usize::MAX) as i32,
            archive_note: self.archive_note(p).into(),
            note: if matches!(loc, Location::Folder(_)) { self.db.note(loc.path().unwrap_or(Path::new(""))) } else { String::new() }.into(),
            git_branch: pane.git_branch.as_str().into(),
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
        match p {
            0 => pd.set_left(state),
            1 => pd.set_right(state),
            _ => {
                pd.set_picker(state);
                return self.picker_synced();
            }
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
                s.push_str(&self.filter_note(p));
                s.push_str(&self.picks_note(p));
                let sel = pane.model.selected_entries();
                if !sel.is_empty() {
                    let files: u64 = sel.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                    let dirs: u64 = sel.iter().filter_map(|e| if e.is_dir { e.dir_size } else { None }).sum();
                    s.push_str(&format!("  ·  {} selected", format_count(sel.len() as u64)));
                    if files + dirs > 0 {
                        s.push_str(&format!(" ({})", format_size(files + dirs)));
                    }
                }
                if !pane.git_branch.is_empty() {
                    s.push_str(&format!("  ·  {}", pane.git_branch));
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
        self.load_peek(p);
        // Cheap partial update (selection changes) without rebuilding tabs.
        self.sync_pane(p);
        if p == self.active {
            self.speak_selection();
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
        self.end_address_edit();
        // A path inside an archive (from the breadcrumbs or address bar)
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
                        if p > 1 { self.picker_take(&path) } else { self.open_file(&path) }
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
        // In the window to open or save, what was pressed (a part of the
        // path) may be gone now, and the keyboard with it.
        if p == 2 {
            self.request_list_focus();
        }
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
        self.stop_deep(p);
        let pane = &mut self.panes[p];
        pane.git_branch.clear();
        // A filter belongs to the place it was typed in.
        if pane.filter_for.as_ref() != Some(&loc) {
            pane.filter_for = Some(loc.clone());
            pane.tab_mut().filter.clear();
            pane.tab_mut().picks.clear();
        }
        // Stop watching anything this pane no longer shows.
        if pane.watched.as_ref() != loc.path().map(Path::to_path_buf).as_ref() || !matches!(loc, Location::Folder(_)) {
            pane.watcher = None;
            pane.watched = None;
        }
        match &loc {
            Location::Folder(path) => {
                // Each folder keeps its own view, sort order and columns.
                self.load_look(p);
                self.apply_look(p);
                let pane = &mut self.panes[p];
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
                self.load_look(p);
                self.apply_look(p);
                let pane = &mut self.panes[p];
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
                let recycle = matches!(loc, Location::RecycleBin);
                self.load_look(p);
                self.apply_look(p);
                let pane = &mut self.panes[p];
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
        if self.panes[p].watched.as_ref() != Some(&path) || self.watch_lost(p) {
            let watch_path = path.clone();
            self.panes[p].watcher = cairn::fs::watcher::Watcher::new(&path, move || {
                let wp = watch_path.clone();
                post(move |app| app.on_folder_changed(p, &wp));
            });
            self.panes[p].watched = Some(path);
        }
    }

    /// Tabs whose folder was moved or renamed show it in its new place.
    pub fn follow_folders(&mut self, moved: &[(PathBuf, PathBuf)]) {
        for p in 0..2 {
            for tab in &mut self.panes[p].tabs {
                let Some(here) = tab.folder().map(Path::to_path_buf) else { continue };
                if here.is_dir() {
                    continue;
                }
                let new = moved.iter().find_map(|(from, to)| here.strip_prefix(from).ok().map(|rest| if rest.as_os_str().is_empty() { to.clone() } else { to.join(rest) }));
                if let Some(new) = new.filter(|n| n.is_dir()) {
                    tab.replace(Location::Folder(new));
                }
            }
        }
    }

    /// Whether changes in the pane's folder are no longer noticed. Also when
    /// watching couldn't even begin, because the folder vanished right then.
    fn watch_lost(&self, p: usize) -> bool {
        self.panes[p].watcher.as_ref().is_none_or(|w| w.has_ended())
    }

    /// After an operation: watches folders again that had to be let go, and
    /// goes up from folders that are gone.
    pub fn watch_again(&mut self) {
        for p in 0..3 {
            if (p == 1 && !self.split) || !self.watch_lost(p) {
                continue;
            }
            let Some(here) = self.panes[p].tab().folder().map(Path::to_path_buf) else { continue };
            if here.is_dir() {
                if self.panes[p].watched.as_ref() == Some(&here) { self.list_current(p, true) } else { self.load_location(p) }
            } else if let Some(up) = here.ancestors().skip(1).find(|a| a.is_dir()) {
                let up = up.to_path_buf();
                self.panes[p].tab_mut().push(Location::Folder(up));
                self.load_location(p);
            }
        }
    }

    fn on_folder_changed(&mut self, p: usize, path: &Path) {
        if self.panes[p].tab().folder() == Some(path) && self.panes[p].renaming.is_none() {
            self.list_current(p, true);
        }
    }

    pub fn on_list_event(&mut self, ev: ListEvent) {
        let (id, p) = match &ev {
            ListEvent::Batch { id, .. } | ListEvent::Error { id, .. } => (*id, (*id & 3) as usize),
        };
        if self.panes[p].req_id != id {
            return; // stale
        }
        let path = self.panes[p].tab().folder().map(Path::to_path_buf);
        match ev {
            ListEvent::Batch { mut entries, done, .. } => {
                self.decorate(&mut entries);
                let pane = &mut self.panes[p];
                if let Some(buf) = pane.refresh_buffer.as_mut() {
                    // Refresh: keep showing the old rows until the listing is complete.
                    buf.extend(entries);
                    if !done {
                        return;
                    }
                    let mut all = pane.refresh_buffer.take().unwrap_or_default();
                    // What was read from the files before is still right
                    // unless they changed; matches in subfolders stay.
                    let old: std::collections::HashMap<PathBuf, cairn::fs::entry::Entry> = pane.model.entries_snapshot().into_iter().filter(|e| e.git != 0 || !e.details.is_empty() || e.dir_size.is_some()).map(|e| (e.path.clone(), e)).collect();
                    for e in &mut all {
                        if let Some(o) = old.get(&e.path) {
                            (e.git, e.dir_size) = (o.git, o.dir_size);
                            if o.modified == e.modified {
                                e.details = o.details.clone();
                            }
                        }
                    }
                    all.extend(pane.deep.results.iter().cloned());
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
                    pane.message = if pane.model.total_entries() == 0 { "This folder is empty".into() } else { String::new() };
                    self.after_filter(p);
                }
                self.sync_pane(p);
                if done {
                    self.load_parents(p);
                    self.panes[p].peek_path = PathBuf::new(); // read it again
                    self.load_peek(p);
                    self.rename_new_item(p);
                    self.start_details(p);
                    self.start_git(p);
                }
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
        let p = if p > 1 || (p == 1 && !self.split) { 0 } else { p };
        self.activate_pane(p);
        let look = self.settings.default_look.clone();
        let pane = &mut self.panes[p];
        pane.tabs.push(Tab::new(loc, look));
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
            pane.tabs[0] = Tab::new(Location::Home, self.settings.default_look.clone());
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
                self.panes[1].tabs[0] = Tab::new(loc, self.settings.default_look.clone());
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

    /// Leaves the address bar's typing mode (it shows the path again).
    pub fn end_address_edit(&self) {
        let ui = self.ui();
        let f = ui.global::<FocusRequest>();
        if f.get_field_active() {
            f.set_leave_token(f.get_leave_token() + 1);
        }
        ui.global::<PaneData>().set_completion_pane(-1);
    }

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
        // Typed in the filter box while Home is shown.
        let needle = self.panes.iter().take(2).find(|p| matches!(p.tab().location(), Location::Home)).map(|p| p.tab().filter.trim().to_lowercase()).unwrap_or_default();
        let hit = |s: &str| needle.is_empty() || s.to_lowercase().contains(&needle);
        let last_used: std::collections::HashMap<PathBuf, SystemTime> = self.db.recent(200, None).into_iter().map(|r| (r.path, r.last_used)).collect();
        let order = self.settings.home_sort;
        let used = |p: &Path| std::cmp::Reverse(last_used.get(p).copied());
        let mut marks = self.db.bookmarks();
        match order {
            1 | 3 => marks.sort_by(|a, b| cairn::util::natural_cmp(&a.1, &b.1)),
            2 => marks.sort_by_key(|m| used(&m.0)),
            _ => {}
        }
        h.set_quick_all(renew(h.get_quick_all(), marks.iter().map(|(path, label)| PlaceItem { label: label.into(), path: path.to_string_lossy().to_string().into(), kind: Self::place_kind(path), detail: SharedString::default(), usage: -1.0, warn: false }).collect(), |p| p.path.clone()));
        let quick: Vec<PlaceItem> = marks
            .into_iter()
            .filter(|m| hit(&m.1))
            .map(|(path, label)| PlaceItem {
                label: label.into(),
                detail: path.to_string_lossy().to_string().into(),
                kind: Self::place_kind(&path),
                path: path.to_string_lossy().to_string().into(),
                usage: -1.0,
                warn: false,
            })
            .collect();
        h.set_quick(renew(h.get_quick(), quick, |p| p.path.clone()));
        let now = SystemTime::now();
        let mut recent = self
            .db
            .recent(40, None)
            .into_iter()
            // Network paths are kept without checking: a disconnected share
            // would freeze the window while Windows times out.
            .filter(|r| hit(&display_name(&r.path)) && (!shell::is_quick_path(&r.path) || r.path.exists()))
            .take(12)
            .collect::<Vec<_>>();
        match order {
            1 => recent.sort_by(|a, b| cairn::util::natural_cmp(&display_name(&a.path), &display_name(&b.path))),
            3 => recent.sort_by_key(|r| (!r.is_dir, cairn::fs::entry::kind_label(&display_name(&r.path)))),
            4 => recent.sort_by_key(|r| std::cmp::Reverse(if shell::is_quick_path(&r.path) { std::fs::metadata(&r.path).map(|m| if m.is_dir() { 0 } else { m.len() }).unwrap_or(0) } else { 0 })),
            _ => {}
        }
        // The last files, with their pictures.
        let last: Vec<RecentItem> = recent.iter().filter(|r| !r.is_dir).take(6).map(|r| {
            let category = cairn::fs::entry::classify(&display_name(&r.path));
            let thumb = self.thumbs.get_or_request(&r.path, super::model::ThumbKind::Thumbnail);
            RecentItem {
                has_thumb: thumb.size().width > 0,
                thumb,
                name: display_name(&r.path).into(),
                folder: r.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
                when: cairn::util::format_relative(r.last_used, now).into(),
                category: category.as_i32(),
                is_dir: false,
                path: r.path.to_string_lossy().to_string().into(),
            }
        }).collect();
        h.set_continue_with(renew(h.get_continue_with(), last, |p| p.path.clone()));
        let recent: Vec<RecentItem> = recent
            .into_iter()
            .map(|r| RecentItem {
                thumb: Default::default(),
                has_thumb: false,
                name: display_name(&r.path).into(),
                folder: r.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
                when: cairn::util::format_relative(r.last_used, now).into(),
                category: if r.is_dir { 0 } else { cairn::fs::entry::classify(&display_name(&r.path)).as_i32() },
                is_dir: r.is_dir,
                path: r.path.to_string_lossy().to_string().into(),
            })
            .collect();
        h.set_recent(renew(h.get_recent(), recent, |p| p.path.clone()));
        let ws: Vec<WorkspaceInfo> = self
            .db
            .workspaces()
            .into_iter()
            .filter(|w| hit(&w.name))
            .map(|w| {
                let tabs = w.data.lines().filter(|l| l.starts_with("tab|")).count();
                WorkspaceInfo { name: w.name.into(), detail: format!("{} · saved {}", plural(tabs as u64, "tab", "tabs"), cairn::util::format_relative(w.updated, now)).into() }
            })
            .collect();
        h.set_workspaces(renew(h.get_workspaces(), ws, |w| w.name.clone()));
        self.show_drives();
        let saved: Vec<WorkspaceInfo> = self.db.saved_searches().into_iter().map(|(name, data)| WorkspaceInfo { detail: super::tools::describe_search(&data).into(), name: name.into() }).collect();
        h.set_searches(renew(h.get_searches(), saved, |w| w.name.clone()));
        let hour = cairn::util::to_local(now).map(|l| l.hour).unwrap_or(12);
        h.set_hour(match hour {
            5..=8 => 1,
            9..=16 => 2,
            17..=19 => 3,
            _ => 0,
        });
        h.set_today(self.today_line(now).into());
        let hello = if hour < 12 { "Good morning" } else if hour < 18 { "Good afternoon" } else { "Good evening" };
        let name = ui.global::<Prefs>().get_user_name();
        h.set_greeting(if name.trim().is_empty() { hello.into() } else { format!("{hello}, {}", name.trim()).into() });
    }

    /// The day, and what was done with Cairn on it.
    fn today_line(&self, now: SystemTime) -> String {
        let day = cairn::util::to_local(now).map(|l| cairn::util::long_date(&l)).unwrap_or_default();
        let count = self.db.recent(200, None).iter().filter(|r| cairn::util::same_day(r.last_used, now)).count();
        match count {
            0 => format!("{day}  ·  Pick up where you left off"),
            1 => format!("{day}  ·  1 file or folder opened today"),
            n => format!("{day}  ·  {n} files and folders opened today"),
        }
    }

    /// A picture for "Continue" has been made.
    pub fn continue_picture(&mut self, path: &Path) {
        use slint::Model;
        let ui = self.ui();
        let list = ui.global::<HomeData>().get_continue_with();
        for i in 0..list.row_count() {
            let Some(mut r) = list.row_data(i).filter(|r| !r.has_thumb && Path::new(r.path.as_str()) == path) else { continue };
            r.thumb = self.thumbs.get_or_request(path, super::model::ThumbKind::Thumbnail);
            r.has_thumb = r.thumb.size().width > 0;
            if r.has_thumb {
                list.set_row_data(i, r);
            }
        }
    }

    pub fn set_drives(&mut self, drives: Vec<shell::DriveInfo>) {
        self.drives = drives;
        self.show_drives();
        for p in 0..2 {
            if matches!(self.panes[p].tab().location(), Location::Home) {
                self.sync_pane(p);
            }
        }
    }

    fn show_drives(&mut self) {
        let ui = self.ui();
        let needle = self.panes.iter().take(2).find(|p| matches!(p.tab().location(), Location::Home)).map(|p| p.tab().filter.trim().to_lowercase()).unwrap_or_default();
        let mut drives: Vec<&shell::DriveInfo> = self.drives.iter().collect();
        match self.settings.home_sort {
            1 => drives.sort_by_key(|d| d.display_name().to_lowercase()),
            3 => drives.sort_by_key(|d| d.kind as i32),
            4 => drives.sort_by_key(|d| std::cmp::Reverse(d.total)),
            _ => {}
        }
        let items: Vec<PlaceItem> = drives
            .into_iter()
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
        let h = ui.global::<HomeData>();
        h.set_drives_found(renew(h.get_drives_found(), items.iter().filter(|d| needle.is_empty() || d.label.to_lowercase().contains(&needle)).cloned().collect(), |p| p.path.clone()));
        h.set_drives(renew(h.get_drives(), items, |p| p.path.clone()));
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
        for (pi, pane) in self.panes.iter().enumerate().take(2) {
            if pi == 1 && !self.split {
                continue;
            }
            out.push_str(&format!("pane|{}|{}\n", pi, pane.active));
            for t in &pane.tabs {
                let (c, asc) = t.look.sort[0];
                out.push_str(&format!("tab|{}|{}|{}|{}|{}\n", pi, t.look.view, c as i32, asc as u8, t.location().encode()));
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
                    let order = format!("{sort}{}", if *asc == "0" { '-' } else { '+' });
                    let t = Tab::new(loc, ListLook { view: view.parse().unwrap_or(0), sort: ListLook::parse_sort(&order), group: None });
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
        self.db.set("layout.column-width", &l.get_column_width().to_string());
        self.db.set("layout.split", &l.get_split_ratio().to_string());
        self.db.set_bool("layout.sidebar-visible", l.get_sidebar_visible());
        self.db.set_bool("layout.preview-visible", l.get_preview_visible());
        self.db.set_bool("layout.preview-wide", l.get_preview_wide());
        self.db.set_bool("layout.sidebar-rail", l.get_sidebar_rail());
        let p = self.active;
        self.save_folder_view(p);
        if l.get_preview_visible() {
            self.schedule_preview();
        }
    }

    pub fn reapply_view_options(&mut self) {
        for p in 0..self.panes.len() {
            self.apply_look(p);
            // Hidden files count for the filter in subfolders too.
            if self.panes[p].deep.active || self.panes[p].deep.running {
                self.stop_deep(p);
                self.start_deep(p);
            }
            self.after_filter(p);
        }
        self.sync_all();
    }

    pub fn pane_index_for_folder(&self, path: &Path) -> Vec<usize> {
        (0..3).filter(|&p| (p != 1 || self.split) && self.panes[p].tab().folder().is_some_and(|f| paths::eq_ignore_case(f, path))).collect()
    }

    pub fn refresh_folders(&mut self, folders: &[PathBuf]) {
        for p in 0..3 {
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

/// If `path` points inside an archive (e.g. C:\\x.zip\\docs), the archive
/// location for it.
pub fn archive_location(path: &Path) -> Option<Location> {
    let mut cur = path.to_path_buf();
    let mut rest: Vec<String> = Vec::new();
    loop {
        if cur.is_file() {
            if !cairn::fs::archive::opens_as_folder(&cur) {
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

/// Breadcrumbs with an estimated tail width (this crumb + all after it) so the
/// UI can hide leading crumbs that don't fit.
fn crumbs_with_widths(path: &Path, grow: f32) -> Vec<Crumb> {
    let raw = paths::breadcrumbs(path);
    let mut out: Vec<Crumb> = raw.iter().map(|(label, p)| Crumb { label: label.as_str().into(), path: p.to_string_lossy().to_string().into(), tail_width: 0.0 }).collect();
    let mut acc = 0.0f32;
    for (i, c) in out.iter_mut().enumerate().rev() {
        let chars = c.label.chars().count() as f32;
        acc += chars * 7.0 * grow + 22.0 + if i > 0 { 12.0 } else { 0.0 };
        c.tail_width = acc;
    }
    out
}

impl Pane {
    pub fn current_folder(&self) -> Option<PathBuf> {
        self.tab().folder().map(Path::to_path_buf)
    }
}
