//! Catalog rules and paging, translated from Nuvio Android TV
//! (`CatalogDescriptorExtensions.kt`, `HomeViewModelCatalogUtils.kt`, `SearchViewModel.kt`).
//! No networking here: main.rs downloads, this module decides what to ask for
//! and turns answers into titles.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::addons::{AddonStore, CatalogDescriptor, MetaPreview};
use crate::json;
use crate::models::{self, MediaType, MetaItem};
use crate::net;

const DEFAULT_SKIP_STEP: u32 = 100;
/// Titles kept in memory across all rows. Posters are cached separately.
pub const MAX_METAS: usize = 8000;
/// Longest single row; more titles are one Discover page away.
pub const MAX_ROW: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogRef {
    /// Add-on base URL. May hold a key: never log or draw it.
    pub base: String,
    pub addon_name: String,
    pub type_name: String,
    pub id: String,
    pub name: String,
    pub genres: Vec<String>,
    pub genre_required: bool,
    pub supports_skip: bool,
    pub skip_step: u32,
    pub on_home: bool,
    pub in_discover: bool,
    pub searchable: bool,
}

impl CatalogRef {
    /// "Popular - Movie", as CatalogRowSection writes it.
    pub fn row_title(&self) -> String {
        let mut name = capitalize(&self.name);
        if name.is_empty() {
            name = self.addon_name.clone();
        }
        format!("{} - {}", name, type_label(&self.type_name))
    }
}

/// Cinemeta's own list of a kind, for lookups that belong to no add-on row.
pub fn cinemeta(kind: &str) -> CatalogRef {
    CatalogRef {
        base: String::from(crate::addons::DEFAULT_ADDON_URL),
        addon_name: String::from("Cinemeta"),
        type_name: String::from(kind),
        id: String::from("top"),
        ..CatalogRef::default()
    }
}

pub fn capitalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.trim().chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub fn type_label(type_name: &str) -> String {
    match type_name.to_ascii_lowercase().as_str() {
        "movie" => String::from("Movie"),
        "series" => String::from("Series"),
        _ => capitalize(type_name),
    }
}

/// Only movies and series can be opened; live TV and channels are left out.
pub fn media_type(item_type: &str, catalog_type: &str) -> Option<MediaType> {
    let t = if item_type.is_empty() { catalog_type } else { item_type };
    match t.to_ascii_lowercase().as_str() {
        "movie" | "anime.movie" => Some(MediaType::Movie),
        "series" | "anime" | "anime.series" | "show" => Some(MediaType::Series),
        _ => None,
    }
}

fn supports(c: &CatalogDescriptor, name: &str) -> bool {
    c.extra.iter().any(|e| e.name.eq_ignore_ascii_case(name))
        || c.extra_supported.iter().any(|e| e.eq_ignore_ascii_case(name))
        || c.extra_required.iter().any(|e| e.eq_ignore_ascii_case(name))
}

fn only_requires(c: &CatalogDescriptor, allowed: &[&str]) -> bool {
    c.extra_required.iter().all(|r| allowed.iter().any(|a| r.eq_ignore_ascii_case(a)))
}

fn skip_step(c: &CatalogDescriptor) -> u32 {
    if let Some(p) = c.page_size.filter(|&p| p > 0) {
        return p;
    }
    let mut steps: Vec<u32> = c
        .extra
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("skip"))
        .map(|e| e.options.iter().filter_map(|o| o.trim().parse().ok()).collect())
        .unwrap_or_default();
    steps.sort_unstable();
    steps.dedup();
    steps.windows(2).map(|w| w[1] - w[0]).min().unwrap_or(DEFAULT_SKIP_STEP)
}

/// Every usable catalog of the enabled add-ons, in add-on and manifest order.
pub fn list_catalogs(store: &AddonStore) -> Vec<CatalogRef> {
    let mut out = Vec::new();
    for addon in store.addons.iter().filter(|a| a.enabled) {
        let manifest = match &addon.manifest {
            Some(m) => m,
            None => continue,
        };
        for c in &manifest.catalogs {
            let live = ["tv", "channel", "events"].iter().any(|t| c.type_name.eq_ignore_ascii_case(t));
            if live || c.id.is_empty() || c.type_name.is_empty() {
                continue;
            }
            let genre = c.extra.iter().find(|e| e.name.eq_ignore_ascii_case("genre"));
            let genres = genre.map(|g| g.options.clone()).unwrap_or_default();
            let genre_required = c.extra_required.iter().any(|r| r.eq_ignore_ascii_case("genre"));
            let r = CatalogRef {
                base: addon.url.clone(),
                addon_name: addon.shown_name(),
                type_name: c.type_name.clone(),
                id: c.id.clone(),
                name: c.name.clone(),
                on_home: c.extra_required.is_empty() && !c.home_hidden,
                in_discover: only_requires(c, &["genre"]) && (!genre_required || !genres.is_empty()),
                searchable: supports(c, "search") && only_requires(c, &["search"]),
                supports_skip: supports(c, "skip"),
                skip_step: skip_step(c),
                genres,
                genre_required,
            };
            if r.on_home || r.in_discover || r.searchable {
                out.push(r);
            }
        }
    }
    out
}

