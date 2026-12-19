//! Other documents shown as pages: OpenDocument text and slides, RTF,
//! e-books and web pages, Markdown, and font samples.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use cosmic_text::FontSystem;
use roxmltree::{Document, Node};

use super::flow::*;
use super::ooxml::{blend, number_text, Package, Xml};
use super::scene::{decode_picture, Border, Fill, Item, Page, Rgb};

const MONO: &str = "monospace";

fn body_style() -> CharStyle {
    CharStyle { size: 11.0, font: Some("Calibri".into()), color: 0x1F1F1F, ..Default::default() }
}

/// "2.5cm", "12pt", "1in" → points.
fn length(v: &str) -> Option<f32> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_alphabetic() || c == '%')?;
    let n: f32 = v[..split].parse().ok()?;
    Some(match &v[split..] {
        "cm" => n * 28.3465,
        "mm" => n * 2.83465,
        "in" => n * 72.0,
        "pt" => n,
        "pc" => n * 12.0,
        "px" => n * 0.75,
        _ => return None,
    })
}

fn css_colour(v: &str) -> Option<Rgb> {
    let h = v.trim().strip_prefix('#')?;
    match h.len() {
        6 => u32::from_str_radix(h, 16).ok(),
        3 => u32::from_str_radix(h, 16).ok().map(|v| ((v >> 8 & 15) * 17) << 16 | ((v >> 4 & 15) * 17) << 8 | (v & 15) * 17),
        _ => None,
    }
}

// ---- OpenDocument -----------------------------------------------------------

#[derive(Clone, Default)]
struct OdStyle {
    parent: Option<String>,
    text: Vec<(String, String)>,
    para: Vec<(String, String)>,
    cell: Vec<(String, String)>,
    graphic: Vec<(String, String)>,
    column_width: Option<f32>,
}

struct Od<'p> {
    pkg: &'p Package,
    styles: HashMap<String, OdStyle>,
    defaults: OdStyle,
    /// List style → level → (format or "", bullet)
    lists: HashMap<String, Vec<(String, String)>>,
}

fn props(n: Option<Node>) -> Vec<(String, String)> {
    n.map(|n| n.attributes().map(|a| (a.name().to_string(), a.value().to_string())).collect()).unwrap_or_default()
}

