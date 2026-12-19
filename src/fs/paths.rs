//! Path parsing, formatting and validation. Pure functions; no I/O except
//! where noted (`unique_target`).

use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::path::Prefix;

/// "\\" on Windows, "/" elsewhere.
pub const SEP: char = std::path::MAIN_SEPARATOR;

/// Accepts the path formats people paste from terminals, editors and logs and
/// turns them into an absolute Windows path:
///
/// * `C:\x`, `C:/x`, `"C:\x"`, `'C:\x'`
/// * `%USERPROFILE%\x`, `$env:USERPROFILE\x` (PowerShell), `~\x`, `~/x`
/// * `file:///C:/x%20y`
/// * `/c/x` (Git Bash / MSYS), `/mnt/c/x` (WSL), `/cygdrive/c/x`
/// * relative paths, resolved against `cwd`
/// * `\\server\share\x` UNC paths
pub fn normalize_input(input: &str, cwd: Option<&Path>, env: &dyn Fn(&str) -> Option<String>, home: Option<&Path>) -> Result<PathBuf, String> {
    let mut s = input.trim().to_string();
    if s.is_empty() {
        return Err("Type a path".into());
    }
    // Strip matching quotes.
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            s = s[1..s.len() - 1].trim().to_string();
        }
    }
    // file:// URIs
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("file:") {
        let rest = s[5..].trim_start_matches('/');
        let decoded = percent_decode(rest);
        // file://server/share -> UNC; file:///C:/ -> drive
        s = if cfg!(not(windows)) {
            format!("/{decoded}")
        } else if decoded.len() >= 2 && decoded.as_bytes()[1] == b':' {
            decoded
        } else if s[5..].starts_with("//") && !s[5..].starts_with("///") {
            format!("\\\\{}", decoded)
        } else {
            decoded
        };
    }
    // Environment variables: %VAR% and $env:VAR
    s = expand_percent_vars(&s, env);
    s = expand_powershell_vars(&s, env);
    // Home directory
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        let home = home.ok_or("Home folder is unknown")?;
        s = format!("{}{}", home.display(), &s[1..]);
    }
    if cfg!(not(windows)) {
        let path = PathBuf::from(&s);
        let abs = if path.is_absolute() { path } else { cwd.ok_or("A relative path needs a current folder")?.join(path) };
        return Ok(clean(&abs));
    }
    // POSIX-style drive paths.
    let unix = s.replace('\\', "/");
    for prefix in ["/mnt/", "/cygdrive/", "/"] {
        if let Some(rest) = unix.strip_prefix(prefix) {
            let bytes = rest.as_bytes();
            if !bytes.is_empty() && bytes[0].is_ascii_alphabetic() && (bytes.len() == 1 || bytes[1] == b'/') && !unix.starts_with("//") {
                let drive = (bytes[0] as char).to_ascii_uppercase();
                let tail = if rest.len() > 2 { &rest[2..] } else { "" };
                s = format!("{drive}:\\{}", tail.replace('/', "\\"));
                break;
            }
        }
    }
    // Forward slashes -> backslashes (keep UNC double slash semantics).
    let mut p = s.replace('/', "\\");
    // "C:" alone means the drive root here.
    if p.len() == 2 && p.as_bytes()[1] == b':' {
        p.push('\\');
    }
    let path = PathBuf::from(&p);
    let abs = if path.is_absolute() {
        path
    } else if p.starts_with('\\') && !p.starts_with("\\\\") {
        // Root of the current drive.
        match cwd.and_then(drive_root) {
            Some(root) => root.join(p.trim_start_matches('\\')),
            None => return Err("A relative path needs a current folder".into()),
        }
    } else {
        match cwd {
            Some(c) => c.join(path),
            None => return Err("A relative path needs a current folder".into()),
        }
    };
    Ok(clean(&abs))
}

/// Lexically resolves `.` and `..` without touching the disk.
pub fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                // Never pop past the root.
                if out.parent().is_some() && out.file_name().is_some() {
                    out.pop();
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() { path.to_path_buf() } else { out }
}

#[cfg(windows)]
pub fn drive_root(path: &Path) -> Option<PathBuf> {
    match path.components().next()? {
        Component::Prefix(p) => {
            let mut root = PathBuf::from(p.as_os_str());
            root.push("\\");
            Some(root)
        }
        _ => None,
    }
}

