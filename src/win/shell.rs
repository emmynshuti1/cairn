//! Shell integration: drives, known folders, opening files, Windows
//! Properties, Explorer reveal, terminals and the system theme.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    SHObjectProperties, SHOP_FILEPATH, ShellExecuteExW, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, PCWSTR};

use crate::fs::paths::wide_str;

pub const DEFAULT_FONT: &str = "Segoe UI Variable Text";

pub fn default_mono_font() -> String {
    "Cascadia Mono".into()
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
        let fallback = match self.kind {
            DriveKind::Fixed => "Local Disk",
            DriveKind::Removable => "Removable Disk",
            DriveKind::Network => "Network Drive",
            DriveKind::Optical => "CD/DVD Drive",
            DriveKind::Ram => "RAM Disk",
            DriveKind::Unknown => "Drive",
        };
        let label = if self.label.is_empty() { fallback } else { &self.label };
        format!("{label} ({}:)", self.letter)
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 { -1.0 } else { (1.0 - self.free as f64 / self.total as f64) as f32 }
    }
}

/// Lists drives. Can block on slow/disconnected network or optical drives,
/// so call it from a worker thread.
pub fn list_drives() -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{letter}:\\");
        let w = wide_str(&root);
        let kind = match unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } {
            2 => DriveKind::Removable,
            3 => DriveKind::Fixed,
            4 => DriveKind::Network,
            5 => DriveKind::Optical,
            6 => DriveKind::Ram,
            _ => DriveKind::Unknown,
        };
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        let ready = unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, Some(&mut fs)) }.is_ok();
        let (mut free, mut total) = (0u64, 0u64);
        if ready {
            let _ = unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), Some(&mut total), None) };
        }
        let to_string = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        out.push(DriveInfo { root: PathBuf::from(&root), letter, label: to_string(&label), fs: to_string(&fs), kind, total, free, ready });
    }
    out
}

/// Free/total bytes for the volume containing `path`.
/// True for paths on local fixed or removable drives, where existence checks
/// are instant (unlike disconnected network shares, which can take seconds).
pub fn is_quick_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.starts_with(r"\\") && !s.starts_with(r"\\?\") {
        return false;
    }
    match crate::fs::paths::drive_root(path) {
        Some(root) => {
            let w = wide_str(&root.to_string_lossy());
            let t = unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) };
            matches!(t, 2 | 3 | 6) // removable, fixed, RAM disk
        }
        None => false,
    }
}

pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let root = crate::fs::paths::drive_root(path)?;
    let w = wide_str(&root.to_string_lossy());
    let (mut free, mut total) = (0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    Some((free, total))
}

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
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

pub fn known_folder(k: KnownFolder) -> Option<PathBuf> {
    // Asked for often (sidebar, icons, breadcrumbs): resolve each once.
    static CACHE: std::sync::Mutex<Vec<(KnownFolder, Option<PathBuf>)>> = std::sync::Mutex::new(Vec::new());
    if let Some((_, p)) = CACHE.lock().ok()?.iter().find(|(kk, _)| *kk == k) {
        return p.clone();
    }
    let p = known_folder_uncached(k);
    if let Ok(mut c) = CACHE.lock() {
        c.push((k, p.clone()));
    }
    p
}

fn known_folder_uncached(k: KnownFolder) -> Option<PathBuf> {
    let id = match k {
        KnownFolder::Home => &FOLDERID_Profile,
        KnownFolder::Desktop => &FOLDERID_Desktop,
        KnownFolder::Documents => &FOLDERID_Documents,
        KnownFolder::Downloads => &FOLDERID_Downloads,
        KnownFolder::Pictures => &FOLDERID_Pictures,
        KnownFolder::Music => &FOLDERID_Music,
        KnownFolder::Videos => &FOLDERID_Videos,
    };
    known(id)
}

