//! Draws the charts of Word and PowerPoint files from the numbers stored in
//! them: columns, bars, lines, areas, pies, rings, scatter, bubble and radar
//! charts, with axes, grid lines, titles and legend.

use std::sync::Arc;

use roxmltree::{Document, Node};
use tiny_skia::{PathBuilder, Rect};

use super::flow::{Align, CharStyle, Drawing, Layouter, LineHeight};
use super::ooxml::{blend, Package, Theme, Xml};
use super::scene::{Border, Fill, Item, Rgb};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Column,
    Bar,
    Line,
    Area,
    Pie,
    Ring,
    Scatter,
    Bubble,
    Radar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stack {
    Side,
    Sum,
    Percent,
}

struct Series {
    name: String,
    cats: Vec<String>,
    xs: Vec<f64>,
    vals: Vec<Option<f64>>,
    sizes: Vec<f64>,
    colour: Option<Rgb>,
    points: Vec<(usize, Rgb)>,
    markers: bool,
    line: bool,
}

struct Plot {
    kind: Kind,
    stack: Stack,
    series: Vec<Series>,
    /// Every point has its own colour (pies, single columns).
    vary: bool,
    labels: bool,
    hole: f32,
    gap: f32,
    /// Uses the second value axis.
    second: bool,
}

struct Axis {
    title: String,
    min: Option<f64>,
    max: Option<f64>,
    format: String,
    hidden: bool,
    reverse: bool,
    grid: bool,
}

pub struct Chart {
    title: String,
    plots: Vec<Plot>,
    cat_axis: Axis,
    val_axis: Axis,
    val_axis2: Option<Axis>,
    /// "r", "b", "t", "l" or none
    legend: Option<char>,
    /// Dates on the category axis.
    cat_format: String,
    /// Colours of the text and of the grid lines.
    ink: Rgb,
    grid: Rgb,
    /// Background and frame, where the writer chose them.
    fill: Option<Rgb>,
    frame: Option<Rgb>,
}

const INK: Rgb = 0x595959;

fn text_of(n: Option<Node>) -> String {
    let Some(n) = n else { return String::new() };
    n.descendants().filter(|d| d.is_element() && matches!(d.tag_name().name(), "t" | "v")).filter_map(|d| d.text()).collect::<String>().trim().to_string()
}

/// Cached points by index.
fn points(n: Option<Node>) -> Vec<Option<String>> {
    let Some(cache) = n.and_then(|n| n.find("strCache").or(n.find("numCache")).or(n.find("strLit")).or(n.find("numLit")).or(n.find("multiLvlStrCache").and_then(|m| m.child("lvl")))) else { return vec![] };
    let count = cache.child("ptCount").or_else(|| cache.parent().and_then(|p| p.child("ptCount"))).and_then(|c| c.num("val")).unwrap_or(0.0) as usize;
    let mut v: Vec<Option<String>> = vec![None; count.min(20_000)];
    for p in cache.kids("pt") {
        let i = p.num("idx").unwrap_or(0.0) as usize;
        if i < 20_000 {
            if i >= v.len() {
                v.resize(i + 1, None);
            }
            v[i] = p.child("v").and_then(|t| t.text()).map(str::to_string);
        }
    }
    v
}

fn numbers(n: Option<Node>) -> Vec<Option<f64>> {
    points(n).into_iter().map(|p| p.and_then(|s| s.trim().parse().ok())).collect()
}

fn on(n: Option<Node>) -> bool {
    n.is_some_and(|n| !matches!(n.att("val"), Some("0" | "false")))
}

fn axis(n: Option<Node>) -> Axis {
    let get = |name: &str| n.and_then(|a| a.child(name));
    let scale = get("scaling");
    Axis {
        title: text_of(get("title")),
        min: scale.and_then(|s| s.child("min")).and_then(|m| m.att("val")).and_then(|v| v.parse().ok()),
        max: scale.and_then(|s| s.child("max")).and_then(|m| m.att("val")).and_then(|v| v.parse().ok()),
        format: get("numFmt").and_then(|f| f.att("formatCode")).unwrap_or("General").into(),
        hidden: on(get("delete")),
        reverse: scale.and_then(|s| s.child("orientation")).and_then(|o| o.att("val")) == Some("maxMin"),
        grid: get("majorGridlines").is_some(),
    }
}

