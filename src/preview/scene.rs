//! Pages as drawable scenes, and drawing them to pixels at any zoom. Shared
//! by the Word, PowerPoint, OpenDocument, RTF, e-book, Markdown and font
//! previews. All coordinates are in points (1/72 inch).

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use cosmic_text::{fontdb, CacheKey, CacheKeyFlags, FontSystem, SwashCache, SwashContent};
use tiny_skia::{Color, FillRule, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, PremultipliedColorU8, Rect, Shader, SpreadMode, Stroke, StrokeDash, Transform};

use super::RgbaImage;

/// 0xRRGGBB
pub type Rgb = u32;

static FONTS: OnceLock<Mutex<FontSystem>> = OnceLock::new();

/// The installed fonts. Loading the list takes a fraction of a second the
/// first time, so call this from worker threads only.
pub fn fonts() -> MutexGuard<'static, FontSystem> {
    FONTS.get_or_init(|| Mutex::new(FontSystem::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Installed font family names: (all, fixed-width ones).
pub fn font_families() -> (Vec<String>, Vec<String>) {
    let mut fs = fonts();
    let (mut all, mut mono) = (Vec::new(), Vec::new());
    for f in fs.db_mut().faces() {
        let Some((name, _)) = f.families.first() else { continue };
        // "@" marks vertical variants; symbol fonts can't show text.
        if name.starts_with('@') || name.contains("MDL2") || name.contains("Fluent Icons") || name.contains("Wingdings") || name.contains("Webdings") || name.contains("Marlett") {
            continue;
        }
        all.push(name.clone());
        if f.monospaced {
            mono.push(name.clone());
        }
    }
    for v in [&mut all, &mut mono] {
        v.sort_by_key(|n| n.to_lowercase());
        v.dedup();
    }
    (all, mono)
}

/// What neighbouring glyphs have in common.
#[derive(Clone, Copy, PartialEq)]
pub struct GlyphStyle {
    pub font: fontdb::ID,
    pub size: f32,
    pub weight: u16,
    pub flags: CacheKeyFlags,
    /// Raised or lowered from the baseline.
    pub dy: f32,
    pub color: Rgb,
}

/// One positioned glyph; kept small because long documents have millions.
#[derive(Clone, Copy)]
pub struct Glyph {
    pub id: u16,
    /// Which of the line's styles it has.
    pub style: u16,
    /// Offset of the glyph's origin from the line's start.
    pub dx: f32,
    /// Box used for search highlights.
    pub x: f32,
    pub w: f32,
    /// Byte position in the line's text.
    pub start: u32,
}

/// A laid-out line of text.
#[derive(Clone)]
pub struct Line {
    pub text: String,
    pub styles: Vec<GlyphStyle>,
    pub glyphs: Vec<Glyph>,
    pub x: f32,
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
}

#[derive(Clone)]
pub enum Fill {
    Solid(Rgb, f32),
    /// Colour stops along an angle in degrees (0 = left to right).
    Gradient(Vec<(f32, Rgb, f32)>, f32),
}

#[derive(Clone)]
pub struct Border {
    pub color: Rgb,
    pub width: f32,
    /// 0 solid, 1 dashed, 2 dotted
    pub dash: u8,
}

#[derive(Clone)]
pub enum Item {
    Text(Line),
    Rect { x: f32, y: f32, w: f32, h: f32, color: Rgb },
    /// A shape outline (already in page coordinates).
    Shape { path: Arc<Path>, fill: Option<Fill>, border: Option<Border>, shadow: bool },
    Line { x0: f32, y0: f32, x1: f32, y1: f32, color: Rgb, width: f32, dash: u8 },
    Image { x: f32, y: f32, w: f32, h: f32, img: Arc<Picture>, rotate: f32 },
    /// Things turned clockwise (in degrees) around a point.
    Turned { items: Vec<Item>, angle: f32, cx: f32, cy: f32 },
}

/// A decoded picture, with the part of it that is shown (fractions).
pub struct Picture {
    pub pix: Pixmap,
    pub crop: [f32; 4],
}

impl Item {
    pub fn shift(&mut self, dx: f32, dy: f32) {
        match self {
            Item::Text(l) => {
                l.x += dx;
                l.top += dy;
                l.baseline += dy;
            }
            Item::Rect { x, y, .. } | Item::Image { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Item::Line { x0, y0, x1, y1, .. } => {
                *x0 += dx;
                *x1 += dx;
                *y0 += dy;
                *y1 += dy;
            }
            Item::Shape { path, .. } => {
                if let Some(p) = (**path).clone().transform(Transform::from_translate(dx, dy)) {
                    *path = Arc::new(p);
                }
            }
            Item::Turned { items, cx, cy, .. } => {
                items.iter_mut().for_each(|i| i.shift(dx, dy));
                *cx += dx;
                *cy += dy;
            }
        }
    }

    /// Enlarges or shrinks everything, seen from 0, 0.
    pub fn scale(&mut self, k: f32) {
        match self {
            Item::Text(l) => {
                for v in [&mut l.x, &mut l.top, &mut l.height, &mut l.baseline] {
                    *v *= k;
                }
                l.styles.iter_mut().for_each(|s| {
                    s.size *= k;
                    s.dy *= k;
                });
                l.glyphs.iter_mut().for_each(|g| {
                    g.dx *= k;
                    g.x *= k;
                    g.w *= k;
                });
            }
            Item::Rect { x, y, w, h, .. } | Item::Image { x, y, w, h, .. } => [x, y, w, h].into_iter().for_each(|v| *v *= k),
            Item::Line { x0, y0, x1, y1, width, .. } => [x0, y0, x1, y1, width].into_iter().for_each(|v| *v *= k),
            Item::Shape { path, border, .. } => {
                if let Some(p) = (**path).clone().transform(Transform::from_scale(k, k)) {
                    *path = Arc::new(p);
                }
                if let Some(b) = border {
                    b.width *= k;
                }
            }
            Item::Turned { items, cx, cy, .. } => {
                items.iter_mut().for_each(|i| i.scale(k));
                *cx *= k;
                *cy *= k;
            }
        }
    }
}

pub struct Page {
    pub width: f32,
    pub height: f32,
    pub background: Fill,
    pub items: Vec<Item>,
}

/// Where a search match is drawn: page and box, as fractions of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub page: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn rgb(c: Rgb, alpha: f32) -> Color {
    let mut k = Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
    k.set_alpha(alpha.clamp(0.0, 1.0));
    k
}

/// Decodes a picture stored in a document, scaled down to a sensible size.
pub fn decode_picture(bytes: &[u8], crop: [f32; 4]) -> Option<Arc<Picture>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let img = if img.width().max(img.height()) > 1600 { img.thumbnail(1600, 1600) } else { img };
    let rgba = img.to_rgba8();
    let mut pix = Pixmap::new(rgba.width(), rgba.height())?;
    for (src, dst) in rgba.pixels().zip(pix.pixels_mut()) {
        *dst = tiny_skia::ColorU8::from_rgba(src[0], src[1], src[2], src[3]).premultiply();
    }
    Some(Arc::new(Picture { pix, crop }))
}

pub fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Option<Arc<Path>> {
    Rect::from_xywh(x, y, w.max(0.01), h.max(0.01)).map(|r| Arc::new(PathBuilder::from_rect(r)))
}

fn shader(fill: &Fill, bounds: Rect) -> Shader<'static> {
    match fill {
        Fill::Solid(c, a) => Shader::SolidColor(rgb(*c, *a)),
        Fill::Gradient(stops, angle) => {
            let (s, c) = angle.to_radians().sin_cos();
            let (cx, cy) = (bounds.left() + bounds.width() / 2.0, bounds.top() + bounds.height() / 2.0);
            let half = (bounds.width() * c.abs() + bounds.height() * s.abs()) / 2.0;
            let stops: Vec<GradientStop> = stops.iter().map(|(p, col, a)| GradientStop::new(p.clamp(0.0, 1.0), rgb(*col, *a))).collect();
            LinearGradient::new(Point::from_xy(cx - c * half, cy - s * half), Point::from_xy(cx + c * half, cy + s * half), stops, SpreadMode::Pad, Transform::identity()).unwrap_or(Shader::SolidColor(Color::WHITE))
        }
    }
}

