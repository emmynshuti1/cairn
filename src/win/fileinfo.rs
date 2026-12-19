//! Everything else Windows knows about a file or folder, and ways to change
//! it: attributes, dates, NTFS compression, the "downloaded from the
//! internet" mark, and which programs are using a file.

use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_MORE_DATA, HANDLE, WIN32_ERROR};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard, GetCompressedFileSizeW, GetFileInformationByHandle, SetFileAttributesW, BY_HANDLE_FILE_INFORMATION, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, WIN32_FIND_STREAM_DATA,
};
use windows::Win32::System::RestartManager::{RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY, RM_PROCESS_INFO};

use crate::fs::paths::{to_long, wide, wide_str};

pub const READONLY: u32 = 0x1;
pub const HIDDEN: u32 = 0x2;
pub const SYSTEM: u32 = 0x4;
pub const ARCHIVE: u32 = 0x20;
pub const COMPRESSED: u32 = 0x800;
pub const NOT_INDEXED: u32 = 0x2000;

/// Attributes that Properties offers: (bit, title, explanation).
pub const EDITABLE: &[(u32, &str, &str)] = &[
    (READONLY, "Read-only", "Programs can't change the file"),
    (HIDDEN, "Hidden", "Left out of lists unless hidden files are shown"),
    (SYSTEM, "System", "Marks files that belong to Windows"),
    (ARCHIVE, "Ready for archiving", "Backup programs copy files with this mark"),
    (NOT_INDEXED, "Keep out of Windows Search", "Windows doesn't index the content"),
    (COMPRESSED, "Compressed on disk", "Saves space; opens like any other file"),
];

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub size_on_disk: Option<u64>,
    pub hard_links: u32,
    pub file_id: String,
    pub short_name: Option<String>,
    /// Where a download came from, if marked; "" when only the mark is there.
    pub downloaded_from: Option<String>,
    /// Extra data attached to the file besides its content.
    pub streams: Vec<(String, u64)>,
    /// What a shortcut or link points to.
    pub target: Option<String>,
    pub opens_with: Option<String>,
}

fn os_error(e: windows::core::Error) -> String {
    match e.code().0 as u32 & 0xFFFF {
        5 => "access denied — this may need administrator rights".into(),
        2 | 3 => "the item no longer exists".into(),
        19 => "the drive is write-protected".into(),
        32 | 33 => "another program is using it".into(),
        50 | 1 => "this drive doesn't support it".into(),
        _ => e.message().trim().to_string(),
    }
}

fn io_error(e: std::io::Error) -> String {
    os_error(windows::core::Error::from(e))
}

/// Space the file takes on the drive (less than its size when compressed).
pub fn size_on_disk(path: &Path) -> Option<u64> {
    let md = std::fs::symlink_metadata(to_long(path)).ok()?;
    if md.is_dir() {
        return None;
    }
    let w = wide(path);
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(w.as_ptr()), Some(&mut high)) };
    if low == u32::MAX && std::io::Error::last_os_error().raw_os_error() != Some(0) {
        return None;
    }
    let bytes = (high as u64) << 32 | low as u64;
    // Files up to about 700 bytes live in the file table itself.
    let cluster = cluster_size(path).unwrap_or(4096);
    Some(if md.file_attributes() & (COMPRESSED | 0x200) != 0 { bytes } else { bytes.div_ceil(cluster) * cluster })
}

pub fn cluster_size(path: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceW;
    let root = wide_str(&crate::fs::paths::drive_root(path)?.to_string_lossy());
    let (mut sectors, mut bytes) = (0u32, 0u32);
    unsafe { GetDiskFreeSpaceW(PCWSTR(root.as_ptr()), Some(&mut sectors), Some(&mut bytes), None, None) }.ok()?;
    Some((sectors as u64 * bytes as u64).max(512))
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(path: &Path, access: u32, flags: u32) -> Result<Handle, String> {
    let w = wide(path);
    unsafe { CreateFileW(PCWSTR(w.as_ptr()), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_BACKUP_SEMANTICS.0 | flags), None) }.map(Handle).map_err(os_error)
}