/// The mount point that contains the path.
#[cfg(not(windows))]
pub fn drive_root(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute() {
        return None;
    }
    let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    let mut cur = path.ancestors().find(|p| p.exists())?;
    let d = dev(cur);
    while let Some(parent) = cur.parent().filter(|p| dev(p) == d) {
        cur = parent;
    }
    Some(cur.to_path_buf())
}

/// Drive letter of a path, if it has one.
#[cfg(windows)]
pub fn drive_letter(path: &Path) -> Option<char> {
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some((d as char).to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn drive_letter(_path: &Path) -> Option<char> {
    None
}

/// True when two paths are on the same volume (drive letter, share or mount).
#[cfg(windows)]
pub fn same_volume(a: &Path, b: &Path) -> bool {
    match (a.components().next(), b.components().next()) {
        (Some(Component::Prefix(pa)), Some(Component::Prefix(pb))) => {
            pa.as_os_str().to_string_lossy().to_ascii_lowercase() == pb.as_os_str().to_string_lossy().to_ascii_lowercase()
        }
        _ => false,
    }
}

#[cfg(not(windows))]
pub fn same_volume(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // The target may not exist yet: ask its nearest existing folder.
    let dev = |p: &Path| p.ancestors().find_map(|x| std::fs::symlink_metadata(x).ok()).map(|m| m.dev());
    matches!((dev(a), dev(b)), (Some(x), Some(y)) if x == y)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn expand_percent_vars(s: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 && after[..end].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '(' || c == ')') => {
                let name = &after[..end];
                match env(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn expand_powershell_vars(s: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let lower = s.to_ascii_lowercase();
    if let Some(pos) = lower.find("$env:") {
        let name_start = pos + 5;
        let name_len = s[name_start..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').count();
        let name = &s[name_start..name_start + name_len];
        if let Some(v) = env(name) {
            return format!("{}{}{}", &s[..pos], v, &s[name_start + name_len..]);
        }
    }
    s.to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathFormat {
    Windows,
    Quoted,
    Posix,
    Wsl,
    Uri,
    Escaped,
    NameOnly,
}

impl PathFormat {
    pub fn label(self) -> &'static str {
        match self {
            PathFormat::Windows => "Windows path",
            PathFormat::Quoted => "Quoted path",
            PathFormat::Posix => "Git Bash path (/c/…)",
            PathFormat::Wsl => "WSL path (/mnt/c/…)",
            PathFormat::Uri => "file:// URI",
            PathFormat::Escaped => "Escaped string (C:\\\\…)",
            PathFormat::NameOnly => "Name only",
        }
    }
}

pub fn format_path(path: &Path, fmt: PathFormat) -> String {
    let win = path.to_string_lossy().to_string();
    let posix_tail = |drive_prefix: &str| -> String {
        match drive_letter(path) {
            Some(d) => {
                let rest = win.get(2..).unwrap_or("").replace('\\', "/");
                format!("{drive_prefix}{}{}", d.to_ascii_lowercase(), rest)
            }
            None => win.replace('\\', "/"),
        }
    };
    match fmt {
        PathFormat::Windows => win,
        PathFormat::Quoted => format!("\"{win}\""),
        PathFormat::Posix => posix_tail("/"),
        PathFormat::Wsl => posix_tail("/mnt/"),
        PathFormat::Uri => {
            let mut out = String::from("file:///");
            for b in win.replace('\\', "/").bytes() {
                match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => out.push(b as char),
                    _ => out.push_str(&format!("%{:02X}", b)),
                }
            }
            if win.starts_with("\\\\") {
                out = out.replacen("file://///", "file://", 1);
            }
            out
        }
        PathFormat::Escaped => win.replace('\\', "\\\\"),
        PathFormat::NameOnly => super::entry::display_name(path),
    }
}

/// Validates a single file or folder name for Windows.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Enter a name.".into());
    }
    if name == "." || name == ".." {
        return Err("\".\" and \"..\" are reserved names.".into());
    }
    if cfg!(not(windows)) {
        if name.contains(['/', '\0']) {
            return Err("Names can't contain \"/\".".into());
        }
        return if name.len() > 255 { Err("That name is too long.".into()) } else { Ok(()) };
    }
    if let Some(c) = name.chars().find(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (*c as u32) < 32) {
        return Err(format!("Names can't contain \"{}\".", if (c as u32) < 32 { '?' } else { c }));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("Names can't end with a dot or a space.".into());
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.trim_end()) {
        return Err(format!("\"{stem}\" is reserved by Windows."));
    }
    if name.chars().count() > 255 {
        return Err("Names can be at most 255 characters.".into());
    }
    Ok(())
}

/// Splits a name into (stem, ".ext"). Folders and dot-files have no extension.
pub fn split_name(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(0) | None => (name, ""),
        Some(i) => (&name[..i], &name[i..]),
    }
}

/// Returns `dir\name`, or `dir\name (2).ext`, `(3)`, … — the first name that
/// does not exist yet. Does I/O (existence checks).
pub fn unique_target(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !exists_no_follow(&first) {
        return first;
    }
    let (stem, ext) = split_name(name, is_dir);
    // If the stem already ends with " (N)", continue numbering from N.
    let (base, start) = match stem.rfind(" (") {
        Some(i) if stem.ends_with(')') => match stem[i + 2..stem.len() - 1].parse::<u32>() {
            Ok(n) => (&stem[..i], n + 1),
            Err(_) => (stem, 2),
        },
        _ => (stem, 2),
    };
    for n in start..100_000 {
        let candidate = dir.join(format!("{base} ({n}){ext}"));
        if !exists_no_follow(&candidate) {
            return candidate;
        }
    }
    dir.join(format!("{base} ({}){ext}", std::process::id()))
}

pub fn exists_no_follow(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// A form in which equal paths are equal strings. Linux file names are
/// case-sensitive; Windows' and (by default) macOS' are not.
fn comparable(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.trim_end_matches(SEP);
    if cfg!(target_os = "linux") { s.to_string() } else { s.to_ascii_lowercase() }
}

/// True if `child` is `parent` or inside it (case-insensitive, lexical).
pub fn is_within(child: &Path, parent: &Path) -> bool {
    let (c, p) = (comparable(child), comparable(parent));
    c == p || c.starts_with(&format!("{p}{SEP}"))
}

pub fn eq_ignore_case(a: &Path, b: &Path) -> bool {
    comparable(a) == comparable(b)
}

/// Breadcrumb segments: [("C:", "C:\"), ("Users", "C:\Users"), ...].
pub fn breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                acc.push(p.as_os_str());
                let label = p.as_os_str().to_string_lossy().to_string();
                let label = label.trim_start_matches(r"\\?\").to_string();
                acc.push("\\");
                out.push((label, acc.clone()));
            }
            Component::RootDir if cfg!(not(windows)) => {
                acc.push("/");
                out.push(("/".to_string(), acc.clone()));
            }
            Component::RootDir => {}
            Component::Normal(n) => {
                acc.push(n);
                out.push((n.to_string_lossy().to_string(), acc.clone()));
            }
            _ => {}
        }
    }
    out
}

