//! Zero-dependency #![no_std] HTTP/1.1 loopback client for PS5.
//! Talks only to 127.0.0.1:8787 (streambuf proxy) and 127.0.0.1:8788 (ps5-usenet).
//! No DNS / getaddrinfo, no OS resolver, no logging of URLs (which may carry tokens).

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub const STREAMBUF_PORT: u16 = 8787;
pub const USENET_PORT: u16 = 8788;
pub const DEFAULT_CONNS: u8 = 4;
pub const DEFAULT_TIMEOUT_SEC: i64 = 8;
pub const DEFAULT_MAX_BYTES: usize = 262_144;

#[repr(C)]
struct SockAddrIn {
    sin_len: u8,
    sin_family: u8,
    sin_port: u16,
    sin_addr: u32,
    sin_zero: [u8; 8],
}

#[repr(C)]
struct TimeVal {
    tv_sec: i64,
    tv_usec: i64,
}

extern "C" {
    fn socket(domain: c_int, sock_type: c_int, protocol: c_int) -> c_int;
    fn connect(fd: c_int, addr: *const SockAddrIn, addrlen: u32) -> c_int;
    fn send(fd: c_int, buf: *const c_void, len: usize, flags: c_int) -> isize;
    fn recv(fd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize;
    fn setsockopt(fd: c_int, level: c_int, optname: c_int, optval: *const c_void, optlen: u32) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn shutdown(fd: c_int, how: c_int) -> c_int;
    fn usleep(usec: u32) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn poll(fds: *mut PollFd, n: u32, timeout_ms: c_int) -> c_int;
    fn getsockopt(fd: c_int, level: c_int, optname: c_int, optval: *mut c_void, optlen: *mut u32) -> c_int;
    fn pthread_self() -> *mut c_void;
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 1;
const POLLOUT: i16 = 4;
const F_GETFL: c_int = 3;
const F_SETFL: c_int = 4;
const O_NONBLOCK: c_int = 4;
const SO_ERROR: c_int = 0x1007;
/// The services run on this console, so a slower answer means they are stuck.
const DIAL_MS: c_int = 2000;

// The screen waits for one job at a time. Circle ends that job's downloads;
// the background workers go on.
static WAITER: AtomicUsize = AtomicUsize::new(0);
static GIVE_UP: AtomicBool = AtomicBool::new(false);

/// Called by the job the screen waits for, on its own thread.
pub fn waiter_begin() {
    GIVE_UP.store(false, Ordering::SeqCst);
    WAITER.store(unsafe { pthread_self() } as usize, Ordering::SeqCst);
}

pub fn waiter_end() {
    WAITER.store(0, Ordering::SeqCst);
}

/// The user does not want to wait any longer.
pub fn give_up() {
    GIVE_UP.store(true, Ordering::SeqCst);
}

pub fn gave_up() -> bool {
    GIVE_UP.load(Ordering::SeqCst) && WAITER.load(Ordering::SeqCst) == unsafe { pthread_self() } as usize
}

/// Waits until the socket is ready. False when time is up or the user gave up.
unsafe fn ready(fd: c_int, events: i16, timeout_ms: c_int) -> bool {
    let mut left = timeout_ms;
    while left > 0 && !gave_up() {
        let mut p = PollFd { fd, events, revents: 0 };
        let step = left.min(200);
        match poll(&mut p, 1, step) {
            0 => left -= step,
            n if n > 0 => return true,
            _ => {
                usleep(10_000);
                left -= 10;
            }
        }
    }
    false
}

/// A connection to a service on this console. A plain connect() can hang for
/// over a minute when the service is stuck.
unsafe fn dial(port: u16) -> Option<c_int> {
    let fd = socket(AF_INET, SOCK_STREAM, 0);
    if fd < 0 {
        return None;
    }
    let addr = SockAddrIn {
        sin_len: core::mem::size_of::<SockAddrIn>() as u8,
        sin_family: AF_INET as u8,
        sin_port: port.to_be(),
        sin_addr: 0x0100_007f, // 127.0.0.1 in little-endian network order
        sin_zero: [0; 8],
    };
    let flags = fcntl(fd, F_GETFL, 0);
    let quick = flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) >= 0;
    let mut ok = connect(fd, &addr, core::mem::size_of::<SockAddrIn>() as u32) == 0;
    if !ok && quick && ready(fd, POLLOUT, DIAL_MS) {
        let mut err: c_int = -1;
        let mut len = core::mem::size_of::<c_int>() as u32;
        ok = getsockopt(fd, SOL_SOCKET, SO_ERROR, &mut err as *mut c_int as *mut c_void, &mut len) == 0 && err == 0;
    }
    if quick {
        ok &= fcntl(fd, F_SETFL, flags) >= 0;
    }
    if !ok {
        close(fd);
        return None;
    }
    Some(fd)
}

const AF_INET: c_int = 2;
const SOCK_STREAM: c_int = 1;
const MSG_NOSIGNAL: c_int = 0x20000;
const SOL_SOCKET: c_int = 0xFFFF;
const SO_RCVTIMEO: c_int = 0x1006;
const SO_SNDTIMEO: c_int = 0x1005;

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_as_str(&self) -> Option<&str> {
        core::str::from_utf8(&self.body).ok()
    }
}

