//! TorBox support, translated from Nuvio Android TV `core/debrid`:
//! device-code sign-in, cache check, torrent resolve and file selection.
//!
//! PRIVACY: the access token and resolved links are secrets. Never log or render them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::json::{self, Value};
use crate::net;
use crate::streams::{StreamEntry, TorrentRef};

pub const DEBRID_PATH: &str = "/data/nuvio-rs/debrid.json";
const API: &str = "https://api.torbox.app/v1/api";
const MAX_BODY: usize = 2 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct DebridConfig {
    pub torbox_token: String,
    pub resolve_links: bool,
}

impl DebridConfig {
    pub fn connected(&self) -> bool {
        !self.torbox_token.is_empty()
    }

    pub fn ready(&self) -> bool {
        self.connected() && self.resolve_links
    }

    pub fn from_json(body: &[u8]) -> Self {
        let v = match json::parse_bytes(body) {
            Ok(v) => v,
            Err(_) => return Self { torbox_token: String::new(), resolve_links: true },
        };
        Self {
            torbox_token: String::from(v.get("torbox_token").and_then(Value::as_str).unwrap_or("").trim()),
            resolve_links: v.get("resolve_links").and_then(Value::as_bool).unwrap_or(true),
        }
    }

    pub fn to_json(&self) -> String {
        json::to_string(&json::object(&[
            ("torbox_token", json::s(&self.torbox_token)),
            ("resolve_links", json::boolean(self.resolve_links)),
        ]))
    }

    pub fn load() -> Self {
        Self::from_json(&crate::fs::read_file(DEBRID_PATH, 65536).unwrap_or_default())
    }

    pub fn save(&self) -> bool {
        crate::fs::write_file_str(DEBRID_PATH, &self.to_json())
    }
}

// ---------------------------------------------------------------------------
// HTTP through the local proxy
// ---------------------------------------------------------------------------

fn api(
    method: &str,
    url: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: &[u8],
    timeout_sec: i64,
) -> Option<net::HttpResponse> {
    let path = net::streambuf_fetch_path(url);
    let bearer = token.map(|t| format!("Bearer {}", t)).unwrap_or_default();
    let mut headers: Vec<(&str, &str)> = Vec::new();
    headers.push(("X-Fwd-Accept", "application/json"));
    if !bearer.is_empty() {
        headers.push(("X-Fwd-Authorization", &bearer));
    }
    if let Some(ct) = content_type {
        headers.push(("X-Fwd-Content-Type", ct));
    }
    net::request(&net::HttpRequest {
        method,
        port: net::STREAMBUF_PORT,
        path: &path,
        headers: &headers,
        body,
        timeout_sec,
        max_bytes: MAX_BODY,
    })
}

/// TorBox envelope: `{success, data, error, detail}` -> `data` when it succeeded.
fn envelope_data(body: &[u8]) -> Option<Value> {
    let v = json::parse_bytes(body).ok()?;
    if v.get("success").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    v.get("data").cloned()
}

fn field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

