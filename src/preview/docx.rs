//! Reads Word documents into a [`FlowDoc`]: styles, numbering, tables,
//! pictures, headers and footers.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use roxmltree::{Document, Node};

use super::flow::*;
use super::ooxml::*;
use super::scene::Rgb;

/// twentieths of a point
fn tw(v: f32) -> f32 {
    v / 20.0
}

#[derive(Clone, Default)]
struct ParaProps {
    align: Option<Align>,
    left: Option<f32>,
    right: Option<f32>,
    first: Option<f32>,
    before: Option<f32>,
    after: Option<f32>,
    line: Option<LineHeight>,
    num: Option<(i32, usize)>,
    keep_next: Option<bool>,
    page_break: Option<bool>,
    shade: Option<Option<Rgb>>,
    rule_below: Option<Option<Rgb>>,
    right_tab: Option<(f32, bool)>,
    contextual: Option<bool>,
    outline: bool,
}

#[derive(Clone, Default)]
struct RunProps {
    font: Option<String>,
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<Rgb>,
    highlight: Option<Option<Rgb>>,
    vert: Option<i8>,
    caps: Option<bool>,
    hidden: Option<bool>,
}

macro_rules! overlay {
    ($a:expr, $b:expr; $($f:ident)*) => { $( if $b.$f.is_some() { $a.$f = $b.$f.clone(); } )* };
}

impl ParaProps {
    fn over(mut self, o: &ParaProps) -> ParaProps {
        overlay!(self, o; align left right first before after line num keep_next page_break shade rule_below right_tab contextual);
        self.outline |= o.outline;
        self
    }
}

impl RunProps {
    fn over(mut self, o: &RunProps) -> RunProps {
        overlay!(self, o; font size bold italic underline strike color highlight vert caps hidden);
        self
    }
    fn style(&self) -> CharStyle {
        CharStyle {
            font: self.font.as_deref().map(Rc::from),
            size: self.size.unwrap_or(10.0),
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            strike: self.strike.unwrap_or(false),
            color: self.color.unwrap_or(0),
            highlight: self.highlight.flatten(),
            vert: self.vert.unwrap_or(0),
            caps: self.caps.unwrap_or(false),
        }
    }
}

type Edges = [Option<(Rgb, f32)>; 6]; // top, right, bottom, left, insideH, insideV

#[derive(Clone, Default)]
struct TableProps {
    borders: Option<Edges>,
    pad: Option<(f32, f32)>,
    first_row: Option<(RunProps, Option<Rgb>)>,
    band: Option<Rgb>,
}

#[derive(Clone, Default)]
struct StyleDef {
    based: Option<String>,
    para: ParaProps,
    run: RunProps,
    table: TableProps,
}

#[derive(Clone, Default)]
struct Level {
    fmt: String,
    text: String,
    start: i32,
    para: ParaProps,
    run: RunProps,
}

struct Reader<'p> {
    pkg: &'p Package,
    theme: Theme,
    default_para: ParaProps,
    default_run: RunProps,
    styles: HashMap<String, StyleDef>,
    normal: Option<String>,
    table_normal: Option<String>,
    numbering: HashMap<i32, (i32, Vec<Level>)>, // num id → (abstract id, levels)
    counters: HashMap<i32, Vec<i32>>,
    /// Page settings of the sections read so far.
    sections: Vec<(FlowDoc, bool)>,
}

fn on(n: Option<Node>) -> Option<bool> {
    n.map(|n| !matches!(n.att("val"), Some("0" | "false" | "off" | "none")))
}

fn border(n: Node) -> Option<(Rgb, f32)> {
    match n.att("val") {
        None | Some("nil" | "none") => None,
        _ => Some((n.att("color").and_then(hex).unwrap_or(0x000000), (n.num("sz").unwrap_or(4.0) / 8.0).clamp(0.25, 6.0))),
    }
}

fn shade(n: Option<Node>) -> Option<Option<Rgb>> {
    n.map(|s| s.att("fill").and_then(hex))
}

