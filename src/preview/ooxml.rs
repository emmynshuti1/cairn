//! Shared helpers for Word, PowerPoint and Excel files: reading parts of the
//! ZIP package, relationships, theme colours and fonts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use roxmltree::{Document, Node};

use super::scene::{decode_picture, Picture, Rgb};
use crate::fs::zip::{self, ZipEntry};

const PART_LIMIT: u64 = 64 * 1024 * 1024;

pub struct Package {
    path: PathBuf,
    entries: HashMap<String, ZipEntry>,
    pictures: RefCell<HashMap<(String, [u32; 4]), Option<Arc<Picture>>>>,
}

/// id → (target part or address, type)
pub type Rels = HashMap<String, (String, String)>;

impl Package {
    pub fn open(path: &Path) -> Result<Package, String> {
        let entries = zip::list(path)?.into_iter().map(|e| (e.name.clone(), e)).collect();
        Ok(Package { path: path.to_path_buf(), entries, pictures: Default::default() })
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.entries.keys()
    }

    pub fn bytes(&self, name: &str) -> Option<Vec<u8>> {
        self.bytes_up_to(name, PART_LIMIT)
    }

    fn bytes_up_to(&self, name: &str, limit: u64) -> Option<Vec<u8>> {
        let e = self.entries.get(name.trim_start_matches('/'))?;
        let mut v = Vec::new();
        zip::extract(&self.path, e, &mut v, limit, &AtomicBool::new(false)).ok()?;
        Some(v)
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.text_up_to(name, PART_LIMIT)
    }

    pub fn text_up_to(&self, name: &str, limit: u64) -> Option<String> {
        let b = self.bytes_up_to(name, limit)?;
        // Office writes UTF-8; a few tools write UTF-16 with a byte-order mark.
        if b.starts_with(&[0xFF, 0xFE]) {
            let u: Vec<u16> = b[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            return Some(String::from_utf16_lossy(&u));
        }
        // Without a copy where possible: some parts are huge.
        let s = String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        Some(if s.starts_with('\u{FEFF}') { s.trim_start_matches('\u{FEFF}').to_string() } else { s })
    }

    /// Relationships of a part, with targets resolved to package paths.
    pub fn rels(&self, part: &str) -> Rels {
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        let Some(xml) = self.text(&format!("{dir}/_rels/{file}.rels").trim_start_matches('/').to_string()) else { return Rels::new() };
        let Ok(doc) = Document::parse(&xml) else { return Rels::new() };
        doc.root_element()
            .children()
            .filter(|n| n.is_element())
            .filter_map(|r| {
                let target = r.attribute("Target")?;
                let external = r.attribute("TargetMode") == Some("External");
                let full = if external { target.to_string() } else { resolve(dir, target) };
                let kind = r.attribute("Type").unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
                Some((r.attribute("Id")?.to_string(), (full, kind)))
            })
            .collect()
    }

    /// A picture part, decoded once. `crop` is left, top, right, bottom.
    pub fn picture(&self, part: &str, crop: [f32; 4]) -> Option<Arc<Picture>> {
        let key = (part.to_string(), crop.map(|c| (c * 10_000.0) as u32));
        if let Some(p) = self.pictures.borrow().get(&key) {
            return p.clone();
        }
        let p = self.bytes(part).and_then(|b| decode_picture(&b, crop));
        self.pictures.borrow_mut().insert(key, p.clone());
        p
    }
}

fn resolve(dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

// ---- XML shorthands (namespaces are ignored; local names are distinctive) --

pub trait Xml<'a, 'i> {
    fn child(&self, name: &str) -> Option<Node<'a, 'i>>;
    fn kids(&self, name: &'static str) -> Box<dyn Iterator<Item = Node<'a, 'i>> + 'a>;
    /// Attribute by local name, whatever its prefix.
    fn att(&self, name: &str) -> Option<&'a str>;
    fn num(&self, name: &str) -> Option<f32>;
    fn find(&self, name: &str) -> Option<Node<'a, 'i>>;
}

impl<'a, 'i: 'a> Xml<'a, 'i> for Node<'a, 'i> {
    fn child(&self, name: &str) -> Option<Node<'a, 'i>> {
        self.children().find(|n| n.is_element() && n.tag_name().name() == name)
    }
    fn kids(&self, name: &'static str) -> Box<dyn Iterator<Item = Node<'a, 'i>> + 'a> {
        Box::new(self.children().filter(move |n| n.is_element() && n.tag_name().name() == name))
    }
    fn att(&self, name: &str) -> Option<&'a str> {
        self.attributes().find(|a| a.name() == name).map(|a| a.value())
    }
    fn num(&self, name: &str) -> Option<f32> {
        self.att(name)?.trim_end_matches("pt").parse().ok()
    }
    fn find(&self, name: &str) -> Option<Node<'a, 'i>> {
        self.descendants().find(|n| n.is_element() && n.tag_name().name() == name)
    }
}

/// English Metric Units → points.
pub fn emu(v: f32) -> f32 {
    v / 12_700.0
}

pub fn hex(s: &str) -> Option<Rgb> {
    if s.len() == 6 { u32::from_str_radix(s, 16).ok() } else if s.len() == 8 { u32::from_str_radix(&s[2..], 16).ok() } else { None }
}

// ---- theme ---------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Theme {
    pub colours: HashMap<String, Rgb>,
    pub major: Option<String>,
    pub minor: Option<String>,
    /// PowerPoint colour map: "bg1" → "lt1" …
    pub map: HashMap<String, String>,
}

impl Default for Theme {
    fn default() -> Theme {
        let c = [
            ("dk1", 0x000000), ("lt1", 0xFFFFFF), ("dk2", 0x44546A), ("lt2", 0xE7E6E6), ("accent1", 0x4472C4), ("accent2", 0xED7D31),
            ("accent3", 0xA5A5A5), ("accent4", 0xFFC000), ("accent5", 0x5B9BD5), ("accent6", 0x70AD47), ("hlink", 0x0563C1), ("folHlink", 0x954F72),
        ];
        let m = [("bg1", "lt1"), ("tx1", "dk1"), ("bg2", "lt2"), ("tx2", "dk2"), ("background1", "lt1"), ("text1", "dk1"), ("background2", "lt2"), ("text2", "dk2"), ("dark1", "dk1"), ("light1", "lt1"), ("dark2", "dk2"), ("light2", "lt2"), ("hyperlink", "hlink"), ("followedHyperlink", "folHlink")];
        Theme { colours: c.iter().map(|(k, v)| (k.to_string(), *v)).collect(), major: None, minor: None, map: m.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }
    }
}

impl Theme {
    pub fn parse(xml: &str) -> Theme {
        let mut t = Theme::default();
        let Ok(doc) = Document::parse(xml) else { return t };
        if let Some(scheme) = doc.root_element().find("clrScheme") {
            for c in scheme.children().filter(|n| n.is_element()) {
                let v = c.children().find(|n| n.is_element()).and_then(|v| v.att("lastClr").or(v.att("val")).and_then(hex));
                if let Some(v) = v {
                    t.colours.insert(c.tag_name().name().to_string(), v);
                }
            }
        }
        let face = |which: &str| doc.root_element().find(which).and_then(|f| f.child("latin")).and_then(|l| l.att("typeface")).filter(|s| !s.is_empty()).map(str::to_string);
        t.major = face("majorFont");
        t.minor = face("minorFont");
        t
    }