fn stroke_of(width: f32, dash: u8, scale: f32) -> Stroke {
    // Hairlines stay visible at small zooms.
    let w = width.max(0.6 / scale);
    let pattern = match dash {
        1 => Some(vec![w * 4.0, w * 3.0]),
        2 => Some(vec![w, w * 2.0]),
        _ => None,
    };
    Stroke { width: w, dash: pattern.and_then(|p| StrokeDash::new(p, 0.0)), ..Default::default() }
}

/// Draws `page` `width` pixels wide.
pub fn render(page: &Page, width: u32) -> Option<RgbaImage> {
    let scale = width as f32 / page.width;
    let height = ((page.height * scale).round() as u32).clamp(1, 16_000);
    let mut pix = Pixmap::new(width.max(1), height)?;
    pix.fill(Color::WHITE);
    let ts = Transform::from_scale(scale, scale);
    let mut paint = Paint { anti_alias: true, ..Default::default() };
    if let Some(full) = Rect::from_xywh(0.0, 0.0, page.width, page.height) {
        paint.shader = shader(&page.background, full);
        pix.fill_rect(full, &paint, ts, None);
    }
    let mut fs = fonts();
    let mut cache = SwashCache::new();
    draw_items(&mut pix, &page.items, ts, scale, false, &mut fs, &mut cache);
    drop(fs);
    let (w, h) = (pix.width(), pix.height());
    // Pages are opaque, so premultiplied and straight colours are the same.
    Some(RgbaImage { width: w, height: h, pixels: pix.take() })
}

