//! Folder size scanner for the Storage view.
//!
//! Memory stays bounded even for whole drives: every folder becomes a node,
//! but each folder keeps only its largest files individually (the rest are
//! summarised as "N smaller files"). Global "largest files" and per-type
//! totals are tracked separately.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::fs::entry::{classify, display_name, Category, ATTR_REPARSE};

const FILES_KEPT_PER_FOLDER: usize = 24;
const LARGEST_FILES_KEPT: usize = 200;

#[derive(Clone, Debug)]
pub struct FileItem {
    pub name: String,
    pub size: u64,
    pub category: Category,
}

#[derive(Clone, Debug)]
pub struct DirNode {
    pub name: String,
    pub path: PathBuf,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Total size of everything below (filled after the scan).
    pub size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    /// Largest files directly inside this folder.
    pub top_files: Vec<FileItem>,
    pub other_files_size: u64,
    pub other_files_count: u64,
    pub denied: bool,
}

#[derive(Debug, Default)]
pub struct SizeTree {
    pub nodes: Vec<DirNode>,
    pub largest_files: Vec<(PathBuf, u64, Category)>,
    pub by_type: HashMap<Category, (u64, u64)>,
    pub denied_folders: u64,
    pub elapsed: Duration,
    pub cancelled: bool,
}

impl SizeTree {
    pub fn root(&self) -> Option<&DirNode> {
        self.nodes.first()
    }

    pub fn find(&self, path: &Path) -> Option<usize> {
        self.nodes.iter().position(|n| crate::fs::paths::eq_ignore_case(&n.path, path))
    }

    /// Children of a folder (folders first by size, then kept files) as
    /// display rows: (label, size, category, is_dir, node index or usize::MAX).
    pub fn children_rows(&self, idx: usize) -> Vec<(String, u64, Category, bool, usize)> {
        let node = &self.nodes[idx];
        let mut rows: Vec<(String, u64, Category, bool, usize)> = node.children.iter().map(|&c| (self.nodes[c].name.clone(), self.nodes[c].size, Category::Folder, true, c)).collect();
        rows.extend(node.top_files.iter().map(|f| (f.name.clone(), f.size, f.category, false, usize::MAX)));
        if node.other_files_count > 0 {
            rows.push((format!("{} smaller files", crate::util::format_count(node.other_files_count)), node.other_files_size, Category::Generic, false, usize::MAX));
        }
        rows.sort_by(|a, b| b.1.cmp(&a.1));
        rows
    }

    /// All folders below `idx` sorted by size (largest first), excluding `idx`.
    pub fn largest_folders(&self, idx: usize, limit: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = self.nodes[idx].children.clone();
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.nodes[i].children.iter().copied());
        }
        out.sort_by(|&a, &b| self.nodes[b].size.cmp(&self.nodes[a].size));
        out.truncate(limit);
        out
    }
}

pub struct ScanProgress {
    pub files: u64,
    pub bytes: u64,
    pub current: String,
}