impl Reader<'_> {
    fn para_props(&self, n: Option<Node>) -> ParaProps {
        let mut p = ParaProps::default();
        let Some(n) = n else { return p };
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "jc" => {
                    p.align = Some(match c.att("val") {
                        Some("center") => Align::Center,
                        Some("right" | "end") => Align::Right,
                        Some("both" | "distribute") => Align::Justify,
                        _ => Align::Left,
                    })
                }
                "ind" => {
                    p.left = c.num("left").or(c.num("start")).map(tw).or(p.left);
                    p.right = c.num("right").or(c.num("end")).map(tw).or(p.right);
                    p.first = c.num("hanging").map(|h| -tw(h)).or(c.num("firstLine").map(tw)).or(p.first);
                }
                "spacing" => {
                    let auto = |a: &str| matches!(c.att(a), Some("1" | "true" | "on")).then_some(14.0);
                    p.before = auto("beforeAutospacing").or(c.num("before").map(tw));
                    p.after = auto("afterAutospacing").or(c.num("after").map(tw));
                    if let Some(l) = c.num("line") {
                        p.line = Some(match c.att("lineRule") {
                            Some("exact") => LineHeight::Exact(tw(l)),
                            Some("atLeast") => LineHeight::AtLeast(tw(l)),
                            _ => LineHeight::Multiple(l / 240.0),
                        });
                    }
                }
                "numPr" => {
                    let id = c.child("numId").and_then(|i| i.num("val")).unwrap_or(-1.0) as i32;
                    let lvl = c.child("ilvl").and_then(|i| i.num("val")).unwrap_or(0.0) as usize;
                    if id >= 0 {
                        p.num = Some((id, lvl));
                    }
                }
                "keepNext" => p.keep_next = on(Some(c)),
                "pageBreakBefore" => p.page_break = on(Some(c)),
                "contextualSpacing" => p.contextual = on(Some(c)),
                "shd" => p.shade = shade(Some(c)),
                "pBdr" => p.rule_below = c.child("bottom").map(|b| border(b).map(|b| b.0)),
                "outlineLvl" => p.outline = true,
                "tabs" => {
                    for t in c.kids("tab") {
                        if matches!(t.att("val"), Some("right" | "end")) {
                            p.right_tab = t.num("pos").map(|x| (tw(x), matches!(t.att("leader"), Some("dot" | "middleDot"))));
                        }
                    }
                }
                _ => {}
            }
        }
        p
    }

    fn run_props(&self, n: Option<Node>) -> RunProps {
        let mut r = RunProps::default();
        let Some(n) = n else { return r };
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "rFonts" => {
                    r.font = c
                        .att("asciiTheme")
                        .or(c.att("hAnsiTheme"))
                        .and_then(|t| if t.starts_with("major") { self.theme.major.clone() } else { self.theme.minor.clone() })
                        .or_else(|| c.att("ascii").or(c.att("hAnsi")).map(str::to_string))
                        .or(r.font);
                }
                "sz" => r.size = c.num("val").map(|v| v / 2.0),
                "b" => r.bold = on(Some(c)),
                "i" => r.italic = on(Some(c)),
                "u" => r.underline = on(Some(c)),
                "strike" | "dstrike" => r.strike = on(Some(c)),
                "caps" | "smallCaps" => r.caps = on(Some(c)),
                "vanish" => r.hidden = on(Some(c)),
                "color" => {
                    let base = c.att("themeColor").and_then(|t| self.theme.colour(t));
                    r.color = match base {
                        Some(mut v) => {
                            let frac = |a: &str| c.att(a).and_then(|s| u8::from_str_radix(s, 16).ok()).map(|b| b as f32 / 255.0);
                            if let Some(t) = frac("themeTint") {
                                v = blend(v, 0xFFFFFF, 1.0 - t);
                            }
                            if let Some(s) = frac("themeShade") {
                                v = blend(v, 0x000000, 1.0 - s);
                            }
                            Some(v)
                        }
                        None => match c.att("val") {
                            Some("auto") => Some(0),
                            v => v.and_then(hex),
                        },
                    };
                }
                "highlight" => r.highlight = Some(c.att("val").and_then(highlight_colour)),
                "shd" => {
                    if let Some(s) = shade(Some(c)).flatten() {
                        r.highlight = Some(Some(s));
                    }
                }
                "vertAlign" => {
                    r.vert = Some(match c.att("val") {
                        Some("superscript") => 1,
                        Some("subscript") => -1,
                        _ => 0,
                    })
                }
                _ => {}
            }
        }
        r
    }

    fn edges(n: Option<Node>) -> Option<Edges> {
        let n = n?;
        let side = |a: &str, b: &str| n.child(a).or(n.child(b)).and_then(border);
        Some([side("top", "top"), side("right", "end"), side("bottom", "bottom"), side("left", "start"), side("insideH", "insideH"), side("insideV", "insideV")])
    }

    fn table_props(&self, n: Option<Node>) -> TableProps {
        let Some(n) = n else { return TableProps::default() };
        let pad = n.child("tblCellMar").map(|m| {
            let g = |a: &str, b: &str| m.child(a).or(m.child(b)).and_then(|x| x.num("w")).map(tw);
            (g("left", "start").unwrap_or(5.4), g("top", "top").unwrap_or(0.0))
        });
        TableProps { borders: Self::edges(n.child("tblBorders")), pad, first_row: None, band: None }
    }

    fn load_styles(&mut self) {
        let Some(xml) = self.pkg.text("word/styles.xml") else { return };
        let Ok(doc) = Document::parse(&xml) else { return };
        let root = doc.root_element();
        if let Some(d) = root.child("docDefaults") {
            self.default_run = self.run_props(d.child("rPrDefault").and_then(|x| x.child("rPr")));
            self.default_para = self.para_props(d.child("pPrDefault").and_then(|x| x.child("pPr")));
        }
        for s in root.kids("style") {
            let Some(id) = s.att("styleId") else { continue };
            let is_default = matches!(s.att("default"), Some("1" | "true"));
            match s.att("type") {
                Some("paragraph") if is_default => self.normal = Some(id.into()),
                Some("table") if is_default => self.table_normal = Some(id.into()),
                _ => {}
            }
            let mut table = self.table_props(s.child("tblPr"));
            for c in s.kids("tblStylePr") {
                let fill = shade(c.child("tcPr").and_then(|t| t.child("shd"))).flatten();
                match c.att("type") {
                    Some("firstRow") => table.first_row = Some((self.run_props(c.child("rPr")), fill)),
                    Some("band1Horz") => table.band = fill,
                    _ => {}
                }
            }
            let def = StyleDef { based: s.child("basedOn").and_then(|b| b.att("val")).map(str::to_string), para: self.para_props(s.child("pPr")), run: self.run_props(s.child("rPr")), table };
            self.styles.insert(id.to_string(), def);
        }
    }

    /// The style with everything it is based on applied, oldest first.
    fn chain(&self, id: Option<&str>) -> (ParaProps, RunProps, TableProps) {
        let mut ids = Vec::new();
        let mut cur = id.map(str::to_string);
        while let Some(i) = cur {
            if ids.len() > 12 || ids.contains(&i) {
                break;
            }
            cur = self.styles.get(&i).and_then(|s| s.based.clone());
            ids.push(i);
        }
        let mut out = (ParaProps::default(), RunProps::default(), TableProps::default());
        for i in ids.iter().rev() {
            if let Some(s) = self.styles.get(i) {
                out.0 = out.0.over(&s.para);
                out.1 = out.1.over(&s.run);
                overlay!(out.2, s.table; borders pad first_row band);
            }
        }
        out
    }

    fn load_numbering(&mut self) {
        let Some(xml) = self.pkg.text("word/numbering.xml") else { return };
        let Ok(doc) = Document::parse(&xml) else { return };
        let mut abstracts: HashMap<i32, Vec<Level>> = HashMap::new();
        for a in doc.root_element().kids("abstractNum") {
            let levels = a
                .kids("lvl")
                .map(|l| Level {
                    fmt: l.child("numFmt").and_then(|f| f.att("val")).unwrap_or("decimal").into(),
                    text: l.child("lvlText").and_then(|f| f.att("val")).unwrap_or("").into(),
                    start: l.child("start").and_then(|f| f.num("val")).unwrap_or(1.0) as i32,
                    para: self.para_props(l.child("pPr")),
                    run: self.run_props(l.child("rPr")),
                })
                .collect();
            abstracts.insert(a.num("abstractNumId").unwrap_or(-1.0) as i32, levels);
        }
        for n in doc.root_element().kids("num") {
            let id = n.num("numId").unwrap_or(-1.0) as i32;
            let a = n.child("abstractNumId").and_then(|x| x.num("val")).unwrap_or(-1.0) as i32;
            let mut key = a;
            let mut levels = abstracts.get(&a).cloned().unwrap_or_default();
            for o in n.kids("lvlOverride") {
                if let (Some(l), Some(s)) = (o.num("ilvl"), o.child("startOverride").and_then(|s| s.num("val"))) {
                    if let Some(lv) = levels.get_mut(l as usize) {
                        lv.start = s as i32;
                        key = 100_000 + id; // restarts: counts on its own
                    }
                }
            }
            self.numbering.insert(id, (key, levels));
        }
    }

    fn marker(&mut self, num: i32, lvl: usize) -> Option<(String, Level)> {
        let (key, levels) = self.numbering.get(&num)?.clone();
        let level = levels.get(lvl)?.clone();
        let counts = self.counters.entry(key).or_default();
        while counts.len() <= lvl {
            let i = counts.len();
            counts.push(levels.get(i).map(|l| l.start).unwrap_or(1) - 1);
        }
        counts[lvl] += 1;
        counts.truncate(lvl + 1);
        if level.fmt == "bullet" {
            return Some((bullet_char(&level.text), level));
        }
        let mut text = level.text.clone();
        for (i, c) in counts.iter().enumerate() {
            // A higher level that never appeared shows its start value.
            let shown = (*c).max(levels.get(i).map(|l| l.start).unwrap_or(1).min(1));
            text = text.replace(&format!("%{}", i + 1), &number_text(shown, levels.get(i).map(|l| l.fmt.as_str()).unwrap_or("decimal")));
        }
        Some((text, level))
    }

    fn blocks(&mut self, parent: Node, rels: &Rels, base: &RunProps, out: &mut Vec<Block>) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "p" => self.para(n, rels, base, out),
                "tbl" => {
                    if let Some(t) = self.table(n, rels, base) {
                        out.push(Block::Table(t));
                    }
                }
                "sdt" => {
                    if let Some(c) = n.child("sdtContent") {
                        self.blocks(c, rels, base, out);
                    }
                }
                "ins" | "customXml" | "smartTag" => self.blocks(n, rels, base, out),
                _ => {}
            }
        }
    }

    fn para(&mut self, n: Node, rels: &Rels, base: &RunProps, out: &mut Vec<Block>) {
        let ppr = n.child("pPr");
        let style = ppr.and_then(|p| p.child("pStyle")).and_then(|s| s.att("val")).map(str::to_string).or_else(|| self.normal.clone());
        let (sp, sr, _) = self.chain(style.as_deref());
        let own = self.para_props(ppr);
        let num = own.num.or(sp.num).filter(|(id, _)| *id != 0);
        let mut props = self.default_para.clone().over(&sp);
        let run_base = self.default_run.clone().over(base).over(&sr);
        let mut marker = None;
        if let Some((text, level)) = num.and_then(|(id, l)| self.marker(id, l)) {
            props = props.over(&ParaProps { num: None, ..level.para.clone() });
            let mark_run = self.run_props(ppr.and_then(|p| p.child("rPr")));
            let mut st = run_base.clone().over(&mark_run).over(&level.run).style();
            if level.fmt == "bullet" {
                st.font = None; // symbol fonts were mapped to normal characters
            }
            st.underline = false;
            marker = Some((text, st));
        }
        let props = props.over(&own);
        let mut p = Para {
            align: props.align.unwrap_or_default(),
            left: props.left.unwrap_or(0.0),
            right: props.right.unwrap_or(0.0),
            first: props.first.unwrap_or(0.0),
            before: props.before.unwrap_or(0.0),
            after: props.after.unwrap_or(0.0),
            line: props.line.unwrap_or(LineHeight::Multiple(1.0)),
            marker,
            keep_next: props.keep_next.unwrap_or(false),
            page_break: props.page_break.unwrap_or(false),
            shade: props.shade.flatten(),
            rule_below: props.rule_below.flatten(),
            right_tab: props.right_tab,
            ..Default::default()
        };
        // Contextual spacing: no gaps between items of the same list.
        if props.contextual == Some(true) {
            let next_style = n.next_siblings().skip(1).find(|s| s.is_element()).and_then(|s| s.child("pPr")).and_then(|p| p.child("pStyle")).and_then(|s| s.att("val")).map(str::to_string).or_else(|| self.normal.clone());
            let prev_style = n.prev_siblings().skip(1).find(|s| s.is_element()).and_then(|s| s.child("pPr")).and_then(|p| p.child("pStyle")).and_then(|s| s.att("val")).map(str::to_string).or_else(|| self.normal.clone());
            if next_style == style {
                p.after = 0.0;
            }
            if prev_style == style {
                p.before = 0.0;
            }
        }
        let mut boxes = Vec::new();
        let mut field = FieldState::default();
        self.runs(n, rels, &run_base, &mut p.inlines, &mut boxes, &mut field);
        // Equations on a line of their own are centred.
        if n.child("oMathPara").is_some() && !p.inlines.iter().any(|i| matches!(i, Inline::Text(t, _) if !t.trim().is_empty())) {
            p.align = match n.child("oMathPara").and_then(|m| m.child("oMathParaPr")).and_then(|m| m.child("jc")).and_then(|j| j.att("val")) {
                Some("left") => Align::Left,
                Some("right") => Align::Right,
                _ => Align::Center,
            };
        }
        if p.inlines.is_empty() {
            // Keep the height of empty paragraphs.
            let mark = self.run_props(ppr.and_then(|p| p.child("rPr")));
            p.inlines.push(Inline::Text(String::new(), run_base.over(&mark).style()));
        }
        out.push(Block::Para(p));
        out.append(&mut boxes);
        // These settings belong to everything since the last such paragraph.
        if let Some(s) = ppr.and_then(|p| p.child("sectPr")) {
            let sect = self.section(s, rels);
            out.push(Block::Section(self.sections.len()));
            self.sections.push(sect);
        }
    }

    fn runs(&mut self, parent: Node, rels: &Rels, base: &RunProps, out: &mut Vec<Inline>, boxes: &mut Vec<Block>, field: &mut FieldState) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "r" => self.run(n, rels, base, out, boxes, field),
                "hyperlink" | "ins" | "smartTag" | "customXml" => self.runs(n, rels, base, out, boxes, field),
                "sdt" => {
                    if let Some(c) = n.child("sdtContent") {
                        self.runs(c, rels, base, out, boxes, field);
                    }
                }
                "fldSimple" => {
                    let code = n.att("instr").unwrap_or("").trim().to_uppercase();
                    if let Some(c) = page_field(&code) {
                        out.push(Inline::Text(c.to_string(), base.style()));
                    } else {
                        self.runs(n, rels, base, out, boxes, field);
                    }
                }
                "oMath" | "oMathPara" => {
                    let st = base.style();
                    match super::math::layout(n, &st, &mut Layouter::new(&mut super::scene::fonts())) {
                        Some(d) => out.push(Inline::Word(Rc::new(d), st)),
                        None => out.push(Inline::Text(super::math::plain(n), st)),
                    }
                }
                _ => {}
            }
        }
    }

    fn run(&mut self, r: Node, rels: &Rels, base: &RunProps, out: &mut Vec<Inline>, boxes: &mut Vec<Block>, field: &mut FieldState) {
        let rpr = r.child("rPr");
        let char_style = rpr.and_then(|p| p.child("rStyle")).and_then(|s| s.att("val"));
        let props = base.clone().over(&self.chain(char_style).1).over(&self.run_props(rpr));
        if props.hidden == Some(true) {
            return;
        }
        let style = props.style();
        let push = |out: &mut Vec<Inline>, t: &str| match out.last_mut() {
            Some(Inline::Text(s, st)) if *st == style => s.push_str(t),
            _ => out.push(Inline::Text(t.to_string(), style.clone())),
        };
        for c in r.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "fldChar" => match c.att("fldCharType") {
                    Some("begin") => field.stack.push((String::new(), false)),
                    Some("separate") => {
                        if let Some((code, shown)) = field.stack.last_mut() {
                            if let Some(ch) = page_field(&code.trim().to_uppercase()) {
                                push(out, &ch.to_string());
                                field.drawn = true;
                                // The stored result is replaced by the live one.
                                *shown = false;
                            } else {
                                *shown = true;
                            }
                        }
                    }
                    Some("end") => {
                        // Never calculated by Word: there is no stored result.
                        if let Some((code, false)) = field.stack.pop() {
                            if let Some(ch) = page_field(&code.trim().to_uppercase()).filter(|_| !field.drawn) {
                                push(out, &ch.to_string());
                            }
                        }
                        field.drawn = false;
                    }
                    _ => {}
                },
                "instrText" => {
                    if let Some((code, _)) = field.stack.last_mut() {
                        code.push_str(c.text().unwrap_or(""));
                    }
                }
                _ if field.stack.iter().any(|(_, shown)| !shown) => {}
                "t" => push(out, c.text().unwrap_or("")),
                "tab" | "ptab" => push(out, "\t"),
                "noBreakHyphen" => push(out, "\u{2011}"),
                "sym" => {
                    let ch = c.att("char").and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32).unwrap_or('•');
                    push(out, &bullet_char(&ch.to_string()));
                }
                "br" | "cr" => {
                    if c.att("type") == Some("page") {
                        out.push(Inline::PageBreak);
                    } else if c.att("type") != Some("column") {
                        push(out, "\n");
                    }
                }
                "drawing" | "pict" | "object" => self.drawing(c, rels, base, out, boxes),
                // Newer chart kinds come with a picture for other programs.
                "AlternateContent" if c.child("Choice").and_then(|x| x.att("Requires")).is_some_and(|r| r.starts_with("cx")) => {
                    if let Some(d) = c.child("Fallback").and_then(|x| x.child("drawing").or(x.child("pict"))) {
                        self.drawing(d, rels, base, out, boxes);
                    }
                }
                "AlternateContent" => {
                    if let Some(d) = c.child("Choice").and_then(|x| x.child("drawing")).or_else(|| c.child("Fallback").and_then(|x| x.child("pict"))) {
                        self.drawing(d, rels, base, out, boxes);
                    }
                }
                _ => {}
            }
        }
    }

    fn drawing(&mut self, d: Node, rels: &Rels, base: &RunProps, out: &mut Vec<Inline>, boxes: &mut Vec<Block>) {
        let extent = d.find("extent").map(|e| (emu(e.num("cx").unwrap_or(0.0)), emu(e.num("cy").unwrap_or(0.0))));
        // Old-style shapes carry their size in a CSS string.
        let css = || {
            let style = d.find("shape")?.att("style")?.to_string();
            let get = |k: &str| style.split(';').find_map(|p| p.trim().strip_prefix(k)?.strip_prefix(':')?.trim_end_matches("pt").parse::<f32>().ok());
            Some((get("width")?, get("height")?))
        };
        let pics: Vec<Node> = d.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "blip" | "imagedata")).collect();
        for b in &pics {
            let Some((part, _)) = b.att("embed").or(b.att("id")).and_then(|id| rels.get(id)) else { continue };
            // Grouped pictures have their own size.
            let own = if pics.len() > 1 { b.ancestors().find(|a| a.tag_name().name() == "pic").and_then(|p| p.find("ext").filter(|e| e.att("cx").is_some())).map(|e| (emu(e.num("cx").unwrap_or(0.0)), emu(e.num("cy").unwrap_or(0.0)))) } else { None };
            let crop = b.parent().and_then(|p| p.child("srcRect")).map(|c| [c.num("l"), c.num("t"), c.num("r"), c.num("b")].map(|v| v.unwrap_or(0.0).max(0.0) / 100_000.0)).unwrap_or([0.0; 4]);
            let Some(pic) = self.pkg.picture(part, crop) else {
                out.push(Inline::Text("[picture]".into(), CharStyle { color: 0x808080, ..base.style() }));
                continue;
            };
            let (w, h) = own.or(extent).or_else(css).filter(|(w, h)| *w > 1.0 && *h > 1.0).unwrap_or((pic.pix.width() as f32 * 0.75, pic.pix.height() as f32 * 0.75));
            out.push(Inline::Image(pic, w, h));
        }
        let (w, h) = extent.unwrap_or((360.0, 200.0));
        if let Some(c) = d.find("chart").filter(|c| c.att("id").is_some()) {
            let drawn = c.att("id").and_then(|id| rels.get(id)).and_then(|(part, _)| super::chart::figure(self.pkg, part, &self.theme, w, h));
            match drawn {
                Some(f) => out.push(Inline::Figure(Rc::new(f))),
                None => boxes.push(placeholder("Chart", h)),
            }
        } else if let Some(r) = d.find("relIds").filter(|_| pics.is_empty()) {
            let drawn = super::pptx::diagram(self.pkg, &self.theme, rels, r, w, h);
            match drawn {
                Some(f) => out.push(Inline::Figure(Rc::new(f))),
                None => boxes.push(placeholder("Diagram", h)),
            }
        } else if pics.is_empty() {
            // Word's own shapes, without or with text in them.
            if let Some(f) = super::pptx::word_shapes(self.pkg, &self.theme, rels, d, w, h) {
                out.push(Inline::Figure(Rc::new(f)));
            }
        }
        for t in d.descendants().filter(|n| n.is_element() && n.tag_name().name() == "txbxContent") {
            let mut inner = Vec::new();
            self.blocks(t, rels, base, &mut inner);
            let w = extent.map(|e| e.0).unwrap_or(200.0);
            let line = Some((0xA0A0A0, 0.5));
            boxes.push(Block::Table(Table { cols: vec![w], rows: vec![Row { cells: vec![Cell { blocks: inner, span: 1, borders: [line; 4], ..Default::default() }], min_height: 0.0 }], padding: (7.2, 3.6), ..Default::default() }));
        }
    }

    fn table(&mut self, n: Node, rels: &Rels, base: &RunProps) -> Option<Table> {
        let pr = n.child("tblPr");
        let style = pr.and_then(|p| p.child("tblStyle")).and_then(|s| s.att("val")).map(str::to_string).or_else(|| self.table_normal.clone());
        let (spara, srun, stable) = self.chain(style.as_deref());
        let own = self.table_props(pr);
        let edges = own.borders.or(stable.borders).unwrap_or_default();
        let pad = own.pad.or(stable.pad).unwrap_or((5.4, 0.0));
        let look = pr.and_then(|p| p.child("tblLook"));
        let first_row_on = look.map(|l| l.att("firstRow").map(|v| v != "0").unwrap_or_else(|| l.att("val").and_then(|v| u32::from_str_radix(v, 16).ok()).is_some_and(|v| v & 0x20 != 0))).unwrap_or(false);
        let banding = look.map(|l| l.att("noHBand").map(|v| v == "0").unwrap_or_else(|| l.att("val").and_then(|v| u32::from_str_radix(v, 16).ok()).is_some_and(|v| v & 0x200 == 0))).unwrap_or(false);
        let cols: Vec<f32> = n.child("tblGrid").map(|g| g.kids("gridCol").map(|c| tw(c.num("w").unwrap_or(0.0))).collect()).unwrap_or_default();
        let rows_xml: Vec<Node> = n.children().filter(|r| r.is_element()).flat_map(|r| if r.tag_name().name() == "sdt" { r.descendants().filter(|x| x.tag_name().name() == "tr").collect::<Vec<_>>() } else if r.tag_name().name() == "tr" { vec![r] } else { vec![] }).take(3000).collect();
        let last_row = rows_xml.len().saturating_sub(1);
        let ncols = cols.len().max(1);
        let mut rows = Vec::new();
        for (ri, r) in rows_xml.iter().enumerate() {
            let head = ri == 0 && first_row_on;
            let run_base = {
                let b = base.clone().over(&srun);
                match (&stable.first_row, head) {
                    (Some((fr, _)), true) => b.over(fr),
                    _ => b,
                }
            };
            let min_height = r.child("trPr").and_then(|p| p.child("trHeight")).and_then(|h| h.num("val")).map(tw).unwrap_or(0.0);
            let mut cells = Vec::new();
            let mut col = r.child("trPr").and_then(|p| p.child("gridBefore")).and_then(|g| g.num("val")).unwrap_or(0.0) as usize;
            if col > 0 {
                cells.push(Cell { span: col, ..Default::default() });
            }
            for tc in r.descendants().filter(|c| c.is_element() && c.tag_name().name() == "tc" && c.ancestors().skip(1).find(|a| a.tag_name().name() == "tr") == Some(*r)) {
                let tp = tc.child("tcPr");
                let span = tp.and_then(|p| p.child("gridSpan")).and_then(|g| g.num("val")).unwrap_or(1.0).max(1.0) as usize;
                let merged = tp.and_then(|p| p.child("vMerge")).is_some_and(|v| v.att("val") != Some("restart"));
                let mut fill = shade(tp.and_then(|p| p.child("shd"))).flatten();
                if fill.is_none() && head {
                    fill = stable.first_row.as_ref().and_then(|f| f.1);
                } else if fill.is_none() && banding && (ri - first_row_on as usize * (ri > 0) as usize) % 2 == 0 {
                    fill = stable.band;
                }
                let o = Self::edges(tp.and_then(|p| p.child("tcBorders")));
                let pick = |i: usize, outer: bool, inner: usize| {
                    if let Some(o) = &o {
                        let explicit = tp.and_then(|p| p.child("tcBorders")).is_some_and(|b| [["top", "top"], ["right", "end"], ["bottom", "bottom"], ["left", "start"]][i].iter().any(|s| b.child(s).is_some()));
                        if explicit {
                            return o[i];
                        }
                    }
                    if outer { edges[i] } else { edges[inner] }
                };
                let borders = [pick(0, ri == 0, 4), pick(1, col + span >= ncols, 5), pick(2, ri == last_row, 4), pick(3, col == 0, 5)];
                let mut blocks = Vec::new();
                let saved = self.default_para.clone();
                self.default_para = self.default_para.clone().over(&spara);
                self.blocks(tc, rels, &run_base, &mut blocks);
                self.default_para = saved;
                let valign = match tp.and_then(|p| p.child("vAlign")).and_then(|v| v.att("val")) {
                    Some("center") => 1,
                    Some("bottom") => 2,
                    _ => 0,
                };
                let turn = match tp.and_then(|p| p.child("textDirection")).and_then(|v| v.att("val")) {
                    Some("btLr") => 270.0,
                    Some("tbRl" | "tbRlV" | "tbLrV") => 90.0,
                    _ => 0.0,
                };
                cells.push(Cell { blocks, span, merged, shade: fill, borders, valign, turn });
                col += span;
            }
            rows.push(Row { cells, min_height });
        }
        if rows.is_empty() {
            return None;
        }
        let align = match pr.and_then(|p| p.child("jc")).and_then(|j| j.att("val")) {
            Some("center") => Align::Center,
            Some("right" | "end") => Align::Right,
            _ => Align::Left,
        };
        let indent = pr.and_then(|p| p.child("tblInd")).and_then(|i| i.num("w")).map(tw).unwrap_or(0.0);
        Some(Table { cols, rows, align, indent, padding: pad })
    }

    /// Page size, margins, headers and footers; and whether the section
    /// starts on the page where the one before ended.
    fn section(&mut self, s: Node, rels: &Rels) -> (FlowDoc, bool) {
        let mut d = FlowDoc::default();
        let setup = &mut d.setup;
        if let Some(z) = s.child("pgSz") {
            setup.width = z.num("w").map(tw).unwrap_or(setup.width).clamp(100.0, 3000.0);
            setup.height = z.num("h").map(tw).unwrap_or(setup.height).clamp(100.0, 3000.0);
        }
        if let Some(m) = s.child("pgMar") {
            let g = |a: &str, d: f32| m.num(a).map(|v| tw(v).abs()).unwrap_or(d);
            setup.margins = [g("top", 72.0), g("right", 72.0), g("bottom", 72.0), g("left", 72.0)];
            setup.header_at = g("header", 36.0);
            setup.footer_at = g("footer", 36.0);
        }
        // Without one of its own, a section has the header of the one before.
        let before = self.sections.last().map(|(d, _)| (d.header.clone(), d.footer.clone())).unwrap_or_default();
        d.header = if s.child("headerReference").is_some() { self.furniture(s, "headerReference", rels) } else { before.0 };
        d.footer = if s.child("footerReference").is_some() { self.furniture(s, "footerReference", rels) } else { before.1 };
        d.title_page = on(s.child("titlePg")) == Some(true);
        d.first_number = s.child("pgNumType").and_then(|n| n.num("start")).map(|n| n as usize);
        (d, s.child("type").and_then(|t| t.att("val")) == Some("continuous"))
    }

    fn furniture(&mut self, sect: Node, kind: &'static str, rels: &Rels) -> Vec<Block> {
        let refs: Vec<Node> = sect.kids(kind).collect();
        let Some(r) = refs.iter().find(|r| r.att("type") == Some("default")).or(refs.first()) else { return vec![] };
        let Some((part, _)) = r.att("id").and_then(|id| rels.get(id)) else { return vec![] };
        let Some(xml) = self.pkg.text(part) else { return vec![] };
        let Ok(doc) = Document::parse(&xml) else { return vec![] };
        let part_rels = self.pkg.rels(part);
        let mut out = Vec::new();
        self.blocks(doc.root_element(), &part_rels, &RunProps::default(), &mut out);
        // Left/centre/right parts of a header are separated by tabs; an empty
        // header shouldn't take any room.
        let blank = out.iter().all(|b| matches!(b, Block::Para(p) if p.inlines.iter().all(|i| matches!(i, Inline::Text(t, _) if t.trim().is_empty()))));
        if blank { vec![] } else { out }
    }
}

