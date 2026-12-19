//! Recycle Bin view, archive (ZIP) browsing and lasso selection.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use slint::ComponentHandle;

use cairn::fs::entry::{classify, display_name, Category, Entry};
use cairn::fs::recycle::{self, RecycledItem};
use cairn::fs::zip;
use cairn::util::{format_count, format_size};

use super::state::Location;
use super::{post, App, ConfirmAction};
use crate::*;

/// Temporary folder for files opened or previewed from inside archives.
pub fn archive_temp_dir() -> PathBuf {
    std::env::temp_dir().join("Cairn").join("archive")
}

fn recycle_entry(item: &RecycledItem) -> Entry {
    let name = display_name(&item.original);
    let md = std::fs::symlink_metadata(&item.data_file).ok();
    let is_dir = md.as_ref().is_some_and(|m| m.is_dir());
    Entry {
        category: if is_dir { Category::Folder } else { classify(&name) },
        name,
        path: item.data_file.clone(),
        is_dir,
        size: if is_dir { 0 } else { md.as_ref().map(|m| m.len()).unwrap_or(item.size) },
        modified: Some(item.deleted),
        created: md.as_ref().and_then(|m| m.created().ok()),
        attrs: 0,
        dir_size: if is_dir { Some(item.size) } else { None },
        snippet: String::new(),
        display_folder: Some(item.original.parent().map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or_default()),
    }
}

impl App {
    // ---- Recycle Bin --------------------------------------------------------------

    pub fn load_recycle(&mut self, p: usize) {
        self.panes[p].loading = true;
        std::thread::spawn(move || {
            let items = recycle::list_all();
            post(move |app| {
                if !matches!(app.panes[p].tab().location(), Location::RecycleBin) {
                    return;
                }
                let entries: Vec<Entry> = items.iter().map(recycle_entry).collect();
                app.set_recycle_summary(&items);
                let pane = &mut app.panes[p];
                pane.tab_mut().recycle = items;
                pane.model.set_entries(entries, &[]);
                pane.loading = false;
                pane.message = if pane.model.total_entries() == 0 { "The Recycle Bin is empty".into() } else { String::new() };
                app.sync_pane(p);
            });
        });
    }

    pub fn set_recycle_summary(&mut self, items: &[RecycledItem]) {
        let ui = self.ui();
        let h = ui.global::<HomeData>();
        h.set_recycle_count(items.len() as i32);
        h.set_recycle_size(format_size(items.iter().map(|i| i.size).sum()).into());
    }

    /// Recounts the Recycle Bin in the background (sidebar badge).
    pub fn refresh_recycle_summary(&self) {
        std::thread::spawn(|| {
            let items = recycle::list_all();
            post(move |app| {
                app.set_recycle_summary(&items);
                for p in 0..2 {
                    if matches!(app.panes[p].tab().location(), Location::RecycleBin) && app.panes[p].tab().recycle.len() != items.len() {
                        app.load_recycle(p);
                    }
                }
            });
        });
    }

    fn selected_recycled(&self) -> Vec<RecycledItem> {
        let pane = self.pane();
        let paths = pane.model.selected_paths();
        pane.tab().recycle.iter().filter(|i| paths.iter().any(|p| p == &i.data_file)).cloned().collect()
    }

    pub fn recycle_restore(&mut self) {
        let items = self.selected_recycled();
        if items.is_empty() {
            self.toast("Select the items to restore.", 0, None);
            return;
        }
        let mut restored = Vec::new();
        let mut errors = Vec::new();
        for i in &items {
            match recycle::restore_item(i) {
                Ok(to) => restored.push(to),
                Err(e) => errors.push(e),
            }
        }
        let folders: Vec<PathBuf> = restored.iter().filter_map(|r| r.parent().map(Path::to_path_buf)).collect();
        self.refresh_folders(&folders);
        let p = self.active;
        self.load_recycle(p);
        if errors.is_empty() {
            let text = if restored.len() == 1 { format!("Restored to {}", restored[0].display()) } else { format!("Restored {} items to their original folders", restored.len()) };
            self.toast(text, 1, None);
        } else {
            self.error(errors[0].clone());
        }
        self.refresh_recycle_summary();
    }

    pub fn recycle_delete(&mut self) {
        let items = self.selected_recycled();
        if items.is_empty() {
            return;
        }
        let n = items.len();
        let what = if n == 1 { format!("\"{}\"", display_name(&items[0].original)) } else { format!("these {} items", format_count(n as u64)) };
        self.ask_confirm(ConfirmAction::RecyclePurge(items), "Delete permanently?", &format!("Delete {what} from the Recycle Bin permanently?"), "This cannot be undone.", "Delete permanently", true);
    }

