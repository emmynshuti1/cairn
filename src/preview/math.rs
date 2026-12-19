//! Equations of Word and PowerPoint files (Office's "OMML"): fractions,
//! powers, roots, sums with limits, brackets, matrices and accents.

use std::rc::Rc;
use std::sync::Arc;

use roxmltree::Node;
use tiny_skia::PathBuilder;

use super::flow::{Align, CharStyle, Drawing, Layouter, LineHeight};
use super::ooxml::Xml;
use super::scene::{Border, Item};

/// A laid-out part. Its items are placed relative to the left end of the
/// baseline; `up` and `down` say how far it reaches from there.
#[derive(Clone, Default)]
struct Part {
    items: Vec<Item>,
    w: f32,
    up: f32,
    down: f32,
}

impl Part {
    fn put(&mut self, other: Part, dx: f32, dy: f32) {
        self.up = self.up.max(other.up - dy);
        self.down = self.down.max(other.down + dy);
        self.w = self.w.max(dx + other.w);
        for mut i in other.items {
            i.shift(dx, dy);
            self.items.push(i);
        }
    }

    fn after(&mut self, other: Part, gap: f32) {
        let x = self.w + gap;
        self.put(other, x, 0.0);
    }
}

struct Setter<'a, 'f> {
    lay: &'a mut Layouter<'f>,
    style: CharStyle,
}

/// Lays out an `oMath` element (or an `oMathPara` with several).
pub fn layout(n: Node, style: &CharStyle, lay: &mut Layouter) -> Option<Drawing> {
    let style = CharStyle { font: Some(Rc::from("Cambria Math")), underline: false, strike: false, highlight: None, vert: 0, ..style.clone() };
    let size = style.size;
    let mut s = Setter { lay, style };
    let part = if n.tag_name().name() == "oMathPara" {
        // Equations of one paragraph stand below each other.
        let mut rows: Vec<Vec<Part>> = Vec::new();
        for m in n.kids("oMath") {
            for line in s.lines(m, size) {
                rows.push(vec![line]);
            }
        }
        if rows.len() == 1 { rows.remove(0).remove(0) } else { s.grid(rows, size, &[Align::Center]) }
    } else {
        s.row(n, size)
    };
    if part.items.is_empty() {
        return None;
    }
    let mut items = part.items;
    items.iter_mut().for_each(|i| i.shift(0.0, part.up));
    Some(Drawing { items, w: part.w, up: part.up, down: part.down })
}

/// The text of an equation on one line, for search and plain text.
pub fn plain(n: Node) -> String {
    let kids = |n: Node| n.children().filter(|c| c.is_element()).map(plain).collect::<String>();
    let part = |name: &str| n.child(name).map(kids).unwrap_or_default();
    let wrap = |s: String| if s.chars().count() > 1 { format!("({s})") } else { s };
    match n.tag_name().name() {
        "t" => n.text().unwrap_or("").to_string(),
        "f" => format!("{}/{}", wrap(part("num")), wrap(part("den"))),
        "sSup" => format!("{}^{}", part("e"), wrap(part("sup"))),
        "sSub" => format!("{}_{}", part("e"), wrap(part("sub"))),
        "sSubSup" => format!("{}_{}^{}", part("e"), wrap(part("sub")), wrap(part("sup"))),
        "rad" => format!("√{}", wrap(part("e"))),
        "nary" => format!("{}{} {}", symbol(n, "naryPr", "chr", "∫"), [part("sub"), part("sup")].iter().zip(["_", "^"]).filter(|(s, _)| !s.is_empty()).map(|(s, k)| format!("{k}{}", wrap(s.clone()))).collect::<String>(), part("e")),
        "d" => format!("{}{}{}", symbol(n, "dPr", "begChr", "("), n.kids("e").map(kids).collect::<Vec<_>>().join(&symbol(n, "dPr", "sepChr", "|")), symbol(n, "dPr", "endChr", ")")),
        "m" | "eqArr" => n.descendants().filter(|d| d.is_element() && d.tag_name().name() == "t").filter_map(|d| d.text()).collect::<Vec<_>>().join(" "),
        name if name.ends_with("Pr") => String::new(),
        _ => kids(n),
    }
}

