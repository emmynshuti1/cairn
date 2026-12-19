//! RAR archives. Cairn reads the directory itself; unpacking is done by the
//! RAR reader that Windows and macOS already include (`tar`, from libarchive)
//! or by 7-Zip, UnRAR or WinRAR when one of them is installed. RAR's
//! compression is proprietary, so RAR files can't be created or changed.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::archive::{ArcEntry, NEEDS_PASSWORD};

const V4: &[u8] = b"Rar!\x1A\x07\x00";
const V5: &[u8] = b"Rar!\x1A\x07\x01\x00";

pub fn is_rar(head: &[u8]) -> bool {
    head.starts_with(V4) || head.starts_with(V5)
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn vint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let b = self.take(1)?[0];
            v |= ((b & 0x7F) as u64).checked_shl(7 * i)?;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
}

/// Lists the entries from the headers, skipping the packed data.
pub fn list(path: &Path) -> Result<Vec<ArcEntry>, String> {
    let mut f = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    let len = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut sig = [0u8; 8];
    f.read_exact(&mut sig).map_err(|_| "Not a RAR archive.")?;
    if sig == V5 {
        list5(&mut f, len)
    } else if sig[..7] == *V4 {
        list4(&mut f, len)
    } else {
        Err("Not a RAR archive.".into())
    }
}

type File<'a> = &'a mut std::io::BufReader<std::fs::File>;

fn list5(f: File, len: u64) -> Result<Vec<ArcEntry>, String> {
    let damaged = || "The RAR archive is damaged.".to_string();
    let mut out: Vec<ArcEntry> = Vec::new();
    let mut pos = 8u64;
    while pos + 7 < len && out.len() < 500_000 {
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut start = Vec::new();
        Read::by_ref(f).take(14).read_to_end(&mut start).map_err(|e| e.to_string())?;
        let mut b = Bytes(&start);
        b.take(4);
        let size = b.vint().filter(|s| *s > 0 && *s <= 2 << 20).ok_or_else(damaged)?;
        let at = pos + (start.len() - b.0.len()) as u64;
        f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        let mut h = vec![0u8; size as usize];
        f.read_exact(&mut h).map_err(|_| damaged())?;
        let mut b = Bytes(&h);
        let (kind, flags) = (b.vint().ok_or_else(damaged)?, b.vint().ok_or_else(damaged)?);
        let extra = if flags & 1 != 0 { b.vint().ok_or_else(damaged)? } else { 0 };
        let data = if flags & 2 != 0 { b.vint().ok_or_else(damaged)? } else { 0 };
        match kind {
            4 => return Err(NEEDS_PASSWORD.into()), // even the names are encrypted
            5 => break,
            2 if flags & 8 == 0 => {
                if let Some(e) = entry5(&mut b, &h, extra as usize, data) {
                    out.push(e);
                }
            }
            _ => {}
        }
        pos = at.checked_add(size).and_then(|p| p.checked_add(data)).ok_or_else(damaged)?;
    }
    Ok(out)
}

fn entry5(b: &mut Bytes, h: &[u8], extra: usize, packed: u64) -> Option<ArcEntry> {
    let flags = b.vint()?;
    let size = b.vint()?;
    b.vint()?; // attributes
    let mut modified = if flags & 2 != 0 { Some(UNIX_EPOCH + Duration::from_secs(b.u32()? as u64)) } else { None };
    if flags & 4 != 0 {
        b.u32()?;
    }
    b.vint()?; // compression
    b.vint()?; // system
    let n = b.vint()? as usize;
    let name = String::from_utf8_lossy(b.take(n)?).replace('\\', "/");
    let mut encrypted = false;
    let mut x = Bytes(h.get(h.len().checked_sub(extra)?..)?);
    while let Some(size) = x.vint() {
        let Some(rec) = x.take(size as usize) else { break };
        let mut r = Bytes(rec);
        match r.vint()? {
            1 => encrypted = true,
            3 => {
                let f = r.vint()?;
                if f & 2 != 0 {
                    modified = if f & 1 != 0 {
                        r.u32().map(|s| UNIX_EPOCH + Duration::from_secs(s as u64))
                    } else {
                        let (lo, hi) = (r.u32()? as u64, r.u32()? as u64);
                        (hi << 32 | lo).checked_sub(116_444_736_000_000_000).map(|t| UNIX_EPOCH + Duration::from_nanos(t.saturating_mul(100)))
                    };
                }
            }
            _ => {}
        }
    }
    Some(ArcEntry { is_dir: flags & 1 != 0, name: name.trim_end_matches('/').to_string(), size, packed, modified, encrypted, ..Default::default() })
}

