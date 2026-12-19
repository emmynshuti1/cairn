//! File metadata from the Windows Property System (the same data Explorer's
//! Details pane shows): media duration, dimensions, bit rate, artist, album,
//! camera, page counts, authors… formatted for display by Windows itself.

use std::path::Path;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PSFormatForDisplayAlloc, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName, GPS_BESTEFFORT, PDFF_DEFAULT};
use windows::core::PCWSTR;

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

/// Reads display-formatted metadata. Requires COM on the calling thread.
pub fn metadata(path: &Path, cat: Category) -> Vec<(String, String)> {
    let keys = keys_for(cat);
    if keys.is_empty() {
        return vec![];
    }
    let wide = crate::fs::paths::wide_str(&path.to_string_lossy());
    let store: IPropertyStore = match unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(wide.as_ptr()), None, GPS_BESTEFFORT) } {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for (label, name) in keys {
        let name_w = crate::fs::paths::wide_str(name);
        let mut key = PROPERTYKEY::default();
        if unsafe { PSGetPropertyKeyFromName(PCWSTR(name_w.as_ptr()), &mut key) }.is_err() {
            continue;
        }
        let Ok(value) = (unsafe { store.GetValue(&key) }) else { continue };
        let Ok(text) = (unsafe { PSFormatForDisplayAlloc(&key, &value, PDFF_DEFAULT) }) else { continue };
        let s = unsafe { text.to_string().unwrap_or_default() };
        unsafe { CoTaskMemFree(Some(text.0 as *const _)) };
        let s = s.trim().trim_matches('\u{200e}').trim_matches('\u{200f}').to_string();
        if !s.is_empty() {
            out.push((label.to_string(), s));
        }
    }
    // Merge "Frame size" + "Frame height" into "1920 × 1080".
    if let (Some(wi), Some(hi)) = (out.iter().position(|(l, _)| l == "Frame size"), out.iter().position(|(l, _)| l == "Frame height")) {
        let h = out[hi].1.clone();
        out[wi].1 = format!("{} × {}", out[wi].1, h);
        out.remove(hi);
    }
    out
}
