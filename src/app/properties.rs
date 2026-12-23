//! Cairn's Properties: everything known about one or many items, and what
//! can be changed about them — name, dates, attributes or permissions, tags,
//! the mark of downloads — plus checksums and who is using a file.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use slint::{ComponentHandle, Model, SharedString};

use cairn::db::tag_key;
use cairn::fs::entry::{display_name, Entry};
use cairn::fs::history::OpKind;
use cairn::fs::jobs::Effect;
use cairn::fs::paths;
use cairn::platform::{clipboard, fileinfo, shell};
use cairn::util::{format_count, format_size, plural, to_local};

use super::{post, vec_model, with_app, App};
use crate::*;

#[derive(Default)]
pub struct Props {
    paths: Vec<PathBuf>,
    /// Ends counting and checksums when the window closes.
    cancel: Arc<AtomicBool>,
    /// As shown at first, to see what was changed.
    name: String,
    dates: [String; 3],
    mode: Option<u32>,
}

fn row(key: &str, value: impl Into<SharedString>) -> MetaRow {
    MetaRow { key: key.into(), value: value.into() }
}

/// "2026-12-18 14:03:22", easy to read and to edit.
fn date_text(t: Option<SystemTime>) -> String {
    t.and_then(to_local).map(|l| format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", l.year, l.month, l.day, l.hour, l.minute, l.second)).unwrap_or_default()
}

pub fn parse_date(s: &str) -> Result<SystemTime, String> {
    let n: Vec<u16> = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(u16::MAX)).collect();
    let get = |i: usize| n.get(i).copied().unwrap_or(0);
    let ok = (3..=6).contains(&n.len()) && n[0] >= 1970;
    ok.then(|| cairn::util::from_local(get(0), get(1), get(2), get(3), get(4), get(5))).flatten().ok_or_else(|| format!("\"{s}\" isn't a date. Write it like 2026-12-18 14:30."))
}

fn size_text(n: u64) -> String {
    if n < 1024 { plural(n, "byte", "bytes") } else { format!("{} ({} bytes)", format_size(n), format_count(n)) }
}

/// Totals of folders: size, size on disk, files, folders.
#[derive(Default, Clone, Copy)]
struct Totals {
    size: u64,
    disk: u64,
    files: u64,
    folders: u64,
}

fn count(paths: &[PathBuf], cancel: &AtomicBool, shown: &mut dyn FnMut(Totals)) -> Option<Totals> {
    let mut t = Totals::default();
    let mut stack: Vec<PathBuf> = paths.to_vec();
    let cluster = paths.first().map(|p| cluster_of(p)).unwrap_or(4096);
    let mut last = std::time::Instant::now();
    let add = |t: &mut Totals, md: &std::fs::Metadata| {
        t.files += 1;
        t.size += md.len();
        t.disk += md.len().div_ceil(cluster) * cluster;
    };
    while let Some(p) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
        if !md.is_dir() {
            add(&mut t, &md);
            continue;
        }
        t.folders += 1;
        for e in std::fs::read_dir(paths::to_long(&p)).into_iter().flatten().flatten() {
            let Ok(md) = e.metadata() else { continue };
            if !md.is_dir() {
                add(&mut t, &md);
            } else if cairn::fs::entry::attributes(&md) & cairn::fs::entry::ATTR_REPARSE == 0 {
                stack.push(e.path());
            }
        }
        if last.elapsed().as_millis() > 250 {
            last = std::time::Instant::now();
            shown(t);
        }
    }
    Some(t)
}

#[cfg(windows)]
fn cluster_of(p: &Path) -> u64 {
    fileinfo::cluster_size(p).unwrap_or(4096)
}
#[cfg(not(windows))]
fn cluster_of(_: &Path) -> u64 {
    4096
}

