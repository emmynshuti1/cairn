//! Controlled folder access, the ransomware protection of Windows Security.
//!
//! When it is on, Windows lets only apps it trusts change Documents,
//! Pictures, Videos, Music and other protected folders. To every other app
//! it answers "file not found" when something is created and "access denied"
//! when something is renamed or deleted, which says nothing about the cause.

use std::path::Path;

use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
use windows::core::PCWSTR;

use crate::fs::paths;

const BLOCK: u32 = 1;
const FILE_NOT_FOUND: i32 = 2;

fn mode(key: &str) -> Option<u32> {
    let (key, value) = (paths::wide_str(key), paths::wide_str("EnableControlledFolderAccess"));
    let mut data = 0u32;
    let mut size = 4u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut size)) };
    r.is_ok().then_some(data)
}

/// Whether Windows blocks untrusted apps from protected folders on this PC.
pub fn is_on() -> bool {
    // An organisation's policy comes before the user's own setting.
    let policy = mode(r"SOFTWARE\Policies\Microsoft\Windows Defender\Windows Defender Exploit Guard\Controlled Folder Access");
    policy.or_else(|| mode(r"SOFTWARE\Microsoft\Windows Defender\Windows Defender Exploit Guard\Controlled Folder Access")) == Some(BLOCK)
}

/// Whether Windows keeps Cairn from changing things in `folder`. Tries it
/// with an empty file that removes itself, because neither the list of
/// allowed apps nor all protected folders can be read. Call it only after
/// something has failed: Windows may show a notification.
pub fn blocks(folder: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const HIDDEN: u32 = 0x2;
    const WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
    if !is_on() || !folder.is_dir() {
        return false;
    }
    let test = folder.join(format!("~cairn-{}.tmp", std::process::id()));
    let r = std::fs::OpenOptions::new().access_mode(WRITE_AND_DELETE).write(true).create_new(true).attributes(HIDDEN).custom_flags(DELETE_ON_CLOSE).open(paths::to_long(&test));
    // The folder is there, so "not found" can only come from the protection.
    // A folder without permission answers "access denied" instead.
    r.is_err_and(|e| e.raw_os_error() == Some(FILE_NOT_FOUND)) && folder.is_dir()
}

/// Opens the page of Windows Security where apps are allowed. Only the user
/// can allow one there.
pub fn open_settings() -> Result<(), String> {
    super::shell::open(Path::new("windowsdefender://allowappthroughfolder/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_folder_is_not_reported_and_stays_empty() {
        let d = std::env::temp_dir().join(format!("cairn-protection-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(!blocks(&d));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        assert!(!blocks(&d.join("missing")));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
