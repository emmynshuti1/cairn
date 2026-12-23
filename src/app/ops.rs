//! File operations and selection: keyboard handling, command dispatch,
//! clipboard, delete, create, rename, drag-and-drop, jobs, conflicts,
//! history/undo and properties.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use slint::{ComponentHandle, SharedString};

use cairn::fs::entry::{display_name, Entry};
use cairn::fs::history::{self, OpKind, OpRecord};
use cairn::fs::jobs::{describe, summarize, ConflictChoice, ConflictPolicy, ConflictRequest, Effect, JobKind, JobProgress, JobReport, JobSpec, JobState};
use cairn::fs::rename::{self, CaseMode, RenameInput, RenameOptions};
use cairn::fs::{paths, recycle};
use cairn::util::{format_count, format_datetime, format_duration, format_size, format_speed};
use cairn::platform::{clipboard, shell};

use super::commands;
use super::state::Location;
use super::{post, vec_model, App, ConfirmAction, InputPurpose, JobView, ToastAction};
use crate::*;

/// In-app drag payload: which pane and row the drag started from.
struct DragToken {
    pane: usize,
    row: usize,
}

pub fn make_drag_data(pane: usize, row: i32) -> slint::DataTransfer {
    let mut d = slint::DataTransfer::default();
    d.set_user_data(Rc::new(DragToken { pane, row: row.max(0) as usize }));
    d
}

impl App {
    // ---- selection -------------------------------------------------------------

    pub fn selection(&self) -> Vec<Entry> {
        self.pane().model.selected_entries()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.pane().model.selected_paths()
    }

    pub fn row_clicked(&mut self, p: usize, row: usize, ctrl: bool, shift: bool) {
        self.activate_pane(p);
        if self.panes[p].renaming.is_some() {
            return;
        }
        self.panes[p].model.select_row(row, ctrl, shift);
        self.update_status(p);
    }

    /// The button was let go over a row without dragging it.
    pub fn row_let_go(&mut self, p: usize, row: usize) {
        if p < 2 && self.ui().global::<Prefs>().get_single_click() && self.panes[p].renaming.is_none() {
            self.row_activated(p, row);
        }
    }

    pub fn background_clicked(&mut self, p: usize) {
        self.activate_pane(p);
        self.panes[p].model.select_none();
        self.update_status(p);
    }

    pub fn row_activated(&mut self, p: usize, row: usize) {
        let Some(e) = self.panes[p].model.entry_at(row) else { return };
        self.open_entry(p, &e);
    }

    pub fn open_entry(&mut self, p: usize, e: &Entry) {
        match self.panes[p].tab().location() {
            Location::Archive(..) => return self.open_archive_entry(p, e),
            _ if p > 1 && !e.is_dir => return self.picker_take(&e.path.clone()),
            Location::RecycleBin if e.is_dir => {
                self.toast("Restore this folder to open it, or preview its contents in the preview pane.", 0, None);
                return;
            }
            _ => {}
        }
        if e.is_dir {
            self.navigate_to(p, Location::Folder(e.path.clone()));
        } else if cairn::fs::archive::opens_as_folder(&e.path) {
            // Archives open as folders, like ZIP files in Explorer.
            self.db.touch_recent(&e.path, false);
            self.navigate_to(p, Location::Archive(e.path.clone(), String::new()));
        } else {
            self.open_file(&e.path);
        }
    }

    // ---- keyboard ------------------------------------------------------------------

