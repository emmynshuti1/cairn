//! One interface for everything previewed as pages: size, drawing at any
//! width, and searching.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::flow::{paginate, FlowDoc};
use super::pdfdoc::PdfFile;
use super::scene::{self, Hit, Page};
use super::{docx, legacy, pptx, richdoc, RgbaImage};

enum Source {
    Pdf(PdfFile),
    Scenes(Vec<Page>),
}

pub struct PagedDoc {
    source: Source,
    /// Page sizes in points.
    pub sizes: Vec<(f32, f32)>,
    /// "page", "slide"
    pub unit: &'static str,
    /// The document was cut off at the page limit.
    pub truncated: bool,
}

/// Formats drawn as pages, by extension.
pub fn supported(ext: &str) -> bool {
    matches!(
        ext,
        "pdf" | "doc" | "dot" | "ppt" | "pps" | "pot" | "docx" | "docm" | "dotx" | "dotm" | "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "odt" | "ott" | "fodt" | "odp" | "otp" | "rtf" | "epub" | "md" | "markdown" | "html" | "htm" | "xhtml" | "ttf" | "otf" | "ttc"
    )
}

/// Pages that are really source files: the text view is offered as well.
pub fn has_source_view(ext: &str) -> bool {
    matches!(ext, "md" | "markdown" | "html" | "htm" | "xhtml")
}

