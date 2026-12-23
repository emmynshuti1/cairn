//! Recycle Bin view, lasso selection, folder sizes and dragging out.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use slint::ComponentHandle;

use cairn::fs::entry::{classify, display_name, Category, Entry};
use cairn::fs::recycle::{self, RecycledItem};
use cairn::util::{format_count, format_size};

use super::state::Location;
use super::{post, App, ConfirmAction};
use crate::*;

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
        display_folder: Some(item.original.parent().map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or_default()),
        ..Default::default()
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
            let folder = items.iter().filter_map(|i| i.original.parent()).find(|d| d.is_dir()).map(Path::to_path_buf).unwrap_or_default();
            self.error_in(&folder, errors[0].clone());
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

    /// Rows touched by a band between two heights of the list.
    pub fn lasso_band(&mut self, p: usize, y0: f32, y1: f32, row_h: f32, head_h: f32) {
        let rows = self.panes[p].model.rows_between(y0, y1, row_h.max(1.0), head_h);
        self.panes[p].model.lasso_set(&rows);
        self.sync_pane(p);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn lasso_grid(&mut self, p: usize, y0: f32, y1: f32, c0: i32, c1: i32, tile_h: f32, head_h: f32) {
        let rows = if c1 < c0.max(0) { vec![] } else { self.panes[p].model.grid_between(y0, y1, c0.max(0) as usize, c1 as usize, tile_h.max(1.0), head_h) };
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
