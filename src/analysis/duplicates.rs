//! Duplicate finder: size → partial hash (first + last 16 KB) → full
//! XXH3-128 hash. Only files that share a size are ever read, and only files
//! that share a partial hash are read completely.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::fs::entry::ATTR_REPARSE;
use xxhash_rust::xxh3::{xxh3_128, Xxh3};

#[derive(Clone, Debug)]
pub struct DupFile {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub struct DupGroup {
    pub size: u64,
    pub files: Vec<DupFile>,
}

impl DupGroup {
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64 - 1)
    }
}

pub struct DupProgress {
    pub phase: &'static str,
    pub files: u64,
    pub bytes_hashed: u64,
}

pub struct DupResult {
    pub groups: Vec<DupGroup>,
    pub files_scanned: u64,
    pub elapsed: Duration,
    pub cancelled: bool,
}

const PARTIAL: u64 = 16 * 1024;

fn partial_hash(path: &Path, size: u64) -> Option<u128> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; (PARTIAL.min(size)) as usize];
    f.read_exact(&mut buf).ok()?;
    if size > 2 * PARTIAL {
        f.seek(SeekFrom::End(-(PARTIAL as i64))).ok()?;
        let mut tail = vec![0u8; PARTIAL as usize];
        f.read_exact(&mut tail).ok()?;
        buf.extend_from_slice(&tail);
    }
    Some(xxh3_128(&buf))
}

fn full_hash(path: &Path, cancel: &AtomicBool, hashed: &mut u64) -> Option<u128> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Xxh3::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        *hashed += n as u64;
        h.update(&buf[..n]);
    }
    Some(h.digest128())
}

pub fn find(root: &Path, min_size: u64, cancel: &AtomicBool, progress: &dyn Fn(DupProgress)) -> DupResult {
    let start = Instant::now();
    let mut by_size: HashMap<u64, Vec<DupFile>> = HashMap::new();
    let mut files = 0u64;
    let mut last = Instant::now();
    let mut stack = vec![root.to_path_buf()];
    // Phase 1: collect sizes.
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return DupResult { groups: vec![], files_scanned: files, elapsed: start.elapsed(), cancelled: true };
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for item in rd.flatten() {
            let Ok(md) = item.metadata() else { continue };
            if md.is_dir() {
                let name = item.file_name().to_string_lossy().to_string();
                if crate::fs::entry::attributes(&md) & ATTR_REPARSE == 0 && !crate::search::walker::skip_dir(&name) {
                    stack.push(item.path());
                }
            } else if md.len() >= min_size.max(1) {
                files += 1;
                by_size.entry(md.len()).or_default().push(DupFile { path: item.path(), modified: md.modified().ok() });
            }
        }
        if last.elapsed() > Duration::from_millis(150) {
            last = Instant::now();
            progress(DupProgress { phase: "Listing files", files, bytes_hashed: 0 });
        }
    }
    // Phase 2 and 3: partial then full hashes, only for size collisions.
    let mut hashed = 0u64;
    let mut groups = Vec::new();
    let mut candidates: Vec<(u64, Vec<DupFile>)> = by_size.into_iter().filter(|(_, v)| v.len() > 1).collect();
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    for (size, list) in candidates {
        let mut by_partial: HashMap<u128, Vec<DupFile>> = HashMap::new();
        for f in list {
            if cancel.load(Ordering::Relaxed) {
                return DupResult { groups, files_scanned: files, elapsed: start.elapsed(), cancelled: true };
            }
            if let Some(h) = partial_hash(&f.path, size) {
                hashed += PARTIAL.min(size) * 2;
                by_partial.entry(h).or_default().push(f);
            }
        }
        for (_, same_partial) in by_partial.into_iter().filter(|(_, v)| v.len() > 1) {
            let mut by_full: HashMap<u128, Vec<DupFile>> = HashMap::new();
            if size <= 2 * PARTIAL {
                // The partial hash already covered the whole file.
                by_full.insert(0, same_partial);
            } else {
                for f in same_partial {
                    if let Some(h) = full_hash(&f.path, cancel, &mut hashed) {
                        by_full.entry(h).or_default().push(f);
                    }
                    if last.elapsed() > Duration::from_millis(150) {
                        last = Instant::now();
                        progress(DupProgress { phase: "Comparing contents", files, bytes_hashed: hashed });
                    }
                }
            }
            for (_, same) in by_full.into_iter().filter(|(_, v)| v.len() > 1) {
                let mut same = same;
                same.sort_by(|a, b| a.path.cmp(&b.path));
                groups.push(DupGroup { size, files: same });
            }
        }
        if last.elapsed() > Duration::from_millis(150) {
            last = Instant::now();
            progress(DupProgress { phase: "Comparing contents", files, bytes_hashed: hashed });
        }
    }
    groups.sort_by(|a, b| b.wasted().cmp(&a.wasted()));
    DupResult { groups, files_scanned: files, elapsed: start.elapsed(), cancelled: cancel.load(Ordering::Relaxed) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_identical_files_only() {
        let d = std::env::temp_dir().join(format!("cairn-dups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("x")).unwrap();
        let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(d.join("a.bin"), &big).unwrap();
        std::fs::write(d.join("x").join("a-copy.bin"), &big).unwrap();
        // Same size, same head and tail, different middle: must NOT match.
        let mut tricky = big.clone();
        tricky[50_000] ^= 0xFF;
        std::fs::write(d.join("tricky.bin"), &tricky).unwrap();
        std::fs::write(d.join("s1.txt"), b"same small").unwrap();
        std::fs::write(d.join("s2.txt"), b"same small").unwrap();
        std::fs::write(d.join("unique.txt"), b"unique!!!!").unwrap();
        let r = find(&d, 1, &AtomicBool::new(false), &|_| {});
        assert_eq!(r.groups.len(), 2);
        assert_eq!(r.groups[0].size, 100_000);
        assert_eq!(r.groups[0].files.len(), 2);
        assert!(r.groups[0].files.iter().all(|f| !f.path.ends_with("tricky.bin")));
        assert_eq!(r.groups[1].files.len(), 2);
        assert_eq!(r.groups[0].wasted(), 100_000);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