fn execute(verb: &str, file: &Path, params: Option<&str>, dir: Option<&Path>, invoke_idlist: bool) -> Result<(), String> {
    if crate::dry::held(format!("{verb} {}", file.display())) {
        return Ok(());
    }
    let verb_w = wide_str(verb);
    let file_w = wide_str(&file.to_string_lossy());
    let params_w = params.map(wide_str);
    let dir_w = dir.map(|d| wide_str(&d.to_string_lossy()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | if invoke_idlist { SEE_MASK_INVOKEIDLIST } else { Default::default() },
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: params_w.as_ref().map(|p| PCWSTR(p.as_ptr())).unwrap_or(PCWSTR::null()),
        lpDirectory: dir_w.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        let code = (e.code().0 as u32) & 0xFFFF;
        match code {
            1155 => "No app is associated with this type of file.".to_string(),
            1223 => "Cancelled.".to_string(),
            2 | 3 => "The file no longer exists.".to_string(),
            5 => "Access denied.".to_string(),
            _ => e.message().to_string(),
        }
    })
}

/// Opens a file with its default app (or a folder in Explorer when asked).
pub fn open(path: &Path) -> Result<(), String> {
    execute("open", path, None, path.parent(), false)
}

pub fn open_with(path: &Path) -> Result<(), String> {
    execute("openas", path, None, path.parent(), true)
}

pub fn run_as_admin(path: &Path) -> Result<(), String> {
    execute("runas", path, None, path.parent(), false)
}

/// Shows the native Windows Properties dialog.
pub fn properties(path: &Path) -> Result<(), String> {
    if crate::dry::held(format!("properties {}", path.display())) {
        return Ok(());
    }
    let w = wide_str(&path.to_string_lossy());
    let ok = unsafe { SHObjectProperties(None::<HWND>, SHOP_FILEPATH, PCWSTR(w.as_ptr()), PCWSTR::null()) };
    if ok.as_bool() { Ok(()) } else { execute("properties", path, None, None, true) }
}

/// Opens Explorer with the item selected.
pub fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    if crate::dry::held(format!("reveal {}", path.display())) {
        return Ok(());
    }
    std::process::Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    WindowsTerminal,
    PowerShell,
    Cmd,
    Custom,
}

impl Terminal {
    pub fn from_index(i: i32) -> Terminal {
        match i {
            1 => Terminal::PowerShell,
            2 => Terminal::Cmd,
            3 => Terminal::Custom,
            _ => Terminal::WindowsTerminal,
        }
    }
}

/// Builds the program and arguments for opening a terminal in `dir`.
pub fn terminal_command(kind: Terminal, dir: &Path, custom: &str) -> (String, Vec<String>) {
    let d = dir.to_string_lossy().to_string();
    match kind {
        Terminal::WindowsTerminal => ("wt.exe".into(), vec!["-d".into(), d]),
        Terminal::PowerShell => {
            let pwsh = which("pwsh.exe").map(|_| "pwsh.exe").unwrap_or("powershell.exe");
            (pwsh.into(), vec!["-NoExit".into(), "-Command".into(), format!("Set-Location -LiteralPath '{}'", d.replace('\'', "''"))])
        }
        Terminal::Cmd => ("cmd.exe".into(), vec!["/K".into(), format!("cd /d \"{d}\"")]),
        Terminal::Custom => {
            let line = custom.replace("{path}", &format!("\"{d}\""));
            let mut parts = split_command_line(&line);
            if parts.is_empty() {
                return ("cmd.exe".into(), vec!["/K".into(), format!("cd /d \"{d}\"")]);
            }
            let program = parts.remove(0);
            (program, parts)
        }
    }
}

pub fn open_terminal(kind: Terminal, dir: &Path, custom: &str) -> Result<(), String> {
    if crate::dry::held(format!("terminal window {}", dir.display())) {
        return Ok(());
    }
    let (program, args) = terminal_command(kind, dir, custom);
    let mut cmd = std::process::Command::new(&program);
    cmd.args(&args).current_dir(dir);
    match cmd.spawn() {
        Ok(_) => Ok(()),
        Err(e) if kind == Terminal::WindowsTerminal && e.kind() == std::io::ErrorKind::NotFound => {
            // Windows Terminal not installed: fall back to PowerShell.
            open_terminal(Terminal::PowerShell, dir, custom)
        }
        Err(e) => Err(format!("Couldn't start {program}: {e}")),
    }
}