impl Od<'_> {
    fn load(&mut self, root: Node) {
        for s in root.descendants().filter(|n| n.is_element()) {
            match s.tag_name().name() {
                "style" | "default-style" => {
                    let st = OdStyle {
                        parent: s.att("parent-style-name").map(str::to_string),
                        text: props(s.child("text-properties")),
                        para: props(s.child("paragraph-properties")),
                        cell: props(s.child("table-cell-properties")),
                        graphic: props(s.child("graphic-properties")),
                        column_width: s.child("table-column-properties").and_then(|c| c.att("column-width")).and_then(length),
                    };
                    if s.tag_name().name() == "default-style" {
                        if s.att("family") == Some("paragraph") {
                            self.defaults = st;
                        }
                    } else if let Some(n) = s.att("name") {
                        self.styles.insert(n.to_string(), st);
                    }
                }
                "list-style" => {
                    if let Some(n) = s.att("name") {
                        let levels = s
                            .children()
                            .filter(|l| l.is_element())
                            .map(|l| if l.tag_name().name() == "list-level-style-bullet" { (String::new(), super::ooxml::bullet_char(l.att("bullet-char").unwrap_or("•"))) } else { (l.att("num-format").unwrap_or("1").to_string(), l.att("num-suffix").unwrap_or(".").to_string()) })
                            .collect();
                        self.lists.insert(n.to_string(), levels);
                    }
                }
                _ => {}
            }
        }
    }

    fn chain(&self, name: Option<&str>) -> Vec<&OdStyle> {
        let mut v = vec![];
        let mut cur = name;
        while let Some(s) = cur.and_then(|n| self.styles.get(n)) {
            if v.len() > 10 {
                break;
            }
            v.push(s);
            cur = s.parent.as_deref();
        }
        v.push(&self.defaults);
        v.reverse();
        v
    }

    fn text_style(&self, name: Option<&str>, mut st: CharStyle) -> CharStyle {
        for s in self.chain(name) {
            st = self.apply_text(&s.text, st);
        }
        st
    }

    fn apply_text(&self, props: &[(String, String)], mut st: CharStyle) -> CharStyle {
        for (k, v) in props {
            match k.as_str() {
                "font-size" => {
                    if let Some(p) = v.strip_suffix('%').and_then(|p| p.parse::<f32>().ok()) {
                        st.size *= p / 100.0;
                    } else if let Some(p) = length(v) {
                        st.size = p;
                    }
                }
                "font-weight" => st.bold = v == "bold" || v.parse::<u32>().is_ok_and(|w| w >= 600),
                "font-style" => st.italic = v == "italic" || v == "oblique",
                "text-underline-style" => st.underline = v != "none",
                "text-line-through-style" => st.strike = v != "none",
                "font-name" | "font-family" => st.font = Some(Rc::from(v.trim_matches('\'').trim_end_matches(|c: char| c.is_ascii_digit()).trim())),
                "color" => st.color = css_colour(v).unwrap_or(st.color),
                "background-color" => st.highlight = css_colour(v),
                "text-position" => st.vert = if v.starts_with("super") { 1 } else if v.starts_with("sub") { -1 } else { 0 },
                _ => {}
            }
        }
        st
    }

    fn para_style(&self, name: Option<&str>) -> Para {
        let mut p = Para::default();
        for s in self.chain(name) {
            for (k, v) in &s.para {
                match k.as_str() {
                    "text-align" => {
                        p.align = match v.as_str() {
                            "center" => Align::Center,
                            "end" | "right" => Align::Right,
                            "justify" => Align::Justify,
                            _ => Align::Left,
                        }
                    }
                    "margin-left" => p.left = length(v).unwrap_or(0.0),
                    "margin-right" => p.right = length(v).unwrap_or(0.0),
                    "margin-top" => p.before = length(v).unwrap_or(0.0),
                    "margin-bottom" => p.after = length(v).unwrap_or(0.0),
                    "text-indent" => p.first = length(v).unwrap_or(0.0),
                    "line-height" => {
                        p.line = v.strip_suffix('%').and_then(|x| x.parse::<f32>().ok()).map(|x| LineHeight::Multiple(x / 100.0)).or_else(|| length(v).map(LineHeight::Exact)).unwrap_or(LineHeight::Multiple(1.0))
                    }
                    "break-before" => p.page_break = v == "page",
                    "keep-with-next" => p.keep_next = v == "always",
                    "background-color" => p.shade = css_colour(v),
                    _ => {}
                }
            }
        }
        p
    }

    fn inlines(&self, n: Node, st: &CharStyle, out: &mut Vec<Inline>, boxes: &mut Vec<Block>) {
        for c in n.children() {
            if c.is_text() {
                // Runs of white space count as one space.
                let t = c.text().unwrap_or("");
                let mut s = String::new();
                for ch in t.chars() {
                    if ch.is_whitespace() {
                        if !s.ends_with(' ') {
                            s.push(' ');
                        }
                    } else {
                        s.push(ch);
                    }
                }
                out.push(Inline::Text(s, st.clone()));
                continue;
            }
            match c.tag_name().name() {
                "span" => self.inlines(c, &self.span_style(c.att("style-name"), st), out, boxes),
                "a" => self.inlines(c, &CharStyle { underline: true, color: 0x0563C1, ..st.clone() }, out, boxes),
                "s" => out.push(Inline::Text(" ".repeat(c.num("c").unwrap_or(1.0).clamp(1.0, 200.0) as usize), st.clone())),
                "tab" => out.push(Inline::Text("\t".into(), st.clone())),
                "line-break" => out.push(Inline::Text("\n".into(), st.clone())),
                "page-number" => out.push(Inline::Text(PAGE_FIELD.to_string(), st.clone())),
                "page-count" => out.push(Inline::Text(PAGES_FIELD.to_string(), st.clone())),
                "note" | "annotation" | "annotation-end" | "bookmark" | "bookmark-start" | "bookmark-end" | "soft-page-break" => {}
                "frame" => {
                    if let Some(img) = c.child("image").and_then(|i| i.att("href")).and_then(|h| self.pkg.picture(h.trim_start_matches("./"), [0.0; 4])) {
                        let w = c.att("width").and_then(length).unwrap_or(img.pix.width() as f32 * 0.75);
                        let h = c.att("height").and_then(length).unwrap_or(img.pix.height() as f32 * 0.75);
                        out.push(Inline::Image(img, w, h));
                    } else if let Some(t) = c.child("text-box") {
                        self.blocks(t, 0, None, &mut [0; 10], boxes);
                    }
                }
                _ => self.inlines(c, st, out, boxes),
            }
        }
    }

    /// A span only changes what its own style sets.
    fn span_style(&self, name: Option<&str>, base: &CharStyle) -> CharStyle {
        let mut st = base.clone();
        let mut chain = vec![];
        let mut cur = name;
        while let Some(s) = cur.and_then(|n| self.styles.get(n)) {
            if chain.len() > 10 {
                break;
            }
            chain.push(s);
            cur = s.parent.as_deref();
        }
        for s in chain.into_iter().rev() {
            st = self.apply_text(&s.text, st);
        }
        st
    }

    fn blocks(&self, n: Node, depth: usize, list: Option<&str>, counters: &mut [i32; 10], out: &mut Vec<Block>) {
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "p" | "h" => {
                    let name = c.att("style-name");
                    let mut p = self.para_style(name);
                    let mut st = self.text_style(name, CharStyle { size: 12.0, font: Some("Times New Roman".into()), ..Default::default() });
                    if c.tag_name().name() == "h" {
                        p.keep_next = true;
                        if !self.chain(name).iter().any(|s| s.text.iter().any(|(k, _)| k == "font-weight")) {
                            st.bold = true;
                        }
                    }
                    let mut boxes = vec![];
                    self.inlines(c, &st, &mut p.inlines, &mut boxes);
                    if p.inlines.is_empty() {
                        p.inlines.push(Inline::Text(String::new(), st));
                    }
                    out.push(Block::Para(p));
                    out.append(&mut boxes);
                }
                "list" => {
                    let style = c.att("style-name").or(list);
                    if depth == 0 {
                        counters.fill(0);
                    }
                    let level = depth.min(8);
                    counters[level + 1..].fill(0);
                    for item in c.children().filter(|i| i.is_element()) {
                        let mut inner = vec![];
                        let numbered = item.tag_name().name() == "list-item";
                        counters[level] += numbered as i32;
                        let count = counters[level];
                        self.blocks(item, depth + 1, style, counters, &mut inner);
                        if let (true, Some(Block::Para(p))) = (numbered, inner.first_mut()) {
                            if p.marker.is_none() {
                                let (fmt, sym) = style.and_then(|s| self.lists.get(s)).and_then(|l| l.get(level)).cloned().unwrap_or((String::new(), "•".into()));
                                let st = p.inlines.iter().find_map(|i| if let Inline::Text(_, s) = i { Some(s.clone()) } else { None }).unwrap_or_default();
                                let kind = match fmt.as_str() {
                                    "a" => "lowerLetter",
                                    "A" => "upperLetter",
                                    "i" => "lowerRoman",
                                    "I" => "upperRoman",
                                    _ => "decimal",
                                };
                                p.marker = Some((if fmt.is_empty() { sym } else { format!("{}{sym}", number_text(count, kind)) }, CharStyle { font: None, underline: false, ..st }));
                            }
                        }
                        for b in &mut inner {
                            if let Block::Para(p) = b {
                                if p.left < 18.0 * (depth + 1) as f32 {
                                    p.left = 18.0 * (depth + 1) as f32;
                                    p.first = -18.0;
                                }
                            }
                        }
                        out.append(&mut inner);
                    }
                }
                "table" => {
                    let cols: Vec<f32> = c
                        .descendants()
                        .filter(|d| d.is_element() && d.tag_name().name() == "table-column")
                        .flat_map(|d| {
                            let w = d.att("style-name").and_then(|s| self.styles.get(s)).and_then(|s| s.column_width).unwrap_or(0.0);
                            std::iter::repeat_n(w, d.num("number-columns-repeated").unwrap_or(1.0).min(60.0) as usize)
                        })
                        .collect();
                    let mut rows = vec![];
                    for r in c.descendants().filter(|d| d.is_element() && d.tag_name().name() == "table-row").take(2000) {
                        let mut cells = vec![];
                        for tc in r.children().filter(|t| t.is_element()) {
                            if tc.tag_name().name() == "covered-table-cell" {
                                continue;
                            }
                            let mut blocks = vec![];
                            self.blocks(tc, 0, None, &mut [0; 10], &mut blocks);
                            let style = tc.att("style-name").and_then(|s| self.styles.get(s));
                            let get = |k: &str| style.and_then(|s| s.cell.iter().find(|(a, _)| a == k)).map(|(_, v)| v.as_str());
                            let side = |k: &str| {
                                let v = get(k).or(get("border"))?;
                                if v == "none" {
                                    return None;
                                }
                                let mut it = v.split_whitespace();
                                let w = it.next().and_then(length).unwrap_or(0.5);
                                Some((it.last().and_then(css_colour).unwrap_or(0), w))
                            };
                            cells.push(Cell { blocks, span: tc.num("number-columns-spanned").unwrap_or(1.0) as usize, merged: false, shade: get("background-color").and_then(css_colour), borders: [side("border-top"), side("border-right"), side("border-bottom"), side("border-left")], valign: 0, turn: 0.0 });
                        }
                        rows.push(Row { cells, min_height: 0.0 });
                    }
                    out.push(Block::Table(Table { cols, rows, padding: (4.0, 2.0), ..Default::default() }));
                }
                "sequence-decls" | "forms" | "tracked-changes" => {}
                _ => self.blocks(c, depth, list, counters, out),
            }
        }
    }
}

fn open_od(pkg: &Package) -> Result<(String, String), String> {
    let content = pkg.text("content.xml").ok_or("This document can't be read (it may be damaged or protected with a password).")?;
    Ok((content, pkg.text("styles.xml").unwrap_or_else(|| "<x/>".into())))
}

