//! The columns of a file list: what they show, how they sort, and the groups
//! ("Today", "Last week", "Large"…) used by column filters and "Group by".

use std::cmp::Ordering;
use std::time::SystemTime;

use super::entry::Entry;
use crate::util::{format_datetime, format_size, natural_cmp, to_local};

/// Column numbers are stored in settings and folder views: never renumber.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
pub enum Col {
    Name = 0,
    Modified = 1,
    Type = 2,
    Size = 3,
    Created = 4,
    Folder = 5,
    Accessed = 6,
    Extension = 7,
    Attributes = 8,
    Tags = 9,
    Git = 10,
    Dimensions = 11,
    Length = 12,
    Title = 13,
    Authors = 14,
    Taken = 15,
    Album = 16,
    Pages = 17,
}

pub const ALL: [Col; 18] = [
    Col::Name,
    Col::Modified,
    Col::Type,
    Col::Size,
    Col::Created,
    Col::Accessed,
    Col::Extension,
    Col::Attributes,
    Col::Tags,
    Col::Git,
    Col::Folder,
    Col::Dimensions,
    Col::Length,
    Col::Title,
    Col::Authors,
    Col::Album,
    Col::Taken,
    Col::Pages,
];

/// The seven tag colours, bit 0 to bit 6 of [`Entry::tags`].
pub const TAG_COUNT: usize = 7;

impl Col {
    pub fn from_i32(v: i32) -> Option<Col> {
        ALL.into_iter().find(|c| *c as i32 == v)
    }

    pub fn title(self) -> &'static str {
        match self {
            Col::Name => "Name",
            Col::Modified => "Date modified",
            Col::Type => "Type",
            Col::Size => "Size",
            Col::Created => "Date created",
            Col::Folder => "Folder",
            Col::Accessed => "Date accessed",
            Col::Extension => "Extension",
            Col::Attributes => "Attributes",
            Col::Tags => "Tags",
            Col::Git => "Git status",
            Col::Dimensions => "Dimensions",
            Col::Length => "Length",
            Col::Title => "Title",
            Col::Authors => "Authors",
            Col::Taken => "Date taken",
            Col::Album => "Album",
            Col::Pages => "Pages",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            Col::Name => 320.0,
            Col::Folder => 260.0,
            Col::Modified | Col::Created | Col::Accessed | Col::Taken => 150.0,
            Col::Type => 130.0,
            Col::Title | Col::Authors | Col::Album => 170.0,
            Col::Size | Col::Extension | Col::Length | Col::Pages => 90.0,
            Col::Attributes | Col::Git | Col::Dimensions | Col::Tags => 110.0,
        }
    }

    pub fn right_aligned(self) -> bool {
        matches!(self, Col::Size | Col::Length | Col::Pages)
    }

    /// Dates and sizes are most useful newest or largest first.
    pub fn ascending_first(self) -> bool {
        !matches!(self, Col::Modified | Col::Created | Col::Accessed | Col::Taken | Col::Size | Col::Length | Col::Tags)
    }

    /// What the two sort directions mean for this column.
    pub fn directions(self) -> (&'static str, &'static str) {
        match self {
            Col::Modified | Col::Created | Col::Accessed | Col::Taken => ("Oldest first", "Newest first"),
            Col::Size => ("Smallest first", "Largest first"),
            Col::Length | Col::Pages => ("Shortest first", "Longest first"),
            Col::Tags => ("Untagged first", "Tagged first"),
            _ => ("A to Z", "Z to A"),
        }
    }

    /// Columns filled in by reading the files themselves, in the background.
    pub fn needs_reading(self) -> bool {
        matches!(self, Col::Dimensions | Col::Length | Col::Title | Col::Authors | Col::Taken | Col::Album | Col::Pages)
    }
}

fn detail(e: &Entry, c: Col) -> &str {
    e.details.iter().find(|(k, _)| *k == c).map(|(_, v)| v.as_str()).unwrap_or("")
}

pub fn attributes_text(attrs: u32) -> String {
    // The letters File Explorer uses.
    [(0x1, 'R'), (0x2, 'H'), (0x4, 'S'), (0x20, 'A'), (0x800, 'C'), (0x4000, 'E'), (0x2000, 'N'), (0x400, 'L'), (0x1000, 'O')].iter().filter(|(b, _)| attrs & b != 0).map(|(_, c)| *c).collect()
}

/// Git states shown in lists, as a code and a word.
pub const GIT: [&str; 8] = ["", "Unchanged", "Modified", "New", "Staged", "Conflict", "Ignored", "Has changes"];

