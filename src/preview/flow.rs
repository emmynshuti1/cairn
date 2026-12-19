//! A small word processor: paragraphs, tables and pictures in, pages out.
//! The document readers (Word, OpenDocument, RTF, e-books, Markdown…) build a
//! [`FlowDoc`]; [`paginate`] lays it out with real fonts and page breaks.

use std::rc::Rc;
use std::sync::Arc;

use cosmic_text::{Align as CtAlign, Attrs, Buffer, Color as CtColor, Family, FontSystem, Metrics, Shaping, Style, Weight, Wrap};

use super::scene::{Fill, Glyph, GlyphStyle, Item, Line, Page, Picture, Rgb};

/// Replaced by the page number / page count in headers and footers.
pub const PAGE_FIELD: char = '\u{E000}';
pub const PAGES_FIELD: char = '\u{E001}';

pub const MAX_PAGES: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CharStyle {
    pub font: Option<Rc<str>>,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Rgb,
    pub highlight: Option<Rgb>,
    /// 1 superscript, -1 subscript
    pub vert: i8,
    pub caps: bool,
}

impl Default for CharStyle {
    fn default() -> CharStyle {
        CharStyle { font: None, size: 11.0, bold: false, italic: false, underline: false, strike: false, color: 0x000000, highlight: None, vert: 0, caps: false }
    }
}

/// Something already laid out: an equation, a chart or a diagram. Its items
/// start at 0, 0; `up` and `down` are its reach from the line's baseline.
#[derive(Clone, Default)]
pub struct Drawing {
    pub items: Vec<Item>,
    pub w: f32,
    pub up: f32,
    pub down: f32,
}

#[derive(Clone)]
pub enum Inline {
    Text(String, CharStyle),
    /// Picture with its size in points.
    Image(Arc<Picture>, f32, f32),
    /// Stands in the line like a word (equations). The text is what a search finds.
    Word(Rc<Drawing>, CharStyle),
    /// Has lines of its own, like a picture (charts, diagrams).
    Figure(Rc<Drawing>),
    PageBreak,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Multiple(f32),
    Exact(f32),
    AtLeast(f32),
}

#[derive(Clone)]
pub struct Para {
    pub inlines: Vec<Inline>,
    pub align: Align,
    pub left: f32,
    pub right: f32,
    /// First-line indent; negative for a hanging indent.
    pub first: f32,
    pub before: f32,
    pub after: f32,
    pub line: LineHeight,
    /// Bullet or number, drawn in the hanging indent.
    pub marker: Option<(String, CharStyle)>,
    pub keep_next: bool,
    pub page_break: bool,
    pub shade: Option<Rgb>,
    pub rule_below: Option<Rgb>,
    /// Left bar, for quotes.
    pub bar: Option<Rgb>,
    /// Right tab stop with dot leader (tables of contents).
    pub right_tab: Option<(f32, bool)>,
}

impl Default for Para {
    fn default() -> Para {
        Para {
            inlines: vec![],
            align: Align::Left,
            left: 0.0,
            right: 0.0,
            first: 0.0,
            before: 0.0,
            after: 0.0,
            line: LineHeight::Multiple(1.0),
            marker: None,
            keep_next: false,
            page_break: false,
            shade: None,
            rule_below: None,
            bar: None,
            right_tab: None,
        }
    }
}

impl Para {
    pub fn text(text: &str, style: CharStyle) -> Para {
        Para { inlines: vec![Inline::Text(text.into(), style)], ..Default::default() }
    }
}

#[derive(Clone, Default)]
pub struct Cell {
    pub blocks: Vec<Block>,
    pub span: usize,
    /// Continues the cell above (vertical merge).
    pub merged: bool,
    pub shade: Option<Rgb>,
    /// top, right, bottom, left
    pub borders: [Option<(Rgb, f32)>; 4],
    /// 0 top, 1 middle, 2 bottom
    pub valign: u8,
    /// Text turned clockwise by 90 or 270 degrees.
    pub turn: f32,
}

#[derive(Clone, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub min_height: f32,
}

#[derive(Clone, Default)]
pub struct Table {
    pub cols: Vec<f32>,
    pub rows: Vec<Row>,
    pub align: Align,
    pub indent: f32,
    /// Cell padding: horizontal, vertical.
    pub padding: (f32, f32),
}

#[derive(Clone)]
pub enum Block {
    Para(Para),
    Table(Table),
    PageBreak,
    /// End of the numbered section; the reader splits the document there.
    Section(usize),
}

#[derive(Clone)]
pub struct PageSetup {
    pub width: f32,
    pub height: f32,
    /// top, right, bottom, left
    pub margins: [f32; 4],
    pub header_at: f32,
    pub footer_at: f32,
}

impl Default for PageSetup {
    fn default() -> PageSetup {
        PageSetup { width: 595.3, height: 841.9, margins: [72.0; 4], header_at: 36.0, footer_at: 36.0 }
    }
}

