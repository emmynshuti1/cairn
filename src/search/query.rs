//! Search query parsing and matching.
//!
//! Plain words must all appear in the name (any order, case-insensitive).
//! Words containing `*` or `?` are wildcards matched against the whole name.
//! Typed filters: `ext:rs,toml`  `size:>10mb`  `size:<1kb`  `modified:<7d`
//! (changed within 7 days)  `modified:>1y` (older than a year)
//! `modified:today`  `type:image` (folder image video audio doc code archive)
//! `tag:red` (a colour tag's name, `any` or `none`).

use std::time::{Duration, SystemTime};

use crate::fs::entry::{classify, extension_of, Category, ATTR_HIDDEN, ATTR_SYSTEM};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindFilter {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Code,
    Archive,
}

impl KindFilter {
    pub fn from_ui(index: i32) -> Option<KindFilter> {
        match index {
            1 => Some(KindFilter::Folder),
            2 => Some(KindFilter::Image),
            3 => Some(KindFilter::Video),
            4 => Some(KindFilter::Audio),
            5 => Some(KindFilter::Document),
            6 => Some(KindFilter::Code),
            7 => Some(KindFilter::Archive),
            _ => None,
        }
    }

    fn parse(s: &str) -> Option<KindFilter> {
        match s {
            "folder" | "folders" | "dir" => Some(KindFilter::Folder),
            "image" | "images" | "picture" | "pictures" | "photo" => Some(KindFilter::Image),
            "video" | "videos" | "movie" => Some(KindFilter::Video),
            "audio" | "music" | "sound" => Some(KindFilter::Audio),
            "doc" | "docs" | "document" | "documents" => Some(KindFilter::Document),
            "code" | "source" => Some(KindFilter::Code),
            "archive" | "archives" | "zip" => Some(KindFilter::Archive),
            _ => None,
        }
    }

