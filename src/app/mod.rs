//! The UI controller. Owns all application state on the UI thread, wires
//! every Slint callback to the engine, and receives results from worker
//! threads through `post`.

pub mod commands;
pub mod model;
mod access;
mod archives;
mod columns;
mod compare;
mod features;
mod lists;
mod menus;
mod picker;
mod properties;
mod nav;
mod ops;
mod places;
mod preview;
mod personalize;
mod terminal;
mod theme;
mod selftest;
mod state;
mod tools;
#[cfg(feature = "walk")]
mod cuts;
#[cfg(feature = "walk")]
mod monkey;
#[cfg(feature = "walk")]
pub mod walk;
mod window;
mod zoom;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::channel;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use cairn::db::Db;
use cairn::fs::history::OpRecord;
use cairn::fs::jobs::{ConflictRequest, JobEngine, JobEvent, JobProgress, JobReport};
use cairn::fs::listing::DirLoader;

use crate::*;
use model::{FileListModel, ThumbCache, ThumbKind, ThumbRequest};
pub use picker::pick_for_others;
use state::ListLook;
pub use state::{Location, Pane};

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
    /// The lists on screen and the sheet in the preview, for questions of the
    /// interface that have to be answered while the app is busy.
    static LISTS: RefCell<Vec<Rc<FileListModel>>> = const { RefCell::new(Vec::new()) };
    static SHEET: RefCell<Option<Rc<preview::SheetModel>>> = const { RefCell::new(None) };
}

/// Runs `f` with the app. If the app is already borrowed (re-entrant
/// callback), the call is deferred to the next event-loop turn.
pub fn with_app(f: impl FnOnce(&mut App) + 'static) {
    let app = APP.with(|a| a.borrow().clone());
    let Some(app) = app else { return };
    match app.try_borrow_mut() {
        Ok(mut a) => f(&mut a),
        Err(_) => slint::Timer::single_shot(Duration::ZERO, move || with_app(f)),
    }
}

/// Like `with_app` but returns a value; returns `default` if busy.
pub fn with_app_ret<R>(default: R, f: impl FnOnce(&mut App) -> R) -> R {
    let app = APP.with(|a| a.borrow().clone());
    let Some(app) = app else { return default };
    match app.try_borrow_mut() {
        Ok(mut a) => f(&mut a),
        Err(_) => default,
    }
}

/// Sends work from any thread to the UI thread.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

pub enum ConfirmAction {
    RecycleOrDelete { paths: Vec<PathBuf>, permanent: bool },
    RecyclePurge(Vec<cairn::fs::recycle::RecycledItem>),
    RecycleEmpty,
    CloseWithJobs,
    /// Opens the page of Windows Security where an app can be allowed.
    AllowInWindows,
    DeleteDupsPermanently(Vec<PathBuf>),
    InstallShell(cairn::term::profiles::Profile),
    ArchiveDelete(Vec<String>),
    Sync,
}

pub enum InputPurpose {
    NewFolder(PathBuf),
    NewFile(PathBuf),
    SaveWorkspace,
    SaveSearch(String),
    ArchiveFolder,
    ArchiveRename(String),
}

#[derive(Clone)]
pub enum ToastAction {
    Command(&'static str),
    Undo(u64),
    Retry(u64),
    OpenOperations,
}

pub struct JobView {
    pub progress: JobProgress,
    pub report: Option<JobReport>,
}

pub struct Settings {
    pub theme: i32,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub folders_first: bool,
    pub confirm_recycle: bool,
    pub conflict_policy: i32,
    /// View and sort order of folders opened for the first time.
    pub default_look: ListLook,
    pub home_sort: i32,
    pub home_view: i32,
    /// The filter box looks in subfolders too.
    pub deep_filter: bool,
    pub git_status: bool,
    pub restore_session: bool,
    pub system_icons: bool,
    pub terminal: i32,
    pub terminal_custom: String,
    /// Shell new terminal tabs start with, and the user's own ones.
    pub terminal_default: String,
    pub terminal_profiles: String,
    pub previews: bool,
    pub preview_limit_mb: i32,
    pub auto_sizes: bool,
    pub search_threads: i32,
    pub content_limit_mb: i32,
}

pub struct App {
    pub ui: slint::Weak<AppWindow>,
    pub db: Db,
    pub data_dir: PathBuf,
    /// The two panes, and the list in the open/save dialog.
    pub panes: [Pane; 3],
    pub active: usize,
    pub split: bool,
    pub settings: Settings,
    pub thumbs: Rc<ThumbCache>,
    pub loader: DirLoader,
    pub req_counter: u64,
    pub jobs: JobEngine,
    pub job_views: Vec<JobView>,
    pub conflicts: VecDeque<ConflictRequest>,
    pub history: Vec<OpRecord>,
    pub cut: Option<(Vec<PathBuf>, u32)>,
    pub confirm: Option<ConfirmAction>,
    pub input: Option<InputPurpose>,
    pub rename_inputs: Vec<cairn::fs::rename::RenameInput>,
    pub menu: menus::MenuContext,
    pub palette: Vec<menus::PaletteAction>,
    pub palette_search: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub toast_action: Option<ToastAction>,
    pub toast_timer: slint::Timer,
    pub preview: preview::PreviewCtl,
    pub runner: Option<tools::Runner>,
    pub shortcuts: HashMap<&'static str, String>,
    pub completion_gen: u64,
    pub drives: Vec<cairn::platform::shell::DriveInfo>,
    pub index_running: bool,
    pub quitting: bool,
    pub timers: Vec<slint::Timer>,
    pub selection_timer: slint::Timer,
    pub lasso_timer: Option<slint::Timer>,
    /// Watches a pressed row for the pointer leaving the window (drag-out).
    pub drag_out_timer: Option<slint::Timer>,
    pub terms: terminal::Terminals,
    pub term_size: (u16, u16),
    /// Background folder-size calculation for the visible listing.
    pub size_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub size_cache: HashMap<PathBuf, (u64, std::time::SystemTime)>,
    /// Colour tags by [`cairn::db::tag_key`], and the names of the colours.
    pub tags: HashMap<PathBuf, u8>,
    pub tag_names: Rc<Vec<String>>,
    /// The column whose drop-down is open.
    pub column_menu_for: Option<(usize, cairn::fs::columns::Col)>,
    pub picker: Option<picker::Picker>,
    pub props: properties::Props,
    /// Passwords typed for archives, kept only while Cairn runs.
    pub passwords: HashMap<PathBuf, String>,
    pub ask_password: Option<archives::PasswordRequest>,
    pub pack: Option<archives::PackRequest>,
    /// Items collected to be copied or moved together.
    pub shelf: Vec<PathBuf>,
    pub tidy: Option<features::TidyPlan>,
    pub compare: Option<compare::Comparison>,
    /// Keeps the index up to date while Cairn runs.
    pub index_watch: Option<cairn::search::live::LiveIndex>,
    /// What Quick Look changed and puts back when it closes.
    pub quick_look_restore: Option<(bool, f32)>,
    /// Extracting, compressing and indexing: how to stop each of them.
    /// An operation that began after everything in the history and hasn't
    /// been entered there yet; and whether Ctrl+Z is waiting for it.
    pub latest_op: Option<u64>,
    /// Undos that are at work.
    pub undoing: usize,
    pub undo_waits: bool,
    pub side_jobs: HashMap<u64, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub side_counter: u64,
    /// Started with `--pick`: only the dialog is shown.
    pub pick_only: bool,
    /// Taking pictures or checking itself: nothing moves.
    pub still: bool,
    /// Dark, high contrast, text size, animations, as the system had them.
    pub system_look: (bool, bool, i32, bool),
    /// What was read aloud last, and when.
    pub spoken: Option<(String, std::time::Instant)>,
    pub new_file_dir: Option<PathBuf>,
    /// A new file whose name is to be typed as soon as it is listed.
    pub rename_when_listed: Option<PathBuf>,
    pub note_for: Option<PathBuf>,
    /// Tests and screenshots don't touch the real index.
    pub no_background: bool,
}

impl App {
    pub fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("window alive")
    }

