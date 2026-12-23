//! A shell running in a Windows pseudo console (ConPTY).

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, STARTUPINFOEXW,
};

const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

struct Handles {
    hpc: HPCON,
    input: HANDLE,
    process: HANDLE,
}

// The handles are only used behind the Pty's methods; Windows allows them
// to be used from any thread.
unsafe impl Send for Handles {}

/// A running shell in a pseudo console.
pub struct Pty {
    h: Handles,
    pub exited: Arc<AtomicBool>,
}

impl Pty {
    /// Starts `command_line` in `cwd` with a `cols`×`rows` console. Output
    /// bytes are passed to `on_output` from a reader thread; `on_exit` is
    /// called when the shell ends.
    pub fn spawn(
        command_line: &str,
        cwd: &Path,
        cols: u16,
        rows: u16,
        on_output: impl Fn(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> Result<Pty, String> {
        if crate::dry::held("shell") {
            return Err("held".into());
        }
        unsafe {
            let (mut in_read, mut in_write, mut out_read, mut out_write) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
            CreatePipe(&mut in_read, &mut in_write, None, 0).map_err(|e| e.message().to_string())?;
            CreatePipe(&mut out_read, &mut out_write, None, 0).map_err(|e| e.message().to_string())?;
            let size = COORD { X: cols.max(10) as i16, Y: rows.max(3) as i16 };
            let hpc = match CreatePseudoConsole(size, in_read, out_write, 0) {
                Ok(h) => h,
                Err(e) => {
                    for h in [in_read, in_write, out_read, out_write] {
                        let _ = CloseHandle(h);
                    }
                    return Err(format!("Couldn't create a console: {}", e.message()));
                }
            };
            // The console owns these ends now.
            let _ = CloseHandle(in_read);
            let _ = CloseHandle(out_write);

            let mut attr_size = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
            let mut attr_buf = vec![0u8; attr_size];
            let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
            let fail = |msg: String, hpc: HPCON| {
                ClosePseudoConsole(hpc);
                let _ = CloseHandle(in_write);
                let _ = CloseHandle(out_read);
                Err(msg)
            };
            if let Err(e) = InitializeProcThreadAttributeList(Some(attrs), 1, None, &mut attr_size) {
                return fail(e.message().to_string(), hpc);
            }
            if let Err(e) = UpdateProcThreadAttribute(attrs, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, Some(hpc.0 as *const c_void), std::mem::size_of::<HPCON>(), None, None) {
                DeleteProcThreadAttributeList(attrs);
                return fail(e.message().to_string(), hpc);
            }
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            // Empty standard handles: otherwise a parent with redirected
            // output (a test runner, a pipe) would be inherited instead of
            // the pseudo console.
            si.StartupInfo.dwFlags = windows::Win32::System::Threading::STARTF_USESTDHANDLES;
            si.lpAttributeList = attrs;
            let mut cmd: Vec<u16> = command_line.encode_utf16().chain(std::iter::once(0)).collect();
            let cwd_w = crate::fs::paths::wide_str(&cwd.to_string_lossy());
            let mut pi = PROCESS_INFORMATION::default();
            let created = CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                None,
                PCWSTR(cwd_w.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            );
            DeleteProcThreadAttributeList(attrs);
            if let Err(e) = created {
                return fail(format!("Couldn't start \"{command_line}\": {}", e.message()), hpc);
            }
            let _ = CloseHandle(pi.hThread);

            let exited = Arc::new(AtomicBool::new(false));
            let out = SendHandle(out_read);
            std::thread::Builder::new()
                .name("cairn-terminal".into())
                .spawn(move || {
                    let out = out;
                    let mut buf = vec![0u8; 16 * 1024];
                    loop {
                        let mut n = 0u32;
                        if ReadFile(out.0, Some(&mut buf), Some(&mut n), None).is_err() || n == 0 {
                            break;
                        }
                        on_output(buf[..n as usize].to_vec());
                    }
                    let _ = CloseHandle(out.0);
                })
                .map_err(|e| e.to_string())?;
            // The console keeps its output open after the shell ends, so the
            // shell's exit is watched separately.
            let mut dup = HANDLE::default();
            let me = windows::Win32::System::Threading::GetCurrentProcess();
            let _ = windows::Win32::Foundation::DuplicateHandle(me, pi.hProcess, me, &mut dup, 0, false, windows::Win32::Foundation::DUPLICATE_SAME_ACCESS);
            let proc_h = SendHandle(dup);
            let flag = exited.clone();
            std::thread::spawn(move || {
                let proc_h = proc_h;
                windows::Win32::System::Threading::WaitForSingleObject(proc_h.0, windows::Win32::System::Threading::INFINITE);
                let _ = CloseHandle(proc_h.0);
                flag.store(true, Ordering::SeqCst);
                on_exit();
            });
            Ok(Pty { h: Handles { hpc, input: in_write, process: pi.hProcess }, exited })
        }
    }

    /// Sends keystrokes / text to the shell.
    pub fn write(&self, data: &[u8]) -> Result<(), String> {
        let mut written = 0u32;
        unsafe { WriteFile(self.h.input, Some(data), Some(&mut written), None) }.map_err(|e| e.message().to_string())
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = unsafe { ResizePseudoConsole(self.h.hpc, COORD { X: cols.max(10) as i16, Y: rows.max(3) as i16 }) };
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            if !self.exited.load(Ordering::SeqCst) {
                let _ = TerminateProcess(self.h.process, 0);
            }
            // Closing the console ends the output pipe, which stops the reader.
            ClosePseudoConsole(self.h.hpc);
            let _ = CloseHandle(self.h.input);
            let _ = CloseHandle(self.h.process);
        }
    }
}

struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::screen;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Runs a real cmd.exe in a pseudo console and reads its output.
    #[test]
    fn runs_a_shell() {
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        let sink = out.clone();
        let pty = Pty::spawn("cmd.exe /d /q /k echo cairn-pty-ok", &std::env::temp_dir(), 80, 24, move |b| sink.lock().unwrap().extend(b), || {}).expect("spawn");
        let start = Instant::now();
        let mut screen = screen::Screen::new(80, 24);
        loop {
            let bytes = std::mem::take(&mut *out.lock().unwrap());
            screen.feed(&bytes);
            let text: String = (0..screen.total_lines()).map(|i| screen.line_text(i) + "\n").collect();
            if text.contains("cairn-pty-ok") {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(15), "no output: {text:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        pty.write(b"exit\r").unwrap();
        let start = Instant::now();
        while !pty.exited.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(pty);
    }
}
