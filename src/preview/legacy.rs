//! The Office formats from before 2007, read without Office: Word's .doc
//! (text, styles, lists, tables, pictures, headers, sections), Excel's .xls
//! (cells, formats, merged areas) and PowerPoint's .ppt (shapes, text,
//! pictures). All three are containers ("compound files") of binary records.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use super::flow::*;
use super::ooxml::{bullet_char, number_text};
use super::scene::{decode_picture, Border, Fill, Item, Page, Rgb};
use super::sheet::{CellStyle, HAlign, Sheet, SheetCell, SheetRow, Workbook};

const STREAM_LIMIT: u64 = 256 * 1024 * 1024;
const LOCKED: &str = "This file is protected with a password.";
const DAMAGED: &str = "This file is damaged or in a very old format.";

type Streams = cfb::CompoundFile<std::fs::File>;

fn open(path: &Path) -> Result<Streams, String> {
    cfb::open(path).map_err(|e| if e.kind() == std::io::ErrorKind::PermissionDenied { e.to_string() } else { DAMAGED.to_string() })
}

fn stream(f: &mut Streams, name: &str) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    f.open_stream(name).ok()?.take(STREAM_LIMIT).read_to_end(&mut v).ok()?;
    Some(v)
}

// Numbers at a position; past the end they are 0, so damaged files end early
// instead of failing.
fn u8_at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}
fn u16_at(b: &[u8], i: usize) -> u16 {
    u8_at(b, i) as u16 | (u8_at(b, i + 1) as u16) << 8
}
fn i16_at(b: &[u8], i: usize) -> i16 {
    u16_at(b, i) as i16
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u16_at(b, i) as u32 | (u16_at(b, i + 2) as u32) << 16
}
fn part(b: &[u8], from: usize, len: usize) -> &[u8] {
    let from = from.min(b.len());
    &b[from..from.saturating_add(len).min(b.len())]
}
fn utf16(b: &[u8]) -> String {
    String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
}
/// Windows' Western code page.
fn cp1252(c: u8) -> char {
    const HIGH: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ'];
    if (0x80..0xA0).contains(&c) { HIGH[c as usize - 0x80] } else { c as char }
}
/// 0x00BBGGRR → 0xRRGGBB
fn colour_ref(v: u32) -> Rgb {
    (v & 0xFF) << 16 | v & 0xFF00 | v >> 16 & 0xFF
}

// ================================================================ Excel

/// A record with the pieces that continue it.
struct Rec<'a> {
    id: u16,
    data: &'a [u8],
    more: Vec<&'a [u8]>,
}

fn records(b: &[u8], mut at: usize) -> impl Iterator<Item = Rec<'_>> {
    std::iter::from_fn(move || {
        let take = |at: usize| (at + 4 <= b.len()).then(|| (u16_at(b, at), part(b, at + 4, u16_at(b, at + 2) as usize)));
        let (id, data) = take(at)?;
        at += 4 + data.len();
        let mut more = Vec::new();
        while let Some((0x3C, d)) = take(at) {
            more.push(d);
            at += 4 + d.len();
        }
        Some(Rec { id, data, more })
    })
}

/// Reads strings that may run over several pieces.
struct Pieces<'a> {
    parts: Vec<&'a [u8]>,
    part: usize,
    at: usize,
}

impl Pieces<'_> {
    fn end(&self) -> bool {
        self.part >= self.parts.len()
    }
    fn settle(&mut self) {
        while self.part < self.parts.len() && self.at >= self.parts[self.part].len() {
            self.part += 1;
            self.at = 0;
        }
    }
    fn byte(&mut self) -> u8 {
        self.settle();
        let v = self.parts.get(self.part).map(|p| u8_at(p, self.at)).unwrap_or(0);
        self.at += 1;
        v
    }
    fn short(&mut self) -> usize {
        self.byte() as usize | (self.byte() as usize) << 8
    }
    fn skip(&mut self, n: usize) {
        for _ in 0..n {
            if self.end() {
                return;
            }
            self.byte();
        }
    }
    /// A string of the shared table.
    fn string(&mut self) -> String {
        let n = self.short();
        let flags = self.byte();
        let mut wide = flags & 1 != 0;
        let runs = if flags & 8 != 0 { self.short() } else { 0 };
        let ext = if flags & 4 != 0 { self.short() | self.short() << 16 } else { 0 };
        let mut s: Vec<u16> = Vec::with_capacity(n);
        for _ in 0..n {
            // Where the string goes on in the next piece, its width is said again.
            if self.part < self.parts.len() && self.at >= self.parts[self.part].len() {
                self.settle();
                if self.end() {
                    break;
                }
                wide = self.byte() & 1 != 0;
            }
            s.push(if wide { self.short() as u16 } else { self.byte() as u16 });
        }
        self.skip(runs * 4 + ext);
        String::from_utf16_lossy(&s)
    }
}

/// String with a one- or two-byte length in a single record.
fn xl_string(b: &[u8], at: usize, long: bool, new: bool) -> String {
    let (n, at) = if long { (u16_at(b, at) as usize, at + 2) } else { (u8_at(b, at) as usize, at + 1) };
    if !new {
        return part(b, at, n).iter().map(|c| cp1252(*c)).collect();
    }
    if u8_at(b, at) & 1 != 0 { utf16(part(b, at + 1, n * 2)) } else { part(b, at + 1, n).iter().map(|c| *c as char).collect() }
}

fn rk(v: u32) -> f64 {
    let n = if v & 2 != 0 { (v as i32 >> 2) as f64 } else { f64::from_bits((v as u64 & 0xFFFF_FFFC) << 32) };
    if v & 1 != 0 { n / 100.0 } else { n }
}

fn xl_error(code: u8) -> &'static str {
    match code {
        0x00 => "#NULL!",
        0x07 => "#DIV/0!",
        0x0F => "#VALUE!",
        0x17 => "#REF!",
        0x1D => "#NAME?",
        0x24 => "#NUM!",
        _ => "#N/A",
    }
}