    pub fn pane(&self) -> &Pane {
        &self.panes[self.active]
    }

    pub fn next_request_id(&mut self, pane: usize) -> u64 {
        self.req_counter += 1;
        (self.req_counter << 2) | pane as u64
    }

    // ---- toasts and dialogs -------------------------------------------------

    pub fn toast(&mut self, text: impl Into<String>, kind: i32, action: Option<(&str, ToastAction)>) {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_toast_text(text.into().into());
        d.set_toast_kind(kind);
        d.set_toast_action(action.as_ref().map(|(t, _)| SharedString::from(*t)).unwrap_or_default());
        d.set_toast_visible(true);
        self.toast_action = action.map(|(_, a)| a);
        let weak = self.ui.clone();
        let secs = if self.toast_action.is_some() { 7 } else { 4 };
        let secs = match ui.global::<Prefs>().get_message_time() {
            0 => secs,
            1 => secs * 3,
            _ => {
                self.toast_timer.stop();
                return;
            }
        };
        self.toast_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(secs), move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Dialogs>().set_toast_visible(false);
            }
        });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.toast(text, 3, None);
    }

    /// An error of something that should have changed `folder`. If Windows
    /// Security is the reason, says that and how to allow Cairn instead.
    pub fn error_in(&mut self, folder: &std::path::Path, text: impl Into<String>) {
        if cairn::fs::blocked::blocks(folder) {
            self.explain_blocked(folder);
        } else {
            self.error(text);
        }
    }

    pub fn explain_blocked(&mut self, folder: &std::path::Path) {
        self.ui().global::<Dialogs>().set_toast_visible(false);
        let name = cairn::fs::entry::display_name(folder);
        self.ask_confirm(
            ConfirmAction::AllowInWindows,
            "Windows is blocking Cairn here",
            &format!("The ransomware protection of Windows Security doesn't let Cairn change anything in \"{name}\"."),
            "To allow Cairn, once:\n\n1.  Choose \"Open Windows Security\" below and answer Yes when Windows asks.\n2.  Choose \"Add an allowed app\", then \"Recently blocked apps\".\n3.  Press + next to cairn.exe.\n\nThen try again. Documents, Pictures, Videos and Music are protected in the same way; this allows Cairn in all of them.",
            "Open Windows Security",
            false,
        );
    }

    /// Hides any tooltip (menus, dialogs and navigation replace what it
    /// pointed at).
    pub fn hide_tip(&self) {
        let ui = self.ui();
        let t = ui.global::<Tip>();
        t.set_owner(0);
        t.set_shown(false);
    }

    pub fn ask_confirm(&mut self, action: ConfirmAction, title: &str, message: &str, detail: &str, ok: &str, danger: bool) {
        self.hide_tip();
        self.confirm = Some(action);
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_confirm_title(title.into());
        d.set_confirm_message(message.into());
        d.set_confirm_detail(detail.into());
        d.set_confirm_ok(ok.into());
        d.set_confirm_danger(danger);
        d.set_confirm_visible(true);
        self.window_opened();
    }

    pub fn ask_input(&mut self, purpose: InputPurpose, title: &str, label: &str, value: &str, ok: &str, select_end: i32) {
        self.input = Some(purpose);
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        d.set_input_title(title.into());
        d.set_input_label(label.into());
        d.set_input_value(value.into());
        d.set_input_ok(ok.into());
        d.set_input_error(SharedString::default());
        d.set_input_select_end(select_end);
        d.set_input_visible(true);
        self.window_opened();
    }

    /// Said when one of Cairn's windows opens: it takes the keyboard.
    pub fn window_opened(&self) {
        let ui = self.ui();
        let f = ui.global::<FocusRequest>();
        f.set_opened(f.get_opened() + 1);
    }

    pub fn any_modal(&self) -> bool {
        let ui = self.ui();
        let d = ui.global::<Dialogs>();
        let overlays = ui.global::<Overlays>();
        overlays.get_any() || ui.global::<ColumnMenu>().get_visible() || d.get_confirm_visible() || d.get_input_visible() || d.get_conflict_visible() || d.get_rename_visible() || d.get_palette_visible() || d.get_menu_visible() || d.get_runner_visible()
    }

    pub fn request_list_focus(&self) {
        let ui = self.ui();
        let f = ui.global::<FocusRequest>();
        f.set_list_token(f.get_list_token() + 1);
    }
}

