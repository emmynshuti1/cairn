//! A shell running in a Unix pseudo terminal.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::shell::split_command_line;

pub struct Pty {
    master: libc::c_int,
    pid: libc::pid_t,
    pub exited: Arc<AtomicBool>,
}

fn last_error(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

impl Pty {
    /// Starts `command_line` in `cwd` with a `cols`×`rows` terminal. Output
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
            return Err("Held back while Cairn checks itself.".into());
        }
        // Everything is prepared before forking: the child may only call
        // async-signal-safe functions.
        let args: Vec<CString> = split_command_line(command_line).into_iter().filter_map(|a| CString::new(a).ok()).collect();
        let Some(program) = args.first().cloned() else { return Err("No command was given.".into()) };
        let exe = if program.as_bytes().contains(&b'/') {
            program.clone()
        } else {
            let p = super::shell::which(&program.to_string_lossy()).ok_or_else(|| format!("{} isn't installed.", program.to_string_lossy()))?;
            CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?
        };
        let mut argv: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        let mut vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().filter(|(k, _)| k != "TERM" && k != "COLORTERM").collect();
        vars.push(("TERM".into(), "xterm-256color".into()));
        vars.push(("COLORTERM".into(), "truecolor".into()));
        let env: Vec<CString> = vars.iter().filter_map(|(k, v)| CString::new([k.as_bytes(), b"=", v.as_bytes()].concat()).ok()).collect();
        let mut envp: Vec<*const libc::c_char> = env.iter().map(|e| e.as_ptr()).collect();
        envp.push(std::ptr::null());
        let dir = CString::new(cwd.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut size = libc::winsize { ws_row: rows.max(3), ws_col: cols.max(10), ws_xpixel: 0, ws_ypixel: 0 };
        let mut master: libc::c_int = -1;
        let pid = unsafe { libc::forkpty(&mut master, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) };
        if pid < 0 {
            return Err(last_error("Couldn't create a terminal"));
        }
        if pid == 0 {
            unsafe {
                libc::chdir(dir.as_ptr());
                libc::signal(libc::SIGCHLD, libc::SIG_DFL);
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                libc::execve(exe.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
            }
        }
        unsafe { libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC) };
        // The reader owns its own copy of the descriptor.
        let reader = unsafe { libc::dup(master) };
        unsafe { libc::fcntl(reader, libc::F_SETFD, libc::FD_CLOEXEC) };
        let exited = Arc::new(AtomicBool::new(false));
        let flag = exited.clone();
        std::thread::Builder::new()
            .name("cairn-terminal".into())
            .spawn(move || {
                let mut buf = vec![0u8; 16 * 1024];
                loop {
                    let n = unsafe { libc::read(reader, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                    if n > 0 {
                        on_output(buf[..n as usize].to_vec());
                    } else if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    } else {
                        break; // the shell and everything it started have ended
                    }
                }
                unsafe { libc::close(reader) };
                let mut status = 0;
                unsafe { libc::waitpid(pid, &mut status, 0) };
                flag.store(true, Ordering::SeqCst);
                on_exit();
            })
            .map_err(|e| e.to_string())?;
        Ok(Pty { master, pid, exited })
    }

    pub fn write(&self, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() {
            let n = unsafe { libc::write(self.master, data.as_ptr() as *const libc::c_void, data.len()) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(last_error("Couldn't write to the shell"));
            }
            data = &data[n as usize..];
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let size = libc::winsize { ws_row: rows.max(3), ws_col: cols.max(10), ws_xpixel: 0, ws_ypixel: 0 };
        unsafe { libc::ioctl(self.master, libc::TIOCSWINSZ, &size) };
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            if !self.exited.load(Ordering::SeqCst) {
                // The shell leads its own session: hang up everything in it.
                libc::kill(-self.pid, libc::SIGHUP);
                libc::kill(self.pid, libc::SIGHUP);
            }
            libc::close(self.master);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::screen::Screen;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    #[test]
    fn runs_a_shell() {
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        let sink = out.clone();
        let pty = Pty::spawn("/bin/sh", &std::env::temp_dir(), 80, 24, move |b| sink.lock().unwrap().extend(b), || {}).expect("spawn");
        pty.write(b"stty size; echo ready-$((40+2))\r").unwrap();
        let start = Instant::now();
        loop {
            let mut s = Screen::new(80, 24);
            s.feed(&out.lock().unwrap());
            let text: String = (0..s.total_lines()).map(|i| s.line_text(i) + "\n").collect();
            if text.contains("ready-42") {
                assert!(text.contains("24 80"), "{text}");
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{text:?}");
            std::thread::sleep(Duration::from_millis(30));
        }
        pty.write(b"exit\r").unwrap();
        let start = Instant::now();
        while !pty.exited.load(Ordering::SeqCst) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}
