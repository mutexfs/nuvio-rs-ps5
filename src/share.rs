//! The library, and what waits to be sent to the Nuvio account.
//!
//! The library is always readable. Changes go to the account while "Sync changes to
//! your account" is on, which it is unless turned off: only then `Outbox` gets anything.
//! The requests are the ones `SupabaseLibrarySyncRemoteDataSource.kt`,
//! `WatchProgressSyncService.kt` and `WatchedItemsSyncService.kt` make.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::json::{self, Value};

const MAX_ITEMS: usize = 5000;
const MAX_OPS: usize = 500;
/// Rows per request.
const BATCH: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedItem {
    pub id: String,
    /// As the account wrote it: "movie", "series", "anime"...
    pub kind: String,
    pub name: String,
    pub poster: String,
    pub background: String,
    pub description: String,
    pub release: String,
    pub rating: String,
    pub genres: Vec<String>,
    /// Unix milliseconds.
    pub added: i64,
    /// Saved here and not in the account (yet).
    pub local: bool,
}

impl SavedItem {
    pub fn series(&self) -> bool {
        self.kind.eq_ignore_ascii_case("series") || self.kind.eq_ignore_ascii_case("tv")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibrarySort {
    Newest,
    Oldest,
    TitleAz,
    TitleZa,
}

impl LibrarySort {
    pub const ALL: [LibrarySort; 4] = [LibrarySort::Newest, LibrarySort::Oldest, LibrarySort::TitleAz, LibrarySort::TitleZa];

    pub fn label(self) -> &'static str {
        match self {
            LibrarySort::Newest => "Added, newest first",
            LibrarySort::Oldest => "Added, oldest first",
            LibrarySort::TitleAz => "Title A-Z",
            LibrarySort::TitleZa => "Title Z-A",
        }
    }
}

pub const LIBRARY_TYPES: [&str; 3] = ["All", "Movies", "Series"];

#[derive(Clone, Debug, Default)]
pub struct Library {
    path: String,
    pub items: Vec<SavedItem>,
    /// Removed here while sharing was off: stays away although the account has it.
    hidden: Vec<(String, String)>,
}

impl Library {
    pub fn load(path: String) -> Self {
        let body = crate::fs::read_file(&path, 8 * 1024 * 1024).unwrap_or_default();
        let v = json::parse_bytes(&body).unwrap_or(Value::Null);
        let hidden = list(&v, "hidden").iter().map(|h| (text(h, "id"), text(h, "kind"))).collect();
        Self { path, items: list(&v, "items").iter().filter_map(item_from).collect(), hidden }
    }

    pub fn save(&self) -> bool {
        let hidden = self.hidden.iter().map(|(i, k)| json::object(&[("id", json::s(i)), ("kind", json::s(k))])).collect();
        let all = json::object(&[("items", json::array(self.items.iter().map(item_value).collect())), ("hidden", json::array(hidden))]);
        !self.path.is_empty() && crate::fs::write_file_str(&self.path, &json::to_string(&all))
    }

    pub fn has(&self, id: &str) -> bool {
        self.items.iter().any(|i| i.id == id)
    }

    pub fn add(&mut self, mut item: SavedItem) {
        self.hidden.retain(|(i, _)| *i != item.id);
        self.items.retain(|i| i.id != item.id);
        item.local = true;
        self.items.insert(0, item);
        self.items.truncate(MAX_ITEMS);
    }

    /// `shared`: the account is told too, so nothing has to be hidden here.
    pub fn remove(&mut self, id: &str, shared: bool) -> Option<SavedItem> {
        let at = self.items.iter().position(|i| i.id == id)?;
        let item = self.items.remove(at);
        if !shared && !item.local {
            self.hidden.push((item.id.clone(), item.kind.clone()));
        }
        Some(item)
    }