/// One sheet of an .xls workbook, with the names of all of them.
pub fn read_xls(path: &Path, index: usize) -> Result<(Workbook, Sheet), String> {
    let mut f = open(path)?;
    let b = stream(&mut f, "Workbook").or_else(|| stream(&mut f, "Book")).ok_or(DAMAGED)?;
    // 0x0600 is Excel 97 and later; before that, strings were 8-bit.
    let new = u16_at(&b, 4) >= 0x0600;
    let mut book = Workbook::default();
    let mut starts = Vec::new();
    let mut shared: Vec<String> = Vec::new();
    let mut fonts: Vec<CellStyle> = Vec::new();
    let mut formats: HashMap<u16, String> = HashMap::new();
    let mut xfs: Vec<Vec<u8>> = Vec::new();
    let mut palette: Vec<Rgb> = super::sheet::INDEXED.to_vec();
    let mut font_colours = Vec::new();
    let mut date1904 = false;
    for r in records(&b, 0) {
        match r.id {
            0x0A => break,
            0x2F => return Err(LOCKED.into()),
            0x22 => date1904 = u16_at(r.data, 0) == 1,
            // Charts and macro sheets aren't tables; hidden sheets stay hidden.
            0x85 if u8_at(r.data, 5) == 0 && u8_at(r.data, 4) & 3 == 0 => {
                book.names.push(xl_string(r.data, 6, false, new));
                starts.push(u32_at(r.data, 0) as usize);
            }
            0xFC => {
                let n = u32_at(r.data, 4) as usize;
                let mut p = Pieces { parts: std::iter::once(part(r.data, 8, r.data.len())).chain(r.more.iter().copied()).collect(), part: 0, at: 0 };
                while shared.len() < n {
                    p.settle();
                    if p.end() {
                        break;
                    }
                    shared.push(p.string());
                }
            }
            0x31 => {
                let flags = u16_at(r.data, 2);
                font_colours.push(u16_at(r.data, 4));
                fonts.push(CellStyle { size: u16_at(r.data, 0) as f32 / 20.0, italic: flags & 2 != 0, bold: u16_at(r.data, 6) >= 600, underline: u8_at(r.data, 10) != 0, ..Default::default() });
            }
            0x41E | 0x1E => {
                formats.insert(u16_at(r.data, 0), xl_string(r.data, 2, new, new));
            }
            0xE0 => xfs.push(r.data.to_vec()),
            0x92 => {
                for i in 0..u16_at(r.data, 0).min(56) as usize {
                    palette[8 + i] = colour_ref(u32_at(r.data, 2 + i * 4));
                }
            }
            _ => {}
        }
    }
    let shade = |i: u16| palette.get(i as usize).copied().filter(|_| i < 64);
    for x in &xfs {
        // Font number 4 is never used; those after it are one off.
        let fi = u16_at(x, 0) as usize;
        let fi = if fi > 4 { fi - 1 } else { fi };
        let mut st = fonts.get(fi).cloned().unwrap_or(CellStyle { size: 10.0, ..Default::default() });
        st.color = font_colours.get(fi).and_then(|c| shade(*c)).filter(|c| *c != 0);
        let id = u16_at(x, 2);
        st.format = formats.get(&id).cloned().unwrap_or_else(|| super::sheet::builtin_format(id as u32).to_string());
        let al = u8_at(x, 6);
        st.align = match al & 7 {
            1 | 4 | 5 => HAlign::Left,
            2 | 6 => HAlign::Center,
            3 => HAlign::Right,
            _ => HAlign::General,
        };
        st.wrap = al & 8 != 0;
        if new {
            let (b1, b2, fill) = (u32_at(x, 10), u32_at(x, 14), u16_at(x, 18));
            let side = |style: u32, colour: u32| (style & 15 != 0).then(|| shade(colour as u16 & 0x7F).unwrap_or(0));
            st.borders = [side(b1 >> 8, b2), side(b1 >> 4, b1 >> 23), side(b1 >> 12, b2 >> 7), side(b1, b1 >> 16)];
            let (fg, bg) = (shade(fill & 0x7F), shade(fill >> 7 & 0x7F));
            st.fill = match b2 >> 26 & 63 {
                0 => None,
                1 => Some(fg.unwrap_or(0xFFFFFF)),
                _ => Some(super::ooxml::blend(bg.unwrap_or(0xFFFFFF), fg.unwrap_or(0), 0.5)),
            };
        }
        book.styles.push(st);
    }
    if book.styles.is_empty() {
        book.styles.push(CellStyle { size: 10.0, ..Default::default() });
    }
    let start = *starts.get(index).ok_or("This workbook has no such sheet.")?;
    let mut s = Sheet { name: book.names[index].clone(), show_grid: true, ..Default::default() };
    let mut widths: HashMap<usize, f32> = HashMap::new();
    let (mut default_w, mut default_h) = (super::sheet::DEFAULT_WIDTH, super::sheet::DEFAULT_HEIGHT);
    let mut ncols = 0;
    let mut waiting: Option<(usize, usize, u32)> = None;
    let mut depth = 0;
    let mut heights: HashMap<usize, f32> = HashMap::new();
    let styles = &book.styles;
    let mut put = |s: &mut Sheet, r: usize, c: usize, xf: u16, text: String, number: bool| {
        if r >= super::sheet::MAX_ROWS || c >= super::sheet::MAX_COLS {
            return;
        }
        while s.rows.len() <= r {
            s.rows.push(SheetRow { height: 0.0, cells: vec![] });
        }
        let row = &mut s.rows[r].cells;
        while row.len() <= c {
            row.push(SheetCell { style: u32::MAX, ..Default::default() });
        }
        if !text.is_empty() || styles.get(xf as usize).is_some_and(|st| st.fill.is_some() || st.borders.iter().any(Option::is_some)) {
            ncols = ncols.max(c + 1);
        }
        row[c] = SheetCell { text, number, style: xf as u32 };
    };
    let shown = |v: f64, xf: u16| super::sheet::format_number(v, styles.get(xf as usize).map(|s| s.format.as_str()).unwrap_or(""), date1904);
    for r in records(&b, start) {
        let d = r.data;
        let (row, col, xf) = (u16_at(d, 0) as usize, u16_at(d, 2) as usize, u16_at(d, 4));
        match r.id {
            // Charts inside the sheet are sheets of their own in between.
            0x809 => depth += 1,
            0x0A => {
                depth -= 1;
                if depth <= 0 {
                    break;
                }
            }
            _ if depth > 1 => {}
            0xFD => put(&mut s, row, col, xf, shared.get(u32_at(d, 6) as usize).cloned().unwrap_or_default(), false),
            0x204 | 0xD6 => put(&mut s, row, col, xf, xl_string(d, 6, true, new), false),
            0x203 => {
                let v = f64::from_le_bytes(std::array::from_fn(|i| u8_at(d, 6 + i)));
                put(&mut s, row, col, xf, shown(v, xf), true);
            }
            0x27E => put(&mut s, row, col, xf, shown(rk(u32_at(d, 6)), xf), true),
            0xBD => {
                for i in 0..d.len().saturating_sub(6) / 6 {
                    let xf = u16_at(d, 4 + i * 6);
                    put(&mut s, row, col + i, xf, shown(rk(u32_at(d, 6 + i * 6)), xf), true);
                }
            }
            0x201 => put(&mut s, row, col, xf, String::new(), false),
            0xBE => {
                for i in 0..d.len().saturating_sub(6) / 2 {
                    put(&mut s, row, col + i, u16_at(d, 4 + i * 2), String::new(), false);
                }
            }
            0x205 => {
                let v = u8_at(d, 6);
                put(&mut s, row, col, xf, if u8_at(d, 7) != 0 { xl_error(v).into() } else if v != 0 { "TRUE".into() } else { "FALSE".into() }, false);
            }
            0x06 | 0x206 | 0x406 => {
                if u16_at(d, 12) == 0xFFFF {
                    match u8_at(d, 6) {
                        0 => waiting = Some((row, col, xf as u32)),
                        1 => put(&mut s, row, col, xf, if u8_at(d, 8) != 0 { "TRUE" } else { "FALSE" }.into(), false),
                        2 => put(&mut s, row, col, xf, xl_error(u8_at(d, 8)).into(), false),
                        _ => put(&mut s, row, col, xf, String::new(), false),
                    }
                } else {
                    let v = f64::from_le_bytes(std::array::from_fn(|i| u8_at(d, 6 + i)));
                    put(&mut s, row, col, xf, shown(v, xf), true);
                }
            }
            0x207 => {
                if let Some((row, col, xf)) = waiting.take() {
                    let text = if new { Pieces { parts: std::iter::once(d).chain(r.more.iter().copied()).collect(), part: 0, at: 0 }.string() } else { xl_string(d, 0, true, false) };
                    put(&mut s, row, col, xf as u16, text, false);
                }
            }
            0x208 => {
                let h = (u16_at(d, 6) & 0x7FFF) as f32 / 20.0 * 4.0 / 3.0;
                heights.insert(row, if u32_at(d, 12) & 0x20 != 0 { 0.0 } else { h });
            }
            0x225 => default_h = (u16_at(d, 2) as f32 / 20.0 * 4.0 / 3.0).max(8.0),
            0x55 => default_w = u16_at(d, 0) as f32 * 7.0 + 5.0,
            0x7D => {
                for c in u16_at(d, 0)..=u16_at(d, 2).min(255) {
                    widths.insert(c as usize, if u16_at(d, 8) & 1 != 0 { 0.0 } else { u16_at(d, 4) as f32 / 256.0 * 7.0 });
                }
            }
            0xE5 => {
                for i in 0..u16_at(d, 0) as usize {
                    let g = |k: usize| u16_at(d, 2 + i * 8 + k * 2) as usize;
                    let (r1, r2, c1, c2) = (g(0), g(1), g(2), g(3));
                    if r2 >= r1 && c2 >= c1 {
                        s.merges.insert((r1, c1), (r2 - r1 + 1, c2 - c1 + 1));
                    }
                }
            }
            0x23E => s.show_grid = u16_at(d, 0) & 2 != 0,
            _ => {}
        }
    }
    let ncols = s.merges.iter().map(|((_, c), (_, w))| c + w).max().unwrap_or(0).min(256).max(ncols).max(1);
    for (i, r) in s.rows.iter_mut().enumerate() {
        r.height = heights.get(&i).copied().unwrap_or(default_h);
    }
    while s.rows.last().is_some_and(|r| r.cells.iter().all(|c| c.text.is_empty() && styles.get(c.style as usize).is_none_or(|st| st.fill.is_none()))) {
        s.rows.pop();
    }
    s.widths = (0..ncols).map(|c| widths.get(&c).copied().unwrap_or(default_w)).collect();
    Ok((book, s))
}

// ================================================================ Word

/// Settings as Word stores them: (what, value bytes).
fn sprms(b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut v = Vec::new();
    let mut i = 0;
    while i + 2 <= b.len() {
        let op = u16_at(b, i);
        i += 2;
        let (skip, n) = match op >> 13 {
            0 | 1 => (0, 1),
            2 | 4 | 5 => (0, 2),
            3 => (0, 4),
            7 => (0, 3),
            _ if op == 0xD608 => (2, (u16_at(b, i) as usize).saturating_sub(1)),
            _ => (1, u8_at(b, i) as usize),
        };
        v.push((op, part(b, i + skip, n)));
        i += skip + n;
    }
    v
}

#[derive(Clone, Default)]
struct WordPara {
    align: Align,
    left: f32,
    right: f32,
    first: f32,
    before: f32,
    after: f32,
    line: Option<LineHeight>,
    in_table: bool,
    row_end: bool,
    break_before: bool,
    keep_next: bool,
    list: u16,
    level: usize,
    /// Edges of the cells and whether they go on from the row above.
    cells: Vec<f32>,
    merged: Vec<bool>,
    row_height: f32,
    shade: Option<Rgb>,
    shades: Vec<Option<Rgb>>,
}

#[derive(Clone, Default)]
struct WordChar {
    style: CharStyle,
    hidden: bool,
    special: bool,
    picture: Option<u32>,
}

const WORD_COLOURS: [Rgb; 17] = [0x000000, 0x000000, 0x0000FF, 0x00FFFF, 0x00FF00, 0xFF00FF, 0xFF0000, 0xFFFF00, 0xFFFFFF, 0x000080, 0x008080, 0x008000, 0x800080, 0x800000, 0x808000, 0x808080, 0xC0C0C0];

#[derive(Clone, Default)]
struct WordStyle {
    based: u16,
    para: Vec<u8>,
    chars: Vec<u8>,
}

#[derive(Clone, Default)]
struct WordLevel {
    start: i32,
    format: u8,
    text: Vec<u16>,
    para: Vec<u8>,
    chars: Vec<u8>,
}

struct WordFile {
    main: Vec<u8>,
    data: Vec<u8>,
    /// Characters by position: first, last + 1, place in the file, 8-bit.
    pieces: Vec<(u32, u32, usize, bool)>,
    /// File ranges with their settings.
    chars: Vec<(u32, u32, Vec<u8>)>,
    paras: Vec<(u32, u32, u16, Vec<u8>)>,
    styles: Vec<WordStyle>,
    fonts: Vec<Rc<str>>,
    lists: HashMap<u32, Vec<WordLevel>>,
    overrides: Vec<u32>,
    counters: HashMap<u32, Vec<i32>>,
}

