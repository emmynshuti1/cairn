//! Read-only view of a file's owner and permission entries (NTFS ACL).

use std::path::Path;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows::Win32::Security::{GetAce, LookupAccountSidW, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE};
use windows::core::{PCWSTR, PWSTR};

pub struct AceInfo {
    pub account: String,
    pub allow: bool,
    pub rights: String,
    pub inherited: bool,
}

pub struct SecurityInfo {
    pub owner: String,
    pub entries: Vec<AceInfo>,
}

fn account_name(sid: PSID) -> String {
    unsafe {
        let mut name = [0u16; 256];
        let mut domain = [0u16; 256];
        let (mut nlen, mut dlen) = (name.len() as u32, domain.len() as u32);
        let mut use_ = SID_NAME_USE::default();
        if LookupAccountSidW(PCWSTR::null(), sid, Some(PWSTR(name.as_mut_ptr())), &mut nlen, Some(PWSTR(domain.as_mut_ptr())), &mut dlen, &mut use_).is_ok() {
            let n = String::from_utf16_lossy(&name[..nlen as usize]);
            let d = String::from_utf16_lossy(&domain[..dlen as usize]);
            return if d.is_empty() { n } else { format!("{d}\\{n}") };
        }
        let mut s = PWSTR::null();
        if ConvertSidToStringSidW(sid, &mut s).is_ok() {
            let out = s.to_string().unwrap_or_default();
            let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
            return out;
        }
        "Unknown account".into()
    }
}

/// Describes an access mask the way the Windows Security tab does.
pub fn describe_mask(mask: u32) -> String {
    const FULL: u32 = 0x1F01FF;
    const MODIFY: u32 = 0x1301BF;
    const READ_EXECUTE: u32 = 0x1200A9;
    const READ: u32 = 0x120089;
    const WRITE: u32 = 0x100116;
    const GENERIC_ALL: u32 = 0x1000_0000;
    const GENERIC_EXECUTE: u32 = 0x2000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    if mask & GENERIC_ALL != 0 || mask & FULL == FULL {
        return "Full control".into();
    }
    let mut parts = Vec::new();
    if mask & MODIFY == MODIFY {
        parts.push("Modify");
    } else {
        if mask & READ_EXECUTE == READ_EXECUTE || mask & (GENERIC_READ | GENERIC_EXECUTE) == (GENERIC_READ | GENERIC_EXECUTE) {
            parts.push("Read & execute");
        } else if mask & READ == READ || mask & GENERIC_READ != 0 {
            parts.push("Read");
        }
        if mask & WRITE == WRITE || mask & GENERIC_WRITE != 0 {
            parts.push("Write");
        }
    }
    if parts.is_empty() { format!("Special permissions (0x{mask:08X})") } else { parts.join(", ") }
}

pub fn read(path: &Path) -> Result<SecurityInfo, String> {
    let wide = crate::fs::paths::wide(path);
    unsafe {
        let mut owner = PSID::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetNamedSecurityInfoW(PCWSTR(wide.as_ptr()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, Some(&mut owner), None, Some(&mut dacl), None, &mut sd);
        if r.is_err() {
            return Err(if r.0 == 5 { "Access denied — you can't view this item's permissions.".into() } else { format!("Couldn't read permissions (error {}).", r.0) });
        }
        let owner_name = if owner.is_invalid() { "Unknown".into() } else { account_name(owner) };
        let mut entries = Vec::new();
        if !dacl.is_null() {
            let count = (*dacl).AceCount as u32;
            for i in 0..count {
                let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                if GetAce(dacl, i, &mut ace).is_err() {
                    continue;
                }
                let header = &*(ace as *const ACE_HEADER);
                // ACCESS_ALLOWED_ACE_TYPE = 0, ACCESS_DENIED_ACE_TYPE = 1.
                // Layout: ACE_HEADER (4 bytes), Mask (u32), SID.
                if header.AceType > 1 {
                    continue;
                }
                let mask = *((ace as *const u8).add(4) as *const u32);
                let sid = PSID((ace as *mut u8).add(8) as *mut _);
                entries.push(AceInfo { account: account_name(sid), allow: header.AceType == 0, rights: describe_mask(mask), inherited: header.AceFlags & 0x10 != 0 });
            }
        }
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        Ok(SecurityInfo { owner: owner_name, entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        assert_eq!(describe_mask(0x1F01FF), "Full control");
        assert_eq!(describe_mask(0x1301BF), "Modify");
        assert_eq!(describe_mask(0x1200A9), "Read & execute");
        assert_eq!(describe_mask(0x120089), "Read");
    }

    #[test]
    fn reads_temp_folder_acl() {
        let info = read(&std::env::temp_dir()).expect("security info");
        assert!(!info.owner.is_empty());
        assert!(!info.entries.is_empty());
    }
}