    pub fn recycle_empty(&mut self) {
        let ui = self.ui();
        let n = ui.global::<HomeData>().get_recycle_count();
        let size = ui.global::<HomeData>().get_recycle_size();
        self.ask_confirm(ConfirmAction::RecycleEmpty, "Empty the Recycle Bin?", &format!("Permanently delete all {n} items ({size}) in the Recycle Bin?"), "This cannot be undone.", "Empty Recycle Bin", true);
    }

    pub fn recycle_purge_confirmed(&mut self, items: Vec<RecycledItem>) {
        std::thread::spawn(move || {
            let errors: Vec<String> = items.iter().filter_map(|i| recycle::delete_item(i).err()).collect();
            post(move |app| {
                let p = app.active;
                app.load_recycle(p);
                app.refresh_recycle_summary();
                if errors.is_empty() { app.toast("Deleted permanently", 1, None) } else { app.error(errors[0].clone()) }
            });
        });
    }

    pub fn recycle_empty_confirmed(&mut self) {
        std::thread::spawn(|| {
            cairn::platform::thumbs::com_init(true);
            let r = recycle::empty_all();
            post(move |app| {
                for p in 0..2 {
                    if matches!(app.panes[p].tab().location(), Location::RecycleBin) {
                        app.load_recycle(p);
                    }
                }
                app.refresh_recycle_summary();
                match r {
                    Ok(()) => app.toast("The Recycle Bin is empty", 1, None),
                    Err(e) => app.error(format!("Couldn't empty the Recycle Bin: {e}")),
                }
            });
        });
    }

    // ---- archives -------------------------------------------------------------------

