//! Controller for the built-in terminal panel: several shells side by side in
//! tabs, each with its own profile (PowerShell, Git Bash, Ubuntu, …).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelNotify, ModelTracker, SharedString};

use cairn::platform::{clipboard, shell};
use cairn::term::profiles::{self, Launch, Profile};
use cairn::term::screen::{Screen, Style, DEFAULT, RGB};
use cairn::term::{key_bytes, Pty, Session};

use super::theme::{self, TermScheme};
use super::{post, vec_model, App, ConfirmAction};
use crate::*;

/// Lines of the terminal (scrollback + screen), read from the Screen on demand.
pub struct TermModel {
    screen: Rc<RefCell<Screen>>,
    scheme: RefCell<TermScheme>,
    rows: std::cell::Cell<usize>,
    notify: ModelNotify,
}

impl TermModel {
    /// Tells the view what changed since the last call.
    fn refresh(&self) {
        let (total, rows) = {
            let s = self.screen.borrow();
            (s.total_lines(), s.rows)
        };
        let old = self.rows.get();
        if total != old {
            self.rows.set(total);
            if total > old && old > 0 {
                self.notify.row_added(old, total - old);
            } else {
                self.notify.reset();
                return;
            }
        }
        // The visible screen (and the line before it, which may have just
        // scrolled off) can change on every write.
        for r in total.saturating_sub(rows + 1)..total {
            self.notify.row_changed(r);
        }
    }

    fn colours(&self, st: &Style) -> (slint::Color, Option<slint::Color>) {
        let s = self.scheme.borrow();
        let pick = |c: i32, default: u32| -> u32 {
            match c {
                DEFAULT => default,
                c if c & RGB != 0 => (c & 0xFF_FFFF) as u32,
                c => s.ansi[(c as usize) & 15],
            }
        };
        // Bold basic colours are drawn bright, as most terminals do.
        let fg_code = if st.bold && (0..8).contains(&st.fg) { st.fg + 8 } else { st.fg };
        let (mut fg, mut bg) = (pick(fg_code, s.fg), pick(st.bg, s.bg));
        let mut has_bg = st.bg != DEFAULT;
        if st.inverse {
            std::mem::swap(&mut fg, &mut bg);
            has_bg = true;
        }
        if st.dim {
            fg = theme::mix(fg, s.bg, 0.4);
        }
        (theme::colour(fg), has_bg.then(|| theme::colour(bg)))
    }
}

