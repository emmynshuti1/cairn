//! Background directory loader. Each request carries an id whose two lowest
//! bits are the pane index (0 and 1: the panes, 2: the open/save dialog). A listing stops early when the same pane asks for a
//! newer one, and the UI ignores results whose id is no longer current, so a
//! slow folder never blocks navigation.

use super::entry::{display_name, Entry};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct ListRequest {
    pub id: u64,
    pub path: PathBuf,
}

pub enum ListEvent {
    /// A batch of entries. `done` is true for the final batch.
    Batch { id: u64, entries: Vec<Entry>, done: bool },
    Error { id: u64, message: String },
}

pub struct DirLoader {
    tx: Sender<ListRequest>,
    latest: Arc<[AtomicU64; 4]>,
}

impl DirLoader {
    pub fn new(sink: impl Fn(ListEvent) + Send + 'static) -> DirLoader {
        let (tx, rx) = channel::<ListRequest>();
        let latest = Arc::new([const { AtomicU64::new(0) }; 4]);
        let thread_latest = latest.clone();
        std::thread::Builder::new()
            .name("cairn-dirloader".into())
            .spawn(move || loader_thread(rx, sink, thread_latest))
            .expect("spawn dir loader");
        DirLoader { tx, latest }
    }

    /// Queues a listing. Ids must increase per pane; bits 0 and 1 are the pane.
    pub fn request(&self, id: u64, path: PathBuf) {
        self.latest[(id & 3) as usize].store(id, Ordering::SeqCst);
        let _ = self.tx.send(ListRequest { id, path });
    }
}

fn loader_thread(rx: Receiver<ListRequest>, sink: impl Fn(ListEvent), latest: Arc<[AtomicU64; 4]>) {
    while let Ok(req) = rx.recv() {
        if latest[(req.id & 3) as usize].load(Ordering::SeqCst) != req.id {
            continue; // superseded before it started
        }
        list_dir(&req, &sink, &latest[(req.id & 3) as usize]);
    }
}

fn list_dir(req: &ListRequest, sink: &impl Fn(ListEvent), latest: &AtomicU64) {
    let iter = match std::fs::read_dir(&req.path) {
        Ok(it) => it,
        Err(e) => {
            sink(ListEvent::Error { id: req.id, message: describe_io_error(&e, &req.path) });
            return;
        }
    };
    let mut batch = Vec::with_capacity(256);
    let mut last_flush = Instant::now();
    for (n, item) in iter.enumerate() {
        if n % 512 == 511 && latest.load(Ordering::Relaxed) != req.id {
            return; // the pane navigated elsewhere
        }
        let Ok(item) = item else { continue };
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        // DirEntry::metadata uses the data returned by FindNextFileW: no extra syscall.
        let entry = match item.metadata() {
            Ok(md) => Entry::from_metadata(path, name, &md),
            Err(_) => match Entry::from_path(&path) {
                Ok(e) => e,
                Err(_) => continue,
            },
        };
        batch.push(entry);
        if batch.len() >= 2000 && last_flush.elapsed() > Duration::from_millis(120) {
            sink(ListEvent::Batch { id: req.id, entries: std::mem::take(&mut batch), done: false });
            last_flush = Instant::now();
        }
    }
    sink(ListEvent::Batch { id: req.id, entries: batch, done: true });
}

/// Turns an I/O error into a sentence a person can act on.
pub fn describe_io_error(e: &std::io::Error, path: &std::path::Path) -> String {
    let name = display_name(path);
    match e.raw_os_error() {
        Some(2) | Some(3) => format!("\"{name}\" no longer exists or the path is wrong."),
        Some(5) => format!("Access denied — you don't have permission to open \"{name}\"."),
        Some(21) => "The device is not ready. Insert a disc or reconnect the drive.".into(),
        Some(32) | Some(33) => format!("\"{name}\" is in use by another program."),
        Some(53) | Some(67) => "The network path was not found. Check that the server is reachable.".into(),
        Some(112) => "There is not enough space on the disk.".into(),
        Some(206) => "The path is too long for this operation.".into(),
        Some(267) => format!("\"{name}\" is not a folder."),
        Some(1920) => format!("\"{name}\" can't be accessed by the system."),
        _ => format!("Couldn't open \"{name}\": {e}"),
    }
}

/// The same for something that couldn't be made: there, "not found" is about
/// the folder, not about the new item.
pub fn describe_create_error(e: &std::io::Error, path: &std::path::Path) -> String {
    let name = display_name(path);
    let folder = path.parent().map(display_name).unwrap_or_default();
    match e.raw_os_error() {
        Some(2) | Some(3) => format!("\"{name}\" couldn't be made: the folder \"{folder}\" can't be found."),
        Some(5) => format!("\"{name}\" couldn't be made: you don't have permission to change \"{folder}\"."),
        Some(80) | Some(183) => format!("\"{name}\" already exists in \"{folder}\"."),
        Some(112) | Some(206) => describe_io_error(e, path),
        _ => format!("\"{name}\" couldn't be made: {e}"),
    }
}

/// Short error text for job failure lists.
pub fn short_error(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) | Some(3) => "not found".into(),
        Some(5) => "access denied".into(),
        Some(32) | Some(33) => "in use by another program".into(),
        Some(80) | Some(183) => "already exists".into(),
        Some(112) => "disk full".into(),
        Some(206) => "path too long".into(),
        Some(1235) => "cancelled".into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn lists_a_folder_and_reports_errors() {
        let dir = std::env::temp_dir().join(format!("cairn-list-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for i in 0..50 {
            std::fs::write(dir.join(format!("f{i}.txt")), b"hello").unwrap();
        }
        let got: Arc<Mutex<Vec<ListEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_got = got.clone();
        let loader = DirLoader::new(move |ev| sink_got.lock().unwrap().push(ev));
        loader.request(4, dir.clone()); // pane 0
        loader.request(5, dir.join("does-not-exist")); // pane 1
        let start = Instant::now();
        loop {
            {
                let ev = got.lock().unwrap();
                let a = ev.iter().any(|e| matches!(e, ListEvent::Error { id: 5, .. }));
                let b = ev.iter().any(|e| matches!(e, ListEvent::Batch { id: 4, done: true, .. }));
                if (a && b) || start.elapsed() > Duration::from_secs(5) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let events = got.lock().unwrap();
        let total: usize = events.iter().map(|e| match e { ListEvent::Batch { id: 4, entries, .. } => entries.len(), _ => 0 }).sum();
        assert_eq!(total, 51, "different panes never cancel each other");
        assert!(events.iter().any(|e| matches!(e, ListEvent::Error { id: 5, .. })));
        drop(events);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
