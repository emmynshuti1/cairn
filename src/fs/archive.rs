//! Archives of every kind behind one interface: ZIP, 7z, RAR, TAR (plain or
//! compressed) and single compressed files. Lists, extracts, creates and
//! changes them. Nothing here touches the original file of a change: the new
//! version is written next to it and swapped in by [`replace`].

use std::collections::HashMap;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sevenz_rust2 as sz;

use super::jobs::Effect;
use super::zip::{self, ZipEntry, ZipWriter};
use super::{rar, recycle};

/// Error text meaning "ask for the password and try again".
pub const NEEDS_PASSWORD: &str = "This archive is protected with a password.";
pub use super::zipcrypt::BAD_PASSWORD;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comp {
    None,
    Gz,
    Bz2,
    Xz,
    Zst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
    Tar(Comp),
    /// One compressed file, like `notes.txt.gz`.
    Single(Comp),
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "ZIP archive",
            Kind::SevenZ => "7z archive",
            Kind::Rar => "RAR archive",
            Kind::Tar(Comp::None) => "TAR archive",
            Kind::Tar(_) => "compressed TAR archive",
            Kind::Single(_) => "compressed file",
        }
    }
    /// Whether Cairn can add, rename and delete items inside.
    pub fn editable(self) -> bool {
        matches!(self, Kind::Zip | Kind::SevenZ | Kind::Tar(Comp::None | Comp::Gz | Comp::Bz2 | Comp::Xz))
    }
}

#[derive(Clone, Debug, Default)]
pub struct ArcEntry {
    /// Full name inside the archive with '/' separators; folders have no
    /// trailing slash.
    pub name: String,
    pub size: u64,
    pub packed: u64,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
    pub encrypted: bool,
    pub zip: Option<Box<ZipEntry>>,
}

/// What the file is, from its first bytes (and, for compressed TARs, its name).
pub fn detect(path: &Path) -> Option<Kind> {
    let mut h = Vec::new();
    std::fs::File::open(path).ok()?.take(264).read_to_end(&mut h).ok()?;
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
        return Some(Kind::Zip);
    }
    if h.starts_with(b"7z\xBC\xAF\x27\x1C") {
        return Some(Kind::SevenZ);
    }
    if rar::is_rar(&h) {
        return Some(Kind::Rar);
    }
    let (comp, short): (Comp, &[&str]) = if h.starts_with(&[0x1F, 0x8B]) {
        (Comp::Gz, &[".tgz", ".taz"])
    } else if h.starts_with(b"BZh") {
        (Comp::Bz2, &[".tbz", ".tbz2"])
    } else if h.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0]) {
        (Comp::Xz, &[".txz"])
    } else if h.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        (Comp::Zst, &[".tzst"])
    } else if h.get(257..262) == Some(b"ustar".as_slice()) || (name.ends_with(".tar") && !h.is_empty()) {
        return Some(Kind::Tar(Comp::None));
    } else {
        return None;
    };
    Some(if name.contains(".tar.") || short.iter().any(|s| name.ends_with(s)) { Kind::Tar(comp) } else { Kind::Single(comp) })
}

/// Whether double-clicking opens the file like a folder. Office documents,
/// programs and other files that happen to be ZIPs open in their own app.
pub fn opens_as_folder(path: &Path) -> bool {
    let name = path.to_string_lossy().to_lowercase();
    let known = [".zip", ".7z", ".rar", ".cbz", ".cbr", ".tar", ".tgz", ".tbz", ".tbz2", ".txz", ".tzst", ".gz", ".bz2", ".xz", ".zst"];
    known.iter().any(|e| name.ends_with(e)) && detect(path).is_some()
}

/// A relative path that is safe to create, or None for names that would
/// leave the folder or mean something special to the system.
pub fn safe_relative(name: &str) -> Option<PathBuf> {
    if name.starts_with(['/', '\\']) {
        return None;
    }
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." || super::paths::validate_name(part).is_err() {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() { None } else { Some(out) }
}

fn reader(path: &Path, comp: Comp) -> Result<Box<dyn Read>, String> {
    let f = BufReader::with_capacity(256 * 1024, std::fs::File::open(path).map_err(|e| e.to_string())?);
    Ok(match comp {
        Comp::None => Box::new(f),
        Comp::Gz => Box::new(flate2::read::MultiGzDecoder::new(f)),
        Comp::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(f)),
        Comp::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(f, true, 1 << 20)),
        Comp::Zst => Box::new(ruzstd::decoding::StreamingDecoder::new(f).map_err(|e| e.to_string())?),
    })
}

fn sz_error(e: sz::Error, password: Option<&str>) -> String {
    match e {
        sz::Error::PasswordRequired => NEEDS_PASSWORD.into(),
        sz::Error::MaybeBadPassword(_) => if password.is_some() { BAD_PASSWORD } else { NEEDS_PASSWORD }.into(),
        sz::Error::ChecksumVerificationFailed | sz::Error::NextHeaderCrcMismatch if password.is_some() => BAD_PASSWORD.into(),
        sz::Error::Io(e, _) => e.to_string(),
        e => format!("This 7z archive can't be read: {e}"),
    }
}

fn sz_time(has: bool, t: sz::NtTime) -> Option<SystemTime> {
    let v: u64 = t.into();
    if !has {
        return None;
    }
    v.checked_sub(116_444_736_000_000_000).map(|t| UNIX_EPOCH + Duration::from_nanos(t.saturating_mul(100)))
}

fn clean(name: &str) -> String {
    name.replace('\\', "/").trim_end_matches('/').to_string()
}

fn tar_name(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim_start_matches("./").trim_end_matches('/').to_string()
}

fn tar_time(h: &tar::Header) -> Option<SystemTime> {
    h.mtime().ok().map(|s| UNIX_EPOCH + Duration::from_secs(s.min(1 << 36)))
}

