//! Batch rename: a pure planner (preview + conflicts) and a two-phase
//! executor so that swaps such as a.txt <-> b.txt work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::paths::{split_name, validate_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseMode {
    Keep,
    Lower,
    Upper,
    Title,
}

#[derive(Clone, Debug)]
pub struct RenameOptions {
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub match_case: bool,
    pub template: String,
    pub case: CaseMode,
    pub start: u32,
}

impl Default for RenameOptions {
    fn default() -> Self {
        RenameOptions { find: String::new(), replace: String::new(), regex: false, match_case: false, template: "{name}".into(), case: CaseMode::Keep, start: 1 }
    }
}

#[derive(Clone, Debug)]
pub struct RenameInput {
    pub path: PathBuf,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanItem {
    pub from: PathBuf,
    pub old_name: String,
    pub new_name: String,
    pub conflict: Option<String>,
}

impl PlanItem {
    pub fn changed(&self) -> bool {
        self.old_name != self.new_name
    }
}

pub struct Plan {
    pub items: Vec<PlanItem>,
    pub error: Option<String>,
}

impl Plan {
    pub fn conflicts(&self) -> usize {
        self.items.iter().filter(|i| i.conflict.is_some()).count()
    }
    pub fn changes(&self) -> usize {
        self.items.iter().filter(|i| i.changed()).count()
    }
    pub fn is_ok(&self) -> bool {
        self.error.is_none() && self.conflicts() == 0 && self.changes() > 0
    }
}

fn apply_case(s: &str, mode: CaseMode) -> String {
    match mode {
        CaseMode::Keep => s.to_string(),
        CaseMode::Lower => s.to_lowercase(),
        CaseMode::Upper => s.to_uppercase(),
        CaseMode::Title => {
            let mut out = String::with_capacity(s.len());
            let mut start = true;
            for c in s.chars() {
                if c.is_alphanumeric() {
                    if start {
                        out.extend(c.to_uppercase());
                    } else {
                        out.extend(c.to_lowercase());
                    }
                    start = false;
                } else {
                    out.push(c);
                    start = true;
                }
            }
            out
        }
    }
}

fn expand_template(template: &str, stem: &str, ext: &str, n: u32, date: &str, parent: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or("Unclosed \"{\" in template")?;
        let token = &after[..close];
        match token {
            "name" => out.push_str(stem),
            "ext" => out.push_str(ext.trim_start_matches('.')),
            "n" => out.push_str(&n.to_string()),
            "date" => out.push_str(date),
            "parent" => out.push_str(parent),
            t if t.starts_with("n:") => {
                let width: usize = t[2..].parse().map_err(|_| format!("Bad number width in {{{t}}}"))?;
                out.push_str(&format!("{:0width$}", n, width = width.min(12)));
            }
            other => return Err(format!("Unknown token {{{other}}}")),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Builds the rename plan. Never touches the disk except for checking
/// whether a new name collides with an existing, unrelated file.
pub fn plan(inputs: &[RenameInput], opts: &RenameOptions) -> Plan {
    let mut items = Vec::with_capacity(inputs.len());
    let regex = if !opts.find.is_empty() {
        let pattern = if opts.regex { opts.find.clone() } else { regex_lite::escape(&opts.find) };
        let pattern = if opts.match_case { pattern } else { format!("(?i){pattern}") };
        match regex_lite::Regex::new(&pattern) {
            Ok(r) => Some(r),
            Err(e) => return Plan { items: vec![], error: Some(format!("Invalid regular expression: {e}")) },
        }
    } else {
        None
    };
    let template = if opts.template.trim().is_empty() { "{name}" } else { opts.template.as_str() };
    for (i, input) in inputs.iter().enumerate() {
        let old_name = super::entry::display_name(&input.path);
        let (stem, ext) = split_name(&old_name, input.is_dir);
        let mut stem = stem.to_string();
        let ext = ext.to_string();
        if let Some(re) = &regex {
            stem = re.replace_all(&stem, opts.replace.as_str()).into_owned();
        }
        let parent = input.path.parent().map(super::entry::display_name).unwrap_or_default();
        let date = crate::util::format_iso_date(input.modified);
        let n = opts.start.saturating_add(i as u32);
        let expanded = match expand_template(template, &stem, &ext, n, &date, &parent) {
            Ok(s) => s,
            Err(e) => return Plan { items: vec![], error: Some(e) },
        };
        // If the template doesn't mention {ext}, keep the original extension.
        let mut new_name = if template.contains("{ext}") { expanded } else { format!("{expanded}{ext}") };
        new_name = apply_case(&new_name, opts.case);
        let conflict = validate_name(&new_name).err();
        items.push(PlanItem { from: input.path.clone(), old_name, new_name, conflict });
    }
    // Duplicate targets within the batch (case-insensitive, per folder).
    let mut dup_flags = vec![false; items.len()];
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for it in &items {
        *counts.entry((parent_key(&it.from), it.new_name.to_lowercase())).or_default() += 1;
    }
    for (i, it) in items.iter().enumerate() {
        if counts[&(parent_key(&it.from), it.new_name.to_lowercase())] > 1 {
            dup_flags[i] = true;
        }
    }
    // Collisions with files outside the batch.
    let batch: std::collections::HashSet<String> = items.iter().map(|i| i.from.to_string_lossy().to_lowercase()).collect();
    for (i, it) in items.iter_mut().enumerate() {
        if it.conflict.is_some() {
            continue;
        }
        if dup_flags[i] {
            it.conflict = Some("Two items would get the same name".into());
            continue;
        }
        if it.changed() && it.old_name.to_lowercase() != it.new_name.to_lowercase() {
            let target = it.from.with_file_name(&it.new_name);
            if super::paths::exists_no_follow(&target) && !batch.contains(&target.to_string_lossy().to_lowercase()) {
                it.conflict = Some("A file with this name already exists".into());
            }
        }
    }
    Plan { items, error: None }
}

fn parent_key(p: &Path) -> String {
    p.parent().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Executes a plan. Phase 1 renames every changing item to a unique
/// temporary name; phase 2 renames temporaries to their final names. If a
/// rename fails, already-renamed items are rolled back.
/// Returns the list of (old path, new path) pairs actually applied.
pub fn execute(plan: &Plan) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if !plan.is_ok() {
        return Err(plan.error.clone().unwrap_or_else(|| "Resolve the conflicts first.".into()));
    }
    let changing: Vec<&PlanItem> = plan.items.iter().filter(|i| i.changed()).collect();
    let tag = format!("~cairn-{}-{}", std::process::id(), SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis());
    let mut temps: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new(); // (original, temp, final)
    for (i, it) in changing.iter().enumerate() {
        let temp = it.from.with_file_name(format!("{tag}-{i}"));
        super::watcher::let_go(&it.from);
        if let Err(e) = std::fs::rename(&it.from, &temp) {
            rollback_temps(&temps);
            return Err(format!("Couldn't rename \"{}\": {}", it.old_name, super::listing::short_error(&e)));
        }
        temps.push((it.from.clone(), temp, it.from.with_file_name(&it.new_name)));
    }
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (idx, (orig, temp, fin)) in temps.iter().enumerate() {
        if let Err(e) = std::fs::rename(temp, fin) {
            // Roll back: finals -> originals, remaining temps -> originals.
            for (o, f) in done.iter().rev() {
                let _ = std::fs::rename(f, o);
            }
            for (o, t, _) in &temps[idx..] {
                let _ = std::fs::rename(t, o);
            }
            return Err(format!("Couldn't rename to \"{}\": {}", super::entry::display_name(fin), super::listing::short_error(&e)));
        }
        done.push((orig.clone(), fin.clone()));
    }
    Ok(done)
}

fn rollback_temps(temps: &[(PathBuf, PathBuf, PathBuf)]) {
    for (orig, temp, _) in temps.iter().rev() {
        let _ = std::fs::rename(temp, orig);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(names: &[&str]) -> Vec<RenameInput> {
        let dir = PathBuf::from(if cfg!(windows) { r"C:\nonexistent-cairn" } else { "/nonexistent-cairn" });
        names.iter().map(|n| RenameInput { path: dir.join(n), is_dir: false, modified: None }).collect()
    }

    #[test]
    fn template_numbering_and_extension() {
        let opts = RenameOptions { template: "Holiday {n:3}".into(), ..Default::default() };
        let p = plan(&inputs(&["IMG_1.jpg", "IMG_2.JPG"]), &opts);
        assert_eq!(p.items[0].new_name, "Holiday 001.jpg");
        assert_eq!(p.items[1].new_name, "Holiday 002.JPG");
        assert!(p.is_ok());
    }

    #[test]
    fn find_replace_plain_and_regex() {
        let opts = RenameOptions { find: "draft".into(), replace: "final".into(), ..Default::default() };
        let p = plan(&inputs(&["Report DRAFT.docx"]), &opts);
        assert_eq!(p.items[0].new_name, "Report final.docx");

        let opts = RenameOptions { find: r"(\d+)-(\d+)".into(), replace: "$2-$1".into(), regex: true, ..Default::default() };
        let p = plan(&inputs(&["12-34.txt"]), &opts);
        assert_eq!(p.items[0].new_name, "34-12.txt");

        let opts = RenameOptions { find: "(".into(), regex: true, ..Default::default() };
        assert!(plan(&inputs(&["a.txt"]), &opts).error.is_some());
    }

    #[test]
    fn case_modes() {
        let opts = RenameOptions { case: CaseMode::Title, ..Default::default() };
        assert_eq!(plan(&inputs(&["hello wORLD.txt"]), &opts).items[0].new_name, "Hello World.Txt");
        let opts = RenameOptions { case: CaseMode::Lower, ..Default::default() };
        assert_eq!(plan(&inputs(&["ABC.TXT"]), &opts).items[0].new_name, "abc.txt");
    }

    #[test]
    fn detects_duplicates_and_invalid_names() {
        let opts = RenameOptions { template: "same".into(), ..Default::default() };
        let p = plan(&inputs(&["a.txt", "b.txt"]), &opts);
        assert_eq!(p.conflicts(), 2);
        let opts = RenameOptions { template: if cfg!(windows) { "bad:name" } else { "bad/name" }.into(), ..Default::default() };
        assert_eq!(plan(&inputs(&["a.txt"]), &opts).conflicts(), 1);
        let opts = RenameOptions { template: "{oops}".into(), ..Default::default() };
        assert!(plan(&inputs(&["a.txt"]), &opts).error.is_some());
    }

    #[test]
    fn executes_swaps_on_disk() {
        let dir = std::env::temp_dir().join(format!("cairn-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"A").unwrap();
        std::fs::write(dir.join("b.txt"), b"B").unwrap();
        // Swap via regex: a->b, b->a
        let opts = RenameOptions { find: "^([ab])$".into(), replace: "x$1".into(), regex: true, ..Default::default() };
        let ins = vec![
            RenameInput { path: dir.join("a.txt"), is_dir: false, modified: None },
            RenameInput { path: dir.join("b.txt"), is_dir: false, modified: None },
        ];
        let mut p = plan(&ins, &opts);
        // Hand-edit the plan into a true swap.
        p.items[0].new_name = "b.txt".into();
        p.items[1].new_name = "a.txt".into();
        p.items[0].conflict = None;
        p.items[1].conflict = None;
        let applied = execute(&p).unwrap();
        assert_eq!(applied.len(), 2);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"B");
        assert_eq!(std::fs::read(dir.join("b.txt")).unwrap(), b"A");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