impl Chart {
    pub fn parse(xml: &str, theme: &Theme) -> Option<Chart> {
        let doc = Document::parse(xml).ok()?;
        let chart = doc.root_element().child("chart")?;
        let area = chart.child("plotArea")?;
        let colour = |sp: Option<Node>| -> Option<Rgb> {
            let sp = sp?;
            let fill = sp.child("solidFill").or_else(|| sp.child("ln").and_then(|l| l.child("solidFill"))).or_else(|| sp.child("gradFill").and_then(|g| g.find("gs")));
            fill.and_then(|f| theme.drawing_colour(f, None)).map(|c| c.0)
        };
        let axes: Vec<Node> = area.children().filter(|n| n.is_element() && n.tag_name().name().ends_with("Ax")).collect();
        let vals: Vec<&Node> = axes.iter().filter(|a| a.tag_name().name() == "valAx").collect();
        let mut plots = Vec::new();
        let mut scatter = false;
        for p in area.children().filter(|n| n.is_element() && n.tag_name().name().ends_with("Chart")) {
            let name = p.tag_name().name();
            let kind = match name {
                "barChart" | "bar3DChart" => if p.child("barDir").and_then(|b| b.att("val")) == Some("bar") { Kind::Bar } else { Kind::Column },
                "lineChart" | "line3DChart" | "stockChart" => Kind::Line,
                "areaChart" | "area3DChart" | "surfaceChart" | "surface3DChart" => Kind::Area,
                "pieChart" | "pie3DChart" | "ofPieChart" => Kind::Pie,
                "doughnutChart" => Kind::Ring,
                "scatterChart" => Kind::Scatter,
                "bubbleChart" => Kind::Bubble,
                "radarChart" => Kind::Radar,
                _ => continue,
            };
            scatter |= matches!(kind, Kind::Scatter | Kind::Bubble);
            let only_marks = p.child("scatterStyle").and_then(|s| s.att("val")).is_some_and(|s| s == "marker");
            let series: Vec<Series> = p
                .kids("ser")
                .take(60)
                .map(|s| {
                    let sp = s.child("spPr");
                    let no_line = sp.and_then(|x| x.child("ln")).is_some_and(|l| l.child("noFill").is_some());
                    Series {
                        name: text_of(s.child("tx")),
                        cats: points(s.child("cat")).into_iter().map(|c| c.unwrap_or_default()).collect(),
                        xs: numbers(s.child("xVal")).into_iter().enumerate().map(|(i, x)| x.unwrap_or(i as f64 + 1.0)).collect(),
                        vals: numbers(s.child("val").or(s.child("yVal"))),
                        sizes: numbers(s.child("bubbleSize")).into_iter().map(|x| x.unwrap_or(0.0)).collect(),
                        colour: colour(sp),
                        points: s.kids("dPt").filter_map(|d| Some((d.child("idx")?.num("val")? as usize, colour(d.child("spPr"))?))).collect(),
                        markers: !matches!(s.child("marker").and_then(|m| m.child("symbol")).and_then(|m| m.att("val")), Some("none")) && (on(p.child("marker")) || kind == Kind::Scatter),
                        line: !no_line && !only_marks,
                    }
                })
                .filter(|s| !s.vals.is_empty())
                .collect();
            if series.is_empty() {
                continue;
            }
            let ids: Vec<&str> = p.kids("axId").filter_map(|a| a.att("val")).collect();
            let second = vals.len() > 1 && !scatter && vals[0].child("axId").and_then(|a| a.att("val")).is_some_and(|id| !ids.contains(&id));
            plots.push(Plot {
                kind,
                stack: match p.child("grouping").and_then(|g| g.att("val")) {
                    Some("stacked") => Stack::Sum,
                    Some("percentStacked") => Stack::Percent,
                    _ => Stack::Side,
                },
                vary: matches!(kind, Kind::Pie | Kind::Ring) || (on(p.child("varyColors")) && series.len() == 1),
                labels: p.kids("dLbls").chain(p.kids("ser").flat_map(|s| s.kids("dLbls").collect::<Vec<_>>())).any(|d| on(d.child("showVal")) || on(d.child("showPercent"))),
                hole: p.child("holeSize").and_then(|h| h.num("val")).unwrap_or(50.0).clamp(10.0, 90.0) / 100.0,
                gap: p.child("gapWidth").and_then(|g| g.num("val")).unwrap_or(150.0).clamp(0.0, 500.0) / 100.0,
                series,
                second,
            });
        }
        if plots.is_empty() {
            return None;
        }
        let cat = axes.iter().find(|a| matches!(a.tag_name().name(), "catAx" | "dateAx")).copied().or_else(|| if scatter { vals.iter().find(|v| matches!(v.child("axPos").and_then(|p| p.att("val")), Some("b" | "t"))).map(|v| **v) } else { None });
        let main = if scatter { vals.iter().find(|v| matches!(v.child("axPos").and_then(|p| p.att("val")), Some("l" | "r"))).or(vals.first()) } else { vals.first() };
        let mut title = text_of(chart.child("title"));
        // A single series names the chart if nobody else does.
        if title.is_empty() && !on(chart.child("autoTitleDeleted")) && plots.len() == 1 && plots[0].series.len() == 1 {
            title.clone_from(&plots[0].series[0].name);
        }
        let first_cat = area.find("cat");
        let space = doc.root_element();
        let paint = |n: Option<Node>| n.and_then(|n| n.child("solidFill")).and_then(|f| theme.drawing_colour(f, None)).map(|c| c.0);
        let text_colour = |n: Node| n.child("txPr").and_then(|t| t.find("defRPr")).and_then(|r| paint(Some(r)));
        let ink = axes.iter().find_map(|a| text_colour(*a)).or_else(|| text_colour(space)).or_else(|| theme.colour("tx1").filter(|c| *c != 0)).unwrap_or(INK);
        let grid = area.find("majorGridlines").and_then(|g| g.find("ln")).and_then(|l| paint(Some(l))).unwrap_or_else(|| blend(ink, theme.colour("bg1").unwrap_or(0xFFFFFF), 0.78));
        let own = space.child("spPr");
        Some(Chart {
            ink,
            grid,
            fill: paint(own),
            frame: paint(own.and_then(|s| s.child("ln"))),
            title,
            cat_axis: axis(cat),
            val_axis: axis(main.map(|m| **m)),
            val_axis2: if plots.iter().any(|p| p.second) { vals.get(1).map(|v| axis(Some(**v))) } else { None },
            legend: chart.child("legend").map(|l| match l.child("legendPos").and_then(|p| p.att("val")) {
                Some("b") => 'b',
                Some("t") => 't',
                Some("l") => 'l',
                _ => 'r',
            }),
            cat_format: first_cat.and_then(|c| c.find("formatCode")).and_then(|f| f.text()).unwrap_or("").into(),
            plots,
        })
    }