    /// What the account has, plus what only this PS5 knows.
    pub fn merge(&mut self, remote: Vec<SavedItem>, waiting: &Outbox) {
        let mine: Vec<SavedItem> = core::mem::take(&mut self.items).into_iter().filter(|i| i.local).collect();
        let gone = |i: &SavedItem| {
            self.hidden.iter().any(|(id, k)| *id == i.id && *k == i.kind)
                || waiting.ops.iter().any(|o| o.what == What::Unsave && o.item.id == i.id && o.item.kind == i.kind)
        };
        let mut all: Vec<SavedItem> = remote.into_iter().filter(|i| !i.id.is_empty() && !gone(i)).collect();
        for m in mine {
            if !all.iter().any(|i| i.id == m.id) {
                all.push(m);
            }
        }
        all.truncate(MAX_ITEMS);
        self.items = all;
    }

    /// 0 all, 1 films, 2 series.
    pub fn view(&self, kind: usize, sort: LibrarySort) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.items.len()).filter(|&i| kind == 0 || self.items[i].series() == (kind == 2)).collect();
        let name = |i: usize| self.items[i].name.to_lowercase();
        match sort {
            LibrarySort::Newest => out.sort_by(|&a, &b| self.items[b].added.cmp(&self.items[a].added)),
            LibrarySort::Oldest => out.sort_by(|&a, &b| self.items[a].added.cmp(&self.items[b].added)),
            LibrarySort::TitleAz => out.sort_by_cached_key(|&i| name(i)),
            LibrarySort::TitleZa => {
                out.sort_by_cached_key(|&i| name(i));
                out.reverse();
            }
        }
        out
    }
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or(&[])
}

fn text(v: &Value, key: &str) -> String {
    String::from(v.get(key).and_then(Value::as_str).unwrap_or(""))
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1e15) as i64
}

fn item_value(i: &SavedItem) -> Value {
    json::object(&[
        ("id", json::s(&i.id)),
        ("kind", json::s(&i.kind)),
        ("name", json::s(&i.name)),
        ("poster", json::s(&i.poster)),
        ("background", json::s(&i.background)),
        ("description", json::s(&i.description)),
        ("release", json::s(&i.release)),
        ("rating", json::s(&i.rating)),
        ("genres", json::array(i.genres.iter().map(|g| json::s(g)).collect())),
        ("added", json::num(i.added as f64)),
        ("local", json::boolean(i.local)),
    ])
}

