//! Drives, known folders, opening files and the system theme on macOS and
//! Linux.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const DEFAULT_FONT: &str = if cfg!(target_os = "macos") { "Helvetica Neue" } else { "sans-serif" };
const MAC: bool = cfg!(target_os = "macos");

/// The system's fixed-width font. Linux desktops choose it through
/// fontconfig, so it has to be asked for by its real name.
pub fn default_mono_font() -> String {
    if MAC {
        return "Menlo".into();
    }
    let out = Command::new("fc-match").args(["-f", "%{family[0]}", "monospace"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|f| !f.is_empty()).unwrap_or_else(|| "DejaVu Sans Mono".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    Ram,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub letter: char,
    pub label: String,
    pub fs: String,
    pub kind: DriveKind,
    pub total: u64,
    pub free: u64,
    pub ready: bool,
}

impl DriveInfo {
    pub fn display_name(&self) -> String {
        self.label.clone()
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 { -1.0 } else { (1.0 - self.free as f64 / self.total as f64) as f32 }
    }
}

/// Free and total bytes of the volume containing `path`.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = if s.f_frsize > 0 { s.f_frsize } else { s.f_bsize } as u64;
    Some((s.f_bavail as u64 * unit, s.f_blocks as u64 * unit))
}

fn drive(root: PathBuf, label: String, fs: String, kind: DriveKind) -> DriveInfo {
    let space = disk_space(&root);
    DriveInfo { letter: ' ', label, fs, kind, total: space.map(|s| s.1).unwrap_or(0), free: space.map(|s| s.0).unwrap_or(0), ready: space.is_some(), root }
}

/// The system disk and everything mounted that a person would call a drive.
pub fn list_drives() -> Vec<DriveInfo> {
    let mut v = vec![drive("/".into(), if MAC { "Macintosh HD".into() } else { "Computer".into() }, String::new(), DriveKind::Fixed)];
    if MAC {
        for e in std::fs::read_dir("/Volumes").into_iter().flatten().flatten() {
            let p = e.path();
            // The system volume appears here as a link to "/".
            if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
                v[0].label = e.file_name().to_string_lossy().into_owned();
                continue;
            }
            v.push(drive(p, e.file_name().to_string_lossy().into_owned(), String::new(), DriveKind::Removable));
        }
        return v;
    }
    for l in std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines() {
        let f: Vec<&str> = l.split(' ').collect();
        let [dev, at, fs, ..] = f[..] else { continue };
        let at = at.replace("\\040", " ");
        if at == "/" {
            v[0].fs = fs.to_string();
            continue;
        }
        let network = matches!(fs, "nfs" | "nfs4" | "cifs" | "smb3" | "fuse.sshfs");
        let user_mount = ["/media/", "/mnt/", "/run/media/"].iter().any(|p| at.starts_with(p));
        let disk = dev.starts_with("/dev/") && !dev.starts_with("/dev/loop");
        if !(network || user_mount && (disk || matches!(fs, "9p" | "drvfs" | "fuseblk"))) || at.starts_with("/mnt/wslg") {
            continue;
        }
        let label = Path::new(&at).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(at.clone());
        v.push(drive(at.into(), label, fs.into(), if network { DriveKind::Network } else { DriveKind::Removable }));
    }
    v
}

/// Paths whose existence can be checked without a long wait.
pub fn is_quick_path(path: &Path) -> bool {
    !path.starts_with("/net") && !path.starts_with("/Network")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownFolder {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

pub fn known_folder(k: KnownFolder) -> Option<PathBuf> {
    let (key, name) = match k {
        KnownFolder::Home => return Some(home()),
        KnownFolder::Desktop => ("XDG_DESKTOP_DIR", "Desktop"),
        KnownFolder::Documents => ("XDG_DOCUMENTS_DIR", "Documents"),
        KnownFolder::Downloads => ("XDG_DOWNLOAD_DIR", "Downloads"),
        KnownFolder::Pictures => ("XDG_PICTURES_DIR", "Pictures"),
        KnownFolder::Music => ("XDG_MUSIC_DIR", "Music"),
        KnownFolder::Videos => ("XDG_VIDEOS_DIR", if MAC { "Movies" } else { "Videos" }),
    };
    // Linux stores translated folder names here.
    let dirs = std::fs::read_to_string(home().join(".config/user-dirs.dirs")).unwrap_or_default();
    let p = user_dir(&dirs, key, &home()).unwrap_or_else(|| home().join(name));
    p.is_dir().then_some(p)
}

fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let v = text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))?.trim().trim_matches('"').to_string();
    Some(match v.strip_prefix("$HOME/") {
        Some(rest) => home.join(rest),
        None => v.into(),
    })
}

/// Starts a helper without waiting for it (and without leaving a zombie).
fn start(cmd: &mut Command) -> Result<(), String> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Opens a file with its default app.
pub fn open(path: &Path) -> Result<(), String> {
    start(Command::new(if MAC { "open" } else { "xdg-open" }).arg(path)).map_err(|_| "No app could be started for this file.".into())
}

pub fn open_with(path: &Path) -> Result<(), String> {
    if MAC {
        // The Finder shows "Open With" for the revealed file.
        return reveal_in_explorer(path);
    }
    start(Command::new("mimeopen").arg("-a").arg(path)).map_err(|_| "Choosing an app isn't available on this desktop.".into())
}

pub fn run_as_admin(path: &Path) -> Result<(), String> {
    if MAC {
        return Err("Running as administrator isn't available on macOS.".into());
    }
    start(Command::new("pkexec").arg(path)).map_err(|_| "pkexec isn't installed.".into())
}