pub struct HttpRequest<'a> {
    pub method: &'a str,
    pub port: u16,
    pub path: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    pub timeout_sec: i64,
    pub max_bytes: usize,
}

impl<'a> HttpRequest<'a> {
    pub fn get(port: u16, path: &'a str) -> Self {
        Self {
            method: "GET",
            port,
            path,
            headers: &[],
            body: &[],
            timeout_sec: DEFAULT_TIMEOUT_SEC,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }

    pub fn post(port: u16, path: &'a str, body: &'a [u8]) -> Self {
        Self {
            method: "POST",
            port,
            path,
            headers: &[],
            body,
            timeout_sec: DEFAULT_TIMEOUT_SEC,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

pub fn request(req: &HttpRequest<'_>) -> Option<HttpResponse> {
    // Never dial anything but the two local loopback services.
    if req.method.is_empty() || req.method.contains(|c: char| !c.is_ascii_uppercase())
        || req.path.is_empty() || !req.path.starts_with('/')
        || req.path.contains('\r') || req.path.contains('\n')
        || req.path.contains(' ')
    {
        return None;
    }
    let timeout = req.timeout_sec.clamp(1, 60);
    let mut hdrs = Vec::with_capacity(16 + req.headers.len() * 2);
    unsafe {
        let fd = dial(req.port)?;
        let tv = TimeVal { tv_sec: timeout, tv_usec: 0 };
        let _ = setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv as *const TimeVal as *const c_void, core::mem::size_of::<TimeVal>() as u32);
        let _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv as *const TimeVal as *const c_void, core::mem::size_of::<TimeVal>() as u32);

        let mut out = Vec::with_capacity(256 + req.path.len() + req.body.len());
        out.extend_from_slice(req.method.as_bytes());
        out.extend_from_slice(b" ");
        out.extend_from_slice(req.path.as_bytes());
        out.extend_from_slice(b" HTTP/1.1\r\n");
        out.extend_from_slice(format!("Host: 127.0.0.1:{}\r\n", req.port).as_bytes());
        for (k, v) in req.headers {
            if k.is_empty() || k.contains(':') || k.contains('\r') || k.contains('\n')
                || v.contains('\r') || v.contains('\n')
            {
                close(fd);
                return None;
            }
            out.extend_from_slice(k.as_bytes());
            out.extend_from_slice(b": ");
            out.extend_from_slice(v.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        if !req.body.is_empty() || req.method == "POST" {
            out.extend_from_slice(format!("Content-Length: {}\r\n", req.body.len()).as_bytes());
        }
        out.extend_from_slice(b"Connection: close\r\n\r\n");
        out.extend_from_slice(req.body);

        let mut sent = 0;
        while sent < out.len() {
            let n = send(fd, out.as_ptr().add(sent) as *const c_void, out.len() - sent, MSG_NOSIGNAL);
            if n <= 0 {
                close(fd);
                return None;
            }
            sent += n as usize;
        }

        let mut raw = Vec::with_capacity(4096);
        let mut tmp = [0u8; 4096];
        while ready(fd, POLLIN, timeout as c_int * 1000) {
            let n = recv(fd, tmp.as_mut_ptr() as *mut c_void, tmp.len(), 0);
            if n <= 0 {
                break;
            }
            let take = (n as usize).min(req.max_bytes.saturating_sub(raw.len()));
            raw.extend_from_slice(&tmp[..take]);
            if raw.len() >= req.max_bytes {
                break;
            }
        }
        close(fd);
        hdrs.extend_from_slice(&raw);
    }
    parse_response(&hdrs)
}

/// Whether the console treats this app as one with HDR, from the next start on. Answers
/// how it was, `None` when it could not be changed.
pub fn set_app_hdr(on: bool) -> Option<bool> {
    let body = http_post_local(STREAMBUF_PORT, if on { "/output?hdr=1" } else { "/output?hdr=0" }, 256)?;
    Some(body.windows(10).any(|w| w == b"\"was\":true"))
}

/// Asks the stream helper to open this app again once it is closed, after the update when
/// one is waiting. The connection stays open until then.
pub fn relaunch() -> bool {
    hold(&format!("POST /relaunch HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\n\r\n", STREAMBUF_PORT))
}

/// Asks the stream helper to get a newer version and install it once this app is closed.
/// The connection stays open on purpose: the helper sees by it that the app still runs.
pub fn start_update(version: &str, current: &str) -> bool {
    hold(&format!("POST /update?version={}&current={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\n\r\n", version, current, STREAMBUF_PORT))
}

/// A question whose connection stays open for as long as this app runs.
fn hold(ask: &str) -> bool {
    unsafe {
        let fd = match dial(STREAMBUF_PORT) {
            Some(fd) => fd,
            None => return false,
        };
        let mut b = [0u8; 256];
        let sent = send(fd, ask.as_ptr() as *const c_void, ask.len(), MSG_NOSIGNAL);
        let n = if sent == ask.len() as isize && ready(fd, POLLIN, 5000) { recv(fd, b.as_mut_ptr() as *mut c_void, b.len(), 0) } else { 0 };
        if n > 12 && b.starts_with(b"HTTP/1.1 200") {
            return true;
        }
        close(fd);
        false
    }
}

/// The ELF loader that comes with the jailbreak.
const ELF_LOADER_PORT: u16 = 9021;
/// The app's own folder, as the app sees it and as it is on the disk.
const HELPER_DIRS: [&str; 2] = ["/app0/assets/", "/data/homebrew/PPSA98787/assets/"];

pub fn is_up(port: u16) -> bool {
    version(port).is_some()
}

/// The version of a running service; empty when it does not say.
fn version(port: u16) -> Option<String> {
    let r = get(port, "/health", &[], 2, 4096).filter(|r| r.ok())?;
    let text = r.body_as_str()?;
    Some(text.split_once("\"version\":\"").and_then(|(_, t)| t.split_once('"')).map_or_else(String::new, |(v, _)| String::from(v)))
}

/// The version written inside a helper file.
pub fn elf_version(elf: &[u8]) -> Option<&str> {
    const MARK: &[u8] = b"NUVIO_HELPER_VERSION=";
    let at = elf.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let rest = &elf[at..];
    let end = rest.iter().take(24).position(|&b| b == b';')?;
    core::str::from_utf8(&rest[..end]).ok()
}

/// Hands a program to the ELF loader on this console and hangs up.
fn send_elf(fd: c_int, bytes: &[u8]) -> bool {
    unsafe {
        let tv = TimeVal { tv_sec: 5, tv_usec: 0 };
        let _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv as *const TimeVal as *const c_void, core::mem::size_of::<TimeVal>() as u32);
        let mut ok = true;
        let mut sent = 0;
        while ok && sent < bytes.len() {
            let n = send(fd, bytes.as_ptr().add(sent) as *const c_void, bytes.len() - sent, MSG_NOSIGNAL);
            if n <= 0 {
                ok = false;
            } else {
                sent += n as usize;
            }
        }
        if ok {
            let _ = shutdown(fd, 1);
        }
        close(fd);
        ok
    }
}

/// Starts a helper that ships with the app, unless it already runs. One left
/// over from an older app version is replaced.
/// Says how it went, for the log.
pub fn start_helper(port: u16, file: &str) -> &'static str {
    let running = version(port);
    let elf = HELPER_DIRS
        .iter()
        .filter_map(|d| crate::fs::read_file(&format!("{}{}", d, file), 16 * 1024 * 1024))
        .find(|b| b.starts_with(b"\x7fELF"));
    let elf = match elf {
        Some(b) => b,
        None if running.is_some() => return "already running",
        None => return "file missing",
    };
    if running.as_ref().map_or(false, |now| elf_version(&elf).map_or(true, |v| v == now.as_str())) {
        return "already running";
    }
    let loader = match unsafe { dial(ELF_LOADER_PORT) } {
        Some(fd) => fd,
        // An old one is better than none.
        None if running.is_some() => return "old version running, no ELF loader on port 9021",
        None => return "no ELF loader on port 9021",
    };
    if running.is_some() {
        let _ = post(port, "/shutdown", &[], &[], 2, 2048);
        for _ in 0..15 {
            unsafe { usleep(200_000) };
            if !is_up(port) {
                break;
            }
        }
    }
    if !send_elf(loader, &elf) {
        return "the ELF loader did not take it";
    }
    for _ in 0..40 {
        unsafe { usleep(200_000) };
        if gave_up() {
            return "sent, not waited for";
        }
        if is_up(port) {
            return if running.is_some() { "updated" } else { "started" };
        }
    }
    "sent, but no answer"
}

fn parse_response(raw: &[u8]) -> Option<HttpResponse> {
    let sep = find_header_sep(raw)?;
    let head = &raw[..sep.0];
    let mut body = raw[sep.1..].to_vec();
    let mut lines = head.split(|&b| b == b'\n');
    let status_line = core::str::from_utf8(lines.next()?).ok()?.trim_end_matches('\r');
    let mut parts = status_line.splitn(3, ' ');
    let _version = parts.next()?;
    let status: u16 = parts.next()?.parse().ok()?;

    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        let s = core::str::from_utf8(line).ok()?.trim_end_matches('\r');
        if s.is_empty() {
            continue;
        }
        if headers.len() >= 64 {
            break;
        }
        if let Some((k, v)) = s.split_once(':') {
            headers.push((String::from(k.trim()), String::from(v.trim())));
        }
    }

    let is_chunked = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("Transfer-Encoding") && v.to_ascii_lowercase().contains("chunked"));
    if is_chunked {
        body = decode_chunked(&body);
    } else if let Some(cl) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("Content-Length")) {
        if let Ok(n) = cl.1.parse::<usize>() {
            body.truncate(n.min(body.len()));
        }
    }
    Some(HttpResponse { status, headers, body })
}

