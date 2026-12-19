//! Tools: search, storage analysis, duplicates, preview pane, command
//! runner, settings, shortcuts, index, and the --snapshot test mode.

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use slint::{ComponentHandle, SharedString};

use cairn::analysis::{duplicates, scan, treemap};
use cairn::fs::entry::{display_name, Category, Entry};
use cairn::fs::jobs::{ConflictPolicy, JobKind, JobReport, JobSpec};
use cairn::platform::shell;
use cairn::search::{content::ContentMatcher, index, query, walker};
use cairn::util::{format_count, format_datetime, format_duration, format_size};

use super::state::Location;
use super::{post, vec_model, App, ConfirmAction};
use crate::*;

impl App {
    // ---- search ----------------------------------------------------------------------

    pub fn search_run(&mut self, p: usize, mut state: SearchState) {
        let Location::Search(root) = self.panes[p].tab().location().clone() else { return };
        // Stop any running search for this tab.
        if let Some(c) = self.panes[p].tab_mut().search.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        state.scope = root.to_string_lossy().to_string().into();
        let now = SystemTime::now();
        let mut q = match query::parse(&state.query, now) {
            Ok(q) => q,
            Err(e) => {
                state.summary = e.into();
                state.running = false;
                self.panes[p].tab_mut().search.state = state;
                self.sync_tool_state(p);
                return;
            }
        };
        q.tag_names = self.tag_names.to_vec();
        q.apply_ui_filters(state.type_filter, state.size_filter, state.date_filter, now);
        q.include_hidden = state.include_hidden;
        let content_text = state.content.to_string();
        let content = if content_text.trim().is_empty() {
            None
        } else {
            match ContentMatcher::new(&content_text, state.use_regex, state.case_sensitive, self.settings.content_limit_mb.max(1) as u64 * 1024 * 1024) {
                Ok(m) => Some(m),
                Err(e) => {
                    state.summary = e.into();
                    self.panes[p].tab_mut().search.state = state;
                    self.sync_tool_state(p);
                    return;
                }
            }
        };
        if q.is_empty() && content.is_none() {
            let tab = self.panes[p].tab_mut();
            tab.search.results.clear();
            state.running = false;
            state.summary = SharedString::default();
            tab.search.state = state;
            self.panes[p].model.set_entries(vec![], &[]);
            self.panes[p].message.clear();
            self.sync_pane(p);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let tab = self.panes[p].tab_mut();
        tab.search.generation += 1;
        let gn = tab.search.generation;
        tab.search.cancel = Some(cancel.clone());
        tab.search.results.clear();
        state.running = true;
        state.summary = "Searching…".into();
        tab.search.state = state.clone();
        self.panes[p].model.set_entries(vec![], &[]);
        self.panes[p].message.clear();
        self.sync_pane(p);
        let threads = self.settings.search_threads.clamp(1, 8) as usize;
        let use_index = state.scope_index == 1;
        let db_path = self.data_dir.join("index.db");
        let tags = Arc::new(self.tags.clone());
        // Debounce typing: wait briefly; a newer search cancels this one.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(180));
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if use_index {
                let started = Instant::now();
                let res = index::search(&db_path, &q, None, 50_000, &cancel);
                let mut results = res.unwrap_or_default();
                if !tags.is_empty() || !q.tags.is_empty() {
                    results.iter_mut().for_each(|e| e.tags = tags.get(&cairn::db::tag_key(&e.path)).copied().unwrap_or(0));
                    results.retain(|e| q.matches_tags(e.tags));
                }
                if let Some(cm) = &content {
                    results.retain_mut(|e| !e.is_dir && cm.find_in_file(&e.path, e.size).map(|s| e.snippet = s).is_some());
                }
                let n = results.len();
                post(move |app| {
                    app.search_batch(p, gn, results);
                    app.search_done(p, gn, format!("{} found in indexed locations in {}", cairn::util::plural(n as u64, "result", "results"), format_duration(started.elapsed())));
                });
                return;
            }
            let params = walker::SearchParams { roots: vec![root.clone()], query: q, content, threads, max_results: 50_000, tags, skip_top: false };
            walker::run(params, cancel.clone(), &move |ev| match ev {
                walker::SearchEvent::Batch(b) => post(move |app| app.search_batch(p, gn, b)),
                walker::SearchEvent::Progress { folders, files, .. } => post(move |app| app.search_progress(p, gn, folders, files)),
                walker::SearchEvent::Done { folders, files, matches, elapsed, truncated, cancelled } => {
                    let mut s = format!("{} in {} folders ({} files) · {}", cairn::util::plural(matches, "result", "results"), format_count(folders), format_count(files), format_duration(elapsed));
                    if truncated {
                        s.push_str(" · showing the first 50,000");
                    }
                    if cancelled {
                        s = format!("Stopped · {s}");
                    }
                    post(move |app| app.search_done(p, gn, s));
                }
            });
        });
    }

    fn search_batch(&mut self, p: usize, gn: u64, batch: Vec<Entry>) {
        let tab = self.panes[p].tab_mut();
        if tab.search.generation != gn || !matches!(tab.location(), Location::Search(_)) {
            return;
        }
        tab.search.results.extend(batch.iter().cloned());
        self.panes[p].model.append_entries(batch);
        self.sync_pane(p);
    }

    fn search_progress(&mut self, p: usize, gn: u64, folders: u64, files: u64) {
        let tab = self.panes[p].tab_mut();
        if tab.search.generation != gn || !tab.search.state.running {
            return;
        }
        tab.search.state.summary = format!("Searching… {} folders, {} files checked", format_count(folders), format_count(files)).into();
        self.sync_tool_state(p);
    }

    fn search_done(&mut self, p: usize, gn: u64, summary: String) {
        let tab = self.panes[p].tab_mut();
        if tab.search.generation != gn {
            return;
        }
        tab.search.state.running = false;
        tab.search.state.summary = summary.into();
        tab.search.cancel = None;
        let empty = tab.search.results.is_empty();
        self.panes[p].message = if empty { "No results".into() } else { String::new() };
        self.sync_pane(p);
        self.start_details(p);
    }

    pub fn search_stop(&mut self, p: usize) {
        if let Some(c) = self.panes[p].tab_mut().search.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let tab = self.panes[p].tab_mut();
        tab.search.state.running = false;
        if tab.search.state.summary.starts_with("Searching") {
            tab.search.state.summary = "Stopped".into();
        }
        self.sync_tool_state(p);
    }

    // ---- storage ----------------------------------------------------------------------

    pub fn storage_scan(&mut self, p: usize, path: &str) {
        let root = PathBuf::from(path.trim());
        if !root.is_dir() {
            self.error(format!("\"{}\" isn't a folder or drive.", path.trim()));
            return;
        }
        if !matches!(self.panes[p].tab().location(), Location::Storage(_)) {
            return;
        }
        let tab = self.panes[p].tab_mut();
        if let Some(c) = tab.storage.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        tab.storage.cancel = Some(cancel.clone());
        tab.storage.root = root.to_string_lossy().to_string();
        tab.storage.running = true;
        tab.storage.progress = "Starting…".into();
        tab.storage.generation += 1;
        let gn = tab.storage.generation;
        self.sync_tool_state(p);
        std::thread::spawn(move || {
            let tree = scan::scan(&root, &cancel, &|pr| {
                let text = format!("{} files · {} so far · {}", format_count(pr.files), format_size(pr.bytes), pr.current);
                post(move |app| {
                    let tab = app.panes[p].tab_mut();
                    if tab.storage.generation == gn && tab.storage.running {
                        tab.storage.progress = text;
                        app.sync_tool_state(p);
                    }
                });
            });
            post(move |app| {
                let tab = app.panes[p].tab_mut();
                if tab.storage.generation != gn {
                    return;
                }
                tab.storage.running = false;
                tab.storage.cancel = None;
                tab.storage.current = 0;
                tab.storage.tree = Some(tree);
                app.sync_tool_state(p);
            });
        });
    }

    pub fn storage_stop(&mut self, p: usize) {
        if let Some(c) = self.panes[p].tab_mut().storage.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
    }

    pub fn storage_tile(&mut self, p: usize, index: i32) {
        if index < 0 {
            return;
        }
        let tab = self.panes[p].tab_mut();
        if tab.storage.tree.as_ref().is_some_and(|t| (index as usize) < t.nodes.len()) {
            tab.storage.current = index as usize;
            self.sync_tool_state(p);
        }
    }

    pub fn storage_crumb(&mut self, p: usize, path: &Path) {
        let tab = self.panes[p].tab_mut();
        if let Some(i) = tab.storage.tree.as_ref().and_then(|t| t.find(path)) {
            tab.storage.current = i;
            self.sync_tool_state(p);
        }
    }

    pub fn storage_side_tab(&mut self, p: usize, t: i32) {
        self.panes[p].tab_mut().storage.side_tab = t;
        self.sync_tool_state(p);
    }

    pub fn storage_open(&mut self, p: usize, path: &Path, is_dir: bool) {
        if is_dir {
            self.new_tab(p, Location::Folder(path.to_path_buf()));
        } else if let Some(parent) = path.parent() {
            self.new_tab(p, Location::Folder(parent.to_path_buf()));
            self.panes[p].pending_select = vec![path.to_path_buf()];
        }
    }

    pub fn storage_tile_size(&mut self, p: usize, w: f32, h: f32) {
        let tab = self.panes[p].tab_mut();
        if (tab.storage.tile_size.0 - w).abs() > 2.0 || (tab.storage.tile_size.1 - h).abs() > 2.0 {
            tab.storage.tile_size = (w, h);
            self.sync_tool_state(p);
        }
    }

    // ---- duplicates ---------------------------------------------------------------------

    pub fn dups_scan(&mut self, p: usize, path: &str) {
        let root = PathBuf::from(path.trim());
        if !root.is_dir() {
            self.error(format!("\"{}\" isn't a folder.", path.trim()));
            return;
        }
        let tab = self.panes[p].tab_mut();
        if let Some(c) = tab.dups.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        tab.dups.cancel = Some(cancel.clone());
        tab.dups.root = root.to_string_lossy().to_string();
        tab.dups.running = true;
        tab.dups.groups.clear();
        tab.dups.marked.clear();
        tab.dups.status = "Listing files…".into();
        tab.dups.generation += 1;
        let gn = tab.dups.generation;
        self.sync_tool_state(p);
        std::thread::spawn(move || {
            let res = duplicates::find(&root, 1, &cancel, &|pr| {
                let text = format!("{} · {} files · {} compared", pr.phase, format_count(pr.files), format_size(pr.bytes_hashed));
                post(move |app| {
                    let tab = app.panes[p].tab_mut();
                    if tab.dups.generation == gn && tab.dups.running {
                        tab.dups.status = text;
                        app.sync_tool_state(p);
                    }
                });
            });
            post(move |app| {
                let tab = app.panes[p].tab_mut();
                if tab.dups.generation != gn {
                    return;
                }
                let wasted: u64 = res.groups.iter().map(|g| g.wasted()).sum();
                tab.dups.status = if res.cancelled {
                    format!("Stopped after {} files", format_count(res.files_scanned))
                } else {
                    format!("{} groups of identical files · {} reclaimable · {} files checked in {}", format_count(res.groups.len() as u64), format_size(wasted), format_count(res.files_scanned), format_duration(res.elapsed))
                };
                tab.dups.groups = res.groups;
                tab.dups.resort();
                tab.dups.running = false;
                tab.dups.has_data = true;
                tab.dups.cancel = None;
                app.sync_tool_state(p);
            });
        });
    }

    pub fn dups_stop(&mut self, p: usize) {
        if let Some(c) = self.panes[p].tab_mut().dups.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
    }

    pub fn dups_toggle(&mut self, p: usize, g: usize, f: usize) {
        let tab = self.panes[p].tab_mut();
        if !tab.dups.marked.remove(&(g, f)) {
            // Never allow marking every copy in a group.
            let group_len = tab.dups.groups.get(g).map(|x| x.files.len()).unwrap_or(0);
            let marked_in_group = tab.dups.marked.iter().filter(|(gg, _)| *gg == g).count();
            if marked_in_group + 1 >= group_len {
                self.toast("At least one copy in each group stays unmarked.", 2, None);
                self.sync_tool_state(p);
                return;
            }
            tab.dups.marked.insert((g, f));
        }
        self.sync_tool_state(p);
    }

    pub fn dups_mark(&mut self, p: usize, mode: i32) {
        let tab = self.panes[p].tab_mut();
        tab.dups.marked.clear();
        if mode != 0 {
            for (gi, g) in tab.dups.groups.iter().enumerate() {
                // Keep the newest (mode 1) or oldest (mode 2) copy.
                let keep = g
                    .files
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, f)| {
                        let t = f.modified.unwrap_or(SystemTime::UNIX_EPOCH);
                        if mode == 1 { t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default() } else { Duration::MAX - t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default() }
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                for fi in 0..g.files.len() {
                    if fi != keep {
                        tab.dups.marked.insert((gi, fi));
                    }
                }
            }
        }
        self.sync_tool_state(p);
    }

    pub fn dups_delete(&mut self, p: usize) {
        let tab = self.panes[p].tab();
        let paths: Vec<PathBuf> = tab.dups.marked.iter().filter_map(|&(g, f)| tab.dups.groups.get(g).and_then(|gr| gr.files.get(f)).map(|x| x.path.clone())).collect();
        if paths.is_empty() {
            return;
        }
        if paths.iter().any(|p| !cairn::fs::recycle::has_recycle_bin(p)) {
            let n = paths.len();
            self.ask_confirm(ConfirmAction::DeleteDupsPermanently(paths), "This drive has no Recycle Bin", &format!("Delete {n} duplicate files permanently?"), "This cannot be undone. One copy of each file is kept.", "Delete permanently", true);
            return;
        }
        self.submit_job(JobSpec::new(JobKind::Recycle, paths, None, ConflictPolicy::Skip));
    }

    /// Removes files that no longer exist from duplicate groups after a job.
    pub fn after_dups_job(&mut self, r: &JobReport) {
        if !matches!(r.spec.kind, JobKind::Recycle | JobKind::Delete) {
            return;
        }
        for p in 0..2 {
            let mut changed = false;
            for t in self.panes[p].tabs.iter_mut() {
                if t.dups.groups.is_empty() {
                    continue;
                }
                let before: usize = t.dups.groups.iter().map(|g| g.files.len()).sum();
                for g in t.dups.groups.iter_mut() {
                    g.files.retain(|f| f.path.exists());
                }
                t.dups.groups.retain(|g| g.files.len() > 1);
                let after: usize = t.dups.groups.iter().map(|g| g.files.len()).sum();
                if before != after {
                    t.dups.marked.clear();
                    changed = true;
                }
            }
            if changed {
                self.sync_tool_state(p);
            }
        }
    }

    // ---- tool state → UI --------------------------------------------------------------

    pub fn sync_tool_state(&mut self, p: usize) {
        let ui = self.ui();
        let pd = ui.global::<PaneData>();
        let tab = self.panes[p].tab();
        match tab.location() {
            Location::Search(_) => {
                let s = tab.search.state.clone();
                if p == 0 { pd.set_left_search(s) } else { pd.set_right_search(s) }
            }
            Location::Storage(_) => {
                let st = build_storage_state(&tab.storage, &tab.filter);
                if p == 0 { pd.set_left_storage(st) } else { pd.set_right_storage(st) }
            }
            Location::Duplicates(_) => {
                let d = build_dup_state(&tab.dups, &tab.filter);
                if p == 0 { pd.set_left_dups(d) } else { pd.set_right_dups(d) }
            }
            _ => {}
        }
    }

    // ---- command runner --------------------------------------------------------------

    pub fn open_runner(&mut self) {
        let Some(dir) = self.pane().current_folder() else {
            self.error("Open a folder first.");
            return;
        };
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_runner_cwd(dir.to_string_lossy().to_string().into());
        d.set_runner_visible(true);
    }

    pub fn runner_run(&mut self, cmd: &str) {
        if cmd.trim().is_empty() || self.runner.is_some() {
            return;
        }
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        let cwd = PathBuf::from(d.get_runner_cwd().as_str());
        d.set_runner_command(cmd.into());
        d.set_runner_output(format!("> {cmd}\n").into());
        d.set_runner_running(true);
        #[cfg(windows)]
        let (shell_exe, shell_args) = ("cmd.exe", vec!["/D", "/C", cmd]);
        #[cfg(not(windows))]
        let (shell_exe, shell_args) = ("/bin/sh", vec!["-c", cmd]);
        let mut command = std::process::Command::new(shell_exe);
        command.args(shell_args).current_dir(&cwd).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                d.set_runner_running(false);
                d.set_runner_output(format!("Couldn't start the command: {e}").into());
                return;
            }
        };
        let out = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
            let out = out.clone();
            readers.push(std::thread::spawn(move || {
                let reader = BufReader::new(stream);
                for line in reader.split(b'\n').map_while(Result::ok) {
                    let text = String::from_utf8_lossy(&line).trim_end_matches('\r').to_string();
                    let mut o = out.lock().unwrap();
                    if o.len() < 400_000 {
                        o.push_str(&text);
                        o.push('\n');
                    }
                    let snapshot = o.clone();
                    drop(o);
                    post(move |app| {
                        if app.runner.is_some() {
                            app.ui().global::<Dialogs>().set_runner_output(format!("> {}\n{}", app.ui().global::<Dialogs>().get_runner_command(), snapshot).into());
                        }
                    });
                }
            }));
        }
        let child = Arc::new(Mutex::new(child));
        let waiter = child.clone();
        std::thread::spawn(move || {
            for r in readers {
                let _ = r.join();
            }
            let status = waiter.lock().unwrap().wait();
            let code = status.ok().and_then(|s| s.code());
            post(move |app| {
                app.runner = None;
                let ui = app.ui();
                let d = ui.global::<Dialogs>();
                d.set_runner_running(false);
                let mut o = d.get_runner_output().to_string();
                o.push_str(&format!("\n[exited with code {}]\n", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())));
                d.set_runner_output(o.into());
                let folder = PathBuf::from(d.get_runner_cwd().as_str());
                app.refresh_folders(&[folder]);
            });
        });
        self.runner = Some(Runner { child });
    }

    pub fn runner_stop(&mut self) {
        if let Some(r) = &self.runner {
            let _ = r.child.lock().unwrap().kill();
        }
    }

    pub fn runner_close(&mut self) {
        self.runner_stop();
        self.ui().global::<Dialogs>().set_runner_visible(false);
        self.request_list_focus();
    }

    // ---- settings --------------------------------------------------------------------

    pub fn setting_changed(&mut self, key: &str) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        match key {
            "theme" => {
                self.settings.theme = p.get_theme();
                self.db.set("theme", &self.settings.theme.to_string());
                self.apply_theme();
            }
            "compact" => {
                self.db.set_bool("compact", p.get_compact());
                self.apply_theme();
            }
            "system-icons" => {
                self.settings.system_icons = p.get_system_icons();
                self.db.set_bool("system-icons", self.settings.system_icons);
                self.reapply_view_options();
            }
            "toolbar-labels" => self.db.set_bool("toolbar-labels", p.get_toolbar_labels()),
            "gpu-rendering" => {
                self.db.set_bool("gpu-rendering", p.get_gpu_rendering());
                self.toast("Restart Cairn to switch renderers.", 0, None);
            }
            "toolbar" => {
                for (k, v) in [("tb-new", p.get_tb_new()), ("tb-clipboard", p.get_tb_clipboard()), ("tb-rename", p.get_tb_rename()), ("tb-delete", p.get_tb_delete()), ("tb-view", p.get_tb_view()), ("tb-terminal", p.get_tb_terminal()), ("tb-split", p.get_tb_split())] {
                    self.db.set_bool(k, v);
                }
            }
            "show-hidden" => {
                self.settings.show_hidden = p.get_show_hidden();
                self.db.set_bool(key, self.settings.show_hidden);
                self.reapply_view_options();
            }
            "show-extensions" => {
                self.settings.show_extensions = p.get_show_extensions();
                self.db.set_bool(key, self.settings.show_extensions);
                self.reapply_view_options();
            }
            "folders-first" => {
                self.settings.folders_first = p.get_folders_first();
                self.db.set_bool(key, self.settings.folders_first);
                self.reapply_view_options();
            }
            "confirm-recycle" => {
                self.settings.confirm_recycle = p.get_confirm_recycle();
                self.db.set_bool(key, self.settings.confirm_recycle);
            }
            "conflict-policy" => {
                self.settings.conflict_policy = p.get_conflict_policy();
                self.db.set(key, &self.settings.conflict_policy.to_string());
            }
            "default-view" => {
                self.settings.default_look.view = p.get_default_view();
                self.db.set(key, &self.settings.default_look.view.to_string());
            }
            "git-status" => {
                self.settings.git_status = p.get_git_status();
                self.db.set_bool(key, self.settings.git_status);
                for i in 0..2 {
                    self.start_git(i);
                    if !self.settings.git_status {
                        self.panes[i].git_branch.clear();
                        self.panes[i].model.update_entries(&[cairn::fs::columns::Col::Git], |e| std::mem::take(&mut e.git) != 0);
                        self.sync_pane(i);
                    }
                }
            }
            "deep-filter" => self.set_deep(self.active, p.get_deep_filter()),
            "index-live" => {
                self.db.set_bool(key, p.get_index_live());
                self.start_live_index();
                self.refresh_index_rows();
            }
            "restore-session" => {
                self.settings.restore_session = p.get_restore_session();
                self.db.set_bool(key, self.settings.restore_session);
            }
            "terminal" => {
                self.settings.terminal = p.get_terminal();
                self.db.set(key, &self.settings.terminal.to_string());
            }
            "terminal-custom" => {
                self.settings.terminal_custom = p.get_terminal_custom().to_string();
                self.db.set(key, &self.settings.terminal_custom);
            }
            "previews-enabled" => {
                self.settings.previews = p.get_previews_enabled();
                self.db.set_bool(key, self.settings.previews);
                self.schedule_preview();
            }
            "auto-folder-sizes" => {
                self.settings.auto_sizes = p.get_auto_folder_sizes();
                self.db.set_bool(key, self.settings.auto_sizes);
                if self.settings.auto_sizes {
                    let a = self.active;
                    self.start_folder_sizes(a);
                }
            }
            "preview-limit-mb" => {
                self.settings.preview_limit_mb = p.get_preview_limit_mb();
                self.db.set(key, &self.settings.preview_limit_mb.to_string());
            }
            "search-threads" => {
                self.settings.search_threads = p.get_search_threads();
                self.db.set(key, &self.settings.search_threads.to_string());
            }
            "content-limit-mb" => {
                self.settings.content_limit_mb = p.get_content_limit_mb();
                self.db.set(key, &self.settings.content_limit_mb.to_string());
            }
            _ => self.personal_setting_changed(key),
        }
    }

    pub fn refresh_shortcut_rows(&mut self) {
        let mut counts: std::collections::HashMap<String, Vec<&'static str>> = std::collections::HashMap::new();
        for c in super::commands::COMMANDS {
            let chord = self.shortcuts.get(c.id).cloned().unwrap_or_default();
            if !chord.is_empty() {
                counts.entry(chord).or_default().push(c.title);
            }
        }
        let rows: Vec<ShortcutRow> = super::commands::COMMANDS
            .iter()
            .map(|c| {
                let chord = self.shortcuts.get(c.id).cloned().unwrap_or_default();
                let conflict = counts.get(&chord).map(|v| v.iter().filter(|t| **t != c.title).copied().collect::<Vec<_>>().join(", ")).unwrap_or_default();
                ShortcutRow { id: c.id.into(), title: c.title.into(), is_default: chord == c.chord, chord: chord.into(), conflict: conflict.into() }
            })
            .collect();
        self.ui().global::<Prefs>().set_shortcuts(vec_model(rows));
    }

    pub fn shortcut_record(&mut self, index: usize, chord: &str) {
        let Some(c) = super::commands::COMMANDS.get(index) else { return };
        self.db.set_shortcut(c.id, chord);
        self.shortcuts.insert(c.id, chord.to_string());
        self.ui().global::<Prefs>().set_recording_index(-1);
        self.refresh_shortcut_rows();
    }

    pub fn shortcut_reset(&mut self, index: usize) {
        let Some(c) = super::commands::COMMANDS.get(index) else { return };
        self.db.reset_shortcut(c.id);
        self.shortcuts.insert(c.id, c.chord.to_string());
        self.refresh_shortcut_rows();
    }

    // ---- index -----------------------------------------------------------------------

    pub fn refresh_index_rows(&mut self) {
        let roots = self.db.index_roots();
        let built = index::roots(&self.data_dir.join("index.db"));
        let status = if self.index_running {
            "Building the index…".to_string()
        } else if roots.is_empty() {
            "Not used.".to_string()
        } else {
            let total: u64 = built.iter().map(|(_, _, n)| n).sum();
            let when = built.iter().filter_map(|(_, t, _)| *t).max();
            let live = if self.index_watch.is_some() { "kept up to date while Cairn runs" } else { "updated when you rebuild it" };
            match when {
                Some(t) => format!("{} items with sizes and dates · {live} · current as of {}", format_count(total), cairn::util::format_relative(t, SystemTime::now())),
                None => "Not built yet — select Rebuild index.".to_string(),
            }
        };
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        p.set_index_roots(vec_model(roots.iter().map(|r| SharedString::from(r.to_string_lossy().to_string())).collect()));
        p.set_index_status(status.into());
        p.set_index_live(self.db.get_bool("index-live", true));
    }

    pub fn index_add(&mut self) {
        use super::picker::{Ask, Want};
        self.pick(Ask::new(Want::Folder, "Which folder should be in the index?", "Add to the index"), |a, v| {
            for folder in v {
                a.db.add_index_root(&folder);
                a.build_index(vec![folder]);
            }
        });
    }

    pub fn index_remove(&mut self, i: usize) {
        if let Some(root) = self.db.index_roots().get(i).cloned() {
            self.db.remove_index_root(&root);
            let db = self.data_dir.join("index.db");
            let _ = index::remove_root(&db, &root);
            self.refresh_index_rows();
            self.start_live_index();
        }
    }

    /// Indexes the whole drive of the open folder. No administrator rights
    /// are needed; folders that can't be opened are left out.
    pub fn index_drive(&mut self) {
        let folder = self.pane().current_folder().or_else(|| shell::known_folder(shell::KnownFolder::Home)).unwrap_or_default();
        let root = cairn::fs::paths::drive_root(&folder).unwrap_or_else(|| PathBuf::from("/"));
        if !root.is_dir() {
            return self.error("Open a folder on a local drive first.");
        }
        self.db.add_index_root(&root);
        self.build_index(vec![root]);
    }

    pub fn index_rebuild(&mut self) {
        let roots = self.db.index_roots();
        self.build_index(roots);
    }

    fn build_index(&mut self, roots: Vec<PathBuf>) {
        if self.index_running || roots.is_empty() {
            return self.refresh_index_rows();
        }
        self.index_watch = None;
        self.index_running = true;
        self.refresh_index_rows();
        let db = self.data_dir.join("index.db");
        let job = self.begin_side_job(&format!("Indexing {}", if roots.len() == 1 { format!("\"{}\"", display_name(&roots[0])) } else { format!("{} places", roots.len()) }), 0);
        std::thread::spawn(move || {
            let (mut total, mut errors) = (0u64, Vec::new());
            let (id, cancel) = (job.id, job.cancel.clone());
            for r in roots {
                let before = total;
                let shown = |n: u64| {
                    let text = format!("{} items so far", format_count(before + n));
                    post(move |app| {
                        if let Some(j) = app.job_views.iter_mut().find(|j| j.progress.id == id && !j.progress.state.is_finished()) {
                            j.progress.current = text;
                            app.refresh_jobs_ui();
                        }
                    });
                };
                match index::rebuild(&db, &r, &cancel, &shown) {
                    Ok(n) => total += n,
                    Err(e) => errors.push(e),
                }
            }
            post(move |app| {
                use cairn::fs::jobs::JobState;
                app.index_running = false;
                match errors.first().map(String::as_str) {
                    None => {
                        let text = format!("The index is ready: {} items", format_count(total));
                        app.end_side_job(id, JobState::Done, &text);
                        app.toast(text, 1, None);
                    }
                    Some("Cancelled") => app.end_side_job(id, JobState::Cancelled, "Indexing was cancelled"),
                    Some(e) => {
                        app.end_side_job(id, JobState::Failed, "The index couldn't be built");
                        app.error(format!("The index couldn't be built: {e}"));
                    }
                }
                app.start_live_index();
                app.refresh_index_rows();
            });
        });
    }
}