    /// Draws into a box of `w` × `h` points with its corner at 0, 0.
    pub fn draw(&self, lay: &mut Layouter, theme: &Theme, w: f32, h: f32) -> Vec<Item> {
        let mut d = Drawer { lay, theme, items: vec![], font: theme.minor.clone(), ink: self.ink };
        if self.fill.is_some() || self.frame.is_some() {
            if let Some(path) = super::scene::rect_path(0.4, 0.4, w - 0.8, h - 0.8) {
                d.items.push(Item::Shape { path, fill: self.fill.map(|c| Fill::Solid(c, 1.0)), border: self.frame.map(|color| Border { color, width: 0.75, dash: 0 }), shadow: false });
            }
        }
        let (mut x0, mut y0, mut x1, mut y1) = (6.0f32, 6.0f32, w - 6.0, h - 6.0);
        if !self.title.is_empty() {
            let th = d.text(&self.title, w / 2.0, y0, Place::Top, 13.0f32.min(w / 14.0).max(8.0), self.ink, w - 20.0);
            y0 += th + 6.0;
        }
        // Legend
        let pie = self.plots.iter().all(|p| matches!(p.kind, Kind::Pie | Kind::Ring));
        let names: Vec<(String, Rgb)> = if self.plots[0].vary {
            let s = &self.plots[0].series[0];
            (0..s.vals.len()).map(|i| (self.cat_label(s, i), d.colour(s, 0, i, true))).collect()
        } else {
            let mut n = 0;
            self.plots.iter().flat_map(|p| p.series.iter()).map(|s| { n += 1; (if s.name.is_empty() { format!("Series {n}") } else { s.name.clone() }, d.colour(s, n - 1, 0, false)) }).collect()
        };
        if let Some(pos) = self.legend {
            let size = 8.5;
            let widths: Vec<f32> = names.iter().map(|(n, _)| d.width(n, size).min(w * 0.35) + 18.0).collect();
            if matches!(pos, 'b' | 't') {
                // Lines of entries, centred.
                let mut lines: Vec<(f32, Vec<usize>)> = vec![(0.0, vec![])];
                for (i, ew) in widths.iter().enumerate() {
                    let (lw, l) = lines.last_mut().unwrap();
                    if *lw + ew > x1 - x0 && !l.is_empty() {
                        lines.push((*ew, vec![i]));
                    } else {
                        *lw += ew;
                        l.push(i);
                    }
                }
                lines.truncate(((h * 0.3) / 13.0).max(1.0) as usize);
                let lh = lines.len() as f32 * 13.0;
                let mut y = if pos == 'b' { y1 - lh } else { y0 };
                for (lw, l) in &lines {
                    let mut x = (w - lw) / 2.0;
                    for &i in l {
                        d.entry(&names[i], x, y, size, w * 0.35);
                        x += widths[i];
                    }
                    y += 13.0;
                }
                if pos == 'b' { y1 -= lh + 4.0 } else { y0 += lh + 4.0 }
            } else {
                let lw = widths.iter().copied().fold(0.0, f32::max).min(w * 0.4);
                let n = names.len().min(((y1 - y0) / 13.0).max(1.0) as usize);
                let mut y = y0 + ((y1 - y0) - n as f32 * 13.0) / 2.0;
                let x = if pos == 'r' { x1 - lw } else { x0 };
                for e in &names[..n] {
                    d.entry(e, x, y, size, lw - 14.0);
                    y += 13.0;
                }
                if pos == 'r' { x1 -= lw + 8.0 } else { x0 += lw + 8.0 }
            }
        }
        if x1 - x0 < 20.0 || y1 - y0 < 20.0 {
            return d.items;
        }
        if pie {
            self.draw_pie(&mut d, x0, y0, x1, y1);
        } else if self.plots[0].kind == Kind::Radar {
            self.draw_radar(&mut d, x0, y0, x1, y1);
        } else {
            self.draw_axes(&mut d, x0, y0, x1, y1);
        }
        d.items
    }

    fn cat_label(&self, s: &Series, i: usize) -> String {
        let c = s.cats.get(i).cloned().unwrap_or_default();
        if c.is_empty() {
            return (i + 1).to_string();
        }
        // Dates are stored as day numbers.
        let f = self.cat_format.to_lowercase();
        match c.parse::<f64>() {
            Ok(v) if f.contains('y') || f.contains("mm") || f.contains('d') => super::sheet::format_number(v, &self.cat_format, false),
            Ok(v) => number(v, &self.cat_format),
            _ => c,
        }
    }

    fn draw_pie(&self, d: &mut Drawer, x0: f32, y0: f32, x1: f32, y1: f32) {
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let r = ((x1 - x0).min(y1 - y0) / 2.0 - 4.0).max(5.0);
        let p = &self.plots[0];
        let rings = if p.kind == Kind::Ring { p.series.len() } else { 1 };
        let hole = if p.kind == Kind::Ring { p.hole } else { 0.0 };
        for (ri, s) in p.series.iter().take(rings).enumerate() {
            let band = r * (1.0 - hole) / rings as f32;
            let (inner, outer) = (r * hole + band * ri as f32, r * hole + band * (ri + 1) as f32);
            let total: f64 = s.vals.iter().flatten().map(|v| v.abs()).sum();
            if total <= 0.0 {
                continue;
            }
            let mut a = -90.0f64;
            for (i, v) in s.vals.iter().enumerate() {
                let share = v.unwrap_or(0.0).abs() / total;
                let b = a + share * 360.0;
                if share > 0.0 {
                    if let Some(path) = slice(cx, cy, inner, outer, a as f32, b as f32) {
                        d.items.push(Item::Shape { path: Arc::new(path), fill: Some(Fill::Solid(d.colour(s, ri, i, true), 1.0)), border: Some(Border { color: 0xFFFFFF, width: 1.0, dash: 0 }), shadow: false });
                    }
                    if p.labels && share > 0.04 {
                        let m = ((a + b) / 2.0).to_radians();
                        let at = if inner > 0.0 { (inner + outer) / 2.0 } else { outer * 0.66 };
                        let t = format!("{:.0}%", share * 100.0);
                        d.text(&t, cx + m.cos() as f32 * at, cy + m.sin() as f32 * at, Place::Middle, 8.5, 0xFFFFFF, 80.0);
                    }
                }
                a = b;
            }
        }
    }

