//! What "New" can create: kinds of files with their extension and, where an
//! empty file wouldn't open, valid empty content. The user's own templates
//! are ordinary files in a folder.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::entry::{classify, Category};

#[derive(Clone, Copy)]
pub struct FileType {
    /// Group in the list.
    pub group: &'static str,
    pub label: &'static str,
    pub ext: &'static str,
    content: Content,
}

#[derive(Clone, Copy)]
enum Content {
    Empty,
    Text(&'static str),
    Word,
    Excel,
    PowerPoint,
    Zip,
    Png,
    Bmp,
}

const fn t(group: &'static str, label: &'static str, ext: &'static str, content: Content) -> FileType {
    FileType { group, label, ext, content }
}

const DOC: &str = "Documents";
const DATA: &str = "Data";
const WEB: &str = "Web";
const CODE: &str = "Code";
const SCRIPT: &str = "Scripts";
const CONFIG: &str = "Settings files";
const MEDIA: &str = "Pictures and archives";

pub const TYPES: &[FileType] = &[
    t(DOC, "Text document", "txt", Content::Empty),
    t(DOC, "Word document", "docx", Content::Word),
    t(DOC, "Excel workbook", "xlsx", Content::Excel),
    t(DOC, "PowerPoint presentation", "pptx", Content::PowerPoint),
    t(DOC, "Rich text", "rtf", Content::Text("{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Calibri;}}\\f0\\fs22 \\par}")),
    t(DOC, "Markdown", "md", Content::Text("# Title\n\n")),
    t(DOC, "LaTeX document", "tex", Content::Text("\\documentclass{article}\n\\begin{document}\n\n\\end{document}\n")),
    t(DATA, "CSV table", "csv", Content::Empty),
    t(DATA, "JSON", "json", Content::Text("{\n}\n")),
    t(DATA, "XML", "xml", Content::Text("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<root>\n</root>\n")),
    t(DATA, "YAML", "yaml", Content::Empty),
    t(DATA, "SQL script", "sql", Content::Empty),
    t(WEB, "Web page", "html", Content::Text("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n    <meta charset=\"utf-8\">\n    <title>Page</title>\n</head>\n<body>\n\n</body>\n</html>\n")),
    t(WEB, "Stylesheet", "css", Content::Empty),
    t(WEB, "JavaScript", "js", Content::Empty),
    t(WEB, "TypeScript", "ts", Content::Empty),
    t(WEB, "React component", "tsx", Content::Empty),
    t(WEB, "SVG picture", "svg", Content::Text("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\">\n</svg>\n")),
    t(CODE, "Python", "py", Content::Empty),
    t(CODE, "Rust", "rs", Content::Empty),
    t(CODE, "C#", "cs", Content::Empty),
    t(CODE, "C++", "cpp", Content::Empty),
    t(CODE, "C", "c", Content::Empty),
    t(CODE, "C/C++ header", "h", Content::Text("#pragma once\n")),
    t(CODE, "Java", "java", Content::Empty),
    t(CODE, "Kotlin", "kt", Content::Empty),
    t(CODE, "Go", "go", Content::Empty),
    t(CODE, "PHP", "php", Content::Text("<?php\n")),
    t(CODE, "Ruby", "rb", Content::Empty),
    t(CODE, "Swift", "swift", Content::Empty),
    t(CODE, "Dart", "dart", Content::Empty),
    t(SCRIPT, "PowerShell script", "ps1", Content::Empty),
    t(SCRIPT, "Batch file", "bat", Content::Text("@echo off\r\n")),
    t(SCRIPT, "Shell script", "sh", Content::Text("#!/bin/sh\n")),
    t(CONFIG, "TOML", "toml", Content::Empty),
    t(CONFIG, "INI settings", "ini", Content::Empty),
    t(CONFIG, "Environment file", "env", Content::Empty),
    t(CONFIG, "Log file", "log", Content::Empty),
    t(MEDIA, "Picture (PNG)", "png", Content::Png),
    t(MEDIA, "Picture (BMP)", "bmp", Content::Bmp),
    t(MEDIA, "ZIP archive", "zip", Content::Zip),
];

/// The ones offered directly in the New menu.
pub const COMMON: [&str; 9] = ["txt", "docx", "xlsx", "pptx", "md", "html", "csv", "png", "zip"];

pub fn by_ext(ext: &str) -> Option<&'static FileType> {
    TYPES.iter().find(|t| t.ext.eq_ignore_ascii_case(ext))
}

impl FileType {
    pub fn category(&self) -> Category {
        classify(&format!("x.{}", self.ext))
    }

    /// What a new file of this kind contains.
    pub fn content(&self) -> Vec<u8> {
        match self.content {
            Content::Empty => vec![],
            Content::Text(t) => t.as_bytes().to_vec(),
            Content::Zip => b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec(),
            Content::Word => word(),
            Content::Excel => excel(),
            Content::PowerPoint => powerpoint(),
            Content::Png => picture(image::ImageFormat::Png),
            Content::Bmp => picture(image::ImageFormat::Bmp),
        }
    }
}

