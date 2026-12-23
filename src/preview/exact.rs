//! "Exact layout": asks the installed office suite to make a PDF copy of a
//! document in Cairn's temporary folder. The document itself is opened
//! read-only with macros disabled and is never changed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const TIMEOUT: Duration = Duration::from_secs(90);

fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("cairn-exact")
}

/// Same file, same size, same date → same copy.
fn cache_path(path: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(path).ok()?;
    let stamp = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
    let key = format!("{}|{}|{stamp}", path.display(), m.len());
    Some(cache_dir().join(format!("{:016x}.pdf", xxhash_rust::xxh3::xxh3_64(key.as_bytes()))))
}

/// Deletes copies older than a week.
pub fn clean_cache() {
    let Ok(rd) = std::fs::read_dir(cache_dir()) else { return };
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(7 * 86_400));
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The exact copy as a PDF file, made now if needed.
pub fn convert(path: &Path, ext: &str) -> Result<PathBuf, String> {
    let target = cache_path(path).ok_or("The file can't be read.")?;
    if target.is_file() {
        return Ok(target);
    }
    std::fs::create_dir_all(cache_dir()).map_err(|e| e.to_string())?;
    let result = if crate::platform::office::available(ext) { crate::platform::office::to_pdf(path, ext, &target, TIMEOUT) } else { libre_office(path, &target) };
    match result {
        Ok(()) if target.is_file() => Ok(target),
        Ok(()) => Err("The office suite didn't produce a copy.".into()),
        Err(e) => Err(e),
    }
}

/// True when something on this computer can make exact copies of `ext`.
pub fn available(ext: &str) -> bool {
    super::paged::convertible(ext) && (crate::platform::office::available(ext) || soffice().is_some())
}

fn soffice() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["soffice.com", "soffice.exe"] } else { &["soffice", "libreoffice"] };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend([r"C:\Program Files\LibreOffice\program", "/Applications/LibreOffice.app/Contents/MacOS", "/usr/lib/libreoffice/program"].iter().map(PathBuf::from));
    dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

fn libre_office(path: &Path, target: &Path) -> Result<(), String> {
    let exe = soffice().ok_or("No office suite was found on this computer.")?;
    let out = cache_dir().join(format!("lo-{}", std::process::id()));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.args(["--headless", "--norestore", "--convert-to", "pdf", "--outdir"]).arg(&out).arg(path);
    let r = run(&mut cmd, TIMEOUT).and_then(|()| {
        let made = out.join(path.file_stem().unwrap_or_default()).with_extension("pdf");
        std::fs::rename(&made, target).map_err(|_| "LibreOffice couldn't convert this file.".to_string())
    });
    let _ = std::fs::remove_dir_all(&out);
    r
}

/// Runs a helper without a window and stops it if it takes too long.
pub fn run(cmd: &mut Command, timeout: Duration) -> Result<(), String> {
    if crate::dry::held("converter") {
        return Err("held".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut msg = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut msg);
                }
                let line = msg.lines().find(|l| !l.trim().is_empty()).unwrap_or("The office suite couldn't open this file.").trim().to_string();
                return Err(line.chars().take(200).collect());
            }
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The office suite took too long.".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Starts the installed office suite, so it only runs when asked for:
    /// `cargo test --lib -- --ignored exact`
    #[test]
    #[ignore]
    fn office_makes_exact_copies() {
        for (name, ext, pages) in [("report.docx", "docx", 2), ("budget.xlsx", "xlsx", 1), ("pitch.pptx", "pptx", 3)] {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name);
            let before = std::fs::read(&p).unwrap();
            let pdf = convert(&p, ext).unwrap_or_else(|e| panic!("{name}: {e}"));
            let d = crate::preview::paged::PagedDoc::open(&pdf, "pdf").unwrap();
            assert!(d.len() >= pages && d.render(0, 300).is_some(), "{name}: {} pages", d.len());
            assert!(std::fs::read(&p).unwrap() == before, "{name} is unchanged");
        }
    }
}