fn streams(path: &Path) -> Vec<(String, u64)> {
    let w = wide(path);
    let mut d = WIN32_FIND_STREAM_DATA::default();
    let mut out = Vec::new();
    unsafe {
        let Ok(h) = FindFirstStreamW(PCWSTR(w.as_ptr()), FindStreamInfoStandard, &mut d as *mut _ as *mut _, None) else { return out };
        loop {
            let n = d.cStreamName.iter().position(|c| *c == 0).unwrap_or(d.cStreamName.len());
            let name = String::from_utf16_lossy(&d.cStreamName[..n]);
            let name = name.trim_start_matches(':').trim_end_matches(":$DATA").to_string();
            if !name.is_empty() {
                out.push((name, d.StreamSize.max(0) as u64));
            }
            if out.len() > 100 || FindNextStreamW(h, &mut d as *mut _ as *mut _).is_err() {
                break;
            }
        }
        let _ = FindClose(h);
    }
    out
}

fn zone(path: &Path) -> Option<String> {
    let mut s = path.as_os_str().to_os_string();
    s.push(":Zone.Identifier");
    let text = String::from_utf8_lossy(&std::fs::read(s).ok()?).into_owned();
    let get = |k: &str| text.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix('=').map(|v| v.trim().to_string()));
    if get("ZoneId").and_then(|z| z.parse::<u32>().ok()).is_some_and(|z| z >= 3) { Some(get("HostUrl").or_else(|| get("ReferrerUrl")).unwrap_or_default()) } else { None }
}

/// Target of a `.lnk` shortcut, with its arguments. Needs COM.
pub fn shortcut_target(path: &Path) -> Option<String> {
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let w = wide_str(&path.to_string_lossy());
        link.cast::<IPersistFile>().ok()?.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let text = |v: &[u16]| String::from_utf16_lossy(&v[..v.iter().position(|c| *c == 0).unwrap_or(v.len())]);
        let (mut p, mut a) = ([0u16; 1024], [0u16; 1024]);
        link.GetPath(&mut p, std::ptr::null_mut(), 0).ok()?;
        let _ = link.GetArguments(&mut a);
        let s = format!("{} {}", text(&p), text(&a)).trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

/// Creates a shortcut to `target`. Needs COM.
pub fn create_shortcut(link_path: &Path, target: &Path) -> Result<(), String> {
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(os_error)?;
        let t = wide_str(&target.to_string_lossy());
        link.SetPath(PCWSTR(t.as_ptr())).map_err(os_error)?;
        if let Some(d) = target.parent() {
            let d = wide_str(&d.to_string_lossy());
            let _ = link.SetWorkingDirectory(PCWSTR(d.as_ptr()));
        }
        let w = wide_str(&link_path.to_string_lossy());
        link.cast::<IPersistFile>().map_err(os_error)?.Save(PCWSTR(w.as_ptr()), true).map_err(os_error)
    }
}

/// Name of the app that opens files with this extension.
pub fn opens_with(path: &Path) -> Option<String> {
    use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME};
    let ext = path.extension()?.to_string_lossy();
    let w = wide_str(&format!(".{ext}"));
    let mut buf = [0u16; 260];
    let mut n = buf.len() as u32;
    unsafe { AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, PCWSTR(w.as_ptr()), PCWSTR::null(), Some(PWSTR(buf.as_mut_ptr())), &mut n) }.ok().ok()?;
    let s = String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1).min(buf.len())]);
    (!s.is_empty()).then_some(s)
}

