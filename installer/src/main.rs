//! Cairn Setup — a per-user installer written in Rust.
//!
//! Installs into %LOCALAPPDATA%\Programs\Cairn (no administrator rights),
//! adds a Start menu shortcut, an "Apps & features" entry and, optionally,
//! "Open in Cairn" on folders. The uninstaller removes exactly what was
//! installed and keeps the user's settings in %APPDATA%\Cairn.
//!
//! Command line (options may also be written --option or -option):
//!   cairn-setup.exe                 interactive install
//!   cairn-setup.exe /silent         install without questions
//!   cairn-setup.exe /dir=<path>     install somewhere else
//!   cairn-setup.exe /no-context-menu
//!   cairn-setup.exe /dry-run        list what would happen, change nothing
//!   cairn-setup.exe /log=<file>     write the steps taken (or planned) to a file
//!   uninstall.exe /uninstall        remove Cairn (used by Apps & features)

#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::{RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ};
use windows::Win32::UI::Shell::{IShellLinkW, SHChangeNotify, ShellLink, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDNO, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MB_YESNOCANCEL};
use windows::core::{Interface, PCWSTR};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// cairn.exe, deflate-compressed by build.rs.
const APP_EXE_PACKED: &[u8] = include_bytes!(env!("CAIRN_PAYLOAD_EXE"));
const APP_EXE_SIZE: &str = env!("CAIRN_PAYLOAD_EXE_SIZE");

fn app_exe() -> Result<Vec<u8>, String> {
    let size: usize = APP_EXE_SIZE.parse().unwrap_or(0);
    let data = miniz_oxide::inflate::decompress_to_vec_with_limit(APP_EXE_PACKED, size.max(1)).map_err(|_| "The installer is damaged (payload doesn't decompress).".to_string())?;
    if data.len() != size {
        return Err("The installer is damaged (payload size mismatch).".into());
    }
    Ok(data)
}
const README: &[u8] = include_bytes!(env!("CAIRN_PAYLOAD_README_MD"));
const LICENSES: &[u8] = include_bytes!(env!("CAIRN_PAYLOAD_LICENSES_MD"));
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Cairn";
const DIR_MENU_KEY: &str = r"Software\Classes\Directory\shell\Cairn";
const BG_MENU_KEY: &str = r"Software\Classes\Directory\Background\shell\Cairn";
const DRIVE_MENU_KEY: &str = r"Software\Classes\Drive\shell\Cairn";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Options {
    silent: bool,
    dry_run: bool,
    context_menu: bool,
    dir: PathBuf,
}

/// Records actions; in dry-run mode nothing is executed.
struct Plan {
    dry_run: bool,
    log: Vec<String>,
}

impl Plan {
    fn step(&mut self, what: String, f: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.log.push(what.clone());
        if self.dry_run {
            return Ok(());
        }
        f().map_err(|e| format!("{what}: {e}"))
    }
}

fn message(text: &str, title: &str, flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) -> i32 {
    let t = wide(text);
    let c = wide(title);
    unsafe { MessageBoxW(None::<HWND>, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), flags).0 }
}

fn default_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Cairn")).join("Programs").join("Cairn")
}

fn start_menu_link() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join(r"Microsoft\Windows\Start Menu\Programs\Cairn.lnk")
}

fn set_string(root: HKEY, key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    unsafe {
        let mut hk = HKEY::default();
        let k = wide(key);
        RegCreateKeyExW(root, PCWSTR(k.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut hk, None).ok().map_err(|e| e.message().to_string())?;
        let n = name.map(wide);
        let v = wide(value);
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let r = RegSetValueExW(hk, n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()), None, REG_SZ, Some(bytes));
        let _ = windows::Win32::System::Registry::RegCloseKey(hk);
        r.ok().map_err(|e| e.message().to_string())
    }
}

fn set_dword(root: HKEY, key: &str, name: &str, value: u32) -> Result<(), String> {
    unsafe {
        let mut hk = HKEY::default();
        let k = wide(key);
        RegCreateKeyExW(root, PCWSTR(k.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut hk, None).ok().map_err(|e| e.message().to_string())?;
        let n = wide(name);
        let r = RegSetValueExW(hk, PCWSTR(n.as_ptr()), None, REG_DWORD, Some(&value.to_le_bytes()));
        let _ = windows::Win32::System::Registry::RegCloseKey(hk);
        r.ok().map_err(|e| e.message().to_string())
    }
}

fn delete_tree(key: &str) {
    let k = wide(key);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()));
    }
}

/// The shortcut key that opens Cairn: Ctrl+Alt+E (value: modifiers << 8 | key).
const DEFAULT_HOTKEY: u16 = (2 | 4) << 8 | b'E' as u16;