impl Model for TermModel {
    type Data = TermLine;
    fn row_count(&self) -> usize {
        self.rows.get()
    }
    fn row_data(&self, row: usize) -> Option<TermLine> {
        let screen = self.screen.borrow();
        if row >= screen.total_lines() {
            return None;
        }
        let spans = screen
            .line_spans(row)
            .into_iter()
            .map(|s| {
                let (fg, bg) = self.colours(&s.style);
                TermSpan { text: s.text.into(), col: s.col as i32, cells: s.cells as i32, fg, bg: bg.unwrap_or_default(), bold: s.style.bold, underline: s.style.underline }
            })
            .collect();
        Some(TermLine { spans: vec_model(spans) })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

pub struct TermSession {
    session: Option<Session>,
    screen: Rc<RefCell<Screen>>,
    model: Rc<TermModel>,
    pub dir: PathBuf,
    pub profile: Profile,
    /// Unique per started shell, so output from an old one is ignored.
    pub id: u64,
    installing: bool,
}

/// All terminal tabs.
#[derive(Default)]
pub struct Terminals {
    pub tabs: Vec<TermSession>,
    pub active: usize,
    next_id: u64,
}

impl Terminals {
    fn current(&self) -> Option<&TermSession> {
        self.tabs.get(self.active)
    }
}

fn menu_item(id: String, title: String) -> MenuEntry {
    MenuEntry { icon: super::menus::icon(&id), id: id.into(), title: title.into(), shortcut: SharedString::default(), enabled: true, ..Default::default() }
}

fn menu_sep() -> MenuEntry {
    MenuEntry { separator: true, ..Default::default() }
}

impl App {
    fn term_dir(&self) -> PathBuf {
        self.pane()
            .current_folder()
            .or_else(|| shell::known_folder(shell::KnownFolder::Home))
            .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }))
    }

    pub fn term_profiles(&self) -> Vec<Profile> {
        profiles::detect(&self.settings.terminal_profiles)
    }

    /// Ctrl+` / toolbar: show or hide the panel (the shells keep running
    /// while hidden).
    pub fn toggle_terminal(&mut self) {
        let ui = self.ui();
        let td = ui.global::<TermData>();
        if td.get_visible() {
            td.set_visible(false);
            self.request_list_focus();
            return;
        }
        td.set_visible(true);
        if self.terms.tabs.is_empty() {
            self.term_new_default();
        } else {
            // Follow the folder the user is looking at.
            let dir = self.term_dir();
            if self.terms.current().is_some_and(|t| t.session.is_some() && t.dir != dir && t.profile.cd_command(&dir).is_some()) {
                self.term_cd(&dir);
            }
            self.term_show(self.terms.active);
        }
    }

    pub fn term_new_default(&mut self) {
        self.term_open_here(self.term_dir());
    }

    /// The usual shell in a new tab of the panel, in `dir`.
    pub fn term_open_here(&mut self, dir: PathBuf) {
        let list = self.term_profiles();
        match profiles::choose_default(&list, &self.settings.terminal_default).cloned() {
            Some(p) => self.term_open(p, dir),
            None => self.error("No shell was found on this computer."),
        }
    }

    /// Opens `profile` in a new tab.
    pub fn term_open(&mut self, profile: Profile, dir: PathBuf) {
        self.ui().global::<TermData>().set_visible(true);
        let s = self.spawn_session(profile, dir);
        self.terms.tabs.push(s);
        self.term_show(self.terms.tabs.len() - 1);
    }

    fn spawn_session(&mut self, profile: Profile, dir: PathBuf) -> TermSession {
        let (cols, rows) = self.term_size;
        self.terms.next_id += 1;
        let id = self.terms.next_id;
        let installing = !profile.installed();
        let screen = Rc::new(RefCell::new(Screen::new(cols as usize, rows as usize)));
        let total = screen.borrow().total_lines();
        let model = Rc::new(TermModel { screen: screen.clone(), scheme: RefCell::new(self.term_scheme()), rows: std::cell::Cell::new(total), notify: ModelNotify::default() });
        let on_output = move |bytes: Vec<u8>| post(move |app| app.term_output(id, &bytes));
        let on_exit = move || post(move |app| app.term_exited(id));
        let session = match &profile.launch {
            #[cfg(windows)]
            Launch::AzureCloudShell if !installing => Ok(Session::Cloud(cairn::platform::cloudshell::CloudShell::connect(cols, rows, on_output, on_exit))),
            _ => {
                let line = profile.install.clone().unwrap_or_else(|| profile.command_line(&dir));
                Pty::spawn(&line, &dir, cols, rows, on_output, on_exit).map(Session::Local)
            }
        };
        let session = match session {
            Ok(s) => Some(s),
            Err(e) => {
                screen.borrow_mut().feed(format!("\x1b[31m{e}\x1b[0m\r\n").as_bytes());
                model.refresh();
                None
            }
        };
        TermSession { session, screen, model, dir, profile, id, installing }
    }

    /// Makes tab `i` the visible one.
    pub fn term_show(&mut self, i: usize) {
        if self.terms.tabs.is_empty() {
            return;
        }
        self.terms.active = i.min(self.terms.tabs.len() - 1);
        self.fit_current_terminal();
        let ui = self.ui();
        let td = ui.global::<TermData>();
        if let Some(t) = self.terms.current() {
            td.set_lines(slint::ModelRc::from(t.model.clone() as Rc<dyn Model<Data = TermLine>>));
        }
        self.term_sync_tabs();
        self.term_sync_cursor();
        td.invoke_clear_selection();
        td.set_jump_token(td.get_jump_token() + 1);
        td.set_focus_token(td.get_focus_token() + 1);
    }

    /// Tells the visible shell how many columns and rows it has. Tabs in the
    /// background catch up when they are shown.
    fn fit_current_terminal(&self) {
        let (cols, rows) = self.term_size;
        let Some(t) = self.terms.current() else { return };
        let size = (t.screen.borrow().cols, t.screen.borrow().rows);
        if size != (cols as usize, rows as usize) {
            t.screen.borrow_mut().resize(cols as usize, rows as usize);
            if let Some(s) = &t.session {
                s.resize(cols, rows);
            }
        }
        t.model.refresh();
    }

    fn term_sync_tabs(&self) {
        let ui = self.ui();
        let td = ui.global::<TermData>();
        // Tabs with the same shell are numbered: "Ubuntu", "Ubuntu 2".
        let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut tabs = Vec::new();
        for (i, t) in self.terms.tabs.iter().enumerate() {
            let n = seen.entry(t.profile.id.as_str()).or_insert(0);
            *n += 1;
            let mut title = if t.installing { format!("Installing {}", t.profile.name) } else { t.profile.name.clone() };
            if *n > 1 {
                title.push_str(&format!(" {n}"));
            }
            let program = t.screen.borrow().title.clone();
            let detail = if program.is_empty() || program.ends_with(".exe") { format!("{title} — {}", t.dir.display()) } else { format!("{title} — {program}") };
            tabs.push(TermTab { title: title.into(), detail: detail.into(), running: t.session.is_some(), active: i == self.terms.active });
        }
        td.set_running(self.terms.current().is_some_and(|t| t.session.is_some()));
        td.set_tabs(super::renew(td.get_tabs(), tabs, |_| ()));
    }

    fn term_sync_cursor(&self) {
        let Some(t) = self.terms.current() else { return };
        let ui = self.ui();
        let td = ui.global::<TermData>();
        let s = t.screen.borrow();
        td.set_cursor_row((s.scrollback.len() + s.cy) as i32);
        td.set_cursor_col(s.cx as i32);
        td.set_cursor_visible(s.cursor_visible);
        td.set_takes_mouse(s.mouse > 0);
        td.set_full_screen(s.full_screen());
    }

    fn term_output(&mut self, id: u64, bytes: &[u8]) {
        let Some(i) = self.terms.tabs.iter().position(|t| t.id == id) else { return };
        let t = &self.terms.tabs[i];
        let old_title = t.screen.borrow().title.clone();
        t.screen.borrow_mut().feed(bytes);
        let replies = std::mem::take(&mut t.screen.borrow_mut().replies);
        if let (false, Some(s)) = (replies.is_empty(), &t.session) {
            let _ = s.write(&replies);
        }
        let retitled = t.screen.borrow().title != old_title;
        if i == self.terms.active {
            t.model.refresh();
            self.term_sync_cursor();
            let ui = self.ui();
            let td = ui.global::<TermData>();
            td.set_scroll_token(td.get_scroll_token() + 1);
        }
        if retitled {
            self.term_sync_tabs();
        }
    }

    fn term_exited(&mut self, id: u64) {
        let Some(i) = self.terms.tabs.iter().position(|t| t.id == id) else { return };
        let t = &mut self.terms.tabs[i];
        // Closing the console can wait for its output: not on the UI thread.
        if let Some(s) = t.session.take() {
            std::thread::spawn(move || drop(s));
        }
        let msg = if t.installing {
            format!("\r\n\x1b[90m[The installer has finished. Press Enter to open {}.]\x1b[0m\r\n", t.profile.name)
        } else {
            "\r\n\x1b[90m[The shell has ended. Press Enter to start it again, or close the tab.]\x1b[0m\r\n".to_string()
        };
        t.screen.borrow_mut().feed(msg.as_bytes());
        t.model.refresh();
        self.term_sync_tabs();
        self.term_sync_cursor();
    }

    pub fn term_close(&mut self, i: usize) {
        if i >= self.terms.tabs.len() {
            return;
        }
        let t = self.terms.tabs.remove(i);
        if let Some(s) = t.session {
            std::thread::spawn(move || drop(s));
        }
        if self.terms.active > i || self.terms.active >= self.terms.tabs.len() {
            self.terms.active = self.terms.active.saturating_sub(1);
        }
        if self.terms.tabs.is_empty() {
            let ui = self.ui();
            let td = ui.global::<TermData>();
            td.set_tabs(vec_model(vec![]));
            td.set_lines(vec_model(vec![]));
            td.set_running(false);
            td.set_visible(false);
            self.request_list_focus();
        } else {
            self.term_show(self.terms.active);
        }
    }

    pub fn term_cycle(&mut self, dir: i32) {
        let n = self.terms.tabs.len() as i32;
        if n == 0 {
            return self.toggle_terminal();
        }
        self.ui().global::<TermData>().set_visible(true);
        self.term_show((self.terms.active as i32 + dir).rem_euclid(n) as usize);
    }

    fn term_restart(&mut self) {
        let i = self.terms.active;
        let Some(t) = self.terms.tabs.get(i) else { return self.term_new_default() };
        let (mut profile, dir) = (t.profile.clone(), self.term_dir());
        if t.installing {
            // The shell may be installed now: look it up again.
            if let Some(p) = self.term_profiles().into_iter().find(|p| p.installed() && (p.id == profile.id || p.name == profile.name)) {
                profile = p;
            }
            if !profile.installed() {
                self.toast(format!("{} isn't ready yet. Windows may need a restart to finish installing it.", profile.name), 2, None);
                return;
            }
        }
        let s = self.spawn_session(profile, dir);
        let old = std::mem::replace(&mut self.terms.tabs[i], s);
        if let Some(s) = old.session {
            std::thread::spawn(move || drop(s));
        }
        self.term_show(i);
    }

    pub fn term_key(&mut self, text: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
        let lower = text.to_lowercase();
        let ui = self.ui();
        let td = ui.global::<TermData>();
        // Shortcuts that still apply while typing in the terminal. Ctrl+C
        // copies when text is selected, otherwise it interrupts.
        if ctrl && !alt {
            match lower.as_str() {
                "c" if shift || td.get_has_selection() => {
                    self.term_command("copy");
                    return true;
                }
                "v" => {
                    self.term_command("paste");
                    return true;
                }
                "w" if shift => {
                    self.term_close(self.terms.active);
                    return true;
                }
                _ => {}
            }
        }
        if let Some(chord) = super::commands::chord_from_key(text, ctrl, shift, alt) {
            let id = self.shortcuts.iter().find(|(_, c)| **c == chord).map(|(id, _)| *id);
            if let Some(id @ ("terminal-new" | "terminal-next" | "terminal-prev" | "terminal" | "fullscreen" | "palette")) = id {
                self.run_command(id);
                return true;
            }
            // Programs that fill the whole terminal use F6 themselves.
            if let Some(id @ ("switch-pane" | "switch-pane-back")) = id {
                if !td.get_full_screen() {
                    self.run_command(id);
                    return true;
                }
            }
        }
        let Some(t) = self.terms.current() else { return true };
        let Some(session) = &t.session else {
            if text == "\n" || text == "\r" {
                self.term_restart();
            }
            return true;
        };
        let app_cursor = t.screen.borrow().app_cursor;
        let Some(bytes) = key_bytes(text, ctrl, shift, alt, app_cursor) else { return false };
        if let Err(e) = session.write(&bytes) {
            self.error(format!("Terminal: {e}"));
        }
        td.invoke_clear_selection();
        td.set_jump_token(td.get_jump_token() + 1);
        true
    }

    /// The mouse, for programs that want it (mc, htop, vim…). Others that
    /// fill the screen (less, man) get the wheel as arrow keys.
    pub fn term_mouse(&mut self, button: u8, down: bool, moved: bool, col: usize, row: usize, held: u8) {
        let Some(t) = self.terms.current() else { return };
        let Some(session) = &t.session else { return };
        let s = t.screen.borrow();
        let Some(row) = row.checked_sub(s.scrollback.len()) else { return };
        let bytes = if s.mouse == 0 && button >= 64 && s.full_screen() {
            let key: &[u8] = match (button, s.app_cursor) {
                (64, true) => b"\x1bOA",
                (64, false) => b"\x1b[A",
                (_, true) => b"\x1bOB",
                _ => b"\x1b[B",
            };
            Some(key.repeat(3))
        } else {
            s.mouse_event(button, down, moved, col, row, held)
        };
        drop(s);
        if let Some(b) = bytes {
            let _ = session.write(&b);
        }
    }

    pub fn term_resized(&mut self, cols: i32, rows: i32) {
        let size = (cols.clamp(20, 500) as u16, rows.clamp(4, 300) as u16);
        if self.term_size != size {
            self.term_size = size;
            self.fit_current_terminal();
            self.term_sync_cursor();
        }
    }

    fn term_cd(&mut self, dir: &Path) {
        let i = self.terms.active;
        let Some(t) = self.terms.tabs.get_mut(i) else { return };
        let Some(session) = &t.session else { return };
        let Some(line) = t.profile.cd_command(dir) else {
            let name = t.profile.name.clone();
            self.toast(format!("{name} can't be moved to this folder."), 2, None);
            return;
        };
        let _ = session.write(line.as_bytes());
        t.dir = dir.to_path_buf();
        self.term_sync_tabs();
    }

    /// The "+" drop-down: every shell, one click away.
    pub fn term_menu(&mut self, x: f32, y: f32) {
        let list = self.term_profiles();
        let default = profiles::choose_default(&list, &self.settings.terminal_default).map(|p| p.id.clone()).unwrap_or_default();
        let mut m: Vec<MenuEntry> = list
            .iter()
            .filter(|p| p.installed())
            .map(|p| MenuEntry { shortcut: if p.id == default { "Default".into() } else { SharedString::default() }, ..menu_item(format!("term-new:{}", p.id), p.name.clone()) })
            .collect();
        m.push(menu_sep());
        m.extend(list.iter().filter(|p| !p.installed()).map(|p| menu_item(format!("term-install:{}", p.id), format!("Install {}…", p.name))));
        m.push(menu_sep());
        if let Some(t) = self.terms.current() {
            if t.profile.id != default && t.profile.installed() {
                m.push(menu_item(format!("term-default:{}", t.profile.id), format!("Always start with {}", t.profile.name)));
            }
        }
        m.push(menu_item("term-settings".into(), "Terminal settings…".into()));
        self.show_menu(m, x, y);
    }

    /// Handles the ids created by `term_menu`; false if `id` isn't one.
    pub fn term_menu_run(&mut self, id: &str) -> bool {
        if id == "term-settings" {
            let p = self.active;
            self.ui().global::<Prefs>().set_section(4);
            self.open_tool(p, TabKind::Settings);
            return true;
        }
        let Some((action, profile_id)) = id.split_once(':').filter(|(a, _)| matches!(*a, "term-new" | "term-install" | "term-default")) else { return false };
        let Some(p) = self.term_profiles().into_iter().find(|p| p.id == profile_id) else { return true };
        match action {
            "term-new" => self.term_open(p, self.term_dir()),
            "term-default" => {
                self.set_default_terminal(&p.id);
                self.toast(format!("New terminals start with {}.", p.name), 1, None);
            }
            _ => {
                let (name, cmd) = (p.name.clone(), p.install.clone().unwrap_or_default());
                self.ask_confirm(
                    ConfirmAction::InstallShell(p),
                    &format!("Install {name}?"),
                    &format!("{name} isn't on this computer yet. Cairn will run its official installer in a terminal tab. It downloads {name} from the internet and may ask you questions there."),
                    &cmd,
                    "Install",
                    false,
                );
            }
        }
        true
    }

    pub fn set_default_terminal(&mut self, id: &str) {
        self.settings.terminal_default = id.to_string();
        self.db.set("terminal-default", id);
        self.refresh_terminal_prefs();
    }

    /// Fills the shell list in Settings → Terminal.
    pub fn refresh_terminal_prefs(&self) {
        let list = self.term_profiles();
        let default = profiles::choose_default(&list, &self.settings.terminal_default).map(|p| p.id.clone()).unwrap_or_default();
        let rows = list
            .iter()
            .map(|p| ShellRow {
                id: p.id.as_str().into(),
                name: p.name.as_str().into(),
                detail: match (&p.install, &p.launch) {
                    (Some(_), _) => "Not installed".into(),
                    (None, Launch::AzureCloudShell) => "Signs in through the Azure CLI".into(),
                    (None, Launch::Command(c)) => c.replace(" --cd \"{path}\"", "").into(),
                },
                installed: p.installed(),
                custom: p.id.starts_with("custom:"),
                is_default: p.id == default,
            })
            .collect();
        self.ui().global::<Prefs>().set_shells(vec_model(rows));
    }

    /// Buttons in Settings → Terminal.
    pub fn shell_action(&mut self, action: &str, id: &str) {
        match action {
            "default" => self.set_default_terminal(id),
            "open" => {
                self.term_menu_run(&format!("term-new:{id}"));
            }
            "install" => {
                self.term_menu_run(&format!("term-install:{id}"));
            }
            "remove" => {
                let name = id.trim_start_matches("custom:");
                let kept: Vec<&str> = self.settings.terminal_profiles.lines().filter(|l| l.split_once('=').map(|(n, _)| n.trim()) != Some(name)).collect();
                self.settings.terminal_profiles = kept.join("\n");
                self.db.set("terminal-profiles", &self.settings.terminal_profiles);
                self.refresh_terminal_prefs();
            }
            _ => {}
        }
    }

    pub fn add_custom_shell(&mut self, name: &str, command: &str) {
        let (name, command) = (name.trim().replace('=', "-"), command.trim());
        if name.is_empty() || command.is_empty() {
            self.error("Give the terminal a name and a command.");
            return;
        }
        self.shell_action("remove", &format!("custom:{name}"));
        self.settings.terminal_profiles = format!("{}\n{name}={command}", self.settings.terminal_profiles).trim().to_string();
        self.db.set("terminal-profiles", &self.settings.terminal_profiles);
        self.refresh_terminal_prefs();
        self.toast(format!("Added {name} to the terminal menu."), 1, None);
    }

    /// Applies colour changes to every open terminal.
    pub fn refresh_terminal_colours(&self) {
        let scheme = self.term_scheme();
        let ui = self.ui();
        let td = ui.global::<TermData>();
        td.set_background(theme::colour(scheme.bg));
        for t in &self.terms.tabs {
            if *t.model.scheme.borrow() != scheme {
                *t.model.scheme.borrow_mut() = scheme;
                t.model.notify.reset();
            }
        }
    }

    /// The visible tab's text, for the self-test.
    pub fn term_text(&self) -> String {
        self.terms.current().map(|t| {
            let s = t.screen.borrow();
            s.text_between((0, 0), (s.total_lines(), 0))
        }).unwrap_or_default()
    }

    pub fn term_command(&mut self, id: &str) {
        let ui = self.ui();
        let td = ui.global::<TermData>();
        match id {
            "close" => {
                td.set_visible(false);
                self.request_list_focus();
            }
            "restart" => self.term_restart(),
            "cd-here" => {
                let dir = self.term_dir();
                self.term_cd(&dir);
            }
            "copy" => {
                let selected = td.get_has_selection();
                let text = if selected {
                    let pos = |r: i32, c: i32| (r.max(0) as usize, c.max(0) as usize);
                    let (a, b) = (pos(td.get_sel_row0(), td.get_sel_col0()), pos(td.get_sel_row1(), td.get_sel_col1()));
                    self.terms.current().map(|t| t.screen.borrow().text_between(a, b)).unwrap_or_default()
                } else {
                    self.term_text().trim_end().to_string()
                };
                if !text.is_empty() {
                    let _ = clipboard::set_text(&text);
                    td.invoke_clear_selection();
                    self.toast(if selected { "Copied the selected text" } else { "Copied the terminal output" }, 1, None);
                }
            }
            "paste" => {
                if let (Some(text), Some(t)) = (clipboard::get_text(), self.terms.current()) {
                    let Some(s) = &t.session else { return };
                    // Line endings as typed; no automatic Enter at the end.
                    let mut text = text.replace("\r\n", "\r").replace('\n', "\r");
                    if t.screen.borrow().bracketed_paste {
                        text = format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""));
                    }
                    let _ = s.write(text.as_bytes());
                }
            }
            "external" => self.open_terminal(),
            _ => {}
        }
    }
}