fn list4(f: File, len: u64) -> Result<Vec<ArcEntry>, String> {
    let mut out: Vec<ArcEntry> = Vec::new();
    let mut pos = 7u64;
    while pos + 7 <= len && out.len() < 500_000 {
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut h = [0u8; 7];
        if f.read_exact(&mut h).is_err() {
            break;
        }
        let (kind, flags, size) = (h[2], u16::from_le_bytes([h[3], h[4]]), u16::from_le_bytes([h[5], h[6]]) as u64);
        if size < 7 {
            return Err("The RAR archive is damaged.".into());
        }
        let mut body = vec![0u8; size as usize - 7];
        if f.read_exact(&mut body).is_err() {
            break;
        }
        let mut data = if flags & 0x8000 != 0 { body.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64).unwrap_or(0) } else { 0 };
        match kind {
            0x73 if flags & 0x80 != 0 => return Err(NEEDS_PASSWORD.into()),
            0x7B => break,
            0x74 => {
                if let Some((e, packed)) = entry4(&body, flags) {
                    data = packed;
                    if flags & 1 == 0 {
                        out.push(e); // not the continuation of a split file
                    }
                }
            }
            _ => {}
        }
        pos = pos.saturating_add(size).saturating_add(data);
    }
    Ok(out)
}

fn entry4(body: &[u8], flags: u16) -> Option<(ArcEntry, u64)> {
    let mut b = Bytes(body);
    let (mut packed, mut size) = (b.u32()? as u64, b.u32()? as u64);
    b.take(5)?; // system, checksum
    let (time, date) = (b.u16()?, b.u16()?);
    b.take(2)?; // version, method
    let n = b.u16()? as usize;
    b.u32()?;
    if flags & 0x100 != 0 {
        packed |= (b.u32()? as u64) << 32;
        size |= (b.u32()? as u64) << 32;
    }
    let raw = b.take(n)?;
    let name = match raw.iter().position(|&c| c == 0) {
        Some(z) if flags & 0x200 != 0 => unicode_name(&raw[..z], &raw[z + 1..]),
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    let e = ArcEntry {
        is_dir: flags & 0xE0 == 0xE0,
        name: name.replace('\\', "/").trim_end_matches('/').to_string(),
        size,
        packed,
        modified: super::zip::from_dos(date, time),
        encrypted: flags & 4 != 0,
        ..Default::default()
    };
    Some((e, packed))
}

/// RAR 4 stores Unicode names as differences to the plain name.
fn unicode_name(plain: &[u8], enc: &[u8]) -> String {
    let mut out: Vec<u16> = Vec::new();
    let mut it = enc.iter().copied();
    let high = it.next().unwrap_or(0) as u16;
    let (mut flags, mut bits) = (0u8, 0);
    loop {
        if bits == 0 {
            let Some(f) = it.next() else { break };
            (flags, bits) = (f, 8);
        }
        bits -= 2;
        let Some(c) = it.next() else { break };
        match flags >> bits & 3 {
            0 => out.push(c as u16),
            1 => out.push(c as u16 | high << 8),
            2 => {
                let Some(h) = it.next() else { break };
                out.push(c as u16 | (h as u16) << 8);
            }
            _ => {
                let fix = if c & 0x80 != 0 { it.next() } else { None };
                for _ in 0..(c & 0x7F) as usize + 2 {
                    let p = plain.get(out.len()).copied().unwrap_or(b'?');
                    out.push(match fix {
                        Some(d) => p.wrapping_add(d) as u16 | high << 8,
                        None => p as u16,
                    });
                }
            }
        }
        if out.len() > 4096 {
            break;
        }
    }
    String::from_utf16_lossy(&out)
}

// ---- unpacking ------------------------------------------------------------------

enum Tool {
    /// libarchive's tar; can't open password-protected RAR files.
    Tar(PathBuf),
    SevenZip(PathBuf),
    UnRar(PathBuf),
}

fn tools() -> Vec<Tool> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        let tar = root.join("System32").join("tar.exe");
        if tar.is_file() {
            v.push(Tool::Tar(tar));
        }
        for dir in ["ProgramFiles", "ProgramFiles(x86)"] {
            let Some(dir) = std::env::var_os(dir).map(PathBuf::from) else { continue };
            let (sz, unrar) = (dir.join("7-Zip\\7z.exe"), dir.join("WinRAR\\UnRAR.exe"));
            if sz.is_file() {
                v.push(Tool::SevenZip(sz));
            }
            if unrar.is_file() {
                v.push(Tool::UnRar(unrar));
            }
        }
    }
    #[cfg(not(windows))]
    {
        use crate::platform::shell::which;
        // On macOS `tar` is libarchive's; GNU tar can't read RAR.
        let tar = if cfg!(target_os = "macos") { Some(PathBuf::from("/usr/bin/tar")) } else { which("bsdtar") };
        v.extend(tar.map(Tool::Tar));
        v.extend(["7zz", "7z"].iter().find_map(|n| which(n)).map(Tool::SevenZip));
        v.extend(["unrar", "unrar-nonfree"].iter().find_map(|n| which(n)).map(Tool::UnRar));
    }
    v
}