fn symbol(n: Node, pr: &str, name: &str, default: &str) -> String {
    match n.child(pr).and_then(|p| p.child(name)) {
        Some(c) => c.att("val").unwrap_or("").to_string(),
        None => default.to_string(),
    }
}

fn flag(n: Node, pr: &str, name: &str) -> bool {
    n.child(pr).and_then(|p| p.child(name)).is_some_and(|f| !matches!(f.att("val"), Some("0" | "off" | "false")))
}

impl Setter<'_, '_> {
    fn glyphs(&mut self, text: &str, size: f32, italic: bool, bold: bool) -> Part {
        if text.is_empty() {
            return Part::default();
        }
        let st = CharStyle { size, italic, bold, ..self.style.clone() };
        let (lines, _) = self.lay.text(&[(text.to_string(), st)], 100_000.0, Align::Left, LineHeight::Multiple(1.0), false);
        let mut p = Part { up: size * 0.72, down: size * 0.22, ..Default::default() };
        if let Some((_, items)) = lines.into_iter().next() {
            let base = items.iter().find_map(|i| if let Item::Text(l) = i { Some(l.baseline) } else { None }).unwrap_or(size);
            for mut i in items {
                if let Item::Text(l) = &i {
                    p.w = p.w.max(l.glyphs.iter().map(|g| g.x + g.w).fold(0.0, f32::max));
                }
                i.shift(0.0, -base);
                p.items.push(i);
            }
        }
        p
    }

    /// Text with variables in italics, numbers and operators upright, and
    /// some air around operators.
    fn text(&mut self, text: &str, size: f32, plain: bool, bold: bool, starts: bool) -> Part {
        let mut out = Part::default();
        let mut run = String::new();
        let mut italic = false;
        // A minus at the very start belongs to its number.
        let mut first = starts;
        for c in text.chars() {
            let c = if c == '-' { '−' } else { c };
            let spaced = matches!(c, '=' | '≠' | '<' | '>' | '≤' | '≥' | '≈' | '≡' | '∼' | '→' | '←' | '⇒' | '⇔' | '↔' | '∈' | '∉' | '⊂' | '⊆' | '+' | '±' | '∓' | '×' | '÷' | '∪' | '∩' | '∧' | '∨') || (matches!(c, '−' | '*' | '⋅') && !first);
            let slant = !plain && c.is_alphabetic() && !matches!(c, '∞' | '∂');
            if (slant != italic || spaced) && !run.is_empty() {
                let g = self.glyphs(&std::mem::take(&mut run), size, italic, bold);
                out.after(g, 0.0);
            }
            first = false;
            if spaced {
                let c = match c {
                    '*' => '∗',
                    c => c,
                };
                let g = self.glyphs(&c.to_string(), size, false, bold);
                out.after(g, size * 0.2);
                out.w += size * 0.2;
                continue;
            }
            italic = slant;
            run.push(c);
        }
        if !run.is_empty() {
            let g = self.glyphs(&run, size, italic, bold);
            out.after(g, 0.0);
        }
        out
    }

    fn row(&mut self, n: Node, size: f32) -> Part {
        let mut out = Part::default();
        for c in n.children().filter(|c| c.is_element()) {
            let p = self.element(c, size);
            out.after(p, 0.0);
        }
        out
    }