/// Builds the app, wires callbacks and starts workers. Returns the window.
pub fn start(snapshot: Option<String>, self_test: bool) -> Result<AppWindow, slint::PlatformError> {
    let ui = AppWindow::new()?;
    let data_dir = cairn::db::data_dir();
    let db = Db::open(&data_dir.join("cairn.db")).unwrap_or_else(|_| Db::open_in_memory().expect("in-memory database"));

    // Thumbnail worker (COM STA). Requests are processed newest-first so the
    // rows currently on screen are served before ones scrolled past.
    let (thumb_tx, thumb_rx) = channel::<ThumbRequest>();
    std::thread::Builder::new()
        .name("cairn-thumbs".into())
        .spawn(move || {
            cairn::platform::thumbs::com_init(true);
            let mut stack: Vec<ThumbRequest> = Vec::new();
            loop {
                if stack.is_empty() {
                    match thumb_rx.recv() {
                        Ok(r) => stack.push(r),
                        Err(_) => return,
                    }
                }
                while let Ok(r) = thumb_rx.try_recv() {
                    stack.push(r);
                }
                if stack.len() > 300 {
                    let drop_n = stack.len() - 300;
                    let dropped: Vec<ThumbRequest> = stack.drain(..drop_n).collect();
                    // Tell the cache these were not served so they can be asked again.
                    post(move |app| {
                        for r in dropped {
                            app.thumbs.insert_unserved(r.path, r.kind);
                        }
                    });
                }
                let Some(req) = stack.pop() else { continue };
                let img = match req.kind {
                    ThumbKind::Thumbnail => {
                        let ext = cairn::fs::entry::extension_of(&req.path.to_string_lossy());
                        let md = std::fs::metadata(&req.path).ok();
                        // Never read online-only cloud files ourselves: that
                        // would download them. The provider's thumbnail is used.
                        let local = md.as_ref().is_some_and(|m| cairn::fs::entry::cloud_state(cairn::fs::entry::attributes(m)) != 1);
                        const SIZE: u32 = 224;
                        let shell = || cairn::platform::thumbs::shell_image(&req.path, SIZE as i32, cairn::platform::thumbs::ThumbMode::ThumbnailOnly);
                        if local && cairn::preview::decodable_image(&ext) && md.as_ref().is_some_and(|m| m.len() < 30 * 1024 * 1024) {
                            cairn::preview::decode_image(&req.path, SIZE).or_else(shell)
                        } else if local {
                            // Drawn from the contents; then what is saved in
                            // Office files; then what Windows has.
                            cairn::preview::thumb::draw(&req.path, &ext, SIZE)
                                .or_else(|| {
                                    let b = cairn::preview::office::supported(&req.path).then(|| cairn::preview::office::embedded_thumbnail(&req.path)).flatten()?;
                                    let img = image::load_from_memory(&b).ok()?.thumbnail(SIZE, SIZE).to_rgba8();
                                    Some(cairn::preview::RgbaImage { width: img.width(), height: img.height(), pixels: img.into_raw() })
                                })
                                .or_else(shell)
                        } else {
                            shell()
                        }
                    }
                    ThumbKind::Icon => cairn::platform::thumbs::icon(&req.path, 48),
                    ThumbKind::LargeIcon => cairn::platform::thumbs::icon(&req.path, 192),
                };
                let ThumbRequest { path, kind } = req;
                post(move |app| app.thumb_ready(path, kind, img));
            }
        })
        .expect("thumbnail worker");
    let thumbs = ThumbCache::new(move |req| {
        let _ = thumb_tx.send(req);
    });

    let loader = DirLoader::new(|ev| post(move |app| app.on_list_event(ev)));
    let jobs = JobEngine::new(|ev| match ev {
        JobEvent::Progress(p) => post(move |app| app.on_job_progress(p)),
        JobEvent::Finished(r) => post(move |app| app.on_job_finished(r)),
        JobEvent::Conflict(c) => post(move |app| app.on_conflict(c)),
    });

    let settings = Settings {
        theme: db.get_i32("theme", 0),
        show_hidden: db.get_bool("show-hidden", false),
        show_extensions: db.get_bool("show-extensions", true),
        folders_first: db.get_bool("folders-first", true),
        confirm_recycle: db.get_bool("confirm-recycle", false),
        conflict_policy: db.get_i32("conflict-policy", 0),
        default_look: ListLook { view: db.get_i32("default-view", 0), sort: ListLook::parse_sort(&db.get("default-sort").unwrap_or_default()), group: None },
        home_sort: db.get_i32("home-sort", 0),
        home_view: db.get_i32("home-view", 0),
        deep_filter: db.get_bool("deep-filter", true),
        git_status: db.get_bool("git-status", true),
        restore_session: db.get_bool("restore-session", true),
        system_icons: db.get_bool("system-icons", false),
        terminal: db.get_i32("terminal", 0),
        terminal_custom: db.get("terminal-custom").unwrap_or_default(),
        terminal_default: db.get("terminal-default").unwrap_or_default(),
        terminal_profiles: db.get("terminal-profiles").unwrap_or_default(),
        previews: db.get_bool("previews-enabled", true),
        preview_limit_mb: db.get_i32("preview-limit-mb", 200),
        auto_sizes: db.get_bool("auto-folder-sizes", true),
        search_threads: db.get_i32("search-threads", 2),
        content_limit_mb: db.get_i32("content-limit-mb", 20),
    };
    let pane = || Pane::new(FileListModel::new(thumbs.clone()), Location::Home, settings.default_look.clone());
    let panes = [pane(), pane(), pane()];
    LISTS.with(|l| *l.borrow_mut() = panes.iter().map(|p| p.model.clone()).collect());
    let rows = ui.global::<Rows>();
    rows.on_row_at(|p, y, row_h, head| LISTS.with(|l| l.borrow().get(p as usize).map_or(0, |m| m.row_at(y, row_h, head) as i32)));
    rows.on_line_at(|p, y, tile_h, head| LISTS.with(|l| l.borrow().get(p as usize).map_or(0, |m| m.line_at(y, tile_h, head) as i32)));
    rows.on_sheet_row_at(|y| SHEET.with(|s| s.borrow().as_ref().map_or(0, |m| m.row_at(y) as i32)));
    let tags = db.tags();
    let tag_names = Rc::new(features::tag_names(&db));
    let shortcuts = commands::effective(&db.shortcut_overrides());
    let history = db.history(200);

    let app = App {
        ui: ui.as_weak(),
        db,
        data_dir,
        panes,
        tags,
        tag_names,
        column_menu_for: None,
        picker: None,
        props: Default::default(),
        passwords: HashMap::new(),
        ask_password: None,
        pack: None,
        shelf: Vec::new(),
        tidy: None,
        compare: None,
        index_watch: None,
        quick_look_restore: None,
        latest_op: None,
        undoing: 0,
        undo_waits: false,
        side_jobs: HashMap::new(),
        side_counter: 0,
        pick_only: false,
        new_file_dir: None,
        rename_when_listed: None,
        note_for: None,
        no_background: snapshot.is_some() || self_test,
        active: 0,
        split: false,
        settings,
        thumbs,
        loader,
        req_counter: 0,
        jobs,
        job_views: Vec::new(),
        conflicts: VecDeque::new(),
        history,
        cut: None,
        confirm: None,
        input: None,
        rename_inputs: Vec::new(),
        menu: menus::MenuContext::default(),
        palette: Vec::new(),
        palette_search: None,
        toast_action: None,
        toast_timer: slint::Timer::default(),
        preview: preview::PreviewCtl::new(),
        runner: None,
        shortcuts,
        completion_gen: 0,
        drives: Vec::new(),
        index_running: false,
        quitting: false,
        timers: Vec::new(),
        selection_timer: slint::Timer::default(),
        lasso_timer: None,
        drag_out_timer: None,
        terms: Default::default(),
        term_size: (100, 14),
        size_cancel: None,
        size_cache: HashMap::new(),
        still: snapshot.is_some() || (self_test && std::env::var_os("CAIRN_MOTION").is_none()),
        spoken: None,
        system_look: (cairn::platform::shell::system_prefers_dark(), cairn::platform::shell::high_contrast(), (cairn::platform::shell::text_scale() * 100.0) as i32, cairn::platform::shell::animations_on()),
    };
    let app = Rc::new(RefCell::new(app));
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    wire_callbacks(&ui);
    {
        let mut a = app.borrow_mut();
        a.init_ui();
        a.restore_session(snapshot.is_some() || self_test);
        if snapshot.is_none() && !self_test {
            a.place_window();
        } else {
            a.fit_for_snapshot();
        }
    }
    let snapshot_none = snapshot.is_none();
    if let Some(screen) = snapshot {
        match screen.strip_prefix("tour:") {
            Some(list) => tools::run_tour(&ui, list),
            None => tools::schedule_snapshot(&ui, screen),
        }
    }
    // The walk through all controls takes the place of the self-test's steps.
    if self_test && !std::env::args().any(|a| a == "--walk") {
        selftest::run(&ui);
    }
    if snapshot_none && !self_test {
        let how = ui.global::<Prefs>().get_opening();
        let moving = ui.global::<Motion>().get_on();
        ui.global::<Opening>().set_brief(how == 1);
        // Asked for a folder by another program: straight to it.
        let asked = std::env::args_os().skip(1).any(|a| !a.to_string_lossy().starts_with("--"));
        ui.global::<Opening>().set_showing(how < 2 && moving && !asked);
    }
    hook_window_events(&ui);
    // Ask before closing while operations run; save the session either way.
    ui.window().on_close_requested(|| {
        with_app_ret(slint::CloseRequestResponse::HideWindow, |app| app.on_close_requested())
    });
    Ok(ui)
}

