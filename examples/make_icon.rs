//! Renders the Cairn logo (four stacked, rounded "stones") into
//! assets/cairn.ico at 16–256 px. Run once after changing the logo:
//!   cargo run --example make_icon

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, Rgba, RgbaImage};

/// (x, y, w, h, colour) on a 64×64 canvas — matches ui/icons/cairn.svg.
const STONES: [(f32, f32, f32, f32, [u8; 3]); 4] = [
    (15.0, 44.0, 36.0, 13.0, [0x14, 0x7A, 0x6E]),
    (19.0, 30.0, 27.0, 12.0, [0x1F, 0xA3, 0x93]),
    (23.0, 17.0, 18.0, 11.0, [0x43, 0xC2, 0xB2]),
    (27.0, 7.0, 10.0, 8.0, [0x8F, 0xE0, 0xD5]),
];

/// Coverage of pixel centre (px, py) by a rounded rectangle (capsule ends).
fn inside(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32) -> bool {
    let r = h / 2.0;
    let cx = px.clamp(x + r, x + w - r);
    let cy = y + r;
    let (dx, dy) = (px - cx, py - cy);
    dx * dx + dy * dy <= r * r
}

fn render(size: u32) -> RgbaImage {
    let ss = 4; // 4×4 supersampling for smooth edges
    let scale = size as f32 / 64.0;
    // Small sizes: pad less so the logo stays legible.
    let mut img = RgbaImage::new(size, size);
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let fx = (px as f32 + (sx as f32 + 0.5) / ss as f32) / scale;
                    let fy = (py as f32 + (sy as f32 + 0.5) / ss as f32) / scale;
                    for (x, y, w, h, c) in STONES.iter().rev() {
                        if inside(fx, fy, *x, *y, *w, *h) {
                            acc[0] += c[0] as f32;
                            acc[1] += c[1] as f32;
                            acc[2] += c[2] as f32;
                            acc[3] += 255.0;
                            break;
                        }
                    }
                }
            }
            let n = (ss * ss) as f32;
            let a = acc[3] / n;
            if a > 0.0 {
                let cov = acc[3] / 255.0;
                img.put_pixel(px, py, Rgba([(acc[0] / cov) as u8, (acc[1] / cov) as u8, (acc[2] / cov) as u8, a as u8]));
            }
        }
    }
    img
}

fn main() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    std::fs::create_dir_all(&out).unwrap();
    let mut frames = Vec::new();
    for size in [16u32, 20, 24, 32, 40, 48, 64, 128, 256] {
        let img = render(size);
        frames.push(IcoFrame::as_png(img.as_raw(), size, size, ExtendedColorType::Rgba8).unwrap());
        if size == 256 {
            img.save(out.join("cairn-256.png")).unwrap();
        }
    }
    let file = std::fs::File::create(out.join("cairn.ico")).unwrap();
    IcoEncoder::new(file).encode_images(&frames).unwrap();
    println!("wrote {}", out.join("cairn.ico").display());
}
