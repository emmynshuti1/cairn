//! Bounded text reading for previews: reads at most `limit` bytes, detects
//! the encoding (UTF-8 with or without BOM, UTF-16 LE/BE) and refuses binary.

use std::io::Read;
use std::path::Path;

pub struct TextPreview {
    pub lines: Vec<String>,
    pub truncated: bool,
    pub encoding: &'static str,
}

#[derive(Debug)]
pub enum TextError {
    Binary,
    Io(String),
}

pub const MAX_LINES: usize = 3000;
pub const MAX_LINE_CHARS: usize = 400;

pub fn read(path: &Path, limit: usize) -> Result<TextPreview, TextError> {
    let mut f = std::fs::File::open(path).map_err(|e| TextError::Io(e.to_string()))?;
    let total = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf = Vec::with_capacity(limit.min(total as usize) + 4);
    f.by_ref().take(limit as u64).read_to_end(&mut buf).map_err(|e| TextError::Io(e.to_string()))?;
    let mut truncated = total > buf.len() as u64;
    let (text, encoding) = decode(&buf, truncated)?;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        if lines.len() >= MAX_LINES {
            truncated = true;
            break;
        }
        let line = line.trim_end_matches('\r').replace('\t', "    ");
        let line = if line.chars().count() > MAX_LINE_CHARS { line.chars().take(MAX_LINE_CHARS).collect::<String>() + "…" } else { line };
        lines.push(line);
    }
    // A file cut mid-line shouldn't show a half line as if it were complete.
    if truncated && lines.len() > 1 && !text.ends_with('\n') {
        lines.pop();
    }
    Ok(TextPreview { lines, truncated, encoding })
}

/// `cut` says the buffer may end mid-character because of a read limit.
pub fn decode(buf: &[u8], cut: bool) -> Result<(String, &'static str), TextError> {
    if buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF]) {
        let le = buf[0] == 0xFF;
        let units: Vec<u16> = buf[2..].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        return Ok((String::from_utf16_lossy(&units), if le { "UTF-16 LE" } else { "UTF-16 BE" }));
    }
    let (body, bom) = if buf.starts_with(&[0xEF, 0xBB, 0xBF]) { (&buf[3..], true) } else { (buf, false) };
    if crate::search::content::is_binary(body) {
        return Err(TextError::Binary);
    }
    match std::str::from_utf8(body) {
        Ok(s) => Ok((s.to_string(), if bom { "UTF-8 with BOM" } else { "UTF-8" })),
        Err(e) if cut && e.valid_up_to() + 4 >= body.len() => {
            // Cut in the middle of a multi-byte character by the read limit.
            Ok((String::from_utf8_lossy(&body[..e.valid_up_to()]).into_owned(), "UTF-8"))
        }
        Err(_) => {
            // Not UTF-8: treat as Windows-1252 (the common legacy encoding).
            Ok((body.iter().map(|&b| cp1252_char(b)).collect(), "Windows-1252"))
        }
    }
}

pub fn cp1252_char(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_encodings() {
        assert_eq!(decode(b"plain", false).ok().unwrap().1, "UTF-8");
        assert_eq!(decode(&[0xEF, 0xBB, 0xBF, b'h', b'i'], false).ok().unwrap(), ("hi".to_string(), "UTF-8 with BOM"));
        let (s, e) = decode(&[0xFF, 0xFE, b'h', 0, b'i', 0], false).ok().unwrap();
        assert_eq!((s.as_str(), e), ("hi", "UTF-16 LE"));
        // A read cut inside a multi-byte character is still UTF-8...
        let (s, e) = decode(&[b'c', b'a', b'f', 0xC3], true).ok().unwrap();
        assert_eq!((s.as_str(), e), ("caf", "UTF-8"));
        // ...but a complete file with a stray high byte is Windows-1252.
        let (s, e) = decode(&[b'c', b'a', b'f', 0xE9], false).ok().unwrap();
        assert_eq!((s.as_str(), e), ("café", "Windows-1252"));
        assert!(matches!(decode(b"a\0b", false), Err(TextError::Binary)));
    }

    #[test]
    fn reads_with_limit() {
        let p = std::env::temp_dir().join(format!("cairn-text-{}.txt", std::process::id()));
        std::fs::write(&p, "line1\r\nline2\n\tindented\nlast line here").unwrap();
        let t = read(&p, 1024).ok().unwrap();
        assert_eq!(t.lines, vec!["line1", "line2", "    indented", "last line here"]);
        assert!(!t.truncated);
        let t = read(&p, 10).ok().unwrap();
        assert!(t.truncated);
        assert_eq!(t.lines, vec!["line1"]);
        std::fs::remove_file(&p).unwrap();
    }
}