pub struct Runner {
    child: Arc<Mutex<std::process::Child>>,
}

pub fn base_meta(e: &Entry, extra: &[(String, String)]) -> Vec<MetaRow> {
    let mut rows: Vec<MetaRow> = Vec::new();
    if cairn::fs::entry::cloud_state(e.attrs) == 2 {
        rows.push(MetaRow { key: "Availability".into(), value: "Always kept on this device".into() });
    }
    for (k, v) in extra {
        // Windows and Cairn can both report the same detail; show it once.
        if !rows.iter().any(|r| r.key.as_str() == k.as_str()) {
            rows.push(MetaRow { key: k.as_str().into(), value: v.as_str().into() });
        }
    }
    rows.push(MetaRow { key: "Modified".into(), value: format_datetime(e.modified).into() });
    rows.push(MetaRow { key: "Created".into(), value: format_datetime(e.created).into() });
    rows.push(MetaRow { key: "Location".into(), value: e.display_folder.clone().unwrap_or_else(|| e.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()).into() });
    rows
}

/// Free space, asked at most every 10 s per drive (the storage view is
/// rebuilt many times a second while scanning).
fn cached_disk_space(root: &Path) -> Option<(u64, u64)> {
    thread_local! {
        static CACHE: RefCell<Vec<(PathBuf, Instant, Option<(u64, u64)>)>> = const { RefCell::new(Vec::new()) };
    }
    let key = cairn::fs::paths::drive_root(root).unwrap_or_else(|| root.to_path_buf());
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((_, at, v)) = c.iter().find(|(k, _, _)| *k == key) {
            if at.elapsed() < Duration::from_secs(10) {
                return *v;
            }
        }
        let v = cairn::platform::shell::disk_space(root);
        c.retain(|(k, _, _)| *k != key);
        c.push((key, Instant::now(), v));
        v
    })
}