fn single_name(path: &Path) -> String {
    let n = super::entry::display_name(path);
    super::paths::split_name(&n, false).0.to_string()
}

/// Lists everything in the archive.
pub fn list(path: &Path, password: Option<&str>) -> Result<Vec<ArcEntry>, String> {
    match detect(path).ok_or("Cairn doesn't know this archive format.")? {
        Kind::Zip => {
            let one = |z: ZipEntry| ArcEntry { name: z.name.trim_end_matches('/').to_string(), size: z.size, packed: z.compressed, modified: z.modified, is_dir: z.is_dir, encrypted: z.encrypted, zip: Some(Box::new(z)) };
            Ok(zip::list(path)?.into_iter().map(one).filter(|e| !e.name.is_empty()).collect())
        }
        Kind::Rar => rar::list(path),
        Kind::SevenZ => {
            let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let a = sz::Archive::read(&mut f, &sz::Password::new(password.unwrap_or(""))).map_err(|e| sz_error(e, password))?;
            let one = |(i, e): (usize, &sz::ArchiveEntry)| ArcEntry { name: clean(&e.name), size: e.size, packed: e.compressed_size, modified: sz_time(e.has_last_modified_date, e.last_modified_date), is_dir: e.is_directory, encrypted: a.is_file_encrypted(i), zip: None };
            Ok(a.files.iter().enumerate().filter(|(_, e)| !e.is_anti_item).map(one).collect())
        }
        Kind::Tar(c) => {
            let mut t = tar::Archive::new(reader(path, c)?);
            let mut out = Vec::new();
            for e in t.entries().map_err(|e| e.to_string())? {
                let e = e.map_err(|e| format!("This TAR archive is damaged: {e}"))?;
                let kind = e.header().entry_type();
                let name = tar_name(&e.path_bytes());
                if name.is_empty() || !(kind.is_file() || kind.is_dir() || kind.is_symlink() || kind.is_hard_link() || kind.is_contiguous() || kind.is_gnu_sparse()) {
                    continue;
                }
                out.push(ArcEntry { name, size: e.size(), packed: e.size(), modified: tar_time(e.header()), is_dir: kind.is_dir(), ..Default::default() });
                if out.len() >= 2_000_000 {
                    break;
                }
            }
            Ok(out)
        }
        Kind::Single(c) => {
            let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
            let mut size = 0;
            if c == Comp::Gz {
                // The last four bytes hold the size (for files under 4 GB).
                let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
                let mut b = [0u8; 4];
                if f.seek(SeekFrom::End(-4)).and_then(|_| f.read_exact(&mut b)).is_ok() {
                    size = u32::from_le_bytes(b) as u64;
                }
            }
            Ok(vec![ArcEntry { name: single_name(path), size, packed: md.len(), modified: md.modified().ok(), ..Default::default() }])
        }
    }
}

/// One child of a folder inside the archive.
pub struct Child {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Immediate children of `dir` ("" = root; otherwise "a/b/"). Folders that
/// only exist through their files' paths are included; folder sizes add up.
pub fn children(entries: &[ArcEntry], dir: &str) -> Vec<Child> {
    let mut out: Vec<Child> = Vec::new();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for e in entries {
        let Some(rest) = e.name.strip_prefix(dir).filter(|r| !r.is_empty()) else { continue };
        let (name, inside) = match rest.split_once('/') {
            Some((folder, _)) => (folder, true),
            None => (rest, false),
        };
        let is_dir = inside || e.is_dir;
        let i = *seen.entry(name).or_insert_with(|| {
            out.push(Child { name: name.to_string(), is_dir, size: 0, modified: e.modified });
            out.len() - 1
        });
        out[i].is_dir |= is_dir;
        out[i].size += e.size;
        if !inside {
            out[i].modified = e.modified;
        }
    }
    out
}

struct Limited<'a> {
    out: &'a mut dyn Write,
    left: u64,
    cancel: &'a AtomicBool,
}

impl Write for Limited<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Cancelled"));
        }
        self.left = self.left.checked_sub(b.len() as u64).ok_or_else(|| std::io::Error::other("This file is too large to open here."))?;
        self.out.write_all(b)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

fn copy(from: &mut dyn Read, to: &mut dyn Write, cancel: &AtomicBool) -> Result<u64, String> {
    std::io::copy(from, &mut Limited { out: to, left: u64::MAX, cancel }).map_err(|e| e.to_string())
}

/// Writes one file of the archive to `out`, at most `limit` bytes.
pub fn extract_one(path: &Path, entry: &ArcEntry, password: Option<&str>, out: &mut dyn Write, limit: u64, cancel: &AtomicBool) -> Result<u64, String> {
    let mut out = Limited { out, left: limit, cancel };
    let gone = || format!("\"{}\" isn't in the archive any more.", entry.name);
    match detect(path).ok_or("Cairn doesn't know this archive format.")? {
        Kind::Zip => zip::extract_with(path, entry.zip.as_ref().ok_or_else(gone)?, password, &mut out, limit, cancel),
        Kind::Rar => rar::extract_one(path, &entry.name, password, &mut out, cancel),
        Kind::SevenZ => {
            let mut r = sz::ArchiveReader::open(path, sz::Password::new(password.unwrap_or(""))).map_err(|e| sz_error(e, password))?;
            let mut result = Err(gone());
            let walk = r.for_each_entries_with_decision(|e, data| {
                if e.is_directory || clean(&e.name) != entry.name {
                    return Ok(sz::EntryDecision::Continue);
                }
                result = std::io::copy(data, &mut out).map_err(|e| e.to_string());
                // Going on checks the file's checksum.
                Ok(if result.is_ok() { sz::EntryDecision::SkipBlock } else { sz::EntryDecision::Stop })
            });
            if entry.encrypted && (walk.is_err() || result.is_err()) && !cancel.load(Ordering::Relaxed) {
                // A wrong password shows up as data that makes no sense.
                return Err(if password.is_some() { BAD_PASSWORD } else { NEEDS_PASSWORD }.into());
            }
            walk.map_err(|e| sz_error(e, password))?;
            result
        }
        Kind::Tar(c) => {
            let mut t = tar::Archive::new(reader(path, c)?);
            for e in t.entries().map_err(|e| e.to_string())? {
                let mut e = e.map_err(|e| e.to_string())?;
                if tar_name(&e.path_bytes()) == entry.name {
                    return std::io::copy(&mut e, &mut out).map_err(|e| e.to_string());
                }
            }
            Err(gone())
        }
        Kind::Single(c) => std::io::copy(&mut reader(path, c)?, &mut out).map_err(|e| e.to_string()),
    }
}

