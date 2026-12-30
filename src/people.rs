//! The page of a person from the cast (`CastDetailScreen.kt`): who they are and what else
//! they are in. Series come from TVmaze, films from Cinemeta's search, the text from Wikipedia.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::addons::MetaPreview;
use crate::app::{AppAction, AppState, DetailSection, NavKey, Screen};
use crate::extras::{fetch, person, text, Person};
use crate::feed;
use crate::json::{self, Value};
use crate::models::{long_date, MediaType};
use crate::net;

/// A person can lead to a title and that to another person. The oldest page is forgotten.
const MAX_PAGES: usize = 8;
const MAX_BIO: usize = 2400;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub id: u64,
    /// The big photo; the page starts with the small one from the cast row.
    pub photo: String,
    /// "1969-11-04"; empty when nobody said.
    pub born: String,
    pub died: String,
    pub country: String,
    pub shows: Vec<MetaPreview>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Focus {
    Bio,
    Tabs,
    Row,
}

/// The title the person was opened from, as it was left.
#[derive(Clone, Debug)]
struct From {
    meta: usize,
    previous: Screen,
    cast: Vec<Person>,
    cast_id: String,
    cast_idx: usize,
    season: u16,
    episode: usize,
}

#[derive(Clone, Debug)]
pub struct PersonPage {
    pub who: Person,
    pub facts: Facts,
    pub bio: String,
    /// Answers that are still on their way.
    pub left: usize,
    /// Newest first.
    titles: Vec<usize>,
    /// All, films, series.
    pub tab: usize,
    pub focus: Focus,
    pub idx: usize,
    /// The whole text is open.
    pub open: bool,
    pub today: String,
    from: From,
}

pub const TABS: [&str; 3] = ["All", "Movies", "Series"];

impl PersonPage {
    /// "Born: November 4, 1969 (age 57)"
    pub fn born_line(&self) -> String {
        let f = &self.facts;
        let born = long_date(&f.born);
        if born.is_empty() {
            return f.country.clone();
        }
        let died = long_date(&f.died);
        let mut s = format!("Born: {}", born);
        if !died.is_empty() {
            s.push_str(&format!(" \u{2014} \u{2020}{}", died));
        }
        if let Some(n) = age(&f.born, if died.is_empty() { &self.today } else { &f.died }) {
            s.push_str(&format!(" (age {})", n));
        }
        if !f.country.is_empty() {
            s.push_str(&format!("  \u{2022}  {}", f.country));
        }
        s
    }
}

fn ymd(s: &str) -> Option<(i64, i64, i64)> {
    let mut p = s.split('-').map(|n| n.parse::<i64>().ok());
    Some((p.next()??, p.next()??, p.next()??))
}

fn age(born: &str, until: &str) -> Option<i64> {
    let (a, b) = (ymd(born)?, ymd(until)?);
    let n = b.0 - a.0 - ((b.1, b.2) < (a.1, a.2)) as i64;
    Some(n).filter(|n| (0..130).contains(n))
}

/// Seconds since 1970 to "2026-12-30".
pub fn day_of(unix: i64) -> String {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}

// -- What the sites say -------------------------------------------------------

/// A person as TVmaze writes one.
pub fn parse_facts(v: &Value) -> Option<Facts> {
    let id = v.get("id").and_then(Value::as_u64)?;
    let photo = v.get("image").map(|i| text(i, "original")).unwrap_or_default();
    Some(Facts {
        id,
        photo,
        born: text(v, "birthday"),
        died: text(v, "deathday"),
        country: v.get("country").map(|c| text(c, "name")).unwrap_or_default(),
        shows: Vec::new(),
    })
}

/// The series someone has a part in. Being oneself in a talk show is no part, and without an
/// IMDb number nothing could be opened.
pub fn parse_shows(body: &[u8]) -> Vec<MetaPreview> {
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let mut out: Vec<MetaPreview> = Vec::new();
    for c in v.as_array().unwrap_or(&[]) {
        if c.get("self").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let show = match c.get("_embedded").and_then(|e| e.get("show")) {
            Some(s) => s,
            None => continue,
        };
        let id = show.get("externals").map(|e| text(e, "imdb")).unwrap_or_default();
        if !id.starts_with("tt") || out.iter().any(|m| m.id == id) {
            continue;
        }
        let year: String = text(show, "premiered").chars().take(4).collect();
        out.push(MetaPreview {
            type_name: String::from("series"),
            name: text(show, "name"),
            poster: Some(format!("https://images.metahub.space/poster/small/{}/img", id)),
            background: Some(format!("https://images.metahub.space/background/medium/{}/img", id)),
            release_info: Some(year).filter(|y| !y.is_empty()),
            id,
            ..MetaPreview::default()
        });
    }
    out
}