pub fn read_odt(path: &Path) -> Result<FlowDoc, String> {
    let pkg = Package::open(path)?;
    let (content, styles) = open_od(&pkg)?;
    let (cd, sd) = (Document::parse(&content).map_err(|_| "This document is damaged.")?, Document::parse(&styles).map_err(|_| "This document is damaged.")?);
    let mut od = Od { pkg: &pkg, styles: HashMap::new(), defaults: OdStyle::default(), lists: HashMap::new() };
    od.load(sd.root_element());
    od.load(cd.root_element());
    let mut doc = FlowDoc::default();
    if let Some(p) = sd.root_element().find("page-layout-properties") {
        let g = |k: &str| p.att(k).and_then(length);
        let m = g("margin").unwrap_or(56.7);
        doc.setup.width = g("page-width").unwrap_or(doc.setup.width).clamp(100.0, 3000.0);
        doc.setup.height = g("page-height").unwrap_or(doc.setup.height).clamp(100.0, 3000.0);
        doc.setup.margins = [g("margin-top").unwrap_or(m), g("margin-right").unwrap_or(m), g("margin-bottom").unwrap_or(m), g("margin-left").unwrap_or(m)];
        (doc.setup.header_at, doc.setup.footer_at) = (doc.setup.margins[0] * 0.6, doc.setup.margins[2] * 0.6);
    }
    if let Some(m) = sd.root_element().find("master-page") {
        for (name, target) in [("header", &mut doc.header), ("footer", &mut doc.footer)] {
            if let Some(h) = m.child(name) {
                od.blocks(h, 0, None, &mut [0; 10], target);
            }
        }
    }
    let body = cd.root_element().find("text").filter(|t| t.parent().is_some_and(|p| p.tag_name().name() == "body")).ok_or("This document is empty.")?;
    od.blocks(body, 0, None, &mut [0; 10], &mut doc.blocks);
    Ok(doc)
}

/// OpenDocument slides: every frame at its own position.
pub fn read_odp(path: &Path, fs: &mut FontSystem) -> Result<Vec<Page>, String> {
    let pkg = Package::open(path)?;
    let (content, styles) = open_od(&pkg)?;
    let (cd, sd) = (Document::parse(&content).map_err(|_| "This presentation is damaged.")?, Document::parse(&styles).map_err(|_| "This presentation is damaged.")?);
    let mut od = Od { pkg: &pkg, styles: HashMap::new(), defaults: OdStyle::default(), lists: HashMap::new() };
    od.load(sd.root_element());
    od.load(cd.root_element());
    let size = sd.root_element().descendants().find(|n| n.tag_name().name() == "page-layout-properties" && n.att("page-width").is_some());
    let g = |k: &str, d: f32| size.and_then(|s| s.att(k)).and_then(length).unwrap_or(d);
    let (w, h) = (g("page-width", 793.7), g("page-height", 446.5));
    let mut pages = vec![];
    for p in cd.root_element().descendants().filter(|n| n.is_element() && n.tag_name().name() == "page").take(MAX_PAGES) {
        let mut page = Page { width: w, height: h, background: Fill::Solid(0xFFFFFF, 1.0), items: vec![] };
        for f in p.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "frame" | "custom-shape" | "rect")) {
            if f.ancestors().any(|a| a.tag_name().name() == "notes") {
                continue;
            }
            let at = |k: &str| f.att(k).and_then(length);
            let (Some(x), Some(y), Some(fw), Some(fh)) = (at("x"), at("y"), at("width"), at("height")) else { continue };
            let style = f.att("style-name").and_then(|s| od.styles.get(s));
            let gp = |k: &str| style.and_then(|s| s.graphic.iter().find(|(a, _)| a == k)).map(|(_, v)| v.as_str());
            if let Some(img) = f.child("image").and_then(|i| i.att("href")).and_then(|h| pkg.picture(h, [0.0; 4])) {
                page.items.push(Item::Image { x, y, w: fw, h: fh, img, rotate: 0.0 });
                continue;
            }
            let fill = if gp("fill") == Some("solid") { gp("fill-color").and_then(css_colour) } else { None };
            let line = if gp("stroke") == Some("solid") { gp("stroke-color").and_then(css_colour) } else { None };
            if let (true, Some(path)) = (fill.is_some() || line.is_some(), super::scene::rect_path(x, y, fw, fh)) {
                page.items.push(Item::Shape { path, fill: fill.map(|c| Fill::Solid(c, 1.0)), border: line.map(|color| Border { color, width: 0.75, dash: 0 }), shadow: false });
            }
            let mut blocks = vec![];
            od.blocks(f.child("text-box").unwrap_or(f), 0, None, &mut [0; 10], &mut blocks);
            // Presentation text is larger than a text document's default.
            for b in &mut blocks {
                if let Block::Para(p) = b {
                    let title = f.att("class") == Some("title");
                    for i in &mut p.inlines {
                        if let Inline::Text(_, s) = i {
                            if (s.size - 12.0).abs() < 0.1 {
                                s.size = if title { 36.0 } else { 20.0 };
                            }
                        }
                    }
                    if title {
                        p.align = Align::Center;
                    }
                }
            }
            let mut frags = vec![];
            Layouter::new(fs).blocks(&blocks, (fw - 14.0).max(10.0), &mut frags);
            let mut top = y + 4.0;
            for fr in frags {
                top += fr.gap();
                for mut it in fr.items {
                    it.shift(x + 7.0, top);
                    page.items.push(it);
                }
                top += fr.h;
            }
        }
        pages.push(page);
    }
    if pages.is_empty() { Err("This presentation has no slides.".into()) } else { Ok(pages) }
}

// ---- RTF ---------------------------------------------------------------------

