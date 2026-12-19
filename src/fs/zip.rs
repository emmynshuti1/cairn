//! ZIP support: listing (ZIP64 aware), streaming extraction (also of password
//! protected entries) and writing. Used for archive browsing and editing,
//! Office/OpenDocument previews and embedded thumbnails.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use super::zipcrypt::{AesInfo, AesReader, AesWriter, ZipCryptoReader};

#[derive(Clone, Debug, Default)]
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
    pub crc: u32,
    pub flags: u16,
    pub dos_time: u16,
    pub dos_date: u16,
    /// File attributes (low byte: DOS, high half: Unix mode).
    pub external: u32,
    /// Set for WinZip AES entries.
    pub aes: Option<AesInfo>,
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
pub fn from_dos(date: u16, time: u16) -> Option<SystemTime> {
    let year = 1980 + (date >> 9) as u16;
    let month = ((date >> 5) & 0xF).max(1);
    let day = (date & 0x1F).max(1);
    let hour = time >> 11;
    let minute = (time >> 5) & 0x3F;
    let second = (time & 0x1F) * 2;
    crate::util::from_local(year, month, day, hour, minute, second)
}

/// `SystemTime` → DOS (time, date) in local time.
pub fn to_dos(t: Option<SystemTime>) -> (u16, u16) {
    match t.and_then(crate::util::to_local) {
        Some(l) if (1980..2108).contains(&l.year) => (l.hour << 11 | l.minute << 5 | l.second / 2, (l.year - 1980) << 9 | l.month << 5 | l.day),
        _ => (0, 0x21),
    }
}

/// File names without the UTF-8 flag are in the old DOS code page.
fn decode_name(raw: &[u8], utf8: bool) -> String {
    if utf8 || std::str::from_utf8(raw).is_ok() {
        return String::from_utf8_lossy(raw).into_owned();
    }
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    raw.iter().map(|&b| if b < 128 { b as char } else { HIGH.chars().nth(b as usize - 128).unwrap_or('_') }).collect()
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
        let external = u32le(&cd, pos + 38).unwrap_or(0);
        let mut local_offset = u32le(&cd, pos + 42).unwrap_or(0) as u64;
        let raw_name = cd.get(pos + 46..pos + 46 + name_len).unwrap_or(&[]);
        let name = decode_name(raw_name, flags & 0x800 != 0).replace('\\', "/");
        let mut aes = None;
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
            if id == 0x9901 && sz >= 7 {
                let strength = extra.get(e + 8).copied().unwrap_or(0);
                if (1..=3).contains(&strength) {
                    aes = Some(AesInfo { version: u16le(extra, e + 4).unwrap_or(2), strength, method: u16le(extra, e + 9).unwrap_or(0) });
                }
            }
            e += 4 + sz;
        }
        out.push(ZipEntry {
            is_dir: name.ends_with('/'),
            name,
            size,
            compressed,
            method,
            local_offset,
            modified: from_dos(date, time),
            encrypted: flags & 1 != 0,
            crc: u32le(&cd, pos + 16).unwrap_or(0),
            flags,
            dos_time: time,
            dos_date: date,
            external,
            aes,
        });
        pos += 46 + name_len + extra_len + comment_len;
    }
    Ok(out)
}

/// Moves `f` to the start of the entry's data.
fn seek_to_data(f: &mut std::fs::File, entry: &ZipEntry) -> Result<(), String> {
    let mut lh = [0u8; 30];
    f.seek(SeekFrom::Start(entry.local_offset)).map_err(|e| e.to_string())?;
    f.read_exact(&mut lh).map_err(|e| e.to_string())?;
    if u32le(&lh, 0) != Some(0x0403_4b50) {
        return Err("The archive is damaged (bad local header).".into());
    }
    let skip = 30 + u16le(&lh, 26).unwrap_or(0) as u64 + u16le(&lh, 28).unwrap_or(0) as u64;
    f.seek(SeekFrom::Start(entry.local_offset + skip)).map_err(|e| e.to_string())?;
    Ok(())
}

/// Streams one entry into `out`. Refuses entries larger than `limit`.
pub fn extract(path: &Path, entry: &ZipEntry, out: &mut dyn Write, limit: u64, cancel: &AtomicBool) -> Result<u64, String> {
    extract_with(path, entry, None, out, limit, cancel)
}