fn build_storage_state(s: &super::state::StorageData, filter: &str) -> StorageState {
    let mut st = StorageState {
        root: s.root.as_str().into(),
        running: s.running,
        progress: s.progress.as_str().into(),
        side_tab: s.side_tab,
        view: s.view,
        drive_usage: -1.0,
        ..Default::default()
    };
    if let Some((free, total)) = cached_disk_space(Path::new(&s.root)) {
        st.drive_text = format!("Drive: {} free of {}", format_size(free), format_size(total)).into();
        st.drive_usage = if total > 0 { 1.0 - free as f32 / total as f32 } else { -1.0 };
    }
    let Some(tree) = &s.tree else { return st };
    let cur = s.current.min(tree.nodes.len().saturating_sub(1));
    let node = &tree.nodes[cur];
    st.has_data = true;
    st.total = format_size(node.size).into();
    st.summary = format!(
        "{} · {} files in {} folders · scanned in {}{}{}",
        format_size(tree.nodes[0].size),
        format_count(tree.nodes[0].file_count),
        format_count(tree.nodes[0].dir_count),
        format_duration(tree.elapsed),
        if tree.denied_folders > 0 { format!(" · {} folders couldn't be read", format_count(tree.denied_folders)) } else { String::new() },
        if tree.cancelled { " · stopped early" } else { "" }
    )
    .into();
    // Breadcrumbs from the scan root to the current folder.
    let mut chain = vec![cur];
    while let Some(parent) = tree.nodes[*chain.last().unwrap()].parent {
        chain.push(parent);
    }
    chain.reverse();
    st.crumbs = vec_model(chain.iter().map(|&i| Crumb { label: tree.nodes[i].name.as_str().into(), path: tree.nodes[i].path.to_string_lossy().to_string().into(), tail_width: 0.0 }).collect());
    // Treemap of the current folder's children.
    let mut rows = tree.children_rows(cur);
    rows.truncate(150);
    let sizes: Vec<f64> = rows.iter().map(|r| r.1 as f64).collect();
    let (w, h) = (s.tile_size.0.max(100.0) as f64, s.tile_size.1.max(100.0) as f64);
    let rects = treemap::squarify(&sizes, w, h);
    st.tiles = vec_model(
        rows.iter()
            .zip(rects)
            .filter(|(_, r)| r.w > 0.0 && r.h > 0.0)
            .map(|(row, r)| TreeTile {
                x: r.x as f32,
                y: r.y as f32,
                w: r.w as f32,
                h: r.h as f32,
                label: row.0.as_str().into(),
                size: format_size(row.1).into(),
                category: row.2.as_i32(),
                is_dir: row.3,
                index: if row.4 == usize::MAX { -1 } else { row.4 as i32 },
            })
            .collect(),
    );
    let base = node.size.max(1) as f32;
    // The Sort menu and the filter box apply to the lists.
    let needle = filter.trim().to_lowercase();
    let hit = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
    let mut folders: Vec<usize> = tree.largest_folders(cur, if needle.is_empty() { 60 } else { 5000 }).into_iter().filter(|&i| hit(&tree.nodes[i].name)).collect();
    match s.sort {
        1 => folders.sort_by(|&a, &b| cairn::util::natural_cmp(&tree.nodes[a].name, &tree.nodes[b].name)),
        2 => folders.sort_by_key(|&i| tree.nodes[i].file_count),
        _ => folders.sort_by_key(|&i| tree.nodes[i].size),
    }
    if !s.asc {
        folders.reverse();
    }
    folders.truncate(200);
    st.folders = vec_model(
        folders
            .into_iter()
            .map(|i| {
                let n = &tree.nodes[i];
                SizeRow {
                    name: n.name.as_str().into(),
                    path: n.path.to_string_lossy().to_string().into(),
                    size: format_size(n.size).into(),
                    share: n.size as f32 / base,
                    detail: format!("{} · {} files", n.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(), format_count(n.file_count)).into(),
                    category: 0,
                    is_dir: true,
                }
            })
            .collect(),
    );
    let mut files: Vec<&(PathBuf, u64, Category)> = tree.largest_files.iter().filter(|(p, _, _)| cairn::fs::paths::is_within(p, &node.path) && hit(&display_name(p))).take(200).collect();
    match s.sort {
        1 => files.sort_by(|a, b| cairn::util::natural_cmp(&display_name(&a.0), &display_name(&b.0))),
        _ => files.sort_by_key(|f| f.1),
    }
    if !s.asc {
        files.reverse();
    }
    st.files = vec_model(
        files
            .into_iter()
            .map(|(p, size, cat)| SizeRow {
                name: display_name(p).into(),
                path: p.to_string_lossy().to_string().into(),
                size: format_size(*size).into(),
                share: *size as f32 / base,
                detail: p.parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default().into(),
                category: cat.as_i32(),
                is_dir: false,
            })
            .collect(),
    );
    let total_root = tree.nodes[0].size.max(1) as f32;
    let mut types: Vec<(&Category, &(u64, u64))> = tree.by_type.iter().collect();
    types.retain(|t| hit(t.0.label()));
    types.sort_by(|a, b| {
        let o = match s.sort {
            1 => a.0.label().cmp(b.0.label()),
            2 => a.1.1.cmp(&b.1.1),
            _ => a.1.0.cmp(&b.1.0),
        };
        if s.asc { o } else { o.reverse() }
    });
    st.types = vec_model(
        types
            .into_iter()
            .map(|(cat, (bytes, count))| SizeRow {
                name: cat.label().into(),
                path: SharedString::default(),
                size: format_size(*bytes).into(),
                share: *bytes as f32 / total_root,
                detail: format!("{} files · {:.1}% of the scan", format_count(*count), *bytes as f32 / total_root * 100.0).into(),
                category: cat.as_i32(),
                is_dir: false,
            })
            .collect(),
    );
    st
}