fn find_header_sep(raw: &[u8]) -> Option<(usize, usize)> {
    for i in 0..raw.len().saturating_sub(3) {
        if raw[i] == b'\r' && raw[i + 1] == b'\n' && raw[i + 2] == b'\r' && raw[i + 3] == b'\n' {
            return Some((i, i + 4));
        }
    }
    for i in 0..raw.len().saturating_sub(1) {
        if raw[i] == b'\n' && raw[i + 1] == b'\n' {
            return Some((i, i + 2));
        }
    }
    None
}

fn decode_chunked(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let line_end = match find_crlf(&body[pos..]) {
            Some(n) => pos + n,
            None => break,
        };
        let size_str = core::str::from_utf8(&body[pos..line_end]).unwrap_or("").split(';').next().unwrap_or("");
        let size = match usize::from_str_radix(size_str.trim(), 16) {
            Ok(n) => n,
            Err(_) => break,
        };
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > body.len() {
            break;
        }
        out.extend_from_slice(&body[pos..pos + size]);
        pos += size + 2; // CRLF
    }
    out
}

fn find_crlf(b: &[u8]) -> Option<usize> {
    for i in 0..b.len().saturating_sub(1) {
        if b[i] == b'\r' && b[i + 1] == b'\n' {
            return Some(i);
        }
    }
    None
}

