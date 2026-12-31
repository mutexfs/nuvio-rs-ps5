//! Things looked up around a title: parts to skip (`SkipIntroRepository.kt`,
//! `ChapterSkipIntervals.kt`), subtitles that are not inside the video, and
//! photos of the cast. All read-only.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::json::{self, Value};
use crate::net;

pub fn fetch(url: &str, timeout_sec: i64) -> Option<Vec<u8>> {
    net::get(net::STREAMBUF_PORT, &net::streambuf_fetch_path(url), &[], timeout_sec, 4 * 1024 * 1024).filter(|r| r.ok()).map(|r| r.body)
}

pub fn text(v: &Value, key: &str) -> String {
    String::from(v.get(key).and_then(Value::as_str).unwrap_or("").trim())
}

fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or(&[])
}

// ---------------------------------------------------------------------------
// Skip intro
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Intro,
    Recap,
    Ending,
    Credits,
    /// Never skipped, but skipping the credits stops here.
    PostCredits,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skip {
    pub part: Part,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// What is known about the running title.
#[derive(Clone, Debug, Default)]
pub struct TitleRef {
    /// Id of the title, and of the episode as the add-on wrote it.
    pub id: String,
    pub video: String,
    pub series: bool,
    pub season: u16,
    pub episode: u16,
}

impl TitleRef {
    pub fn imdb(&self) -> Option<&str> {
        [&self.id, &self.video].into_iter().filter_map(|s| s.split(':').next()).find(|s| {
            s.len() > 2 && s.starts_with("tt") && s[2..].bytes().all(|b| b.is_ascii_digit())
        })
    }

    /// "kitsu:7442:3" to ("kitsu", "7442", 3)
    fn anime(&self) -> Option<(&str, &str, u32)> {
        let from = if self.video.is_empty() { &self.id } else { &self.video };
        let mut p = from.split(':');
        let (site, id) = (p.next()?, p.next()?);
        if !matches!(site, "kitsu" | "mal") || id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let ep = p.next().and_then(|e| e.parse().ok()).unwrap_or(self.episode.max(1) as u32);
        Some((site, id, ep))
    }
}

pub fn label(s: &Skip, all: &[Skip]) -> &'static str {
    let scene = matches!(s.part, Part::Ending | Part::Credits)
        && all.iter().any(|x| x.part == Part::PostCredits && (x.start_ms - s.end_ms).abs() < 1500);
    match s.part {
        _ if scene => "Skip to Post-Credits",
        Part::Intro => "Skip Intro",
        Part::Recap => "Skip Recap",
        Part::Ending => "Skip Ending",
        Part::Credits => "Skip Credits",
        Part::PostCredits => "",
    }
}

/// The part the place is in. The last moments of one are not worth a button.
pub fn active(list: &[Skip], pos_ms: i64) -> Option<usize> {
    list.iter().position(|s| s.part != Part::PostCredits && pos_ms >= s.start_ms && pos_ms < s.end_ms - 1000)
}

// ---------------------------------------------------------------------------
// Next episode (PlayerNextEpisodeRules.kt)
// ---------------------------------------------------------------------------

/// How much before Android TV the ending is offered, while nothing plays on its own.
pub const EARLY_MS: i64 = 5_000;
/// More than this after the ending is a scene or a preview.
const AFTER_MS: i64 = 5_000;

/// Like `active`, with the ending offered `early` ms before it starts.
pub fn active_early(list: &[Skip], pos_ms: i64, early: i64) -> Option<usize> {
    active(list, pos_ms).or_else(|| list.iter().position(|s| s.part == Part::Ending && pos_ms >= s.start_ms - early && pos_ms < s.start_ms))
}

/// Nothing but the last moments follows this ending: skipping it finishes the episode.
pub fn ends_the_file(s: &Skip, dur_ms: i64) -> bool {
    s.part == Part::Ending && dur_ms > 0 && dur_ms - s.end_ms <= AFTER_MS
}

