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
fn select_renderer() {
    if std::env::var_os("SLINT_BACKEND").is_some() {
        return;
    }
    let gpu = cairn::db::Db::open(&cairn::db::data_dir().join("cairn.db")).map(|db| db.get_bool("gpu-rendering", false)).unwrap_or(false);
    let renderer = if gpu { "femtovg" } else { "software" };
    let ok = slint::BackendSelector::new().backend_name("winit".into()).renderer_name(renderer.into()).select();
    if let Err(e) = &ok {
        eprintln!("Cairn couldn't open a window: {e}");
    }
    if ok.is_err() && gpu {
        // No usable OpenGL (e.g. remote desktop, old drivers): fall back.
        let _ = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select();
    }
}

/// Builds the whole-drive index from the MFT and writes the outcome to
/// `mft-result.txt` in the data folder for the main window to read.
fn run_mft_index(volume: &str, data_dir: &std::path::Path) -> i32 {
    // Only write into a real Cairn data folder.
    if !data_dir.join("cairn.db").is_file() {
        return 3;
    }
    let result_file = data_dir.join("mft-result.txt");
    let letter = volume.trim_end_matches(['\\', ':']).to_ascii_uppercase();
    let root = std::path::PathBuf::from(format!("{letter}:\\"));
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let outcome = cairn::search::mft::enumerate(volume, &cancel, &|_| {})
        .and_then(|recs| cairn::search::index::replace_from_mft(&data_dir.join("index.db"), &root, &recs, &|_| {}));
    let (code, text) = match outcome {
        Ok(n) => (0, format!("ok {n}")),
        Err(e) => (2, format!("error {e}")),
    };
    let _ = std::fs::write(&result_file, text);
    code
}

/// `--index-drive C:`: what the button in Settings does, for use from a
/// script: asks for administrator approval, waits, and adds the drive to the
/// searchable locations. Returns 0 on success.
#[cfg(windows)]
fn index_drive_cli(volume: &str) -> i32 {
    let Some(letter) = volume.chars().next().filter(|c| c.is_ascii_alphabetic()) else { return 4 };
    let data = cairn::db::data_dir();
    let Ok(db) = cairn::db::Db::open(&data.join("cairn.db")) else { return 5 };
    let Ok(exe) = std::env::current_exe() else { return 5 };
    let _ = std::fs::remove_file(data.join("mft-result.txt"));
    let args = format!("--mft-index {letter}: --data-dir \"{}\"", data.display());
    match cairn::platform::shell::run_elevated_and_wait(&exe, &args) {
        Ok(0) => {
            db.add_index_root(std::path::Path::new(&format!("{}:\\", letter.to_ascii_uppercase())));
            0
        }
        Ok(code) => code as i32,
        Err(e) => {
            let _ = std::fs::write(data.join("mft-result.txt"), format!("error {e}"));
            6
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    install_panic_log();
    let args: Vec<String> = std::env::args().collect();
    // --snapshot <screen>=<file.png>   render one screen to a PNG and exit
    let snapshot = args.iter().position(|a| a == "--snapshot").map(|i| args.get(i + 1).cloned().unwrap_or_else(|| "home".into()));
    if args.iter().any(|a| a == "--version") {
        println!("Cairn {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // --mft-index C: --data-dir <dir>   elevated helper (see search::mft)
    if let Some(i) = args.iter().position(|a| a == "--mft-index") {
        let volume = args.get(i + 1).cloned().unwrap_or_default();
        let dir = args.iter().position(|a| a == "--data-dir").and_then(|j| args.get(j + 1)).map(std::path::PathBuf::from).unwrap_or_else(cairn::db::data_dir);
        std::process::exit(run_mft_index(&volume, &dir));
    }
    cairn::platform::thumbs::com_init(true);
    #[cfg(windows)]
    if let Some(i) = args.iter().position(|a| a == "--index-drive") {
        std::process::exit(index_drive_cli(args.get(i + 1).map(String::as_str).unwrap_or("C:")));
    }
    let self_test = args.iter().any(|a| a == "--self-test");
    let folder = args.iter().skip(1).find(|a| !a.starts_with("--") && std::path::Path::new(a).is_dir()).cloned();
    let data_dir = cairn::db::data_dir();
    let normal = snapshot.is_none() && !self_test;
    // A window is already open: bring it to the front and show the folder there.
    if normal && !args.iter().any(|a| a == "--new-window") {
        let message = folder.as_deref().map(|f| std::path::absolute(f).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| f.to_string())).unwrap_or_default();
        if cairn::platform::instance::hand_over(&data_dir, &message) {
            return Ok(());
        }
    }
    select_renderer();
    let ui = app::start(snapshot, self_test)?;
    // An optional folder argument opens there (e.g. "Open in Cairn").
    if let Some(path) = folder {
        app::with_app(move |a| a.navigate_to(0, app::Location::Folder(path.into())));
    }
    if normal {
        cairn::platform::instance::listen(&data_dir, |m| app::post(move |a| a.activated_again(&m)));
    }
    ui.run()
}
