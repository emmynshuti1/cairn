//! Parallel folder walker for search. A small pool of threads shares a stack
//! of folders; matches stream to the sink in batches. Cancellable at any
//! point; system folders and links are skipped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::content::ContentMatcher;
use super::query::Query;
use crate::fs::entry::{Entry, ATTR_REPARSE};

pub struct SearchParams {
    pub roots: Vec<PathBuf>,
    pub query: Query,
    pub content: Option<ContentMatcher>,
    pub threads: usize,
    pub max_results: usize,
    /// Tagged items by [`crate::db::tag_key`], for `tag:` searches.
    pub tags: Arc<HashMap<PathBuf, u8>>,
    /// Leave out items directly in the root folders (they are listed already).
    pub skip_top: bool,
}

pub enum SearchEvent {
    Batch(Vec<Entry>),
    Progress { folders: u64, files: u64, current: String },
    Done { folders: u64, files: u64, matches: u64, elapsed: Duration, truncated: bool, cancelled: bool },
}

/// Folder names never descended into.
pub fn skip_dir(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "$recycle.bin" | "system volume information" | "$windows.~bt" | "$windows.~ws" | "config.msi" | "recovery")
}

struct Work {
    stack: Mutex<Vec<PathBuf>>,
    cv: Condvar,
    busy: AtomicUsize,
}

/// Runs a search on the calling thread (which coordinates `threads` walkers)
/// and returns when done or cancelled.
pub fn run(params: SearchParams, cancel: Arc<AtomicBool>, sink: &(dyn Fn(SearchEvent) + Sync)) {
    let start = Instant::now();
    let work = Arc::new(Work { stack: Mutex::new(params.roots.clone()), cv: Condvar::new(), busy: AtomicUsize::new(0) });
    let folders = AtomicU64::new(0);
    let files = AtomicU64::new(0);
    let matches = AtomicU64::new(0);
    let results: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    let last_flush = Mutex::new(Instant::now());
    let current = Mutex::new(String::new());
    let truncated = AtomicBool::new(false);
    let threads = params.threads.clamp(1, 8);
    let params = &params;

    let flush = |force: bool| {
        let mut lf = last_flush.lock().unwrap();
        if !force && lf.elapsed() < Duration::from_millis(150) {
            return;
        }
        *lf = Instant::now();
        let batch = std::mem::take(&mut *results.lock().unwrap());
        if !batch.is_empty() {
            sink(SearchEvent::Batch(batch));
        }
        sink(SearchEvent::Progress { folders: folders.load(Ordering::Relaxed), files: files.load(Ordering::Relaxed), current: current.lock().unwrap().clone() });
    };

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let work = work.clone();
            let cancel = cancel.clone();
            let (folders, files, matches, results, current, truncated, flush) = (&folders, &files, &matches, &results, &current, &truncated, &flush);
            scope.spawn(move || {
                loop {
                    // Take a folder, or finish when no one has work left.
                    let dir = {
                        let mut stack = work.stack.lock().unwrap();
                        loop {
                            if cancel.load(Ordering::Relaxed) || truncated.load(Ordering::Relaxed) {
                                work.cv.notify_all();
                                return;
                            }
                            if let Some(d) = stack.pop() {
                                work.busy.fetch_add(1, Ordering::SeqCst);
                                break d;
                            }
                            if work.busy.load(Ordering::SeqCst) == 0 {
                                work.cv.notify_all();
                                return;
                            }
                            stack = work.cv.wait_timeout(stack, Duration::from_millis(50)).unwrap().0;
                        }
                    };
                    folders.fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut c) = current.try_lock() {
                        *c = dir.to_string_lossy().into_owned();
                    }
                    let mut subdirs = Vec::new();
                    let mut local = Vec::new();
                    if let Ok(rd) = std::fs::read_dir(&dir) {
                        for item in rd.flatten() {
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            let Ok(md) = item.metadata() else { continue };
                            let name = item.file_name().to_string_lossy().into_owned();
                            let lower = name.to_lowercase();
                            let attrs = crate::fs::entry::attributes(&md);
                            let is_dir = md.is_dir();
                            if is_dir {
                                let hidden_ok = params.query.include_hidden || attrs & 0x6 == 0;
                                if attrs & ATTR_REPARSE == 0 && !skip_dir(&name) && hidden_ok {
                                    subdirs.push(item.path());
                                }
                            } else {
                                files.fetch_add(1, Ordering::Relaxed);
                            }
                            if params.skip_top && params.roots.contains(&dir) {
                                continue;
                            }
                            if params.query.matches(&lower, is_dir, md.len(), md.modified().ok(), attrs) {
                                let mut entry = Entry::from_metadata(item.path(), name, &md);
                                if !params.tags.is_empty() {
                                    entry.tags = params.tags.get(&crate::db::tag_key(&entry.path)).copied().unwrap_or(0);
                                }
                                if !params.query.matches_tags(entry.tags) {
                                    continue;
                                }
                                if let Some(cm) = &params.content {
                                    // Online-only cloud files would be downloaded by reading them.
                                    if is_dir || crate::fs::entry::cloud_state(entry.attrs) == 1 {
                                        continue;
                                    }
                                    match cm.find_in_file(&entry.path, entry.size) {
                                        Some(snippet) => entry.snippet = snippet,
                                        None => continue,
                                    }
                                }
                                local.push(entry);
                            }
                        }
                    }
                    if !subdirs.is_empty() {
                        work.stack.lock().unwrap().extend(subdirs);
                        work.cv.notify_all();
                    }
                    if !local.is_empty() {
                        let n = matches.fetch_add(local.len() as u64, Ordering::Relaxed) + local.len() as u64;
                        results.lock().unwrap().extend(local);
                        if n as usize >= params.max_results {
                            truncated.store(true, Ordering::Relaxed);
                        }
                    }
                    work.busy.fetch_sub(1, Ordering::SeqCst);
                    work.cv.notify_all();
                    flush(false);
                }
            });
        }
    });
    flush(true);
    sink(SearchEvent::Done {
        folders: folders.load(Ordering::Relaxed),
        files: files.load(Ordering::Relaxed),
        matches: matches.load(Ordering::Relaxed),
        elapsed: start.elapsed(),
        truncated: truncated.load(Ordering::Relaxed),
        cancelled: cancel.load(Ordering::Relaxed),
    });
}