/// Whether this computer has something that can unpack RAR files.
pub fn can_unpack() -> bool {
    !tools().is_empty()
}

/// Unpacks the whole archive into the empty folder `dest`.
pub fn unpack(path: &Path, password: Option<&str>, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let mut last = if cfg!(windows) { "Windows' archive tool (tar.exe) is missing." } else { "Install \"libarchive-tools\" (bsdtar), 7-Zip or unrar to open RAR files." }.to_string();
    let mut tried = false;
    for t in tools() {
        let mut c = match &t {
            Tool::Tar(_) if password.is_some() => continue,
            Tool::Tar(p) => {
                let mut c = Command::new(p);
                c.arg("-xf").arg(path).arg("-C").arg(dest);
                c
            }
            Tool::SevenZip(p) => {
                let mut c = Command::new(p);
                c.arg("x").arg("-y").arg("-bd").arg(format!("-p{}", password.unwrap_or(""))).arg(format!("-o{}", dest.display())).arg("--").arg(path);
                c
            }
            Tool::UnRar(p) => {
                let mut c = Command::new(p);
                let mut to = dest.as_os_str().to_os_string();
                to.push(std::path::MAIN_SEPARATOR_STR);
                let pw = match password {
                    Some(w) => format!("-p{w}"),
                    None => "-p-".into(),
                };
                c.arg("x").arg("-y").arg(pw).arg("--").arg(path).arg(to);
                c
            }
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // no console window
        }
        tried = true;
        let mut child = match c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
            Ok(c) => c,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        let stderr = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut e) = stderr {
                let _ = Read::by_ref(&mut e).take(64 * 1024).read_to_end(&mut s);
                let _ = std::io::copy(&mut e, &mut std::io::sink());
            }
            String::from_utf8_lossy(&s).into_owned()
        });
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Cancelled".into());
            }
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                Err(e) => return Err(e.to_string()),
            }
        };
        let text = reader.join().unwrap_or_default();
        if status.success() {
            return Ok(());
        }
        last = explain(&text, password.is_some());
    }
    if password.is_some() && !tried {
        return Err("Opening a password-protected RAR file needs 7-Zip or WinRAR installed.".into());
    }
    Err(last)
}

fn explain(text: &str, with_password: bool) -> String {
    let t = text.to_lowercase();
    if with_password && (t.contains("password") || t.contains("crc failed") || t.contains("data error")) {
        super::zipcrypt::BAD_PASSWORD.into()
    } else if t.contains("encrypt") || t.contains("password") {
        NEEDS_PASSWORD.into()
    } else {
        let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it may be damaged or one part of a set");
        format!("This RAR archive couldn't be unpacked: {line}")
    }
}