pub fn get(port: u16, path: &str, headers: &[(&str, &str)], timeout_sec: i64, max_bytes: usize) -> Option<HttpResponse> {
    let req = HttpRequest { method: "GET", port, path, headers, body: &[], timeout_sec, max_bytes: max_bytes.min(16 * 1024 * 1024) };
    request(&req)
}

pub fn post(
    port: u16,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout_sec: i64,
    max_bytes: usize,
) -> Option<HttpResponse> {
    let req = HttpRequest { method: "POST", port, path, headers, body, timeout_sec, max_bytes: max_bytes.min(4 * 1024 * 1024) };
    request(&req)
}

/// Backward-compatible helpers used by main.rs.
pub fn http_get_local(port: u16, path: &str, max_bytes: usize) -> Option<Vec<u8>> {
    get(port, path, &[], DEFAULT_TIMEOUT_SEC, max_bytes).and_then(|r| if r.ok() { Some(r.body) } else { None })
}

pub fn http_post_local(port: u16, path: &str, max_bytes: usize) -> Option<Vec<u8>> {
    post(port, path, &[], &[], DEFAULT_TIMEOUT_SEC, max_bytes).and_then(|r| if r.ok() { Some(r.body) } else { None })
}

/// RFC 3986 percent-encoding for use inside a query parameter value.
pub fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