    pub fn colour(&self, name: &str) -> Option<Rgb> {
        self.colours.get(name).or_else(|| self.colours.get(self.map.get(name)?)).copied()
    }

    /// "+mj-lt" / "+mn-lt" or a font name.
    pub fn font(&self, name: &str) -> Option<String> {
        if name.starts_with("+mj") {
            self.major.clone()
        } else if name.starts_with("+mn") {
            self.minor.clone()
        } else if name.is_empty() {
            None
        } else {
            Some(name.to_string())
        }
    }

    /// A DrawingML colour element's value and opacity. `ph` stands in for
    /// the "phClr" placeholder colour.
    pub fn drawing_colour(&self, parent: Node, ph: Option<Rgb>) -> Option<(Rgb, f32)> {
        let c = parent.children().find(|n| n.is_element() && n.tag_name().name().ends_with("Clr"))?;
        self.colour_node(c, ph)
    }

    pub fn colour_node(&self, c: Node, ph: Option<Rgb>) -> Option<(Rgb, f32)> {
        let mut v = match c.tag_name().name() {
            "srgbClr" => hex(c.att("val")?)?,
            "sysClr" => c.att("lastClr").and_then(hex).unwrap_or(if c.att("val") == Some("window") { 0xFFFFFF } else { 0 }),
            "schemeClr" => match c.att("val")? {
                "phClr" => ph?,
                n => self.colour(n)?,
            },
            "prstClr" => preset_colour(c.att("val")?),
            "scrgbClr" => {
                let p = |k: &str| (c.num(k).unwrap_or(0.0) / 100_000.0 * 255.0).clamp(0.0, 255.0) as u32;
                p("r") << 16 | p("g") << 8 | p("b")
            }
            _ => return None,
        };
        let mut alpha = 1.0;
        for m in c.children().filter(|n| n.is_element()) {
            let k = m.num("val").unwrap_or(0.0) / 100_000.0;
            match m.tag_name().name() {
                "alpha" => alpha = k,
                "lumMod" => v = with_hsl(v, |h, s, l| (h, s, l * k)),
                "lumOff" => v = with_hsl(v, |h, s, l| (h, s, l + k)),
                "satMod" => v = with_hsl(v, |h, s, l| (h, s * k, l)),
                "tint" => v = blend(v, 0xFFFFFF, 1.0 - k),
                "shade" => v = blend(v, 0x000000, 1.0 - k),
                _ => {}
            }
        }
        Some((v, alpha))
    }
}

fn preset_colour(n: &str) -> Rgb {
    match n {
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "gray" | "grey" => 0x808080,
        "lightGray" => 0xD3D3D3,
        "darkGray" => 0xA9A9A9,
        "orange" => 0xFFA500,
        "purple" => 0x800080,
        _ => 0x000000,
    }
}

/// Word's named highlight colours.
pub fn highlight_colour(n: &str) -> Option<Rgb> {
    Some(match n {
        "yellow" => 0xFFFF00,
        "green" => 0x00FF00,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "blue" => 0x0000FF,
        "red" => 0xFF0000,
        "darkBlue" => 0x000080,
        "darkCyan" => 0x008080,
        "darkGreen" => 0x008000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xC0C0C0,
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        _ => return None,
    })
}

pub fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let ch = |s: u32| {
        let (x, y) = ((a >> s & 255) as f32, (b >> s & 255) as f32);
        ((x + (y - x) * t.clamp(0.0, 1.0)).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

pub fn with_hsl(c: Rgb, f: impl Fn(f32, f32, f32) -> (f32, f32, f32)) -> Rgb {
    let (r, g, b) = ((c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    let (mut h, mut s) = (0.0, 0.0);
    if d > 1e-5 {
        s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
        h = if max == r { (g - b) / d + if g < b { 6.0 } else { 0.0 } } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 } / 6.0;
    }
    let (h, s, l) = f(h, s, l);
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let ch = |t: f32| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u32
    };
    ch(h + 1.0 / 3.0) << 16 | ch(h) << 8 | ch(h - 1.0 / 3.0)
}

/// 3 → "iii", "c", "3"…
pub fn number_text(n: i32, fmt: &str) -> String {
    let alpha = |upper: bool| {
        let n = n.max(1) - 1;
        let c = (b'a' + (n % 26) as u8) as char;
        let s: String = std::iter::repeat_n(c, (n / 26 + 1) as usize).collect();
        if upper { s.to_uppercase() } else { s }
    };
    let roman = || {
        let mut n = n.clamp(0, 3999);
        let mut s = String::new();
        for (v, t) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
            while n >= v {
                s.push_str(t);
                n -= v;
            }
        }
        s
    };
    match fmt {
        "lowerLetter" => alpha(false),
        "upperLetter" => alpha(true),
        "lowerRoman" => roman(),
        "upperRoman" => roman().to_uppercase(),
        "decimalZero" => format!("{n:02}"),
        "none" => String::new(),
        _ => n.to_string(),
    }
}

/// Symbol-font bullets mapped to characters every font has.
pub fn bullet_char(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{F0B7}' | '\u{B7}' => '•',
            '\u{F0A7}' => '▪',
            '\u{F0D8}' => '➢',
            '\u{F0FC}' => '✓',
            '\u{F0A8}' => '◻',
            '\u{F076}' => '❖',
            '\u{F02D}' => '–',
            'o' if text.chars().count() == 1 => '◦',
            c if ('\u{F000}'..='\u{F0FF}').contains(&c) => '•',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_resolve() {
        assert_eq!(resolve("ppt/slides", "../media/image1.png"), "ppt/media/image1.png");
        assert_eq!(resolve("word", "media/a.png"), "word/media/a.png");
        assert_eq!(resolve("word", "/word/theme/theme1.xml"), "word/theme/theme1.xml");
    }

    #[test]
    fn colours_and_numbers() {
        assert_eq!(with_hsl(0x4472C4, |h, s, l| (h, s, l)), 0x4472C4);
        assert_eq!(with_hsl(0x808080, |h, s, l| (h, s, l * 0.5)), 0x404040);
        assert_eq!(number_text(4, "lowerRoman"), "iv");
        assert_eq!(number_text(28, "upperLetter"), "BB");
        assert_eq!(bullet_char("\u{F0B7}"), "•");
    }
}
