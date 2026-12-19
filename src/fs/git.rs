//! Git state of the files in a folder, read straight from the repository's
//! own files. The `git` program is deliberately not used: a repository's
//! settings can make it run commands, and looking at a folder must never do
//! that.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha1::{Digest, Sha1};

/// Codes of [`super::columns::GIT`].
pub const CLEAN: u8 = 1;
pub const MODIFIED: u8 = 2;
pub const NEW: u8 = 3;
pub const CONFLICT: u8 = 5;
pub const IGNORED: u8 = 6;
pub const INSIDE: u8 = 7;

#[derive(Debug, Default)]
pub struct Status {
    /// Branch name, or the short commit when no branch is checked out.
    pub branch: String,
    /// State of the folder's direct children by name.
    pub items: HashMap<String, u8>,
}

impl Status {
    pub fn summary(&self) -> String {
        let n = self.items.values().filter(|s| matches!(**s, MODIFIED | NEW | CONFLICT | INSIDE)).count();
        match n {
            0 => self.branch.clone(),
            1 => format!("{} · 1 change here", self.branch),
            n => format!("{} · {n} changes here", self.branch),
        }
    }
}

struct Repo {
    root: PathBuf,
    git: PathBuf,
    /// Shared by linked working trees.
    common: PathBuf,
}

fn find(dir: &Path) -> Option<Repo> {
    for root in dir.ancestors() {
        let dot = root.join(".git");
        let Ok(md) = std::fs::symlink_metadata(&dot) else { continue };
        let git = if md.is_dir() {
            dot
        } else {
            // A working tree or submodule: "gitdir: <path>".
            let text = std::fs::read_to_string(&dot).ok()?;
            root.join(text.trim().strip_prefix("gitdir:")?.trim())
        };
        if !git.join("HEAD").is_file() {
            return None;
        }
        let common = std::fs::read_to_string(git.join("commondir")).map(|c| git.join(c.trim())).unwrap_or_else(|_| git.clone());
        return Some(Repo { root: root.to_path_buf(), git, common });
    }
    None
}

struct Tracked {
    path: String,
    size: u32,
    mtime: (u32, u32),
    hash: [u8; 20],
    conflict: bool,
    /// A submodule or link, which isn't compared.
    special: bool,
    assume_same: bool,
}

/// Reads the index (versions 2 to 4).
fn read_index(b: &[u8]) -> Option<Vec<Tracked>> {
    let u16be = |at: usize| Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let u32be = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
    if b.get(..4)? != b"DIRC" {
        return None;
    }
    let (version, n) = (u32be(4)?, u32be(8)?);
    if !(2..=4).contains(&version) || n > 5_000_000 {
        return None;
    }
    let mut out: Vec<Tracked> = Vec::with_capacity(n.min(200_000) as usize);
    let mut at = 12;
    let mut last: Vec<u8> = Vec::new();
    for _ in 0..n {
        let start = at;
        let mode = u32be(at + 24)?;
        let flags = u16be(at + 60)?;
        let mut name_at = at + 62;
        let mut skip = flags & 0x8000 != 0;
        if flags & 0x4000 != 0 {
            skip |= u16be(name_at)? & 0x4000 != 0; // left out by a sparse checkout
            name_at += 2;
        }
        let mut name = Vec::new();
        if version == 4 {
            // The part in common with the name before, then the rest.
            let mut strip = 0usize;
            let mut c = *b.get(name_at)?;
            name_at += 1;
            strip |= (c & 0x7F) as usize;
            while c & 0x80 != 0 {
                c = *b.get(name_at)?;
                name_at += 1;
                strip = ((strip + 1) << 7) | (c & 0x7F) as usize;
            }
            name.extend(last.get(..last.len().checked_sub(strip)?)?);
        }
        let end = name_at + b.get(name_at..)?.iter().position(|c| *c == 0)?;
        name.extend(&b[name_at..end]);
        at = if version == 4 { end + 1 } else { start + (end - start + 8) / 8 * 8 };
        last.clone_from(&name);
        out.push(Tracked {
            path: String::from_utf8_lossy(&name).into_owned(),
            size: u32be(start + 36)?,
            mtime: (u32be(start + 8)?, u32be(start + 12)?),
            hash: b.get(start + 40..start + 60)?.try_into().ok()?,
            conflict: flags >> 12 & 3 != 0,
            special: mode & 0o170000 != 0o100000,
            assume_same: skip,
        });
    }
    Some(out)
}