/// Is it time for the next episode card? Where the ending starts, else at 99%
/// (Android TV's setting as it comes). `auto`: the next episode starts by itself.
pub fn next_card_due(skips: &[Skip], pos_ms: i64, dur_ms: i64, auto: bool) -> bool {
    // Half the video at least, whatever the lists online say.
    if dur_ms <= 0 || pos_ms > dur_ms + 1_000 || pos_ms < dur_ms / 2 {
        return false;
    }
    let at = pos_ms + if auto { 0 } else { EARLY_MS };
    let threshold = dur_ms - dur_ms / 100;
    let endings = || skips.iter().filter(|s| s.part == Part::Ending);
    let (first, last) = match (endings().map(|s| s.start_ms).min(), endings().map(|s| s.end_ms).max()) {
        (Some(a), Some(b)) => (a, b),
        _ => return at >= threshold,
    };
    let after = dur_ms - last;
    // Something short follows: Android TV then lets it run and plays on at the end.
    if auto && after > AFTER_MS && after < dur_ms - threshold {
        return false;
    }
    if after > AFTER_MS.min(dur_ms - threshold) { at >= threshold } else { at >= first }
}

fn segment(v: &Value, key: &str, part: Part) -> Option<Skip> {
    let s = v.get(key)?;
    let ms = |sec: &str, ms: &str| {
        s.get(sec).and_then(Value::as_f64).map(|n| n * 1000.0).or_else(|| s.get(ms).and_then(Value::as_f64))
    };
    let (a, b) = (ms("start_sec", "start_ms")?, ms("end_sec", "end_ms")?);
    if !(a >= 0.0 && b > a && b < 1e9) {
        return None;
    }
    Some(Skip { part, start_ms: a as i64, end_ms: b as i64 })
}

pub fn parse_introdb(body: &[u8], series: bool) -> Vec<Skip> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    if series {
        return [("intro", Part::Intro), ("recap", Part::Recap), ("outro", Part::Ending)].iter().filter_map(|(k, p)| segment(&v, k, *p)).collect();
    }
    let mut credits = segment(&v, "outro", Part::Credits);
    let scene = segment(&v, "post_credits", Part::PostCredits);
    // Skipping the credits must not also skip the scene after them.
    if let (Some(c), Some(s)) = (credits.as_mut(), scene.as_ref()) {
        if s.start_ms < c.end_ms && s.end_ms > c.start_ms {
            c.end_ms = s.start_ms;
        }
    }
    credits.into_iter().filter(|c| c.end_ms > c.start_ms).chain(scene).collect()
}

pub fn parse_aniskip(body: &[u8]) -> Vec<Skip> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    rows(&v, "results")
        .iter()
        .filter_map(|r| {
            let part = match text(r, "skipType").as_str() {
                "op" | "mixed-op" => Part::Intro,
                "ed" | "mixed-ed" => Part::Ending,
                "recap" => Part::Recap,
                _ => return None,
            };
            let at = |k: &str| r.get("interval")?.get(k)?.as_f64();
            let (a, b) = (at("startTime")?, at("endTime")?);
            if !(a >= 0.0 && b > a && b < 1e6) {
                return None;
            }
            Some(Skip { part, start_ms: (a * 1000.0) as i64, end_ms: (b * 1000.0) as i64 })
        })
        .collect()
}

pub fn parse_kitsu_mal(body: &[u8]) -> Option<String> {
    let v = json::parse_bytes(body).ok()?;
    rows(&v, "data").iter().find_map(|m| {
        let a = m.get("attributes")?;
        let id = text(a, "externalId");
        if text(a, "externalSite") == "myanimelist/anime" && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) { Some(id) } else { None }
    })
}

/// "Opening 2" to "opening"
fn plain_title(s: &str) -> String {
    let low = s.to_lowercase();
    String::from(low.trim().trim_end_matches(|c: char| c.is_ascii_digit()).trim_end())
}