/// Native window integration through winit: files dropped from Explorer or
/// the desktop, and the window handle (clipboard owner).
fn hook_window_events(ui: &AppWindow) {
    use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
    let queue: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
    let pointer = std::cell::Cell::new((0.0f32, 0.0f32));
    let held = std::cell::Cell::new((false, false)); // Ctrl, Shift
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |w, ev| {
        match ev {
            winit::event::WindowEvent::HoveredFile(_) => with_app(|a| {
                let folder = a.pane().current_folder();
                let label = match folder {
                    Some(f) => format!("Drop to add to {}", cairn::fs::entry::display_name(&f)),
                    None => "Open a folder to drop files into it".to_string(),
                };
                a.ui().global::<Dialogs>().set_drag_label(label.into());
            }),
            // Known before the text field loses the keyboard because of it.
            winit::event::WindowEvent::Focused(on) => {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<FocusRequest>().set_window_active(*on);
                }
            }
            winit::event::WindowEvent::HoveredFileCancelled => with_app(|a| a.drag_ended()),
            winit::event::WindowEvent::ModifiersChanged(m) => held.set((m.state().control_key(), m.state().shift_key())),
            // The system has just set its own scale, or is about to.
            winit::event::WindowEvent::Resized(_) | winit::event::WindowEvent::RedrawRequested => zoom::keep(w),
            winit::event::WindowEvent::MouseWheel { delta, .. } if held.get().0 => {
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y,
                    winit::event::MouseScrollDelta::PixelDelta(d) => d.y as f32 / 60.0,
                };
                if held.get().1 {
                    let turned = zoom::whole_turns(lines);
                    if turned != 0.0 {
                        with_app(move |a| a.step_icon_size(if turned > 0.0 { 1 } else { -1 }));
                    }
                    return EventResult::PreventDefault;
                }
                let k = w.scale_factor();
                let (x, y) = pointer.get();
                if weak.upgrade().is_some_and(|ui| zoom::wheel(&ui, slint::LogicalPosition::new(x / k, y / k), lines)) {
                    return EventResult::PreventDefault;
                }
            }
            winit::event::WindowEvent::MouseWheel { delta, .. } if !held.get().1 => {
                let k = w.scale_factor();
                let down = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y * 60.0,
                    winit::event::MouseScrollDelta::PixelDelta(d) => d.y as f32 / k,
                };
                let (x, y) = pointer.get();
                if weak.upgrade().is_some_and(|ui| zoom::roll_page(&ui, slint::LogicalPosition::new(x / k, y / k), down)) {
                    return EventResult::PreventDefault;
                }
            }
            winit::event::WindowEvent::CursorMoved { position, .. } => pointer.set((position.x as f32, position.y as f32)),
            winit::event::WindowEvent::MouseInput { state: winit::event::ElementState::Pressed, .. } => leave_field(w, pointer.get()),
            winit::event::WindowEvent::DroppedFile(p) => {
                let first = queue.borrow().is_empty();
                queue.borrow_mut().push(p.clone());
                if first {
                    // Windows delivers one event per file: collect them briefly.
                    let q = queue.clone();
                    slint::Timer::single_shot(Duration::from_millis(80), move || {
                        let files = std::mem::take(&mut *q.borrow_mut());
                        with_app(move |a| {
                            a.drag_ended();
                            a.external_drop(files);
                        });
                    });
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.window().with_winit_window(|w| {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = w.window_handle() {
                if let RawWindowHandle::Win32(h) = h.as_raw() {
                    cairn::platform::clipboard::set_owner_window(h.hwnd.get());
                }
            }
        });
    });
}

