//! The operation queue: copy, move, Recycle Bin and permanent deletion.
//!
//! * Jobs run one at a time on a worker thread, in submission order, so large
//!   transfers don't compete for the same disk.
//! * Every job can be paused, resumed and cancelled. Pausing blocks inside the
//!   CopyFileExW progress routine, so even a single huge file pauses at once.
//! * Failed items are skipped and reported at the end (with a retry list)
//!   instead of stopping the whole job.
//! * Nothing is ever overwritten silently: conflicts follow the job's policy
//!   or ask the UI, and "Replace" first sends the old file to the Recycle Bin
//!   (or, on drives without one, only after the user was told it is
//!   permanent).
//! * Each job records its effects so the history can offer a safe undo.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use super::entry::display_name;
use super::listing::short_error;
use super::{paths, recycle};

pub type JobId = u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobKind {
    Copy,
    Move,
    Recycle,
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConflictPolicy {
    Ask,
    KeepBoth,
    Skip,
    Replace,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConflictChoice {
    Skip,
    KeepBoth,
    Replace,
    CancelJob,
}

#[derive(Clone, Debug)]
pub struct JobSpec {
    pub kind: JobKind,
    pub sources: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
    pub policy: ConflictPolicy,
    /// Shown in the history ("Undo: move back …") instead of the generated title.
    pub label: Option<String>,
    /// Exact target paths (same length as `sources`) instead of
    /// `dest\<name>` — used by undo to move items back under their old names.
    pub targets: Option<Vec<PathBuf>>,
}

impl JobSpec {
    pub fn new(kind: JobKind, sources: Vec<PathBuf>, dest: Option<PathBuf>, policy: ConflictPolicy) -> JobSpec {
        JobSpec { kind, sources, dest, policy, label: None, targets: None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Done,
    DoneWithErrors,
    Cancelled,
    WaitingConflict,
    Failed,
}

impl JobState {
    pub fn ui_code(self) -> i32 {
        match self {
            JobState::Queued => 0,
            JobState::Running => 1,
            JobState::Paused => 2,
            JobState::Done => 3,
            JobState::DoneWithErrors => 4,
            JobState::Cancelled => 5,
            JobState::WaitingConflict => 6,
            JobState::Failed => 7,
        }
    }
    pub fn is_finished(self) -> bool {
        matches!(self, JobState::Done | JobState::DoneWithErrors | JobState::Cancelled | JobState::Failed)
    }
}

#[derive(Clone, Debug)]
pub struct JobProgress {
    pub id: JobId,
    pub state: JobState,
    pub title: String,
    pub current: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_done: u64,
    pub items_total: u64,
    pub speed: f64,
    pub eta: Option<Duration>,
}

impl JobProgress {
    pub fn fraction(&self) -> f32 {
        if self.bytes_total > 0 {
            (self.bytes_done as f64 / self.bytes_total as f64).min(1.0) as f32
        } else if self.items_total > 0 {
            (self.items_done as f64 / self.items_total as f64).min(1.0) as f32
        } else {
            -1.0
        }
    }
}

/// What a finished job changed, for undo.
#[derive(Clone, Debug)]
pub enum Effect {
    /// A new file or folder created by a copy (or by the merge of a copy).
    Created(PathBuf),
    /// An item moved from `from` to `to`.
    Moved { from: PathBuf, to: PathBuf },
    /// An item sent to the Recycle Bin.
    Recycled { original: PathBuf, at: SystemTime },
    /// An existing target that was replaced; the old version went to the
    /// Recycle Bin at `at` (recyclable == true) or was deleted (false).
    Replaced { target: PathBuf, at: SystemTime, recyclable: bool },
    /// Permanently deleted.
    Deleted(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub source: PathBuf,
    pub dest_dir: Option<PathBuf>,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct JobReport {
    pub id: JobId,
    pub spec: JobSpec,
    pub title: String,
    pub state: JobState,
    pub failures: Vec<Failure>,
    pub effects: Vec<Effect>,
    pub items_done: u64,
    pub bytes_done: u64,
    pub skipped: u64,
    pub elapsed: Duration,
    pub started: SystemTime,
    /// A folder Windows Security keeps Cairn from changing, if that is why
    /// something failed (see `platform::protection`).
    pub blocked: Option<PathBuf>,
}

/// Why an item failed in a folder protected by Windows Security.
pub const BLOCKED: &str = "Windows Security doesn't let Cairn change this folder";

pub struct ConflictRequest {
    pub job: JobId,
    pub source: PathBuf,
    pub target: PathBuf,
    pub target_recyclable: bool,
    pub reply: Sender<(ConflictChoice, bool)>,
}

pub enum JobEvent {
    Progress(JobProgress),
    Conflict(ConflictRequest),
    Finished(JobReport),
}

struct Control {
    paused: AtomicBool,
    cancelled: AtomicBool,
    lock: Mutex<()>,
    cv: Condvar,
}

impl Control {
    fn new() -> Control {
        Control { paused: AtomicBool::new(false), cancelled: AtomicBool::new(false), lock: Mutex::new(()), cv: Condvar::new() }
    }
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    /// Blocks while paused. Returns false if the job was cancelled.
    fn wait_if_paused(&self) -> bool {
        let mut guard = self.lock.lock().unwrap();
        while self.paused.load(Ordering::SeqCst) && !self.is_cancelled() {
            guard = self.cv.wait_timeout(guard, Duration::from_millis(250)).unwrap().0;
        }
        !self.is_cancelled()
    }
}

type Sink = Arc<dyn Fn(JobEvent) + Send + Sync>;

struct Shared {
    queue: Mutex<VecDeque<(JobId, JobSpec)>>,
    cv: Condvar,
    controls: Mutex<HashMap<JobId, Arc<Control>>>,
    next_id: AtomicU64,
    sink: Sink,
}

#[derive(Clone)]
pub struct JobEngine {
    shared: Arc<Shared>,
}

impl JobEngine {
    pub fn new(sink: impl Fn(JobEvent) + Send + Sync + 'static) -> JobEngine {
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
            controls: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            sink: Arc::new(sink),
        });
        let worker = shared.clone();
        std::thread::Builder::new().name("cairn-jobs".into()).spawn(move || worker_loop(worker)).expect("spawn job worker");
        JobEngine { shared }
    }

    pub fn submit(&self, spec: JobSpec) -> JobId {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        self.shared.controls.lock().unwrap().insert(id, Arc::new(Control::new()));
        let title = describe(&spec);
        (self.shared.sink)(JobEvent::Progress(JobProgress {
            id,
            state: JobState::Queued,
            title,
            current: "Waiting for other operations to finish".into(),
            bytes_done: 0,
            bytes_total: 0,
            items_done: 0,
            items_total: spec.sources.len() as u64,
            speed: 0.0,
            eta: None,
        }));
        self.shared.queue.lock().unwrap().push_back((id, spec));
        self.shared.cv.notify_all();
        id
    }

    pub fn pause(&self, id: JobId) {
        if let Some(c) = self.shared.controls.lock().unwrap().get(&id) {
            c.paused.store(true, Ordering::SeqCst);
        }
    }

    pub fn resume(&self, id: JobId) {
        if let Some(c) = self.shared.controls.lock().unwrap().get(&id) {
            c.paused.store(false, Ordering::SeqCst);
            c.cv.notify_all();
        }
    }

    pub fn cancel(&self, id: JobId) {
        if let Some(c) = self.shared.controls.lock().unwrap().get(&id) {
            c.cancelled.store(true, Ordering::SeqCst);
            c.cv.notify_all();
        }
        // A queued job that hasn't started is finished immediately.
        let mut q = self.shared.queue.lock().unwrap();
        if let Some(pos) = q.iter().position(|(qid, _)| *qid == id) {
            let (_, spec) = q.remove(pos).unwrap();
            drop(q);
            (self.shared.sink)(JobEvent::Finished(JobReport {
                id,
                title: describe(&spec),
                spec,
                state: JobState::Cancelled,
                failures: vec![],
                effects: vec![],
                items_done: 0,
                bytes_done: 0,
                skipped: 0,
                elapsed: Duration::ZERO,
                started: SystemTime::now(),
                blocked: None,
            }));
        }
    }

    pub fn is_busy(&self) -> bool {
        !self.shared.controls.lock().unwrap().is_empty()
    }
}

fn worker_loop(shared: Arc<Shared>) {
    loop {
        let (id, spec) = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if let Some(job) = q.pop_front() {
                    break job;
                }
                q = shared.cv.wait(q).unwrap();
            }
        };
        let control = shared.controls.lock().unwrap().get(&id).cloned().unwrap_or_else(|| Arc::new(Control::new()));
        let report = {
            let mut runner = Runner::new(id, spec, control, shared.sink.clone());
            // A panic in one job must not take the queue down with it.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runner.run())) {
                Ok(()) => runner.into_report(),
                Err(_) => {
                    let mut r = runner.into_report();
                    r.state = JobState::Failed;
                    r.failures.push(Failure { source: PathBuf::new(), dest_dir: None, message: "Internal error — the operation stopped.".into() });
                    r
                }
            }
        };
        shared.controls.lock().unwrap().remove(&id);
        (shared.sink)(JobEvent::Finished(report));
    }
}

/// Human description of a job: "Copying 3 items to Backup".
pub fn describe(spec: &JobSpec) -> String {
    if let Some(l) = &spec.label {
        return l.clone();
    }
    let what = if spec.sources.len() == 1 {
        format!("\"{}\"", display_name(&spec.sources[0]))
    } else {
        format!("{} items", crate::util::format_count(spec.sources.len() as u64))
    };
    let dest = spec.dest.as_deref().map(display_name).unwrap_or_default();
    match spec.kind {
        JobKind::Copy => format!("Copying {what} to {dest}"),
        JobKind::Move => format!("Moving {what} to {dest}"),
        JobKind::Recycle => format!("Moving {what} to the Recycle Bin"),
        JobKind::Delete => format!("Permanently deleting {what}"),
    }
}

/// Past-tense summary for the history list.
pub fn summarize(report: &JobReport) -> String {
    let spec = &report.spec;
    let what = if spec.sources.len() == 1 {
        format!("\"{}\"", display_name(&spec.sources[0]))
    } else {
        format!("{} items", crate::util::format_count(spec.sources.len() as u64))
    };
    let dest = spec.dest.as_deref().map(display_name).unwrap_or_default();
    let problems = report.failures.len() as u64;
    if report.state == JobState::DoneWithErrors && report.did_nothing() {
        return match (&spec.label, spec.kind) {
            (Some(l), _) => format!("Didn't work: {l}"),
            (_, JobKind::Copy) => format!("Couldn't copy {what} to {dest}"),
            (_, JobKind::Move) => format!("Couldn't move {what} to {dest}"),
            (_, JobKind::Recycle) => format!("Couldn't move {what} to the Recycle Bin"),
            (_, JobKind::Delete) => format!("Couldn't delete {what}"),
        };
    }
    let base = if let Some(l) = &spec.label {
        l.clone()
    } else {
        match spec.kind {
            JobKind::Copy => format!("Copied {what} to {dest}"),
            JobKind::Move => format!("Moved {what} to {dest}"),
            JobKind::Recycle => format!("Moved {what} to the Recycle Bin"),
            JobKind::Delete => format!("Permanently deleted {what}"),
        }
    };
    match report.state {
        JobState::Cancelled => format!("{base} (cancelled)"),
        JobState::DoneWithErrors => format!("{base} ({})", crate::util::plural(problems, "problem", "problems")),
        JobState::Failed => format!("{base} (failed)"),
        _ => base,
    }
}

impl JobReport {
    /// Whether the operation failed without changing anything.
    pub fn did_nothing(&self) -> bool {
        !self.failures.is_empty() && self.items_done == 0 && self.effects.is_empty()
    }

    /// Finds out whether Windows Security caused the failures, and says so
    /// instead of "not found" or "access denied".
    fn find_blocked(&mut self) {
        let mut known: Vec<(PathBuf, bool)> = Vec::new();
        for f in &mut self.failures {
            let from = f.source.parent().map(Path::to_path_buf);
            let to = f.dest_dir.clone();
            let folders = match self.spec.kind {
                JobKind::Copy => [to, None],
                JobKind::Move => [to, from],
                JobKind::Recycle | JobKind::Delete => [from, None],
            };
            for d in folders.into_iter().flatten() {
                let blocked = match known.iter().find(|k| k.0 == d) {
                    Some(k) => k.1,
                    None if known.len() >= 20 => false,
                    None => {
                        let b = super::blocked::blocks(&d);
                        known.push((d.clone(), b));
                        b
                    }
                };
                if blocked {
                    f.message = BLOCKED.into();
                    self.blocked.get_or_insert(d);
                    break;
                }
            }
        }
    }
}

struct Runner {
    id: JobId,
    spec: JobSpec,
    ctl: Arc<Control>,
    sink: Sink,
    title: String,
    policy: ConflictPolicy,
    failures: Vec<Failure>,
    effects: Vec<Effect>,
    bytes_total: u64,
    items_total: u64,
    bytes_done: u64,
    items_done: u64,
    skipped: u64,
    start: Instant,
    started: SystemTime,
    paused_time: Duration,
    last_emit: Instant,
    current: String,
    state: JobState,
}

impl Runner {
    fn new(id: JobId, spec: JobSpec, ctl: Arc<Control>, sink: Sink) -> Runner {
        let title = describe(&spec);
        let policy = spec.policy;
        Runner {
            id,
            spec,
            ctl,
            sink,
            title,
            policy,
            failures: Vec::new(),
            effects: Vec::new(),
            bytes_total: 0,
            items_total: 0,
            bytes_done: 0,
            items_done: 0,
            skipped: 0,
            start: Instant::now(),
            started: SystemTime::now(),
            paused_time: Duration::ZERO,
            last_emit: Instant::now() - Duration::from_secs(1),
            current: String::new(),
            state: JobState::Running,
        }
    }

    fn into_report(self) -> JobReport {
        let state = if self.state == JobState::Failed {
            JobState::Failed
        } else if self.ctl.is_cancelled() {
            JobState::Cancelled
        } else if !self.failures.is_empty() {
            JobState::DoneWithErrors
        } else {
            JobState::Done
        };
        let mut report = JobReport {
            id: self.id,
            title: self.title,
            spec: self.spec,
            state,
            failures: self.failures,
            effects: self.effects,
            items_done: self.items_done,
            bytes_done: self.bytes_done,
            skipped: self.skipped,
            elapsed: self.start.elapsed(),
            started: self.started,
            blocked: None,
        };
        report.find_blocked();
        report
    }

    fn emit(&mut self, force: bool) {
        if !force && self.last_emit.elapsed() < Duration::from_millis(120) {
            return;
        }
        self.last_emit = Instant::now();
        let state = if self.ctl.paused.load(Ordering::SeqCst) { JobState::Paused } else { self.state };
        let active = self.start.elapsed().saturating_sub(self.paused_time).as_secs_f64().max(0.001);
        let speed = self.bytes_done as f64 / active;
        let eta = if speed > 1.0 && self.bytes_total > self.bytes_done && active > 1.5 {
            Some(Duration::from_secs_f64((self.bytes_total - self.bytes_done) as f64 / speed))
        } else {
            None
        };
        (self.sink)(JobEvent::Progress(JobProgress {
            id: self.id,
            state,
            title: self.title.clone(),
            current: self.current.clone(),
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total,
            items_done: self.items_done,
            items_total: self.items_total,
            speed: if matches!(self.spec.kind, JobKind::Copy | JobKind::Move) { speed } else { 0.0 },
            eta,
        }));
    }

    fn checkpoint(&mut self) -> bool {
        if self.ctl.paused.load(Ordering::SeqCst) {
            self.emit(true);
            let t = Instant::now();
            let ok = self.ctl.wait_if_paused();
            self.paused_time += t.elapsed();
            self.emit(true);
            return ok;
        }
        !self.ctl.is_cancelled()
    }

    fn fail(&mut self, source: &Path, dest_dir: Option<&Path>, message: impl Into<String>) {
        self.failures.push(Failure { source: source.to_path_buf(), dest_dir: dest_dir.map(Path::to_path_buf), message: message.into() });
    }

    fn run(&mut self) {
        self.emit(true);
        match self.spec.kind {
            JobKind::Recycle => self.run_recycle(),
            JobKind::Delete => self.run_delete(),
            JobKind::Copy | JobKind::Move => self.run_transfer(),
        }
        self.emit(true);
    }

    // ---- Recycle Bin -------------------------------------------------------

    fn run_recycle(&mut self) {
        let sources = self.spec.sources.clone();
        self.items_total = sources.len() as u64;
        for chunk in sources.chunks(24) {
            if !self.checkpoint() {
                return;
            }
            self.current = display_name(&chunk[0]);
            self.emit(false);
            let at = SystemTime::now();
            let existing: Vec<PathBuf> = chunk.iter().filter(|p| paths::exists_no_follow(p)).cloned().collect();
            for p in chunk.iter().filter(|p| !paths::exists_no_follow(p)) {
                self.fail(p, None, "no longer exists");
            }
            if existing.is_empty() {
                continue;
            }
            match recycle::send_to_recycle_bin(&existing) {
                Ok(()) => {
                    for p in &existing {
                        if paths::exists_no_follow(p) {
                            self.fail(p, None, "couldn't be moved to the Recycle Bin (it may be in use)");
                        } else {
                            self.effects.push(Effect::Recycled { original: p.clone(), at });
                            self.items_done += 1;
                        }
                    }
                }
                Err(e) if existing.len() == 1 && paths::exists_no_follow(&existing[0]) => self.fail(&existing[0], None, e),
                Err(_) => {
                    // Retry one by one to find the item(s) that failed.
                    for p in &existing {
                        let at = SystemTime::now();
                        match recycle::send_to_recycle_bin(std::slice::from_ref(p)) {
                            Ok(()) if !paths::exists_no_follow(p) => {
                                self.effects.push(Effect::Recycled { original: p.clone(), at });
                                self.items_done += 1;
                            }
                            Ok(()) => self.fail(p, None, "couldn't be moved to the Recycle Bin (it may be in use)"),
                            Err(e) => self.fail(p, None, e),
                        }
                    }
                }
            }
            self.emit(false);
        }
    }

    // ---- Permanent delete --------------------------------------------------

    fn run_delete(&mut self) {
        let sources = self.spec.sources.clone();
        self.items_total = sources.len() as u64;
        for p in sources {
            if !self.checkpoint() {
                return;
            }
            self.current = display_name(&p);
            self.emit(false);
            match delete_permanently(&p) {
                Ok(()) => {
                    self.effects.push(Effect::Deleted(p.clone()));
                    self.items_done += 1;
                }
                Err(e) => self.fail(&p, None, short_error(&e)),
            }
        }
    }

    // ---- Copy and move -----------------------------------------------------

    fn run_transfer(&mut self) {
        let Some(dest) = self.spec.dest.clone() else {
            self.state = JobState::Failed;
            self.fail(Path::new(""), None, "No destination folder.");
            return;
        };
        if self.spec.targets.is_none() && !dest.is_dir() {
            self.state = JobState::Failed;
            self.fail(&dest, None, "The destination folder doesn't exist.");
            return;
        }
        let is_move = self.spec.kind == JobKind::Move;
        self.current = "Measuring…".into();
        self.emit(true);
        // Pre-scan for accurate progress. Same-volume moves are renames and
        // only need item counts.
        let mut total_bytes = 0u64;
        let mut total_items = 0u64;
        for src in &self.spec.sources {
            if self.ctl.is_cancelled() {
                return;
            }
            if is_move && paths::same_volume(src, &dest) {
                total_items += 1;
            } else {
                let (b, n) = measure(src, &self.ctl.cancelled);
                total_bytes += b;
                total_items += n;
            }
        }
        self.bytes_total = total_bytes;
        self.items_total = total_items;
        self.emit(true);

        let sources = self.spec.sources.clone();
        let explicit = self.spec.targets.clone();
        for (i, src) in sources.into_iter().enumerate() {
            if !self.checkpoint() {
                return;
            }
            if !paths::exists_no_follow(&src) {
                self.fail(&src, Some(&dest), "no longer exists");
                continue;
            }
            if let Some(t) = explicit.as_ref().and_then(|t| t.get(i)) {
                if let Some(parent) = t.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                self.transfer_item(&src, t, true);
                continue;
            }
            let name = display_name(&src);
            let mut target = dest.join(&name);
            if paths::eq_ignore_case(&src, &target) {
                if is_move {
                    // Moving into the folder it is already in: nothing to do.
                    self.items_done += 1;
                    continue;
                }
                target = paths::unique_target(&dest, &name, src.is_dir());
            }
            if src.is_dir() && paths::is_within(&dest, &src) {
                self.fail(&src, Some(&dest), "a folder can't be copied or moved into itself");
                continue;
            }
            self.transfer_item(&src, &target, true);
        }
    }

    fn resolve_conflict(&mut self, src: &Path, target: &Path) -> ConflictChoice {
        match self.policy {
            ConflictPolicy::KeepBoth => return ConflictChoice::KeepBoth,
            ConflictPolicy::Skip => return ConflictChoice::Skip,
            ConflictPolicy::Replace => return ConflictChoice::Replace,
            ConflictPolicy::Ask => {}
        }
        let (tx, rx) = channel();
        self.state = JobState::WaitingConflict;
        self.emit(true);
        (self.sink)(JobEvent::Conflict(ConflictRequest {
            job: self.id,
            source: src.to_path_buf(),
            target: target.to_path_buf(),
            target_recyclable: recycle::has_recycle_bin(target),
            reply: tx,
        }));
        let t = Instant::now();
        let (choice, all) = rx.recv().unwrap_or((ConflictChoice::CancelJob, false));
        self.paused_time += t.elapsed();
        self.state = JobState::Running;
        if all {
            self.policy = match choice {
                ConflictChoice::Skip => ConflictPolicy::Skip,
                ConflictChoice::KeepBoth => ConflictPolicy::KeepBoth,
                ConflictChoice::Replace => ConflictPolicy::Replace,
                ConflictChoice::CancelJob => ConflictPolicy::Ask,
            };
        }
        if choice == ConflictChoice::CancelJob {
            self.ctl.cancelled.store(true, Ordering::SeqCst);
        }
        self.emit(true);
        choice
    }

    /// Copies or moves `src` to `target`. Returns true if the source was fully
    /// handled (used to decide whether a cross-volume move may delete it).
    fn transfer_item(&mut self, src: &Path, target: &Path, top_level: bool) -> bool {
        if !self.checkpoint() {
            return false;
        }
        let is_move = self.spec.kind == JobKind::Move;
        let dest_dir = target.parent().map(Path::to_path_buf);
        let src_md = match std::fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                self.fail(src, dest_dir.as_deref(), short_error(&e));
                return false;
            }
        };
        let src_is_dir = src_md.is_dir();
        let mut target = target.to_path_buf();

        if let Ok(tmd) = std::fs::symlink_metadata(&target) {
            if src_is_dir && tmd.is_dir() {
                // Merge folders: transfer the children individually.
                return self.merge_dir(src, &target);
            }
            match self.resolve_conflict(src, &target) {
                ConflictChoice::Skip | ConflictChoice::CancelJob => {
                    self.skipped += 1;
                    let (b, n) = if is_move && paths::same_volume(src, &target) { (0, 1) } else { measure(src, &self.ctl.cancelled) };
                    self.bytes_done += b;
                    self.items_done += n;
                    return false;
                }
                ConflictChoice::KeepBoth => {
                    let parent = target.parent().unwrap_or(Path::new("")).to_path_buf();
                    target = paths::unique_target(&parent, &display_name(&target), src_is_dir);
                }
                ConflictChoice::Replace => {
                    let recyclable = recycle::has_recycle_bin(&target);
                    let at = SystemTime::now();
                    let res = if recyclable { recycle::send_to_recycle_bin(std::slice::from_ref(&target)) } else { delete_permanently(&target).map_err(|e| short_error(&e)) };
                    if let Err(e) = res {
                        self.fail(src, dest_dir.as_deref(), format!("couldn't replace the existing item: {e}"));
                        return false;
                    }
                    if paths::exists_no_follow(&target) {
                        self.fail(src, dest_dir.as_deref(), "couldn't remove the existing item (it may be in use)");
                        return false;
                    }
                    self.effects.push(Effect::Replaced { target: target.clone(), at, recyclable });
                }
            }
        }

        self.current = display_name(src);
        self.emit(false);

        if is_move && paths::same_volume(src, &target) {
            // Instant rename; never replaces (we resolved conflicts above).
            match super::watcher::rename(src, &target) {
                Ok(()) => {
                    self.effects.push(Effect::Moved { from: src.to_path_buf(), to: target.clone() });
                    self.items_done += 1;
                    self.emit(false);
                    return true;
                }
                Err(e) if e.raw_os_error() == Some(17) => { /* not same device after all: fall through to copy */ }
                Err(e) => {
                    self.fail(src, dest_dir.as_deref(), short_error(&e));
                    return false;
                }
            }
        }

        // Copy (or the copy half of a cross-volume move).
        let ok = if src_is_dir { self.copy_dir(src, &target) } else { self.copy_file(src, &target) };
        if !ok {
            return false;
        }
        if is_move {
            match delete_permanently(src) {
                Ok(()) => self.effects.push(Effect::Moved { from: src.to_path_buf(), to: target.clone() }),
                Err(e) => {
                    // The copy exists; the source stays. Report, don't lose data.
                    self.effects.push(Effect::Created(target.clone()));
                    self.fail(src, dest_dir.as_deref(), format!("copied, but the original couldn't be removed: {}", short_error(&e)));
                    return false;
                }
            }
        } else {
            self.effects.push(Effect::Created(target.clone()));
        }
        let _ = top_level;
        true
    }

    fn merge_dir(&mut self, src: &Path, target: &Path) -> bool {
        let entries = match std::fs::read_dir(src) {
            Ok(it) => it,
            Err(e) => {
                self.fail(src, target.parent(), short_error(&e));
                return false;
            }
        };
        let mut all_ok = true;
        for e in entries.flatten() {
            if self.ctl.is_cancelled() {
                return false;
            }
            let child_src = e.path();
            let child_target = target.join(e.file_name());
            all_ok &= self.transfer_item(&child_src, &child_target, false);
        }
        if all_ok && self.spec.kind == JobKind::Move {
            // Everything moved out; remove the now-empty source folder.
            let _held = super::watcher::hold(src);
            let _ = super::watcher::patiently(src, || std::fs::remove_dir(src));
        }
        all_ok
    }

    fn copy_dir(&mut self, src: &Path, target: &Path) -> bool {
        // Don't follow junctions/symlinked folders: they can loop or point
        // outside the selection.
        if let Ok(md) = std::fs::symlink_metadata(src) {
            if crate::fs::entry::attributes(&md) & super::entry::ATTR_REPARSE != 0 {
                self.fail(src, target.parent(), "is a link to another folder and was not followed");
                return false;
            }
        }
        if let Err(e) = std::fs::create_dir(paths::to_long(target)) {
            self.fail(src, target.parent(), short_error(&e));
            return false;
        }
        self.items_done += 1;
        let entries = match std::fs::read_dir(src) {
            Ok(it) => it,
            Err(e) => {
                self.fail(src, target.parent(), short_error(&e));
                return false;
            }
        };
        let mut all_ok = true;
        for e in entries.flatten() {
            if !self.checkpoint() {
                return false;
            }
            let child = e.path();
            let child_target = target.join(e.file_name());
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let ok = if is_dir { self.copy_dir(&child, &child_target) } else { self.copy_file(&child, &child_target) };
            all_ok &= ok;
        }
        all_ok
    }

    fn copy_file(&mut self, src: &Path, target: &Path) -> bool {
        self.current = display_name(src);
        let base = self.bytes_done;
        let ctl = self.ctl.clone();
        let result = {
            let mut report = |done: u64| {
                self.bytes_done = base + done;
                self.emit(false);
            };
            copy_file_with_progress(src, target, &ctl, &mut report)
        };
        match result {
            Ok(size) => {
                self.bytes_done = base + size;
                self.items_done += 1;
                self.emit(false);
                true
            }
            Err(e) => {
                self.bytes_done = base;
                if !self.ctl.is_cancelled() {
                    self.fail(src, target.parent(), short_error(&e));
                }
                false
            }
        }
    }
}