fn toggle(v: &[u8], base: bool) -> bool {
    match u8_at(v, 0) {
        0 => false,
        0x80 => base,
        0x81 => !base,
        _ => true,
    }
}

impl WordFile {
    fn para_sprms(&self, p: &mut WordPara, b: &[u8]) {
        let tw = |v: &[u8]| i16_at(v, 0) as f32 / 20.0;
        for (op, v) in sprms(b) {
            match op {
                0x2403 | 0x2461 => {
                    p.align = match u8_at(v, 0) {
                        1 => Align::Center,
                        2 => Align::Right,
                        3..=5 => Align::Justify,
                        _ => Align::Left,
                    }
                }
                0x840F | 0x845E => p.left = tw(v),
                0x840E | 0x845D => p.right = tw(v),
                0x8411 | 0x8460 => p.first = tw(v),
                0xA413 => p.before = u16_at(v, 0) as f32 / 20.0,
                0xA414 => p.after = u16_at(v, 0) as f32 / 20.0,
                0x6412 => {
                    let n = i16_at(v, 0) as f32;
                    p.line = Some(if i16_at(v, 2) != 0 { LineHeight::Multiple((n / 240.0).clamp(0.5, 6.0)) } else if n < 0.0 { LineHeight::Exact(-n / 20.0) } else if n > 0.0 { LineHeight::AtLeast(n / 20.0) } else { LineHeight::Multiple(1.0) });
                }
                0x2416 => p.in_table = u8_at(v, 0) != 0,
                0x2417 => p.row_end = u8_at(v, 0) != 0,
                0x2407 => p.break_before = u8_at(v, 0) != 0,
                0x2406 => p.keep_next = u8_at(v, 0) != 0,
                0x260A => p.level = u8_at(v, 0).min(8) as usize,
                0x460B => p.list = u16_at(v, 0),
                0xC64D => p.shade = (u8_at(v, 7) == 0).then(|| colour_ref(u32_at(v, 4) & 0xFF_FFFF)),
                0x9407 => p.row_height = (i16_at(v, 0) as f32 / 20.0).abs(),
                0xD608 => {
                    let n = u8_at(v, 0) as usize;
                    p.cells = (0..=n).map(|i| i16_at(v, 1 + i * 2) as f32 / 20.0).collect();
                    // Bits 5 and 6: part of a vertically merged cell, and its first.
                    let flags = |i: usize| u16_at(v, 1 + (n + 1) * 2 + i * 20);
                    p.merged = (0..n).map(|i| flags(i) & 0x20 != 0 && flags(i) & 0x40 == 0).collect();
                }
                0xD612 => p.shades = v.chunks_exact(10).map(|c| (c[7] == 0).then(|| colour_ref(u32_at(c, 4) & 0xFF_FFFF))).collect(),
                _ => {}
            }
        }
    }

    fn char_sprms(&self, c: &mut WordChar, b: &[u8], base: &WordChar) {
        for (op, v) in sprms(b) {
            let st = &mut c.style;
            match op {
                0x0835 => st.bold = toggle(v, base.style.bold),
                0x0836 => st.italic = toggle(v, base.style.italic),
                0x0837 => st.strike = toggle(v, base.style.strike),
                0x083A | 0x083B => st.caps = toggle(v, base.style.caps),
                0x083C => c.hidden = toggle(v, base.hidden),
                0x0855 => c.special = u8_at(v, 0) != 0,
                0x2A3E => st.underline = !matches!(u8_at(v, 0), 0 | 5),
                0x4A43 => st.size = (u16_at(v, 0) as f32 / 2.0).clamp(1.0, 400.0),
                0x2A42 => st.color = WORD_COLOURS.get(u8_at(v, 0) as usize).copied().unwrap_or(0),
                0x6870 => st.color = if u8_at(v, 3) == 0xFF { 0 } else { colour_ref(u32_at(v, 0) & 0xFF_FFFF) },
                0x2A0C => st.highlight = WORD_COLOURS.get(u8_at(v, 0) as usize).copied().filter(|_| u8_at(v, 0) != 0),
                0x2A48 => {
                    st.vert = match u8_at(v, 0) {
                        1 => 1,
                        2 => -1,
                        _ => 0,
                    }
                }
                0x4A4F => st.font = self.fonts.get(u16_at(v, 0) as usize).cloned().or(st.font.take()),
                0x6A03 => c.picture = Some(u32_at(v, 0)),
                0x4A30 => {
                    let own = self.styles.get(u16_at(v, 0) as usize).map(|s| s.chars.clone()).unwrap_or_default();
                    // Styles can't name each other without end: only one level here.
                    let own: Vec<u8> = sprms(&own).into_iter().filter(|(o, _)| *o != 0x4A30).flat_map(|(o, v)| if o >> 13 == 6 { vec![] } else { o.to_le_bytes().into_iter().chain(v.iter().copied()).collect() }).collect();
                    self.char_sprms(c, &own, base);
                }
                _ => {}
            }
        }
    }

    /// Paragraph and character settings of a style, with those it builds on.
    fn style(&self, id: u16) -> (WordPara, WordChar) {
        let mut chain = Vec::new();
        let mut i = id;
        while let Some(s) = self.styles.get(i as usize) {
            chain.push(s);
            if chain.len() > 12 || s.based == 0xFFF || s.based == i {
                break;
            }
            i = s.based;
        }
        let mut p = WordPara::default();
        let mut c = WordChar { style: CharStyle { font: Some("Times New Roman".into()), size: 10.0, ..Default::default() }, ..Default::default() };
        for s in chain.iter().rev() {
            self.para_sprms(&mut p, &s.para);
            let base = c.clone();
            self.char_sprms(&mut c, &s.chars, &base);
        }
        (p, c)
    }

