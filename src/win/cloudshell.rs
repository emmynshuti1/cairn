//! Azure Cloud Shell in a Cairn terminal tab. Uses the same public service
//! as shell.azure.com: the Azure CLI (`az`) supplies a sign-in token, the
//! service starts a container, and text travels over a secure web socket.
//! The token is kept in memory only and never written anywhere.

use std::ffi::c_void;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

use crate::fs::paths::wide_str;

const ARM: &str = "https://management.azure.com";
const CONSOLE_API: &str = "2023-02-01-preview";

/// Finds `"key": "value"` in JSON and decodes the value. The responses used
/// here are flat enough that a full parser isn't needed.
fn json_str(json: &str, key: &str) -> Option<String> {
    let k = format!("\"{key}\"");
    let mut at = 0;
    while let Some(i) = json[at..].find(&k) {
        let after = json[at + i + k.len()..].trim_start();
        at += i + k.len();
        let Some(v) = after.strip_prefix(':').map(str::trim_start).and_then(|v| v.strip_prefix('"')) else { continue };
        let mut out = String::new();
        let mut chars = v.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        out.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
    }
    None
}

struct Handle(*mut c_void);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn handle(h: *mut c_void, what: &str) -> Result<Handle, String> {
    if h.is_null() { Err(format!("{what}: {}", windows::core::Error::from_thread().message())) } else { Ok(Handle(h)) }
}

struct Url {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url, String> {
    let (scheme, rest) = url.split_once("://").ok_or("bad address")?;
    let (authority, path) = rest.split_once('/').map(|(a, p)| (a, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let secure = matches!(scheme, "https" | "wss");
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| "bad port")?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    Ok(Url { secure, host: host.into(), port, path })
}

/// An open request with its parents (they must outlive it).
struct Request {
    request: Handle,
    connect: Handle,
    session: Handle,
}

fn open_request(method: &str, url: &str) -> Result<Request, String> {
    let u = parse_url(url)?;
    let (agent, host, verb, path) = (wide_str("Cairn"), wide_str(&u.host), wide_str(method), wide_str(&u.path));
    unsafe {
        let session = handle(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0), "Network")?;
        let connect = handle(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), u.port, 0), "Network")?;
        let flags = if u.secure { WINHTTP_FLAG_SECURE } else { Default::default() };
        let request = handle(WinHttpOpenRequest(connect.0, PCWSTR(verb.as_ptr()), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags), "Network")?;
        Ok(Request { request, connect, session })
    }
}

fn send(r: &Request, headers: &str, body: &str) -> Result<u32, String> {
    let h: Vec<u16> = headers.encode_utf16().collect();
    unsafe {
        let data = if body.is_empty() { None } else { Some(body.as_ptr() as *const c_void) };
        WinHttpSendRequest(r.request.0, if h.is_empty() { None } else { Some(&h) }, data, body.len() as u32, body.len() as u32, 0).map_err(|e| format!("Couldn't reach Azure: {}", e.message()))?;
        WinHttpReceiveResponse(r.request.0, std::ptr::null_mut()).map_err(|e| e.message().to_string())?;
        let mut status = 0u32;
        let mut len = 4u32;
        WinHttpQueryHeaders(r.request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut status as *mut u32 as *mut c_void), &mut len, std::ptr::null_mut()).map_err(|e| e.message().to_string())?;
        Ok(status)
    }
}

fn read_body(r: &Request) -> String {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut n = 0u32;
        if unsafe { WinHttpReadData(r.request.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n) }.is_err() || n == 0 || out.len() > 4 * 1024 * 1024 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn call(method: &str, url: &str, token: &str, body: &str) -> Result<(u32, String), String> {
    let r = open_request(method, url)?;
    let headers = format!("Authorization: Bearer {token}\r\nAccept: application/json\r\nContent-Type: application/json\r\nReferer: https://portal.azure.com/");
    let status = send(&r, &headers, body)?;
    Ok((status, read_body(&r)))
}

/// The web socket with the handles that must stay open while it is used.
struct Socket {
    ws: Handle,
    _connect: Handle,
    _session: Handle,
}

fn open_socket(url: &str) -> Result<Socket, String> {
    let r = open_request("GET", &url.replacen("wss://", "https://", 1).replacen("ws://", "http://", 1))?;
    unsafe {
        WinHttpSetOption(Some(r.request.0), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None).map_err(|e| e.message().to_string())?;
        let status = send(&r, "", "")?;
        if status != 101 {
            return Err(format!("The Cloud Shell connection was refused (status {status})."));
        }
        let ws = handle(WinHttpWebSocketCompleteUpgrade(r.request.0, None), "Web socket")?;
        Ok(Socket { ws, _connect: r.connect, _session: r.session })
    }
}

fn token() -> Result<String, String> {
    let az = super::shells::azure_cli().ok_or("The Azure CLI isn't installed.")?;
    let out = hidden(Command::new(az).args(["account", "get-access-token", "--resource", "https://management.core.windows.net/", "--output", "json"])).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("signed-out".into());
    }
    json_str(&String::from_utf8_lossy(&out.stdout), "accessToken").ok_or_else(|| "signed-out".into())
}