/// The key of an existing Cairn shortcut, so an update keeps the user's choice.
fn existing_hotkey(link: &Path) -> Option<u16> {
    if !link.is_file() {
        return None;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = sl.cast().ok()?;
        let l = wide(&link.to_string_lossy());
        pf.Load(PCWSTR(l.as_ptr()), windows::Win32::System::Com::STGM_READ).ok()?;
        sl.GetHotkey().ok()
    }
}

fn create_shortcut(link: &Path, target: &Path, workdir: &Path, hotkey: u16) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message().to_string())?;
        let t = wide(&target.to_string_lossy());
        let w = wide(&workdir.to_string_lossy());
        let d = wide("Cairn — fast, safe file manager");
        sl.SetPath(PCWSTR(t.as_ptr())).map_err(|e| e.message().to_string())?;
        sl.SetWorkingDirectory(PCWSTR(w.as_ptr())).map_err(|e| e.message().to_string())?;
        sl.SetDescription(PCWSTR(d.as_ptr())).map_err(|e| e.message().to_string())?;
        sl.SetIconLocation(PCWSTR(t.as_ptr()), 0).map_err(|e| e.message().to_string())?;
        sl.SetHotkey(hotkey).map_err(|e| e.message().to_string())?;
        let pf: IPersistFile = sl.cast().map_err(|e| e.message().to_string())?;
        let l = wide(&link.to_string_lossy());
        pf.Save(PCWSTR(l.as_ptr()), true).map_err(|e| e.message().to_string())
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match std::fs::write(path, bytes) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(32) => Err("Cairn is running. Close it and run Setup again.".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn install(opts: &Options) -> Result<Plan, String> {
    let mut plan = Plan { dry_run: opts.dry_run, log: Vec::new() };
    let dir = &opts.dir;
    let exe = dir.join("cairn.exe");
    let uninstaller = dir.join("uninstall.exe");
    plan.step(format!("Create folder {}", dir.display()), || std::fs::create_dir_all(dir).map_err(|e| e.to_string()))?;
    let exe_size: usize = APP_EXE_SIZE.parse().unwrap_or(0);
    plan.step(format!("Write {} ({} KB)", exe.display(), exe_size / 1024), || write_file(&exe, &app_exe()?))?;
    plan.step(format!("Write {}", dir.join("README.md").display()), || write_file(&dir.join("README.md"), README))?;
    plan.step(format!("Write {}", dir.join("LICENSES.md").display()), || write_file(&dir.join("LICENSES.md"), LICENSES))?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    plan.step(format!("Copy the uninstaller to {}", uninstaller.display()), || {
        if me != uninstaller { std::fs::copy(&me, &uninstaller).map(|_| ()).map_err(|e| e.to_string()) } else { Ok(()) }
    })?;
    let link = start_menu_link();
    let hotkey = existing_hotkey(&link).filter(|k| *k != 0).unwrap_or(DEFAULT_HOTKEY);
    plan.step(format!("Create Start menu shortcut {} (opens with Ctrl+Alt+E unless you chose another key)", link.display()), || create_shortcut(&link, &exe, dir, hotkey))?;
    let exe_s = exe.to_string_lossy().to_string();
    let un_s = format!("\"{}\" /uninstall", uninstaller.display());
    let size_kb = ((exe_size + README.len() + LICENSES.len()) / 1024) as u32 + 1;
    plan.step(format!("Register in Apps & features (HKCU\\{UNINSTALL_KEY})"), || {
        set_string(HKEY_CURRENT_USER, UNINSTALL_KEY, Some("DisplayName"), "Cairn")?;
        set_string(HKEY_CURRENT_USER, UNINSTALL_KEY, Some("DisplayVersion"), VERSION)?;
        set_string(HKEY_CURRENT_USER, UNINSTALL_KEY, Some("Publisher"), "Cairn")?;
        set_string(HKEY_CURRENT_USER, UNINSTALL_KEY, Some("DisplayIcon"), &exe_s)?;
        set_string(HKEY_CURRENT_USER, UNINSTALL_KEY, Some("InstallLocation"), &dir.to_string_lossy())?;
        set_string(HKEY_CURRENT_USER, UNINSTALL_KEY, Some("UninstallString"), &un_s)?;
        set_dword(HKEY_CURRENT_USER, UNINSTALL_KEY, "EstimatedSize", size_kb)?;
        set_dword(HKEY_CURRENT_USER, UNINSTALL_KEY, "NoModify", 1)?;
        set_dword(HKEY_CURRENT_USER, UNINSTALL_KEY, "NoRepair", 1)
    })?;
    if opts.context_menu {
        plan.step("Add \"Open in Cairn\" to folder, drive and folder-background menus".into(), || {
            for (key, arg) in [(DIR_MENU_KEY, "%1"), (DRIVE_MENU_KEY, "%1"), (BG_MENU_KEY, "%V")] {
                set_string(HKEY_CURRENT_USER, key, None, "Open in Cairn")?;
                set_string(HKEY_CURRENT_USER, key, Some("Icon"), &exe_s)?;
                set_string(HKEY_CURRENT_USER, &format!("{key}\\command"), None, &format!("\"{exe_s}\" \"{arg}\""))?;
            }
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
            Ok(())
        })?;
    }
    Ok(plan)
}

const WIN_E_KEY: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

/// What Win+E runs for this user, if something replaced File Explorer.
fn win_e_command() -> Option<String> {
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let key = wide(&format!(r"{WIN_E_KEY}\shell\opennewwindow\command"));
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) };
    r.is_ok().then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
}

