//! What was picked for a title: the source that played and the audio and subtitle
//! tracks (TrackPreferenceDataStore and the last stream link on the TV). One file
//! per account and profile. Links are never stored, they can hold keys.

use alloc::string::String;
use alloc::vec::Vec;

use crate::json::{self, Value};
use crate::streams::StreamEntry;

const MAX: usize = 200;
/// Keeps the subtitle delay positive in the file.
const DELAY_ZERO: i32 = 60_000;

/// A track picked by hand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub lang: String,
    pub title: String,
    /// Its place in the file, for several tracks with the same name.
    pub index: i32,
}

/// `sub: Some(None)` means subtitles were turned off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackKeep {
    pub audio: Option<Pick>,
    pub sub: Option<Option<Pick>>,
    pub sub_ms: i32,
    /// The delay was set after auto sync, so it counts on top of it.
    pub sub_auto: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub id: String,
    pub source: String,
    /// Name of the release without digits, so the next episode still matches.
    pub release: String,
    pub size_mb: u64,
    pub keep: TrackKeep,
}

impl Choice {
    pub fn new(id: &str, s: &StreamEntry) -> Self {
        Self { id: String::from(id), source: s.name.clone(), release: release_of(&s.title), size_mb: s.size_mb, keep: TrackKeep::default() }
    }

    /// The very same source.
    pub fn is(&self, s: &StreamEntry) -> bool {
        s.size_mb == self.size_mb && self.like(s)
    }

    /// The same kind of release, such as the next episode of it.
    pub fn like(&self, s: &StreamEntry) -> bool {
        !self.release.is_empty() && s.name == self.source && release_of(&s.title) == self.release
    }
}

fn release_of(title: &str) -> String {
    title.chars().filter(|c| c.is_alphabetic()).flat_map(|c| c.to_lowercase()).take(160).collect()
}

#[derive(Clone, Debug, Default)]
pub struct Choices {
    path: String,
    /// Most recent first, one per title.
    pub list: Vec<Choice>,
}

impl Choices {
    pub fn load(path: String) -> Self {
        let body = crate::fs::read_file(&path, 1024 * 1024).unwrap_or_default();
        Self { path, list: parse(&body) }
    }

    pub fn save(&self) -> bool {
        !self.path.is_empty() && crate::fs::write_file_str(&self.path, &to_json(&self.list))
    }

    pub fn find(&self, id: &str) -> Option<&Choice> {
        self.list.iter().find(|c| c.id == id)
    }

    /// True when something is new.
    pub fn set(&mut self, c: Choice) -> bool {
        if c.id.is_empty() || self.list.first() == Some(&c) {
            return false;
        }
        self.list.retain(|x| x.id != c.id);
        self.list.insert(0, c);
        self.list.truncate(MAX);
        true
    }
}

fn pick_value(p: &Pick) -> Value {
    json::object(&[("lang", json::s(&p.lang)), ("title", json::s(&p.title)), ("index", json::num(p.index.max(0) as f64))])
}

pub fn to_json(list: &[Choice]) -> String {
    let all = list
        .iter()
        .map(|c| {
            let mut v = alloc::vec![
                ("id", json::s(&c.id)),
                ("source", json::s(&c.source)),
                ("release", json::s(&c.release)),
                ("size", json::num(c.size_mb as f64)),
                ("delay", json::num((c.keep.sub_ms + DELAY_ZERO).max(0) as f64)),
            ];
            if let Some(a) = &c.keep.audio {
                v.push(("audio", pick_value(a)));
            }
            match &c.keep.sub {
                Some(Some(s)) => v.push(("sub", pick_value(s))),
                Some(None) => v.push(("sub_off", json::boolean(true))),
                None => {}
            }
            if c.keep.sub_auto {
                v.push(("sub_auto", json::boolean(true)));
            }
            json::object(&v)
        })
        .collect();
    json::to_string(&json::array(all))
}

pub fn parse(body: &[u8]) -> Vec<Choice> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let text = |v: &Value, k: &str| String::from(v.get(k).and_then(Value::as_str).unwrap_or(""));
    let pick = |v: &Value, k: &str| {
        v.get(k).map(|p| Pick {
            lang: text(p, "lang"),
            title: text(p, "title"),
            index: p.get("index").and_then(Value::as_u64).unwrap_or(0).min(99_999) as i32,
        })
    };
    v.as_array()
        .unwrap_or(&[])
        .iter()
        .map(|c| Choice {
            id: text(c, "id"),
            source: text(c, "source"),
            release: text(c, "release"),
            size_mb: c.get("size").and_then(Value::as_u64).unwrap_or(0),
            keep: TrackKeep {
                audio: pick(c, "audio"),
                sub: match pick(c, "sub") {
                    Some(p) => Some(Some(p)),
                    None if c.get("sub_off").and_then(Value::as_bool) == Some(true) => Some(None),
                    None => None,
                },
                sub_ms: c.get("delay").and_then(Value::as_u64).map_or(0, |d| d.min(2 * DELAY_ZERO as u64) as i32 - DELAY_ZERO),
                sub_auto: c.get("sub_auto").and_then(Value::as_bool) == Some(true),
            },
        })
        .filter(|c| !c.id.is_empty())
        .take(MAX)
        .collect()
}
