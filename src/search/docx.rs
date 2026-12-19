//! Plain-text extraction from Word .docx files for content search and the
//! preview pane. A .docx is a ZIP archive; the text lives in
//! `word/document.xml`. This module reads just that entry (minimal ZIP
//! central-directory parser + raw deflate via miniz_oxide).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Reads one entry of a ZIP file (stored or deflated), up to `max_out` bytes
/// of uncompressed data.
pub fn read_zip_entry(path: &Path, wanted: &str, max_out: u64) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let tail_len = len.min(66 * 1024);
    f.seek(SeekFrom::Start(len - tail_len)).ok()?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail).ok()?;
    // End of central directory record.
    let eocd = (0..tail.len().saturating_sub(21)).rev().find(|&i| u32le(&tail, i) == Some(0x0605_4b50))?;
    let entries = u16le(&tail, eocd + 10)? as usize;
    let cd_size = u32le(&tail, eocd + 12)? as u64;
    let cd_offset = u32le(&tail, eocd + 16)? as u64;
    if cd_size > 16 * 1024 * 1024 {
        return None;
    }
    f.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd).ok()?;
    let mut pos = 0usize;
    for _ in 0..entries {
        if u32le(&cd, pos)? != 0x0201_4b50 {
            return None;
        }
        let method = u16le(&cd, pos + 10)?;
        let comp_size = u32le(&cd, pos + 20)? as u64;
        let uncomp_size = u32le(&cd, pos + 24)? as u64;
        let name_len = u16le(&cd, pos + 28)? as usize;
        let extra_len = u16le(&cd, pos + 30)? as usize;
        let comment_len = u16le(&cd, pos + 32)? as usize;
        let local_offset = u32le(&cd, pos + 42)? as u64;
        let name = std::str::from_utf8(cd.get(pos + 46..pos + 46 + name_len)?).ok()?;
        if name == wanted {
            if uncomp_size > max_out || comp_size > max_out {
                return None;
            }
            let mut lh = [0u8; 30];
            f.seek(SeekFrom::Start(local_offset)).ok()?;
            f.read_exact(&mut lh).ok()?;
            if u32le(&lh, 0)? != 0x0403_4b50 {
                return None;
            }
            let skip = 30 + u16le(&lh, 26)? as u64 + u16le(&lh, 28)? as u64;
            f.seek(SeekFrom::Start(local_offset + skip)).ok()?;
            let mut data = vec![0u8; comp_size as usize];
            f.read_exact(&mut data).ok()?;
            return match method {
                0 => Some(data),
                8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&data, max_out as usize).ok(),
                _ => None,
            };
        }
        pos += 46 + name_len + extra_len + comment_len;
    }
    None
}

/// Extracts paragraphs of text from a .docx (one paragraph per line).
pub fn extract_text(path: &Path, max_bytes: u64) -> Option<String> {
    let xml = read_zip_entry(path, "word/document.xml", max_bytes.max(1024 * 1024) * 4)?;
    Some(document_xml_to_text(&String::from_utf8_lossy(&xml)))
}

/// Keeps the contents of <w:t> runs, turns </w:p> into newlines and <w:tab/>
/// into tabs, and decodes the five XML entities.
pub fn document_xml_to_text(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        let Some(gt) = rest[lt..].find('>') else { break };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        if (tag == "w:t" || tag.starts_with("w:t ")) && !tag.ends_with('/') {
            let end = rest.find("</w:t>").unwrap_or(rest.len());
            out.push_str(&decode_entities(&rest[..end]));
            rest = &rest[end..];
        } else if tag == "/w:p" {
            out.push('\n');
        } else if tag == "w:tab/" || tag == "w:br/" {
            out.push(if tag == "w:tab/" { '\t' } else { '\n' });
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_to_text() {
        let xml = r#"<w:document><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t xml:space="preserve"> world &amp; co</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(document_xml_to_text(xml), "Hello world & co\nSecond\n");
    }

    /// Builds a tiny stored (uncompressed) ZIP in memory and reads it back.
    #[test]
    fn reads_stored_zip_entry() {
        let name = b"word/document.xml";
        let data = b"<w:p><w:t>Zip text</w:t></w:p>";
        let mut z = Vec::new();
        // local header
        z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        z.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // version, flags, method=0, time, date
        z.extend_from_slice(&0u32.to_le_bytes()); // crc (unchecked)
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name);
        z.extend_from_slice(data);
        let cd_start = z.len() as u32;
        z.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        z.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // made by, needed, flags, method, time, date
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // extra, comment, disk, int attr, ext attr
        z.extend_from_slice(&0u32.to_le_bytes()); // local header offset
        z.extend_from_slice(name);
        let cd_size = z.len() as u32 - cd_start;
        z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        z.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&cd_size.to_le_bytes());
        z.extend_from_slice(&cd_start.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        let p = std::env::temp_dir().join(format!("cairn-docx-{}.docx", std::process::id()));
        std::fs::write(&p, &z).unwrap();
        assert_eq!(extract_text(&p, 1 << 20).as_deref(), Some("Zip text\n"));
        std::fs::remove_file(&p).unwrap();
    }
}
