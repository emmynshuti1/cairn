//! Draws PowerPoint slides: backgrounds, shapes, pictures, text with the
//! master's and layout's styles, and tables.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use cosmic_text::FontSystem;
use roxmltree::{Document, Node};
use tiny_skia::{PathBuilder, Transform};

use super::flow::*;
use super::ooxml::*;
use super::scene::{Border, Fill, Item, Page, Rgb};

const MAX_SLIDES: usize = 1000;

/// Paragraph and run defaults of one outline level.
#[derive(Clone, Default)]
struct Level {
    align: Option<Align>,
    left: Option<f32>,
    first: Option<f32>,
    before: Option<f32>, // points, or negative for a fraction of the size
    after: Option<f32>,
    line: Option<f32>,
    /// Some("") means "no bullet".
    bullet: Option<String>,
    auto: Option<String>,
    bullet_colour: Option<Rgb>,
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    colour: Option<Rgb>,
    font: Option<String>,
    caps: Option<bool>,
}

macro_rules! overlay {
    ($a:expr, $b:expr; $($f:ident)*) => { $( if $b.$f.is_some() { $a.$f = $b.$f.clone(); } )* };
}

impl Level {
    fn over(mut self, o: &Level) -> Level {
        overlay!(self, o; align left first before after line bullet_colour size bold italic underline colour font caps);
        if o.bullet.is_some() || o.auto.is_some() {
            self.bullet = o.bullet.clone();
            self.auto = o.auto.clone();
        }
        self
    }
}

type Levels = [Level; 9];

struct Sheet {
    xml: String,
    rels: Rels,
}

fn parse(s: Option<&Sheet>) -> Document<'_> {
    Document::parse(s.map(|s| s.xml.as_str()).unwrap_or("<x/>")).or_else(|_| Document::parse("<x/>")).expect("constant")
}

struct Ctx<'p> {
    pkg: &'p Package,
    theme: Theme,
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub rot: f32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Frame {
    /// Turns and mirrors a shape around its middle.
    pub fn spin(&self) -> Transform {
        let (cx, cy) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        let mut t = Transform::identity();
        if self.rot != 0.0 {
            t = t.pre_concat(Transform::from_rotate_at(self.rot, cx, cy));
        }
        if self.flip_h || self.flip_v {
            t = t.pre_translate(cx, cy).pre_scale(if self.flip_h { -1.0 } else { 1.0 }, if self.flip_v { -1.0 } else { 1.0 }).pre_translate(-cx, -cy);
        }
        t
    }
}

/// Maps a group's child coordinates to the slide.
#[derive(Clone, Copy)]
struct Space {
    sx: f32,
    sy: f32,
    dx: f32,
    dy: f32,
}

impl Space {
    const ID: Space = Space { sx: 1.0, sy: 1.0, dx: 0.0, dy: 0.0 };
    fn apply(&self, f: Frame) -> Frame {
        Frame { x: f.x * self.sx + self.dx, y: f.y * self.sy + self.dy, w: f.w * self.sx, h: f.h * self.sy, ..f }
    }
}

fn frame(x: Node) -> Option<Frame> {
    let (o, e) = (x.child("off")?, x.child("ext")?);
    let flag = |a: &str| matches!(x.att(a), Some("1" | "true"));
    Some(Frame { x: emu(o.num("x")?), y: emu(o.num("y")?), w: emu(e.num("cx")?), h: emu(e.num("cy")?), rot: x.num("rot").unwrap_or(0.0) / 60_000.0, flip_h: flag("flipH"), flip_v: flag("flipV") })
}

/// Placeholder type and index of a shape.
fn ph_of<'a>(sp: Node<'a, '_>) -> Option<(&'a str, &'a str)> {
    let p = sp.children().find(|n| n.is_element() && n.tag_name().name().starts_with("nv"))?.child("nvPr")?.child("ph")?;
    Some((p.att("type").unwrap_or("body"), p.att("idx").unwrap_or("0")))
}

fn same_ph(a: (&str, &str), b: (&str, &str)) -> bool {
    let family = |t: &str| match t {
        "ctrTitle" | "title" => "title",
        "subTitle" | "body" | "obj" => "body",
        t => t,
    }
    .to_string();
    if a.1 == b.1 && a.1 != "0" { true } else { family(a.0) == family(b.0) && (a.1 == b.1 || a.0 != "body" || b.1 == "1") }
}

fn find_ph<'a, 'i>(doc: &'a Document<'i>, ph: (&str, &str)) -> Option<Node<'a, 'i>> {
    let shapes: Vec<_> = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "sp" && ph_of(*n).is_some()).collect();
    shapes.iter().find(|s| ph_of(**s).is_some_and(|p| p.1 == ph.1 && p.1 != "0")).or_else(|| shapes.iter().find(|s| ph_of(**s).is_some_and(|p| same_ph(ph, p)))).copied()
}