pub fn read_rtf(bytes: &[u8]) -> FlowDoc {
    #[derive(Clone)]
    struct St {
        ch: CharStyle,
        align: Align,
        left: f32,
        first: f32,
        before: f32,
        after: f32,
        skip: bool,
    }
    let s = String::from_utf8_lossy(bytes).into_owned();
    let b = s.as_bytes();
    // Colour and font tables.
    let mut colours: Vec<Rgb> = vec![];
    if let Some(i) = s.find("{\\colortbl") {
        let t = &s[i + 10..i + s[i..].find('}').unwrap_or(10).max(10)];
        for c in t.split(';') {
            let g = |k: &str| c.split('\\').find_map(|p| p.trim().strip_prefix(k)?.parse::<u32>().ok()).unwrap_or(0).min(255);
            colours.push(g("red") << 16 | g("green") << 8 | g("blue"));
        }
    }
    let mut fonts: HashMap<i32, Rc<str>> = HashMap::new();
    if let Some(i) = s.find("{\\fonttbl") {
        let (mut depth, mut end) = (0, i);
        for (k, c) in s[i..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i + k;
                        break;
                    }
                }
                _ => {}
            }
        }
        for f in s[i + 9..end.max(i + 9)].split(';') {
            let id = f.rfind("\\f").and_then(|_| f.split('\\').find_map(|p| p.strip_prefix('f')?.split(|c: char| !c.is_ascii_digit()).next()?.parse::<i32>().ok()));
            let name = f.rsplit(['\\', '}']).next().and_then(|n| n.split_once(' ')).map(|(_, n)| n.trim());
            if let (Some(id), Some(n)) = (id, name.filter(|n| !n.is_empty())) {
                fonts.insert(id, n.into());
            }
        }
    }
    let base = CharStyle { size: 12.0, font: fonts.get(&0).cloned().or(Some("Times New Roman".into())), ..Default::default() };
    let mut st = St { ch: base.clone(), align: Align::Left, left: 0.0, first: 0.0, before: 0.0, after: 0.0, skip: false };
    let mut stack: Vec<St> = vec![];
    let mut doc = FlowDoc::default();
    let mut cur: Vec<Inline> = vec![];
    let mut text = String::new();
    let mut row: Vec<Cell> = vec![];
    let mut rows: Vec<Row> = vec![];
    let mut edges: Vec<f32> = vec![];
    let mut cell_blocks: Vec<Block> = vec![];
    let mut in_table = false;
    let mut pict: Option<(Vec<u8>, f32, f32)> = None;
    macro_rules! flush {
        () => {
            if !text.is_empty() {
                cur.push(Inline::Text(std::mem::take(&mut text), st.ch.clone()));
            }
        };
    }
    macro_rules! para {
        () => {{
            flush!();
            if cur.is_empty() {
                cur.push(Inline::Text(String::new(), st.ch.clone()));
            }
            Block::Para(Para { inlines: std::mem::take(&mut cur), align: st.align, left: st.left, first: st.first, before: st.before, after: st.after, ..Default::default() })
        }};
    }
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'{' => {
                flush!();
                stack.push(st.clone());
                i += 1;
                let rest = &s[i..];
                if ["\\fonttbl", "\\colortbl", "\\stylesheet", "\\info", "\\header", "\\footer", "\\listtable", "\\listoverridetable", "\\rsidtbl", "\\generator", "\\themedata", "\\colorschememapping", "\\latentstyles", "\\datastore", "\\nonshppict", "\\xmlnstbl"].iter().any(|d| rest.starts_with(d)) || (rest.starts_with("\\*") && !rest.starts_with("\\*\\shppict")) {
                    st.skip = true;
                }
                if rest.starts_with("\\pict") && !st.skip {
                    pict = Some((vec![], 0.0, 0.0));
                }
            }
            b'}' => {
                flush!();
                if let Some((hexes, w, h)) = pict.take() {
                    let data: Vec<u8> = hexes.chunks_exact(2).filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect();
                    if let Some(img) = decode_picture(&data, [0.0; 4]) {
                        let (pw, ph) = (img.pix.width() as f32 * 0.75, img.pix.height() as f32 * 0.75);
                        cur.push(Inline::Image(img, if w > 1.0 { w } else { pw }, if h > 1.0 { h } else { ph }));
                    }
                }
                if let Some(p) = stack.pop() {
                    st = p;
                }
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&c) = b.get(i) else { break };
                if c == b'\'' {
                    if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        if !st.skip {
                            text.push(super::text::cp1252_char(v));
                        }
                    }
                    i += 3;
                    continue;
                }
                if !c.is_ascii_alphabetic() {
                    if !st.skip {
                        match c {
                            b'\\' | b'{' | b'}' => text.push(c as char),
                            b'~' => text.push('\u{A0}'),
                            b'_' => text.push('\u{2011}'),
                            b'\n' | b'\r' => {
                                let p = para!();
                                doc.blocks.push(p);
                            }
                            _ => {}
                        }
                    }
                    i += 1;
                    continue;
                }
                let w0 = i;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = &s[w0..i];
                let n0 = i;
                if i < b.len() && b[i] == b'-' {
                    i += 1;
                }
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                let num: Option<f32> = s[n0..i].parse().ok();
                if i < b.len() && b[i] == b' ' {
                    i += 1;
                }
                if st.skip {
                    continue;
                }
                let on = num != Some(0.0);
                let n = num.unwrap_or(0.0);
                // Style changes start a new run.
                if matches!(word, "b" | "i" | "ul" | "ulnone" | "strike" | "fs" | "cf" | "f" | "highlight" | "cb" | "super" | "sub" | "nosupersub" | "plain" | "caps" | "scaps") {
                    flush!();
                }
                match word {
                    "b" => st.ch.bold = on,
                    "i" => st.ch.italic = on,
                    "ul" => st.ch.underline = on,
                    "ulnone" => st.ch.underline = false,
                    "strike" => st.ch.strike = on,
                    "caps" | "scaps" => st.ch.caps = on,
                    "fs" => st.ch.size = (n / 2.0).clamp(4.0, 200.0),
                    "f" => st.ch.font = fonts.get(&(n as i32)).cloned().or(base.font.clone()),
                    "cf" => st.ch.color = colours.get(n as usize).copied().unwrap_or(0),
                    "highlight" | "cb" => st.ch.highlight = if n > 0.0 { colours.get(n as usize).copied() } else { None },
                    "super" => st.ch.vert = 1,
                    "sub" => st.ch.vert = -1,
                    "nosupersub" => st.ch.vert = 0,
                    "plain" => st.ch = base.clone(),
                    "pard" => {
                        (st.align, st.left, st.first, st.before, st.after) = (Align::Left, 0.0, 0.0, 0.0, 0.0);
                        in_table = false;
                    }
                    "intbl" => in_table = true,
                    "qc" => st.align = Align::Center,
                    "qr" => st.align = Align::Right,
                    "qj" => st.align = Align::Justify,
                    "ql" => st.align = Align::Left,
                    "li" => st.left = n / 20.0,
                    "fi" => st.first = n / 20.0,
                    "sb" => st.before = n / 20.0,
                    "sa" => st.after = n / 20.0,
                    "par" | "sect" => {
                        let p = para!();
                        if in_table { cell_blocks.push(p) } else { doc.blocks.push(p) }
                    }
                    "line" => text.push('\n'),
                    "page" => {
                        flush!();
                        cur.push(Inline::PageBreak);
                    }
                    "tab" => text.push('\t'),
                    "bullet" => text.push('•'),
                    "endash" => text.push('–'),
                    "emdash" => text.push('—'),
                    "lquote" => text.push('‘'),
                    "rquote" => text.push('’'),
                    "ldblquote" => text.push('“'),
                    "rdblquote" => text.push('”'),
                    "u" => {
                        let v = if n < 0.0 { n + 65536.0 } else { n } as u32;
                        text.push(char::from_u32(v).unwrap_or('?'));
                        // Skip the fallback character.
                        if b.get(i) == Some(&b'\\') && b.get(i + 1) == Some(&b'\'') {
                            i += 4;
                        } else if i < b.len() && !matches!(b[i], b'\\' | b'{' | b'}') {
                            i += 1;
                        }
                    }
                    "trowd" => {
                        edges.clear();
                        in_table = true;
                    }
                    "cellx" => edges.push(n / 20.0),
                    "cell" => {
                        let p = para!();
                        cell_blocks.push(p);
                        row.push(Cell { blocks: std::mem::take(&mut cell_blocks), span: 1, borders: [Some((0x9A9A9A, 0.5)); 4], ..Default::default() });
                    }
                    "row" => {
                        rows.push(Row { cells: std::mem::take(&mut row), min_height: 0.0 });
                        // The table ends when no other row follows soon.
                        let more = s.get(i..(i + 400).min(s.len())).is_some_and(|r| r.contains("\\trowd") || r.contains("\\intbl"));
                        if !more {
                            let mut last = 0.0;
                            let cols = edges.iter().map(|e| { let w = e - last; last = *e; w }).collect();
                            doc.blocks.push(Block::Table(Table { cols, rows: std::mem::take(&mut rows), padding: (5.0, 2.0), ..Default::default() }));
                            in_table = false;
                        }
                    }
                    "paperw" => doc.setup.width = (n / 20.0).clamp(100.0, 3000.0),
                    "paperh" => doc.setup.height = (n / 20.0).clamp(100.0, 3000.0),
                    "margt" => doc.setup.margins[0] = n / 20.0,
                    "margr" => doc.setup.margins[1] = n / 20.0,
                    "margb" => doc.setup.margins[2] = n / 20.0,
                    "margl" => doc.setup.margins[3] = n / 20.0,
                    "picwgoal" => {
                        if let Some(p) = &mut pict {
                            p.1 = n / 20.0;
                        }
                    }
                    "pichgoal" => {
                        if let Some(p) = &mut pict {
                            p.2 = n / 20.0;
                        }
                    }
                    _ => {}
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                let start = i;
                while i < b.len() && !matches!(b[i], b'\\' | b'{' | b'}' | b'\r' | b'\n') {
                    i += 1;
                }
                if let Some((hexes, ..)) = &mut pict {
                    hexes.extend(b[start..i].iter().filter(|c| c.is_ascii_hexdigit()));
                } else if !st.skip {
                    text.push_str(&s[start..i]);
                }
            }
        }
    }
    flush!();
    if cur.iter().any(|i| !matches!(i, Inline::Text(t, _) if t.trim().is_empty())) {
        let p = para!();
        doc.blocks.push(p);
    }
    doc
}