fn item_from(v: &Value) -> Option<SavedItem> {
    let id = text(v, "id");
    if id.is_empty() {
        return None;
    }
    Some(SavedItem {
        id,
        kind: text(v, "kind"),
        name: text(v, "name"),
        poster: text(v, "poster"),
        background: crate::models::normalize_image_url(&text(v, "background")),
        description: text(v, "description"),
        release: text(v, "release"),
        rating: text(v, "rating"),
        genres: list(v, "genres").iter().filter_map(Value::as_str).map(String::from).collect(),
        added: int(v, "added"),
        local: v.get("local").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// One page of `sync_pull_library`. `None` when the answer is not a list.
/// The add-on address in a row can hold a key, so it is left out.
pub fn parse_remote(body: &[u8]) -> Option<Vec<SavedItem>> {
    let v = json::parse_bytes(body).ok()?;
    Some(
        v.as_array()?
            .iter()
            .map(|r| SavedItem {
                id: text(r, "content_id"),
                kind: text(r, "content_type"),
                name: text(r, "name"),
                poster: crate::models::normalize_image_url(&text(r, "poster")),
                background: crate::models::normalize_image_url(&text(r, "background")),
                description: text(r, "description"),
                release: text(r, "release_info"),
                rating: r.get("imdb_rating").and_then(Value::as_f64).filter(|n| *n > 0.0).map_or_else(String::new, |n| format!("{:.1}", n)),
                genres: list(r, "genres").iter().filter_map(Value::as_str).map(String::from).collect(),
                added: int(r, "added_at"),
                local: false,
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Waiting to be sent
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum What {
    #[default]
    Save,
    Unsave,
    Progress,
    Watched,
    /// Taken off Continue Watching.
    Forget,
}

const NAMES: [(What, &str); 5] =
    [(What::Save, "save"), (What::Unsave, "unsave"), (What::Progress, "progress"), (What::Watched, "watched"), (What::Forget, "forget")];

/// `item` carries the id, type and name for every kind; the rest only for `Save`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Op {
    pub seq: u32,
    pub what: What,
    pub item: SavedItem,
    pub video: String,
    pub season: u16,
    pub episode: u16,
    pub pos_ms: i64,
    pub dur_ms: i64,
    /// Unix milliseconds.
    pub at: i64,
}

impl Op {
    fn episode_of(&self) -> bool {
        self.season > 0 || self.episode > 0
    }

    /// `WatchProgressRepositoryImpl.progressKey`
    pub fn progress_key(&self) -> String {
        if self.episode_of() { format!("{}_s{}e{}", self.item.id, self.season, self.episode) } else { self.item.id.clone() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Outbox {
    path: String,
    next: u32,
    pub ops: Vec<Op>,
}

impl Outbox {
    pub fn load(path: String) -> Self {
        let body = crate::fs::read_file(&path, 4 * 1024 * 1024).unwrap_or_default();
        let v = json::parse_bytes(&body).unwrap_or(Value::Null);
        let mut me = Self { path, next: 1, ops: Vec::new() };
        for o in v.as_array().unwrap_or(&[]) {
            let kind = text(o, "what");
            let what = NAMES.iter().find(|(_, n)| *n == kind);
            if let (Some((what, _)), Some(item)) = (what, o.get("item").and_then(item_from)) {
                me.push(Op {
                    seq: 0,
                    what: *what,
                    item,
                    video: text(o, "video"),
                    season: int(o, "season").min(9999) as u16,
                    episode: int(o, "episode").min(9999) as u16,
                    pos_ms: int(o, "pos"),
                    dur_ms: int(o, "dur"),
                    at: int(o, "at"),
                });
            }
        }
        me
    }

    pub fn save(&self) -> bool {
        let rows = self
            .ops
            .iter()
            .map(|o| {
                json::object(&[
                    ("what", json::s(NAMES.iter().find(|(w, _)| *w == o.what).map_or("", |(_, n)| *n))),
                    ("item", item_value(&o.item)),
                    ("video", json::s(&o.video)),
                    ("season", json::num(o.season as f64)),
                    ("episode", json::num(o.episode as f64)),
                    ("pos", json::num(o.pos_ms as f64)),
                    ("dur", json::num(o.dur_ms as f64)),
                    ("at", json::num(o.at as f64)),
                ])
            })
            .collect();
        !self.path.is_empty() && crate::fs::write_file_str(&self.path, &json::to_string(&json::array(rows)))
    }

    /// The newest word on the same thing replaces the older one.
    pub fn push(&mut self, mut op: Op) {
        self.ops.retain(|o| {
            let same = o.item.id == op.item.id;
            let same_ep = same && (o.season, o.episode) == (op.season, op.episode);
            !match op.what {
                What::Save | What::Unsave => same && matches!(o.what, What::Save | What::Unsave),
                What::Progress => same_ep && o.what == What::Progress || same && o.what == What::Forget,
                What::Watched => same_ep && o.what == What::Watched,
                What::Forget => same && matches!(o.what, What::Progress | What::Forget),
            }
        });
        self.next = self.next.wrapping_add(1).max(1);
        op.seq = self.next;
        self.ops.push(op);
        if self.ops.len() > MAX_OPS {
            self.ops.remove(0);
        }
    }

    /// Drops what arrived. Something changed again since then has a new number and stays.
    pub fn sent(&mut self, seqs: &[u32]) {
        self.ops.retain(|o| !seqs.contains(&o.seq));
    }
}

pub struct Request {
    pub path: &'static str,
    pub body: String,
    pub seqs: Vec<u32>,
}

/// The requests for everything except `Forget`, which has to look first.
pub fn requests(ops: &[Op], profile: u32, client: &str) -> Vec<Request> {
    let mut out = Vec::new();
    for (what, path, field, row) in [
        (What::Unsave, "sync_delete_library_items", "p_keys", unsave_row as fn(&Op) -> Value),
        (What::Save, "sync_push_library_items", "p_items", save_row),
        (What::Progress, "sync_push_watch_progress", "p_entries", progress_row),
        (What::Watched, "sync_push_watched_items", "p_items", watched_row),
    ] {
        let mine: Vec<&Op> = ops.iter().filter(|o| o.what == what).collect();
        for part in mine.chunks(BATCH) {
            out.push(Request {
                path,
                body: envelope(field, part.iter().map(|o| row(o)).collect(), profile, client),
                seqs: part.iter().map(|o| o.seq).collect(),
            });
        }
    }
    out
}

fn envelope(field: &str, rows: Vec<Value>, profile: u32, client: &str) -> String {
    json::to_string(&json::object(&[(field, json::array(rows)), ("p_profile_id", json::num(profile as f64)), ("p_origin_client_id", json::s(client))]))
}

/// The request that takes positions out of the account.
pub fn forget_request(keys: &[String], profile: u32, client: &str) -> String {
    envelope("p_keys", keys.iter().map(|k| json::s(k)).collect(), profile, client)
}

fn or_null(s: &str) -> Value {
    if s.is_empty() { Value::Null } else { json::s(s) }
}

fn unsave_row(o: &Op) -> Value {
    json::object(&[("content_id", json::s(&o.item.id)), ("content_type", json::s(&o.item.kind))])
}

fn save_row(o: &Op) -> Value {
    let i = &o.item;
    json::object(&[
        ("content_id", json::s(&i.id)),
        ("content_type", json::s(&i.kind)),
        ("name", json::s(&i.name)),
        ("poster", or_null(&i.poster)),
        ("poster_shape", json::s("POSTER")),
        ("background", or_null(&i.background)),
        ("description", or_null(&i.description)),
        ("release_info", or_null(&i.release)),
        ("imdb_rating", i.rating.parse::<f64>().ok().filter(|n| n.is_finite()).map_or(Value::Null, json::num)),
        ("genres", json::array(i.genres.iter().map(|g| json::s(g)).collect())),
        // Add-on addresses can hold keys. The TV finds the details without it.
        ("addon_base_url", Value::Null),
        ("added_at", json::num(i.added as f64)),
    ])
}

fn progress_row(o: &Op) -> Value {
    let key = o.progress_key();
    let mut row = alloc::vec![
        ("content_id", json::s(&o.item.id)),
        ("content_type", json::s(&o.item.kind)),
        ("video_id", json::s(if o.video.is_empty() { &o.item.id } else { &o.video })),
    ];
    if o.episode_of() {
        row.push(("season", json::num(o.season as f64)));
        row.push(("episode", json::num(o.episode as f64)));
    }
    row.push(("position", json::num(o.pos_ms as f64)));
    row.push(("duration", json::num(o.dur_ms as f64)));
    row.push(("last_watched", json::num(o.at as f64)));
    row.push(("progress_key", json::s(&key)));
    json::object(&row)
}

fn watched_row(o: &Op) -> Value {
    let n = |v: u16| if o.episode_of() { json::num(v as f64) } else { Value::Null };
    json::object(&[
        ("content_id", json::s(&o.item.id)),
        ("content_type", json::s(&o.item.kind)),
        ("title", json::s(&o.item.name)),
        ("season", n(o.season)),
        ("episode", n(o.episode)),
        ("watched_at", json::num(o.at as f64)),
    ])
}
