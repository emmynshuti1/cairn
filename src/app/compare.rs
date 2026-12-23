//! "Compare panes": shows how the folders of the two panes differ, with
//! everything inside them, and brings one in line with the other.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use slint::ComponentHandle;

use cairn::fs::entry::display_name;
use cairn::fs::foldercmp::{self, Diff, Mode, Row};
use cairn::fs::jobs::{ConflictPolicy, JobKind, JobSpec};
use cairn::util::{format_count, format_datetime, format_size, plural};

use super::{post, vec_model, with_app, App, ConfirmAction};
use crate::*;

pub struct Comparison {
    left: PathBuf,
    right: PathBuf,
    rows: Vec<Row>,
    cancel: Arc<AtomicBool>,
    pending: Option<Mode>,
}

/// Which rows a tab of the window shows.
fn shown(tab: i32, d: Diff) -> bool {
    match tab {
        0 => d != Diff::Same,
        1 => matches!(d, Diff::OnlyLeft),
        2 => matches!(d, Diff::OnlyRight),
        3 => matches!(d, Diff::LeftNewer | Diff::RightNewer | Diff::Different),
        _ => d == Diff::Same,
    }
}

impl App {
    pub fn open_compare(&mut self) {
        if !self.split {
            return self.toast("Open split view (Ctrl+\\) with a folder on each side, then compare them.", 0, None);
        }
        let (Some(left), Some(right)) = (self.panes[0].current_folder(), self.panes[1].current_folder()) else {
            return self.error("Both panes have to show a folder.");
        };
        if cairn::fs::paths::eq_ignore_case(&left, &right) {
            return self.toast("Both panes show the same folder.", 0, None);
        }
        if cairn::fs::paths::is_within(&left, &right) || cairn::fs::paths::is_within(&right, &left) {
            return self.toast("One of these folders is inside the other, so they can't be compared.", 2, None);
        }
        let ui = self.ui();
        ui.global::<CompareData>().set_deep(false);
        ui.global::<Overlays>().set_compare_visible(true);
        self.window_opened();
        self.compare = Some(Comparison { left, right, rows: vec![], cancel: Arc::new(AtomicBool::new(false)), pending: None });
        self.run_compare();
    }

    fn run_compare(&mut self) {
        let Some(c) = &mut self.compare else { return };
        c.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        c.cancel = cancel.clone();
        c.rows.clear();
        let (left, right) = (c.left.clone(), c.right.clone());
        let ui = self.ui();
        let d = ui.global::<CompareData>();
        d.set_left(left.display().to_string().into());
        d.set_right(right.display().to_string().into());
        d.set_running(true);
        d.set_status("Comparing…".into());
        d.set_rows(vec_model(vec![]));
        let deep = d.get_deep();
        std::thread::spawn(move || {
            let token = cancel.clone();
            let mut last = std::time::Instant::now();
            let r = foldercmp::compare(&left, &right, deep, &cancel, &mut |n| {
                if last.elapsed().as_millis() > 200 {
                    last = std::time::Instant::now();
                    post(move |app| app.ui().global::<CompareData>().set_status(format!("Comparing… {} items", format_count(n)).into()));
                }
            });
            post(move |app| {
                let Some(c) = app.compare.as_mut().filter(|c| Arc::ptr_eq(&c.cancel, &token)) else { return };
                let ui = app.ui.upgrade().expect("window");
                let d = ui.global::<CompareData>();
                d.set_running(false);
                match r {
                    Ok(rows) => c.rows = rows,
                    Err(e) => {
                        d.set_status(e.into());
                        return;
                    }
                }
                app.show_compare();
            });
        });
    }

    fn show_compare(&mut self) {
        let Some(c) = &self.compare else { return };
        let ui = self.ui();
        let d = ui.global::<CompareData>();
        let count = |f: &dyn Fn(Diff) -> bool| c.rows.iter().filter(|r| f(r.diff)).count() as u64;
        let differ = count(&|d| d != Diff::Same);
        let same = count(&|d| d == Diff::Same);
        d.set_status(if differ == 0 { format!("No differences: all {} files are the same.", format_count(same)) } else { format!("{} · {} the same", plural(differ, "difference", "differences"), format_count(same)) }.into());
        d.set_identical(differ == 0);
        let side = |s: &Option<(u64, Option<std::time::SystemTime>)>, is_dir: bool| match s {
            None => "—".to_string(),
            Some((_, t)) if is_dir => format!("folder · {}", format_datetime(*t)),
            Some((n, t)) => format!("{} · {}", format_size(*n), format_datetime(*t)),
        };
        let tab = d.get_tab();
        let rows: Vec<CompareRow> = c
            .rows
            .iter()
            .filter(|r| shown(tab, r.diff))
            .take(5000)
            .map(|r| CompareRow {
                name: r.rel.display().to_string().into(),
                is_dir: r.is_dir,
                left: side(&r.left, r.is_dir).into(),
                right: side(&r.right, r.is_dir).into(),
                diff: match r.diff {
                    Diff::OnlyLeft => 1,
                    Diff::OnlyRight => 2,
                    Diff::LeftNewer => 3,
                    Diff::RightNewer => 4,
                    Diff::Different => 5,
                    Diff::Same => 0,
                },
            })
            .collect();
        d.set_rows(vec_model(rows));
    }