/// Total bytes and item count below `path` (files + folders).
pub fn measure(path: &Path, cancel: &AtomicBool) -> (u64, u64) {
    let md = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return (0, 1),
    };
    if !md.is_dir() {
        return (md.len(), 1);
    }
    let mut bytes = 0;
    let mut items = 1;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            items += 1;
            if md.is_dir() {
                if crate::fs::entry::attributes(&md) & super::entry::ATTR_REPARSE == 0 {
                    stack.push(e.path());
                }
            } else {
                bytes += md.len();
            }
        }
    }
    (bytes, items)
}

/// Deletes a file or folder tree permanently, clearing read-only attributes
/// that would otherwise block deletion.
pub fn delete_permanently(path: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(path)?;
    let long = paths::to_long(path);
    let _held = super::watcher::hold(path);
    if md.is_dir() {
        match std::fs::remove_dir_all(&long) {
            Ok(()) => Ok(()),
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    clear_readonly_tree(path);
                }
                super::watcher::patiently(path, || std::fs::remove_dir_all(&long))
            }
        }
    } else {
        match std::fs::remove_file(&long) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let mut perm = md.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                std::fs::set_permissions(&long, perm)?;
                std::fs::remove_file(&long)
            }
            Err(e) => Err(e),
        }
    }
}