    pub fn matches(self, is_dir: bool, cat: Category) -> bool {
        match self {
            KindFilter::Folder => is_dir,
            KindFilter::Image => cat == Category::Image,
            KindFilter::Video => cat == Category::Video,
            KindFilter::Audio => cat == Category::Audio,
            KindFilter::Document => matches!(cat, Category::Document | Category::Spreadsheet | Category::Presentation | Category::Pdf | Category::Text),
            KindFilter::Code => cat == Category::Code,
            KindFilter::Archive => matches!(cat, Category::Archive | Category::DiskImage),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub terms: Vec<String>,
    pub globs: Vec<String>,
    pub exts: Vec<String>,
    pub kind: Option<KindFilter>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_after: Option<SystemTime>,
    pub modified_before: Option<SystemTime>,
    pub include_hidden: bool,
    /// `tag:red`: lower-case words that must be in the name of a tag; "any"
    /// and "none" ask for tagged and untagged items.
    pub tags: Vec<String>,
    /// The tag names those words are looked up in, filled in by the caller.
    pub tag_names: Vec<String>,
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.globs.is_empty()
            && self.exts.is_empty()
            && self.kind.is_none()
            && self.min_size.is_none()
            && self.max_size.is_none()
            && self.modified_after.is_none()
            && self.modified_before.is_none()
            && self.tags.is_empty()
    }

    /// Like [`Query::matches`] for a listed entry; hidden items are the
    /// list's business, and tags are known.
    pub fn matches_entry(&self, e: &crate::fs::entry::Entry) -> bool {
        self.matches(&e.name.to_lowercase(), e.is_dir, e.effective_size().unwrap_or(0), e.modified, e.attrs & !(ATTR_HIDDEN | ATTR_SYSTEM)) && self.matches_tags(e.tags)
    }

    pub fn matches_tags(&self, mask: u8) -> bool {
        self.tags.iter().all(|t| match t.as_str() {
            "any" => mask != 0,
            "none" => mask == 0,
            t => self.tag_names.iter().enumerate().any(|(i, n)| mask >> i & 1 != 0 && n.to_lowercase().contains(t)),
        })
    }

    /// Applies the UI's filter drop-downs on top of the typed query.
    pub fn apply_ui_filters(&mut self, type_index: i32, size_index: i32, date_index: i32, now: SystemTime) {
        if let Some(k) = KindFilter::from_ui(type_index) {
            self.kind = Some(k);
        }
        const MB: u64 = 1024 * 1024;
        match size_index {
            1 => self.max_size = Some(MB),
            2 => self.min_size = Some(MB),
            3 => self.min_size = Some(100 * MB),
            4 => self.min_size = Some(1024 * MB),
            _ => {}
        }
        let day = Duration::from_secs(86_400);
        match date_index {
            1 => self.modified_after = Some(start_of_today(now)),
            2 => self.modified_after = now.checked_sub(day * 7),
            3 => self.modified_after = now.checked_sub(day * 30),
            4 => self.modified_after = start_of_year(now),
            5 => self.modified_before = now.checked_sub(day * 365),
            _ => {}
        }
    }

    /// Name and metadata test. `name_lower` must be the lower-cased name.
    pub fn matches(&self, name_lower: &str, is_dir: bool, size: u64, modified: Option<SystemTime>, attrs: u32) -> bool {
        if !self.include_hidden && attrs & (ATTR_HIDDEN | ATTR_SYSTEM) != 0 {
            return false;
        }
        if !self.terms.iter().all(|t| name_lower.contains(t.as_str())) {
            return false;
        }
        if !self.globs.iter().all(|g| glob_match(g, name_lower)) {
            return false;
        }
        if !self.exts.is_empty() {
            if is_dir {
                return false;
            }
            let ext = extension_of(name_lower);
            if !self.exts.iter().any(|e| *e == ext) {
                return false;
            }
        }
        if let Some(k) = self.kind {
            let cat = if is_dir { Category::Folder } else { classify(name_lower) };
            if !k.matches(is_dir, cat) {
                return false;
            }
        }
        if self.min_size.is_some() || self.max_size.is_some() {
            if is_dir {
                return false;
            }
            if self.min_size.is_some_and(|m| size < m) || self.max_size.is_some_and(|m| size > m) {
                return false;
            }
        }
        if self.modified_after.is_some() || self.modified_before.is_some() {
            let Some(m) = modified else { return false };
            if self.modified_after.is_some_and(|a| m < a) || self.modified_before.is_some_and(|b| m > b) {
                return false;
            }
        }
        true
    }
}

fn start_of_today(now: SystemTime) -> SystemTime {
    match crate::util::to_local(now) {
        Some(l) => now - Duration::from_secs(l.hour as u64 * 3600 + l.minute as u64 * 60 + l.second as u64),
        None => now - Duration::from_secs(86_400),
    }
}

fn start_of_year(now: SystemTime) -> Option<SystemTime> {
    let l = crate::util::to_local(now)?;
    // Day of year from month/day (non-leap approximation is fine to ±1 day
    // only in March+ of leap years; add the leap day explicitly).
    const CUM: [u64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let leap = (l.year % 4 == 0 && l.year % 100 != 0) || l.year % 400 == 0;
    let doy = CUM[(l.month as usize).clamp(1, 12) - 1] + l.day as u64 - 1 + if leap && l.month > 2 { 1 } else { 0 };
    now.checked_sub(Duration::from_secs(doy * 86_400 + l.hour as u64 * 3600 + l.minute as u64 * 60 + l.second as u64))
}

/// Parses "10mb", "1.5 GB", "500k", "123" (bytes).
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase().replace(' ', "");
    let idx = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (num, unit) = s.split_at(idx);
    let n: f64 = num.parse().ok()?;
    let mult = match unit {
        "" | "b" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" => 1024.0f64.powi(4),
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// Parses "7d", "2w", "3m" (months), "1y", "12h".
fn parse_age(s: &str) -> Option<Duration> {
    let s = s.trim().to_ascii_lowercase();
    let (num, unit) = s.split_at(s.find(|c: char| c.is_ascii_alphabetic())?);
    let n: u64 = num.parse().ok()?;
    let secs = match unit {
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        "m" | "mo" => 30 * 86_400,
        "y" => 365 * 86_400,
        _ => return None,
    };
    Some(Duration::from_secs(n * secs))
}

/// Splits on whitespace, keeping "quoted phrases" together.
fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn parse(text: &str, now: SystemTime) -> Result<Query, String> {
    let mut q = Query::default();
    for tok in tokenize(text) {
        let lower = tok.to_lowercase();
        if let Some((key, value)) = lower.split_once(':') {
            match key {
                "ext" => {
                    q.exts.extend(value.split(',').map(|e| e.trim().trim_start_matches('.').to_string()).filter(|e| !e.is_empty()));
                    continue;
                }
                "size" => {
                    let (op, rest) = split_op(value);
                    let n = parse_size(rest).ok_or_else(|| format!("Didn't understand size \"{value}\" — try size:>10mb"))?;
                    match op {
                        "<" | "<=" => q.max_size = Some(n),
                        _ => q.min_size = Some(n),
                    }
                    continue;
                }
                "modified" | "date" | "changed" => {
                    if value == "today" {
                        q.modified_after = Some(start_of_today(now));
                        continue;
                    }
                    if value == "yesterday" {
                        q.modified_after = Some(start_of_today(now) - Duration::from_secs(86_400));
                        q.modified_before = Some(start_of_today(now));
                        continue;
                    }
                    let (op, rest) = split_op(value);
                    let age = parse_age(rest).ok_or_else(|| format!("Didn't understand date \"{value}\" — try modified:<7d"))?;
                    let edge = now.checked_sub(age).unwrap_or(SystemTime::UNIX_EPOCH);
                    match op {
                        ">" | ">=" => q.modified_before = Some(edge),
                        _ => q.modified_after = Some(edge),
                    }
                    continue;
                }
                "tag" | "tags" => {
                    q.tags.extend(value.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()));
                    continue;
                }
                "type" | "kind" => {
                    q.kind = Some(KindFilter::parse(value).ok_or_else(|| format!("Unknown type \"{value}\" — use folder, image, video, audio, doc, code or archive"))?);
                    continue;
                }
                _ => {} // e.g. "C:" or "http:" — treat as a plain term
            }
        }
        if lower.contains('*') || lower.contains('?') {
            q.globs.push(lower);
        } else {
            q.terms.push(lower);
        }
    }
    Ok(q)
}

fn split_op(v: &str) -> (&str, &str) {
    for op in [">=", "<=", ">", "<", "="] {
        if let Some(rest) = v.strip_prefix(op) {
            return (op, rest);
        }
    }
    ("", v)
}

/// Wildcard match: `*` any run, `?` one character. Both inputs lower-case.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            mark = ni;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    #[test]
    fn plain_terms_any_order() {
        let q = parse("report 2026", now()).unwrap();
        assert!(q.matches("annual 2026 report.pdf", false, 1, None, 0));
        assert!(!q.matches("annual report.pdf", false, 1, None, 0));
    }

    #[test]
    fn typed_filters() {
        let q = parse("ext:rs,toml size:>1kb", now()).unwrap();
        assert_eq!(q.exts, vec!["rs", "toml"]);
        assert_eq!(q.min_size, Some(1024));
        assert!(q.matches("main.rs", false, 2048, None, 0));
        assert!(!q.matches("main.rs", false, 10, None, 0));
        assert!(!q.matches("main.py", false, 2048, None, 0));

        let q = parse("modified:<7d", now()).unwrap();
        let recent = now() - Duration::from_secs(86_400);
        let old = now() - Duration::from_secs(86_400 * 30);
        assert!(q.matches("a", false, 0, Some(recent), 0));
        assert!(!q.matches("a", false, 0, Some(old), 0));

        let q = parse("type:image", now()).unwrap();
        assert!(q.matches("a.png", false, 0, None, 0));
        assert!(!q.matches("a.txt", false, 0, None, 0));
        assert!(parse("size:>lots", now()).is_err());
        assert!(parse("type:spaceship", now()).is_err());
    }

    #[test]
    fn globs_and_quotes() {
        assert!(glob_match("*.log", "server.log"));
        assert!(!glob_match("*.log", "server.log.1"));
        assert!(glob_match("img_??.jpg", "img_01.jpg"));
        assert!(glob_match("a*b*c", "aXXbYYc"));
        let q = parse("\"my notes\"", now()).unwrap();
        assert_eq!(q.terms, vec!["my notes"]);
    }

    #[test]
    fn hidden_files_excluded_by_default() {
        let q = parse("x", now()).unwrap();
        assert!(!q.matches("x.txt", false, 0, None, ATTR_HIDDEN));
        let mut q2 = q.clone();
        q2.include_hidden = true;
        assert!(q2.matches("x.txt", false, 0, None, ATTR_HIDDEN));
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("10mb"), Some(10 * 1024 * 1024));
        assert_eq!(parse_size("1.5 GB"), Some((1.5 * 1024.0 * 1024.0 * 1024.0) as u64));
        assert_eq!(parse_size("512"), Some(512));
        assert_eq!(parse_size("x"), None);
    }

    #[test]
    fn tags() {
        let mut q = parse("tag:red", now()).unwrap();
        q.tag_names = vec!["Red".into(), "Orange".into()];
        assert!(q.matches_tags(0b01) && q.matches_tags(0b11) && !q.matches_tags(0b10) && !q.matches_tags(0));
        assert!(parse("tag:none", now()).unwrap().matches_tags(0));
        assert!(parse("tag:any", now()).unwrap().matches_tags(4));
        assert!(!q.is_empty());
    }

    #[test]
    fn ui_filters() {
        let mut q = Query::default();
        q.apply_ui_filters(1, 3, 2, now());
        assert_eq!(q.kind, Some(KindFilter::Folder));
        assert_eq!(q.min_size, Some(100 * 1024 * 1024));
        assert!(q.modified_after.is_some());
    }
}
