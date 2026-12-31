//! Seed catalog with real IMDb ids/TMDB artwork + MetaHub clearlogos, movies + TV series episodes.
//! Used offline and as fallback until Stremio addon catalogs are loaded (Cinemeta is default).

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::models::{metahub_logo_url, Episode, HomeRowData, MediaType, MetaItem};

const IMG: &str = "https://image.tmdb.org/t/p/w500";
const BACKDROP: &str = "https://image.tmdb.org/t/p/w1280";
const META_BG: &str = "https://images.metahub.space/background/medium";

#[allow(clippy::too_many_arguments)]
fn movie(
    imdb_id: &str,
    title: &str,
    year: u16,
    runtime: &str,
    age_rating: &str,
    imdb_rating: &str,
    badge: &str,
    genres: &[&str],
    desc: &str,
    poster_path: &str,
    backdrop_path: &str,
) -> MetaItem {
    let mut g = Vec::new();
    for x in genres {
        g.push(String::from(*x));
    }
    MetaItem {
        id: String::from(imdb_id),
        imdb: String::new(),
        media_type: MediaType::Movie,
        name: String::from(title),
        description: String::from(desc),
        poster: format!("{}{}", IMG, poster_path),
        background: if backdrop_path.starts_with("http") {
            String::from(backdrop_path)
        } else {
            format!("{}{}", BACKDROP, backdrop_path)
        },
        logo: metahub_logo_url(imdb_id),
        year,
        rating: String::from(age_rating),
        imdb_rating: String::from(imdb_rating),
        runtime: String::from(runtime),
        genres: g,
        badge: String::from(badge),
        addon_name: String::from("CINEMETA"),
        addon_base: String::new(),
        catalog_id: String::from("seed"),
        catalog_name: String::from("Popular"),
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

#[allow(clippy::too_many_arguments)]
fn series(
    imdb_id: &str,
    title: &str,
    year: u16,
    age_rating: &str,
    imdb_rating: &str,
    badge: &str,
    genres: &[&str],
    desc: &str,
    poster_path: &str,
    backdrop_path: &str,
    eps: &[(u16, u16, &str, &str)],
) -> MetaItem {
    let mut item = movie(
        imdb_id,
        title,
        year,
        "TV SERIES",
        age_rating,
        imdb_rating,
        badge,
        genres,
        desc,
        poster_path,
        backdrop_path,
    );
    item.media_type = MediaType::Series;
    item.runtime = String::new();
    item.episodes = eps
        .iter()
        .map(|&(s, e, t, o)| Episode {
            id: format!("{}:{}:{}", imdb_id, s, e),
            season: s,
            episode: e,
            title: String::from(t),
            overview: String::from(o),
            thumbnail: String::new(),
            released: String::new(),
            runtime: 0,
        })
        .collect();
    item
}

/// Returns the built-in seed catalog (first ids are movies, then series).
pub fn seed_metas() -> Vec<MetaItem> {
    let mut v = vec![
        {
            let mut m = movie(
                "tt0816692",
                "Interstellar",
                2014,
                "169 min",
                "PG-13",
                "8.7",
                "4K REMUX DV",
                &["Adventure", "Sci-Fi"],
                "In a dystopian future where Earth has become near-uninhabitable, a team of astronauts embark on a mission to find a new home for humanity.",
                "/gEU2QniE6E77NI6lCU6MxlNBvIx.jpg",
                "/xJHokMbljvjADYdit5fK5VQsXEG.jpg",
            );
            m.cast = vec![String::from("Matthew McConaughey"), String::from("Anne Hathaway"), String::from("Jessica Chastain")];
            m.director = String::from("Christopher Nolan");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("LY19rHKAaAg");
            m
        },
        {
            let mut m = movie(
                "tt15239678",
                "Dune: Part Two",
                2024,
                "167 min",
                "PG-13",
                "8.5",
                "4K REMUX HDR",
                &["Adventure", "Sci-Fi"],
                "Paul Atreides unites with Chani and the Fremen while seeking revenge against the conspirators who destroyed his family.",
                "/1pdfLvkbY9ohJlCjQH2CZjjYVvJ.jpg",
                "/xOMo8BRK7PfcJv9JCnx7s5hj0PX.jpg",
            );
            m.cast = vec![String::from("Timothee Chalamet"), String::from("Zendaya"), String::from("Rebecca Ferguson")];
            m.director = String::from("Denis Villeneuve");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("U2Qp5pL3ovA");
            m
        },
        {
            let mut m = movie(
                "tt15398776",
                "Oppenheimer",
                2023,
                "181 min",
                "R",
                "8.3",
                "4K REMUX HDR",
                &["Drama", "History"],
                "The story of J. Robert Oppenheimer and his role in the development of the atomic bomb during World War II.",
                "/8Gxv8gSFCU0XGDykEGv7zR1n2ua.jpg",
                "/fm6KqXpk3M2HVveHwCrBSSBaO0V.jpg",
            );
            m.cast = vec![String::from("Cillian Murphy"), String::from("Emily Blunt"), String::from("Matt Damon")];
            m.director = String::from("Christopher Nolan");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("qiuSBWVdgLI");
            m
        },
        {
            let mut m = movie(
                "tt1856101",
                "Blade Runner 2049",
                2017,
                "164 min",
                "R",
                "8.0",
                "4K REMUX DV",
                &["Sci-Fi", "Thriller"],
                "Young Blade Runner K discovers a secret that could tip the balance of power and plunge what remains of society into chaos.",
                "/gajva2L0rPYkEWjzgFlBXCAVBE5.jpg",
                "/ilRyazdMJwN05exqhwK4tMKBYZs.jpg",
            );
            m.cast = vec![String::from("Harrison Ford"), String::from("Ryan Gosling"), String::from("Ana de Armas")];
            m.director = String::from("Denis Villeneuve");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("geFtxCSz8xI");
            m
        },
        {
            let mut m = movie(
                "tt2543164",
                "Arrival",
                2016,
                "116 min",
                "PG-13",
                "7.9",
                "4K REMUX HDR",
                &["Mystery", "Sci-Fi"],
                "A linguist is recruited by the military to communicate with alien lifeforms after mysterious spacecraft land around the world.",
                "/x2FJsf1ElAgr63Y3PNPtJrcmpoe.jpg",
                "https://images.metahub.space/background/medium/tt2543164/img",
            );
            let _ = META_BG;
            m.cast = vec![String::from("Amy Adams"), String::from("Jeremy Renner"), String::from("Forest Whitaker")];
            m.director = String::from("Denis Villeneuve");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("7W1m5ER3I1Y");
            m
        },
        {
            let mut m = movie(
                "tt0468569",
                "The Dark Knight",
                2008,
                "152 min",
                "PG-13",
                "9.0",
                "4K REMUX HDR",
                &["Action", "Crime", "Drama"],
                "Batman raises the stakes in his war on crime as the Joker pushes Gotham City into anarchy and tests the Dark Knight's limits.",
                "/qJ2tW6WMUDux911r6m7haRef0WH.jpg",
                "/hZkgoQYus5vegHoetLkCJzb17zJ.jpg",
            );
            m.cast = vec![String::from("Christian Bale"), String::from("Heath Ledger"), String::from("Aaron Eckhart")];
            m.director = String::from("Christopher Nolan");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("_PZpmTj1Q8Q");
            m
        },
        {
            let mut m = movie(
                "tt1375666",
                "Inception",
                2010,
                "148 min",
                "PG-13",
                "8.8",
                "4K REMUX HDR",
                &["Action", "Sci-Fi", "Thriller"],
                "A thief who steals corporate secrets through dream-sharing technology is given the inverse task of planting an idea.",
                "/oYuLEt3zVCKq57qu2F8dT7NIa6f.jpg",
                "/s3TBrRGB1iav7gFOCNx3H31MoES.jpg",
            );
            m.cast = vec![String::from("Leonardo DiCaprio"), String::from("Joseph Gordon-Levitt"), String::from("Elliot Page")];
            m.director = String::from("Christopher Nolan");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("cdx31ak4KbQ");
            m
        },
        {
            let mut m = movie(
                "tt0133093",
                "The Matrix",
                1999,
                "136 min",
                "R",
                "8.7",
                "4K REMUX DV",
                &["Action", "Sci-Fi"],
                "A hacker learns from mysterious rebels about the true nature of his reality and his role in the war against its controllers.",
                "/f89U3ADr1oiB1s9GkdPOEpXUk5H.jpg",
                "/icmmSD4vTTDKOq2vvdulafOGw93.jpg",
            );
            m.cast = vec![String::from("Keanu Reeves"), String::from("Laurence Fishburne"), String::from("Carrie-Anne Moss")];
            m.director = String::from("Lana Wachowski, Lilly Wachowski");
            m.country = String::from("United States");
            m.status = String::from("Released");
            m.trailer = String::from("FVI84Dfx2-I");
            m
        },
        {
            let mut m = series(
                "tt0903747",
                "Breaking Bad",
                2008,
                "TV-MA",
                "9.5",
                "4K REMUX HDR",
                &["Crime", "Drama", "Thriller"],
                "A chemistry teacher diagnosed with cancer turns to manufacturing methamphetamine to secure his family's future.",
                "/ggFHVNu6YYI5L9pCfOacjizRGt.jpg",
                "https://images.metahub.space/background/medium/tt0903747/img",
                &[
                    (1, 1, "Pilot", "Walter White takes his first step into a life of crime."),
                    (1, 2, "Cat's in the Bag...", "Walt and Jesse deal with the fallout of their first cook."),
                    (1, 3, "...And the Bag's in the River", "Walt confronts the consequences of his choices."),
                    (2, 1, "Seven Thirty-Seven", "Walt and Jesse try to clean up a dangerous mess."),
                    (2, 2, "Grilled", "A tense road trip puts the pair in mortal danger."),
                ],
            );
            m.cast = vec![String::from("Bryan Cranston"), String::from("Aaron Paul"), String::from("Anna Gunn")];
            m.director = String::from("Vince Gilligan");
            m.country = String::from("United States");
            m.status = String::from("Ended");
            m.trailer = String::from("VFkjBy2b50Q");
            m
        },
        {
            let mut m = series(
                "tt4574334",
                "Stranger Things",
                2016,
                "TV-14",
                "8.7",
                "4K REMUX DV",
                &["Drama", "Horror", "Sci-Fi"],
                "When a young boy vanishes, a small town uncovers a mystery involving secret experiments and terrifying supernatural forces.",
                "/49WJfeN0moxb9IPfGn8AIqMGskD.jpg",
                "https://images.metahub.space/background/medium/tt4574334/img",
                &[
                    (1, 1, "The Vanishing of Will Byers", "A boy disappears on his way home from a friend's house."),
                    (1, 2, "The Weirdo on Maple Street", "Lucas, Mike and Dustin meet a strange girl in the woods."),
                    (1, 3, "Holly, Jolly", "The search for Will intensifies across Hawkins."),
                    (2, 1, "Madmax", "A new girl arrives in Hawkins as strange events escalate."),
                    (2, 2, "Trick or Treat, Freak", "The party celebrates Halloween with unexpected visitors."),
                ],
            );
            m.cast = vec![String::from("Millie Bobby Brown"), String::from("Finn Wolfhard"), String::from("Winona Ryder")];
            m.director = String::from("The Duffer Brothers");
            m.country = String::from("United States");
            m.status = String::from("Ended");
            m.trailer = String::from("mnd7sFt5c3A");
            m
        },
    ];
    // Keep the seed catalog stable and sorted by the original ids order.
    for m in v.iter_mut() {
        if m.addon_name.is_empty() {
            m.addon_name = String::from("CINEMETA");
        }
    }
    v
}

/// Builds default home rows from indices in the metas vector.
pub fn seed_home_rows(metas: &[MetaItem]) -> Vec<HomeRowData> {
    let n = metas.len();
    let pick = |ids: &[usize]| -> Vec<usize> {
        ids.iter().copied().filter(|&i| i < n).collect()
    };
    vec![
        HomeRowData {
            key: String::from("continue-watching"),
            title: String::from("Continue Watching"),
            indices: pick(&[0, 8, 9, 1, 3, 2, 4]),
            show_addon_name: false,
        },
        HomeRowData {
            key: String::from("catalog:movie:top"),
            title: String::from("Popular · Movies"),
            indices: pick(&[0, 1, 2, 3, 4, 5, 6, 7]),
            show_addon_name: true,
        },
        HomeRowData {
            key: String::from("catalog:series:top"),
            title: String::from("Popular · Series"),
            indices: pick(&[8, 9]),
            show_addon_name: true,
        },
    ]
}

pub fn genre_list(metas: &[MetaItem]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in metas {
        for g in &m.genres {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(g)) {
                out.push(g.clone());
            }
        }
    }
    out.sort();
    out
}

#[allow(dead_code)]
pub fn empty() -> &'static [MetaItem] { &[] }