/// PlayerChapters.kt: in order, one per start, and only when there is another one to go to.
pub fn chapter_list(mut all: Vec<(i64, String)>) -> Vec<(i64, String)> {
    all.retain(|c| c.0 >= 0);
    all.sort_by_key(|c| c.0);
    all.dedup_by_key(|c| c.0);
    if all.len() < 2 { Vec::new() } else { all }
}

/// The chapter that is playing.
pub fn chapter_at(all: &[(i64, String)], pos_ms: i64) -> usize {
    all.iter().rposition(|c| c.0 <= pos_ms).unwrap_or(0)
}

/// Chapters named after a part, nothing looser: "The Opening Scene" is a scene.
pub fn from_chapters(chapters: &[(i64, String)], dur_ms: i64) -> Vec<Skip> {
    if chapters.len() < 2 || dur_ms <= 0 {
        return Vec::new();
    }
    #[derive(PartialEq, Clone, Copy)]
    enum Kind {
        Opening,
        Intro,
        Ending,
        Recap,
    }
    let kind = |title: &str| {
        let t = plain_title(title);
        Some(match t.as_str() {
            "op" | "opening" | "op credits" | "op theme" | "opening credits" | "opening theme" => Kind::Opening,
            "ed" | "ending" | "ed credits" | "ed theme" | "ending credits" | "ending theme" => Kind::Ending,
            "credits" | "end credits" | "closing credits" => Kind::Ending,
            "recap" | "previously" => Kind::Recap,
            _ if t.starts_with("previously on") => Kind::Recap,
            "intro" => Kind::Intro,
            _ => return None,
        })
    };
    let kinds: Vec<Option<Kind>> = chapters.iter().map(|(_, t)| kind(t)).collect();
    let real_opening = kinds.contains(&Some(Kind::Opening));
    let mut out: Vec<Skip> = Vec::new();
    for (i, k) in kinds.iter().enumerate() {
        let part = match k {
            Some(Kind::Opening) => Part::Intro,
            Some(Kind::Intro) if !real_opening => Part::Intro,
            Some(Kind::Ending) => Part::Ending,
            Some(Kind::Recap) => Part::Recap,
            _ => continue,
        };
        let start_ms = chapters[i].0;
        let end_ms = chapters.get(i + 1).map_or(dur_ms, |c| c.0);
        if (5_000..=240_000).contains(&(end_ms - start_ms)) {
            out.push(Skip { part, start_ms, end_ms });
        }
    }
    out
}

/// One of each part, the earlier list wins. For films the online list wins as a whole.
pub fn merge_skips(online: &[Skip], chapters: &[Skip], series: bool) -> Vec<Skip> {
    if !series && !online.is_empty() {
        return online.to_vec();
    }
    let mut out: Vec<Skip> = Vec::new();
    for s in chapters.iter().chain(online) {
        if !out.iter().any(|x| x.part == s.part) {
            out.push(*s);
        }
    }
    out
}