/// The folder Cairn was installed into, as recorded in Apps & features.
fn registered_install_dir() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let key = wide(UNINSTALL_KEY);
    let name = wide("InstallLocation");
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) };
    if r.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let s = String::from_utf16_lossy(&buf[..len]);
    if s.is_empty() { None } else { Some(PathBuf::from(s)) }
}

fn uninstall(dry_run: bool) -> Result<Plan, String> {
    let mut plan = Plan { dry_run, log: Vec::new() };
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    // Only ever remove the registered installation, and only if it looks like
    // one (both cairn.exe and uninstall.exe present) — never the folder this
    // program happens to run from.
    let dir = registered_install_dir().unwrap_or_else(default_dir);
    if !(dir.join("cairn.exe").is_file() && dir.join("uninstall.exe").is_file()) {
        return Err(format!("No Cairn installation was found in {}.", dir.display()));
    }
    let link = start_menu_link();
    plan.step(format!("Remove Start menu shortcut {}", link.display()), || {
        let _ = std::fs::remove_file(&link);
        Ok(())
    })?;
    plan.step("Remove \"Open in Cairn\" menu entries".into(), || {
        for k in [DIR_MENU_KEY, BG_MENU_KEY, DRIVE_MENU_KEY] {
            delete_tree(k);
        }
        // Win+E goes back to File Explorer if Cairn had taken it.
        if win_e_command().is_some_and(|c| c.to_ascii_lowercase().contains("cairn.exe")) {
            delete_tree(WIN_E_KEY);
        }
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        Ok(())
    })?;
    plan.step("Remove the Apps & features entry".into(), || {
        delete_tree(UNINSTALL_KEY);
        Ok(())
    })?;
    for f in ["cairn.exe", "README.md", "LICENSES.md"] {
        let p = dir.join(f);
        plan.step(format!("Delete {}", p.display()), || match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) if e.raw_os_error() == Some(32) || e.raw_os_error() == Some(5) => Err("Cairn is running. Close it and try again.".into()),
            Err(e) => Err(e.to_string()),
        })?;
    }
    let d = dir.clone();
    let running_from_install = me.parent().is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&d.to_string_lossy()));
    if running_from_install {
        // The running uninstaller can't delete itself: a short-lived cmd.exe
        // removes it (and the folder, only if empty) after this process exits.
        plan.step(format!("Remove {} and the (empty) folder after exit", d.join("uninstall.exe").display()), || {
            use std::os::windows::process::CommandExt;
            let script = format!("ping -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"", d.join("uninstall.exe").display(), d.display());
            std::process::Command::new("cmd.exe").args(["/D", "/C", &script]).creation_flags(0x0800_0000).spawn().map(|_| ()).map_err(|e| e.to_string())
        })?;
    } else {
        plan.step(format!("Delete {} and the (empty) folder", d.join("uninstall.exe").display()), || {
            std::fs::remove_file(d.join("uninstall.exe")).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(&d); // only succeeds if empty
            Ok(())
        })?;
    }
    plan.log.push("Your settings in %APPDATA%\\Cairn were kept.".into());
    Ok(plan)
}

/// Writes the plan to `/log=<file>` (and to stdout when there is one).
fn report(args: &[String], plan: &Plan, outcome: &str) {
    let mut text = String::new();
    if plan.dry_run {
        text.push_str("Dry run - nothing was changed. Planned steps:\n");
    }
    for l in &plan.log {
        text.push_str("  ");
        text.push_str(l);
        text.push('\n');
    }
    text.push_str(outcome);
    text.push('\n');
    if let Some(path) = args.iter().find_map(|a| a.strip_prefix("/log=")) {
        let _ = std::fs::write(path, &text);
    }
    println!("{text}");
}

/// Accepts `/flag`, `--flag` and `-flag` (some shells rewrite `/flag` into a
/// path, so the dashed forms must work too). Returns the args normalised to
/// the `/flag[=value]` form.
fn normalise_args(raw: Vec<String>) -> Vec<String> {
    raw.into_iter()
        .map(|a| {
            if let Some(rest) = a.strip_prefix("--").or_else(|| a.strip_prefix('-')) {
                format!("/{rest}")
            } else {
                a
            }
        })
        .collect()
}