/// Like [`extract`], for entries that may need a password.
pub fn extract_with(path: &Path, entry: &ZipEntry, password: Option<&str>, out: &mut dyn Write, limit: u64, cancel: &AtomicBool) -> Result<u64, String> {
    if entry.size > limit {
        return Err(format!("\"{}\" is too large to extract here.", entry.name));
    }
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    seek_to_data(&mut f, entry)?;
    let raw = std::io::BufReader::with_capacity(64 * 1024, f.take(entry.compressed));
    let mut method = entry.method;
    let mut src: Box<dyn Read> = if entry.encrypted {
        let password = password.ok_or_else(|| super::archive::NEEDS_PASSWORD.to_string())?;
        match entry.aes {
            Some(info) => {
                method = info.method;
                Box::new(AesReader::new(raw, password, info, entry.compressed)?)
            }
            None => {
                // With a trailing data descriptor the time is checked instead of the CRC.
                let check = if entry.flags & 8 != 0 { (entry.dos_time >> 8) as u8 } else { (entry.crc >> 24) as u8 };
                Box::new(ZipCryptoReader::new(raw, password, check)?)
            }
        }
    } else {
        Box::new(raw)
    };
    let damaged = |e: std::io::Error| if e.kind() == std::io::ErrorKind::Other { e.to_string() } else { format!("\"{}\" is damaged.", entry.name) };
    let mut crc = flate2::Crc::new();
    let mut written = 0u64;
    {
        let mut plain: Box<dyn Read + '_> = match method {
            0 => Box::new(&mut src),
            8 => Box::new(flate2::read::DeflateDecoder::new(&mut src)),
            12 => Box::new(bzip2::read::BzDecoder::new(&mut src)),
            93 => Box::new(ruzstd::decoding::StreamingDecoder::new(&mut src).map_err(|e| e.to_string())?),
            95 => Box::new(lzma_rust2::XzReader::new(&mut src, true)),
            m => return Err(format!("\"{}\" uses a compression method Cairn can't read ({m}).", entry.name)),
        };
        let mut buf = vec![0u8; 128 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let n = plain.read(&mut buf).map_err(damaged)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > limit || written > entry.size {
                return Err("The entry is larger than it claims.".into());
            }
            crc.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
    }
    if entry.aes.is_some() {
        // Reading to the end checks the authentication code.
        std::io::copy(&mut src, &mut std::io::sink()).map_err(damaged)?;
    }
    if written != entry.size {
        return Err(format!("\"{}\" is damaged (incomplete).", entry.name));
    }
    if entry.crc != 0 && crc.sum() != entry.crc {
        return Err(if entry.encrypted && entry.aes.is_none() { super::zipcrypt::BAD_PASSWORD.into() } else { format!("\"{}\" is damaged (checksum doesn't match).", entry.name) });
    }
    Ok(written)
}

// ---- writing --------------------------------------------------------------------

const BIG: u64 = 0xFFFF_FFFF;

/// Writes a ZIP file entry by entry.
pub struct ZipWriter {
    out: std::io::BufWriter<std::fs::File>,
    done: Vec<(ZipEntry, Vec<u8>)>,
}

