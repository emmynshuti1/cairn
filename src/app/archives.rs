//! Archives in the app: browsing them like folders, passwords, extracting,
//! compressing, and adding, renaming or deleting items inside. Long work
//! shows up under Operations with progress and can be cancelled there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::ComponentHandle;

use cairn::fs::archive::{self, ArcEntry, Comp, Edit, Kind, BAD_PASSWORD, NEEDS_PASSWORD};
use cairn::fs::entry::{classify, display_name, Category, Entry};
use cairn::fs::history::OpKind;
use cairn::fs::jobs::{Effect, JobProgress, JobState};
use cairn::fs::paths;
use cairn::platform::clipboard;
use cairn::util::{format_count, plural};

use super::state::Location;
use super::{post, with_app, App, ConfirmAction, InputPurpose, JobView, ToastAction};
use crate::*;

/// Waiting for a password; afterwards `then` tries again.
pub struct PasswordRequest {
    path: PathBuf,
    then: Box<dyn FnOnce(&mut App)>,
}

/// The items to compress while the dialog is open.
pub struct PackRequest {
    sources: Vec<PathBuf>,
    dir: PathBuf,
}

/// Formats offered when compressing, in the order of the dialog.
const FORMATS: [(&str, Kind); 6] = [
    (".zip", Kind::Zip),
    (".7z", Kind::SevenZ),
    (".tar.gz", Kind::Tar(Comp::Gz)),
    (".tar.xz", Kind::Tar(Comp::Xz)),
    (".tar.bz2", Kind::Tar(Comp::Bz2)),
    (".tar", Kind::Tar(Comp::None)),
];

/// Work outside the copy queue that still shows under Operations.
pub struct SideJob {
    pub id: u64,
    pub cancel: Arc<AtomicBool>,
    title: String,
    total: u64,
}

impl SideJob {
    /// Reports progress a few times a second: what is being worked on, and
    /// how many more bytes are done.
    pub fn reporter(&self) -> impl FnMut(&str, u64) + Send + 'static {
        let (id, title, total, started) = (self.id, self.title.clone(), self.total, Instant::now());
        let (mut done, mut last) = (0u64, Instant::now());
        let mut current = String::new();
        move |what, bytes| {
            done += bytes;
            if !what.is_empty() {
                current = what.to_string();
            }
            if last.elapsed() < Duration::from_millis(150) {
                return;
            }
            last = Instant::now();
            let speed = done as f64 / started.elapsed().as_secs_f64().max(0.001);
            let left = total.saturating_sub(done);
            let p = JobProgress {
                id,
                state: JobState::Running,
                title: title.clone(),
                current: current.clone(),
                bytes_done: done.min(total.max(done)),
                bytes_total: total,
                items_done: 0,
                items_total: 0,
                speed,
                eta: (total > 0 && speed > 1.0).then(|| Duration::from_secs_f64(left as f64 / speed)),
            };
            post(move |app| app.on_job_progress(p));
        }
    }
}

impl App {
    pub fn begin_side_job(&mut self, title: &str, total: u64) -> SideJob {
        self.side_counter += 1;
        // Numbers the copy queue never reaches.
        let id = (1 << 30) + self.side_counter;
        let cancel = Arc::new(AtomicBool::new(false));
        self.side_jobs.insert(id, cancel.clone());
        self.on_job_progress(JobProgress { id, state: JobState::Running, title: title.into(), current: String::new(), bytes_done: 0, bytes_total: total, items_done: 0, items_total: 0, speed: 0.0, eta: None });
        SideJob { id, cancel, title: title.into(), total }
    }

    pub fn end_side_job(&mut self, id: u64, state: JobState, summary: &str) {
        self.side_jobs.remove(&id);
        self.op_settled(id);
        let p = JobProgress { id, state, title: summary.into(), current: String::new(), bytes_done: 0, bytes_total: 0, items_done: 0, items_total: 0, speed: 0.0, eta: None };
        match self.job_views.iter_mut().find(|j| j.progress.id == id) {
            Some(j) => j.progress = p,
            None => self.job_views.insert(0, JobView { progress: p, report: None }),
        }
        self.refresh_jobs_ui();
    }

    // ---- passwords -----------------------------------------------------------------