/// Nested fields: (code so far, whether its result is shown).
#[derive(Default)]
struct FieldState {
    stack: Vec<(String, bool)>,
    /// The innermost field already put its own text out.
    drawn: bool,
}

fn page_field(code: &str) -> Option<char> {
    match code.split_whitespace().next() {
        Some("PAGE") => Some(PAGE_FIELD),
        Some("NUMPAGES" | "SECTIONPAGES") => Some(PAGES_FIELD),
        _ => None,
    }
}

/// A labelled box for content that isn't drawn (charts, diagrams).
pub fn placeholder(what: &str, height: f32) -> Block {
    let grey = Some((0xC0C0C0, 0.75));
    let text = Para { align: Align::Center, ..Para::text(&format!("{what} — open the file to see it"), CharStyle { color: 0x808080, size: 10.0, ..Default::default() }) };
    Block::Table(Table { cols: vec![320.0], align: Align::Center, padding: (8.0, 8.0), rows: vec![Row { cells: vec![Cell { blocks: vec![Block::Para(text)], span: 1, shade: Some(0xF5F5F5), borders: [grey; 4], valign: 1, ..Default::default() }], min_height: height.clamp(40.0, 260.0) }], ..Default::default() })
}

pub fn read(path: &Path) -> Result<FlowDoc, String> {
    let pkg = Package::open(path)?;
    let main = pkg.rels("").values().find(|(_, k)| k == "officeDocument").map(|(p, _)| p.clone()).unwrap_or_else(|| "word/document.xml".into());
    let xml = pkg.text(&main).ok_or("This document can't be read (it may be damaged or protected with a password).")?;
    let doc = Document::parse(&xml).map_err(|_| "This document is damaged.")?;
    let theme = pkg.names().find(|n| n.starts_with("word/theme/") && n.ends_with(".xml")).and_then(|n| pkg.text(n)).map(|t| Theme::parse(&t)).unwrap_or_default();
    let rels = pkg.rels(&main);
    let mut r = Reader { pkg: &pkg, theme, default_para: ParaProps::default(), default_run: RunProps::default(), styles: HashMap::new(), normal: None, table_normal: None, numbering: HashMap::new(), counters: HashMap::new(), sections: vec![] };
    r.load_styles();
    if r.default_run.size.is_none() {
        r.default_run.size = Some(10.0);
    }
    if r.default_run.font.is_none() {
        r.default_run.font = Some("Times New Roman".into());
    }
    r.load_numbering();
    let body = doc.root_element().child("body").ok_or("This document is empty.")?;
    let mut blocks = Vec::new();
    r.blocks(body, &rels, &RunProps::default(), &mut blocks);
    let last = match body.child("sectPr") {
        Some(s) => r.section(s, &rels),
        None => (FlowDoc::default(), false),
    };
    r.sections.push(last);
    Ok(join_sections(blocks, r.sections))
}