impl Ctx<'_> {
    fn level(&self, n: Node) -> Level {
        let mut l = Level {
            align: n.att("algn").map(|a| match a {
                "ctr" => Align::Center,
                "r" => Align::Right,
                "just" => Align::Justify,
                _ => Align::Left,
            }),
            left: n.num("marL").map(emu),
            first: n.num("indent").map(emu),
            ..Default::default()
        };
        let gap = |name: &str| n.child(name).and_then(|s| s.child("spcPts").and_then(|p| p.num("val")).map(|v| v / 100.0).or_else(|| s.child("spcPct").and_then(|p| p.num("val")).map(|v| -v / 100_000.0)));
        l.before = gap("spcBef");
        l.after = gap("spcAft");
        l.line = gap("lnSpc").map(|v| if v < 0.0 { -v } else { -v }); // <0: exact points
        if n.child("lnSpc").and_then(|s| s.child("spcPct")).is_some() {
            l.line = l.line.map(f32::abs);
        }
        if n.child("buNone").is_some() {
            l.bullet = Some(String::new());
        }
        if let Some(b) = n.child("buChar") {
            l.bullet = Some(bullet_char(b.att("char").unwrap_or("•")));
        }
        if let Some(b) = n.child("buAutoNum") {
            l.auto = Some(b.att("type").unwrap_or("arabicPeriod").to_string());
            l.bullet = None;
        }
        l.bullet_colour = n.child("buClr").and_then(|c| self.theme.drawing_colour(c, None)).map(|c| c.0);
        if let Some(r) = n.child("defRPr") {
            self.run_into(r, &mut l);
        }
        l
    }

    fn run_into(&self, r: Node, l: &mut Level) {
        let flag = |a: &str| r.att(a).map(|v| matches!(v, "1" | "true"));
        l.size = r.num("sz").map(|s| s / 100.0).or(l.size);
        l.bold = flag("b").or(l.bold);
        l.italic = flag("i").or(l.italic);
        l.underline = r.att("u").map(|u| u != "none").or(l.underline);
        l.caps = r.att("cap").map(|c| c != "none").or(l.caps);
        if let Some((c, _)) = r.child("solidFill").and_then(|f| self.theme.drawing_colour(f, None)) {
            l.colour = Some(c);
        } else if let Some((c, _)) = r.child("gradFill").and_then(|g| g.find("gs")).and_then(|g| self.theme.drawing_colour(g, None)) {
            l.colour = Some(c);
        }
        if let Some(f) = r.child("latin").and_then(|f| f.att("typeface")).and_then(|f| self.theme.font(f)) {
            l.font = Some(f);
        }
    }

    fn levels(&self, n: Option<Node>, base: Levels) -> Levels {
        let mut out = base;
        let Some(n) = n else { return out };
        if let Some(d) = n.child("defPPr") {
            let d = self.level(d);
            out = out.map(|l| l.over(&d));
        }
        for (i, name) in ["lvl1pPr", "lvl2pPr", "lvl3pPr", "lvl4pPr", "lvl5pPr", "lvl6pPr", "lvl7pPr", "lvl8pPr", "lvl9pPr"].iter().enumerate() {
            if let Some(l) = n.child(name) {
                out[i] = out[i].clone().over(&self.level(l));
            }
        }
        out
    }

    fn fill(&self, parent: Node, rels: &Rels, ph: Option<Rgb>) -> Option<Option<FillKind>> {
        for c in parent.children().filter(|n| n.is_element()) {
            match c.tag_name().name() {
                "noFill" => return Some(None),
                "solidFill" => return Some(self.theme.drawing_colour(c, ph).map(|(v, a)| FillKind::Paint(Fill::Solid(v, a)))),
                "gradFill" => {
                    let mut stops: Vec<(f32, Rgb, f32)> = c.child("gsLst").map(|l| l.kids("gs").filter_map(|g| self.theme.drawing_colour(g, ph).map(|(v, a)| (g.num("pos").unwrap_or(0.0) / 100_000.0, v, a))).collect()).unwrap_or_default();
                    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                    if stops.is_empty() {
                        return Some(None);
                    }
                    let angle = c.child("lin").and_then(|l| l.num("ang")).map(|a| a / 60_000.0).unwrap_or(90.0);
                    return Some(Some(FillKind::Paint(Fill::Gradient(stops, angle))));
                }
                "pattFill" => {
                    let fg = c.child("fgClr").and_then(|f| self.theme.drawing_colour(f, ph)).map(|f| f.0).unwrap_or(0x808080);
                    let bg = c.child("bgClr").and_then(|f| self.theme.drawing_colour(f, ph)).map(|f| f.0).unwrap_or(0xFFFFFF);
                    return Some(Some(FillKind::Paint(Fill::Solid(blend(bg, fg, 0.35), 1.0))));
                }
                "blipFill" => {
                    let part = c.child("blip").and_then(|b| b.att("embed")).and_then(|id| rels.get(id)).map(|r| r.0.clone());
                    return Some(part.map(FillKind::Picture));
                }
                "grpFill" => return None,
                _ => {}
            }
        }
        None
    }

    fn background(&self, docs: &[(&Document, &Rels)], page: &mut Page) {
        for (d, rels) in docs {
            let Some(bg) = d.root_element().child("cSld").and_then(|c| c.child("bg")) else { continue };
            if let Some(pr) = bg.child("bgPr") {
                match self.fill(pr, rels, None) {
                    Some(Some(FillKind::Paint(f))) => page.background = f,
                    Some(Some(FillKind::Picture(p))) => {
                        if let Some(img) = self.pkg.picture(&p, [0.0; 4]) {
                            page.items.push(Item::Image { x: 0.0, y: 0.0, w: page.width, h: page.height, img, rotate: 0.0 });
                        }
                    }
                    _ => {}
                }
                return;
            }
            if let Some(r) = bg.child("bgRef") {
                if let Some((c, a)) = self.theme.drawing_colour(r, None) {
                    page.background = Fill::Solid(c, a);
                }
                return;
            }
        }
    }
}

enum FillKind {
    Paint(Fill),
    Picture(String),
}