fn build_dup_state(d: &super::state::DupsData, filter: &str) -> DupState {
    let needle = filter.trim().to_lowercase();
    let marked_size: u64 = d.marked.iter().filter_map(|&(g, _)| d.groups.get(g).map(|gr| gr.size)).sum();
    let groups: Vec<DupGroup> = d
        .groups
        .iter()
        .enumerate()
        .filter(|(_, g)| needle.is_empty() || g.files.iter().any(|f| f.path.to_string_lossy().to_lowercase().contains(&needle)))
        .take(300)
        .map(|(gi, g)| DupGroup {
            index: gi as i32,
            size: format_size(g.size).into(),
            count: g.files.len() as i32,
            wasted: format_size(g.wasted()).into(),
            files: vec_model(
                g.files
                    .iter()
                    .enumerate()
                    .map(|(fi, f)| DupFile {
                        path: f.path.to_string_lossy().to_string().into(),
                        name: display_name(&f.path).into(),
                        folder: f.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into(),
                        modified: format_datetime(f.modified).into(),
                        marked: d.marked.contains(&(gi, fi)),
                    })
                    .collect(),
            ),
        })
        .collect();
    let mut status = d.status.clone();
    if d.groups.len() > 300 {
        status.push_str(&format!(" · showing the first 300 of {}", format_count(d.groups.len() as u64)));
    }
    DupState {
        root: d.root.as_str().into(),
        running: d.running,
        status: status.into(),
        groups: vec_model(groups),
        marked_count: d.marked.len() as i32,
        marked_size: format_size(marked_size).into(),
        has_data: d.has_data,
        compact: d.compact,
    }
}