pub fn which(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|c| c.is_file()))
}

/// Splits a command line on spaces, honouring double quotes.
pub fn split_command_line(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// True when Windows apps are set to dark mode.
pub fn system_prefers_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key = wide_str(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide_str("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut size)) };
    r.is_ok() && data == 0
}

/// False when animations are switched off in Windows.
pub fn animations_on() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let mut on = windows::core::BOOL(1);
    let r = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    r.is_err() || on.as_bool()
}

/// True while a contrast theme is on in Windows.
pub fn high_contrast() -> bool {
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let size = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    let mut h = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    let r = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, Some(&mut h as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    r.is_ok() && h.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// The text size chosen in Windows: 1 is normal, up to 2.25.
pub fn text_scale() -> f32 {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key = wide_str(r"Software\Microsoft\Accessibility");
    let value = wide_str("TextScaleFactor");
    let mut data: u32 = 100;
    let mut size = std::mem::size_of::<u32>() as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut size)) };
    if r.is_ok() { data.clamp(100, 225) as f32 / 100.0 } else { 1.0 }
}

/// Usable area of the monitor under the mouse pointer (without the taskbar),
/// in logical pixels: x, y, width, height.
pub fn work_area() -> Option<(f32, f32, f32, f32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let k = dx.max(96) as f32 / 96.0;
        let r = info.rcWork;
        Some((r.left as f32 / k, r.top as f32 / k, (r.right - r.left) as f32 / k, (r.bottom - r.top) as f32 / k))
    }
}

/// Is the left mouse button held down? (None: the system can't tell.)
pub fn left_button_down() -> Option<bool> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    Some(unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0 })
}

/// Gives the calling thread background CPU and disk priority.
pub fn background_thread() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

/// Current state of Ctrl and Shift (for drag-and-drop decisions).
pub fn modifier_keys() -> (bool, bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT};
    unsafe { ((GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0, (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        assert_eq!(split_command_line(r#"wezterm start --cwd "C:\My Dir""#), vec!["wezterm", "start", "--cwd", r"C:\My Dir"]);
        let (p, a) = terminal_command(Terminal::Cmd, Path::new(r"C:\x y"), "");
        assert_eq!(p, "cmd.exe");
        assert_eq!(a[1], r#"cd /d "C:\x y""#);
        let (p, a) = terminal_command(Terminal::Custom, Path::new(r"C:\x"), "alacritty --working-directory {path}");
        assert_eq!(p, "alacritty");
        assert_eq!(a, vec!["--working-directory", r"C:\x"]);
    }

    #[test]
    fn drives_and_known_folders() {
        let drives = list_drives();
        assert!(drives.iter().any(|d| d.kind == DriveKind::Fixed && d.total > 0));
        assert!(known_folder(KnownFolder::Home).is_some_and(|p| p.is_dir()));
    }
}


/// Runs `exe args` as administrator (Windows asks the user with UAC) and
/// waits for it. Returns its exit code; Err("cancelled") when the user said No.
pub fn run_elevated_and_wait(exe: &Path, args: &str) -> Result<u32, String> {
    if crate::dry::held("elevated") {
        return Err("held".into());
    }
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    let verb = wide_str("runas");
    let file = wide_str(&exe.to_string_lossy());
    let params = wide_str(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: 0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return Err(if e.code().0 as u32 == 0x8007_04C7 { "cancelled".into() } else { e.message().to_string() });
        }
        if info.hProcess.is_invalid() {
            return Err("The helper didn't start.".into());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = windows::Win32::Foundation::CloseHandle(info.hProcess);
        Ok(code)
    }
}
