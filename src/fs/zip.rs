//! Read-only ZIP support: listing (ZIP64 aware) and streaming extraction of
//! stored/deflated entries. Used for archive browsing, Office/OpenDocument
//! previews and embedded thumbnails.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct ZipEntry {
    /// Full name inside the archive, always with '/' separators.
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub method: u16,
    pub local_offset: u64,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
    pub encrypted: bool,
}

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64le(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// DOS date/time (local time) → SystemTime.
fn dos_time(date: u16, time: u16) -> Option<SystemTime> {
    let year = 1980 + (date >> 9) as u16;
    let month = ((date >> 5) & 0xF).max(1);
    let day = (date & 0x1F).max(1);
    let hour = time >> 11;
    let minute = (time >> 5) & 0x3F;
    let second = (time & 0x1F) * 2;
    crate::util::from_local(year, month, day, hour, minute, second)
}

pub fn is_zip(path: &Path) -> bool {
    let mut sig = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut sig)).is_ok() && (sig == [0x50, 0x4B, 0x03, 0x04] || sig == [0x50, 0x4B, 0x05, 0x06])
}

/// Lists all entries (central directory order).
pub fn list(path: &Path) -> Result<Vec<ZipEntry>, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let tail_len = len.min(66 * 1024 + 22);
    f.seek(SeekFrom::Start(len - tail_len)).map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail).map_err(|e| e.to_string())?;
    let eocd = (0..tail.len().saturating_sub(21)).rev().find(|&i| u32le(&tail, i) == Some(0x0605_4b50)).ok_or("Not a ZIP archive (no directory found).")?;
    let mut entries = u16le(&tail, eocd + 10).unwrap_or(0) as u64;
    let mut cd_size = u32le(&tail, eocd + 12).unwrap_or(0) as u64;
    let mut cd_offset = u32le(&tail, eocd + 16).unwrap_or(0) as u64;
    // ZIP64: the locator sits just before the end-of-central-directory record.
    if (entries == 0xFFFF || cd_offset == 0xFFFF_FFFF || cd_size == 0xFFFF_FFFF) && eocd >= 20 && u32le(&tail, eocd - 20) == Some(0x0706_4b50) {
        let z64_off = u64le(&tail, eocd - 20 + 8).ok_or("Bad ZIP64 locator")?;
        let mut rec = [0u8; 56];
        f.seek(SeekFrom::Start(z64_off)).map_err(|e| e.to_string())?;
        f.read_exact(&mut rec).map_err(|e| e.to_string())?;
        if u32le(&rec, 0) == Some(0x0606_4b50) {
            entries = u64le(&rec, 32).unwrap_or(entries);
            cd_size = u64le(&rec, 40).unwrap_or(cd_size);
            cd_offset = u64le(&rec, 48).unwrap_or(cd_offset);
        }
    }
    if cd_size > 256 * 1024 * 1024 {
        return Err("The archive directory is too large.".into());
    }
    f.seek(SeekFrom::Start(cd_offset)).map_err(|e| e.to_string())?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd).map_err(|e| format!("Couldn't read the archive directory: {e}"))?;
    let mut out = Vec::with_capacity(entries.min(1_000_000) as usize);
    let mut pos = 0usize;
    for _ in 0..entries {
        if u32le(&cd, pos) != Some(0x0201_4b50) {
            break;
        }
        let flags = u16le(&cd, pos + 8).unwrap_or(0);
        let method = u16le(&cd, pos + 10).unwrap_or(0);
        let time = u16le(&cd, pos + 12).unwrap_or(0);
        let date = u16le(&cd, pos + 14).unwrap_or(0);
        let mut compressed = u32le(&cd, pos + 20).unwrap_or(0) as u64;
        let mut size = u32le(&cd, pos + 24).unwrap_or(0) as u64;
        let name_len = u16le(&cd, pos + 28).unwrap_or(0) as usize;
        let extra_len = u16le(&cd, pos + 30).unwrap_or(0) as usize;
        let comment_len = u16le(&cd, pos + 32).unwrap_or(0) as usize;
        let mut local_offset = u32le(&cd, pos + 42).unwrap_or(0) as u64;
        let raw_name = cd.get(pos + 46..pos + 46 + name_len).unwrap_or(&[]);
        let name = String::from_utf8_lossy(raw_name).replace('\\', "/");
        // ZIP64 extended information.
        let extra = cd.get(pos + 46 + name_len..pos + 46 + name_len + extra_len).unwrap_or(&[]);
        let mut e = 0usize;
        while e + 4 <= extra.len() {
            let id = u16le(extra, e).unwrap_or(0);
            let sz = u16le(extra, e + 2).unwrap_or(0) as usize;
            if id == 0x0001 {
                let mut k = e + 4;
                if size == 0xFFFF_FFFF {
                    size = u64le(extra, k).unwrap_or(size);
                    k += 8;
                }
                if compressed == 0xFFFF_FFFF {
                    compressed = u64le(extra, k).unwrap_or(compressed);
                    k += 8;
                }
                if local_offset == 0xFFFF_FFFF {
                    local_offset = u64le(extra, k).unwrap_or(local_offset);
                }
            }
            e += 4 + sz;
        }
        out.push(ZipEntry { is_dir: name.ends_with('/'), name, size, compressed, method, local_offset, modified: dos_time(date, time), encrypted: flags & 1 != 0 });
        pos += 46 + name_len + extra_len + comment_len;
    }
    Ok(out)
}

