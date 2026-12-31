//! Zero-dependency #![no_std] + alloc Stremio addon ecosystem for nuvio-rs.
//! Manifest/catalog/meta/stream DTOs, URL canonicalization, request builders,
//! response parsers, persistence at /data/nuvio-rs/addons.json, multi-addon
//! aggregation with dedup/source labels, and built-in PS5 Usenet (:8788) merge.
//!
//! PRIVACY: addon URLs can carry API keys/tokens. Never log or render raw URLs;
//! use `display_label()` / `crate::net::redact_url()` for any UI or diagnostics.

extern crate alloc;

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use crate::account::RemoteAddon;
use crate::json::{self, Value};
use crate::net;
use crate::streams::{self, SortOrder, StreamEntry, TorrentRef};

pub const ADDONS_PATH: &str = "/data/nuvio-rs/addons.json";
pub const DEFAULT_TIMEOUT_SEC: i64 = 8;
/// Cinemeta series catalogs are ~600 KB of JSON; addon responses need > 256 KB.
pub const DEFAULT_MAX_BYTES: usize = 2 * 1024 * 1024;
pub const PROXY_CONNS: u8 = 4;
/// Safe public default metadata/catalog addon (never tokenized).
pub const DEFAULT_ADDON_URL: &str = "https://v3-cinemeta.strem.io";

// ---------------------------------------------------------------------------
// URL canonicalization & request builders
// ---------------------------------------------------------------------------

const MANIFEST_SUFFIX: &str = "/manifest.json";

/// Canonicalize a pasted addon URL:
/// - `stremio://` -> `https://`
/// - trim whitespace and trailing slashes
/// - strip a trailing `/manifest.json` (case-insensitive) from the path only
/// - preserve the query string verbatim (configurable addons carry keys there)
pub fn canonicalize_addon_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if let Some(rest) = trimmed.strip_prefix("stremio://") {
        format!("https://{}", rest)
    } else if let Some(rest) = trimmed.strip_prefix("nuvio://") {
        format!("https://{}", rest)
    } else {
        String::from(trimmed)
    };
    if !with_scheme.starts_with("http://") && !with_scheme.starts_with("https://") {
        return None;
    }
    let no_frag = with_scheme.split('#').next().unwrap_or(&with_scheme);
    let (path, query) = match no_frag.split_once('?') {
        Some((p, q)) => (p.trim_end_matches('/'), q),
        None => (no_frag.trim_end_matches('/'), ""),
    };
    // `get`: the address can have a letter of several bytes at that place.
    let cut = path.len().saturating_sub(MANIFEST_SUFFIX.len());
    let clean_path = match path.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(MANIFEST_SUFFIX) => path[..cut].trim_end_matches('/'),
        _ => path,
    };
    if clean_path.is_empty() {
        return None;
    }
    Some(if query.is_empty() {
        String::from(clean_path)
    } else {
        format!("{}?{}", clean_path, query)
    })
}

/// Lowercased canonical URL used only for duplicate detection.
pub fn normalize_addon_url(input: &str) -> Option<String> {
    canonicalize_addon_url(input).map(|s| s.to_ascii_lowercase())
}

pub fn split_base_query(base: &str) -> (String, String) {
    match base.split_once('?') {
        Some((p, q)) => (String::from(p), format!("?{}", q)),
        None => (String::from(base), String::new()),
    }
}

/// `<canonical_base>/manifest.json<baseQuery>`
pub fn addon_manifest_url(base: &str) -> Option<String> {
    let canonical = canonicalize_addon_url(base)?;
    let (path, query) = split_base_query(&canonical);
    Some(format!("{}{}{}", path, MANIFEST_SUFFIX, query))
}

fn join_extra(extra: &[(&str, &str)], skip: Option<u32>) -> String {
    let mut parts = Vec::new();
    for (k, v) in extra {
        if k.is_empty() {
            continue;
        }
        parts.push(format!("{}={}", net::percent_encode(k), net::percent_encode(v)));
    }
    if let Some(s) = skip {
        parts.push(format!("skip={}", s));
    }
    parts.join("&")
}

/// `<base>/catalog/<type>/<id>[/<extraArgs>].json<baseQuery>`
pub fn catalog_request_url(
    base: &str,
    type_name: &str,
    catalog_id: &str,
    extra: &[(&str, &str)],
    skip: Option<u32>,
) -> Option<String> {
    let canonical = canonicalize_addon_url(base)?;
    let (path, query) = split_base_query(&canonical);
    let args = join_extra(extra, skip);
    let suffix = if args.is_empty() { String::new() } else { format!("/{}", args) };
    Some(format!(
        "{}/catalog/{}/{}{}.json{}",
        path,
        net::percent_encode(type_name),
        net::percent_encode(catalog_id),
        suffix,
        query
    ))
}

/// `<base>/meta/<type>/<id>.json<baseQuery>`
pub fn meta_request_url(base: &str, type_name: &str, id: &str) -> Option<String> {
    let canonical = canonicalize_addon_url(base)?;
    let (path, query) = split_base_query(&canonical);
    Some(format!(
        "{}/meta/{}/{}.json{}",
        path,
        net::percent_encode(type_name),
        net::percent_encode(id),
        query
    ))
}

/// `<base>/stream/<type>/<id>.json<baseQuery>`
pub fn stream_request_url(base: &str, type_name: &str, id: &str) -> Option<String> {
    let canonical = canonicalize_addon_url(base)?;
    let (path, query) = split_base_query(&canonical);
    Some(format!(
        "{}/stream/{}/{}.json{}",
        path,
        net::percent_encode(type_name),
        net::percent_encode(id),
        query
    ))
}

/// `<base>/subtitles/<type>/<id>.json<baseQuery>`
pub fn subtitles_request_url(base: &str, type_name: &str, id: &str) -> Option<String> {
    let canonical = canonicalize_addon_url(base)?;
    let (path, query) = split_base_query(&canonical);
    Some(format!("{}/subtitles/{}/{}.json{}", path, net::percent_encode(type_name), net::percent_encode(id), query))
}

/// Turn any external addon URL into a path for the loopback streambuf proxy.
/// Local loopback services (:8787/:8788) are passed through without double-proxying.
pub fn loopback_proxy_path(url: &str, conns: u8) -> String {
    if let Some(rest) = url.strip_prefix("http://127.0.0.1:8787") {
        if rest.is_empty() {
            return String::from("/health");
        }
        return String::from(rest);
    }
    if let Some(rest) = url.strip_prefix("http://127.0.0.1:8788") {
        if rest.is_empty() {
            return String::from("/health");
        }
        return String::from(rest);
    }
    let _ = conns;
    net::streambuf_fetch_path(url)
}