pub fn scan(root: &Path, cancel: &AtomicBool, progress: &dyn Fn(ScanProgress)) -> SizeTree {
    let start = Instant::now();
    let mut tree = SizeTree::default();
    let mut heap: BinaryHeap<Reverse<(u64, PathBuf, u8)>> = BinaryHeap::new();
    let mut files_seen = 0u64;
    let mut bytes_seen = 0u64;
    let mut last = Instant::now();

    tree.nodes.push(DirNode {
        name: display_name(root),
        path: root.to_path_buf(),
        parent: None,
        children: vec![],
        size: 0,
        file_count: 0,
        dir_count: 0,
        top_files: vec![],
        other_files_size: 0,
        other_files_count: 0,
        denied: false,
    });
    let mut stack = vec![0usize];
    while let Some(idx) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            tree.cancelled = true;
            break;
        }
        let dir = tree.nodes[idx].path.clone();
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => {
                tree.nodes[idx].denied = true;
                tree.denied_folders += 1;
                continue;
            }
        };
        let mut files: Vec<FileItem> = Vec::new();
        for item in rd.flatten() {
            let Ok(md) = item.metadata() else { continue };
            let attrs = crate::fs::entry::attributes(&md);
            let name = item.file_name().to_string_lossy().into_owned();
            if md.is_dir() {
                if attrs & ATTR_REPARSE != 0 || crate::search::walker::skip_dir(&name) {
                    continue; // links would double-count; system folders are opaque
                }
                let child = tree.nodes.len();
                tree.nodes.push(DirNode {
                    name,
                    path: item.path(),
                    parent: Some(idx),
                    children: vec![],
                    size: 0,
                    file_count: 0,
                    dir_count: 0,
                    top_files: vec![],
                    other_files_size: 0,
                    other_files_count: 0,
                    denied: false,
                });
                tree.nodes[idx].children.push(child);
                stack.push(child);
            } else {
                let size = md.len();
                let category = classify(&name);
                files_seen += 1;
                bytes_seen += size;
                let e = tree.by_type.entry(category).or_default();
                e.0 += size;
                e.1 += 1;
                if heap.len() < LARGEST_FILES_KEPT || heap.peek().is_some_and(|Reverse((s, _, _))| size > *s) {
                    heap.push(Reverse((size, item.path(), category as u8)));
                    if heap.len() > LARGEST_FILES_KEPT {
                        heap.pop();
                    }
                }
                files.push(FileItem { name, size, category });
            }
        }
        files.sort_by(|a, b| b.size.cmp(&a.size));
        let node = &mut tree.nodes[idx];
        node.file_count = files.len() as u64;
        node.size = files.iter().map(|f| f.size).sum();
        if files.len() > FILES_KEPT_PER_FOLDER {
            let rest = files.split_off(FILES_KEPT_PER_FOLDER);
            node.other_files_count = rest.len() as u64;
            node.other_files_size = rest.iter().map(|f| f.size).sum();
        }
        node.top_files = files;
        if last.elapsed() > Duration::from_millis(150) {
            last = Instant::now();
            progress(ScanProgress { files: files_seen, bytes: bytes_seen, current: dir.to_string_lossy().into_owned() });
        }
    }
    // Children were always created after their parent: aggregate bottom-up.
    for i in (1..tree.nodes.len()).rev() {
        let (size, files, dirs) = (tree.nodes[i].size, tree.nodes[i].file_count, tree.nodes[i].dir_count);
        if let Some(p) = tree.nodes[i].parent {
            tree.nodes[p].size += size;
            tree.nodes[p].file_count += files;
            tree.nodes[p].dir_count += dirs + 1;
        }
    }
    let mut largest: Vec<(PathBuf, u64, Category)> = heap.into_iter().map(|Reverse((s, p, c))| (p, s, category_from_u8(c))).collect();
    largest.sort_by(|a, b| b.1.cmp(&a.1));
    tree.largest_files = largest;
    tree.elapsed = start.elapsed();
    progress(ScanProgress { files: files_seen, bytes: bytes_seen, current: String::new() });
    tree
}

fn category_from_u8(v: u8) -> Category {
    use Category::*;
    [Folder, Generic, Image, Video, Audio, Code, Text, Document, Spreadsheet, Presentation, Pdf, Archive, Executable, Font, DiskImage, Shortcut].get(v as usize).copied().unwrap_or(Generic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_aggregate_bottom_up() {
        let d = std::env::temp_dir().join(format!("cairn-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("top.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(d.join("a/mid.txt"), vec![0u8; 300]).unwrap();
        std::fs::write(d.join("a/b/deep.png"), vec![0u8; 700]).unwrap();
        for i in 0..30 {
            std::fs::write(d.join(format!("a/small{i}.txt")), vec![0u8; 1]).unwrap();
        }
        let tree = scan(&d, &AtomicBool::new(false), &|_| {});
        let root = tree.root().unwrap();
        assert_eq!(root.size, 1000 + 300 + 700 + 30);
        assert_eq!(root.file_count, 33);
        assert_eq!(root.dir_count, 2);
        let a = tree.find(&d.join("a")).unwrap();
        assert_eq!(tree.nodes[a].size, 300 + 700 + 30);
        assert_eq!(tree.nodes[a].top_files.len(), FILES_KEPT_PER_FOLDER);
        assert_eq!(tree.nodes[a].other_files_count, 31 - FILES_KEPT_PER_FOLDER as u64);
        assert_eq!(tree.largest_files[0].1, 1000);
        assert_eq!(tree.by_type[&Category::Image], (700, 1));
        let rows = tree.children_rows(0);
        assert_eq!(rows[0].1, 1030, "folder a is the largest child");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