    fn compare_action(&mut self, act: &str) {
        match act {
            "again" => self.run_compare(),
            "tab" => self.show_compare(),
            "update-right" => self.ask_sync(Mode::UpdateRight),
            "update-left" => self.ask_sync(Mode::UpdateLeft),
            "both" => self.ask_sync(Mode::Both),
            "mirror" => self.ask_sync(Mode::MirrorRight),
            _ => {
                if let Some(c) = self.compare.take() {
                    c.cancel.store(true, Ordering::Relaxed);
                }
                self.ui().global::<Overlays>().set_compare_visible(false);
                self.request_list_focus();
            }
        }
    }

    fn ask_sync(&mut self, mode: Mode) {
        let Some(c) = &mut self.compare else { return };
        let plan = foldercmp::plan(&c.rows, mode);
        if plan.copies.is_empty() && plan.delete_right.is_empty() {
            let note = if plan.unclear > 0 { " Files that differ but have the same date are left for you to decide." } else { "" };
            return self.toast(format!("There is nothing to copy this way.{note}"), 0, None);
        }
        c.pending = Some(mode);
        let (l, r) = (display_name(&c.left), display_name(&c.right));
        let to_right = plan.copies.iter().filter(|x| x.1).count() as u64;
        let to_left = plan.copies.len() as u64 - to_right;
        let mut lines = Vec::new();
        if to_right > 0 {
            lines.push(format!("Copy {} to \"{r}\"", plural(to_right, "item", "items")));
        }
        if to_left > 0 {
            lines.push(format!("Copy {} to \"{l}\"", plural(to_left, "item", "items")));
        }
        if !plan.delete_right.is_empty() {
            lines.push(format!("Move {} that \"{l}\" doesn't have from \"{r}\" to the Recycle Bin", plural(plan.delete_right.len() as u64, "item", "items")));
        }
        let no_bin = [&c.left, &c.right].into_iter().any(|d| !cairn::fs::recycle::has_recycle_bin(d));
        if !plan.delete_right.is_empty() && !cairn::fs::recycle::has_recycle_bin(&c.right) {
            return self.error("This drive has no Recycle Bin, so Cairn won't mirror to it: extra files would be lost for good. Use \"Update the right\" instead.");
        }
        let detail = if no_bin { "One of the drives has no Recycle Bin: older versions there are replaced for good." } else { "Older versions go to the Recycle Bin, and you can undo this." };
        let danger = no_bin || !plan.delete_right.is_empty();
        self.ask_confirm(ConfirmAction::Sync, "Bring the folders in line?", &lines.join(".\n"), detail, "Start", danger);
    }

    pub fn sync_confirmed(&mut self) {
        let Some(c) = &mut self.compare else { return };
        let Some(mode) = c.pending.take() else { return };
        let plan = foldercmp::plan(&c.rows, mode);
        let (left, right) = (c.left.clone(), c.right.clone());
        for to_right in [true, false] {
            let (from, to) = if to_right { (&left, &right) } else { (&right, &left) };
            // One job per target folder keeps each job's items together.
            let mut by_folder: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
            for (rel, _) in plan.copies.iter().filter(|x| x.1 == to_right) {
                by_folder.entry(to.join(rel).parent().map(|p| p.to_path_buf()).unwrap_or_else(|| to.clone())).or_default().push(from.join(rel));
            }
            for (dest, sources) in by_folder {
                let n = sources.len() as u64;
                let mut spec = JobSpec::new(JobKind::Copy, sources, Some(dest.clone()), ConflictPolicy::Replace);
                spec.label = Some(format!("Synchronise: copy {} to \"{}\"", plural(n, "item", "items"), display_name(&dest)));
                self.submit_job(spec);
            }
        }
        if !plan.delete_right.is_empty() {
            self.submit_job(JobSpec::new(JobKind::Recycle, plan.delete_right.iter().map(|r| right.join(r)).collect(), None, ConflictPolicy::Skip));
        }
        self.compare_action("close");
        self.toast("Bringing the folders in line — see Operations for progress", 0, None);
    }
}

pub fn wire(ui: &AppWindow) {
    ui.global::<CompareData>().on_action(|act| with_app(move |a| a.compare_action(&act)));
}
