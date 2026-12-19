//! Spreadsheets as they look in Excel: every sheet, with column widths,
//! colours, fonts, borders, number formats and merged cells.

use std::collections::HashMap;
use std::path::Path;

use roxmltree::{Document, Node};

use super::ooxml::*;
use super::scene::Rgb;

/// As many as Excel itself allows…
pub const MAX_ROWS: usize = 1_048_576;
pub const MAX_COLS: usize = 16_384;
/// …but together no more than this, to spare the computer's memory.
pub const MAX_CELLS: usize = 4_000_000;
const PART_LIMIT: u64 = 400 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HAlign {
    /// Text left, numbers right.
    #[default]
    General,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub size: f32,
    pub color: Option<Rgb>,
    pub fill: Option<Rgb>,
    pub align: HAlign,
    pub wrap: bool,
    /// top, right, bottom, left
    pub borders: [Option<Rgb>; 4],
    pub(super) format: String,
}

#[derive(Clone, Debug, Default)]
pub struct SheetCell {
    pub text: String,
    pub number: bool,
    pub style: u32,
}

#[derive(Default)]
pub struct Sheet {
    pub name: String,
    /// Column widths in pixels at 100 %.
    pub widths: Vec<f32>,
    pub rows: Vec<SheetRow>,
    /// (row, column) → (rows, columns) covered by a merged cell.
    pub merges: HashMap<(usize, usize), (usize, usize)>,
    pub truncated: bool,
    pub show_grid: bool,
}

#[derive(Clone, Default)]
pub struct SheetRow {
    pub height: f32,
    pub cells: Vec<SheetCell>,
}

#[derive(Default)]
pub struct Workbook {
    pub names: Vec<String>,
    pub styles: Vec<CellStyle>,
    /// Sheets are read when they are first shown.
    parts: Vec<String>,
    shared: Vec<String>,
    date1904: bool,
}

pub const DEFAULT_WIDTH: f32 = 64.0;
pub const DEFAULT_HEIGHT: f32 = 20.0;

/// "BC12" → (11, 54)
pub fn cell_ref(r: &str) -> Option<(usize, usize)> {
    let mut col = 0usize;
    let mut digits = 0;
    for (i, c) in r.char_indices() {
        if c.is_ascii_alphabetic() {
            col = col * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
        } else {
            digits = i;
            break;
        }
    }
    Some((r[digits..].parse::<usize>().ok()?.checked_sub(1)?, col.checked_sub(1)?))
}

pub fn col_name(mut c: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            return s;
        }
        c = c / 26 - 1;
    }
}

fn colour(n: Option<Node>, theme: &Theme) -> Option<Rgb> {
    let n = n?;
    let base = if let Some(v) = n.att("rgb") {
        hex(v)?
    } else if let Some(t) = n.num("theme") {
        // Excel swaps the first two pairs.
        let name = ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"].get(t as usize)?;
        theme.colour(name)?
    } else if let Some(i) = n.num("indexed") {
        INDEXED.get(i as usize).copied()?
    } else {
        return None;
    };
    let tint = n.num("tint").unwrap_or(0.0);
    Some(if tint < 0.0 { with_hsl(base, |h, s, l| (h, s, l * (1.0 + tint))) } else if tint > 0.0 { with_hsl(base, |h, s, l| (h, s, l * (1.0 - tint) + tint)) } else { base })
}

pub(super) const INDEXED: [Rgb; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080,
    0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
    0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];

pub(super) fn builtin_format(id: u32) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5..=8 => "$#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 | 13 => "# ?/?",
        14 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "yyyy-mm-dd h:mm",
        37..=40 => "#,##0.00",
        41..=44 => "#,##0.00",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        49 => "@",
        _ => "",
    }
}