/// Writes one entry to `out` (unpacks to a temporary folder first).
pub fn extract_one(path: &Path, name: &str, password: Option<&str>, out: &mut dyn Write, cancel: &AtomicBool) -> Result<u64, String> {
    let dir = TempDir::new(&std::env::temp_dir())?;
    unpack(path, password, &dir.0, cancel)?;
    let rel = super::archive::safe_relative(name).ok_or("This name can't be used on this computer.")?;
    let from = dir.0.join(rel);
    if !std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?.is_file() {
        return Err("This item isn't a file.".into());
    }
    let mut f = std::fs::File::open(from).map_err(|e| e.to_string())?;
    std::io::copy(&mut f, out).map_err(|e| e.to_string())
}

/// A private folder that disappears again.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(parent: &Path) -> Result<TempDir, String> {
        for i in 0..1000u32 {
            let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos();
            let p = parent.join(format!(".cairn-{}-{t:x}-{i}", std::process::id()));
            if std::fs::create_dir(&p).is_ok() {
                return Ok(TempDir(p));
            }
        }
        Err("Couldn't create a temporary folder.".into())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn block(kind: u8, flags: u8, rest: &[u8], data: &[u8]) -> Vec<u8> {
        let mut h = vec![kind, flags];
        if flags & 2 != 0 {
            h.push(data.len() as u8);
        }
        h.extend(rest);
        let mut sized = vec![h.len() as u8];
        sized.extend(&h);
        let mut crc = flate2::Crc::new();
        crc.update(&sized);
        let mut out = crc.sum().to_le_bytes().to_vec();
        out.extend(sized);
        out.extend(data);
        out
    }

    /// A small RAR 5 archive with one stored file in a folder.
    pub fn sample() -> Vec<u8> {
        let data = b"stored in rar";
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let mut v = V5.to_vec();
        v.extend(block(1, 0, &[0], &[]));
        let mut file = vec![0x02 | 0x04, data.len() as u8, 0x20];
        file.extend(1_767_225_600u32.to_le_bytes());
        file.extend(crc.sum().to_le_bytes());
        file.extend([0, 0]);
        let name = "docs/héllo.txt".as_bytes();
        file.push(name.len() as u8);
        file.extend(name);
        v.extend(block(2, 2, &file, data));
        v.extend(block(5, 0, &[0], &[]));
        v
    }

    #[test]
    fn lists_rar5_headers() {
        let p = std::env::temp_dir().join(format!("cairn-rar-{}.rar", std::process::id()));
        std::fs::write(&p, sample()).unwrap();
        let l = list(&p).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].name.as_str(), l[0].size, l[0].is_dir, l[0].encrypted), ("docs/héllo.txt", 13, false, false));
        assert_eq!(l[0].modified, Some(UNIX_EPOCH + Duration::from_secs(1_767_225_600)));
        // Damaged files end in an error, never a panic.
        for cut in 0..sample().len() {
            std::fs::write(&p, &sample()[..cut]).unwrap();
            let _ = list(&p);
        }
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn rar4_names_and_headers() {
        assert_eq!(unicode_name(b"abc.txt", &[0, 0b11_00_00_00, 5]), "abc.txt");
        assert_eq!(unicode_name(b"x", &[4, 0b01_10_00_00, 0x1F, 0x3F, 0x04]), "\u{41F}\u{43F}");
        let mut v = V4.to_vec();
        v.extend([0, 0, 0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0]);
        let name = b"a\\b.txt";
        let mut h = vec![0, 0, 0x74, 0, 0x80];
        h.extend(((32 + name.len()) as u16).to_le_bytes());
        h.extend(3u32.to_le_bytes());
        h.extend(3u32.to_le_bytes());
        h.extend([2, 0, 0, 0, 0, 0, 0, 0x21, 0x5A, 29, 0x30]);
        h.extend((name.len() as u16).to_le_bytes());
        h.extend([0x20, 0, 0, 0]);
        h.extend(name);
        v.extend(h);
        v.extend(b"abc");
        v.extend([0, 0, 0x7B, 0, 0, 7, 0]);
        let p = std::env::temp_dir().join(format!("cairn-rar4-{}.rar", std::process::id()));
        std::fs::write(&p, v).unwrap();
        let l = list(&p).unwrap();
        assert_eq!((l.len(), l[0].name.as_str(), l[0].size), (1, "a/b.txt", 3));
        std::fs::remove_file(&p).unwrap();
    }
}