/// The text of a cell. `tag_names` are the user's names for the tag colours.
pub fn text(e: &Entry, c: Col, tag_names: &[String]) -> String {
    match c {
        Col::Name => e.name.clone(),
        Col::Modified => format_datetime(e.modified),
        Col::Created => format_datetime(e.created),
        Col::Accessed => format_datetime(e.accessed),
        Col::Type => e.kind_label(),
        Col::Size => e.effective_size().map(format_size).unwrap_or_default(),
        Col::Folder => e.display_folder.clone().unwrap_or_else(|| e.path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()),
        Col::Extension => e.extension(),
        Col::Attributes => attributes_text(e.attrs),
        Col::Tags => tag_text(e.tags, tag_names),
        Col::Git => GIT.get(e.git as usize).copied().unwrap_or("").to_string(),
        c => detail(e, c).to_string(),
    }
}

pub fn tag_text(mask: u8, names: &[String]) -> String {
    (0..TAG_COUNT).filter(|i| mask >> i & 1 != 0).filter_map(|i| names.get(i).map(String::as_str)).collect::<Vec<_>>().join(", ")
}

/// Compares two entries by one column, ascending.
pub fn compare(a: &Entry, b: &Entry, c: Col) -> Ordering {
    let blank_last = |x: &str, y: &str| x.is_empty().cmp(&y.is_empty());
    match c {
        Col::Name => natural_cmp(&a.name, &b.name),
        Col::Modified => a.modified.cmp(&b.modified),
        Col::Created => a.created.cmp(&b.created),
        Col::Accessed => a.accessed.cmp(&b.accessed),
        Col::Size => a.effective_size().unwrap_or(0).cmp(&b.effective_size().unwrap_or(0)),
        Col::Type => a.kind_label().to_lowercase().cmp(&b.kind_label().to_lowercase()),
        Col::Extension => a.extension().cmp(&b.extension()),
        Col::Attributes => a.attrs.cmp(&b.attrs),
        Col::Tags => (a.tags != 0).cmp(&(b.tags != 0)).then(b.tags.trailing_zeros().cmp(&a.tags.trailing_zeros())),
        Col::Git => git_rank(a.git).cmp(&git_rank(b.git)),
        Col::Folder => {
            let f = |e: &Entry| text(e, Col::Folder, &[]).to_lowercase();
            natural_cmp(&f(a), &f(b))
        }
        c => {
            let (x, y) = (detail(a, c), detail(b, c));
            if c == Col::Dimensions {
                let area = |s: &str| {
                    let n: Vec<u64> = s.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect();
                    n.iter().take(2).product::<u64>() * (n.len() >= 2) as u64
                };
                return area(x).cmp(&area(y));
            }
            blank_last(x, y).then_with(|| natural_cmp(x, y))
        }
    }
}

/// Things that need attention first.
fn git_rank(g: u8) -> u8 {
    match g {
        5 => 0, // conflict
        2 | 7 => 1,
        3 => 2,
        4 => 3,
        1 => 4,
        6 => 5,
        _ => 6,
    }
}

/// Days since 1970-01-01 of a local date.
fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn date_group(t: Option<SystemTime>, now: SystemTime) -> (i32, String) {
    let (Some(t), Some(n)) = (t.and_then(to_local), to_local(now)) else { return (100, "No date".into()) };
    let (d, today) = (day_number(t.year as i64, t.month as i64, t.day as i64), day_number(n.year as i64, n.month as i64, n.day as i64));
    // Weeks start on Monday; 1970-01-01 was a Thursday.
    let week = |d: i64| (d + 3).div_euclid(7);
    let months = |y: u16, m: u16| y as i64 * 12 + m as i64;
    let (mt, mn) = (months(t.year, t.month), months(n.year, n.month));
    let (order, label) = if d > today {
        (0, "In the future")
    } else if d == today {
        (1, "Today")
    } else if d == today - 1 {
        (2, "Yesterday")
    } else if week(d) == week(today) {
        (3, "Earlier this week")
    } else if week(d) == week(today) - 1 {
        (4, "Last week")
    } else if mt == mn {
        (5, "Earlier this month")
    } else if mt == mn - 1 {
        (6, "Last month")
    } else if t.year == n.year {
        (7, "Earlier this year")
    } else if t.year + 1 == n.year {
        (8, "Last year")
    } else {
        (9, "A long time ago")
    };
    (order, label.into())
}

