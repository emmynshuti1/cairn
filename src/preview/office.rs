//! Content extraction for document formats Windows doesn't preview by
//! itself: Word/PowerPoint/Excel (OOXML), OpenDocument, RTF, CSV/TSV, EPUB,
//! plus embedded document thumbnails. Everything is bounded in size.

use std::path::Path;

use crate::fs::zip;

const XML_LIMIT: u64 = 64 * 1024 * 1024;

/// A spreadsheet-like preview.
pub struct Table {
    pub sheets: Vec<String>,
    pub sheet: String,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

pub enum Doc {
    Text(String),
    Table(Table),
}

/// Decodes the XML entities used in Office documents.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let Some(end) = after.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let ent = &after[1..end];
        let ch = match ent {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&after[..=end]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Generic XML text extraction: keeps the text inside elements named in
/// `text_tags`, inserts a newline at the end of `break_tags` and a tab for
/// `tab_tags` (self-closing).
pub fn xml_text(xml: &str, text_tags: &[&str], break_tags: &[&str], tab_tags: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = xml;
    let mut depth_in_text = 0usize;
    while let Some(lt) = rest.find('<') {
        if depth_in_text > 0 {
            out.push_str(&decode_entities(&rest[..lt]));
        }
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag.trim_start_matches('/').trim_end_matches('/').split(|c: char| c.is_whitespace()).next().unwrap_or("");
        if text_tags.contains(&name) && !self_closing {
            if closing {
                depth_in_text = depth_in_text.saturating_sub(1);
            } else {
                depth_in_text += 1;
            }
        } else if closing && break_tags.contains(&name) {
            out.push('\n');
        } else if self_closing && tab_tags.contains(&name) {
            out.push('\t');
        } else if self_closing && (name == "w:br" || name == "a:br" || name == "text:line-break") {
            out.push('\n');
        } else if self_closing && name == "text:s" {
            out.push(' ');
        }
    }
    out
}

fn ext(path: &Path) -> String {
    crate::fs::entry::extension_of(&path.to_string_lossy())
}

pub fn supported(path: &Path) -> bool {
    matches!(ext(path).as_str(), "docx" | "docm" | "dotx" | "pptx" | "pptm" | "ppsx" | "xlsx" | "xlsm" | "odt" | "ods" | "odp" | "rtf" | "csv" | "tsv" | "epub")
}

pub fn extract(path: &Path, max_rows: usize) -> Result<Doc, String> {
    match ext(path).as_str() {
        "docx" | "docm" | "dotx" => {
            let xml = read_xml(path, "word/document.xml")?;
            Ok(Doc::Text(xml_text(&xml, &["w:t"], &["w:p"], &["w:tab"])))
        }
        "pptx" | "pptm" | "ppsx" => pptx_text(path).map(Doc::Text),
        "xlsx" | "xlsm" => xlsx_table(path, max_rows).map(Doc::Table),
        "odt" | "odp" => {
            let xml = read_xml(path, "content.xml")?;
            Ok(Doc::Text(xml_text(&xml, &["text:p", "text:h", "text:span"], &["text:p", "text:h"], &["text:tab"]).replace("\n\n\n", "\n\n")))
        }
        "ods" => ods_table(path, max_rows).map(Doc::Table),
        "rtf" => {
            let bytes = read_limited(path, 16 * 1024 * 1024)?;
            Ok(Doc::Text(rtf_text(&String::from_utf8_lossy(&bytes))))
        }
        "csv" | "tsv" => {
            let bytes = read_limited(path, 256 * 1024 * 1024)?;
            let (text, _) = super::text::decode(&bytes, true).map_err(|_| "This file isn't text.".to_string())?;
            let delim = if ext(path) == "tsv" { '\t' } else { sniff_delimiter(&text) };
            let (rows, truncated) = parse_csv(&text, delim, max_rows);
            Ok(Doc::Table(Table { sheets: vec![], sheet: String::new(), rows, truncated }))
        }
        "epub" => epub_text(path).map(Doc::Text),
        _ => Err("Unsupported document type".into()),
    }
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut v = Vec::new();
    std::fs::File::open(path).map_err(|e| e.to_string())?.take(limit).read_to_end(&mut v).map_err(|e| e.to_string())?;
    Ok(v)
}

fn read_xml(path: &Path, name: &str) -> Result<String, String> {
    let bytes = zip::read(path, name, XML_LIMIT).ok_or_else(|| format!("This document has no readable \"{name}\" part (it may be damaged or encrypted)."))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn pptx_text(path: &Path) -> Result<String, String> {
    let entries = zip::list(path)?;
    let mut slides: Vec<(u32, &zip::ZipEntry)> = entries
        .iter()
        .filter_map(|e| e.name.strip_prefix("ppt/slides/slide").and_then(|r| r.strip_suffix(".xml")).and_then(|n| n.parse().ok()).map(|n| (n, e)))
        .collect();
    slides.sort_by_key(|(n, _)| *n);
    if slides.is_empty() {
        return Err("This presentation has no slides.".into());
    }
    let mut out = String::new();
    for (n, e) in slides.iter().take(500) {
        let mut buf = Vec::new();
        zip::extract(path, e, &mut buf, XML_LIMIT, &std::sync::atomic::AtomicBool::new(false))?;
        let text = xml_text(&String::from_utf8_lossy(&buf), &["a:t"], &["a:p"], &[]);
        out.push_str(&format!("── Slide {n} ──\n"));
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }
    Ok(out)
}

/// "B12" → (11, 1)
fn cell_ref(r: &str) -> Option<(usize, usize)> {
    let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &r[letters.len()..];
    let mut col = 0usize;
    for c in letters.chars() {
        col = col * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
    }
    Some((digits.parse::<usize>().ok()?.checked_sub(1)?, col.checked_sub(1)?))
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let i = tag.find(&key)? + key.len();
    let end = tag[i..].find('"')? + i;
    Some(&tag[i..end])
}

fn xlsx_table(path: &Path, max_rows: usize) -> Result<Table, String> {
    let entries = zip::list(path)?;
    let shared: Vec<String> = match zip::read(path, "xl/sharedStrings.xml", XML_LIMIT) {
        Some(b) => {
            let xml = String::from_utf8_lossy(&b);
            xml.split("<si>").skip(1).map(|si| xml_text(si.split("</si>").next().unwrap_or(""), &["t"], &[], &[])).collect()
        }
        None => vec![],
    };
    // Sheet names from the workbook, sheet files in numeric order.
    let workbook = zip::read(path, "xl/workbook.xml", XML_LIMIT).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let sheets: Vec<String> = workbook.split("<sheet ").skip(1).filter_map(|t| attr(&format!(" {t}"), "name").map(decode_entities)).collect();
    let mut files: Vec<(u32, &zip::ZipEntry)> = entries
        .iter()
        .filter_map(|e| e.name.strip_prefix("xl/worksheets/sheet").and_then(|r| r.strip_suffix(".xml")).and_then(|n| n.parse().ok()).map(|n| (n, e)))
        .collect();
    files.sort_by_key(|(n, _)| *n);
    let (_, first) = files.first().ok_or("This workbook has no worksheets.")?;
    let mut buf = Vec::new();
    zip::extract(path, first, &mut buf, XML_LIMIT, &std::sync::atomic::AtomicBool::new(false))?;
    let xml = String::from_utf8_lossy(&buf);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut truncated = false;
    for row_xml in xml.split("<row").skip(1) {
        let row_xml = row_xml.split("</row>").next().unwrap_or("");
        for cell in row_xml.split("<c ").skip(1) {
            let head_end = cell.find('>').unwrap_or(0);
            let head = format!(" {}", &cell[..head_end]);
            let Some((r, c)) = attr(&head, "r").and_then(cell_ref) else { continue };
            if r >= max_rows {
                truncated = true;
                break;
            }
            if c >= 64 {
                continue;
            }
            let kind = attr(&head, "t").unwrap_or("");
            let body = &cell[head_end..];
            let value = if kind == "inlineStr" {
                xml_text(body, &["t"], &[], &[])
            } else {
                let v = body.split("<v>").nth(1).and_then(|x| x.split("</v>").next()).map(decode_entities).unwrap_or_default();
                match kind {
                    "s" => v.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default(),
                    "b" => if v == "1" { "TRUE".into() } else { "FALSE".into() },
                    _ => v,
                }
            };
            while rows.len() <= r {
                rows.push(Vec::new());
            }
            let row = &mut rows[r];
            while row.len() <= c {
                row.push(String::new());
            }
            row[c] = value;
        }
    }
    let sheet = sheets.first().cloned().unwrap_or_else(|| "Sheet1".into());
    Ok(Table { sheets, sheet, rows, truncated })
}

fn ods_table(path: &Path, max_rows: usize) -> Result<Table, String> {
    let xml = read_xml(path, "content.xml")?;
    let mut rows = Vec::new();
    let mut truncated = false;
    let first_table = xml.split("<table:table ").nth(1).unwrap_or("");
    let name = attr(&format!(" {first_table}"), "table:name").map(decode_entities).unwrap_or_default();
    for row_xml in first_table.split("</table:table>").next().unwrap_or("").split("<table:table-row").skip(1) {
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let mut row = Vec::new();
        for cell in row_xml.split("<table:table-cell").skip(1) {
            let head_end = cell.find('>').unwrap_or(0);
            let head = format!(" {}", &cell[..head_end]);
            let repeat: usize = attr(&head, "table:number-columns-repeated").and_then(|v| v.parse().ok()).unwrap_or(1).min(32);
            let text = if head.ends_with('/') { String::new() } else { xml_text(&cell[head_end..], &["text:p", "text:span"], &[], &[]) };
            for _ in 0..repeat {
                if row.len() < 64 {
                    row.push(text.clone());
                }
            }
        }
        while row.last().is_some_and(|c: &String| c.is_empty()) {
            row.pop();
        }
        rows.push(row);
    }
    while rows.last().is_some_and(|r: &Vec<String>| r.is_empty()) {
        rows.pop();
    }
    Ok(Table { sheets: vec![name.clone()], sheet: name, rows, truncated })
}

/// Plain text from RTF: drops control words, groups like \fonttbl and
/// \colortbl, and decodes \'hh and \uN escapes.
pub fn rtf_text(rtf: &str) -> String {
    let mut out = String::new();
    let b = rtf.as_bytes();
    let mut i = 0;
    let mut skip_depth: Option<usize> = None;
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'{' => {
                depth += 1;
                i += 1;
                // Destination groups that hold no visible text.
                let rest = &rtf[i..];
                if skip_depth.is_none() && ["\\fonttbl", "\\colortbl", "\\stylesheet", "\\info", "\\*", "\\pict", "\\header", "\\footer"].iter().any(|d| rest.starts_with(d)) {
                    skip_depth = Some(depth);
                }
            }
            b'}' => {
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= b.len() {
                    break;
                }
                let c = b[i];
                if c == b'\'' && i + 2 < b.len() {
                    if skip_depth.is_none() {
                        if let Ok(v) = u8::from_str_radix(&rtf[i + 1..i + 3], 16) {
                            out.push(crate::preview::text::cp1252_char(v));
                        }
                    }
                    i += 3;
                } else if c.is_ascii_alphabetic() {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = &rtf[start..i];
                    let num_start = i;
                    if i < b.len() && (b[i] == b'-' || b[i].is_ascii_digit()) {
                        i += 1;
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    let num = &rtf[num_start..i];
                    if i < b.len() && b[i] == b' ' {
                        i += 1;
                    }
                    if skip_depth.is_none() {
                        match word {
                            "par" | "line" | "sect" | "page" => out.push('\n'),
                            "tab" => out.push('\t'),
                            "u" => {
                                if let Ok(n) = num.parse::<i32>() {
                                    if let Some(ch) = char::from_u32(if n < 0 { (n + 65536) as u32 } else { n as u32 }) {
                                        out.push(ch);
                                    }
                                    // Skip the fallback character.
                                    if i < b.len() && b[i] != b'\\' && b[i] != b'{' && b[i] != b'}' {
                                        i += 1;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    if skip_depth.is_none() && matches!(c, b'\\' | b'{' | b'}') {
                        out.push(c as char);
                    }
                    i += 1;
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                let start = i;
                while i < b.len() && !matches!(b[i], b'\\' | b'{' | b'}' | b'\r' | b'\n') {
                    i += 1;
                }
                if skip_depth.is_none() {
                    out.push_str(&rtf[start..i]);
                }
            }
        }
    }
    out
}

pub fn sniff_delimiter(text: &str) -> char {
    let first = text.lines().next().unwrap_or("");
    [',', ';', '\t', '|'].into_iter().max_by_key(|d| first.matches(*d).count()).unwrap_or(',')
}

/// Small RFC 4180 parser (quotes, doubled quotes, newlines inside quotes).
pub fn parse_csv(text: &str, delim: char, max_rows: usize) -> (Vec<Vec<String>>, bool) {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut cells = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == delim {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            cells += rows.last().map_or(0, Vec::len);
            if rows.len() >= max_rows || cells >= super::sheet::MAX_CELLS {
                return (rows, chars.peek().is_some());
            }
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    (rows, false)
}

fn epub_text(path: &Path) -> Result<String, String> {
    let entries = zip::list(path)?;
    let mut docs: Vec<&zip::ZipEntry> = entries.iter().filter(|e| e.name.ends_with(".xhtml") || e.name.ends_with(".html") || e.name.ends_with(".htm")).collect();
    docs.sort_by(|a, b| crate::util::natural_cmp(&a.name, &b.name));
    let mut out = String::new();
    for e in docs.into_iter().take(400) {
        let mut buf = Vec::new();
        if zip::extract(path, e, &mut buf, XML_LIMIT, &std::sync::atomic::AtomicBool::new(false)).is_err() {
            continue;
        }
        let html = String::from_utf8_lossy(&buf);
        let body = html.split("<body").nth(1).unwrap_or(&html);
        out.push_str(&html_to_text(body));
        out.push_str("\n\n");
        if out.len() > 8 * 1024 * 1024 {
            break;
        }
    }
    Ok(out)
}

/// Visible text of an HTML fragment (block elements become line breaks).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut skip = false;
    while let Some(lt) = rest.find('<') {
        if !skip {
            out.push_str(&decode_entities(&rest[..lt].replace(['\r', '\n'], " ")));
        }
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = rest[lt + 1..lt + gt].to_ascii_lowercase();
        rest = &rest[lt + gt + 1..];
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_string();
        if name == "script" || name == "style" {
            skip = !tag.starts_with('/');
        }
        if matches!(name.as_str(), "p" | "div" | "br" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "tr" | "section" | "article") && (tag.starts_with('/') || name == "br") {
            out.push('\n');
        }
    }
    out.push_str(&decode_entities(rest));
    out
}

/// The thumbnail image many document formats carry inside: Office
/// (docProps/thumbnail.*) and OpenDocument (Thumbnails/thumbnail.png).
pub fn embedded_thumbnail(path: &Path) -> Option<Vec<u8>> {
    if !zip::is_zip(path) {
        return None;
    }
    let entries = zip::list(path).ok()?;
    let e = entries.iter().find(|e| {
        let n = e.name.to_ascii_lowercase();
        n == "docprops/thumbnail.jpeg" || n == "docprops/thumbnail.jpg" || n == "docprops/thumbnail.png" || n == "thumbnails/thumbnail.png"
    })?;
    let mut v = Vec::new();
    zip::extract(path, e, &mut v, 16 * 1024 * 1024, &std::sync::atomic::AtomicBool::new(false)).ok()?;
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_and_xml() {
        assert_eq!(decode_entities("a &amp; b &lt;c&gt; &#233;&#x41;"), "a & b <c> éA");
        let x = r#"<w:p><w:r><w:t>Hi</w:t></w:r><w:tab/><w:r><w:t xml:space="preserve"> there</w:t></w:r></w:p><w:p><w:t>2</w:t></w:p>"#;
        assert_eq!(xml_text(x, &["w:t"], &["w:p"], &["w:tab"]), "Hi\t there\n2\n");
    }

    #[test]
    fn rtf() {
        // The space after a control word is a delimiter, not text.
        let r = r"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\f0 Hello \b bold\b0  world\par Caf\'e9 \u8364? end}";
        assert_eq!(rtf_text(r), "Hello bold world\nCafé € end");
    }

    #[test]
    fn csv() {
        let (rows, more) = parse_csv("a,b\n\"x, y\",\"he said \"\"hi\"\"\"\n1,2\n", ',', 10);
        assert_eq!(rows, vec![vec!["a", "b"], vec!["x, y", "he said \"hi\""], vec!["1", "2"]]);
        assert!(!more);
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3"), ';');
        let (rows, more) = parse_csv("1\n2\n3\n", ',', 2);
        assert_eq!(rows.len(), 2);
        assert!(more);
    }

    #[test]
    fn cells() {
        assert_eq!(cell_ref("A1"), Some((0, 0)));
        assert_eq!(cell_ref("AB12"), Some((11, 27)));
    }

    #[test]
    fn html() {
        assert_eq!(html_to_text("<p>One &amp; two</p><script>x()</script><p>Three</p>").trim(), "One & two\nThree");
    }
}