#[derive(Clone, Default)]
pub struct FlowDoc {
    pub setup: PageSetup,
    pub blocks: Vec<Block>,
    pub header: Vec<Block>,
    pub footer: Vec<Block>,
    /// Header and footer are left off the first page.
    pub title_page: bool,
    /// Number of the first page, if it doesn't just go on counting.
    pub first_number: Option<usize>,
    /// What comes after this section, with its own page size and headers.
    pub sections: Vec<FlowDoc>,
}

/// A piece of laid-out content that moves as one: a line, picture or row.
pub struct Frag {
    pub h: f32,
    pub items: Vec<Item>,
    keep_next: bool,
    /// Space before that disappears at the top of a page.
    gap: f32,
    break_before: bool,
}

impl Frag {
    pub fn gap(&self) -> f32 {
        self.gap
    }
}

fn attrs(st: &CharStyle, line: LineHeight) -> Attrs<'_> {
    let size = if st.vert != 0 { st.size * 0.65 } else { st.size }.max(1.0);
    let lh = match line {
        LineHeight::Multiple(m) => st.size * 1.2 * m.max(0.5),
        LineHeight::Exact(p) => p.max(1.0),
        LineHeight::AtLeast(p) => (st.size * 1.2).max(p),
    };
    let mut a = Attrs::new()
        .metrics(Metrics::new(size, lh))
        .weight(if st.bold { Weight::BOLD } else { Weight::NORMAL })
        .style(if st.italic { Style::Italic } else { Style::Normal })
        .color(CtColor::rgb((st.color >> 16) as u8, (st.color >> 8) as u8, st.color as u8));
    a = a.family(match &st.font {
        Some(f) => match f.as_ref() {
            "serif" => Family::Serif,
            "monospace" => Family::Monospace,
            "sans-serif" => Family::SansSerif,
            name => Family::Name(name),
        },
        None => Family::SansSerif,
    });
    a
}

/// Fonts Office documents ask for that may not be installed, with look-alikes.
fn substitute(fs: &mut FontSystem, name: &str) -> Option<Rc<str>> {
    let has = |fs: &mut FontSystem, n: &str| fs.db_mut().faces().any(|f| f.families.iter().any(|(x, _)| x.eq_ignore_ascii_case(n)));
    if matches!(name, "serif" | "sans-serif" | "monospace") || has(fs, name) {
        return Some(name.into());
    }
    let lower = name.to_lowercase();
    let alternatives: &[&str] = if lower.contains("mono") || lower.contains("courier") || lower.contains("consol") || lower.contains("code") {
        &["Consolas", "Cascadia Mono", "Courier New", "Menlo", "DejaVu Sans Mono", "Liberation Mono"]
    } else if lower.contains("times") || lower.contains("serif") || lower.contains("roman") || lower.contains("cambria") || lower.contains("georgia") || lower.contains("garamond") || lower.contains("book") {
        &["Times New Roman", "Cambria", "Georgia", "Times", "Liberation Serif", "DejaVu Serif"]
    } else {
        &["Calibri", "Aptos", "Carlito", "Segoe UI", "Helvetica Neue", "Arial", "Liberation Sans", "DejaVu Sans"]
    };
    alternatives.iter().find(|a| has(fs, a)).map(|a| Rc::from(*a))
}

/// Stands for an equation while a line is laid out.
const WORD: char = '\u{FFFC}';

pub struct Layouter<'a> {
    /// The equations in the text being laid out.
    words: Vec<Rc<Drawing>>,
    pub fs: &'a mut FontSystem,
    font_cache: std::collections::HashMap<Rc<str>, Option<Rc<str>>>,
}