    pub fn load_archive(&mut self, p: usize) {
        let Some((zip_path, inner)) = self.panes[p].tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return };
        let cached = self.panes[p].tab().archive.clone();
        self.panes[p].loading = true;
        std::thread::spawn(move || {
            let entries = match cached {
                Some(c) => Ok(c),
                None => zip::list(&zip_path).map(Arc::new),
            };
            post(move |app| {
                let pane = &mut app.panes[p];
                if pane.tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) != Some((zip_path.clone(), inner.clone())) {
                    return;
                }
                pane.loading = false;
                match entries {
                    Ok(list) => {
                        let rows: Vec<Entry> = zip::children(&list, &inner)
                            .into_iter()
                            .map(|(name, is_dir, size, modified, _)| {
                                let path = super::nav::archive_virtual_path(&zip_path, &format!("{inner}{name}"));
                                Entry {
                                    category: if is_dir { Category::Folder } else { classify(&name) },
                                    name,
                                    path,
                                    is_dir,
                                    size: if is_dir { 0 } else { size },
                                    modified,
                                    created: None,
                                    attrs: 0,
                                    dir_size: if is_dir { Some(size) } else { None },
                                    snippet: String::new(),
                                    display_folder: None,
                                }
                            })
                            .collect();
                        pane.tab_mut().archive = Some(list);
                        pane.message = if rows.is_empty() { "This folder of the archive is empty".into() } else { String::new() };
                        let select = std::mem::take(&mut pane.pending_select);
                        pane.model.set_entries(rows, &select);
                    }
                    Err(e) => {
                        pane.message = e;
                        pane.message_is_error = true;
                    }
                }
                app.sync_pane(p);
            });
        });
    }

    /// The archive entry behind a virtual path shown in an Archive tab.
    pub fn archive_entry_for(&self, p: usize, path: &Path) -> Option<(PathBuf, zip::ZipEntry)> {
        let (zip_path, _) = self.panes[p].tab().archive_dir()?;
        let list = self.panes[p].tab().archive.clone()?;
        let rel = path.strip_prefix(zip_path).ok()?.to_string_lossy().replace('\\', "/");
        list.iter().find(|e| e.name == rel).map(|e| (zip_path.to_path_buf(), e.clone()))
    }

    /// Extracts one archive file to the temp folder and calls `then` with it.
    pub fn extract_for_use(&mut self, zip_path: PathBuf, entry: zip::ZipEntry, then: impl FnOnce(&mut App, PathBuf) + Send + 'static) {
        if entry.size > 2 * 1024 * 1024 * 1024 {
            self.error("This file is too large to open from inside the archive — extract it first.");
            return;
        }
        std::thread::spawn(move || {
            let name = entry.name.rsplit('/').next().unwrap_or("file").to_string();
            let dir = archive_temp_dir().join(format!("{:x}", xxhash_rust::xxh3::xxh3_64(format!("{}|{}", zip_path.display(), entry.name).as_bytes())));
            let target = dir.join(&name);
            let result = (|| -> Result<PathBuf, String> {
                if target.exists() && std::fs::metadata(&target).map(|m| m.len()).unwrap_or(u64::MAX) == entry.size {
                    return Ok(target.clone());
                }
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let mut f = std::fs::File::create(&target).map_err(|e| e.to_string())?;
                zip::extract(&zip_path, &entry, &mut f, u64::MAX, &AtomicBool::new(false))?;
                Ok(target.clone())
            })();
            post(move |app| match result {
                Ok(path) => then(app, path),
                Err(e) => app.error(e),
            });
        });
    }

    pub fn open_archive_entry(&mut self, p: usize, e: &Entry) {
        if e.is_dir {
            if let Some((zip_path, inner)) = self.panes[p].tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) {
                self.navigate_to(p, Location::Archive(zip_path, format!("{inner}{}/", e.name)));
            }
            return;
        }
        if let Some((zip_path, entry)) = self.archive_entry_for(p, &e.path) {
            self.toast(format!("Opening \"{}\" from the archive…", e.name), 0, None);
            self.extract_for_use(zip_path, entry, |app, path| app.open_file(&path));
        }
    }

    /// Extracts the selection (or everything) into a new folder next to the
    /// archive, then opens that folder.
    pub fn archive_extract(&mut self, all: bool) {
        let p = self.active;
        let Some((zip_path, inner)) = self.panes[p].tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return };
        let Some(list) = self.panes[p].tab().archive.clone() else { return };
        let prefixes: Vec<String> = if all {
            vec![String::new()]
        } else {
            self.pane()
                .model
                .selected_entries()
                .into_iter()
                .map(|e| if e.is_dir { format!("{inner}{}/", e.name) } else { format!("{inner}{}", e.name) })
                .collect()
        };
        if prefixes.is_empty() {
            self.toast("Select the items to extract.", 0, None);
            return;
        }
        let parent = zip_path.parent().unwrap_or(Path::new("")).to_path_buf();
        let stem = cairn::fs::paths::split_name(&display_name(&zip_path), false).0.to_string();
        let dest = cairn::fs::paths::unique_target(&parent, &stem, true);
        let strip = if all { String::new() } else { inner.clone() };
        self.toast(format!("Extracting to {}…", dest.display()), 0, None);
        std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let mut count = 0u64;
            let mut errors = Vec::new();
            for e in list.iter().filter(|e| prefixes.iter().any(|pre| e.name == *pre || e.name.starts_with(pre.as_str()))) {
                let rel = e.name.strip_prefix(strip.as_str()).unwrap_or(&e.name);
                // Never write outside the destination ("../" tricks).
                if rel.split('/').any(|seg| seg == ".." || seg.contains(':')) {
                    errors.push(format!("Skipped unsafe path \"{}\"", e.name));
                    continue;
                }
                let mut target = dest.clone();
                for seg in rel.split('/').filter(|s| !s.is_empty()) {
                    target.push(seg);
                }
                if e.is_dir {
                    let _ = std::fs::create_dir_all(&target);
                    continue;
                }
                if let Some(parent) = target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let res = std::fs::OpenOptions::new().write(true).create_new(true).open(cairn::fs::paths::to_long(&target)).map_err(|e| e.to_string()).and_then(|mut f| zip::extract(&zip_path, e, &mut f, u64::MAX, &cancel));
                match res {
                    Ok(_) => count += 1,
                    Err(err) => errors.push(format!("{}: {err}", e.name)),
                }
            }
            post(move |app| {
                app.record(cairn::fs::history::OpKind::Copy, format!("Extracted {} files to \"{}\"", format_count(count), display_name(&dest)), vec![cairn::fs::jobs::Effect::Created(dest.clone())]);
                if errors.is_empty() {
                    app.toast(format!("Extracted {} files", format_count(count)), 1, None);
                } else {
                    app.error(format!("Extracted {} files; {} problem(s): {}", count, errors.len(), errors[0]));
                }
                app.new_tab(app.active, Location::Folder(dest));
            });
        });
    }

    // ---- lasso ------------------------------------------------------------------------

    pub fn lasso_begin(&mut self, p: usize, additive: bool) {
        self.activate_pane(p);
        self.panes[p].model.lasso_begin(additive);
        // Safety net: if the button is released somewhere the lasso can't see
        // (e.g. the row that started it scrolled away), end it anyway.
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(60), move || {
            if cairn::platform::shell::left_button_down() == Some(false) {
                super::with_app(|a| {
                    let ui = a.ui();
                    let l = ui.global::<Lasso>();
                    if l.get_active() {
                        l.set_active(false);
                        let pane = l.get_pane() as usize;
                        a.lasso_end(pane);
                    }
                });
                // Drop the timer outside its own callback.
                slint::Timer::single_shot(Duration::ZERO, || super::with_app(|a| a.lasso_timer = None));
            }
        });
        self.lasso_timer = Some(timer);
    }

    pub fn lasso_rows(&mut self, p: usize, first: i32, last: i32) {
        let rows: Vec<usize> = if last < first || last < 0 { vec![] } else { (first.max(0) as usize..=last as usize).collect() };
        self.panes[p].model.lasso_set(&rows);
        self.sync_pane(p);
    }

    pub fn lasso_grid(&mut self, p: usize, r0: i32, r1: i32, c0: i32, c1: i32, cols: i32) {
        let mut rows = Vec::new();
        if r1 >= r0 && c1 >= c0 && cols > 0 {
            for r in r0.max(0)..=r1 {
                for c in c0.max(0)..=c1.min(cols - 1) {
                    rows.push((r * cols + c) as usize);
                }
            }
        }
        self.panes[p].model.lasso_set(&rows);
        self.sync_pane(p);
    }

    pub fn lasso_end(&mut self, p: usize) {
        self.panes[p].model.lasso_end();
        self.update_status(p);
    }
}