pub fn fetch_skips(t: &TitleRef) -> Vec<Skip> {
    let mut out = Vec::new();
    if let Some(imdb) = t.imdb() {
        let url = if !t.series {
            format!("https://api.introdb.app/segments?imdb_id={}&is_movie=true", imdb)
        } else {
            format!("https://api.introdb.app/segments?imdb_id={}&season={}&episode={}", imdb, t.season, t.episode)
        };
        out = fetch(&url, 10).map(|b| parse_introdb(&b, t.series)).unwrap_or_default();
    }
    if let Some((site, id, ep)) = t.anime() {
        let mal = if site == "mal" {
            Some(String::from(id))
        } else {
            fetch(&format!("https://kitsu.io/api/edge/anime/{}/mappings", id), 10).and_then(|b| parse_kitsu_mal(&b))
        };
        if let Some(mal) = mal {
            let url = format!("https://api.aniskip.com/v2/skip-times/{}/{}?types[]=op&types[]=ed&types[]=recap&types[]=mixed-op&types[]=mixed-ed&episodeLength=0", mal, ep);
            let more = fetch(&url, 10).map(|b| parse_aniskip(&b)).unwrap_or_default();
            out = merge_skips(&more, &out, true);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Subtitles next to the video, or from an add-on
// ---------------------------------------------------------------------------

/// Track numbers from here on are not inside the video.
pub const OUTSIDE: i32 = 10_000;
const MAX_SUBS: usize = 600;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutsideSub {
    /// Code or name, as given.
    pub lang: String,
    pub title: String,
    /// Path on the helper for a file, link for an add-on.
    pub from: String,
    pub file: bool,
    pub forced: bool,
}

/// Reads the answer of `<addon>/subtitles/<type>/<id>.json`.
pub fn parse_addon_subs(body: &[u8], addon: &str) -> Vec<OutsideSub> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let mut out: Vec<OutsideSub> = Vec::new();
    let mut counts: Vec<(String, usize)> = Vec::new();
    for s in rows(&v, "subtitles") {
        let url = text(s, "url");
        let mut lang = text(s, "lang");
        if lang.is_empty() {
            lang = text(s, "language");
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 4000 {
            continue;
        }
        let n = match counts.iter_mut().find(|(l, _)| *l == lang) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                counts.push((lang.clone(), 1));
                1
            }
        };
        // The name of the release says best which one fits the video.
        let given = ["label", "movieReleaseName", "title"].iter().map(|k| text(s, k)).find(|t| !t.is_empty());
        let title = given.unwrap_or_else(|| format!("{} {}", addon, n));
        out.push(OutsideSub { lang, title, from: url, file: false, forced: false });
        if out.len() >= MAX_SUBS {
            break;
        }
    }
    out
}

fn is_sub_name(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("");
    name.contains('.') && ["srt", "vtt", "ass", "ssa"].iter().any(|e| ext.eq_ignore_ascii_case(e))
}

fn stem(name: &str) -> &str {
    name.rfind('.').map_or(name, |i| &name[..i])
}

/// "film.en.forced.srt" for "film.mkv" to ("en", "", true). `None` when it belongs to another film.
fn match_sub(film: &str, sub: &str, any: bool) -> Option<OutsideSub> {
    let (film, name) = (stem(film).to_lowercase(), stem(sub));
    let low = name.to_lowercase();
    let rest = match low.strip_prefix(film.as_str()) {
        // "Film 2.srt" is not for "Film.mkv".
        Some(r) if r.is_empty() || r.starts_with(|c: char| !c.is_alphanumeric() && c != ' ') => String::from(r),
        _ if any => low.clone(),
        _ => return None,
    };
    let words: Vec<&str> = rest.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    // "film.en.hi.srt" is English for the hard of hearing, not Hindi.
    let found: Vec<String> = words.iter().rev().take(4).filter_map(|w| known_language(w)).collect();
    let lang = found.iter().find(|l| *l != "hin").or(found.first()).cloned().unwrap_or_default();
    Some(OutsideSub { lang, title: String::from(sub), from: String::new(), file: true, forced: words.contains(&"forced") })
}

/// "en", "eng" or "english" to a code; empty words and names of films give nothing.
fn known_language(word: &str) -> Option<String> {
    if word.eq_ignore_ascii_case("und") {
        return None;
    }
    crate::app::language_code(word)
}

/// Subtitle files that belong to `film` in a folder listing.
pub fn pick_files(listing: &crate::files::Listing, folder: &str, film: &str, any: bool) -> Vec<OutsideSub> {
    let mut out: Vec<OutsideSub> = listing
        .items
        .iter()
        .filter(|i| !i.dir && is_sub_name(&i.name) && i.size > 0 && i.size < 8 * 1024 * 1024)
        .filter_map(|i| {
            let mut s = match_sub(film, &i.name, any)?;
            s.from = format!("/files/get?path={}", net::percent_encode(&format!("{}/{}", folder, i.name)));
            Some(s)
        })
        .collect();
    out.sort_by(|a, b| crate::files::natural(&a.title, &b.title));
    out
}

/// Next to the film, and in a "Subs" folder beside it.
pub fn find_files(folder: &str, film: &str) -> Vec<OutsideSub> {
    let list = |dir: &str| {
        let r = net::get(net::STREAMBUF_PORT, &format!("/files/list?subs=1&path={}", net::percent_encode(dir)), &[], 20, 4 * 1024 * 1024)?;
        if r.ok() { crate::files::parse_listing(&r.body) } else { None }
    };
    let here = match list(folder) {
        Some(l) => l,
        None => return Vec::new(),
    };
    // Alone in its folder, a film owns every subtitle there.
    let alone = here.items.iter().filter(|i| !i.dir && !is_sub_name(&i.name)).count() <= 1;
    let mut out = pick_files(&here, folder, film, alone);
    for sub in here.items.iter().filter(|i| i.dir && ["subs", "sub", "subtitles"].iter().any(|n| i.name.eq_ignore_ascii_case(n))) {
        let dir = format!("{}/{}", folder, sub.name);
        if let Some(l) = list(&dir) {
            out.extend(pick_files(&l, &dir, film, alone));
            // Series packs have one folder per episode.
            let own = l.items.iter().find(|i| i.dir && i.name.eq_ignore_ascii_case(stem(film)));
            if let Some(own) = own {
                let dir = format!("{}/{}", dir, own.name);
                if let Some(l) = list(&dir) {
                    out.extend(pick_files(&l, &dir, film, true));
                }
            }
        }
    }
    out
}

/// Asks one add-on. The link can hold a key: never log it.
pub fn fetch_addon_subs(url: &str, name: &str) -> Vec<OutsideSub> {
    fetch(url, 20).map(|b| parse_addon_subs(&b, name)).unwrap_or_default()
}

pub fn load_sub(s: &OutsideSub) -> Option<Vec<crate::subtitles::SubtitleCue>> {
    let body = if s.file {
        net::get(net::STREAMBUF_PORT, &s.from, &[], 20, 8 * 1024 * 1024).filter(|r| r.ok()).map(|r| r.body)?
    } else {
        fetch(&s.from, 25)?
    };
    let cues = crate::subtitles::parse_any(&crate::subtitles::decode_text(&body));
    if cues.is_empty() { None } else { Some(cues) }
}

// ---------------------------------------------------------------------------
// Cast photos (TVmaze: free, no key)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub role: String,
    pub photo: String,
    /// Number at TVmaze, 0 when not known there.
    pub id: u64,
}