/// Whether a file's content differs from what Git has.
fn changed(file: &Path, t: &Tracked) -> Option<bool> {
    let md = std::fs::symlink_metadata(file).ok()?;
    let time = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    let same_time = time.as_secs() as u32 == t.mtime.0 && (t.mtime.1 == 0 || time.subsec_nanos() / 1000 == t.mtime.1 / 1000);
    if same_time && md.len() as u32 == t.size {
        return Some(false);
    }
    if md.len() > 32 << 20 {
        return Some(true); // too large to compare in passing
    }
    let data = std::fs::read(file).ok()?;
    let hash = |d: &[u8]| -> [u8; 20] {
        let mut h = Sha1::new();
        h.update(format!("blob {}\0", d.len()));
        h.update(d);
        h.finalize().into()
    };
    if hash(&data) == t.hash {
        return Some(false);
    }
    // Text files may be stored with other line endings than on disk.
    if data.windows(2).any(|w| w == b"\r\n") && !data.contains(&0) {
        let mut lf = Vec::with_capacity(data.len());
        for (i, c) in data.iter().enumerate() {
            if *c != b'\r' || data.get(i + 1) != Some(&b'\n') {
                lf.push(*c);
            }
        }
        return Some(hash(&lf) != t.hash);
    }
    Some(true)
}

// ---- .gitignore -----------------------------------------------------------------

struct Rule {
    /// Folder of the ignore file, relative to the repository, "" or "a/b/".
    base: String,
    pattern: Vec<char>,
    keep: bool,
    dirs_only: bool,
    /// The pattern has a slash, so it is matched from `base`.
    anchored: bool,
}

fn read_rules(file: &Path, base: &str, out: &mut Vec<Rule>) {
    let Ok(text) = std::fs::read(file) else { return };
    for line in String::from_utf8_lossy(&text).lines().take(5000) {
        let mut l = line.trim_end_matches('\r');
        if !l.ends_with("\\ ") {
            l = l.trim_end();
        }
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let keep = l.starts_with('!');
        let l = l.strip_prefix('!').or(l.strip_prefix('\\')).unwrap_or(l);
        let dirs_only = l.ends_with('/');
        let l = l.trim_end_matches('/');
        let anchored = l.contains('/');
        out.push(Rule { base: base.into(), pattern: l.trim_start_matches('/').chars().collect(), keep, dirs_only, anchored });
    }
}

/// Git's wildcards: `*` and `?` stop at slashes, `**` doesn't.
fn wild(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') if p.get(1) == Some(&'*') => {
            let rest = &p[2..];
            match rest.first() {
                None => true,
                Some('/') => wild(&rest[1..], s) || (0..s.len()).any(|i| s[i] == '/' && wild(&rest[1..], &s[i + 1..])),
                _ => wild(rest, s),
            }
        }
        Some('*') => (0..=s.len()).take_while(|i| *i == 0 || s[i - 1] != '/').any(|i| wild(&p[1..], &s[i..])),
        Some('?') => s.first().is_some_and(|c| *c != '/') && wild(&p[1..], &s[1..]),
        Some('[') => {
            let Some(end) = p.iter().skip(2).position(|c| *c == ']').map(|i| i + 2) else { return s.first() == Some(&'[') && wild(&p[1..], &s[1..]) };
            let Some(c) = s.first().filter(|c| **c != '/') else { return false };
            let not = matches!(p[1], '!' | '^');
            let set = &p[if not { 2 } else { 1 }..end];
            let mut i = 0;
            let mut hit = false;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    hit |= (set[i]..=set[i + 2]).contains(c);
                    i += 3;
                } else {
                    hit |= set[i] == *c;
                    i += 1;
                }
            }
            hit != not && wild(&p[end + 1..], &s[1..])
        }
        Some('\\') if p.len() > 1 => s.first() == Some(&p[1]) && wild(&p[2..], &s[1..]),
        Some(c) => s.first() == Some(c) && wild(&p[1..], &s[1..]),
    }
}

