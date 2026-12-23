// Release builds are GUI-only; debug builds keep a console for diagnostics.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

pub use slint::private_unstable_api::re_exports::DragAction;

mod app;

use std::io::Write;

fn install_panic_log() {
    let dir = cairn::db::data_dir();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
            let _ = writeln!(f, "[{}] {info}", cairn::util::format_datetime(Some(std::time::SystemTime::now())));
            let _ = writeln!(f, "{}", std::backtrace::Backtrace::force_capture());
        }
        eprintln!("{info}");
    }));
}

/// The software renderer keeps Cairn light (about 15 MB instead of 150+ MB
/// with an OpenGL context and graphics driver). GPU rendering is opt-in in
/// Settings → Appearance. `SLINT_BACKEND` still overrides both.
fn select_renderer(hidden: bool) {
    if std::env::var_os("SLINT_BACKEND").is_some() {
        return;
    }
    let gpu = cairn::db::Db::open(&cairn::db::data_dir().join("cairn.db")).map(|db| db.get_bool("gpu-rendering", false)).unwrap_or(false);
    let renderer = if gpu { "femtovg" } else { "software" };
    let mut selector = slint::BackendSelector::new().backend_name("winit".into()).renderer_name(renderer.into());
    if hidden {
        // Pictures for checking the layout: out of sight, without taking the keyboard.
        use slint::winit_030::winit::dpi::PhysicalPosition;
        selector = selector.with_winit_window_attributes_hook(|a| {
            let a = a.with_active(false).with_position(PhysicalPosition::new(-16000, 0));
            #[cfg(windows)]
            let a = slint::winit_030::winit::platform::windows::WindowAttributesExtWindows::with_skip_taskbar(a, true);
            a
        });
    }
    let ok = selector.select();
    if let Err(e) = &ok {
        eprintln!("Cairn couldn't open a window: {e}");
    }
    if ok.is_err() && gpu {
        // No usable OpenGL (e.g. remote desktop, old drivers): fall back.
        let _ = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select();
    }
}

const HELP: &str = "Cairn — file manager

cairn [FOLDER]               open a folder (in the window that is already open)
cairn --new-window [FOLDER]  open another window
cairn --index PATH           add a folder or drive to the search index and build it
cairn --pick [OPTIONS]       choose a file with Cairn's dialog; prints the path
    --multiple  --folder  --save      what to choose (default: one file)
    --dir FOLDER  --name NAME         where to start, suggested name
    --title TEXT                      title of the dialog
    --types \"Pictures:png,jpg;All:\"  file types offered
    --out FILE                        write the paths to a file instead
cairn --version
";

/// `--index PATH`: the same as adding it in Settings, for scripts.
fn index_cli(path: &str) -> i32 {
    let Ok(root) = std::path::absolute(path) else { return 4 };
    let data = cairn::db::data_dir();
    let Ok(db) = cairn::db::Db::open(&data.join("cairn.db")) else { return 5 };
    match cairn::search::index::rebuild(&data.join("index.db"), &root, &std::sync::atomic::AtomicBool::new(false), &|_| {}) {
        Ok(n) => {
            db.add_index_root(&root);
            println!("{n} items");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    install_panic_log();
    let args: Vec<String> = std::env::args().collect();
    // --snapshot <screen>=<file.png>   render one screen to a PNG and exit
    let snapshot = args.iter().position(|a| a == "--snapshot").map(|i| args.get(i + 1).cloned().unwrap_or_else(|| "home".into()));
    // --tour <list>                    many pictures from one hidden window
    let tour = args.iter().position(|a| a == "--tour").and_then(|i| args.get(i + 1)).map(|l| format!("tour:{l}"));
    let (snapshot, tour) = (tour.clone().or(snapshot), tour.is_some());
    if args.iter().any(|a| a == "--version") {
        println!("Cairn {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    cairn::platform::thumbs::com_init(true);
    if let Some(i) = args.iter().position(|a| a == "--index") {
        std::process::exit(index_cli(args.get(i + 1).map(String::as_str).unwrap_or(".")));
    }
    let picking = args.iter().any(|a| a == "--pick");
    let self_test = args.iter().any(|a| a == "--self-test");
    let folder = args.iter().skip(1).filter(|_| !picking).find(|a| !a.starts_with("--") && std::path::Path::new(a).is_dir()).cloned();
    let data_dir = cairn::db::data_dir();
    let normal = snapshot.is_none() && !self_test && !picking;
    // A window is already open: bring it to the front and show the folder there.
    if normal && !args.iter().any(|a| a == "--new-window") {
        let message = folder.as_deref().map(|f| std::path::absolute(f).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| f.to_string())).unwrap_or_default();
        if cairn::platform::instance::hand_over(&data_dir, &message) {
            return Ok(());
        }
    }
    // The folder Cairn was started in would be held while it runs, and
    // couldn't be renamed or deleted.
    let folder = folder.map(|f| std::path::absolute(&f).map(|p| p.to_string_lossy().into_owned()).unwrap_or(f));
    if normal {
        if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) {
            let _ = std::env::set_current_dir(d);
        }
    }
    #[cfg(feature = "walk")]
    if let Some(share) = args.iter().position(|a| a == "--walk").and_then(|i| args.get(i + 1)) {
        i_slint_backend_testing::init_integration_test_with_system_time();
        let ui = app::start(None, true)?;
        app::walk::run(&ui, share);
        return slint::run_event_loop_until_quit();
    }
    select_renderer(tour);
    let ui = app::start(snapshot, self_test || picking)?;
    if picking {
        app::pick_for_others(&args);
    }
    // An optional folder argument opens there (e.g. "Open in Cairn").
    if let Some(path) = folder {
        app::with_app(move |a| a.navigate_to(0, app::Location::Folder(path.into())));
    }
    if normal {
        cairn::platform::instance::listen(&data_dir, |m| app::post(move |a| a.activated_again(&m)));
    }
    ui.run()
}
