//! Netflix-style default subtitle engine (#![no_std]):
//! - Crisp white text (#FFFFFF), semi-bold weight, 2px soft drop shadow
//! - Completely transparent background box (0% opacity — no ugly black bar)
//! - Clean SRT parser + timestamp lookup + markup stripper

use alloc::string::String;
use alloc::vec::Vec;

/// Size in percent, in the range and steps of Nuvio TV. 100% is 24sp there: 48 pixels at 1080p.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SubtitleSize(pub u16);

impl SubtitleSize {
    pub const NORMAL: Self = Self(100);

    pub const fn px(self) -> u16 {
        48 * self.0 / 100
    }

    pub fn step(self, up: bool) -> Self {
        Self(if up { self.0 + 10 } else { self.0 - 10 }.clamp(50, 200))
    }

    pub fn label(self) -> String {
        alloc::format!("{}%", self.0)
    }

    /// From the settings file. Up to 0.14.8 there were three sizes with a name.
    pub fn parse(t: &str) -> Option<Self> {
        match t.split(' ').next()? {
            "SMALL" => Some(Self(80)),
            "MEDIUM" => Some(Self(100)),
            "LARGE" => Some(Self(120)),
            n => n.strip_suffix('%')?.parse().ok().filter(|n| (50..=200).contains(n)).map(|n: u16| Self(n / 10 * 10)),
        }
    }
}

/// Height on the screen in percent, `PLACE_NORMAL` as it always was.
pub const PLACE_NORMAL: usize = 25;
pub const PLACE_MAX: usize = 70;

/// subtitleBottomPlacement(): pixels from the edge. Nuvio TV counts from -20 to 50, normal is 5.
pub const fn bottom_px(place: usize) -> usize {
    let v = place as i32 - 20;
    let pad = if v > 0 { 1080 * v / 400 } else { 0 };
    let part = 60 + v * 4; // of a thousand
    let part = if part < 0 { 0 } else if part > 400 { 400 } else { part };
    (pad + (1080 - pad) * part / 1000) as usize
}

/// The next step of 10% for the background, and its name.
pub fn box_step(percent: usize, up: bool) -> usize {
    if up { (percent + 10).min(100) } else { percent.saturating_sub(10) }
}