/// CRC-32, MD5, SHA-1, SHA-256 and SHA-512 in one pass over the file.
fn checksums(path: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<Vec<(&'static str, String)>, String> {
    use md5::Md5;
    use sha1::Sha1;
    use sha2::{Digest, Sha256, Sha512};
    let mut f = std::fs::File::open(paths::to_long(path)).map_err(|e| cairn::fs::listing::short_error(&e))?;
    let total = f.metadata().map(|m| m.len()).unwrap_or(0).max(1);
    let (mut crc, mut md, mut s1, mut s2, mut s5) = (flate2::Crc::new(), Md5::new(), Sha1::new(), Sha256::new(), Sha512::new());
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        crc.update(&buf[..n]);
        md.update(&buf[..n]);
        s1.update(&buf[..n]);
        s2.update(&buf[..n]);
        s5.update(&buf[..n]);
        done += n as u64;
        progress(done as f32 / total as f32);
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    Ok(vec![("CRC-32", format!("{:08x}", crc.sum())), ("MD5", hex(&md.finalize())), ("SHA-1", hex(&s1.finalize())), ("SHA-256", hex(&s2.finalize())), ("SHA-512", hex(&s5.finalize()))])
}

impl App {
    pub fn show_properties(&mut self) {
        let mut paths = self.selected_paths();
        if paths.is_empty() {
            paths.extend(self.pane().current_folder());
        }
        self.open_properties(paths);
    }

    pub fn open_properties(&mut self, paths: Vec<PathBuf>) {
        let entries: Vec<Entry> = paths.iter().filter_map(|p| Entry::from_path(p).ok()).collect();
        let Some(e) = entries.first() else {
            return self.error("This item no longer exists.");
        };
        self.props.cancel.store(true, Ordering::Relaxed);
        self.props = Props { paths: entries.iter().map(|e| e.path.clone()).collect(), name: e.name.clone(), ..Default::default() };
        let many = entries.len() > 1;
        let ui = self.ui();
        let d = ui.global::<PropsData>();
        let one = e.path.clone();
        let is_root = one.parent().is_none();
        d.set_many(many);
        d.set_title(if many { format!("{} items", format_count(entries.len() as u64)) } else { e.name.clone() }.into());
        d.set_category(if many { 1 } else { e.category.as_i32() });
        d.set_is_dir(entries.iter().any(|e| e.is_dir));
        d.set_is_file(!many && !e.is_dir);
        d.set_name(e.name.as_str().into());
        d.set_can_rename(!many && !is_root);
        d.set_error("".into());
        // Dates
        self.props.dates = if many { Default::default() } else { [date_text(e.created), date_text(e.modified), date_text(e.accessed)] };
        d.set_created(self.props.dates[0].as_str().into());
        d.set_modified(self.props.dates[1].as_str().into());
        d.set_accessed(self.props.dates[2].as_str().into());
        d.set_can_set_created(cfg!(windows));
        // Attributes: on, off, or mixed for several items.
        let attrs: Vec<u32> = entries.iter().map(|e| e.attrs).collect();
        let rows = fileinfo::EDITABLE
            .iter()
            .map(|(bit, title, hint)| {
                let n = attrs.iter().filter(|a| *a & bit != 0).count();
                AttrRow { bit: *bit as i32, title: (*title).into(), hint: (*hint).into(), state: if n == 0 { 0 } else if n == attrs.len() { 1 } else { 2 }, was: if n == 0 { 0 } else if n == attrs.len() { 1 } else { 2 } }
            })
            .collect();
        d.set_attributes(vec_model(rows));
        self.props.mode = if many { None } else { fileinfo::mode(&one) };
        d.set_has_mode(self.props.mode.is_some());
        d.set_mode(self.props.mode.unwrap_or(0) as i32);
        d.set_apply_inside(false);
        // Tags
        let masks: Vec<u8> = self.props.paths.iter().map(|p| self.tags.get(&tag_key(p)).copied().unwrap_or(0)).collect();
        d.set_tags(masks.iter().fold(0x7F, |a, b| a & b) as i32);
        // What is known at once; the rest follows.
        let mut general = Vec::new();
        if many {
            let (files, folders) = (entries.iter().filter(|e| !e.is_dir).count() as u64, entries.iter().filter(|e| e.is_dir).count() as u64);
            general.push(row("Selected", format!("{}, {}", plural(files, "file", "files"), plural(folders, "folder", "folders"))));
            let parent = one.parent().map(Path::to_path_buf);
            let same = entries.iter().all(|e| e.path.parent() == parent.as_deref());
            general.push(row("Location", if same { parent.map(|p| p.display().to_string()).unwrap_or_default() } else { "Different folders".into() }));
            let kinds: std::collections::BTreeSet<String> = entries.iter().map(|e| e.kind_label()).collect();
            general.push(row("Types", if kinds.len() > 6 { format!("{} different types", kinds.len()) } else { kinds.into_iter().collect::<Vec<_>>().join(", ") }));
        } else {
            let ext = e.extension();
            general.push(row("Type", if ext.is_empty() { e.kind_label() } else { format!("{} (.{ext})", e.kind_label()) }));
            general.push(row("Location", one.parent().map(|p| p.display().to_string()).unwrap_or_default()));
        }
        let folders = entries.iter().any(|e| e.is_dir);
        let size: u64 = entries.iter().map(|e| e.size).sum();
        general.push(row("Size", if folders { "Calculating…".into() } else { size_text(size) }));
        if folders {
            general.push(row("Size on disk", "Calculating…"));
            general.push(row("Contains", "Counting…"));
        }
        if !many {
            for (name, at) in [("Created", e.created), ("Modified", e.modified), ("Accessed", e.accessed)] {
                if at.is_some() {
                    general.push(row(name, cairn::util::format_datetime(at)));
                }
            }
            let on: Vec<&str> = fileinfo::EDITABLE.iter().filter(|(bit, ..)| e.attrs & bit != 0).map(|(_, title, _)| *title).collect();
            general.push(row("Attributes", if on.is_empty() { "None set".to_string() } else { on.join(", ") }));
        }
        if let (false, Some(drive)) = (many, self.drives.iter().find(|d| paths::eq_ignore_case(&d.root, &one)).filter(|d| d.total > 0)) {
            general.push(row("Drive", format!("{} used, {} free of {} · {}", format_size(drive.total - drive.free), format_size(drive.free), format_size(drive.total), drive.fs)));
        }
        // What is read a moment later has its place already: nothing moves
        // away from under the pointer.
        if !many {
            if !e.is_dir {
                general.push(row("Opens with", "…"));
                general.push(row("Size on disk", "…"));
            }
            general.push(row("Owner", "…"));
        }
        d.set_general(vec_model(general));
        d.set_details(vec_model(vec![]));
        d.set_checksums(vec_model(vec![]));
        d.set_checksum_progress(-1.0);
        d.set_expected("".into());
        d.set_match_state(0);
        d.set_users(vec_model(vec![]));
        d.set_users_note("".into());
        d.set_blocked(false);
        let security: Vec<MetaRow> = if many {
            vec![]
        } else {
            match cairn::platform::security::read(&one) {
                Ok(s) => std::iter::once(row("Owner", s.owner)).chain(s.entries.into_iter().map(|a| row(&a.account, format!("{} {}{}", if a.allow { "Allow" } else { "Deny" }, a.rights, if a.inherited { " · inherited" } else { "" })))).collect(),
                Err(m) => vec![row("Permissions", m)],
            }
        };
        d.set_security(vec_model(security));
        d.set_tab(0);
        ui.global::<Overlays>().set_props_visible(true);
        self.window_opened();
        self.load_properties(entries);
    }

    fn load_properties(&mut self, entries: Vec<Entry>) {
        let cancel = self.props.cancel.clone();
        std::thread::spawn(move || {
            cairn::platform::thumbs::com_init(true);
            let first = entries[0].clone();
            if entries.len() == 1 {
                let i = fileinfo::read(&first.path);
                let mut more = Vec::new();
                if let Some(t) = &i.target {
                    more.push(row("Points to", t.as_str()));
                }
                if let Some(a) = &i.opens_with {
                    more.push(row("Opens with", a.as_str()));
                }
                if let Some(s) = i.size_on_disk {
                    more.push(row("Size on disk", size_text(s)));
                }
                if let Ok(s) = cairn::platform::security::read(&first.path) {
                    more.push(row("Owner", s.owner));
                }
                let mut details: Vec<MetaRow> = cairn::platform::props::all(&first.path, first.category).into_iter().map(|(k, v)| row(&k, v)).collect();
                if first.category == cairn::fs::entry::Category::Image && !details.iter().any(|r| r.key == "Dimensions") {
                    if let Some((w, h)) = cairn::preview::image_dimensions(&first.path) {
                        details.insert(0, row("Dimensions", format!("{w} × {h}")));
                    }
                }
                let mut extra = vec![row("Full path", first.path.display().to_string())];
                if let Some(s) = &i.short_name {
                    extra.push(row("Short name", s.as_str()));
                }
                if i.hard_links > 1 && !first.is_dir {
                    extra.push(row("Hard links", format!("{} names point to this file", i.hard_links)));
                }
                extra.push(row("File number", i.file_id.as_str()));
                for (n, size) in i.streams.iter().filter(|s| s.0 != "Zone.Identifier") {
                    extra.push(row("Attached data", format!("{n} ({})", format_size(*size))));
                }
                details.extend(extra);
                let origin = i.downloaded_from.clone();
                post(move |app| {
                    if app.props.paths.first() != Some(&first.path) || app.props.paths.len() != 1 {
                        return;
                    }
                    let ui = app.ui();
                    let d = ui.global::<PropsData>();
                    let mut g = super::model_vec(&d.get_general());
                    for m in more {
                        match g.iter_mut().find(|r| r.key == m.key) {
                            Some(r) => *r = m,
                            None => g.push(m),
                        }
                    }
                    // What couldn't be found out has nothing to show.
                    g.retain(|r| r.value != "…");
                    d.set_general(vec_model(g));
                    d.set_details(vec_model(details));
                    d.set_blocked(origin.is_some());
                    d.set_origin(origin.unwrap_or_default().into());
                });
            }
            if entries.iter().any(|e| e.is_dir) {
                let paths: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
                let inside = entries.iter().filter(|e| e.is_dir).count() as u64;
                let show = move |t: Totals, done: bool| {
                    let key = paths.clone();
                    post(move |app| {
                        if app.props.paths != key {
                            return;
                        }
                        let ui = app.ui();
                        let d = ui.global::<PropsData>();
                        let dots = if done { "" } else { " so far…" };
                        let g: Vec<MetaRow> = super::model_vec(&d.get_general())
                            .into_iter()
                            .filter(|r| r.key != "Size on disk")
                            .flat_map(|r| match r.key.as_str() {
                                "Size" => vec![row("Size", format!("{}{dots}", size_text(t.size))), row("Size on disk", format!("{}{dots}", size_text(t.disk)))],
                                // The chosen folders themselves don't count.
                                "Contains" => vec![row("Contains", format!("{}, {}{dots}", plural(t.files, "file", "files"), plural(t.folders.saturating_sub(inside), "folder", "folders")))],
                                _ => vec![r],
                            })
                            .collect();
                        d.set_general(vec_model(g));
                    });
                };
                let paths: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
                if let Some(t) = count(&paths, &cancel, &mut |t| show(t, false)) {
                    show(t, true);
                }
            }
        });
    }

    fn props_apply(&mut self) {
        match self.props_save() {
            Ok(changed) => {
                if changed {
                    self.toast("Changes saved", 1, None);
                }
                self.props_close();
            }
            Err(e) => {
                let folder = self.props.paths.first().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_default();
                let blocked = cairn::fs::blocked::blocks(&folder);
                self.ui().global::<PropsData>().set_error(if blocked { format!("{}.", cairn::fs::jobs::BLOCKED) } else { e }.into());
            }
        }
    }

    /// Saves what was changed; the name last, because everything else needs
    /// the old one.
    fn props_save(&mut self) -> Result<bool, String> {
        let ui = self.ui();
        let d = ui.global::<PropsData>();
        let paths = self.props.paths.clone();
        let Some(first) = paths.first().cloned() else { return Ok(false) };
        let mut changed = false;
        // Check everything before touching anything.
        let name = d.get_name().trim().to_string();
        let rename = d.get_can_rename() && name != self.props.name;
        let new_path = first.with_file_name(&name);
        if rename {
            paths::validate_name(&name)?;
            if name.to_lowercase() != self.props.name.to_lowercase() && paths::exists_no_follow(&new_path) {
                return Err(format!("\"{name}\" already exists in this folder."));
            }
        }
        let mut times = [None; 3];
        for (i, text) in [d.get_created(), d.get_modified(), d.get_accessed()].iter().enumerate() {
            if text.trim() != self.props.dates[i] && !text.trim().is_empty() {
                times[i] = Some(parse_date(text.trim())?);
            }
        }
        let (mut on, mut off) = (0u32, 0u32);
        for a in d.get_attributes().iter().filter(|a| a.state != a.was) {
            match a.state {
                1 => on |= a.bit as u32,
                0 => off |= a.bit as u32,
                _ => {}
            }
        }
        let mode = Some(d.get_mode() as u32).filter(|m| self.props.mode.is_some_and(|old| old != *m));
        let inside = d.get_apply_inside() && d.get_is_dir();
        let apply = |p: &Path| -> Result<(), String> {
            let bad = |e: String| format!("\"{}\" wasn't changed: {e}.", display_name(p));
            if on | off != 0 {
                fileinfo::set_attributes(p, on, off).map_err(bad)?;
            }
            if let Some(m) = mode {
                // Folders need "execute" to be opened.
                let m = if inside && p != first && p.is_dir() { m | (m & 0o444) >> 2 } else { m };
                fileinfo::set_mode(p, m).map_err(bad)?;
            }
            if times.iter().any(Option::is_some) {
                fileinfo::set_times(p, times[0], times[1], times[2]).map_err(bad)?;
            }
            Ok(())
        };
        if on | off != 0 || mode.is_some() || times.iter().any(Option::is_some) {
            changed = true;
            for p in &paths {
                apply(p)?;
            }
            if inside {
                let list: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
                let (done, problems) = apply_inside(&list, &apply);
                if problems > 0 {
                    self.toast(format!("{} changed inside; {} couldn't be", plural(done, "item", "items"), plural(problems, "item", "items")), 2, None);
                }
            }
        }
        let tags = d.get_tags() as u8;
        let all = paths.iter().map(|p| self.tags.get(&tag_key(p)).copied().unwrap_or(0)).fold(0x7F, |a, b| a & b);
        if tags != all {
            changed = true;
            for i in 0..7 {
                if (tags ^ all) >> i & 1 != 0 {
                    // Switches it on for all that don't have it, or off.
                    self.toggle_tag(&paths, i);
                }
            }
        }
        if rename {
            changed = true;
            cairn::fs::watcher::let_go(&first);
            let renamed = std::fs::rename(&first, &new_path);
            if renamed.is_ok() {
                self.follow_folders(&[(first.clone(), new_path.clone())]);
            }
            self.watch_again();
            renamed.map_err(|e| format!("Couldn't rename it: {}.", cairn::fs::listing::short_error(&e)))?;
            self.record(OpKind::Rename, format!("Renamed \"{}\" to \"{name}\"", self.props.name), vec![Effect::Moved { from: first.clone(), to: new_path.clone() }]);
            if let Some(dir) = new_path.parent() {
                self.select_after_refresh(dir, new_path.clone());
            }
        }
        if changed {
            let folders: Vec<PathBuf> = paths.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
            self.refresh_folders(&folders);
        }
        Ok(changed)
    }

    fn props_close(&mut self) {
        self.props.cancel.store(true, Ordering::Relaxed);
        self.props.paths.clear();
        self.ui().global::<Overlays>().set_props_visible(false);
        self.request_list_focus();
    }

    fn props_action(&mut self, act: &str) {
        let Some(path) = self.props.paths.first().cloned() else { return };
        let ui = self.ui();
        let d = ui.global::<PropsData>();
        match act {
            "native" => {
                if let Err(e) = shell::properties(&path) {
                    self.error(e);
                }
            }
            "open-with" => {
                if let Err(e) = shell::open_with(&path) {
                    self.error(e);
                }
            }
            "now" => d.set_modified(date_text(Some(SystemTime::now())).into()),
            "copy-path" => {
                let _ = clipboard::set_text(&path.to_string_lossy());
                self.toast("Path copied", 1, None);
            }
            "unblock" => match fileinfo::unblock(&path) {
                Ok(()) => d.set_blocked(false),
                Err(e) => d.set_error(format!("The mark couldn't be removed: {e}.").into()),
            },
            "users" => {
                d.set_users_note("Looking…".into());
                let paths = self.props.paths.clone();
                std::thread::spawn(move || {
                    let r = fileinfo::users(&paths);
                    post(move |app| {
                        if app.props.paths != paths {
                            return;
                        }
                        let ui = app.ui();
                        let d = ui.global::<PropsData>();
                        match r {
                            Ok(list) => {
                                d.set_users_note(if list.is_empty() { "No program has it open." } else { "" }.into());
                                d.set_users(vec_model(list.into_iter().map(|u| row(&u.name, format!("{} · process {}", u.kind, u.pid))).collect()));
                            }
                            Err(e) => d.set_users_note(format!("This couldn't be found out: {e}").into()),
                        }
                    });
                });
            }
            "checksums" => {
                d.set_checksum_progress(0.0);
                let cancel = self.props.cancel.clone();
                std::thread::spawn(move || {
                    let mut last = std::time::Instant::now();
                    let key = path.clone();
                    let r = checksums(&path, &cancel, &mut |f| {
                        if last.elapsed().as_millis() > 100 {
                            last = std::time::Instant::now();
                            let key = key.clone();
                            post(move |app| {
                                if app.props.paths.first() == Some(&key) {
                                    app.ui().global::<PropsData>().set_checksum_progress(f);
                                }
                            });
                        }
                    });
                    post(move |app| {
                        if app.props.paths.first() != Some(&path) {
                            return;
                        }
                        let ui = app.ui();
                        let d = ui.global::<PropsData>();
                        d.set_checksum_progress(-1.0);
                        match r {
                            Ok(v) => d.set_checksums(vec_model(v.into_iter().map(|(k, v)| row(k, v)).collect())),
                            Err(e) => d.set_error(format!("The checksums couldn't be worked out: {e}.").into()),
                        }
                        app.props_compare();
                    });
                });
            }
            "compare" => self.props_compare(),
            act => {
                if let Some(text) = act.strip_prefix("copy:") {
                    let _ = clipboard::set_text(text);
                    self.toast("Copied", 1, None);
                }
            }
        }
    }

    /// Compares a pasted checksum with the calculated ones.
    fn props_compare(&mut self) {
        let ui = self.ui();
        let d = ui.global::<PropsData>();
        let want: String = d.get_expected().chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_lowercase();
        let have = super::model_vec(&d.get_checksums());
        d.set_match_state(if want.len() < 8 || have.is_empty() { 0 } else if have.iter().any(|r| r.value == want.as_str()) { 1 } else { 2 });
    }
}

/// Applies a change to everything inside folders: (changed, failed).
fn apply_inside(folders: &[PathBuf], apply: &dyn Fn(&Path) -> Result<(), String>) -> (u64, u64) {
    let (mut done, mut bad) = (0, 0);
    let mut stack = folders.to_vec();
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            match apply(&p) {
                Ok(()) => done += 1,
                Err(_) => bad += 1,
            }
            if e.metadata().is_ok_and(|m| m.is_dir() && cairn::fs::entry::attributes(&m) & cairn::fs::entry::ATTR_REPARSE == 0) {
                stack.push(p);
            }
        }
    }
    (done, bad)
}

