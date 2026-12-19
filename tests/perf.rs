//! Lightweight performance checks. Ignored by default (they create 20,000
//! empty files in the temp folder); run with:
//!   cargo test --release --test perf -- --ignored --nocapture

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cairn::fs::listing::{DirLoader, ListEvent};

#[test]
#[ignore]
fn large_folder_listing_search_and_scan() {
    let dir = std::env::temp_dir().join(format!("cairn-perf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let n = 20_000;
    let t = Instant::now();
    for i in 0..n {
        std::fs::write(dir.join(format!("file-{i:05}.txt")), b"").unwrap();
    }
    println!("created {n} files in {:?}", t.elapsed());

    // Background listing (what the UI uses).
    let got: Arc<Mutex<(usize, bool)>> = Arc::new(Mutex::new((0, false)));
    let g = got.clone();
    let loader = DirLoader::new(move |ev| {
        if let ListEvent::Batch { entries, done, .. } = ev {
            let mut x = g.lock().unwrap();
            x.0 += entries.len();
            x.1 |= done;
        }
    });
    let t = Instant::now();
    loader.request(2, dir.clone());
    while !got.lock().unwrap().1 {
        std::thread::sleep(Duration::from_millis(2));
    }
    let list_time = t.elapsed();
    assert_eq!(got.lock().unwrap().0, n);
    println!("listed {n} entries in {list_time:?}");

    // Natural sort of all names (what the list model does on load).
    let mut names: Vec<String> = (0..n).rev().map(|i| format!("file-{i:05}.txt")).collect();
    let t = Instant::now();
    names.sort_by(|a, b| cairn::util::natural_cmp(a, b));
    println!("natural-sorted {n} names in {:?}", t.elapsed());

    // Recursive name search.
    let t = Instant::now();
    let q = cairn::search::query::parse("file-1999", std::time::SystemTime::now()).unwrap();
    let r = cairn::search::walker::collect(&[&dir], q, None);
    println!("searched {n} entries in {:?} ({} matches)", t.elapsed(), r.len());
    assert_eq!(r.len(), 10); // file-19990 … file-19999
    // Storage scan.
    let t = Instant::now();
    let tree = cairn::analysis::scan::scan(&dir, &AtomicBool::new(false), &|_| {});
    println!("scanned in {:?} ({} files)", t.elapsed(), tree.nodes[0].file_count);

    let t = Instant::now();
    std::fs::remove_dir_all(&dir).unwrap();
    println!("cleaned up in {:?}", t.elapsed());
    assert!(list_time < Duration::from_secs(3), "listing should be fast");
}