pub fn person(v: &Value) -> Option<Person> {
    let photo = v.get("image").map(|i| text(i, "medium")).unwrap_or_default();
    let id = v.get("id").and_then(Value::as_u64).unwrap_or(0);
    Some(Person { name: text(v, "name"), role: String::new(), photo, id }).filter(|p| !p.name.is_empty())
}

pub fn parse_show_cast(body: &[u8]) -> Vec<Person> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let mut out: Vec<Person> = Vec::new();
    for c in v.as_array().unwrap_or(&[]) {
        if let Some(mut p) = c.get("person").and_then(person) {
            p.role = c.get("character").map(|r| text(r, "name")).unwrap_or_default();
            if !out.iter().any(|x| x.name == p.name) {
                out.push(p);
            }
        }
    }
    out
}

/// `app_extras.cast` of an add-on (`MetaMapper.kt`), photos in the size they are drawn.
pub fn parse_extras_cast(v: &Value) -> Vec<Person> {
    let mut out: Vec<Person> = Vec::new();
    for c in v.as_array().unwrap_or(&[]) {
        let mut photo = text(c, "photo");
        if let Some(at) = photo.find("://image.tmdb.org/t/p/") {
            let file = photo[at..].rsplit('/').next().unwrap_or("");
            photo = format!("https://image.tmdb.org/t/p/w185/{}", file);
        }
        let p = Person { name: String::from(text(c, "name").trim()), role: text(c, "character"), photo, id: 0 };
        if !p.name.is_empty() && !out.iter().any(|x| x.name == p.name) {
            out.push(p);
        }
        if out.len() == 20 {
            break;
        }
    }
    out
}