    fn draw_radar(&self, d: &mut Drawer, x0: f32, y0: f32, x1: f32, y1: f32) {
        let p = &self.plots[0];
        let n = p.series.iter().map(|s| s.vals.len()).max().unwrap_or(0);
        if n < 3 {
            return;
        }
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let r = ((x1 - x0).min(y1 - y0) / 2.0 - 16.0).max(5.0);
        let hi = p.series.iter().flat_map(|s| s.vals.iter().flatten()).copied().fold(0.0, f64::max);
        let (_, hi, step) = scale(0.0, hi, self.val_axis.min, self.val_axis.max, 4);
        let at = |i: usize, v: f64| {
            let a = (i as f32 / n as f32 * 360.0 - 90.0).to_radians();
            let k = (v / hi).clamp(0.0, 1.0) as f32 * r;
            (cx + a.cos() * k, cy + a.sin() * k)
        };
        let mut v = step;
        while v <= hi + step * 0.01 {
            let ring: Vec<(f32, f32)> = (0..n).map(|i| at(i, v)).collect();
            d.poly(&ring, true, None, Some((self.grid, 0.6)));
            v += step;
        }
        for i in 0..n {
            let (x, y) = at(i, hi);
            d.line(cx, cy, x, y, self.grid, 0.6);
            let a = (i as f32 / n as f32 * 360.0 - 90.0).to_radians();
            let label = self.cat_label(&p.series[0], i);
            d.text(&label, cx + a.cos() * (r + 9.0), cy + a.sin() * (r + 8.0), if a.cos() > 0.3 { Place::Left } else if a.cos() < -0.3 { Place::Right } else { Place::Middle }, 8.0, self.ink, 90.0);
        }
        for (si, s) in p.series.iter().enumerate() {
            let c = d.colour(s, si, 0, false);
            let pts: Vec<(f32, f32)> = (0..n).map(|i| at(i, s.vals.get(i).copied().flatten().unwrap_or(0.0))).collect();
            d.poly(&pts, true, Some((c, 0.18)), Some((c, 1.8)));
        }
    }

