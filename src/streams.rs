//! Zero-dependency #![no_std] parser & sorter for ps5-usenet /stream/movie/<id>.json responses.
//! Default sort order: file size descending (matches user preference).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SortOrder {
    SizeDesc,
    SizeAsc,
    QualityHdr,
}

impl SortOrder {
    pub const ALL: [SortOrder; 3] = [Self::SizeDesc, Self::SizeAsc, Self::QualityHdr];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SizeDesc => "Largest first",
            Self::SizeAsc => "Smallest first",
            Self::QualityHdr => "Best quality first",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::SizeDesc => Self::SizeAsc,
            Self::SizeAsc => Self::QualityHdr,
            Self::QualityHdr => Self::SizeDesc,
        }
    }
}

/// A torrent result: only playable through a connected Debrid service.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TorrentRef {
    /// Lowercase info hash.
    pub info_hash: String,
    pub file_idx: Option<u32>,
    pub filename: String,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct StreamEntry {
    pub name: String,
    pub title: String,
    /// The add-on's own text: its name for the source, U+0001, and the lines below it.
    pub about: String,
    pub url: String,
    pub badge: String,
    pub size_label: String,
    pub size_mb: u64,
    pub quality_score: u16,
    pub torrent: Option<TorrentRef>,
    /// 1 plays at once, -1 the debrid service still has to download it, 0 unknown.
    pub ready: i8,
}

/// Debrid add-ons put it in the name: "[TB\u{26a1}] Comet", "[TB+] Torrentio" are
/// ready; "[TB\u{2b07}] Comet", "[TB download] Torrentio", "TB \u{23f3}" are not.
pub fn ready_mark(name: &str) -> i8 {
    if name.contains('\u{2b07}') || name.contains('\u{23f3}') || name.contains(" download]") {
        -1
    } else if name.contains('\u{26a1}') || name.contains("+]") {
        1
    } else {
        0
    }
}

impl StreamEntry {
    /// A copy of a whole Blu-ray instead of a video file. It rarely plays, so it is listed last.
    pub fn is_disc(&self) -> bool {
        let file = self.torrent.as_ref().map_or("", |t| t.filename.as_str());
        says_disc(&format!("{} {}", self.title, file), self.size_mb)
    }

    pub fn is_dv(&self) -> bool {
        self.badge.contains("DV")
    }

    pub fn is_hdr(&self) -> bool {
        self.is_dv() || self.badge.contains("HDR")
    }
}

fn parse_json_string(data: &[u8], start_quote: usize) -> Option<(String, usize)> {
    if start_quote >= data.len() || data[start_quote] != b'"' {
        return None;
    }
    let mut out = String::new();
    let mut i = start_quote + 1;
    while i < data.len() {
        match data[i] {
            b'\\' if i + 1 < data.len() => {
                let esc = data[i + 1];
                match esc {
                    b'n' | b'r' | b't' => out.push(' '),
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    _ => out.push(esc as char),
                }
                i += 2;
            }
            b'"' => return Some((out, i + 1)),
            b => {
                if (0x20..=0x7E).contains(&b) {
                    out.push(b as char);
                } else {
                    out.push(' ');
                }
                i += 1;
            }
        }
    }
    None
}

fn find_key_value(obj: &[u8], key: &[u8]) -> Option<String> {
    let mut i = 0;
    while i + key.len() + 3 < obj.len() {
        if &obj[i..i + key.len()] == key {
            let mut j = i + key.len();
            while j < obj.len() && matches!(obj[j], b' ' | b'\t' | b'\r' | b'\n') {
                j += 1;
            }
            if j < obj.len() && obj[j] == b':' {
                j += 1;
                while j < obj.len() && matches!(obj[j], b' ' | b'\t' | b'\r' | b'\n') {
                    j += 1;
                }
                if j < obj.len() && obj[j] == b'"' {
                    return parse_json_string(obj, j).map(|(s, _)| s);
                }
            }
        }
        i += 1;
    }
    None
}