/// The group an entry belongs to in a column: a sort key and a label.
pub fn group(e: &Entry, c: Col, now: SystemTime, tag_names: &[String]) -> (i32, String) {
    const MB: u64 = 1 << 20;
    match c {
        Col::Name => {
            let first = e.name.chars().next().unwrap_or(' ').to_lowercase().next().unwrap_or(' ');
            let (o, l) = match first {
                '0'..='9' => (0, "0 – 9"),
                'a'..='h' => (1, "A – H"),
                'i'..='p' => (2, "I – P"),
                'q'..='z' => (3, "Q – Z"),
                _ => (4, "Other"),
            };
            (o, l.into())
        }
        Col::Modified => date_group(e.modified, now),
        Col::Created => date_group(e.created, now),
        Col::Accessed => date_group(e.accessed, now),
        Col::Size => {
            let (o, l) = match e.effective_size() {
                None => (0, "Unknown"),
                Some(0) => (1, "Empty"),
                Some(s) if s <= 16 << 10 => (2, "Tiny (up to 16 KB)"),
                Some(s) if s <= MB => (3, "Small (16 KB – 1 MB)"),
                Some(s) if s <= 128 * MB => (4, "Medium (1 – 128 MB)"),
                Some(s) if s <= 1024 * MB => (5, "Large (128 MB – 1 GB)"),
                Some(s) if s <= 4096 * MB => (6, "Huge (1 – 4 GB)"),
                Some(_) => (7, "Gigantic (over 4 GB)"),
            };
            (o, l.into())
        }
        Col::Tags => match e.tags {
            0 => (100, "No tag".into()),
            t => {
                let i = t.trailing_zeros() as i32;
                (i, tag_names.get(i as usize).cloned().unwrap_or_default())
            }
        },
        Col::Git => match text(e, c, tag_names) {
            s if s.is_empty() => (100, "Not in a repository".into()),
            s => (git_rank(e.git) as i32, s),
        },
        Col::Attributes => {
            let (o, l) = if e.attrs & 0x2 != 0 { (2, "Hidden") } else if e.attrs & 0x1 != 0 { (1, "Read-only") } else { (0, "Normal") };
            (o, l.into())
        }
        Col::Dimensions => {
            let side = detail(e, c).split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse::<u32>().ok()).max();
            let (o, l) = match side {
                None => (9, "Unknown"),
                Some(s) if s < 640 => (0, "Small (under 640)"),
                Some(s) if s < 1920 => (1, "Medium (640 – 1919)"),
                Some(s) if s < 3840 => (2, "Large (1920 – 3839)"),
                Some(_) => (3, "Very large (3840 and up)"),
            };
            (o, l.into())
        }
        Col::Type | Col::Folder | Col::Extension | Col::Length | Col::Title | Col::Authors | Col::Taken | Col::Album | Col::Pages => match text(e, c, tag_names) {
            s if s.is_empty() => (1, "None".into()),
            s => (0, s),
        },
    }
}

/// "0:320,1:150" → columns with widths. The older form, six plain widths,
/// is understood too. The name column always comes first.
pub fn parse_layout(s: &str) -> Vec<(Col, f32)> {
    let mut v: Vec<(Col, f32)> = Vec::new();
    if s.contains(':') {
        for part in s.split(',') {
            let Some((id, w)) = part.split_once(':') else { continue };
            if let (Some(c), Ok(w)) = (id.parse().ok().and_then(Col::from_i32), w.parse::<f32>()) {
                if !v.iter().any(|(k, _)| *k == c) {
                    v.push((c, w.clamp(40.0, 1200.0)));
                }
            }
        }
    } else {
        let w: Vec<f32> = s.split(',').filter_map(|w| w.parse().ok()).collect();
        for (c, i) in [(Col::Name, 0), (Col::Modified, 1), (Col::Type, 2), (Col::Size, 3)] {
            v.push((c, w.get(i).copied().filter(|w| *w >= 40.0).unwrap_or(c.default_width())));
        }
    }
    if v.is_empty() {
        return default_layout();
    }
    match v.iter().position(|(c, _)| *c == Col::Name) {
        Some(i) => {
            let n = v.remove(i);
            v.insert(0, n);
        }
        None => v.insert(0, (Col::Name, Col::Name.default_width())),
    }
    v
}

/// The name column fills what the other columns leave, within reason, until
/// it is given a width of its own (anything but its default).
pub fn fill_name(cols: &mut [(Col, f32)], list_width: f32) {
    const PADDING: f32 = 26.0;
    if list_width < 1.0 || !cols.first().is_some_and(|c| *c == (Col::Name, Col::Name.default_width())) {
        return;
    }
    let others: f32 = cols[1..].iter().map(|c| c.1).sum();
    cols[0].1 = (list_width - others - PADDING).clamp(168.0, 620.0);
}