    fn find<'a, T>(v: &'a [T], at: u32, range: impl Fn(&T) -> (u32, u32)) -> Option<&'a T> {
        let i = v.partition_point(|x| range(x).1 <= at);
        v.get(i).filter(|x| range(x).0 <= at)
    }

    /// The characters from `from` to `to` with their places in the file.
    fn text(&self, from: u32, to: u32) -> Vec<(char, u32)> {
        let mut out = Vec::new();
        for &(a, b, fc, narrow) in &self.pieces {
            let (s, e) = (a.max(from), b.min(to));
            let mut high: Option<(u16, u32)> = None;
            for cp in s..e.max(s) {
                let i = (cp - a) as usize;
                if narrow {
                    let at = fc + i;
                    out.push((cp1252(u8_at(&self.main, at)), at as u32));
                } else {
                    let at = fc + i * 2;
                    let u = u16_at(&self.main, at);
                    match (high.take(), u) {
                        (Some((h, p)), 0xDC00..=0xDFFF) => out.push((char::decode_utf16([h, u]).next().and_then(Result::ok).unwrap_or('?'), p)),
                        (_, 0xD800..=0xDBFF) => high = Some((u, at as u32)),
                        _ => out.push((char::from_u32(u as u32).unwrap_or('?'), at as u32)),
                    }
                }
            }
        }
        out
    }

    fn picture(&self, at: u32) -> Option<Inline> {
        let d = part(&self.data, at as usize, STREAM_LIMIT as usize);
        let (len, head) = (u32_at(d, 0) as usize, u16_at(d, 4) as usize);
        let body = part(d, head, len.saturating_sub(head));
        let pic = decode_picture(find_picture(body)?, [0.0; 4])?;
        let goal = |i: usize, s: usize| i16_at(d, i) as f32 / 20.0 * (u16_at(d, s) as f32 / 1000.0);
        let (w, h) = (goal(28, 32), goal(30, 34));
        let (w, h) = if w > 1.0 && h > 1.0 { (w, h) } else { (pic.pix.width() as f32 * 0.75, pic.pix.height() as f32 * 0.75) };
        Some(Inline::Image(pic, w, h))
    }

    fn marker(&mut self, p: &WordPara, base: &WordChar) -> Option<(String, CharStyle, WordLevel)> {
        let lsid = *self.overrides.get((p.list as usize).checked_sub(1)?)?;
        let levels = self.lists.get(&lsid)?;
        let level = levels.get(p.level)?.clone();
        let counts = self.counters.entry(lsid).or_default();
        while counts.len() <= p.level {
            let i = counts.len();
            counts.push(levels.get(i).map(|l| l.start).unwrap_or(1) - 1);
        }
        counts[p.level] += 1;
        counts.truncate(p.level + 1);
        let name = |f: u8| match f {
            1 => "upperRoman",
            2 => "lowerRoman",
            3 => "upperLetter",
            4 => "lowerLetter",
            22 => "decimalZero",
            255 => "none",
            _ => "decimal",
        };
        let text = if level.format == 23 {
            bullet_char(&String::from_utf16_lossy(&level.text))
        } else {
            let mut s = String::new();
            for u in &level.text {
                // Small numbers stand for the count of that level.
                if *u < 9 {
                    let i = *u as usize;
                    s.push_str(&number_text(counts.get(i).copied().unwrap_or(1).max(1), name(levels.get(i).map(|l| l.format).unwrap_or(0))));
                } else {
                    s.push(char::from_u32(*u as u32).unwrap_or('?'));
                }
            }
            s
        };
        let mut c = base.clone();
        self.char_sprms(&mut c, &level.chars, base);
        if level.format == 23 {
            c.style.font = None;
        }
        c.style.underline = false;
        Some((text, c.style, level))
    }

    /// Turns a range of characters into paragraphs and tables.
    fn blocks(&mut self, from: u32, to: u32, breaks: &[u32]) -> Vec<Block> {
        let chars = self.text(from, to);
        let mut out: Vec<Block> = Vec::new();
        let mut cell: Vec<Block> = Vec::new();
        let mut row: Vec<Vec<Block>> = Vec::new();
        let mut rows: Vec<(Vec<f32>, Row)> = Vec::new();
        let mut i = 0;
        let mut section = 0;
        while i < chars.len() {
            // Up to the end of the paragraph, the cell or the page
            let mut j = i;
            while j < chars.len() && !matches!(chars[j].0, '\r' | '\u{7}' | '\u{C}') {
                j += 1;
            }
            let (end, at) = chars.get(j).copied().unwrap_or(('\r', chars.last().map(|c| c.1).unwrap_or(0)));
            let own = Self::find(&self.paras, at, |p| (p.0, p.1)).cloned();
            let (style, sprm) = own.map(|p| (p.2, p.3)).unwrap_or_default();
            let (mut p, base) = self.style(style);
            let mut direct = p.clone();
            self.para_sprms(&mut direct, &sprm);
            // The list's indents count before the paragraph's own.
            let mark = if direct.list > 0 && direct.list < 0x800 { self.marker(&direct, &base) } else { None };
            if let Some((.., level)) = &mark {
                self.para_sprms(&mut p, &level.para);
            }
            self.para_sprms(&mut p, &sprm);
            if p.row_end {
                let n = p.cells.len().saturating_sub(1);
                let cells = row
                    .drain(..)
                    .enumerate()
                    .map(|(k, blocks)| Cell { blocks, span: 1, merged: p.merged.get(k).copied().unwrap_or(false), shade: p.shades.get(k).copied().flatten(), borders: [Some((0x808080, 0.5)); 4], ..Default::default() })
                    .take(n.max(1))
                    .collect();
                rows.push((p.cells.windows(2).map(|w| (w[1] - w[0]).max(1.0)).collect(), Row { cells, min_height: p.row_height }));
                cell.clear();
                i = j + 1;
                continue;
            }
            if !p.in_table {
                flush(&mut rows, &mut out);
                row.clear();
            }
            let inlines = self.inlines(&chars[i..j], &base);
            let para = Para {
                inlines: if inlines.is_empty() { vec![Inline::Text(String::new(), base.style.clone())] } else { inlines },
                align: p.align,
                left: p.left,
                right: p.right,
                first: p.first,
                before: p.before,
                after: p.after,
                line: p.line.unwrap_or(LineHeight::Multiple(1.0)),
                marker: mark.map(|(t, s, _)| (t, s)),
                page_break: p.break_before,
                keep_next: p.keep_next,
                shade: p.shade,
                ..Default::default()
            };
            let target = if p.in_table { &mut cell } else { &mut out };
            let empty = matches!(para.inlines.as_slice(), [Inline::Text(t, _)] if t.is_empty());
            if end != '\u{C}' || !empty {
                target.push(Block::Para(para));
            }
            if end == '\u{7}' {
                row.push(std::mem::take(&mut cell));
            }
            if end == '\u{C}' {
                // The same character ends pages and sections.
                let cp = from + j as u32 + 1;
                if breaks.contains(&cp) {
                    out.push(Block::Section(section));
                    section += 1;
                } else {
                    out.push(Block::PageBreak);
                }
            }
            i = j + 1;
        }
        flush(&mut rows, &mut out);
        out
    }

    fn inlines(&self, chars: &[(char, u32)], base: &WordChar) -> Vec<Inline> {
        let mut out: Vec<Inline> = Vec::new();
        // Nested fields: (code, whether the result is shown now)
        let mut fields: Vec<(String, bool)> = Vec::new();
        let mut run: Option<(u32, u32, WordChar)> = None;
        for &(c, at) in chars {
            if run.as_ref().is_none_or(|r| at < r.0 || at >= r.1) {
                let own = Self::find(&self.chars, at, |x| (x.0, x.1));
                let mut w = base.clone();
                if let Some((.., b)) = own {
                    self.char_sprms(&mut w, b, base);
                }
                run = Some((own.map_or(at, |o| o.0), own.map_or(at + 1, |o| o.1), w));
            }
            let w = &run.as_ref().expect("just set").2;
            let mut push = |t: &str| match out.last_mut() {
                Some(Inline::Text(s, st)) if *st == w.style => s.push_str(t),
                _ => out.push(Inline::Text(t.to_string(), w.style.clone())),
            };
            match c {
                '\u{13}' => fields.push((String::new(), false)),
                '\u{14}' => {
                    if let Some(f) = fields.last_mut() {
                        let page = match f.0.split_whitespace().next() {
                            Some("PAGE") => Some(PAGE_FIELD),
                            Some("NUMPAGES") => Some(PAGES_FIELD),
                            _ => None,
                        };
                        match page {
                            Some(p) => push(&p.to_string()),
                            None => f.1 = true,
                        }
                    }
                }
                '\u{15}' => {
                    fields.pop();
                }
                _ if fields.iter().any(|f| !f.1) => {
                    if let Some(f) = fields.last_mut() {
                        f.0.push(c);
                    }
                }
                _ if w.hidden => {}
                '\u{1}' if w.special || w.picture.is_some() => {
                    if let Some(p) = w.picture.and_then(|p| self.picture(p)) {
                        out.push(p);
                    }
                }
                '\u{0}'..='\u{8}' => {}
                '\u{B}' => push("\n"),
                '\u{1E}' => push("\u{2011}"),
                '\u{1F}' => {}
                '\t' => push("\t"),
                c if c < ' ' => {}
                c => {
                    let mut buf = [0; 4];
                    // Symbol fonts use private characters.
                    if ('\u{F000}'..='\u{F0FF}').contains(&c) { push(&bullet_char(&c.to_string())) } else { push(c.encode_utf8(&mut buf)) }
                }
            }
        }
        out
    }
}

/// Finished rows become a table; rows with other columns get their own grid.
fn flush(rows: &mut Vec<(Vec<f32>, Row)>, out: &mut Vec<Block>) {
    if rows.is_empty() {
        return;
    }
    // One grid with every edge that occurs.
    let mut edges: Vec<f32> = vec![0.0];
    for (cols, _) in rows.iter() {
        let mut x = 0.0;
        for c in cols {
            x += c;
            edges.push(x);
        }
    }
    edges.sort_by(f32::total_cmp);
    edges.dedup_by(|a, b| (*a - *b).abs() < 1.5);
    let near = |x: f32| edges.iter().enumerate().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map_or(0, |e| e.0);
    let made = rows
        .drain(..)
        .map(|(cols, mut r)| {
            let mut x = 0.0;
            for (c, w) in r.cells.iter_mut().zip(&cols) {
                let a = near(x);
                x += w;
                c.span = near(x).saturating_sub(a).max(1);
            }
            r
        })
        .collect();
    out.push(Block::Table(Table { cols: edges.windows(2).map(|w| w[1] - w[0]).collect(), rows: made, padding: (5.4, 0.0), ..Default::default() }));
}

/// The picture file inside a drawing record.
fn find_picture(b: &[u8]) -> Option<&[u8]> {
    let find = |sig: &[u8]| b.windows(sig.len()).position(|w| w == sig);
    let at = [find(b"\x89PNG\r\n\x1a\n"), find(&[0xFF, 0xD8, 0xFF])].into_iter().flatten().min()?;
    Some(&b[at..])
}