fn ignored(rules: &[Rule], path: &str, is_dir: bool) -> bool {
    // The last rule that matches decides.
    for r in rules.iter().rev() {
        let Some(rest) = path.strip_prefix(r.base.as_str()) else { continue };
        if r.dirs_only && !is_dir || r.pattern.len() > 500 {
            continue;
        }
        let target = if r.anchored { rest } else { rest.rsplit('/').next().unwrap_or(rest) };
        let t: Vec<char> = target.chars().take(1000).collect();
        if wild(&r.pattern, &t) {
            return !r.keep;
        }
    }
    false
}

/// The state of everything directly in `dir`; None outside repositories.
pub fn status(dir: &Path, cancel: &AtomicBool) -> Option<Status> {
    let repo = find(dir)?;
    let rel = dir.strip_prefix(&repo.root).ok()?.to_string_lossy().replace('\\', "/");
    if rel == ".git" || rel.starts_with(".git/") {
        return None;
    }
    let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
    let head = std::fs::read_to_string(repo.git.join("HEAD")).ok()?;
    let branch = match head.trim().strip_prefix("ref:") {
        Some(r) => r.trim().strip_prefix("refs/heads/").unwrap_or(r.trim()).to_string(),
        None => head.trim().chars().take(7).collect(),
    };
    let mut st = Status { branch, ..Default::default() };
    // Repositories with longer (SHA-256) names have another index layout.
    let config = std::fs::read_to_string(repo.common.join("config")).unwrap_or_default().to_lowercase();
    if config.contains("objectformat") && config.contains("sha256") {
        return Some(st);
    }
    let index = match std::fs::read(repo.git.join("index")) {
        Ok(b) => read_index(&b)?,
        Err(_) => vec![], // nothing added yet
    };
    let mut tracked_dirs: HashSet<String> = HashSet::new();
    for (checked, t) in index.iter().filter(|t| t.path.starts_with(&prefix)).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let rest = &t.path[prefix.len()..];
        let (name, inside) = match rest.split_once('/') {
            Some((d, _)) => (d, true),
            None => (rest, false),
        };
        if inside {
            tracked_dirs.insert(name.to_string());
            if st.items.get(name) == Some(&INSIDE) {
                continue; // one change is enough for a folder
            }
        }
        let state = if t.conflict {
            CONFLICT
        } else if t.special || t.assume_same || checked > 50_000 {
            CLEAN
        } else {
            match changed(&repo.root.join(&t.path), t) {
                Some(false) => CLEAN,
                Some(true) => MODIFIED,
                None if inside => MODIFIED, // deleted somewhere inside
                None => continue,
            }
        };
        let state = if inside && state != CLEAN { INSIDE } else { state };
        let e = st.items.entry(name.to_string()).or_insert(state);
        if *e == CLEAN {
            *e = state;
        }
    }
    // Whatever isn't tracked is new or ignored.
    let mut rules = Vec::new();
    read_rules(&repo.common.join("info").join("exclude"), "", &mut rules);
    let mut base = String::new();
    read_rules(&repo.root.join(".gitignore"), "", &mut rules);
    let mut parent_ignored = false;
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        base.push_str(part);
        parent_ignored |= ignored(&rules, &base, true);
        base.push('/');
        read_rules(&repo.root.join(&base).join(".gitignore"), &base, &mut rules);
    }
    let names: BTreeSet<(String, bool)> = std::fs::read_dir(dir).ok()?.flatten().take(100_000).map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir()))).collect();
    for (name, is_dir) in names {
        if name == ".git" || st.items.contains_key(&name) {
            continue;
        }
        let s = if parent_ignored || ignored(&rules, &format!("{prefix}{name}"), is_dir) { IGNORED } else { NEW };
        st.items.insert(name, s);
    }
    Some(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &str, s: &str) -> bool {
        wild(&p.chars().collect::<Vec<_>>(), &s.chars().collect::<Vec<_>>())
    }

    #[test]
    fn wildcards_like_git() {
        assert!(w("*.log", "a.log") && !w("*.log", "d/a.log") && !w("*.log", "a.logs"));
        assert!(w("**/b", "a/x/b") && w("**/b", "b") && w("a/**", "a/x/y") && w("a/**/z", "a/z") && w("a/**/z", "a/b/c/z"));
        assert!(w("[a-c]?", "bx") && !w("[!a-c]?", "bx") && w("[!a-c]?", "zx") && w("a\\*", "a*") && !w("a\\*", "ab"));
        assert!(w("[x", "[x"));
    }

    /// A repository made by the real Git is read correctly.
    #[test]
    fn agrees_with_git() {
        let dir = std::env::temp_dir().join(format!("cairn-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main", "-c", "core.autocrlf=true", "-c", "commit.gpgsign=false"]).args(args).current_dir(&dir).output();
        if !git(&["init"]).is_ok_and(|o| o.status.success()) {
            println!("git isn't installed; skipped");
            return;
        }
        let put = |p: &str, t: &str| std::fs::write(dir.join(p), t).unwrap();
        put("same.txt", "one\r\ntwo\r\n");
        put("edited.txt", "before");
        put("src/deep/a.rs", "fn a() {}");
        put("src/b.rs", "fn b() {}");
        put(".gitignore", "*.log\n/build/\n!keep.log\n");
        assert!(git(&["add", "."]).unwrap().status.success());
        assert!(git(&["commit", "-m", "x"]).unwrap().status.success());
        let no = AtomicBool::new(false);
        let s = status(&dir, &no).unwrap();
        assert_eq!(s.branch, "main");
        assert!(s.items.values().all(|v| *v == CLEAN), "{:?}", s.items);
        put("edited.txt", "after!");
        put("new.txt", "n");
        put("x.log", "");
        put("keep.log", "");
        std::fs::create_dir(dir.join("build")).unwrap();
        put("src/deep/a.rs", "fn changed() {}");
        // Touched but not changed, and with other line endings.
        put("same.txt", "one\ntwo\n");
        for version in ["2", "4"] {
            assert!(git(&["update-index", "--index-version", version]).unwrap().status.success());
            let s = status(&dir, &no).unwrap();
            let get = |n: &str| s.items.get(n).copied().unwrap_or(0);
            assert_eq!([get("same.txt"), get("edited.txt"), get("new.txt"), get("x.log"), get("keep.log"), get("build"), get("src")], [CLEAN, MODIFIED, NEW, IGNORED, NEW, IGNORED, INSIDE], "index version {version}: {:?}", s.items);
            assert_eq!(s.summary(), "main · 4 changes here");
            let s = status(&dir.join("src"), &no).unwrap();
            assert_eq!((s.items.get("deep"), s.items.get("b.rs")), (Some(&INSIDE), Some(&CLEAN)));
        }
        assert!(status(&dir.join("build"), &no).unwrap().items.is_empty());
        assert!(status(&dir.join(".git"), &no).is_none());
        // Anything damaged is simply not shown.
        let index = std::fs::read(dir.join(".git/index")).unwrap();
        for cut in (0..index.len()).step_by(7) {
            let _ = read_index(&index[..cut]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