fn save(target: &Path, modified: Option<SystemTime>, write: impl FnOnce(&mut dyn Write) -> Result<u64, String>) -> Result<(), String> {
    if let Some(p) = target.parent() {
        std::fs::create_dir_all(super::paths::to_long(p)).map_err(|e| e.to_string())?;
    }
    let long = super::paths::to_long(target);
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(&long).map_err(|e| super::listing::short_error(&e))?;
    let mut w = std::io::BufWriter::with_capacity(256 * 1024, f);
    let r = write(&mut w).and_then(|_| w.flush().map_err(|e| e.to_string()));
    if r.is_ok() {
        if let Some(t) = modified {
            let _ = w.get_ref().set_modified(t);
        }
    } else {
        drop(w);
        let _ = std::fs::remove_file(&long); // never leave half a file
    }
    r
}

/// Extracts every entry for which `target` gives a path. Existing files are
/// never overwritten. Returns the number of files and the problems. A wrong
/// or missing password stops everything.
pub fn extract_many(path: &Path, entries: &[ArcEntry], password: Option<&str>, target: &dyn Fn(&ArcEntry) -> Option<PathBuf>, progress: &mut dyn FnMut(&str, u64), cancel: &AtomicBool) -> Result<(u64, Vec<String>), String> {
    let mut wanted: HashMap<String, PathBuf> = HashMap::new();
    for e in entries {
        let Some(t) = target(e) else { continue };
        if e.is_dir {
            let _ = std::fs::create_dir_all(super::paths::to_long(&t));
        } else {
            wanted.insert(e.name.clone(), t);
        }
    }
    let mut done = 0u64;
    let mut errors = Vec::new();
    let stop = |m: &str| m == NEEDS_PASSWORD || m == BAD_PASSWORD || m == "Cancelled";
    match detect(path).ok_or("Cairn doesn't know this archive format.")? {
        Kind::Zip => {
            for e in entries {
                let (Some(z), Some(t)) = (&e.zip, wanted.remove(&e.name)) else { continue };
                progress(&e.name, e.size);
                match save(&t, e.modified, |w| zip::extract_with(path, z, password, w, u64::MAX, cancel)) {
                    Ok(()) => done += 1,
                    Err(m) if stop(&m) => return Err(m),
                    Err(m) => errors.push(format!("{}: {m}", e.name)),
                }
            }
        }
        Kind::SevenZ => {
            let locked = entries.iter().any(|e| e.encrypted);
            if locked && password.is_none() {
                return Err(NEEDS_PASSWORD.into());
            }
            let mut r = sz::ArchiveReader::open(path, sz::Password::new(password.unwrap_or(""))).map_err(|e| sz_error(e, password))?;
            let mut fatal: Option<String> = None;
            let walk = r.for_each_entries(|e, data| {
                let name = clean(&e.name);
                let Some(t) = wanted.remove(&name) else { return Ok(true) };
                progress(&name, e.size);
                let existed = super::paths::exists_no_follow(&t);
                match save(&t, sz_time(e.has_last_modified_date, e.last_modified_date), |w| copy(data, w, cancel)) {
                    Ok(()) => done += 1,
                    Err(m) if stop(&m) || (locked && !existed) => {
                        fatal = Some(if locked && m != "Cancelled" { BAD_PASSWORD.into() } else { m });
                        return Err(sz::Error::Other("stopped".into()));
                    }
                    Err(m) => errors.push(format!("{name}: {m}")),
                }
                Ok(true)
            });
            if let Some(f) = fatal {
                return Err(f);
            }
            walk.map_err(|e| sz_error(e, password))?;
            // Empty files have no data and may not be visited.
            for e in entries.iter().filter(|e| e.size == 0) {
                if let Some(t) = wanted.remove(&e.name) {
                    match save(&t, e.modified, |_| Ok(0)) {
                        Ok(()) => done += 1,
                        Err(m) => errors.push(format!("{}: {m}", e.name)),
                    }
                }
            }
        }
        Kind::Tar(c) => {
            let mut t = tar::Archive::new(reader(path, c)?);
            let mut links: Vec<(PathBuf, String, bool)> = Vec::new();
            for e in t.entries().map_err(|e| e.to_string())? {
                let mut e = e.map_err(|e| format!("This TAR archive is damaged: {e}"))?;
                let name = tar_name(&e.path_bytes());
                let kind = e.header().entry_type();
                let Some(to) = wanted.get(&name).filter(|_| !kind.is_dir()).cloned() else { continue };
                progress(&name, e.size());
                if kind.is_symlink() || kind.is_hard_link() {
                    links.push((to, String::from_utf8_lossy(&e.link_name_bytes().unwrap_or_default()).into_owned(), kind.is_hard_link()));
                    continue;
                }
                let modified = tar_time(e.header());
                #[cfg(unix)]
                let mode = e.header().mode().unwrap_or(0o644);
                match save(&to, modified, |w| copy(&mut e, w, cancel)) {
                    Ok(()) => {
                        done += 1;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(mode & 0o777));
                        }
                    }
                    Err(m) if stop(&m) => return Err(m),
                    Err(m) => errors.push(format!("{name}: {m}")),
                }
            }
            for (to, dest, hard) in links {
                match make_link(&to, &dest, hard, &wanted) {
                    Ok(()) => done += 1,
                    Err(m) => errors.push(format!("{}: {m}", super::entry::display_name(&to))),
                }
            }
        }
        Kind::Single(c) => {
            if let Some((name, t)) = wanted.into_iter().next() {
                progress(&name, 0);
                let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                let mut src = reader(path, c)?;
                save(&t, modified, |w| copy(&mut src, w, cancel))?;
                done = 1;
            }
        }
        Kind::Rar => {
            let Some(parent) = wanted.values().next().and_then(|t| t.ancestors().skip(1).find(|p| p.is_dir())).map(Path::to_path_buf) else { return Ok((0, errors)) };
            let tmp = rar::TempDir::new(&parent)?;
            progress("Unpacking…", 0);
            rar::unpack(path, password, &tmp.0, cancel)?;
            for (name, t) in wanted {
                let Some(from) = safe_relative(&name).map(|r| tmp.0.join(r)) else { continue };
                // Only plain files are taken over, never links out of the folder.
                let moved = if !std::fs::symlink_metadata(&from).map(|m| m.is_file()).unwrap_or(false) {
                    Err("missing".to_string())
                } else if super::paths::exists_no_follow(&t) {
                    Err("already exists".to_string())
                } else {
                    t.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::rename(&from, &t)).map_err(|e| e.to_string())
                };
                match moved {
                    Ok(()) => done += 1,
                    Err(m) => errors.push(format!("{name}: {m}")),
                }
            }
        }
    }
    Ok((done, errors))
}