// ---- HTML (web pages, e-books) and Markdown -----------------------------------

/// A forgiving HTML reader for documents: headings, paragraphs, lists,
/// emphasis, links, code, quotes, tables and pictures. Scripts and styles
/// are ignored and nothing is ever loaded from the network.
pub fn html_blocks(html: &str, picture: &dyn Fn(&str) -> Option<Vec<u8>>) -> Vec<Block> {
    struct H<'a> {
        out: Vec<Block>,
        cur: Vec<Inline>,
        styles: Vec<(String, CharStyle)>,
        lists: Vec<(bool, i32)>,
        marker: Option<String>,
        quote: usize,
        pre: bool,
        table: Vec<(Vec<Row>, Vec<Cell>, Vec<Block>, bool)>,
        picture: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    }
    impl H<'_> {
        fn st(&self) -> CharStyle {
            self.styles.last().map(|s| s.1.clone()).unwrap_or_else(body_style)
        }
        fn flush(&mut self, heading: Option<u8>) {
            let blank = self.cur.iter().all(|i| matches!(i, Inline::Text(t, _) if t.trim().is_empty()));
            let inlines = std::mem::take(&mut self.cur);
            if blank {
                return;
            }
            let depth = self.lists.len() as f32;
            let mut p = Para { inlines, left: depth * 20.0 + self.quote as f32 * 16.0, after: if depth > 0.0 { 3.0 } else { 8.0 }, line: LineHeight::Multiple(1.12), ..Default::default() };
            if self.quote > 0 {
                p.bar = Some(0xC8CDD2);
            }
            if self.pre {
                p.shade = Some(0xF4F5F7);
                p.line = LineHeight::Multiple(1.0);
                p.left += 6.0;
                p.right = 6.0;
            }
            if let Some(m) = self.marker.take() {
                p.first = -16.0;
                p.marker = Some((m, CharStyle { ..body_style() }));
            }
            if let Some(h) = heading {
                p.before = if h <= 2 { 14.0 } else { 10.0 };
                p.after = 6.0;
                p.keep_next = true;
                if h <= 2 {
                    p.rule_below = Some(0xDDE1E5);
                }
            }
            // Trim the edges of the paragraph.
            if !self.pre {
                if let Some(Inline::Text(t, _)) = p.inlines.first_mut() {
                    *t = t.trim_start().to_string();
                }
                if let Some(Inline::Text(t, _)) = p.inlines.last_mut() {
                    *t = t.trim_end().to_string();
                }
            }
            self.out_mut().push(Block::Para(p));
        }
        fn out_mut(&mut self) -> &mut Vec<Block> {
            match self.table.last_mut() {
                Some(t) => &mut t.2,
                None => &mut self.out,
            }
        }
    }
    let mut h = H { out: vec![], cur: vec![], styles: vec![], lists: vec![], marker: None, quote: 0, pre: false, table: vec![], picture };
    let mut rest = html;
    let mut skip_until: Option<String> = None;
    while !rest.is_empty() {
        if let Some(tag) = &skip_until {
            let lower = rest.to_ascii_lowercase();
            match lower.find(&format!("</{tag}")) {
                Some(i) => {
                    rest = &rest[i..];
                    skip_until = None;
                }
                None => break,
            }
        }
        let lt = rest.find('<').unwrap_or(rest.len());
        if lt > 0 {
            let t = super::office::decode_entities(&rest[..lt]);
            let st = h.st();
            if h.pre {
                h.cur.push(Inline::Text(t, st));
            } else {
                let mut s = String::with_capacity(t.len());
                for c in t.chars() {
                    if c.is_ascii_whitespace() {
                        if !s.ends_with(' ') {
                            s.push(' ');
                        }
                    } else {
                        s.push(c);
                    }
                }
                let after_space = matches!(h.cur.last(), Some(Inline::Text(p, _)) if p.ends_with([' ', '\n']));
                let s = if after_space { s.trim_start().to_string() } else { s };
                if !s.is_empty() {
                    h.cur.push(Inline::Text(s, st));
                }
            }
            rest = &rest[lt..];
            continue;
        }
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map(|i| &rest[i + 3..]).unwrap_or("");
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[1..gt];
        rest = &rest[gt + 1..];
        let closing = tag.starts_with('/');
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
        let attr = |k: &str| -> Option<String> {
            let low = tag.to_ascii_lowercase();
            let i = low.find(&format!(" {k}="))? + k.len() + 2;
            let v = &tag[i..];
            let q = v.chars().next()?;
            let v = if q == '"' || q == '\'' { v[1..].split(q).next()? } else { v.split(|c: char| c.is_whitespace()).next()? };
            Some(super::office::decode_entities(v))
        };
        let level = name.strip_prefix('h').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=6).contains(n));
        match name.as_str() {
            "script" | "style" | "head" | "svg" | "nav" | "noscript" | "template" if !closing && !tag.ends_with('/') => skip_until = Some(name),
            "br" => {
                let st = h.st();
                h.cur.push(Inline::Text("\n".into(), st));
            }
            "hr" => {
                h.flush(None);
                h.out_mut().push(Block::Para(Para { rule_below: Some(0xC8CDD2), after: 8.0, ..Para::text(" ", CharStyle { size: 4.0, ..body_style() }) }));
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "figure" | "figcaption" | "dl" | "dt" | "dd" | "body" | "address" | "details" | "summary" => h.flush(None),
            _ if level.is_some() => {
                if closing {
                    h.flush(level);
                    h.styles.retain(|s| s.0 != name);
                } else {
                    h.flush(None);
                    let size = [22.0, 17.0, 14.0, 12.5, 11.5, 11.0][level.unwrap_or(1) as usize - 1];
                    h.styles.push((name, CharStyle { size, bold: true, color: 0x14181C, ..body_style() }));
                }
            }
            "ul" | "ol" => {
                h.flush(None);
                if closing {
                    h.lists.pop();
                } else {
                    let start = attr("start").and_then(|s| s.parse::<i32>().ok()).unwrap_or(1);
                    h.lists.push((name == "ol", start - 1));
                }
            }
            "li" => {
                h.flush(None);
                if !closing {
                    h.marker = Some(match h.lists.last_mut() {
                        Some((true, n)) => {
                            *n += 1;
                            format!("{n}.")
                        }
                        _ => if h.lists.len() % 2 == 0 { "◦" } else { "•" }.to_string(),
                    });
                }
            }
            "blockquote" => {
                h.flush(None);
                h.quote = if closing { h.quote.saturating_sub(1) } else { h.quote + 1 };
            }
            "pre" => {
                h.flush(None);
                h.pre = !closing;
                if closing {
                    h.styles.retain(|s| s.0 != "pre");
                } else {
                    h.styles.push((name, CharStyle { font: Some(MONO.into()), size: 9.5, ..body_style() }));
                }
            }
            "b" | "strong" | "i" | "em" | "cite" | "u" | "ins" | "s" | "del" | "strike" | "code" | "kbd" | "samp" | "tt" | "a" | "sup" | "sub" | "mark" | "small" | "th" if closing && name != "th" => {
                if let Some(i) = h.styles.iter().rposition(|s| s.0 == name) {
                    h.styles.remove(i);
                }
            }
            "b" | "strong" | "i" | "em" | "cite" | "u" | "ins" | "s" | "del" | "strike" | "code" | "kbd" | "samp" | "tt" | "a" | "sup" | "sub" | "mark" | "small" => {
                let mut st = h.st();
                match name.as_str() {
                    "b" | "strong" => st.bold = true,
                    "i" | "em" | "cite" => st.italic = true,
                    "u" | "ins" => st.underline = true,
                    "s" | "del" | "strike" => st.strike = true,
                    "sup" => st.vert = 1,
                    "sub" => st.vert = -1,
                    "mark" => st.highlight = Some(0xFFF3A3),
                    "small" => st.size *= 0.85,
                    "a" => (st.color, st.underline) = (0x0B63C5, true),
                    _ => {
                        st.font = Some(MONO.into());
                        if !h.pre {
                            st.size *= 0.9;
                            st.highlight = Some(0xEFF1F3);
                        }
                    }
                }
                h.styles.push((name, st));
            }
            "img" | "image" => {
                let src = attr("src").or(attr("xlink:href")).or(attr("href")).unwrap_or_default();
                match (h.picture)(&src).and_then(|b| decode_picture(&b, [0.0; 4])) {
                    Some(img) => {
                        let (pw, ph) = (img.pix.width() as f32 * 0.75, img.pix.height() as f32 * 0.75);
                        let want = attr("width").and_then(|w| w.trim_end_matches("px").parse::<f32>().ok()).map(|w| w * 0.75).unwrap_or(pw);
                        h.cur.push(Inline::Image(img, want, ph * want / pw));
                    }
                    None => {
                        if let Some(alt) = attr("alt").filter(|a| !a.is_empty()) {
                            let st = CharStyle { italic: true, color: 0x6A737C, ..h.st() };
                            h.cur.push(Inline::Text(format!("[{alt}]"), st));
                        }
                    }
                }
            }
            "table" => {
                h.flush(None);
                if closing {
                    if let Some((rows, ..)) = h.table.pop() {
                        let n = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
                        if n > 0 {
                            h.out_mut().push(Block::Table(Table { cols: vec![], rows, padding: (6.0, 3.0), ..Default::default() }));
                            h.out_mut().push(Block::Para(Para::text(" ", CharStyle { size: 6.0, ..body_style() })));
                        }
                    }
                } else {
                    h.table.push((vec![], vec![], vec![], false));
                }
            }
            "tr" => {
                h.flush(None);
                if let Some(t) = h.table.last_mut() {
                    if !t.1.is_empty() {
                        t.0.push(Row { cells: std::mem::take(&mut t.1), min_height: 0.0 });
                    }
                }
            }
            "td" | "th" => {
                h.flush(None);
                if closing {
                    h.styles.retain(|s| s.0 != "th");
                    if let Some(t) = h.table.last_mut() {
                        let mut blocks = std::mem::take(&mut t.2);
                        for b in &mut blocks {
                            if let Block::Para(p) = b {
                                p.after = 0.0;
                            }
                        }
                        t.1.push(Cell { blocks, span: 1, shade: if name == "th" { Some(0xF0F2F4) } else { None }, borders: [Some((0xCBD1D6, 0.5)); 4], ..Default::default() });
                    }
                } else if name == "th" {
                    let st = CharStyle { bold: true, ..h.st() };
                    h.styles.push((name, st));
                }
            }
            _ => {}
        }
    }
    h.flush(None);
    h.out
}

