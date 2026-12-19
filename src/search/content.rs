//! "Contains text" matching inside files: reads in chunks (never the whole
//! file at once), skips binary files, understands UTF-8 and UTF-16 text and
//! returns the first matching line as a snippet.

use std::io::Read;
use std::path::Path;

pub struct ContentMatcher {
    re: regex_lite::Regex,
    pub max_bytes: u64,
}

const CHUNK: usize = 256 * 1024;

impl ContentMatcher {
    pub fn new(pattern: &str, regex: bool, case_sensitive: bool, max_bytes: u64) -> Result<ContentMatcher, String> {
        let body = if regex { pattern.to_string() } else { regex_lite::escape(pattern) };
        let full = if case_sensitive { body } else { format!("(?i){body}") };
        let re = regex_lite::Regex::new(&full).map_err(|e| format!("Invalid regular expression: {e}"))?;
        Ok(ContentMatcher { re, max_bytes })
    }

    /// Returns the matching line (trimmed) if the file contains the pattern.
    pub fn find_in_file(&self, path: &Path, size: u64) -> Option<String> {
        if size > self.max_bytes || size == 0 {
            return None;
        }
        let ext = crate::fs::entry::extension_of(&path.to_string_lossy());
        if ext == "docx" {
            return super::docx::extract_text(path, self.max_bytes).and_then(|t| self.find_in_text(&t));
        }
        let mut f = std::fs::File::open(path).ok()?;
        let mut buf = vec![0u8; CHUNK];
        let mut carry = String::new();
        let mut first = true;
        let mut utf16: Option<bool> = None; // Some(true) = LE, Some(false) = BE
        let mut odd: Option<u8> = None;
        let mut read_total = 0u64;
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            read_total += n as u64;
            let mut bytes = &buf[..n];
            if first {
                first = false;
                if bytes.starts_with(&[0xFF, 0xFE]) {
                    utf16 = Some(true);
                    bytes = &bytes[2..];
                } else if bytes.starts_with(&[0xFE, 0xFF]) {
                    utf16 = Some(false);
                    bytes = &bytes[2..];
                } else {
                    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                        bytes = &bytes[3..];
                    }
                    if is_binary(bytes) {
                        return None;
                    }
                }
            }
            let text = match utf16 {
                Some(le) => {
                    let mut v: Vec<u8> = Vec::with_capacity(bytes.len() + 1);
                    if let Some(b) = odd.take() {
                        v.push(b);
                    }
                    v.extend_from_slice(bytes);
                    if v.len() % 2 == 1 {
                        odd = v.pop();
                    }
                    let units: Vec<u16> = v.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
                    String::from_utf16_lossy(&units)
                }
                None => String::from_utf8_lossy(bytes).into_owned(),
            };
            let mut combined = std::mem::take(&mut carry);
            combined.push_str(&text);
            // Search complete lines; keep the trailing partial line for the next chunk.
            let split = combined.rfind('\n').map(|i| i + 1).unwrap_or(0);
            let (complete, rest) = combined.split_at(split);
            if let Some(s) = self.find_in_text(complete) {
                return Some(s);
            }
            carry = rest.to_string();
            if carry.len() > 64 * 1024 {
                // Very long line (minified file): search it and keep only a tail.
                if let Some(s) = self.find_in_text(&carry) {
                    return Some(s);
                }
                let keep = carry.len() - 1024;
                let mut idx = keep;
                while !carry.is_char_boundary(idx) {
                    idx += 1;
                }
                carry = carry[idx..].to_string();
            }
            if read_total >= self.max_bytes {
                break;
            }
        }
        if !carry.is_empty() { self.find_in_text(&carry) } else { None }
    }

    pub fn find_in_text(&self, text: &str) -> Option<String> {
        let m = self.re.find(text)?;
        let start = text[..m.start()].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = text[m.end()..].find('\n').map(|i| m.end() + i).unwrap_or(text.len());
        Some(snippet(&text[start..end], m.start() - start))
    }
}

/// Trims a matching line to ~120 characters around the match.
fn snippet(line: &str, match_at: usize) -> String {
    let line = line.trim_end_matches('\r');
    let chars: Vec<char> = line.chars().collect();
    let at_char = line[..match_at.min(line.len())].chars().count();
    let start = at_char.saturating_sub(40);
    let end = (start + 120).min(chars.len());
    let mut s: String = chars[start..end].iter().collect::<String>().trim().to_string();
    if start > 0 {
        s = format!("…{s}");
    }
    if end < chars.len() {
        s.push('…');
    }
    s.replace('\t', " ")
}

/// A NUL byte in the first 8 KB means binary (UTF-16 is detected by BOM first).
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8192)].contains(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpfile(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cairn-content-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn finds_text_and_snippet() {
        let p = tmpfile("a.rs", b"fn main() {\n    let answer = 42;\n}\n");
        let m = ContentMatcher::new("ANSWER", false, false, 1 << 20).unwrap();
        assert_eq!(m.find_in_file(&p, 40).as_deref(), Some("let answer = 42;"));
        let cs = ContentMatcher::new("ANSWER", false, true, 1 << 20).unwrap();
        assert_eq!(cs.find_in_file(&p, 40), None);
        let re = ContentMatcher::new(r"answer\s*=\s*\d+", true, false, 1 << 20).unwrap();
        assert!(re.find_in_file(&p, 40).is_some());
    }

    #[test]
    fn match_across_chunk_boundary() {
        let mut data = vec![b'x'; CHUNK - 3];
        data.push(b'\n');
        data.extend_from_slice(b"needle here\n");
        let p = tmpfile("big.txt", &data);
        let m = ContentMatcher::new("needle", false, false, 1 << 24).unwrap();
        assert_eq!(m.find_in_file(&p, data.len() as u64).as_deref(), Some("needle here"));
    }

    #[test]
    fn skips_binary_and_reads_utf16() {
        let p = tmpfile("bin.dat", b"abc\0def needle");
        let m = ContentMatcher::new("needle", false, false, 1 << 20).unwrap();
        assert_eq!(m.find_in_file(&p, 14), None);

        let mut utf16 = vec![0xFF, 0xFE];
        for u in "hello Wörld\r\n".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let p = tmpfile("u16.txt", &utf16);
        let m = ContentMatcher::new("wörld", false, false, 1 << 20).unwrap();
        assert_eq!(m.find_in_file(&p, utf16.len() as u64).as_deref(), Some("hello Wörld"));
    }

    #[test]
    fn respects_size_limit() {
        let p = tmpfile("limit.txt", b"needle");
        let m = ContentMatcher::new("needle", false, false, 3).unwrap();
        assert_eq!(m.find_in_file(&p, 6), None);
    }
}