pub fn read_doc(path: &Path) -> Result<FlowDoc, String> {
    let mut f = open(path)?;
    let main = stream(&mut f, "WordDocument").ok_or(DAMAGED)?;
    if u16_at(&main, 0) != 0xA5EC {
        return Err(DAMAGED.into());
    }
    let flags = u16_at(&main, 0x0A);
    if flags & 0x100 != 0 {
        return Err(LOCKED.into());
    }
    let table = stream(&mut f, if flags & 0x200 != 0 { "1Table" } else { "0Table" }).ok_or(DAMAGED)?;
    let data = stream(&mut f, "Data").unwrap_or_default();
    let area = |n: usize| part(&table, u32_at(&main, 0x9A + n * 8) as usize, u32_at(&main, 0x9E + n * 8) as usize);
    // Where the text is
    let clx = area(33);
    let mut pieces = Vec::new();
    let mut i = 0;
    while i < clx.len() {
        if clx[i] == 1 {
            i += 3 + u16_at(clx, i + 1) as usize;
            continue;
        }
        let pcd = part(clx, i + 5, u32_at(clx, i + 1) as usize);
        let n = pcd.len().saturating_sub(4) / 12;
        for k in 0..n {
            let fc = u32_at(pcd, (n + 1) * 4 + k * 8 + 2);
            let narrow = fc & 0x4000_0000 != 0;
            let at = (fc & 0x3FFF_FFFF) as usize;
            pieces.push((u32_at(pcd, k * 4), u32_at(pcd, k * 4 + 4), if narrow { at / 2 } else { at }, narrow));
        }
        break;
    }
    if pieces.is_empty() {
        return Err(DAMAGED.into());
    }
    // Pages of 512 bytes with the settings of ranges of the file
    let pages = |n: usize| -> Vec<&[u8]> {
        let p = area(n);
        let c = p.len().saturating_sub(4) / 8;
        (0..c).map(|k| part(&main, (u32_at(p, (c + 1) * 4 + k * 4) & 0x3F_FFFF) as usize * 512, 512)).collect()
    };
    let mut chars = Vec::new();
    for p in pages(12) {
        let n = u8_at(p, 511) as usize;
        for k in 0..n {
            let off = u8_at(p, (n + 1) * 4 + k) as usize * 2;
            let b = if off == 0 { vec![] } else { part(p, off + 1, u8_at(p, off) as usize).to_vec() };
            chars.push((u32_at(p, k * 4), u32_at(p, k * 4 + 4), b));
        }
    }
    let mut paras = Vec::new();
    for p in pages(13) {
        let n = u8_at(p, 511) as usize;
        for k in 0..n {
            let off = u8_at(p, (n + 1) * 4 + k * 13) as usize * 2;
            let (at, len) = if off == 0 { (0, 0) } else if u8_at(p, off) == 0 { (off + 2, u8_at(p, off + 1) as usize * 2) } else { (off + 1, u8_at(p, off) as usize * 2 - 1) };
            let b = part(p, at, len);
            paras.push((u32_at(p, k * 4), u32_at(p, k * 4 + 4), u16_at(b, 0), part(b, 2, len).to_vec()));
        }
    }
    chars.sort_by_key(|c| c.0);
    paras.sort_by_key(|c| c.0);
    // Styles
    let sh = area(1);
    let head = u16_at(sh, 0) as usize;
    let (count, base_len) = (u16_at(sh, 2) as usize, u16_at(sh, 4) as usize);
    let mut styles = Vec::new();
    let mut at = 2 + head;
    for _ in 0..count.min(4096) {
        let len = u16_at(sh, at) as usize;
        let s = part(sh, at + 2, len);
        at += 2 + len;
        let kind = u16_at(s, 2) & 15;
        let mut st = WordStyle { based: u16_at(s, 2) >> 4, ..Default::default() };
        let mut k = base_len + 2 + u16_at(s, base_len) as usize * 2 + 2;
        let mut next = || {
            let n = u16_at(s, k) as usize;
            let v = part(s, k + 2, n).to_vec();
            k += 2 + n + n % 2;
            v
        };
        match kind {
            1 => {
                let p = next();
                st.para = part(&p, 2, p.len()).to_vec();
                st.chars = next();
            }
            2 => st.chars = next(),
            _ => {}
        }
        styles.push(st);
    }
    // Fonts
    let ff = area(15);
    let mut fonts = Vec::new();
    let mut at = 4;
    for _ in 0..u16_at(ff, 0).min(4096) {
        let len = u8_at(ff, at) as usize;
        let name = part(ff, at + 1 + 39, len.saturating_sub(39));
        fonts.push(Rc::from(utf16(name).split('\0').next().unwrap_or("")));
        at += 1 + len;
    }
    // Lists: their levels stand behind the table of lists
    let ls = area(73);
    let n = u16_at(ls, 0) as usize;
    let mut at = (u32_at(&main, 0x9A + 73 * 8) + u32_at(&main, 0x9E + 73 * 8)) as usize;
    let mut lists = HashMap::new();
    for k in 0..if ls.is_empty() { 0 } else { n.min(4096) } {
        let l = part(ls, 2 + k * 28, 28);
        let mut levels = Vec::new();
        for _ in 0..if u8_at(l, 26) & 1 != 0 { 1 } else { 9 } {
            let h = part(&table, at, 28);
            let (nc, np) = (u8_at(h, 24) as usize, u8_at(h, 25) as usize);
            let para = part(&table, at + 28, np).to_vec();
            let chars = part(&table, at + 28 + np, nc).to_vec();
            at += 28 + np + nc;
            let len = u16_at(&table, at) as usize;
            let text = part(&table, at + 2, len * 2).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            at += 2 + len * 2;
            levels.push(WordLevel { start: u32_at(h, 0) as i32, format: u8_at(h, 4), text, para, chars });
        }
        lists.insert(u32_at(l, 0), levels);
    }
    let lf = area(74);
    let overrides = (0..(u32_at(lf, 0) as usize).min(lf.len() / 16)).map(|k| u32_at(lf, 4 + k * 16)).collect();

    let (sed, hd) = (area(6).to_vec(), area(11).to_vec());
    let mut w = WordFile { main, data, pieces, chars, paras, styles, fonts, lists, overrides, counters: HashMap::new() };
    // Sections
    let n = sed.len().saturating_sub(4) / 16;
    let len = u32_at(&w.main, 0x4C);
    let mut sections = Vec::new();
    let mut ends = Vec::new();
    for k in 0..n {
        ends.push(u32_at(&sed, (k + 1) * 4));
        let fc = u32_at(&sed, (n + 1) * 4 + k * 12 + 2) as usize;
        let mut d = FlowDoc { setup: PageSetup { width: 612.0, height: 792.0, margins: [72.0, 90.0, 72.0, 90.0], header_at: 36.0, footer_at: 36.0 }, ..Default::default() };
        let mut continuous = false;
        if fc != u32::MAX as usize {
            let b = part(&w.main, fc + 2, u16_at(&w.main, fc) as usize).to_vec();
            for (op, v) in sprms(&b) {
                let t = u16_at(v, 0) as f32 / 20.0;
                let m = (i16_at(v, 0) as f32 / 20.0).abs();
                match op {
                    0xB01F => d.setup.width = t.clamp(100.0, 3000.0),
                    0xB020 => d.setup.height = t.clamp(100.0, 3000.0),
                    0x9023 => d.setup.margins[0] = m,
                    0xB022 => d.setup.margins[1] = t,
                    0x9024 => d.setup.margins[2] = m,
                    0xB021 => d.setup.margins[3] = t,
                    0xB017 => d.setup.header_at = t,
                    0xB018 => d.setup.footer_at = t,
                    0x300A => d.title_page = u8_at(v, 0) != 0,
                    0x3009 => continuous = u8_at(v, 0) == 0,
                    _ => {}
                }
            }
        }
        sections.push((d, continuous));
    }
    if sections.is_empty() {
        sections.push((FlowDoc::default(), false));
    }
    // Headers and footers: six per section after six separators
    let start = len + u32_at(&w.main, 0x50);
    let stories = hd.len() / 4;
    for k in 0..sections.len() {
        let mut story = |n: usize| -> Vec<Block> {
            let i = 6 + k * 6 + n;
            if i + 2 > stories {
                return vec![];
            }
            let (a, b) = (u32_at(&hd, i * 4), u32_at(&hd, i * 4 + 4));
            if b <= a + 1 { vec![] } else { w.blocks(start + a, start + b - 1, &[]) }
        };
        let (h, f) = (story(1), story(3));
        let before = if k > 0 { Some((sections[k - 1].0.header.clone(), sections[k - 1].0.footer.clone())) } else { None };
        sections[k].0.header = if h.is_empty() { before.as_ref().map(|b| b.0.clone()).unwrap_or_default() } else { h };
        sections[k].0.footer = if f.is_empty() { before.map(|b| b.1).unwrap_or_default() } else { f };
    }
    let blocks = w.blocks(0, len, &ends);
    Ok(super::docx::join_sections(blocks, sections))
}

// ================================================================ PowerPoint

/// A record: version and instance, type, contents.
#[derive(Clone, Copy)]
struct Atom<'a> {
    inst: u16,
    id: u16,
    data: &'a [u8],
}

fn atoms(b: &[u8]) -> impl Iterator<Item = Atom<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at + 8 > b.len() {
            return None;
        }
        let data = part(b, at + 8, u32_at(b, at + 4) as usize);
        let a = Atom { inst: u16_at(b, at) >> 4, id: u16_at(b, at + 2), data };
        at += 8 + data.len();
        Some(a)
    })
}

fn inside(b: &[u8], id: u16) -> Option<Atom<'_>> {
    atoms(b).find(|a| a.id == id)
}

#[derive(Clone, Default)]
struct PptPara {
    bullet: Option<bool>,
    bullet_char: Option<u16>,
    align: Option<u16>,
    line: Option<i16>,
    before: Option<i16>,
    after: Option<i16>,
    left: Option<i16>,
    first: Option<i16>,
}

#[derive(Clone, Default)]
struct PptChar {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    font: Option<u16>,
    size: Option<u16>,
    colour: Option<u32>,
    raise: Option<i16>,
}

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn short(&mut self) -> u16 {
        self.at += 2;
        u16_at(self.b, self.at - 2)
    }
    fn long(&mut self) -> u32 {
        self.at += 4;
        u32_at(self.b, self.at - 4)
    }
    fn left(&self) -> bool {
        self.at < self.b.len()
    }
    fn para(&mut self) -> PptPara {
        let m = self.long();
        let mut p = PptPara::default();
        if m & 0xF != 0 {
            let f = self.short();
            if m & 1 != 0 {
                p.bullet = Some(f & 1 != 0);
            }
        }
        if m & 0x80 != 0 {
            p.bullet_char = Some(self.short());
        }
        if m & 0x10 != 0 {
            self.short();
        }
        if m & 0x40 != 0 {
            self.short();
        }
        if m & 0x20 != 0 {
            self.long();
        }
        if m & 0x800 != 0 {
            p.align = Some(self.short());
        }
        if m & 0x1000 != 0 {
            p.line = Some(self.short() as i16);
        }
        if m & 0x2000 != 0 {
            p.before = Some(self.short() as i16);
        }
        if m & 0x4000 != 0 {
            p.after = Some(self.short() as i16);
        }
        if m & 0x100 != 0 {
            p.left = Some(self.short() as i16);
        }
        if m & 0x400 != 0 {
            p.first = Some(self.short() as i16);
        }
        if m & 0x8000 != 0 {
            self.short();
        }
        if m & 0x10_0000 != 0 {
            let n = self.short() as usize;
            self.at += n * 4;
        }
        if m & 0x1_0000 != 0 {
            self.short();
        }
        if m & 0xE_0000 != 0 {
            self.short();
        }
        if m & 0x20_0000 != 0 {
            self.short();
        }
        p
    }
    fn chars(&mut self) -> PptChar {
        let m = self.long();
        let mut c = PptChar::default();
        if m & 0xFFFF != 0 {
            let f = self.short();
            c.bold = (m & 1 != 0).then_some(f & 1 != 0);
            c.italic = (m & 2 != 0).then_some(f & 2 != 0);
            c.underline = (m & 4 != 0).then_some(f & 4 != 0);
        }
        if m & 0x1_0000 != 0 {
            c.font = Some(self.short());
        }
        for bit in [0x20_0000, 0x40_0000, 0x80_0000] {
            if m & bit != 0 {
                self.short();
            }
        }
        if m & 0x2_0000 != 0 {
            c.size = Some(self.short());
        }
        if m & 0x4_0000 != 0 {
            c.colour = Some(self.long());
        }
        if m & 0x8_0000 != 0 {
            c.raise = Some(self.short() as i16);
        }
        c
    }
}

