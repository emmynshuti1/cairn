//! Cairn's own dialog for opening files, choosing folders and saving: the
//! same file list as in the panes (sorting, filters, views, archives left
//! out), with places, a name box and a type list. Used throughout Cairn and,
//! through `cairn --pick`, by other programs and scripts.

use std::path::{Path, PathBuf};

use slint::{ComponentHandle, SharedString};

use cairn::fs::entry::{display_name, extension_of, Entry};
use cairn::fs::paths;
use cairn::platform::shell::{self, KnownFolder};

use super::lists::shell_home;
use super::state::{ListLook, Location, Tab};
use super::{vec_model, with_app, App};
use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    File,
    Files,
    Folder,
    Save,
}

/// What to do with the choice.
pub type Then = Box<dyn FnOnce(&mut App, Vec<PathBuf>)>;

pub struct Picker {
    want: Want,
    /// (label, extensions); no extensions means every file.
    types: Vec<(String, Vec<String>)>,
    then: Then,
    /// Asked whether to replace this file; asking again means yes.
    replace: Option<PathBuf>,
    last_name: String,
}

/// Options for [`App::pick`].
pub struct Ask {
    pub want: Want,
    pub title: String,
    pub ok: String,
    pub types: Vec<(String, Vec<String>)>,
    pub dir: Option<PathBuf>,
    pub name: String,
}

impl Ask {
    pub fn new(want: Want, title: &str, ok: &str) -> Ask {
        Ask { want, title: title.into(), ok: ok.into(), types: vec![], dir: None, name: String::new() }
    }
    pub fn types(mut self, types: &[(&str, &[&str])]) -> Ask {
        self.types = types.iter().map(|(l, e)| (l.to_string(), e.iter().map(|x| x.to_string()).collect())).collect();
        self
    }
    pub fn dir(mut self, dir: Option<PathBuf>) -> Ask {
        self.dir = dir;
        self
    }
    pub fn name(mut self, name: &str) -> Ask {
        self.name = name.into();
        self
    }
}