/// Reads a long list (rows, texts) piece by piece, so that huge files don't
/// need many times their size in memory. `list` is the element around the
/// items; what stands around it is given back. None if the file is written
/// in an unusual way and has to be read as a whole.
fn in_pieces(xml: &str, list: &str, item: &str, mut each: impl FnMut(Node) -> bool) -> Option<String> {
    let open = xml.find(&format!("<{list}"))?;
    let from = open + xml[open..].find('>')? + 1;
    let close = format!("</{list}>");
    let end = if xml[..from].ends_with("/>") { from } else { from + xml[from..].rfind(&close)? };
    // The names used in the items are declared at the top.
    let root = xml.match_indices('<').map(|(i, _)| i).find(|i| !matches!(xml.as_bytes().get(i + 1), Some(b'?' | b'!')))?;
    let head = &xml[root..root + xml[root..].find('>')? + 1];
    let name = head[1..].split([' ', '>', '/', '\n', '\r', '\t']).next()?;
    if name.contains(':') {
        return None;
    }
    let (body, start) = (&xml[from..end], [format!("<{item} "), format!("<{item}>"), format!("<{item}/")]);
    let mut at = 0;
    while at < body.len() {
        let mut to = body.len();
        if at + 1_000_000 < to {
            let mut k = at + 1_000_000;
            while !body.is_char_boundary(k) {
                k += 1;
            }
            to = start.iter().filter_map(|t| body[k..].find(t.as_str())).min().map_or(to, |i| k + i);
        }
        let piece = format!("{}{}</{name}>", head.trim_end_matches("/>").trim_end_matches('>').to_string() + ">", &body[at..to]);
        let doc = Document::parse(&piece).ok()?;
        for n in doc.root_element().children().filter(|n| n.is_element() && n.tag_name().name() == item) {
            if !each(n) {
                at = body.len();
                break;
            }
        }
        at = at.max(to);
    }
    let rest = if end == from { &xml[end..] } else { &xml[end + close.len()..] };
    Some(format!("{}{rest}", &xml[..open]))
}