pub fn contains_ci(hay: &str, needle: &str) -> bool {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    for i in 0..=h.len() - n.len() {
        let mut ok = true;
        for j in 0..n.len() {
            if h[i + j].to_ascii_lowercase() != n[j].to_ascii_lowercase() {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

/// Like `contains_ci`, but not inside another word: "DV" is not in "DVDRip" or "Adventure".
fn has_word(hay: &str, word: &str) -> bool {
    hay.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.eq_ignore_ascii_case(word))
}

/// Remuxes and encodes say so; a full disc has the codec name of the disc itself ("BluRay AVC").
pub fn says_disc(text: &str, size_mb: u64) -> bool {
    let has = |list: &[&str]| list.iter().any(|w| contains_ci(text, w));
    if text.split_whitespace().any(|w| w.len() > 4 && w.to_ascii_lowercase().ends_with(".iso")) {
        return true;
    }
    if has(&["remux", ".mkv", ".mp4", ".m4v", ".avi", ".ts ", "x264", "x265", "h264", "h265", "h.264", "h.265", "h 264", "h 265", "bdrip", "brrip", "web-dl", "webrip"]) {
        return false;
    }
    if has(&["bdmv", "blu-ray disc", "bluray disc", "blu ray disc", "blu-ray.disc", "bluray.disc", "fullbluray", "full bluray", "full blu-ray", "full.bluray", "full.blu-ray", "complete.bluray", "complete bluray", "complete.uhd.bluray", "complete uhd bluray"])
        || ["bd25", "bd50", "bd66", "bd100"].iter().any(|w| has_word(text, w))
    {
        return true;
    }
    let bluray = has(&["bluray", "blu-ray", "blu ray", "blu.ray"]);
    let lossless = has(&["truehd", "dts-hd", "dts hd", "dtshd", "lpcm"]);
    bluray && (size_mb >= 15 << 10 && (has_word(text, "avc") || has(&["vc-1", "vc1"])) || size_mb >= 40 << 10 && has_word(text, "hevc") && lossless)
}

pub fn says_dv(title: &str) -> bool {
    has_word(title, "dv") || contains_ci(title, "dovi") || contains_ci(title, "dolby vision")
}

pub fn says_hdr(title: &str) -> bool {
    ["hdr", "hdr10", "hdr10p", "hdr10plus"].iter().any(|w| has_word(title, w))
}

/// What a direct link says about its quality. The name of the source only adds whole
/// words, and its resolution only counts when the release has none: "4KHDHub" is a site.
pub fn quality_text(name: &str, title: &str, filename: &str) -> String {
    let mut out = String::from(title);
    out.push(' ');
    out.push_str(filename);
    let sized = ["2160p", "4k", "uhd", "1080p", "720p", "480p"].iter().any(|r| contains_ci(&out, r));
    for w in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let is = |list: &[&str]| list.iter().any(|x| w.eq_ignore_ascii_case(x));
        if is(&["dv", "dovi", "dolby", "vision", "hdr", "hdr10", "hdr10plus", "remux"]) || !sized && is(&["2160p", "4k", "1080p"]) {
            out.push(' ');
            out.push_str(w);
        }
    }
    out
}

pub fn extract_badge_and_score(title: &str) -> (String, u16) {
    let mut b = String::new();
    let mut score: u16 = 0;
    if contains_ci(title, "2160p") || contains_ci(title, "4k") || contains_ci(title, "uhd") {
        b.push_str("4K");
        score += 400;
    } else if contains_ci(title, "1080p") {
        b.push_str("1080P");
        score += 200;
    } else {
        b.push_str("HD");
        score += 100;
    }
    if contains_ci(title, "remux") {
        b.push_str(" REMUX");
        score += 80;
    }
    if says_dv(title) {
        b.push_str(" DV");
        score += 40;
    } else if says_hdr(title) {
        b.push_str(" HDR");
        score += 20;
    }
    (b, score)
}

pub fn parse_size_mb(title: &str) -> (String, u64) {
    let bytes = title.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut int_part: u64 = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                int_part = int_part.saturating_mul(10).saturating_add((bytes[i] - b'0') as u64);
                i += 1;
            }
            let mut frac_hundredths: u64 = 0;
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                let mut scale = 10u64;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    if scale >= 1 {
                        frac_hundredths += ((bytes[i] - b'0') as u64) * scale;
                        scale /= 10;
                    }
                    i += 1;
                }
            }
            let num_end = i;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            if i + 2 <= bytes.len() {
                let u0 = bytes[i].to_ascii_uppercase();
                let u1 = bytes[i + 1].to_ascii_uppercase();
                if (u0 == b'G' && u1 == b'B') || (u0 == b'M' && u1 == b'B') {
                    let mut out = String::new();
                    if let Ok(num) = core::str::from_utf8(&bytes[start..num_end]) {
                        out.push_str(num);
                        out.push(' ');
                        out.push(u0 as char);
                        out.push(u1 as char);
                        let mb = if u0 == b'G' {
                            int_part.saturating_mul(1024) + frac_hundredths.saturating_mul(1024) / 100
                        } else {
                            int_part
                        };
                        return (out, mb);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    (String::from("SIZE ?"), 0)
}

pub fn sort_streams(streams: &mut [StreamEntry], order: SortOrder) {
    match order {
        SortOrder::SizeDesc => {
            streams.sort_by(|a, b| {
                b.size_mb
                    .cmp(&a.size_mb)
                    .then_with(|| b.quality_score.cmp(&a.quality_score))
            });
        }
        SortOrder::SizeAsc => {
            streams.sort_by(|a, b| {
                let am = if a.size_mb == 0 { u64::MAX } else { a.size_mb };
                let bm = if b.size_mb == 0 { u64::MAX } else { b.size_mb };
                am.cmp(&bm).then_with(|| b.quality_score.cmp(&a.quality_score))
            });
        }
        SortOrder::QualityHdr => {
            streams.sort_by(|a, b| {
                b.quality_score
                    .cmp(&a.quality_score)
                    .then_with(|| b.size_mb.cmp(&a.size_mb))
            });
        }
    }
}

/// Parse all stream objects inside the `"streams": [ { ... }, ... ]` array.
pub fn parse_streams(body: &[u8]) -> Vec<StreamEntry> {
    let mut out = Vec::new();
    let mut i = 0;
    let needle = b"\"streams\"";
    while i + needle.len() < body.len() {
        if &body[i..i + needle.len()] == needle {
            i += needle.len();
            while i < body.len() && body[i] != b'[' {
                i += 1;
            }
            if i < body.len() && body[i] == b'[' {
                i += 1;
            }
            break;
        }
        i += 1;
    }
    while i < body.len() {
        if body[i] == b']' {
            break;
        }
        if body[i] == b'{' {
            let obj_start = i;
            let mut depth = 0usize;
            let mut in_str = false;
            let mut esc = false;
            while i < body.len() {
                let c = body[i];
                if in_str {
                    if esc {
                        esc = false;
                    } else if c == b'\\' {
                        esc = true;
                    } else if c == b'"' {
                        in_str = false;
                    }
                } else {
                    match c {
                        b'"' => in_str = true,
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                let obj = &body[obj_start..=i];
                                if let Some(url) = find_key_value(obj, b"\"url\"") {
                                    if url.starts_with("http") {
                                        let name = find_key_value(obj, b"\"name\"")
                                            .unwrap_or_else(|| String::from("PS5 LOCAL"));
                                        let title = find_key_value(obj, b"\"title\"")
                                            .or_else(|| find_key_value(obj, b"\"description\""))
                                            .unwrap_or_else(|| name.clone());
                                        let (badge, quality_score) = extract_badge_and_score(&title);
                                        let (size_label, size_mb) = parse_size_mb(&title);
                                        out.push(StreamEntry {
                                            name,
                                            title,
                                            about: String::new(),
                                            url,
                                            badge,
                                            size_label,
                                            size_mb,
                                            quality_score,
                                            torrent: None,
            ready: 0,
                                        });
                                    }
                                }
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
        }
        i += 1;
    }
    sort_streams(&mut out, SortOrder::SizeDesc);
    out
}

/// The first line of a source's name that says something, without emoji. Add-ons
/// write whole paragraphs there.
pub fn one_line(title: &str) -> String {
    title
        .lines()
        .map(|l| {
            let mut t = String::new();
            for c in l.chars().filter(|&c| !matches!(c as u32, 0x1F000.. | 0xFE00..=0xFE0F | 0x200D | 0x20E3 | 0x2600..=0x27BF | 0x2B00..=0x2BFF)) {
                if !(c.is_whitespace() && (t.is_empty() || t.ends_with(' '))) {
                    t.push(if c.is_whitespace() { ' ' } else { c });
                }
            }
            String::from(t.trim_end())
        })
        .find(|l| l.chars().any(char::is_alphanumeric))
        .unwrap_or_default()
}