/// Markdown → HTML for the features people use in notes and READMEs.
pub fn markdown_to_html(md: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    fn inline(s: &str) -> String {
        // Code spans first: nothing inside them is formatted.
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('`') {
            let n = rest[i..].chars().take_while(|c| *c == '`').count();
            let fence = "`".repeat(n);
            match rest[i + n..].find(&fence) {
                Some(j) => {
                    out.push_str(&emphasis(&rest[..i]));
                    out.push_str("<code>");
                    out.push_str(rest[i + n..i + n + j].trim());
                    out.push_str("</code>");
                    rest = &rest[i + 2 * n + j..];
                }
                None => break,
            }
        }
        out.push_str(&emphasis(rest));
        out
    }
    fn emphasis(s: &str) -> String {
        let mut s = links(s);
        for (mark, tag) in [("***", "b><i"), ("**", "b"), ("__", "b"), ("~~", "s"), ("*", "i"), ("_", "i")] {
            let mut out = String::new();
            let mut rest = s.as_str();
            while let Some(i) = rest.find(mark) {
                let after = &rest[i + mark.len()..];
                // "_" inside words and "* " aren't emphasis.
                let open = after.chars().next().is_some_and(|c| !c.is_whitespace()) && (!mark.starts_with('_') || rest[..i].chars().last().is_none_or(|c| !c.is_alphanumeric()));
                let close = after.find(mark).filter(|&j| j > 0 && !after[..j].ends_with(char::is_whitespace) && !after[..j].contains('<') | (mark.len() > 1));
                match (open, close) {
                    (true, Some(j)) => {
                        out.push_str(&rest[..i]);
                        let end: String = tag.split("><").collect::<Vec<_>>().iter().rev().map(|t| format!("</{t}>")).collect();
                        out.push_str(&format!("<{tag}>{}{end}", &after[..j]));
                        rest = &after[j + mark.len()..];
                    }
                    _ => {
                        out.push_str(&rest[..i + mark.len()]);
                        rest = after;
                    }
                }
            }
            out.push_str(rest);
            s = out;
        }
        s
    }
    fn links(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('[') {
            let img = rest[..i].ends_with('!');
            let found = rest[i..].find("](").and_then(|j| {
                let url_at = i + j + 2;
                // Links around badges: [![alt](a)](b)
                rest[url_at..].find(')').map(|k| (&rest[i + 1..i + j], &rest[url_at..url_at + k], url_at + k + 1))
            });
            match found.filter(|(t, ..)| !t.contains('[')) {
                Some((text, url, end)) => {
                    out.push_str(&rest[..if img { i - 1 } else { i }]);
                    let url = url.split_whitespace().next().unwrap_or("").replace('_', "&#95;").replace('*', "&#42;");
                    if img {
                        out.push_str(&format!("<img src=\"{url}\" alt=\"{}\">", text.replace('"', "'")));
                    } else {
                        out.push_str(&format!("<a href=\"{url}\">{text}</a>"));
                    }
                    rest = &rest[end..];
                }
                None => {
                    out.push_str(&rest[..i + 1]);
                    rest = &rest[i + 1..];
                }
            }
        }
        out + rest
    }
    let lines: Vec<&str> = md.lines().collect();
    let mut html = String::new();
    let mut lists: Vec<(usize, &'static str)> = vec![];
    let mut i = 0;
    let mut para: Vec<String> = vec![];
    let flush = |para: &mut Vec<String>, html: &mut String| {
        if !para.is_empty() {
            html.push_str(&format!("<p>{}</p>", inline(&esc(&para.join("\n"))).replace("  \n", "<br>").replace('\n', " ")));
            para.clear();
        }
    };
    // Front matter (--- … ---) is settings, not text.
    if lines.first().is_some_and(|l| l.trim() == "---") {
        if let Some(e) = lines[1..].iter().position(|l| l.trim() == "---") {
            i = e + 2;
        }
    }
    let bullet = |t: &str| -> Option<(&'static str, String)> {
        let r = t.strip_prefix("- ").or(t.strip_prefix("* ")).or(t.strip_prefix("+ "));
        if let Some(r) = r {
            let r = if let Some(x) = r.strip_prefix("[ ] ") { format!("☐ {x}") } else if let Some(x) = r.strip_prefix("[x] ").or(r.strip_prefix("[X] ")) { format!("☑ {x}") } else { r.to_string() };
            return Some(("ul", r));
        }
        let d = t.chars().take_while(|c| c.is_ascii_digit()).count();
        if d > 0 && d < 10 { t[d..].strip_prefix(". ").or(t[d..].strip_prefix(") ")).map(|r| ("ol", r.to_string())) } else { None }
    };
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        let indent = l.len() - t.len();
        if let Some(f) = ["```", "~~~"].iter().find(|f| t.starts_with(**f)) {
            flush(&mut para, &mut html);
            let mut code = vec![];
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(*f) {
                code.push(esc(lines[i]));
                i += 1;
            }
            html.push_str(&format!("<pre>{}</pre>", code.join("\n")));
            i += 1;
            continue;
        }
        if t.is_empty() {
            flush(&mut para, &mut html);
            // A list ends at a blank line followed by unindented text.
            let next = lines.get(i + 1).copied().unwrap_or("");
            if !next.starts_with([' ', '\t']) && bullet(next.trim_start()).is_none() {
                while let Some((_, k)) = lists.pop() {
                    html.push_str(&format!("</{k}>"));
                }
            }
            i += 1;
            continue;
        }
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush(&mut para, &mut html);
            html.push_str(&format!("<h{hashes}>{}</h{hashes}>", inline(&esc(t[hashes..].trim().trim_end_matches('#').trim()))));
            i += 1;
            continue;
        }
        if para.len() == 1 && indent < 4 && t.len() >= 2 && (t.chars().all(|c| c == '=') || t.chars().all(|c| c == '-')) {
            let h = if t.starts_with('=') { 1 } else { 2 };
            html.push_str(&format!("<h{h}>{}</h{h}>", inline(&esc(&para[0]))));
            para.clear();
            i += 1;
            continue;
        }
        let squeezed: String = t.chars().filter(|c| !c.is_whitespace()).collect();
        if squeezed.len() >= 3 && ["-", "*", "_"].iter().any(|c| squeezed.replace(c, "").is_empty()) {
            flush(&mut para, &mut html);
            html.push_str("<hr>");
            i += 1;
            continue;
        }
        if t.starts_with('>') {
            flush(&mut para, &mut html);
            let mut q = vec![];
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                q.push(lines[i].trim_start().trim_start_matches('>').strip_prefix(' ').unwrap_or(lines[i].trim_start().trim_start_matches('>')));
                i += 1;
            }
            html.push_str(&format!("<blockquote>{}</blockquote>", markdown_to_html(&q.join("\n"))));
            continue;
        }
        // Tables: a header row followed by |---|---|
        let rule = lines.get(i + 1).map(|n| n.trim()).unwrap_or("");
        if t.contains('|') && rule.contains('-') && rule.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) && rule.contains('|') {
            flush(&mut para, &mut html);
            let cells = |l: &str| -> Vec<String> { l.trim().trim_matches('|').replace("\\|", "\u{1}").split('|').map(|c| inline(&esc(&c.trim().replace('\u{1}', "|")))).collect() };
            html.push_str(&format!("<table><tr>{}</tr>", cells(t).iter().map(|c| format!("<th>{c}</th>")).collect::<String>()));
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                html.push_str(&format!("<tr>{}</tr>", cells(lines[i]).iter().map(|c| format!("<td>{c}</td>")).collect::<String>()));
                i += 1;
            }
            html.push_str("</table>");
            continue;
        }
        if let Some((kind, text)) = bullet(t) {
            flush(&mut para, &mut html);
            while lists.last().is_some_and(|(d, _)| *d > indent) {
                html.push_str(&format!("</{}>", lists.pop().expect("checked").1));
            }
            // "1." right after "-" items starts a list of its own.
            if lists.last().is_some_and(|(d, k)| *d == indent && *k != kind) {
                html.push_str(&format!("</{}>", lists.pop().expect("checked").1));
            }
            if lists.last().is_none_or(|(d, _)| *d < indent) {
                let start: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
                html.push_str(&if kind == "ol" && !start.is_empty() { format!("<ol start=\"{start}\">") } else { format!("<{kind}>") });
                lists.push((indent, kind));
            }
            // Continuation lines belong to the item.
            let mut item = text;
            while let Some(n) = lines.get(i + 1) {
                let nt = n.trim_start();
                if nt.is_empty() || bullet(nt).is_some() || nt.starts_with(['#', '>', '`', '|']) {
                    break;
                }
                item.push(' ');
                item.push_str(nt);
                i += 1;
            }
            html.push_str(&format!("<li>{}</li>", inline(&esc(&item))));
            i += 1;
            continue;
        }
        if lists.is_empty() && indent >= 4 && para.is_empty() {
            html.push_str(&format!("<pre>{}</pre>", esc(l.get(4..).unwrap_or(t))));
            i += 1;
            continue;
        }
        // Raw HTML blocks pass through (the reader ignores scripts).
        if para.is_empty() && t.starts_with('<') && t[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            html.push_str(t);
            html.push('\n');
            i += 1;
            continue;
        }
        para.push(t.to_string());
        i += 1;
    }
    flush(&mut para, &mut html);
    while let Some((_, k)) = lists.pop() {
        html.push_str(&format!("</{k}>"));
    }
    html
}