pub fn properties(path: &Path) -> Result<(), String> {
    if MAC {
        let script = "on run argv\ntell application \"Finder\"\nopen information window of (POSIX file (item 1 of argv) as alias)\nactivate\nend tell\nend run";
        return start(Command::new("osascript").args(["-e", script]).arg(path));
    }
    Err("This desktop has no separate properties window.".into())
}

/// Shows the item in Finder or the desktop's file manager.
pub fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    if MAC { start(Command::new("open").arg("-R").arg(path)) } else { open(path.parent().unwrap_or(path)) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    Default,
    Custom,
}

impl Terminal {
    pub fn from_index(i: i32) -> Terminal {
        if i == 3 { Terminal::Custom } else { Terminal::Default }
    }
}

pub fn open_terminal(kind: Terminal, dir: &Path, custom: &str) -> Result<(), String> {
    if kind == Terminal::Custom && !custom.trim().is_empty() {
        let mut parts = split_command_line(&custom.replace("{path}", &format!("\"{}\"", dir.display())));
        let program = parts.remove(0);
        return start(Command::new(&program).args(parts).current_dir(dir)).map_err(|e| format!("Couldn't start {program}: {e}"));
    }
    if MAC {
        return start(Command::new("open").args(["-a", "Terminal"]).arg(dir));
    }
    for t in ["x-terminal-emulator", "gnome-terminal", "konsole", "xfce4-terminal", "kitty", "alacritty", "foot", "xterm"] {
        if which(t).is_some() {
            return start(Command::new(t).current_dir(dir));
        }
    }
    Err("No terminal program was found.".into())
}

pub fn which(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|c| c.is_file()))
}

/// Splits a command line on spaces, honouring quotes.
pub fn split_command_line(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    let mut started = false;
    for c in s.chars() {
        match (c, quote) {
            (q, Some(open)) if q == open => quote = None,
            ('"' | '\'', None) => {
                quote = Some(c);
                started = true;
            }
            (' ', None) => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (c, _) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

static DARK: AtomicBool = AtomicBool::new(true);
static ASKED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Asked often from the UI, so the answer is refreshed in the background.
pub fn system_prefers_dark() -> bool {
    fn query() -> bool {
        let out = |c: &mut Command| c.stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase()).unwrap_or_default();
        if MAC {
            out(Command::new("defaults").args(["read", "-g", "AppleInterfaceStyle"])).contains("dark")
        } else {
            let scheme = out(Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "color-scheme"]));
            // Desktops that don't say get Cairn's dark theme.
            scheme.trim().is_empty() || scheme.contains("dark")
        }
    }
    if let Ok(mut asked) = ASKED.lock() {
        match *asked {
            None => {
                DARK.store(query(), Ordering::Relaxed);
                *asked = Some(std::time::Instant::now());
            }
            Some(t) if t.elapsed().as_secs() > 20 => {
                *asked = Some(std::time::Instant::now());
                std::thread::spawn(|| DARK.store(query(), Ordering::Relaxed));
            }
            _ => {}
        }
    }
    DARK.load(Ordering::Relaxed)
}

/// Ctrl and Shift can't be asked for outside of events here; drags use the
/// default action and the drop menu.
pub fn modifier_keys() -> (bool, bool) {
    (false, false)
}

/// None: the system doesn't tell, so nobody should act on it.
pub fn left_button_down() -> Option<bool> {
    None
}

/// The window system places windows inside the usable area itself.
pub fn work_area() -> Option<(f32, f32, f32, f32)> {
    None
}

/// Lowers the priority of the calling thread (Linux) or process work (macOS).
pub fn background_thread() {
    #[cfg(target_os = "linux")]
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
}

/// The system's "open file" dialog. None when the user cancels.
pub fn pick_file(title: &str, _kind: &str, extensions: &[&str]) -> Result<Option<PathBuf>, String> {
    let out = if MAC {
        let script = "on run argv\nPOSIX path of (choose file with prompt (item 1 of argv))\nend run";
        Command::new("osascript").args(["-e", script, title]).output()
    } else if which("zenity").is_some() {
        let filter = extensions.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(" ");
        Command::new("zenity").args(["--file-selection", "--title", title, "--file-filter", &filter]).output()
    } else if which("kdialog").is_some() {
        Command::new("kdialog").args(["--title", title, "--getopenfilename", "."]).output()
    } else {
        return Err("Install zenity or kdialog to choose files.".into());
    };
    let out = out.map_err(|e| e.to_string())?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok((out.status.success() && !p.is_empty()).then(|| p.into()))
}

pub fn run_elevated_and_wait(_exe: &Path, _args: &str) -> Result<u32, String> {
    Err("This is only available on Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_and_user_dirs() {
        assert_eq!(split_command_line("wezterm start --cwd \"/a b\" 'c d'"), ["wezterm", "start", "--cwd", "/a b", "c d"]);
        let t = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Bureau\"\nXDG_MUSIC_DIR=\"/data/music\"\n";
        assert_eq!(user_dir(t, "XDG_DESKTOP_DIR", Path::new("/home/a")), Some("/home/a/Bureau".into()));
        assert_eq!(user_dir(t, "XDG_MUSIC_DIR", Path::new("/home/a")), Some("/data/music".into()));
    }

    #[test]
    fn the_system_disk_is_listed() {
        let d = list_drives();
        assert!(d[0].root == Path::new("/") && d[0].total > 0 && d[0].ready);
        assert!(known_folder(KnownFolder::Home).is_some());
    }
}
