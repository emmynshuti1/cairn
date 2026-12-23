//! Operation history and honest undo.
//!
//! Every completed change is recorded with its effects. Undo is offered only
//! when the change is genuinely reversible, and before acting it checks that
//! the disk still looks the way the change left it. If not, it refuses with a
//! reason instead of guessing.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::entry::display_name;
use super::jobs::{ConflictPolicy, Effect, JobKind, JobSpec};
use super::{paths, recycle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
    Recycle,
    Delete,
    Rename,
    NewFolder,
    NewFile,
    Undo,
}

impl OpKind {
    pub fn code(self) -> &'static str {
        match self {
            OpKind::Copy => "copy",
            OpKind::Move => "move",
            OpKind::Recycle => "recycle",
            OpKind::Delete => "delete",
            OpKind::Rename => "rename",
            OpKind::NewFolder => "newfolder",
            OpKind::NewFile => "newfile",
            OpKind::Undo => "undo",
        }
    }
    pub fn from_code(s: &str) -> OpKind {
        match s {
            "copy" => OpKind::Copy,
            "move" => OpKind::Move,
            "recycle" => OpKind::Recycle,
            "delete" => OpKind::Delete,
            "rename" => OpKind::Rename,
            "newfolder" => OpKind::NewFolder,
            "newfile" => OpKind::NewFile,
            _ => OpKind::Undo,
        }
    }
    pub fn from_job(k: JobKind) -> OpKind {
        match k {
            JobKind::Copy => OpKind::Copy,
            JobKind::Move => OpKind::Move,
            JobKind::Recycle => OpKind::Recycle,
            JobKind::Delete => OpKind::Delete,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpRecord {
    pub id: u64,
    pub time: SystemTime,
    pub kind: OpKind,
    pub summary: String,
    pub effects: Vec<Effect>,
    pub undone: bool,
}

impl OpRecord {
    /// Whether undo is possible in principle, and if not, why.
    pub fn undo_status(&self) -> (bool, String) {
        if self.undone {
            return (false, String::new());
        }
        if self.kind == OpKind::Undo {
            return (false, "Undo actions can't be undone; repeat the original action instead.".into());
        }
        if self.effects.iter().any(|e| matches!(e, Effect::Deleted(_))) {
            return (false, "Permanently deleted items can't be restored.".into());
        }
        if self.effects.is_empty() {
            return (false, "Nothing was changed.".into());
        }
        if self.effects.iter().any(|e| matches!(e, Effect::Replaced { recyclable: false, .. })) {
            return (true, "Replaced files on this drive were deleted permanently and can't be brought back.".into());
        }
        (true, String::new())
    }
}

/// A validated undo, ready to run.
#[derive(Debug, Default)]
pub struct UndoPlan {
    /// Same-volume moves/renames back: (current, original).
    pub renames: Vec<(PathBuf, PathBuf)>,
    /// Items created by the operation, to be sent to the Recycle Bin.
    pub recycle: Vec<PathBuf>,
    /// Folders made to move files into; they go if they are empty again.
    pub empty_dirs: Vec<PathBuf>,
    /// Items to restore from the Recycle Bin: (original path, deleted not before).
    pub restore: Vec<(PathBuf, SystemTime)>,
    /// Cross-volume moves back, run through the job queue for progress.
    pub job: Option<JobSpec>,
    /// Items that can't be undone, with reasons (shown to the user).
    pub problems: Vec<String>,
}

impl UndoPlan {
    pub fn is_empty(&self) -> bool {
        self.renames.is_empty() && self.recycle.is_empty() && self.restore.is_empty() && self.job.is_none()
    }
}

pub fn plan_undo(rec: &OpRecord) -> Result<UndoPlan, String> {
    let (ok, why) = rec.undo_status();
    if !ok {
        return Err(if why.is_empty() { "This change can't be undone.".into() } else { why });
    }
    let mut plan = UndoPlan::default();
    let mut job_sources = Vec::new();
    let mut job_targets = Vec::new();
    for e in &rec.effects {
        match e {
            Effect::Created(p) => {
                if !paths::exists_no_follow(p) {
                    plan.problems.push(format!("\"{}\" no longer exists.", display_name(p)));
                } else if rec.kind == OpKind::NewFolder && std::fs::read_dir(p).map(|mut d| d.next().is_some()).unwrap_or(false) {
                    plan.problems.push(format!("\"{}\" is no longer empty, so it was left in place.", display_name(p)));
                } else if rec.kind == OpKind::Move && p.is_dir() {
                    plan.empty_dirs.push(p.clone());
                } else {
                    plan.recycle.push(p.clone());
                }
            }
            Effect::Moved { from, to } => {
                if !paths::exists_no_follow(to) {
                    plan.problems.push(format!("\"{}\" is no longer where it was moved to.", display_name(to)));
                } else if paths::exists_no_follow(from) && !paths::eq_ignore_case(from, to) {
                    plan.problems.push(format!("Something new now exists at \"{}\".", from.display()));
                } else if paths::same_volume(from, to) {
                    plan.renames.push((to.clone(), from.clone()));
                } else {
                    job_sources.push(to.clone());
                    job_targets.push(from.clone());
                }
            }
            Effect::Recycled { original, at } => {
                if paths::exists_no_follow(original) {
                    plan.problems.push(format!("Something new now exists at \"{}\".", original.display()));
                } else {
                    plan.restore.push((original.clone(), *at));
                }
            }
            Effect::Replaced { target, at, recyclable } => {
                if *recyclable {
                    plan.restore.push((target.clone(), *at));
                }
            }
            Effect::Deleted(_) => unreachable!("checked by undo_status"),
        }
    }
    if !job_sources.is_empty() {
        let dest = job_targets[0].parent().map(Path::to_path_buf);
        let mut spec = JobSpec::new(JobKind::Move, job_sources, dest, ConflictPolicy::Ask);
        spec.targets = Some(job_targets);
        spec.label = Some(format!("Undo: {}", rec.summary));
        plan.job = Some(spec);
    }
    if plan.is_empty() {
        return Err(plan.problems.first().cloned().unwrap_or_else(|| "Nothing left to undo.".into()));
    }
    Ok(plan)
}

/// Runs the direct (fast) part of an undo plan: renames, Recycle Bin and
/// restores. Order matters: new items leave first, then old ones return.
/// Returns problems encountered (empty = full success).
pub fn run_direct(plan: &UndoPlan) -> Vec<String> {
    let mut problems = plan.problems.clone();
    for (current, original) in &plan.renames {
        if let Some(parent) = original.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        super::watcher::let_go(current);
        if let Err(e) = std::fs::rename(current, original) {
            problems.push(format!("Couldn't move \"{}\" back: {}", display_name(current), super::listing::short_error(&e)));
        }
    }
    for d in plan.empty_dirs.iter().rev() {
        let _ = std::fs::remove_dir(d); // fails, as it should, if something is in it
    }
    if !plan.recycle.is_empty() {
        if let Err(e) = recycle::send_to_recycle_bin(&plan.recycle) {
            problems.push(e);
        }
    }
    for (original, at) in &plan.restore {
        if let Err(e) = recycle::restore(original, *at) {
            problems.push(e);
        }
    }
    problems
}

// ---- Serialisation for the database ---------------------------------------

fn ms(t: SystemTime) -> u128 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn from_ms(s: &str) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(s.parse::<u64>().unwrap_or(0))
}

/// One effect per line, tab-separated (Windows file names can't contain tabs
/// or newlines).
pub fn encode_effects(effects: &[Effect]) -> String {
    let mut out = String::new();
    for e in effects {
        let line = match e {
            Effect::Created(p) => format!("C\t{}", p.display()),
            Effect::Moved { from, to } => format!("M\t{}\t{}", from.display(), to.display()),
            Effect::Recycled { original, at } => format!("R\t{}\t{}", original.display(), ms(*at)),
            Effect::Replaced { target, at, recyclable } => format!("P\t{}\t{}\t{}", target.display(), ms(*at), *recyclable as u8),
            Effect::Deleted(p) => format!("D\t{}", p.display()),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

pub fn decode_effects(s: &str) -> Vec<Effect> {
    s.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["C", p] => Some(Effect::Created(PathBuf::from(p))),
                ["M", a, b] => Some(Effect::Moved { from: PathBuf::from(a), to: PathBuf::from(b) }),
                ["R", p, t] => Some(Effect::Recycled { original: PathBuf::from(p), at: from_ms(t) }),
                ["P", p, t, r] => Some(Effect::Replaced { target: PathBuf::from(p), at: from_ms(t), recyclable: *r == "1" }),
                ["D", p] => Some(Effect::Deleted(PathBuf::from(p))),
                _ => None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cairn-hist-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rec(kind: OpKind, effects: Vec<Effect>) -> OpRecord {
        OpRecord { id: 1, time: SystemTime::now(), kind, summary: "test".into(), effects, undone: false }
    }

    #[test]
    fn effects_round_trip() {
        let t = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
        let effects = vec![
            Effect::Created(PathBuf::from(r"C:\a b\c.txt")),
            Effect::Moved { from: PathBuf::from(r"C:\x"), to: PathBuf::from(r"D:\y") },
            Effect::Recycled { original: PathBuf::from(r"C:\r"), at: t },
            Effect::Replaced { target: PathBuf::from(r"C:\p"), at: t, recyclable: true },
            Effect::Deleted(PathBuf::from(r"C:\d")),
        ];
        let decoded = decode_effects(&encode_effects(&effects));
        assert_eq!(format!("{decoded:?}"), format!("{effects:?}"));
    }

    #[test]
    fn permanent_delete_is_not_undoable() {
        let r = rec(OpKind::Delete, vec![Effect::Deleted(PathBuf::from(r"C:\x"))]);
        assert!(!r.undo_status().0);
        assert!(plan_undo(&r).is_err());
    }

    #[test]
    fn undo_rename_moves_back() {
        let d = tmp("rename");
        std::fs::write(d.join("new.txt"), b"x").unwrap();
        let r = rec(OpKind::Rename, vec![Effect::Moved { from: d.join("old.txt"), to: d.join("new.txt") }]);
        let plan = plan_undo(&r).unwrap();
        assert!(run_direct(&plan).is_empty());
        assert!(d.join("old.txt").exists() && !d.join("new.txt").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn undo_refuses_when_state_changed() {
        let d = tmp("changed");
        std::fs::write(d.join("new.txt"), b"x").unwrap();
        std::fs::write(d.join("old.txt"), b"someone else").unwrap();
        let r = rec(OpKind::Rename, vec![Effect::Moved { from: d.join("old.txt"), to: d.join("new.txt") }]);
        let err = plan_undo(&r).unwrap_err();
        assert!(err.contains("Something new"), "{err}");
        assert_eq!(std::fs::read(d.join("old.txt")).unwrap(), b"someone else");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn undo_new_folder_only_if_empty() {
        let d = tmp("newfolder");
        let f = d.join("New folder");
        std::fs::create_dir(&f).unwrap();
        std::fs::write(f.join("inside.txt"), b"x").unwrap();
        let r = rec(OpKind::NewFolder, vec![Effect::Created(f.clone())]);
        assert!(plan_undo(&r).is_err());
        assert!(f.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn undo_recycle_restores_items() {
        let d = tmp("recycle");
        if !recycle::has_recycle_bin(&d) {
            return;
        }
        let f = d.join("bin-me.txt");
        std::fs::write(&f, b"keep").unwrap();
        let at = SystemTime::now();
        recycle::send_to_recycle_bin(&[f.clone()]).unwrap();
        let r = rec(OpKind::Recycle, vec![Effect::Recycled { original: f.clone(), at }]);
        let plan = plan_undo(&r).unwrap();
        assert!(run_direct(&plan).is_empty());
        assert_eq!(std::fs::read(&f).unwrap(), b"keep");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