pub fn wire(ui: &AppWindow) {
    let d = ui.global::<PropsData>();
    d.on_apply(|| with_app(|a| a.props_apply()));
    d.on_close(|| with_app(|a| a.props_close()));
    d.on_action(|act| with_app(move |a| a.props_action(&act)));
    d.on_set_attribute(|i, state| {
        with_app(move |a| {
            let m = a.ui().global::<PropsData>().get_attributes();
            if let Some(mut r) = m.row_data(i as usize) {
                r.state = state;
                m.set_row_data(i as usize, r);
            }
        })
    });
    d.on_bit_set(|value, bit| value >> bit & 1 != 0);
    d.on_bit_toggle(|value, bit| value ^ 1 << bit);
    d.on_mode_text(|m| {
        let letters = |b: i32| format!("{}{}{}", if b & 4 != 0 { 'r' } else { '-' }, if b & 2 != 0 { 'w' } else { '-' }, if b & 1 != 0 { 'x' } else { '-' });
        format!("{:03o}  {}{}{}", m & 0o777, letters(m >> 6), letters(m >> 3), letters(m)).into()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_back() {
        let t = cairn::util::from_local(2026, 12, 18, 14, 3, 22);
        assert_eq!(date_text(t), "2026-12-18 14:03:22");
        assert_eq!(parse_date("2026-12-18 14:03:22").ok(), t);
        assert_eq!(parse_date("2026/12/18 14.03").ok(), cairn::util::from_local(2026, 12, 18, 14, 3, 0));
        for bad in ["", "yesterday", "2026-13-01", "2026-02-31", "12-18"] {
            assert!(parse_date(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checksums_are_right() {
        let p = std::env::temp_dir().join(format!("cairn-sum-{}.txt", std::process::id()));
        std::fs::write(&p, "abc").unwrap();
        let c = checksums(&p, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(c[0].1, "352441c2");
        assert_eq!(c[1].1, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(c[2].1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(c[3].1, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        std::fs::remove_file(&p).unwrap();
    }
}