/// The content a new file should start with, from its name.
pub fn content_for(name: &str) -> Vec<u8> {
    by_ext(&super::entry::extension_of(name)).map(|t| t.content()).unwrap_or_default()
}

/// Files in the user's template folder, by name.
pub fn own(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file() && !super::entry::display_name(p).starts_with('.')).collect()).unwrap_or_default();
    v.sort_by_key(|p| super::entry::display_name(p).to_lowercase());
    v.truncate(30);
    v
}

/// A white page, so that paint programs open it.
fn picture(format: image::ImageFormat) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(1280, 720, image::Rgb([255, 255, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut out, format);
    out.into_inner()
}

/// An Office file is a ZIP of XML parts.
fn package(parts: &[(&str, String)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut dir: Vec<u8> = Vec::new();
    for (name, text) in parts {
        let data = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n{text}");
        let mut crc = flate2::Crc::new();
        crc.update(data.as_bytes());
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = z.write_all(data.as_bytes());
        let packed = z.finish().unwrap_or_default();
        let mut head: Vec<u8> = vec![20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0]; // version, flags, deflate, time, date
        head.extend(crc.sum().to_le_bytes());
        head.extend((packed.len() as u32).to_le_bytes());
        head.extend((data.len() as u32).to_le_bytes());
        head.extend((name.len() as u16).to_le_bytes());
        head.extend([0, 0]);
        dir.extend(b"PK\x01\x02\x14\x00");
        dir.extend(&head);
        dir.extend([0u8; 10]);
        dir.extend((out.len() as u32).to_le_bytes());
        dir.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(packed);
    }
    let at = out.len() as u32;
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([(parts.len() as u16).to_le_bytes(), (parts.len() as u16).to_le_bytes()].concat());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

const PKG: &str = "http://schemas.openxmlformats.org/package/2006";
const OFF: &str = "http://schemas.openxmlformats.org/officeDocument/2006";

fn types(overrides: &[(&str, &str)]) -> (&'static str, String) {
    let o: String = overrides.iter().map(|(p, t)| format!("<Override PartName=\"{p}\" ContentType=\"application/vnd.openxmlformats-officedocument.{t}+xml\"/>")).collect();
    ("[Content_Types].xml", format!("<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>{o}</Types>"))
}

fn rels(list: &[(&str, &str)]) -> String {
    let r: String = list.iter().enumerate().map(|(i, (kind, target))| format!("<Relationship Id=\"rId{}\" Type=\"{OFF}/relationships/{kind}\" Target=\"{target}\"/>", i + 1)).collect();
    format!("<Relationships xmlns=\"{PKG}/relationships\">{r}</Relationships>")
}

fn word() -> Vec<u8> {
    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    package(&[
        types(&[("/word/document.xml", "wordprocessingml.document.main"), ("/word/styles.xml", "wordprocessingml.styles")]),
        ("_rels/.rels", rels(&[("officeDocument", "word/document.xml")])),
        ("word/_rels/document.xml.rels", rels(&[("styles", "styles.xml")])),
        ("word/document.xml", format!("<w:document xmlns:w=\"{W}\"><w:body><w:p/><w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>")),
        ("word/styles.xml", format!("<w:styles xmlns:w=\"{W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"259\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style></w:styles>")),
    ])
}

fn excel() -> Vec<u8> {
    const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    package(&[
        types(&[("/xl/workbook.xml", "spreadsheetml.sheet.main"), ("/xl/worksheets/sheet1.xml", "spreadsheetml.worksheet"), ("/xl/styles.xml", "spreadsheetml.styles")]),
        ("_rels/.rels", rels(&[("officeDocument", "xl/workbook.xml")])),
        ("xl/_rels/workbook.xml.rels", rels(&[("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml")])),
        ("xl/workbook.xml", format!("<workbook xmlns=\"{S}\" xmlns:r=\"{OFF}/relationships\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>")),
        ("xl/worksheets/sheet1.xml", format!("<worksheet xmlns=\"{S}\"><sheetData/></worksheet>")),
        ("xl/styles.xml", format!("<styleSheet xmlns=\"{S}\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>")),
    ])
}

fn powerpoint() -> Vec<u8> {
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let ns = format!("xmlns:a=\"{A}\" xmlns:r=\"{OFF}/relationships\" xmlns:p=\"{P}\"");
    let group = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";
    let holder = |id: u32, kind: &str, y: u32, h: u32, text: &str| {
        format!("<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{text}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"{kind}\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"1524000\" y=\"{y}\"/><a:ext cx=\"9144000\" cy=\"{h}\"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>")
    };
    let tree = format!("<p:cSld><p:spTree>{group}{}{}</p:spTree></p:cSld>", holder(2, "ctrTitle", 1_122_363, 2_387_600, "Title"), holder(3, "subTitle", 3_602_038, 1_655_762, "Subtitle"));
    let lvl = |size: u32, align: &str| format!("<a:lvl1pPr algn=\"{align}\"><a:defRPr sz=\"{size}\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr>");
    let colours: String = [("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", "44546A"), ("lt2", "E7E6E6"), ("accent1", "4472C4"), ("accent2", "ED7D31"), ("accent3", "A5A5A5"), ("accent4", "FFC000"), ("accent5", "5B9BD5"), ("accent6", "70AD47"), ("hlink", "0563C1"), ("folHlink", "954F72")].iter().map(|(n, c)| format!("<a:{n}><a:srgbClr val=\"{c}\"/></a:{n}>")).collect();
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>".repeat(3);
    let line = "<a:ln w=\"6350\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln>".repeat(3);
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let face = "<a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/>";
    package(&[
        types(&[
            ("/ppt/presentation.xml", "presentationml.presentation.main"),
            ("/ppt/slides/slide1.xml", "presentationml.slide"),
            ("/ppt/slideLayouts/slideLayout1.xml", "presentationml.slideLayout"),
            ("/ppt/slideMasters/slideMaster1.xml", "presentationml.slideMaster"),
            ("/ppt/theme/theme1.xml", "theme"),
        ]),
        ("_rels/.rels", rels(&[("officeDocument", "ppt/presentation.xml")])),
        ("ppt/_rels/presentation.xml.rels", rels(&[("slideMaster", "slideMasters/slideMaster1.xml"), ("slide", "slides/slide1.xml"), ("theme", "theme/theme1.xml")])),
        ("ppt/presentation.xml", format!("<p:presentation {ns}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId2\"/></p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>")),
        ("ppt/slides/_rels/slide1.xml.rels", rels(&[("slideLayout", "../slideLayouts/slideLayout1.xml")])),
        ("ppt/slides/slide1.xml", format!("<p:sld {ns}>{tree}<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>")),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels(&[("slideMaster", "../slideMasters/slideMaster1.xml")])),
        ("ppt/slideLayouts/slideLayout1.xml", format!("<p:sldLayout {ns} type=\"title\" preserve=\"1\">{tree}<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>")),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels", rels(&[("slideLayout", "../slideLayouts/slideLayout1.xml"), ("theme", "../theme/theme1.xml")])),
        (
            "ppt/slideMasters/slideMaster1.xml",
            format!("<p:sldMaster {ns}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree>{group}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle>{}</p:titleStyle><p:bodyStyle>{}</p:bodyStyle><p:otherStyle>{}</p:otherStyle></p:txStyles></p:sldMaster>", lvl(6000, "ctr"), lvl(2400, "ctr"), lvl(1800, "l")),
        ),
        ("ppt/theme/theme1.xml", format!("<a:theme xmlns:a=\"{A}\" name=\"Office\"><a:themeElements><a:clrScheme name=\"Office\">{colours}</a:clrScheme><a:fontScheme name=\"Office\"><a:majorFont>{face}</a:majorFont><a:minorFont>{face}</a:minorFont></a:fontScheme><a:fmtScheme name=\"Office\"><a:fillStyleLst>{fill}</a:fillStyleLst><a:lnStyleLst>{line}</a:lnStyleLst><a:effectStyleLst>{effect}</a:effectStyleLst><a:bgFillStyleLst>{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>")),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_is_usable() {
        let mut seen = std::collections::HashSet::new();
        for t in TYPES {
            assert!(seen.insert(t.ext), "{} twice", t.ext);
        }
        assert!(COMMON.iter().all(|e| by_ext(e).is_some()));
        assert_eq!(content_for("a.unknown"), Vec::<u8>::new());
        assert!(content_for("Page.HTML").starts_with(b"<!DOCTYPE html>"));
        assert!(image::load_from_memory(&content_for("a.png")).is_ok() && image::load_from_memory(&content_for("a.bmp")).is_ok());
    }

    /// New Office files open in Cairn's own readers, part by part.
    #[test]
    fn office_files_are_valid() {
        let dir = std::env::temp_dir().join(format!("cairn-new-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["docx", "xlsx", "pptx"] {
            let p = dir.join(format!("new.{ext}"));
            std::fs::write(&p, content_for(&format!("x.{ext}"))).unwrap();
            let entries = crate::fs::zip::list(&p).unwrap();
            assert!(entries.len() > 3);
            for e in &entries {
                let xml = crate::fs::zip::read(&p, &e.name, 1 << 20).unwrap_or_else(|| panic!("{ext}: {}", e.name));
                roxmltree::Document::parse(std::str::from_utf8(&xml).unwrap()).unwrap_or_else(|x| panic!("{ext}: {}: {x}", e.name));
            }
            if ext != "xlsx" {
                let doc = crate::preview::paged::PagedDoc::open(&p, ext).unwrap();
                assert_eq!(doc.len(), 1, "{ext}");
            } else {
                assert!(crate::preview::sheet::Workbook::open(&p).unwrap().sheet(&p, 0).is_ok());
            }
        }
        let z = dir.join("new.zip");
        std::fs::write(&z, content_for("x.zip")).unwrap();
        assert_eq!(crate::fs::archive::list(&z, None).unwrap().len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
