//! Whole-drive filename index from the NTFS master file table, read through
//! the USN journal API (FSCTL_ENUM_USN_DATA). This lists every file on a
//! volume in seconds instead of walking folders, but Windows only allows it
//! for administrators, so Cairn runs it in a separate elevated helper
//! (`cairn --mft-index C:`) that the user starts and approves (UAC). The
//! result goes into the normal filename index; nothing stays elevated.
//!
//! The MFT doesn't hold sizes or modified times in a form this API returns,
//! so indexed files show their size and date when they are opened or
//! previewed; search by name, type and path works immediately.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering;

/// One record from the MFT enumeration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftRecord {
    pub frn: u64,
    pub parent: u64,
    pub name: String,
    pub attrs: u32,
}

const FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
/// MFT record number of a volume's root directory.
const ROOT_INDEX: u64 = 5;

/// Parses the USN_RECORD_V2 entries in one FSCTL_ENUM_USN_DATA output buffer
/// (after its leading 8-byte "next start" value).
pub fn parse_records(buf: &[u8], out: &mut Vec<MftRecord>) {
    let mut off = 0usize;
    while off + 60 <= buf.len() {
        let rd = |o: usize, n: usize| &buf[off + o..off + o + n];
        let len = u32::from_le_bytes(rd(0, 4).try_into().unwrap()) as usize;
        if len < 60 || off + len > buf.len() {
            break;
        }
        let major = u16::from_le_bytes(rd(4, 2).try_into().unwrap());
        if major == 2 {
            let frn = u64::from_le_bytes(rd(8, 8).try_into().unwrap());
            let parent = u64::from_le_bytes(rd(16, 8).try_into().unwrap());
            let attrs = u32::from_le_bytes(rd(52, 4).try_into().unwrap());
            let name_len = u16::from_le_bytes(rd(56, 2).try_into().unwrap()) as usize;
            let name_off = u16::from_le_bytes(rd(58, 2).try_into().unwrap()) as usize;
            if name_off + name_len <= len {
                let units: Vec<u16> = rd(name_off, name_len).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                out.push(MftRecord { frn: frn & FRN_MASK, parent: parent & FRN_MASK, name: String::from_utf16_lossy(&units), attrs });
            }
        }
        off += len;
    }
}

/// Full paths for all records under `root` (e.g. `C:\`). Records whose
/// parents can't be resolved (system metadata, orphans) are left out.
pub fn resolve<'a>(records: &'a [MftRecord], root: &Path) -> Vec<(PathBuf, &'a MftRecord)> {
    let by_frn: HashMap<u64, usize> = records.iter().enumerate().map(|(i, r)| (r.frn, i)).collect();
    let mut cache: HashMap<u64, Option<PathBuf>> = HashMap::new();
    cache.insert(ROOT_INDEX, Some(root.to_path_buf()));
    fn dir_path(frn: u64, records: &[MftRecord], by_frn: &HashMap<u64, usize>, cache: &mut HashMap<u64, Option<PathBuf>>) -> Option<PathBuf> {
        // Iterative walk up to a known ancestor, then fill the cache down.
        let mut chain = Vec::new();
        let mut cur = frn;
        let known = loop {
            if let Some(p) = cache.get(&cur) {
                break p.clone();
            }
            if chain.len() > 4096 || chain.contains(&cur) {
                break None; // cycle or absurd depth
            }
            let Some(&i) = by_frn.get(&cur) else { break None };
            chain.push(cur);
            cur = records[i].parent;
        };
        let mut path = known;
        for &f in chain.iter().rev() {
            path = path.map(|p| p.join(&records[by_frn[&f]].name));
            cache.insert(f, path.clone());
        }
        path
    }
    let mut out = Vec::with_capacity(records.len());
    for r in records {
        if r.frn == ROOT_INDEX || r.name.starts_with('$') && r.parent == ROOT_INDEX {
            continue; // the root itself and NTFS metadata files
        }
        if let Some(parent) = dir_path(r.parent, records, &by_frn, &mut cache) {
            out.push((parent.join(&r.name), r));
        }
    }
    out
}

/// NTFS drives can only be read this way on Windows.
#[cfg(not(windows))]
pub fn enumerate(_volume: &str, _cancel: &AtomicBool, _progress: &dyn Fn(u64)) -> Result<Vec<MftRecord>, String> {
    Err("Indexing a whole drive is only available on Windows. Add folders to the index instead.".into())
}