impl App {
    // ---- automatic folder sizes ------------------------------------------------------

    /// Measures the subfolders of the listing in the background (local fixed
    /// drives only, background I/O priority), filling the Size column.
    pub fn start_folder_sizes(&mut self, p: usize) {
        if let Some(c) = self.size_cancel.take() {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if !self.settings.auto_sizes {
            return;
        }
        let Some(folder) = self.panes[p].current_folder() else { return };
        if !cairn::fs::recycle::has_recycle_bin(&folder) {
            return; // network and removable drives: on request only
        }
        let now = std::time::SystemTime::now();
        let mut todo = Vec::new();
        for e in self.panes[p].model.entries_snapshot().into_iter().filter(|e| e.is_dir && e.attrs & cairn::fs::entry::ATTR_REPARSE == 0) {
            match self.size_cache.get(&e.path) {
                Some((size, at)) if now.duration_since(*at).unwrap_or_default() < Duration::from_secs(300) => self.panes[p].model.set_dir_size(&e.path, *size),
                _ => todo.push(e.path),
            }
        }
        if todo.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.size_cancel = Some(cancel.clone());
        std::thread::spawn(move || {
            cairn::platform::shell::background_thread();
            for dir in todo {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let (bytes, _) = cairn::fs::jobs::measure(&dir, &cancel);
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                post(move |app| {
                    app.size_cache.insert(dir.clone(), (bytes, std::time::SystemTime::now()));
                    for pane in &app.panes {
                        pane.model.set_dir_size(&dir, bytes);
                    }
                });
            }
            post(|app| {
                let p = app.active;
                app.sync_pane(p);
            });
        });
    }
}

impl App {
    // ---- drag out to other programs ---------------------------------------------------

    pub fn row_pressed(&mut self, p: usize, _row: i32, can_drag: bool) {
        self.drag_out_timer = None;
        if !can_drag || !matches!(self.panes[p].tab().location(), Location::Folder(_) | Location::Search(_) | Location::Home) {
            return;
        }
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(40), move || {
            // Where the system can't tell, drags simply stay inside Cairn.
            let down = cairn::platform::shell::left_button_down().unwrap_or(false);
            let outside = cairn::platform::dragout::pointer_left_window();
            if !down || outside {
                slint::Timer::single_shot(Duration::ZERO, move || {
                    super::with_app(move |a| {
                        a.drag_out_timer = None;
                        if down && outside {
                            a.start_drag_out(p);
                        }
                    })
                });
            }
        });
        self.drag_out_timer = Some(timer);
    }

    fn start_drag_out(&mut self, p: usize) {
        if self.ui().global::<Lasso>().get_active() {
            return;
        }
        let paths = self.panes[p].model.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.set_drag_label(String::new());
        let hwnd = cairn::platform::clipboard::owner_window();
        let result = cairn::platform::dragout::drag_out(hwnd, &paths);
        // The button was released outside the window: tell Slint, so its own
        // drag (and any pressed state) ends.
        let ui = self.ui();
        let w = ui.window();
        let pos = slint::LogicalPosition::new(-1.0, -1.0);
        w.dispatch_event(slint::platform::WindowEvent::PointerReleased { position: pos, button: slint::platform::PointerEventButton::Left });
        w.dispatch_event(slint::platform::WindowEvent::PointerExited);
        match result {
            Ok(cairn::platform::dragout::DragOutcome::Moved) => {
                // The target moved the files; the folder watcher shows the change.
                let n = paths.len();
                self.toast(if n == 1 { format!("Moved \"{}\" to another program", display_name(&paths[0])) } else { format!("Moved {n} items to another program") }, 1, None);
                let folders: Vec<PathBuf> = paths.iter().filter_map(|x| x.parent().map(Path::to_path_buf)).collect();
                self.refresh_folders(&folders);
            }
            Ok(_) => {}
            Err(e) => self.error(format!("Couldn't drag these items out: {e}")),
        }
    }
}