/// Streams one entry into `out`. Refuses entries larger than `limit`.
pub fn extract(path: &Path, entry: &ZipEntry, out: &mut dyn Write, limit: u64, cancel: &AtomicBool) -> Result<u64, String> {
    use miniz_oxide::inflate::stream::{inflate, InflateState};
    use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
    if entry.encrypted {
        return Err(format!("\"{}\" is encrypted.", entry.name));
    }
    if entry.size > limit {
        return Err(format!("\"{}\" is too large to extract here.", entry.name));
    }
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut lh = [0u8; 30];
    f.seek(SeekFrom::Start(entry.local_offset)).map_err(|e| e.to_string())?;
    f.read_exact(&mut lh).map_err(|e| e.to_string())?;
    if u32le(&lh, 0) != Some(0x0403_4b50) {
        return Err("The archive is damaged (bad local header).".into());
    }
    let skip = 30 + u16le(&lh, 26).unwrap_or(0) as u64 + u16le(&lh, 28).unwrap_or(0) as u64;
    f.seek(SeekFrom::Start(entry.local_offset + skip)).map_err(|e| e.to_string())?;
    let mut remaining = entry.compressed;
    let mut buf = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    match entry.method {
        0 => {
            while remaining > 0 {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                let n = { let k = (remaining.min(buf.len() as u64)) as usize; f.read(&mut buf[..k]) }.map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                remaining -= n as u64;
                written += n as u64;
            }
        }
        8 => {
            let mut state = InflateState::new_boxed(DataFormat::Raw);
            let mut obuf = vec![0u8; 128 * 1024];
            let mut input: Vec<u8> = Vec::new();
            let mut eof = false;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                if input.is_empty() && !eof {
                    let n = { let k = (remaining.min(buf.len() as u64)) as usize; f.read(&mut buf[..k]) }.map_err(|e| e.to_string())?;
                    remaining -= n as u64;
                    if n == 0 || remaining == 0 {
                        eof = true;
                    }
                    input.extend_from_slice(&buf[..n]);
                }
                // Never `Finish`: it demands that everything fits into one
                // output buffer and fails for anything larger.
                let r = inflate(&mut state, &input, &mut obuf, MZFlush::None);
                input.drain(..r.bytes_consumed);
                out.write_all(&obuf[..r.bytes_written]).map_err(|e| e.to_string())?;
                written += r.bytes_written as u64;
                if written > limit {
                    return Err("The entry is larger than it claims.".into());
                }
                match r.status {
                    Ok(MZStatus::StreamEnd) => break,
                    // No progress only means that more input is needed.
                    Ok(_) | Err(MZError::Buf) if !(eof && input.is_empty() && r.bytes_written == 0) => {}
                    _ => return Err(format!("\"{}\" is damaged.", entry.name)),
                }
            }
        }
        m => return Err(format!("\"{}\" uses a compression method Cairn can't read ({m}).", entry.name)),
    }
    if written != entry.size {
        return Err(format!("\"{}\" is damaged (incomplete).", entry.name));
    }
    Ok(written)
}

/// Reads one named entry into memory (up to `limit` bytes).
pub fn read(path: &Path, name: &str, limit: u64) -> Option<Vec<u8>> {
    let entries = list(path).ok()?;
    let e = entries.iter().find(|e| e.name == name)?;
    let mut v = Vec::with_capacity(e.size.min(limit) as usize);
    extract(path, e, &mut v, limit, &AtomicBool::new(false)).ok()?;
    Some(v)
}