fn clear_readonly_tree(path: &Path) {
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        if let Ok(md) = std::fs::symlink_metadata(&p) {
            if md.permissions().readonly() {
                let mut perm = md.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                let _ = std::fs::set_permissions(&p, perm);
            }
            if md.is_dir() && !md.file_type().is_symlink() {
                if let Ok(rd) = std::fs::read_dir(&p) {
                    stack.extend(rd.flatten().map(|e| e.path()));
                }
            }
        }
    }
}

#[cfg(windows)]
struct CopyContext<'a> {
    ctl: &'a Control,
    report: &'a mut dyn FnMut(u64),
}

#[cfg(windows)]
unsafe extern "system" fn copy_progress(
    _total: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    _stream_number: u32,
    _reason: windows::Win32::Storage::FileSystem::LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _src: windows::Win32::Foundation::HANDLE,
    _dst: windows::Win32::Foundation::HANDLE,
    data: *const core::ffi::c_void,
) -> windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS {
    use windows::Win32::Storage::FileSystem::{PROGRESS_CANCEL, PROGRESS_CONTINUE};
    let ctx = unsafe { &mut *(data as *mut CopyContext) };
    if ctx.ctl.paused.load(Ordering::SeqCst) && !ctx.ctl.wait_if_paused() {
        return PROGRESS_CANCEL;
    }
    if ctx.ctl.is_cancelled() {
        return PROGRESS_CANCEL;
    }
    (ctx.report)(transferred.max(0) as u64);
    PROGRESS_CONTINUE
}