// ---------------------------------------------------------------------------
// Device sign-in
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceAuth {
    pub device_code: String,
    pub user_code: String,
    pub url: String,
    pub interval_sec: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenResult {
    Authorized(String),
    Pending,
    Expired,
    Failed,
}

pub fn parse_device_auth(body: &[u8]) -> Option<DeviceAuth> {
    let d = envelope_data(body)?;
    let link = field(&d, "verification_url")?;
    Some(DeviceAuth {
        device_code: field(&d, "device_code")?,
        user_code: field(&d, "code")?,
        url: field(&d, "friendly_verification_url").unwrap_or(link),
        interval_sec: d.get("interval").and_then(Value::as_u64).unwrap_or(5).clamp(1, 60) as u32,
    })
}

pub fn parse_token_result(status: u16, body: &[u8]) -> TokenResult {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let ok = (200..300).contains(&status) && v.get("success").and_then(Value::as_bool) != Some(false);
    if ok {
        if let Some(t) = v.get("data").and_then(|d| field(d, "access_token")) {
            return TokenResult::Authorized(t);
        }
    }
    let msg = String::from_utf8_lossy(body).to_ascii_lowercase();
    let pending = ["pending", "not authorized", "not been used", "not used yet", "scan the code"];
    if pending.iter().any(|p| msg.contains(p)) {
        return TokenResult::Pending;
    }
    if msg.contains("expired") {
        return TokenResult::Expired;
    }
    match status {
        404 | 409 | 425 => TokenResult::Pending,
        410 => TokenResult::Expired,
        _ => TokenResult::Failed,
    }
}

pub fn start_device_auth() -> Option<DeviceAuth> {
    let r = api("GET", &format!("{}/user/auth/device/start?app=Nuvio", API), None, None, &[], 15)?;
    if r.ok() { parse_device_auth(&r.body) } else { None }
}

pub fn poll_device_auth(device_code: &str) -> TokenResult {
    let body = json::to_string(&json::object(&[("device_code", json::s(device_code))]));
    match api("POST", &format!("{}/user/auth/device/token", API), None, Some("application/json"), body.as_bytes(), 10) {
        // A dropped request is not a refusal; keep waiting like the TV app does.
        None => TokenResult::Pending,
        Some(r) if r.status == 502 => TokenResult::Pending,
        Some(r) => parse_token_result(r.status, &r.body),
    }
}

// ---------------------------------------------------------------------------
// Cache check
// ---------------------------------------------------------------------------

pub fn parse_cached(body: &[u8]) -> Option<Vec<(String, u64)>> {
    match envelope_data(body)? {
        Value::Object(items) => Some(
            items
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.get("size").and_then(Value::as_u64).unwrap_or(0)))
                .collect(),
        ),
        // TorBox answers with an empty list or null when nothing is cached.
        _ => Some(Vec::new()),
    }
}

fn check_cached(token: &str, hashes: &[String]) -> Option<Vec<(String, u64)>> {
    let list = hashes.iter().map(|h| json::s(h)).collect();
    let body = json::to_string(&json::object(&[("hashes", json::array(list))]));
    let url = format!("{}/torrents/checkcached?format=object", API);
    let r = api("POST", &url, Some(token), Some("application/json"), body.as_bytes(), 15)?;
    if r.ok() { parse_cached(&r.body) } else { None }
}

/// Keeps direct links and the torrents TorBox can play right away. When the
/// check itself fails every torrent stays listed, as on the TV.
pub fn keep_cached(cfg: &DebridConfig, list: Vec<StreamEntry>) -> Vec<StreamEntry> {
    let mut hashes: Vec<String> = Vec::new();
    for t in list.iter().filter_map(|s| s.torrent.as_ref()) {
        if !hashes.contains(&t.info_hash) {
            hashes.push(t.info_hash.clone());
        }
    }
    let mut cached: Vec<(String, u64)> = Vec::new();
    for chunk in hashes.chunks(100) {
        match check_cached(&cfg.torbox_token, chunk) {
            Some(mut found) => {
                // TorBox can answer with a torrent's canonical hash instead of the one we
                // asked for; ask for those one by one, where the match is unambiguous.
                if found.iter().any(|(h, _)| !chunk.contains(h)) {
                    let missing: Vec<&String> =
                        chunk.iter().filter(|h| !found.iter().any(|(f, _)| f == *h)).take(8).collect();
                    for h in missing {
                        let one = check_cached(&cfg.torbox_token, core::slice::from_ref(h));
                        if let Some((_, size)) = one.and_then(|l| l.into_iter().next()) {
                            found.push((h.clone(), size));
                        }
                    }
                }
                cached.extend(found);
            }
            None => return list,
        }
    }
    list.into_iter()
        .filter(|s| s.torrent.as_ref().map_or(true, |t| cached.iter().any(|(h, _)| *h == t.info_hash)))
        .collect()
}

// ---------------------------------------------------------------------------
// File selection (DebridFileSelection.kt)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct DebridFile {
    pub id: u64,
    pub path: String,
    pub size: u64,
    pub playable: bool,
}