/// What happens when the window comes to the front or goes to the back
/// (for the self-test; normally the system says so).
pub(crate) fn window_activated(ui: &AppWindow, active: bool) {
    ui.global::<FocusRequest>().set_window_active(active);
    let _ = ui.window().dispatch_event_with_result(slint::platform::WindowEvent::WindowActiveChanged(active));
}

/// A click anywhere outside the address bar or filter box that is being typed
/// in ends the typing, as in other programs.
pub(crate) fn leave_field(w: &slint::Window, (x, y): (f32, f32)) {
    let scale = w.scale_factor();
    let (x, y) = (x / scale, y / scale);
    with_app(move |a| {
        let ui = a.ui();
        // A click on a shortcut starts the recording again right after this.
        a.stop_recording();
        let f = ui.global::<FocusRequest>();
        let inside = x >= f.get_field_x() && x <= f.get_field_x() + f.get_field_w() && y >= f.get_field_y() && y <= f.get_field_y() + f.get_field_h();
        if f.get_field_active() && !inside {
            a.end_address_edit();
            if !a.any_modal() {
                a.request_list_focus();
            }
        }
    });
}

fn wire_callbacks(ui: &AppWindow) {
    let b = ui.global::<Bridge>();
    b.on_command(|id| with_app(move |a| a.run_command(&id)));
    b.on_key_event(|text, ctrl, shift, alt| with_app_ret(false, |a| a.on_key(&text, ctrl, shift, alt)));
    b.on_toolbar_menu(|id, x, y| with_app(move |a| a.open_toolbar_menu(&id, x, y)));

    b.on_navigate(|pane, path| with_app(move |a| a.navigate_to(pane as usize, Location::Folder(PathBuf::from(path.as_str())))));
    b.on_navigate_new_tab(|pane, path| with_app(move |a| a.open_in_new_tab(pane as usize, Location::Folder(PathBuf::from(path.as_str())))));
    b.on_address_submitted(|pane, text| with_app(move |a| a.address_submitted(pane as usize, &text)));
    b.on_address_edited(|pane, text| with_app(move |a| a.address_edited(pane as usize, &text)));
    b.on_go_back(|pane| with_app(move |a| a.go_back(pane as usize)));
    b.on_go_forward(|pane| with_app(move |a| a.go_forward(pane as usize)));
    b.on_go_up(|pane| with_app(move |a| a.go_up(pane as usize)));
    b.on_refresh(|pane| with_app(move |a| a.refresh(pane as usize)));
    b.on_activate_pane(|pane| with_app(move |a| a.activate_pane(pane as usize)));
    b.on_open_tool(|pane, kind| with_app(move |a| a.open_tool(pane as usize, kind)));

    b.on_tab_select(|pane, i| with_app(move |a| a.select_tab(pane as usize, i as usize)));
    b.on_tab_close(|pane, i| with_app(move |a| a.close_tab(pane as usize, i as usize)));
    b.on_tab_new(|pane| with_app(move |a| a.new_tab(pane as usize, Location::Home)));

    b.on_row_clicked(|pane, row, ctrl, shift| with_app(move |a| a.row_clicked(pane as usize, row as usize, ctrl, shift)));
    b.on_row_activated(|pane, row| with_app(move |a| a.row_activated(pane as usize, row as usize)));
    b.on_row_let_go(|pane, row| with_app(move |a| a.row_let_go(pane as usize, row as usize)));
    b.on_row_context(|pane, row, x, y| with_app(move |a| a.row_context(pane as usize, row as usize, x, y)));
    b.on_background_context(|pane, x, y| with_app(move |a| a.background_context(pane as usize, x, y)));
    b.on_background_clicked(|pane| with_app(move |a| a.background_clicked(pane as usize)));
    b.on_sort_by(|pane, col, add| with_app(move |a| a.sort_by(pane as usize, col, add)));
    b.on_column_open(|pane, path, is_dir| with_app(move |a| a.column_open(pane as usize, PathBuf::from(path.as_str()), is_dir)));
    b.on_list_width(|pane, w| post(move |a| a.list_width(pane as usize, w)));
    b.on_column_width(|pane, id, w, done| with_app(move |a| a.column_width(pane as usize, id, w, done)));
    b.on_column_moved(|pane, id, dx| with_app(move |a| a.column_move(pane as usize, id, dx)));
    b.on_column_fit(|pane, id| with_app(move |a| a.column_fit(pane as usize, id)));
    b.on_column_menu(|pane, id, x, y| with_app(move |a| a.column_menu(pane as usize, id, x, y)));
    b.on_header_menu(|pane, id, x, y| with_app(move |a| a.header_menu(pane as usize, id, x, y)));
    b.on_grid_cols_changed(|pane, cols| with_app(move |a| a.grid_cols_changed(pane as usize, cols)));
    b.on_filter_accepted(|pane, text| with_app(move |a| a.filter_accepted(pane as usize, &text)));
    b.on_filter_deep(|pane, on| with_app(move |a| a.set_deep(pane as usize, on)));
    ui.global::<ColumnMenu>().on_action(|act, label| with_app(move |a| a.column_menu_action(&act, &label)));
    features::wire(ui);
    picker::wire(ui);
    properties::wire(ui);
    archives::wire(ui);
    compare::wire(ui);
    b.on_icon_size_step(|d| with_app(move |a| a.step_icon_size(d)));
    b.on_set_view(|pane, v| with_app(move |a| a.set_view(pane as usize, v)));
    b.on_filter_changed(|pane, text| with_app(move |a| a.filter_changed(pane as usize, &text)));
    b.on_rename_commit(|pane, text| with_app(move |a| a.rename_commit(pane as usize, &text)));
    b.on_rename_cancel(|pane| with_app(move |a| a.rename_cancel(pane as usize)));
    b.on_lasso_begin(|pane, additive| with_app(move |a| a.lasso_begin(pane as usize, additive)));
    b.on_lasso_band(|pane, y0, y1, row_h, head_h| with_app(move |a| a.lasso_band(pane as usize, y0, y1, row_h, head_h)));
    b.on_lasso_grid(|pane, y0, y1, c0, c1, tile_h, head_h| with_app(move |a| a.lasso_grid(pane as usize, y0, y1, c0, c1, tile_h, head_h)));
    b.on_lasso_end(|pane| with_app(move |a| a.lasso_end(pane as usize)));

    b.on_drag_data(|pane, row| ops::make_drag_data(pane as usize, row));
    b.on_drop_action(|pane, row, data| with_app_ret(DragAction::None, |a| a.drop_action_for_row(pane as usize, row, &data)));
    b.on_dropped(|pane, row, data| with_app_ret(DragAction::None, |a| a.dropped_on_row(pane as usize, row, &data)));
    b.on_drop_on_path(|path, data| with_app_ret(DragAction::None, |a| a.dropped_on_path(Path::new(path.as_str()), &data)));
    b.on_drop_path_action(|path, data| with_app_ret(DragAction::None, |a| a.drop_action_for_path(Path::new(path.as_str()), &data)));
    b.on_drag_ended(|| with_app(|a| a.drag_ended()));
    let td = ui.global::<TermData>();
    td.on_key(|text, ctrl, shift, alt| with_app_ret(true, move |a| a.term_key(&text, ctrl, shift, alt)));
    td.on_mouse(|button, down, moved, col, row, held| with_app(move |a| a.term_mouse(button as u8, down, moved, col.max(0) as usize, row.max(0) as usize, held as u8)));
    td.on_resized(|cols, rows| with_app(move |a| a.term_resized(cols, rows)));
    td.on_command(|id| with_app(move |a| a.term_command(&id)));
    td.on_tab_select(|i| with_app(move |a| a.term_show(i as usize)));
    td.on_tab_close(|i| with_app(move |a| a.term_close(i as usize)));
    td.on_new_default(|| with_app(|a| a.term_new_default()));
    td.on_menu(|x, y| with_app(move |a| a.term_menu(x, y)));
    b.on_choose_theme(|id| with_app(move |a| a.choose_theme(&id)));
    b.on_choose_accent(|c| with_app(move |a| a.choose_accent(&c.replace("##", "#"))));
    b.on_pick_wallpaper(|| with_app(|a| a.pick_wallpaper()));
    b.on_reset_personalization(|| with_app(|a| a.reset_personalization()));
    b.on_shell_action(|act, id| with_app(move |a| a.shell_action(&act, &id)));
    b.on_add_shell(|n, c| with_app(move |a| a.add_custom_shell(&n, &c)));
    b.on_row_pressed(|pane, row, can_drag| with_app(move |a| a.row_pressed(pane as usize, row, can_drag)));

    b.on_place_context(|path, kind, x, y| with_app(move |a| a.place_context(&path, &kind, x, y)));
    b.on_open_workspace(|name| with_app(move |a| a.open_workspace(&name)));
    b.on_open_recent(|path| with_app(move |a| a.open_recent(Path::new(path.as_str()))));
    b.on_analyze(|path| with_app(move |a| a.open_location(Location::Storage(PathBuf::from(path.as_str())), false)));

    b.on_search_run(|pane, state| with_app(move |a| a.search_run(pane as usize, state)));
    b.on_search_stop(|pane| with_app(move |a| a.search_stop(pane as usize)));

    b.on_storage_scan(|pane, path| with_app(move |a| a.storage_scan(pane as usize, &path)));
    b.on_storage_stop(|pane| with_app(move |a| a.storage_stop(pane as usize)));
    b.on_storage_tile(|pane, i| with_app(move |a| a.storage_tile(pane as usize, i)));
    b.on_storage_crumb(|pane, path| with_app(move |a| a.storage_crumb(pane as usize, Path::new(path.as_str()))));
    b.on_storage_side_tab(|pane, t| with_app(move |a| a.storage_side_tab(pane as usize, t)));
    b.on_storage_open(|pane, path, is_dir| with_app(move |a| a.storage_open(pane as usize, Path::new(path.as_str()), is_dir)));
    b.on_storage_tile_size(|pane, w, h| with_app(move |a| a.storage_tile_size(pane as usize, w, h)));

    b.on_dups_scan(|pane, path| with_app(move |a| a.dups_scan(pane as usize, &path)));
    b.on_dups_stop(|pane| with_app(move |a| a.dups_stop(pane as usize)));
    b.on_dups_toggle(|pane, g, f| with_app(move |a| a.dups_toggle(pane as usize, g as usize, f as usize)));
    b.on_dups_mark(|pane, mode| with_app(move |a| a.dups_mark(pane as usize, mode)));
    b.on_dups_open(|path| with_app(move |a| a.open_file(Path::new(path.as_str()))));
    b.on_dups_delete(|pane| with_app(move |a| a.dups_delete(pane as usize)));

    b.on_preview_page(|d| with_app(move |a| a.preview_page(d)));
    b.on_preview_calc_size(|| with_app(|a| a.preview_calc_size()));
    b.on_preview_open(|| with_app(|a| a.preview_open()));
    b.on_preview_zoom_changed(|old| with_app(move |a| a.preview_zoom_changed(old)));
    b.on_preview_zoom_step(|d| with_app(move |a| a.preview_zoom_step(d)));
    b.on_pages_view(|w, h, y| with_app(move |a| a.pages_view(w, h, y)));
    b.on_preview_goto(|t| with_app(move |a| a.preview_goto(&t)));
    b.on_preview_find(|t| with_app(move |a| a.preview_find(&t)));
    b.on_preview_find_step(|d| with_app(move |a| a.preview_find_step(d)));
    b.on_preview_find_close(|| with_app(|a| a.preview_find_close()));
    b.on_preview_sheet(|i| with_app(move |a| a.preview_sheet(i)));
    b.on_preview_toggle_source(|| with_app(|a| a.preview_toggle_source()));
    b.on_preview_exact(|| with_app(|a| a.preview_exact()));

    b.on_job_pause(|id| with_app(move |a| a.jobs.pause(id as u64)));
    b.on_job_resume(|id| with_app(move |a| a.jobs.resume(id as u64)));
    b.on_job_cancel(|id| with_app(move |a| a.cancel_job(id as u64)));
    b.on_job_retry(|id| with_app(move |a| a.retry_job(id as u64)));
    b.on_jobs_clear_finished(|| with_app(|a| a.clear_finished_jobs()));
    b.on_history_undo(|id| with_app(move |a| a.undo(id as u64)));

    b.on_confirm_result(|ok| with_app(move |a| a.confirm_result(ok)));
    b.on_input_changed(|text| with_app(move |a| a.input_changed(&text)));
    b.on_input_result(|ok, text| with_app(move |a| a.input_result(ok, &text)));
    b.on_conflict_result(|choice| with_app(move |a| a.conflict_result(choice)));
    b.on_rename_dialog_changed(|| with_app(|a| a.rename_dialog_changed()));
    b.on_rename_dialog_result(|ok| with_app(move |a| a.rename_dialog_result(ok)));
    b.on_palette_changed(|text| with_app(move |a| a.palette_filter(&text)));
    b.on_palette_run(|i, show| with_app(move |a| a.palette_run(i, show)));
    b.on_menu_step(|from, dir| with_app_ret(-1, |a| a.menu_step(from, dir)));
    b.on_menu_letter(|from, t| with_app_ret(from, |a| a.menu_letter(from, &t)));
    b.on_palette_close(|| with_app(|a| a.palette_close()));
    b.on_menu_run(|id| with_app(move |a| a.menu_run(&id)));
    b.on_menu_closed(|| with_app(|a| a.close_menu()));
    b.on_toast_action_clicked(|| with_app(|a| a.toast_action_clicked()));
    b.on_runner_run(|cmd| with_app(move |a| a.runner_run(&cmd)));
    b.on_runner_stop(|| with_app(|a| a.runner_stop()));
    b.on_runner_close(|| with_app(|a| a.runner_close()));

    b.on_setting_changed(|key| with_app(move |a| a.setting_changed(&key)));
    b.on_shortcut_record(|i, chord| with_app(move |a| a.shortcut_record(i as usize, &chord)));
    b.on_shortcut_reset(|i| with_app(move |a| a.shortcut_reset(i as usize)));
    b.on_index_add(|| with_app(|a| a.index_add()));
    b.on_index_remove(|i| with_app(move |a| a.index_remove(i as usize)));
    b.on_index_rebuild(|| with_app(|a| a.index_rebuild()));
    b.on_index_drive(|| with_app(|a| a.index_drive()));
    b.on_open_data_dir(|| with_app(|a| {
        let d = a.data_dir.clone();
        let _ = cairn::platform::shell::open(&d);
    }));
    b.on_layout_changed(|| with_app(|a| a.save_layout()));
}