/// Built-in shapes drawn from their bounding box; anything unusual is a
/// rectangle, which keeps its text in the right place.
pub(super) fn preset(name: &str, f: &Frame, geom: Option<Node>) -> Option<tiny_skia::Path> {
    let adj = |i: usize, d: f32| {
        geom.and_then(|g| g.child("avLst"))
            .and_then(|a| a.kids("gd").nth(i))
            .and_then(|g| g.att("fmla"))
            .and_then(|v| v.strip_prefix("val ").and_then(|v| v.parse::<f32>().ok()))
            .map(|v| v / 100_000.0)
            .unwrap_or(d)
    };
    let (x, y, w, h) = (f.x, f.y, f.w.max(0.01), f.h.max(0.01));
    let (r, b) = (x + w, y + h);
    let m = w.min(h);
    let mut p = PathBuilder::new();
    let poly = |p: &mut PathBuilder, pts: &[(f32, f32)]| {
        for (i, (px, py)) in pts.iter().enumerate() {
            let (px, py) = (x + px * w, y + py * h);
            if i == 0 { p.move_to(px, py) } else { p.line_to(px, py) }
        }
        p.close();
    };
    match name {
        "ellipse" | "flowChartConnector" => p.push_oval(tiny_skia::Rect::from_xywh(x, y, w, h)?),
        "roundRect" | "flowChartAlternateProcess" | "round2SameRect" | "flowChartTerminator" | "wedgeRoundRectCallout" => {
            let k = if name == "flowChartTerminator" { 0.5 } else { adj(0, 0.16667).clamp(0.0, 0.5) } * m;
            let c = k * 0.5523;
            p.move_to(x + k, y);
            p.line_to(r - k, y);
            p.cubic_to(r - k + c, y, r, y + k - c, r, y + k);
            if name == "round2SameRect" {
                p.line_to(r, b);
                p.line_to(x, b);
            } else {
                p.line_to(r, b - k);
                p.cubic_to(r, b - k + c, r - k + c, b, r - k, b);
                p.line_to(x + k, b);
                p.cubic_to(x + k - c, b, x, b - k + c, x, b - k);
            }
            p.line_to(x, y + k);
            p.cubic_to(x, y + k - c, x + k - c, y, x + k, y);
            p.close();
        }
        "triangle" | "flowChartExtract" => poly(&mut p, &[(adj(0, 0.5), 0.0), (1.0, 1.0), (0.0, 1.0)]),
        "rtTriangle" => poly(&mut p, &[(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        "diamond" | "flowChartDecision" => poly(&mut p, &[(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)]),
        "parallelogram" | "flowChartInputOutput" => {
            let k = adj(0, 0.25) * m / w;
            poly(&mut p, &[(k, 0.0), (1.0, 0.0), (1.0 - k, 1.0), (0.0, 1.0)]);
        }
        "trapezoid" => {
            let k = adj(0, 0.25) * m / w;
            poly(&mut p, &[(k, 0.0), (1.0 - k, 0.0), (1.0, 1.0), (0.0, 1.0)]);
        }
        "hexagon" => {
            let k = adj(0, 0.25) * m / w;
            poly(&mut p, &[(k, 0.0), (1.0 - k, 0.0), (1.0, 0.5), (1.0 - k, 1.0), (k, 1.0), (0.0, 0.5)]);
        }
        "pentagon" => poly(&mut p, &[(0.5, 0.0), (1.0, 0.38), (0.81, 1.0), (0.19, 1.0), (0.0, 0.38)]),
        "octagon" => {
            let k = 0.29;
            poly(&mut p, &[(k, 0.0), (1.0 - k, 0.0), (1.0, k), (1.0, 1.0 - k), (1.0 - k, 1.0), (k, 1.0), (0.0, 1.0 - k), (0.0, k)]);
        }
        "homePlate" => {
            let k = (adj(0, 0.5) * m / w).min(1.0);
            poly(&mut p, &[(0.0, 0.0), (1.0 - k, 0.0), (1.0, 0.5), (1.0 - k, 1.0), (0.0, 1.0)]);
        }
        "chevron" => {
            let k = (adj(0, 0.5) * m / w).min(1.0);
            poly(&mut p, &[(0.0, 0.0), (1.0 - k, 0.0), (1.0, 0.5), (1.0 - k, 1.0), (0.0, 1.0), (k, 0.5)]);
        }
        "rightArrow" | "leftArrow" => {
            let (t, k) = (adj(0, 0.5) / 2.0, (adj(1, 0.5) * m / w).min(1.0));
            let pts = [(0.0, 0.5 - t), (1.0 - k, 0.5 - t), (1.0 - k, 0.0), (1.0, 0.5), (1.0 - k, 1.0), (1.0 - k, 0.5 + t), (0.0, 0.5 + t)];
            poly(&mut p, &if name == "leftArrow" { pts.map(|(a, b)| (1.0 - a, b)) } else { pts });
        }
        "downArrow" | "upArrow" => {
            let (t, k) = (adj(0, 0.5) / 2.0, (adj(1, 0.5) * m / h).min(1.0));
            let pts = [(0.5 - t, 0.0), (0.5 - t, 1.0 - k), (0.0, 1.0 - k), (0.5, 1.0), (1.0, 1.0 - k), (0.5 + t, 1.0 - k), (0.5 + t, 0.0)];
            poly(&mut p, &if name == "upArrow" { pts.map(|(a, b)| (a, 1.0 - b)) } else { pts });
        }
        "star5" => {
            let pts: Vec<(f32, f32)> = (0..10)
                .map(|i| {
                    let a = (i as f32 * 36.0 - 90.0).to_radians();
                    let k = if i % 2 == 0 { 0.5 } else { 0.2 };
                    (0.5 + a.cos() * k, 0.5 + a.sin() * k)
                })
                .collect();
            poly(&mut p, &pts);
        }
        "mathPlus" | "plus" => {
            let k = adj(0, 0.25).clamp(0.05, 0.5);
            poly(&mut p, &[(k, 0.0), (1.0 - k, 0.0), (1.0 - k, k), (1.0, k), (1.0, 1.0 - k), (1.0 - k, 1.0 - k), (1.0 - k, 1.0), (k, 1.0), (k, 1.0 - k), (0.0, 1.0 - k), (0.0, k), (k, k)]);
        }
        "line" | "straightConnector1" | "bentConnector3" | "curvedConnector3" | "bentConnector2" => {
            p.move_to(x, y);
            p.line_to(r, b);
        }
        _ => p.push_rect(tiny_skia::Rect::from_xywh(x, y, w, h)?),
    }
    p.finish()
}

fn custom(geom: Node, f: &Frame) -> Option<tiny_skia::Path> {
    let mut p = PathBuilder::new();
    for path in geom.child("pathLst")?.kids("path") {
        let (pw, ph) = (path.num("w").filter(|v| *v > 0.0).unwrap_or(f.w * 12_700.0), path.num("h").filter(|v| *v > 0.0).unwrap_or(f.h * 12_700.0));
        let pt = |n: Node| (f.x + n.num("x").unwrap_or(0.0) / pw * f.w, f.y + n.num("y").unwrap_or(0.0) / ph * f.h);
        let mut at = (f.x, f.y);
        for c in path.children().filter(|n| n.is_element()) {
            let pts: Vec<(f32, f32)> = c.kids("pt").map(pt).collect();
            match (c.tag_name().name(), pts.as_slice()) {
                ("moveTo", [a, ..]) => p.move_to(a.0, a.1),
                ("lnTo", [a, ..]) => p.line_to(a.0, a.1),
                ("quadBezTo", [a, b, ..]) => p.quad_to(a.0, a.1, b.0, b.1),
                ("cubicBezTo", [a, b, c, ..]) => p.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1),
                ("arcTo", _) => {
                    let (rw, rh) = (c.num("wR").unwrap_or(0.0) / pw * f.w, c.num("hR").unwrap_or(0.0) / ph * f.h);
                    let (st, sw) = ((c.num("stAng").unwrap_or(0.0) / 60_000.0).to_radians(), (c.num("swAng").unwrap_or(0.0) / 60_000.0).to_radians());
                    let (cx, cy) = (at.0 - rw * st.cos(), at.1 - rh * st.sin());
                    for i in 1..=16 {
                        let a = st + sw * i as f32 / 16.0;
                        at = (cx + rw * a.cos(), cy + rh * a.sin());
                        p.line_to(at.0, at.1);
                    }
                    continue;
                }
                ("close", _) => p.close(),
                _ => {}
            }
            if let Some(l) = pts.last() {
                at = *l;
            }
        }
    }
    p.finish()
}

struct SlideBuilder<'c, 'p, 'f> {
    ctx: &'c Ctx<'p>,
    fs: &'f mut FontSystem,
    page: Page,
    number: usize,
    /// Text style of plain text boxes.
    other: Levels,
    title: Levels,
    body: Levels,
}

impl SlideBuilder<'_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn tree(&mut self, tree: Node, rels: &Rels, space: Space, parents: &[&Document], skip_placeholders: bool, group_fill: Option<&Fill>) {
        for n in tree.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                // "wsp" and "wgp" are the same things in Word.
                "sp" | "cxnSp" | "wsp" => {
                    if skip_placeholders && ph_of(n).is_some() {
                        continue;
                    }
                    self.shape(n, rels, space, parents, group_fill);
                }
                "pic" => self.picture(n, rels, space, parents),
                "graphicFrame" => self.graphic(n, rels, space),
                "wpc" => self.tree(n, rels, space, parents, skip_placeholders, group_fill),
                "grpSp" | "wgp" => {
                    let x = n.child("grpSpPr").and_then(|p| p.child("xfrm"));
                    let mut inner = space;
                    if let Some(x) = x {
                        if let (Some(f), Some(co), Some(ce)) = (frame(x), x.child("chOff"), x.child("chExt")) {
                            let f = space.apply(f);
                            let (cx, cy) = (emu(co.num("x").unwrap_or(0.0)), emu(co.num("y").unwrap_or(0.0)));
                            let (cw, ch) = (emu(ce.num("cx").unwrap_or(1.0)).max(0.01), emu(ce.num("cy").unwrap_or(1.0)).max(0.01));
                            let (sx, sy) = (f.w / cw, f.h / ch);
                            inner = Space { sx, sy, dx: f.x - cx * sx, dy: f.y - cy * sy };
                        }
                    }
                    let gf = n.child("grpSpPr").and_then(|p| self.ctx.fill(p, rels, None)).flatten().and_then(|f| if let FillKind::Paint(f) = f { Some(f) } else { None });
                    self.tree(n, rels, inner, parents, skip_placeholders, gf.as_ref().or(group_fill));
                }
                "AlternateContent" => {
                    // Equations are in the first version; the second has a picture of them.
                    let maths = n.child("Choice").filter(|c| c.att("Requires").is_some_and(|r| r.contains("a14")));
                    if let Some(c) = maths.or(n.child("Fallback").filter(|f| f.children().any(|c| c.is_element()))).or(n.child("Choice")) {
                        self.tree(c, rels, space, parents, skip_placeholders, group_fill);
                    }
                }
                _ => {}
            }
        }
    }

    fn shape(&mut self, sp: Node, rels: &Rels, space: Space, parents: &[&Document], group_fill: Option<&Fill>) {
        let pr = sp.child("spPr");
        let ph = ph_of(sp);
        // Position, fill and text settings missing here come from the layout
        // or the master.
        let inherited: Vec<Node> = ph.map(|p| parents.iter().filter_map(|d| find_ph(d, p)).collect()).unwrap_or_default();
        let Some(f) = pr.and_then(|p| p.child("xfrm")).and_then(frame).or_else(|| inherited.iter().find_map(|i| i.child("spPr").and_then(|p| p.child("xfrm")).and_then(frame))) else { return };
        let f = space.apply(f);
        let style = sp.child("style");
        let style_colour = |name: &str| style.and_then(|s| s.child(name)).filter(|r| r.att("idx") != Some("0")).and_then(|r| self.ctx.theme.drawing_colour(r, None));
        let mut fill = pr.and_then(|p| self.ctx.fill(p, rels, None));
        if pr.and_then(|p| p.child("grpFill")).is_some() {
            fill = Some(group_fill.cloned().map(FillKind::Paint));
        }
        if fill.is_none() {
            fill = inherited.iter().find_map(|i| i.child("spPr").and_then(|p| self.ctx.fill(p, rels, None)));
        }
        let is_line = sp.tag_name().name() == "cxnSp";
        let fill = match fill {
            Some(f) => f,
            None if is_line => None,
            None => style_colour("fillRef").map(|(c, a)| FillKind::Paint(Fill::Solid(c, a))),
        };
        let ln = pr.and_then(|p| p.child("ln")).or_else(|| inherited.iter().find_map(|i| i.child("spPr").and_then(|p| p.child("ln"))));
        let line_colour = match ln.map(|l| self.ctx.fill(l, rels, None)) {
            Some(Some(Some(FillKind::Paint(Fill::Solid(c, _))))) => Some(c),
            Some(Some(Some(FillKind::Paint(Fill::Gradient(s, _))))) => s.first().map(|s| s.1),
            Some(Some(_)) => None,
            _ => style_colour("lnRef").map(|c| c.0),
        };
        let border = line_colour.map(|color| Border {
            color,
            width: ln.and_then(|l| l.num("w")).map(emu).unwrap_or(0.75),
            dash: match ln.and_then(|l| l.child("prstDash")).and_then(|d| d.att("val")) {
                None | Some("solid") => 0,
                Some(d) if d.to_lowercase().contains("dot") && !d.to_lowercase().contains("dash") => 2,
                Some(_) => 1,
            },
        });
        let geom = pr.and_then(|p| p.child("prstGeom"));
        let name = geom.and_then(|g| g.att("prst")).unwrap_or(if is_line { "line" } else { "rect" });
        let path = pr.and_then(|p| p.child("custGeom")).and_then(|g| custom(g, &f)).or_else(|| preset(name, &f, geom));
        if let Some(path) = path.and_then(|p| p.transform(f.spin())) {
            let path = Arc::new(path);
            let shadow = pr.and_then(|p| p.child("effectLst")).is_some_and(|e| e.child("outerShdw").is_some());
            match fill {
                Some(FillKind::Picture(part)) => {
                    if let Some(img) = self.ctx.pkg.picture(&part, [0.0; 4]) {
                        self.page.items.push(Item::Image { x: f.x, y: f.y, w: f.w, h: f.h, img, rotate: f.rot });
                    }
                    if border.is_some() {
                        self.page.items.push(Item::Shape { path, fill: None, border, shadow: false });
                    }
                }
                Some(FillKind::Paint(p)) => self.page.items.push(Item::Shape { path, fill: Some(p), border, shadow }),
                None if border.is_some() => self.page.items.push(Item::Shape { path, fill: None, border, shadow: false }),
                None => {}
            }
        }
        let Some(tx) = sp.child("txBody") else { return };
        let mut levels = match ph.map(|p| p.0) {
            Some("title" | "ctrTitle") => self.title.clone(),
            Some("body" | "subTitle" | "obj") => self.body.clone(),
            Some(_) | None => self.other.clone(),
        };
        if let Some((c, _)) = style.and_then(|s| s.child("fontRef")).and_then(|r| self.ctx.theme.drawing_colour(r, None)) {
            levels.iter_mut().for_each(|l| l.colour = Some(c));
        }
        // Master first, then layout, then the shape itself.
        for i in inherited.iter().rev() {
            levels = self.ctx.levels(i.child("txBody").and_then(|t| t.child("lstStyle")), levels);
        }
        levels = self.ctx.levels(tx.child("lstStyle"), levels);
        // SmartArt gives its text a box of its own.
        let f = sp.child("txXfrm").and_then(frame).map(|t| space.apply(t)).unwrap_or(f);
        let body: Vec<Node> = std::iter::once(tx.child("bodyPr")).chain(inherited.iter().map(|i| i.child("txBody").and_then(|t| t.child("bodyPr")))).flatten().collect();
        self.text_box(tx, rels, &body, &levels, f);
    }

    fn paragraphs(&mut self, tx: Node, rels: &Rels, levels: &Levels, scale: f32, squeeze: f32) -> Vec<Block> {
        let mut out = Vec::new();
        let mut counters = [0i32; 9];
        for p in tx.kids("p") {
            let ppr = p.child("pPr");
            let li = ppr.and_then(|x| x.num("lvl")).unwrap_or(0.0).clamp(0.0, 8.0) as usize;
            let mut l = levels[li].clone();
            if let Some(x) = ppr {
                l = l.over(&self.ctx.level(x));
            }
            let style = |l: &Level| CharStyle {
                font: l.font.as_deref().or(self.ctx.theme.minor.as_deref()).map(Rc::from),
                size: l.size.unwrap_or(18.0) * scale,
                bold: l.bold.unwrap_or(false),
                italic: l.italic.unwrap_or(false),
                underline: l.underline.unwrap_or(false),
                color: l.colour.unwrap_or_else(|| self.ctx.theme.colour("tx1").unwrap_or(0)),
                caps: l.caps.unwrap_or(false),
                ..Default::default()
            };
            let mut inlines = Vec::new();
            for r in p.children().filter(|n| n.is_element()) {
                let mut rl = l.clone();
                let mut st = match r.child("rPr") {
                    Some(rp) => {
                        self.ctx.run_into(rp, &mut rl);
                        let mut st = style(&rl);
                        st.strike = rp.att("strike").is_some_and(|s| s != "noStrike");
                        let b = rp.num("baseline").unwrap_or(0.0);
                        st.vert = if b > 0.0 { 1 } else if b < 0.0 { -1 } else { 0 };
                        st.highlight = rp.child("highlight").and_then(|h| self.ctx.theme.drawing_colour(h, None)).map(|c| c.0);
                        if rp.child("hlinkClick").is_some_and(|h| h.att("id").is_some_and(|i| rels.contains_key(i))) {
                            st.color = self.ctx.theme.colour("hlink").unwrap_or(st.color);
                            st.underline = true;
                        }
                        st
                    }
                    None => style(&rl),
                };
                match r.tag_name().name() {
                    "m" | "AlternateContent" | "oMath" | "oMathPara" => {
                        let Some(m) = (if r.tag_name().name().starts_with("oMath") { Some(r) } else { r.find("oMathPara").or(r.find("oMath")) }) else { continue };
                        // Equations take their size and colour from their first run.
                        if let Some(rp) = m.descendants().find(|d| d.is_element() && d.tag_name().name() == "rPr" && d.att("sz").is_some()) {
                            self.ctx.run_into(rp, &mut rl);
                            st = style(&rl);
                        }
                        if let Some(d) = super::math::layout(m, &st, &mut Layouter::new(self.fs)) {
                            inlines.push(Inline::Word(Rc::new(d), st));
                        }
                    }
                    "r" => inlines.push(Inline::Text(r.child("t").and_then(|t| t.text()).unwrap_or("").to_string(), st)),
                    "br" => inlines.push(Inline::Text("\n".into(), st)),
                    "fld" => {
                        let t = if r.att("type") == Some("slidenum") { self.number.to_string() } else { r.child("t").and_then(|t| t.text()).unwrap_or("").to_string() };
                        st.underline = false;
                        inlines.push(Inline::Text(t, st));
                    }
                    _ => {}
                }
            }
            let blank = inlines.iter().all(|i| matches!(i, Inline::Text(t, _) if t.trim().is_empty()));
            if inlines.is_empty() {
                let mut e = l.clone();
                if let Some(x) = p.child("endParaRPr") {
                    self.ctx.run_into(x, &mut e);
                }
                inlines.push(Inline::Text(String::new(), style(&e)));
            }
            let first_style = inlines.iter().find_map(|i| if let Inline::Text(_, s) = i { Some(s.clone()) } else { None }).unwrap_or_default();
            let size = first_style.size;
            let gap = |v: Option<f32>| v.map(|v| if v < 0.0 { -v * size * 1.2 } else { v * scale }).unwrap_or(0.0) * squeeze;
            let marker = if blank {
                None
            } else if let Some(a) = &l.auto {
                counters[li] += 1;
                counters[li + 1..].fill(0);
                let fmt = if a.starts_with("alphaLc") { "lowerLetter" } else if a.starts_with("alphaUc") { "upperLetter" } else if a.starts_with("romanLc") { "lowerRoman" } else if a.starts_with("romanUc") { "upperRoman" } else { "decimal" };
                let start = ppr.and_then(|x| x.child("buAutoNum")).and_then(|b| b.num("startAt")).unwrap_or(1.0) as i32 - 1;
                let n = number_text(counters[li] + start, fmt);
                Some(if a.ends_with("ParenBoth") { format!("({n})") } else if a.ends_with("ParenR") { format!("{n})") } else if a.ends_with("Plain") { n } else { format!("{n}.") })
            } else {
                counters[li..].fill(0);
                l.bullet.clone().filter(|b| !b.is_empty())
            };
            let marker = marker.map(|m| (m, CharStyle { font: None, underline: false, highlight: None, color: l.bullet_colour.unwrap_or(first_style.color), ..first_style.clone() }));
            out.push(Block::Para(Para {
                inlines,
                align: l.align.unwrap_or_default(),
                left: l.left.unwrap_or(0.0) * scale.max(0.6),
                first: l.first.unwrap_or(0.0) * scale.max(0.6),
                before: gap(l.before),
                after: gap(l.after),
                line: match l.line {
                    Some(v) if v < 0.0 => LineHeight::Exact(-v * scale),
                    Some(v) => LineHeight::Multiple(v * squeeze),
                    None => LineHeight::Multiple(squeeze),
                },
                marker,
                ..Default::default()
            }));
        }
        out
    }

    fn text_box(&mut self, tx: Node, rels: &Rels, body: &[Node], levels: &Levels, f: Frame) {
        let get = |a: &str, d: f32| body.iter().find_map(|b| b.num(a)).map(emu).unwrap_or(d);
        let (li, ti, ri, bi) = (get("lIns", 7.2), get("tIns", 3.6), get("rIns", 7.2), get("bIns", 3.6));
        let anchor = body.iter().find_map(|b| b.att("anchor")).unwrap_or("t");
        let vertical = body.iter().find_map(|b| b.att("vert")).filter(|v| *v != "horz");
        let wrap = body.iter().find_map(|b| b.att("wrap")) != Some("none");
        // "Shrink text on overflow" stores how far PowerPoint shrank it.
        let fit = body.first().and_then(|b| b.child("normAutofit"));
        let scale = fit.and_then(|n| n.num("fontScale")).map(|v| v / 100_000.0).unwrap_or(1.0);
        let squeeze = 1.0 - fit.and_then(|n| n.num("lnSpcReduction")).map(|v| v / 100_000.0).unwrap_or(0.0);
        let (bw, bh) = if vertical.is_some() { (f.h, f.w) } else { (f.w, f.h) };
        let blocks = self.paragraphs(tx, rels, levels, scale, squeeze);
        let width = if wrap { (bw - li - ri).max(10.0) } else { 4000.0 };
        let mut frags = Vec::new();
        Layouter::new(self.fs).blocks(&blocks, width, &mut frags);
        let mut items = Vec::new();
        let mut y = 0.0;
        for (i, fr) in frags.into_iter().enumerate() {
            y += if i == 0 { 0.0 } else { fr.gap() };
            for mut it in fr.items {
                it.shift(0.0, y);
                items.push(it);
            }
            y += fr.h;
        }
        // Space after the last paragraph doesn't push the text up.
        if let Some(Block::Para(p)) = blocks.last() {
            y -= p.after;
        }
        let top = match anchor {
            "ctr" => ti + (bh - ti - bi - y) / 2.0,
            "b" => bh - bi - y,
            _ => ti,
        };
        // Without wrapping, centred text is centred on the box.
        let dx = if wrap {
            li
        } else {
            let align = blocks.iter().find_map(|b| if let Block::Para(p) = b { Some(p.align) } else { None }).unwrap_or_default();
            match align {
                Align::Center => (bw - width) / 2.0,
                Align::Right => bw - ri - width,
                _ => li,
            }
        };
        let upright = body.first().is_some_and(|b| matches!(b.att("upright"), Some("1" | "true")));
        let angle = match vertical {
            Some("vert270") => 270.0,
            Some(_) => 90.0,
            None => 0.0,
        } + if upright { 0.0 } else { f.rot + if f.flip_v { 180.0 } else { 0.0 } };
        // Laid out in a box with the same middle, then turned around it.
        let (x, y) = (f.x + (f.w - bw) / 2.0, f.y + (f.h - bh) / 2.0);
        items.iter_mut().for_each(|it| it.shift(x + dx, y + top));
        if angle.rem_euclid(360.0) > 0.5 && angle.rem_euclid(360.0) < 359.5 {
            if !items.is_empty() {
                self.page.items.push(Item::Turned { items, angle, cx: f.x + f.w / 2.0, cy: f.y + f.h / 2.0 });
            }
        } else {
            self.page.items.append(&mut items);
        }
    }

    fn picture(&mut self, n: Node, rels: &Rels, space: Space, parents: &[&Document]) {
        let pr = n.child("spPr");
        let f = pr.and_then(|p| p.child("xfrm")).and_then(frame).or_else(|| ph_of(n).and_then(|p| parents.iter().find_map(|d| find_ph(d, p)?.child("spPr")?.child("xfrm").and_then(frame))));
        let Some(f) = f else { return };
        let f = space.apply(f);
        let bf = n.child("blipFill");
        let crop = bf.and_then(|b| b.child("srcRect")).map(|c| [c.num("l"), c.num("t"), c.num("r"), c.num("b")].map(|v| (v.unwrap_or(0.0) / 100_000.0).clamp(0.0, 0.95))).unwrap_or([0.0; 4]);
        let part = bf.and_then(|b| b.child("blip")).and_then(|b| b.att("embed")).and_then(|id| rels.get(id));
        match part.and_then(|(p, _)| self.ctx.pkg.picture(p, crop)) {
            Some(img) => self.page.items.push(Item::Image { x: f.x, y: f.y, w: f.w, h: f.h, img, rotate: f.rot }),
            None => self.labelled_box(f, "Picture"),
        }
        if let Some(ln) = pr.and_then(|p| p.child("ln")) {
            if let (Some(Some(FillKind::Paint(Fill::Solid(color, _)))), Some(path)) = (self.ctx.fill(ln, rels, None), super::scene::rect_path(f.x, f.y, f.w, f.h)) {
                self.page.items.push(Item::Shape { path, fill: None, border: Some(Border { color, width: ln.num("w").map(emu).unwrap_or(0.75), dash: 0 }), shadow: false });
            }
        }
    }

    fn labelled_box(&mut self, f: Frame, label: &str) {
        if let Some(path) = super::scene::rect_path(f.x, f.y, f.w, f.h) {
            self.page.items.push(Item::Shape { path, fill: Some(Fill::Solid(0xF2F2F2, 1.0)), border: Some(Border { color: 0xBFBFBF, width: 0.75, dash: 1 }), shadow: false });
        }
        let st = CharStyle { size: 14.0, color: 0x7F7F7F, ..Default::default() };
        let (lines, h) = Layouter::new(self.fs).text(&[(label.to_string(), st)], f.w.max(20.0), Align::Center, LineHeight::Multiple(1.0), true);
        for (_, items) in lines {
            for mut it in items {
                it.shift(f.x, f.y + (f.h - h) / 2.0);
                self.page.items.push(it);
            }
        }
    }

    fn graphic(&mut self, n: Node, rels: &Rels, space: Space) {
        let Some(f) = n.child("xfrm").and_then(frame) else { return };
        let f = space.apply(f);
        let data = n.child("graphic").and_then(|g| g.child("graphicData"));
        if let Some(t) = data.and_then(|d| d.child("tbl")) {
            return self.table(t, rels, f);
        }
        // Charts and embedded objects usually carry a picture of themselves.
        if let Some(img) = data.and_then(|d| d.find("blip")).and_then(|b| b.att("embed")).and_then(|id| rels.get(id)).and_then(|(p, _)| self.ctx.pkg.picture(p, [0.0; 4])) {
            self.page.items.push(Item::Image { x: f.x, y: f.y, w: f.w, h: f.h, img, rotate: 0.0 });
            return;
        }
        let chart = data.and_then(|d| d.find("chart")).and_then(|c| c.att("id")).and_then(|id| rels.get(id)).and_then(|(p, _)| self.ctx.pkg.text(p)).and_then(|x| super::chart::Chart::parse(&x, &self.ctx.theme));
        if let Some(c) = chart {
            let items = c.draw(&mut Layouter::new(self.fs), &self.ctx.theme, f.w, f.h);
            self.page.items.extend(items.into_iter().map(|mut i| {
                i.shift(f.x, f.y);
                i
            }));
            return;
        }
        if let Some(r) = data.and_then(|d| d.find("relIds")) {
            if self.smart_art(r, rels, f) {
                return;
            }
        }
        let uri = data.and_then(|d| d.att("uri")).unwrap_or("");
        self.labelled_box(f, if uri.contains("chart") { "Chart" } else if uri.contains("diagram") { "Diagram" } else { "Object" });
    }

    /// Office keeps a drawn copy of every SmartArt diagram next to its data.
    fn smart_art(&mut self, ids: Node, rels: &Rels, f: Frame) -> bool {
        let Some(data_part) = ids.att("dm").and_then(|id| rels.get(id)).map(|r| r.0.clone()) else { return false };
        let Some(data) = self.ctx.pkg.text(&data_part) else { return false };
        let Ok(data) = Document::parse(&data) else { return false };
        let drawn = data
            .root_element()
            .find("dataModelExt")
            .and_then(|e| e.att("relId"))
            .and_then(|id| rels.get(id))
            .map(|r| r.0.clone())
            .unwrap_or_else(|| data_part.replace("/data", "/drawing"));
        let space = Space { dx: f.x, dy: f.y, ..Space::ID };
        let before = self.page.items.len();
        if let Some(xml) = self.ctx.pkg.text(&drawn) {
            if let Ok(doc) = Document::parse(&xml) {
                if let Some(t) = doc.root_element().child("spTree") {
                    let own = self.ctx.pkg.rels(&drawn);
                    self.tree(t, &own, space, &[], false, None);
                }
            }
        }
        if self.page.items.len() > before {
            return true;
        }
        // No drawn copy (other programs leave it out): the texts in boxes.
        let texts: Vec<String> = data
            .root_element()
            .descendants()
            .filter(|p| p.is_element() && p.tag_name().name() == "pt" && matches!(p.att("type"), None | Some("node")))
            .map(|p| p.descendants().filter(|t| t.is_element() && t.tag_name().name() == "t").filter_map(|t| t.text()).collect::<String>())
            .filter(|t| !t.trim().is_empty())
            .take(40)
            .collect();
        if texts.is_empty() {
            return false;
        }
        let wide = f.w > f.h;
        let cols = if wide { (texts.len() as f32).sqrt().ceil().max(1.0) as usize } else { 1 };
        let rows = texts.len().div_ceil(cols);
        let (cw, ch) = (f.w / cols as f32, f.h / rows as f32);
        let accent = self.ctx.theme.colour("accent1").unwrap_or(0x4472C4);
        for (i, t) in texts.iter().enumerate() {
            let b = Frame { x: f.x + (i % cols) as f32 * cw + 4.0, y: f.y + (i / cols) as f32 * ch + 4.0, w: cw - 8.0, h: ch - 8.0, rot: 0.0, flip_h: false, flip_v: false };
            if let Some(path) = preset("roundRect", &b, None) {
                self.page.items.push(Item::Shape { path: Arc::new(path), fill: Some(Fill::Solid(accent, 1.0)), border: None, shadow: false });
            }
            let st = CharStyle { size: (b.h * 0.3).clamp(7.0, 16.0), color: 0xFFFFFF, ..Default::default() };
            let (lines, h) = Layouter::new(self.fs).text(&[(t.clone(), st)], (b.w - 8.0).max(10.0), Align::Center, LineHeight::Multiple(1.0), true);
            let mut y = b.y + (b.h - h) / 2.0;
            for (lh, items) in lines {
                for mut it in items {
                    it.shift(b.x + 4.0, y);
                    self.page.items.push(it);
                }
                y += lh;
            }
        }
        true
    }

    fn table(&mut self, t: Node, rels: &Rels, f: Frame) {
        let cols: Vec<f32> = t.child("tblGrid").map(|g| g.kids("gridCol").map(|c| emu(c.num("w").unwrap_or(0.0))).collect()).unwrap_or_default();
        let pr = t.child("tblPr");
        let flag = |a: &str| pr.and_then(|p| p.att(a)).is_some_and(|v| v == "1" || v == "true");
        let accent = self.ctx.theme.colour("accent1").unwrap_or(0x4472C4);
        let mut rows = Vec::new();
        let mut levels = self.other.clone();
        let base_colour = levels[0].colour;
        for (ri, r) in t.kids("tr").enumerate() {
            let head = ri == 0 && flag("firstRow");
            let mut cells = Vec::new();
            for c in r.kids("tc") {
                if c.att("hMerge").is_some() {
                    continue;
                }
                let tp = c.child("tcPr");
                // The default "Medium Style 2" look, unless the cell says otherwise.
                let shade = match tp.and_then(|p| self.ctx.fill(p, rels, None)) {
                    Some(Some(FillKind::Paint(Fill::Solid(v, _)))) => Some(v),
                    Some(_) => None,
                    None if head => Some(accent),
                    None if flag("bandRow") && (ri % 2 == 1) == flag("firstRow") => Some(blend(accent, 0xFFFFFF, 0.8)),
                    None if flag("bandRow") => Some(blend(accent, 0xFFFFFF, 0.9)),
                    None => None,
                };
                levels.iter_mut().for_each(|l| {
                    l.colour = if head { Some(0xFFFFFF) } else { base_colour };
                    l.bold = head.then_some(true);
                });
                let blocks = c.child("txBody").map(|tx| self.paragraphs(tx, rels, &levels, 1.0, 1.0)).unwrap_or_default();
                let side = |name: &str| match tp.and_then(|p| p.child(name)) {
                    Some(l) => match self.ctx.fill(l, rels, None) {
                        Some(Some(FillKind::Paint(Fill::Solid(v, _)))) => Some((v, l.num("w").map(emu).unwrap_or(1.0))),
                        _ => None,
                    },
                    None => Some((0xFFFFFF, 1.0)),
                };
                cells.push(Cell {
                    blocks,
                    span: c.num("gridSpan").unwrap_or(1.0) as usize,
                    merged: c.att("vMerge").is_some(),
                    shade,
                    borders: [side("lnT"), side("lnR"), side("lnB"), side("lnL")],
                    valign: match tp.and_then(|p| p.att("anchor")) {
                        Some("ctr") => 1,
                        Some("b") => 2,
                        _ => 0,
                    },
                    turn: match tp.and_then(|p| p.att("vert")) {
                        Some("vert270") => 270.0,
                        Some("vert" | "eaVert") => 90.0,
                        _ => 0.0,
                    },
                });
            }
            rows.push(Row { cells, min_height: emu(r.num("h").unwrap_or(0.0)) });
        }
        let table = Table { cols, rows, padding: (7.2, 3.6), ..Default::default() };
        let mut frags = Vec::new();
        Layouter::new(self.fs).blocks(&[Block::Table(table)], f.w.max(20.0), &mut frags);
        let mut y = f.y;
        for fr in frags {
            for mut it in fr.items {
                it.shift(f.x, y);
                self.page.items.push(it);
            }
            y += fr.h;
        }
    }
}