/// Immediate children of `dir` ("" = root; otherwise "a/b/") as
/// (name, is_dir, size, modified). Folders that exist only implicitly
/// (through their files' paths) are included.
pub fn children(entries: &[ZipEntry], dir: &str) -> Vec<(String, bool, u64, Option<SystemTime>, Option<usize>)> {
    let mut out: Vec<(String, bool, u64, Option<SystemTime>, Option<usize>)> = Vec::new();
    let mut seen = std::collections::HashMap::<String, usize>::new();
    for (i, e) in entries.iter().enumerate() {
        let Some(rest) = e.name.strip_prefix(dir) else { continue };
        if rest.is_empty() {
            continue;
        }
        match rest.find('/') {
            Some(slash) => {
                let folder = &rest[..slash];
                if !seen.contains_key(folder) {
                    seen.insert(folder.to_string(), out.len());
                    out.push((folder.to_string(), true, 0, e.modified, None));
                }
                // Aggregate folder size.
                let idx = seen[folder];
                out[idx].2 += e.size;
            }
            None => {
                if !seen.contains_key(rest) {
                    seen.insert(rest.to_string(), out.len());
                    out.push((rest.to_string(), false, e.size, e.modified, Some(i)));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a ZIP with one stored and one deflated file in a folder.
    fn make_zip(path: &Path) {
        let files: [(&str, Vec<u8>, u16); 2] = [("readme.txt", b"hello zip".to_vec(), 0), ("docs/long.txt", b"abcabcabcabcabcabcabcabcabcabc".repeat(100), 8)];
        let mut z = Vec::new();
        let mut central = Vec::new();
        for (name, data, method) in files.iter() {
            let payload = if *method == 8 { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.clone() };
            let off = z.len() as u32;
            z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            z.extend_from_slice(&20u16.to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(&method.to_le_bytes());
            z.extend_from_slice(&[0, 0, 0x21, 0x5A]); // time, date (2025)
            z.extend_from_slice(&0u32.to_le_bytes());
            z.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(name.as_bytes());
            z.extend_from_slice(&payload);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0, 0, 0x21, 0x5A]);
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0u8; 12]);
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_start = z.len() as u32;
        z.extend_from_slice(&central);
        z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        z.extend_from_slice(&[0, 0, 0, 0, 2, 0, 2, 0]);
        z.extend_from_slice(&(central.len() as u32).to_le_bytes());
        z.extend_from_slice(&cd_start.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, z).unwrap();
    }

    #[test]
    fn lists_and_extracts() {
        let p = std::env::temp_dir().join(format!("cairn-zip-{}.zip", std::process::id()));
        make_zip(&p);
        assert!(is_zip(&p));
        let entries = list(&p).unwrap();
        assert_eq!(entries.len(), 2);
        let root = children(&entries, "");
        assert_eq!(root.len(), 2);
        assert!(root.iter().any(|c| c.0 == "docs" && c.1 && c.2 == 3000));
        assert_eq!(children(&entries, "docs/").len(), 1);
        assert_eq!(read(&p, "readme.txt", 1 << 20).unwrap(), b"hello zip");
        assert_eq!(read(&p, "docs/long.txt", 1 << 20).unwrap().len(), 3000);
        assert!(entries[0].modified.is_some());
        std::fs::remove_file(&p).unwrap();
    }

    /// Small packed, large unpacked: needs several output buffers.
    #[test]
    fn large_compressible_entries_are_complete() {
        let data: Vec<u8> = b"<w:style w:type=\"paragraph\">".iter().copied().cycle().take(700_000).collect();
        let packed = miniz_oxide::deflate::compress_to_vec(&data, 6);
        assert!(packed.len() < 64 * 1024);
        let p = std::env::temp_dir().join(format!("cairn-zip-big-{}.bin", std::process::id()));
        let mut file = 0x0403_4b50u32.to_le_bytes().to_vec();
        file.extend([0u8; 26]);
        file.extend(&packed);
        std::fs::write(&p, &file).unwrap();
        let entry = |size: u64, compressed: u64| ZipEntry { name: "styles.xml".into(), is_dir: false, size, compressed, method: 8, local_offset: 0, modified: None, encrypted: false };
        let no = AtomicBool::new(false);
        let mut out = Vec::new();
        extract(&p, &entry(data.len() as u64, packed.len() as u64), &mut out, u64::MAX, &no).unwrap();
        assert!(out == data);
        // Cut off in the middle: reported, not passed off as complete.
        let mut out = Vec::new();
        assert!(extract(&p, &entry(data.len() as u64, packed.len() as u64 / 2), &mut out, u64::MAX, &no).is_err());
        std::fs::remove_file(&p).unwrap();
    }
}