impl App {
    pub fn pick(&mut self, ask: Ask, then: impl FnOnce(&mut App, Vec<PathBuf>) + 'static) {
        self.hide_tip();
        let mut types = ask.types;
        if types.is_empty() || ask.want == Want::Folder {
            types = vec![("All files".into(), vec![])];
        }
        let ui = self.ui();
        let d = ui.global::<PickerData>();
        d.set_title(ask.title.into());
        d.set_ok(ask.ok.into());
        d.set_folders_only(ask.want == Want::Folder);
        d.set_saving(ask.want == Want::Save);
        d.set_multiple(ask.want == Want::Files);
        d.set_types(vec_model(types.iter().map(|(l, e)| SharedString::from(if e.is_empty() { l.clone() } else { format!("{l} ({})", e.iter().map(|x| format!("*.{x}")).collect::<Vec<_>>().join(", ")) })).collect()));
        d.set_type_index(0);
        d.set_error("".into());
        d.set_name(ask.name.as_str().into());
        d.set_name_select(paths::split_name(&ask.name, false).0.chars().count() as i32);
        self.picker = Some(Picker { want: ask.want, types, then: Box::new(then), replace: None, last_name: ask.name });
        // Starts where asked, where the last choice was, or where the user is.
        let remembered = self.db.get("picker-folder").map(PathBuf::from);
        let dir = [ask.dir, self.pane().current_folder(), remembered, shell::known_folder(KnownFolder::Documents), shell_home()].into_iter().flatten().find(|d| d.is_dir()).unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR));
        let look = ListLook { view: 0, ..self.settings.default_look.clone() };
        self.panes[2].tabs = vec![Tab::new(Location::Folder(dir), look)];
        self.panes[2].active = 0;
        self.panes[2].listed = None;
        self.picker_type_changed();
        self.load_location(2);
        ui.global::<Overlays>().set_picker_visible(true);
        self.window_opened();
    }

    /// Only files of the chosen type are listed.
    fn picker_type_changed(&mut self) {
        let ui = self.ui();
        let d = ui.global::<PickerData>();
        let Some(p) = &self.picker else { return };
        let exts = p.types.get(d.get_type_index().max(0) as usize).map(|t| t.1.clone()).unwrap_or_default();
        self.panes[2].model.set_only(if p.want == Want::Folder { Some(vec![]) } else if exts.is_empty() { None } else { Some(exts.clone()) });
        // Saving: the name follows the type.
        if p.want == Want::Save {
            if let Some(e) = exts.first() {
                let name = d.get_name().to_string();
                let stem = paths::split_name(&name, false).0.to_string();
                if !stem.is_empty() && !exts.contains(&extension_of(&name)) {
                    d.set_name(format!("{stem}.{e}").into());
                }
            }
        }
        self.after_filter(2);
        self.sync_pane(2);
    }

    /// Called whenever the dialog's list was brought up to date: the name box
    /// follows the selection.
    pub fn picker_synced(&mut self) {
        let Some(p) = &mut self.picker else { return };
        let sel = self.panes[2].model.selected_entries();
        let names: Vec<String> = match p.want {
            Want::Folder => return,
            _ => sel.iter().filter(|e| !e.is_dir).map(|e| e.name.clone()).collect(),
        };
        let text = match names.as_slice() {
            [] => return,
            [one] => one.clone(),
            many if p.want == Want::Files => many.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(" "),
            many => many[0].clone(),
        };
        if text != p.last_name {
            p.last_name.clone_from(&text);
            p.replace = None;
            let ui = self.ui();
            let d = ui.global::<PickerData>();
            d.set_name(text.into());
            d.set_error("".into());
        }
    }

    /// A file was double-clicked or typed as a full path.
    pub fn picker_take(&mut self, path: &Path) {
        let Some(want) = self.picker.as_ref().map(|p| p.want) else { return };
        match want {
            Want::Folder => {}
            Want::Save => {
                let ui = self.ui();
                ui.global::<PickerData>().set_name(display_name(path).into());
                if let Some(p) = path.parent() {
                    if self.panes[2].current_folder().as_deref() != Some(p) {
                        self.navigate_to(2, Location::Folder(p.to_path_buf()));
                    }
                }
                self.picker_accept();
            }
            _ => self.picker_done(Some(vec![path.to_path_buf()])),
        }
    }

    fn picker_done(&mut self, result: Option<Vec<PathBuf>>) {
        self.end_address_edit();
        let ui = self.ui();
        ui.global::<Overlays>().set_picker_visible(false);
        let Some(p) = self.picker.take() else { return };
        if let Some(d) = self.panes[2].current_folder().filter(|_| result.is_some()) {
            self.db.set("picker-folder", &d.to_string_lossy());
        }
        self.stop_deep(2);
        self.panes[2].watcher = None;
        self.panes[2].watched = None;
        self.panes[2].model.clear();
        self.request_list_focus();
        match result {
            Some(paths) if !paths.is_empty() => (p.then)(self, paths),
            _ if self.pick_only => (p.then)(self, vec![]),
            _ => {}
        }
    }

    fn picker_error(&self, text: impl Into<SharedString>) {
        self.ui().global::<PickerData>().set_error(text.into());
    }

    /// The main button, or Enter in the name box.
    pub fn picker_accept(&mut self) {
        let Some(want) = self.picker.as_ref().map(|p| p.want) else { return };
        let Some(dir) = self.panes[2].current_folder() else { return };
        let ui = self.ui();
        let d = ui.global::<PickerData>();
        let text = d.get_name().trim().to_string();
        let selected = self.panes[2].model.selected_entries();
        if want == Want::Folder {
            // The selected folder, or the one that is open.
            let chosen = selected.into_iter().find(|e| e.is_dir).map(|e| e.path).unwrap_or(dir);
            return self.picker_done(Some(vec![chosen]));
        }
        if text.is_empty() {
            // Enter on a folder opens it.
            match selected.first() {
                Some(e) if e.is_dir => self.navigate_to(2, Location::Folder(e.path.clone())),
                _ => self.picker_error(if want == Want::Save { "Enter a name for the file." } else { "Choose a file, or type its name." }),
            }
            return;
        }
        // Several names are written in quotes.
        let names: Vec<String> = if text.starts_with('"') { text.split('"').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect() } else { vec![text] };
        let env = |name: &str| std::env::var(name).ok();
        let home = shell_home();
        let mut found = Vec::new();
        for n in names {
            // Wildcards filter the list, as in other dialogs.
            if n.contains(['*', '?']) && want != Want::Save {
                return self.filter_changed(2, &n);
            }
            let path = match paths::normalize_input(&n, Some(&dir), &env, home.as_deref()) {
                Ok(p) => p,
                Err(e) => return self.picker_error(e),
            };
            if path.is_dir() {
                d.set_name("".into());
                self.navigate_to(2, Location::Folder(path));
                // The name of a file in there comes next.
                return self.window_opened();
            }
            found.push(path);
        }
        match want {
            Want::Save => self.picker_save(found.remove(0)),
            _ => match found.iter().find(|p| !p.is_file()) {
                Some(missing) => self.picker_error(format!("\"{}\" wasn't found here.", display_name(missing))),
                None if want == Want::File => {
                    found.truncate(1);
                    self.picker_done(Some(found));
                }
                None => self.picker_done(Some(found)),
            },
        }
    }

    fn picker_save(&mut self, mut path: PathBuf) {
        let ui = self.ui();
        let d = ui.global::<PickerData>();
        let Some(p) = &mut self.picker else { return };
        // Adds the type's extension if none of its own was typed.
        let exts = p.types.get(d.get_type_index().max(0) as usize).map(|t| t.1.as_slice()).unwrap_or(&[]);
        let name = display_name(&path);
        if let Some(e) = exts.first().filter(|_| !exts.contains(&extension_of(&name))) {
            path.set_file_name(format!("{name}.{e}"));
        }
        if let Err(e) = paths::validate_name(&display_name(&path)) {
            return self.picker_error(e);
        }
        if !path.parent().is_some_and(Path::is_dir) {
            return self.picker_error("This folder doesn't exist.");
        }
        if paths::exists_no_follow(&path) && p.replace.as_ref() != Some(&path) {
            p.replace = Some(path.clone());
            return self.picker_error(format!("\"{}\" already exists. Choose again to replace it, or use another name.", display_name(&path)));
        }
        self.picker_done(Some(vec![path]));
    }

    fn picker_action(&mut self, act: &str) {
        match act {
            "ok" => self.picker_accept(),
            "cancel" => self.picker_done(None),
            "type" => self.picker_type_changed(),
            "edited" => {
                let name = self.ui().global::<PickerData>().get_name().to_string();
                if let Some(p) = &mut self.picker {
                    p.last_name = name;
                    p.replace = None;
                }
                self.picker_error("");
            }
            "new-folder" => {
                let Some(dir) = self.panes[2].current_folder() else { return };
                let new = paths::unique_target(&dir, "New folder", true);
                match std::fs::create_dir(&new) {
                    Ok(()) => {
                        self.record(cairn::fs::history::OpKind::NewFolder, format!("Created folder \"{}\"", display_name(&new)), vec![cairn::fs::jobs::Effect::Created(new.clone())]);
                        self.panes[2].pending_select = vec![new.clone()];
                        self.panes[2].rename_text = display_name(&new);
                        self.panes[2].rename_sel = self.panes[2].rename_text.chars().count() as i32;
                        self.panes[2].renaming = Some(new);
                        self.list_current(2, true);
                    }
                    Err(_) if cairn::fs::blocked::blocks(&dir) => self.picker_error(format!("{}.", cairn::fs::jobs::BLOCKED)),
                    Err(e) => self.picker_error(cairn::fs::listing::describe_create_error(&e, &new)),
                }
            }
            "view" => {
                let v = (self.panes[2].tab().look.view + 1) % 3;
                self.set_view(2, v);
            }
            _ => {}
        }
        self.sync_pane(2);
    }

    /// Keys while the dialog is open and no text box has the focus.
    pub fn picker_key(&mut self, text: &str, chord: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
        match chord {
            "Escape" => self.picker_done(None),
            "Alt+Up" | "Backspace" => self.go_up(2),
            "Alt+Left" => self.go_back(2),
            "Alt+Right" => self.go_forward(2),
            "Ctrl+A" if self.picker.as_ref().is_some_and(|p| p.want == Want::Files) => {
                self.panes[2].model.select_all();
                self.sync_pane(2);
            }
            "Return" => {
                let sel: Vec<Entry> = self.panes[2].model.selected_entries();
                match sel.as_slice() {
                    [one] if one.is_dir => self.navigate_to(2, Location::Folder(one.path.clone())),
                    _ => self.picker_accept(),
                }
            }
            _ => {
                return self.list_key(2, text, chord, ctrl, shift, alt);
            }
        }
        true
    }
}