// ---- saved searches ------------------------------------------------------------

/// A search as one line per setting.
pub fn encode_search(s: &SearchState, root: &Path) -> String {
    format!(
        "folder={}\nquery={}\ncontent={}\nwhere={}\ntype={}\nsize={}\ndate={}\nregex={}\ncase={}\nhidden={}",
        root.display(),
        s.query.replace('\n', " "),
        s.content.replace('\n', " "),
        s.scope_index,
        s.type_filter,
        s.size_filter,
        s.date_filter,
        s.use_regex as u8,
        s.case_sensitive as u8,
        s.include_hidden as u8
    )
}

pub fn decode_search(data: &str) -> (SearchState, PathBuf) {
    let get = |k: &str| data.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap_or("");
    let n = |k: &str| get(k).parse::<i32>().unwrap_or(0);
    let s = SearchState {
        query: get("query").into(),
        content: get("content").into(),
        scope_index: n("where"),
        type_filter: n("type"),
        size_filter: n("size"),
        date_filter: n("date"),
        use_regex: n("regex") != 0,
        case_sensitive: n("case") != 0,
        include_hidden: n("hidden") != 0,
        ..Default::default()
    };
    (s, PathBuf::from(get("folder")))
}

/// "report ext:pdf in Documents", for tooltips.
pub fn describe_search(data: &str) -> String {
    let (s, root) = decode_search(data);
    let mut what = s.query.to_string();
    if !s.content.is_empty() {
        what.push_str(&format!(" containing \"{}\"", s.content));
    }
    let place = if s.scope_index == 1 { "the index".to_string() } else { display_name(&root) };
    format!("{} in {place}", if what.trim().is_empty() { "Everything that fits the filters" } else { what.trim() })
}