    /// Asks for an archive's password, then runs `then` again.
    pub fn ask_archive_password(&mut self, path: PathBuf, wrong: bool, then: impl FnOnce(&mut App) + 'static) {
        self.passwords.remove(&path);
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        o.set_password_name(display_name(&path).into());
        o.set_password_error(if wrong { "That password isn't right. Try again." } else { "" }.into());
        o.set_password_visible(true);
        self.window_opened();
        self.ask_password = Some(PasswordRequest { path, then: Box::new(then) });
    }

    fn password_given(&mut self, text: Option<&str>) {
        self.ui().global::<Overlays>().set_password_visible(false);
        let Some(r) = self.ask_password.take() else { return };
        match text.filter(|t| !t.is_empty()) {
            Some(t) => {
                self.passwords.insert(r.path, t.to_string());
                (r.then)(self);
            }
            None => {
                let p = self.active;
                let pane = &mut self.panes[p];
                if matches!(pane.tab().location(), Location::Archive(a, _) if *a == r.path) && pane.tab().archive.is_none() {
                    pane.loading = false;
                    pane.message = NEEDS_PASSWORD.into();
                    self.sync_pane(p);
                }
                self.request_list_focus();
            }
        }
    }

    // ---- browsing ---------------------------------------------------------------------

    /// What the bar above an open archive says.
    pub fn archive_note(&self, p: usize) -> String {
        let Some((path, _)) = self.panes[p].tab().archive_dir() else { return String::new() };
        match archive::detect(path) {
            Some(k) if k.editable() => format!("{} — open, add, rename and delete items like in a folder. Changes can be undone.", capital(k.label())),
            Some(k) => format!("{} — open items to look at them, or extract them. This format can't be changed.", capital(k.label())),
            None => "Not an archive any more.".into(),
        }
    }

