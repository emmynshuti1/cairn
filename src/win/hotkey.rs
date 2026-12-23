//! Opening Cairn from anywhere, without a background process:
//!
//! * a shortcut key stored in Cairn's Start menu shortcut, which Windows
//!   itself watches for (so it works while Cairn is closed);
//! * optionally Win+E, through the per-user "open new window" command that
//!   Windows runs for that key.
//!
//! Also the single-instance hand-over: a second start passes its folder to
//! the window that is already open.

use std::path::{Path, PathBuf};

use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

use crate::fs::paths::wide_str;

pub const SUPPORTED: bool = true;

const CTRL: u8 = 2;
const SHIFT: u8 = 1;
const ALT: u8 = 4;

/// Explorer's "open new window" action, which Win+E triggers.
const WIN_E_KEY: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";
const WIN_E_COMMAND: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";

/// "Ctrl+Alt+E" → the value stored in a shortcut file (modifiers << 8 | key).
pub fn parse_chord(chord: &str) -> Result<u16, String> {
    let mut mods = 0u8;
    let mut key = None;
    for part in chord.split('+') {
        match part {
            "Ctrl" => mods |= CTRL,
            "Alt" => mods |= ALT,
            "Shift" => mods |= SHIFT,
            k => key = Some(k),
        }
    }
    let key = key.unwrap_or("");
    let vk = match key.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => c.to_ascii_uppercase(),
        _ => match key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
            Some(n @ 1..=12) => 0x70 + n - 1,
            _ => return Err("Use a letter, a digit or F1–F12 for this shortcut.".into()),
        },
    };
    if mods.count_ones() < 2 {
        return Err("Use two of Ctrl, Alt and Shift, for example Ctrl+Alt+E.".into());
    }
    Ok((mods as u16) << 8 | vk as u16)
}

pub fn format_chord(v: u16) -> Option<String> {
    let (mods, vk) = ((v >> 8) as u8, v as u8);
    if vk == 0 {
        return None;
    }
    let mut s = String::new();
    for (bit, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] {
        if mods & bit != 0 {
            s.push_str(name);
        }
    }
    match vk {
        0x70..=0x7B => s.push_str(&format!("F{}", vk - 0x6F)),
        _ => s.push(vk as char),
    }
    Some(s)
}

/// Cairn's shortcut in the Start menu (created by the installer).
pub fn start_menu_link() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join(r"Microsoft\Windows\Start Menu\Programs\Cairn.lnk")
}

fn load_link(path: &Path) -> Result<(IShellLinkW, IPersistFile), String> {
    super::thumbs::com_init(true);
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message().to_string())?;
        let file: IPersistFile = link.cast().map_err(|e| e.message().to_string())?;
        if path.is_file() {
            let w = wide_str(&path.to_string_lossy());
            file.Load(PCWSTR(w.as_ptr()), STGM_READ).map_err(|e| e.message().to_string())?;
        }
        Ok((link, file))
    }
}

fn read_hotkey(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let (link, _) = load_link(path).ok()?;
    format_chord(unsafe { link.GetHotkey() }.ok()?)
}

fn write_hotkey(path: &Path, chord: &str) -> Result<(), String> {
    let value = if chord.is_empty() { 0 } else { parse_chord(chord)? };
    let is_new = !path.is_file();
    let (link, file) = load_link(path)?;
    let err = |e: windows::core::Error| e.message().to_string();
    unsafe {
        if is_new {
            // Portable copy: create the shortcut that carries the key.
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let t = wide_str(&exe.to_string_lossy());
            link.SetPath(PCWSTR(t.as_ptr())).map_err(err)?;
            link.SetIconLocation(PCWSTR(t.as_ptr()), 0).map_err(err)?;
        }
        link.SetHotkey(value).map_err(err)?;
        let w = wide_str(&path.to_string_lossy());
        file.Save(PCWSTR(w.as_ptr()), true).map_err(err)
    }
}

/// The shortcut that opens Cairn now, if any.
pub fn current() -> Option<String> {
    read_hotkey(&start_menu_link())
}

/// Sets ("Ctrl+Alt+E") or clears ("") it.
pub fn set(chord: &str) -> Result<(), String> {
    if crate::dry::held(format!("hotkey {chord}")) {
        return Ok(());
    }
    write_hotkey(&start_menu_link(), chord)
}

fn reg_string(key: &str, name: Option<&str>) -> Option<String> {
    let (k, n) = (wide_str(key), name.map(wide_str));
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) };
    r.is_ok().then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
}

fn set_reg_string(key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let (k, n, v) = (wide_str(key), name.map(wide_str), wide_str(value));
    unsafe {
        let mut hk = HKEY::default();
        RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut hk, None).ok().map_err(|e| e.message().to_string())?;
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let r = RegSetValueExW(hk, n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(hk);
        r.ok().map_err(|e| e.message().to_string())
    }
}

/// True when Win+E opens Cairn.
pub fn win_e_taken() -> bool {
    reg_string(WIN_E_COMMAND, None).is_some_and(|c| c.to_ascii_lowercase().contains("cairn.exe"))
}

pub fn take_win_e(on: bool) -> Result<(), String> {
    if crate::dry::held(format!("Win+E {on}")) {
        return Ok(());
    }
    if on {
        if let Some(other) = reg_string(WIN_E_COMMAND, None).filter(|c| !c.is_empty() && !c.to_ascii_lowercase().contains("cairn.exe")) {
            return Err(format!("another program already uses it ({other})."));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // An empty DelegateExecute makes Windows run the command line.
        set_reg_string(WIN_E_COMMAND, Some("DelegateExecute"), "")?;
        set_reg_string(WIN_E_COMMAND, None, &format!("\"{}\"", exe.display()))
    } else if win_e_taken() {
        let k = wide_str(WIN_E_KEY);
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr())) }.ok().map_err(|e| e.message().to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_round_trip() {
        for c in ["Ctrl+Alt+E", "Ctrl+Shift+7", "Alt+Shift+F5", "Ctrl+Alt+Shift+C"] {
            assert_eq!(format_chord(parse_chord(c).unwrap()).as_deref(), Some(c));
        }
        assert!(parse_chord("Ctrl+E").is_err(), "would take a common shortcut from every program");
        assert!(parse_chord("Ctrl+Alt+Left").is_err());
        assert_eq!(format_chord(0), None);
    }

    /// Writes the key into a shortcut file in the temp folder, not the real one.
    #[test]
    fn stored_in_a_shortcut_file() {
        let p = std::env::temp_dir().join(format!("cairn-hotkey-{}.lnk", std::process::id()));
        write_hotkey(&p, "Ctrl+Alt+E").unwrap();
        assert_eq!(read_hotkey(&p).as_deref(), Some("Ctrl+Alt+E"));
        write_hotkey(&p, "").unwrap();
        assert_eq!(read_hotkey(&p), None);
        std::fs::remove_file(&p).unwrap();
    }
}