    fn draw_axes(&self, d: &mut Drawer, mut x0: f32, mut y0: f32, mut x1: f32, mut y1: f32) {
        let bars = self.plots.iter().any(|p| p.kind == Kind::Bar);
        let scatter = self.plots.iter().any(|p| matches!(p.kind, Kind::Scatter | Kind::Bubble));
        let n = self.plots.iter().flat_map(|p| &p.series).map(|s| s.vals.len()).max().unwrap_or(1).max(1);
        // Value range per axis
        let range = |second: bool| -> (f64, f64, bool) {
            let (mut lo, mut hi, mut pct) = (f64::MAX, f64::MIN, false);
            for p in self.plots.iter().filter(|p| p.second == second) {
                if p.stack == Stack::Percent {
                    (lo, hi, pct) = (lo.min(0.0), hi.max(1.0), true);
                    continue;
                }
                for i in 0..n {
                    let (mut up, mut down) = (0.0, 0.0);
                    for s in &p.series {
                        let Some(v) = s.vals.get(i).copied().flatten() else { continue };
                        if p.stack == Stack::Sum {
                            if v >= 0.0 { up += v } else { down += v }
                            (lo, hi) = (lo.min(down), hi.max(up));
                        } else {
                            (lo, hi) = (lo.min(v), hi.max(v));
                        }
                    }
                }
                // Columns and areas stand on zero.
                if !matches!(p.kind, Kind::Scatter | Kind::Bubble) || lo > 0.0 && lo < hi * 0.8 {
                    lo = lo.min(0.0);
                }
            }
            if lo > hi { (0.0, 1.0, pct) } else { (lo, hi, pct) }
        };
        let (lo, hi, pct) = range(false);
        let ticks = if bars { ((x1 - x0) / 60.0).clamp(2.0, 8.0) } else { ((y1 - y0) / 28.0).clamp(2.0, 8.0) } as usize;
        let (lo, hi, step) = if pct { (0.0, 1.0, if ticks > 5 { 0.1 } else { 0.25 }) } else { scale(lo, hi, self.val_axis.min, self.val_axis.max, ticks) };
        let shown = |v: f64, f: &str| if pct { format!("{:.0}%", v * 100.0) } else { number(v, f) };
        let size = 8.0;
        let vals: Vec<(f64, String)> = (0..=((hi - lo) / step + 0.01) as usize).take(60).map(|i| lo + step * i as f64).map(|v| (v, shown(v, &self.val_axis.format))).collect();
        // Titles of the axes
        let (below, left) = if bars { (&self.val_axis, &self.cat_axis) } else { (&self.cat_axis, &self.val_axis) };
        if !below.title.is_empty() {
            let th = d.text(&below.title, (x0 + x1) / 2.0, y1, Place::Bottom, 9.0, self.ink, x1 - x0);
            y1 -= th + 3.0;
        }
        if !left.title.is_empty() {
            let th = d.turned(&left.title, x0, (y0 + y1) / 2.0, 9.0, self.ink);
            x0 += th + 4.0;
        }
        // Room for the labels
        let first = self.plots.iter().flat_map(|p| &p.series).max_by_key(|s| s.cats.len());
        let cats: Vec<String> = (0..n).map(|i| first.map(|s| self.cat_label(s, i)).unwrap_or_default()).collect();
        let widest = |d: &mut Drawer, v: &[String]| v.iter().take(200).map(|s| d.width(s, size)).fold(0.0, f32::max);
        let val_text: Vec<String> = vals.iter().map(|v| v.1.clone()).collect();
        if bars {
            if !self.cat_axis.hidden {
                x0 += widest(d, &cats).min((x1 - x0) * 0.35) + 6.0;
            }
            if !self.val_axis.hidden {
                y1 -= 13.0;
            }
            x1 -= 8.0;
        } else {
            if !self.val_axis.hidden {
                x0 += widest(d, &val_text) + 6.0;
            }
            if !self.cat_axis.hidden {
                y1 -= 13.0;
            }
            y0 += 4.0;
        }
        // Second value axis
        let other = self.val_axis2.as_ref().map(|a| {
            let (l2, h2, _) = range(true);
            let (l2, h2, s2) = scale(l2, h2, a.min, a.max, ticks);
            let t: Vec<(f64, String)> = (0..=((h2 - l2) / s2 + 0.01) as usize).take(60).map(|i| l2 + s2 * i as f64).map(|v| (v, number(v, &a.format))).collect();
            (l2, h2, t)
        });
        if let (Some((_, _, t)), false) = (&other, bars) {
            let t: Vec<String> = t.iter().map(|v| v.1.clone()).collect();
            x1 -= widest(d, &t) + 6.0;
        }
        if x1 - x0 < 10.0 || y1 - y0 < 10.0 {
            return;
        }
        let place = |v: f64, second: bool| -> f32 {
            let (l, h) = match (&other, second) {
                (Some((l, h, _)), true) => (*l, *h),
                _ => (lo, hi),
            };
            let k = ((v - l) / (h - l)).clamp(0.0, 1.0) as f32;
            if bars { x0 + (x1 - x0) * k } else { y1 - (y1 - y0) * k }
        };
        for (v, t) in &vals {
            let at = place(*v, false);
            if self.val_axis.grid || (*v - lo.max(0.0)).abs() < step * 0.01 {
                if bars { d.line(at, y0, at, y1, self.grid, 0.6) } else { d.line(x0, at, x1, at, self.grid, 0.6) }
            }
            if !self.val_axis.hidden {
                if bars { d.text(t, at, y1 + 3.0, Place::Top, size, self.ink, 80.0) } else { d.text(t, x0 - 4.0, at, Place::Right, size, self.ink, 90.0) };
            }
        }
        if let (Some((_, _, t)), false) = (&other, bars) {
            for (v, t) in t {
                d.text(t, x1 + 4.0, place(*v, true), Place::Left, size, self.ink, 90.0);
            }
        }
        if scatter {
            return self.draw_scatter(d, (x0, y0, x1, y1), &|v| place(v, false));
        }
        // Categories
        let room = if bars { y1 - y0 } else { x1 - x0 };
        let cell = room / n as f32;
        let slot = |i: usize| if self.cat_axis.reverse { n - 1 - i } else { i };
        // Bars count upwards from the bottom.
        let middle = |i: usize| if bars { y1 - cell * (slot(i) as f32 + 0.5) } else { x0 + cell * (slot(i) as f32 + 0.5) };
        let only_lines = self.plots.iter().all(|p| p.kind == Kind::Area);
        let middle = |i: usize| if only_lines && n > 1 { x0 + (x1 - x0) * slot(i) as f32 / (n - 1) as f32 } else { middle(i) };
        if !self.cat_axis.hidden {
            let need = if bars { 11.0 } else { widest(d, &cats).min(90.0) + 6.0 };
            let every = (need / cell).ceil().max(1.0) as usize;
            // Long names may use the room of a few columns.
            let max = if every == 1 { cell.max(20.0) } else { cell * every as f32 };
            for i in (0..n).step_by(every) {
                if bars { d.text(&cats[i], x0 - 4.0, middle(i), Place::Right, size, self.ink, 160.0) } else { d.text(&cats[i], middle(i), y1 + 3.0, Place::Top, size, self.ink, max) };
            }
        }
        let zero = |second: bool| place(0.0, second);
        let mut base = 0; // series count in front, for the theme's colours
        // Areas lie behind, lines in front.
        let mut order: Vec<(usize, &Plot)> = Vec::new();
        for p in &self.plots {
            order.push((base, p));
            base += p.series.len();
        }
        order.sort_by_key(|(_, p)| match p.kind {
            Kind::Area => 0,
            Kind::Line => 2,
            _ => 1,
        });
        for (base, p) in order {
            let mut sums = vec![(0.0f64, 0.0f64); n];
            let totals: Vec<f64> = (0..n).map(|i| p.series.iter().filter_map(|s| s.vals.get(i).copied().flatten()).map(f64::abs).sum::<f64>().max(1e-12)).collect();
            // From where to where each value reaches, after stacking.
            let mut span = |i: usize, v: f64| -> (f64, f64) {
                let v = if p.stack == Stack::Percent { v / totals[i] } else { v };
                if p.stack == Stack::Side {
                    return (0.0, v);
                }
                let s = if v >= 0.0 { &mut sums[i].0 } else { &mut sums[i].1 };
                let from = *s;
                *s += v;
                (from, *s)
            };
            match p.kind {
                Kind::Column | Kind::Bar => {
                    let side = if p.stack == Stack::Side { p.series.len() } else { 1 };
                    let thick = cell / (side as f32 + p.gap);
                    for (si, s) in p.series.iter().enumerate() {
                        for i in 0..n {
                            let Some(v) = s.vals.get(i).copied().flatten() else { continue };
                            let (a, b) = span(i, v);
                            let (a, b) = (if p.stack == Stack::Side { zero(p.second) } else { place(a, p.second) }, place(b, p.second));
                            let k = if side > 1 { si as f32 - (side as f32 - 1.0) / 2.0 } else { 0.0 };
                            let m = middle(i) + if bars { -k } else { k } * thick;
                            let c = d.colour(s, base + si, i, p.vary);
                            if p.kind == Kind::Bar {
                                d.items.push(Item::Rect { x: a.min(b), y: m - thick / 2.0, w: (a - b).abs(), h: thick, color: c });
                            } else {
                                d.items.push(Item::Rect { x: m - thick / 2.0, y: a.min(b), w: thick, h: (a - b).abs(), color: c });
                            }
                            if p.labels && n * side <= 60 {
                                let t = number(v, &self.val_axis.format);
                                match (p.kind, p.stack) {
                                    (Kind::Bar, Stack::Side) => d.text(&t, b + 3.0, m, Place::Left, 7.5, self.ink, 80.0),
                                    (Kind::Bar, _) => d.text(&t, (a + b) / 2.0, m, Place::Middle, 7.5, 0xFFFFFF, 80.0),
                                    (_, Stack::Side) => d.text(&t, m, b - 2.0, Place::Bottom, 7.5, self.ink, 80.0),
                                    _ => d.text(&t, m, (a + b) / 2.0, Place::Middle, 7.5, 0xFFFFFF, 80.0),
                                };
                            }
                        }
                    }
                }
                Kind::Area => {
                    for (si, s) in p.series.iter().enumerate() {
                        let spans: Vec<(f64, f64)> = (0..n).map(|i| span(i, s.vals.get(i).copied().flatten().unwrap_or(0.0))).collect();
                        let mut pts: Vec<(f32, f32)> = spans.iter().enumerate().map(|(i, sp)| (middle(i), place(sp.1, p.second))).collect();
                        pts.extend(spans.iter().enumerate().rev().map(|(i, sp)| (middle(i), place(sp.0, p.second))));
                        let c = d.colour(s, base + si, 0, false);
                        d.poly(&pts, true, Some((c, if p.stack == Stack::Side { 0.65 } else { 1.0 })), None);
                    }
                }
                _ => {
                    for (si, s) in p.series.iter().enumerate() {
                        let c = d.colour(s, base + si, 0, false);
                        let mut run: Vec<(f32, f32)> = Vec::new();
                        for i in 0..=n {
                            match s.vals.get(i).copied().flatten().filter(|_| i < n) {
                                Some(v) => run.push((middle(i), place(span(i, v).1, p.second))),
                                None => {
                                    // A gap in the data is a gap in the line.
                                    if s.line {
                                        d.poly(&run, false, None, Some((c, 2.0)));
                                    }
                                    if s.markers && n <= 80 {
                                        run.iter().for_each(|&(x, y)| d.dot(x, y, 2.4, c, 1.0));
                                    }
                                    run.clear();
                                }
                            }
                        }
                    }
                }
            }
        }
        // The line the columns stand on.
        let z = place(0.0f64.clamp(lo, hi), false);
        if bars { d.line(z, y0, z, y1, 0xA6A6A6, 0.8) } else { d.line(x0, z, x1, z, 0xA6A6A6, 0.8) }
    }

