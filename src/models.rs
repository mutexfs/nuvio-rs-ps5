//! Dynamic media/addon models shared by app state, addon aggregation and renderer.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MediaType {
    Movie,
    Series,
}

impl MediaType {
    pub const fn api_str(self) -> &'static str {
        match self {
            MediaType::Movie => "movie",
            MediaType::Series => "series",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            MediaType::Movie => "MOVIE",
            MediaType::Series => "SERIES",
        }
    }

    /// Nuvio HeroPreview.contentTypeText ("Movie" / "Series").
    pub const fn hero_label(self) -> &'static str {
        match self {
            MediaType::Movie => "Movie",
            MediaType::Series => "Series",
        }
    }

    pub const fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("series") || s.eq_ignore_ascii_case("tv") {
            MediaType::Series
        } else {
            MediaType::Movie
        }
    }
}

/// Public MetaHub clearlogo used by Cinemeta/Nuvio for TMDB title logos.
pub fn metahub_logo_url(imdb_id: &str) -> String {
    format!("https://images.metahub.space/logo/medium/{}/img", imdb_id)
}

/// MetaHub serves posters as WebP by default (not decodable by stb_image).
/// The same asset is available as JPEG by appending `.jpg`, which keeps the
/// Cinemeta catalog posters loading through ps5-streambuf `/fetch`.
/// TMDB originals can be 4K files of 5 to 9 MB; the menus are 1920 wide, so that size is asked for.
pub fn normalize_image_url(url: &str) -> String {
    let u = url.trim();
    if u.starts_with("https://images.metahub.space/poster/") && u.ends_with("/img") {
        let mut s = String::with_capacity(u.len() + 4);
        s.push_str(u);
        s.push_str(".jpg");
        s
    } else if u.contains("://image.tmdb.org/t/p/original/") && !u.ends_with(".svg") {
        u.replacen("/t/p/original/", "/t/p/w1920/", 1)
    } else {
        String::from(u)
    }
}

/// The name of a title as a picture. TMDB originals go up to 9 MB for something drawn small, and
/// TMDB makes a PNG of an SVG, which cannot be read here.
pub fn normalize_logo_url(url: &str) -> String {
    let u = url.trim();
    if !u.contains("://image.tmdb.org/t/p/") {
        return normalize_image_url(u);
    }
    let s = u.replacen("/t/p/original/", "/t/p/w780/", 1);
    match s.strip_suffix(".svg") {
        Some(name) => format!("{}.png", name),
        None => s,
    }
}

/// "2013-05-16T00:00:00.000Z" -> "May 16, 2013", empty for anything else.
pub fn long_date(s: &str) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut parts = s.split('T').next().unwrap_or("").split('-').map(|n| n.parse::<usize>().unwrap_or(0));
    match (parts.next(), parts.next(), parts.next()) {
        (Some(y), Some(m), Some(d)) if y > 1800 && (1..=12).contains(&m) && (1..=31).contains(&d) => format!("{} {}, {}", MONTHS[m - 1], d, y),
        _ => String::new(),
    }
}

#[derive(Clone, Debug)]
pub struct Episode {
    pub id: String,
    pub season: u16,
    pub episode: u16,
    pub title: String,
    pub overview: String,
    pub thumbnail: String,
    pub released: String,
    /// Minutes; 0 when nobody said.
    pub runtime: u16,
}

impl Episode {
    pub fn empty(season: u16, episode: u16) -> Self {
        Self {
            id: String::new(),
            season,
            episode,
            title: String::new(),
            overview: String::new(),
            thumbnail: String::new(),
            released: String::new(),
            runtime: 0,
        }
    }

    /// `formatEpisodeRuntime` of EpisodesSection.kt.
    pub fn runtime_label(&self) -> String {
        match (self.runtime / 60, self.runtime % 60) {
            (0, 0) => String::new(),
            (0, m) => format!("{}m", m),
            (h, 0) => format!("{}h", h),
            (h, m) => format!("{}h {}m", h, m),
        }
    }

    /// "2013-05-16T00:00:00.000Z" -> "May 16, 2013".
    pub fn date_label(&self) -> String {
        long_date(&self.released)
    }

    pub fn label(&self) -> String {
        if self.title.is_empty() {
            format!("E{:02}", self.episode)
        } else {
            format!("E{:02}  {}", self.episode, self.title)
        }
    }
}

#[derive(Clone, Debug)]
pub struct MetaItem {
    /// As its add-on calls it. Library, progress and account go by this.
    pub id: String,
    /// IMDb's, when an add-on with its own IDs also knows that one.
    pub imdb: String,
    pub media_type: MediaType,
    pub name: String,
    pub description: String,
    pub poster: String,
    pub background: String,
    pub logo: String,
    pub year: u16,
    /// Age rating badge (PG-13, R, TV-MA) — Cinemeta/Nuvio `ageRating`.
    pub rating: String,
    pub imdb_rating: String,
    pub runtime: String,
    pub genres: Vec<String>,
    pub badge: String,
    pub addon_name: String,
    pub addon_base: String,
    pub catalog_id: String,
    pub catalog_name: String,
    pub episodes: Vec<Episode>,
    pub cast: Vec<String>,
    /// The cast with roles and photos, from add-ons that know them.
    pub people: Vec<crate::extras::Person>,
    pub director: String,
    pub country: String,
    pub language: String,
    pub status: String,
    pub trailer: String,
    /// From the saved Home rows; a new answer of the add-on replaces it.
    pub saved: bool,
}