    /// Like `row`, split where the writer put line breaks.
    fn lines(&mut self, n: Node, size: f32) -> Vec<Part> {
        let mut v = vec![Part::default()];
        for c in n.children().filter(|c| c.is_element()) {
            if c.tag_name().name() == "r" && c.descendants().any(|d| d.tag_name().name() == "br") {
                v.push(Part::default());
            }
            let p = self.element(c, size);
            v.last_mut().expect("never empty").after(p, 0.0);
        }
        v.retain(|p| !p.items.is_empty());
        if v.is_empty() {
            v.push(Part::default());
        }
        v
    }

    fn arg(&mut self, n: Node, name: &str, size: f32) -> Part {
        n.child(name).map(|e| self.row(e, size)).unwrap_or_default()
    }

    /// Height of the middle of a minus sign above the baseline.
    fn axis(size: f32) -> f32 {
        size * 0.27
    }

    fn rule(&self, x: f32, y: f32, w: f32, size: f32) -> Item {
        Item::Rect { x, y: y - size * 0.0275, w, h: (size * 0.055).max(0.5), color: self.style.color }
    }

    fn element(&mut self, n: Node, size: f32) -> Part {
        let small = (size * 0.7).max(5.0);
        match n.tag_name().name() {
            "r" => {
                let pr = n.child("rPr");
                let sty = pr.and_then(|p| p.child("sty")).and_then(|s| s.att("val")).unwrap_or("i");
                let plain = matches!(sty, "p" | "b") || pr.and_then(|p| p.child("nor")).is_some();
                let t: String = n.kids("t").filter_map(|t| t.text()).collect();
                let starts = !n.prev_siblings().skip(1).any(|s| s.is_element() && !s.tag_name().name().ends_with("Pr"));
                self.text(&t, size, plain, sty.contains('b'), starts)
            }
            "f" => {
                let kind = n.child("fPr").and_then(|p| p.child("type")).and_then(|t| t.att("val")).unwrap_or("bar").to_string();
                let inner = if kind == "lin" || size <= 7.0 { size } else { (size * 0.9).max(6.0) };
                let (a, b) = (self.arg(n, "num", inner), self.arg(n, "den", inner));
                if kind == "lin" || kind == "skw" {
                    let mut p = a;
                    let slash = self.glyphs("/", size, false, false);
                    p.after(slash, 0.0);
                    p.after(b, 0.0);
                    return p;
                }
                let w = a.w.max(b.w) + size * 0.2;
                let ax = Self::axis(size);
                let gap = size * 0.13;
                let mut p = Part { w: w + size * 0.16, ..Default::default() };
                let (aw, bw, ad, bu) = (a.w, b.w, a.down, b.up);
                p.put(a, size * 0.08 + (w - aw) / 2.0, -ax - gap - ad);
                p.put(b, size * 0.08 + (w - bw) / 2.0, -ax + gap + bu);
                if kind != "noBar" {
                    p.items.push(self.rule(size * 0.08, -ax, w, size));
                }
                p.w = w + size * 0.16;
                p
            }
            "sSup" | "sSub" | "sSubSup" => {
                let mut p = self.arg(n, "e", size);
                let (sup, sub) = (self.arg(n, "sup", small), self.arg(n, "sub", small));
                self.scripts(&mut p, sub, sup, size);
                p
            }
            "sPre" => {
                let (sup, sub, e) = (self.arg(n, "sup", small), self.arg(n, "sub", small), self.arg(n, "e", size));
                let w = sup.w.max(sub.w);
                let (sw, bw) = (sup.w, sub.w);
                let mut p = Part::default();
                p.put(sup, w - sw, -size * 0.42);
                p.put(sub, w - bw, size * 0.2);
                p.after(e, size * 0.04);
                p
            }
            "rad" => {
                let e = self.arg(n, "e", size);
                let deg = if flag(n, "radPr", "degHide") { Part::default() } else { self.arg(n, "deg", small * 0.85) };
                let top = e.up + size * 0.14;
                let bottom = e.down;
                let lead = size * 0.55;
                let dx = (deg.w - lead * 0.45).max(0.0);
                let mut p = Part::default();
                let mid = -(top - bottom) / 2.0;
                let mut pb = PathBuilder::new();
                pb.move_to(dx, mid + size * 0.06);
                pb.line_to(dx + lead * 0.22, mid - size * 0.02);
                pb.line_to(dx + lead * 0.52, bottom);
                pb.line_to(dx + lead * 0.95, -top);
                pb.line_to(dx + lead + e.w + size * 0.08, -top);
                if let Some(path) = pb.finish() {
                    p.items.push(Item::Shape { path: Arc::new(path), fill: None, border: Some(Border { color: self.style.color, width: (size * 0.055).max(0.5), dash: 0 }), shadow: false });
                }
                p.put(e, dx + lead, 0.0);
                p.up = top + size * 0.05;
                let dd = deg.down;
                p.put(deg, 0.0, mid - size * 0.12 - dd);
                p.w += size * 0.08;
                p
            }
            "nary" => {
                let chr = symbol(n, "naryPr", "chr", "∫");
                let integral = matches!(chr.chars().next(), Some('∫'..='∳'));
                let big = size * if integral { 1.6 } else { 1.45 };
                let mut op = self.glyphs(&chr, big, false, false);
                // Centred on the line of the minus signs.
                let drop = (big * 0.27 - Self::axis(size)).max(0.0);
                op.items.iter_mut().for_each(|i| i.shift(0.0, drop));
                op.up = big * 0.78 - drop;
                op.down = big * 0.24 + drop;
                let sub = if flag(n, "naryPr", "subHide") { Part::default() } else { self.arg(n, "sub", small) };
                let sup = if flag(n, "naryPr", "supHide") { Part::default() } else { self.arg(n, "sup", small) };
                let place = n.child("naryPr").and_then(|p| p.child("limLoc")).and_then(|l| l.att("val")).map(str::to_string).unwrap_or(if integral { "subSup".into() } else { "undOvr".into() });
                let mut p = if place == "undOvr" {
                    self.stack(op, sub, sup, size)
                } else {
                    let w = op.w;
                    let (up, down) = (op.up, op.down);
                    let mut p = op;
                    p.put(sup, w + size * 0.06, -(up - small * 0.5));
                    p.put(sub, w - size * 0.08, down);
                    p
                };
                let e = self.arg(n, "e", size);
                p.after(e, size * 0.14);
                p
            }
            "limLow" | "limUpp" => {
                let (e, lim) = (self.arg(n, "e", size), self.arg(n, "lim", small));
                if n.tag_name().name() == "limLow" { self.stack(e, lim, Part::default(), size) } else { self.stack(e, Part::default(), lim, size) }
            }
            "func" => {
                let (name, e) = (self.arg(n, "fName", size), self.arg(n, "e", size));
                let mut p = name;
                p.after(e, size * 0.14);
                p
            }
            "d" => {
                let (beg, end, sep) = (symbol(n, "dPr", "begChr", "("), symbol(n, "dPr", "endChr", ")"), symbol(n, "dPr", "sepChr", "|"));
                let es: Vec<Part> = n.kids("e").collect::<Vec<_>>().into_iter().map(|e| self.row(e, size)).collect();
                let (up, down) = es.iter().fold((size * 0.72, size * 0.22), |a, e| (a.0.max(e.up), a.1.max(e.down)));
                let mut p = self.fence(&beg, up, down, size);
                for (i, e) in es.into_iter().enumerate() {
                    if i > 0 {
                        let s = self.fence(&sep, up, down, size);
                        p.after(s, size * 0.05);
                    }
                    p.after(e, size * 0.04);
                }
                let e = self.fence(&end, up, down, size);
                p.after(e, size * 0.04);
                p
            }
            "m" => {
                let rows: Vec<Vec<Part>> = n.kids("mr").take(60).collect::<Vec<_>>().into_iter().map(|r| r.kids("e").take(60).collect::<Vec<_>>().into_iter().map(|e| self.row(e, size)).collect()).collect();
                let align: Vec<Align> = n.child("mPr").and_then(|p| p.child("mcs")).map(|m| m.descendants().filter(|d| d.is_element() && d.tag_name().name() == "mcJc").map(|j| match j.att("val") {
                    Some("left") => Align::Left,
                    Some("right") => Align::Right,
                    _ => Align::Center,
                }).collect()).unwrap_or_default();
                self.grid(rows, size, if align.is_empty() { &[Align::Center] } else { &align })
            }
            "eqArr" => {
                // "&" marks where the lines are aligned.
                let rows: Vec<Vec<Part>> = n.kids("e").take(60).collect::<Vec<_>>().into_iter().map(|e| vec![self.row(e, size)]).collect();
                self.grid(rows, size, &[Align::Left])
            }
            "acc" => {
                let chr = symbol(n, "accPr", "chr", "\u{302}");
                let e = self.arg(n, "e", size);
                let (w, up) = (e.w, e.up);
                let mut p = e;
                let shown = match chr.chars().next() {
                    Some('\u{302}') => "^",
                    Some('\u{303}') => "~",
                    Some('\u{304}' | '\u{305}') => "",
                    Some('\u{307}') => "˙",
                    Some('\u{308}') => "¨",
                    Some('\u{301}') => "´",
                    Some('\u{300}') => "`",
                    Some('\u{30C}') => "ˇ",
                    Some('\u{306}') => "˘",
                    Some('\u{20D7}' | '→') => "→",
                    Some('\u{20D6}' | '←') => "←",
                    _ => "^",
                };
                if shown.is_empty() {
                    p.items.push(self.rule(0.0, -up - size * 0.08, w, size));
                    p.up += size * 0.14;
                } else {
                    let arrow = shown == "→" || shown == "←";
                    let mut a = self.glyphs(shown, if arrow { small } else { size }, false, false);
                    let (aw, lift) = (a.w, if arrow { up + size * 0.02 } else { up - size * 0.42 });
                    (a.up, a.down) = (size * 0.1, 0.0);
                    a.items.iter_mut().for_each(|i| i.shift((w - aw) / 2.0 + size * 0.04, -lift));
                    p.items.extend(a.items);
                    p.up += size * 0.22;
                }
                p
            }
            "bar" => {
                let mut p = self.arg(n, "e", size);
                let top = n.child("barPr").and_then(|b| b.child("pos")).and_then(|v| v.att("val")) == Some("top");
                if top {
                    p.items.push(self.rule(0.0, -p.up - size * 0.08, p.w, size));
                    p.up += size * 0.14;
                } else {
                    p.items.push(self.rule(0.0, p.down + size * 0.08, p.w, size));
                    p.down += size * 0.14;
                }
                p
            }
            "groupChr" => {
                let chr = symbol(n, "groupChrPr", "chr", "⏟");
                let top = n.child("groupChrPr").and_then(|b| b.child("pos")).and_then(|v| v.att("val")) == Some("top");
                let mut p = self.arg(n, "e", size);
                let h = size * 0.28;
                let y = if top { -p.up - size * 0.08 } else { p.down + size * 0.08 };
                if matches!(chr.as_str(), "⏟" | "⏞" | "⎵" | "⎴") {
                    if let Some(path) = brace(p.w, h) {
                        let t = if top { tiny_skia::Transform::from_row(1.0, 0.0, 0.0, -1.0, 0.0, y) } else { tiny_skia::Transform::from_translate(0.0, y) };
                        if let Some(path) = path.transform(t) {
                            p.items.push(self.stroke(path, size));
                        }
                    }
                } else {
                    let g = self.glyphs(&chr, size, false, false);
                    let gw = g.w;
                    let x = (p.w - gw) / 2.0;
                    p.items.extend(g.items.into_iter().map(|mut i| {
                        i.shift(x, if top { y } else { y + size * 0.5 });
                        i
                    }));
                }
                if top { p.up += h + size * 0.12 } else { p.down += h + size * 0.12 }
                p
            }
            "borderBox" => {
                let mut p = Part::default();
                let e = self.arg(n, "e", size);
                let pad = size * 0.15;
                let (w, up, down) = (e.w, e.up, e.down);
                p.put(e, pad, 0.0);
                if let Some(path) = super::scene::rect_path(0.0, -up - pad, w + 2.0 * pad, up + down + 2.0 * pad) {
                    p.items.push(Item::Shape { path, fill: None, border: Some(Border { color: self.style.color, width: (size * 0.05).max(0.5), dash: 0 }), shadow: false });
                }
                Part { w: w + 2.0 * pad, up: up + pad, down: down + pad, ..p }
            }
            "phant" if n.child("phantPr").and_then(|p| p.child("show")).is_some_and(|s| matches!(s.att("val"), Some("0" | "off"))) => {
                let mut p = self.arg(n, "e", size);
                p.items.clear();
                p
            }
            name if name.ends_with("Pr") => Part::default(),
            _ => self.row(n, size),
        }
    }