/// `--pick` for other programs: shows only the dialog. Prints the chosen
/// paths, one per line, and ends with 0, or with 1 if cancelled.
pub fn pick_for_others(args: &[String]) {
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let has = |name: &str| args.iter().any(|a| a == name);
    let want = if has("--save") { Want::Save } else if has("--folder") { Want::Folder } else if has("--multiple") { Want::Files } else { Want::File };
    let (title, ok) = match want {
        Want::Save => ("Save as", "Save"),
        Want::Folder => ("Choose a folder", "Choose"),
        _ => ("Open", "Open"),
    };
    // --types "Pictures:png,jpg;All files:"
    let types: Vec<(String, Vec<String>)> = value("--types")
        .unwrap_or_default()
        .split(';')
        .filter_map(|t| t.split_once(':'))
        .map(|(l, e)| (l.trim().to_string(), e.split(',').map(|x| x.trim().trim_start_matches(['*', '.']).to_lowercase()).filter(|x| !x.is_empty()).collect()))
        .collect();
    let ask = Ask { want, title: value("--title").unwrap_or(title.into()), ok: ok.into(), types, dir: value("--dir").map(PathBuf::from), name: value("--name").unwrap_or_default() };
    let out = value("--out").map(PathBuf::from);
    with_app(move |a| {
        a.pick_only = true;
        a.ui().global::<PickerData>().set_alone(true);
        a.pick(ask, move |_, paths| {
            let text: String = paths.iter().map(|p| format!("{}\n", p.display())).collect();
            match &out {
                Some(f) => {
                    let _ = std::fs::write(f, &text);
                }
                None => {
                    use std::io::Write;
                    let _ = std::io::stdout().write_all(text.as_bytes());
                    let _ = std::io::stdout().flush();
                }
            }
            std::process::exit(if paths.is_empty() { 1 } else { 0 });
        });
    });
}

pub fn wire(ui: &AppWindow) {
    ui.global::<PickerData>().on_action(|act| with_app(move |a| a.picker_action(&act)));
}
