//! Owner and permissions from the Unix file mode.

use std::ffi::CStr;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub struct AceInfo {
    pub account: String,
    pub allow: bool,
    pub rights: String,
    /// Permissions aren't inherited from the folder here.
    pub inherited: bool,
}

pub struct SecurityInfo {
    pub owner: String,
    pub entries: Vec<AceInfo>,
}

fn rights(bits: u32) -> String {
    let v: Vec<&str> = [(4, "Read"), (2, "Write"), (1, "Execute")].iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n).collect();
    if v.is_empty() { "No access".into() } else { v.join(", ") }
}

fn user_name(uid: u32) -> String {
    let p = unsafe { libc::getpwuid(uid) };
    if p.is_null() { uid.to_string() } else { unsafe { CStr::from_ptr((*p).pw_name) }.to_string_lossy().into_owned() }
}

fn group_name(gid: u32) -> String {
    let g = unsafe { libc::getgrgid(gid) };
    if g.is_null() { gid.to_string() } else { unsafe { CStr::from_ptr((*g).gr_name) }.to_string_lossy().into_owned() }
}

pub fn read(path: &Path) -> Result<SecurityInfo, String> {
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mode = m.mode();
    let owner = user_name(m.uid());
    let entry = |account: String, bits: u32| AceInfo { account, allow: true, rights: rights(bits & 7), inherited: false };
    Ok(SecurityInfo { entries: vec![entry(format!("{owner} (owner)"), mode >> 6), entry(format!("{} (group)", group_name(m.gid())), mode >> 3), entry("Everyone else".into(), mode)], owner })
}