/// Gives every section its part of the text.
pub(super) fn join_sections(blocks: Vec<Block>, sections: Vec<(FlowDoc, bool)>) -> FlowDoc {
    let mut parts: Vec<FlowDoc> = Vec::new();
    let mut settings = sections.into_iter();
    let mut part: Vec<Block> = Vec::new();
    let mut finish = |part: Vec<Block>| {
        let Some((mut d, continuous)) = settings.next() else { return };
        match parts.last_mut() {
            // Goes on on the same page, unless the paper changes.
            Some(p) if continuous && p.setup.width == d.setup.width && p.setup.height == d.setup.height => p.blocks.extend(part),
            _ => {
                d.blocks = part;
                parts.push(d);
            }
        }
    };
    for b in blocks {
        if matches!(b, Block::Section(_)) {
            finish(std::mem::take(&mut part));
        } else {
            part.push(b);
        }
    }
    finish(part);
    let mut first = if parts.is_empty() { FlowDoc::default() } else { parts.remove(0) };
    first.sections = parts;
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Headings, bullets, table borders and fonts come from styles.xml and
    /// numbering.xml, not from the text itself.
    #[test]
    fn styles_numbering_and_theme_are_applied() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("report.docx");
        for part in ["word/styles.xml", "word/numbering.xml", "word/theme/theme1.xml"] {
            let xml = Package::open(&p).unwrap().text(part).unwrap_or_else(|| panic!("{part} is readable"));
            Document::parse(&xml).unwrap_or_else(|e| panic!("{part}: {e}"));
        }
        let d = read(&p).unwrap();
        let paras: Vec<&Para> = d.blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).collect();
        let find = |t: &str| *paras.iter().find(|p| p.inlines.iter().any(|i| matches!(i, Inline::Text(x, _) if x.contains(t)))).unwrap_or_else(|| panic!("{t}"));
        let style = |p: &Para| p.inlines.iter().find_map(|i| if let Inline::Text(_, s) = i { Some(s.clone()) } else { None }).unwrap();
        let h = find("1. Summary");
        assert!(style(h).bold && style(h).size == 14.0 && style(h).color != 0 && h.keep_next && h.before > 10.0, "{:?}", style(h));
        assert!(style(find("planning team")).size == 11.0);
        assert_eq!(find("Second warehouse").marker.as_ref().map(|m| m.0.as_str()), Some("•"));
        assert_eq!(find("Hire two").marker.as_ref().map(|m| m.0.as_str()), Some("2."));
        let table = d.blocks.iter().find_map(|b| if let Block::Table(t) = b { Some(t) } else { None }).unwrap();
        assert!(table.rows[1].cells[0].borders.iter().all(|b| b.is_some()));
        assert!(!d.header.is_empty());
        let footer: String = d.footer.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).flat_map(|p| &p.inlines).filter_map(|i| if let Inline::Text(t, _) = i { Some(t.as_str()) } else { None }).collect();
        assert_eq!(footer, format!("Page {PAGE_FIELD} of {PAGES_FIELD}"));
    }
}