impl App {
    /// One-time UI initialisation from stored settings.
    fn init_ui(&mut self) {
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        let s = &self.settings;
        p.set_theme(s.theme);
        p.set_compact(self.db.get_bool("compact", false));
        p.set_system_icons(s.system_icons);
        p.set_gpu_rendering(self.db.get_bool("gpu-rendering", false));
        p.set_toolbar_labels(self.db.get_bool("toolbar-labels", true));
        p.set_show_hidden(s.show_hidden);
        p.set_show_extensions(s.show_extensions);
        p.set_confirm_recycle(s.confirm_recycle);
        p.set_conflict_policy(s.conflict_policy);
        p.set_restore_session(s.restore_session);
        p.set_default_view(s.default_look.view);
        p.set_deep_filter(s.deep_filter);
        p.set_git_status(s.git_status);
        ui.global::<HomeData>().set_view(s.home_view);
        p.set_folders_first(s.folders_first);
        p.set_terminal(s.terminal);
        p.set_terminal_custom(s.terminal_custom.as_str().into());
        p.set_previews_enabled(s.previews);
        p.set_preview_limit_mb(s.preview_limit_mb);
        p.set_auto_folder_sizes(s.auto_sizes);
        p.set_search_threads(s.search_threads);
        p.set_content_limit_mb(s.content_limit_mb);
        p.set_tb_new(self.db.get_bool("tb-new", true));
        p.set_tb_clipboard(self.db.get_bool("tb-clipboard", true));
        p.set_tb_rename(self.db.get_bool("tb-rename", true));
        p.set_tb_delete(self.db.get_bool("tb-delete", true));
        p.set_tb_view(self.db.get_bool("tb-view", true));
        p.set_tb_terminal(self.db.get_bool("tb-terminal", true));
        p.set_tb_split(self.db.get_bool("tb-split", true));
        p.set_data_dir(self.data_dir.to_string_lossy().to_string().into());
        p.set_version(env!("CARGO_PKG_VERSION").into());

        let l = ui.global::<LayoutData>();
        l.set_sidebar_width(self.db.get_f32("layout.sidebar", 232.0));
        // Until 0.5 a button saved a width that filled most of the window.
        let width = self.db.get_f32("layout.preview", 330.0);
        l.set_preview_width(if width > 500.0 && self.db.get("layout.preview-wide").is_none() { 330.0 } else { width });
        l.set_grid_icon(self.db.get_f32("layout.grid-icon", 72.0));
        l.set_column_width(self.db.get_f32("layout.column-width", 230.0));
        l.set_split_ratio(self.db.get_f32("layout.split", 0.5));
        l.set_sidebar_visible(self.db.get_bool("layout.sidebar-visible", true));
        l.set_preview_visible(self.db.get_bool("layout.preview-visible", false));
        l.set_preview_wide(self.db.get_bool("layout.preview-wide", false));
        l.set_sidebar_rail(self.db.get_bool("layout.sidebar-rail", false));
        self.init_access();
        self.init_personalization();
        self.init_zoom();
        self.refresh_shortcut_rows();
        self.refresh_index_rows();
        self.seed_quick_access();
        self.refresh_home();
        self.refresh_tag_list();
        self.start_live_index();
        self.refresh_history_rows();
        self.refresh_jobs_ui();
        self.start_timers();
    }