fn to_meta(p: &MetaPreview, cat: &CatalogRef) -> Option<MetaItem> {
    if p.id.is_empty() {
        return None;
    }
    let mut m = MetaItem::empty();
    m.media_type = media_type(&p.type_name, &cat.type_name)?;
    m.id = p.id.clone();
    m.name = if p.name.is_empty() { p.id.clone() } else { p.name.clone() };
    m.description = p.description.clone().unwrap_or_default();
    m.poster = models::normalize_image_url(p.poster.as_deref().unwrap_or(""));
    m.background = models::normalize_image_url(p.background.as_deref().unwrap_or(""));
    m.logo = models::normalize_logo_url(p.logo.as_deref().unwrap_or(""));
    if m.logo.is_empty() && m.id.starts_with("tt") {
        m.logo = models::metahub_logo_url(&m.id);
    }
    m.year = models::parse_year(p.release_info.as_deref().unwrap_or(""), 0);
    m.rating = p.release_info.clone().unwrap_or_default();
    m.imdb_rating = p.imdb_rating.clone().unwrap_or_default();
    m.genres = p.genres.clone();
    m.addon_name = if cat.addon_name.is_empty() { net::redact_url(&cat.base) } else { cat.addon_name.clone() };
    m.addon_base = cat.base.clone();
    m.catalog_id = cat.id.clone();
    m.catalog_name = cat.name.clone();
    Some(m)
}

/// Adds the titles of one answer to `metas` and returns their positions, in
/// catalog order and without repeats. Known titles are reused, never moved, so
/// positions held by open screens stay valid.
pub fn merge(metas: &mut Vec<MetaItem>, previews: &[MetaPreview], cat: &CatalogRef, max: usize) -> Vec<usize> {
    merge_as(metas, previews, cat, max, false)
}

fn merge_as(metas: &mut Vec<MetaItem>, previews: &[MetaPreview], cat: &CatalogRef, max: usize, saved: bool) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for p in previews {
        if out.len() >= max {
            break;
        }
        let meta = match to_meta(p, cat) {
            Some(m) => MetaItem { saved, ..m },
            None => continue,
        };
        let known = metas.iter().position(|m| m.media_type == meta.media_type && m.id == meta.id);
        let idx = match known {
            Some(i) => {
                if metas[i].saved && !meta.saved {
                    metas[i] = meta;
                }
                i
            }
            None if metas.len() < MAX_METAS => {
                metas.push(meta);
                metas.len() - 1
            }
            None => continue,
        };
        if !out.contains(&idx) {
            out.push(idx);
        }
    }
    out
}

// -- Home as it was the last time -------------------------------------------

/// Titles kept of each row; the rest comes with the add-on's answer.
const SAVED_TITLES: usize = 40;

impl CatalogRef {
    /// Tells rows apart in the file. A number, because the add-on link can hold a key.
    pub fn tag(&self) -> String {
        let mut h: u64 = 1469598103934665603;
        for b in self.base.bytes().chain(*b"\n").chain(self.type_name.bytes()).chain(*b"\n").chain(self.id.bytes()) {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        format!("{:016x}", h)
    }
}

pub fn rows_to_json(rows: &[(String, Vec<&MetaItem>)]) -> String {
    let title = |m: &&MetaItem| {
        json::object(&[
            ("id", json::s(&m.id)),
            ("type", json::s(if m.media_type == MediaType::Series { "series" } else { "movie" })),
            ("name", json::s(&m.name)),
            ("poster", json::s(&m.poster)),
            ("background", json::s(&m.background)),
            ("logo", json::s(&m.logo)),
            ("description", json::s(&m.description)),
            ("releaseInfo", json::s(&m.rating)),
            ("imdbRating", json::s(&m.imdb_rating)),
            ("genres", json::array(m.genres.iter().map(|g| json::s(g)).collect())),
        ])
    };
    let rows = rows
        .iter()
        .map(|(tag, titles)| json::object(&[("row", json::s(tag)), ("metas", json::array(titles.iter().take(SAVED_TITLES).map(title).collect()))]))
        .collect();
    json::to_string(&json::object(&[("rows", json::array(rows))]))
}

/// Rows by tag. A damaged file gives none, and Home waits for the add-ons.
pub fn rows_from_json(body: &[u8]) -> Vec<(String, Vec<MetaPreview>)> {
    let v = match json::parse_bytes(body) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    v.get("rows")
        .and_then(|r| r.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|r| Some((String::from(r.get("row")?.as_str()?), crate::addons::previews(r.get("metas")?))))
                .collect()
        })
        .unwrap_or_default()
}

pub fn merge_saved(metas: &mut Vec<MetaItem>, previews: &[MetaPreview], cat: &CatalogRef) -> Vec<usize> {
    merge_as(metas, previews, cat, MAX_ROW, true)
}
