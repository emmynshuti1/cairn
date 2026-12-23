//! Dragging files from Cairn into other programs (Explorer, mail, chat,
//! editors). Cairn's own drag and drop happens inside its window; when the
//! pointer leaves the window with files in hand, the drag is handed to OLE
//! with the shell's own data object, so targets get exactly what Explorer
//! would give them (file list, shell IDs, file contents where supported).

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName, BHID_DataObject};
use windows::core::PCWSTR;

/// What the drop target did with the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    Cancelled,
    Copied,
    Moved,
    Linked,
}

/// Builds the shell data object for `paths`.
pub fn data_object(paths: &[PathBuf]) -> Result<IDataObject, String> {
    unsafe {
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
        let result = (|| {
            for p in paths {
                let w = crate::fs::paths::wide_str(&p.to_string_lossy());
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).map_err(|e| format!("\"{}\": {}", p.display(), e.message()))?;
                pidls.push(pidl);
            }
            let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
            let items: IShellItemArray = SHCreateShellItemArrayFromIDLists(&consts).map_err(|e| e.message().to_string())?;
            items.BindToHandler::<_, IDataObject>(None, &BHID_DataObject).map_err(|e| e.message().to_string())
        })();
        for p in pidls {
            ILFree(Some(p as *const _));
        }
        result
    }
}

/// Runs a modal OLE drag of `paths` (blocks until the user drops or
/// cancels). Must be called on the UI thread, where OLE is initialised.
pub fn pointer_left_window() -> bool {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    let hwnd = super::clipboard::owner_window();
    let (mut pt, mut rc) = (POINT::default(), RECT::default());
    hwnd != 0
        && unsafe { GetCursorPos(&mut pt).is_ok() && GetWindowRect(windows::Win32::Foundation::HWND(hwnd as *mut _), &mut rc).is_ok() }
        && (pt.x < rc.left || pt.x >= rc.right || pt.y < rc.top || pt.y >= rc.bottom)
}

pub fn drag_out(owner: isize, paths: &[PathBuf]) -> Result<DragOutcome, String> {
    if crate::dry::held("drag out") {
        return Err("held".into());
    }
    if paths.is_empty() {
        return Ok(DragOutcome::Cancelled);
    }
    let data = data_object(paths)?;
    let effect = unsafe { SHDoDragDrop(Some(HWND(owner as *mut _)), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK) };
    match effect {
        Ok(e) => Ok(outcome(e)),
        Err(e) if e.code().0 == 0x0004_0101 => Ok(DragOutcome::Cancelled), // DRAGDROP_S_CANCEL
        Err(e) => Err(e.message().to_string()),
    }
}

fn outcome(e: DROPEFFECT) -> DragOutcome {
    if e.0 & DROPEFFECT_MOVE.0 != 0 {
        DragOutcome::Moved
    } else if e.0 & DROPEFFECT_COPY.0 != 0 {
        DragOutcome::Copied
    } else if e.0 & DROPEFFECT_LINK.0 != 0 {
        DragOutcome::Linked
    } else {
        DragOutcome::Cancelled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{FORMATETC, DVASPECT_CONTENT, TYMED_HGLOBAL};

    /// The shell data object for a file offers CF_HDROP, like Explorer's.
    #[test]
    fn data_object_offers_file_drop() {
        crate::platform::thumbs::com_init(true);
        let f = std::env::temp_dir().join(format!("cairn-drag-{}.txt", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        let obj = data_object(&[f.clone()]).expect("data object");
        let fmt = FORMATETC { cfFormat: 15 /* CF_HDROP */, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        assert!(unsafe { obj.QueryGetData(&fmt) }.is_ok());
        std::fs::remove_file(&f).unwrap();
        assert_eq!(outcome(DROPEFFECT_MOVE), DragOutcome::Moved);
        assert_eq!(outcome(DROPEFFECT(0)), DragOutcome::Cancelled);
    }
}
