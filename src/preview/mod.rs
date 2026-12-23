//! Preview helpers (UI-independent): bounded text reading, syntax
//! highlighting and downscaled image decoding.

pub mod chart;
pub mod docx;
pub mod exact;
pub mod flow;
pub mod highlight;
pub mod legacy;
pub mod math;
pub mod office;
pub mod ooxml;
pub mod paged;
pub mod pdfdoc;
pub mod pptx;
pub mod richdoc;
pub mod scene;
pub mod sheet;
pub mod text;
pub mod textdoc;
pub mod thumb;

use std::path::Path;

/// Plain RGBA image produced on worker threads; the UI converts it to a
/// Slint image on the UI thread.
#[derive(Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Image formats decoded directly (others go through the shell thumbnail).
pub fn decodable_image(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff")
}

/// Pixel dimensions from the file header, without decoding.
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}

/// Decodes and downscales an image to fit within `max` × `max`. Refuses very
/// large images (more than 40 megapixels) to keep memory bounded; callers
/// fall back to the shell thumbnail for those.
pub fn decode_image(path: &Path, max: u32) -> Option<RgbaImage> {
    let (w, h) = image_dimensions(path)?;
    if (w as u64) * (h as u64) > 40_000_000 {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    Some(RgbaImage { width: rgba.width(), height: rgba.height(), pixels: rgba.into_raw() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_downscales_png() {
        let p = std::env::temp_dir().join(format!("cairn-img-{}.png", std::process::id()));
        let img = image::RgbaImage::from_fn(400, 200, |x, _| image::Rgba([(x % 256) as u8, 0, 0, 255]));
        img.save(&p).unwrap();
        assert_eq!(image_dimensions(&p), Some((400, 200)));
        let d = decode_image(&p, 100).unwrap();
        assert_eq!((d.width, d.height), (100, 50));
        assert_eq!(d.pixels.len(), 100 * 50 * 4);
        std::fs::remove_file(&p).unwrap();
    }
}
