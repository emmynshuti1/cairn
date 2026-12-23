//! Thumbnails Cairn draws itself: the first page of documents, the start of
//! code and text, the corner of spreadsheets, and SVG pictures. No other
//! program has to be installed for them.

use std::path::Path;

use super::flow::{paginate, Block, Cell, CharStyle, FlowDoc, Inline, LineHeight, PageSetup, Para, Row, Table};
use super::highlight::{highlight_line, lang_for, State, Tok};
use super::paged::PagedDoc;
use super::{scene, sheet, RgbaImage};

/// Larger files take too long to read for a small picture.
const LIMIT: u64 = 12 * 1024 * 1024;
const PDF_LIMIT: u64 = 80 * 1024 * 1024;
const MONO: &str = "Cascadia Mono";

/// A picture about `size` pixels wide of what is in the file, if Cairn can
/// read this kind. The file must be on this computer (not only in the cloud).
pub fn draw(path: &Path, ext: &str, size: u32) -> Option<RgbaImage> {
    let len = std::fs::metadata(path).ok()?.len();
    if len == 0 || len > if ext == "pdf" { PDF_LIMIT } else { LIMIT } {
        return None;
    }
    let (path, ext) = (path.to_path_buf(), ext.to_string());
    // A malformed file must never take the thumbnail thread down.
    std::panic::catch_unwind(move || draw_inner(&path, &ext, size)).ok().flatten()
}

fn draw_inner(path: &Path, ext: &str, size: u32) -> Option<RgbaImage> {
    match ext {
        "svg" => svg(path, size),
        "xlsx" | "xlsm" | "xltx" | "xls" | "xlt" | "csv" | "tsv" | "ods" => spreadsheet(path, ext, size),
        // Their source says more at this size than a half-loaded page.
        _ if super::paged::supported(ext) && !matches!(ext, "html" | "htm" | "xhtml") => {
            let doc = PagedDoc::open(path, ext).ok().filter(|d| !d.is_empty())?;
            let (w, h) = doc.sizes[0];
            if h <= w {
                return doc.render(0, size).map(edged); // slides and wide pages
            }
            // The upper part of the page, without most of its margins, so
            // that headings can be read.
            doc.render(0, (size as f32 * 1.16) as u32).map(|p| edged(upper_part(p, size)))
        }
        _ => text(path, ext, size),
    }
}

/// From a page drawn a little larger: `size` high, without the side margins.
fn upper_part(p: RgbaImage, size: u32) -> RgbaImage {
    let w = (size as f32 * 0.86) as u32;
    let (w, h) = (w.min(p.width), size.min(p.height));
    let (x, y) = ((p.width - w) / 2, (p.height as f32 * 0.035) as u32);
    let y = y.min(p.height - h);
    let pixels = (y..y + h).flat_map(|r| p.pixels[((r * p.width + x) * 4) as usize..((r * p.width + x + w) * 4) as usize].iter().copied()).collect();
    RgbaImage { width: w, height: h, pixels }
}

/// A thin line around the page, so that it stands out from a white list.
fn edged(mut p: RgbaImage) -> RgbaImage {
    let (w, h) = (p.width as usize, p.height as usize);
    for y in 0..h {
        for x in 0..w {
            // Three pixels, because lists show it at a third of the size.
            if x < 3 || y < 3 || x + 3 >= w || y + 3 >= h {
                p.pixels[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[196, 202, 208, 255]);
            }
        }
    }
    p
}

fn page(width: f32, height: f32, margin: f32, blocks: Vec<Block>, size: u32) -> Option<RgbaImage> {
    let setup = PageSetup { width, height, margins: [margin; 4], header_at: 0.0, footer_at: 0.0 };
    let (pages, _) = paginate(&mut scene::fonts(), &FlowDoc { setup, blocks, ..Default::default() });
    scene::render(pages.first()?, size).map(edged)
}

fn token_colour(t: Tok) -> u32 {
    match t {
        Tok::Keyword => 0x8A3FC7,
        Tok::Str => 0x3D7A1F,
        Tok::Comment => 0x8A939C,
        Tok::Number => 0xB5591A,
        Tok::Type => 0x1F6FB5,
        Tok::Punct => 0x5F6872,
        Tok::Tag => 0xC03535,
        Tok::Plain => 0x22282E,
    }
}

/// The first lines, coloured like in the preview.
fn text(path: &Path, ext: &str, size: u32) -> Option<RgbaImage> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(path).ok()?.take(6000).read_to_end(&mut start).ok()?;
    let (text, _) = super::text::decode(&start, true).ok()?;
    let mut state = State::default();
    let lang = lang_for(ext);
    let mut blocks = Vec::new();
    for line in text.lines().take(17) {
        let line: String = line.replace('\t', "    ").chars().take(52).collect();
        let style = |colour| CharStyle { font: Some(MONO.into()), size: 10.0, color: colour, ..Default::default() };
        let mut inlines: Vec<Inline> = highlight_line(&line, lang, &mut state).into_iter().map(|(t, s)| Inline::Text(s, style(token_colour(t)))).collect();
        if inlines.is_empty() {
            inlines.push(Inline::Text(" ".into(), style(0)));
        }
        blocks.push(Block::Para(Para { inlines, after: 0.0, line: LineHeight::Exact(13.0), ..Default::default() }));
    }
    (!blocks.is_empty()).then(|| page(300.0, 232.0, 12.0, blocks, size))?
}