pub fn format_layout(v: &[(Col, f32)]) -> String {
    v.iter().map(|(c, w)| format!("{}:{w:.0}", *c as i32)).collect::<Vec<_>>().join(",")
}

pub fn default_layout() -> Vec<(Col, f32)> {
    [Col::Name, Col::Modified, Col::Type, Col::Size].map(|c| (c, c.default_width())).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::from_local;
    use std::path::PathBuf;

    fn entry(name: &str, size: u64, modified: Option<SystemTime>) -> Entry {
        Entry { name: name.into(), path: PathBuf::from(name), size, modified, ..Default::default() }
    }

    #[test]
    fn the_name_column_fills_the_list_until_it_is_resized() {
        let mut c = vec![(Col::Name, 320.0), (Col::Modified, 150.0), (Col::Type, 130.0)];
        fill_name(&mut c, 800.0);
        assert_eq!(c[0].1, 800.0 - 280.0 - 26.0);
        c[0].1 = 320.0;
        fill_name(&mut c, 300.0); // narrow: the name stays readable, the list scrolls
        assert_eq!(c[0].1, 168.0);
        c[0].1 = 250.0;
        fill_name(&mut c, 800.0);
        assert_eq!(c[0].1, 250.0);
    }

    #[test]
    fn date_groups_follow_the_calendar() {
        // A Friday.
        let now = from_local(2026, 12, 18, 15, 0, 0).unwrap();
        let g = |y, m, d| date_group(from_local(y, m, d, 1, 0, 0), now).1;
        assert_eq!(g(2026, 12, 18), "Today");
        assert_eq!(g(2026, 12, 17), "Yesterday");
        assert_eq!(g(2026, 12, 14), "Earlier this week"); // Monday
        assert_eq!(g(2026, 12, 13), "Last week"); // Sunday
        assert_eq!(g(2026, 12, 7), "Last week");
        assert_eq!(g(2026, 12, 6), "Earlier this month");
        assert_eq!(g(2026, 11, 30), "Last month");
        assert_eq!(g(2026, 2, 1), "Earlier this year");
        assert_eq!(g(2025, 6, 1), "Last year");
        assert_eq!(g(2019, 6, 1), "A long time ago");
        assert_eq!(g(2026, 12, 19), "In the future");
        assert_eq!(date_group(None, now).1, "No date");
        // Across a new year.
        let now = from_local(2026, 1, 1, 9, 0, 0).unwrap();
        assert_eq!(date_group(from_local(2025, 12, 31, 9, 0, 0), now).1, "Yesterday");
    }

    #[test]
    fn other_groups() {
        let now = SystemTime::now();
        let g = |e: &Entry, c| group(e, c, now, &["Red".into(), "Orange".into()]).1;
        assert_eq!(g(&entry("Zebra.txt", 0, None), Col::Name), "Q – Z");
        assert_eq!(g(&entry("7.txt", 5, None), Col::Name), "0 – 9");
        assert_eq!(g(&entry("a", 0, None), Col::Size), "Empty");
        assert_eq!(g(&entry("a", 200 << 20, None), Col::Size), "Large (128 MB – 1 GB)");
        let mut e = entry("a", 1, None);
        e.tags = 0b10;
        assert_eq!(g(&e, Col::Tags), "Orange");
        e.is_dir = true;
        assert_eq!(g(&e, Col::Size), "Unknown");
        assert_eq!(attributes_text(0x23), "RHA");
    }

    #[test]
    fn layouts_round_trip_and_old_ones_are_read() {
        let v = vec![(Col::Name, 300.0), (Col::Size, 80.0), (Col::Tags, 100.0)];
        assert_eq!(parse_layout(&format_layout(&v)), v);
        assert_eq!(parse_layout("300,150,120,90,150,260"), vec![(Col::Name, 300.0), (Col::Modified, 150.0), (Col::Type, 120.0), (Col::Size, 90.0)]);
        // The name column can't be lost or moved away from the front.
        assert_eq!(parse_layout("3:90,0:200")[0].0, Col::Name);
        assert_eq!(parse_layout("3:90")[0].0, Col::Name);
        assert_eq!(parse_layout("99:1,x"), default_layout());
    }

    #[test]
    fn every_column_has_its_own_number() {
        let mut ids: Vec<i32> = ALL.iter().map(|c| *c as i32).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ALL.len());
        assert!(ALL.iter().all(|c| Col::from_i32(*c as i32) == Some(*c)));
    }
}
