//! Preview pane controller. A worker thread opens the selected file and
//! decides how to show it; documents become scrollable pages drawn on demand
//! by a second thread. Also: zoom, find, go to page, and exact Office copies.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelNotify, ModelTracker, SharedString};

use cairn::fs::entry::{extension_of, Category, Entry};
use cairn::platform;
use cairn::preview::paged::{self, PagedDoc};
use cairn::preview::scene::{matches, Hit};
use cairn::preview::sheet::{self, HAlign, Sheet, Workbook};
use cairn::preview::textdoc::{self, TextIndex};
use cairn::preview::{exact, highlight, text, RgbaImage};
use cairn::util::{format_count, format_datetime, format_size};

use super::model::{rgba_to_image, HexModel, TextDocModel};
use super::state::Location;
use super::theme::colour;
use super::tools::base_meta;
use super::{post, vec_model, App};
use crate::*;

/// Search stops collecting after this many matches.
const MAX_HITS: usize = 5000;
const GAP: f32 = 12.0;

/// Kind of preview while nothing is known yet.
const LOADING: i32 = 99;

pub struct PreviewRequest {
    id: u64,
    path: PathBuf,
    name: String,
    category: Category,
    size: u64,
    is_dir: bool,
    limit: u64,
    /// Show the text of Markdown and web pages instead of the page.
    source: bool,
    sheet: usize,
    /// The file lives inside this archive (extracted to a temp file first).
    archive: Option<(PathBuf, cairn::fs::archive::ArcEntry)>,
    password: Option<String>,
}

pub enum PreviewBody {
    /// Large or small text read lazily through a line index.
    TextDoc { path: PathBuf, index: Arc<TextIndex>, lang: highlight::Lang },
    Pages { path: PathBuf, doc: Arc<PagedDoc> },
    Sheet { path: PathBuf, book: Arc<Workbook>, sheet: Box<Sheet>, index: usize },
    Hex(PathBuf),
    Image { img: RgbaImage, dims: Option<(u32, u32)> },
    Svg(PathBuf),
    Thumb(Option<RgbaImage>),
    Folder(Option<usize>),
    Message { text: String, path: Option<PathBuf> },
}

/// A request to draw one page.
struct PageJob {
    generation: u64,
    doc: Arc<PagedDoc>,
    page: usize,
    width: u32,
}

/// What can be searched in the current preview.
enum Content {
    None,
    Pages(Pages),
    Text { path: PathBuf, index: Arc<TextIndex> },
    Sheet { sheet: Rc<Sheet>, model: Rc<SheetModel> },
}

struct Pages {
    doc: Arc<PagedDoc>,
    /// Viewport in logical pixels: width, height, scroll position.
    view: (f32, f32, f32),
    images: HashMap<usize, (u32, slint::Image)>,
    pending: HashSet<(usize, u32)>,
    hits: Vec<Hit>,
    shown: (usize, usize),
}

/// Search results in reading order: page hits, line numbers or cells.
#[derive(Default)]
struct Find {
    query: String,
    count: usize,
    current: usize,
    lines: Vec<u32>,
    cells: Vec<(u32, u32)>,
    running: bool,
    capped: bool,
}

pub struct PreviewCtl {
    tx: Sender<PreviewRequest>,
    pages_tx: Sender<PageJob>,
    pub id: u64,
    pub path: Option<PathBuf>,
    generation: u64,
    content: Content,
    /// Last known size of the view that shows pages.
    pages_area: (f32, f32),
    find: Find,
    find_cancel: Arc<AtomicBool>,
    /// The real file being shown (an extracted copy for archive members).
    file: Option<PathBuf>,
    source: bool,
    sheet: usize,
    pub typeahead: RefCell<(String, Instant)>,
}

impl PreviewCtl {
    pub fn new() -> PreviewCtl {
        let (tx, rx) = channel::<PreviewRequest>();
        std::thread::Builder::new()
            .name("cairn-preview".into())
            .stack_size(8 * 1024 * 1024) // deeply nested documents
            .spawn(move || {
                platform::thumbs::com_init(true);
                exact::clean_cache();
                while let Ok(mut req) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        req = newer; // only the latest selection matters
                    }
                    let (body, meta) = build_preview(&req);
                    let id = req.id;
                    post(move |app| app.preview_ready(id, body, meta));
                }
            })
            .expect("preview worker");
        let (pages_tx, pages_rx) = channel::<PageJob>();
        std::thread::Builder::new()
            .name("cairn-pages".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut queue: Vec<PageJob> = Vec::new();
                loop {
                    if queue.is_empty() {
                        match pages_rx.recv() {
                            Ok(j) => queue.push(j),
                            Err(_) => return,
                        }
                    }
                    queue.extend(pages_rx.try_iter());
                    let latest = queue.iter().map(|j| j.generation).max().unwrap_or(0);
                    queue.retain(|j| j.generation == latest);
                    // Newest requests first: those pages are on screen now.
                    let Some(j) = queue.pop() else { continue };
                    let img = j.doc.render(j.page, j.width);
                    let (g, page, width) = (j.generation, j.page, j.width);
                    drop(j);
                    post(move |app| app.page_ready(g, page, width, img));
                }
            })
            .expect("page worker");
        PreviewCtl {
            tx,
            pages_tx,
            id: 0,
            path: None,
            generation: 0,
            content: Content::None,
            pages_area: (0.0, 0.0),
            find: Find::default(),
            find_cancel: Arc::new(AtomicBool::new(false)),
            file: None,
            source: false,
            sheet: 0,
            typeahead: RefCell::new((String::new(), Instant::now())),
        }
    }
}