    pub fn stop_recording(&self) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        if p.get_recording_global() || p.get_recording_index() >= 0 {
            p.set_recording_global(false);
            p.set_recording_index(-1);
        }
    }

    pub fn on_key(&mut self, text: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
        let ui = self.ui();
        // Recording a new shortcut in Settings takes priority, but only there:
        // it ends with Tab, a click elsewhere, or when the page is left.
        if (!ctrl && !alt && (text == "\t" || text == "\u{19}")) || !matches!(self.pane().tab().location(), Location::Settings) || ui.global::<Prefs>().get_section() != 2 {
            self.stop_recording();
        }
        if ui.global::<Prefs>().get_recording_global() {
            if text == "\u{1b}" {
                ui.global::<Prefs>().set_recording_global(false);
            } else if let Some(chord) = commands::chord_from_key(text, ctrl, shift, alt) {
                self.record_global_hotkey(&chord);
            }
            return true;
        }
        let rec = ui.global::<Prefs>().get_recording_index();
        if rec >= 0 {
            if text == "\u{1b}" {
                ui.global::<Prefs>().set_recording_index(-1);
                return true;
            }
            if let Some(chord) = commands::chord_from_key(text, ctrl, shift, alt) {
                self.shortcut_record(rec as usize, &chord);
            }
            return true;
        }
        let Some(chord) = commands::chord_from_key(text, ctrl, shift, alt) else { return false };
        // Whoever has the keyboard: Escape closes a menu.
        if chord == "Escape" && ui.global::<Dialogs>().get_menu_visible() {
            self.close_menu();
            return true;
        }
        if let Some(done) = self.overlay_key(text, &chord, ctrl, shift, alt) {
            return done;
        }
        if self.any_modal() {
            return false;
        }
        // F5 copies to the other pane only in split view; otherwise refresh.
        if chord == "F5" && !self.split {
            self.refresh(self.active);
            return true;
        }
        if let Some((id, _)) = self.shortcuts.iter().find(|(_, c)| !c.is_empty() && **c == chord) {
            let id = *id;
            self.run_command(id);
            return true;
        }
        // Ctrl+1…9 jump to a tab (Ctrl+9 = last tab).
        if let Some(d) = chord.strip_prefix("Ctrl+").and_then(|k| k.parse::<usize>().ok()) {
            if (1..=9).contains(&d) {
                let p = self.active;
                let n = self.panes[p].tabs.len();
                let i = if d == 9 { n - 1 } else { (d - 1).min(n - 1) };
                self.select_tab(p, i);
                return true;
            }
        }
        self.list_key(self.active, text, &chord, ctrl, shift, alt)
    }

    /// Navigation keys inside file lists.
    pub fn list_key(&mut self, p: usize, text: &str, chord: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
        if !matches!(self.panes[p].tab().location(), Location::Folder(_) | Location::Search(_) | Location::Archive(..) | Location::RecycleBin) || alt {
            return false;
        }
        let model = self.panes[p].model.clone();
        let len = model.visible_count();
        let cur = model.focused_row();
        let view = self.panes[p].tab().look.view;
        let page = 15usize;
        let key = chord.rsplit('+').next().unwrap_or("");
        if self.in_columns(p) && !ctrl && !shift && matches!(key, "Left" | "Right") {
            if key == "Left" { self.go_up(p) } else { self.column_enter(p) }
            return true;
        }
        let target = match key {
            "Down" | "Up" if view == 2 => Some(cur.map(|c| model.grid_step(c, key == "Down")).unwrap_or(0)),
            "Down" => Some(cur.map(|c| (c + 1).min(len.saturating_sub(1))).unwrap_or(0)),
            "Up" => Some(cur.map(|c| c.saturating_sub(1)).unwrap_or(0)),
            "Right" if view == 2 => Some(cur.map(|c| (c + 1).min(len.saturating_sub(1))).unwrap_or(0)),
            "Left" if view == 2 => Some(cur.map(|c| c.saturating_sub(1)).unwrap_or(0)),
            "Home" => Some(0),
            "End" => Some(len.saturating_sub(1)),
            "PageDown" => Some(cur.map(|c| (c + page).min(len.saturating_sub(1))).unwrap_or(0)),
            "PageUp" => Some(cur.map(|c| c.saturating_sub(page)).unwrap_or(0)),
            _ => None,
        };
        if let Some(t) = target {
            if len == 0 {
                return true;
            }
            model.move_focus(t, ctrl, shift);
            self.panes[p].scroll_token += 1;
            self.update_status(p);
            return true;
        }
        match key {
            "Return" => {
                let sel = model.selected_entries();
                if sel.len() == 1 {
                    self.open_entry(p, &sel[0]);
                } else if !sel.is_empty() {
                    for e in sel.iter().filter(|e| !e.is_dir).take(20) {
                        self.open_file(&e.path);
                    }
                }
                true
            }
            "Backspace" => {
                self.go_up(p);
                true
            }
            "Space" if !ctrl && !shift && p < 2 && model.selection_count() > 0 && self.typing_ahead().is_empty() => {
                self.quick_look();
                true
            }
            "Space" if ctrl => {
                model.toggle_focused();
                self.update_status(p);
                true
            }
            "F10" if shift => {
                let paths = model.selected_paths();
                if !paths.is_empty() {
                    self.menu.targets = paths;
                    self.menu.kind = "selection".into();
                    self.menu.pane = p;
                    self.menu_run("shell-menu");
                }
                true
            }
            "Menu" => {
                // Context-menu key: the list knows where the row is.
                let ui = self.ui();
                let f = ui.global::<FocusRequest>();
                f.set_menu_token(f.get_menu_token() + 1);
                true
            }
            "Escape" => {
                model.select_none();
                self.update_status(p);
                true
            }
            _ => {
                // Type-ahead: printable characters jump to matching names.
                let printable = !ctrl && text.chars().count() == 1 && text.chars().all(|c| !c.is_control() && (c as u32) < 0xF700);
                if printable {
                    let now = std::time::Instant::now();
                    let prefix = {
                        let mut ta = self.preview.typeahead.borrow_mut();
                        if now.duration_since(ta.1).as_millis() > 900 {
                            ta.0.clear();
                        }
                        ta.0.push_str(text);
                        ta.1 = now;
                        ta.0.clone()
                    };
                    if let Some(row) = model.find_prefix(&prefix) {
                        model.select_row(row, false, false);
                        self.panes[p].scroll_token += 1;
                        self.update_status(p);
                    }
                    return true;
                }
                false
            }
        }
    }

    // ---- command dispatch --------------------------------------------------------

    pub fn run_command(&mut self, id: &str) {
        let p = self.active;
        self.hide_tip();
        // Archives and the Recycle Bin have their own ways to do these things.
        let loc = self.panes[p].tab().location().clone();
        if matches!(loc, Location::Archive(..)) && self.archive_command(id) {
            return;
        }
        if matches!(loc, Location::RecycleBin) {
            match id {
                "delete" | "delete-permanent" => return self.recycle_delete(),
                "cut" | "copy" | "rename" | "batch-rename" | "paste" | "new-folder" | "new-file" | "new-file-txt" => {
                    self.toast("Restore items first to work with them.", 2, None);
                    return;
                }
                _ => {}
            }
        }
        match id {
            "recycle-restore" => self.recycle_restore(),
            "recycle-delete" => self.recycle_delete(),
            "recycle-empty" => self.recycle_empty(),
            "recycle-bin" => self.open_tool(p, TabKind::Recycle),
            "archive-extract-all" => self.archive_extract(true),
            "archive-extract-selected" => self.archive_extract(false),
            "back" => self.go_back(p),
            "forward" => self.go_forward(p),
            "up" => self.go_up(p),
            "refresh" => self.refresh(p),
            "address" | "address-alt" => {
                let ui = self.ui();
                let f = ui.global::<FocusRequest>();
                f.set_address_pane(p as i32);
                f.set_address_token(f.get_address_token() + 1);
            }
            "new-tab" => self.new_tab(p, Location::Home),
            "close-tab" => {
                let i = self.panes[p].active;
                self.close_tab(p, i);
            }
            "next-tab" => self.cycle_tab(1),
            "prev-tab" => self.cycle_tab(-1),
            "toggle-split" => self.toggle_split(),
            "switch-pane" => self.next_region(false),
            "switch-pane-back" => self.next_region(true),
            "read-aloud" => self.read_aloud(),
            "escape-top" => self.escape_top(),
            "copy" => self.copy_to_clipboard(false),
            "cut" => self.copy_to_clipboard(true),
            "paste" => self.paste(None),
            "copy-to-other" => self.transfer_to_other(JobKind::Copy),
            "move-to-other" => self.transfer_to_other(JobKind::Move),
            "rename" => self.begin_rename(),
            "batch-rename" => self.open_batch_rename(),
            "delete" => self.delete_selection(false),
            "delete-permanent" => self.delete_selection(true),
            "new-folder" => self.new_item(true),
            "new-file" => self.open_new_file(None),
            id if self.feature_command(id) => {}
            "select-all" => {
                self.pane().model.select_all();
                self.update_status(p);
            }
            "select-none" => {
                self.pane().model.select_none();
                self.update_status(p);
            }
            "invert-selection" => {
                self.pane().model.invert_selection();
                self.update_status(p);
            }
            "properties" => self.show_properties(),
            "search" => self.open_tool(p, TabKind::Search),
            "storage" => self.open_tool(p, TabKind::Storage),
            "duplicates" => self.open_tool(p, TabKind::Duplicates),
            "settings" => self.open_tool(p, TabKind::Settings),
            "home" => self.navigate_to(p, Location::Home),
            "filter" => {
                let ui = self.ui();
                let f = ui.global::<FocusRequest>();
                f.set_filter_token(f.get_filter_token() + 1);
            }
            "toggle-preview" => {
                let ui = self.ui();
                let l = ui.global::<LayoutData>();
                l.set_preview_visible(!l.get_preview_visible());
                self.save_layout();
            }
            "toggle-sidebar" => {
                let ui = self.ui();
                let l = ui.global::<LayoutData>();
                l.set_sidebar_visible(!l.get_sidebar_visible());
                self.save_layout();
            }
            "toggle-operations" => {
                let ui = self.ui();
                let o = ui.global::<OpsData>();
                o.set_drawer_open(!o.get_drawer_open());
            }
            "palette" => self.open_palette(),
            "terminal" => self.toggle_terminal(),
            "terminal-new" => self.term_new_default(),
            "terminal-next" => self.term_cycle(1),
            "terminal-prev" => self.term_cycle(-1),
            "fullscreen" => self.toggle_fullscreen(),
            "find-in-preview" => self.preview_focus(true),
            "preview-goto" => self.preview_focus(false),
            "preview-zoom-in" => self.preview_zoom_step(1),
            "preview-zoom-out" => self.preview_zoom_step(-1),
            "focus-list" => self.request_list_focus(),
            "zoom-in" => self.zoom_step(1),
            "zoom-out" => self.zoom_step(-1),
            "zoom-reset" => self.set_zoom(100),
            "icons-bigger" => self.step_icon_size(1),
            "icons-smaller" => self.step_icon_size(-1),
            "terminal-external" => self.open_terminal(),
            "run-command" => self.open_runner(),
            "undo" => self.undo_latest(),
            "copy-path" => self.copy_paths(paths::PathFormat::Windows),
            "toggle-hidden" => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.db.set_bool("show-hidden", self.settings.show_hidden);
                self.ui().global::<Prefs>().set_show_hidden(self.settings.show_hidden);
                self.reapply_view_options();
            }
            "toggle-theme" => {
                let dark = self.ui().global::<Theme>().get_dark();
                self.settings.theme = if dark { 1 } else { 2 };
                self.db.set("theme", &self.settings.theme.to_string());
                self.ui().global::<Prefs>().set_theme(self.settings.theme);
                self.apply_theme();
            }
            "view-details" => self.set_view(p, 0),
            "view-list" => self.set_view(p, 1),
            "view-grid" => self.set_view(p, 2),
            "view-columns" => self.set_view(p, super::columns::VIEW),
            "calc-size" => self.calc_folder_sizes(),
            "save-workspace" => self.ask_input(InputPurpose::SaveWorkspace, "Save workspace", "Name for this set of tabs", "My workspace", "Save", -1),
            "pin" => self.pin_selection(),
            "open-new-tab" => {
                for e in self.selection().into_iter().filter(|e| e.is_dir).take(10) {
                    self.new_tab(p, Location::Folder(e.path));
                }
            }
            "reveal" => {
                if let Some(path) = self.selected_paths().first().cloned().or_else(|| self.pane().current_folder()) {
                    let _ = shell::reveal_in_explorer(&path);
                }
            }
            "clear-recent" => {
                self.db.clear_recent();
                self.refresh_home();
            }
            _ => {}
        }
    }

    // ---- clipboard ----------------------------------------------------------------

    pub fn copy_to_clipboard(&mut self, cut: bool) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        match clipboard::set_files(&paths, cut) {
            Ok(()) => {
                let n = paths.len() as u64;
                if cut {
                    self.cut = Some((paths.clone(), clipboard::sequence_number()));
                } else {
                    self.cut = None;
                }
                self.apply_cut_marks();
                self.toast(format!("{} {} — paste anywhere, including Explorer", format_count(n) + if n == 1 { " item" } else { " items" }, if cut { "cut" } else { "copied" }), 0, None);
            }
            Err(e) => self.error(e),
        }
    }

    pub fn apply_cut_marks(&mut self) {
        let set: std::collections::HashSet<PathBuf> = match &self.cut {
            Some((paths, seq)) if *seq == clipboard::sequence_number() => paths.iter().cloned().collect(),
            _ => Default::default(),
        };
        for p in &self.panes {
            p.model.set_cut(set.clone());
        }
    }

    pub fn copy_paths(&mut self, fmt: paths::PathFormat) {
        let mut list = self.selected_paths();
        if list.is_empty() {
            list = self.pane().current_folder().into_iter().collect();
        }
        if list.is_empty() {
            return;
        }
        let text = list.iter().map(|p| paths::format_path(p, fmt)).collect::<Vec<_>>().join("\r\n");
        match clipboard::set_text(&text) {
            Ok(()) => self.toast(if list.len() == 1 { format!("Copied {}", text) } else { format!("Copied {} paths", list.len()) }, 1, None),
            Err(e) => self.error(e),
        }
    }

    /// Pastes files from the Windows clipboard into `into` (or the current folder).
    pub fn paste(&mut self, into: Option<PathBuf>) {
        let Some(dest) = into.or_else(|| self.pane().current_folder()) else {
            self.error("Open a folder to paste into.");
            return;
        };
        let Some((files, cut)) = clipboard::get_files() else {
            // Text and pictures become a new file.
            return self.paste_as_file(dest);
        };
        if files.is_empty() {
            return;
        }
        let kind = if cut { JobKind::Move } else { JobKind::Copy };
        self.submit_job(JobSpec::new(kind, files, Some(dest), self.conflict_policy()));
        if cut {
            // Like Explorer: a cut can be pasted once.
            let _ = clipboard::set_text("");
            self.cut = None;
            self.apply_cut_marks();
        }
    }

    pub fn conflict_policy(&self) -> ConflictPolicy {
        match self.settings.conflict_policy {
            1 => ConflictPolicy::KeepBoth,
            2 => ConflictPolicy::Skip,
            _ => ConflictPolicy::Ask,
        }
    }

    fn transfer_to_other(&mut self, kind: JobKind) {
        if !self.split {
            self.toast("Open split view (Ctrl+\\) to copy or move between panes.", 0, None);
            return;
        }
        let other = 1 - self.active;
        let Some(dest) = self.panes[other].current_folder() else {
            self.error("The other pane isn't showing a folder.");
            return;
        };
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.submit_job(JobSpec::new(kind, paths, Some(dest), self.conflict_policy()));
    }

    // ---- delete --------------------------------------------------------------------

    pub fn delete_selection(&mut self, permanent: bool) {
        let paths = self.selected_paths();
        self.delete_paths(paths, permanent);
    }

    pub fn delete_paths(&mut self, paths: Vec<PathBuf>, permanent: bool) {
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        let what = if n == 1 { format!("\"{}\"", display_name(&paths[0])) } else { format!("these {} items", format_count(n as u64)) };
        if permanent {
            self.ask_confirm(
                ConfirmAction::RecycleOrDelete { paths, permanent: true },
                "Delete permanently?",
                &format!("Delete {what} permanently?"),
                "This cannot be undone — the items will not go to the Recycle Bin.",
                "Delete permanently",
                true,
            );
            return;
        }
        let no_bin: Vec<&PathBuf> = paths.iter().filter(|p| !recycle::has_recycle_bin(p)).collect();
        if !no_bin.is_empty() {
            self.ask_confirm(
                ConfirmAction::RecycleOrDelete { paths, permanent: true },
                "This drive has no Recycle Bin",
                &format!("Removable and network drives don't have a Recycle Bin. Delete {what} permanently?"),
                "This cannot be undone.",
                "Delete permanently",
                true,
            );
            return;
        }
        if self.settings.confirm_recycle {
            self.ask_confirm(ConfirmAction::RecycleOrDelete { paths, permanent: false }, "Move to the Recycle Bin?", &format!("Move {what} to the Recycle Bin?"), "You can restore them from the Recycle Bin or with Undo.", "Move to Recycle Bin", false);
            return;
        }
        self.submit_job(JobSpec::new(JobKind::Recycle, paths, None, ConflictPolicy::Skip));
    }

    pub fn confirm_result(&mut self, ok: bool) {
        self.ui().global::<Dialogs>().set_confirm_visible(false);
        let action = self.confirm.take();
        self.request_list_focus();
        if !ok {
            return;
        }
        match action {
            Some(ConfirmAction::RecycleOrDelete { paths, permanent }) => {
                let kind = if permanent { JobKind::Delete } else { JobKind::Recycle };
                self.submit_job(JobSpec::new(kind, paths, None, ConflictPolicy::Skip));
            }
            Some(ConfirmAction::DeleteDupsPermanently(paths)) => {
                self.submit_job(JobSpec::new(JobKind::Delete, paths, None, ConflictPolicy::Skip));
            }
            Some(ConfirmAction::CloseWithJobs) => self.quit_now(),
            Some(ConfirmAction::AllowInWindows) => {
                if let Err(e) = cairn::platform::protection::open_settings() {
                    self.error(format!("Windows Security couldn't be opened: {e}"));
                }
            }
            Some(ConfirmAction::InstallShell(p)) => {
                let dir = shell::known_folder(shell::KnownFolder::Home).unwrap_or_default();
                self.term_open(p, dir);
            }
            Some(ConfirmAction::RecyclePurge(items)) => self.recycle_purge_confirmed(items),
            Some(ConfirmAction::RecycleEmpty) => self.recycle_empty_confirmed(),
            Some(ConfirmAction::ArchiveDelete(names)) => self.archive_delete(names),
            Some(ConfirmAction::Sync) => self.sync_confirmed(),
            None => {}
        }
    }

    // ---- new folder / file ---------------------------------------------------------

    fn new_item(&mut self, folder: bool) {
        let Some(dir) = self.pane().current_folder() else {
            self.error("Open a folder first.");
            return;
        };
        let name = display_name(&paths::unique_target(&dir, "New folder", folder));
        self.ask_input(InputPurpose::NewFolder(dir), "New folder", "Folder name", &name, "Create", -1);
    }

    pub fn input_changed(&mut self, text: &str) {
        let err = match &self.input {
            Some(InputPurpose::NewFolder(dir)) | Some(InputPurpose::NewFile(dir)) => match paths::validate_name(text.trim()) {
                Err(e) => e,
                Ok(()) if paths::exists_no_follow(&dir.join(text.trim())) => "An item with this name already exists here.".into(),
                Ok(()) => String::new(),
            },
            Some(InputPurpose::SaveWorkspace) => {
                if text.trim().is_empty() {
                    "Enter a name.".into()
                } else if text.starts_with("__") {
                    "Names can't start with two underscores.".into()
                } else {
                    String::new()
                }
            }
            Some(InputPurpose::SaveSearch(_)) if text.trim().is_empty() => "Enter a name.".into(),
            Some(InputPurpose::ArchiveFolder | InputPurpose::ArchiveRename(_)) => paths::validate_name(text.trim()).err().unwrap_or_default(),
            _ => String::new(),
        };
        self.ui().global::<Dialogs>().set_input_error(err.into());
    }

    pub fn input_result(&mut self, ok: bool, text: &str) {
        self.ui().global::<Dialogs>().set_input_visible(false);
        let purpose = self.input.take();
        self.request_list_focus();
        if !ok {
            return;
        }
        let name = text.trim().to_string();
        match purpose {
            Some(InputPurpose::NewFolder(dir)) => {
                let path = dir.join(&name);
                match std::fs::create_dir(paths::to_long(&path)) {
                    Ok(()) => {
                        self.record(OpKind::NewFolder, format!("Created folder \"{name}\""), vec![Effect::Created(path.clone())]);
                        self.select_after_refresh(&dir, path);
                    }
                    Err(e) => self.error_in(&dir, cairn::fs::listing::describe_create_error(&e, &path)),
                }
            }
            Some(InputPurpose::NewFile(dir)) => {
                let path = dir.join(&name);
                match std::fs::OpenOptions::new().write(true).create_new(true).open(paths::to_long(&path)) {
                    Ok(_) => {
                        self.record(OpKind::NewFile, format!("Created file \"{name}\""), vec![Effect::Created(path.clone())]);
                        self.select_after_refresh(&dir, path);
                    }
                    Err(e) => self.error_in(&dir, cairn::fs::listing::describe_create_error(&e, &path)),
                }
            }
            Some(InputPurpose::SaveWorkspace) => {
                let data = self.encode_layout();
                self.db.save_workspace(&name, &data);
                self.refresh_home();
                self.toast(format!("Saved workspace \"{name}\""), 1, None);
            }
            Some(InputPurpose::SaveSearch(data)) => {
                self.db.save_search(&name, &data);
                self.refresh_home();
                self.toast(format!("Saved search \"{name}\" — it's in the sidebar"), 1, None);
            }
            Some(InputPurpose::ArchiveFolder) => self.archive_new_folder(&name),
            Some(InputPurpose::ArchiveRename(old)) => self.archive_rename(&old, &name),
            None => {}
        }
    }

    pub fn select_after_refresh(&mut self, dir: &Path, path: PathBuf) {
        for p in self.pane_index_for_folder(dir) {
            self.panes[p].pending_select = vec![path.clone()];
            self.list_current(p, true);
        }
    }

    // ---- rename ----------------------------------------------------------------------

    pub fn begin_rename(&mut self) {
        let p = self.active;
        let sel = self.selection();
        if sel.len() > 1 {
            self.open_batch_rename();
            return;
        }
        let Some(e) = sel.into_iter().next().or_else(|| self.pane().model.focused_entry()) else { return };
        if !matches!(self.pane().tab().location(), Location::Folder(_) | Location::Search(_)) {
            return;
        }
        let pane = &mut self.panes[p];
        let stem = paths::split_name(&e.name, e.is_dir).0.to_string();
        pane.rename_sel = stem.chars().count() as i32;
        // A shortcut's ".lnk" is hidden, so it isn't offered for editing.
        pane.rename_text = if e.category == cairn::fs::entry::Category::Shortcut { stem } else { e.name.clone() };
        pane.renaming = Some(e.path.clone());
        pane.scroll_token += 1;
        self.sync_pane(p);
    }

    pub fn rename_cancel(&mut self, p: usize) {
        if self.panes[p].renaming.take().is_some() {
            self.sync_pane(p);
        }
    }

    pub fn rename_commit(&mut self, p: usize, text: &str) {
        let Some(from) = self.panes[p].renaming.take() else { return };
        self.sync_pane(p);
        let mut new_name = text.trim().to_string();
        let old_name = display_name(&from);
        if cairn::fs::entry::classify(&old_name) == cairn::fs::entry::Category::Shortcut && !from.is_dir() && !new_name.is_empty() {
            let ext = cairn::fs::entry::extension_of(&old_name);
            if cairn::fs::entry::extension_of(&new_name) != ext {
                new_name = format!("{new_name}.{ext}");
            }
        }
        if new_name == old_name || new_name.is_empty() {
            return;
        }
        if let Err(e) = paths::validate_name(&new_name) {
            self.error(e);
            return;
        }
        let to = from.with_file_name(&new_name);
        let case_only = new_name.to_lowercase() == old_name.to_lowercase();
        if !case_only && paths::exists_no_follow(&to) {
            self.error(format!("\"{new_name}\" already exists in this folder."));
            return;
        }
        let renamed = cairn::fs::watcher::rename(&from, &to);
        if renamed.is_ok() {
            self.follow_folders(&[(from.clone(), to.clone())]);
        }
        self.watch_again();
        match renamed {
            Ok(()) => {
                self.record(OpKind::Rename, format!("Renamed \"{old_name}\" to \"{new_name}\""), vec![Effect::Moved { from: from.clone(), to: to.clone() }]);
                if let Some(dir) = to.parent() {
                    self.select_after_refresh(dir, to.clone());
                }
                // Search results show the item under its new name.
                if let Location::Search(_) = self.panes[p].tab().location() {
                    let tab = self.panes[p].tab_mut();
                    for r in tab.search.results.iter_mut() {
                        if r.path == from {
                            r.path = to.clone();
                            r.name = new_name.clone();
                        }
                    }
                    let results = tab.search.results.clone();
                    self.panes[p].model.set_entries(results, &[to]);
                    self.sync_pane(p);
                }
            }
            Err(e) => self.error_in(from.parent().unwrap_or(&from), format!("Couldn't rename \"{old_name}\": {}", cairn::fs::listing::short_error(&e))),
        }
    }

    pub fn open_batch_rename(&mut self) {
        let sel = self.selection();
        if sel.is_empty() {
            return;
        }
        self.rename_inputs = sel.into_iter().map(|e| RenameInput { path: e.path, is_dir: e.is_dir, modified: e.modified }).collect();
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_rename_find(SharedString::default());
        d.set_rename_replace(SharedString::default());
        d.set_rename_template("{name}".into());
        d.set_rename_regex(false);
        d.set_rename_match_case(false);
        d.set_rename_case(0);
        d.set_rename_start(1);
        d.set_rename_visible(true);
        self.window_opened();
        self.rename_dialog_changed();
    }

    fn rename_options(&self) -> RenameOptions {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        RenameOptions {
            find: d.get_rename_find().to_string(),
            replace: d.get_rename_replace().to_string(),
            regex: d.get_rename_regex(),
            match_case: d.get_rename_match_case(),
            template: d.get_rename_template().to_string(),
            case: match d.get_rename_case() {
                1 => CaseMode::Lower,
                2 => CaseMode::Upper,
                3 => CaseMode::Title,
                _ => CaseMode::Keep,
            },
            start: d.get_rename_start().max(0) as u32,
        }
    }

    pub fn rename_dialog_changed(&mut self) {
        let plan = rename::plan(&self.rename_inputs, &self.rename_options());
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        let rows: Vec<RenamePreviewRow> = plan
            .items
            .iter()
            .map(|i| RenamePreviewRow { old: i.old_name.as_str().into(), new: i.new_name.as_str().into(), conflict: i.conflict.is_some(), changed: i.changed() })
            .collect();
        d.set_rename_preview(vec_model(rows));
        let status = if let Some(e) = &plan.error {
            e.clone()
        } else if plan.conflicts() > 0 {
            let first = plan.items.iter().find_map(|i| i.conflict.clone()).unwrap_or_default();
            format!("{}: {first}", cairn::util::plural(plan.conflicts() as u64, "conflict", "conflicts"))
        } else if plan.changes() == 0 {
            "No names change yet.".into()
        } else {
            format!("{} of {} items will be renamed. You can undo this afterwards.", plan.changes(), plan.items.len())
        };
        d.set_rename_status(status.into());
        d.set_rename_ok(plan.is_ok());
    }

    pub fn rename_dialog_result(&mut self, ok: bool) {
        self.ui().global::<Dialogs>().set_rename_visible(false);
        self.request_list_focus();
        if !ok {
            return;
        }
        let plan = rename::plan(&self.rename_inputs, &self.rename_options());
        let renamed = rename::execute(&plan);
        if let Ok(applied) = &renamed {
            self.follow_folders(applied);
        }
        self.watch_again();
        match renamed {
            Ok(applied) => {
                let n = applied.len();
                let folders: Vec<PathBuf> = applied.iter().filter_map(|(_, t)| t.parent().map(Path::to_path_buf)).collect();
                let targets: Vec<PathBuf> = applied.iter().map(|(_, t)| t.clone()).collect();
                let effects = applied.into_iter().map(|(from, to)| Effect::Moved { from, to }).collect();
                self.record(OpKind::Rename, format!("Renamed {} items", format_count(n as u64)), effects);
                for p in 0..2 {
                    self.panes[p].pending_select = targets.clone();
                }
                self.refresh_folders(&folders);
            }
            Err(e) => {
                let folder = self.rename_inputs.first().and_then(|i| i.path.parent()).map(Path::to_path_buf).unwrap_or_default();
                self.error_in(&folder, e)
            }
        }
    }

    // ---- jobs ----------------------------------------------------------------------

    pub fn submit_job(&mut self, spec: JobSpec) {
        self.latest_op = Some(self.jobs.submit(spec));
    }

    /// An operation has ended and is in the history now (if it did anything).
    pub fn op_settled(&mut self, id: u64) {
        if self.latest_op == Some(id) {
            self.latest_op = None;
        }
        self.undo_if_waiting();
    }

    fn undo_if_waiting(&mut self) {
        if self.latest_op.is_none() && self.undoing == 0 && std::mem::take(&mut self.undo_waits) {
            slint::Timer::single_shot(Duration::ZERO, || super::with_app(|a| a.undo_latest()));
        }
    }

    pub fn on_job_progress(&mut self, p: JobProgress) {
        match self.job_views.iter_mut().find(|j| j.progress.id == p.id) {
            Some(j) => j.progress = p,
            None => self.job_views.insert(0, JobView { progress: p, report: None }),
        }
        self.refresh_jobs_ui();
    }

    pub fn on_job_finished(&mut self, r: JobReport) {
        let summary = summarize(&r);
        let progress = JobProgress {
            id: r.id,
            state: r.state,
            title: summary.clone(),
            current: String::new(),
            bytes_done: r.bytes_done,
            bytes_total: r.bytes_done,
            items_done: r.items_done,
            items_total: r.items_done,
            speed: 0.0,
            eta: None,
        };
        match self.job_views.iter_mut().find(|j| j.progress.id == r.id) {
            Some(j) => j.progress = progress,
            None => self.job_views.insert(0, JobView { progress, report: None }),
        }
        self.explain_locks(&r);
        // Refresh folders that may have changed (watchers do this too, but
        // being explicit keeps the view right on network drives).
        let mut folders: Vec<PathBuf> = r.spec.sources.iter().filter_map(|s| s.parent().map(Path::to_path_buf)).collect();
        if let Some(d) = &r.spec.dest {
            folders.push(d.clone());
        }
        self.refresh_folders(&folders);
        let moved: Vec<(PathBuf, PathBuf)> = r.effects.iter().filter_map(|e| if let Effect::Moved { from, to } = e { Some((from.clone(), to.clone())) } else { None }).collect();
        self.follow_folders(&moved);
        self.watch_again();
        self.after_dups_job(&r);
        // History and feedback.
        let newest = self.latest_op;
        let rec_id = if !r.effects.is_empty() { Some(self.record_report(&r, &summary)) } else { None };
        self.latest_op = newest; // a newer one may still be at work
        self.op_settled(r.id);
        let undoable = rec_id.and_then(|id| self.history.iter().find(|h| h.id == id)).is_some_and(|h| h.undo_status().0);
        match r.state {
            JobState::Done => {
                let action = rec_id.filter(|_| undoable).map(|id| ("Undo", ToastAction::Undo(id)));
                self.toast(summary, 1, action);
            }
            JobState::DoneWithErrors | JobState::Failed if r.blocked.is_some() => self.explain_blocked(&r.blocked.clone().unwrap_or_default()),
            JobState::DoneWithErrors if r.failures.len() == 1 => self.toast(format!("{summary}: {}", r.failures[0].message.trim_end_matches('.')), if r.did_nothing() { 3 } else { 2 }, Some(("Try again", ToastAction::Retry(r.id)))),
            JobState::DoneWithErrors => self.toast(format!("{} — see Operations for details", summary), 2, Some(("Details", ToastAction::OpenOperations))),
            JobState::Failed => self.toast(summary, 3, Some(("Details", ToastAction::OpenOperations))),
            JobState::Cancelled => self.toast(summary, 0, None),
            _ => {}
        }
        if let Some(j) = self.job_views.iter_mut().find(|j| j.progress.id == r.id) {
            j.report = Some(r);
        }
        self.refresh_jobs_ui();
    }

    pub fn refresh_jobs_ui(&mut self) {
        let ui = self.ui();
        let ops = ui.global::<OpsData>();
        let rows: Vec<JobRow> = self
            .job_views
            .iter()
            .map(|j| {
                let p = &j.progress;
                let mut stats = Vec::new();
                if p.bytes_total > 0 {
                    stats.push(format!("{} of {}", format_size(p.bytes_done), format_size(p.bytes_total)));
                }
                if p.items_total > 0 {
                    stats.push(format!("{} of {} items", format_count(p.items_done), format_count(p.items_total)));
                }
                if p.state == JobState::Running {
                    let sp = format_speed(p.speed);
                    if !sp.is_empty() {
                        stats.push(sp);
                    }
                    if let Some(eta) = p.eta {
                        stats.push(format!("{} left", format_duration(eta)));
                    }
                }
                if let Some(r) = &j.report {
                    stats.push(format!("took {}", format_duration(r.elapsed)));
                    if r.skipped > 0 {
                        stats.push(format!("{} skipped", r.skipped));
                    }
                }
                let failures: Vec<SharedString> = j.report.as_ref().map(|r| r.failures.iter().map(|f| SharedString::from(format!("{} — {}", f.source.display(), f.message))).collect()).unwrap_or_default();
                let detail = match p.state {
                    JobState::Queued => "Waiting for other operations to finish".to_string(),
                    JobState::Paused => format!("Paused · {}", p.current),
                    JobState::WaitingConflict => "Waiting for your decision about a conflict".to_string(),
                    JobState::Running => p.current.clone(),
                    JobState::Done => "Finished".into(),
                    JobState::DoneWithErrors => match &j.report {
                        Some(r) if r.did_nothing() => format!("Nothing was changed: {}", r.failures[0].message.trim_end_matches('.')),
                        _ => "Finished with problems".into(),
                    },
                    JobState::Cancelled => "Cancelled".into(),
                    JobState::Failed => "Failed".into(),
                };
                JobRow { id: p.id as i32, title: p.title.as_str().into(), detail: detail.into(), progress: p.fraction(), state: p.state.ui_code(), stats: stats.join("  ·  ").into(), failures: vec_model(failures) }
            })
            .collect();
        let active: Vec<&JobView> = self.job_views.iter().filter(|j| !j.progress.state.is_finished()).collect();
        let n = active.len();
        let overall = if n == 0 {
            -1.0
        } else {
            let fr: Vec<f32> = active.iter().map(|j| j.progress.fraction()).filter(|f| *f >= 0.0).collect();
            if fr.is_empty() { -1.0 } else { fr.iter().sum::<f32>() / fr.len() as f32 }
        };
        let summary = if n == 0 {
            if self.job_views.is_empty() { "No operations".to_string() } else { "All operations finished".to_string() }
        } else if n == 1 {
            active[0].progress.title.clone()
        } else {
            format!("{n} operations running")
        };
        ops.set_jobs(super::renew(ops.get_jobs(), rows, |j| j.id));
        ops.set_active_count(n as i32);
        ops.set_overall_progress(overall);
        ops.set_summary(summary.into());
    }

    pub fn cancel_job(&mut self, id: u64) {
        if self.cancel_side_job(id) {
            return;
        }
        // A job waiting on a conflict prompt is cancelled through its reply.
        if let Some(pos) = self.conflicts.iter().position(|c| c.job == id) {
            let c = self.conflicts.remove(pos).unwrap();
            let _ = c.reply.send((ConflictChoice::CancelJob, false));
            self.show_next_conflict();
        }
        self.jobs.cancel(id);
    }

    pub fn retry_job(&mut self, id: u64) {
        let Some(r) = self.job_views.iter().find(|j| j.progress.id == id).and_then(|j| j.report.clone()) else { return };
        // The new attempt takes the place of this one in the list.
        self.job_views.retain(|j| j.progress.id != id);
        // Group failed items by destination folder.
        let mut groups: Vec<(Option<PathBuf>, Vec<PathBuf>)> = Vec::new();
        for f in r.failures.iter().filter(|f| !f.source.as_os_str().is_empty()) {
            match groups.iter_mut().find(|(d, _)| *d == f.dest_dir) {
                Some((_, v)) => v.push(f.source.clone()),
                None => groups.push((f.dest_dir.clone(), vec![f.source.clone()])),
            }
        }
        for (dest, sources) in groups {
            self.submit_job(JobSpec::new(r.spec.kind, sources, dest.or(r.spec.dest.clone()), r.spec.policy));
        }
    }

    pub fn clear_finished_jobs(&mut self) {
        self.job_views.retain(|j| !j.progress.state.is_finished());
        self.refresh_jobs_ui();
    }

    // ---- conflicts -------------------------------------------------------------------

    pub fn on_conflict(&mut self, c: ConflictRequest) {
        self.conflicts.push_back(c);
        if !self.ui().global::<Dialogs>().get_conflict_visible() {
            self.show_next_conflict();
        }
    }

    fn describe_item(path: &Path) -> String {
        match std::fs::symlink_metadata(path) {
            Ok(md) if md.is_dir() => format!("Folder\nModified {}\n{}", format_datetime(md.modified().ok()), path.display()),
            Ok(md) => format!("{}\nModified {}\n{}", format_size(md.len()), format_datetime(md.modified().ok()), path.display()),
            Err(_) => path.display().to_string(),
        }
    }

    fn show_next_conflict(&mut self) {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        let Some(c) = self.conflicts.front() else {
            d.set_conflict_visible(false);
            return;
        };
        d.set_conflict_name(display_name(&c.target).into());
        d.set_conflict_source(Self::describe_item(&c.source).into());
        let mut target = Self::describe_item(&c.target);
        if !c.target_recyclable {
            target.push_str("\n⚠ This drive has no Recycle Bin: Replace deletes this permanently.");
        }
        d.set_conflict_target(target.into());
        d.set_conflict_remaining(if self.conflicts.len() > 1 { format!("{} waiting", self.conflicts.len()) } else { String::new() }.into());
        d.set_conflict_apply_all(false);
        d.set_conflict_visible(true);
        self.window_opened();
    }

    pub fn conflict_result(&mut self, choice: i32) {
        let ui = self.ui();
        let all = ui.global::<Dialogs>().get_conflict_apply_all();
        let choice = match choice {
            1 => ConflictChoice::KeepBoth,
            2 => ConflictChoice::Replace,
            3 => ConflictChoice::CancelJob,
            _ => ConflictChoice::Skip,
        };
        if let Some(c) = self.conflicts.pop_front() {
            let _ = c.reply.send((choice, all));
        }
        ui.global::<Dialogs>().set_conflict_visible(false);
        self.show_next_conflict();
        if self.conflicts.is_empty() {
            self.request_list_focus();
        }
    }

    // ---- history and undo ---------------------------------------------------------

    pub fn record(&mut self, kind: OpKind, summary: String, effects: Vec<Effect>) -> u64 {
        let time = SystemTime::now();
        self.follow_moves(&effects);
        let id = self.db.add_history(time, kind, &summary, &effects);
        self.history.insert(0, OpRecord { id, time, kind, summary, effects, undone: false });
        self.history.truncate(200);
        self.latest_op = None; // what was just done is the newest
        self.refresh_history_rows();
        id
    }

    fn record_report(&mut self, r: &JobReport, summary: &str) -> u64 {
        let kind = if r.spec.label.as_deref().is_some_and(|l| l.starts_with("Undo")) { OpKind::Undo } else { OpKind::from_job(r.spec.kind) };
        self.record(kind, summary.to_string(), r.effects.clone())
    }

    pub fn refresh_history_rows(&mut self) {
        let ui = self.ui();
        let rows: Vec<HistoryRow> = self
            .history
            .iter()
            .map(|h| {
                let (undoable, note) = h.undo_status();
                HistoryRow { id: h.id as i32, when: cairn::util::format_clock(h.time).into(), summary: h.summary.as_str().into(), undoable, undone: h.undone, note: note.into() }
            })
            .collect();
        let ops = ui.global::<OpsData>();
        ops.set_history(super::renew(ops.get_history(), rows, |h| h.id));
    }

    pub fn undo_latest(&mut self) {
        // A file is gone before its deletion is in the history. Undoing now
        // would undo the operation before it, so wait for the newest one.
        if let Some(op) = self.latest_op {
            if !std::mem::replace(&mut self.undo_waits, true) {
                slint::Timer::single_shot(Duration::from_secs(3), move || {
                    super::with_app(move |a| {
                        if a.latest_op == Some(op) && std::mem::take(&mut a.undo_waits) {
                            a.toast("The last operation is still running. Undo it when it has finished, or cancel it under Operations.", 0, Some(("Operations", ToastAction::OpenOperations)));
                        }
                    })
                });
            }
            return;
        }
        // One after the other: the older operation may need what the undo at
        // work is just bringing back.
        if self.undoing > 0 {
            self.undo_waits = true;
            return;
        }
        let Some(id) = self.history.iter().find(|h| h.undo_status().0).map(|h| h.id) else {
            self.toast("Nothing to undo.", 0, None);
            return;
        };
        self.undo(id);
    }

    pub fn undo(&mut self, id: u64) {
        let Some(rec) = self.history.iter().find(|h| h.id == id).cloned() else { return };
        let plan = match history::plan_undo(&rec) {
            Ok(p) => p,
            Err(e) => {
                self.error(format!("Can't undo: {e}"));
                return;
            }
        };
        let job = plan.job.clone();
        let summary = rec.summary.clone();
        let mut folders: Vec<PathBuf> = Vec::new();
        for e in &rec.effects {
            match e {
                Effect::Created(p) | Effect::Deleted(p) => folders.extend(p.parent().map(Path::to_path_buf)),
                Effect::Moved { from, to } => {
                    folders.extend(from.parent().map(Path::to_path_buf));
                    folders.extend(to.parent().map(Path::to_path_buf));
                }
                Effect::Recycled { original, .. } => folders.extend(original.parent().map(Path::to_path_buf)),
                Effect::Replaced { target, .. } => folders.extend(target.parent().map(Path::to_path_buf)),
            }
        }
        // Undoing halfway would be worse than not at all.
        folders.sort();
        folders.dedup();
        if let Some(d) = folders.iter().take(20).find(|d| cairn::fs::blocked::blocks(d)).cloned() {
            return self.explain_blocked(&d);
        }
        // Mark as undone up front so it can't be triggered twice.
        self.db.mark_undone(id);
        if let Some(h) = self.history.iter_mut().find(|h| h.id == id) {
            h.undone = true;
        }
        self.refresh_history_rows();
        self.undoing += 1;
        std::thread::spawn(move || {
            cairn::platform::thumbs::com_init(true);
            let problems = history::run_direct(&plan);
            let back: Vec<Effect> = rec.effects.iter().filter_map(|e| if let Effect::Moved { from, to } = e { Some(Effect::Moved { from: to.clone(), to: from.clone() }) } else { None }).collect();
            post(move |app| {
                app.follow_moves(&back);
                let back: Vec<(PathBuf, PathBuf)> = back.into_iter().filter_map(|e| if let Effect::Moved { from, to } = e { Some((from, to)) } else { None }).collect();
                app.follow_folders(&back);
                app.watch_again();
                if let Some(spec) = job {
                    app.submit_job(spec);
                }
                // An operation begun meanwhile is still the newest.
                let newest = app.latest_op;
                app.record(OpKind::Undo, format!("Undid: {summary}"), vec![]);
                app.latest_op = newest;
                app.undoing -= 1;
                app.undo_if_waiting();
                app.refresh_folders(&folders);
                if problems.is_empty() {
                    app.toast(format!("Undid: {summary}"), 1, None);
                } else {
                    app.toast(format!("Partly undone: {}", problems[0]), 2, None);
                }
            });
        });
    }

    pub fn toast_action_clicked(&mut self) {
        self.ui().global::<Dialogs>().set_toast_visible(false);
        match self.toast_action.take() {
            Some(ToastAction::Undo(id)) => self.undo(id),
            Some(ToastAction::Command(id)) => self.run_command(id),
            Some(ToastAction::Retry(id)) => self.retry_job(id),
            Some(ToastAction::OpenOperations) => {
                let ui = self.ui();
                let o = ui.global::<OpsData>();
                o.set_drawer_open(true);
                o.set_drawer_tab(0);
            }
            None => {}
        }
    }

    // ---- drag and drop ------------------------------------------------------------

    fn drag_sources(&self, data: &slint::DataTransfer) -> Vec<PathBuf> {
        if let Some(token) = data.user_data().and_then(|u| u.downcast::<DragToken>().ok()) {
            let model = &self.panes[token.pane].model;
            if model.is_row_selected(token.row) {
                return model.selected_paths();
            }
            return model.path_at(token.row).into_iter().collect();
        }
        data.file_paths().map(|it| it.map(Path::to_path_buf).collect()).unwrap_or_default()
    }

    fn decide_drop(&mut self, target: &Path, sources: &[PathBuf]) -> DragAction {
        if sources.is_empty() || !target.is_dir() {
            self.set_drag_label(String::new());
            return DragAction::None;
        }
        // No-ops and impossible drops.
        if sources.iter().any(|s| paths::eq_ignore_case(s, target) || (s.is_dir() && paths::is_within(target, s))) || sources.iter().all(|s| s.parent().is_some_and(|p| paths::eq_ignore_case(p, target))) {
            self.set_drag_label(String::new());
            return DragAction::None;
        }
        let (ctrl, shift) = shell::modifier_keys();
        let copy = if ctrl {
            true
        } else if shift {
            false
        } else {
            !paths::same_volume(&sources[0], target)
        };
        let name = display_name(target);
        let n = sources.len();
        let what = if n == 1 { String::new() } else { format!("{n} items ") };
        self.set_drag_label(if copy { format!("Copy {what}to {name}") } else { format!("Move {what}to {name}") });
        if copy { DragAction::Copy } else { DragAction::Move }
    }

    pub fn set_drag_label(&self, s: String) {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        if d.get_drag_label() != s.as_str() {
            d.set_drag_label(s.into());
        }
    }

    /// Files dropped on an open archive are added to it.
    fn dropping_into_archive(&self, p: usize, data: &slint::DataTransfer) -> Option<(Vec<PathBuf>, String)> {
        let (path, inner) = self.panes[p].tab().archive_dir()?;
        let own = data.user_data().and_then(|u| u.downcast::<DragToken>().ok()).is_some_and(|t| t.pane == p);
        let files = self.drag_sources(data);
        (!own && !files.is_empty() && cairn::fs::archive::detect(path)?.editable()).then(|| (files, inner.to_string()))
    }

    fn drop_target_for_row(&self, p: usize, row: i32) -> Option<PathBuf> {
        if row < 0 {
            return self.panes[p].current_folder();
        }
        let e = self.panes[p].model.entry_at(row as usize)?;
        if e.is_dir { Some(e.path) } else { None }
    }

    pub fn drop_action_for_row(&mut self, p: usize, row: i32, data: &slint::DataTransfer) -> DragAction {
        if let Some((files, _)) = self.dropping_into_archive(p, data) {
            self.set_drag_label(format!("Add {} to the archive", if files.len() == 1 { "1 item".into() } else { format!("{} items", files.len()) }));
            return DragAction::Copy;
        }
        let Some(target) = self.drop_target_for_row(p, row) else { return DragAction::None };
        let sources = self.drag_sources(data);
        self.decide_drop(&target, &sources)
    }

    pub fn drop_action_for_path(&mut self, path: &Path, data: &slint::DataTransfer) -> DragAction {
        let sources = self.drag_sources(data);
        self.decide_drop(path, &sources)
    }

    pub fn dropped_on_row(&mut self, p: usize, row: i32, data: &slint::DataTransfer) -> DragAction {
        if let Some((files, inner)) = self.dropping_into_archive(p, data) {
            self.set_drag_label(String::new());
            self.activate_pane(p);
            self.archive_add(files, &inner);
            return DragAction::Copy;
        }
        let Some(target) = self.drop_target_for_row(p, row) else { return DragAction::None };
        self.dropped_on_path(&target, data)
    }

    pub fn dropped_on_path(&mut self, target: &Path, data: &slint::DataTransfer) -> DragAction {
        let sources = self.drag_sources(data);
        let action = self.decide_drop(target, &sources);
        self.set_drag_label(String::new());
        let kind = match action {
            DragAction::Copy => JobKind::Copy,
            DragAction::Move => JobKind::Move,
            _ => return DragAction::None,
        };
        self.submit_job(JobSpec::new(kind, sources, Some(target.to_path_buf()), self.conflict_policy()));
        action
    }

    pub fn drag_ended(&mut self) {
        self.set_drag_label(String::new());
    }

    /// Files dropped onto the window from another program (winit event).
    pub fn external_drop(&mut self, files: Vec<PathBuf>) {
        if let Some(inner) = self.pane().tab().archive_dir().map(|(_, i)| i.to_string()) {
            return self.archive_add(files, &inner);
        }
        let Some(dest) = self.pane().current_folder() else {
            self.error("Open a folder to drop files into.");
            return;
        };
        let files: Vec<PathBuf> = files.into_iter().filter(|f| !f.parent().is_some_and(|p| paths::eq_ignore_case(p, &dest))).collect();
        if files.is_empty() {
            return;
        }
        let (ctrl, shift) = shell::modifier_keys();
        let copy = ctrl || (!shift && !paths::same_volume(&files[0], &dest));
        let spec = JobSpec::new(if copy { JobKind::Copy } else { JobKind::Move }, files, Some(dest), self.conflict_policy());
        let title = describe(&spec);
        self.submit_job(spec);
        self.toast(title, 0, None);
    }

    // ---- misc ------------------------------------------------------------------------

    pub fn pin_selection(&mut self) {
        let mut targets: Vec<PathBuf> = self.selection().into_iter().filter(|e| e.is_dir).map(|e| e.path).collect();
        if targets.is_empty() {
            targets.extend(self.pane().current_folder());
        }
        for t in &targets {
            self.db.add_bookmark(t, &display_name(t));
        }
        if !targets.is_empty() {
            self.refresh_home();
            self.toast(format!("Pinned {} to Quick access", if targets.len() == 1 { format!("\"{}\"", display_name(&targets[0])) } else { format!("{} folders", targets.len()) }), 1, None);
        }
    }

    pub fn open_terminal(&mut self) {
        let dir = self.pane().current_folder().or_else(|| self.pane().tab().location().path().map(Path::to_path_buf));
        let Some(dir) = dir else {
            self.error("Open a folder first.");
            return;
        };
        let kind = shell::Terminal::from_index(self.settings.terminal);
        if let Err(e) = shell::open_terminal(kind, &dir, &self.settings.terminal_custom) {
            self.error(e);
        }
    }

    pub fn calc_folder_sizes(&mut self) {
        let p = self.active;
        let mut dirs: Vec<PathBuf> = self.selection().into_iter().filter(|e| e.is_dir).map(|e| e.path).collect();
        if dirs.is_empty() {
            dirs = self.panes[p].model.entries_snapshot().into_iter().filter(|e| e.is_dir).map(|e| e.path).collect();
        }
        if dirs.is_empty() {
            return;
        }
        let n = dirs.len();
        self.toast(format!("Calculating the size of {}…", if n == 1 { "1 folder".to_string() } else { format!("{n} folders") }), 0, None);
        std::thread::spawn(move || {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            for d in dirs {
                let (bytes, _) = cairn::fs::jobs::measure(&d, &cancel);
                post(move |app| {
                    for pane in &app.panes {
                        pane.model.set_dir_size(&d, bytes);
                    }
                    app.update_status(app.active);
                });
            }
        });
    }
}
