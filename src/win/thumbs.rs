//! Shell thumbnails and icons via IShellItemImageFactory. Works for every
//! format Windows has a thumbnail provider for (photos, RAW, video frames,
//! PDFs, Office documents, …) without bundling codecs. Callers must run on a
//! thread where COM is initialised (see `com_init`).

use std::path::Path;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT};
use windows::core::PCWSTR;

use crate::preview::RgbaImage;

/// Initialises COM for the current thread (single-threaded apartment for
/// shell work, multithreaded for WinRT). Safe to call more than once.
pub fn com_init(sta: bool) {
    unsafe {
        let mode = if sta { COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE } else { COINIT_MULTITHREADED };
        let _ = CoInitializeEx(None, mode);
    }
}

const SIIGBF_THUMBNAILONLY: SIIGBF = SIIGBF(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbMode {
    /// A real thumbnail only (no generic icon fallback).
    ThumbnailOnly,
    /// The file's icon only.
    IconOnly,
    /// Thumbnail if available, icon otherwise.
    Any,
}

pub fn shell_image(path: &Path, size: i32, mode: ThumbMode) -> Option<RgbaImage> {
    let wide = crate::fs::paths::wide_str(&path.to_string_lossy());
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let flags = match mode {
            ThumbMode::ThumbnailOnly => SIIGBF(SIIGBF_RESIZETOFIT.0 | SIIGBF_THUMBNAILONLY.0 | SIIGBF_BIGGERSIZEOK.0),
            ThumbMode::IconOnly => SIIGBF(SIIGBF_RESIZETOFIT.0 | SIIGBF_ICONONLY.0),
            ThumbMode::Any => SIIGBF(SIIGBF_RESIZETOFIT.0 | SIIGBF_BIGGERSIZEOK.0),
        };
        let hbm = factory.GetImage(SIZE { cx: size, cy: size }, flags).ok()?;
        let result = hbitmap_to_rgba(hbm);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let img = result?;
        // Downscale large results (BIGGERSIZEOK may return more than asked).
        if img.width > size as u32 * 2 || img.height > size as u32 * 2 {
            let buf = image::RgbaImage::from_raw(img.width, img.height, img.pixels)?;
            let small = image::DynamicImage::ImageRgba8(buf).thumbnail(size as u32, size as u32).to_rgba8();
            return Some(RgbaImage { width: small.width(), height: small.height(), pixels: small.into_raw() });
        }
        Some(img)
    }
}

/// The icon of a program, shortcut, folder or file type at about `size`
/// pixels. Old programs only have small icons, which Windows centres in a
/// mostly empty picture; the empty border is trimmed so they aren't tiny.
pub fn icon(path: &Path, size: i32) -> Option<RgbaImage> {
    // Folders show a peek of their contents at large sizes, like Explorer.
    let mode = if size > 64 && path.is_dir() { ThumbMode::Any } else { ThumbMode::IconOnly };
    shell_image(path, size, mode).map(trim_border)
}

fn trim_border(img: RgbaImage) -> RgbaImage {
    let (w, h) = (img.width as usize, img.height as usize);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if img.pixels[(y * w + x) * 4 + 3] > 8 {
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return img;
    }
    let side = (x1 - x0).max(y1 - y0);
    if side * 10 > w.max(h) * 6 {
        return img; // normal icon with a small margin
    }
    let (cx, cy) = ((x0 + x1) / 2, (y0 + y1) / 2);
    let sx = cx.saturating_sub(side / 2).min(w - side.min(w));
    let sy = cy.saturating_sub(side / 2).min(h - side.min(h));
    let mut pixels = Vec::with_capacity(side * side * 4);
    for y in sy..sy + side {
        pixels.extend_from_slice(&img.pixels[(y * w + sx) * 4..(y * w + sx + side) * 4]);
    }
    RgbaImage { width: side as u32, height: side as u32, pixels }
}

unsafe fn hbitmap_to_rgba(hbm: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<RgbaImage> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(HGDIOBJ(hbm.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 4096 || h > 4096 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, hbm, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        if lines == 0 {
            return None;
        }
        let has_alpha = buf.chunks_exact(4).any(|p| p[3] != 0);
        for p in buf.chunks_exact_mut(4) {
            p.swap(0, 2); // BGRA -> RGBA
            if !has_alpha {
                p[3] = 255;
            } else if p[3] != 0 && p[3] != 255 {
                // Un-premultiply.
                let a = p[3] as u32;
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Some(RgbaImage { width: w as u32, height: h as u32, pixels: buf })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_icons_lose_their_empty_border() {
        let mut pixels = vec![0u8; 100 * 100 * 4];
        for y in 40..60 {
            for x in 42..58 {
                pixels[(y * 100 + x) * 4 + 3] = 255;
            }
        }
        let t = trim_border(RgbaImage { width: 100, height: 100, pixels });
        assert_eq!((t.width, t.height), (20, 20));
    }

    #[test]
    fn icon_for_a_folder() {
        com_init(true);
        let dir = std::env::temp_dir();
        let img = shell_image(&dir, 32, ThumbMode::IconOnly).expect("folder icon");
        assert!(img.width >= 16 && img.height >= 16);
        assert_eq!(img.pixels.len(), (img.width * img.height * 4) as usize);
    }
}
