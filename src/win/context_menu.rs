//! The native Windows (Explorer) context menu, shown on request as
//! "More options". This keeps third-party shell verbs available — 7-Zip,
//! Git, antivirus scans, "Share", editors' "Open with Code", and so on.
//!
//! Submenus that fill themselves in lazily ("Send to", "Open with", "New")
//! and owner-drawn items need the menu messages forwarded to the shell
//! through IContextMenu2/3. While the menu is open, Cairn's window is
//! subclassed and those messages are passed on.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use windows::core::Interface;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, IContextMenu2, IContextMenu3, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_MENUSELECT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists, SHParseDisplayName, BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, GetCursorPos, SetForegroundWindow, TrackPopupMenuEx, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON};
use windows::core::{PCSTR, PCWSTR};

const CMIC_MASK_UNICODE: u32 = 0x0000_4000;
const CMIC_MASK_PTINVOKE: u32 = 0x2000_0000;
const CMF_EXTENDEDVERBS: u32 = 0x0000_0100;

thread_local! {
    /// The shell menu being shown, for the subclass procedure.
    static ACTIVE: RefCell<Option<(Option<IContextMenu3>, Option<IContextMenu2>)>> = const { RefCell::new(None) };
}

const SUBCLASS_ID: usize = 0xCA1A;

unsafe extern "system" fn menu_subclass(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR | WM_MENUSELECT) {
        let handled = ACTIVE.with(|a| {
            let a = a.borrow();
            let (cm3, cm2) = a.as_ref()?;
            if let Some(cm3) = cm3 {
                let mut result = LRESULT(0);
                if unsafe { cm3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) }.is_ok() {
                    return Some(result);
                }
            }
            if let Some(cm2) = cm2 {
                if unsafe { cm2.HandleMenuMsg(msg, wparam, lparam) }.is_ok() {
                    return Some(LRESULT(if msg == WM_INITMENUPOPUP { 0 } else { 1 }));
                }
            }
            None
        });
        if let Some(r) = handled {
            // WM_MENUSELECT is informational: let the window see it too.
            if msg != WM_MENUSELECT {
                return r;
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

struct Pidls(Vec<*mut ITEMIDLIST>);

impl Drop for Pidls {
    fn drop(&mut self) {
        for p in &self.0 {
            unsafe { ILFree(Some(*p as *const _)) };
        }
    }
}

/// Shows the Explorer context menu for `paths` at the mouse position and
/// runs the chosen command. `extended` adds the Shift+right-click verbs.
/// Returns Ok(true) if a command was invoked.
pub fn show(owner: isize, paths: &[PathBuf], extended: bool) -> Result<bool, String> {
    if crate::dry::held("Windows menu") {
        return Ok(false);
    }
    if paths.is_empty() {
        return Ok(false);
    }
    let hwnd = HWND(owner as *mut _);
    unsafe {
        let mut pidls = Pidls(Vec::new());
        for p in paths {
            let w = crate::fs::paths::wide_str(&p.to_string_lossy());
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).map_err(|e| format!("Windows couldn't open \"{}\": {}", p.display(), e.message()))?;
            pidls.0.push(pidl);
        }
        let consts: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|p| *p as *const _).collect();
        let items: IShellItemArray = SHCreateShellItemArrayFromIDLists(&consts).map_err(|e| e.message().to_string())?;
        let menu_handler: IContextMenu = items.BindToHandler(None, &BHID_SFUIObject).map_err(|e| e.message().to_string())?;
        let hmenu = CreatePopupMenu().map_err(|e| e.message().to_string())?;
        let flags = CMF_NORMAL | if extended { CMF_EXTENDEDVERBS } else { 0 };
        let hr = menu_handler.QueryContextMenu(hmenu, 0, 1, 0x7FFF, flags);
        if hr.is_err() {
            let _ = DestroyMenu(hmenu);
            return Err(hr.message().to_string());
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        ACTIVE.with(|a| *a.borrow_mut() = Some((menu_handler.cast::<IContextMenu3>().ok(), menu_handler.cast::<IContextMenu2>().ok())));
        let subclassed = SetWindowSubclass(hwnd, Some(menu_subclass), SUBCLASS_ID, 0).as_bool();
        let cmd = TrackPopupMenuEx(hmenu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, hwnd, None).0;
        if subclassed {
            let _ = RemoveWindowSubclass(hwnd, Some(menu_subclass), SUBCLASS_ID);
        }
        ACTIVE.with(|a| *a.borrow_mut() = None);
        let result = if cmd > 0 {
            let dir = paths[0].parent().map(Path::to_path_buf).unwrap_or_default();
            let dir_w = crate::fs::paths::wide_str(&dir.to_string_lossy());
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                hwnd,
                // MAKEINTRESOURCE(cmd - idcmdfirst)
                lpVerb: PCSTR((cmd as usize - 1) as *const u8),
                lpVerbW: PCWSTR((cmd as usize - 1) as *const u16),
                lpDirectoryW: PCWSTR(dir_w.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: pt,
                ..Default::default()
            };
            menu_handler.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO).map(|_| true).map_err(|e| e.message().to_string())
        } else {
            Ok(false)
        };
        let _ = DestroyMenu(hmenu);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount;

    /// Builds (but doesn't show) the Explorer menu for a temp file.
    #[test]
    fn shell_builds_a_menu_for_a_file() {
        crate::platform::thumbs::com_init(true);
        let f = std::env::temp_dir().join(format!("cairn-ctx-{}.txt", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        unsafe {
            let w = crate::fs::paths::wide_str(&f.to_string_lossy());
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).unwrap();
            let pidls = Pidls(vec![pidl]);
            let consts: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|p| *p as *const _).collect();
            let items: IShellItemArray = SHCreateShellItemArrayFromIDLists(&consts).unwrap();
            let cm: IContextMenu = items.BindToHandler(None, &BHID_SFUIObject).unwrap();
            let hmenu = CreatePopupMenu().unwrap();
            assert!(cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL).is_ok());
            let n = GetMenuItemCount(Some(hmenu));
            // The handler supports the messages that fill lazy submenus.
            assert!(cm.cast::<IContextMenu2>().is_ok() || cm.cast::<IContextMenu3>().is_ok());
            let _ = DestroyMenu(hmenu);
            assert!(n > 3, "expected a populated menu, got {n} items");
        }
        std::fs::remove_file(&f).unwrap();
    }
}