impl ZipWriter {
    pub fn create(path: &Path) -> Result<ZipWriter, String> {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| e.to_string())?;
        Ok(ZipWriter { out: std::io::BufWriter::with_capacity(256 * 1024, f), done: vec![] })
    }

    fn header(&mut self, e: &ZipEntry, extra: &[u8], zip64: bool) -> std::io::Result<()> {
        let mut h = Vec::with_capacity(30 + e.name.len() + extra.len());
        h.extend(0x0403_4b50u32.to_le_bytes());
        h.extend((if zip64 { 45u16 } else if e.aes.is_some() { 51 } else { 20 }).to_le_bytes());
        h.extend(e.flags.to_le_bytes());
        h.extend(e.method.to_le_bytes());
        h.extend(e.dos_time.to_le_bytes());
        h.extend(e.dos_date.to_le_bytes());
        h.extend(e.crc.to_le_bytes());
        h.extend((if zip64 { BIG } else { e.compressed } as u32).to_le_bytes());
        h.extend((if zip64 { BIG } else { e.size } as u32).to_le_bytes());
        h.extend((e.name.len() as u16).to_le_bytes());
        h.extend(((extra.len() + if zip64 { 20 } else { 0 }) as u16).to_le_bytes());
        h.extend(e.name.as_bytes());
        if zip64 {
            h.extend([1, 0, 16, 0]);
            h.extend(e.size.to_le_bytes());
            h.extend(e.compressed.to_le_bytes());
        }
        h.extend(extra);
        self.out.write_all(&h)
    }

    pub fn add_dir(&mut self, name: &str, modified: Option<SystemTime>) -> Result<(), String> {
        let (dos_time, dos_date) = to_dos(modified);
        let name = format!("{}/", name.trim_end_matches('/'));
        let e = ZipEntry { name, is_dir: true, flags: 0x800, dos_time, dos_date, external: 0x41ED_0010, local_offset: self.out.stream_position().map_err(|e| e.to_string())?, ..Default::default() };
        self.header(&e, &[], false).map_err(|e| e.to_string())?;
        self.done.push((e, vec![]));
        Ok(())
    }

    /// Adds a file of about `size` bytes read from `data`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_file(&mut self, name: &str, modified: Option<SystemTime>, size: u64, external: u32, data: &mut dyn Read, password: Option<&str>, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let (dos_time, dos_date) = to_dos(modified);
        // Pictures, video and archives don't get smaller; storing is faster.
        let packed = matches!(crate::fs::entry::extension_of(name).as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "mp4" | "mkv" | "mov" | "webm" | "mp3" | "m4a" | "ogg" | "flac" | "zip" | "7z" | "rar" | "gz" | "xz" | "bz2" | "zst" | "docx" | "xlsx" | "pptx" | "jar" | "apk");
        let real: u16 = if packed || size == 0 { 0 } else { 8 };
        let zip64 = size >= 0xF000_0000;
        let mut e = ZipEntry { name: name.to_string(), method: real, flags: 0x800, dos_time, dos_date, external, local_offset: self.out.stream_position().map_err(io)?, ..Default::default() };
        let mut extra = Vec::new();
        if password.is_some() {
            let info = AesInfo { method: real, ..AesWriter::INFO };
            (e.method, e.encrypted, e.flags, e.aes) = (99, true, 0x801, Some(info));
            extra.extend(0x9901u16.to_le_bytes());
            extra.extend(7u16.to_le_bytes());
            extra.extend(info.version.to_le_bytes());
            extra.extend(b"AE");
            extra.push(info.strength);
            extra.extend(real.to_le_bytes());
        }
        self.header(&e, &extra, zip64).map_err(io)?;
        let start = self.out.stream_position().map_err(io)?;
        let mut crc = flate2::Crc::new();
        {
            let mut feed = |sink: &mut dyn Write| -> Result<(), String> {
                let mut buf = vec![0u8; 128 * 1024];
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Cancelled".into());
                    }
                    let n = data.read(&mut buf).map_err(io)?;
                    if n == 0 {
                        return Ok(());
                    }
                    crc.update(&buf[..n]);
                    e.size += n as u64;
                    sink.write_all(&buf[..n]).map_err(io)?;
                    progress(n as u64);
                }
            };
            let mut pack = |target: &mut dyn Write| -> Result<(), String> {
                if real != 8 {
                    return feed(target);
                }
                let mut z = flate2::write::DeflateEncoder::new(target, flate2::Compression::default());
                feed(&mut z)?;
                z.finish().map(|_| ()).map_err(io)
            };
            match password {
                Some(p) => {
                    let mut lock = AesWriter::new(&mut self.out, p).map_err(io)?;
                    pack(&mut lock)?;
                    lock.finish().map_err(io)?;
                }
                None => pack(&mut self.out)?,
            }
        }
        let end = self.out.stream_position().map_err(io)?;
        e.compressed = end - start;
        // AE-2 leaves the checksum out: it would say something about the content.
        e.crc = if password.is_some() { 0 } else { crc.sum() };
        if !zip64 && (e.size >= BIG || e.compressed >= BIG) {
            return Err(format!("\"{name}\" grew while it was being read."));
        }
        // Now that the sizes are known, complete the header.
        self.out.seek(SeekFrom::Start(e.local_offset)).map_err(io)?;
        self.header(&e, &extra, zip64).map_err(io)?;
        self.out.seek(SeekFrom::Start(end)).map_err(io)?;
        self.done.push((e, extra));
        Ok(())
    }

    /// Copies an entry of another archive without unpacking it.
    pub fn copy_entry(&mut self, src: &Path, entry: &ZipEntry, new_name: &str) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let mut f = std::fs::File::open(src).map_err(io)?;
        seek_to_data(&mut f, entry)?;
        let mut e = ZipEntry { name: new_name.to_string(), local_offset: self.out.stream_position().map_err(io)?, flags: entry.flags | 0x800, ..entry.clone() };
        if !entry.encrypted {
            e.flags &= !8; // sizes are in the header, no data descriptor needed
        }
        let mut extra = Vec::new();
        if let Some(a) = entry.aes {
            extra.extend(0x9901u16.to_le_bytes());
            extra.extend(7u16.to_le_bytes());
            extra.extend(a.version.to_le_bytes());
            extra.extend(b"AE");
            extra.push(a.strength);
            extra.extend(a.method.to_le_bytes());
        }
        let zip64 = e.size >= BIG || e.compressed >= BIG;
        self.header(&e, &extra, zip64).map_err(io)?;
        let n = std::io::copy(&mut f.take(entry.compressed), &mut self.out).map_err(io)?;
        if n != entry.compressed {
            return Err(format!("\"{}\" is damaged (incomplete).", entry.name));
        }
        if e.flags & 8 != 0 {
            let mut d = 0x0807_4b50u32.to_le_bytes().to_vec();
            d.extend(e.crc.to_le_bytes());
            if zip64 {
                d.extend(e.compressed.to_le_bytes());
                d.extend(e.size.to_le_bytes());
            } else {
                d.extend((e.compressed as u32).to_le_bytes());
                d.extend((e.size as u32).to_le_bytes());
            }
            self.out.write_all(&d).map_err(io)?;
        }
        self.done.push((e, extra));
        Ok(())
    }

    /// Writes the directory and closes the file.
    pub fn finish(mut self) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let start = self.out.stream_position().map_err(io)?;
        for (e, extra) in &self.done {
            let mut x = Vec::new();
            if e.size >= BIG || e.compressed >= BIG || e.local_offset >= BIG {
                let mut v = Vec::new();
                for n in [e.size, e.compressed, e.local_offset] {
                    if n >= BIG {
                        v.extend(n.to_le_bytes());
                    }
                }
                x.extend([1, 0]);
                x.extend((v.len() as u16).to_le_bytes());
                x.extend(v);
            }
            x.extend(extra);
            let mut h = 0x0201_4b50u32.to_le_bytes().to_vec();
            h.extend([63, if e.external >> 16 != 0 { 3 } else { 0 }]); // made by: Unix or DOS
            h.extend((if e.aes.is_some() { 51u16 } else if x.len() > extra.len() { 45 } else { 20 }).to_le_bytes());
            h.extend(e.flags.to_le_bytes());
            h.extend(e.method.to_le_bytes());
            h.extend(e.dos_time.to_le_bytes());
            h.extend(e.dos_date.to_le_bytes());
            h.extend(e.crc.to_le_bytes());
            h.extend((e.compressed.min(BIG) as u32).to_le_bytes());
            h.extend((e.size.min(BIG) as u32).to_le_bytes());
            h.extend((e.name.len() as u16).to_le_bytes());
            h.extend((x.len() as u16).to_le_bytes());
            h.extend([0u8; 6]);
            h.extend(e.external.to_le_bytes());
            h.extend((e.local_offset.min(BIG) as u32).to_le_bytes());
            h.extend(e.name.as_bytes());
            h.extend(x);
            self.out.write_all(&h).map_err(io)?;
        }
        let end = self.out.stream_position().map_err(io)?;
        let (n, size) = (self.done.len() as u64, end - start);
        let mut t = Vec::new();
        if n >= 0xFFFF || size >= BIG || start >= BIG {
            t.extend(0x0606_4b50u32.to_le_bytes());
            t.extend(44u64.to_le_bytes());
            t.extend([63, 3, 45, 0]);
            t.extend([0u8; 8]);
            for v in [n, n, size, start] {
                t.extend(v.to_le_bytes());
            }
            t.extend(0x0706_4b50u32.to_le_bytes());
            t.extend([0u8; 4]);
            t.extend(end.to_le_bytes());
            t.extend(1u32.to_le_bytes());
        }
        t.extend(0x0605_4b50u32.to_le_bytes());
        t.extend([0u8; 4]);
        t.extend((n.min(0xFFFF) as u16).to_le_bytes());
        t.extend((n.min(0xFFFF) as u16).to_le_bytes());
        t.extend((size.min(BIG) as u32).to_le_bytes());
        t.extend((start.min(BIG) as u32).to_le_bytes());
        t.extend([0u8; 2]);
        self.out.write_all(&t).map_err(io)?;
        self.out.flush().map_err(io)?;
        self.out.get_ref().sync_all().map_err(io)
    }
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
        let entry = |size: u64, compressed: u64| ZipEntry { name: "styles.xml".into(), is_dir: false, size, compressed, method: 8, local_offset: 0, ..Default::default() };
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
