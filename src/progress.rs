//! Watch progress: resume points and the Continue Watching row.
//! What was watched here is kept on this PS5, one file per account and profile.
//! What was watched elsewhere comes from the Nuvio account (read-only) and is
//! merged the way `HomeViewModelContinueWatching.kt` does it: titles in progress,
//! then the next episode after the furthest one watched.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::account::{parse_time, WatchData, WatchRow};
use crate::addons::MetaDetail;
use crate::json::{self, Value};

const MAX_ENTRIES: usize = 80;
const MAX_NEXT_UP: usize = 32; // CW_MAX_NEXT_UP_LOOKUPS
/// Shorter views are not worth resuming.
const MIN_POS_MS: i64 = 30_000;
pub const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub series: bool,
    pub name: String,
    pub poster: String,
    pub background: String,
    pub logo: String,
    pub base: String,
    pub season: u16,
    pub episode: u16,
    pub ep_title: String,
    pub pos_ms: i64,
    /// 0 for an episode that is up next but not started.
    pub dur_ms: i64,
    /// Last watched, Unix milliseconds.
    pub updated: i64,
    /// Known only from the account; goes away when it does there.
    pub remote: bool,
    /// Last watched episode this "next up" was worked out from.
    pub seed: (u16, u16),
    /// `season`/`episode` are still the watched ones: the next one is looked up.
    pub pending: bool,
    /// Air date of a next episode, as the add-on wrote it.
    pub released: String,
}

impl Entry {
    pub fn fraction(&self) -> f32 {
        if self.dur_ms > 0 { (self.pos_ms as f32 / self.dur_ms as f32).clamp(0.0, 1.0) } else { 0.0 }
    }

    pub fn visible(&self) -> bool {
        !self.name.is_empty() && !self.pending
    }

    /// `canMarkWatched`: started, or an episode that is out.
    pub fn can_mark(&self, now: i64) -> bool {
        self.dur_ms > 0 || self.aired_ms().map_or(self.seed == (0, 0), |t| t <= now)
    }

    fn aired_ms(&self) -> Option<i64> {
        day_ms(&self.released)
    }

    /// A new episode since the last watch, unless the show was left long ago.
    fn is_release_alert(&self, now: i64) -> bool {
        self.dur_ms == 0
            && self.seed != (0, 0)
            && self.aired_ms().map_or(false, |t| t <= now && t > self.updated && now - t < 60 * DAY_MS)
    }

    fn sort_time(&self, now: i64) -> i64 {
        if self.is_release_alert(now) { self.aired_ms().unwrap_or(self.updated) } else { self.updated }
    }

    /// Text of the corner badge.
    pub fn badge(&self, now: i64) -> String {
        if self.dur_ms > 0 {
            let m = ((self.dur_ms - self.pos_ms).max(0) / 60_000).max(1);
            return if m >= 60 { format!("{}h {}m left", m / 60, m % 60) } else { format!("{}m left", m) };
        }
        if self.is_release_alert(now) {
            return String::from(if self.season != self.seed.0 { "New Season" } else { "New Episode" });
        }
        match self.aired_ms() {
            Some(t) if t > now && now > 0 => match t / DAY_MS - now / DAY_MS {
                0 => String::from("Airs Today"),
                1 => String::from("Airs Tomorrow"),
                n if n <= 14 => format!("Airs in {} Days", n),
                _ => format!("Airs {}", self.released.get(..10).unwrap_or("")),
            },
            None if self.seed != (0, 0) => String::from("Upcoming"),
            _ => String::from("Next Up"),
        }
    }
}

/// Start of the day in `2026-12-28...`, Unix milliseconds.
pub fn day_ms(s: &str) -> Option<i64> {
    parse_time(&format!("{}T00:00:00", s.get(..10)?)).map(|t| t * 1000)
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    path: String,
    /// Most recent first, one per title.
    pub entries: Vec<Entry>,
    /// Titles finished here, so an older position in the account stays away.
    done: Vec<(String, i64)>,
}