/// Collects the details (may take a moment on network drives).
pub fn read(path: &Path) -> Info {
    let mut i = Info { size_on_disk: size_on_disk(path), downloaded_from: zone(path), streams: streams(path), ..Default::default() };
    let md = std::fs::symlink_metadata(path).ok();
    if let Ok(h) = open(path, 0, FILE_FLAG_OPEN_REPARSE_POINT.0) {
        let mut b = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(h.0, &mut b) }.is_ok() {
            i.hard_links = b.nNumberOfLinks;
            i.file_id = format!("{:08X}{:08X}", b.nFileIndexHigh, b.nFileIndexLow);
        }
    }
    let own = crate::fs::entry::display_name(path);
    i.short_name = crate::fs::recycle::short_path(path).map(|p| crate::fs::entry::display_name(&p)).filter(|s| !s.eq_ignore_ascii_case(&own));
    i.target = if own.to_lowercase().ends_with(".lnk") { shortcut_target(path) } else { std::fs::read_link(path).ok().map(|t| t.to_string_lossy().trim_start_matches(r"\\?\").to_string()) };
    if md.is_some_and(|m| m.is_file()) {
        i.opens_with = opens_with(path);
    }
    i
}

/// Switches attributes on and off; bits in neither stay as they are.
pub fn set_attributes(path: &Path, on: u32, off: u32) -> Result<(), String> {
    let md = std::fs::symlink_metadata(to_long(path)).map_err(io_error)?;
    let old = md.file_attributes();
    if (on | off) & COMPRESSED != 0 && (old & COMPRESSED != 0) != (on & COMPRESSED != 0) {
        set_compressed(path, on & COMPRESSED != 0)?;
    }
    // Only these can be set directly.
    const SETTABLE: u32 = READONLY | HIDDEN | SYSTEM | ARCHIVE | 0x100 | 0x1000 | NOT_INDEXED;
    let new = (old & SETTABLE | on & SETTABLE) & !off;
    if new != old & SETTABLE {
        let w = wide(path);
        unsafe { SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(if new == 0 { 0x80 } else { new })) }.map_err(os_error)?;
    }
    Ok(())
}

fn set_compressed(path: &Path, on: bool) -> Result<(), String> {
    use windows::Win32::System::Ioctl::FSCTL_SET_COMPRESSION;
    use windows::Win32::System::IO::DeviceIoControl;
    const READ_WRITE: u32 = 0xC000_0000;
    // A read-only file has to be writable for a moment.
    let ro = std::fs::symlink_metadata(to_long(path)).is_ok_and(|m| m.file_attributes() & READONLY != 0);
    if ro {
        set_attributes(path, 0, READONLY)?;
    }
    let r = open(path, READ_WRITE, 0).and_then(|h| {
        let state: u16 = on as u16; // default format or none
        let mut got = 0u32;
        unsafe { DeviceIoControl(h.0, FSCTL_SET_COMPRESSION, Some(&state as *const _ as *const _), 2, None, 0, Some(&mut got), None) }.map_err(os_error)?;
        // Until this is written, Windows still reports the old size on disk.
        let _ = unsafe { windows::Win32::Storage::FileSystem::FlushFileBuffers(h.0) };
        Ok(())
    });
    if ro {
        set_attributes(path, READONLY, 0)?;
    }
    r
}

/// Changes the dates that are given.
pub fn set_times(path: &Path, created: Option<SystemTime>, modified: Option<SystemTime>, accessed: Option<SystemTime>) -> Result<(), String> {
    const WRITE_ATTRIBUTES: u32 = 0x100;
    let f = std::fs::OpenOptions::new().access_mode(WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(to_long(path)).map_err(io_error)?;
    let mut t = std::fs::FileTimes::new();
    if let Some(c) = created {
        t = t.set_created(c);
    }
    if let Some(m) = modified {
        t = t.set_modified(m);
    }
    if let Some(a) = accessed {
        t = t.set_accessed(a);
    }
    f.set_times(t).map_err(io_error)
}

/// Removes the mark of files that came from the internet.
pub fn unblock(path: &Path) -> Result<(), String> {
    let times = std::fs::metadata(path).ok();
    let mut s = path.as_os_str().to_os_string();
    s.push(":Zone.Identifier");
    match std::fs::remove_file(PathBuf::from(s)) {
        Ok(()) => {
            // Removing the mark shouldn't look like a change of the file.
            if let Some(m) = times.and_then(|t| t.modified().ok()) {
                let _ = set_times(path, None, Some(m), None);
            }
            Ok(())
        }
        Err(e) if e.raw_os_error() == Some(2) => Ok(()),
        Err(e) => Err(io_error(e)),
    }
}

/// Unix permissions don't exist here.
pub fn mode(_path: &Path) -> Option<u32> {
    None
}

pub fn set_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Err("Use the Security page of Windows Properties to change permissions.".into())
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub pid: u32,
    pub name: String,
    /// "App", "Service"…
    pub kind: &'static str,
}

/// Programs that have one of these files open (Windows' Restart Manager,
/// which installers use). Folders are looked into, up to a few hundred files.
pub fn users(paths: &[PathBuf]) -> Result<Vec<User>, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if files.len() >= 500 {
            break;
        }
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() && m.file_attributes() & 0x400 == 0 => stack.extend(std::fs::read_dir(&p).map(|d| d.flatten().map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default()),
            Ok(m) if m.is_file() => files.push(p),
            _ => {}
        }
    }
    if files.is_empty() {
        return Ok(vec![]);
    }
    let check = |e: WIN32_ERROR| if e.is_ok() { Ok(()) } else { Err(os_error(e.to_hresult().into())) };
    let wides: Vec<Vec<u16>> = files.iter().map(|p| wide_str(&p.to_string_lossy())).collect();
    let names: Vec<PCWSTR> = wides.iter().map(|w| PCWSTR(w.as_ptr())).collect();
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    unsafe {
        check(RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())))?;
        let result = (|| -> Result<Vec<RM_PROCESS_INFO>, String> {
            check(RmRegisterResources(session, Some(&names), None, None))?;
            let mut list: Vec<RM_PROCESS_INFO> = Vec::new();
            loop {
                let (mut needed, mut count, mut reason) = (0u32, list.len() as u32, 0u32);
                let r = RmGetList(session, &mut needed, &mut count, if list.is_empty() { None } else { Some(list.as_mut_ptr()) }, &mut reason);
                if r == ERROR_MORE_DATA && list.len() < 4096 {
                    list = vec![RM_PROCESS_INFO::default(); needed as usize + 4];
                    continue;
                }
                check(r)?;
                list.truncate(count as usize);
                return Ok(list);
            }
        })();
        let _ = RmEndSession(session);
        Ok(result?
            .into_iter()
            .map(|p| {
                let n = p.strAppName.iter().position(|c| *c == 0).unwrap_or(p.strAppName.len());
                let kind = match p.ApplicationType.0 {
                    1 | 2 => "App",
                    3 => "Windows service",
                    4 => "File Explorer",
                    5 => "Console program",
                    1000 => "Part of Windows",
                    _ => "Program",
                };
                User { pid: p.Process.dwProcessId, name: String::from_utf16_lossy(&p.strAppName[..n]), kind }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn file(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cairn-info-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, vec![b'a'; 200_000]).unwrap();
        p
    }

    #[test]
    fn attributes_dates_and_marks() {
        let p = file("attrs.txt");
        set_attributes(&p, READONLY | HIDDEN | NOT_INDEXED, ARCHIVE).unwrap();
        let a = std::fs::metadata(&p).unwrap().file_attributes();
        assert_eq!(a & (READONLY | HIDDEN | NOT_INDEXED | ARCHIVE), READONLY | HIDDEN | NOT_INDEXED);
        // Dates can be changed on read-only files too.
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        set_times(&p, Some(t), Some(t), None).unwrap();
        let md = std::fs::metadata(&p).unwrap();
        assert_eq!((md.created().unwrap(), md.modified().unwrap()), (t, t));
        // Compression, where the drive can do it, works on read-only files.
        // (The temporary folder may be a compressed one: start without.)
        let _ = set_attributes(&p, 0, COMPRESSED);
        if set_attributes(&p, COMPRESSED, 0).is_ok() {
            assert!(size_on_disk(&p).unwrap() < 200_000, "{:?}", size_on_disk(&p));
            assert!(std::fs::metadata(&p).unwrap().file_attributes() & READONLY != 0);
        }
        set_attributes(&p, 0, READONLY | HIDDEN | NOT_INDEXED | COMPRESSED).unwrap();
        // The mark of a download.
        let mut s = p.as_os_str().to_os_string();
        s.push(":Zone.Identifier");
        std::fs::write(PathBuf::from(&s), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a.txt\r\n").unwrap();
        let i = read(&p);
        assert_eq!(i.downloaded_from.as_deref(), Some("https://example.com/a.txt"));
        assert!(i.streams.iter().any(|(n, _)| n == "Zone.Identifier") && i.hard_links == 1 && !i.file_id.is_empty());
        let before = std::fs::metadata(&p).unwrap().modified().unwrap();
        unblock(&p).unwrap();
        assert!(read(&p).downloaded_from.is_none());
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), before);
        // Folders have dates as well.
        set_times(p.parent().unwrap(), None, Some(t), None).unwrap();
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn finds_the_program_using_a_file() {
        let p = file("locked.bin");
        let f = std::fs::File::open(&p).unwrap();
        let us = std::process::id();
        assert!(users(&[p.clone()]).unwrap().iter().any(|u| u.pid == us));
        assert!(users(&[p.parent().unwrap().to_path_buf()]).unwrap().iter().any(|u| u.pid == us));
        drop(f);
        assert!(!users(&[p.clone()]).unwrap().iter().any(|u| u.pid == us));
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn shortcuts_are_made_and_read() {
        crate::platform::thumbs::com_init(true);
        let p = file("target file.txt");
        let l = p.with_file_name("link.lnk");
        create_shortcut(&l, &p).unwrap();
        assert_eq!(shortcut_target(&l).map(|t| t.to_lowercase()), Some(crate::fs::recycle::long_path(&p).to_string_lossy().to_lowercase()));
        std::fs::remove_file(&l).unwrap();
        std::fs::remove_file(&p).unwrap();
    }
}