/// Converts to the `\\?\` form accepted by Win32 APIs for paths longer than
/// MAX_PATH. Paths that are already verbatim are returned unchanged.
pub fn to_long(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if cfg!(not(windows)) || s.starts_with(r"\\?\") || s.len() < 240 {
        return path.to_path_buf();
    }
    if let Some(unc) = s.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{unc}"))
    } else {
        PathBuf::from(format!(r"\\?\{s}"))
    }
}

/// UTF-16, NUL-terminated, long-path aware — for Win32 calls.
#[cfg(windows)]
pub fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    to_long(path).as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

pub fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(all(test, not(windows)))]
mod unix_tests {
    use super::*;

    #[test]
    fn unix_paths() {
        let home = Path::new("/home/ada");
        let n = |s: &str| normalize_input(s, Some(Path::new("/tmp/x")), &|_| None, Some(home)).unwrap();
        assert_eq!(n("~/docs/../a b"), Path::new("/home/ada/a b"));
        assert_eq!(n("sub/file"), Path::new("/tmp/x/sub/file"));
        assert_eq!(n("file:///etc/hosts"), Path::new("/etc/hosts"));
        assert_eq!(breadcrumbs(Path::new("/usr/lib")).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["/", "usr", "lib"]);
        assert!(is_within(Path::new("/usr/lib/a"), Path::new("/usr/lib")) && !is_within(Path::new("/usr/library"), Path::new("/usr/lib")));
        assert!(validate_name("a:b?").is_ok() && validate_name("a/b").is_err());
        assert!(same_volume(Path::new("/"), Path::new("/")));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name.to_ascii_uppercase().as_str() {
            "USERPROFILE" => Some(r"C:\Users\Ada".into()),
            "APPDATA" => Some(r"C:\Users\Ada\AppData\Roaming".into()),
            _ => None,
        }
    }