const VIDEO_EXT: [&str; 10] = [".mp4", ".mkv", ".webm", ".avi", ".mov", ".m4v", ".ts", ".m2ts", ".wmv", ".flv"];

fn is_video_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    VIDEO_EXT.iter().any(|e| l.ends_with(e))
}

fn norm_path(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    String::from(s.strip_prefix('/').unwrap_or(&s))
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn eq(a: &str, b: &str, ignore_case: bool) -> bool {
    if ignore_case { a.eq_ignore_ascii_case(b) } else { a == b }
}

fn path_matches(path: &str, name: &str, ignore_case: bool) -> bool {
    if eq(path, name, ignore_case) {
        return true;
    }
    if !name.contains('/') || path.len() <= name.len() {
        return false;
    }
    let cut = path.len() - name.len();
    path.is_char_boundary(cut) && path[..cut].ends_with('/') && eq(&path[cut..], name, ignore_case)
}

fn matching_files<'a>(files: &[&'a DebridFile], name: &str) -> Vec<&'a DebridFile> {
    for amp in [false, true] {
        let fix = |s: &str| if amp { s.replace(" & ", " and ") } else { String::from(s) };
        let want = fix(name);
        for whole in [true, false] {
            for ignore_case in [false, true] {
                let hits: Vec<&DebridFile> = files
                    .iter()
                    .copied()
                    .filter(|f| {
                        let p = fix(&norm_path(&f.path));
                        if whole {
                            path_matches(&p, &want, ignore_case)
                        } else {
                            eq(basename(&p), basename(&want), ignore_case)
                        }
                    })
                    .collect();
                if !hits.is_empty() {
                    return hits;
                }
            }
        }
    }
    Vec::new()
}

/// Reads digits at `i`; returns the value and the index after them.
fn number_at(b: &[u8], mut i: usize) -> Option<(u32, usize)> {
    let start = i;
    let mut n = 0u32;
    while i < b.len() && b[i].is_ascii_digit() {
        n = n.saturating_mul(10).saturating_add((b[i] - b'0') as u32);
        i += 1;
    }
    if i == start { None } else { Some((n, i)) }
}