impl MetaItem {
    /// What other add-ons and services know the title by.
    pub fn lookup_id(&self) -> &str {
        if self.imdb.is_empty() { &self.id } else { &self.imdb }
    }

    /// Its own ID, unless only the IMDb one is stored (up to 0.14.7 that one was used).
    pub fn stored_id(&self, has: impl Fn(&str) -> bool) -> &str {
        if !has(&self.id) && has(self.lookup_id()) { self.lookup_id() } else { &self.id }
    }

    pub fn empty() -> Self {
        Self {
            id: String::new(),
            imdb: String::new(),
            media_type: MediaType::Movie,
            name: String::new(),
            description: String::new(),
            poster: String::new(),
            background: String::new(),
            logo: String::new(),
            year: 0,
            rating: String::new(),
            imdb_rating: String::new(),
            runtime: String::new(),
            genres: Vec::new(),
            badge: String::new(),
            addon_name: String::new(),
            addon_base: String::new(),
            catalog_id: String::new(),
            catalog_name: String::new(),
            episodes: Vec::new(),
            cast: Vec::new(),
            people: Vec::new(),
            director: String::new(),
            country: String::new(),
            language: String::new(),
            status: String::new(),
            trailer: String::new(),
            saved: false,
        }
    }

    pub fn genres_label(&self) -> String {
        let mut out = String::new();
        for (i, g) in self.genres.iter().take(3).enumerate() {
            if i > 0 {
                out.push_str("  \u{2022}  ");
            }
            out.push_str(g);
        }
        out
    }

    /// Nuvio `formatRuntime`: "169 min" and "2h49min" -> "2h 49m"; leaves already formatted values intact.
    pub fn runtime_display(&self) -> String {
        let s = self.runtime.trim();
        if s.is_empty() {
            return String::new();
        }
        let lower = s.to_ascii_lowercase();
        if lower.ends_with("min") {
            let (hours, rest) = lower.split_once('h').unwrap_or(("0", lower.as_str()));
            let digits: String = rest.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
            if let (Ok(hours), Ok(minutes)) = (hours.trim().parse::<u16>(), digits.parse::<u16>()) {
                let total = hours as u32 * 60 + minutes as u32;
                let h = total / 60;
                let m = total % 60;
                return if h > 0 && m > 0 {
                    format!("{}h {}m", h, m)
                } else if h > 0 {
                    format!("{}h", h)
                } else {
                    format!("{}m", m)
                };
            }
        }
        String::from(s)
    }

    pub fn meta_line(&self) -> String {
        let mut out = String::new();
        if self.year > 0 {
            out.push_str(&format!("{}", self.year));
        }
        let rt = self.runtime_display();
        if !rt.is_empty() {
            if !out.is_empty() {
                out.push_str("  |  ");
            }
            out.push_str(&rt);
        }
        if !self.rating.is_empty() {
            if !out.is_empty() {
                out.push_str("  |  ");
            }
            out.push_str(&self.rating);
        }
        if !self.imdb_rating.is_empty() {
            if !out.is_empty() {
                out.push_str("  |  ");
            }
            out.push_str("IMDb ");
            out.push_str(&self.imdb_rating);
        }
        out
    }

    pub fn seasons(&self) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        for e in &self.episodes {
            if !out.contains(&e.season) {
                out.push(e.season);
            }
        }
        out.sort_unstable();
        if out.is_empty() {
            out.push(1);
        }
        out
    }

    pub fn episodes_in_season(&self, season: u16) -> Vec<usize> {
        let mut out = Vec::new();
        for (i, e) in self.episodes.iter().enumerate() {
            if e.season == season {
                out.push(i);
            }
        }
        out
    }

    pub fn first_episode_in_season(&self, season: u16) -> Option<usize> {
        self.episodes.iter().position(|e| e.season == season)
    }
}

#[derive(Clone, Debug)]
pub struct HomeRowData {
    pub key: String,
    pub title: String,
    pub indices: Vec<usize>,
    pub show_addon_name: bool,
}

pub fn parse_year(release_info: &str, fallback: u16) -> u16 {
    let b = release_info.as_bytes();
    for i in 0..b.len().saturating_sub(3) {
        if b[i].is_ascii_digit()
            && b[i + 1].is_ascii_digit()
            && b[i + 2].is_ascii_digit()
            && b[i + 3].is_ascii_digit()
        {
            let y = (b[i] - b'0') as u16 * 1000
                + (b[i + 1] - b'0') as u16 * 100
                + (b[i + 2] - b'0') as u16 * 10
                + (b[i + 3] - b'0') as u16;
            if (1900..=2100).contains(&y) {
                return y;
            }
        }
    }
    fallback
}