    fn start_timers(&mut self) {
        // Drives (can block on network drives → worker thread) every 15 s.
        let drives = slint::Timer::default();
        drives.start(slint::TimerMode::Repeated, Duration::from_secs(15), || {
            std::thread::spawn(|| {
                let d = cairn::platform::shell::list_drives();
                post(move |app| app.set_drives(d));
            });
            with_app(|app| app.refresh_recycle_summary());
        });
        self.refresh_recycle_summary();
        std::thread::spawn(|| {
            let d = cairn::platform::shell::list_drives();
            post(move |app| app.set_drives(d));
        });
        self.timers.push(drives);
        // Follow the Windows light/dark setting when theme = System.
        let theme = slint::Timer::default();
        theme.start(slint::TimerMode::Repeated, Duration::from_secs(5), || {
            with_app(|app| {
                // Only when the system changed: this fills lists in Settings
                // anew, which could swallow a click there.
                let now = (cairn::platform::shell::system_prefers_dark(), cairn::platform::shell::high_contrast(), (cairn::platform::shell::text_scale() * 100.0) as i32, cairn::platform::shell::animations_on());
                if app.system_look != now {
                    app.system_look = now;
                    app.apply_motion();
                    app.apply_theme();
                }
            })
        });
        self.timers.push(theme);
    }