impl<'a> Layouter<'a> {
    pub fn new(fs: &'a mut FontSystem) -> Layouter<'a> {
        Layouter { fs, words: vec![], font_cache: Default::default() }
    }

    fn resolve_font(&mut self, st: &mut CharStyle) {
        let Some(name) = st.font.clone() else { return };
        if !self.font_cache.contains_key(&name) {
            let s = substitute(self.fs, &name);
            self.font_cache.insert(name.clone(), s);
        }
        st.font = self.font_cache[&name].clone();
    }

    /// Lays out styled text in `width`; returns the lines (relative to 0,0)
    /// with decorations, and the total height.
    pub fn text(&mut self, spans: &[(String, CharStyle)], width: f32, align: Align, line: LineHeight, wrap: bool) -> (Vec<(f32, Vec<Item>)>, f32) {
        let spans: Vec<(String, CharStyle)> = spans
            .iter()
            .filter(|(t, _)| !t.is_empty())
            .map(|(t, s)| {
                let mut s = s.clone();
                self.resolve_font(&mut s);
                (if s.caps { t.to_uppercase() } else { t.clone() }, s)
            })
            .collect();
        let base = spans.first().map(|s| s.1.clone()).unwrap_or_default();
        let lh = base.size.max(1.0) * 1.2;
        let mut buf = Buffer::new_empty(Metrics::new(base.size.max(1.0), lh));
        buf.set_wrap(if wrap { Wrap::WordOrGlyph } else { Wrap::None });
        buf.set_size(Some(width.max(1.0)), None);
        let ct = match align {
            Align::Left => None,
            Align::Center => Some(CtAlign::Center),
            Align::Right => Some(CtAlign::Right),
            Align::Justify => Some(CtAlign::Justified),
        };
        let default = attrs(&base, line);
        // Equations take the room of one character, stretched to their width.
        let words = std::mem::take(&mut self.words);
        let mut stretch = vec![0.0f32; words.len()];
        let word_of: Vec<Option<usize>> = {
            let mut n = 0;
            spans.iter().map(|(t, _)| (t.starts_with(WORD) && n < words.len()).then(|| { n += 1; n - 1 })).collect()
        };
        for pass in 0..2 {
            let rich = spans.iter().enumerate().map(|(i, (t, s))| {
                let a = attrs(s, line).metadata(i);
                let Some(k) = word_of[i] else { return (t.as_str(), a) };
                let (size, d) = (s.size.max(1.0), &words[k]);
                let lh = (2.0 * d.up - 0.7 * size).max(2.0 * d.down + 0.7 * size).max(size * 1.2);
                (t.as_str(), a.metrics(Metrics::new(size, lh)).letter_spacing(stretch[k]))
            });
            buf.set_rich_text(rich, &default, Shaping::Advanced, ct);
            buf.shape_until_scroll(self.fs, false);
            if words.is_empty() || pass == 1 {
                break;
            }
            for g in buf.layout_runs().flat_map(|r| r.glyphs.iter()) {
                if let Some(k) = word_of.get(g.metadata).copied().flatten() {
                    stretch[k] = (words[k].w - g.w) / spans[g.metadata].1.size.max(1.0);
                }
            }
        }
        let mut out = Vec::new();
        let mut total = 0.0f32;
        for run in buf.layout_runs() {
            let mut items = Vec::new();
            let mut glyphs = Vec::with_capacity(run.glyphs.len());
            let mut styles: Vec<GlyphStyle> = Vec::new();
            let height = run.line_height;
            // The shaper centres the baseline itself.
            let baseline = run.line_y - run.line_top;
            // Runs of the same style share highlight and underline bars.
            let mut i = 0;
            while i < run.glyphs.len() {
                let meta = run.glyphs[i].metadata;
                let mut j = i;
                while j < run.glyphs.len() && run.glyphs[j].metadata == meta {
                    j += 1;
                }
                if let Some(k) = word_of.get(meta).copied().flatten() {
                    let (x, y) = (run.glyphs[i].x, baseline - words[k].up);
                    items.extend(words[k].items.iter().cloned().map(|mut it| {
                        it.shift(x, y);
                        it
                    }));
                } else if let Some((_, st)) = spans.get(meta) {
                    let x0 = run.glyphs[i..j].iter().map(|g| g.x).fold(f32::MAX, f32::min);
                    let x1 = run.glyphs[i..j].iter().map(|g| g.x + g.w).fold(f32::MIN, f32::max);
                    if let Some(h) = st.highlight {
                        items.push(Item::Rect { x: x0, y: baseline - st.size * 0.95, w: x1 - x0, h: st.size * 1.25, color: h });
                    }
                    if st.underline {
                        items.push(Item::Rect { x: x0, y: baseline + st.size * 0.1, w: x1 - x0, h: (st.size * 0.055).max(0.5), color: st.color });
                    }
                    if st.strike {
                        items.push(Item::Rect { x: x0, y: baseline - st.size * 0.28, w: x1 - x0, h: (st.size * 0.055).max(0.5), color: st.color });
                    }
                    let lift = match st.vert {
                        1 => -st.size * 0.33,
                        -1 => st.size * 0.12,
                        _ => 0.0,
                    };
                    for g in &run.glyphs[i..j] {
                        let gs = GlyphStyle { font: g.font_id, size: g.font_size, weight: g.font_weight.0, flags: g.cache_key_flags, dy: g.y - g.font_size * g.y_offset + lift, color: st.color };
                        // Nearly always the style of the glyph before.
                        let style = match styles.iter().rposition(|s| *s == gs) {
                            Some(i) => i,
                            None => {
                                styles.push(gs);
                                styles.len() - 1
                            }
                        };
                        glyphs.push(Glyph { id: g.glyph_id, style: style.min(u16::MAX as usize) as u16, dx: g.x + g.font_size * g.x_offset, x: g.x, w: g.w, start: g.start as u32 });
                    }
                }
                i = j;
            }
            items.push(Item::Text(Line { text: run.text.to_string(), styles, glyphs, x: 0.0, top: 0.0, height, baseline }));
            out.push((height, items));
            total += height;
        }
        // `run.text` is the whole paragraph; keep only this line's part.
        for (_, items) in &mut out {
            if let Some(Item::Text(l)) = items.last_mut() {
                let from = l.glyphs.iter().map(|g| g.start).min().unwrap_or(0) as usize;
                let last = l.glyphs.iter().map(|g| g.start).max().unwrap_or(0) as usize;
                let to = l.text[last.min(l.text.len())..].chars().next().map(|c| last + c.len_utf8()).unwrap_or(l.text.len());
                let part = if l.glyphs.is_empty() { String::new() } else { l.text.get(from..to).unwrap_or("").to_string() };
                for g in &mut l.glyphs {
                    g.start -= from as u32;
                }
                l.text = part;
            }
        }
        (out, total)
    }

    fn para(&mut self, p: &Para, width: f32, out: &mut Vec<Frag>) {
        let left = p.left.max(0.0);
        let avail = (width - left - p.right.max(0.0)).max(20.0);
        let start = out.len();
        let mut spans: Vec<(String, CharStyle)> = Vec::new();
        let mut words: Vec<Rc<Drawing>> = Vec::new();
        let mut break_next = p.page_break;
        let mut first_line = true;
        // Pictures sit on their own lines between stretches of text.
        for inl in &p.inlines {
            match inl {
                Inline::Text(t, s) => spans.push((t.clone(), s.clone())),
                Inline::Word(d, s) => {
                    words.push(d.clone());
                    spans.push((WORD.to_string(), CharStyle { underline: false, strike: false, highlight: None, vert: 0, ..s.clone() }));
                }
                Inline::Figure(d) => {
                    if spans.iter().any(|(t, _)| !t.trim().is_empty()) {
                        self.para_lines(p, &mut spans, &mut words, left, avail, width, &mut first_line, &mut break_next, out);
                    }
                    spans.clear();
                    let k = (avail / d.w.max(1.0)).min(1.0);
                    let (w, h) = (d.w * k, (d.up + d.down) * k);
                    let x = left
                        + match p.align {
                            Align::Center => (avail - w) / 2.0,
                            Align::Right => avail - w,
                            _ => 0.0,
                        };
                    let mut items = d.items.clone();
                    for i in &mut items {
                        if k < 1.0 {
                            i.scale(k);
                        }
                        i.shift(x, 0.0);
                    }
                    out.push(Frag { h, items, keep_next: false, gap: 0.0, break_before: std::mem::take(&mut break_next) });
                    first_line = false;
                }
                Inline::PageBreak => {
                    self.para_lines(p, &mut spans, &mut words, left, avail, width, &mut first_line, &mut break_next, out);
                    break_next = true;
                }
                Inline::Image(img, w, h) => {
                    if spans.iter().any(|(t, _)| !t.trim().is_empty()) {
                        self.para_lines(p, &mut spans, &mut words, left, avail, width, &mut first_line, &mut break_next, out);
                    }
                    spans.clear();
                    let k = (avail / w).min(1.0);
                    let (w, h) = (w * k, h * k);
                    let x = left
                        + match p.align {
                            Align::Center => (avail - w) / 2.0,
                            Align::Right => avail - w,
                            _ => 0.0,
                        };
                    // Pictures next to each other share a line if they fit.
                    if let Some(prev) = out.get_mut(start..).and_then(|s| s.last_mut()) {
                        if let (Some(Item::Image { x: px, w: pw, .. }), false) = (prev.items.last(), break_next) {
                            let nx = px + pw + 4.0;
                            if p.align == Align::Left && nx + w <= left + avail {
                                prev.items.push(Item::Image { x: nx, y: 0.0, w, h, img: img.clone(), rotate: 0.0 });
                                prev.h = prev.h.max(h);
                                continue;
                            }
                        }
                    }
                    out.push(Frag { h, items: vec![Item::Image { x, y: 0.0, w, h, img: img.clone(), rotate: 0.0 }], keep_next: false, gap: 0.0, break_before: std::mem::take(&mut break_next) });
                    first_line = false;
                }
            }
        }
        if !spans.is_empty() || out.len() == start {
            self.para_lines(p, &mut spans, &mut words, left, avail, width, &mut first_line, &mut break_next, out);
        } else if break_next {
            out.push(Frag { h: 0.0, items: vec![], keep_next: false, gap: 0.0, break_before: true });
        }
        let n = out.len();
        if n > start {
            out[start].gap += p.before;
            if p.keep_next {
                out[start..].iter_mut().for_each(|f| f.keep_next = true);
            }
            for f in &mut out[start..] {
                if let Some(c) = p.shade {
                    f.items.insert(0, Item::Rect { x: left - 4.0, y: -0.3, w: avail + 8.0, h: f.h + 0.6, color: c });
                }
                if let Some(c) = p.bar {
                    f.items.insert(0, Item::Rect { x: left - 10.0, y: -0.3, w: 2.5, h: f.h + 0.6, color: c });
                }
            }
            let last = &mut out[n - 1];
            if let Some(c) = p.rule_below {
                last.items.push(Item::Rect { x: left, y: last.h + 1.0, w: avail, h: 0.75, color: c });
                last.h += 3.0;
            }
            last.h += p.after;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn para_lines(&mut self, p: &Para, spans: &mut Vec<(String, CharStyle)>, words: &mut Vec<Rc<Drawing>>, left: f32, avail: f32, width: f32, first_line: &mut bool, break_next: &mut bool, out: &mut Vec<Frag>) {
        let mut spans = std::mem::take(spans);
        if spans.is_empty() {
            // An empty paragraph still takes a line.
            spans.push((" ".into(), p.inlines.iter().find_map(|i| if let Inline::Text(_, s) = i { Some(s.clone()) } else { None }).unwrap_or_default()));
        }
        // "Heading ........ 12": text up to the tab, then the page number.
        let mut tail: Option<Vec<(String, CharStyle)>> = None;
        if let Some((_, _)) = p.right_tab {
            let tabs: usize = spans.iter().map(|(t, _)| t.matches('\t').count()).sum();
            if tabs >= 1 {
                // Split at the last tab.
                let (mut head, mut rest) = (Vec::new(), Vec::new());
                let mut seen = 0;
                for (t, s) in &spans {
                    if seen == tabs {
                        rest.push((t.clone(), s.clone()));
                        continue;
                    }
                    let here = t.matches('\t').count();
                    if seen + here == tabs {
                        let i = t.rfind('\t').unwrap_or(0);
                        head.push((t[..i].to_string(), s.clone()));
                        rest.push((t[i + 1..].to_string(), s.clone()));
                        seen = tabs;
                    } else {
                        seen += here;
                        head.push((t.clone(), s.clone()));
                    }
                }
                spans = head;
                tail = Some(rest);
            }
        }
        if *first_line && p.first > 0.5 && p.marker.is_none() {
            // A space stretched to the width of the indent.
            let size = spans[0].1.size.max(1.0);
            let n = ((p.first / (size * 0.25)).round() as usize).clamp(1, 200);
            let st = CharStyle { underline: false, strike: false, highlight: None, ..spans[0].1.clone() };
            spans.insert(0, ("\u{00A0}".repeat(n), st));
        }
        let hang = if p.marker.is_none() && p.first < -0.5 { -p.first } else { 0.0 };
        self.words = std::mem::take(words);
        let (lines, _) = self.text(&spans, avail, p.align, p.line, true);
        for (h, mut items) in lines {
            let dx = if *first_line && hang > 0.0 { left - hang } else { left };
            items.iter_mut().for_each(|it| it.shift(dx, 0.0));
            if *first_line {
                if let Some((m, st)) = &p.marker {
                    let baseline = items.iter().find_map(|it| if let Item::Text(l) = it { Some(l.baseline) } else { None }).unwrap_or(h * 0.8);
                    let (ml, _) = self.text(&[(m.clone(), st.clone())], 200.0, Align::Left, p.line, false);
                    if let Some((_, mut mi)) = ml.into_iter().next() {
                        let own = mi.iter().find_map(|it| if let Item::Text(l) = it { Some(l.baseline) } else { None }).unwrap_or(baseline);
                        let mx = (left + p.first.min(0.0)).max(0.0);
                        mi.iter_mut().for_each(|it| it.shift(if p.first < 0.0 { mx } else { (left - 14.0).max(0.0) }, baseline - own));
                        items.extend(mi);
                    }
                }
            }
            *first_line = false;
            out.push(Frag { h, items, keep_next: false, gap: 0.0, break_before: std::mem::take(break_next) });
        }
        if let (Some(rest), Some((at, dots)), Some(last)) = (tail, p.right_tab, out.last_mut()) {
            let at = at.min(width).max(left + 20.0);
            let (tl, _) = self.text(&rest, at - left, Align::Right, p.line, false);
            let end = last.items.iter().filter_map(|it| if let Item::Text(l) = it { l.glyphs.iter().map(|g| l.x + g.x + g.w).reduce(f32::max) } else { None }).fold(left, f32::max);
            let base = last.items.iter().find_map(|it| if let Item::Text(l) = it { Some(l.baseline) } else { None }).unwrap_or(last.h * 0.8);
            if let Some((_, mut items)) = tl.into_iter().next() {
                items.iter_mut().for_each(|it| it.shift(left, 0.0));
                let begin = items.iter().filter_map(|it| if let Item::Text(l) = it { l.glyphs.iter().map(|g| l.x + g.x).reduce(f32::min) } else { None }).fold(at, f32::min);
                if dots && begin - end > 10.0 {
                    let color = rest.first().map(|r| r.1.color).unwrap_or(0);
                    last.items.push(Item::Line { x0: end + 4.0, y0: base - 0.5, x1: begin - 4.0, y1: base - 0.5, color, width: 0.8, dash: 2 });
                }
                last.items.extend(items);
            }
        }
    }

    fn table(&mut self, t: &Table, width: f32, out: &mut Vec<Frag>) {
        let n = t.rows.iter().map(|r| r.cells.iter().map(|c| c.span.max(1)).sum::<usize>()).max().unwrap_or(0).max(1);
        let mut cols = t.cols.clone();
        cols.truncate(n);
        let known: f32 = cols.iter().sum();
        while cols.len() < n {
            let rest = ((width - known) / (n - t.cols.len().min(n)) as f32).max(40.0);
            cols.push(rest);
        }
        let total: f32 = cols.iter().sum();
        if total <= 1.0 {
            cols = vec![width / n as f32; n];
        } else if total > width * 1.02 {
            let k = width / total;
            cols.iter_mut().for_each(|c| *c *= k);
        }
        let total: f32 = cols.iter().sum();
        let x0 = match t.align {
            Align::Center => (width - total) / 2.0,
            Align::Right => width - total,
            _ => t.indent.min(width - total).max(0.0),
        };
        let (px, py) = t.padding;
        for (ri, row) in t.rows.iter().enumerate() {
            let mut cells = Vec::new();
            let mut height = row.min_height;
            let mut c = 0;
            for cell in &row.cells {
                let span = cell.span.max(1).min(n - c.min(n - 1));
                let x: f32 = cols[..c].iter().sum();
                let w: f32 = cols[c..(c + span).min(n)].iter().sum();
                let mut frags = Vec::new();
                if !cell.merged && cell.turn != 0.0 {
                    // Text running up or down: laid out along the cell's height.
                    self.blocks(&cell.blocks, 4000.0, &mut frags);
                    let natural = frags.iter().flat_map(|f| &f.items).map(|i| if let Item::Text(l) = i { l.glyphs.iter().map(|g| g.w).sum() } else { 0.0 }).fold(0.0, f32::max) + 2.0;
                    let long = if row.min_height > 20.0 { row.min_height - 2.0 * py } else { natural.min(260.0) };
                    frags.clear();
                    self.blocks(&cell.blocks, long, &mut frags);
                    let mut y = 0.0;
                    let mut items = Vec::new();
                    for f in frags.drain(..) {
                        y += f.gap;
                        for mut i in f.items {
                            i.shift(0.0, y);
                            items.push(i);
                        }
                        y += f.h;
                    }
                    let room = w - 2.0 * px;
                    // Centred across the cell; the middle stays where it is when turned.
                    let (cx, cy) = (room / 2.0, long / 2.0);
                    items.iter_mut().for_each(|i| i.shift(cx - long / 2.0, cy - y / 2.0));
                    frags.push(Frag { h: long, items: vec![Item::Turned { items, angle: cell.turn, cx, cy }], keep_next: false, gap: 0.0, break_before: false });
                } else if !cell.merged {
                    self.blocks(&cell.blocks, (w - 2.0 * px).max(8.0), &mut frags);
                }
                let h: f32 = frags.iter().map(|f| f.h + f.gap).sum::<f32>() + 2.0 * py;
                // Tall merged cells spread over the rows below.
                let spans_down = t.rows.get(ri + 1).is_some_and(|r| merged_at(r, c));
                if !spans_down || h < 40.0 {
                    height = height.max(h);
                }
                cells.push((cell, x, w, frags, h));
                c += span;
                if c >= n {
                    break;
                }
            }
            let height = height.max(8.0);
            let mut items = Vec::new();
            for (cell, x, w, ..) in &cells {
                if let Some(s) = cell.shade {
                    items.push(Item::Rect { x: x0 + x, y: 0.0, w: *w, h: height + 0.3, color: s });
                }
            }
            for (cell, x, w, frags, h) in cells {
                let mut y = py
                    + match cell.valign {
                        1 => ((height - h) / 2.0).max(0.0),
                        2 => (height - h).max(0.0),
                        _ => 0.0,
                    };
                for f in frags {
                    y += f.gap;
                    for mut it in f.items {
                        it.shift(x0 + x + px, y);
                        items.push(it);
                    }
                    y += f.h;
                }
                let (l, r, tp, b) = (x0 + x, x0 + x + w, 0.0, height);
                let [bt, br, bb, bl] = cell.borders;
                let sides = [(if cell.merged { None } else { bt }, l, tp, r, tp), (br, r, tp, r, b), (bb, l, b, r, b), (bl, l, tp, l, b)];
                for (side, xa, ya, xb, yb) in sides {
                    if let Some((color, width)) = side {
                        items.push(Item::Line { x0: xa, y0: ya, x1: xb, y1: yb, color, width, dash: 0 });
                    }
                }
            }
            out.push(Frag { h: height, items, keep_next: false, gap: 0.0, break_before: false });
        }
    }

    pub fn blocks(&mut self, blocks: &[Block], width: f32, out: &mut Vec<Frag>) {
        for b in blocks {
            match b {
                Block::Para(p) => self.para(p, width, out),
                Block::Table(t) => self.table(t, width, out),
                Block::PageBreak => out.push(Frag { h: 0.0, items: vec![], keep_next: false, gap: 0.0, break_before: true }),
                Block::Section(_) => {}
            }
        }
    }
}

fn merged_at(row: &Row, col: usize) -> bool {
    let mut c = 0;
    for cell in &row.cells {
        if c == col {
            return cell.merged;
        }
        c += cell.span.max(1);
    }
    false
}

fn replace_fields(blocks: &[Block], page: usize, pages: usize) -> Vec<Block> {
    let mut v = blocks.to_vec();
    fn fix(blocks: &mut [Block], page: usize, pages: usize) {
        for b in blocks {
            match b {
                Block::Para(p) => {
                    for i in &mut p.inlines {
                        if let Inline::Text(t, _) = i {
                            if t.contains([PAGE_FIELD, PAGES_FIELD]) {
                                *t = t.replace(PAGE_FIELD, &page.to_string()).replace(PAGES_FIELD, &pages.to_string());
                            }
                        }
                    }
                }
                Block::Table(t) => t.rows.iter_mut().flat_map(|r| r.cells.iter_mut()).for_each(|c| fix(&mut c.blocks, page, pages)),
                Block::PageBreak | Block::Section(_) => {}
            }
        }
    }
    fix(&mut v, page, pages);
    v
}

fn furniture(lay: &mut Layouter, blocks: &[Block], width: f32, page: usize, pages: usize) -> (Vec<Item>, f32) {
    let mut frags = Vec::new();
    lay.blocks(&replace_fields(blocks, page, pages), width, &mut frags);
    let mut y = 0.0;
    let mut items = Vec::new();
    for f in frags {
        y += f.gap;
        for mut it in f.items {
            it.shift(0.0, y);
            items.push(it);
        }
        y += f.h;
    }
    (items, y)
}

/// Lays the document out into pages. The flag tells whether it was cut off
/// at [`MAX_PAGES`].
pub fn paginate(fs: &mut FontSystem, doc: &FlowDoc) -> (Vec<Page>, bool) {
    let mut lay = Layouter::new(fs);
    let mut truncated = false;
    let mut parts: Vec<(&FlowDoc, Vec<Vec<Item>>)> = Vec::new();
    let mut count = 0;
    for part in std::iter::once(doc).chain(&doc.sections) {
        if truncated || count >= MAX_PAGES {
            truncated = true;
            break;
        }
        let (pages, cut) = body(&mut lay, part, MAX_PAGES - count);
        count += pages.len();
        truncated |= cut;
        parts.push((part, pages));
    }
    let mut result = Vec::with_capacity(count);
    let mut number = 0;
    for (part, pages) in parts {
        let s = &part.setup;
        let width = (s.width - s.margins[1] - s.margins[3]).max(60.0);
        if let Some(n) = part.first_number {
            number = n.saturating_sub(1);
        }
        for (i, mut items) in pages.into_iter().enumerate() {
            number += 1;
            if !(part.title_page && i == 0) {
                if !part.header.is_empty() {
                    let (mut h, _) = furniture(&mut lay, &part.header, width, number, count);
                    h.iter_mut().for_each(|it| it.shift(s.margins[3], s.header_at));
                    items.extend(h);
                }
                if !part.footer.is_empty() {
                    let (mut f, fh) = furniture(&mut lay, &part.footer, width, number, count);
                    f.iter_mut().for_each(|it| it.shift(s.margins[3], s.height - s.footer_at - fh));
                    items.extend(f);
                }
            }
            result.push(Page { width: s.width, height: s.height, background: Fill::Solid(0xFFFFFF, 1.0), items });
        }
    }
    (result, truncated)
}

/// The pages of one section, without headers and footers.
fn body(lay: &mut Layouter, doc: &FlowDoc, max_pages: usize) -> (Vec<Vec<Item>>, bool) {
    let s = &doc.setup;
    let [mt, mr, mb, ml] = s.margins;
    let width = (s.width - ml - mr).max(60.0);
    // A tall header or footer pushes the body.
    let (head_h, foot_h) = (if doc.header.is_empty() { 0.0 } else { furniture(lay, &doc.header, width, 1, 1).1 }, if doc.footer.is_empty() { 0.0 } else { furniture(lay, &doc.footer, width, 1, 1).1 });
    let top = mt.max(s.header_at + head_h + if head_h > 0.0 { 6.0 } else { 0.0 });
    let bottom = s.height - mb.max(s.footer_at + foot_h + if foot_h > 0.0 { 6.0 } else { 0.0 });
    let room = (bottom - top).max(60.0);

    let mut pages: Vec<Vec<Item>> = vec![Vec::new()];
    let mut y = 0.0f32;
    let mut truncated = false;
    // Blocks are laid out in batches so huge documents stop early.
    let mut frags: Vec<Frag> = Vec::new();
    'doc: for chunk in doc.blocks.chunks(200) {
        lay.blocks(chunk, width, &mut frags);
        let n = frags.len();
        let batch: Vec<Frag> = std::mem::take(&mut frags);
        let heights: Vec<(f32, bool)> = batch.iter().map(|f| (f.h + f.gap, f.keep_next)).collect();
        for (i, f) in batch.into_iter().enumerate() {
            let mut need = f.h.min(room);
            // Headings stay with the text that follows them.
            if f.keep_next {
                let mut j = i + 1;
                while j < n && j < i + 6 {
                    need += heights[j].0;
                    if !heights[j].1 {
                        break;
                    }
                    j += 1;
                }
            }
            let empty = pages.last().is_some_and(|p| p.is_empty());
            let gap = if empty && y == 0.0 { f.gap.min(12.0) } else { f.gap };
            if (f.break_before && !empty) || (!empty && y + gap + need.min(room) > room + 0.5) {
                if pages.len() >= max_pages {
                    truncated = true;
                    break 'doc;
                }
                pages.push(Vec::new());
                y = 0.0;
            } else {
                y += gap;
            }
            // A row or picture taller than a page is split across pages.
            if f.h > room * 1.05 {
                let mut offset = y;
                let mut rest = f.items;
                let mut h = f.h;
                while h > 0.0 && pages.len() < max_pages {
                    let space = room - offset;
                    let (mut now, mut later) = (Vec::new(), Vec::new());
                    for it in rest {
                        split_item(it, space, &mut now, &mut later);
                    }
                    now.iter_mut().for_each(|it| it.shift(ml, top + offset));
                    pages.last_mut().unwrap().extend(now);
                    h -= space;
                    rest = later;
                    if h > 0.0 {
                        pages.push(Vec::new());
                        offset = 0.0;
                    }
                }
                y = (h + room).clamp(0.0, room);
                continue;
            }
            let page = pages.last_mut().unwrap();
            for mut it in f.items {
                it.shift(ml, top + y);
                page.push(it);
            }
            y += f.h;
        }
    }
    (pages, truncated)
}

/// Puts an item of an over-tall row on this page or the next.
fn split_item(it: Item, space: f32, now: &mut Vec<Item>, later: &mut Vec<Item>) {
    let push_later = |mut it: Item, later: &mut Vec<Item>| {
        it.shift(0.0, -space);
        later.push(it);
    };
    match it {
        Item::Text(ref l) if l.top + l.height > space => push_later(it, later),
        Item::Image { y, h, .. } if y + h > space && y > 0.0 => push_later(it, later),
        Item::Rect { x, y, w, h, color } if y + h > space => {
            if y < space {
                now.push(Item::Rect { x, y, w, h: space - y, color });
                later.push(Item::Rect { x, y: 0.0, w, h: y + h - space, color });
            } else {
                push_later(it, later);
            }
        }
        Item::Line { x0, y0, x1, y1, color, width, dash } if y0.max(y1) > space => {
            if y0.min(y1) < space {
                now.push(Item::Line { x0, y0: y0.min(space), x1, y1: y1.min(space), color, width, dash });
                later.push(Item::Line { x0, y0: (y0 - space).max(0.0), x1, y1: (y1 - space).max(0.0), color, width, dash });
            } else {
                push_later(it, later);
            }
        }
        Item::Turned { cy, .. } if cy > space => push_later(it, later),
        Item::Shape { .. } | Item::Text(_) | Item::Image { .. } | Item::Rect { .. } | Item::Line { .. } | Item::Turned { .. } => now.push(it),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::scene;

    fn texts(p: &Page) -> Vec<String> {
        p.items.iter().filter_map(|i| if let Item::Text(l) = i { Some(l.text.trim_end().to_string()) } else { None }).collect()
    }

    #[test]
    fn breaks_lines_and_pages() {
        let para = Para { after: 6.0, ..Para::text(&"The quick brown fox jumps over the lazy dog. ".repeat(6), CharStyle::default()) };
        let doc = FlowDoc { blocks: vec![Block::Para(para); 60], footer: vec![Block::Para(Para::text(&format!("Page {PAGE_FIELD} of {PAGES_FIELD}"), CharStyle::default()))], ..Default::default() };
        let mut fs = scene::fonts();
        let (pages, cut) = paginate(&mut fs, &doc);
        assert!(!cut);
        assert!(pages.len() >= 4, "{}", pages.len());
        assert!(texts(&pages[1]).contains(&format!("Page 2 of {}", pages.len())));
        // Nothing hangs below the bottom margin except the footer.
        for p in &pages {
            for i in &p.items {
                if let Item::Text(l) = i {
                    assert!(l.top + l.height <= p.height + 0.5 && l.x >= 0.0);
                }
            }
        }
        // Wrapped lines carry only their own text.
        let line = texts(&pages[0]).into_iter().next().unwrap();
        assert!(line.len() < 120 && line.starts_with("The quick"), "{line}");
    }

    #[test]
    fn explicit_page_breaks_and_tables() {
        let cell = |t: &str| Cell { blocks: vec![Block::Para(Para::text(t, CharStyle::default()))], borders: [Some((0, 0.5)); 4], span: 1, ..Default::default() };
        let table = Table { cols: vec![100.0, 200.0], rows: vec![Row { cells: vec![cell("left"), cell("right")], min_height: 0.0 }], padding: (5.0, 2.0), ..Default::default() };
        let doc = FlowDoc { blocks: vec![Block::Para(Para::text("one", CharStyle::default())), Block::PageBreak, Block::Table(table)], ..Default::default() };
        let mut fs = scene::fonts();
        let (pages, _) = paginate(&mut fs, &doc);
        assert_eq!(pages.len(), 2);
        assert_eq!(texts(&pages[0]), vec!["one"]);
        assert_eq!(texts(&pages[1]), vec!["left", "right"]);
        let xs: Vec<f32> = pages[1].items.iter().filter_map(|i| if let Item::Text(l) = i { Some(l.x) } else { None }).collect();
        assert!((xs[1] - xs[0] - 100.0).abs() < 1.0, "{xs:?}");
    }

    #[test]
    fn contents_lines_align_page_numbers_right() {
        let mut p = Para::text("Introduction\t12", CharStyle::default());
        p.right_tab = Some((400.0, true));
        let doc = FlowDoc { blocks: vec![Block::Para(p)], ..Default::default() };
        let mut fs = scene::fonts();
        let (pages, _) = paginate(&mut fs, &doc);
        assert_eq!(texts(&pages[0]), vec!["Introduction", "12"]);
        assert!(pages[0].items.iter().any(|i| matches!(i, Item::Line { dash: 2, .. })));
    }
}