/// Files next to a document, for its pictures. Never leaves the folder tree
/// by absolute path and never uses the network.
fn local_picture(dir: &Path, src: &str) -> Option<Vec<u8>> {
    if src.contains("://") || src.starts_with("data:") || src.starts_with('/') || src.contains(':') {
        return None;
    }
    let p = dir.join(src.split(['?', '#']).next()?.replace("%20", " "));
    if std::fs::metadata(&p).ok()?.len() > 64 * 1024 * 1024 {
        return None;
    }
    std::fs::read(p).ok()
}

fn reader_page() -> PageSetup {
    PageSetup { margins: [54.0, 60.0, 54.0, 60.0], ..Default::default() }
}

pub fn read_markdown(text: &str, dir: &Path) -> FlowDoc {
    FlowDoc { setup: reader_page(), blocks: html_blocks(&markdown_to_html(text), &|s| local_picture(dir, s)), ..Default::default() }
}

pub fn read_html(text: &str, dir: &Path) -> FlowDoc {
    FlowDoc { setup: reader_page(), blocks: html_blocks(text, &|s| local_picture(dir, s)), ..Default::default() }
}

pub fn read_epub(path: &Path) -> Result<FlowDoc, String> {
    let pkg = Package::open(path)?;
    let container = pkg.text("META-INF/container.xml").ok_or("This e-book can't be read.")?;
    let cd = Document::parse(&container).map_err(|_| "This e-book is damaged.")?;
    let opf = cd.root_element().find("rootfile").and_then(|r| r.att("full-path")).ok_or("This e-book can't be read.")?.to_string();
    let dir = opf.rsplit_once('/').map(|d| d.0.to_string() + "/").unwrap_or_default();
    let xml = pkg.text(&opf).ok_or("This e-book can't be read.")?;
    let od = Document::parse(&xml).map_err(|_| "This e-book is damaged.")?;
    let items: HashMap<&str, &str> = od.root_element().child("manifest").map(|m| m.kids("item").filter_map(|i| Some((i.att("id")?, i.att("href")?))).collect()).unwrap_or_default();
    let mut doc = FlowDoc { setup: PageSetup { width: 432.0, height: 648.0, margins: [48.0, 46.0, 48.0, 46.0], header_at: 20.0, footer_at: 22.0 }, ..Default::default() };
    doc.footer = vec![Block::Para(Para { align: Align::Center, ..Para::text(&PAGE_FIELD.to_string(), CharStyle { size: 8.5, color: 0x808080, ..body_style() }) })];
    for r in od.root_element().child("spine").map(|s| s.kids("itemref").collect::<Vec<_>>()).unwrap_or_default() {
        let Some(href) = r.att("idref").and_then(|id| items.get(id)) else { continue };
        let part = format!("{dir}{}", href.replace("%20", " "));
        let Some(html) = pkg.text(&part) else { continue };
        let base = part.rsplit_once('/').map(|d| d.0.to_string()).unwrap_or_default();
        let blocks = html_blocks(&html, &|src| {
            let mut segs: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
            for s in src.split('/') {
                match s {
                    ".." => {
                        segs.pop();
                    }
                    "." | "" => {}
                    s => segs.push(s),
                }
            }
            pkg.bytes(&segs.join("/").replace("%20", " "))
        });
        if !blocks.is_empty() {
            if !doc.blocks.is_empty() {
                doc.blocks.push(Block::PageBreak);
            }
            doc.blocks.extend(blocks);
        }
        // A whole library in one file: stop long before the page limit.
        if doc.blocks.len() > 20_000 {
            break;
        }
    }
    if doc.blocks.is_empty() { Err("This e-book has no readable text.".into()) } else { Ok(doc) }
}