/// Copies one file in pieces; never overwrites. Keeps permissions and the
/// modification time; a cancelled or failed copy is removed.
#[cfg(not(windows))]
fn copy_file_with_progress(src: &Path, target: &Path, ctl: &Control, report: &mut dyn FnMut(u64)) -> std::io::Result<u64> {
    use std::io::{Error, ErrorKind, Read, Write};
    let md = std::fs::symlink_metadata(src)?;
    if md.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(src)?, target)?;
        return Ok(0);
    }
    if !md.is_file() {
        return Err(Error::new(ErrorKind::Unsupported, "not a regular file"));
    }
    let mut from = std::fs::File::open(src)?;
    let mut to = std::fs::OpenOptions::new().write(true).create_new(true).open(target)?;
    let mut copy = || -> std::io::Result<u64> {
        let mut buf = vec![0u8; 1 << 20];
        let mut done = 0u64;
        loop {
            if ctl.is_cancelled() || ctl.paused.load(Ordering::SeqCst) && !ctl.wait_if_paused() {
                return Err(Error::new(ErrorKind::Interrupted, "cancelled"));
            }
            let n = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            to.write_all(&buf[..n])?;
            done += n as u64;
            report(done);
        }
        to.set_permissions(md.permissions())?;
        if let Ok(t) = md.modified() {
            let _ = to.set_modified(t);
        }
        Ok(done)
    };
    copy().inspect_err(|_| {
        let _ = std::fs::remove_file(target);
    })
}