/// Rejects anything we don't understand instead of guessing: a typo in
/// `/dry-run` must never turn into a real installation.
fn check_args(args: &[String]) -> Result<(), String> {
    const FLAGS: [&str; 5] = ["/silent", "/dry-run", "/no-context-menu", "/uninstall", "/help"];
    for a in args {
        let known = FLAGS.iter().any(|f| a.eq_ignore_ascii_case(f)) || a.starts_with("/dir=") || a.starts_with("/log=");
        if !known {
            return Err(format!("Unknown option \"{a}\".\n\nOptions: /silent  /dry-run  /dir=<folder>  /no-context-menu  /log=<file>  /uninstall"));
        }
    }
    Ok(())
}

fn main() {
    let args = normalise_args(std::env::args().skip(1).collect());
    let has = |f: &str| args.iter().any(|a| a.eq_ignore_ascii_case(f));
    let dry_run = has("/dry-run");
    let silent = has("/silent") || dry_run;
    if let Err(e) = check_args(&args) {
        if let Some(path) = args.iter().find_map(|a| a.strip_prefix("/log=")) {
            let _ = std::fs::write(path, &e);
        }
        if !silent {
            message(&e, "Cairn Setup", MB_OK | MB_ICONERROR);
        }
        std::process::exit(2);
    }

    if has("/uninstall") {
        if !silent && message("Remove Cairn from this computer?\n\nYour settings, workspaces and history in %APPDATA%\\Cairn are kept.", "Uninstall Cairn", MB_YESNO | MB_ICONQUESTION) != IDYES.0 {
            return;
        }
        match uninstall(dry_run) {
            Ok(plan) => {
                report(&args, &plan, "Uninstall: OK");
                if !silent {
                    message("Cairn has been removed.", "Uninstall Cairn", MB_OK | MB_ICONINFORMATION);
                }
            }
            Err(e) => {
                report(&args, &Plan { dry_run, log: vec![] }, &format!("Uninstall failed: {e}"));
                if silent {
                    std::process::exit(1);
                }
                message(&e, "Uninstall Cairn", MB_OK | MB_ICONERROR);
            }
        }
        return;
    }

    let dir = args.iter().find_map(|a| a.strip_prefix("/dir=")).map(PathBuf::from).unwrap_or_else(default_dir);
    let mut context_menu = !has("/no-context-menu");
    if !silent {
        let text = format!(
            "Install Cairn {VERSION} for your user account?\n\nLocation: {}\nNo administrator rights are needed.\n\nAlso add \"Open in Cairn\" to the right-click menu of folders?\n\nYes = install with the menu entry\nNo = install without it\nCancel = don't install",
            dir.display()
        );
        let r = message(&text, "Cairn Setup", MB_YESNOCANCEL | MB_ICONQUESTION);
        if r == IDYES.0 {
            context_menu = true;
        } else if r == IDNO.0 {
            context_menu = false;
        } else {
            // Cancel, Esc, closing the box, or the dialog failing to show (0):
            // never install without an explicit answer.
            return;
        }
    }
    let opts = Options { silent, dry_run, context_menu, dir };
    match install(&opts) {
        Ok(plan) => {
            report(&args, &plan, "Install: OK");
            if !opts.silent {
                let r = message("Cairn is installed. Find it in the Start menu, or press Ctrl+Alt+E anywhere.\n\nStart Cairn now?", "Cairn Setup", MB_YESNO | MB_ICONINFORMATION);
                if r == IDYES.0 {
                    let _ = std::process::Command::new(opts.dir.join("cairn.exe")).spawn();
                }
            }
        }
        Err(e) => {
            report(&args, &Plan { dry_run: opts.dry_run, log: vec![] }, &format!("Install failed: {e}"));
            if opts.silent {
                std::process::exit(1);
            }
            message(&format!("Setup couldn't finish:\n\n{e}"), "Cairn Setup", MB_OK | MB_ICONERROR);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn dashed_and_slashed_flags_are_equivalent() {
        assert_eq!(normalise_args(v(&["--dry-run", "-silent", "/uninstall", "--dir=C:\\x"])), v(&["/dry-run", "/silent", "/uninstall", "/dir=C:\\x"]));
    }

    #[test]
    fn payload_decompresses() {
        let exe = app_exe().expect("payload");
        assert_eq!(&exe[..2], b"MZ", "payload is a Windows executable");
    }

    #[test]
    fn unknown_options_are_rejected() {
        assert!(check_args(&v(&["/dry-run", "/dir=C:\\x", "/log=C:\\l.txt"])).is_ok());
        // What Git Bash makes of "/dry-run": must not be ignored.
        assert!(check_args(&v(&["C:/Program Files/Git/dry-run"])).is_err());
        assert!(check_args(&v(&["/dryrun"])).is_err());
    }
}