/// The upper left corner of the first sheet.
fn spreadsheet(path: &Path, ext: &str, size: u32) -> Option<RgbaImage> {
    let (book, s) = match ext {
        "csv" | "tsv" | "ods" => match super::office::extract(path, 40).ok()? {
            super::office::Doc::Table(t) => sheet::plain(t.rows, &t.sheet, t.truncated, true),
            _ => return None,
        },
        "xls" | "xlt" => super::legacy::read_xls(path, 0).ok()?,
        _ => {
            let b = sheet::Workbook::open(path).ok()?;
            let s = b.sheet(path, 0).ok()?;
            (b, s)
        }
    };
    let used = s.rows.iter().take(14).map(|r| r.cells.iter().rposition(|c| !c.text.is_empty()).map_or(0, |i| i + 1)).max().unwrap_or(0);
    if used == 0 {
        return None;
    }
    let mut cols: Vec<f32> = Vec::new();
    for i in 0..used.max(3) {
        let w = s.widths.get(i).copied().unwrap_or(sheet::DEFAULT_WIDTH).clamp(24.0, 220.0) * 0.75;
        if !cols.is_empty() && cols.iter().sum::<f32>() + w > 330.0 {
            break;
        }
        cols.push(w);
    }
    let line = Some((0xD5DADF, 0.6));
    let rows = (0..14)
        .map(|r| {
            let row = s.rows.get(r);
            let cells = (0..cols.len())
                .map(|c| {
                    let cell = row.and_then(|x| x.cells.get(c));
                    let st = cell.and_then(|x| book.styles.get(x.style as usize)).cloned().unwrap_or_default();
                    let text: String = cell.map(|x| x.text.chars().take((cols[c] / 4.6) as usize).collect()).unwrap_or_default();
                    let style = CharStyle { size: 9.5, bold: st.bold, italic: st.italic, color: st.color.unwrap_or(0x22282E), ..Default::default() };
                    let mut p = Para { inlines: vec![Inline::Text(if text.is_empty() { " ".into() } else { text }, style)], after: 0.0, line: LineHeight::Exact(12.5), ..Default::default() };
                    if cell.is_some_and(|x| x.number) {
                        p.align = super::flow::Align::Right;
                    }
                    Cell { blocks: vec![Block::Para(p)], span: 1, shade: st.fill, borders: [line; 4], ..Default::default() }
                })
                .collect();
            Row { cells, min_height: 15.5 }
        })
        .collect();
    let width = cols.iter().sum::<f32>();
    page(width + 8.0, (width * 0.76).clamp(120.0, 224.0), 4.0, vec![Block::Table(Table { cols, rows, padding: (3.0, 1.0), ..Default::default() })], size)
}

fn svg(path: &Path, size: u32) -> Option<RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(path).ok()?;
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let k = size as f32 / w.max(h);
    let mut pix = tiny_skia::Pixmap::new(((w * k) as u32).max(1), ((h * k) as u32).max(1))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pix.as_mut());
    let pixels = pix.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    Some(RgbaImage { width: pix.width(), height: pix.height(), pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Share of pixels that aren't paper.
    fn ink(i: &RgbaImage) -> f32 {
        i.pixels.chunks_exact(4).filter(|p| p[3] > 60 && (p[0] < 225 || p[1] < 225 || p[2] < 225)).count() as f32 / (i.width * i.height) as f32
    }

    #[test]
    fn every_sample_gets_a_picture_with_something_on_it() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        for name in ["report.docx", "old.doc", "letter.odt", "memo.rtf", "notes.md", "pitch.pptx", "old.ppt", "budget.xlsx", "old.xls", "people.csv", "sample.pdf", "logo.svg", "hello.rs", "data.json"] {
            let ext = name.rsplit('.').next().unwrap();
            let img = draw(&dir.join(name), ext, 200).unwrap_or_else(|| panic!("no picture of {name}"));
            assert!(img.width <= 201 && img.height <= 260, "{name}: {}x{}", img.width, img.height);
            assert!(ink(&img) > 0.03, "{name} looks empty: {}", ink(&img));
        }
    }

    #[test]
    fn files_that_are_not_what_they_say_are_left_to_the_icon() {
        let d = std::env::temp_dir().join(format!("cairn-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for ext in ["docx", "xlsx", "pdf", "svg", "pptx", "doc"] {
            let f = d.join(format!("broken.{ext}"));
            std::fs::write(&f, [0u8, 159, 146, 150, 1, 2, 3, 0, 0]).unwrap();
            assert!(draw(&f, ext, 160).is_none(), "{ext}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
