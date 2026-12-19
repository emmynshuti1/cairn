//! "Tidy up": a plan for sorting the files of one messy folder into
//! subfolders by kind, date, extension or first letter. Only plans; the moves
//! run through the normal job queue, so they can be undone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::entry::{Category, Entry};
use crate::util::to_local;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Kind,
    Month,
    Year,
    Extension,
    Letter,
}

impl By {
    pub const ALL: [(By, &'static str); 5] = [(By::Kind, "Kind of file"), (By::Month, "Month changed"), (By::Year, "Year changed"), (By::Extension, "File extension"), (By::Letter, "First letter")];

    pub fn from_index(i: i32) -> By {
        By::ALL.get(i.max(0) as usize).map(|b| b.0).unwrap_or(By::Kind)
    }
}

fn kind_folder(c: Category) -> &'static str {
    match c {
        Category::Image => "Pictures",
        Category::Video => "Videos",
        Category::Audio => "Music",
        Category::Document | Category::Pdf | Category::Text => "Documents",
        Category::Spreadsheet => "Spreadsheets",
        Category::Presentation => "Presentations",
        Category::Code => "Code",
        Category::Archive | Category::DiskImage => "Archives",
        Category::Executable => "Programs",
        Category::Font => "Fonts",
        Category::Shortcut => "Shortcuts",
        Category::Generic | Category::Folder => "Other",
    }
}

fn folder_for(e: &Entry, by: By) -> String {
    match by {
        By::Kind => kind_folder(e.category).into(),
        By::Month => e.modified.and_then(to_local).map(|t| format!("{}-{:02}", t.year, t.month)).unwrap_or("No date".into()),
        By::Year => e.modified.and_then(to_local).map(|t| t.year.to_string()).unwrap_or("No date".into()),
        By::Extension => match e.extension() {
            x if x.is_empty() => "No extension".into(),
            x => x.to_uppercase(),
        },
        By::Letter => match e.name.chars().next().and_then(|c| c.to_uppercase().next()) {
            Some(c) if c.is_alphabetic() => c.to_string(),
            Some(c) if c.is_ascii_digit() => "0-9".into(),
            _ => "Other".into(),
        },
    }
}

/// The files to move by new subfolder, in order.
pub type Plan = BTreeMap<String, Vec<PathBuf>>;

/// Plans a tidy-up of `dir`. Folders, hidden files and files changed in the
/// last `keep_days` days stay where they are.
pub fn plan(entries: &[Entry], dir: &Path, by: By, keep_days: u32, now: SystemTime) -> Plan {
    let newest = now.checked_sub(Duration::from_secs(keep_days as u64 * 86_400));
    let mut plan = Plan::new();
    for e in entries {
        // Unfinished downloads belong to the program that writes them.
        let unfinished = matches!(e.extension().as_str(), "crdownload" | "part" | "partial" | "tmp" | "download");
        if e.is_dir || e.is_hidden() || e.is_system() || unfinished || e.path.parent() != Some(dir) {
            continue;
        }
        if keep_days > 0 && e.modified.is_some_and(|m| newest.is_some_and(|n| m > n)) {
            continue;
        }
        plan.entry(folder_for(e, by)).or_default().push(e.path.clone());
    }
    plan
}

pub fn count(plan: &Plan) -> usize {
    plan.values().map(Vec::len).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::entry::{classify, ATTR_HIDDEN};
    use crate::util::from_local;

    #[test]
    fn plans_by_kind_and_date_and_leaves_the_rest() {
        let dir = Path::new("/d");
        let now = from_local(2026, 12, 19, 12, 0, 0).unwrap();
        let e = |name: &str, y: u16, m: u16, d: u16| Entry { name: name.into(), path: dir.join(name), category: classify(name), modified: from_local(y, m, d, 9, 0, 0), ..Default::default() };
        let mut hidden = e("secret.txt", 2020, 1, 1);
        hidden.attrs = ATTR_HIDDEN;
        let mut folder = e("Sub", 2020, 1, 1);
        folder.is_dir = true;
        let elsewhere = Entry { path: PathBuf::from("/other/x.png"), ..e("x.png", 2020, 1, 1) };
        let list = [e("a.png", 2026, 3, 2), e("b.pdf", 2026, 12, 18), e("c.txt", 2025, 3, 2), e("movie.crdownload", 2026, 1, 1), hidden, folder, elsewhere];
        let p = plan(&list, dir, By::Kind, 0, now);
        assert_eq!(p.keys().collect::<Vec<_>>(), ["Documents", "Pictures"]);
        assert_eq!((count(&p), p["Documents"].len()), (3, 2));
        // Files changed recently can stay.
        assert_eq!(count(&plan(&list, dir, By::Kind, 7, now)), 2);
        let p = plan(&list, dir, By::Month, 0, now);
        assert_eq!(p.keys().collect::<Vec<_>>(), ["2025-03", "2026-03", "2026-12"]);
        assert!(plan(&list, dir, By::Letter, 0, now).contains_key("A"));
        assert!(plan(&list, dir, By::Extension, 0, now).contains_key("PDF"));
    }
}
