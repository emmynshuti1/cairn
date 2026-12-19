//! PDF pages and their text, with a pure-Rust engine that works the same on
//! Windows, macOS and Linux.

use std::path::Path;
use std::sync::Arc;

use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask};
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};

use super::scene::{matches, Hit};
use super::RgbaImage;

/// Larger files aren't read into memory.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub struct PdfFile {
    pdf: Pdf,
    /// Page sizes in points.
    pub sizes: Vec<(f32, f32)>,
}

/// Runs PDF code so that a malformed file can't take the app down.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

impl PdfFile {
    pub fn open(path: &Path) -> Result<PdfFile, String> {
        let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if len > MAX_BYTES {
            return Err("This PDF is too large to preview.".into());
        }
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        let pdf = guarded(|| Pdf::new(data)).ok_or("This PDF is damaged.")?.map_err(|e| {
            let m = format!("{e:?}").to_lowercase();
            if m.contains("password") || m.contains("decrypt") { "This PDF is protected with a password.".to_string() } else { "This PDF can't be read.".to_string() }
        })?;
        let sizes: Vec<(f32, f32)> = pdf.pages().iter().map(|p| p.render_dimensions()).map(|(w, h)| (w.max(1.0), h.max(1.0))).collect();
        if sizes.is_empty() {
            return Err("This PDF has no pages.".into());
        }
        Ok(PdfFile { pdf, sizes })
    }

    pub fn render(&self, page: usize, width: u32) -> Option<RgbaImage> {
        let (w, h) = *self.sizes.get(page)?;
        let scale = (width as f32 / w).min(16_000.0 / h.max(w));
        guarded(|| {
            let pages = self.pdf.pages();
            let cache = RenderCache::new();
            let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: hayro::vello_cpu::color::palette::css::WHITE };
            let pix = render(&pages[page], &cache, &InterpreterSettings::default(), &RenderSettings::default(), &settings);
            let (pw, ph) = (pix.width() as u32, pix.height() as u32);
            // The page is opaque, so premultiplied colours need no change.
            let mut pixels = Vec::with_capacity((pw * ph * 4) as usize);
            for p in pix.data() {
                pixels.extend_from_slice(&[p.r, p.g, p.b, 255]);
            }
            RgbaImage { width: pw, height: ph, pixels }
        })
    }

    /// The text of a page as lines of positioned characters.
    fn lines(&self, page: usize) -> Vec<TextLine> {
        let Some(&(w, h)) = self.sizes.get(page) else { return vec![] };
        guarded(|| {
            let pages = self.pdf.pages();
            let p = &pages[page];
            let cache = InterpreterCache::new();
            let mut ctx = Context::new(p.initial_transform(true).to_kurbo(), Rect::new(0.0, 0.0, w as f64, h as f64), &cache, p.xref(), InterpreterSettings::default());
            let mut sink = TextSink { chars: Vec::new() };
            interpret_page(p, &mut ctx, &mut sink);
            group(sink.chars)
        })
        .unwrap_or_default()
    }

    pub fn find(&self, page: usize, lower_query: &str, out: &mut Vec<Hit>, limit: usize) {
        let Some(&(w, h)) = self.sizes.get(page) else { return };
        for l in self.lines(page) {
            for (s, e) in matches(&l.text, lower_query) {
                if out.len() >= limit {
                    return;
                }
                let inside: Vec<&Char> = l.chars.iter().filter(|(i, _)| *i >= s && *i < e).map(|(_, c)| c).collect();
                let x0 = inside.iter().map(|c| c.x).fold(f32::MAX, f32::min);
                let x1 = inside.iter().map(|c| c.x + c.w).fold(f32::MIN, f32::max);
                if let Some(first) = inside.first() {
                    let top = first.y - first.size * 0.85;
                    out.push(Hit { page: page as u32, x: x0 / w, y: top / h, w: (x1 - x0).max(2.0) / w, h: first.size * 1.15 / h });
                }
            }
        }
    }

    pub fn page_text(&self, page: usize) -> String {
        self.lines(page).into_iter().map(|l| l.text).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Clone)]
struct Char {
    text: String,
    x: f32,
    /// Baseline, from the top of the page.
    y: f32,
    w: f32,
    size: f32,
}

struct TextLine {
    text: String,
    /// Byte offset in `text` → the character drawn there.
    chars: Vec<(usize, Char)>,
}