impl Progress {
    pub fn load(email: &str, profile: u32) -> Self {
        let mut h: u32 = 2166136261;
        for b in email.bytes() {
            h = (h ^ b as u32).wrapping_mul(16777619);
        }
        let path = format!("/data/nuvio-rs/progress_{:08x}_{}.json", h, profile);
        let body = crate::fs::read_file(&path, 1024 * 1024).unwrap_or_default();
        Self { path, entries: parse(&body), done: parse_done(&body) }
    }

    /// The file with the picked sources and tracks lies next to this one.
    pub fn choices_path(&self) -> String {
        self.path.replace("/progress_", "/choices_")
    }

    /// The same for the library and what waits to be sent.
    pub fn beside(&self, what: &str) -> String {
        self.path.replace("/progress_", &format!("/{}_", what))
    }

    pub fn save(&self) -> bool {
        let done = self
            .done
            .iter()
            .map(|(id, at)| json::object(&[("id", json::s(id)), ("at", json::num(*at as f64))]))
            .collect();
        let all = json::object(&[("entries", entries_value(&self.entries)), ("done", json::array(done))]);
        !self.path.is_empty() && crate::fs::write_file_str(&self.path, &json::to_string(&all))
    }

    pub fn find(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Where to continue this exact movie or episode, 0 for the start.
    pub fn resume_ms(&self, id: &str, season: u16, episode: u16) -> i64 {
        self.find(id)
            .filter(|e| !e.pending && (!e.series || (e.season == season && e.episode == episode)))
            .map_or(0, |e| e.pos_ms)
    }

    /// Stores where playback stopped. A finished title leaves the row, or moves
    /// on to its `next` episode. Returns true when something changed.
    pub fn record(&mut self, mut e: Entry, ended: bool, next: Option<(u16, u16, String, String)>) -> bool {
        let finished = ended || (e.dur_ms > 0 && e.pos_ms >= e.dur_ms / 100 * 92);
        if !finished && e.pos_ms < MIN_POS_MS {
            return false;
        }
        self.entries.retain(|x| x.id != e.id);
        self.done.retain(|(id, _)| *id != e.id);
        if finished {
            match next {
                Some((s, n, title, released)) => {
                    // With a date the card can say when it airs, and later that it is new.
                    if day_ms(&released).is_some() {
                        e.seed = (e.season, e.episode);
                    }
                    e.released = released;
                    e.season = s;
                    e.episode = n;
                    e.ep_title = title;
                    e.pos_ms = 0;
                    e.dur_ms = 0;
                }
                None => {
                    self.done.insert(0, (e.id, e.updated));
                    self.done.truncate(200);
                    return true;
                }
            }
        }
        self.entries.insert(0, e);
        self.entries.truncate(MAX_ENTRIES);
        true
    }

    /// Takes a title off the row. An older position in the account stays away too.
    pub fn remove(&mut self, id: &str, now: i64) {
        self.entries.retain(|e| e.id != id);
        self.done.retain(|(d, _)| d != id);
        self.done.insert(0, (String::from(id), now));
        self.done.truncate(200);
    }

    /// Finished by hand. A series moves on once its next episode is looked up.
    pub fn mark_watched(&mut self, id: &str, now: i64) {
        match self.entries.iter_mut().find(|e| e.id == id) {
            Some(e) if e.series && e.season > 0 => {
                e.seed = (e.season, e.episode);
                e.pending = true;
                e.remote = false;
                e.pos_ms = 0;
                e.dur_ms = 0;
                e.updated = now;
                e.ep_title.clear();
                e.released.clear();
            }
            _ => self.remove(id, now),
        }
    }

    /// Brings in what the account knows. The newer side wins per title.
    pub fn merge(&mut self, w: &WatchData, now: i64) {
        for e in self.entries.iter_mut().filter(|e| e.updated == 0) {
            e.updated = now;
        }
        let mut newest: BTreeMap<&str, &WatchRow> = BTreeMap::new();
        for r in w.progress.iter().filter(|r| !r.id.is_empty() && !r.completed() && r.pos_ms > 0) {
            let cur = newest.entry(&r.id).or_insert(r);
            if r.at > cur.at {
                *cur = r;
            }
        }
        let mut furthest: BTreeMap<&str, &WatchRow> = BTreeMap::new();
        for r in w.watched.iter().filter(|r| !r.id.is_empty() && r.series && r.season > 0 && !newest.contains_key(r.id.as_str())) {
            let cur = furthest.entry(&r.id).or_insert(r);
            if (r.season, r.episode, r.at) > (cur.season, cur.episode, cur.at) {
                *cur = r;
            }
        }
        let mut seeds: Vec<&WatchRow> = furthest.into_values().collect();
        seeds.sort_by(|a, b| b.at.cmp(&a.at));
        seeds.truncate(MAX_NEXT_UP);

        let old = core::mem::take(&mut self.entries);
        let rows = newest.into_values().map(|r| (r, false)).chain(seeds.into_iter().map(|r| (r, true)));
        for (r, seed) in rows {
            if self.done.iter().any(|(id, at)| *id == r.id && *at >= r.at) {
                continue;
            }
            let have = old.iter().find(|e| e.id == r.id);
            if let Some(h) = have.filter(|h| !h.remote && h.updated >= r.at) {
                self.entries.push(h.clone());
                continue;
            }
            let mut e = have.cloned().unwrap_or_default();
            if seed && e.seed == (r.season, r.episode) && !e.pending && e.dur_ms == 0 {
                e.updated = r.at;
                self.entries.push(e);
                continue;
            }
            if (e.season, e.episode) != (r.season, r.episode) || seed {
                e.ep_title.clear();
            }
            e.id = r.id.clone();
            e.series = r.series;
            e.season = r.season;
            e.episode = r.episode;
            e.updated = r.at;
            e.remote = true;
            e.pending = seed;
            e.released.clear();
            e.seed = if seed { (r.season, r.episode) } else { (0, 0) };
            e.pos_ms = if seed { 0 } else { r.pos_ms };
            e.dur_ms = if seed { 0 } else { r.dur_ms.max(1) };
            self.entries.push(e);
        }
        for e in old {
            if !e.remote && !self.entries.iter().any(|x| x.id == e.id) {
                self.entries.push(e);
            }
        }
        self.sort(now);
        self.entries.truncate(MAX_ENTRIES);
    }

    fn sort(&mut self, now: i64) {
        self.entries.sort_by(|a, b| b.sort_time(now).cmp(&a.sort_time(now)));
    }

    /// Titles whose name or next episode still has to be looked up.
    pub fn unresolved(&self) -> Vec<(String, bool, String)> {
        self.entries.iter().filter(|e| !e.visible()).map(|e| (e.id.clone(), e.series, e.base.clone())).collect()
    }

    /// Fills in an entry from its details page.
    pub fn resolve(&mut self, id: &str, m: &MetaDetail, now: i64) {
        let i = match self.entries.iter().position(|e| e.id == id) {
            Some(i) => i,
            None => return,
        };
        let e = &mut self.entries[i];
        let image = |v: &Option<String>| v.as_deref().map(crate::models::normalize_image_url).unwrap_or_default();
        e.name = m.name.clone();
        e.poster = image(&m.poster);
        e.background = image(&m.background);
        e.logo = crate::models::normalize_logo_url(m.logo.as_deref().unwrap_or(""));
        if e.pending {
            match next_after(m, e.season, e.episode, now) {
                Some((s, n, title, released)) => {
                    e.season = s;
                    e.episode = n;
                    e.ep_title = title;
                    e.released = released;
                    e.pending = false;
                }
                // Everything is watched.
                None => {
                    let e = self.entries.remove(i);
                    if !e.remote {
                        self.remove(&e.id, e.updated);
                    }
                    return;
                }
            }
        } else if e.series && e.ep_title.is_empty() {
            let hit = m.videos.iter().find(|v| v.season == Some(e.season) && v.episode == Some(e.episode));
            e.ep_title = hit.and_then(|v| v.name.clone()).unwrap_or_default();
        }
        self.sort(now);
    }
}

/// `resolveNextUpVideoFromMeta`: the next episode, also when it has yet to air.
/// A new season only counts once it is out or less than a week away.
fn next_after(m: &MetaDetail, season: u16, episode: u16, now: i64) -> Option<(u16, u16, String, String)> {
    let mut eps: Vec<(u16, u16, &crate::addons::MetaVideo)> = m
        .videos
        .iter()
        .filter_map(|v| Some((v.season?, v.episode?, v)))
        .filter(|(s, _, _)| *s != 0)
        .collect();
    eps.sort_by_key(|(s, e, _)| (*s, *e));
    let at = eps.iter().position(|(s, e, _)| (*s, *e) == (season, episode))?;
    let next = eps[at + 1..].iter().find(|(s, _, v)| {
        *s == season || v.released.as_deref().and_then(day_ms).map_or(false, |t| t <= now + 7 * DAY_MS)
    })?;
    Some((next.0, next.1, next.2.name.clone().unwrap_or_default(), next.2.released.clone().unwrap_or_default()))
}

fn entries_value(entries: &[Entry]) -> Value {
    let list = entries
        .iter()
        .map(|e| {
            json::object(&[
                ("id", json::s(&e.id)),
                ("series", json::boolean(e.series)),
                ("name", json::s(&e.name)),
                ("poster", json::s(&e.poster)),
                ("background", json::s(&e.background)),
                ("logo", json::s(&e.logo)),
                ("base", json::s(&e.base)),
                ("season", json::num(e.season as f64)),
                ("episode", json::num(e.episode as f64)),
                ("ep_title", json::s(&e.ep_title)),
                ("pos", json::num(e.pos_ms as f64)),
                ("dur", json::num(e.dur_ms as f64)),
                ("updated", json::num(e.updated as f64)),
                ("remote", json::boolean(e.remote)),
                ("seed_s", json::num(e.seed.0 as f64)),
                ("seed_e", json::num(e.seed.1 as f64)),
                ("pending", json::boolean(e.pending)),
                ("released", json::s(&e.released)),
            ])
        })
        .collect();
    json::array(list)
}

#[allow(dead_code)]
pub fn to_json(entries: &[Entry]) -> String {
    json::to_string(&entries_value(entries))
}

fn parse_done(body: &[u8]) -> Vec<(String, i64)> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    v.get("done")
        .and_then(Value::as_array)
        .unwrap_or(&[])
        .iter()
        .filter_map(|d| Some((String::from(d.get("id")?.as_str()?), d.get("at")?.as_u64()? as i64)))
        .collect()
}