    fn scripts(&mut self, p: &mut Part, sub: Part, sup: Part, size: f32) {
        let x = p.w + size * 0.04;
        let (up, down) = (p.up, p.down);
        // Scripts of tall things sit at their corners.
        let mut sy = -(up - size * 0.36).max(size * 0.36);
        let mut by = (down - size * 0.06).max(size * 0.16);
        if !sub.items.is_empty() && !sup.items.is_empty() {
            let clash = (sy + sup.down) - (by - sub.up) + size * 0.06;
            if clash > 0.0 {
                sy -= clash / 2.0;
                by += clash / 2.0;
            }
        }
        if !sup.items.is_empty() {
            p.put(sup, x, sy);
        }
        if !sub.items.is_empty() {
            p.put(sub, x - size * 0.04, by);
        }
    }

    /// Something with limits below and above.
    fn stack(&mut self, mid: Part, low: Part, high: Part, size: f32) -> Part {
        let w = mid.w.max(low.w).max(high.w);
        let (mw, up, down) = (mid.w, mid.up, mid.down);
        let mut p = Part::default();
        p.put(mid, (w - mw) / 2.0, 0.0);
        if !low.items.is_empty() {
            let (lw, lu) = (low.w, low.up);
            p.put(low, (w - lw) / 2.0, down + size * 0.06 + lu);
        }
        if !high.items.is_empty() {
            let (hw, hd) = (high.w, high.down);
            p.put(high, (w - hw) / 2.0, -up - size * 0.06 - hd);
        }
        p.w = w;
        p
    }