fn hidden(c: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    c.creation_flags(0x0800_0000).stdin(std::process::Stdio::null()) // CREATE_NO_WINDOW
}

struct Shared {
    socket: Mutex<Option<Arc<Socket>>>,
    /// For size changes: (service address, terminal id, token).
    terminal: Mutex<Option<(String, String, String)>>,
    size: Mutex<(u16, u16)>,
    closed: AtomicBool,
    enter: (Mutex<bool>, Condvar),
}

pub struct CloudShell {
    shared: Arc<Shared>,
}

impl CloudShell {
    /// Connects in the background; progress and errors are shown in the tab.
    pub fn connect(cols: u16, rows: u16, on_output: impl Fn(Vec<u8>) + Send + 'static, on_exit: impl FnOnce() + Send + 'static) -> CloudShell {
        Self::connect_to(ARM.into(), token, cols, rows, on_output, on_exit)
    }

    fn connect_to(
        arm: String,
        token: impl Fn() -> Result<String, String> + Send + 'static,
        cols: u16,
        rows: u16,
        on_output: impl Fn(Vec<u8>) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> CloudShell {
        let shared = Arc::new(Shared {
            socket: Mutex::new(None),
            terminal: Mutex::new(None),
            size: Mutex::new((cols, rows)),
            closed: AtomicBool::new(false),
            enter: (Mutex::new(false), Condvar::new()),
        });
        let s = shared.clone();
        std::thread::spawn(move || {
            if let Err(e) = run(&s, &arm, &token, &on_output) {
                if !s.closed.load(Ordering::SeqCst) {
                    on_output(format!("\r\n\x1b[31m{}\x1b[0m\r\n", e.replace('\n', "\r\n")).into_bytes());
                }
            }
            on_exit();
        });
        CloudShell { shared }
    }

    pub fn write(&self, data: &[u8]) -> Result<(), String> {
        let socket = self.shared.socket.lock().unwrap().clone();
        match socket {
            Some(s) => {
                let r = unsafe { WinHttpWebSocketSend(s.ws.0, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, Some(data)) };
                if r == 0 { Ok(()) } else { Err("The Cloud Shell connection was lost.".into()) }
            }
            None => {
                // Still connecting: Enter answers the sign-in question.
                if data.contains(&b'\r') {
                    *self.shared.enter.0.lock().unwrap() = true;
                    self.shared.enter.1.notify_all();
                }
                Ok(())
            }
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        *self.shared.size.lock().unwrap() = (cols, rows);
        if let Some((uri, id, token)) = self.shared.terminal.lock().unwrap().clone() {
            std::thread::spawn(move || {
                let _ = call("POST", &format!("{uri}/terminals/{id}/size?cols={cols}&rows={rows}&version=2019-01-01"), &token, "{}");
            });
        }
    }
}

impl Drop for CloudShell {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        *self.shared.enter.0.lock().unwrap() = true;
        self.shared.enter.1.notify_all();
        if let Some(s) = self.shared.socket.lock().unwrap().take() {
            // Off the UI thread: tells the service we're leaving, which also
            // ends the reader's blocking receive.
            std::thread::spawn(move || unsafe {
                WinHttpWebSocketShutdown(s.ws.0, 1000, None, 0);
            });
        }
    }
}

fn run(s: &Arc<Shared>, arm: &str, token: &dyn Fn() -> Result<String, String>, out: &dyn Fn(Vec<u8>)) -> Result<(), String> {
    let say = |t: &str| out(t.as_bytes().to_vec());
    let closed = || s.closed.load(Ordering::SeqCst);
    say("Connecting to Azure Cloud Shell…\r\n");
    let tok = match token() {
        Ok(t) => t,
        Err(e) if e == "signed-out" => {
            say("\r\nYou aren't signed in to Azure.\r\nPress \x1b[1mEnter\x1b[0m to sign in with your browser.\r\n");
            let mut go = s.enter.0.lock().unwrap();
            while !*go {
                go = s.enter.1.wait(go).unwrap();
            }
            drop(go);
            if closed() {
                return Ok(());
            }
            say("Waiting for the sign-in to finish…\r\n");
            if let Some(az) = super::shells::azure_cli() {
                let _ = hidden(Command::new(az).args(["login", "--output", "none"])).status();
            }
            token().map_err(|_| "The sign-in didn't complete.".to_string())?
        }
        Err(e) => return Err(e),
    };
    if closed() {
        return Ok(());
    }
    let (status, settings) = call("GET", &format!("{arm}/providers/Microsoft.Portal/userSettings/cloudconsole?api-version={CONSOLE_API}"), &tok, "")?;
    if status == 404 {
        return Err("Cloud Shell hasn't been set up for this account yet.\nOpen https://shell.azure.com once in your browser to set it up, then start this tab again.".into());
    }
    if status >= 400 {
        return Err(format!("Azure refused the request (status {status}). {}", json_str(&settings, "message").unwrap_or_default()));
    }
    let shell = if json_str(&settings, "preferredShellType").is_some_and(|t| t.eq_ignore_ascii_case("pwsh")) { "pwsh" } else { "bash" };
    say("Requesting a Cloud Shell…\r\n");
    let (status, console) = call("PUT", &format!("{arm}/providers/Microsoft.Portal/consoles/default?api-version={CONSOLE_API}"), &tok, r#"{"properties":{"osType":"linux"}}"#)?;
    let uri = json_str(&console, "uri").ok_or_else(|| format!("Azure couldn't start a Cloud Shell (status {status}). {}", json_str(&console, "message").unwrap_or_default()))?;
    let uri = uri.trim_end_matches('/').to_string();
    say("Starting the terminal…\r\n");
    let (cols, rows) = *s.size.lock().unwrap();
    let (status, term) = call("POST", &format!("{uri}/terminals?cols={cols}&rows={rows}&version=2019-01-01&shell={shell}"), &tok, "{}")?;
    let id = json_str(&term, "id").ok_or_else(|| format!("The Cloud Shell terminal couldn't be opened (status {status})."))?;
    // Relay-hosted shells build their socket address from the service address.
    let socket_uri = if uri.contains("servicebus") {
        let u = parse_url(&uri)?;
        format!("wss://{}/$hc{}/terminals/{id}", u.host, u.path.trim_end_matches('/'))
    } else {
        json_str(&term, "socketUri").ok_or("The Cloud Shell terminal has no address.")?
    };
    let socket = Arc::new(open_socket(&socket_uri)?);
    if closed() {
        return Ok(());
    }
    *s.terminal.lock().unwrap() = Some((uri, id, tok));
    *s.socket.lock().unwrap() = Some(socket.clone());
    out(b"\x1b[2J\x1b[H".to_vec());
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        let mut n = 0u32;
        let mut kind = WINHTTP_WEB_SOCKET_BUFFER_TYPE::default();
        let r = unsafe { WinHttpWebSocketReceive(socket.ws.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut n, &mut kind) };
        if r != 0 || kind == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE {
            break;
        }
        out(buf[..n as usize].to_vec());
    }
    *s.socket.lock().unwrap() = None;
    *s.terminal.lock().unwrap() = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    #[test]
    fn reads_json_values() {
        let j = r#"{"error":{"code":"x"},"properties":{"uri" : "https:\/\/a.b\/c","n":1}}"#;
        assert_eq!(json_str(j, "uri").as_deref(), Some("https://a.b/c"));
        assert_eq!(json_str(j, "n"), None);
    }

    fn sha1(data: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
        let mut m = data.to_vec();
        m.push(0x80);
        while m.len() % 64 != 56 {
            m.push(0);
        }
        m.extend(((data.len() as u64) * 8).to_be_bytes());
        for chunk in m.chunks(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let [mut a, mut b, mut c, mut d, mut e] = h;
            for (i, wi) in w.iter().enumerate() {
                let (f, k) = match i / 20 {
                    0 => ((b & c) | (!b & d), 0x5A827999),
                    1 => (b ^ c ^ d, 0x6ED9EBA1),
                    2 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                    _ => (b ^ c ^ d, 0xCA62C1D6u32),
                };
                let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
                (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
            }
            for (x, v) in h.iter_mut().zip([a, b, c, d, e]) {
                *x = x.wrapping_add(v);
            }
        }
        let mut out = [0u8; 20];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }

    fn base64(d: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        d.chunks(3)
            .map(|c| {
                let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
                (0..4).map(|i| if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' }).collect::<String>()
            })
            .collect()
    }

    fn read_request(s: &mut TcpStream) -> String {
        let mut data = Vec::new();
        let mut b = [0u8; 1];
        while !data.ends_with(b"\r\n\r\n") {
            if s.read(&mut b).unwrap_or(0) == 0 {
                break;
            }
            data.push(b[0]);
        }
        let head = String::from_utf8_lossy(&data).into_owned();
        let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
        let mut body = vec![0u8; len];
        let _ = s.read_exact(&mut body);
        head
    }

    /// The whole conversation against a stand-in for the Azure service on
    /// this computer: settings, console, terminal, web socket, echo, resize.
    #[test]
    fn talks_to_a_cloud_shell() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let Ok(mut s) = s else { return };
                let log = log.clone();
                std::thread::spawn(move || {
                    let head = read_request(&mut s);
                    let line = head.lines().next().unwrap_or("").to_string();
                    log.lock().unwrap().push(line.clone());
                    if line.contains("/socket") {
                        let key = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim().to_string())).unwrap();
                        let accept = base64(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
                        write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").unwrap();
                        let hello = b"cloud$ ";
                        s.write_all(&[0x81, hello.len() as u8]).unwrap();
                        s.write_all(hello).unwrap();
                        // Echo one (masked) client frame back.
                        let mut h = [0u8; 6];
                        s.read_exact(&mut h).unwrap();
                        let mut p = vec![0u8; (h[1] & 0x7F) as usize];
                        s.read_exact(&mut p).unwrap();
                        for (i, b) in p.iter_mut().enumerate() {
                            *b ^= h[2 + i % 4];
                        }
                        s.write_all(&[0x81, p.len() as u8]).unwrap();
                        s.write_all(&p).unwrap();
                        // Keep the connection open until the client leaves.
                        let mut rest = Vec::new();
                        let _ = s.read_to_end(&mut rest);
                        return;
                    }
                    assert!(head.contains("Bearer test-token"), "{head}");
                    let body = if line.contains("userSettings") {
                        r#"{"properties":{"preferredShellType":"bash"}}"#.to_string()
                    } else if line.contains("consoles/default") {
                        format!(r#"{{"properties":{{"uri":"http://127.0.0.1:{port}/cs"}}}}"#)
                    } else {
                        format!(r#"{{"id":"t1","socketUri":"ws://127.0.0.1:{port}/socket"}}"#)
                    };
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                });
            }
        });
        let out = Arc::new(Mutex::new(String::new()));
        let sink = out.clone();
        let cs = CloudShell::connect_to(format!("http://127.0.0.1:{port}"), || Ok("test-token".into()), 90, 20, move |b| sink.lock().unwrap().push_str(&String::from_utf8_lossy(&b)), || {});
        let wait = |needle: &str| {
            let t = Instant::now();
            while !out.lock().unwrap().contains(needle) {
                assert!(t.elapsed() < Duration::from_secs(15), "waiting for {needle:?}: {:?}", out.lock().unwrap());
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait("cloud$ ");
        cs.write(b"ls -la\r").unwrap();
        wait("ls -la");
        cs.resize(100, 30);
        let t = Instant::now();
        while !seen.lock().unwrap().iter().any(|l| l.contains("/cs/terminals/t1/size?cols=100&rows=30")) {
            assert!(t.elapsed() < Duration::from_secs(10), "{:?}", seen.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(seen.lock().unwrap().iter().any(|l| l.contains("terminals?cols=90&rows=20&version=2019-01-01&shell=bash")));
    }
}