impl Workbook {
    pub fn open(path: &Path) -> Result<Workbook, String> {
        let pkg = Package::open(path)?;
        let main = pkg.rels("").values().find(|(_, k)| k == "officeDocument").map(|(p, _)| p.clone()).unwrap_or_else(|| "xl/workbook.xml".into());
        let xml = pkg.text(&main).ok_or("This workbook can't be read (it may be damaged or protected with a password).")?;
        let doc = Document::parse(&xml).map_err(|_| "This workbook is damaged.")?;
        let rels = pkg.rels(&main);
        let mut wb = Workbook { date1904: doc.root_element().child("workbookPr").and_then(|p| p.att("date1904")).is_some_and(|v| v == "1" || v == "true"), ..Default::default() };
        for s in doc.root_element().child("sheets").map(|s| s.kids("sheet").collect::<Vec<_>>()).unwrap_or_default() {
            if matches!(s.att("state"), Some("hidden" | "veryHidden")) {
                continue;
            }
            let id = s.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value()).unwrap_or("");
            if let Some((part, kind)) = rels.get(id) {
                if kind == "worksheet" {
                    wb.names.push(s.att("name").unwrap_or("Sheet").to_string());
                    wb.parts.push(part.clone());
                }
            }
        }
        if wb.parts.is_empty() {
            return Err("This workbook has no worksheets.".into());
        }
        let part = |kind: &str| rels.values().find(|(_, k)| k == kind).and_then(|(p, _)| pkg.text(p));
        if let Some(x) = rels.values().find(|(_, k)| k == "sharedStrings").and_then(|(p, _)| pkg.text_up_to(p, PART_LIMIT)) {
            // Phonetic hints (rPh) aren't part of the text.
            let text = |si: Node| -> String { si.descendants().filter(|n| n.is_element() && n.tag_name().name() == "t" && n.parent().is_none_or(|p| p.tag_name().name() != "rPh")).filter_map(|n| n.text()).collect() };
            let done = in_pieces(&x, "sst", "si", |si| {
                wb.shared.push(text(si));
                true
            });
            if done.is_none() {
                if let Ok(d) = Document::parse(&x) {
                    wb.shared = d.root_element().kids("si").map(text).collect();
                }
            }
        }
        let theme = part("theme").map(|t| Theme::parse(&t)).unwrap_or_default();
        if let Some(x) = part("styles") {
            wb.load_styles(&x, &theme);
        }
        if wb.styles.is_empty() {
            wb.styles.push(CellStyle { size: 11.0, ..Default::default() });
        }
        Ok(wb)
    }

    fn load_styles(&mut self, xml: &str, theme: &Theme) {
        let Ok(doc) = Document::parse(xml) else { return };
        let root = doc.root_element();
        let list = |name: &str, item: &'static str| root.child(name).map(|n| n.kids(item).collect::<Vec<_>>()).unwrap_or_default();
        let formats: HashMap<u32, String> = list("numFmts", "numFmt").iter().filter_map(|f| Some((f.num("numFmtId")? as u32, f.att("formatCode")?.to_string()))).collect();
        let fonts = list("fonts", "font");
        let fills: Vec<Option<Rgb>> = list("fills", "fill")
            .iter()
            .map(|f| {
                let p = f.child("patternFill")?;
                match p.att("patternType") {
                    None | Some("none") => None,
                    Some("solid") => colour(p.child("fgColor"), theme),
                    Some("gray125") => None,
                    Some(_) => colour(p.child("fgColor"), theme).map(|c| blend(c, colour(p.child("bgColor"), theme).unwrap_or(0xFFFFFF), 0.5)),
                }
            })
            .collect();
        let borders: Vec<[Option<Rgb>; 4]> = list("borders", "border")
            .iter()
            .map(|b| ["top", "right", "bottom", "left"].map(|s| b.child(s).filter(|x| x.att("style").is_some_and(|s| s != "none")).map(|x| colour(x.child("color"), theme).unwrap_or(0x000000))))
            .collect();
        for x in list("cellXfs", "xf") {
            let id = x.num("numFmtId").unwrap_or(0.0) as u32;
            let font = fonts.get(x.num("fontId").unwrap_or(0.0) as usize);
            let on = |f: &str| font.and_then(|n| n.child(f)).is_some_and(|b| !matches!(b.att("val"), Some("0" | "false" | "none")));
            let al = x.child("alignment");
            self.styles.push(CellStyle {
                bold: on("b"),
                italic: on("i"),
                underline: on("u"),
                size: font.and_then(|f| f.child("sz")).and_then(|s| s.num("val")).unwrap_or(11.0),
                color: font.and_then(|f| colour(f.child("color"), theme)),
                fill: fills.get(x.num("fillId").unwrap_or(0.0) as usize).copied().flatten(),
                align: match al.and_then(|a| a.att("horizontal")) {
                    Some("center" | "centerContinuous" | "distributed") => HAlign::Center,
                    Some("right") => HAlign::Right,
                    Some("left" | "fill" | "justify") => HAlign::Left,
                    _ => HAlign::General,
                },
                wrap: al.and_then(|a| a.att("wrapText")).is_some_and(|w| w == "1" || w == "true"),
                borders: borders.get(x.num("borderId").unwrap_or(0.0) as usize).copied().unwrap_or_default(),
                format: formats.get(&id).cloned().unwrap_or_else(|| builtin_format(id).to_string()),
            });
        }
    }

    pub fn sheet(&self, path: &Path, index: usize) -> Result<Sheet, String> {
        let pkg = Package::open(path)?;
        let part = self.parts.get(index).ok_or("No such sheet.")?;
        let xml = pkg.text_up_to(part, PART_LIMIT).ok_or("This sheet can't be read.")?;
        let mut rows: Vec<SheetRow> = Vec::new();
        let (mut ncols, mut cells, mut truncated) = (0usize, 0usize, false);
        // Rows without a height of their own get the sheet's below.
        let mut row = |r: Node| -> bool {
            let ri = r.num("r").map(|v| (v as usize).max(1) - 1).unwrap_or(rows.len());
            if ri >= MAX_ROWS || cells >= MAX_CELLS {
                truncated = true;
                return false;
            }
            while rows.len() <= ri {
                rows.push(SheetRow { height: -1.0, cells: vec![] });
            }
            let hidden = matches!(r.att("hidden"), Some("1" | "true"));
            rows[ri].height = if hidden { 0.0 } else { r.num("ht").map(|h| h * 4.0 / 3.0).unwrap_or(-1.0) };
            let row = &mut rows[ri].cells;
            for c in r.kids("c") {
                let ci = c.att("r").and_then(cell_ref).map(|x| x.1).unwrap_or(row.len());
                if ci >= MAX_COLS {
                    continue;
                }
                let cell = self.cell(c);
                let shows = !cell.text.is_empty() || self.styles.get(cell.style as usize).is_some_and(|st| st.fill.is_some() || st.borders.iter().any(|b| b.is_some()));
                if !shows && ci >= row.len() {
                    continue; // nothing to see: no need to remember it
                }
                while row.len() <= ci {
                    row.push(SheetCell { style: u32::MAX, ..Default::default() });
                }
                row[ci] = cell;
                if shows {
                    ncols = ncols.max(ci + 1);
                }
            }
            row.shrink_to_fit();
            cells += row.len();
            true
        };
        let xml = match in_pieces(&xml, "sheetData", "row", &mut row) {
            Some(rest) => rest,
            None => {
                let doc = Document::parse(&xml).map_err(|_| "This sheet is damaged.")?;
                for r in doc.root_element().child("sheetData").map(|d| d.kids("row")).into_iter().flatten() {
                    if !row(r) {
                        break;
                    }
                }
                xml
            }
        };
        let doc = Document::parse(&xml).map_err(|_| "This sheet is damaged.")?;
        let root = doc.root_element();
        let fmt = root.child("sheetFormatPr");
        let px = |chars: f32| (chars * 7.0 + 5.0).clamp(0.0, 1800.0);
        let default_w = fmt.and_then(|f| f.num("defaultColWidth")).map(px).unwrap_or(DEFAULT_WIDTH);
        let default_h = fmt.and_then(|f| f.num("defaultRowHeight")).map(|h| h * 4.0 / 3.0).unwrap_or(DEFAULT_HEIGHT).max(8.0);
        rows.iter_mut().filter(|r| r.height < 0.0).for_each(|r| r.height = default_h);
        let mut s = Sheet { name: self.names.get(index).cloned().unwrap_or_default(), show_grid: root.child("sheetViews").and_then(|v| v.child("sheetView")).and_then(|v| v.att("showGridLines")) != Some("0"), rows, truncated, ..Default::default() };
        let mut widths: Vec<f32> = vec![default_w; MAX_COLS];
        for c in root.child("cols").map(|c| c.kids("col").collect::<Vec<_>>()).unwrap_or_default() {
            let (a, b) = (c.num("min").unwrap_or(1.0) as usize, c.num("max").unwrap_or(1.0) as usize);
            let w = if matches!(c.att("hidden"), Some("1" | "true")) { 0.0 } else { c.num("width").map(px).unwrap_or(default_w) };
            for i in a.max(1)..=b.min(MAX_COLS) {
                widths[i - 1] = w;
            }
        }
        for m in root.child("mergeCells").map(|m| m.kids("mergeCell").collect::<Vec<_>>()).unwrap_or_default() {
            if let Some((a, b)) = m.att("ref").and_then(|r| r.split_once(':')).and_then(|(a, b)| Some((cell_ref(a)?, cell_ref(b)?))) {
                s.merges.insert(a, (b.0.saturating_sub(a.0) + 1, b.1.saturating_sub(a.1) + 1));
                ncols = ncols.max((b.1 + 1).min(MAX_COLS));
            }
        }
        // Trailing rows with nothing to show are dropped.
        while s.rows.last().is_some_and(|r| r.cells.iter().all(|c| c.text.is_empty() && self.styles.get(c.style as usize).is_none_or(|st| st.fill.is_none()))) {
            s.rows.pop();
        }
        widths.truncate(ncols.max(1));
        s.widths = widths;
        Ok(s)
    }

    fn cell(&self, c: Node) -> SheetCell {
        let style = c.num("s").unwrap_or(0.0) as u32;
        let v = || c.child("v").and_then(|v| v.text()).unwrap_or("");
        let (text, number) = match c.att("t") {
            Some("s") => (v().trim().parse::<usize>().ok().and_then(|i| self.shared.get(i).cloned()).unwrap_or_default(), false),
            Some("inlineStr") => (c.descendants().filter(|n| n.is_element() && n.tag_name().name() == "t").filter_map(|n| n.text()).collect(), false),
            Some("b") => (if v() == "1" { "TRUE" } else { "FALSE" }.to_string(), false),
            Some("str" | "e") => (v().to_string(), false),
            Some("d") => (v().replace('T', " "), false),
            _ => {
                let raw = v();
                match raw.parse::<f64>() {
                    Ok(n) => (format_number(n, self.styles.get(style as usize).map(|s| s.format.as_str()).unwrap_or(""), self.date1904), true),
                    Err(_) => (raw.to_string(), false),
                }
            }
        };
        SheetCell { text, number, style }
    }
}