    pub fn load_archive(&mut self, p: usize) {
        let Some((path, inner)) = self.panes[p].tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return };
        let cached = self.panes[p].tab().archive.clone();
        let password = self.passwords.get(&path).cloned();
        self.panes[p].loading = true;
        std::thread::spawn(move || {
            let entries = match cached {
                Some(c) => Ok(c),
                None => archive::list(&path, password.as_deref()).map(Arc::new),
            };
            post(move |app| {
                let pane = &mut app.panes[p];
                if pane.tab().archive_dir() != Some((&path, &inner)) {
                    return;
                }
                pane.loading = false;
                match entries {
                    Ok(list) => {
                        let rows: Vec<Entry> = archive::children(&list, &inner)
                            .into_iter()
                            .map(|c| Entry {
                                category: if c.is_dir { Category::Folder } else { classify(&c.name) },
                                path: super::nav::archive_virtual_path(&path, &format!("{inner}{}", c.name)),
                                name: c.name,
                                is_dir: c.is_dir,
                                size: if c.is_dir { 0 } else { c.size },
                                modified: c.modified,
                                dir_size: c.is_dir.then_some(c.size),
                                ..Default::default()
                            })
                            .collect();
                        pane.tab_mut().archive = Some(list);
                        pane.message = if rows.is_empty() { "This folder of the archive is empty".into() } else { String::new() };
                        let select = std::mem::take(&mut pane.pending_select);
                        pane.model.set_entries(rows, &select);
                        app.after_filter(p);
                    }
                    Err(e) if e == NEEDS_PASSWORD || e == BAD_PASSWORD => {
                        let wrong = e == BAD_PASSWORD;
                        app.ask_archive_password(path, wrong, move |a| a.load_archive(p));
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
    pub fn archive_entry_for(&self, p: usize, path: &Path) -> Option<(PathBuf, ArcEntry)> {
        let (zip, _) = self.panes[p].tab().archive_dir()?;
        let list = self.panes[p].tab().archive.clone()?;
        let rel = path.strip_prefix(zip).ok()?.to_string_lossy().replace('\\', "/");
        list.iter().find(|e| e.name == rel && !e.is_dir).map(|e| (zip.to_path_buf(), e.clone()))
    }

    /// Extracts one file to the temporary folder and calls `then` with it.
    fn extract_for_use(&mut self, path: PathBuf, entry: ArcEntry, then: impl FnOnce(&mut App, PathBuf) + Send + 'static) {
        let password = self.passwords.get(&path).cloned();
        std::thread::spawn(move || {
            let r = extract_temp(&path, &entry, password.as_deref(), 4 << 30);
            post(move |app| match r {
                Ok(file) => then(app, file),
                Err(e) if e == NEEDS_PASSWORD || e == BAD_PASSWORD => app.ask_archive_password(path.clone(), e == BAD_PASSWORD, move |a| a.extract_for_use(path, entry, then)),
                Err(e) => app.error(e),
            });
        });
    }

    pub fn open_archive_entry(&mut self, p: usize, e: &Entry) {
        if e.is_dir {
            if let Some((zip, inner)) = self.panes[p].tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) {
                let list = self.panes[p].tab().archive.clone();
                self.navigate_to(p, Location::Archive(zip, format!("{inner}{}/", e.name)));
                let _ = list;
            }
            return;
        }
        if let Some((zip, entry)) = self.archive_entry_for(p, &e.path) {
            self.toast(format!("Opening \"{}\" from the archive…", e.name), 0, None);
            self.extract_for_use(zip, entry, |app, path| app.open_file(&path));
        }
    }

    // ---- extracting ----------------------------------------------------------------------

    /// Extracts the selection (or everything) into a new folder next to the
    /// archive, then opens that folder.
    pub fn archive_extract(&mut self, all: bool) {
        let p = self.active;
        let Some((zip, inner)) = self.panes[p].tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return };
        let wanted = if all { vec![] } else { self.archive_selection() };
        if !all && wanted.is_empty() {
            self.toast("Select the items to extract.", 0, None);
            return;
        }
        let dest = extract_folder(&zip, zip.parent().unwrap_or(Path::new("")));
        self.run_extract(zip, wanted, if all { String::new() } else { inner }, dest, true);
    }

    /// Full names of the selected items inside the archive.
    fn archive_selection(&self) -> Vec<String> {
        let Some((_, inner)) = self.pane().tab().archive_dir() else { return vec![] };
        self.selection().into_iter().map(|e| format!("{inner}{}", e.name)).collect()
    }

    /// Extracts archives selected in a folder: each into its own new folder in
    /// `into` (or next to itself).
    pub fn extract_files(&mut self, files: Vec<PathBuf>, into: Option<PathBuf>) {
        let n = files.len();
        for f in files {
            let parent = into.clone().or_else(|| f.parent().map(Path::to_path_buf)).unwrap_or_default();
            let dest = extract_folder(&f, &parent);
            self.run_extract(f, vec![], String::new(), dest, n == 1);
        }
    }

    /// `wanted`: full names to extract (all if empty), without `strip`.
    pub fn run_extract(&mut self, path: PathBuf, wanted: Vec<String>, strip: String, dest: PathBuf, open: bool) {
        let password = self.passwords.get(&path).cloned();
        let name = display_name(&path);
        let job = self.begin_side_job(&format!("Extracting \"{name}\""), 0);
        self.latest_op = Some(job.id);
        let mut report = job.reporter();
        std::thread::spawn(move || {
            let mut skipped = Vec::new();
            let result = archive::list(&path, password.as_deref()).and_then(|list| {
                let within = |e: &ArcEntry, w: &str| e.name == w || e.name.strip_prefix(w).is_some_and(|r| r.starts_with('/'));
                let list: Vec<ArcEntry> = list.into_iter().filter(|e| wanted.is_empty() || wanted.iter().any(|w| within(e, w))).collect();
                skipped = list.iter().filter(|e| archive::safe_relative(&e.name).is_none()).map(|e| format!("\"{}\" has a name that isn't safe here", e.name)).collect();
                let target = |e: &ArcEntry| archive::safe_relative(e.name.strip_prefix(strip.as_str()).unwrap_or(&e.name)).map(|r| dest.join(r));
                std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                archive::extract_many(&path, &list, password.as_deref(), &target, &mut report, &job.cancel)
            });
            let retry = matches!(&result, Err(e) if e == NEEDS_PASSWORD || e == BAD_PASSWORD);
            if result.is_err() {
                // Only goes if nothing was extracted into it.
                let _ = std::fs::remove_dir(&dest);
            }
            post(move |app| {
                let label = display_name(&dest);
                match result {
                    Ok((n, mut errors)) => {
                        errors.extend(skipped);
                        let text = format!("Extracted {} to \"{label}\"", plural(n, "file", "files"));
                        app.end_side_job(job.id, if errors.is_empty() { JobState::Done } else { JobState::DoneWithErrors }, &text);
                        let id = app.record(OpKind::Copy, text.clone(), vec![Effect::Created(dest.clone())]);
                        if errors.is_empty() {
                            app.toast(text, 1, Some(("Undo", ToastAction::Undo(id))));
                        } else {
                            app.toast(format!("{text}; {} left out: {}", plural(errors.len() as u64, "item", "items"), errors[0]), 2, None);
                        }
                        app.refresh_folders(&dest.parent().map(Path::to_path_buf).into_iter().collect::<Vec<_>>());
                        if open {
                            app.new_tab(app.active, Location::Folder(dest));
                        }
                    }
                    Err(e) if retry => {
                        app.end_side_job(job.id, JobState::Cancelled, &format!("\"{name}\" needs its password"));
                        app.ask_archive_password(path.clone(), e == BAD_PASSWORD, move |a| a.run_extract(path, wanted, strip, dest, open));
                    }
                    Err(e) if e == "Cancelled" => app.end_side_job(job.id, JobState::Cancelled, &format!("Extracting \"{name}\" was cancelled")),
                    Err(e) => {
                        app.end_side_job(job.id, JobState::Failed, &format!("\"{name}\" couldn't be extracted"));
                        app.error_in(&nearest_folder(&dest), e);
                    }
                }
            });
        });
    }

    // ---- compressing -----------------------------------------------------------------------

    pub fn open_pack(&mut self, sources: Vec<PathBuf>) {
        let Some(dir) = sources.first().and_then(|s| s.parent()).map(Path::to_path_buf) else { return };
        let name = match sources.as_slice() {
            [one] => paths::split_name(&display_name(one), one.is_dir()).0.to_string(),
            _ => display_name(&dir).trim_end_matches(['\\', ':']).to_string(),
        };
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        o.set_pack_what(if sources.len() == 1 { format!("\"{}\"", display_name(&sources[0])) } else { format!("{} items", format_count(sources.len() as u64)) }.into());
        o.set_pack_name(name.into());
        o.set_pack_password("".into());
        o.set_pack_format(self.db.get_i32("pack-format", 0).clamp(0, FORMATS.len() as i32 - 1));
        self.pack = Some(PackRequest { sources, dir });
        self.pack_changed();
        o.set_pack_visible(true);
        self.window_opened();
    }

    fn pack_target(&self) -> Option<(PathBuf, Kind)> {
        let o = self.ui();
        let o = o.global::<Overlays>();
        let (ext, kind) = FORMATS[o.get_pack_format().clamp(0, FORMATS.len() as i32 - 1) as usize];
        // The ending may be typed, but needn't be.
        let name = o.get_pack_name().trim().to_string();
        let name = if name.to_lowercase().ends_with(ext) { name } else { format!("{name}{ext}") };
        Some((self.pack.as_ref()?.dir.join(name), kind))
    }

    fn pack_changed(&mut self) {
        let Some((target, kind)) = self.pack_target() else { return };
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        let error = if o.get_pack_name().trim().is_empty() { Err("Enter a name.".to_string()) } else { paths::validate_name(&display_name(&target)) };
        let error = error.and_then(|_| if paths::exists_no_follow(&target) { Err("There is already a file with this name here.".into()) } else { Ok(()) });
        o.set_pack_error(error.err().unwrap_or_default().into());
        o.set_pack_target(display_name(&target).into());
        o.set_pack_can_lock(matches!(kind, Kind::Zip | Kind::SevenZ));
    }

    fn pack_result(&mut self, ok: bool) {
        let target = self.pack_target();
        let ui = self.ui();
        let o = ui.global::<Overlays>();
        let password = o.get_pack_password().to_string();
        let can_lock = o.get_pack_can_lock();
        o.set_pack_visible(false);
        o.set_pack_password("".into());
        let Some(req) = self.pack.take().filter(|_| ok) else { return self.request_list_focus() };
        let Some((dest, kind)) = target else { return };
        self.db.set("pack-format", &o.get_pack_format().to_string());
        let password = (can_lock && !password.is_empty()).then_some(password);
        let name = display_name(&dest);
        let total = archive::measure(&req.sources).1;
        let job = self.begin_side_job(&format!("Compressing to \"{name}\""), total);
        self.latest_op = Some(job.id);
        let mut report = job.reporter();
        std::thread::spawn(move || {
            let r = archive::create(&dest, kind, &req.sources, password.as_deref(), &job.cancel, &mut |n| report("", n));
            post(move |app| match r {
                Ok(n) => {
                    let text = format!("Compressed {} into \"{name}\"", plural(n, "file", "files"));
                    app.end_side_job(job.id, JobState::Done, &text);
                    let id = app.record(OpKind::NewFile, text.clone(), vec![Effect::Created(dest.clone())]);
                    app.toast(text, 1, Some(("Undo", ToastAction::Undo(id))));
                    app.select_after_refresh(&req.dir, dest);
                }
                Err(e) if e == "Cancelled" => app.end_side_job(job.id, JobState::Cancelled, &format!("Compressing to \"{name}\" was cancelled")),
                Err(e) => {
                    app.end_side_job(job.id, JobState::Failed, &format!("\"{name}\" couldn't be made"));
                    app.error_in(&req.dir, e);
                }
            });
        });
    }

    // ---- changing an archive ------------------------------------------------------------------

    /// File commands while an archive is open. Returns whether it was handled.
    pub fn archive_command(&mut self, id: &str) -> bool {
        let Some((_, inner)) = self.pane().tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return false };
        match id {
            "delete" | "delete-permanent" => {
                let names = self.archive_selection();
                if !names.is_empty() {
                    let what = if names.len() == 1 { format!("\"{}\"", names[0].rsplit('/').next().unwrap_or("")) } else { format!("these {} items", names.len()) };
                    self.ask_confirm(ConfirmAction::ArchiveDelete(names), "Delete from the archive?", &format!("Delete {what} from the archive?"), "The archive as it is now goes to the Recycle Bin, so you can undo this.", "Delete", true);
                }
            }
            "rename" | "batch-rename" => {
                let names = self.archive_selection();
                if let [one] = names.as_slice() {
                    let last = one.rsplit('/').next().unwrap_or(one).to_string();
                    let stem = paths::split_name(&last, false).0.chars().count() as i32;
                    self.ask_input(InputPurpose::ArchiveRename(one.clone()), "Rename in the archive", "New name", &last, "Rename", stem);
                } else {
                    self.toast("Select one item to rename it.", 0, None);
                }
            }
            "new-folder" => self.ask_input(InputPurpose::ArchiveFolder, "New folder in the archive", "Folder name", "New folder", "Create", -1),
            "new-file" => self.toast("Create the file in a folder first, then paste or drop it here.", 0, None),
            "paste" => match clipboard::get_files() {
                Some((files, _)) if !files.is_empty() => self.archive_add(files, &inner),
                _ => self.toast("The clipboard has no files to add.", 0, None),
            },
            "cut" => self.toast("Use Copy here: items are taken out of an archive by extracting them.", 2, None),
            "copy" => self.archive_copy(),
            _ => return false,
        }
        true
    }

    /// Copy: the items are extracted to a temporary folder, so that they can
    /// be pasted anywhere.
    fn archive_copy(&mut self) {
        let wanted = self.archive_selection();
        let Some((path, inner)) = self.pane().tab().archive_dir().map(|(z, i)| (z.to_path_buf(), i.to_string())) else { return };
        let Some(list) = self.pane().tab().archive.clone().filter(|_| !wanted.is_empty()) else { return };
        let password = self.passwords.get(&path).cloned();
        self.toast("Getting the items ready to paste…", 0, None);
        std::thread::spawn(move || {
            let dir = archive_temp_dir().join(format!("copy-{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
            let within = |e: &ArcEntry| wanted.iter().any(|w| e.name == *w || e.name.strip_prefix(w.as_str()).is_some_and(|r| r.starts_with('/')));
            let target = |e: &ArcEntry| if within(e) { archive::safe_relative(e.name.strip_prefix(inner.as_str()).unwrap_or(&e.name)).map(|r| dir.join(r)) } else { None };
            let r = archive::extract_many(&path, &list, password.as_deref(), &target, &mut |_, _| {}, &AtomicBool::new(false));
            post(move |app| match r {
                Ok(_) => {
                    let items: Vec<PathBuf> = std::fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
                    match clipboard::set_files(&items, false) {
                        Ok(()) => app.toast(format!("{} copied — paste anywhere", plural(items.len() as u64, "item", "items")), 1, None),
                        Err(e) => app.error(e),
                    }
                }
                Err(e) if e == NEEDS_PASSWORD || e == BAD_PASSWORD => app.ask_archive_password(path, e == BAD_PASSWORD, |a| a.archive_copy()),
                Err(e) => app.error(e),
            });
        });
    }

    /// Adds files and folders to the open archive, in the folder shown.
    pub fn archive_add(&mut self, files: Vec<PathBuf>, inner: &str) {
        let Some(list) = self.pane().tab().archive.clone() else { return };
        let Some(path) = self.pane().tab().archive_dir().map(|(z, _)| z.to_path_buf()) else { return };
        if files.contains(&path) {
            return self.error("An archive can't be put into itself.");
        }
        let mut taken: std::collections::HashSet<String> = archive::children(&list, inner).into_iter().map(|c| c.name.to_lowercase()).collect();
        let add: Vec<(PathBuf, String)> = files
            .into_iter()
            .map(|f| {
                // Never replaces what is there: a second one gets a number.
                let name = display_name(&f);
                let (stem, ext) = paths::split_name(&name, f.is_dir());
                let free = std::iter::once(name.clone()).chain((2..).map(|i| format!("{stem} ({i}){ext}"))).find(|n| !taken.contains(&n.to_lowercase())).unwrap_or_else(|| name.clone());
                taken.insert(free.to_lowercase());
                (f, format!("{inner}{free}"))
            })
            .collect();
        let n = add.len();
        self.archive_edit(Edit { add, ..Default::default() }, format!("Added {}", plural(n as u64, "item", "items")));
    }

    pub fn archive_new_folder(&mut self, name: &str) {
        if let Some((_, inner)) = self.pane().tab().archive_dir() {
            let full = format!("{inner}{name}");
            self.archive_edit(Edit { mkdir: vec![full], ..Default::default() }, format!("Created \"{name}\""));
        }
    }

    pub fn archive_rename(&mut self, old: &str, name: &str) {
        let new = match old.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{name}"),
            None => name.to_string(),
        };
        let exists = self.pane().tab().archive.as_ref().is_some_and(|l| l.iter().any(|e| e.name == new || e.name.starts_with(&format!("{new}/"))));
        if new == old {
            return;
        }
        if exists {
            return self.error(format!("\"{name}\" already exists in the archive."));
        }
        self.archive_edit(Edit { rename: vec![(old.to_string(), new)], ..Default::default() }, format!("Renamed to \"{name}\""));
    }

    pub fn archive_delete(&mut self, names: Vec<String>) {
        let n = names.len() as u64;
        self.archive_edit(Edit { remove: names, ..Default::default() }, format!("Deleted {}", plural(n, "item", "items")));
    }

    fn archive_edit(&mut self, change: Edit, what: String) {
        let p = self.active;
        let Some(path) = self.panes[p].tab().archive_dir().map(|(z, _)| z.to_path_buf()) else { return };
        match archive::detect(&path) {
            Some(k) if !k.editable() => return self.toast(format!("A {} can't be changed. Extract it, then compress the files as ZIP or 7z.", k.label()), 2, None),
            None => return self.error("This isn't an archive any more."),
            _ => {}
        }
        let password = self.passwords.get(&path).cloned();
        let name = display_name(&path);
        let total = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) + archive::measure(&change.add.iter().map(|a| a.0.clone()).collect::<Vec<_>>()).1;
        let job = self.begin_side_job(&format!("Updating \"{name}\""), total);
        self.latest_op = Some(job.id);
        let mut report = job.reporter();
        std::thread::spawn(move || {
            cairn::platform::thumbs::com_init(true);
            let r = archive::edit(&path, &change, password.as_deref(), &job.cancel, &mut |n| report("", n)).and_then(|new| archive::replace(&path, &new));
            post(move |app| {
                match r {
                    Ok(effects) => {
                        let text = format!("{what} in \"{name}\"");
                        app.end_side_job(job.id, JobState::Done, &text);
                        let id = app.record(OpKind::Copy, text.clone(), effects);
                        app.toast(text, 1, Some(("Undo", ToastAction::Undo(id))));
                    }
                    Err(e) if e == NEEDS_PASSWORD || e == BAD_PASSWORD => {
                        app.end_side_job(job.id, JobState::Cancelled, &format!("\"{name}\" needs its password"));
                        app.ask_archive_password(path.clone(), e == BAD_PASSWORD, move |a| a.archive_edit(change, what));
                        return;
                    }
                    Err(e) if e == "Cancelled" => return app.end_side_job(job.id, JobState::Cancelled, &format!("Updating \"{name}\" was cancelled")),
                    Err(e) => {
                        app.end_side_job(job.id, JobState::Failed, &format!("\"{name}\" wasn't changed"));
                        return app.error_in(&nearest_folder(&path), e);
                    }
                }
                app.reload_archive(&path);
            });
        });
    }

    /// Reads an archive again in every tab that shows it.
    pub fn reload_archive(&mut self, path: &Path) {
        for p in 0..self.panes.len() {
            for t in &mut self.panes[p].tabs {
                if t.archive_dir().is_some_and(|(z, _)| z == path) {
                    t.archive = None;
                }
            }
            if self.panes[p].tab().archive_dir().is_some_and(|(z, _)| z == path) {
                self.load_archive(p);
            }
        }
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// A new folder for what is in `path`: "photos.tar.gz" → "photos".
fn extract_folder(path: &Path, parent: &Path) -> PathBuf {
    let name = display_name(path);
    let mut stem = paths::split_name(&name, false).0;
    stem = stem.strip_suffix(".tar").or(stem.strip_suffix(".TAR")).unwrap_or(stem);
    paths::unique_target(parent, stem, true)
}

/// Temporary folder for files opened or previewed from inside archives.
pub fn archive_temp_dir() -> PathBuf {
    std::env::temp_dir().join("Cairn").join("archive")
}

/// Extracts one file to the temporary folder, reusing an earlier copy.
pub fn extract_temp(path: &Path, entry: &ArcEntry, password: Option<&str>, limit: u64) -> Result<PathBuf, String> {
    let name = entry.name.rsplit('/').next().unwrap_or("file");
    let name = archive::safe_relative(name).ok_or("This name can't be used on this computer.")?;
    let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let dir = archive_temp_dir().join(format!("{:x}", xxhash_rust::xxh3::xxh3_64(format!("{}|{}|{stamp:?}", path.display(), entry.name).as_bytes())));
    let target = dir.join(name);
    if std::fs::metadata(&target).is_ok_and(|m| m.len() == entry.size && m.len() > 0) {
        return Ok(target);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut f = std::fs::File::create(&target).map_err(|e| e.to_string())?;
    let r = archive::extract_one(path, entry, password, &mut f, limit, &AtomicBool::new(false));
    drop(f);
    match r {
        Ok(_) => Ok(target),
        Err(e) => {
            let _ = std::fs::remove_file(&target);
            Err(e)
        }
    }
}

/// The folder that holds `path`, or the closest one above it that exists.
fn nearest_folder(path: &Path) -> PathBuf {
    path.ancestors().skip(1).find(|p| p.is_dir()).map(Path::to_path_buf).unwrap_or_default()
}

impl App {
    /// Cancels work started by [`App::begin_side_job`].
    pub fn cancel_side_job(&self, id: u64) -> bool {
        match self.side_jobs.get(&id) {
            Some(c) => {
                c.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }
}

pub fn wire(ui: &AppWindow) {
    let o = ui.global::<Overlays>();
    o.on_password_result(|ok, text| with_app(move |a| a.password_given(ok.then_some(text.as_str()))));
    o.on_pack_changed(|| with_app(|a| a.pack_changed()));
    o.on_pack_result(|ok| with_app(move |a| a.pack_result(ok)));
}