/// A sample sheet for a font file.
pub fn font_sample(path: &Path, fs: &mut FontSystem) -> Result<FlowDoc, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let before: std::collections::HashSet<_> = fs.db_mut().faces().map(|f| f.id).collect();
    fs.db_mut().load_font_data(data);
    let faces: Vec<(String, u16, bool)> = fs.db_mut().faces().filter(|f| !before.contains(&f.id)).filter_map(|f| f.families.first().map(|(n, _)| (n.clone(), f.weight.0, f.style != cosmic_text::fontdb::Style::Normal))).collect();
    let Some((family, weight, italic)) = faces.first().cloned() else { return Err("This font format can't be shown.".into()) };
    let st = |size: f32| CharStyle { font: Some(family.as_str().into()), size, bold: weight >= 600, italic, color: 0x15181B, ..Default::default() };
    let label = |t: &str| Block::Para(Para { before: 12.0, after: 2.0, ..Para::text(t, CharStyle { size: 8.0, color: 0x8A939C, ..body_style() }) });
    let mut blocks = vec![Block::Para(Para { after: 4.0, ..Para::text(&family, st(34.0)) }), Block::Para(Para { rule_below: Some(0xDDE1E5), after: 4.0, ..Para::text(&format!("Weight {weight}{}", if italic { " · italic" } else { "" }), CharStyle { size: 9.0, color: 0x6A737C, ..body_style() }) })];
    for line in ["ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz", "0123456789  .,:;!?  @#&%$€£  ()[]{}  +−×÷="] {
        blocks.push(Block::Para(Para { before: 6.0, ..Para::text(line, st(18.0)) }));
    }
    for size in [12.0, 18.0, 24.0, 36.0, 48.0, 60.0] {
        blocks.push(label(&format!("{size:.0} pt")));
        blocks.push(Block::Para(Para::text("The quick brown fox jumps over the lazy dog.", st(size))));
    }
    Ok(FlowDoc { setup: reader_page(), blocks, ..Default::default() })
}

/// A cell colour mixed for banded rows; shared with the sheet preview.
pub fn band(c: Rgb) -> Rgb {
    blend(c, 0xFFFFFF, 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(blocks: &[Block]) -> Vec<String> {
        blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p.inlines.iter().filter_map(|i| if let Inline::Text(t, _) = i { Some(t.as_str()) } else { None }).collect()) } else { None }).collect()
    }

    #[test]
    fn markdown_becomes_a_document() {
        let md = "# Title\n\nSome **bold** and *slanted* `code_x` text with a [link](http://a_b.c).\n\n- one\n- two\n  - nested\n\n1. first\n2. second\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n> quoted\n";
        let blocks = read_markdown(md, Path::new(".")).blocks;
        let t = plain(&blocks);
        assert_eq!(t[0], "Title");
        assert_eq!(t[1], "Some bold and slanted code_x text with a link.");
        assert!(t.contains(&"nested".to_string()) && t.contains(&"fn main() {}".to_string()) && t.contains(&"quoted".to_string()), "{t:?}");
        let Block::Para(p) = &blocks[1] else { panic!() };
        assert!(p.inlines.iter().any(|i| matches!(i, Inline::Text(t, s) if t == "bold" && s.bold)));
        assert!(p.inlines.iter().any(|i| matches!(i, Inline::Text(t, s) if t == "slanted" && s.italic)));
        assert!(blocks.iter().any(|b| matches!(b, Block::Table(t) if t.rows.len() == 2 && t.rows[1].cells.len() == 2)));
        let markers: Vec<String> = blocks.iter().filter_map(|b| if let Block::Para(Para { marker: Some((m, _)), .. }) = b { Some(m.clone()) } else { None }).collect();
        assert_eq!(markers, ["•", "•", "◦", "1.", "2."]);
    }

    #[test]
    fn html_ignores_scripts_and_remote_pictures() {
        let t = plain(&html_blocks("<html><head><title>x</title></head><body><script>evil()</script><h1>Hi &amp; bye</h1><p>a<br>b</p><img src='http://x/y.png' alt='logo'></body>", &|s| local_picture(Path::new("."), s)));
        assert_eq!(t, ["Hi & bye", "a\nb", "[logo]"]);
    }

    #[test]
    fn rtf_keeps_formatting() {
        let d = read_rtf(br"{\rtf1\ansi{\fonttbl{\f0 Arial;}{\f1 Georgia;}}{\colortbl;\red255\green0\blue0;}\qc\b\fs40 Title\b0\par\pard\cf1 red\cf0  and \f1\i slanted\i0\par \u8364 ?5 caf\'e9\par}");
        assert_eq!(plain(&d.blocks), ["Title", "red and slanted", "€5 café"]);
        let Block::Para(p) = &d.blocks[0] else { panic!() };
        assert!(p.align == Align::Center && matches!(&p.inlines[0], Inline::Text(_, s) if s.bold && s.size == 20.0 && s.font.as_deref() == Some("Arial")));
        let Block::Para(p) = &d.blocks[1] else { panic!() };
        assert!(matches!(&p.inlines[0], Inline::Text(t, s) if t == "red" && s.color == 0xFF0000));
    }
}