    fn draw_scatter(&self, d: &mut Drawer, (x0, y0, x1, y1): (f32, f32, f32, f32), place: &dyn Fn(f64) -> f32) {
        let all = || self.plots.iter().flat_map(|p| &p.series);
        let x_of = |s: &Series, i: usize| s.xs.get(i).copied().unwrap_or(i as f64 + 1.0);
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for s in all() {
            for i in 0..s.vals.len() {
                (lo, hi) = (lo.min(x_of(s, i)), hi.max(x_of(s, i)));
            }
        }
        let (lo, hi, step) = scale(if lo > 0.0 && lo < hi * 0.5 { 0.0 } else { lo }, hi, self.cat_axis.min, self.cat_axis.max, ((x1 - x0) / 55.0).clamp(2.0, 10.0) as usize);
        let px = |v: f64| x0 + (x1 - x0) * ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        let mut v = lo;
        while v <= hi + step * 0.01 {
            if self.cat_axis.grid {
                d.line(px(v), y0, px(v), y1, self.grid, 0.6);
            }
            if !self.cat_axis.hidden {
                d.text(&number(v, &self.cat_axis.format), px(v), y1 + 3.0, Place::Top, 8.0, self.ink, 80.0);
            }
            v += step;
        }
        d.line(x0, y1, x1, y1, 0xA6A6A6, 0.8);
        d.line(x0, y0, x0, y1, 0xA6A6A6, 0.8);
        let biggest = all().flat_map(|s| &s.sizes).copied().fold(0.0, f64::max).max(1e-12);
        let mut k = 0;
        for p in &self.plots {
            for s in &p.series {
                let c = d.colour(s, k, 0, false);
                k += 1;
                let pts: Vec<(usize, f32, f32)> = (0..s.vals.len()).filter_map(|i| s.vals[i].map(|y| (i, px(x_of(s, i)), place(y)))).collect();
                if p.kind == Kind::Bubble {
                    for (i, x, y) in pts {
                        let share = (s.sizes.get(i).copied().unwrap_or(0.0).max(0.0) / biggest).sqrt() as f32;
                        d.dot(x, y, (share * (x1 - x0).min(y1 - y0) * 0.125).max(1.5), c, 0.7);
                    }
                    continue;
                }
                if s.line {
                    d.poly(&pts.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), false, None, Some((c, 1.6)));
                }
                if s.markers {
                    pts.iter().for_each(|p| d.dot(p.1, p.2, 2.6, c, 1.0));
                }
            }
        }
    }
}

/// Where a text sits relative to its point.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Below the point, centred.
    Top,
    /// Above the point, centred.
    Bottom,
    /// To the right of the point.
    Left,
    /// To the left of the point.
    Right,
    Middle,
}

struct Drawer<'a, 'f> {
    lay: &'a mut Layouter<'f>,
    theme: &'a Theme,
    items: Vec<Item>,
    font: Option<String>,
    ink: Rgb,
}

impl Drawer<'_, '_> {
    fn colour(&self, s: &Series, series: usize, point: usize, vary: bool) -> Rgb {
        if let Some((_, c)) = s.points.iter().find(|p| p.0 == point) {
            return *c;
        }
        if let Some(c) = s.colour.filter(|_| !vary) {
            return c;
        }
        let i = if vary { point } else { series };
        let base = self.theme.colour(&format!("accent{}", i % 6 + 1)).unwrap_or(0x4472C4);
        // After six colours they come again, darker and then lighter.
        match i / 6 % 3 {
            0 => base,
            1 => super::ooxml::blend(base, 0x000000, 0.35),
            _ => super::ooxml::blend(base, 0xFFFFFF, 0.45),
        }
    }

    fn style(&self, size: f32, colour: Rgb) -> CharStyle {
        CharStyle { font: self.font.as_deref().map(std::rc::Rc::from), size, color: colour, ..Default::default() }
    }

    fn lines(&mut self, t: &str, size: f32, colour: Rgb, max: f32) -> (Vec<(f32, Vec<Item>)>, f32, f32) {
        let st = self.style(size, colour);
        let (lines, h) = self.lay.text(&[(t.to_string(), st)], max.max(10.0), Align::Left, LineHeight::Multiple(1.0), true);
        let w = lines.iter().map(|(_, l)| right_edge(l)).fold(0.0, f32::max);
        (lines, w, h)
    }

