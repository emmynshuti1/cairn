//! Details of a file on macOS and Linux, and ways to change them. Same
//! functions as on Windows; attributes that don't exist here aren't offered.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const READONLY: u32 = 0x1;
pub const HIDDEN: u32 = 0x2;

pub const EDITABLE: &[(u32, &str, &str)] = &[(READONLY, "Read-only", "Nobody can change the file, not even its owner")];

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub size_on_disk: Option<u64>,
    pub hard_links: u32,
    pub file_id: String,
    pub short_name: Option<String>,
    pub downloaded_from: Option<String>,
    pub streams: Vec<(String, u64)>,
    pub target: Option<String>,
    pub opens_with: Option<String>,
}

fn io_error(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "permission denied — the file may belong to someone else".into(),
        std::io::ErrorKind::NotFound => "the item no longer exists".into(),
        _ => e.to_string(),
    }
}

/// The value of an extended attribute.
fn xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let n = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    #[cfg(target_os = "macos")]
    let r = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr() as *mut _, buf.len(), 0, 0) };
    #[cfg(not(target_os = "macos"))]
    let r = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr() as *mut _, buf.len()) };
    if r < 0 {
        return None;
    }
    buf.truncate(r as usize);
    Some(buf)
}

fn remove_xattr(path: &Path, name: &str) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let p = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let n = std::ffi::CString::new(name)?;
    #[cfg(target_os = "macos")]
    let r = unsafe { libc::removexattr(p.as_ptr(), n.as_ptr(), 0) };
    #[cfg(not(target_os = "macos"))]
    let r = unsafe { libc::removexattr(p.as_ptr(), n.as_ptr()) };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

const ORIGIN: &str = if cfg!(target_os = "macos") { "com.apple.quarantine" } else { "user.xdg.origin.url" };

fn opens_with(path: &Path) -> Option<String> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let run = |args: &[&str]| std::process::Command::new("xdg-mime").args(args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
    let kind = run(&["query", "filetype", &path.to_string_lossy()])?;
    let app = run(&["query", "default", &kind])?;
    Some(app.trim_end_matches(".desktop").to_string())
}

pub fn size_on_disk(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path).ok().filter(|m| !m.is_dir()).map(|m| m.blocks() * 512)
}

pub fn read(path: &Path) -> Info {
    let md = std::fs::symlink_metadata(path).ok();
    Info {
        size_on_disk: size_on_disk(path),
        hard_links: md.as_ref().map(|m| m.nlink() as u32).unwrap_or(0),
        file_id: md.as_ref().map(|m| m.ino().to_string()).unwrap_or_default(),
        short_name: None,
        downloaded_from: xattr(path, ORIGIN).map(|v| if cfg!(target_os = "macos") { String::new() } else { String::from_utf8_lossy(&v).into_owned() }),
        streams: vec![],
        target: std::fs::read_link(path).ok().map(|t| t.to_string_lossy().into_owned()),
        opens_with: if md.is_some_and(|m| m.is_file()) { opens_with(path) } else { None },
    }
}

/// Only "read-only" exists here: nobody may write.
pub fn set_attributes(path: &Path, on: u32, off: u32) -> Result<(), String> {
    if (on | off) & READONLY == 0 {
        return Ok(());
    }
    let mode = std::fs::metadata(path).map_err(io_error)?.permissions().mode();
    let new = if on & READONLY != 0 { mode & !0o222 } else { mode | 0o200 };
    if new == mode { Ok(()) } else { set_mode(path, new) }
}

/// The creation date can't be changed on these systems.
pub fn set_times(path: &Path, created: Option<SystemTime>, modified: Option<SystemTime>, accessed: Option<SystemTime>) -> Result<(), String> {
    let _ = created;
    let mut t = std::fs::FileTimes::new();
    if let Some(m) = modified {
        t = t.set_modified(m);
    }
    if let Some(a) = accessed {
        t = t.set_accessed(a);
    }
    std::fs::File::open(path).and_then(|f| f.set_times(t)).map_err(io_error)
}

pub fn unblock(path: &Path) -> Result<(), String> {
    if xattr(path, ORIGIN).is_none() {
        return Ok(());
    }
    remove_xattr(path, ORIGIN).map_err(io_error)
}

/// Permission bits (owner, group, others).
pub fn mode(path: &Path) -> Option<u32> {
    std::fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o7777)
}

pub fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777)).map_err(io_error)
}

pub fn create_shortcut(link: &Path, target: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(target, link).map_err(io_error)
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub pid: u32,
    pub name: String,
    pub kind: &'static str,
}

/// Programs that have one of these files (or a file in these folders) open.
#[cfg(target_os = "linux")]
pub fn users(paths: &[PathBuf]) -> Result<Vec<User>, String> {
    let wanted: Vec<PathBuf> = paths.iter().filter_map(|p| p.canonicalize().ok()).collect();
    let mut out = Vec::new();
    for p in std::fs::read_dir("/proc").map_err(io_error)?.flatten() {
        let Some(pid) = p.file_name().to_string_lossy().parse::<u32>().ok() else { continue };
        let fds = std::fs::read_dir(p.path().join("fd")).map(|d| d.flatten().map(|f| f.path()).collect::<Vec<_>>()).unwrap_or_default();
        let open = fds.into_iter().chain([p.path().join("cwd"), p.path().join("exe")]).filter_map(|l| std::fs::read_link(l).ok());
        if open.into_iter().any(|o| wanted.iter().any(|w| o.starts_with(w))) {
            let name = std::fs::read_to_string(p.path().join("comm")).unwrap_or_default().trim().to_string();
            out.push(User { pid, name, kind: "Program" });
        }
    }
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
pub fn users(paths: &[PathBuf]) -> Result<Vec<User>, String> {
    let o = std::process::Command::new("lsof").args(["-F", "pc", "--"]).args(paths).output().map_err(io_error)?;
    let mut out: Vec<User> = Vec::new();
    for l in String::from_utf8_lossy(&o.stdout).lines() {
        match l.split_at_checked(1) {
            Some(("p", pid)) => out.push(User { pid: pid.parse().unwrap_or(0), name: String::new(), kind: "Program" }),
            Some(("c", name)) => {
                if let Some(u) = out.last_mut() {
                    u.name = name.into();
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn permissions_dates_and_users() {
        let d = std::env::temp_dir().join(format!("cairn-info-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.txt");
        std::fs::write(&p, "x").unwrap();
        set_mode(&p, 0o640).unwrap();
        assert_eq!(mode(&p), Some(0o640));
        set_attributes(&p, READONLY, 0).unwrap();
        assert_eq!(mode(&p), Some(0o440));
        set_attributes(&p, 0, READONLY).unwrap();
        assert_eq!(mode(&p), Some(0o640));
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        set_times(&p, None, Some(t), None).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), t);
        assert!(read(&p).hard_links == 1 && read(&p).size_on_disk.is_some());
        unblock(&p).unwrap();
        #[cfg(target_os = "linux")]
        {
            let f = std::fs::File::open(&p).unwrap();
            assert!(users(&[p.clone()]).unwrap().iter().any(|u| u.pid == std::process::id()));
            drop(f);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