pub fn box_label(percent: usize) -> String {
    if percent == 0 { String::from("Off") } else { alloc::format!("{}%", percent) }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SubtitleStyle {
    pub color_rgba: u32,       // Crisp white #FFFFFFFF
    pub shadow_argb: u32,      // Soft dark drop shadow
    pub shadow_offset_px: u8,  // 2px drop shadow
    pub bg_box_opacity: u8,    // 0 = completely transparent (Netflix default)
    pub font_size_1080p: u16,  // 48px clean TV readability
    pub bottom_margin_px: u16, // 72px safe bottom margin
    pub weight: i32,
    /// All of the text in percent, not the box.
    pub opacity: u8,
    /// Pixels around the letters, 0 is none.
    pub outline_px: u8,
    pub outline_argb: u32,
    pub box_rgb: u32,
    pub box_round: u8,
}

impl SubtitleStyle {
    pub const fn netflix_default() -> Self {
        Self {
            color_rgba: 0xFFFF_FFFF,
            shadow_argb: 0xCC00_0000,
            shadow_offset_px: 2,
            bg_box_opacity: 0,
            font_size_1080p: 48,
            bottom_margin_px: bottom_px(PLACE_NORMAL) as u16,
            weight: 600,
            opacity: 100,
            outline_px: 0,
            outline_argb: 0xFF00_0000,
            box_rgb: 0,
            box_round: 8,
        }
    }

    pub fn with_preset(mut self, preset: SubtitleSize) -> Self {
        self.font_size_1080p = preset.px();
        self
    }

    /// 0 to 100 percent, 0 is no background.
    pub fn set_box(&mut self, percent: usize) {
        self.bg_box_opacity = (percent.min(100) * 255 / 100) as u8;
    }

    /// For HDR films: `percent` as in Nuvio TV's hdrBrightnessFactor().
    pub fn dimmed(mut self, percent: usize) -> Self {
        let k = 70 * percent.min(100) as u32 + 3000;
        let dim = |c: u32| c & 0xFF00_0000 | [16, 8, 0].iter().fold(0, |o, s| o | (((c >> s & 255) * k + 5000) / 10_000) << s);
        self.color_rgba = dim(self.color_rgba);
        self.outline_argb = dim(self.outline_argb);
        self.box_rgb = dim(self.box_rgb);
        self
    }

    pub fn box_percent(&self) -> usize {
        (self.bg_box_opacity as usize * 100 + 127) / 255
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// `1:02:03,4`, `00:01:02.345` or `01:02.345` into milliseconds. Anything after
/// the time (VTT cue settings) is ignored.
pub fn parse_timestamp_ms(s: &str) -> Option<u64> {
    let word = s.split_whitespace().next()?;
    let (clock, frac) = match word.find(|c| c == ',' || c == '.') {
        Some(i) => (&word[..i], &word[i + 1..]),
        None => (word, ""),
    };
    let mut sec = 0u64;
    let mut parts = 0;
    for p in clock.split(':') {
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        sec = sec * 60 + parse_digits(p.as_bytes())?;
        parts += 1;
    }
    if !(2..=3).contains(&parts) {
        return None;
    }
    let mut ms = 0;
    for i in 0..3 {
        ms = ms * 10 + frac.as_bytes().get(i).filter(|b| b.is_ascii_digit()).map_or(0, |b| (b - b'0') as u64);
    }
    Some(sec * 1000 + ms)
}

/// Text of a subtitle file, whatever it was written in.
pub fn decode_text(b: &[u8]) -> String {
    let wide = |b: &[u8], big: bool| {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    match b {
        [0xFF, 0xFE, rest @ ..] => return wide(rest, false),
        [0xFE, 0xFF, rest @ ..] => return wide(rest, true),
        _ => {}
    }
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    if let Ok(s) = core::str::from_utf8(b) {
        return String::from(s);
    }
    // Windows-1252, the usual one for Western languages.
    const HIGH: [char; 32] = [
        '\u{20AC}', ' ', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', ' ', '\u{17D}', ' ',
        ' ', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', ' ', '\u{17E}', '\u{178}',
    ];
    b.iter().map(|&c| if (0x80..0xA0).contains(&c) { HIGH[c as usize - 0x80] } else { c as char }).collect()
}

/// SRT, WebVTT or ASS, by what is inside. Sorted by start.
pub fn parse_any(raw: &str) -> Vec<SubtitleCue> {
    let mut cues = if raw.contains("[Events]") { parse_ass(raw) } else { parse_srt(raw) };
    cues.sort_by_key(|c| c.start_ms);
    cues
}

fn parse_ass(raw: &str) -> Vec<SubtitleCue> {
    let mut out = Vec::new();
    let (mut start, mut end, mut text_at) = (1usize, 2usize, 9usize);
    let mut in_events = false;
    let mut clean = String::new();
    for line in raw.lines().map(str::trim) {
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[Events]");
        } else if let Some(f) = line.strip_prefix("Format:").filter(|_| in_events) {
            for (i, name) in f.split(',').map(str::trim).enumerate() {
                match name {
                    "Start" => start = i,
                    "End" => end = i,
                    "Text" => text_at = i,
                    _ => {}
                }
            }
        } else if let Some(d) = line.strip_prefix("Dialogue:") {
            // The text is the last column and may hold commas.
            let cols: Vec<&str> = d.splitn(text_at + 1, ',').collect();
            let at = |i: usize| cols.get(i).and_then(|c| parse_timestamp_ms(c));
            let (a, b, t) = match (at(start), at(end), cols.get(text_at)) {
                (Some(a), Some(b), Some(t)) if b > a => (a, b, *t),
                _ => continue,
            };
            // Drawings, not words.
            if t.contains("\\p1") || t.contains("\\p2") {
                continue;
            }
            strip_markup(t, &mut clean);
            let t = clean.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
            let t = t.trim();
            if !t.is_empty() {
                out.push(SubtitleCue { start_ms: a, end_ms: b, text: String::from(t) });
            }
        }
    }
    out
}

/// What to show at this time; cues that overlap go below each other.
pub fn text_at(cues: &[SubtitleCue], pos_ms: u64) -> String {
    let mut out = String::new();
    // Sorted by start. A cue is short, so only the ones just before matter.
    let upto = cues.partition_point(|c| c.start_ms <= pos_ms);
    for c in cues[upto.saturating_sub(24)..upto].iter().filter(|c| pos_ms < c.end_ms) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&c.text);
    }
    out
}

fn parse_digits(slice: &[u8]) -> Option<u64> {
    let mut v: u64 = 0;
    for &c in slice {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + (c - b'0') as u64;
    }
    Some(v)
}

/// "<i>", "</i>" or "<00:01.000>", but not the "<" of "I <3 you". `s` starts after the "<".
fn is_tag(s: &str) -> bool {
    let Some(end) = s.find(|c| c == '<' || c == '>') else { return false };
    s[end..].starts_with('>')
        && (s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
            || end > 0 && s[..end].bytes().all(|b| b.is_ascii_digit() || b == b':' || b == b'.'))
}

/// Strip simple SRT/HTML tags like `<i>`, `</i>`, `<font ...>`, `{\an8}` for clean rendering.
pub fn strip_markup(input: &str, out: &mut String) {
    out.clear();
    let mut in_angle = false;
    let mut in_brace = false;
    for (i, ch) in input.char_indices() {
        match ch {
            '<' if is_tag(&input[i + 1..]) => in_angle = true,
            '>' if in_angle => in_angle = false,
            '{' => in_brace = true,
            '}' => in_brace = false,
            _ if !in_angle && !in_brace => out.push(ch),
            _ => {}
        }
    }
}

/// Parse an SRT document into clean timestamped cues.
pub fn parse_srt(raw: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut lines = raw.lines().peekable();
    let mut clean_buf = String::new();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Optional numeric index line
        let time_line = if trimmed.bytes().all(|b| b.is_ascii_digit()) {
            match lines.next() {
                Some(t) => t.trim(),
                None => break,
            }
        } else {
            trimmed
        };

        let arrow = match time_line.find("-->") {
            Some(p) => p,
            None => continue,
        };
        let start_ms = match parse_timestamp_ms(&time_line[..arrow]) {
            Some(v) => v,
            None => continue,
        };
        let end_ms = match parse_timestamp_ms(&time_line[arrow + 3..]) {
            Some(v) => v,
            None => continue,
        };

        let mut text = String::new();
        while let Some(&next_line) = lines.peek() {
            if next_line.trim().is_empty() {
                lines.next();
                break;
            }
            lines.next();
            strip_markup(next_line.trim(), &mut clean_buf);
            if !clean_buf.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&clean_buf);
            }
        }
        if !text.is_empty() {
            cues.push(SubtitleCue {
                start_ms,
                end_ms,
                text,
            });
        }
    }
    cues
}

/// Find active cue for a given playback position in milliseconds.
pub fn active_cue(cues: &[SubtitleCue], pos_ms: u64) -> Option<&SubtitleCue> {
    cues.iter().find(|c| pos_ms >= c.start_ms && pos_ms <= c.end_ms)
}