    fn width(&mut self, t: &str, size: f32) -> f32 {
        self.lines(t, size, 0, 4000.0).1
    }

    /// Draws text; returns its height.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, t: &str, x: f32, y: f32, place: Place, size: f32, colour: Rgb, max: f32) -> f32 {
        if t.is_empty() {
            return 0.0;
        }
        let (lines, w, h) = self.lines(t, size, colour, max);
        // Two lines at most, so that labels stay out of the drawing.
        let shown = if place == Place::Top && lines.len() > 2 { 2 } else { lines.len() };
        let mut top = match place {
            Place::Top => y,
            Place::Bottom => y - h,
            _ => y - h / 2.0,
        };
        for (lh, items) in lines.into_iter().take(shown) {
            let lw = right_edge(&items);
            let dx = match place {
                Place::Left => x,
                Place::Right => x - w + (w - lw),
                _ => x - lw / 2.0,
            };
            for mut i in items {
                i.shift(dx, top);
                self.items.push(i);
            }
            top += lh;
        }
        h
    }

    /// Text read from bottom to top, for the title of the value axis.
    fn turned(&mut self, t: &str, x: f32, y: f32, size: f32, colour: Rgb) -> f32 {
        let (lines, w, h) = self.lines(t, size, colour, 4000.0);
        let mut v = Vec::new();
        for (_, items) in lines.into_iter().take(1) {
            for mut i in items {
                i.shift(x + h / 2.0 - w / 2.0, y - h / 2.0);
                v.push(i);
            }
        }
        self.items.push(Item::Turned { items: v, angle: -90.0, cx: x + h / 2.0, cy: y });
        h
    }

    fn entry(&mut self, (name, colour): &(String, Rgb), x: f32, y: f32, size: f32, max: f32) {
        self.items.push(Item::Rect { x: x + 1.0, y: y + 3.0, w: 7.0, h: 7.0, color: *colour });
        // One line; the end of a long name is cut off.
        let mut t = name.clone();
        while self.width(&t, size) > max && t.chars().count() > 3 {
            t = t.chars().take(t.chars().count() * 4 / 5).collect::<String>().trim_end().to_string() + "…";
        }
        self.text(&t, x + 12.0, y + 6.5, Place::Left, size, self.ink, 4000.0);
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb, width: f32) {
        self.items.push(Item::Line { x0, y0, x1, y1, color, width, dash: 0 });
    }

    fn poly(&mut self, pts: &[(f32, f32)], closed: bool, fill: Option<(Rgb, f32)>, line: Option<(Rgb, f32)>) {
        if pts.len() < 2 {
            return;
        }
        let mut p = PathBuilder::new();
        p.move_to(pts[0].0, pts[0].1);
        pts[1..].iter().for_each(|q| p.line_to(q.0, q.1));
        if closed {
            p.close();
        }
        if let Some(path) = p.finish() {
            self.items.push(Item::Shape { path: Arc::new(path), fill: fill.map(|(c, a)| Fill::Solid(c, a)), border: line.map(|(color, width)| Border { color, width, dash: 0 }), shadow: false });
        }
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, c: Rgb, alpha: f32) {
        let path = Rect::from_xywh(x - r, y - r, 2.0 * r, 2.0 * r).and_then(PathBuilder::from_oval);
        if let Some(path) = path {
            self.items.push(Item::Shape { path: Arc::new(path), fill: Some(Fill::Solid(c, alpha)), border: None, shadow: false });
        }
    }
}

fn right_edge(items: &[Item]) -> f32 {
    items.iter().filter_map(|i| if let Item::Text(l) = i { l.glyphs.iter().map(|g| l.x + g.x + g.w).reduce(f32::max) } else { None }).fold(0.0, f32::max)
}

/// A slice of a pie (or of a ring) between two angles in degrees.
fn slice(cx: f32, cy: f32, inner: f32, outer: f32, a: f32, b: f32) -> Option<tiny_skia::Path> {
    let steps = (((b - a).abs() / 4.0).ceil() as usize).max(2);
    let at = |r: f32, k: usize| {
        let t = (a + (b - a) * k as f32 / steps as f32).to_radians();
        (cx + t.cos() * r, cy + t.sin() * r)
    };
    let mut p = PathBuilder::new();
    let start = at(outer, 0);
    p.move_to(start.0, start.1);
    for k in 1..=steps {
        let q = at(outer, k);
        p.line_to(q.0, q.1);
    }
    if inner > 0.5 {
        for k in (0..=steps).rev() {
            let q = at(inner, k);
            p.line_to(q.0, q.1);
        }
    } else if b - a < 359.9 {
        p.line_to(cx, cy);
    }
    p.close();
    p.finish()
}

/// A range with round numbers: (low, high, step).
fn scale(lo: f64, hi: f64, min: Option<f64>, max: Option<f64>, ticks: usize) -> (f64, f64, f64) {
    let (a, b) = (min.unwrap_or(lo), max.unwrap_or(hi));
    let (a, b) = if b > a { (a, b) } else if a == 0.0 { (0.0, 1.0) } else { (a - a.abs() * 0.1, a + a.abs() * 0.1) };
    let raw = (b - a) / ticks.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw * 0.999).unwrap_or(10.0 * mag);
    let low = min.unwrap_or((a / step).floor() * step);
    // A little air above the highest value.
    let top = max.unwrap_or_else(|| {
        let t = (b / step).ceil() * step;
        if t - b < step * 0.05 && b > 0.0 { t + step } else { t }
    });
    (low, if top > low { top } else { low + step }, step)
}

fn number(v: f64, format: &str) -> String {
    if format.is_empty() || format == "General" || format.contains("Standard") {
        let s = if v.abs() >= 1000.0 || v.fract().abs() < 1e-9 { format!("{v:.0}") } else if v.abs() < 1.0 { format!("{v:.3}") } else { format!("{v:.2}") };
        return if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    }
    super::sheet::format_number(v, format, false)
}