pub fn percent_decode(input: &str) -> Option<String> {
    let b = input.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hi = (b[i + 1] as char).to_digit(16)?;
                let lo = (b[i + 2] as char).to_digit(16)?;
                out.push(((hi << 4) | lo) as u8);
                i += 3;
            }
            b'%' => return None,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Build a direct (no-Range) streambuf fetch path: `/fetch?url=<percent encoded>`.
pub fn streambuf_fetch_path(url: &str) -> String {
    format!("/fetch?url={}", percent_encode(url))
}

/// Build a streambuf proxy path: `/proxy?url=<percent encoded>&conns=N`.
pub fn streambuf_proxy_path(url: &str, conns: u8, extra_query: &str) -> String {
    format!(
        "/proxy?url={}&conns={}{}",
        percent_encode(url),
        conns.clamp(1, 16),
        if extra_query.is_empty() { String::new() } else { format!("&{}", extra_query) }
    )
}

/// Longest request target the local proxy accepts.
const PROXY_PATH_MAX: usize = 8000;

/// The player only speaks plain HTTP to local services, so every external link
/// is played through the streambuf proxy. `None` when the link is too long.
pub fn playback_url(url: &str, conns: u8) -> Option<String> {
    if url.starts_with("http://127.0.0.1:") {
        return Some(String::from(url));
    }
    let path = streambuf_proxy_path(url, conns, "");
    if path.len() > PROXY_PATH_MAX {
        return None;
    }
    Some(format!("http://127.0.0.1:{}{}", STREAMBUF_PORT, path))
}

/// Build a Range header for proxy/loopback requests: `Range: bytes=start-end`.
pub fn range_header(start: u64, end: Option<u64>) -> String {
    match end {
        Some(e) if e >= start => format!("bytes={}-{}", start, e),
        _ => format!("bytes={}-", start),
    }
}

/// Strip query/fragment so logs and UI never show addon tokens or API keys.
pub fn redact_url(url: &str) -> String {
    let no_frag = url.split('#').next().unwrap_or(url);
    match no_frag.split_once('?') {
        Some((base, _)) => format!("{}?<redacted>", base.trim_end_matches('/')),
        None => String::from(no_frag.trim_end_matches('/')),
    }
}

pub fn count_needle(hay: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || hay.len() < needle.len() {
        return 0;
    }
    let mut count = 0;
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if &hay[i..i + needle.len()] == needle {
            count += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn percent_roundtrip() {
        let raw = "https://api.example.com/manifest.json?apikey=abc+123&x=a/b#frag";
        let enc = percent_encode(raw);
        assert!(!enc.contains('?') && !enc.contains('&') && !enc.contains(' '));
        assert_eq!(percent_decode(&enc).unwrap(), raw);
        assert_eq!(percent_decode("%ZZ"), None);
        assert_eq!(percent_decode("%2"), None);
    }

    #[test]
    fn proxy_path_and_range() {
        let p = streambuf_proxy_path("https://v.example/x?k=1", 4, "");
        assert!(p.starts_with("/proxy?url=https%3A%2F%2Fv.example%2Fx%3Fk%3D1&conns=4"));
        assert_eq!(range_header(100, Some(199)), "bytes=100-199");
        assert_eq!(range_header(100, None), "bytes=100-");
    }

    #[test]
    fn redacts_tokens() {
        assert_eq!(redact_url("https://addon.test/abc/manifest.json?token=SECRET123"), "https://addon.test/abc/manifest.json?<redacted>");
        assert_eq!(redact_url("http://127.0.0.1:8788/stream/movie/tt1.json"), "http://127.0.0.1:8788/stream/movie/tt1.json");
        assert!(!redact_url("https://x.test/a?token=SECRET").contains("SECRET"));
    }

    #[test]
    fn parses_http_response() {
        let raw = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 0-4/99\r\n\r\nhello";
        let resp = parse_response(raw).unwrap();
        assert_eq!(resp.status, 206);
        assert!(resp.ok());
        assert_eq!(resp.header("content-range"), Some("bytes 0-4/99"));
        assert_eq!(resp.body, b"hello".to_vec());
        assert_eq!(count_needle(&resp.body, b"ell"), 1);
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap().body, vec![b'h', b'e', b'l', b'l', b'o']);
    }
}