fn get_external(url: &str, timeout_sec: i64, max_bytes: usize) -> Option<Vec<u8>> {
    let path = loopback_proxy_path(url, PROXY_CONNS);
    net::get(net::STREAMBUF_PORT, &path, &[], timeout_sec, max_bytes)
        .and_then(|r| if r.ok() { Some(r.body) } else { None })
}

// ---------------------------------------------------------------------------
// Manifest & response DTOs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddonBehaviorHints {
    pub configurable: bool,
    pub configuration_required: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddonResource {
    pub name: String,
    pub types: Vec<String>,
    pub id_prefixes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogExtra {
    pub name: String,
    pub is_required: bool,
    pub options: Vec<String>,
    pub default_value: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogDescriptor {
    pub type_name: String,
    pub id: String,
    pub name: String,
    pub extra: Vec<CatalogExtra>,
    pub page_size: Option<u32>,
    pub show_in_home: bool,
    /// The add-on asked not to show this one on Home.
    pub home_hidden: bool,
    pub extra_supported: Vec<String>,
    pub extra_required: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddonManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub logo: Option<String>,
    pub background: Option<String>,
    pub catalogs: Vec<CatalogDescriptor>,
    pub resources: Vec<AddonResource>,
    pub types: Vec<String>,
    pub id_prefixes: Vec<String>,
    pub behavior_hints: AddonBehaviorHints,
    pub language: Option<String>,
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(String::from)
}

fn str_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(items) => items.iter().filter_map(Value::as_str).map(String::from).collect(),
        Value::String(s) => alloc::vec![String::from(s)],
        _ => Vec::new(),
    }
}

fn bool_or(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        Some(Value::Number(n)) => *n != 0.0,
        _ => false,
    }
}

fn parse_catalog_extra(v: &Value) -> Option<CatalogExtra> {
    match v {
        Value::String(name) => Some(CatalogExtra { name: name.to_ascii_lowercase(), ..Default::default() }),
        Value::Object(_) => Some(CatalogExtra {
            name: str_field(v, "name").unwrap_or_default().to_ascii_lowercase(),
            is_required: bool_or(v, "isRequired") || bool_or(v, "required"),
            options: v.get("options").map(str_list).unwrap_or_default(),
            default_value: str_field(v, "default"),
        }),
        _ => None,
    }
}

fn parse_catalog_descriptor(v: &Value) -> Option<CatalogDescriptor> {
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    let extra: Vec<CatalogExtra> = v.get("extra").and_then(Value::as_array)
        .map(|a| a.iter().filter_map(parse_catalog_extra).collect())
        .unwrap_or_default();
    let mut extra_supported: Vec<String> = v.get("extraSupported").map(str_list).unwrap_or_default();
    let mut extra_required: Vec<String> = v.get("extraRequired").map(str_list).unwrap_or_default();
    for e in &extra {
        if e.is_required && !extra_required.iter().any(|s| s.eq_ignore_ascii_case(&e.name)) {
            extra_required.push(e.name.clone());
        }
        if !extra_supported.iter().any(|s| s.eq_ignore_ascii_case(&e.name)) {
            extra_supported.push(e.name.clone());
        }
    }
    Some(CatalogDescriptor {
        type_name: str_field(v, "type").unwrap_or_default(),
        id: str_field(v, "id").unwrap_or_default(),
        name: str_field(v, "name").unwrap_or_default(),
        extra,
        page_size: v.get("pageSize").and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32),
        show_in_home: bool_or(v, "showInHome"),
        home_hidden: v.get("showInHome").and_then(Value::as_bool) == Some(false),
        extra_supported,
        extra_required,
    })
}

