//! Icons and thumbnails on macOS (Quick Look) and Linux (icon themes).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::preview::RgbaImage;

/// COM only exists on Windows.
pub fn com_init(_sta: bool) {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbMode {
    ThumbnailOnly,
    IconOnly,
    Any,
}

fn quiet(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// A folder for one conversion, removed afterwards.
fn scratch() -> Option<PathBuf> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("cairn-thumb-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

pub fn shell_image(path: &Path, size: i32, mode: ThumbMode) -> Option<RgbaImage> {
    if mode == ThumbMode::IconOnly {
        return icon(path, size);
    }
    if !cfg!(target_os = "macos") {
        return None;
    }
    let dir = scratch()?;
    let ok = quiet(Command::new("qlmanage").args(["-t", "-s", &size.to_string(), "-o"]).arg(&dir).arg(path));
    let img = if ok { std::fs::read_dir(&dir).ok()?.flatten().next().and_then(|f| crate::preview::decode_image(&f.path(), size as u32)) } else { None };
    let _ = std::fs::remove_dir_all(&dir);
    img
}

pub fn icon(path: &Path, size: i32) -> Option<RgbaImage> {
    let ext = crate::fs::entry::extension_of(&path.to_string_lossy());
    match ext.as_str() {
        "app" => app_icon(path, size),
        "desktop" => desktop_icon(path, size),
        _ => None,
    }
}

/// macOS application bundles: the .icns file named in Resources.
fn app_icon(path: &Path, size: i32) -> Option<RgbaImage> {
    let res = path.join("Contents/Resources");
    let icns = std::fs::read_dir(res).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "icns"))?;
    let dir = scratch()?;
    let png = dir.join("icon.png");
    let ok = quiet(Command::new("sips").args(["-s", "format", "png", "--resampleHeightWidthMax", &size.to_string()]).arg(&icns).arg("--out").arg(&png));
    let img = if ok { crate::preview::decode_image(&png, size as u32) } else { None };
    let _ = std::fs::remove_dir_all(&dir);
    img
}

/// Linux launchers: the Icon= entry, looked up in the standard theme.
fn desktop_icon(path: &Path, size: i32) -> Option<RgbaImage> {
    let text = std::fs::read_to_string(path).ok()?;
    let name = text.lines().find_map(|l| l.strip_prefix("Icon="))?.trim().to_string();
    if name.starts_with('/') {
        return crate::preview::decode_image(Path::new(&name), size as u32);
    }
    let roots = [super::shell::home().join(".local/share/icons"), "/usr/share/icons".into(), "/usr/local/share/icons".into()];
    for r in &roots {
        for s in ["256x256", "128x128", "96x96", "64x64", "48x48", "32x32"] {
            let p = r.join("hicolor").join(s).join("apps").join(format!("{name}.png"));
            if p.is_file() {
                return crate::preview::decode_image(&p, size as u32);
            }
        }
    }
    let p = Path::new("/usr/share/pixmaps").join(format!("{name}.png"));
    if p.is_file() { crate::preview::decode_image(&p, size as u32) } else { None }
}