/// Recreates a link from a TAR archive if it stays inside what was extracted.
fn make_link(to: &Path, dest: &str, hard: bool, wanted: &HashMap<String, PathBuf>) -> Result<(), String> {
    if hard {
        let src = wanted.get(&tar_name(dest.as_bytes())).filter(|p| p.is_file()).ok_or("links to a file that wasn't extracted")?;
        if super::paths::exists_no_follow(to) {
            return Err("already exists".into());
        }
        return std::fs::copy(src, to).map(|_| ()).map_err(|e| e.to_string());
    }
    #[cfg(unix)]
    {
        // Only links to something in the same folder or below it.
        if dest.starts_with('/') || dest.split('/').any(|p| p == "..") {
            return Err(format!("link to \"{dest}\" left out (it points outside its folder)"));
        }
        if let Some(p) = to.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        std::os::unix::fs::symlink(dest, to).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    Err(format!("link to \"{dest}\" left out"))
}

// ---- creating and changing -----------------------------------------------------

/// A file or folder to put in an archive under `name`.
struct Source {
    path: PathBuf,
    name: String,
    md: std::fs::Metadata,
}

/// Everything under `root`, parents first. Links are left out, so nothing
/// outside the chosen folders ends up in an archive.
fn gather(root: &Path, name: &str, out: &mut Vec<Source>, cancel: &AtomicBool) -> Result<(), String> {
    let fail = |p: &Path, e: &std::io::Error| format!("\"{}\": {}", super::entry::display_name(p), super::listing::short_error(e));
    let mut stack = vec![(root.to_path_buf(), name.to_string())];
    while let Some((path, name)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let long = super::paths::to_long(&path);
        let md = std::fs::symlink_metadata(&long).map_err(|e| fail(&path, &e))?;
        if md.file_type().is_symlink() || (md.is_dir() && super::entry::attributes(&md) & super::entry::ATTR_REPARSE != 0) {
            continue;
        }
        if md.is_dir() {
            let mut kids: Vec<_> = std::fs::read_dir(&long).map_err(|e| fail(&path, &e))?.flatten().map(|e| e.file_name()).collect();
            kids.sort();
            for k in kids.into_iter().rev() {
                stack.push((path.join(&k), format!("{name}/{}", k.to_string_lossy())));
            }
        }
        out.push(Source { path, name, md });
    }
    Ok(())
}

/// Number of files and bytes that [`create`] would pack.
pub fn measure(sources: &[PathBuf]) -> (u64, u64) {
    let mut v = Vec::new();
    for s in sources {
        let _ = gather(s, "x", &mut v, &AtomicBool::new(false));
    }
    v.iter().filter(|s| s.md.is_file()).fold((0, 0), |(n, b), s| (n + 1, b + s.md.len()))
}

#[cfg(unix)]
fn external_attrs(md: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    md.permissions().mode() << 16
}

#[cfg(not(unix))]
fn external_attrs(md: &std::fs::Metadata) -> u32 {
    super::entry::attributes(md) & 0x27
}

type Out = std::io::BufWriter<std::fs::File>;

enum Packer {
    Gz(flate2::write::GzEncoder<Out>),
    Bz2(bzip2::write::BzEncoder<Out>),
    Xz(Box<lzma_rust2::XzWriter<Out>>),
    Plain(Out),
}

impl Packer {
    fn new(path: &Path, comp: Comp) -> Result<Packer, String> {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| e.to_string())?;
        let f = std::io::BufWriter::with_capacity(256 * 1024, f);
        Ok(match comp {
            Comp::None => Packer::Plain(f),
            Comp::Gz => Packer::Gz(flate2::write::GzEncoder::new(f, flate2::Compression::default())),
            Comp::Bz2 => Packer::Bz2(bzip2::write::BzEncoder::new(f, bzip2::Compression::best())),
            Comp::Xz => Packer::Xz(Box::new(lzma_rust2::XzWriter::new(f, lzma_rust2::XzOptions::with_preset(6)).map_err(|e| e.to_string())?)),
            Comp::Zst => return Err("Cairn can open .zst archives but not create them.".into()),
        })
    }

    fn finish(self) -> std::io::Result<()> {
        let mut f = match self {
            Packer::Plain(f) => f,
            Packer::Gz(g) => g.finish()?,
            Packer::Bz2(b) => b.finish()?,
            Packer::Xz(x) => x.finish()?,
        };
        f.flush()?;
        f.get_ref().sync_all()
    }

    fn inner(&mut self) -> &mut dyn Write {
        match self {
            Packer::Plain(w) => w,
            Packer::Gz(w) => w,
            Packer::Bz2(w) => w,
            Packer::Xz(w) => w,
        }
    }
}