    fn grid(&mut self, rows: Vec<Vec<Part>>, size: f32, align: &[Align]) -> Part {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f32> = (0..cols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|p| p.w).fold(0.0, f32::max)).collect();
        let (gx, gy) = (size * 0.8, size * 0.25);
        let heights: Vec<(f32, f32)> = rows.iter().map(|r| r.iter().fold((size * 0.6, size * 0.2), |a, p| (a.0.max(p.up), a.1.max(p.down)))).collect();
        let total: f32 = heights.iter().map(|h| h.0 + h.1).sum::<f32>() + gy * rows.len().saturating_sub(1) as f32;
        // The block is centred on the line of the minus signs.
        let mut y = -total / 2.0 - Self::axis(size);
        let mut p = Part::default();
        for (r, (up, down)) in rows.into_iter().zip(heights) {
            let mut x = 0.0;
            for (c, cell) in r.into_iter().enumerate() {
                let dx = match align.get(c).or(align.last()).copied().unwrap_or(Align::Center) {
                    Align::Left | Align::Justify => 0.0,
                    Align::Right => widths[c] - cell.w,
                    Align::Center => (widths[c] - cell.w) / 2.0,
                };
                p.put(cell, x + dx, y + up);
                x += widths[c] + gx;
            }
            y += up + down + gy;
        }
        p.w = widths.iter().sum::<f32>() + gx * cols.saturating_sub(1) as f32;
        p
    }

    fn stroke(&self, path: tiny_skia::Path, size: f32) -> Item {
        Item::Shape { path: Arc::new(path), fill: None, border: Some(Border { color: self.style.color, width: (size * 0.06).max(0.5), dash: 0 }), shadow: false }
    }

    /// A bracket as tall as what it encloses.
    fn fence(&mut self, chr: &str, up: f32, down: f32, size: f32) -> Part {
        if chr.is_empty() {
            return Part::default();
        }
        // Small ones are normal characters.
        if up <= size * 0.8 && down <= size * 0.3 {
            return self.glyphs(chr, size, false, false);
        }
        let (t, b) = (-up - size * 0.04, down + size * 0.04);
        let (h, w) = (b - t, size * 0.32);
        let mut pb = PathBuilder::new();
        let mut width = w;
        match chr {
            "(" | ")" => {
                let (a, z) = if chr == "(" { (w * 0.9, w * 0.2) } else { (w * 0.1, w * 0.8) };
                pb.move_to(a, t);
                pb.cubic_to(z, t + h * 0.22, z, b - h * 0.22, a, b);
            }
            "[" | "]" | "⌊" | "⌋" | "⌈" | "⌉" => {
                let (a, z) = if matches!(chr, "[" | "⌊" | "⌈") { (w * 0.85, w * 0.3) } else { (w * 0.15, w * 0.7) };
                let (top, low) = (!matches!(chr, "⌊" | "⌋"), !matches!(chr, "⌈" | "⌉"));
                if top {
                    pb.move_to(a, t);
                    pb.line_to(z, t);
                } else {
                    pb.move_to(z, t);
                }
                pb.line_to(z, b);
                if low {
                    pb.line_to(a, b);
                }
            }
            "{" | "}" => {
                let f = |x: f32| if chr == "{" { x * w * 1.2 } else { (1.0 - x) * w * 1.2 };
                let m = (t + b) / 2.0;
                let k = (h * 0.16).min(size * 0.35);
                pb.move_to(f(0.95), t);
                pb.cubic_to(f(0.5), t, f(0.5), t + k * 0.3, f(0.5), t + k);
                pb.line_to(f(0.5), m - k);
                pb.cubic_to(f(0.5), m - k * 0.3, f(0.45), m, f(0.1), m);
                pb.cubic_to(f(0.45), m, f(0.5), m + k * 0.3, f(0.5), m + k);
                pb.line_to(f(0.5), b - k);
                pb.cubic_to(f(0.5), b - k * 0.3, f(0.5), b, f(0.95), b);
                width = w * 1.2;
            }
            "⟨" | "〈" | "⟩" | "〉" => {
                let (a, z) = if matches!(chr, "⟨" | "〈") { (w * 0.8, w * 0.2) } else { (w * 0.2, w * 0.8) };
                pb.move_to(a, t);
                pb.line_to(z, (t + b) / 2.0);
                pb.line_to(a, b);
            }
            "|" | "∣" => {
                pb.move_to(w * 0.4, t);
                pb.line_to(w * 0.4, b);
                width = w * 0.8;
            }
            "‖" | "∥" => {
                pb.move_to(w * 0.3, t);
                pb.line_to(w * 0.3, b);
                pb.move_to(w * 0.75, t);
                pb.line_to(w * 0.75, b);
            }
            c => {
                let k = (h / size).clamp(1.0, 4.0);
                return self.glyphs(c, size * k * 0.9, false, false);
            }
        }
        match pb.finish() {
            Some(p) => Part { items: vec![self.stroke(p, size)], w: width, up: -t, down: b },
            None => Part::default(),
        }
    }
}