    fn norm(s: &str) -> String {
        normalize_input(s, Some(Path::new(r"D:\work\proj")), &env, Some(Path::new(r"C:\Users\Ada")))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|e| format!("ERR {e}"))
    }

    #[test]
    fn accepts_common_formats() {
        assert_eq!(norm(r"C:\Windows"), r"C:\Windows");
        assert_eq!(norm("C:/Windows/System32"), r"C:\Windows\System32");
        assert_eq!(norm(r#""C:\Program Files""#), r"C:\Program Files");
        assert_eq!(norm(r"%USERPROFILE%\Documents"), r"C:\Users\Ada\Documents");
        assert_eq!(norm(r"$env:APPDATA\Code"), r"C:\Users\Ada\AppData\Roaming\Code");
        assert_eq!(norm("~/Downloads"), r"C:\Users\Ada\Downloads");
        assert_eq!(norm("~"), r"C:\Users\Ada");
        assert_eq!(norm("file:///C:/My%20Files/a.txt"), r"C:\My Files\a.txt");
        assert_eq!(norm("/c/Users/Ada"), r"C:\Users\Ada");
        assert_eq!(norm("/mnt/d/data"), r"D:\data");
        assert_eq!(norm("/cygdrive/e/x"), r"E:\x");
        assert_eq!(norm("src/main.rs"), r"D:\work\proj\src\main.rs");
        assert_eq!(norm(r"..\other"), r"D:\work\other");
        assert_eq!(norm(r"\temp"), r"D:\temp");
        assert_eq!(norm("C:"), r"C:\");
        assert_eq!(norm(r"\\server\share\dir"), r"\\server\share\dir");
        assert_eq!(norm("%NOPE%\\x"), r"D:\work\proj\%NOPE%\x");
        assert!(norm("   ").starts_with("ERR"));
    }

    #[test]
    fn formats() {
        let p = Path::new(r"C:\Users\Ada\My File.txt");
        assert_eq!(format_path(p, PathFormat::Posix), "/c/Users/Ada/My File.txt");
        assert_eq!(format_path(p, PathFormat::Wsl), "/mnt/c/Users/Ada/My File.txt");
        assert_eq!(format_path(p, PathFormat::Uri), "file:///C:/Users/Ada/My%20File.txt");
        assert_eq!(format_path(p, PathFormat::Escaped), r"C:\\Users\\Ada\\My File.txt");
        assert_eq!(format_path(p, PathFormat::Quoted), r#""C:\Users\Ada\My File.txt""#);
        assert_eq!(format_path(p, PathFormat::NameOnly), "My File.txt");
    }

    #[test]
    fn names() {
        assert!(validate_name("report.pdf").is_ok());
        assert!(validate_name("a:b").is_err());
        assert!(validate_name("CON").is_err());
        assert!(validate_name("con.txt").is_err());
        assert!(validate_name("trailing.").is_err());
        assert!(validate_name("").is_err());
        assert_eq!(split_name("a.tar.gz", false), ("a.tar", ".gz"));
        assert_eq!(split_name(".env", false), (".env", ""));
        assert_eq!(split_name("dir.v2", true), ("dir.v2", ""));
    }

    #[test]
    fn crumbs_and_relations() {
        let c = breadcrumbs(Path::new(r"C:\Users\Ada"));
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].0, "C:");
        assert_eq!(c[0].1, PathBuf::from(r"C:\"));
        assert_eq!(c[2].1, PathBuf::from(r"C:\Users\Ada"));
        assert!(is_within(Path::new(r"C:\a\b"), Path::new(r"c:\A")));
        assert!(!is_within(Path::new(r"C:\ab"), Path::new(r"C:\a")));
        assert!(same_volume(Path::new(r"C:\x"), Path::new(r"c:\y")));
        assert!(!same_volume(Path::new(r"C:\x"), Path::new(r"D:\y")));
    }

    #[test]
    fn unique_names() {
        let dir = std::env::temp_dir().join(format!("cairn-unique-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        std::fs::write(dir.join("a (2).txt"), b"x").unwrap();
        assert_eq!(unique_target(&dir, "a.txt", false), dir.join("a (3).txt"));
        assert_eq!(unique_target(&dir, "b.txt", false), dir.join("b.txt"));
        assert_eq!(unique_target(&dir, "a (2).txt", false), dir.join("a (3).txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