/// Everyone with exactly this name, those with a photo if there are any; someone else's face is
/// worse than none.
pub fn parse_people(body: &[u8], name: &str) -> Vec<Person> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let hits: Vec<Person> = v.as_array().unwrap_or(&[]).iter().filter_map(|r| r.get("person").and_then(person)).filter(|p| p.name.to_lowercase() == name.to_lowercase()).collect();
    if hits.iter().any(|p| !p.photo.is_empty()) { hits.into_iter().filter(|p| !p.photo.is_empty()).collect() } else { hits }
}

/// Parts played. Being oneself in a show is none.
pub fn parse_roles(body: &[u8]) -> usize {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    v.as_array().unwrap_or(&[]).iter().filter(|c| !c.get("self").and_then(Value::as_bool).unwrap_or(false)).count()
}

/// The one with the most parts, the first of them when equal.
pub fn most_roles(hits: Vec<Person>, roles: &[usize]) -> Option<Person> {
    let most = roles.iter().copied().max().unwrap_or(0);
    let at = roles.iter().position(|&n| n == most).unwrap_or(0);
    hits.into_iter().nth(at)
}

/// Someone at TVmaze by name. A singer can be called the same as an actress.
pub fn find_person(name: &str) -> Option<Person> {
    let mut hits = parse_people(&fetch(&format!("https://api.tvmaze.com/search/people?q={}", net::percent_encode(name)), 8)?, name);
    hits.truncate(4);
    if hits.len() < 2 {
        return hits.pop();
    }
    let roles: Vec<usize> = hits.iter().map(|p| fetch(&format!("https://api.tvmaze.com/people/{}/castcredits", p.id), 8).map_or(0, |b| parse_roles(&b))).collect();
    most_roles(hits, &roles)
}

fn show_id(imdb: &str) -> Option<u64> {
    fetch(&format!("https://api.tvmaze.com/lookup/shows?imdb={}", imdb), 10)
        .and_then(|b| json::parse_bytes(&b).ok())
        .and_then(|v| v.get("id").and_then(Value::as_u64))
}

/// Season, episode and minutes of every episode TVmaze knows.
pub fn parse_lengths(body: &[u8]) -> Vec<(u16, u16, u16)> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let n = |e: &Value, k: &str| e.get(k).and_then(Value::as_u64).filter(|&n| n > 0 && n < 10_000).map(|n| n as u16);
    v.as_array().unwrap_or(&[]).iter().filter_map(|e| Some((n(e, "season")?, n(e, "number")?, n(e, "runtime")?))).collect()
}

/// How long the episodes are, for add-ons that do not say (Cinemeta).
pub fn fetch_lengths(imdb: &str) -> Vec<(u16, u16, u16)> {
    show_id(imdb).and_then(|id| fetch(&format!("https://api.tvmaze.com/shows/{}/episodes", id), 12)).map(|b| parse_lengths(&b)).unwrap_or_default()
}

pub fn fetch_cast(t: &TitleRef, names: &[String], known: Vec<Person>) -> Vec<Person> {
    if known.iter().any(|p| !p.photo.is_empty()) {
        return known;
    }
    if t.series {
        if let Some(imdb) = t.imdb() {
            if let Some(id) = show_id(imdb) {
                let mut list = fetch(&format!("https://api.tvmaze.com/shows/{}/cast", id), 10).map(|b| parse_show_cast(&b)).unwrap_or_default();
                list.truncate(20);
                if !list.is_empty() {
                    return list;
                }
            }
        }
    }
    names
        .iter()
        .take(12)
        .map(|n| {
            let mut p = find_person(n).unwrap_or_else(|| Person { name: n.clone(), ..Person::default() });
            p.role = known.iter().find(|k| k.name == *n).map(|k| k.role.clone()).unwrap_or_default();
            p
        })
        .collect()
}