fn parse_resources(v: Option<&Value>, types: &[String], id_prefixes: &[String]) -> Vec<AddonResource> {
    let arr = match v.and_then(Value::as_array) {
        Some(a) => a,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for item in arr {
        match item {
            Value::String(name) => out.push(AddonResource {
                name: name.clone(),
                types: types.to_vec(),
                id_prefixes: id_prefixes.to_vec(),
            }),
            Value::Object(_) => {
                let name = str_field(item, "name").unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                let r_types = item.get("types").map(str_list).unwrap_or_else(|| types.to_vec());
                let r_prefixes = item.get("idPrefixes").map(str_list).unwrap_or_else(|| id_prefixes.to_vec());
                out.push(AddonResource { name, types: r_types, id_prefixes: r_prefixes });
            }
            _ => {}
        }
    }
    out
}

pub fn parse_manifest(body: &[u8]) -> Option<AddonManifest> {
    let v = json::parse_bytes(body).ok()?;
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    let types = v.get("types").map(str_list).unwrap_or_default();
    let id_prefixes = v.get("idPrefixes").map(str_list).unwrap_or_default();
    let resources = parse_resources(v.get("resources"), &types, &id_prefixes);
    let catalogs = v.get("catalogs").and_then(Value::as_array)
        .map(|a| a.iter().filter_map(parse_catalog_descriptor).collect())
        .unwrap_or_default();
    let hints = v.get("behaviorHints");
    Some(AddonManifest {
        id: str_field(&v, "id").unwrap_or_default(),
        name: str_field(&v, "name").unwrap_or_default(),
        version: str_field(&v, "version").unwrap_or_default(),
        description: str_field(&v, "description"),
        logo: str_field(&v, "logo"),
        background: str_field(&v, "background"),
        catalogs,
        resources,
        types,
        id_prefixes,
        behavior_hints: AddonBehaviorHints {
            configurable: hints.map_or(false, |h| bool_or(h, "configurable")),
            configuration_required: hints.map_or(false, |h| bool_or(h, "configurationRequired")),
        },
        language: str_field(&v, "language"),
    })
}

impl AddonManifest {
    /// Stremio resource matching: name, types and idPrefixes.
    pub fn supports(&self, resource: &str, type_name: &str, id: &str) -> bool {
        if self.resources.is_empty() {
            return true;
        }
        self.resources.iter().any(|r| {
            if !r.name.eq_ignore_ascii_case(resource) {
                return false;
            }
            let type_ok = r.types.is_empty()
                || r.types.iter().any(|t| t.eq_ignore_ascii_case(type_name));
            let prefix_ok = r.id_prefixes.is_empty()
                || r.id_prefixes.iter().any(|p| !p.is_empty() && id.starts_with(p));
            type_ok && prefix_ok
        })
    }

    pub fn catalogs_for(&self, type_name: &str) -> Vec<&CatalogDescriptor> {
        self.catalogs.iter()
            .filter(|c| c.type_name.eq_ignore_ascii_case(type_name))
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetaPreview {
    pub id: String,
    pub type_name: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
    pub logo: Option<String>,
    pub genres: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetaVideo {
    pub id: String,
    pub name: Option<String>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    pub thumbnail: Option<String>,
    pub description: Option<String>,
    pub released: Option<String>,
    /// Minutes.
    pub runtime: Option<u16>,
}

/// `parseEpisodeRuntimeMinutes` of MetaMapper.kt: "1h 5m", "65 min" or 65.
pub fn runtime_minutes(v: &Value) -> Option<u16> {
    if let Some(n) = v.as_u64() {
        return Some(n.min(999) as u16).filter(|&n| n > 0);
    }
    let (mut total, mut number, mut any) = (0u32, 0u32, false);
    for c in v.as_str()?.chars() {
        match c.to_digit(10) {
            Some(d) => number = (number * 10 + d).min(9999),
            None if (c == 'h' || c == 'H') && number > 0 => {
                total += number * 60;
                number = 0;
                any = true;
            }
            None if (c == 'm' || c == 'M') && number > 0 => {
                total += number;
                number = 0;
                any = true;
            }
            None => {}
        }
    }
    Some(if any { total } else { number }.min(999) as u16).filter(|&n| n > 0)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetaDetail {
    pub id: String,
    pub type_name: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
    pub imdb_id: Option<String>,
    pub genres: Vec<String>,
    pub videos: Vec<MetaVideo>,
    pub cast: Vec<String>,
    /// The cast with roles and photos, from add-ons that know them.
    pub people: Vec<crate::extras::Person>,
    pub director: Vec<String>,
    pub writer: Vec<String>,
    pub country: Option<String>,
    pub language: Option<String>,
    pub age_rating: Option<String>,
    pub status: Option<String>,
    pub runtime: Option<String>,
    pub trailer_source: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamItem {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    pub nzb_url: Option<String>,
    pub external_url: Option<String>,
    pub yt_id: Option<String>,
    pub info_hash: Option<String>,
    pub file_idx: Option<u32>,
    pub filename: Option<String>,
    pub video_size: Option<u64>,
    pub file_must_include: Option<String>,
    pub sources: Vec<String>,
    pub not_web_ready: bool,
}

fn parse_meta_preview(v: &Value) -> Option<MetaPreview> {
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    Some(MetaPreview {
        id: str_field(v, "id").unwrap_or_default(),
        type_name: str_field(v, "type").unwrap_or_default(),
        name: str_field(v, "name").unwrap_or_default(),
        poster: str_field(v, "poster").map(|u| crate::models::normalize_image_url(&u)),
        background: str_field(v, "background").map(|u| crate::models::normalize_image_url(&u)),
        description: str_field(v, "description"),
        release_info: str_field(v, "releaseInfo"),
        imdb_rating: str_field(v, "imdbRating"),
        logo: str_field(v, "logo").map(|u| crate::models::normalize_logo_url(&u)),
        genres: v.get("genres").map(str_list).unwrap_or_default(),
    })
}

pub fn previews(list: &Value) -> Vec<MetaPreview> {
    list.as_array().map(|a| a.iter().filter_map(parse_meta_preview).collect()).unwrap_or_default()
}

fn parse_meta_video(v: &Value) -> Option<MetaVideo> {
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    Some(MetaVideo {
        id: str_field(v, "id").unwrap_or_default(),
        name: str_field(v, "name").or_else(|| str_field(v, "title")),
        season: v.get("season").and_then(Value::as_u64).map(|n| n.min(u16::MAX as u64) as u16),
        episode: v.get("episode").and_then(Value::as_u64).map(|n| n.min(u16::MAX as u64) as u16),
        thumbnail: str_field(v, "thumbnail"),
        description: str_field(v, "overview").or_else(|| str_field(v, "description")),
        released: str_field(v, "released"),
        runtime: v.get("runtime").and_then(runtime_minutes),
    })
}

fn parse_meta_detail(v: &Value) -> Option<MetaDetail> {
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    // MetaMapper.kt: some add-ons name the people, and the age, only in here.
    let extras = v.get("app_extras");
    let people = |plain: &str, more: &str| -> Vec<String> {
        let names = v.get(plain).map(str_list).unwrap_or_default();
        if !names.is_empty() {
            return names;
        }
        extras.and_then(|e| e.get(more)).and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|p| str_field(p, "name")).filter(|n| !n.trim().is_empty()).collect())
            .unwrap_or_default()
    };
    let age = |k: &str| extras.and_then(|e| str_field(e, k)).filter(|a| !a.trim().is_empty());
    Some(MetaDetail {
        id: str_field(v, "id").unwrap_or_default(),
        type_name: str_field(v, "type").unwrap_or_default(),
        name: str_field(v, "name").unwrap_or_default(),
        poster: str_field(v, "poster").map(|u| crate::models::normalize_image_url(&u)),
        background: str_field(v, "background").map(|u| crate::models::normalize_image_url(&u)),
        logo: str_field(v, "logo").map(|u| crate::models::normalize_logo_url(&u)),
        description: str_field(v, "description"),
        release_info: str_field(v, "releaseInfo"),
        imdb_rating: str_field(v, "imdbRating"),
        imdb_id: str_field(v, "imdb_id"),
        genres: v.get("genres").map(str_list).unwrap_or_default(),
        videos: v.get("videos").and_then(Value::as_array)
            .map(|a| a.iter().filter_map(parse_meta_video).collect())
            .unwrap_or_default(),
        cast: people("cast", "cast"),
        people: extras.and_then(|e| e.get("cast")).map(crate::extras::parse_extras_cast).unwrap_or_default(),
        director: people("director", "directors"),
        writer: people("writer", "writers"),
        country: str_field(v, "country"),
        language: str_field(v, "language"),
        age_rating: str_field(v, "ageRating").or_else(|| age("certificationLocal")).or_else(|| age("certification")),
        status: str_field(v, "status"),
        runtime: str_field(v, "runtime"),
        trailer_source: v.get("trailers").and_then(Value::as_array)
            .and_then(|a| a.iter().find_map(|t| str_field(t, "source")))
            .or_else(|| v.get("trailerStreams").and_then(Value::as_array).and_then(|a| a.iter().find_map(|t| str_field(t, "ytId"))))
            .filter(|t| !t.is_empty()),
    })
}

fn parse_stream_item(v: &Value) -> Option<StreamItem> {
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    let hints = v.get("behaviorHints");
    Some(StreamItem {
        name: str_field(v, "name"),
        title: str_field(v, "title"),
        description: str_field(v, "description"),
        url: str_field(v, "url"),
        nzb_url: str_field(v, "nzbUrl"),
        external_url: str_field(v, "externalUrl"),
        yt_id: str_field(v, "ytId"),
        info_hash: str_field(v, "infoHash"),
        file_idx: v.get("fileIdx").and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32),
        filename: hints.and_then(|h| str_field(h, "filename")),
        video_size: hints.and_then(|h| h.get("videoSize")).and_then(Value::as_u64),
        file_must_include: str_field(v, "fileMustInclude"),
        sources: v.get("sources").map(str_list).unwrap_or_default(),
        not_web_ready: hints.map_or(false, |h| bool_or(h, "notWebReady")),
    })
}

pub fn parse_catalog_response(body: &[u8]) -> Vec<MetaPreview> {
    json::parse_bytes(body).ok()
        .and_then(|v| v.get("metas").and_then(Value::as_array).map(|a| a.iter().filter_map(parse_meta_preview).collect()))
        .unwrap_or_default()
}

pub fn parse_meta_response(body: &[u8]) -> Option<MetaDetail> {
    json::parse_bytes(body).ok()
        .and_then(|v| v.get("meta").and_then(parse_meta_detail))
}

pub fn parse_stream_response(body: &[u8]) -> Vec<StreamItem> {
    json::parse_bytes(body).ok()
        .and_then(|v| v.get("streams").and_then(Value::as_array).map(|a| a.iter().filter_map(parse_stream_item).collect()))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Network fetch helpers
// ---------------------------------------------------------------------------

pub fn fetch_manifest(base: &str, timeout_sec: i64, max_bytes: usize) -> Option<AddonManifest> {
    let url = addon_manifest_url(base)?;
    let body = get_external(&url, timeout_sec, max_bytes)?;
    parse_manifest(&body)
}

pub fn fetch_catalog(
    base: &str,
    type_name: &str,
    catalog_id: &str,
    extra: &[(&str, &str)],
    skip: Option<u32>,
    timeout_sec: i64,
    max_bytes: usize,
) -> Option<Vec<MetaPreview>> {
    fetch_catalog_url(&catalog_request_url(base, type_name, catalog_id, extra, skip)?, timeout_sec, max_bytes)
}

pub fn fetch_catalog_url(url: &str, timeout_sec: i64, max_bytes: usize) -> Option<Vec<MetaPreview>> {
    let body = get_external(url, timeout_sec, max_bytes)?;
    Some(parse_catalog_response(&body))
}

pub fn fetch_meta(
    base: &str,
    type_name: &str,
    id: &str,
    timeout_sec: i64,
    max_bytes: usize,
) -> Option<MetaDetail> {
    let url = meta_request_url(base, type_name, id)?;
    let body = get_external(&url, timeout_sec, max_bytes)?;
    parse_meta_response(&body)
}

pub fn fetch_streams(
    base: &str,
    type_name: &str,
    id: &str,
    timeout_sec: i64,
    max_bytes: usize,
) -> Option<Vec<StreamItem>> {
    let url = stream_request_url(base, type_name, id)?;
    let body = get_external(&url, timeout_sec, max_bytes)?;
    Some(parse_stream_response(&body))
}

// ---------------------------------------------------------------------------
// Installed addon store & persistence (/data/nuvio-rs/addons.json)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledAddon {
    /// Canonical base URL, may contain a configuration query. Never render raw.
    pub url: String,
    pub enabled: bool,
    pub manifest: Option<AddonManifest>,
    /// Name given in the Nuvio account; empty to use the manifest name.
    pub custom_name: String,
    /// Came from the Nuvio account.
    pub synced: bool,
    /// On/off state in the account at the last sync.
    pub remote_enabled: bool,
}

impl InstalledAddon {
    pub fn new(url: String, manifest: Option<AddonManifest>) -> Self {
        Self { url, enabled: true, manifest, custom_name: String::new(), synced: false, remote_enabled: true }
    }

    /// Name for the screen; empty while the manifest is unknown.
    pub fn shown_name(&self) -> String {
        if !self.custom_name.is_empty() {
            return self.custom_name.clone();
        }
        self.manifest.as_ref().map(|m| m.name.clone()).unwrap_or_default()
    }

    /// Safe label for logs/UI: manifest name plus host, with all query params stripped.
    pub fn display_label(&self) -> String {
        match &self.manifest {
            Some(m) if !m.name.is_empty() => {
                let mut name = String::from(m.name.as_str());
                name.truncate(24);
                name
            }
            _ => net::redact_url(&self.url),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AddonStore {
    pub addons: Vec<InstalledAddon>,
}

impl AddonStore {
    pub fn install(&mut self, url: &str, manifest: Option<AddonManifest>) -> Option<&InstalledAddon> {
        let canonical = canonicalize_addon_url(url)?;
        let key = canonical.to_ascii_lowercase();
        if let Some(idx) = self.addons.iter().position(|a| a.url.to_ascii_lowercase() == key) {
            self.addons[idx].enabled = true;
            if manifest.is_some() {
                self.addons[idx].manifest = manifest;
            }
        } else {
            self.addons.push(InstalledAddon::new(canonical, manifest));
        }
        self.addons.last()
    }

    pub fn remove(&mut self, url: &str) -> bool {
        if let Some(key) = normalize_addon_url(url) {
            let before = self.addons.len();
            self.addons.retain(|a| a.url.to_ascii_lowercase() != key);
            return self.addons.len() != before;
        }
        false
    }

    pub fn set_enabled(&mut self, url: &str, enabled: bool) -> bool {
        if let Some(key) = normalize_addon_url(url) {
            if let Some(a) = self.addons.iter_mut().find(|a| a.url.to_ascii_lowercase() == key) {
                a.enabled = enabled;
                return true;
            }
        }
        false
    }

    pub fn enabled_addons(&self) -> Vec<&InstalledAddon> {
        self.addons.iter().filter(|a| a.enabled).collect()
    }

    pub fn find(&self, url: &str) -> Option<&InstalledAddon> {
        let key = normalize_addon_url(url)?;
        self.addons.iter().find(|a| a.url.to_ascii_lowercase() == key)
    }

    pub fn to_json(&self) -> String {
        let mut root = Vec::with_capacity(self.addons.len());
        for a in &self.addons {
            let mut item = alloc::vec![
                ("url", json::s(&a.url)),
                ("enabled", json::boolean(a.enabled)),
                ("name", json::s(&a.custom_name)),
                ("synced", json::boolean(a.synced)),
                ("remote_enabled", json::boolean(a.remote_enabled)),
            ];
            if let Some(m) = &a.manifest {
                item.push(("manifest", manifest_to_json(m)));
            }
            root.push(json::object(&item));
        }
        json::to_string(&json::object(&[("version", json::num(2.0)), ("addons", json::array(root))]))
    }

    pub fn from_json(body: &[u8]) -> Self {
        let v = match json::parse_bytes(body) {
            Ok(v) => v,
            Err(_) => return Self::default(),
        };
        let arr = match v.get("addons").and_then(Value::as_array) {
            Some(a) => a,
            None => return Self::default(),
        };
        // Version 1 files did not keep whether a catalog is hidden on Home, so
        // their stored manifests are downloaded again.
        let current = v.get("version").and_then(Value::as_u64).unwrap_or(1) >= 2;
        let mut store = Self::default();
        for item in arr {
            let Some(url) = item.get("url").and_then(Value::as_str) else { continue };
            let canonical = match canonicalize_addon_url(url) {
                Some(c) => c,
                None => continue,
            };
            let manifest_bytes = item.get("manifest").filter(|_| current).map(|m| json::to_string(m));
            let manifest = manifest_bytes.as_deref().and_then(|s| parse_manifest(s.as_bytes()));
            store.install(&canonical, manifest);
            if let Some(enabled) = item.get("enabled").and_then(Value::as_bool) {
                store.set_enabled(&canonical, enabled);
            }
            if let Some(a) = store.addons.iter_mut().find(|a| a.url == canonical) {
                a.custom_name = str_field(item, "name").unwrap_or_default();
                a.synced = bool_or(item, "synced");
                a.remote_enabled = item.get("remote_enabled").and_then(Value::as_bool).unwrap_or(true);
            }
        }
        store
    }

    /// Takes over the account's add-ons, in the account's order. Add-ons put in
    /// on this console stay, after them. An empty account list changes nothing,
    /// as on the TV. Returns whether anything changed.
    pub fn apply_remote(&mut self, remote: &[RemoteAddon]) -> bool {
        if remote.is_empty() {
            return false;
        }
        let before = self.addons.clone();
        let mut next: Vec<InstalledAddon> = Vec::new();
        for r in remote {
            let url = match canonicalize_addon_url(&r.url) {
                Some(u) => u,
                None => continue,
            };
            let key = url.to_ascii_lowercase();
            if next.iter().any(|a| a.url.to_ascii_lowercase() == key) {
                continue;
            }
            let mut a = before
                .iter()
                .find(|a| a.url.to_ascii_lowercase() == key)
                .cloned()
                .unwrap_or_else(|| InstalledAddon::new(url, None));
            // A choice made on this console holds until the account changes.
            if !a.synced || a.remote_enabled != r.enabled {
                a.enabled = r.enabled;
            }
            a.synced = true;
            a.remote_enabled = r.enabled;
            a.custom_name = r.name.clone();
            next.push(a);
        }
        if next.is_empty() {
            return false;
        }
        for a in &before {
            if !a.synced && !next.iter().any(|n| n.url.eq_ignore_ascii_case(&a.url)) {
                next.push(a.clone());
            }
        }
        self.addons = next;
        self.addons != before
    }

    /// Signing out takes the account's add-ons (and the keys in them) away.
    pub fn remove_synced(&mut self) {
        self.addons.retain(|a| !a.synced);
    }
}

fn catalog_extra_to_json(e: &CatalogExtra) -> Value {
    let mut pairs = alloc::vec![
        ("name", json::s(&e.name)),
        ("isRequired", json::boolean(e.is_required)),
    ];
    if !e.options.is_empty() {
        pairs.push(("options", json::array(e.options.iter().map(|s| json::s(s)).collect())));
    }
    if let Some(d) = &e.default_value {
        pairs.push(("default", json::s(d)));
    }
    json::object(&pairs)
}

fn catalog_to_json(c: &CatalogDescriptor) -> Value {
    let mut pairs = alloc::vec![
        ("type", json::s(&c.type_name)),
        ("id", json::s(&c.id)),
        ("name", json::s(&c.name)),
    ];
    if c.show_in_home || c.home_hidden {
        pairs.push(("showInHome", json::boolean(c.show_in_home)));
    }
    if !c.extra.is_empty() {
        pairs.push(("extra", json::array(c.extra.iter().map(catalog_extra_to_json).collect())));
    }
    if let Some(p) = c.page_size {
        pairs.push(("pageSize", json::num(p as f64)));
    }
    if !c.extra_supported.is_empty() {
        pairs.push(("extraSupported", json::array(c.extra_supported.iter().map(|s| json::s(s)).collect())));
    }
    if !c.extra_required.is_empty() {
        pairs.push(("extraRequired", json::array(c.extra_required.iter().map(|s| json::s(s)).collect())));
    }
    json::object(&pairs)
}

fn manifest_to_json(m: &AddonManifest) -> Value {
    let mut pairs = alloc::vec![
        ("id", json::s(&m.id)),
        ("name", json::s(&m.name)),
        ("version", json::s(&m.version)),
    ];
    if let Some(d) = &m.description { pairs.push(("description", json::s(d))); }
    if let Some(l) = &m.logo { pairs.push(("logo", json::s(l))); }
    if let Some(b) = &m.background { pairs.push(("background", json::s(b))); }
    if let Some(l) = &m.language { pairs.push(("language", json::s(l))); }
    pairs.push(("types", json::array(m.types.iter().map(|s| json::s(s)).collect())));
    pairs.push(("idPrefixes", json::array(m.id_prefixes.iter().map(|s| json::s(s)).collect())));
    let resources = m.resources.iter().map(|r| {
        json::object(&[
            ("name", json::s(&r.name)),
            ("types", json::array(r.types.iter().map(|s| json::s(s)).collect())),
            ("idPrefixes", json::array(r.id_prefixes.iter().map(|s| json::s(s)).collect())),
        ])
    }).collect();
    pairs.push(("resources", json::array(resources)));
    let catalogs = m.catalogs.iter().map(catalog_to_json).collect();
    pairs.push(("catalogs", json::array(catalogs)));
    pairs.push(("behaviorHints", json::object(&[
        ("configurable", json::boolean(m.behavior_hints.configurable)),
        ("configurationRequired", json::boolean(m.behavior_hints.configuration_required)),
    ])));
    json::object(&pairs)
}

/// Minimal filesystem hook so host-check can exercise persistence in a temp dir.
pub trait AddonFs {
    fn read_file(&self, path: &str) -> Option<Vec<u8>>;
    fn write_file(&self, path: &str, data: &[u8]) -> bool;
}

pub struct Ps5Fs;

impl AddonFs for Ps5Fs {
    fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        crate::fs::read_file(path, 4 * 1024 * 1024)
    }

    fn write_file(&self, path: &str, data: &[u8]) -> bool {
        crate::fs::write_file(path, data)
    }
}

pub fn load_addons_with(fs: &impl AddonFs, path: &str) -> AddonStore {
    match fs.read_file(path) {
        Some(bytes) => AddonStore::from_json(&bytes),
        None => AddonStore::default(),
    }
}

pub fn save_addons_with(fs: &impl AddonFs, store: &AddonStore, path: &str) -> bool {
    fs.write_file(path, store.to_json().as_bytes())
}

pub fn load_addons(path: &str) -> AddonStore {
    load_addons_with(&Ps5Fs, path)
}

pub fn save_addons(store: &AddonStore, path: &str) -> bool {
    save_addons_with(&Ps5Fs, store, path)
}

/// Install an addon by fetching its manifest first; never logs the URL.
pub fn install_from_manifest(
    store: &mut AddonStore,
    base: &str,
    timeout_sec: i64,
    max_bytes: usize,
) -> Option<String> {
    let manifest = fetch_manifest(base, timeout_sec, max_bytes)?;
    let canonical = canonicalize_addon_url(base)?;
    store.install(&canonical, Some(manifest))?;
    Some(canonical)
}

// ---------------------------------------------------------------------------
// Multi-addon aggregation, dedup, source labels, built-in Usenet merge
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AddonStream {
    pub entry: StreamEntry,
    /// Short display label (e.g. "COMET", "USENET").
    pub source: String,
    /// Canonical addon base or "builtin-usenet". Never render raw.
    pub origin: String,
    pub is_builtin_usenet: bool,
}

impl AddonStream {
    pub fn display_title(&self) -> String {
        format!("[{}] {}", self.source, self.entry.title)
    }
}

pub struct StreamGroup<'a> {
    pub source: &'a str,
    pub origin: &'a str,
    pub streams: &'a [StreamItem],
}

pub fn source_label(manifest: Option<&AddonManifest>, base: &str) -> String {
    let label = manifest
        .map(|m| m.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("ADDON");
    let upper = label.to_ascii_uppercase();
    let mut out: String = upper.chars().take(14).collect();
    if out.is_empty() {
        out = String::from(net::redact_url(base));
        out.truncate(14);
    }
    out
}

/// Stream.kt: the name, and the description or else the title.
fn own_text(item: &StreamItem) -> String {
    let said = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    let below = said(&item.description).or_else(|| said(&item.title)).unwrap_or_default();
    match said(&item.name) {
        None if below.is_empty() => below,
        name => format!("{}\u{1}{}", name.unwrap_or_default(), below),
    }
}

/// Torrent results carry an info hash instead of a link.
fn torrent_item_to_entry(item: &StreamItem, default_name: &str) -> Option<StreamEntry> {
    let hash = item.info_hash.as_deref()?.trim().to_ascii_lowercase();
    if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let name = item.name.clone().unwrap_or_else(|| String::from(default_name));
    let about = item.title.clone().or_else(|| item.description.clone()).unwrap_or_default();
    let filename = item.filename.clone().unwrap_or_default();
    let first_line = about.lines().next().unwrap_or("").trim();
    let title = if !filename.is_empty() {
        filename.clone()
    } else if !first_line.is_empty() {
        String::from(first_line)
    } else {
        name.clone()
    };
    let (badge, quality_score) = streams::extract_badge_and_score(&format!("{} {}", name, title));
    let (mut size_label, mut size_mb) = streams::parse_size_mb(&about);
    if let (0, Some(bytes)) = (size_mb, item.video_size) {
        size_mb = bytes / (1024 * 1024);
        size_label = format!("{}.{:02} GB", size_mb / 1024, (size_mb % 1024) * 100 / 1024);
    }
    Some(StreamEntry {
        url: format!("torrent:{}:{}", hash, item.file_idx.map_or(-1, |i| i as i64)),
        name,
        title,
        about: own_text(item),
        badge,
        size_label,
        size_mb,
        quality_score,
        torrent: Some(TorrentRef {
            info_hash: hash,
            file_idx: item.file_idx,
            filename,
            sources: item.sources.clone(),
        }),
        ready: 0,
    })
}

fn stream_item_to_entry(item: &StreamItem, default_name: &str) -> Option<StreamEntry> {
    let url = item.url.as_deref()
        .or(item.external_url.as_deref())
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let url = match url {
        Some(u) => u,
        None => return torrent_item_to_entry(item, default_name),
    };
    let name = item.name.clone().unwrap_or_else(|| String::from(default_name));
    let title = item.title.clone()
        .or_else(|| item.description.clone())
        .unwrap_or_else(|| name.clone());
    let filename = item.filename.as_deref().unwrap_or("");
    let about = streams::quality_text(item.name.as_deref().unwrap_or(""), &title, filename);
    let (mut badge, quality_score) = streams::extract_badge_and_score(&about);
    let ready = streams::ready_mark(&name);
    if ready < 0 {
        badge.push_str(if badge.is_empty() { "NOT READY" } else { " NOT READY" });
    }
    let (mut size_label, mut size_mb) = streams::parse_size_mb(&title);
    if let (0, Some(bytes)) = (size_mb, item.video_size.filter(|&b| b > 0)) {
        size_mb = bytes / (1024 * 1024);
        size_label = format!("{}.{:02} GB", size_mb / 1024, (size_mb % 1024) * 100 / 1024);
    }
    Some(StreamEntry {
        name,
        title,
        about: own_text(item),
        url: String::from(url),
        badge,
        size_label,
        size_mb,
        quality_score,
        torrent: None,
        ready,
    })
}

pub fn aggregate_streams(groups: &[StreamGroup<'_>]) -> Vec<AddonStream> {
    let mut out = Vec::new();
    for g in groups {
        for item in g.streams {
            if let Some(entry) = stream_item_to_entry(item, g.source) {
                out.push(AddonStream {
                    entry,
                    source: String::from(g.source),
                    origin: String::from(g.origin),
                    is_builtin_usenet: false,
                });
            }
        }
    }
    dedup_addon_streams(out)
}

pub fn normalized_playback_url(url: &str) -> String {
    // Lowercase only scheme+host; preserve path/query (which can contain tokens).
    let after_scheme = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    if let Some((host, rest)) = after_scheme.split_once('/') {
        format!("{}://{}/{}",
            url.split("://").next().unwrap_or("http").to_ascii_lowercase(),
            host.to_ascii_lowercase(),
            rest)
    } else {
        format!("{}://{}",
            url.split("://").next().unwrap_or("http").to_ascii_lowercase(),
            after_scheme.to_ascii_lowercase())
    }
}

pub fn release_signature(title: &str, size_mb: u64) -> String {
    let mut sig = String::with_capacity(title.len());
    for ch in title.chars().filter(|c| c.is_ascii_alphanumeric()) {
        sig.push(ch.to_ascii_lowercase());
    }
    format!("{}:{}", sig, size_mb)
}

pub fn dedup_addon_streams(list: Vec<AddonStream>) -> Vec<AddonStream> {
    let mut urls = BTreeSet::new();
    let mut sigs = BTreeSet::new();
    let mut out = Vec::with_capacity(list.len());
    for s in list {
        let u = normalized_playback_url(&s.entry.url);
        let sig = release_signature(&s.entry.title, s.entry.size_mb);
        if urls.contains(&u) || (s.entry.size_mb > 0 && sigs.contains(&sig)) {
            continue;
        }
        urls.insert(u);
        if s.entry.size_mb > 0 {
            sigs.insert(sig);
        }
        out.push(s);
    }
    out
}

pub fn sort_addon_streams(list: &mut [AddonStream], order: SortOrder) {
    match order {
        SortOrder::SizeDesc => list.sort_by(|a, b| {
            b.entry.size_mb.cmp(&a.entry.size_mb)
                .then_with(|| b.entry.quality_score.cmp(&a.entry.quality_score))
        }),
        SortOrder::SizeAsc => list.sort_by(|a, b| {
            let am = if a.entry.size_mb == 0 { u64::MAX } else { a.entry.size_mb };
            let bm = if b.entry.size_mb == 0 { u64::MAX } else { b.entry.size_mb };
            am.cmp(&bm).then_with(|| b.entry.quality_score.cmp(&a.entry.quality_score))
        }),
        SortOrder::QualityHdr => list.sort_by(|a, b| {
            b.entry.quality_score.cmp(&a.entry.quality_score)
                .then_with(|| b.entry.size_mb.cmp(&a.entry.size_mb))
        }),
    }
}

/// Path on the built-in ps5-usenet sidecar (:8788) for movie or series streams.
pub fn builtin_usenet_path(type_name: &str, id: &str, season_episode: Option<(u16, u16)>) -> Option<String> {
    let kind = if type_name.eq_ignore_ascii_case("movie") {
        "movie"
    } else if type_name.eq_ignore_ascii_case("series") || type_name.eq_ignore_ascii_case("tv") {
        "series"
    } else {
        return None;
    };
    let id = net::percent_encode(id);
    Some(match (kind, season_episode) {
        ("series", Some((s, e))) => format!("/stream/series/{}/{}/{}.json", id, s, e),
        _ => format!("/stream/{}/{}.json", kind, id),
    })
}

/// Fetch built-in PS5 Usenet (:8788) streams, label them "USENET", dedup and sort.
/// Returns the number of built-in entries merged before dedup.
pub fn merge_builtin_usenet(
    existing: &mut Vec<AddonStream>,
    type_name: &str,
    id: &str,
    season_episode: Option<(u16, u16)>,
    order: SortOrder,
) -> usize {
    let Some(path) = builtin_usenet_path(type_name, id, season_episode) else { return 0 };
    let Some(body) = net::http_get_local(net::USENET_PORT, &path, DEFAULT_MAX_BYTES) else { return 0 };
    let entries = streams::parse_streams(&body);
    let added = entries.len();
    for entry in entries {
        existing.push(AddonStream {
            entry,
            source: String::from("USENET"),
            origin: String::from("builtin-usenet"),
            is_builtin_usenet: true,
        });
    }
    *existing = dedup_addon_streams(core::mem::take(existing));
    sort_addon_streams(existing, order);
    added
}

pub struct StreamSource {
    pub label: String,
    pub base: String,
}

/// Enabled add-ons that can answer for this title.
pub fn stream_sources(store: &AddonStore, type_name: &str, id: &str) -> Vec<StreamSource> {
    store
        .addons
        .iter()
        .filter(|a| a.enabled)
        .filter_map(|a| {
            let m = a.manifest.as_ref()?;
            if !m.supports("stream", type_name, id) {
                return None;
            }
            let label = if a.custom_name.is_empty() {
                source_label(Some(m), &a.url)
            } else {
                a.custom_name.to_uppercase().chars().take(14).collect()
            };
            Some(StreamSource { label, base: a.url.clone() })
        })
        .collect()
}

/// Enabled add-ons with subtitles for this title: name and link. The links can hold keys.
pub fn subtitle_sources(store: &AddonStore, type_name: &str, id: &str) -> Vec<(String, String)> {
    store
        .addons
        .iter()
        .filter(|a| a.enabled)
        .filter_map(|a| {
            let m = a.manifest.as_ref()?;
            // An add-on without a list of what it does would match everything.
            if m.resources.is_empty() || !(m.supports("subtitles", type_name, id) || m.supports("subtitle", type_name, id)) {
                return None;
            }
            Some((a.shown_name(), subtitles_request_url(&a.url, type_name, id)?))
        })
        .collect()
}

pub fn combine_streams(answers: &[(StreamSource, Vec<StreamItem>)], order: SortOrder) -> Vec<AddonStream> {
    let groups: Vec<StreamGroup> = answers
        .iter()
        .map(|(s, items)| StreamGroup { source: &s.label, origin: &s.base, streams: items })
        .collect();
    let mut result = aggregate_streams(&groups);
    sort_addon_streams(&mut result, order);
    result
}

/// Add-ons to ask for details: the one the title came from, then the others.
pub fn meta_sources(store: &AddonStore, first: &str, type_name: &str, id: &str) -> Vec<String> {
    let able = |a: &&InstalledAddon| a.enabled && a.manifest.as_ref().map_or(false, |m| m.supports("meta", type_name, id));
    let mut out: Vec<String> = store.addons.iter().filter(able).map(|a| a.url.clone()).collect();
    if let Some(i) = out.iter().position(|u| u == first) {
        let own = out.remove(i);
        out.insert(0, own);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_canonicalization_preserves_query() {
        let a = "https://comet.example.org/abc/manifest.json?api_key=SECRET&x=1#frag";
        let c = canonicalize_addon_url(a).unwrap();
        assert_eq!(c, "https://comet.example.org/abc?api_key=SECRET&x=1");
        assert_eq!(addon_manifest_url(&c).unwrap(), "https://comet.example.org/abc/manifest.json?api_key=SECRET&x=1");
        assert_eq!(normalize_addon_url(a).unwrap(), c.to_ascii_lowercase());
        assert_eq!(canonicalize_addon_url("stremio://v3-cinemeta.strem.io/").unwrap(), "https://v3-cinemeta.strem.io");
        assert!(canonicalize_addon_url("ftp://bad/").is_none());
        assert_eq!(loopback_proxy_path("https://x.test/a?k=1", 4), "/fetch?url=https%3A%2F%2Fx.test%2Fa%3Fk%3D1");
    }

    #[test]
    fn endpoint_builders() {
        let base = "https://addon.test/config?token=ABC";
        assert_eq!(
            catalog_request_url(base, "movie", "top", &[("search", "dune")], Some(50)).unwrap(),
            "https://addon.test/config/catalog/movie/top/search=dune&skip=50.json?token=ABC"
        );
        assert_eq!(
            meta_request_url(base, "movie", "tt0816692").unwrap(),
            "https://addon.test/config/meta/movie/tt0816692.json?token=ABC"
        );
        assert_eq!(
            stream_request_url(base, "series", "tt123").unwrap(),
            "https://addon.test/config/stream/series/tt123.json?token=ABC"
        );
    }

    #[test]
    fn manifest_resources_and_catalogs() {
        let body = br#"{
          "id":"org.test.addon","name":"Test Addon","version":"1.0.0",
          "types":["movie","series"],"idPrefixes":["tt"],
          "resources":["catalog",{"name":"stream","types":["movie"],"idPrefixes":["tt"]}],
          "catalogs":[{"type":"movie","id":"top","name":"Top","extra":[{"name":"search","isRequired":true}],"showInHome":true}],
          "behaviorHints":{"configurable":true}
        }"#;
        let m = parse_manifest(body).unwrap();
        assert_eq!(m.name, "Test Addon");
        assert_eq!(m.resources.len(), 2);
        assert!(m.supports("stream", "movie", "tt0816692"));
        assert!(!m.supports("stream", "series", "tt0816692"));
        assert!(!m.supports("stream", "movie", "kitsu:1"));
        assert!(m.supports("catalog", "series", "tt123"));
        assert!(!m.supports("catalog", "series", "anything"));
        assert_eq!(m.catalogs_for("movie").len(), 1);
        assert_eq!(m.catalogs[0].extra_required[0], "search");
        assert!(m.behavior_hints.configurable);
    }

    #[test]
    fn parses_catalog_meta_streams() {
        let cat = br#"{"metas":[{"id":"tt1","type":"movie","name":"One","poster":"https://img/1.jpg"}]}"#;
        let metas = parse_catalog_response(cat);
        assert_eq!(metas.len(), 1);
        assert_eq!(metas[0].name, "One");
        let md = br#"{"meta":{"id":"tt1","type":"movie","name":"One","genres":["Sci-Fi"],"videos":[{"id":"tt1:1:1","name":"Pilot","season":1,"episode":1}]}}"#;
        let detail = parse_meta_response(md).unwrap();
        assert_eq!(detail.genres, alloc::vec!["Sci-Fi"]);
        assert_eq!(detail.videos[0].season, Some(1));
        let st = br#"{"streams":[{"name":"ADDON","title":"Movie 2024 2160p HDR 40 GB","url":"https://cdn/x.mkv"},{"name":"BAD","infoHash":"deadbeef"}]}"#;
        let items = parse_stream_response(st);
        assert_eq!(items.len(), 2);
        assert!(stream_item_to_entry(&items[0], "X").is_some());
        assert!(stream_item_to_entry(&items[1], "X").is_none());
    }

    #[test]
    fn aggregate_dedup_sort_and_labels() {
        let items = alloc::vec![
            StreamItem { name: Some(String::from("C")), title: Some(String::from("Dune 2024 1080p 10 GB")), url: Some(String::from("https://cdn/a.mkv")), ..Default::default() },
            StreamItem { name: Some(String::from("C")), title: Some(String::from("Dune 2024 2160p HDR 80 GB")), url: Some(String::from("https://cdn/b.mkv")), ..Default::default() },
        ];
        let dup = alloc::vec![
            StreamItem { name: Some(String::from("C")), title: Some(String::from("Dune 2024 2160p HDR 80 GB")), url: Some(String::from("HTTPS://CDN/B.mkv")), ..Default::default() },
            StreamItem { name: Some(String::from("C")), title: Some(String::from("Dune 2024 1080p 10 GB")), url: Some(String::from("https://other/c.mkv")), ..Default::default() },
        ];
        let groups = alloc::vec![
            StreamGroup { source: "COMET", origin: "https://comet.test", streams: &items },
            StreamGroup { source: "TORRENTIO", origin: "https://t.test", streams: &dup },
        ];
        let mut out = aggregate_streams(&groups);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].source, "COMET");
        assert_eq!(out[0].entry.size_label, "10 GB"); // SizeDesc default
        sort_addon_streams(&mut out, SortOrder::QualityHdr);
        assert_eq!(out[0].entry.size_label, "80 GB");
        assert!(out[0].display_title().starts_with("[COMET] "));
    }

    #[test]
    fn store_json_roundtrip_and_redaction() {
        let mut store = AddonStore::default();
        let m = parse_manifest(br#"{"id":"x","name":"My Addon","version":"1","types":["movie"],"resources":["stream"]}"#).unwrap();
        store.install("https://addon.test/x/manifest.json?token=TOPSECRET", Some(m));
        assert_eq!(store.addons.len(), 1);
        assert_eq!(store.addons[0].display_label(), "My Addon");
        assert_eq!(net::redact_url(&store.addons[0].url), "https://addon.test/x?<redacted>");
        let manifestless = InstalledAddon::new(String::from("https://addon.test/x?token=TOPSECRET"), None);
        assert!(!manifestless.display_label().contains("TOPSECRET"));
        let json = store.to_json();
        let mut back = AddonStore::from_json(json.as_bytes());
        assert_eq!(back.addons.len(), 1);
        assert_eq!(back.addons[0].url, "https://addon.test/x?token=TOPSECRET");
        let url = back.addons[0].url.clone();
        assert!(back.set_enabled(url.as_str(), false));
        assert!(back.enabled_addons().is_empty());
        assert!(back.remove(url.as_str()));
        assert!(back.addons.is_empty());
    }
}