/// Reads every MFT record of `volume` ("C:"). Needs administrator rights.
#[cfg(windows)]
pub fn enumerate(volume: &str, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> Result<Vec<MftRecord>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ};
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows::Win32::System::Ioctl::{FSCTL_ENUM_USN_DATA, MFT_ENUM_DATA_V0};
    use windows::Win32::System::IO::DeviceIoControl;

    let letter = volume.trim_end_matches(['\\', ':']).chars().next().ok_or("No drive letter")?;
    if !letter.is_ascii_alphabetic() {
        return Err(format!("\"{volume}\" is not a drive letter"));
    }
    let device = crate::fs::paths::wide_str(&format!(r"\\.\{letter}:"));
    let h = unsafe { CreateFileW(PCWSTR(device.as_ptr()), GENERIC_READ.0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) }.map_err(|e| {
        if e.code().0 as u32 == 0x8007_0005 {
            "Reading the whole drive needs administrator rights.".to_string()
        } else {
            format!("Couldn't open drive {letter}: {}", e.message())
        }
    })?;
    let mut med = MFT_ENUM_DATA_V0 { StartFileReferenceNumber: 0, LowUsn: 0, HighUsn: i64::MAX };
    let mut buf = vec![0u8; 1 << 20];
    let mut out = Vec::new();
    let result = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err("Cancelled".to_string());
        }
        let mut got = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                h,
                FSCTL_ENUM_USN_DATA,
                Some(&med as *const _ as *const _),
                std::mem::size_of::<MFT_ENUM_DATA_V0>() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut got),
                None,
            )
        };
        if let Err(e) = ok {
            // ERROR_HANDLE_EOF: done.
            if e.code().0 as u32 == 0x8007_0026 {
                break Ok(());
            }
            break Err(if e.code().0 as u32 == 0x8007_0001 { format!("Drive {letter}: is not NTFS, so it can't be read this way.") } else { e.message().to_string() });
        }
        if got <= 8 {
            break Ok(());
        }
        med.StartFileReferenceNumber = u64::from_le_bytes(buf[..8].try_into().unwrap());
        parse_records(&buf[8..got as usize], &mut out);
        progress(out.len() as u64);
    };
    unsafe {
        let _ = CloseHandle(h);
    }
    result.map(|_| out)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn record(frn: u64, parent: u64, name: &str, attrs: u32) -> Vec<u8> {
        let name16: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let len = (60 + name16.len()).div_ceil(8) * 8;
        let mut b = vec![0u8; len];
        b[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        b[4..6].copy_from_slice(&2u16.to_le_bytes());
        // sequence numbers live in the high 16 bits and must be masked off
        b[8..16].copy_from_slice(&(frn | 0x0003_0000_0000_0000).to_le_bytes());
        b[16..24].copy_from_slice(&(parent | 0x0001_0000_0000_0000).to_le_bytes());
        b[52..56].copy_from_slice(&attrs.to_le_bytes());
        b[56..58].copy_from_slice(&(name16.len() as u16).to_le_bytes());
        b[58..60].copy_from_slice(&60u16.to_le_bytes());
        b[60..60 + name16.len()].copy_from_slice(&name16);
        b
    }

    #[test]
    fn parses_and_resolves() {
        let mut buf = Vec::new();
        buf.extend(record(5, 5, ".", 0x10));
        buf.extend(record(40, 5, "Users", 0x10));
        buf.extend(record(41, 40, "Ana", 0x10));
        buf.extend(record(42, 41, "notes – café.txt", 0x20));
        buf.extend(record(9, 5, "$Secure", 0x6));
        buf.extend(record(77, 999, "orphan.txt", 0x20));
        let mut recs = Vec::new();
        parse_records(&buf, &mut recs);
        assert_eq!(recs.len(), 6);
        assert_eq!(recs[3].frn, 42);
        assert_eq!(recs[3].parent, 41);
        let paths: Vec<PathBuf> = resolve(&recs, Path::new(r"C:\")).into_iter().map(|(p, _)| p).collect();
        assert_eq!(paths, vec![PathBuf::from(r"C:\Users"), PathBuf::from(r"C:\Users\Ana"), PathBuf::from(r"C:\Users\Ana\notes – café.txt")]);
    }

    #[test]
    fn truncated_buffers_are_safe() {
        let r = record(42, 5, "a.txt", 0x20);
        let mut recs = Vec::new();
        parse_records(&r[..r.len() - 3], &mut recs);
        parse_records(&r[..20], &mut recs);
        assert!(recs.is_empty());
    }

    /// Without administrator rights the drive can't be opened; the error
    /// says why. (Cancelled up front, so even an elevated test run never
    /// reads the drive.)
    #[test]
    fn explains_missing_rights() {
        let cancel = AtomicBool::new(true);
        let e = enumerate("C:", &cancel, &|_| {}).unwrap_err();
        assert!(e.contains("administrator") || e == "Cancelled", "{e}");
    }
}
