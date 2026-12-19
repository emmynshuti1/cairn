//! Compares two folders with everything in them, and plans how to bring one
//! in line with the other. Only reads; copying and deleting go through the
//! job queue.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use super::entry::{attributes, ATTR_REPARSE};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Diff {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// Same time but different content.
    Different,
    Same,
}

#[derive(Clone, Debug)]
pub struct Row {
    /// Path inside both folders.
    pub rel: PathBuf,
    pub is_dir: bool,
    pub diff: Diff,
    pub left: Option<(u64, Option<SystemTime>)>,
    pub right: Option<(u64, Option<SystemTime>)>,
}

type Found = HashMap<PathBuf, (PathBuf, bool, u64, Option<SystemTime>)>;

fn scan(root: &Path, cancel: &AtomicBool, seen: &mut dyn FnMut(u64)) -> Result<Found, String> {
    let mut out = Found::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let dir = root.join(&rel);
        let rd = match std::fs::read_dir(super::paths::to_long(&dir)) {
            Ok(r) => r,
            // Leaving out a folder that can't be read would look as if its
            // files were missing.
            Err(e) => return Err(super::listing::describe_io_error(&e, &dir)),
        };
        for e in rd {
            let e = e.map_err(|e| e.to_string())?;
            let md = e.metadata().map_err(|e| e.to_string())?;
            if md.file_type().is_symlink() || attributes(&md) & ATTR_REPARSE != 0 && md.is_dir() {
                continue;
            }
            let r = rel.join(e.file_name());
            if md.is_dir() {
                stack.push(r.clone());
            }
            out.insert(crate::db::tag_key(&r), (r, md.is_dir(), if md.is_dir() { 0 } else { md.len() }, md.modified().ok()));
        }
        seen(out.len() as u64);
        if out.len() > 2_000_000 {
            return Err("These folders have too many files to compare.".into());
        }
    }
    Ok(out)
}

fn same_content(a: &Path, b: &Path, cancel: &AtomicBool) -> Option<bool> {
    use std::io::Read;
    let (mut x, mut y) = (std::fs::File::open(super::paths::to_long(a)).ok()?, std::fs::File::open(super::paths::to_long(b)).ok()?);
    let (mut p, mut q) = (vec![0u8; 1 << 18], vec![0u8; 1 << 18]);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = x.read(&mut p).ok()?;
        if n == 0 {
            return Some(y.read(&mut q).ok()? == 0);
        }
        y.read_exact(&mut q[..n]).ok()?;
        if p[..n] != q[..n] {
            return Some(false);
        }
    }
}