pub fn parse(body: &[u8]) -> Vec<Entry> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    // v0.10.0 stored the bare list.
    let list = v.get("entries").and_then(Value::as_array).or_else(|| v.as_array()).unwrap_or(&[]);
    list.iter()
        .filter_map(|e| {
            let text = |k: &str| String::from(e.get(k).and_then(Value::as_str).unwrap_or(""));
            let num = |k: &str| e.get(k).and_then(Value::as_u64).unwrap_or(0);
            let flag = |k: &str| e.get(k).and_then(Value::as_bool).unwrap_or(false);
            let id = text("id");
            if id.is_empty() {
                return None;
            }
            Some(Entry {
                id,
                series: flag("series"),
                name: text("name"),
                poster: text("poster"),
                background: crate::models::normalize_image_url(&text("background")),
                logo: crate::models::normalize_logo_url(&text("logo")),
                base: text("base"),
                season: num("season").min(9999) as u16,
                episode: num("episode").min(9999) as u16,
                ep_title: text("ep_title"),
                pos_ms: num("pos").min(1 << 40) as i64,
                dur_ms: num("dur").min(1 << 40) as i64,
                updated: num("updated").min(1 << 50) as i64,
                remote: flag("remote"),
                seed: (num("seed_s").min(9999) as u16, num("seed_e").min(9999) as u16),
                pending: flag("pending"),
                released: text("released"),
            })
        })
        .take(MAX_ENTRIES)
        .collect()
}