macro_rules! over {
    ($a:expr, $b:expr; $($f:ident)*) => { $( if $b.$f.is_some() { $a.$f = $b.$f; } )* };
}

type PptLevel = (PptPara, PptChar);

/// Text of a shape or of the outline, with its formatting record.
#[derive(Clone, Default)]
struct PptText {
    kind: u32,
    text: String,
    style: Vec<u8>,
}

fn texts(b: &[u8]) -> Vec<PptText> {
    let mut v: Vec<PptText> = Vec::new();
    for a in atoms(b) {
        match a.id {
            0x0F9F => v.push(PptText { kind: u32_at(a.data, 0), ..Default::default() }),
            0x0FA0 => {
                if v.is_empty() {
                    v.push(PptText { kind: 4, ..Default::default() });
                }
                v.last_mut().expect("not empty").text = utf16(a.data);
            }
            0x0FA8 => {
                if v.is_empty() {
                    v.push(PptText { kind: 4, ..Default::default() });
                }
                v.last_mut().expect("not empty").text = a.data.iter().map(|c| *c as char).collect();
            }
            0x0FA1 => {
                if let Some(t) = v.last_mut() {
                    t.style = a.data.to_vec();
                }
            }
            _ => {}
        }
    }
    v
}

#[derive(Clone, Copy)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

struct Ppt<'f> {
    fs: &'f mut cosmic_text::FontSystem,
    fonts: Vec<Rc<str>>,
    /// Place of every picture in the Pictures stream.
    blips: Vec<u32>,
    pictures: Vec<u8>,
}

struct PptSlide<'a> {
    items: Vec<Item>,
    background: Fill,
    scheme: [Rgb; 8],
    masters: &'a HashMap<u32, Vec<PptLevel>>,
    outline: &'a [PptText],
    number: usize,
}

impl PptSlide<'_> {
    /// Colours name a place in the slide's colour scheme or give the colour.
    fn colour(&self, v: u32) -> Rgb {
        match v >> 24 {
            0x08 => self.scheme[(v & 7) as usize],
            // In text, the first byte is the place and 0xFE means "given".
            0xFE => colour_ref(v & 0xFF_FFFF),
            n @ 0..=7 if v & 0xFF_FFFF == 0 && n > 0 => self.scheme[n as usize],
            _ => colour_ref(v & 0xFF_FFFF),
        }
    }
}

impl Ppt<'_> {
    /// A group's shapes. `map` turns its own coordinates into points.
    fn group(&mut self, s: &mut PptSlide, b: &[u8], map: [f32; 4], master: bool, deep: usize) {
        if deep > 16 {
            return;
        }
        let mut map = map;
        for (i, a) in atoms(b).enumerate() {
            match a.id {
                0xF003 => self.group(s, a.data, map, master, deep + 1),
                0xF004 => {
                    // The first shape of a group says where the group is.
                    if let (0, Some(r)) = (i, inside(a.data, 0xF009)) {
                        if let Some(outer) = anchor(a.data, map) {
                            let g = |k: usize| u32_at(r.data, k * 4) as i32 as f32;
                            let (w, h) = ((g(2) - g(0)).max(1.0), (g(3) - g(1)).max(1.0));
                            map = [outer.w / w, outer.h / h, outer.x - g(0) * outer.w / w, outer.y - g(1) * outer.h / h];
                        }
                        continue;
                    }
                    self.shape(s, a.data, map, master);
                }
                _ => {}
            }
        }
    }

    fn shape(&mut self, s: &mut PptSlide, b: &[u8], map: [f32; 4], master: bool) {
        let Some(sp) = inside(b, 0xF00A) else { return };
        let flags = u32_at(sp.data, 4);
        let mut props: HashMap<u16, u32> = HashMap::new();
        for a in atoms(b).filter(|a| matches!(a.id, 0xF00B | 0xF121 | 0xF122)) {
            for k in 0..a.inst as usize {
                props.entry(u16_at(a.data, k * 6) & 0x3FFF).or_insert(u32_at(a.data, k * 6 + 2));
            }
        }
        // Switches come with a bit that says whether they are set at all.
        let switch = |id: u16, bit: u32, default: bool| props.get(&id).filter(|v| **v & bit << 16 != 0).map_or(default, |v| v & bit != 0);
        let client = inside(b, 0xF011).map(|c| c.data).unwrap_or(&[]);
        let placeholder = inside(client, 0x0BC3).is_some();
        if flags & 0x400 != 0 {
            // The background
            if switch(0x1BF, 0x10, true) {
                if let Some(img) = props.get(&0x186).and_then(|i| self.blip(*i)) {
                    s.items.push(Item::Image { x: 0.0, y: 0.0, w: map[0] * 5760.0, h: map[1] * 4320.0, img, rotate: 0.0 });
                } else if let Some(c) = props.get(&0x181) {
                    s.background = Fill::Solid(s.colour(*c), 1.0);
                }
            }
            return;
        }
        // The master's own placeholders only give styles.
        if (master && placeholder) || flags & 0x8 != 0 {
            return;
        }
        let Some(f) = anchor(b, map) else { return };
        let turn = props.get(&4).map(|v| *v as i32 as f32 / 65_536.0).unwrap_or(0.0);
        // Shapes turned by about 90° store the place of their unturned box
        // the other way round.
        let quarter = { let a = turn.rem_euclid(180.0); (45.0..135.0).contains(&a) };
        let f = if quarter { Area { x: f.x + (f.w - f.h) / 2.0, y: f.y + (f.h - f.w) / 2.0, w: f.h, h: f.w } } else { f };
        let kind = sp.inst;
        let text_only = kind == 202;
        let is_line = matches!(kind, 20 | 32..=40);
        let frame = super::pptx::Frame { x: f.x, y: f.y, w: f.w, h: f.h, rot: turn, flip_h: flags & 0x40 != 0, flip_v: flags & 0x80 != 0 };
        let mut items = Vec::new();
        if let Some(img) = props.get(&0x104).and_then(|i| self.blip(*i)) {
            s.items.push(Item::Image { x: f.x, y: f.y, w: f.w, h: f.h, img, rotate: turn });
        } else {
            let plain = text_only || placeholder || kind == 75 || kind == 0;
            let fill = (!is_line && switch(0x1BF, 0x10, !plain)).then(|| s.colour(props.get(&0x181).copied().unwrap_or(0x0800_0004)));
            let line = switch(0x1FF, 0x8, !plain).then(|| s.colour(props.get(&0x1C0).copied().unwrap_or(0x0800_0001)));
            if fill.is_some() || line.is_some() {
                let name = match kind {
                    2 => "roundRect",
                    3 => "ellipse",
                    4 => "diamond",
                    5 => "triangle",
                    6 => "rtTriangle",
                    7 => "parallelogram",
                    8 => "trapezoid",
                    9 => "hexagon",
                    10 => "octagon",
                    11 => "plus",
                    12 => "star5",
                    13 => "rightArrow",
                    15 => "homePlate",
                    20 | 32..=40 => "line",
                    55 => "chevron",
                    56 => "pentagon",
                    66 => "leftArrow",
                    67 => "downArrow",
                    68 => "upArrow",
                    _ => "rect",
                };
                if let Some(p) = super::pptx::preset(name, &frame, None).and_then(|p| p.transform(frame.spin())) {
                    let border = line.map(|color| Border { color, width: props.get(&0x1CB).map(|w| *w as f32 / 12_700.0).unwrap_or(0.75), dash: props.get(&0x1CE).map_or(0, |d| match d { 0 => 0, 2 | 5 => 2, _ => 1 }) });
                    s.items.push(Item::Shape { path: Arc::new(p), fill: fill.map(|c| Fill::Solid(c, 1.0)), border, shadow: false });
                }
            }
        }
        // Text of its own, or a reference to the outline
        let Some(tb) = inside(b, 0xF00D) else { return };
        let mut t = texts(tb.data);
        if let Some(r) = inside(tb.data, 0x0F9E) {
            t.extend(s.outline.get(u32_at(r.data, 0) as usize).cloned());
        }
        let Some(t) = t.into_iter().find(|t| !t.text.is_empty()) else { return };
        let inset = |id: u16, d: f32| props.get(&id).map(|v| *v as f32 / 12_700.0).unwrap_or(d);
        let (li, ti, ri, bi) = (inset(0x81, 7.2), inset(0x82, 3.6), inset(0x83, 7.2), inset(0x84, 3.6));
        let blocks = self.paragraphs(s, &t);
        let mut frags = Vec::new();
        Layouter::new(self.fs).blocks(&blocks, (f.w - li - ri).max(10.0), &mut frags);
        let mut y = 0.0;
        for fr in frags {
            y += fr.gap();
            for mut it in fr.items {
                it.shift(0.0, y);
                items.push(it);
            }
            y += fr.h;
        }
        if let Some(Block::Para(p)) = blocks.last() {
            y -= p.after;
        }
        let middle = matches!(t.kind, 0 | 6) && placeholder;
        let top = match props.get(&0x87).copied().unwrap_or(if middle { 1 } else { 0 }) {
            1 | 4 => ti + (f.h - ti - bi - y) / 2.0,
            2 | 5 => f.h - bi - y,
            _ => ti,
        };
        items.iter_mut().for_each(|i| i.shift(f.x + li, f.y + top));
        if turn.rem_euclid(360.0) > 0.5 {
            s.items.push(Item::Turned { items, angle: turn, cx: f.x + f.w / 2.0, cy: f.y + f.h / 2.0 });
        } else {
            s.items.extend(items);
        }
    }

    fn blip(&self, index: u32) -> Option<Arc<super::scene::Picture>> {
        let at = *self.blips.get((index as usize).checked_sub(1)?)? as usize;
        let len = u32_at(&self.pictures, at + 4) as usize;
        decode_picture(find_picture(part(&self.pictures, at + 8, len))?, [0.0; 4])
    }

    fn paragraphs(&self, s: &PptSlide, t: &PptText) -> Vec<Block> {
        let chars: Vec<char> = t.text.chars().collect();
        let units: usize = chars.iter().map(|c| c.len_utf16()).sum();
        // Formatting runs: how many characters, and what they have
        let mut cur = Cursor { b: &t.style, at: 0 };
        let mut paras: Vec<(usize, usize, PptPara)> = Vec::new();
        let mut n = 0;
        while cur.left() && n <= units {
            let len = cur.long() as usize;
            let level = cur.short().min(4) as usize;
            let p = cur.para();
            n += len.max(1);
            paras.push((n, level, p));
        }
        let mut runs: Vec<(usize, PptChar)> = Vec::new();
        let mut n = 0;
        while cur.left() && n <= units {
            n += (cur.long() as usize).max(1);
            runs.push((n, cur.chars()));
        }
        // Subtitles, centred titles and halves build on their full kinds.
        let base = match t.kind {
            6 => 0,
            5 | 7 | 8 => 1,
            k => k,
        };
        let pick = |kind: u32, level: usize| s.masters.get(&kind).and_then(|d| d.get(level).or(d.last())).cloned();
        let defaults = |level: usize| -> PptLevel {
            let mut l = pick(base, level).or_else(|| pick(4, level)).unwrap_or_default();
            if let Some(own) = pick(t.kind, level).filter(|_| t.kind != base) {
                over!(l.0, own.0; bullet bullet_char align line before after left first);
                over!(l.1, own.1; bold italic underline font size colour raise);
            }
            l
        };
        let mut out = Vec::new();
        let mut at = 0;
        for line in t.text.split('\r') {
            let (level, own) = paras.iter().find(|p| at < p.0).map(|p| (p.1, p.2.clone())).unwrap_or_default();
            let (mut p, base) = defaults(level);
            over!(p, own; bullet bullet_char align line before after left first);
            let mut inlines: Vec<Inline> = Vec::new();
            let mut size = base.size.unwrap_or(18) as f32;
            for c in line.chars() {
                let mut ch = base.clone();
                if let Some((_, r)) = runs.iter().find(|r| at < r.0) {
                    over!(ch, r; bold italic underline font size colour raise);
                }
                size = ch.size.unwrap_or(18) as f32;
                let st = CharStyle {
                    font: ch.font.and_then(|f| self.fonts.get(f as usize)).cloned(),
                    size,
                    bold: ch.bold.unwrap_or(false),
                    italic: ch.italic.unwrap_or(false),
                    underline: ch.underline.unwrap_or(false),
                    color: ch.colour.map(|c| text_colour(s, c)).unwrap_or(s.scheme[if matches!(t.kind, 0 | 6) { 3 } else { 1 }]),
                    vert: ch.raise.map_or(0, |r| r.signum() as i8),
                    ..Default::default()
                };
                let c = if c == '\u{B}' { '\n' } else { c };
                // "*" stands for the number in a slide-number box.
                let text = if c == '*' && t.text == "*" { s.number.to_string() } else { c.to_string() };
                match inlines.last_mut() {
                    Some(Inline::Text(l, ls)) if *ls == st => l.push_str(&text),
                    _ => inlines.push(Inline::Text(text, st)),
                }
                at += c.len_utf16();
            }
            at += 1;
            let first_style = inlines.iter().find_map(|i| if let Inline::Text(_, s) = i { Some(s.clone()) } else { None });
            let marker = first_style.filter(|_| p.bullet == Some(true) && !line.trim().is_empty()).map(|st| (bullet_char(&p.bullet_char.and_then(|c| char::from_u32(c as u32)).unwrap_or('•').to_string()), CharStyle { font: None, underline: false, ..st }));
            if inlines.is_empty() {
                inlines.push(Inline::Text(String::new(), CharStyle { size, ..Default::default() }));
            }
            let gap = |v: Option<i16>| v.map_or(0.0, |v| if v < 0 { -v as f32 / 8.0 } else { v as f32 / 100.0 * size * 1.2 });
            let (left, first) = (p.left.unwrap_or(0) as f32 / 8.0, p.first.unwrap_or(0) as f32 / 8.0);
            out.push(Block::Para(Para {
                inlines,
                align: match p.align {
                    Some(1) => Align::Center,
                    Some(2) => Align::Right,
                    Some(3) => Align::Justify,
                    _ => Align::Left,
                },
                left,
                first: first - left,
                before: gap(p.before),
                after: gap(p.after),
                line: match p.line {
                    Some(v) if v < 0 => LineHeight::Exact(-v as f32 / 8.0),
                    Some(v) if v > 0 => LineHeight::Multiple(v as f32 / 100.0),
                    _ => LineHeight::Multiple(1.0),
                },
                marker,
                ..Default::default()
            }));
        }
        out
    }
}

