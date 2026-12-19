//! Draws the pages of a document the way the preview does, for checking by
//! eye: `cargo run --example render_doc -- <file> <folder> [width]`

use cairn::preview::paged::PagedDoc;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (file, out) = (std::path::Path::new(&a[1]), std::path::Path::new(&a[2]));
    let width = a.get(3).and_then(|w| w.parse().ok()).unwrap_or(1000);
    let ext = cairn::fs::entry::extension_of(&a[1]);
    let doc = PagedDoc::open(file, &ext).expect("a readable document");
    for i in 0..doc.len().min(20) {
        let p = doc.render(i, width).expect("a page");
        let name = format!("{}-{}.png", file.file_stem().unwrap_or_default().to_string_lossy(), i + 1);
        image::RgbaImage::from_raw(p.width, p.height, p.pixels).expect("pixels").save(out.join(name)).expect("saved");
    }
    println!("{} pages", doc.len());
}
