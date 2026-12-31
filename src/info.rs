//! What is playing, for the info screen of the player (StreamInfoOverlay.kt), and the line with
//! measurements at the top. No drawing here.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// NuvioStats of nuvio_engine.c. The counters start when the app does.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    /// Below 0: not known.
    pub net_bytes: i64,
    pub file_bytes: i64,
    /// Ready in the helper, behind what the player has itself.
    pub ahead_bytes: i64,
    pub dropped: i32,
    pub buffer_ms: i32,
    /// Nothing more fits, or the file has ended.
    pub full: i32,
    /// Of the picture and sound that wait for their turn.
    pub kbps: i32,
    /// Pictures per 1000 s, as the file says.
    pub fps_milli: i32,
    pub width: i32,
    pub height: i32,
    pub bits: i32,
    pub dv_profile: i32,
    pub hdr_file: i32,
    pub hdr_out: i32,
    pub hardware: i32,
}

/// Where it comes from.
#[derive(Clone, Default, Debug)]
pub struct Source {
    pub addon: String,
    pub file: String,
    /// From a drive: read, not downloaded.
    pub drive: bool,
}

pub struct Item {
    pub label: &'static str,
    pub value: String,
    /// Something is wrong here.
    pub bad: bool,
}

fn item(label: &'static str, value: String) -> Item {
    Item { label, value, bad: false }
}

fn rate(kbps: i64) -> String {
    if kbps >= 100_000 { format!("{} Mb/s", (kbps + 500) / 1000) } else { format!("{}.{} Mb/s", kbps / 1000, kbps % 1000 / 100) }
}

pub fn size(bytes: i64) -> String {
    let mb = (bytes >> 20).max(0);
    if mb >= 1024 { format!("{}.{} GB", mb / 1024, mb % 1024 * 10 / 1024) } else { format!("{} MB", mb) }
}

/// Turns the counters into a line, once a second.
#[derive(Default)]
pub struct Meter {
    from: Option<Stats>,
    last: Stats,
    at: i64,
    /// Time and bytes of the last seconds: it comes in blocks.
    seen: Vec<(i64, i64)>,
    kbps: i64,
    dropped_at: i64,
}

impl Meter {
    pub fn step(&mut self, s: &Stats, now: i64) {
        if self.from.is_none() {
            self.from = Some(*s);
        } else {
            if s.dropped != self.last.dropped {
                self.dropped_at = now;
            }
        }
        // A counter that goes back is a helper that started again.
        if s.net_bytes < 0 || self.seen.last().map_or(false, |l| s.net_bytes < l.1) {
            self.seen.clear();
        }
        if s.net_bytes >= 0 {
            if self.seen.len() > 5 {
                self.seen.remove(0);
            }
            self.seen.push((now, s.net_bytes));
        }
        if s.kbps > 0 {
            self.kbps = s.kbps as i64;
        }
        self.last = *s;
        self.at = now;
    }

    /// Only what tells a slow source from a slow player.
    pub fn line(&self, drive: bool) -> Vec<Item> {
        let from = self.from.unwrap_or_default();
        let s = &self.last;
        let dropped = s.dropped - from.dropped;
        let mut out = Vec::new();
        out.push(Item { label: "DROPPED", value: format!("{}", dropped), bad: self.dropped_at > 0 && self.at - self.dropped_at < 5000 });
        if s.kbps > 0 {
            out.push(item("BITRATE", rate(s.kbps as i64)));
        }
        if let (Some(a), Some(b)) = (self.seen.first(), self.seen.last()) {
            if b.0 > a.0 {
                out.push(item(if drive { "DRIVE" } else { "NET" }, rate((b.1 - a.1) * 8 / (b.0 - a.0))));
            }
        }
        let ready = s.buffer_ms as i64 + if self.kbps > 0 { s.ahead_bytes * 8 / self.kbps } else { 0 };
        out.push(Item { label: "BUFFER", value: format!("{} s", ready / 1000), bad: s.full == 0 && ready < 5000 });
        out
    }
}

pub struct Section {
    pub title: &'static str,
    pub items: Vec<Item>,
}

fn resolution(w: i32, h: i32) -> String {
    let name = match w.max(h) {
        n if n >= 3600 => "4K",
        n if n >= 2400 => "1440p",
        n if n >= 1800 => "1080p",
        n if n >= 1200 => "720p",
        n if n >= 800 => "480p",
        _ => "SD",
    };
    format!("{} \u{d7} {} ({})", w, h, name)
}

/// What the picture is, and what the TV gets.
fn range(s: &Stats) -> String {
    let file = match (s.dv_profile, s.hdr_file) {
        (0, 18) => String::from("HLG"),
        (0, 16) => String::from("HDR10"),
        (0, _) => return String::from("SDR"),
        (p, _) => format!("Dolby Vision {}", p),
    };
    match s.hdr_out {
        0 => format!("{}, shown as SDR", file),
        _ if s.dv_profile > 0 => format!("{}, shown as HDR10", file),
        _ => file,
    }
}

/// A sound or subtitle track in words; empty parts are left out.
#[derive(Default)]
pub struct Track {
    pub format: String,
    pub language: String,
    pub name: String,
    pub khz: i32,
}

/// `sent`: what nuvio_player_audio_output() says, empty for stereo.
pub fn sections(source: &Source, codec: &str, s: &Stats, dur_ms: i64, audio: Option<&Track>, sent: &str, sub: Option<&Track>) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut add = |title: &'static str, items: Vec<Item>| {
        let items: Vec<Item> = items.into_iter().filter(|i| !i.value.is_empty()).collect();
        if !items.is_empty() {
            out.push(Section { title, items });
        }
    };
    add("SOURCE", alloc::vec![item(if source.drive { "Drive" } else { "Add-on" }, source.addon.clone()), item("File", source.file.replace('\n', " \u{b7} "))]);
    let codec = match codec {
        "hevc" => "HEVC",
        "h264" => "H.264",
        "av1" => "AV1",
        "vp9" => "VP9",
        c => c,
    };
    add("VIDEO", alloc::vec![
        item("Codec", if s.bits > 8 { format!("{} {}-bit", codec, s.bits) } else { String::from(codec) }),
        item("Resolution", if s.width > 0 { resolution(s.width, s.height) } else { String::new() }),
        item("Frame rate", if s.fps_milli > 0 { format!("{}.{:03} fps", s.fps_milli / 1000, s.fps_milli % 1000) } else { String::new() }),
        item("Dynamic range", range(s)),
        item("Decoder", String::from(if s.hardware != 0 { "Hardware" } else { "Software" })),
    ]);
    add("FILE", alloc::vec![
        item("Size", if s.file_bytes > 0 { size(s.file_bytes) } else { String::new() }),
        item("Average bitrate", if s.file_bytes > 0 && dur_ms > 0 { rate(s.file_bytes * 8 / dur_ms) } else { String::new() }),
    ]);
    if let Some(t) = audio {
        add("AUDIO", alloc::vec![
            item("Format", t.format.clone()),
            item("Language", t.language.clone()),
            item("Sample rate", if t.khz > 0 { format!("{} kHz", t.khz) } else { String::new() }),
            item("Sent as", match sent.strip_suffix(" (converted)") {
                Some(to) => String::from(to),
                None if sent.is_empty() => String::from("Stereo"),
                None if sent.ends_with("PCM") => String::from(sent),
                None => String::from("Untouched"),
            }),
        ]);
    }
    if let Some(t) = sub {
        add("SUBTITLES", alloc::vec![item("Language", t.language.clone()), item("Format", t.format.clone()), item("Name", t.name.clone())]);
    }
    out
}