pub fn fetch_facts(who: &Person) -> Option<Facts> {
    let body = if who.id > 0 {
        fetch(&format!("https://api.tvmaze.com/people/{}", who.id), 10)?
    } else {
        fetch(&format!("https://api.tvmaze.com/search/people?q={}", net::percent_encode(&who.name)), 10)?
    };
    let v = json::parse_bytes(&body).ok()?;
    let mut f = match v.as_array() {
        Some(hits) => hits.iter().filter_map(|h| h.get("person")).find(|p| person(p).map_or(false, |p| p.name.to_lowercase() == who.name.to_lowercase())).and_then(parse_facts)?,
        None => parse_facts(&v)?,
    };
    f.shows = fetch(&format!("https://api.tvmaze.com/people/{}/castcredits?embed=show", f.id), 12).map(|b| parse_shows(&b)).unwrap_or_default();
    Some(f)
}

/// "(mə-KON-ə-hay; born 1969)" to "(born 1969)": how a name sounds is written in letters no TV font has.
fn without_sounds(s: &str) -> String {
    if let (Some(a), Some(b)) = (s.find('('), s.find(')')) {
        if a < b && a < 200 {
            if let Some(born) = s[a..b].find("born ") {
                return format!("{}({}", &s[..a], &s[a + born..]);
            }
        }
    }
    String::from(s)
}

/// The text about exactly this person. Two actors can have one name: the year of birth tells
/// them apart, and without it the text must at least be about someone in film or music.
pub fn pick_bio(body: &[u8], name: &str, born: &str) -> String {
    const WORK: [&str; 9] = ["actor", "actress", "comedian", "director", "filmmaker", "film", "television", "singer", "rapper"];
    let v = json::parse_bytes(body).unwrap_or(Value::Null);
    let want = name.to_lowercase();
    let year: String = born.chars().take(4).collect();
    let mut pages: Vec<&Value> = v.get("query").and_then(|q| q.get("pages")).and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
    pages.sort_by_key(|p| p.get("index").and_then(Value::as_u64).unwrap_or(99));
    for p in pages {
        let title = text(p, "title").to_lowercase();
        if title != want && title.strip_prefix(want.as_str()).map_or(true, |r| !r.starts_with(" (")) {
            continue;
        }
        let about = text(p, "extract");
        let start: String = about.chars().take(400).collect::<String>().to_lowercase();
        let short = text(p, "description").to_lowercase();
        let fits = if year.len() == 4 { start.contains(&year) || short.contains(&year) } else { WORK.iter().any(|w| short.contains(w) || start.contains(w)) };
        if !fits || about.is_empty() {
            continue;
        }
        let clean = without_sounds(&about);
        if clean.chars().count() <= MAX_BIO {
            return clean;
        }
        let cut: String = clean.chars().take(MAX_BIO).collect();
        return format!("{}\u{2026}", cut.trim_end());
    }
    String::new()
}

pub fn fetch_bio(name: &str, born: &str) -> String {
    let ask = format!("intitle:\"{}\" actor", name.replace('"', ""));
    let url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&format=json&formatversion=2&generator=search&gsrlimit=5&gsrsearch={}&prop=extracts%7Cdescription&exintro=1&explaintext=1&exlimit=5",
        net::percent_encode(&ask)
    );
    fetch(&url, 10).map(|b| pick_bio(&b, name, born)).unwrap_or_default()
}

// -- The page -----------------------------------------------------------------

impl AppState {
    pub fn person(&self) -> Option<&PersonPage> {
        self.people.last()
    }

    /// Cross on someone in the cast row.
    pub fn open_person(&mut self) -> AppAction {
        let who = match self.cast_list().get(self.detail_cast_idx) {
            Some(p) if !p.name.is_empty() => p.clone(),
            _ => return AppAction::None,
        };
        if self.people.len() >= MAX_PAGES {
            self.people.remove(0);
            self.people[0].from.previous = Screen::Home;
        }
        self.people.push(PersonPage {
            who,
            facts: Facts::default(),
            bio: String::new(),
            left: 0,
            titles: Vec::new(),
            tab: 0,
            focus: Focus::Row,
            idx: 0,
            open: false,
            today: String::new(),
            from: From {
                meta: self.detail_meta_idx,
                previous: self.previous_screen,
                cast: self.cast.clone(),
                cast_id: self.cast_id.clone(),
                cast_idx: self.detail_cast_idx,
                season: self.detail_season,
                episode: self.detail_episode_idx,
            },
        });
        self.screen = Screen::Person;
        AppAction::LoadPerson
    }

    /// Back on the title the person was opened from, at the same place.
    fn leave_person(&mut self) -> AppAction {
        let from = match self.people.pop() {
            Some(p) => p.from,
            None => {
                self.screen = Screen::Home;
                return AppAction::None;
            }
        };
        let same = self.detail_meta_idx == from.meta;
        let action = if same { AppAction::None } else { self.select_detail(from.meta) };
        self.screen = Screen::Detail;
        self.previous_screen = from.previous;
        if !same {
            self.cast = from.cast;
            self.cast_id = from.cast_id;
            self.detail_season = from.season;
            self.detail_episode_idx = from.episode;
        }
        self.detail_tab = 0;
        self.detail_cast_idx = from.cast_idx;
        self.detail_section = DetailSection::Cast;
        self.detail_scroll = self.detail_scroll_for(DetailSection::Cast);
        action
    }

