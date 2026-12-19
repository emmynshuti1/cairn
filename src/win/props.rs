//! File metadata from the Windows Property System (the same data Explorer's
//! Details pane shows): media duration, dimensions, bit rate, artist, album,
//! camera, page counts, authors… formatted for display by Windows itself.

use std::path::Path;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PSFormatForDisplayAlloc, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName, GPS_BESTEFFORT, PDFF_DEFAULT};
use windows::core::PCWSTR;

use crate::fs::columns::Col;
use crate::fs::entry::Category;

/// (label, canonical property name) pairs worth showing per category.
fn keys_for(cat: Category) -> &'static [(&'static str, &'static str)] {
    match cat {
        Category::Video => &[
            ("Length", "System.Media.Duration"),
            ("Frame size", "System.Video.FrameWidth"),
            ("Frame height", "System.Video.FrameHeight"),
            ("Frame rate", "System.Video.FrameRate"),
            ("Bit rate", "System.Video.TotalBitrate"),
            ("Title", "System.Title"),
            ("Year", "System.Media.Year"),
        ],
        Category::Audio => &[
            ("Length", "System.Media.Duration"),
            ("Artist", "System.Music.Artist"),
            ("Album", "System.Music.AlbumTitle"),
            ("Title", "System.Title"),
            ("Track", "System.Music.TrackNumber"),
            ("Genre", "System.Music.Genre"),
            ("Year", "System.Media.Year"),
            ("Bit rate", "System.Audio.EncodingBitrate"),
        ],
        Category::Image => &[
            ("Dimensions", "System.Image.Dimensions"),
            ("Taken", "System.Photo.DateTaken"),
            ("Camera", "System.Photo.CameraModel"),
            ("Bit depth", "System.Image.BitDepth"),
            ("Resolution", "System.Image.HorizontalResolution"),
        ],
        Category::Document | Category::Spreadsheet | Category::Presentation | Category::Pdf => &[
            ("Title", "System.Title"),
            ("Authors", "System.Author"),
            ("Pages", "System.Document.PageCount"),
            ("Words", "System.Document.WordCount"),
            ("Company", "System.Company"),
            ("Last saved by", "System.Document.LastAuthor"),
        ],
        Category::Executable => &[("Description", "System.FileDescription"), ("Version", "System.FileVersion"), ("Company", "System.Company"), ("Copyright", "System.Copyright")],
        Category::Font => &[("Title", "System.Title")],
        _ => &[],
    }
}

fn open(path: &Path) -> Option<IPropertyStore> {
    let wide = crate::fs::paths::wide_str(&path.to_string_lossy());
    unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(wide.as_ptr()), None, GPS_BESTEFFORT) }.ok()
}

/// One value as Windows writes it ("1920 x 1080", "00:03:12").
fn shown(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    let value = unsafe { store.GetValue(key) }.ok()?;
    let text = unsafe { PSFormatForDisplayAlloc(key, &value, PDFF_DEFAULT) }.ok()?;
    let s = unsafe { text.to_string().unwrap_or_default() };
    unsafe { CoTaskMemFree(Some(text.0 as *const _)) };
    // Dates carry invisible direction marks.
    let s: String = s.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}')).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn by_name(store: &IPropertyStore, name: &str) -> Option<String> {
    let name_w = crate::fs::paths::wide_str(name);
    let mut key = PROPERTYKEY::default();
    unsafe { PSGetPropertyKeyFromName(PCWSTR(name_w.as_ptr()), &mut key) }.ok()?;
    shown(store, &key)
}

/// Every property the file has, with the names Windows uses for them.
/// Requires COM on the calling thread.
pub fn all(path: &Path, cat: Category) -> Vec<(String, String)> {
    use windows::core::Interface;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyDescription, PSGetPropertyDescription, PDTF_ISVIEWABLE};
    let mut out = metadata(path, cat);
    let Some(store) = open(path) else { return out };
    for i in 0..unsafe { store.GetCount() }.unwrap_or(0).min(400) {
        let mut key = PROPERTYKEY::default();
        if unsafe { store.GetAt(i, &mut key) }.is_err() {
            continue;
        }
        let mut d: Option<IPropertyDescription> = None;
        if unsafe { PSGetPropertyDescription(&key, &IPropertyDescription::IID, &mut d as *mut _ as *mut _) }.is_err() {
            continue;
        }
        let Some(d) = d else { continue };
        if !unsafe { d.GetTypeFlags(PDTF_ISVIEWABLE) }.is_ok_and(|f| f.contains(PDTF_ISVIEWABLE)) {
            continue;
        }
        let Ok(label) = (unsafe { d.GetDisplayName() }) else { continue };
        let name = unsafe { label.to_string().unwrap_or_default() };
        unsafe { CoTaskMemFree(Some(label.0 as *const _)) };
        let Some(v) = shown(&store, &key) else { continue };
        if !name.is_empty() && v.len() < 2000 && !out.iter().any(|(l, w)| l.eq_ignore_ascii_case(&name) || (*w == v && v.len() > 12)) {
            out.push((name, v));
        }
    }
    out
}

/// The values of list columns for a file.
pub fn columns(path: &Path, cat: Category) -> Vec<(Col, String)> {
    let names: &[(Col, &str)] = match cat {
        Category::Image => &[(Col::Dimensions, "System.Image.Dimensions"), (Col::Taken, "System.Photo.DateTaken"), (Col::Title, "System.Title"), (Col::Authors, "System.Author")],
        Category::Video => &[(Col::Length, "System.Media.Duration"), (Col::Title, "System.Title"), (Col::Authors, "System.Author"), (Col::Taken, "System.Media.DateEncoded")],
        Category::Audio => &[(Col::Length, "System.Media.Duration"), (Col::Title, "System.Title"), (Col::Authors, "System.Music.Artist"), (Col::Album, "System.Music.AlbumTitle")],
        _ => &[(Col::Title, "System.Title"), (Col::Authors, "System.Author"), (Col::Pages, "System.Document.PageCount")],
    };
    let Some(store) = open(path) else { return vec![] };
    let mut v: Vec<(Col, String)> = names.iter().filter_map(|(c, n)| by_name(&store, n).map(|t| (*c, t.replace(" x ", " × ")))).collect();
    if cat == Category::Video {
        if let (Some(w), Some(h)) = (by_name(&store, "System.Video.FrameWidth"), by_name(&store, "System.Video.FrameHeight")) {
            v.push((Col::Dimensions, format!("{w} × {h}")));
        }
    }
    v
}

/// Reads display-formatted metadata. Requires COM on the calling thread.
pub fn metadata(path: &Path, cat: Category) -> Vec<(String, String)> {
    let keys = keys_for(cat);
    if keys.is_empty() {
        return vec![];
    }
    let Some(store) = open(path) else { return vec![] };
    let mut out: Vec<(String, String)> = keys.iter().filter_map(|(label, name)| by_name(&store, name).map(|s| (label.to_string(), s))).collect();
    // Merge "Frame size" + "Frame height" into "1920 × 1080".
    if let (Some(wi), Some(hi)) = (out.iter().position(|(l, _)| l == "Frame size"), out.iter().position(|(l, _)| l == "Frame height")) {
        let h = out[hi].1.clone();
        out[wi].1 = format!("{} × {}", out[wi].1, h);
        out.remove(hi);
    }
    out
}