fn is_archive_ext(ext: &str) -> bool {
    matches!(ext, "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "tbz" | "tbz2" | "xz" | "txz" | "zst" | "tzst" | "cbz" | "cbr" | "jar" | "war" | "apk" | "nupkg" | "vsix" | "whl" | "xpi" | "appx" | "msix" | "aar" | "ipa")
}

fn message(text: impl Into<String>) -> PreviewBody {
    PreviewBody::Message { text: text.into(), path: None }
}

fn plain_sheet(path: &Path, rows: Vec<Vec<String>>, title: &str, truncated: bool) -> PreviewBody {
    let (book, sheet) = sheet::plain(rows, title, truncated, true);
    PreviewBody::Sheet { path: path.into(), book: Arc::new(book), sheet: Box::new(sheet), index: 0 }
}

fn build_preview(req: &PreviewRequest) -> (PreviewBody, Vec<(String, String)>) {
    if req.is_dir {
        let count = std::fs::read_dir(&req.path).map(|rd| rd.take(200_000).count()).ok();
        return (PreviewBody::Folder(count), vec![]);
    }
    // Files inside archives are extracted to a temporary copy first.
    let path = match &req.archive {
        Some((zip_path, entry)) => {
            if entry.size > req.limit.max(64 * 1024 * 1024) {
                return (message("This file is too large to preview from inside the archive. Extract it first."), vec![]);
            }
            match super::archives::extract_temp(zip_path, entry, req.password.as_deref(), req.limit.max(64 * 1024 * 1024)) {
                Ok(p) => p,
                Err(e) if e == cairn::fs::archive::NEEDS_PASSWORD => return (message("This file is protected. Open it to type the password."), vec![]),
                Err(e) => return (message(format!("Couldn't read this file from the archive: {e}")), vec![]),
            }
        }
        None => req.path.clone(),
    };
    let ext = extension_of(&req.name);
    let mut meta = platform::props::metadata(&path, req.category);
    // Programs often store "0 words" instead of leaving it out.
    meta.retain(|(_, v)| v != "0");
    if req.archive.is_none() && std::fs::metadata(&path).is_ok_and(|m| cairn::fs::entry::cloud_state(cairn::fs::entry::attributes(&m)) == 1) {
        // Reading it would download it from the cloud: show what the
        // provider offers instead.
        meta.insert(0, ("Availability".into(), "Online-only (not downloaded)".into()));
        let thumb = platform::thumbs::shell_image(&path, 768, platform::thumbs::ThumbMode::ThumbnailOnly);
        return match thumb {
            Some(t) => (PreviewBody::Thumb(Some(t)), meta),
            None => (message("This file is online-only. Open it to download it and see its contents."), meta),
        };
    }
    if ext == "svg" && !req.source {
        return (PreviewBody::Svg(path), meta);
    }
    if paged::supported(&ext) && !(req.source && paged::has_source_view(&ext)) {
        match PagedDoc::open(&path, &ext) {
            Ok(doc) => return (PreviewBody::Pages { path, doc: Arc::new(doc) }, meta),
            Err(e) if !paged::has_source_view(&ext) => return (PreviewBody::Message { text: e, path: Some(path) }, meta),
            Err(_) => {} // show the text instead
        }
    }
    match ext.as_str() {
        "xlsx" | "xlsm" | "xltx" | "xls" | "xlt" => {
            // A few programs give newer files the old ending.
            let old = ext.len() == 3 && !std::fs::File::open(&path).and_then(|mut f| { let mut b = [0; 2]; std::io::Read::read(&mut f, &mut b).map(|_| b) }).is_ok_and(|b| &b == b"PK");
            let book = if old { cairn::preview::legacy::read_xls(&path, req.sheet) } else { Workbook::open(&path).and_then(|b| b.sheet(&path, req.sheet).map(|s| (b, s))) };
            return match book {
                Ok((book, s)) => (PreviewBody::Sheet { path, book: Arc::new(book), sheet: Box::new(s), index: req.sheet }, meta),
                Err(e) => (PreviewBody::Message { text: e, path: Some(path) }, meta),
            };
        }
        "csv" | "tsv" | "ods" => match cairn::preview::office::extract(&path, sheet::MAX_ROWS) {
            Ok(cairn::preview::office::Doc::Table(t)) => return (plain_sheet(&path, t.rows, &t.sheet, t.truncated), meta),
            _ => meta.push(("Note".into(), "This table couldn't be read; showing it as text.".into())),
        },
        _ => {}
    }
    if is_archive_ext(&ext) && cairn::fs::archive::detect(&path).is_some() {
        match cairn::fs::archive::list(&path, req.password.as_deref()) {
            Ok(entries) => {
                let total: u64 = entries.iter().map(|e| e.size).sum();
                meta.insert(0, ("Contents".into(), format!("{} files, {} unpacked ({} packed)", format_count(entries.iter().filter(|e| !e.is_dir).count() as u64), format_size(total), format_size(req.size))));
                if entries.iter().any(|e| e.encrypted) {
                    meta.insert(1, ("Protection".into(), "Needs a password".into()));
                }
                let mut rows = vec![vec!["Name".to_string(), "Size".into(), "Modified".into()]];
                let truncated = entries.len() > 20_000;
                rows.extend(entries.iter().take(20_000).map(|e| vec![e.name.clone(), if e.is_dir { String::new() } else { format_size(e.size) }, format_datetime(e.modified)]));
                return (plain_sheet(&path, rows, "Archive contents", truncated), meta);
            }
            Err(e) => return (message(e), meta),
        }
    }
    if req.category == Category::Image && cairn::preview::decodable_image(&ext) && req.size < 200 * 1024 * 1024 {
        let dims = cairn::preview::image_dimensions(&path);
        if let Some(img) = cairn::preview::decode_image(&path, 2400) {
            meta.retain(|(k, _)| k != "Dimensions");
            return (PreviewBody::Image { img, dims }, meta);
        }
    }
    let media_like = matches!(req.category, Category::Video | Category::Audio | Category::Image | Category::Executable | Category::Font | Category::DiskImage | Category::Document | Category::Spreadsheet | Category::Presentation | Category::Shortcut);
    if !media_like || cairn::fs::entry::is_text_like(&req.name) {
        match textdoc::index(&path, req.limit) {
            Ok(index) => {
                let lang = highlight::lang_for(&ext);
                return (PreviewBody::TextDoc { path, index: Arc::new(index), lang }, meta);
            }
            Err(text::TextError::Binary) => {}
            Err(text::TextError::Io(e)) => return (message(format!("Couldn't read this file: {e}")), meta),
        }
    }
    // Pictures for everything else: embedded document thumbnails, the
    // system thumbnail, or the program's icon.
    let thumb = cairn::preview::office::embedded_thumbnail(&path)
        .and_then(|bytes| image::load_from_memory(&bytes).ok())
        .map(|img| {
            let rgba = img.to_rgba8();
            RgbaImage { width: rgba.width(), height: rgba.height(), pixels: rgba.into_raw() }
        })
        .or_else(|| platform::thumbs::shell_image(&path, 768, platform::thumbs::ThumbMode::ThumbnailOnly))
        .or_else(|| if matches!(req.category, Category::Executable | Category::Shortcut) { platform::thumbs::icon(&path, 256) } else { None });
    if thumb.is_none() && exact::available(&ext) {
        return (PreviewBody::Message { text: "This older format is shown through your office suite.".into(), path: Some(path) }, meta);
    }
    if thumb.is_some() || media_like {
        return (PreviewBody::Thumb(thumb), meta);
    }
    (PreviewBody::Hex(path), meta)
}

// ---- spreadsheet model ---------------------------------------------------------

/// Rows of a sheet, turned into drawable cells only when they are visible.
pub struct SheetModel {
    sheet: Rc<Sheet>,
    book: Arc<Workbook>,
    /// Left edge of every column, plus the right edge of the last one.
    xs: Vec<f32>,
    /// Merged area covering each cell that isn't its top-left corner.
    covered: HashSet<(usize, usize)>,
    /// Rows from which a merged area continues downwards: row → columns.
    joined: HashMap<usize, Vec<(usize, usize)>>,
    /// Where every row begins, and the end of the last one.
    tops: Vec<f32>,
    notify: ModelNotify,
}

impl SheetModel {
    fn new(sheet: Rc<Sheet>, book: Arc<Workbook>) -> SheetModel {
        let mut xs = vec![0.0];
        for w in &sheet.widths {
            xs.push(xs.last().copied().unwrap_or(0.0) + w);
        }
        let (mut covered, mut joined) = (HashSet::new(), HashMap::<usize, Vec<(usize, usize)>>::new());
        for (&(r, c), &(h, w)) in &sheet.merges {
            for rr in r..r + h.min(2000) {
                for cc in c..c + w.min(2000) {
                    if (rr, cc) != (r, c) {
                        covered.insert((rr, cc));
                    }
                }
                if rr + 1 < r + h {
                    joined.entry(rr).or_default().push((c, c + w));
                }
            }
        }
        let mut tops = vec![0.0];
        for r in &sheet.rows {
            tops.push(tops.last().copied().unwrap_or(0.0) + r.height);
        }
        SheetModel { sheet, book, xs, covered, joined, tops, notify: ModelNotify::default() }
    }

    pub fn row_at(&self, y: f32) -> usize {
        super::model::last_that(self.sheet.rows.len(), |r| self.tops[r] <= y)
    }

    fn width(&self) -> f32 {
        self.xs.last().copied().unwrap_or(0.0)
    }

    fn x(&self, c: usize) -> f32 {
        self.xs.get(c).copied().unwrap_or_else(|| self.width())
    }
}

impl Model for SheetModel {
    type Data = SheetLine;
    fn row_count(&self) -> usize {
        self.sheet.rows.len()
    }
    fn row_data(&self, r: usize) -> Option<SheetLine> {
        let row = self.sheet.rows.get(r)?;
        let empty = |c: usize| row.cells.get(c).is_none_or(|x| x.text.is_empty()) && !self.covered.contains(&(r, c));
        let ncols = self.sheet.widths.len();
        let mut cells = Vec::new();
        for (c, cell) in row.cells.iter().enumerate().take(ncols) {
            if self.covered.contains(&(r, c)) || self.sheet.widths[c] <= 0.0 {
                continue;
            }
            let st = self.book.styles.get(cell.style as usize).cloned().unwrap_or_default();
            let merge = self.sheet.merges.get(&(r, c)).copied();
            if cell.text.is_empty() && st.fill.is_none() && merge.is_none() && st.borders.iter().all(|b| b.is_none()) {
                continue;
            }
            let (rows, cols) = merge.unwrap_or((1, 1));
            let x = self.x(c);
            let w = self.x((c + cols).min(ncols)) - x;
            let h: f32 = self.sheet.rows[r..(r + rows).min(self.sheet.rows.len())].iter().map(|r| r.height).sum();
            let align = match st.align {
                HAlign::General => if cell.number { 2 } else { 0 },
                HAlign::Left => 0,
                HAlign::Center => 1,
                HAlign::Right => 2,
            };
            // Text runs over empty cells to its right, as in Excel.
            let mut text_w = w;
            if align == 0 && !cell.number && !st.wrap && merge.is_none() {
                let mut k = c + 1;
                while k < ncols && empty(k) {
                    k += 1;
                }
                text_w = self.x(k) - x;
            }
            let side = |i: usize| st.borders[i].map(colour);
            cells.push(SheetCellView {
                x,
                w,
                h,
                text_w,
                text: cell.text.as_str().into(),
                column: c as i32,
                align,
                bold: st.bold,
                italic: st.italic,
                underline: st.underline,
                wrap: st.wrap || merge.is_some_and(|m| m.0 > 1),
                size: if st.size > 0.0 { st.size * 4.0 / 3.0 } else { 14.6 },
                color: colour(st.color.unwrap_or(0x1B1F24)),
                fill: st.fill.map(colour).unwrap_or(if merge.is_some() { colour(0xFFFFFF) } else { Default::default() }),
                top: side(0).unwrap_or_default(),
                right: side(1).unwrap_or_default(),
                bottom: side(2).unwrap_or_default(),
                left: side(3).unwrap_or_default(),
            });
        }
        // Grid line under the row, interrupted by merged areas.
        let mut rules = Vec::new();
        let mut at = 0.0;
        let mut gaps: Vec<(usize, usize)> = self.joined.get(&r).cloned().unwrap_or_default();
        gaps.sort();
        for (a, b) in gaps {
            let (xa, xb) = (self.x(a), self.x(b.min(ncols)));
            if xa > at {
                rules.push(Span2 { x: at, w: xa - at });
            }
            at = at.max(xb);
        }
        if at < self.width() {
            rules.push(Span2 { x: at, w: self.width() - at });
        }
        Some(SheetLine { number: r as i32 + 1, top: self.tops[r], height: row.height, cells: vec_model(cells), rules: vec_model(if self.sheet.show_grid { rules } else { vec![] }) })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

// ---- controller ----------------------------------------------------------------

/// Line numbers containing `query`, reading the file once from the start.
fn find_lines(path: &Path, index: &TextIndex, query: &str, cancel: &AtomicBool) -> Vec<u32> {
    let q = query.to_lowercase();
    let mut out = Vec::new();
    let Ok(f) = std::fs::File::open(path) else { return out };
    let mut f = std::io::BufReader::with_capacity(1 << 20, f);
    use std::io::{BufRead, Read, Seek, SeekFrom};
    let wide = matches!(index.encoding, textdoc::Encoding::Utf16Le | textdoc::Encoding::Utf16Be);
    if wide {
        // Rare: go line by line through the index.
        let Ok(mut file) = std::fs::File::open(path) else { return out };
        for i in 0..index.lines() {
            if cancel.load(Ordering::Relaxed) || out.len() >= MAX_HITS {
                break;
            }
            if textdoc::read_line(&mut file, index, i, 20_000).to_lowercase().contains(&q) {
                out.push(i as u32);
            }
        }
        return out;
    }
    if f.seek(SeekFrom::Start(index.offsets.first().copied().unwrap_or(0))).is_err() {
        return out;
    }
    let ascii = q.is_ascii();
    let mut buf = Vec::new();
    for i in 0..index.lines() {
        if i % 4096 == 0 && cancel.load(Ordering::Relaxed) || out.len() >= MAX_HITS {
            break;
        }
        buf.clear();
        // A single endless line is read in part.
        let n = f.by_ref().take(4 * 1024 * 1024).read_until(b'\n', &mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        let hit = if ascii {
            buf.make_ascii_lowercase();
            find_bytes(&buf, q.as_bytes())
        } else {
            let s = if index.encoding == textdoc::Encoding::Cp1252 { buf.iter().map(|&b| text::cp1252_char(b)).collect::<String>() } else { String::from_utf8_lossy(&buf).into_owned() };
            s.to_lowercase().contains(&q)
        };
        if hit {
            out.push(i as u32);
        }
    }
    out
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> bool {
    let Some(&first) = needle.first() else { return false };
    let mut at = 0;
    while let Some(i) = hay[at..].iter().position(|&b| b == first) {
        let s = at + i;
        if hay[s..].starts_with(needle) {
            return true;
        }
        at = s + 1;
    }
    false
}

impl App {
    /// Debounced: previews follow the selection after 120 ms of quiet.
    pub fn schedule_preview(&mut self) {
        let ui = self.ui();
        if !ui.global::<LayoutData>().get_preview_visible() && !ui.global::<Overlays>().get_quick_visible() {
            return;
        }
        self.selection_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(120), || super::with_app(|a| a.update_preview()));
    }

    fn preview_limit_bytes(&self) -> u64 {
        self.settings.preview_limit_mb.clamp(1, 1024) as u64 * 1024 * 1024
    }

    pub fn update_preview(&mut self) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        if !self.settings.previews {
            pd.set_kind(7);
            pd.set_title("Previews are turned off".into());
            pd.set_subtitle(SharedString::default());
            pd.set_message("Turn them on in Settings → Previews.".into());
            pd.set_meta(vec_model(vec![]));
            pd.set_can_calc_size(false);
            return;
        }
        let p = self.active;
        let sel = self.panes[p].model.selected_entries();
        pd.set_notice(SharedString::default());
        pd.set_can_calc_size(false);
        if sel.len() > 1 {
            let files: u64 = sel.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
            let dirs = sel.iter().filter(|e| e.is_dir).count();
            pd.set_kind(6);
            pd.set_category(1);
            pd.set_title(format!("{} items selected", format_count(sel.len() as u64)).into());
            pd.set_subtitle(SharedString::default());
            pd.set_message(format!("{} files ({}) and {} folders", format_count((sel.len() - dirs) as u64), format_size(files), dirs).into());
            pd.set_meta(vec_model(vec![]));
            pd.set_loading(false);
            self.preview.path = None;
            self.clear_preview_content();
            return;
        }
        let Some(e) = sel.into_iter().next() else {
            pd.set_kind(0);
            pd.set_meta(vec_model(vec![]));
            pd.set_loading(false);
            self.preview.path = None;
            self.clear_preview_content();
            return;
        };
        if self.preview.path.as_ref() != Some(&e.path) {
            pd.set_zoom(0.0);
            pd.set_sheets(vec_model(vec![]));
            pd.set_exact_state(0);
            pd.set_has_source(false);
            self.preview.source = false;
            self.preview.sheet = 0;
            self.clear_preview_content();
            pd.set_loading(true);
            // Until it is read, its name is shown with "loading".
            if pd.get_kind() == 0 {
                pd.set_kind(LOADING);
            }
        }
        self.preview.path = Some(e.path.clone());
        pd.set_title(e.name.as_str().into());
        pd.set_subtitle(if e.is_dir { "Folder".to_string() } else { format!("{} · {}", e.kind_label(), format_size(e.size)) }.into());
        pd.set_category(e.category.as_i32());
        pd.set_meta(vec_model(base_meta(&e, &[])));
        self.request_preview(&e);
    }

    fn request_preview(&mut self, e: &Entry) {
        let p = self.active;
        let archive = if matches!(self.panes[p].tab().location(), Location::Archive(..)) && !e.is_dir { self.archive_entry_for(p, &e.path) } else { None };
        self.preview.id += 1;
        let _ = self.preview.tx.send(PreviewRequest {
            id: self.preview.id,
            path: e.path.clone(),
            name: e.name.clone(),
            category: e.category,
            size: e.size,
            is_dir: e.is_dir,
            limit: self.preview_limit_bytes(),
            source: self.preview.source,
            sheet: self.preview.sheet,
            password: archive.as_ref().and_then(|(a, _)| self.passwords.get(a).cloned()),
            archive,
        });
    }

    fn request_preview_again(&mut self) {
        let p = self.active;
        if let Some(e) = self.panes[p].model.selected_entries().into_iter().next() {
            self.ui().global::<PreviewData>().set_loading(true);
            self.request_preview(&e);
        }
    }

    /// Forgets the open document and any search in it.
    pub fn clear_preview_content(&mut self) {
        self.preview.content = Content::None;
        self.preview.generation += 1;
        self.preview.file = None;
        self.reset_find();
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        pd.set_pages(vec_model(vec![]));
        pd.set_page_count(0);
        pd.set_page(0);
        pd.set_searchable(false);
        pd.set_find_open(false);
        pd.set_picture(slint::Image::default());
    }

    pub fn preview_ready(&mut self, id: u64, body: PreviewBody, meta: Vec<(String, String)>) {
        if id != self.preview.id {
            return;
        }
        let Some(path) = self.preview.path.clone() else { return };
        let e = self.pane().model.selected_entries().into_iter().find(|x| x.path == path).or_else(|| Entry::from_path(&path).ok());
        let Some(e) = e else { return };
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let ext = extension_of(&e.name);
        // The same document again (the folder was refreshed): keep the place.
        let keep = matches!((&self.preview.content, &body), (Content::Pages(_), PreviewBody::Pages { .. }) | (Content::Text { .. }, PreviewBody::TextDoc { .. }));
        pd.set_loading(false);
        pd.set_has_source(paged::has_source_view(&ext) || ext == "svg");
        pd.set_source_shown(self.preview.source);
        let mut extra = meta;
        match body {
            PreviewBody::TextDoc { path, index, lang } => {
                let lines = index.lines();
                extra.push(("Encoding".into(), index.encoding.label(index.bom).into()));
                extra.push(("Lines".into(), format_count(lines as u64) + if index.truncated { "+" } else { "" }));
                if index.truncated {
                    pd.set_notice(format!("Showing the first {} of {}. Change the limit in Settings → Previews.", format_size(index.end), format_size(index.file_len)).into());
                }
                pd.set_page_count(lines as i32);
                pd.set_unit("Line".into());
                pd.set_searchable(true);
                match TextDocModel::new(&path, index.clone(), lang) {
                    Some(m) => pd.set_lines(slint::ModelRc::from(m as Rc<dyn slint::Model<Data = CodeLine>>)),
                    None => pd.set_lines(vec_model(vec![])),
                }
                self.preview.file = Some(path.clone());
                self.preview.content = Content::Text { path, index };
                pd.set_kind(2);
            }
            PreviewBody::Pages { path, doc } => {
                if doc.truncated {
                    pd.set_notice(format!("Showing the first {} {}s.", doc.len(), doc.unit).into());
                }
                extra.insert(0, (if doc.unit == "slide" { "Slides" } else { "Pages" }.into(), format_count(doc.len() as u64) + if doc.truncated { "+" } else { "" }));
                self.preview.file = Some(path);
                self.show_pages(doc, keep);
                pd.set_exact_state(if ext != "pdf" && exact::available(&ext) { 1 } else { 0 });
            }
            PreviewBody::Sheet { path, book, sheet, index } => {
                if sheet.truncated {
                    pd.set_notice(format!("Showing the first {} rows.", format_count(sheet.rows.len() as u64)).into());
                }
                extra.insert(0, ("Rows".into(), format_count(sheet.rows.len() as u64) + if sheet.truncated { "+" } else { "" }));
                let sheet: Rc<Sheet> = Rc::from(sheet);
                let model = Rc::new(SheetModel::new(sheet.clone(), book.clone()));
                let heads = (0..sheet.widths.len()).filter(|c| sheet.widths[*c] > 0.0).map(|c| ColumnHead { x: model.x(c), w: sheet.widths[c], name: sheet::col_name(c).into() }).collect();
                pd.set_columns(vec_model(heads));
                pd.set_sheet_width(model.width());
                pd.set_sheet_height(model.tops.last().copied().unwrap_or(0.0));
                super::SHEET.with(|s| *s.borrow_mut() = Some(model.clone()));
                pd.set_sheet_grid(sheet.show_grid);
                pd.set_sheets(vec_model(if book.names.len() > 1 { book.names.iter().map(SharedString::from).collect() } else { vec![] }));
                pd.set_sheet_index(index as i32);
                pd.set_sheet_lines(slint::ModelRc::from(model.clone() as Rc<dyn slint::Model<Data = SheetLine>>));
                pd.set_page_count(sheet.rows.len() as i32);
                pd.set_unit("Row".into());
                pd.set_searchable(true);
                self.preview.file = Some(path);
                self.preview.content = Content::Sheet { sheet, model };
                pd.set_exact_state(if exact::available(&ext) { 1 } else { 0 });
                pd.set_kind(8);
            }
            PreviewBody::Hex(path) => {
                match HexModel::new(&path) {
                    Some(m) => pd.set_lines(slint::ModelRc::from(m as Rc<dyn slint::Model<Data = CodeLine>>)),
                    None => pd.set_lines(vec_model(vec![])),
                }
                pd.set_notice("Binary file — showing its bytes (hex). Scroll to see the whole file.".into());
                pd.set_kind(2);
            }
            PreviewBody::Image { img, dims } => {
                pd.set_picture(rgba_to_image(&img));
                pd.set_kind(1);
                if let Some((w, h)) = dims {
                    extra.insert(0, ("Dimensions".into(), format!("{w} × {h} pixels")));
                }
            }
            PreviewBody::Svg(path) => match slint::Image::load_from_path(&path) {
                Ok(img) => {
                    let size = img.size();
                    extra.insert(0, ("Dimensions".into(), format!("{} × {} (vector)", size.width, size.height)));
                    pd.set_picture(img);
                    pd.set_kind(1);
                }
                Err(_) => {
                    pd.set_kind(7);
                    pd.set_message("This SVG image couldn't be drawn.".into());
                }
            },
            PreviewBody::Thumb(img) => {
                pd.set_picture(img.as_ref().map(rgba_to_image).unwrap_or_default());
                pd.set_kind(4);
            }
            PreviewBody::Folder(count) => {
                pd.set_kind(5);
                pd.set_can_calc_size(e.dir_size.is_none() && !matches!(self.pane().tab().location(), Location::Archive(..)));
                pd.set_message(match (count, e.dir_size) {
                    (Some(n), Some(sz)) => format!("{} · {}", cairn::util::plural(n as u64, "item", "items"), format_size(sz)),
                    (Some(n), None) => cairn::util::plural(n as u64, "item", "items"),
                    (None, Some(sz)) => format_size(sz),
                    (None, None) => "This folder can't be opened.".into(),
                }
                .into());
            }
            PreviewBody::Message { text, path } => {
                pd.set_kind(7);
                pd.set_message(text.into());
                if path.is_some() && exact::available(&ext) {
                    self.preview.file = path;
                    pd.set_exact_state(1);
                }
            }
        }
        pd.set_meta(vec_model(base_meta(&e, &extra)));
        if keep && !self.preview.find.query.is_empty() {
            let q = self.preview.find.query.clone();
            self.preview_find(&q);
        }
    }

    // ---- pages ------------------------------------------------------------------

    pub fn show_pages(&mut self, doc: Arc<PagedDoc>, keep_place: bool) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        self.preview.generation += 1;
        let view = match &self.preview.content {
            Content::Pages(p) => (p.view.0, p.view.1, if keep_place { p.view.2 } else { 0.0 }),
            // The view only speaks up when its size changes, which may have
            // been before this document was read.
            _ => (self.preview.pages_area.0, self.preview.pages_area.1, 0.0),
        };
        pd.set_page_count(doc.len() as i32);
        pd.set_page(1);
        pd.set_unit(if doc.unit == "slide" { "Slide" } else { "Page" }.into());
        pd.set_searchable(true);
        self.preview.content = Content::Pages(Pages { doc, view, images: HashMap::new(), pending: HashSet::new(), hits: vec![], shown: (0, 0) });
        pd.set_kind(10);
        if !keep_place {
            pd.set_jump_x(0.0);
            pd.set_jump_y(0.0);
            pd.set_jump_token(pd.get_jump_token() + 1);
        }
        self.layout_pages(true);
    }

    /// The visible part changed (size or scrolling).
    pub fn pages_view(&mut self, w: f32, h: f32, y: f32) {
        self.preview.pages_area = (w, h);
        if let Content::Pages(p) = &mut self.preview.content {
            if p.view != (w, h, y) {
                let resized = (p.view.0, p.view.1) != (w, h);
                p.view = (w, h, y);
                self.layout_pages(resized);
            }
        }
    }

    /// Page width on screen, for page `i`.
    fn page_width(p: &Pages, zoom: f32, i: usize) -> f32 {
        let (pw, _) = p.doc.sizes[i];
        if zoom <= 0.0 {
            // Fit: the widest page fills the pane.
            let widest = p.doc.sizes.iter().map(|s| s.0).fold(1.0, f32::max);
            (p.view.0 - 2.0 * GAP).max(40.0) * pw / widest
        } else {
            pw * 96.0 / 72.0 * zoom
        }
    }

    fn page_top(p: &Pages, zoom: f32, i: usize) -> f32 {
        let mut y = GAP;
        for k in 0..i.min(p.doc.len()) {
            let (w, h) = p.doc.sizes[k];
            y += Self::page_width(p, zoom, k) * h / w + GAP;
        }
        y
    }

    fn layout_pages(&mut self, _resized: bool) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let zoom = pd.get_zoom();
        let scale = ui.window().scale_factor();
        let Content::Pages(p) = &mut self.preview.content else { return };
        let (vw, vh, vy) = p.view;
        if vw < 10.0 || vh < 10.0 {
            return;
        }
        let mut y = GAP;
        let mut out = Vec::new();
        let mut max_w = 0.0f32;
        let (mut first, mut last) = (usize::MAX, 0);
        let mut current = 0;
        let mut best = -1.0f32;
        let generation = self.preview.generation;
        let cur_hit = self.preview.find.current;
        for i in 0..p.doc.len() {
            let (pw, ph) = p.doc.sizes[i];
            let w = Self::page_width(p, zoom, i);
            let h = w * ph / pw;
            max_w = max_w.max(w);
            let seen = (y + h).min(vy + vh) - y.max(vy);
            if seen > best + 0.5 {
                best = seen;
                current = i;
            }
            // One screen ahead and behind is drawn early for smooth scrolling.
            if y + h > vy - vh * 0.8 && y < vy + vh * 1.8 {
                first = first.min(i);
                last = i;
                let px = ((w * scale) as u32).clamp(40, 5000);
                // Reuse a sharp enough image while zooming.
                let ready = p.images.get(&i).is_some_and(|(have, _)| *have == px);
                if !ready && p.pending.insert((i, px)) {
                    let _ = self.preview.pages_tx.send(PageJob { generation, doc: p.doc.clone(), page: i, width: px });
                }
                let marks: Vec<MarkRect> = p
                    .hits
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| m.page as usize == i)
                    .take(400)
                    .map(|(k, m)| MarkRect { x: m.x * w, y: m.y * h, w: m.w * w, h: m.h * h, current: k == cur_hit })
                    .collect();
                out.push(PageView { x: ((vw - w) / 2.0).max(GAP), y, w, h, number: i as i32 + 1, image: p.images.get(&i).map(|x| x.1.clone()).unwrap_or_default(), marks: vec_model(marks) });
            }
            y += h + GAP;
        }
        // Pages far from view give their memory back.
        p.images.retain(|i, _| *i + 4 >= first.min(*i + 4) && *i <= last + 4);
        p.shown = (first, last);
        pd.set_pages_height(y);
        pd.set_pages_width(if zoom <= 0.0 { vw } else { (max_w + 2.0 * GAP).max(vw) });
        pd.set_pages(vec_model(out));
        if pd.get_page() != current as i32 + 1 {
            pd.set_page(current as i32 + 1);
        }
    }

    fn page_ready(&mut self, generation: u64, page: usize, width: u32, img: Option<RgbaImage>) {
        if generation != self.preview.generation {
            return;
        }
        if let Content::Pages(p) = &mut self.preview.content {
            p.pending.remove(&(page, width));
            if let Some(i) = img {
                p.images.insert(page, (width, rgba_to_image(&i)));
            }
            self.layout_pages(false);
        }
    }

    /// Zoom changed: keep the same spot of the document in view.
    pub fn preview_zoom_changed(&mut self, old: f32) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let new = pd.get_zoom();
        let Content::Pages(p) = &mut self.preview.content else { return };
        let i = (pd.get_page() - 1).max(0) as usize;
        let i = i.min(p.doc.len().saturating_sub(1));
        let (pw, ph) = p.doc.sizes[i];
        let h0 = Self::page_width(p, old, i) * ph / pw;
        let into = ((p.view.2 - Self::page_top(p, old, i)) / h0).clamp(-0.2, 1.0);
        let h1 = Self::page_width(p, new, i) * ph / pw;
        let y = (Self::page_top(p, new, i) + into * h1).max(0.0);
        p.view.2 = y;
        let x = if new > 0.0 { ((Self::page_width(p, new, i) + 2.0 * GAP - p.view.0) / 2.0).max(0.0) } else { 0.0 };
        self.layout_pages(true);
        self.jump(x, y);
    }

    /// Current zoom as a number, also while "fit" is on.
    pub fn preview_zoom_step(&mut self, dir: i32) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let old = pd.get_zoom();
        let base = match &self.preview.content {
            Content::Pages(p) if old <= 0.0 && !p.doc.is_empty() => Self::page_width(p, 0.0, 0) / (p.doc.sizes[0].0 * 96.0 / 72.0),
            _ => if old > 0.0 { old } else { 1.0 },
        };
        pd.set_zoom(if dir == 0 { 0.0 } else if dir > 0 { (base * 1.2).min(5.0) } else { (base / 1.2).max(0.1) });
        self.preview_zoom_changed(old);
    }

    fn jump(&self, x: f32, y: f32) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        pd.set_jump_x(x);
        pd.set_jump_y(y);
        pd.set_jump_token(pd.get_jump_token() + 1);
    }

    /// Previous / next page buttons.
    pub fn preview_page(&mut self, delta: i32) {
        let page = self.ui().global::<PreviewData>().get_page();
        self.go_to_page(page + delta);
    }

    /// "Page 12", "Line 340" or "Row 77" typed by the user.
    pub fn preview_goto(&mut self, text: &str) {
        let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
        match digits.parse::<i32>() {
            Ok(n) => self.go_to_page(n),
            Err(_) if text.trim().is_empty() => {}
            Err(_) => self.toast("Type a number.", 2, None),
        }
    }

    fn go_to_page(&mut self, n: i32) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let n = n.clamp(1, pd.get_page_count().max(1));
        match &self.preview.content {
            Content::Pages(p) => {
                let y = Self::page_top(p, pd.get_zoom(), n as usize - 1) - GAP / 2.0;
                self.jump(pd.get_scroll_x(), y.max(0.0));
            }
            Content::Text { .. } | Content::Sheet { .. } => {
                pd.set_mark_row(n - 1);
                pd.set_mark_column(-1);
                self.reveal_row(n as usize - 1);
            }
            Content::None => {}
        }
    }

    /// Scrolls a text or sheet view so that `row` is comfortably visible.
    fn reveal_row(&self, row: usize) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        if let Content::Sheet { sheet, .. } = &self.preview.content {
            // Rows can have different heights.
            let y: f32 = sheet.rows.iter().take(row).map(|r| r.height).sum();
            pd.set_jump_y(y * pd.get_text_zoom());
        }
        pd.set_jump_row(row as i32);
        pd.set_row_token(pd.get_row_token() + 1);
        pd.set_page(row as i32 + 1);
    }

    // ---- find --------------------------------------------------------------------

    fn reset_find(&mut self) {
        self.preview.find_cancel.store(true, Ordering::Relaxed);
        self.preview.find = Find::default();
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        pd.set_find_status(SharedString::default());
        pd.set_mark_row(-1);
        pd.set_mark_column(-1);
    }

    /// Ctrl+Alt+F / Ctrl+G: show the preview and focus its find or page box.
    pub fn preview_focus(&mut self, find: bool) {
        let ui = self.ui();
        let l = ui.global::<LayoutData>();
        if !l.get_preview_visible() {
            l.set_preview_visible(true);
            self.schedule_preview();
        }
        let pd = ui.global::<PreviewData>();
        if find {
            pd.set_find_open(true);
            pd.set_find_token(pd.get_find_token() + 1);
        } else {
            pd.set_goto_token(pd.get_goto_token() + 1);
        }
    }

    pub fn preview_find(&mut self, query: &str) {
        self.reset_find();
        self.preview.find.query = query.to_string();
        if let Content::Pages(p) = &mut self.preview.content {
            p.hits.clear();
        }
        self.layout_pages(false);
        if query.trim().is_empty() {
            return;
        }
        let ui = self.ui();
        ui.global::<PreviewData>().set_find_status("Searching…".into());
        self.preview.find.running = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.preview.find_cancel = cancel.clone();
        let (generation, q) = (self.preview.generation, query.to_string());
        match &self.preview.content {
            Content::Pages(p) => {
                let doc = p.doc.clone();
                let _ = std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
                    // Typing quickly: only the last query is searched.
                    std::thread::sleep(Duration::from_millis(150));
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let hits = doc.find(&q, MAX_HITS, &cancel);
                    post(move |app| {
                        if !cancel.load(Ordering::Relaxed) && generation == app.preview.generation {
                            // Start from the page being read.
                            let from = app.ui().global::<PreviewData>().get_page().max(1) as u32 - 1;
                            let start = hits.iter().position(|h| h.page >= from).unwrap_or(0);
                            let n = hits.len();
                            if let Content::Pages(p) = &mut app.preview.content {
                                p.hits = hits;
                            }
                            app.find_done(n, start);
                        }
                    });
                });
            }
            Content::Text { path, index } => {
                let (path, index) = (path.clone(), index.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let lines = find_lines(&path, &index, &q, &cancel);
                    post(move |app| {
                        if !cancel.load(Ordering::Relaxed) {
                            let n = lines.len();
                            app.preview.find.lines = lines;
                            app.find_done(n, 0);
                        }
                    });
                });
            }
            Content::Sheet { sheet, .. } => {
                let lower = q.to_lowercase();
                let mut cells = Vec::new();
                'all: for (r, row) in sheet.rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate() {
                        if !cell.text.is_empty() && !matches(&cell.text, &lower).is_empty() {
                            cells.push((r as u32, c as u32));
                            if cells.len() >= MAX_HITS {
                                break 'all;
                            }
                        }
                    }
                }
                let n = cells.len();
                self.preview.find.cells = cells;
                self.find_done(n, 0);
            }
            Content::None => {}
        }
    }

    fn find_done(&mut self, count: usize, start: usize) {
        let f = &mut self.preview.find;
        f.running = false;
        f.count = count;
        f.capped = count >= MAX_HITS;
        f.current = start;
        self.show_hit();
    }

    pub fn preview_find_step(&mut self, dir: i32) {
        let f = &mut self.preview.find;
        if f.count == 0 {
            return;
        }
        f.current = (f.current as i64 + dir as i64).rem_euclid(f.count as i64) as usize;
        self.show_hit();
    }

    fn show_hit(&mut self) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let f = &self.preview.find;
        if f.count == 0 {
            pd.set_find_status("No matches".into());
            pd.set_mark_row(-1);
            return;
        }
        pd.set_find_status(format!("{} of {}{}", format_count(f.current as u64 + 1), format_count(f.count as u64), if f.capped { "+" } else { "" }).into());
        let current = f.current;
        match &self.preview.content {
            Content::Pages(p) => {
                let Some(hit) = p.hits.get(current).copied() else { return };
                let zoom = pd.get_zoom();
                let i = hit.page as usize;
                let (pw, ph) = p.doc.sizes[i];
                let w = Self::page_width(p, zoom, i);
                let h = w * ph / pw;
                let y = Self::page_top(p, zoom, i) + hit.y * h;
                let (vw, vh, vy) = p.view;
                // Scroll only when the match isn't comfortably visible.
                let target = if y < vy + 20.0 || y + hit.h * h > vy + vh - 20.0 { (y - vh * 0.35).max(0.0) } else { vy };
                let sx = pd.get_scroll_x();
                let hx = GAP + hit.x * w;
                let tx = if hx < sx || hx + hit.w * w > sx + vw { (hx - vw * 0.3).max(0.0) } else { sx };
                self.layout_pages(false);
                self.jump(tx, target);
            }
            Content::Text { .. } => {
                if let Some(&l) = f.lines.get(current) {
                    pd.set_mark_row(l as i32);
                    self.reveal_row(l as usize);
                }
            }
            Content::Sheet { model, .. } => {
                if let Some(&(r, c)) = f.cells.get(current) {
                    pd.set_mark_row(r as i32);
                    pd.set_mark_column(c as i32);
                    pd.set_jump_x(model.x(c as usize) * pd.get_text_zoom());
                    self.reveal_row(r as usize);
                }
            }
            Content::None => {}
        }
    }

    pub fn preview_find_close(&mut self) {
        self.reset_find();
        if let Content::Pages(p) = &mut self.preview.content {
            p.hits.clear();
        }
        self.ui().global::<PreviewData>().set_find_open(false);
        self.layout_pages(false);
        self.request_list_focus();
    }

    // ---- sheets, source and exact copies -------------------------------------------

    pub fn preview_sheet(&mut self, i: i32) {
        self.preview.sheet = i.max(0) as usize;
        self.reset_find();
        self.request_preview_again();
    }

    pub fn preview_toggle_source(&mut self) {
        self.preview.source = !self.preview.source;
        self.clear_preview_content();
        self.request_preview_again();
    }

    /// Asks Word, Excel, PowerPoint or LibreOffice for an exact copy, or
    /// goes back to Cairn's own quick view.
    pub fn preview_exact(&mut self) {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        match pd.get_exact_state() {
            3 => {
                self.clear_preview_content();
                return self.request_preview_again();
            }
            1 => {}
            _ => return,
        }
        let (Some(file), Some(shown)) = (self.preview.file.clone(), self.preview.path.clone()) else { return };
        pd.set_exact_state(2);
        let ext = extension_of(&file.to_string_lossy());
        let id = self.preview.id;
        let _ = std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
            let r = exact::convert(&file, &ext).and_then(|pdf| PagedDoc::open(&pdf, "pdf"));
            post(move |app| {
                if app.preview.path.as_ref() != Some(&shown) || app.preview.id != id {
                    return; // another file is selected now
                }
                let ui = app.ui();
                let pd = ui.global::<PreviewData>();
                match r {
                    Ok(doc) => {
                        app.reset_find();
                        app.preview.content = Content::None;
                        app.show_pages(Arc::new(doc), false);
                        pd.set_sheets(vec_model(vec![]));
                        pd.set_notice(SharedString::default());
                        pd.set_exact_state(3);
                    }
                    Err(e) => {
                        pd.set_exact_state(1);
                        app.error(format!("Couldn't make an exact copy: {e}"));
                    }
                }
            });
        });
    }

    pub fn preview_calc_size(&mut self) {
        self.calc_folder_sizes();
    }

    pub fn preview_open(&mut self) {
        let p = self.active;
        if let Some(e) = self.panes[p].model.selected_entries().into_iter().next() {
            self.open_entry(p, &e);
        }
    }

    /// For the self-test: pages drawn so far and the number of matches.
    /// For the self-test's report of a failure.
    pub fn preview_debug(&self) -> String {
        let ui = self.ui();
        let pd = ui.global::<PreviewData>();
        let c = match &self.preview.content { Content::Pages(p) => format!("pages view={:?} images={} pending={:?}", p.view, p.images.len(), p.pending), Content::None => "none".into(), _ => "other".into() };
        format!("kind={} loading={} id={} path={:?} sel={} pane_loading={} msg={:?} content={c}", pd.get_kind(), pd.get_loading(), self.preview.id, self.preview.path, self.pane().model.selection_count(), self.pane().loading, pd.get_message())
    }

    pub fn preview_state(&self) -> (usize, usize, bool) {
        let drawn = if let Content::Pages(p) = &self.preview.content { p.images.len() } else { 0 };
        (drawn, self.preview.find.count, self.preview.find.running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_lines_without_loading_the_file() {
        let p = std::env::temp_dir().join(format!("cairn-find-{}.txt", std::process::id()));
        std::fs::write(&p, "alpha\nBeta gamma\n\nbéta\nGAMMA rays").unwrap();
        let idx = textdoc::index(&p, 1 << 20).unwrap();
        let no = AtomicBool::new(false);
        assert_eq!(find_lines(&p, &idx, "gamma", &no), vec![1, 4]);
        assert_eq!(find_lines(&p, &idx, "BÉTA", &no), vec![3]);
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn sheet_rows_handle_merges_and_overflow() {
        let rows = vec![vec!["A long title over empty cells".to_string(), String::new(), String::new()], vec!["x".into(), "1".into(), "2".into()]];
        let (book, mut s) = sheet::plain(rows, "t", false, false);
        s.widths = vec![50.0, 60.0, 70.0];
        s.merges.insert((1, 1), (1, 2));
        let m = SheetModel::new(Rc::new(s), Arc::new(book));
        let top = m.row_data(0).unwrap().cells.row_data(0).unwrap();
        assert_eq!((top.w, top.text_w), (50.0, 180.0));
        let second = m.row_data(1).unwrap().cells;
        assert_eq!(second.row_count(), 2, "the covered cell is not drawn");
        assert_eq!(second.row_data(1).unwrap().w, 130.0);
    }
}