/// Convenience used by tests and the index: collect all matches.
pub fn collect(roots: &[&Path], query: Query, content: Option<ContentMatcher>) -> Vec<Entry> {
    let out = Mutex::new(Vec::new());
    let params = SearchParams { roots: roots.iter().map(|p| p.to_path_buf()).collect(), query, content, threads: 2, max_results: usize::MAX, tags: Default::default(), skip_top: false };
    run(params, Arc::new(AtomicBool::new(false)), &|ev| {
        if let SearchEvent::Batch(b) = ev {
            out.lock().unwrap().extend(b);
        }
    });
    out.into_inner().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::query::parse;
    use std::time::SystemTime;

    fn tree(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cairn-walk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["a/b/c", "a/d", "e"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        std::fs::write(d.join("a/report-2026.pdf"), b"%PDF").unwrap();
        std::fs::write(d.join("a/b/c/notes.md"), b"# Notes\nThe secret word is pineapple.\n").unwrap();
        std::fs::write(d.join("a/d/main.rs"), b"fn main() {}\n").unwrap();
        std::fs::write(d.join("e/report-old.txt"), b"old").unwrap();
        d
    }

    #[test]
    fn finds_by_name_recursively() {
        let d = tree("name");
        let r = collect(&[&d], parse("report", SystemTime::now()).unwrap(), None);
        let mut names: Vec<_> = r.iter().map(|e| e.name.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["report-2026.pdf", "report-old.txt"]);
        let r = collect(&[&d], parse("ext:rs", SystemTime::now()).unwrap(), None);
        assert_eq!(r.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn content_search_with_snippet() {
        let d = tree("content");
        let cm = ContentMatcher::new("pineapple", false, false, 1 << 20).unwrap();
        let r = collect(&[&d], parse("", SystemTime::now()).unwrap(), Some(cm));
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "notes.md");
        assert_eq!(r[0].snippet, "The secret word is pineapple.");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cancellation_stops_quickly() {
        let d = tree("cancel");
        let cancel = Arc::new(AtomicBool::new(true));
        let done = Mutex::new(false);
        run(
            SearchParams { roots: vec![d.clone()], query: Query::default(), content: None, threads: 2, max_results: 10, tags: Default::default(), skip_top: false },
            cancel,
            &|ev| {
                if let SearchEvent::Done { cancelled, .. } = ev {
                    assert!(cancelled);
                    *done.lock().unwrap() = true;
                }
            },
        );
        assert!(*done.lock().unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
