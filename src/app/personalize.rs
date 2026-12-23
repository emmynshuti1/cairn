//! Loading and saving the options under Settings → Personalize, Layout &
//! startup, and the shortcut that opens Cairn from anywhere.

use slint::{ComponentHandle, SharedString};

use super::{post, vec_model, App};
use crate::*;

/// What "Reset look" forgets.
const LOOK_KEYS: [&str; 13] =
    ["theme", "theme-dark", "theme-light", "accent", "folder-colour", "system-icons", "layout.grid-icon", "ui-font", "text-size", "corners", "compact", "wallpaper", "wallpaper-strength"];

impl App {
    pub fn init_personalization(&mut self) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        let db = &self.db;
        let text = |k: &str| SharedString::from(db.get(k).unwrap_or_default());
        p.set_folder_colour(db.get_i32("folder-colour", 0));
        p.set_ui_font(text("ui-font"));
        p.set_text_size(db.get_i32("text-size", 13).clamp(10, 20));
        p.set_corners(db.get_i32("corners", 1));
        p.set_wheel_icons(db.get_bool("wheel-icons", false));
        p.set_wallpaper(text("wallpaper"));
        p.set_wallpaper_strength(db.get_f32("wallpaper-strength", 0.2));
        p.set_window_start(db.get_i32("window-start", 0));
        p.set_start_page(db.get_i32("start-page", if db.get_bool("restore-session", true) { 0 } else { 1 }));
        p.set_start_folder(text("start-folder"));
        p.set_user_name(text("user-name"));
        p.set_sidebar_right(db.get_bool("layout.sidebar-right", false));
        p.set_side_quick(db.get_bool("side.quick", true));
        p.set_side_drives(db.get_bool("side.drives", true));
        p.set_side_workspaces(db.get_bool("side.workspaces", true));
        p.set_side_tools(db.get_bool("side.tools", true));
        p.set_home_quick(db.get_bool("home.quick", true));
        p.set_home_drives(db.get_bool("home.drives", true));
        p.set_home_recent(db.get_bool("home.recent", true));
        p.set_home_workspaces(db.get_bool("home.workspaces", true));
        p.set_home_tips(db.get_bool("home.tips", true));
        p.set_home_scene(db.get_bool("home.scene", true));
        p.set_home_continue(db.get_bool("home.continue", true));
        p.set_show_statusbar(db.get_bool("layout.statusbar", true));
        p.set_term_scheme(db.get_i32("terminal-colours", 0));
        p.set_terminal_font(text("terminal-font"));
        p.set_terminal_font_size(db.get_f32("terminal-font-size", 12.5));
        p.set_hotkey_supported(cairn::platform::hotkey::SUPPORTED);
        ui.global::<Theme>().set_mono_family(cairn::platform::shell::default_mono_font().into());
        self.apply_theme();
        if !p.get_wallpaper().is_empty() {
            self.load_wallpaper();
        }
    }

    /// Fills parts of Settings that take a moment to collect (fonts, shells).
    /// Called when the Settings page opens.
    pub fn prepare_settings(&mut self) {
        self.refresh_terminal_prefs();
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        if cairn::platform::hotkey::SUPPORTED {
            p.set_global_hotkey(cairn::platform::hotkey::current().unwrap_or_default().into());
            p.set_replace_win_e(cairn::platform::hotkey::win_e_taken());
        }
        use slint::Model;
        if p.get_fonts().row_count() > 1 {
            return;
        }
        // Until the full list arrives: the default and the current choice.
        let short = |chosen: SharedString| vec_model([SharedString::from("System default"), chosen].into_iter().filter(|f| !f.is_empty()).collect());
        p.set_fonts(short(p.get_ui_font()));
        p.set_mono_fonts(short(p.get_terminal_font()));
        std::thread::spawn(|| {
            let (all, mono) = cairn::preview::scene::font_families();
            post(move |app| {
                let ui = app.ui();
                let p = ui.global::<Prefs>();
                let list = |v: Vec<String>| vec_model(std::iter::once("System default".to_string()).chain(v).map(SharedString::from).collect());
                p.set_fonts(list(all));
                p.set_mono_fonts(list(mono));
            });
        });
    }

    pub fn personal_setting_changed(&mut self, key: &str) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        match key {
            "folder-colour" => {
                self.db.set(key, &p.get_folder_colour().to_string());
                self.apply_theme();
            }
            "ui-font" => {
                self.db.set(key, &p.get_ui_font());
                self.apply_theme();
            }
            "text-size" => {
                self.db.set(key, &p.get_text_size().to_string());
                self.apply_theme();
                // Columns and crumbs are measured in text.
                for i in 0..self.panes.len() {
                    self.sync_columns(i);
                    self.sync_pane(i);
                }
            }
            "zoom" => self.set_zoom(p.get_zoom_wanted()),
            "wheel-icons" => self.db.set_bool(key, p.get_wheel_icons()),
            "corners" => {
                self.db.set(key, &p.get_corners().to_string());
                self.apply_theme();
            }
            "grid-icon" => self.db.set("layout.grid-icon", &ui.global::<LayoutData>().get_grid_icon().to_string()),
            "wallpaper" => {
                self.db.set(key, &p.get_wallpaper());
                self.load_wallpaper();
            }
            "wallpaper-strength" => {
                self.db.set(key, &p.get_wallpaper_strength().to_string());
                self.apply_theme();
            }
            "window-start" => self.db.set(key, &p.get_window_start().to_string()),
            "start-page" => {
                self.db.set(key, &p.get_start_page().to_string());
                if p.get_start_page() == 2 && p.get_start_folder().is_empty() {
                    if let Some(home) = cairn::platform::shell::known_folder(cairn::platform::shell::KnownFolder::Home) {
                        p.set_start_folder(home.to_string_lossy().to_string().into());
                        self.db.set("start-folder", &p.get_start_folder());
                    }
                }
            }
            "start-folder" => self.db.set(key, p.get_start_folder().trim().trim_matches('"')),
            "user-name" => {
                self.db.set(key, &p.get_user_name());
                self.refresh_home();
            }
            "layout" => {
                for (k, v) in [
                    ("layout.sidebar-right", p.get_sidebar_right()),
                    ("side.quick", p.get_side_quick()),
                    ("side.drives", p.get_side_drives()),
                    ("side.workspaces", p.get_side_workspaces()),
                    ("side.tools", p.get_side_tools()),
                    ("home.quick", p.get_home_quick()),
                    ("home.drives", p.get_home_drives()),
                    ("home.recent", p.get_home_recent()),
                    ("home.workspaces", p.get_home_workspaces()),
                    ("home.tips", p.get_home_tips()),
                    ("home.scene", p.get_home_scene()),
                    ("home.continue", p.get_home_continue()),
                    ("layout.statusbar", p.get_show_statusbar()),
                ] {
                    self.db.set_bool(k, v);
                }
            }
            "terminal-colours" => {
                self.db.set(key, &p.get_term_scheme().to_string());
                self.refresh_terminal_colours();
            }
            "terminal-font" => self.db.set(key, &p.get_terminal_font()),
            "terminal-font-size" => self.db.set(key, &p.get_terminal_font_size().to_string()),
            "global-hotkey" => self.apply_global_hotkey(""),
            "replace-win-e" => {
                let on = p.get_replace_win_e();
                match cairn::platform::hotkey::take_win_e(on) {
                    Ok(()) => self.toast(if on { "Win+E now opens Cairn." } else { "Win+E opens File Explorer again." }, 1, None),
                    Err(e) => {
                        p.set_replace_win_e(!on);
                        self.error(format!("Couldn't change Win+E: {e}"));
                    }
                }
            }
            _ => self.access_setting_changed(key),
        }
    }

    pub fn record_global_hotkey(&mut self, chord: &str) {
        self.ui().global::<Prefs>().set_recording_global(false);
        self.apply_global_hotkey(chord);
    }

    fn apply_global_hotkey(&mut self, chord: &str) {
        match cairn::platform::hotkey::set(chord) {
            Ok(()) => {
                self.toast(if chord.is_empty() { "The shortcut was removed.".to_string() } else { format!("{chord} now opens Cairn from anywhere.") }, 1, None);
            }
            Err(e) => self.error(e),
        }
        self.ui().global::<Prefs>().set_global_hotkey(cairn::platform::hotkey::current().unwrap_or_default().into());
    }

    pub fn pick_wallpaper(&mut self) {
        use super::picker::{Ask, Want};
        use cairn::platform::shell::{known_folder, KnownFolder};
        let ask = Ask::new(Want::File, "Choose a background picture", "Use this picture").types(&[("Pictures", &["png", "jpg", "jpeg", "bmp", "webp", "gif", "tif", "tiff"])]).dir(known_folder(KnownFolder::Pictures));
        self.pick(ask, |a, v| {
            if let Some(path) = v.first() {
                a.ui().global::<Prefs>().set_wallpaper(path.to_string_lossy().to_string().into());
                a.personal_setting_changed("wallpaper");
            }
        });
    }

    pub fn reset_personalization(&mut self) {
        for k in LOOK_KEYS {
            self.db.remove(k);
        }
        self.settings.theme = 0;
        self.settings.system_icons = false;
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        p.set_theme(0);
        p.set_system_icons(false);
        p.set_compact(false);
        p.set_has_wallpaper(false);
        ui.global::<LayoutData>().set_grid_icon(72.0);
        self.init_personalization();
        self.reapply_view_options();
        self.toast("Cairn looks like new again.", 1, None);
    }
}