/// `turned`: `ts` rotates, so text is drawn from its outlines.
fn draw_items(pix: &mut Pixmap, items: &[Item], ts: Transform, scale: f32, turned: bool, fs: &mut FontSystem, cache: &mut SwashCache) {
    let mut paint = Paint { anti_alias: true, ..Default::default() };
    for item in items {
        match item {
            Item::Turned { items, angle, cx, cy } => draw_items(pix, items, ts.pre_concat(Transform::from_rotate_at(*angle, *cx, *cy)), scale, true, fs, cache),
            Item::Rect { x, y, w, h, color } => {
                if let Some(r) = Rect::from_xywh(*x, *y, w.max(0.01), h.max(0.01)) {
                    paint.shader = Shader::SolidColor(rgb(*color, 1.0));
                    pix.fill_rect(r, &paint, ts, None);
                }
            }
            Item::Line { x0, y0, x1, y1, color, width, dash } => {
                let mut pb = PathBuilder::new();
                pb.move_to(*x0, *y0);
                pb.line_to(*x1, *y1);
                if let Some(p) = pb.finish() {
                    paint.shader = Shader::SolidColor(rgb(*color, 1.0));
                    pix.stroke_path(&p, &paint, &stroke_of(*width, *dash, scale), ts, None);
                }
            }
            Item::Shape { path, fill, border, shadow } => {
                if *shadow {
                    paint.shader = Shader::SolidColor(rgb(0, 0.12));
                    pix.fill_path(path, &paint, FillRule::Winding, ts.pre_translate(1.5, 2.0), None);
                }
                if let Some(f) = fill {
                    paint.shader = shader(f, path.bounds());
                    pix.fill_path(path, &paint, FillRule::Winding, ts, None);
                }
                if let Some(b) = border {
                    paint.shader = Shader::SolidColor(rgb(b.color, 1.0));
                    pix.stroke_path(path, &paint, &stroke_of(b.width, b.dash, scale), ts, None);
                }
            }
            Item::Image { x, y, w, h, img, rotate } => {
                let [l, t, r, b] = img.crop;
                let (iw, ih) = (img.pix.width() as f32, img.pix.height() as f32);
                let (cw, ch) = ((iw * (1.0 - l - r)).max(1.0), (ih * (1.0 - t - b)).max(1.0));
                let (sx, sy) = (w / cw, h / ch);
                let mut t2 = ts.pre_translate(*x, *y);
                if *rotate != 0.0 {
                    t2 = t2.pre_concat(Transform::from_rotate_at(*rotate, w / 2.0, h / 2.0));
                }
                let quality = if sx * scale < 0.9 { tiny_skia::FilterQuality::Bicubic } else { tiny_skia::FilterQuality::Bilinear };
                if img.crop.iter().all(|c| c.abs() < 0.001) {
                    // Large reductions look jagged with bicubic alone.
                    let target = (w * scale).max(1.0) as u32;
                    if *rotate == 0.0 && !turned && img.pix.width() > target * 2 {
                        if let Some(small) = shrink(&img.pix, target, ((h * scale).max(1.0)) as u32) {
                            pix.draw_pixmap((x * scale).round() as i32, (y * scale).round() as i32, small.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                            continue;
                        }
                    }
                    pix.draw_pixmap(0, 0, img.pix.as_ref(), &PixmapPaint { quality, ..Default::default() }, t2.pre_scale(sx, sy), None);
                } else if let Some(rect) = Rect::from_xywh(0.0, 0.0, *w, *h) {
                    paint.shader = tiny_skia::Pattern::new(img.pix.as_ref(), SpreadMode::Pad, quality, 1.0, Transform::from_scale(sx, sy).pre_translate(-l * iw, -t * ih));
                    pix.fill_rect(rect, &paint, t2, None);
                }
            }
            Item::Text(line) if turned => {
                for g in &line.glyphs {
                    let Some(st) = line.styles.get(g.style as usize) else { continue };
                    // Outlines at a large size, scaled down by the transform.
                    let size = (st.size * scale).clamp(16.0, 200.0);
                    let (key, ..) = CacheKey::new(st.font, g.id, size, (0.0, 0.0), fontdb::Weight(st.weight), st.flags);
                    let Some(outline) = cache.get_outline_commands(fs, key) else { continue };
                    let mut pb = PathBuilder::new();
                    for c in outline {
                        use cosmic_text::Command;
                        match c {
                            Command::MoveTo(p) => pb.move_to(p.x, -p.y),
                            Command::LineTo(p) => pb.line_to(p.x, -p.y),
                            Command::QuadTo(a, p) => pb.quad_to(a.x, -a.y, p.x, -p.y),
                            Command::CurveTo(a, b, p) => pb.cubic_to(a.x, -a.y, b.x, -b.y, p.x, -p.y),
                            Command::Close => pb.close(),
                        }
                    }
                    if let Some(p) = pb.finish() {
                        let k = st.size / size;
                        paint.shader = Shader::SolidColor(rgb(st.color, 1.0));
                        pix.fill_path(&p, &paint, FillRule::Winding, ts.pre_translate(line.x + g.dx, line.baseline + st.dy).pre_scale(k, k), None);
                    }
                }
            }
            Item::Text(line) => {
                for g in &line.glyphs {
                    let Some(st) = line.styles.get(g.style as usize) else { continue };
                    let (key, gx, gy) = CacheKey::new(st.font, g.id, st.size * scale, ((line.x + g.dx) * scale, (line.baseline + st.dy) * scale), fontdb::Weight(st.weight), st.flags);
                    draw_glyph(pix, fs, cache, key, gx, gy, st.color);
                }
            }
        }
    }
}

fn shrink(src: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    let buf = image::RgbaImage::from_raw(src.width(), src.height(), src.data().to_vec())?;
    let small = image::imageops::resize(&buf, w.max(1), h.max(1), image::imageops::FilterType::Triangle);
    Pixmap::from_vec(small.into_raw(), tiny_skia::IntSize::from_wh(w.max(1), h.max(1))?)
}

fn draw_glyph(pix: &mut Pixmap, fs: &mut FontSystem, cache: &mut SwashCache, key: CacheKey, gx: i32, gy: i32, color: Rgb) {
    let Some(img) = cache.get_image(fs, key) else { return };
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let (x0, y0) = (gx + img.placement.left, gy - img.placement.top);
    let (w, h) = (img.placement.width as i32, img.placement.height as i32);
    let (r, g, b) = (color >> 16 & 255, color >> 8 & 255, color & 255);
    let px = pix.pixels_mut();
    for y in 0..h {
        let ty = y0 + y;
        if ty < 0 || ty >= ph {
            continue;
        }
        for x in 0..w {
            let tx = x0 + x;
            if tx < 0 || tx >= pw {
                continue;
            }
            let i = (y * w + x) as usize;
            let (sr, sg, sb, a) = match img.content {
                SwashContent::Mask => (r, g, b, img.data.get(i).copied().unwrap_or(0) as u32),
                _ => {
                    let d = |k: usize| img.data.get(i * 4 + k).copied().unwrap_or(0) as u32;
                    (d(0), d(1), d(2), d(3))
                }
            };
            if a == 0 {
                continue;
            }
            let dst = &mut px[(ty * pw + tx) as usize];
            let mix = |s: u32, d: u8| ((s * a + d as u32 * (255 - a) + 127) / 255) as u8;
            if let Some(c) = PremultipliedColorU8::from_rgba(mix(sr, dst.red()), mix(sg, dst.green()), mix(sb, dst.blue()), 255) {
                *dst = c;
            }
        }
    }
}

/// Finds `query` (case-insensitive) in positioned text lines. `lines` yields
/// each line's text with a function giving the box of a byte range.
pub fn find_in_lines(page: &Page, number: u32, query: &str, out: &mut Vec<Hit>, limit: usize) {
    let q = query.to_lowercase();
    if !q.is_empty() {
        find_in(&page.items, page, number, &q, Transform::identity(), out, limit);
    }
}

fn find_in(items: &[Item], page: &Page, number: u32, q: &str, ts: Transform, out: &mut Vec<Hit>, limit: usize) {
    for item in items {
        let l = match item {
            Item::Text(l) => l,
            Item::Turned { items, angle, cx, cy } => {
                find_in(items, page, number, q, ts.pre_concat(Transform::from_rotate_at(*angle, *cx, *cy)), out, limit);
                continue;
            }
            _ => continue,
        };
        for (start, end) in matches(&l.text, q) {
            if out.len() >= limit {
                return;
            }
            let (mut x0, mut x1) = (f32::MAX, f32::MIN);
            for g in &l.glyphs {
                if (g.start as usize) >= start && (g.start as usize) < end {
                    x0 = x0.min(g.x);
                    x1 = x1.max(g.x + g.w);
                }
            }
            let Some(r) = Rect::from_ltrb(l.x + x0.min(x1), l.top, l.x + x1, l.top + l.height).filter(|_| x1 > x0).and_then(|r| r.transform(ts)) else { continue };
            out.push(Hit { page: number, x: r.left() / page.width, y: r.top() / page.height, w: r.width() / page.width, h: r.height() / page.height });
        }
    }
}

/// Byte ranges of `lower_query` in `text`, ignoring case.
pub fn matches(text: &str, lower_query: &str) -> Vec<(usize, usize)> {
    // Lower-casing can change lengths, so keep a map back to the original.
    let mut lower = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    for (i, c) in text.char_indices() {
        for l in c.to_lowercase() {
            for _ in 0..l.len_utf8() {
                map.push(i);
            }
            lower.push(l);
        }
    }
    map.push(text.len());
    let mut v = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find(lower_query) {
        let (s, e) = (at + i, at + i + lower_query.len());
        v.push((map[s], map[e]));
        at = e;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_ignore_case_and_keep_positions() {
        assert_eq!(matches("Rust and RUST", "rust"), vec![(0, 4), (9, 13)]);
        // "İ" grows when lower-cased.
        assert_eq!(matches("İx Abc", "abc"), vec![(4, 7)]);
    }

    #[test]
    fn draws_shapes_at_any_size() {
        let page = Page { width: 100.0, height: 50.0, background: Fill::Solid(0xFFFFFF, 1.0), items: vec![Item::Rect { x: 50.0, y: 0.0, w: 50.0, h: 50.0, color: 0x112233 }] };
        for w in [100u32, 333] {
            let img = render(&page, w).unwrap();
            assert_eq!(img.width, w);
            let at = |x: u32, y: u32| &img.pixels[((y * img.width + x) * 4) as usize..][..4];
            assert_eq!(at(w / 4, 5), [255, 255, 255, 255]);
            assert_eq!(at(w * 3 / 4, 5), [0x11, 0x22, 0x33, 255]);
        }
    }

    #[test]
    fn turned_text_is_drawn_turned_and_found() {
        use crate::preview::flow::{Align, CharStyle, Layouter, LineHeight};
        let mut fs = fonts();
        let st = CharStyle { size: 20.0, ..Default::default() };
        let (lines, _) = Layouter::new(&mut fs).text(&[("SIDEWAYS".into(), st)], 500.0, Align::Left, LineHeight::Multiple(1.0), false);
        drop(fs);
        let mut items = lines.into_iter().next().unwrap().1;
        items.iter_mut().for_each(|i| i.shift(50.0, 88.0));
        let page = Page { width: 200.0, height: 200.0, background: Fill::Solid(0xFFFFFF, 1.0), items: vec![Item::Turned { items, angle: 90.0, cx: 100.0, cy: 100.0 }] };
        let img = render(&page, 200).unwrap();
        let ink: Vec<(u32, u32)> = (0..200 * 200).filter(|i| img.pixels[i * 4] < 128).map(|i| (i as u32 % 200, i as u32 / 200)).collect();
        let (w, h) = (ink.iter().map(|p| p.0).max().unwrap() - ink.iter().map(|p| p.0).min().unwrap(), ink.iter().map(|p| p.1).max().unwrap() - ink.iter().map(|p| p.1).min().unwrap());
        assert!(h > 60 && w < 30, "{w} x {h}");
        let mut hits = vec![];
        find_in_lines(&page, 0, "ways", &mut hits, 5);
        assert!(hits.len() == 1 && hits[0].h > hits[0].w, "{hits:?}");
    }

    #[test]
    fn this_computer_has_fonts() {
        let (all, _) = font_families();
        assert!(!all.is_empty());
    }
}