/// A drawing of a Word file, made with the same code as slides.
fn in_word(pkg: &Package, theme: &Theme, w: f32, h: f32, draw: impl FnOnce(&mut SlideBuilder) -> bool) -> Option<Drawing> {
    let ctx = Ctx { pkg, theme: theme.clone() };
    let levels: Levels = std::array::from_fn(|_| Level { size: Some(11.0), ..Default::default() });
    let mut fs = super::scene::fonts();
    let mut b = SlideBuilder { ctx: &ctx, fs: &mut fs, page: Page { width: w, height: h, background: Fill::Solid(0xFFFFFF, 1.0), items: vec![] }, number: 1, other: levels.clone(), title: levels.clone(), body: levels };
    let done = draw(&mut b);
    (done && !b.page.items.is_empty()).then(|| Drawing { items: b.page.items, w, up: h, down: 0.0 })
}

/// SmartArt in a Word file.
pub fn diagram(pkg: &Package, theme: &Theme, rels: &Rels, ids: Node, w: f32, h: f32) -> Option<Drawing> {
    in_word(pkg, theme, w, h, |b| b.smart_art(ids, rels, Frame { x: 0.0, y: 0.0, w, h, rot: 0.0, flip_h: false, flip_v: false }))
}

/// Shapes drawn in Word that stand in the text. Those with text inside are
/// handled by the caller.
pub fn word_shapes(pkg: &Package, theme: &Theme, rels: &Rels, d: Node, w: f32, h: f32) -> Option<Drawing> {
    let data = d.child("inline")?.find("graphicData")?;
    if data.find("txbxContent").is_some() {
        return None;
    }
    in_word(pkg, theme, w, h, |b| {
        b.tree(data, rels, Space::ID, &[], false, None);
        true
    })
}