/// `S01E02` or `1x02`, not glued to other letters or digits.
pub fn is_episode_file(name: &str, season: u16, episode: u16) -> bool {
    let l = name.to_ascii_lowercase();
    let b = l.as_bytes();
    for i in 0..b.len() {
        if i > 0 && b[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let (from, sep) = if b[i] == b's' { (i + 1, b'e') } else { (i, b'x') };
        if let Some((s, j)) = number_at(b, from) {
            if s == season as u32 && b.get(j) == Some(&sep) {
                if let Some((e, _)) = number_at(b, j + 1) {
                    if e == episode as u32 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub fn select_file<'a>(
    files: &'a [DebridFile],
    filename: &str,
    file_idx: Option<u32>,
    episode: Option<(u16, u16)>,
) -> Option<&'a DebridFile> {
    let playable: Vec<&DebridFile> = files.iter().filter(|f| f.playable).collect();
    let single = |hits: &[&'a DebridFile]| if hits.len() == 1 { Some(hits[0]) } else { None };
    if playable.is_empty() {
        return None;
    }
    let name = norm_path(filename);
    if !name.is_empty() {
        let hits = matching_files(&playable, &name);
        if !hits.is_empty() {
            return single(&hits);
        }
    }
    if let Some((s, e)) = episode {
        let hits: Vec<&DebridFile> =
            playable.iter().copied().filter(|f| is_episode_file(basename(&norm_path(&f.path)), s, e)).collect();
        if !hits.is_empty() {
            return single(&hits);
        }
    }
    if !name.is_empty() || episode.is_some() {
        return None;
    }
    if let Some(i) = file_idx {
        return files.get(i as usize).filter(|f| f.playable);
    }
    playable.into_iter().max_by_key(|f| f.size)
}

pub fn parse_torrent_files(body: &[u8]) -> Vec<DebridFile> {
    let data = match envelope_data(body) {
        Some(Value::Array(items)) => items.into_iter().next().unwrap_or(Value::Null),
        Some(v) => v,
        None => return Vec::new(),
    };
    let files = match data.get("files").and_then(Value::as_array) {
        Some(f) => f,
        None => return Vec::new(),
    };
    files
        .iter()
        .filter_map(|f| {
            let id = f.get("id").and_then(Value::as_u64)?;
            let (name, abs, short) = (field(f, "name"), field(f, "absolute_path"), field(f, "short_name"));
            let path = name.or(abs).or_else(|| short.clone()).unwrap_or_default();
            let mime = field(f, "mimetype").unwrap_or_default().to_ascii_lowercase();
            let shown = short.unwrap_or_else(|| String::from(basename(&path)));
            Some(DebridFile {
                id,
                playable: mime.starts_with("video/") || is_video_name(&shown),
                size: f.get("size").and_then(Value::as_u64).unwrap_or(0),
                path,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Resolve
// ---------------------------------------------------------------------------

pub fn magnet(t: &TorrentRef) -> String {
    let mut out = format!("magnet:?xt=urn:btih:{}", t.info_hash);
    if !t.filename.trim().is_empty() {
        out.push_str("&dn=");
        out.push_str(&net::percent_encode(t.filename.trim()));
    }
    let mut seen: Vec<&str> = Vec::new();
    for s in &t.sources {
        let s = s.trim();
        if s.len() >= 4 && s.as_bytes()[..4].eq_ignore_ascii_case(b"dht:") {
            continue;
        }
        let tr = s.strip_prefix("tracker:").unwrap_or(s).trim();
        if !tr.is_empty() && !seen.contains(&tr) {
            seen.push(tr);
            out.push_str("&tr=");
            out.push_str(&net::percent_encode(tr));
        }
    }
    out
}

const KNOWN_PATH: &str = "/data/nuvio-rs/torbox.json";
const KNOWN_MAX: usize = 200;

/// Where TorBox has the videos played before, so the next time one question is enough instead of three.
/// Only numbers are kept: no names, links or token.
#[derive(Default)]
pub struct Known {
    /// Which account.
    pub who: String,
    /// What was played, the torrent and the file in it. The newest is last.
    pub items: Vec<(String, u64, u64)>,
}

fn short_hash(parts: &[&str]) -> String {
    let mut h: u64 = 1469598103934665603;
    for b in parts.iter().flat_map(|p| p.bytes().chain(*b"|")) {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    format!("{:016x}", h)
}

pub fn known_key(t: &TorrentRef, episode: Option<(u16, u16)>) -> String {
    let (s, e) = episode.unwrap_or((0, 0));
    short_hash(&[&t.info_hash.to_ascii_lowercase(), &t.filename, &format!("{:?} {} {}", t.file_idx, s, e)])
}

impl Known {
    /// Another account knows nothing yet.
    pub fn parse(body: &[u8], token: &str) -> Self {
        let who = short_hash(&["torbox", token]);
        let v = json::parse_bytes(body).ok();
        let items = v
            .as_ref()
            .filter(|v| v.get("who").and_then(Value::as_str) == Some(who.as_str()))
            .and_then(|v| v.get("items"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|i| Some((String::from(i.get("key")?.as_str()?), i.get("torrent")?.as_u64()?, i.get("file")?.as_u64()?)))
                    .collect()
            })
            .unwrap_or_default();
        Self { who, items }
    }

    pub fn find(&self, key: &str) -> Option<(u64, u64)> {
        self.items.iter().find(|i| i.0 == key).map(|i| (i.1, i.2))
    }

    pub fn set(&mut self, key: &str, at: Option<(u64, u64)>) {
        self.items.retain(|i| i.0 != key);
        if let Some((torrent, file)) = at {
            self.items.push((String::from(key), torrent, file));
        }
        let extra = self.items.len().saturating_sub(KNOWN_MAX);
        self.items.drain(..extra);
    }

    pub fn to_json(&self) -> String {
        let items = self
            .items
            .iter()
            .map(|i| json::object(&[("key", json::s(&i.0)), ("torrent", json::num(i.1 as f64)), ("file", json::num(i.2 as f64))]))
            .collect();
        json::to_string(&json::object(&[("who", json::s(&self.who)), ("items", json::array(items))]))
    }

    fn load(token: &str) -> Self {
        Self::parse(&crate::fs::read_file(KNOWN_PATH, 256 * 1024).unwrap_or_default(), token)
    }

    fn save(&self) {
        let _ = crate::fs::write_file_str(KNOWN_PATH, &self.to_json());
    }
}

/// Another source can still work, unless this is about the account or the connection.
pub fn only_this_source(msg: &str) -> bool {
    !msg.is_empty() && !msg.contains("Settings") && !msg.contains("connection")
}

/// The video did not play: ask everything again the next time.
pub fn forget(cfg: &DebridConfig, t: &TorrentRef, episode: Option<(u16, u16)>) {
    let key = known_key(t, episode);
    let mut known = Known::load(&cfg.torbox_token);
    if known.find(&key).is_some() {
        known.set(&key, None);
        known.save();
    }
}

fn request_link(token: &str, torrent: u64, file: u64) -> Option<String> {
    let url = format!(
        "{}/torrents/requestdl?token={}&torrent_id={}&file_id={}&zip_link=false&redirect=false&append_name=false",
        API,
        net::percent_encode(token),
        torrent,
        file
    );
    let r = api("GET", &url, Some(token), None, &[], 20).filter(|r| r.ok())?;
    match envelope_data(&r.body) {
        Some(Value::String(link)) if link.starts_with("https://") || link.starts_with("http://") => Some(link),
        _ => None,
    }
}

/// Turns a torrent into a playable link. `Err` carries a message for the screen.
pub fn resolve(cfg: &DebridConfig, t: &TorrentRef, episode: Option<(u16, u16)>) -> Result<String, &'static str> {
    const GONE: &str = "TorBox could not open this source. Try another one.";
    let token = cfg.torbox_token.as_str();
    if token.is_empty() {
        return Err("Connect TorBox in Settings first");
    }

    let key = known_key(t, episode);
    let mut known = Known::load(token);
    if let Some(link) = known.find(&key).and_then(|(torrent, file)| request_link(token, torrent, file)) {
        return Ok(link);
    }

    const BOUNDARY: &str = "----NuvioFormBoundary7d91c4";
    let mut form = String::new();
    for (k, v) in [("magnet", magnet(t).as_str()), ("add_only_if_cached", "true"), ("allow_zip", "false")] {
        form.push_str(&format!(
            "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\nContent-Type: text/plain\r\n\r\n{}\r\n",
            BOUNDARY, k, v
        ));
    }
    form.push_str(&format!("--{}--\r\n", BOUNDARY));
    let ct = format!("multipart/form-data; boundary={}", BOUNDARY);
    let r = api("POST", &format!("{}/torrents/createtorrent", API), Some(token), Some(&ct), form.as_bytes(), 25)
        .ok_or("No answer from TorBox. Check the connection.")?;
    match r.status {
        200..=299 => {}
        401 | 403 => return Err("TorBox sign-in is no longer valid. Connect it again in Settings."),
        409 => return Err("This source is not ready on TorBox. Try another one."),
        _ => return Err(GONE),
    }
    let data = envelope_data(&r.body).ok_or(GONE)?;
    let id = data.get("torrent_id").or_else(|| data.get("id")).and_then(Value::as_u64).ok_or(GONE)?;

    let r = api("GET", &format!("{}/torrents/mylist?id={}&bypass_cache=true", API, id), Some(token), None, &[], 20)
        .filter(|r| r.ok())
        .ok_or(GONE)?;
    let files = parse_torrent_files(&r.body);
    let file = select_file(&files, &t.filename, t.file_idx, episode)
        .ok_or("No matching video file in this source. Try another one.")?;

    let link = request_link(token, id, file.id as u64).ok_or(GONE)?;
    known.set(&key, Some((id, file.id as u64)));
    known.save();
    Ok(link)
}
