//! Large-file text preview. Instead of loading a file into memory, the
//! worker builds a line index (byte offset of every line start) in one
//! streaming pass, and the UI reads only the lines on screen. A 200 MB log
//! costs the index (~8 bytes per line), not 200 MB.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::text::TextError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Cp1252,
}

impl Encoding {
    pub fn label(self, bom: bool) -> &'static str {
        match (self, bom) {
            (Encoding::Utf8, true) => "UTF-8 with BOM",
            (Encoding::Utf8, false) => "UTF-8",
            (Encoding::Utf16Le, _) => "UTF-16 LE",
            (Encoding::Utf16Be, _) => "UTF-16 BE",
            (Encoding::Cp1252, _) => "Windows-1252",
        }
    }
}

pub struct TextIndex {
    /// Byte offset where each line starts (after any BOM).
    pub offsets: Vec<u64>,
    /// Byte offset where indexed text ends (file length or the limit).
    pub end: u64,
    pub encoding: Encoding,
    pub bom: bool,
    /// The file is longer than the preview limit.
    pub truncated: bool,
    pub file_len: u64,
}

impl TextIndex {
    pub fn lines(&self) -> usize {
        self.offsets.len()
    }
}

/// Builds the line index for up to `limit` bytes.
pub fn index(path: &Path, limit: u64) -> Result<TextIndex, TextError> {
    let mut f = File::open(path).map_err(|e| TextError::Io(e.to_string()))?;
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut head = vec![0u8; 64 * 1024];
    let n = read_full(&mut f, &mut head).map_err(|e| TextError::Io(e.to_string()))?;
    head.truncate(n);
    let (encoding, bom_len) = if head.starts_with(&[0xFF, 0xFE]) {
        (Encoding::Utf16Le, 2)
    } else if head.starts_with(&[0xFE, 0xFF]) {
        (Encoding::Utf16Be, 2)
    } else if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (Encoding::Utf8, 3)
    } else {
        if crate::search::content::is_binary(&head) {
            return Err(TextError::Binary);
        }
        // UTF-8 unless the start of the file isn't valid UTF-8.
        let valid = match std::str::from_utf8(&head) {
            Ok(_) => true,
            Err(e) => e.valid_up_to() + 4 >= head.len() && n == head.capacity(),
        };
        (if valid { Encoding::Utf8 } else { Encoding::Cp1252 }, 0)
    };
    let end = file_len.min(limit + bom_len as u64);
    let mut offsets = vec![bom_len as u64];
    f.seek(SeekFrom::Start(0)).map_err(|e| TextError::Io(e.to_string()))?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut pos = 0u64;
    let wide = matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be);
    let mut carry: Option<u8> = None; // odd byte across chunk boundary (UTF-16)
    while pos < end {
        let want = ((end - pos) as usize).min(buf.len());
        let got = read_full(&mut f, &mut buf[..want]).map_err(|e| TextError::Io(e.to_string()))?;
        if got == 0 {
            break;
        }
        let chunk = &buf[..got];
        if wide {
            // Newline is 0x0A 0x00 (LE) or 0x00 0x0A (BE) at an even offset.
            let mut i = 0usize;
            if let Some(prev) = carry.take() {
                let unit = if encoding == Encoding::Utf16Le { [prev, chunk[0]] } else { [prev, chunk[0]] };
                if (encoding == Encoding::Utf16Le && unit == [0x0A, 0x00]) || (encoding == Encoding::Utf16Be && unit == [0x00, 0x0A]) {
                    offsets.push(pos + 1);
                }
                i = 1;
            }
            while i + 1 < chunk.len() {
                let abs = pos + i as u64;
                if abs >= bom_len as u64 && (abs - bom_len as u64) % 2 == 0 {
                    let hit = if encoding == Encoding::Utf16Le { chunk[i] == 0x0A && chunk[i + 1] == 0 } else { chunk[i] == 0 && chunk[i + 1] == 0x0A };
                    if hit {
                        offsets.push(abs + 2);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i < chunk.len() {
                carry = Some(chunk[i]);
            }
        } else {
            for (i, &b) in chunk.iter().enumerate() {
                if b == b'\n' {
                    offsets.push(pos + i as u64 + 1);
                }
            }
        }
        pos += got as u64;
    }
    // A trailing newline doesn't start a real line.
    if offsets.len() > 1 && *offsets.last().unwrap() >= end {
        offsets.pop();
    }
    Ok(TextIndex { offsets, end, encoding, bom: bom_len > 0, truncated: file_len > end, file_len })
}

fn read_full(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = f.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

/// Reads line `i` (without its line break), capped at `max_chars`.
pub fn read_line(f: &mut File, idx: &TextIndex, i: usize, max_chars: usize) -> String {
    let Some(&start) = idx.offsets.get(i) else { return String::new() };
    let stop = idx.offsets.get(i + 1).copied().unwrap_or(idx.end);
    let wide = matches!(idx.encoding, Encoding::Utf16Le | Encoding::Utf16Be);
    let max_bytes = (max_chars * if wide { 2 } else { 4 }) as u64 + 8;
    let len = stop.saturating_sub(start).min(max_bytes) as usize;
    let mut buf = vec![0u8; len];
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let n = read_full(f, &mut buf).unwrap_or(0);
    buf.truncate(n);
    let cut = stop - start > max_bytes;
    let mut s = match idx.encoding {
        Encoding::Utf8 => String::from_utf8_lossy(&buf).into_owned(),
        Encoding::Cp1252 => buf.iter().map(|&b| super::text::cp1252_char(b)).collect(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let le = idx.encoding == Encoding::Utf16Le;
            let units: Vec<u16> = buf.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
            String::from_utf16_lossy(&units)
        }
    };
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    let s = s.replace('\t', "    ");
    if cut || s.chars().count() > max_chars { s.chars().take(max_chars).collect::<String>() + "…" } else { s }
}

/// One hex-dump line (16 bytes) at `row`: "00000010  48 65 6C …  |Hel…|".
pub fn hex_line(f: &mut File, row: u64) -> String {
    let mut buf = [0u8; 16];
    if f.seek(SeekFrom::Start(row * 16)).is_err() {
        return String::new();
    }
    let n = read_full(f, &mut buf).unwrap_or(0);
    let mut s = format!("{:08X}  ", row * 16);
    for i in 0..16 {
        if i < n {
            s.push_str(&format!("{:02X} ", buf[i]));
        } else {
            s.push_str("   ");
        }
        if i == 7 {
            s.push(' ');
        }
    }
    s.push_str(" |");
    for &b in &buf[..n] {
        s.push(if (0x20..0x7F).contains(&b) { b as char } else { '·' });
    }
    s.push('|');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("cairn-textdoc-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn indexes_and_reads_lines() {
        let p = tmp("a.txt", b"first\r\nsecond\nthird line\n");
        let idx = index(&p, 1 << 20).ok().unwrap();
        assert_eq!(idx.lines(), 3);
        let mut f = File::open(&p).unwrap();
        assert_eq!(read_line(&mut f, &idx, 0, 100), "first");
        assert_eq!(read_line(&mut f, &idx, 2, 100), "third line");
        assert_eq!(read_line(&mut f, &idx, 2, 3), "thi…");
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn utf16_and_limits() {
        let mut v = vec![0xFF, 0xFE];
        for u in "één\ntwo\n".encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        let p = tmp("u16.txt", &v);
        let idx = index(&p, 1 << 20).ok().unwrap();
        assert_eq!(idx.encoding, Encoding::Utf16Le);
        let mut f = File::open(&p).unwrap();
        assert_eq!(read_line(&mut f, &idx, 0, 100), "één");
        assert_eq!(read_line(&mut f, &idx, 1, 100), "two");
        std::fs::remove_file(&p).unwrap();

        let big: Vec<u8> = (0..10_000).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
        let p = tmp("big.txt", &big);
        let idx = index(&p, 1000).ok().unwrap();
        assert!(idx.truncated);
        assert!(idx.lines() < 200);
        let full = index(&p, 1 << 30).ok().unwrap();
        assert_eq!(full.lines(), 10_000);
        let mut f = File::open(&p).unwrap();
        assert_eq!(read_line(&mut f, &full, 9_999, 100), "line 9999");
        assert!(hex_line(&mut f, 0).starts_with("00000000  6C 69 6E 65"));
        std::fs::remove_file(&p).unwrap();
        assert!(matches!(index(&tmp("bin", b"ab\0cd"), 100), Err(TextError::Binary)));
    }
}