pub fn read(path: &Path, fs: &mut FontSystem) -> Result<(Vec<Page>, bool), String> {
    let pkg = Package::open(path)?;
    let main = pkg.rels("").values().find(|(_, k)| k == "officeDocument").map(|(p, _)| p.clone()).unwrap_or_else(|| "ppt/presentation.xml".into());
    let xml = pkg.text(&main).ok_or("This presentation can't be read (it may be damaged or protected with a password).")?;
    let pres = Document::parse(&xml).map_err(|_| "This presentation is damaged.")?;
    let rels = pkg.rels(&main);
    let root = pres.root_element();
    let (w, h) = root.child("sldSz").map(|s| (emu(s.num("cx").unwrap_or(9_144_000.0)), emu(s.num("cy").unwrap_or(6_858_000.0)))).unwrap_or((720.0, 540.0));
    let ids: Vec<&str> = root.child("sldIdLst").map(|l| l.kids("sldId").filter_map(|s| s.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value())).collect()).unwrap_or_default();
    let load = |part: &str| pkg.text(part).map(|xml| Sheet { xml, rels: pkg.rels(part) });
    let via = |r: &Rels, kind: &str| r.values().find(|(_, k)| k == kind).map(|(p, _)| p.clone());
    let mut pages = Vec::new();
    for (i, id) in ids.iter().enumerate().take(MAX_SLIDES) {
        let Some(slide) = rels.get(*id).and_then(|(p, _)| load(p)) else { continue };
        let layout = via(&slide.rels, "slideLayout").and_then(|p| load(&p));
        let master = layout.as_ref().and_then(|l| via(&l.rels, "slideMaster")).and_then(|p| load(&p));
        let theme_xml = master.as_ref().and_then(|m| via(&m.rels, "theme")).and_then(|p| pkg.text(&p));
        let (sd, ld, md) = (parse(Some(&slide)), parse(layout.as_ref()), parse(master.as_ref()));
        let mut theme = theme_xml.map(|t| Theme::parse(&t)).unwrap_or_default();
        // The colour map says which theme colours "text 1" and friends are.
        let over = [&sd, &ld].iter().find_map(|d| d.root_element().child("clrMapOvr")?.child("overrideClrMapping"));
        if let Some(m) = over.or(md.root_element().child("clrMap")) {
            for a in m.attributes() {
                theme.map.insert(a.name().to_string(), a.value().to_string());
            }
        }
        let ctx = Ctx { pkg: &pkg, theme };
        let none = Rels::new();
        let lr = layout.as_ref().map(|l| &l.rels).unwrap_or(&none);
        let mr = master.as_ref().map(|m| &m.rels).unwrap_or(&none);
        let defaults = ctx.levels(root.child("defaultTextStyle"), Levels::default());
        let tx = md.root_element().child("txStyles");
        let text = |name: &str| ctx.levels(tx.and_then(|t| t.child(name)), defaults.clone());
        let (title, body, other) = (text("titleStyle"), text("bodyStyle"), text("otherStyle"));
        let bg = ctx.theme.colour("bg1").unwrap_or(0xFFFFFF);
        let mut b = SlideBuilder { ctx: &ctx, fs, page: Page { width: w, height: h, background: Fill::Solid(bg, 1.0), items: vec![] }, number: i + 1, other, title, body };
        ctx.background(&[(&sd, &slide.rels), (&ld, lr), (&md, mr)], &mut b.page);
        let tree = |d: &'_ Document| d.root_element().child("cSld").and_then(|c| c.child("spTree")).map(|n| n.id());
        let hidden = |d: &Document| d.root_element().att("showMasterSp") == Some("0");
        if let (Some(t), false) = (tree(&md), hidden(&sd) || hidden(&ld)) {
            b.tree(md.get_node(t).unwrap(), mr, Space::ID, &[], true, None);
        }
        if let (Some(t), false) = (tree(&ld), hidden(&sd)) {
            b.tree(ld.get_node(t).unwrap(), lr, Space::ID, &[&md], true, None);
        }
        if let Some(t) = tree(&sd) {
            b.tree(sd.get_node(t).unwrap(), &slide.rels, Space::ID, &[&ld, &md], false, None);
        }
        pages.push(b.page);
    }
    if pages.is_empty() {
        return Err("This presentation has no slides.".into());
    }
    let cut = ids.len() > MAX_SLIDES;
    Ok((pages, cut))
}