/// Text colours have the place in the scheme in their first byte.
fn text_colour(s: &PptSlide, v: u32) -> Rgb {
    match v >> 24 {
        0xFE => colour_ref(v & 0xFF_FFFF),
        n @ 0..=7 => s.scheme[n as usize],
        _ => colour_ref(v & 0xFF_FFFF),
    }
}

fn anchor(b: &[u8], map: [f32; 4]) -> Option<Area> {
    let place = |l: f32, t: f32, r: f32, b: f32| Area { x: l * map[0] + map[2], y: t * map[1] + map[3], w: (r - l) * map[0], h: (b - t) * map[1] };
    if let Some(a) = inside(b, 0xF00F) {
        let g = |k: usize| u32_at(a.data, k * 4) as i32 as f32;
        return Some(place(g(0), g(1), g(2), g(3)));
    }
    let a = inside(b, 0xF010)?;
    Some(if a.data.len() >= 16 {
        let g = |k: usize| u32_at(a.data, k * 4) as i32 as f32;
        place(g(1), g(0), g(2), g(3))
    } else {
        let g = |k: usize| i16_at(a.data, k * 2) as f32;
        place(g(1), g(0), g(2), g(3))
    })
}

fn scheme(b: &[u8]) -> Option<[Rgb; 8]> {
    // A slide holds several; the one with number 1 is used.
    let a = atoms(b).find(|a| a.id == 0x07F0 && a.inst == 1)?;
    Some(std::array::from_fn(|i| colour_ref(u32_at(a.data, i * 4) & 0xFF_FFFF)))
}

fn master_levels(a: &Atom) -> Vec<PptLevel> {
    let mut c = Cursor { b: a.data, at: 0 };
    let n = c.short().min(5);
    let mut v: Vec<PptLevel> = Vec::new();
    for _ in 0..n {
        if a.inst >= 5 {
            c.short();
        }
        let (p, ch) = (c.para(), c.chars());
        // Each level builds on the one before.
        let mut l = v.last().cloned().unwrap_or_default();
        over!(l.0, p; bullet bullet_char align line before after left first);
        over!(l.1, ch; bold italic underline font size colour raise);
        v.push(l);
    }
    v
}