/// Joins characters into lines: same baseline, with a space where there is a
/// visible gap.
fn group(chars: Vec<Char>) -> Vec<TextLine> {
    let mut lines: Vec<TextLine> = Vec::new();
    let mut prev: Option<Char> = None;
    for c in chars {
        let same = prev.as_ref().is_some_and(|p| (p.y - c.y).abs() < p.size.max(c.size) * 0.35 && c.x > p.x - p.size * 0.5 && c.x - (p.x + p.w) < p.size * 3.0);
        if !same {
            lines.push(TextLine { text: String::new(), chars: vec![] });
        }
        let l = lines.last_mut().expect("just pushed");
        if let (true, Some(p)) = (same, &prev) {
            if c.x - (p.x + p.w) > p.size * 0.18 && !l.text.ends_with(' ') && c.text != " " {
                l.text.push(' ');
            }
        }
        l.chars.push((l.text.len(), c.clone()));
        l.text.push_str(&c.text);
        prev = Some(c);
    }
    lines
}

struct TextSink {
    chars: Vec<Char>,
}

impl<'a> Device<'a> for TextSink {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let at = |t: Affine, x: f64, y: f64| props.transform * t * Point::new(x, y);
        let glyphs = run.glyphs();
        for (i, g) in glyphs.iter().enumerate() {
            let Some(u) = g.as_unicode() else { continue };
            let text = unicode_text(&u);
            if text.is_empty() || self.chars.len() > 400_000 {
                continue;
            }
            let origin = at(g.transform(), 0.0, 0.0);
            // Glyph space is 1000 units per em.
            let up = at(g.transform(), 0.0, 1000.0);
            let size = ((up.x - origin.x).powi(2) + (up.y - origin.y).powi(2)).sqrt().clamp(1.0, 500.0) as f32;
            // The next glyph's position is the best measure of this one's width.
            let next = glyphs.get(i + 1).map(|n| at(n.transform(), 0.0, 0.0)).map(|n| (n.x - origin.x) as f32).filter(|w| *w > 0.0 && *w < size * 1.6);
            self.chars.push(Char { text, x: origin.x as f32, y: origin.y as f32, w: next.unwrap_or(size * 0.5), size });
        }
    }
}

fn unicode_text(u: &hayro::hayro_interpret::hayro_cmap::BfString) -> String {
    use hayro::hayro_interpret::hayro_cmap::BfString;
    let s: String = match u {
        BfString::Char(c) => c.to_string(),
        BfString::String(s) => s.to_string(),
    };
    // Ligatures are searched as separate letters.
    s.chars().filter(|c| !c.is_control()).map(|c| match c { 'ﬁ' => "fi".into(), 'ﬂ' => "fl".into(), 'ﬀ' => "ff".into(), 'ﬃ' => "ffi".into(), 'ﬄ' => "ffl".into(), '\u{A0}' => " ".into(), c => c.to_string() }).collect()
}

/// One page as a picture, for thumbnails.
pub fn thumbnail(path: &Path, width: u32) -> Option<RgbaImage> {
    PdfFile::open(path).ok()?.render(0, width)
}

/// Shared between the render and search threads.
pub type SharedPdf = Arc<PdfFile>;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PdfFile {
        PdfFile::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("sample.pdf")).expect("sample")
    }

    #[test]
    fn renders_pages_at_the_asked_width() {
        let pdf = sample();
        assert_eq!(pdf.sizes.len(), 2);
        let img = pdf.render(1, 400).expect("page 2");
        assert!((img.width as i32 - 400).abs() <= 1 && img.height > 400);
        assert!(img.pixels.chunks(4).any(|p| p[0] < 100), "something is drawn");
    }

    #[test]
    fn finds_text_with_positions() {
        let pdf = sample();
        let all: String = (0..2).map(|p| pdf.page_text(p) + "\n").collect();
        let word = all.split(|c: char| !c.is_alphabetic()).find(|w| w.len() > 4).expect("text on the page").to_lowercase();
        let mut hits = Vec::new();
        (0..2).for_each(|p| pdf.find(p, &word, &mut hits, 100));
        assert!(!hits.is_empty(), "{word:?} in {all:?}");
        for h in hits {
            assert!(h.x >= 0.0 && h.y >= 0.0 && h.x + h.w <= 1.01 && h.y + h.h <= 1.01, "{h:?}");
        }
    }

    #[test]
    fn damaged_files_are_refused() {
        let p = std::env::temp_dir().join(format!("cairn-bad-{}.pdf", std::process::id()));
        std::fs::write(&p, b"%PDF-1.4 nothing here").unwrap();
        assert!(PdfFile::open(&p).is_err());
        std::fs::remove_file(&p).unwrap();
    }
}