/// Formats Office (or LibreOffice) can turn into an exact PDF copy.
pub fn convertible(ext: &str) -> bool {
    matches!(ext, "doc" | "docx" | "docm" | "dot" | "dotx" | "rtf" | "odt" | "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" | "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "odp")
}

impl PagedDoc {
    pub fn open(path: &Path, ext: &str) -> Result<PagedDoc, String> {
        // A malformed file must never take the preview thread down.
        let p: PathBuf = path.into();
        let e = ext.to_string();
        std::panic::catch_unwind(move || Self::open_inner(&p, &e)).unwrap_or_else(|_| Err("This file couldn't be laid out.".into()))
    }

    fn open_inner(path: &Path, ext: &str) -> Result<PagedDoc, String> {
        let text = || -> Result<String, String> {
            if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 16 * 1024 * 1024 {
                return Err("too large".into());
            }
            let b = std::fs::read(path).map_err(|e| e.to_string())?;
            super::text::decode(&b, true).map(|t| t.0).map_err(|_| "This file isn't text.".to_string())
        };
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut unit = "page";
        let (pages, truncated) = match ext {
            "pdf" => {
                let pdf = PdfFile::open(path)?;
                return Ok(PagedDoc { sizes: pdf.sizes.clone(), source: Source::Pdf(pdf), unit, truncated: false });
            }
            "ppt" | "pps" | "pot" => {
                unit = "slide";
                legacy::read_ppt(path, &mut scene::fonts())?
            }
            // Some programs give RTF or newer files the old ending.
            "doc" | "dot" => match std::fs::File::open(path).and_then(|mut f| { let mut b = [0; 5]; std::io::Read::read(&mut f, &mut b).map(|_| b) }) {
                Ok(b) if &b == b"{\\rtf" => flow(&richdoc::read_rtf(&std::fs::read(path).map_err(|e| e.to_string())?)),
                Ok(b) if b.starts_with(b"PK") => flow(&docx::read(path)?),
                _ => flow(&legacy::read_doc(path)?),
            },
            "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" => {
                unit = "slide";
                pptx::read(path, &mut scene::fonts())?
            }
            "odp" | "otp" => {
                unit = "slide";
                (richdoc::read_odp(path, &mut scene::fonts())?, false)
            }
            "docx" | "docm" | "dotx" | "dotm" => flow(&docx::read(path)?),
            "odt" | "ott" => flow(&richdoc::read_odt(path)?),
            "rtf" => flow(&richdoc::read_rtf(&std::fs::read(path).map_err(|e| e.to_string())?)),
            "epub" => flow(&richdoc::read_epub(path)?),
            "md" | "markdown" => flow(&richdoc::read_markdown(&text()?, dir)),
            "html" | "htm" | "xhtml" => flow(&richdoc::read_html(&text()?, dir)),
            "ttf" | "otf" | "ttc" => {
                let doc = richdoc::font_sample(path, &mut scene::fonts())?;
                flow(&doc)
            }
            _ => return Err("Unsupported document type".into()),
        };
        Ok(PagedDoc { sizes: pages.iter().map(|p| (p.width, p.height)).collect(), source: Source::Scenes(pages), unit, truncated })
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    pub fn render(&self, page: usize, width: u32) -> Option<RgbaImage> {
        match &self.source {
            Source::Pdf(p) => p.render(page, width),
            Source::Scenes(v) => scene::render(v.get(page)?, width),
        }
    }

    /// Every match of `query`, ignoring case, in reading order.
    pub fn find(&self, query: &str, limit: usize, cancel: &AtomicBool) -> Vec<Hit> {
        let q = query.to_lowercase();
        let mut out = Vec::new();
        if q.trim().is_empty() {
            return out;
        }
        for i in 0..self.len() {
            if cancel.load(Ordering::Relaxed) || out.len() >= limit {
                break;
            }
            match &self.source {
                Source::Pdf(p) => p.find(i, &q, &mut out, limit),
                Source::Scenes(v) => scene::find_in_lines(&v[i], i as u32, &q, &mut out, limit),
            }
        }
        out
    }
}

fn flow(doc: &FlowDoc) -> (Vec<Page>, bool) {
    paginate(&mut scene::fonts(), doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str) -> PagedDoc {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name);
        PagedDoc::open(&p, &crate::fs::entry::extension_of(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    #[test]
    fn every_sample_document_becomes_pages() {
        for name in ["report.docx", "pitch.pptx", "letter.odt", "memo.rtf", "notes.md", "sample.pdf", "old.doc", "old.ppt", "equations.docx", "turned.pptx"] {
            let d = sample(name);
            assert!(!d.is_empty(), "{name}");
            let img = d.render(0, 300).unwrap_or_else(|| panic!("{name} draws"));
            assert!((img.width as i32 - 300).abs() <= 1, "{name}");
            let ink = img.pixels.chunks(4).filter(|p| p[0] < 200 || p[1] < 200 || p[2] < 200).count();
            assert!(ink > 100, "{name}: something is drawn ({ink})");
        }
    }

    #[test]
    fn charts_diagrams_equations_and_sections_are_drawn() {
        let d = sample("equations.docx");
        let Source::Scenes(pages) = &d.source else { panic!() };
        let count = |t: &str| d.find(t, 9, &AtomicBool::new(false)).len();
        let find = |t: &str| count(t) > 0;
        // SmartArt's texts (a wider substitute font may wrap "Step 2"), and
        // nothing left as a labelled box
        assert!(!find("open the file to see it"));
        assert_eq!(count("Step"), 3);
        // Turned table headings
        assert!(pages.iter().flat_map(|p| &p.items).filter(|i| matches!(i, super::scene::Item::Turned { .. })).count() >= 2);
        // Portrait first, landscape last
        let (a, b) = (d.sizes[0], d.sizes[d.len() - 1]);
        assert!(a.0 < a.1 && b.0 > b.1 && find("landscape"), "{:?}", d.sizes);
        let d = sample("charts.docx");
        let find = |t: &str| !d.find(t, 5, &AtomicBool::new(false)).is_empty();
        assert!(find("Visitors by month") && find("Jan") && !find("open the file to see it"));
    }

    #[test]
    fn finds_words_on_pages() {
        let d = sample("report.docx");
        let hits = d.find("quarterly", 50, &AtomicBool::new(false));
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.w > 0.0 && h.x + h.w <= 1.0));
        assert!(d.find("no such words here", 50, &AtomicBool::new(false)).is_empty());
    }
}