/// Copies one file with CopyFileExW (keeps attributes, timestamps and
/// alternate data streams; never overwrites). On cancel, Windows removes the
/// partial target.
#[cfg(windows)]
fn copy_file_with_progress(src: &Path, target: &Path, ctl: &Control, report: &mut dyn FnMut(u64)) -> std::io::Result<u64> {
    use windows::Win32::Storage::FileSystem::{CopyFileExW, COPY_FILE_FAIL_IF_EXISTS};
    use windows::core::PCWSTR;
    let s = paths::wide(src);
    let t = paths::wide(target);
    let mut ctx = CopyContext { ctl, report };
    let r = unsafe {
        CopyFileExW(
            PCWSTR(s.as_ptr()),
            PCWSTR(t.as_ptr()),
            Some(copy_progress),
            Some(&mut ctx as *mut CopyContext as *const core::ffi::c_void),
            None,
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    match r {
        Ok(()) => Ok(std::fs::metadata(paths::to_long(target)).map(|m| m.len()).unwrap_or(0)),
        Err(e) => {
            let code = (e.code().0 as u32) & 0xFFFF;
            Err(std::io::Error::from_raw_os_error(code as i32))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cairn-jobs-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn failures_in_a_protected_folder_name_windows_security() {
        let d = tmp("blocked");
        let failed = |kind, source: PathBuf, dest: Option<PathBuf>| {
            let mut r = JobReport { id: 1, spec: JobSpec::new(kind, vec![source.clone()], dest.clone(), ConflictPolicy::Skip), title: String::new(), state: JobState::DoneWithErrors, failures: vec![Failure { source, dest_dir: dest, message: "access denied".into() }], effects: vec![], items_done: 0, bytes_done: 0, skipped: 0, elapsed: Duration::ZERO, started: SystemTime::now(), blocked: None };
            r.find_blocked();
            r
        };
        let other = d.join("other");
        std::fs::create_dir_all(&other).unwrap();
        crate::fs::blocked::pretend(Some(d.clone()));
        let r = failed(JobKind::Recycle, d.join("a.txt"), None);
        assert_eq!((r.blocked.as_deref(), r.failures[0].message.as_str()), (Some(d.as_path()), BLOCKED));
        assert_eq!(summarize(&r), "Couldn't move \"a.txt\" to the Recycle Bin");
        assert_eq!(failed(JobKind::Copy, other.join("a.txt"), Some(d.clone())).blocked, Some(d.clone()));
        assert_eq!(failed(JobKind::Move, d.join("a.txt"), Some(other.clone())).blocked, Some(d.clone()));
        // Reading from a protected folder is allowed, so a copy out of it fails for another reason.
        let r = failed(JobKind::Copy, d.join("a.txt"), Some(other));
        assert_eq!((r.blocked, r.failures[0].message.as_str()), (None, "access denied"));
        crate::fs::blocked::pretend(None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Engine whose events go into a channel; conflicts are answered with `answer`.
    fn engine(answer: Option<(ConflictChoice, bool)>) -> (JobEngine, Receiver<JobReport>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let e = JobEngine::new(move |ev| match ev {
            JobEvent::Finished(r) => {
                let _ = tx.lock().unwrap().send(r);
            }
            JobEvent::Conflict(c) => {
                let _ = c.reply.send(answer.unwrap_or((ConflictChoice::Skip, false)));
            }
            JobEvent::Progress(_) => {}
        });
        (e, rx)
    }

    fn wait(rx: &Receiver<JobReport>) -> JobReport {
        rx.recv_timeout(Duration::from_secs(20)).expect("job finished")
    }

    #[test]
    fn copies_a_tree_and_records_effects() {
        let base = tmp("copy");
        let src = base.join("src");
        std::fs::create_dir_all(src.join("inner")).unwrap();
        std::fs::write(src.join("a.txt"), b"aaa").unwrap();
        std::fs::write(src.join("inner").join("b.txt"), vec![7u8; 100_000]).unwrap();
        let dest = base.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let (e, rx) = engine(None);
        e.submit(JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dest.clone()), ConflictPolicy::Ask));
        let r = wait(&rx);
        assert_eq!(r.state, JobState::Done, "{:?}", r.failures);
        assert_eq!(std::fs::read(dest.join("src").join("inner").join("b.txt")).unwrap().len(), 100_000);
        assert!(src.join("a.txt").exists(), "copy keeps the source");
        assert!(matches!(&r.effects[..], [Effect::Created(p)] if p == &dest.join("src")));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn copy_into_same_folder_keeps_both() {
        let base = tmp("dup");
        std::fs::write(base.join("x.txt"), b"1").unwrap();
        let (e, rx) = engine(None);
        e.submit(JobSpec::new(JobKind::Copy, vec![base.join("x.txt")], Some(base.clone()), ConflictPolicy::Ask));
        let r = wait(&rx);
        assert_eq!(r.state, JobState::Done);
        assert!(base.join("x (2).txt").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn conflicts_never_overwrite_silently() {
        let base = tmp("conflict");
        let a = base.join("a");
        let b = base.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("same.txt"), b"new").unwrap();
        std::fs::write(b.join("same.txt"), b"old").unwrap();

        // Skip keeps the old file.
        let (e, rx) = engine(Some((ConflictChoice::Skip, false)));
        e.submit(JobSpec::new(JobKind::Copy, vec![a.join("same.txt")], Some(b.clone()), ConflictPolicy::Ask));
        let r = wait(&rx);
        assert_eq!(r.skipped, 1);
        assert_eq!(std::fs::read(b.join("same.txt")).unwrap(), b"old");

        // Keep both creates a numbered copy.
        let (e, rx) = engine(Some((ConflictChoice::KeepBoth, false)));
        e.submit(JobSpec::new(JobKind::Copy, vec![a.join("same.txt")], Some(b.clone()), ConflictPolicy::Ask));
        wait(&rx);
        assert_eq!(std::fs::read(b.join("same.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(b.join("same (2).txt")).unwrap(), b"new");

        // Replace recycles the old file first and records it.
        if recycle::has_recycle_bin(&b) {
            let (e, rx) = engine(Some((ConflictChoice::Replace, false)));
            e.submit(JobSpec::new(JobKind::Copy, vec![a.join("same.txt")], Some(b.clone()), ConflictPolicy::Ask));
            let r = wait(&rx);
            assert_eq!(std::fs::read(b.join("same.txt")).unwrap(), b"new");
            assert!(r.effects.iter().any(|e| matches!(e, Effect::Replaced { recyclable: true, .. })));
            // The old version can be restored from the Recycle Bin.
            let at = r.effects.iter().find_map(|e| if let Effect::Replaced { at, .. } = e { Some(*at) } else { None }).unwrap();
            std::fs::remove_file(b.join("same.txt")).unwrap();
            recycle::restore(&b.join("same.txt"), at).unwrap();
            assert_eq!(std::fs::read(b.join("same.txt")).unwrap(), b"old");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn moves_and_merges_folders() {
        let base = tmp("move");
        let src = base.join("photos");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("1.jpg"), b"1").unwrap();
        std::fs::write(src.join("2.jpg"), b"2").unwrap();
        let dest = base.join("archive");
        std::fs::create_dir_all(dest.join("photos")).unwrap();
        std::fs::write(dest.join("photos").join("0.jpg"), b"0").unwrap();
        let (e, rx) = engine(None);
        e.submit(JobSpec::new(JobKind::Move, vec![src.clone()], Some(dest.clone()), ConflictPolicy::Ask));
        let r = wait(&rx);
        assert_eq!(r.state, JobState::Done, "{:?}", r.failures);
        assert!(!src.exists(), "emptied source folder is removed after merge");
        for n in ["0.jpg", "1.jpg", "2.jpg"] {
            assert!(dest.join("photos").join(n).exists(), "{n}");
        }
        assert_eq!(r.effects.iter().filter(|e| matches!(e, Effect::Moved { .. })).count(), 2);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_to_copy_folder_into_itself() {
        let base = tmp("self");
        let src = base.join("loop");
        std::fs::create_dir_all(src.join("child")).unwrap();
        let (e, rx) = engine(None);
        e.submit(JobSpec::new(JobKind::Copy, vec![src.clone()], Some(src.join("child")), ConflictPolicy::Ask));
        let r = wait(&rx);
        assert_eq!(r.state, JobState::DoneWithErrors);
        assert!(r.failures[0].message.contains("into itself"));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn missing_items_are_reported_not_fatal() {
        let base = tmp("missing");
        std::fs::write(base.join("ok.txt"), b"ok").unwrap();
        let dest = base.join("d");
        std::fs::create_dir_all(&dest).unwrap();
        let (e, rx) = engine(None);
        e.submit(JobSpec::new(JobKind::Copy, vec![base.join("gone.txt"), base.join("ok.txt")], Some(dest.clone()), ConflictPolicy::Ask));
        let r = wait(&rx);
        assert_eq!(r.state, JobState::DoneWithErrors);
        assert_eq!(r.failures.len(), 1);
        assert!(dest.join("ok.txt").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn cancel_stops_a_queued_job() {
        let base = tmp("cancel");
        std::fs::write(base.join("f.txt"), b"x").unwrap();
        let dest = base.join("d");
        std::fs::create_dir_all(&dest).unwrap();
        let (e, rx) = engine(None);
        // Pause the first job so the second stays queued, then cancel the second.
        let first = e.submit(JobSpec::new(JobKind::Copy, vec![base.join("f.txt")], Some(dest.clone()), ConflictPolicy::KeepBoth));
        e.pause(first);
        let second = e.submit(JobSpec::new(JobKind::Copy, vec![base.join("f.txt")], Some(dest.clone()), ConflictPolicy::KeepBoth));
        e.cancel(second);
        e.resume(first);
        let mut states = vec![wait(&rx), wait(&rx)];
        states.sort_by_key(|r| r.id);
        assert_eq!(states[1].state, JobState::Cancelled);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn permanent_delete_handles_readonly() {
        let base = tmp("del");
        let d = base.join("tree");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("ro.txt");
        std::fs::write(&f, b"x").unwrap();
        let mut p = std::fs::metadata(&f).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&f, p).unwrap();
        delete_permanently(&d).unwrap();
        assert!(!d.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