/// The project folder this program was built in, found from where the program
/// is: a path fixed at build time would reveal the builder's folder names.
fn project_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let found = exe.ancestors().find(|d| d.join("samples").is_dir() && d.join("Cargo.toml").is_file()).map(Path::to_path_buf);
    found.or_else(|| std::env::current_dir().ok()).unwrap_or_default()
}

/// The sample files for tests and screenshots: in the project folder, or in
/// `CAIRN_SAMPLES` for a program that was copied elsewhere.
pub fn samples_dir() -> PathBuf {
    std::env::var_os("CAIRN_SAMPLES").map(PathBuf::from).unwrap_or_else(|| project_dir().join("samples"))
}

/// `--snapshot <screen> [file.png]`: opens a screen, waits for it to settle,
/// saves a PNG of the window and exits. Used to check screens visually.
pub fn schedule_snapshot(ui: &AppWindow, spec: String) {
    let mut parts = spec.splitn(2, '=');
    let screen = parts.next().unwrap_or("home").to_string();
    let out = parts.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("snapshot-{screen}.png")));
    let samples = samples_dir();
    let project = project_dir();
    super::with_app(move |app| {
        let p = 0;
        match screen.as_str() {
            "folder" => app.navigate_to(p, Location::Folder(project.clone())),
            "grid" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.set_view(p, 2);
            }
            "split" => {
                app.navigate_to(p, Location::Folder(project.clone()));
                app.toggle_split();
                app.navigate_to(1, Location::Folder(samples.clone()));
            }
            "preview" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.ui().global::<LayoutData>().set_preview_visible(true);
                app.panes[p].pending_select = vec![samples.join("hello.rs")];
            }
            sc if sc.starts_with("preview:") || sc.starts_with("zoom:") => {
                let file = sc.split_once(':').map(|x| x.1).unwrap_or("");
                // A bare name is in samples/; an absolute path (after "|") anywhere.
                let target = match file.strip_prefix('|') { Some(abs) => PathBuf::from(abs), None => samples.join(file) };
                let folder = target.parent().map(Path::to_path_buf).unwrap_or_else(|| samples.clone());
                app.navigate_to(p, Location::Folder(folder));
                app.ui().global::<LayoutData>().set_preview_visible(true);
                app.panes[p].pending_select = vec![target];
            }
            "recycle" => app.navigate_to(p, Location::RecycleBin),
            "picker" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.pick(super::picker::Ask::new(super::picker::Want::Files, "Open", "Open").types(&[("All files", &[]), ("Pictures", &["png", "jpg"])]), |_, _| {});
            }
            "saver" => app.pick(super::picker::Ask::new(super::picker::Want::Save, "Save as", "Save").types(&[("Text document", &["txt"]), ("Markdown", &["md"])]).dir(Some(samples.clone())).name("notes.txt"), |_, _| {}),
            "newfile" | "props" | "quick" | "tidy" | "pack" | "note" | "tags" | "columns" | "grouped" | "deep" | "shelf" | "view-menu" | "sort-menu" | "new-menu" => app.navigate_to(p, Location::Folder(samples.clone())),
            "compare" => {
                app.navigate_to(p, Location::Folder(project.join("src")));
                app.toggle_split();
                app.navigate_to(1, Location::Folder(project.join("ui")));
            }
            "address" => app.navigate_to(p, Location::Home),
            "home-list" => {
                app.navigate_to(p, Location::Home);
                app.ui().global::<HomeData>().set_view(1);
            }
            "settings-find" => {
                app.navigate_to(p, Location::Settings);
                app.filter_changed(p, "hidden");
            }
            sc if sc.starts_with("find:") => {
                // find:<file>:<words>
                let mut parts = sc.splitn(3, ':').skip(1);
                let file = parts.next().unwrap_or("").to_string();
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.ui().global::<LayoutData>().set_preview_visible(true);
                app.panes[p].pending_select = vec![samples.join(file)];
            }
            sc if sc.starts_with("shell:") => {
                // shell:<profile id>[+<profile id>…]
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.ui().global::<TermData>().set_panel_height(330.0);
                for id in sc[6..].split('+') {
                    if let Some(pr) = app.term_profiles().into_iter().find(|x| x.id == id) {
                        app.term_open(pr, samples.clone());
                    }
                }
            }
            sc if sc.starts_with("grid:|") => {
                app.navigate_to(p, Location::Folder(PathBuf::from(&sc[6..])));
                app.set_view(p, 2);
            }
            "personalize" => app.navigate_to(p, Location::Settings),
            "layout" | "terminal-settings" | "shortcuts" => {
                app.ui().global::<Prefs>().set_section(match screen.as_str() { "layout" => 7, "shortcuts" => 2, _ => 4 });
                app.navigate_to(p, Location::Settings);
            }
            "terminal" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.toggle_terminal();
            }
            "archive" => app.navigate_to(p, Location::Archive(samples.join("bundle.zip"), "src/".into())),
            "narrow-ops" => {
                app.ui().window().set_size(slint::LogicalSize::new(720.0, 560.0));
                app.navigate_to(p, Location::Home);
                app.ui().global::<OpsData>().set_drawer_open(true);
            }
            "narrow" => {
                app.ui().window().set_size(slint::LogicalSize::new(720.0, 560.0));
                app.navigate_to(p, Location::Folder(project.clone()));
            }
            "preview-pdf" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
                app.ui().global::<LayoutData>().set_preview_visible(true);
                app.panes[p].pending_select = vec![samples.join("sample.pdf")];
            }
            "search" => {
                app.navigate_to(p, Location::Search(project.clone()));
                let st = SearchState { query: "ext:rs".into(), ..Default::default() };
                app.search_run(p, st);
            }
            "storage" => {
                app.navigate_to(p, Location::Storage(project.join("src")));
                app.storage_scan(p, &project.join("src").to_string_lossy());
            }
            "duplicates" => {
                app.navigate_to(p, Location::Duplicates(samples.clone()));
            }
            "settings" => app.navigate_to(p, Location::Settings),
            "keyboard" => {
                app.navigate_to(p, Location::Settings);
                app.ui().global::<Prefs>().set_section(2);
            }
            "palette" => app.open_palette(),
            "operations" => {
                app.ui().global::<OpsData>().set_drawer_open(true);
                app.ui().global::<OpsData>().set_drawer_tab(1);
            }
            "rename" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
            }
            "menu" => {
                app.navigate_to(p, Location::Folder(samples.clone()));
            }
            _ => app.navigate_to(p, Location::Home),
        }
        if let Some(w) = std::env::var("CAIRN_PREVIEW_WIDTH").ok().and_then(|w| w.parse().ok()) {
            app.ui().global::<LayoutData>().set_preview_width(w);
        }
        if let Ok(t) = std::env::var("CAIRN_SNAPSHOT_THEME") {
            app.choose_theme(&t);
        }
        if screen.ends_with("-light") || std::env::var("CAIRN_SNAPSHOT_LIGHT").is_ok() {
            app.settings.theme = 1;
            app.apply_theme();
        }
    });
    let weak = ui.as_weak();
    let stage2 = ui.as_weak();
    let screen2 = spec.split('=').next().unwrap_or("").to_string();
    let second: u64 = std::env::var("CAIRN_SNAPSHOT_WAIT").ok().and_then(|w| w.parse::<u64>().ok()).unwrap_or(0) / 2;
    // Some screens need a second step once the folder has loaded.
    slint::Timer::single_shot(Duration::from_millis(1200 + second), move || {
        let _ = stage2;
        super::with_app(move |app| match screen2.as_str() {
            "rename" => {
                app.pane().model.select_all();
                app.open_batch_rename();
                let ui = app.ui();
                ui.global::<Dialogs>().set_rename_template("sample-{n:2}".into());
                app.rename_dialog_changed();
            }
            "menu" => {
                app.pane().model.select_row(0, false, false);
                app.row_context(0, 0, 420.0, 220.0);
            }
            "terminal" => {
                for k in "Get-ChildItem *.md | Select-Object Name, Length".chars() {
                    app.term_key(&k.to_string(), false, false, false);
                }
                app.term_key("\n", false, false, false);
            }
            "shells-menu" => app.term_menu(420.0, 300.0),
            "newfile" => app.open_new_file(None),
            "props" => {
                app.pane().model.select_row(2, false, false);
                app.show_properties();
            }
            "quick" => {
                let row = app.pane().model.row_of_path(&samples_dir().join("report.docx")).unwrap_or(0);
                app.pane().model.select_row(row, false, false);
                app.quick_look();
            }
            "tidy" | "compare" => {
                app.run_command(&screen2);
            }
            "note" => app.run_command("folder-note"),
            "pack" => {
                app.pane().model.select_all();
                app.run_command("compress");
            }
            "columns" => app.column_menu(0, 3, 700.0, 170.0),
            "grouped" => app.set_group(0, Some(cairn::fs::columns::Col::Type)),
            "deep" => app.filter_changed(0, "main"),
            "shelf" => {
                app.pane().model.select_all();
                app.run_command("shelf-add");
            }
            "view-menu" => app.open_toolbar_menu("view", 600.0, 60.0),
            "sort-menu" => app.open_toolbar_menu("sort", 520.0, 60.0),
            "new-menu" => app.open_toolbar_menu("new", 260.0, 60.0),
            "address" => app.run_command("address"),
            sc if sc.starts_with("find:") => {
                let q = sc.splitn(3, ':').nth(2).unwrap_or("").to_string();
                app.ui().global::<PreviewData>().set_find_open(true);
                app.preview_find(&q);
            }
            sc if sc.starts_with("shell:") => {
                let cmd = std::env::var("CAIRN_SNAPSHOT_TYPE").unwrap_or_else(|_| "ls -la --color".into());
                for k in cmd.chars() {
                    app.term_key(&k.to_string(), false, false, false);
                }
                app.term_key("\n", false, false, false);
            }
            sc if sc.starts_with("zoom:") => {
                let ui = app.ui();
                let pd = ui.global::<PreviewData>();
                pd.set_zoom(2.0);
                pd.set_text_zoom(1.6);
                app.preview_zoom_changed(0.0);
            }
            _ => {}
        });
    });
    // Slow starters (WSL, Cloud Shell) can ask for more time.
    let extra: u64 = std::env::var("CAIRN_SNAPSHOT_WAIT").ok().and_then(|w| w.parse().ok()).unwrap_or(0);
    slint::Timer::single_shot(Duration::from_millis(2600 + extra), move || {
        if let Some(ui) = weak.upgrade() {
            match ui.window().take_snapshot() {
                Ok(buf) => {
                    let img = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec());
                    match img.map(|i| i.save(&out)) {
                        Some(Ok(())) => println!("snapshot saved: {}", out.display()),
                        Some(Err(e)) => eprintln!("snapshot failed: {e}"),
                        None => eprintln!("snapshot failed: bad buffer"),
                    }
                }
                Err(e) => eprintln!("snapshot failed: {e}"),
            }
        }
        let _ = slint::quit_event_loop();
    });
}

