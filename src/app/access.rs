//! Settings → Accessibility: contrast, motion, focus, reading aloud.

use slint::ComponentHandle;

use super::App;
use crate::*;

/// Parts of the window F6 goes through.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Region {
    Left,
    Right,
    Terminal,
    Sidebar,
    Bar,
}

impl App {
    pub fn init_access(&mut self) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        let db = &self.db;
        p.set_contrast(db.get_i32("contrast", 0));
        p.set_reduce_motion(db.get_bool("reduce-motion", false));
        p.set_bold_text(db.get_bool("bold-text", false));
        p.set_roomy(db.get_bool("roomy", false));
        p.set_safe_colours(db.get_bool("safe-colours", false));
        p.set_system_text(db.get_bool("system-text", true));
        p.set_single_click(db.get_bool("single-click", false));
        p.set_message_time(db.get_i32("message-time", 0));
        p.set_speak_selection(db.get_bool("speak-selection", false));
        p.set_opening(db.get_i32("opening", 0));
        self.apply_motion();
    }

    /// Movement is off when either Cairn or the system says so, and in the
    /// pictures and checks that Cairn takes of itself.
    pub fn apply_motion(&self) {
        let ui = self.ui();
        let on = !ui.global::<Prefs>().get_reduce_motion() && cairn::platform::shell::animations_on() && !self.still;
        ui.global::<Motion>().set_on(on);
    }

    /// High contrast: chosen here, or taken over from the system.
    pub fn high_contrast(&self) -> bool {
        match self.ui().global::<Prefs>().get_contrast() {
            1 => true,
            2 => false,
            _ => cairn::platform::shell::high_contrast(),
        }
    }

    pub fn access_setting_changed(&mut self, key: &str) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        match key {
            "contrast" => self.db.set(key, &p.get_contrast().to_string()),
            "message-time" => self.db.set(key, &p.get_message_time().to_string()),
            "opening" => self.db.set(key, &p.get_opening().to_string()),
            "reduce-motion" => self.db.set_bool(key, p.get_reduce_motion()),
            "bold-text" => self.db.set_bool(key, p.get_bold_text()),
            "roomy" => self.db.set_bool(key, p.get_roomy()),
            "safe-colours" => self.db.set_bool(key, p.get_safe_colours()),
            "system-text" => self.db.set_bool(key, p.get_system_text()),
            "single-click" => self.db.set_bool(key, p.get_single_click()),
            "speak-selection" => {
                self.db.set_bool(key, p.get_speak_selection());
                if p.get_speak_selection() {
                    self.say("Cairn reads aloud what you select.");
                } else {
                    cairn::platform::speech::say("");
                }
            }
            _ => return,
        }
        self.apply_motion();
        self.apply_theme();
        if matches!(key, "roomy" | "system-text") {
            for i in 0..self.panes.len() {
                self.sync_columns(i);
                self.sync_pane(i);
            }
        }
    }

    // ---- reading aloud --------------------------------------------------------

    pub fn say(&mut self, text: &str) {
        if !cairn::platform::speech::say(text) {
            self.error("This computer has no voice for reading aloud. On Linux, install \"speech-dispatcher\".");
        }
    }

    /// What is selected, in words; without a selection, the folder.
    pub fn in_words(&self) -> String {
        let pane = self.pane();
        let sel = pane.model.selected_entries();
        match sel.as_slice() {
            [] => format!("{}. {}", pane.tab().location().title(), self.status_text(self.active)),
            [e] => {
                let mut s = e.name.clone();
                s.push_str(". ");
                s.push_str(&e.kind_label());
                if !e.is_dir {
                    s.push_str(&format!(". {}", cairn::util::format_size(e.size)));
                }
                if let Some(m) = e.modified {
                    s.push_str(&format!(". Changed {}", cairn::util::format_relative(m, std::time::SystemTime::now())));
                }
                s
            }
            many => format!("{} items selected.", many.len()),
        }
    }

    /// The command: reads what is selected, or stops.
    pub fn read_aloud(&mut self) {
        let now = std::time::Instant::now();
        let words = self.in_words();
        if self.spoken.as_ref().is_some_and(|(w, at)| *w == words && now.duration_since(*at).as_secs() < 20) {
            self.spoken = None;
            cairn::platform::speech::say("");
            return;
        }
        self.spoken = Some((words.clone(), now));
        self.say(&words);
    }

    /// Called whenever the selection may have changed.
    pub fn speak_selection(&mut self) {
        if !self.ui().global::<Prefs>().get_speak_selection() || self.pane().model.selection_count() == 0 {
            return;
        }
        let words = self.in_words();
        if self.spoken.as_ref().is_none_or(|(w, _)| *w != words) {
            self.spoken = Some((words.clone(), std::time::Instant::now()));
            cairn::platform::speech::say(&words);
        }
    }

    // ---- F6 -------------------------------------------------------------------

    /// F6 and Shift+F6: from the files to the terminal, the sidebar, the
    /// command bar and back.
    pub fn next_region(&mut self, back: bool) {
        let ui = self.ui();
        let f = ui.global::<FocusRequest>();
        let mut all = vec![Region::Left];
        if self.split {
            all.push(Region::Right);
        }
        if ui.global::<TermData>().get_visible() {
            all.push(Region::Terminal);
        }
        if ui.global::<LayoutData>().get_sidebar_visible() {
            all.push(Region::Sidebar);
        }
        all.push(Region::Bar);
        let here = match f.get_region() {
            1 => Region::Terminal,
            2 => Region::Sidebar,
            3 => Region::Bar,
            _ if self.active == 1 => Region::Right,
            _ => Region::Left,
        };
        let at = all.iter().position(|r| *r == here).unwrap_or(0);
        let to = all[(at + if back { all.len() - 1 } else { 1 }) % all.len()];
        match to {
            Region::Left | Region::Right => {
                self.activate_pane(if to == Region::Right { 1 } else { 0 });
                self.request_list_focus();
            }
            Region::Terminal => ui.global::<TermData>().set_focus_token(ui.global::<TermData>().get_focus_token() + 1),
            Region::Sidebar | Region::Bar => {
                f.set_region(if to == Region::Sidebar { 2 } else { 3 });
                f.set_region_token(f.get_region_token() + 1);
            }
        }
    }

    /// How many of Cairn's own windows are open, for the check of itself.
    #[cfg(feature = "walk")]
    pub fn windows_open(&self, ui: &AppWindow) -> usize {
        let (o, d) = (ui.global::<Overlays>(), ui.global::<Dialogs>());
        [o.get_any(), ui.global::<ColumnMenu>().get_visible(), d.get_rename_visible(), d.get_runner_visible(), d.get_palette_visible(), d.get_input_visible(), d.get_confirm_visible(), d.get_conflict_visible()].iter().filter(|x| **x).count()
    }

    /// Escape in one of Cairn's own windows while a button there has the
    /// keyboard.
    pub fn escape_top(&mut self) {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        // Called while Cairn's state is in use: on the next turn.
        let ui2 = ui.clone_strong();
        let (confirm, conflict, input, rename, runner, palette) = (d.get_confirm_visible(), d.get_conflict_visible(), d.get_input_visible(), d.get_rename_visible(), d.get_runner_visible(), d.get_palette_visible());
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            let b = ui2.global::<Bridge>();
            if confirm {
                b.invoke_confirm_result(false);
            } else if conflict {
                b.invoke_conflict_result(0);
            } else if input {
                b.invoke_input_result(false, "".into());
            } else if rename {
                b.invoke_rename_dialog_result(false);
            } else if runner {
                b.invoke_runner_close();
            } else if palette {
                b.invoke_palette_close();
            } else if ui2.global::<ColumnMenu>().get_visible() {
                super::with_app(|a| a.column_menu_action("close", ""));
            } else {
                // The one on top first.
                let o = ui2.global::<Overlays>();
                if o.get_locks_visible() || o.get_note_visible() || o.get_tagnames_visible() {
                    o.invoke_escape();
                } else if o.get_password_visible() {
                    o.invoke_password_result(false, "".into());
                } else if o.get_picker_visible() {
                    ui2.global::<PickerData>().invoke_action("cancel".into());
                } else if o.get_props_visible() || o.get_newfile_visible() || o.get_tidy_visible() || o.get_compare_visible() || o.get_pack_visible() {
                    o.invoke_escape();
                } else if o.get_quick_visible() {
                    super::with_app(|a| a.quick_look());
                }
            }
        });
    }
}