/// A brace lying below something, `w` wide, opening upwards.
fn brace(w: f32, h: f32) -> Option<tiny_skia::Path> {
    let (m, k) = (w / 2.0, (w * 0.16).min(h));
    let mut p = PathBuilder::new();
    p.move_to(0.0, 0.0);
    p.cubic_to(0.0, h * 0.5, k * 0.3, h * 0.5, k, h * 0.5);
    p.line_to(m - k, h * 0.5);
    p.cubic_to(m - k * 0.3, h * 0.5, m, h * 0.55, m, h);
    p.cubic_to(m, h * 0.55, m + k * 0.3, h * 0.5, m + k, h * 0.5);
    p.line_to(w - k, h * 0.5);
    p.cubic_to(w - k * 0.3, h * 0.5, w, h * 0.5, w, 0.0);
    p.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::scene;
    use roxmltree::Document;

    fn lay(xml: &str) -> Drawing {
        let doc = Document::parse(xml).unwrap();
        layout(doc.root_element(), &CharStyle::default(), &mut Layouter::new(&mut scene::fonts())).expect("drawn")
    }
    fn r(t: &str) -> String {
        format!("<r><t>{t}</t></r>")
    }

    #[test]
    fn parts_stand_where_they_belong() {
        let top = |d: &Drawing, t: &str| d.items.iter().find_map(|i| if let Item::Text(l) = i { (l.text == t).then_some((l.x + l.glyphs[0].x, l.baseline)) } else { None }).unwrap_or_else(|| panic!("{t}"));
        // a over b
        let d = lay(&format!("<oMath><f><num>{}</num><den>{}</den></f></oMath>", r("a"), r("b")));
        assert!(top(&d, "a").1 < top(&d, "b").1 && d.items.iter().any(|i| matches!(i, Item::Rect { .. })));
        assert!(d.up > 11.0 && d.down > 3.0);
        // x squared: to the right, higher and smaller
        let d = lay(&format!("<oMath><sSup><e>{}</e><sup>{}</sup></sSup></oMath>", r("x"), r("2")));
        let (x, two) = (top(&d, "x"), top(&d, "2"));
        assert!(two.0 > x.0 && two.1 < x.1);
        // A sum with limits is taller than its letters.
        let d = lay(&format!("<oMath><nary><naryPr><chr val=\"∑\"/></naryPr><sub>{}</sub><sup>{}</sup><e>{}</e></nary></oMath>", r("i=1"), r("n"), r("k")));
        assert!(top(&d, "n").1 < top(&d, "∑").1 && top(&d, "1").1 > top(&d, "k").1 && d.up + d.down > 25.0);
        // Root, brackets around a fraction, matrix
        let frac = format!("<f><num>{}</num><den>{}</den></f>", r("p"), r("q"));
        for x in [format!("<oMath><rad><deg/><e>{frac}</e></rad></oMath>"), format!("<oMath><d><e>{frac}</e></d></oMath>"), format!("<oMath><d><dPr><begChr val=\"{{\"/><endChr val=\"\"/></dPr><e><eqArr><e>{}</e><e>{}</e></eqArr></e></d></oMath>", r("a"), r("b")), format!("<oMath><m><mr><e>{}</e><e>{}</e></mr><mr><e>{}</e><e>{}</e></mr></m></oMath>", r("a"), r("b"), r("c"), r("d"))] {
            let d = lay(&x);
            assert!(d.w > 5.0 && d.up + d.down > 18.0, "{x}");
        }
    }

    #[test]
    fn reads_as_one_line() {
        let x = format!("<oMath><f><num>{}</num><den><sSup><e>{}</e><sup>{}</sup></sSup></den></f></oMath>", r("a+b"), r("c"), r("2"));
        assert_eq!(plain(Document::parse(&x).unwrap().root_element()), "(a+b)/(c^2)");
    }
}