impl Write for Packer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.inner().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner().flush()
    }
}

/// Reports progress and stops when cancelled while a file is read.
struct Watched<'a, R> {
    inner: R,
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(u64),
}

impl<R: Read> Read for Watched<'_, R> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Cancelled"));
        }
        let n = self.inner.read(b)?;
        (self.progress)(n as u64);
        Ok(n)
    }
}

enum Writer {
    Zip(ZipWriter),
    SevenZ(Box<sz::ArchiveWriter<std::fs::File>>),
    Tar(Box<tar::Builder<Packer>>),
}

impl Writer {
    fn new(path: &Path, kind: Kind, password: Option<&str>) -> Result<Writer, String> {
        Ok(match kind {
            Kind::Zip => Writer::Zip(ZipWriter::create(path)?),
            Kind::SevenZ => {
                let f = std::fs::OpenOptions::new().write(true).read(true).create_new(true).open(path).map_err(|e| e.to_string())?;
                let mut w = sz::ArchiveWriter::new(f).map_err(|e| e.to_string())?;
                let mut methods: Vec<sz::EncoderConfiguration> = Vec::new();
                if let Some(p) = password {
                    let mut o = sz::encoder_options::AesEncoderOptions::new(sz::Password::new(p));
                    o.num_cycles_power = 19; // as many rounds as 7-Zip uses
                    methods.push(o.into());
                    w.set_encrypt_header(true);
                }
                methods.push(sz::encoder_options::Lzma2Options::from_level(5).into());
                w.set_content_methods(methods);
                Writer::SevenZ(Box::new(w))
            }
            Kind::Tar(c) => Writer::Tar(Box::new(tar::Builder::new(Packer::new(path, c)?))),
            _ => return Err(format!("Cairn can't write a {}.", kind.label())),
        })
    }

    fn mkdir(&mut self, name: &str, md: Option<&std::fs::Metadata>) -> Result<(), String> {
        let modified = md.and_then(|m| m.modified().ok()).or_else(|| Some(SystemTime::now()));
        match self {
            Writer::Zip(z) => z.add_dir(name, modified),
            Writer::SevenZ(w) => {
                let mut e = sz::ArchiveEntry::new_directory(name);
                if let Some(t) = modified.and_then(|t| sz::NtTime::try_from(t).ok()) {
                    (e.last_modified_date, e.has_last_modified_date) = (t, true);
                }
                w.push_archive_entry::<&[u8]>(e, None).map(|_| ()).map_err(|e| e.to_string())
            }
            Writer::Tar(t) => {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Directory);
                h.set_mode(0o755);
                h.set_size(0);
                h.set_mtime(modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default().as_secs());
                t.append_data(&mut h, format!("{name}/"), std::io::empty()).map_err(|e| e.to_string())
            }
        }
    }

    fn add(&mut self, s: &Source, password: Option<&str>, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        let fail = |e: String| if cancel.load(Ordering::Relaxed) { "Cancelled".into() } else { format!("\"{}\": {e}", s.name) };
        if s.md.is_dir() {
            return self.mkdir(&s.name, Some(&s.md)).map_err(fail);
        }
        let f = std::fs::File::open(super::paths::to_long(&s.path)).map_err(|e| fail(super::listing::short_error(&e)))?;
        let f = BufReader::with_capacity(256 * 1024, f);
        match self {
            Writer::Zip(z) => z.add_file(&s.name, s.md.modified().ok(), s.md.len(), external_attrs(&s.md), &mut { f }, password, cancel, progress),
            Writer::SevenZ(w) => w.push_archive_entry(sz::ArchiveEntry::from_path(&s.path, s.name.clone()), Some(Watched { inner: f, cancel, progress })).map(|_| ()).map_err(|e| e.to_string()),
            Writer::Tar(t) => {
                let mut h = tar::Header::new_gnu();
                h.set_metadata(&s.md);
                // Exactly as many bytes as promised, even if the file changes.
                let len = s.md.len();
                h.set_size(len);
                t.append_data(&mut h, &s.name, Watched { inner: f.take(len), cancel, progress }).map_err(|e| e.to_string())
            }
        }
        .map_err(fail)
    }

    fn finish(self) -> Result<(), String> {
        match self {
            Writer::Zip(z) => z.finish(),
            Writer::SevenZ(w) => w.finish().and_then(|f| f.sync_all()).map_err(|e| e.to_string()),
            Writer::Tar(t) => t.into_inner().and_then(|p| p.finish()).map_err(|e| e.to_string()),
        }
    }
}

/// A file name next to `path` for work in progress.
fn partial(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    (0..).map(|i| path.with_file_name(format!("{name}.{i}.part"))).find(|p| !super::paths::exists_no_follow(p)).expect("a free name")
}

