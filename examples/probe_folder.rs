//! Tries every basic file action in one folder and prints what Windows says,
//! with the raw error code. The folder must hold only test items:
//! `delete me` (a folder), `delete me.txt` and `rename me.txt`.
//!
//! cargo run --example probe_folder -- "C:\path\to\test folder"

use std::path::PathBuf;

fn show(what: &str, r: Result<(), String>) {
    match r {
        Ok(()) => println!("ok      {what}"),
        Err(e) => println!("FAILED  {what}: {e}"),
    }
}

fn io(r: std::io::Result<()>) -> Result<(), String> {
    r.map_err(|e| format!("{e} [{:?}]", e.raw_os_error()))
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("folder"));
    show("new folder", io(std::fs::create_dir(dir.join("made folder"))));
    show("new file", io(std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join("made file.txt")).map(|_| ())));
    show("rename", io(std::fs::rename(dir.join("rename me.txt"), dir.join("renamed.txt"))));
    for name in ["delete me.txt", "delete me"] {
        let p = dir.join(name);
        let r = cairn::fs::recycle::send_to_recycle_bin(std::slice::from_ref(&p));
        let gone = std::fs::symlink_metadata(&p).is_err();
        show(&format!("recycle \"{name}\" (gone: {gone})"), r);
    }
}