pub fn read_ppt(path: &Path, fs: &mut cosmic_text::FontSystem) -> Result<(Vec<Page>, bool), String> {
    let mut f = open(path)?;
    let b = stream(&mut f, "PowerPoint Document").ok_or(DAMAGED)?;
    let user = stream(&mut f, "Current User").ok_or(DAMAGED)?;
    if u32_at(&user, 12) == 0xF3D1_C4DF {
        return Err(LOCKED.into());
    }
    let pictures = stream(&mut f, "Pictures").unwrap_or_default();
    // Every save adds a table of where things are; newer ones count.
    let mut places: HashMap<u32, usize> = HashMap::new();
    let mut edit = u32_at(&user, 16) as usize;
    let mut document = 0;
    for _ in 0..1000 {
        if u16_at(&b, edit + 2) != 0x0FF5 {
            break;
        }
        if document == 0 {
            document = u32_at(&b, edit + 8 + 16);
        }
        let dir = u32_at(&b, edit + 8 + 12) as usize;
        let d = part(&b, dir + 8, u32_at(&b, dir + 4) as usize);
        let mut i = 0;
        while i + 4 <= d.len() {
            let v = u32_at(d, i);
            i += 4;
            for k in 0..v >> 20 {
                places.entry((v & 0xF_FFFF) + k).or_insert(u32_at(d, i) as usize);
                i += 4;
            }
        }
        edit = u32_at(&b, edit + 8 + 8) as usize;
        if edit == 0 {
            break;
        }
    }
    let object = |id: u32| places.get(&id).map(|at| part(&b, at + 8, u32_at(&b, at + 4) as usize));
    let doc = object(document).ok_or(DAMAGED)?;
    let size = inside(doc, 0x03E9).ok_or(DAMAGED)?;
    let (w, h) = ((u32_at(size.data, 0) as f32 / 8.0).clamp(50.0, 5000.0), (u32_at(size.data, 4) as f32 / 8.0).clamp(50.0, 5000.0));
    let env = inside(doc, 0x03F2).map(|e| e.data).unwrap_or(&[]);
    let fonts = inside(env, 0x07D5).map(|c| atoms(c.data).filter(|a| a.id == 0x0FB7).map(|a| Rc::from(utf16(part(a.data, 0, 64)).split('\0').next().unwrap_or(""))).collect()).unwrap_or_default();
    let blips = inside(doc, 0x040B).and_then(|g| inside(g.data, 0xF000)).and_then(|g| inside(g.data, 0xF001)).map(|s| atoms(s.data).filter(|a| a.id == 0xF007).map(|a| u32_at(a.data, 28)).collect()).unwrap_or_default();
    let base_styles: HashMap<u32, Vec<PptLevel>> = atoms(env).filter(|a| a.id == 0x0FA3).map(|a| (a.inst as u32, master_levels(&a))).collect();
    // Masters by their number, slides in order, with the outline's texts
    let mut masters: HashMap<u32, u32> = HashMap::new();
    let mut slides: Vec<(u32, Vec<PptText>)> = Vec::new();
    for l in atoms(doc).filter(|a| a.id == 0x0FF0) {
        match l.inst {
            1 => masters.extend(atoms(l.data).filter(|a| a.id == 0x03F3).map(|a| (u32_at(a.data, 12), u32_at(a.data, 0)))),
            0 => {
                // Texts stand behind the slide they belong to.
                let mut at = 0;
                let mut from = None;
                let mut close = |from: &mut Option<(u32, usize)>, to: usize, next: Option<(u32, usize)>| {
                    if let Some((id, start)) = std::mem::replace(from, next) {
                        slides.push((id, texts(&l.data[start..to])));
                    }
                };
                while at + 8 <= l.data.len() {
                    let len = u32_at(l.data, at + 4) as usize;
                    let end = (at + 8).saturating_add(len).min(l.data.len());
                    if u16_at(l.data, at + 2) == 0x03F3 {
                        close(&mut from, at, Some((u32_at(l.data, at + 8), end)));
                    }
                    at = end;
                }
                close(&mut from, l.data.len(), None);
            }
            _ => {}
        }
    }
    let mut p = Ppt { fs, fonts, blips, pictures };
    let map = [0.125, 0.125, 0.0, 0.0];
    let mut pages = Vec::new();
    let total = slides.len();
    for (i, (id, outline)) in slides.iter().take(1000).enumerate() {
        let Some(slide) = object(*id) else { continue };
        let atom = inside(slide, 0x03EF).map(|a| a.data).unwrap_or(&[]);
        let (master_id, follow) = (u32_at(atom, 12), u16_at(atom, 20));
        let mut master = masters.get(&master_id).and_then(|m| object(*m));
        let mut chain = Vec::new();
        // Title masters and layouts have a master of their own.
        for _ in 0..4 {
            let Some(m) = master else { break };
            chain.push(m);
            let next = inside(m, 0x03EF).map(|a| u32_at(a.data, 12)).unwrap_or(0);
            master = if next != 0 && next != master_id { masters.get(&next).and_then(|m| object(*m)) } else { None };
        }
        let mut styles = base_styles.clone();
        for m in chain.iter().rev() {
            styles.extend(atoms(m).filter(|a| a.id == 0x0FA3).map(|a| (a.inst as u32, master_levels(&a))));
        }
        let own = (follow & 2 == 0).then(|| scheme(slide)).flatten();
        let colours = own.or_else(|| chain.iter().find_map(|m| scheme(m))).unwrap_or([0xFFFFFF, 0, 0x808080, 0, 0xBBE0E3, 0x333399, 0x009999, 0x99CC00]);
        let mut s = PptSlide { items: vec![], background: Fill::Solid(colours[0], 1.0), scheme: colours, masters: &styles, outline, number: i + 1 };
        let drawing = |b| inside(b, 0x040C).and_then(|d| inside(d.data, 0xF002)).map(|d| d.data);
        if let Some(d) = chain.first().and_then(|m| drawing(m)) {
            let keep = s.items.len();
            p.group(&mut s, d, map, true, 0);
            // Bit 0: the slide shows the master's things; bit 2: its background.
            if follow & 1 == 0 {
                s.items.truncate(keep);
            }
        }
        if let Some(d) = drawing(slide) {
            let was = s.background.clone();
            p.group(&mut s, d, map, false, 0);
            if follow & 4 != 0 {
                s.background = was;
            }
        }
        pages.push(Page { width: w, height: h, background: s.background, items: s.items });
    }
    if pages.is_empty() {
        return Err("This presentation has no slides.".into());
    }
    Ok((pages, total > 1000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::scene::{self, find_in_lines};
    use std::path::PathBuf;

    fn sample(n: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(n)
    }

    #[test]
    fn excel_97() {
        let (b, s) = read_xls(&sample("old.xls"), 0).unwrap();
        assert_eq!(b.names, ["Sales", "Second"]);
        let cell = |r: usize, c: usize| s.rows[r].cells[c].text.as_str();
        assert_eq!((cell(0, 0), cell(1, 0), cell(1, 1), cell(1, 3)), ("Region", "North", "1,200.50", "2,550.50"));
        assert_eq!((cell(1, 4), cell(1, 5)), ("34.2%", "2024-03-02"));
        assert_eq!(cell(6, 0), "Crème brûlée – ünïcode ✓");
        assert_eq!(s.merges.get(&(5, 0)), Some(&(1, 3)));
        let head = &b.styles[s.rows[0].cells[0].style as usize];
        assert!(head.bold && head.color == Some(0xFFFFFF) && head.fill.is_some() && head.borders[0].is_some());
        let (_, second) = read_xls(&sample("old.xls"), 1).unwrap();
        assert_eq!((second.rows[2].cells[1].text.as_str(), second.rows[3].cells[1].text.as_str()), ("On the second sheet", "TRUE"));
        assert!(read_xls(&sample("old.xls"), 9).is_err() && read_xls(&sample("old.doc"), 0).is_err());
    }

    #[test]
    fn word_97() {
        let d = read_doc(&sample("old.doc")).unwrap();
        let runs: Vec<(String, CharStyle)> = d.blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).flat_map(|p| p.inlines.clone()).filter_map(|i| if let Inline::Text(t, s) = i { Some((t, s)) } else { None }).collect();
        let style = |t: &str| runs.iter().find(|r| r.0.contains(t)).unwrap_or_else(|| panic!("{t}: {:?}", runs.iter().map(|r| &r.0).collect::<Vec<_>>())).1.clone();
        assert!(style("bold words").bold && !style("Plain text").bold && style("slanted words").italic);
        assert_eq!((style("red words").color, style("larger line").size), (0xFF0000, 16.0));
        assert!(style("Old format report").size > style("Plain text").size);
        assert!(runs.iter().any(|r| r.0.contains("ünïcode ✓")));
        let t = d.blocks.iter().find_map(|b| if let Block::Table(t) = b { Some(t) } else { None }).expect("a table");
        assert_eq!((t.rows.len(), t.rows[0].cells.len()), (2, 3));
        assert!(matches!(&t.rows[1].cells[2].blocks[0], Block::Para(p) if matches!(&p.inlines[0], Inline::Text(t, _) if t == "cell 6")));
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Para(p) if p.align == Align::Center)));
    }

    #[test]
    fn powerpoint_97() {
        let (pages, cut) = read_ppt(&sample("old.ppt"), &mut scene::fonts()).unwrap();
        assert!(pages.len() == 3 && !cut);
        for (i, t) in [(0, "Old slides"), (0, "ünïcode"), (1, "Second point"), (2, "A box"), (2, "An oval")] {
            let mut hits = vec![];
            find_in_lines(&pages[i], i as u32, t, &mut hits, 5);
            assert!(!hits.is_empty(), "slide {i}: {t}");
            assert!(hits.iter().all(|h| h.x >= 0.0 && h.x + h.w <= 1.001 && h.y >= 0.0 && h.y + h.h <= 1.001), "{t}: {hits:?}");
        }
        assert!(pages[2].items.iter().any(|i| matches!(i, Item::Shape { fill: Some(Fill::Solid(0xD8783C, _)), .. })), "the box keeps its colour");
    }

    #[test]
    fn damaged_files_are_refused() {
        // Cut short or scrambled files give an error or less content, never a crash.
        for n in ["old.doc", "old.xls", "old.ppt"] {
            let good = std::fs::read(sample(n)).unwrap();
            let p = std::env::temp_dir().join(format!("cairn-{}-{n}", std::process::id()));
            for seed in 0..40usize {
                let mut b = good.clone();
                for k in 0..60 {
                    let at = 1024 + (seed * 7919 + k * 104_729) % (b.len() - 1024);
                    b[at] = b[at].wrapping_mul(31).wrapping_add(seed as u8);
                }
                if seed % 4 == 0 {
                    b.truncate(b.len() * (seed + 10) / 60);
                }
                std::fs::write(&p, &b).unwrap();
                match n {
                    "old.doc" => drop(read_doc(&p)),
                    "old.xls" => drop(read_xls(&p, 0)),
                    _ => drop(read_ppt(&p, &mut scene::fonts())),
                }
            }
            let _ = std::fs::remove_file(&p);
        }
    }
}