/// Draws the chart stored in `part` of a Word file.
pub fn figure(pkg: &Package, part: &str, theme: &Theme, w: f32, h: f32) -> Option<Drawing> {
    let chart = Chart::parse(&pkg.text(part)?, theme)?;
    let items = chart.draw(&mut Layouter::new(&mut super::scene::fonts()), theme, w, h);
    Some(Drawing { items, w, up: h, down: 0.0 })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::preview::scene::{self, Page};

    pub fn xml(plot: &str, extra: &str) -> String {
        format!("<c:chartSpace xmlns:c=\"c\" xmlns:a=\"a\"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Sales by </a:t></a:r><a:r><a:t>region</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea>{plot}<c:catAx><c:axId val=\"1\"/><c:axPos val=\"b\"/></c:catAx><c:valAx><c:axId val=\"2\"/><c:axPos val=\"l\"/><c:majorGridlines/><c:title><c:tx><c:rich><a:p><a:r><a:t>Units</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx></c:plotArea>{extra}</c:chart></c:chartSpace>")
    }

    pub fn series(i: usize, name: &str, vals: &[f64]) -> String {
        let pts: String = vals.iter().enumerate().map(|(k, v)| format!("<c:pt idx=\"{k}\"><c:v>{v}</c:v></c:pt>")).collect();
        let cats: String = (0..vals.len()).map(|k| format!("<c:pt idx=\"{k}\"><c:v>Q{}</c:v></c:pt>", k + 1)).collect();
        let n = vals.len();
        format!("<c:ser><c:idx val=\"{i}\"/><c:tx><c:strRef><c:strCache><c:pt idx=\"0\"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:strCache><c:ptCount val=\"{n}\"/>{cats}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:ptCount val=\"{n}\"/>{pts}</c:numCache></c:numRef></c:val></c:ser>")
    }

    fn words(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .flat_map(|i| match i {
                Item::Text(l) => vec![l.text.trim().to_string()],
                Item::Turned { items, .. } => words(items),
                _ => vec![],
            })
            .collect()
    }

    #[test]
    fn round_scales() {
        assert_eq!(scale(0.0, 87.0, None, None, 5), (0.0, 100.0, 20.0));
        let (lo, hi, step) = scale(-3.0, 12.0, None, None, 5);
        assert!(lo <= -3.0 && hi >= 12.0 && step == 5.0);
        assert_eq!(scale(0.0, 10.0, Some(2.0), Some(8.0), 3).0, 2.0);
        assert!(scale(0.0, 0.0, None, None, 4).1 > 0.0);
        assert_eq!((number(1234.0, ""), number(0.5, "General"), number(2.0, "")), ("1234".into(), "0.5".into(), "2".into()));
    }

    #[test]
    fn every_kind_is_drawn_inside_its_box() {
        let two = format!("{}{}", series(0, "North", &[10.0, 25.0, 15.0, 30.0]), series(1, "South", &[12.0, 8.0, -5.0, 20.0]));
        let one = series(0, "North", &[10.0, 25.0, 15.0, 30.0]);
        let ax = "<c:axId val=\"1\"/><c:axId val=\"2\"/>";
        let plots = [
            format!("<c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>{two}{ax}</c:barChart>"),
            format!("<c:barChart><c:barDir val=\"bar\"/><c:grouping val=\"stacked\"/>{two}{ax}</c:barChart>"),
            format!("<c:barChart><c:barDir val=\"col\"/><c:grouping val=\"percentStacked\"/>{two}{ax}</c:barChart>"),
            format!("<c:lineChart><c:grouping val=\"standard\"/>{two}<c:marker val=\"1\"/>{ax}</c:lineChart>"),
            format!("<c:areaChart><c:grouping val=\"standard\"/>{two}{ax}</c:areaChart>"),
            format!("<c:pieChart><c:varyColors val=\"1\"/>{one}</c:pieChart>"),
            format!("<c:doughnutChart>{one}<c:holeSize val=\"60\"/></c:doughnutChart>"),
            format!("<c:radarChart>{two}{ax}</c:radarChart>"),
            format!("<c:scatterChart>{}{ax}</c:scatterChart>", two.replace("c:val>", "c:yVal>").replace("c:cat>", "c:xVal>")),
            format!("<c:barChart><c:barDir val=\"col\"/>{one}{ax}</c:barChart><c:lineChart>{}{ax}</c:lineChart>", series(1, "Trend", &[5.0, 9.0, 14.0, 22.0])),
        ];
        let theme = Theme::default();
        let mut fs = scene::fonts();
        for (k, p) in plots.iter().enumerate() {
            for legend in ["", "<c:legend><c:legendPos val=\"b\"/></c:legend>", "<c:legend><c:legendPos val=\"r\"/></c:legend>"] {
                let c = Chart::parse(&xml(p, legend), &theme).unwrap_or_else(|| panic!("chart {k}"));
                for (w, h) in [(420.0, 250.0), (120.0, 80.0)] {
                    let items = c.draw(&mut Layouter::new(&mut fs), &theme, w, h);
                    let t = words(&items);
                    if w > 200.0 {
                        assert!(t.iter().any(|x| x.contains("Sales by region")), "chart {k}: {t:?}");
                        assert_eq!(t.iter().any(|x| x == if k == 5 || k == 6 { "Q1" } else { "North" }), !legend.is_empty(), "chart {k}: {t:?}");
                    }
                    for i in &items {
                        if let Item::Rect { x, y, w: iw, h: ih, .. } = i {
                            assert!(*x >= -1.0 && *y >= -1.0 && x + iw <= w + 1.0 && y + ih <= h + 1.0, "chart {k} at {w}: {x} {y} {iw} {ih}");
                        }
                    }
                    let _ = Page { width: w, height: h, background: Fill::Solid(0xFFFFFF, 1.0), items };
                }
            }
        }
        // Broken or empty charts are left to the caller.
        assert!(Chart::parse("<x/>", &theme).is_none() && Chart::parse(&xml("<c:barChart/>", ""), &theme).is_none());
    }
}
