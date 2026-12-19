//! Embeds the release build of cairn.exe (and the docs shipped with it) into
//! the installer. Build Cairn first:  cargo build --release --bin cairn

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    let exe = std::env::var("CAIRN_PAYLOAD").map(PathBuf::from).unwrap_or_else(|_| root.join("target").join("release").join("cairn.exe"));
    if !exe.exists() {
        panic!("{} not found — build Cairn first with `cargo build --release --bin cairn`", exe.display());
    }
    println!("cargo:rerun-if-changed={}", exe.display());
    // Store the executable deflate-compressed (about 60 % smaller installer).
    let raw = std::fs::read(&exe).expect("read cairn.exe");
    let packed = miniz_oxide::deflate::compress_to_vec(&raw, 9);
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("cairn.exe.deflate");
    std::fs::write(&out, packed).expect("write payload");
    println!("cargo:rustc-env=CAIRN_PAYLOAD_EXE={}", out.display());
    println!("cargo:rustc-env=CAIRN_PAYLOAD_EXE_SIZE={}", raw.len());
    for doc in ["README.md", "LICENSES.md"] {
        let p = root.join(doc);
        println!("cargo:rerun-if-changed={}", p.display());
        let key = format!("CAIRN_PAYLOAD_{}", doc.replace('.', "_").to_uppercase());
        let path = p.canonicalize().unwrap_or_else(|_| panic!("{} is missing", p.display()));
        println!("cargo:rustc-env={key}={}", path.display());
    }
    embed_resource::compile("setup.rc", embed_resource::NONE).manifest_optional().expect("installer resources");
}