    /// Titles in the tab that is open.
    pub fn person_titles(&self) -> Vec<usize> {
        let page = match self.person() {
            Some(p) => p,
            None => return Vec::new(),
        };
        page.titles
            .iter()
            .copied()
            .filter(|&i| match self.metas.get(i).map(|m| m.media_type) {
                Some(MediaType::Movie) => page.tab != 2,
                Some(MediaType::Series) => page.tab != 1,
                None => false,
            })
            .collect()
    }

    /// Films and series both: only then there is something to choose.
    pub fn person_has_tabs(&self) -> bool {
        let is = |t: MediaType| self.person().map_or(false, |p| p.titles.iter().any(|&i| self.metas.get(i).map_or(false, |m| m.media_type == t)));
        is(MediaType::Movie) && is(MediaType::Series)
    }

    /// The text does not fit beside the photo.
    pub fn person_long(&self) -> bool {
        self.person().map_or(false, |p| crate::gfx::person_text_is_long(&p.bio, self.menu_zoom()))
    }

    pub fn person_facts(&mut self, facts: Option<Facts>) {
        if let Some(mut f) = facts {
            let shows = core::mem::take(&mut f.shows);
            if let Some(p) = self.people.last_mut() {
                p.facts = f;
            }
            self.person_add(&shows, "series");
        }
    }

    pub fn person_films(&mut self, found: &[MetaPreview]) {
        let name = self.person().map(|p| p.who.name.to_lowercase()).unwrap_or_default();
        // A film with the name in its title is about the person, and a prize is no part.
        let part = |title: &str| (name.is_empty() || !title.contains(&name)) && !title.contains(" awards") && title != "the oscars";
        let films: Vec<MetaPreview> = found.iter().filter(|m| part(&m.name.to_lowercase())).cloned().collect();
        self.person_add(&films, "movie");
    }

    fn person_add(&mut self, list: &[MetaPreview], kind: &str) {
        let new = feed::merge(&mut self.metas, list, &feed::cinemeta(kind), feed::MAX_ROW);
        let here = self.person_titles().get(self.person().map_or(0, |p| p.idx)).copied();
        let metas = &self.metas;
        if let Some(p) = self.people.last_mut() {
            for i in new {
                if !p.titles.contains(&i) {
                    p.titles.push(i);
                }
            }
            p.titles.sort_by_key(|&i| core::cmp::Reverse(metas[i].year));
        }
        // Someone who already moved stays on the same title.
        let view = self.person_titles();
        if let Some(p) = self.people.last_mut() {
            if p.idx > 0 {
                p.idx = here.and_then(|h| view.iter().position(|&i| i == h)).unwrap_or(0);
            }
        }
    }

    pub fn handle_person(&mut self, key: NavKey) -> AppAction {
        let view = self.person_titles();
        let (tabs, long) = (self.person_has_tabs(), self.person_long());
        let page = match self.people.last_mut() {
            Some(p) => p,
            None => return self.leave_person(),
        };
        if page.open {
            if matches!(key, NavKey::Back | NavKey::Select) {
                page.open = false;
            }
            return AppAction::None;
        }
        let turn = match key {
            NavKey::PrevPage => -1,
            NavKey::NextPage => 1,
            NavKey::Left if page.focus == Focus::Tabs => -1,
            NavKey::Right if page.focus == Focus::Tabs => 1,
            _ => 0,
        };
        if turn != 0 {
            if tabs {
                page.tab = (page.tab as i32 + turn).clamp(0, 2) as usize;
                page.idx = 0;
            }
            return AppAction::None;
        }
        match (page.focus, key) {
            (_, NavKey::Back) => return self.leave_person(),
            (Focus::Bio, NavKey::Select) => page.open = long,
            (Focus::Bio, NavKey::Down) => page.focus = if tabs { Focus::Tabs } else { Focus::Row },
            (Focus::Tabs, NavKey::Up) if long => page.focus = Focus::Bio,
            (Focus::Tabs, NavKey::Down | NavKey::Select) => page.focus = Focus::Row,
            (Focus::Row, NavKey::Up) if tabs => page.focus = Focus::Tabs,
            (Focus::Row, NavKey::Up) if long => page.focus = Focus::Bio,
            (Focus::Row, NavKey::Left) => page.idx = page.idx.saturating_sub(1),
            (Focus::Row, NavKey::Right) if page.idx + 1 < view.len() => page.idx += 1,
            (Focus::Row, NavKey::Select) => {
                if let Some(&i) = view.get(page.idx) {
                    return self.select_detail(i);
                }
            }
            _ => {}
        }
        AppAction::None
    }
}