/// Runs `write` on a temporary file next to `path`; removes it on failure.
fn write_partial(path: &Path, write: impl FnOnce(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
    let tmp = partial(path);
    write(&tmp).map(|_| tmp.clone()).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Packs `sources` (each under its own name) into the new archive `dest`.
/// Returns the number of files. Nothing is left behind after a failure.
pub fn create(dest: &Path, kind: Kind, sources: &[PathBuf], password: Option<&str>, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<u64, String> {
    if super::paths::exists_no_follow(dest) {
        return Err(format!("\"{}\" already exists.", super::entry::display_name(dest)));
    }
    let mut all = Vec::new();
    for s in sources {
        gather(s, &super::entry::display_name(s).replace(['\\', ':'], ""), &mut all, cancel)?;
    }
    let tmp = write_partial(dest, |tmp| {
        let mut w = Writer::new(tmp, kind, password)?;
        for s in &all {
            w.add(s, password, cancel, progress)?;
        }
        w.finish()
    })?;
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(all.iter().filter(|s| s.md.is_file()).count() as u64)
}

/// Changes to make inside an archive. Names are full names in the archive; a
/// folder's name stands for everything in it.
#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub remove: Vec<String>,
    pub rename: Vec<(String, String)>,
    pub add: Vec<(PathBuf, String)>,
    pub mkdir: Vec<String>,
}

impl Edit {
    /// The entry's name afterwards; None if it is removed.
    fn map(&self, name: &str) -> Option<String> {
        let within = |dir: &str| name == dir || name.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
        if self.remove.iter().any(|r| within(r)) {
            return None;
        }
        Some(match self.rename.iter().find(|(from, _)| within(from)) {
            Some((from, to)) => format!("{to}{}", &name[from.len()..]),
            None => name.to_string(),
        })
    }
}

/// Writes the changed archive to a new file next to the old one and returns
/// its path; [`replace`] then puts it in place.
pub fn edit(path: &Path, change: &Edit, password: Option<&str>, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<PathBuf, String> {
    let kind = detect(path).ok_or("Cairn doesn't know this archive format.")?;
    if !kind.editable() {
        return Err(format!("Cairn can't change a {}. Extract it, or convert it to ZIP first.", kind.label()));
    }
    let entries = list(path, password)?;
    let locked = entries.iter().any(|e| e.encrypted);
    if locked {
        // Check the password before mixing in entries with another one.
        let pw = password.ok_or(NEEDS_PASSWORD)?;
        if let Some(e) = entries.iter().filter(|e| e.encrypted).min_by_key(|e| e.size) {
            extract_one(path, e, Some(pw), &mut std::io::sink(), u64::MAX, cancel)?;
        }
    }
    let lock = password.filter(|_| locked);
    let mut add = Vec::new();
    for (p, n) in &change.add {
        gather(p, n, &mut add, cancel)?;
    }
    write_partial(path, |tmp| {
        let mut w = Writer::new(tmp, kind, lock)?;
        match &mut w {
            Writer::Zip(z) => {
                for e in &entries {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Cancelled".into());
                    }
                    let (Some(name), Some(src)) = (change.map(&e.name), &e.zip) else { continue };
                    z.copy_entry(path, src, &if e.is_dir { format!("{name}/") } else { name })?;
                    progress(e.size);
                }
            }
            Writer::SevenZ(out) => {
                let mut r = sz::ArchiveReader::open(path, sz::Password::new(password.unwrap_or(""))).map_err(|e| sz_error(e, password))?;
                let mut seen = std::collections::HashSet::new();
                r.for_each_entries(|e, data| {
                    let name = clean(&e.name);
                    seen.insert(name.clone());
                    if let Some(new) = change.map(&name) {
                        let entry = sz::ArchiveEntry { name: new, ..e.clone() };
                        out.push_archive_entry(entry, if e.is_directory { None } else { Some(Watched { inner: data, cancel, progress }) })?;
                    }
                    Ok(true)
                })
                .map_err(|e| if cancel.load(Ordering::Relaxed) { "Cancelled".into() } else { sz_error(e, password) })?;
                // Folders and empty files have no data and may not be visited.
                for e in entries.iter().filter(|e| !seen.contains(&e.name)) {
                    let Some(new) = change.map(&e.name) else { continue };
                    let entry = if e.is_dir { sz::ArchiveEntry::new_directory(&new) } else { sz::ArchiveEntry::new_file(&new) };
                    out.push_archive_entry::<&[u8]>(entry, None).map_err(|e| e.to_string())?;
                }
            }
            Writer::Tar(out) => {
                let Kind::Tar(c) = kind else { unreachable!("the writer follows the kind") };
                let mut t = tar::Archive::new(reader(path, c)?);
                for e in t.entries().map_err(|e| e.to_string())? {
                    let mut e = e.map_err(|e| e.to_string())?;
                    let name = tar_name(&e.path_bytes());
                    let Some(new) = change.map(&name).filter(|_| !name.is_empty()) else { continue };
                    let mut h = e.header().clone();
                    let kind = h.entry_type();
                    if kind.is_symlink() || kind.is_hard_link() {
                        let l = String::from_utf8_lossy(&e.link_name_bytes().unwrap_or_default()).into_owned();
                        let l = if kind.is_hard_link() { change.map(&tar_name(l.as_bytes())).unwrap_or(l) } else { l };
                        out.append_link(&mut h, &new, l).map_err(|e| e.to_string())?;
                        continue;
                    }
                    h.set_size(e.size());
                    let new = if kind.is_dir() { format!("{new}/") } else { new };
                    out.append_data(&mut h, new, Watched { inner: &mut e, cancel, progress }).map_err(|e| e.to_string())?;
                }
            }
        }
        for d in &change.mkdir {
            w.mkdir(d, None)?;
        }
        for s in &add {
            w.add(s, lock, cancel, progress)?;
        }
        w.finish()
    })
}

/// Swaps the new version in. The old one goes to the Recycle Bin, so the
/// change can be undone; where there is none, it is kept as a `.bak` file.
pub fn replace(path: &Path, new: &Path) -> Result<Vec<Effect>, String> {
    let at = SystemTime::now();
    if recycle::has_recycle_bin(path) {
        recycle::send_to_recycle_bin(&[path.to_path_buf()]).inspect_err(|_| {
            let _ = std::fs::remove_file(new);
        })?;
        std::fs::rename(new, path).map_err(|e| format!("The changed archive is here: {} ({e})", new.display()))?;
        return Ok(vec![Effect::Created(path.to_path_buf()), Effect::Replaced { target: path.to_path_buf(), at, recyclable: true }]);
    }
    let name = format!("{}.bak", super::entry::display_name(path));
    let backup = super::paths::unique_target(path.parent().unwrap_or(Path::new("")), &name, false);
    std::fs::rename(path, &backup).map_err(|e| e.to_string())?;
    std::fs::rename(new, path).map_err(|e| e.to_string())?;
    Ok(vec![Effect::Created(path.to_path_buf()), Effect::Moved { from: path.to_path_buf(), to: backup }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cairn-arc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/inner/empty")).unwrap();
        std::fs::write(d.join("src/readme.txt"), "hello archive").unwrap();
        std::fs::write(d.join("src/inner/big.bin"), (0..300_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        std::fs::write(d.join("src/inner/empty.txt"), "").unwrap();
        std::fs::write(d.join("extra.txt"), "added later").unwrap();
        d
    }

    static NO: AtomicBool = AtomicBool::new(false);

    fn read(path: &Path, name: &str, pw: Option<&str>) -> Result<Vec<u8>, String> {
        let l = list(path, pw)?;
        let e = l.iter().find(|e| e.name == name).ok_or_else(|| format!("{name} not in {:?}", l.iter().map(|e| &e.name).collect::<Vec<_>>()))?;
        let mut v = Vec::new();
        extract_one(path, e, pw, &mut v, u64::MAX, &NO)?;
        Ok(v)
    }

    const KINDS: [(&str, Kind); 6] = [
        ("a.zip", Kind::Zip),
        ("a.7z", Kind::SevenZ),
        ("a.tar", Kind::Tar(Comp::None)),
        ("a.tar.gz", Kind::Tar(Comp::Gz)),
        ("a.tar.bz2", Kind::Tar(Comp::Bz2)),
        ("a.tar.xz", Kind::Tar(Comp::Xz)),
    ];

    #[test]
    fn every_format_can_be_created_read_changed_and_extracted() {
        let d = dir("all");
        let big = std::fs::read(d.join("src/inner/big.bin")).unwrap();
        for (file, kind) in KINDS {
            let a = d.join(file);
            let mut bytes = 0;
            assert_eq!(create(&a, kind, &[d.join("src")], None, &NO, &mut |n| bytes += n).unwrap(), 3, "{file}");
            assert!(bytes >= big.len() as u64);
            assert_eq!(detect(&a), Some(kind), "{file}");
            assert!(opens_as_folder(&a));
            assert_eq!(read(&a, "src/readme.txt", None).unwrap(), b"hello archive", "{file}");
            assert!(read(&a, "src/inner/big.bin", None).unwrap() == big, "{file}");
            let l = list(&a, None).unwrap();
            let kids = children(&l, "src/");
            assert_eq!(kids.len(), 2, "{file}");
            assert!(kids.iter().any(|c| c.name == "inner" && c.is_dir && c.size == big.len() as u64), "{file}");
            assert!(l.iter().any(|e| e.name == "src/inner/empty" && e.is_dir), "{file}");
            assert!(l.iter().find(|e| e.name == "src/readme.txt").unwrap().modified.is_some(), "{file}");
            // Change it: rename a folder, delete a file, add a file and a folder.
            let ch = Edit { remove: vec!["src/readme.txt".into()], rename: vec![("src/inner".into(), "src/renamed".into())], add: vec![(d.join("extra.txt"), "src/extra.txt".into())], mkdir: vec!["fresh".into()] };
            let new = edit(&a, &ch, None, &NO, &mut |_| {}).unwrap();
            std::fs::rename(&new, &a).unwrap();
            let names: Vec<String> = list(&a, None).unwrap().into_iter().map(|e| e.name).collect();
            assert!(!names.iter().any(|n| n == "src/readme.txt" || n.starts_with("src/inner")), "{file}: {names:?}");
            assert!(names.contains(&"fresh".to_string()) && names.contains(&"src/renamed/empty.txt".to_string()), "{file}: {names:?}");
            assert!(read(&a, "src/renamed/big.bin", None).unwrap() == big, "{file}");
            assert_eq!(read(&a, "src/extra.txt", None).unwrap(), b"added later", "{file}");
            // Extract everything.
            let out = d.join(format!("out-{}", file.replace('.', "-")));
            let l = list(&a, None).unwrap();
            let to = |e: &ArcEntry| safe_relative(&e.name).map(|r| out.join(r));
            let (n, errors) = extract_many(&a, &l, None, &to, &mut |_, _| {}, &NO).unwrap();
            assert_eq!((n, errors.len()), (3, 0), "{file}: {errors:?}");
            assert!(std::fs::read(out.join("src/renamed/big.bin")).unwrap() == big);
            assert!(out.join("fresh").is_dir());
            // A second time nothing is overwritten.
            let (n, errors) = extract_many(&a, &l, None, &to, &mut |_, _| {}, &NO).unwrap();
            assert_eq!((n, errors.len()), (0, 3), "{file}: {errors:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn passwords_protect_and_open() {
        let d = dir("pw");
        for (file, kind) in &KINDS[..2] {
            let a = d.join(file);
            create(&a, *kind, &[d.join("src")], Some("pässword 1"), &NO, &mut |_| {}).unwrap();
            assert_eq!(read(&a, "src/readme.txt", None).unwrap_err(), NEEDS_PASSWORD, "{file}");
            assert_eq!(read(&a, "src/readme.txt", Some("wrong")).unwrap_err(), BAD_PASSWORD, "{file}");
            assert_eq!(read(&a, "src/readme.txt", Some("pässword 1")).unwrap(), b"hello archive", "{file}");
            // Added files are protected too, old ones stay readable.
            let ch = Edit { add: vec![(d.join("extra.txt"), "extra.txt".into())], ..Default::default() };
            assert_eq!(edit(&a, &ch, None, &NO, &mut |_| {}).unwrap_err(), NEEDS_PASSWORD);
            assert_eq!(edit(&a, &ch, Some("other"), &NO, &mut |_| {}).unwrap_err(), BAD_PASSWORD);
            let new = edit(&a, &ch, Some("pässword 1"), &NO, &mut |_| {}).unwrap();
            std::fs::rename(&new, &a).unwrap();
            assert!(list(&a, Some("pässword 1")).unwrap().iter().filter(|e| !e.is_dir && e.size > 0).all(|e| e.encrypted), "{file}");
            assert_eq!(read(&a, "extra.txt", Some("pässword 1")).unwrap(), b"added later");
            assert_eq!(read(&a, "src/readme.txt", Some("pässword 1")).unwrap(), b"hello archive");
            let l = list(&a, Some("pässword 1")).unwrap();
            let out = d.join("locked-out");
            let to = |e: &ArcEntry| safe_relative(&e.name).map(|r| out.join(r));
            assert!(extract_many(&a, &l, Some("bad"), &to, &mut |_, _| {}, &NO).is_err(), "{file}");
            assert_eq!(extract_many(&a, &l, Some("pässword 1"), &to, &mut |_, _| {}, &NO).unwrap().1.len(), 0, "{file}");
            std::fs::remove_dir_all(&out).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn single_files_and_cancelling() {
        let d = dir("one");
        let a = d.join("notes.txt.gz");
        let mut g = flate2::write::GzEncoder::new(std::fs::File::create(&a).unwrap(), flate2::Compression::fast());
        g.write_all(b"just one file").unwrap();
        g.finish().unwrap();
        assert_eq!(detect(&a), Some(Kind::Single(Comp::Gz)));
        let l = list(&a, None).unwrap();
        assert_eq!((l[0].name.as_str(), l[0].size), ("notes.txt", 13));
        assert_eq!(read(&a, "notes.txt", None).unwrap(), b"just one file");
        let stop = AtomicBool::new(true);
        for (file, kind) in KINDS {
            assert!(create(&d.join(file), kind, &[d.join("src")], None, &stop, &mut |_| {}).is_err());
        }
        // Nothing half-finished is left behind.
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".part")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn unsafe_names_are_refused() {
        for bad in ["../x", "a/../../x", "/etc/passwd", "\\\\server\\x", "", "a/\0"] {
            assert!(safe_relative(bad).is_none(), "{bad:?}");
        }
        if cfg!(windows) {
            for bad in ["C:/x", "a:stream", "con.txt", "a/what?"] {
                assert!(safe_relative(bad).is_none(), "{bad:?}");
            }
        }
        assert_eq!(safe_relative("./a//b.txt"), Some(Path::new("a").join("b.txt")));
    }

    /// The tar that comes with Windows and macOS agrees with Cairn, in both
    /// directions: it reads what Cairn writes and Cairn reads what it writes.
    #[test]
    fn works_with_the_systems_own_tool() {
        let tool = if cfg!(windows) {
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("tar.exe")
        } else if cfg!(target_os = "macos") {
            "/usr/bin/tar".into()
        } else {
            "/usr/bin/bsdtar".into()
        };
        if !tool.is_file() {
            return;
        }
        let d = dir("tool");
        let run = |args: &[&str]| std::process::Command::new(&tool).args(args).current_dir(&d).output().unwrap();
        for (file, kind) in KINDS {
            create(&d.join(file), kind, &[d.join("src")], None, &NO, &mut |_| {}).unwrap();
            // Apple's older tar calls these 7z files damaged; 7-Zip, Windows'
            // tar and bsdtar 3.7 read them (see DEVELOPMENT_PROGRESS.md).
            if cfg!(target_os = "macos") && matches!(kind, Kind::SevenZ) {
                continue;
            }
            let o = run(&["-xOf", file, "src/readme.txt"]);
            assert_eq!(o.stdout, b"hello archive", "{file}: {}", String::from_utf8_lossy(&o.stderr));
        }
        // RAR goes through the tool.
        let r = d.join("x.rar");
        std::fs::write(&r, rar::tests::sample()).unwrap();
        assert_eq!(read(&r, "docs/héllo.txt", None).unwrap(), b"stored in rar");
        let l = list(&r, None).unwrap();
        let (n, errors) = extract_many(&r, &l, None, &|e| safe_relative(&e.name).map(|p| d.join("rar-out").join(p)), &mut |_, _| {}, &NO).unwrap();
        assert_eq!((n, errors), (1, vec![]));
        assert_eq!(std::fs::read(d.join("rar-out/docs/héllo.txt")).unwrap(), b"stored in rar");
        // Password protection, where the tool was built with it.
        create(&d.join("pw.zip"), Kind::Zip, &[d.join("src")], Some("secret"), &NO, &mut |_| {}).unwrap();
        let o = run(&["--passphrase", "secret", "-xOf", "pw.zip", "src/readme.txt"]);
        let text = String::from_utf8_lossy(&o.stderr).to_lowercase();
        assert!(o.stdout == b"hello archive" || text.contains("unsupported") || text.contains("support"), "{text}");
        for method in ["zipcrypt", "aes128", "aes256"] {
            let o = run(&["--format", "zip", "--options", &format!("zip:encryption={method}"), "--passphrase", "secret", "-cf", "theirs.zip", "src/readme.txt"]);
            if !o.status.success() {
                println!("{method}: not made by this tool: {}", String::from_utf8_lossy(&o.stderr));
                let _ = std::fs::remove_file(d.join("theirs.zip"));
                continue;
            }
            let a = d.join("theirs.zip");
            assert_eq!(read(&a, "src/readme.txt", Some("secret")).unwrap(), b"hello archive", "{method}");
            assert_eq!(read(&a, "src/readme.txt", Some("nope")).unwrap_err(), BAD_PASSWORD, "{method}");
            std::fs::remove_file(a).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