fn general(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e11 {
        return format!("{n:.0}");
    }
    if n != 0.0 && (n.abs() >= 1e11 || n.abs() < 1e-9) {
        return format!("{n:.5E}").replace('E', "E+").replace("E+-", "E-");
    }
    let digits = (10 - (n.abs().log10().floor() as i32).max(0)).clamp(0, 9) as usize;
    let s = format!("{n:.digits$}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn thousands(int: &str) -> String {
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Days since 1970-01-01 → (year, month, day).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Applies an Excel number format (the common features of it).
pub fn format_number(n: f64, format: &str, date1904: bool) -> String {
    if format.is_empty() || format.eq_ignore_ascii_case("general") || format == "@" {
        return general(n);
    }
    // positive;negative;zero
    let sections: Vec<&str> = split_sections(format);
    let (f, n, hide_sign) = match (sections.len(), n) {
        (2.., v) if v < 0.0 => (sections[1], -v, true),
        (3.., 0.0) => (sections[2], n, false),
        _ => (sections[0], n, false),
    };
    // Literals in quotes, escapes, colours and locale tags.
    let mut tokens: Vec<(bool, String)> = vec![]; // (literal, text)
    let mut chars = f.chars().peekable();
    let push = |tokens: &mut Vec<(bool, String)>, lit: bool, c: char| match tokens.last_mut() {
        Some((l, s)) if *l == lit => s.push(c),
        _ => tokens.push((lit, c.to_string())),
    };
    let mut elapsed = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                    push(&mut tokens, true, q);
                }
            }
            '\\' => {
                if let Some(q) = chars.next() {
                    push(&mut tokens, true, q);
                }
            }
            '_' => {
                chars.next();
                push(&mut tokens, true, ' ');
            }
            '*' => {
                chars.next();
            }
            '[' => {
                let tag: String = chars.by_ref().take_while(|c| *c != ']').collect();
                if let Some(sym) = tag.strip_prefix('$') {
                    for q in sym.split('-').next().unwrap_or("").chars() {
                        push(&mut tokens, true, q);
                    }
                } else if matches!(tag.to_ascii_lowercase().as_str(), "h" | "hh" | "m" | "mm" | "s" | "ss") {
                    elapsed = true;
                    for q in tag.chars() {
                        push(&mut tokens, false, q);
                    }
                }
            }
            '$' | '€' | '£' | '¥' | '(' | ')' | ' ' => push(&mut tokens, true, c),
            // A sign is text too, except in an exponent ("E+00").
            '-' | '+' if !tokens.last().is_some_and(|t| !t.0 && t.1.ends_with(['E', 'e'])) => push(&mut tokens, true, c),
            c => push(&mut tokens, false, c),
        }
    }
    let code: String = tokens.iter().filter(|t| !t.0).map(|t| t.1.as_str()).collect::<String>().to_lowercase();
    if !code.contains(['0', '#']) && code.contains(['y', 'm', 'd', 'h', 's']) {
        return format_date(n, &tokens, date1904, elapsed);
    }
    if !code.contains(['0', '#', '?']) {
        // Only text, e.g. "-" for zero.
        let s: String = tokens.iter().map(|t| t.1.as_str()).collect();
        return if s.trim().is_empty() && f.trim().is_empty() { String::new() } else { s.replace('@', &general(n)) };
    }
    if code.contains('/') {
        return general(n); // fractions are shown as decimals
    }
    let percent = code.contains('%');
    let mut v = if percent { n * 100.0 } else { n };
    let mask: String = tokens.iter().filter(|t| !t.0).map(|t| t.1.as_str()).collect();
    let exp = mask.to_uppercase().find('E');
    let decimals = mask[..exp.unwrap_or(mask.len())].split_once('.').map(|(_, d)| d.chars().filter(|c| matches!(c, '0' | '#' | '?')).count()).unwrap_or(0);
    let optional = mask.split_once('.').map(|(_, d)| d.chars().filter(|c| *c == '#').count()).unwrap_or(0);
    if exp.is_some() {
        let s = format!("{v:.decimals$e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}E{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    // Trailing commas scale by thousands.
    let int_mask = mask.split('.').next().unwrap_or("");
    let trailing = mask.trim_end_matches('%').chars().rev().take_while(|c| *c == ',').count();
    v /= 1000f64.powi(trailing as i32);
    let grouped = int_mask.trim_end_matches(',').contains(',');
    let min_int = int_mask.chars().filter(|c| *c == '0').count();
    let body = format!("{:.*}", decimals, v.abs());
    let (int, frac) = body.split_once('.').unwrap_or((&body, ""));
    let mut int = format!("{int:0>min_int$}");
    if min_int == 0 && int == "0" && decimals > 0 {
        int.clear();
    }
    let mut num = if grouped { thousands(&int) } else { int };
    let mut frac = frac.to_string();
    for _ in 0..optional {
        if frac.ends_with('0') {
            frac.pop();
        }
    }
    if !frac.is_empty() {
        num.push('.');
        num.push_str(&frac);
    }
    if percent {
        num.push('%');
    }
    // The number goes where the first digit placeholder is.
    let mut out = String::new();
    let mut placed = false;
    for (lit, t) in &tokens {
        if *lit {
            out.push_str(t);
        } else if !placed {
            out.push_str(&num);
            placed = true;
        }
    }
    let negative = v < 0.0 && !hide_sign && num.chars().any(|c| c.is_ascii_digit() && c != '0');
    let out = out.trim_end().to_string();
    if negative { format!("-{}", out.trim_start()) } else { out }
}

fn split_sections(f: &str) -> Vec<&str> {
    let mut v = vec![];
    let (mut start, mut quoted) = (0, false);
    for (i, c) in f.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                v.push(&f[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    v.push(&f[start..]);
    v
}

fn format_date(n: f64, tokens: &[(bool, String)], date1904: bool, elapsed: bool) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
    let n = if date1904 { n + 1462.0 } else { n };
    let seconds = (n * 86_400.0).round() as i64;
    let mut day = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    // Excel counts a 29 February 1900 that never existed.
    if day < 60 {
        day += 1;
    }
    let unix = day - 25_569;
    let (y, m, d) = civil(unix);
    let (h, mi, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let code: String = tokens.iter().filter(|t| !t.0).map(|t| t.1.as_str()).collect::<String>().to_lowercase();
    let pm = code.contains("am/pm") || code.contains("a/p");
    let mut out = String::new();
    let mut after_hour = false;
    for (ti, (lit, t)) in tokens.iter().enumerate() {
        if *lit {
            out.push_str(t);
            continue;
        }
        let c: Vec<char> = t.to_lowercase().chars().collect();
        let mut i = 0;
        while i < c.len() {
            let rest: String = c[i..].iter().collect();
            if rest.starts_with("am/pm") {
                out.push_str(if h < 12 { "AM" } else { "PM" });
                i += 5;
                continue;
            }
            let run = c[i..].iter().take_while(|x| **x == c[i]).count();
            match c[i] {
                'y' => out.push_str(&if run <= 2 { format!("{:02}", y.rem_euclid(100)) } else { format!("{y:04}") }),
                'm' => {
                    // "m" means minutes next to hours or seconds.
                    let next = c[i + run..].iter().chain(tokens[ti + 1..].iter().filter(|t| !t.0).flat_map(|t| t.1.chars().collect::<Vec<_>>()).collect::<Vec<_>>().iter()).find(|x| x.is_ascii_alphabetic()).map(|c| c.to_ascii_lowercase());
                    if after_hour || next == Some('s') {
                        let v = if elapsed && !code.contains('h') { seconds / 60 } else { mi };
                        out.push_str(&if run >= 2 { format!("{v:02}") } else { v.to_string() });
                    } else {
                        let name = MONTHS[(m as usize + 11) % 12];
                        out.push_str(&match run {
                            1 => m.to_string(),
                            2 => format!("{m:02}"),
                            3 => name[..3].to_string(),
                            _ => name.to_string(),
                        });
                    }
                }
                'd' => {
                    let name = DAYS[unix.rem_euclid(7) as usize];
                    out.push_str(&match run {
                        1 => d.to_string(),
                        2 => format!("{d:02}"),
                        3 => name[..3].to_string(),
                        _ => name.to_string(),
                    });
                }
                'h' => {
                    let v = if elapsed { seconds / 3600 } else if pm { (h + 11) % 12 + 1 } else { h };
                    out.push_str(&if run >= 2 { format!("{v:02}") } else { v.to_string() });
                }
                's' => out.push_str(&if run >= 2 { format!("{s:02}") } else { s.to_string() }),
                '0' | '#' | '?' | '@' => {}
                x => out.extend(std::iter::repeat_n(x, run)),
            }
            if c[i].is_ascii_alphabetic() {
                after_hour = c[i] == 'h';
            }
            i += run;
        }
    }
    out.trim().to_string()
}

/// CSV files and archive listings use the same view with plain cells.
pub fn plain(rows: Vec<Vec<String>>, name: &str, truncated: bool, header: bool) -> (Workbook, Sheet) {
    let base = CellStyle { size: 11.0, ..Default::default() };
    let head = CellStyle { bold: true, ..base.clone() };
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).clamp(1, MAX_COLS);
    let mut widths = vec![DEFAULT_WIDTH; ncols];
    for r in rows.iter().take(300) {
        for (i, c) in r.iter().enumerate().take(ncols) {
            widths[i] = widths[i].max((c.chars().count() as f32 * 7.2 + 16.0).min(360.0));
        }
    }
    let rows = rows
        .into_iter()
        .enumerate()
        .map(|(i, r)| SheetRow {
            height: DEFAULT_HEIGHT + 2.0,
            cells: r.into_iter().take(MAX_COLS).map(|t| SheetCell { number: i > 0 && t.trim_end_matches('%').replace(',', "").parse::<f64>().is_ok(), text: t, style: (header && i == 0) as u32 }).collect(),
        })
        .collect();
    (Workbook { names: vec![name.to_string()], styles: vec![base, head], ..Default::default() }, Sheet { name: name.into(), widths, rows, truncated, show_grid: true, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references() {
        assert_eq!(cell_ref("A1"), Some((0, 0)));
        assert_eq!(cell_ref("BC12"), Some((11, 54)));
        assert_eq!(col_name(54), "BC");
        assert_eq!(col_name(701), "ZZ");
    }

    #[test]
    fn long_lists_are_read_in_pieces() {
        let rows: String = (1..=30_000).map(|i| format!("<row r=\"{i}\" x14:d=\"1\"><c r=\"A{i}\"><v>{i}</v></c><c r=\"B{i}\" t=\"inlineStr\"><is><t>täxt {i}</t></is></c></row>")).collect();
        let xml = format!("<?xml version=\"1.0\"?><!-- > --><worksheet xmlns=\"m\" xmlns:x14=\"y\"><cols/><sheetData>{rows}</sheetData><mergeCells/></worksheet>");
        assert!(xml.len() > 2_000_000);
        let (mut n, mut last) = (0, String::new());
        let rest = in_pieces(&xml, "sheetData", "row", |r| {
            n += 1;
            last = r.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect();
            true
        });
        assert_eq!((n, last.as_str()), (30_000, "30000täxt 30000"));
        let rest = rest.unwrap();
        assert!(rest.ends_with("<cols/><mergeCells/></worksheet>"), "{rest}");
        // Stops when told to; understands empty lists; leaves odd files alone.
        let mut n = 0;
        in_pieces(&xml, "sheetData", "row", |_| { n += 1; n < 10 });
        assert_eq!(n, 10);
        assert_eq!(in_pieces("<worksheet><sheetData/><x/></worksheet>", "sheetData", "row", |_| true).as_deref(), Some("<worksheet><x/></worksheet>"));
        assert!(in_pieces("<a:worksheet><a:sheetData></a:sheetData></a:worksheet>", "sheetData", "row", |_| true).is_none());
    }

    #[test]
    fn number_formats() {
        let f = |n, c| format_number(n, c, false);
        assert_eq!(f(1234567.891, "#,##0.00"), "1,234,567.89");
        assert_eq!(f(0.256, "0.0%"), "25.6%");
        assert_eq!(f(-1234.5, "$#,##0.00;($#,##0.00)"), "($1,234.50)");
        assert_eq!(f(-5.0, "0.00"), "-5.00");
        assert_eq!(f(-36.4, "#,##0.00;[Red]-#,##0.00"), "-36.40");
        assert_eq!(f(1500.0, "\"RWF\" #,##0"), "RWF 1,500");
        assert_eq!(f(2500000.0, "0.0,,\"M\""), "2.5M");
        assert_eq!(f(12.5, "[$€-2] 0.00"), "€ 12.50");
        assert_eq!(f(0.1 + 0.2, ""), "0.3");
        assert_eq!(f(42.0, "General"), "42");
        assert_eq!(f(7.0, "000"), "007");
        assert_eq!(f(12345.678, "0.00E+00"), "1.23E+04");
    }

    #[test]
    fn dates() {
        let f = |n, c| format_number(n, c, false);
        assert_eq!(f(45_292.0, "yyyy-mm-dd"), "2024-01-01");
        assert_eq!(f(45_292.75, "d mmm yyyy h:mm AM/PM"), "1 Jan 2024 6:00 PM");
        assert_eq!(f(45_292.0, "dddd"), "Monday");
        assert_eq!(f(1.5, "[h]:mm:ss"), "36:00:00");
        assert_eq!(f(0.5, "hh:mm"), "12:00");
    }

    #[test]
    fn reads_the_sample_workbook() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("budget.xlsx");
        let wb = Workbook::open(&p).unwrap();
        let s = wb.sheet(&p, 0).unwrap();
        assert!(!s.rows.is_empty() && !s.widths.is_empty());
        assert!(s.rows[0].cells.iter().any(|c| !c.text.is_empty()));
    }
}