/// Lists every difference (and equal files). `deep` also reads files of the
/// same size whose dates differ, or all same-sized files if unsure.
pub fn compare(left: &Path, right: &Path, deep: bool, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<Vec<Row>, String> {
    let l = scan(left, cancel, progress)?;
    let n = l.len() as u64;
    let mut r = scan(right, cancel, &mut |m| progress(n + m))?;
    let mut rows: Vec<Row> = Vec::new();
    for (key, (rel, is_dir, size, time)) in l {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let here = Some((size, time));
        let Some((_, other_dir, other_size, other_time)) = r.remove(&key) else {
            rows.push(Row { rel, is_dir, diff: Diff::OnlyLeft, left: here, right: None });
            continue;
        };
        let there = Some((other_size, other_time));
        if is_dir && other_dir {
            continue;
        }
        let diff = if is_dir != other_dir {
            Diff::Different
        } else {
            // FAT drives store times in steps of two seconds.
            let close = |a: SystemTime, b: SystemTime| a.duration_since(b).unwrap_or_else(|e| e.duration()) <= Duration::from_secs(2);
            let same_time = matches!((time, other_time), (Some(a), Some(b)) if close(a, b));
            let equal = size == other_size && ((same_time && !deep) || same_content(&left.join(&rel), &right.join(&rel), cancel) == Some(true));
            if equal {
                Diff::Same
            } else if same_time {
                Diff::Different
            } else if time > other_time {
                Diff::LeftNewer
            } else {
                Diff::RightNewer
            }
        };
        rows.push(Row { rel, is_dir, diff, left: here, right: there });
    }
    rows.extend(r.into_values().map(|(rel, is_dir, size, time)| Row { rel, is_dir, diff: Diff::OnlyRight, left: None, right: Some((size, time)) }));
    // What is inside a folder that exists on one side only goes without saying.
    let lone: std::collections::HashSet<PathBuf> = rows.iter().filter(|r| r.is_dir && matches!(r.diff, Diff::OnlyLeft | Diff::OnlyRight)).map(|r| r.rel.clone()).collect();
    rows.retain(|r| !r.rel.ancestors().skip(1).any(|a| lone.contains(a)));
    rows.sort_by(|a, b| crate::util::natural_cmp(&a.rel.to_string_lossy(), &b.rel.to_string_lossy()));
    Ok(rows)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Copy new and newer files from left to right; nothing is deleted.
    UpdateRight,
    UpdateLeft,
    /// Both sides get what they miss and the newer version of files.
    Both,
    /// Make the right side equal to the left; extra items go to the Recycle Bin.
    MirrorRight,
}

/// What to do: (relative path, true = left to right) copies, and items to
/// delete on the right.
#[derive(Debug, Default, PartialEq)]
pub struct SyncPlan {
    pub copies: Vec<(PathBuf, bool)>,
    pub delete_right: Vec<PathBuf>,
    /// Files whose versions can't be ordered; left alone.
    pub unclear: usize,
}

pub fn plan(rows: &[Row], mode: Mode) -> SyncPlan {
    let mut p = SyncPlan::default();
    for r in rows {
        let (to_right, to_left) = (matches!(mode, Mode::UpdateRight | Mode::Both | Mode::MirrorRight), matches!(mode, Mode::UpdateLeft | Mode::Both));
        match r.diff {
            Diff::Same => {}
            Diff::OnlyLeft | Diff::LeftNewer if to_right => p.copies.push((r.rel.clone(), true)),
            Diff::OnlyRight | Diff::RightNewer if to_left => p.copies.push((r.rel.clone(), false)),
            Diff::OnlyRight if mode == Mode::MirrorRight => p.delete_right.push(r.rel.clone()),
            Diff::RightNewer | Diff::Different if mode == Mode::MirrorRight => p.copies.push((r.rel.clone(), true)),
            Diff::Different => p.unclear += 1,
            _ => {}
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_differences_and_plans_syncs() {
        let d = std::env::temp_dir().join(format!("cairn-cmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (l, r) = (d.join("l"), d.join("r"));
        for p in [l.join("sub"), r.join("sub"), l.join("only/deep"), r.join("extra")] {
            std::fs::create_dir_all(p).unwrap();
        }
        let t0 = SystemTime::now() - Duration::from_secs(100_000);
        let put = |p: PathBuf, text: &str, age: u64| {
            std::fs::write(&p, text).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t0 + Duration::from_secs(age)).unwrap();
        };
        put(l.join("same.txt"), "x", 0);
        put(r.join("same.txt"), "x", 1); // within FAT's precision
        put(l.join("moved-date.txt"), "equal", 0);
        put(r.join("moved-date.txt"), "equal", 5000); // content decides
        put(l.join("sub/new.txt"), "newer", 900);
        put(r.join("sub/new.txt"), "old", 0);
        put(l.join("sub/old.txt"), "old", 0);
        put(r.join("sub/old.txt"), "newer!", 900);
        put(l.join("clash.txt"), "aaa", 0);
        put(r.join("clash.txt"), "bbbb", 0);
        put(l.join("only/deep/file.txt"), "1", 0);
        put(r.join("extra/file.txt"), "1", 0);
        let no = AtomicBool::new(false);
        let rows = compare(&l, &r, false, &no, &mut |_| {}).unwrap();
        let diff = |p: &str| rows.iter().find(|x| x.rel == Path::new(p)).map(|x| x.diff);
        assert_eq!(diff("same.txt"), Some(Diff::Same));
        assert_eq!(diff("moved-date.txt"), Some(Diff::Same));
        assert_eq!(diff("sub/new.txt"), Some(Diff::LeftNewer));
        assert_eq!(diff("sub/old.txt"), Some(Diff::RightNewer));
        assert_eq!(diff("clash.txt"), Some(Diff::Different));
        assert_eq!((diff("only"), diff("only/deep/file.txt"), diff("extra")), (Some(Diff::OnlyLeft), None, Some(Diff::OnlyRight)));
        // Same size and time, other content: only a deep comparison sees it.
        put(l.join("sneaky.txt"), "abc", 0);
        put(r.join("sneaky.txt"), "abd", 0);
        let quick = compare(&l, &r, false, &no, &mut |_| {}).unwrap();
        let deep = compare(&l, &r, true, &no, &mut |_| {}).unwrap();
        let of = |rows: &[Row]| rows.iter().find(|x| x.rel == Path::new("sneaky.txt")).unwrap().diff;
        assert_eq!((of(&quick), of(&deep)), (Diff::Same, Diff::Different));
        let names = |v: &[(PathBuf, bool)]| v.iter().map(|(p, right)| format!("{}{}", if *right { ">" } else { "<" }, p.to_string_lossy().replace('\\', "/"))).collect::<Vec<_>>();
        assert_eq!(names(&plan(&rows, Mode::UpdateRight).copies), [">only", ">sub/new.txt"]);
        assert_eq!(names(&plan(&rows, Mode::UpdateLeft).copies), ["<extra", "<sub/old.txt"]);
        assert_eq!(names(&plan(&rows, Mode::Both).copies), ["<extra", ">only", ">sub/new.txt", "<sub/old.txt"]);
        assert_eq!(plan(&rows, Mode::Both).unclear, 1);
        let m = plan(&rows, Mode::MirrorRight);
        assert_eq!(names(&m.copies), [">clash.txt", ">only", ">sub/new.txt", ">sub/old.txt"]);
        assert_eq!(m.delete_right, [PathBuf::from("extra")]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