    fn thumb_ready(&mut self, path: PathBuf, kind: ThumbKind, img: Option<cairn::preview::RgbaImage>) {
        self.thumbs.insert(path.clone(), kind, img);
        for p in &self.panes {
            if kind != ThumbKind::Thumbnail {
                // An icon may be shared by every file with this extension.
                let ext = cairn::fs::entry::extension_of(&path.to_string_lossy());
                let model = p.model.clone();
                for row in 0..model.row_count() {
                    if let Some(pp) = model.path_at(row) {
                        if cairn::fs::entry::extension_of(&pp.to_string_lossy()) == ext {
                            model.refresh_path(&pp);
                        }
                    }
                }
            } else {
                p.model.refresh_path(&path);
            }
        }
        if kind == ThumbKind::Thumbnail {
            self.continue_picture(&path);
        }
    }

    fn on_close_requested(&mut self) -> slint::CloseRequestResponse {
        if self.jobs.is_busy() && !self.quitting {
            self.ask_confirm(
                ConfirmAction::CloseWithJobs,
                "Operations are still running",
                "Closing Cairn now cancels the running and queued operations. Files already copied stay where they are; nothing is deleted.",
                "",
                "Cancel operations and close",
                true,
            );
            return slint::CloseRequestResponse::KeepWindowShown;
        }
        self.save_session();
        self.save_layout();
        self.save_window();
        slint::CloseRequestResponse::HideWindow
    }

    pub fn quit_now(&mut self) {
        self.quitting = true;
        let ids: Vec<u64> = self.job_views.iter().filter(|j| !j.progress.state.is_finished()).map(|j| j.progress.id).collect();
        for id in ids {
            self.jobs.cancel(id);
        }
        for c in self.conflicts.drain(..) {
            let _ = c.reply.send((cairn::fs::jobs::ConflictChoice::CancelJob, true));
        }
        self.save_session();
        self.save_layout();
        self.save_window();
        // Give cancelled copies a moment to remove their partial files
        // (CopyFileExW deletes them on cancel) before the process exits.
        let started = std::time::Instant::now();
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
            let busy = with_app_ret(false, |a| a.jobs.is_busy());
            if !busy || started.elapsed() > Duration::from_secs(5) {
                let _ = slint::quit_event_loop();
            }
        });
        self.timers.push(timer);
    }
}

/// Helpers to build Slint models.
pub fn vec_model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

/// New contents for a list on screen. Rows with the same key stay the same
/// elements, so a click that has begun and the keyboard's place in the list
/// aren't lost when it is brought up to date, and don't go to another row.
pub fn renew<T: Clone + PartialEq + 'static, K: PartialEq>(now: ModelRc<T>, v: Vec<T>, key: impl Fn(&T) -> K) -> ModelRc<T> {
    let Some(m) = now.as_any().downcast_ref::<VecModel<T>>() else { return vec_model(v) };
    let keys: Vec<K> = v.iter().map(&key).collect();
    for (i, x) in v.into_iter().enumerate() {
        // What isn't in the list any more goes first.
        while m.row_data(i).is_some_and(|old| !keys.contains(&key(&old))) {
            m.remove(i);
        }
        match m.row_data(i) {
            Some(old) if key(&old) == keys[i] => {
                if old != x {
                    m.set_row_data(i, x);
                }
            }
            _ => m.insert(i, x),
        }
    }
    while m.row_count() > keys.len() {
        m.remove(m.row_count() - 1);
    }
    now
}

pub fn model_vec<T: Clone + 'static>(m: &ModelRc<T>) -> Vec<T> {
    m.iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_renewed_in_place() {
        let first: ModelRc<(i32, &str)> = vec_model(vec![(1, "a"), (2, "b"), (3, "c")]);
        for want in [vec![(1, "a"), (2, "x"), (3, "c")], vec![(2, "x"), (3, "c")], vec![(9, "n"), (3, "c"), (2, "x")], vec![], vec![(5, "e"), (6, "f")]] {
            let after = renew(first.clone(), want.clone(), |r| r.0);
            assert!(after == first);
            assert_eq!(model_vec(&after), want);
        }
    }
}
