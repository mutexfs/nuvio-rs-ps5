extern crate alloc;

#[path = "../../src/account.rs"]
mod account;
#[path = "../../src/progress.rs"]
mod progress;
#[path = "../../src/addons.rs"]
mod addons;
#[path = "../../src/bg.rs"]
mod bg;
#[path = "../../src/feed.rs"]
mod feed;
#[path = "../../src/app.rs"]
mod app;
#[path = "../../src/catalog.rs"]
mod catalog;
#[path = "../../src/debrid.rs"]
mod debrid;
#[path = "../../src/qr.rs"]
mod qr;
#[path = "../../src/font.rs"]
mod font;
#[path = "../../src/emoji.rs"]
mod emoji;
#[path = "../../src/files.rs"]
mod files;
#[path = "../../src/fs.rs"]
mod fs;
#[path = "../../src/gfx.rs"]
mod gfx;
#[path = "../../src/gpu_ui.rs"]
mod gpu_ui;
#[path = "../../src/scrub.rs"]
mod scrub;
#[path = "../../src/info.rs"]
mod info;
mod row_test;
mod gpu_soft;
#[path = "../../src/image.rs"]
mod image;
#[path = "../../src/json.rs"]
mod json;
#[path = "../../src/models.rs"]
mod models;
#[path = "../../src/choices.rs"]
mod choices;
#[path = "../../src/panel.rs"]
mod panel;
#[path = "../../src/extras.rs"]
mod extras;
#[path = "../../src/people.rs"]
mod people;
#[path = "../../src/share.rs"]
mod share;
#[path = "../../src/trailer.rs"]
mod trailer;
#[path = "../../src/motion.rs"]
mod motion;
mod new_features;
#[path = "../../src/net.rs"]
mod net;
#[path = "../../src/streams.rs"]
mod streams;
#[path = "../../src/subtitles.rs"]
mod subtitles;
#[path = "../../src/autosync.rs"]
mod autosync;
mod autosync_test;
#[path = "../../src/theme.rs"]
mod theme;
#[path = "../../src/usenet_cfg.rs"]
mod usenet_cfg;

use std::fs::File;
use std::io::Write;
use std::fs as stdfs;

use app::{AddonRow, AppAction, AppState, DetailSection, NavKey, Screen};
use image::{ImageStore, Texture};
use models::MediaType;
use streams::SortOrder;
use subtitles::{active_cue, parse_srt};
use usenet_cfg::{parse_health, parse_probe, UsenetConfig};

const W: usize = gfx::WIDTH;
const H: usize = gfx::HEIGHT;

fn crc32(data: &[u8], mut crc: u32) -> u32 {
    crc = !crc;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            if a >= 65521 {
                a -= 65521;
            }
            b += a;
            if b >= 65521 {
                b -= 65521;
            }
        }
    }
    (b << 16) | a
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..], 0);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn preview_size() -> usize {
    std::env::var("NUVIO_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// The answers come one by one; what is shown stays where it is.
fn person_order(fb: &mut Vec<u32>, images: &mut image::ImageStore, films: &[addons::MetaPreview]) {
    use people::{Answer, Next, BIO, FACTS, FILMS, SERIES};
    let show = |i: usize, year: &str| (addons::MetaPreview { id: format!("tt80000{:02}", i), type_name: "series".into(), name: format!("Series {}", i), release_info: Some(year.into()), ..Default::default() }, String::new());
    let open = |id: u64| {
        let mut st = AppState::new();
        st.screen = Screen::Detail;
        st.detail_meta_idx = 8;
        st.detail_section = DetailSection::Cast;
        st.handle_key(app::NavKey::Select);
        st.people[0].who.id = id;
        st.people[0].today = "2026-12-30".into();
        let (who, series_now) = st.person_asks(1).unwrap();
        assert_eq!((series_now, who.id), (id > 0, id));
        assert_eq!(st.person().unwrap().wait, FACTS | FILMS | SERIES | BIO);
        st
    };
    let facts = || Some(people::Facts { id: 7, born: "1956-03-07".into(), country: "United States".into(), ..Default::default() });
    let years = |st: &AppState| st.person_titles().iter().map(|&i| st.metas[i].year).collect::<Vec<_>>();

    // Without the number, the series and the text wait for the facts.
    let mut st = open(0);
    let name = st.person().unwrap().who.name.clone();
    assert_eq!(st.person_answer(Answer::Facts(facts())), [Next::Series(7), Next::Bio(name.clone(), "1956-03-07".into())]);
    assert_eq!(st.person().unwrap().wait, FILMS | SERIES | BIO);
    // Nobody found: no series to wait for, the text is still asked.
    let mut st = open(0);
    assert_eq!(st.person_answer(Answer::Facts(None)), [Next::Bio(name.clone(), "".into())]);
    assert_eq!(st.person().unwrap().wait, FILMS | BIO);

    // With the number they do not: the films show while the rest is on its way.
    let mut st = open(7);
    assert!(st.person_answer(Answer::Films(films[..6].to_vec())).is_empty());
    assert_eq!((st.person().unwrap().wait, st.person_titles().len()), (FACTS | SERIES | BIO, 6));
    assert_eq!(st.person_answer(Answer::Facts(facts())), [Next::Bio(name, "1956-03-07".into())]);
    gpu_soft::render_app(fb, &st, images);
    save_png("/work/previews/person_half.png", fb);
    // Not moved yet: a newer series goes to the front.
    st.person_answer(Answer::Series(vec![show(1, "2025")]));
    assert_eq!(years(&st)[0], 2025);
    // Moved: what comes now goes at the end, and every tile stays where it was.
    st.handle_key(app::NavKey::Right);
    let (before, idx) = (st.person_titles(), st.person().unwrap().idx);
    st.person_answer(Answer::Series(vec![show(2, "1999"), show(3, "2030")]));
    let after = st.person_titles();
    assert_eq!((&after[..before.len()], st.person().unwrap().idx), (&before[..], idx));
    assert_eq!(years(&st)[before.len()..], [2030, 1999]);
    st.person_answer(Answer::Bio("A text.".into()));
    assert_eq!((st.person().unwrap().wait, st.person().unwrap().bio.as_str()), (0, "A text."));

    // MetaHub first; when it has no poster, TVmaze's picture, not the backdrop.
    let mut st = open(7);
    let mut one = show(9, "2020");
    one.0.poster = Some("https://images.metahub.space/poster/small/tt8000009/img".into());
    one.0.background = Some("https://images.metahub.space/background/medium/tt8000009/img".into());
    one.1 = "https://pictures.test/spare.jpg".into();
    st.person_answer(Answer::Series(vec![one]));
    let (meta, page) = (&st.metas[st.person_titles()[0]], st.person().unwrap());
    let mut pictures = image::ImageStore::new();
    let first = gfx::person_key(&pictures, meta, page);
    assert_eq!(first, image::card_key("https://images.metahub.space/poster/small/tt8000009/img.jpg"));
    // Nothing listens here, so the download fails.
    pictures.ensure(&first);
    for _ in 0..500 {
        if pictures.pending_len() == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        pictures.pump();
    }
    assert!(pictures.has_failed(&first));
    assert_eq!(gfx::person_key(&pictures, meta, page), image::card_key("https://pictures.test/spare.jpg"));
    println!("PASS the answers about a person");
}

/// The way through people and titles and back, then how the page looks in every size.
fn person_page(fb: &mut Vec<u32>, images: &mut image::ImageStore) {
    use app::NavKey::*;
    let shows = br#"[
        {"self":true,"_embedded":{"show":{"name":"Talk Show","premiered":"2010-01-01","externals":{"imdb":"tt0000009"}}}},
        {"self":false,"_embedded":{"show":{"name":"Breaking Bad","premiered":"2008-01-20","externals":{"imdb":"tt0903747"},"image":{"medium":"https://pictures.test/medium.jpg","original":"https://pictures.test/big.jpg"}}}},
        {"self":false,"_embedded":{"show":{"name":"Breaking Bad","premiered":"2008-01-20","externals":{"imdb":"tt0903747"}}}},
        {"self":false,"_embedded":{"show":{"name":"No number","premiered":null,"externals":{"imdb":null}}}},
        {"self":false,"_embedded":{"show":{"name":"Your Honor","premiered":"2020-12-06","externals":{"imdb":"tt7440726"}}}}]"#;
    let shows = people::parse_shows(shows);
    assert_eq!(shows.iter().map(|s| s.0.name.as_str()).collect::<Vec<_>>(), ["Breaking Bad", "Your Honor"]);
    assert_eq!((shows[0].1.as_str(), shows[1].1.as_str()), ("https://pictures.test/medium.jpg", ""));
    let v = json::parse_bytes(br#"{"id":14245,"name":"Bryan Cranston","country":{"name":"United States"},"birthday":"1956-03-07","deathday":null,"image":{"medium":"m","original":"o"}}"#).unwrap();
    let mut facts = people::parse_facts(&v).unwrap();
    assert_eq!((facts.id, facts.photo.as_str(), facts.died.as_str()), (14245, "o", ""));

    // Two people with one name: the year of birth decides.
    let two = r#"{"query":{"pages":[
        {"index":2,"title":"Michelle Williams (singer)","description":"American singer (born 1979)","extract":"Tenitra Michelle Williams (born July 23, 1979) is a singer."},
        {"index":3,"title":"List of awards received by Michelle Williams","extract":"Awards 1980"},
        {"index":1,"title":"Michelle Williams (actress)","description":"American actress (born 1980)","extract":"Michelle Ingrid Williams (mi-SHEL; born September 9, 1980) is an actress."}]}}"#;
    assert_eq!(people::pick_bio(two.as_bytes(), "Michelle Williams", "1979-07-23"), "Tenitra Michelle Williams (born July 23, 1979) is a singer.");
    assert_eq!(people::pick_bio(two.as_bytes(), "michelle williams", ""), "Michelle Ingrid Williams (born September 9, 1980) is an actress.");
    assert_eq!(people::pick_bio(two.as_bytes(), "Michelle Williams", "1950-01-01"), "");
    assert_eq!(people::pick_bio(b"", "x", ""), "");
    assert_eq!((people::day_of(0), people::day_of(1_798_588_800), people::day_of(951_782_400)), ("1970-01-01".into(), "2026-12-30".into(), "2000-02-29".into()));

    let mut st = AppState::new();
    st.screen = Screen::Detail;
    st.detail_meta_idx = 8;
    st.previous_screen = Screen::Search;
    st.detail_section = DetailSection::Cast;
    st.detail_cast_idx = 1;
    let (title, who) = (st.detail_meta_idx, st.cast_list()[1].name.clone());
    assert_eq!(st.handle_key(Select), app::AppAction::LoadPerson);
    assert_eq!((st.screen, st.person().unwrap().who.name.clone()), (Screen::Person, who.clone()));
    let p = st.people.last_mut().unwrap();
    p.wait = people::FACTS | people::FILMS | people::SERIES | people::BIO;
    p.today = "2026-12-30".into();
    gpu_soft::render_app(fb, &st, images);
    save_png("/work/previews/person_loading.png", fb);
    st.person_facts(Some(facts));
    st.person_series(&shows);
    assert_eq!(st.person().unwrap().born_line(), "Born: March 7, 1956 (age 70)  \u{2022}  United States");
    let film = |i: usize, name: &str, year: &str| addons::MetaPreview { id: format!("tt90000{:02}", i), type_name: "movie".into(), name: name.into(), release_info: Some(year.into()), ..Default::default() };
    let mut films: Vec<_> = (0..14).map(|i| film(i, ["Drive", "Argo", "Isle of Dogs", "Godzilla"][i % 4], &format!("{}", 2003 + i))).collect();
    films.push(film(20, &format!("Becoming {}", who), "2024"));
    films.push(film(21, "The 74th Primetime Emmy Awards", "2022"));
    st.person_films(&films);
    let years: Vec<u16> = st.person_titles().iter().map(|&i| st.metas[i].year).collect();
    assert_eq!((years.len(), years[0]), (16, 2020));
    assert!(years.windows(2).all(|w| w[0] >= w[1]) && st.person_has_tabs());
    let p = st.people.last_mut().unwrap();
    p.wait = 0;
    p.bio = "Bryan Lee Cranston (born March 7, 1956) is an American actor, director and producer. He established himself as a leading actor in both comedic and dramatic works on stage and screen. ".repeat(6);
    st.handle_key(NextPage);
    st.handle_key(NextPage);
    assert_eq!(st.person_titles().len(), 2);
    st.handle_key(PrevPage);
    st.handle_key(PrevPage);
    for _ in 0..3 {
        st.handle_key(Right);
    }
    for (name, size) in [("small", 0), ("normal", 1), ("big", app::MENU_SIZES.len() - 1)] {
        st.menu_size = size;
        gpu_soft::render_app(fb, &st, images);
        save_png(&format!("/work/previews/person_{}.png", name), fb);
    }
    st.menu_size = AppState::new().menu_size;
    st.handle_key(Up);
    assert_eq!(st.person().unwrap().focus, people::Focus::Tabs);
    st.handle_key(Up);
    assert_eq!(st.person().unwrap().focus, people::Focus::Bio);
    st.handle_key(Select);
    assert!(st.person().unwrap().open);
    gpu_soft::render_app(fb, &st, images);
    save_png("/work/previews/person_open.png", fb);
    st.handle_key(Back);
    st.handle_key(Down);
    st.handle_key(Down);
    let film = st.person_titles()[3];
    assert_eq!(st.handle_key(Select), app::AppAction::LoadDetailMeta);
    assert_eq!((st.screen, st.detail_meta_idx), (Screen::Detail, film));
    st.handle_key(Back);
    assert_eq!((st.screen, st.person().unwrap().idx), (Screen::Person, 3));
    assert_eq!(st.handle_key(Back), app::AppAction::LoadDetailMeta);
    assert_eq!((st.screen, st.detail_meta_idx, st.detail_cast_idx, st.detail_section, st.people.len()), (Screen::Detail, title, 1, DetailSection::Cast, 0));
    st.handle_key(Back);
    assert_eq!(st.screen, Screen::Search);

    // From person to title to person, many times: the way back always ends.
    let mut st = AppState::new();
    st.screen = Screen::Detail;
    st.detail_meta_idx = 8;
    st.previous_screen = Screen::Home;
    for _ in 0..12 {
        st.detail_meta_idx = title;
        st.detail_section = DetailSection::Cast;
        st.detail_cast_idx = 0;
        assert_eq!(st.handle_key(Select), app::AppAction::LoadPerson);
        st.person_films(&films);
        st.handle_key(Select);
        assert_eq!(st.screen, Screen::Detail);
    }
    let mut n = 0;
    while st.screen != Screen::Home {
        st.handle_key(Back);
        n += 1;
        assert!(n < 40);
    }
    assert_eq!(st.people.len(), 0);

    person_order(fb, images, &films);

    let list = |v: &[i64]| extras::chapter_list(v.iter().map(|&t| (t, String::new())).collect());
    assert!(list(&[0]).is_empty() && list(&[5, 5]).is_empty());
    let c = list(&[60_000, 0, 60_000, -1, 120_000]);
    assert_eq!(c.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 60_000, 120_000]);
    assert_eq!([extras::chapter_at(&c, 0), extras::chapter_at(&c, 59_999), extras::chapter_at(&c, 60_000), extras::chapter_at(&c, 999_999)], [0, 0, 1, 2]);
    // Real answers, when somebody put them there: <name>.person, .shows, .films and .bio
    for name in std::env::var("PEOPLE").unwrap_or_default().split(',').filter(|n| !n.is_empty()) {
        let read = |k: &str| std::fs::read(format!("/tmp/people/{}.{}", name, k)).unwrap_or_default();
        let v = json::parse_bytes(&read("person")).unwrap();
        let hit = v.as_array().unwrap()[0].get("person").unwrap().clone();
        let mut f = people::parse_facts(&hit).unwrap();
        let found = people::parse_shows(&read("shows"));
        let mut st = AppState::new();
        st.screen = Screen::Detail;
        st.detail_meta_idx = 8;
        st.detail_section = DetailSection::Cast;
        st.handle_key(Select);
        st.people[0].who.name = name.into();
        let (born, shows) = (f.born.clone(), found.len());
        st.person_facts(Some(f));
        st.person_series(&found);
        st.person_films(&addons::parse_catalog_response(&read("films")));
        println!("LIVE {} born {} shows {} titles {:?}", name, born, shows, st.person_titles().iter().map(|&i| format!("{} {}", st.metas[i].name, st.metas[i].year)).collect::<Vec<_>>());
        println!("LIVE bio: {}", people::pick_bio(&read("bio"), name, &born).chars().take(160).collect::<String>());
    }
    println!("PASS people and chapters");
}

fn save_png(path: &str, fb: &[u32]) {
    // NUVIO_SIZE=1 or 2: the same pictures with everything bigger, in a folder of their own.
    let bigger = path.replace("/previews/", &format!("/previews/size{}/", preview_size()));
    let path = if preview_size() > 0 { bigger.as_str() } else { path };
    let mut raw = Vec::with_capacity(H * (W * 3 + 1));
    for y in 0..H {
        raw.push(0u8); // filter: None
        let base = y * W;
        for x in 0..W {
            let p = fb[base + x];
            raw.push(((p >> 16) & 0xFF) as u8);
            raw.push(((p >> 8) & 0xFF) as u8);
            raw.push((p & 0xFF) as u8);
        }
    }
    // zlib stream with stored deflate blocks (no external dependencies).
    let mut z = Vec::with_capacity(raw.len() + 64);
    z.push(0x78);
    z.push(0x01);
    let mut off = 0usize;
    while off < raw.len() {
        let len = (raw.len() - off).min(65535);
        let last = off + len >= raw.len();
        z.push(if last { 1 } else { 0 });
        z.extend_from_slice(&(len as u16).to_le_bytes());
        z.extend_from_slice(&(!(len as u16)).to_le_bytes());
        z.extend_from_slice(&raw[off..off + len]);
        off += len;
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::with_capacity(z.len() + 128);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(W as u32).to_be_bytes());
    ihdr.extend_from_slice(&(H as u32).to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // color type: RGB
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &z);
    write_chunk(&mut out, b"IEND", &[]);
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = stdfs::create_dir_all(parent);
    }
    let mut f = File::create(path).expect("create png");
    f.write_all(&out).expect("write png");
}

fn seed_images(images: &mut ImageStore, state: &AppState) {
    let base = "/work/previews/assets";
    let mut loaded = 0u32;
    for (i, meta) in state.metas.iter().take(10).enumerate() {
        if let Ok(bytes) = stdfs::read(format!("{}/poster-{}.jpg", base, i)) {
            images.seed_from_bytes(&image::card_key(&meta.poster), &bytes);
            if images.seed_from_bytes(&meta.poster, &bytes) {
                loaded += 1;
            }
        }
        if let Ok(bytes) = stdfs::read(format!("{}/backdrop-{}.jpg", base, i)) {
            images.seed_from_bytes(&image::card_key(&meta.background), &bytes);
            if images.seed_from_bytes(&meta.background, &bytes) {
                loaded += 1;
            }
        }
        if let Ok(bytes) = stdfs::read(format!("{}/logo-{}.png", base, i)) {
            if images.seed_from_bytes(&meta.logo, &bytes) {
                loaded += 1;
            }
        }
    }
    for a in &state.addons {
        let file = if a.logo.contains("torrentio") {
            Some("addon-torrentio.png")
        } else if a.logo.contains("opensubtitles") {
            Some("addon-opensubtitles.png")
        } else {
            None
        };
        if let Some(f) = file {
            if let Ok(bytes) = stdfs::read(format!("{}/{}", base, f)) {
                if images.seed_from_bytes(&a.logo, &bytes) {
                    loaded += 1;
                }
            }
        }
    }
    println!("seeded image textures: {} (decode failures: {})", loaded, images.decode_fail);
    assert_eq!(images.decode_fail, 0, "expected zero image decode failures");
    // The sample posters are not in the repository; without them the screens show placeholders.
    if std::path::Path::new(base).exists() {
        assert!(loaded >= 30, "expected poster, backdrop, clearlogo and addon logo textures");
    }
}

fn sample_streams() -> Vec<streams::StreamEntry> {
    let sample = br#"{"streams":[
        {"name":"USENET","title":"Breaking.Bad.S01E01.2160p.UHD.BluRay.REMUX.DV.HDR.HEVC.TrueHD.7.1.Atmos 18.42 GB","url":"http://127.0.0.1:8788/play/1"},
        {"name":"USENET","title":"Breaking.Bad.S01E01.2160p.UHD.BluRay.REMUX.HDR.HEVC.DTS-HD.MA.5.1 14.07 GB","url":"http://127.0.0.1:8788/play/2"},
        {"name":"TORRENTIO","title":"Breaking.Bad.S01E01.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1 8.12 GB","url":"http://127.0.0.1:8788/play/3"},
        {"name":"USENET","title":"Breaking.Bad.S01E01.2160p.WEB-DL.DDP5.1.HDR.HEVC 5.66 GB","url":"http://127.0.0.1:8788/play/4"},
        {"name":"TORRENTIO","title":"Breaking.Bad.S01E01.1080p.WEB-DL.DDP5.1.H.264 1.20 GB","url":"http://127.0.0.1:8788/play/5"}
    ]}"#;
    streams::parse_streams(sample)
}

fn prepare_state() -> AppState {
    let mut st = AppState::new();
    st.streambuf_ok = true;
    st.usenet_health = parse_health(
        br#"{"ok":true,"configured":true,"host":"news.example.com","conns":10,"indexers":2,"version":"0.4.2"}"#,
    );
    st.usenet_probe = Some(parse_probe(
        br#"{"ok":true,"banner_code":200,"auth_code":281,"handshake_ms":392}"#,
    ));
    st.usenet_cfg.password_set = true;
    st.set_addons(vec![
        AddonRow {
            name: String::from("Cinemeta"),
            version: String::from("3.0.14"),
            host_label: String::from("v3-cinemeta.strem.io"),
            description: String::from("The official addon for movie and series catalogs"),
            enabled: true,
            catalog_count: 8,
            stream_capable: false,
            logo: String::new(),
        },
        AddonRow {
            name: String::from("Torrentio"),
            version: String::from("0.0.15"),
            host_label: String::from("torrentio.strem.fun"),
            description: String::from("Provides torrent streams from scraped torrent providers"),
            enabled: true,
            catalog_count: 0,
            stream_capable: true,
            logo: String::from("https://torrentio.strem.fun/images/logo_v1.png"),
        },
        AddonRow {
            name: String::from("OpenSubtitles v3"),
            version: String::from("1.0.0"),
            host_label: String::from("opensubtitles-v3.strem.io"),
            description: String::from("OpenSubtitles v3 Addon for Stremio"),
            enabled: true,
            catalog_count: 0,
            stream_capable: false,
            logo: String::from("https://www.strem.io/images/addons/opensubtitles-logo.png"),
        },
        AddonRow {
            name: String::from("Nuvio Usenet Bridge"),
            version: String::from("1.0.0"),
            host_label: String::from("127.0.0.1:8788"),
            description: String::from("Built-in PS5 Usenet provider (local sidecar)"),
            enabled: true,
            catalog_count: 0,
            stream_capable: true,
            logo: String::new(),
        },
        AddonRow {
            name: String::from("Local Catalog"),
            version: String::from("0.4.0"),
            host_label: String::from("127.0.0.1:8787"),
            description: String::from("Disabled sample add-on for catalog ordering"),
            enabled: false,
            catalog_count: 1,
            stream_capable: false,
            logo: String::new(),
        },
    ]);
    st.status_line = String::from("Ready · 4 add-ons enabled · Proxy + Usenet local");
    st
}

fn sample_store() -> addons::AddonStore {
    let mut store = addons::AddonStore::default();
    let cine = addons::parse_manifest(br#"{"id":"c","name":"Cinemeta","version":"3","types":["movie","series"],"resources":["catalog","meta"],"catalogs":[
        {"type":"movie","id":"top","name":"popular","extra":[{"name":"genre","options":["Action","Drama"]},{"name":"search"},{"name":"skip"}]},
        {"type":"series","id":"top","name":"Popular","extra":[{"name":"genre","options":["Crime"]},{"name":"search"},{"name":"skip"}]},
        {"type":"movie","id":"year","name":"New","extra":[{"name":"genre","isRequired":true,"options":["2026","2025"]},{"name":"skip","options":["0","20","40"]}]},
        {"type":"series","id":"last","name":"Last","extra":[{"name":"ids","isRequired":true}]}]}"#).unwrap();
    let lists = addons::parse_manifest(br#"{"id":"l","name":"Lists","version":"1","types":["movie"],"resources":["catalog","stream"],"catalogs":[
        {"type":"tv","id":"live","name":"Live"},
        {"type":"movie","id":"hidden","name":"Hidden","showInHome":false},
        {"type":"movie","id":"find","name":"Find","extra":[{"name":"search","isRequired":true}]},
        {"type":"movie","id":"mix","name":"Trending"}]}"#).unwrap();
    store.install("https://cine.test", Some(cine));
    store.install("https://lists.test/KEY", Some(lists));
    store
}

fn previews(from: usize, n: usize, kind: &str) -> Vec<addons::MetaPreview> {
    (from..from + n)
        .map(|i| addons::MetaPreview { id: format!("tt9{:05}", i), type_name: kind.to_string(), name: format!("Title {}", i), ..Default::default() })
        .collect()
}

/// Starts and ends on the list of drives.
fn test_files(st: &mut AppState) {
    use files::*;
    use std::cmp::Ordering::*;
    let names = |st: &AppState| st.files.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
    assert!(st.files.dirty && st.files.loading && st.files.path.is_empty());
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None); // still loading
    let drives = br#"{"items":[{"n":"usb0","d":true,"s":0},{"n":"usb1","d":true,"s":0}],"more":false}"#;
    st.files.result(parse_listing(drives).ok_or(""));
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Select);
    assert_eq!(st.files.path, "/mnt/usb1");
    st.files.dirty = false;
    let body = r#"{"items":[{"n":"Ep 10.mkv","d":false,"s":5000000000},{"n":"ep 2.mkv","d":false,"s":7},{"n":"Zoo","d":true,"s":0},{"n":"A \"b\" ü","d":true,"s":0}],"more":true}"#;
    st.files.result(parse_listing(body.as_bytes()).ok_or(""));
    assert_eq!(names(st), ["A \"b\" ü", "Zoo", "ep 2.mkv", "Ep 10.mkv"]);
    assert!(st.files.more && !st.files.loading && st.files.items[3].size == 5_000_000_000);
    // a film: play, leave after a while, resume, finish
    st.handle_key(NavKey::NextPage);
    assert_eq!(st.handle_key(NavKey::Right), AppAction::None);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::PlayFile(3, false));
    assert_eq!(st.handle_key(NavKey::TracksShortcut), AppAction::PlayFile(3, true));
    assert!(!st.files.record(60_000, 100_000, false)); // nothing playing
    let key = st.files.key(&st.files.items[3]);
    assert_eq!(key, "Ep 10.mkv|5000000000");
    st.files.playing = Some(key.clone());
    assert!(!st.files.record(10_000, 6_000_000, false));
    assert!(st.files.record(600_000, 6_000_000, false));
    assert_eq!(st.files.mark(&key).unwrap().pos_ms, 600_000);
    assert_eq!(parse_marks(marks_json(&st.files.marks).as_bytes()), st.files.marks);
    assert!(st.files.record(5_900_000, 6_000_000, false));
    assert_eq!(st.files.mark(&key).unwrap().pos_ms, 0);
    assert_eq!(st.files.marks.len(), 1);
    st.files.playing = None;
    // folders keep their place on the way back
    st.handle_key(NavKey::PrevPage);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Select);
    assert_eq!(st.files.path, "/mnt/usb1/Zoo");
    st.files.result(Ok(Listing { items: Vec::new(), more: false }));
    assert_eq!(st.handle_key(NavKey::TracksShortcut), AppAction::None);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Back);
    st.files.result(parse_listing(body.as_bytes()).ok_or(""));
    assert_eq!((st.files.path.as_str(), st.files.idx), ("/mnt/usb1", 1));
    st.handle_key(NavKey::Back);
    st.files.result(parse_listing(drives).ok_or(""));
    assert_eq!((st.files.path.as_str(), st.files.idx, st.sidebar_focused), ("", 1, false));
    st.files.result(Err("gone"));
    assert_eq!(st.files.error, "gone");
    st.files.dirty = false;
    assert!(parse_listing(b"<html>").is_none() && parse_marks(b"rubbish").is_empty());
    assert_eq!(title("The.Matrix_1999.mkv"), "The Matrix 1999");
    assert_eq!((title("A. B. film.mkv").as_str(), title(".x").as_str(), kind("a.m2ts").as_str()), ("A. B. film", " x", "M2TS"));
    assert_eq!((size_text(102_682_361_361).as_str(), size_text(5 << 20).as_str(), size_text(9).as_str()), ("95.6 GB", "5 MB", "1 MB"));
    assert_eq!((natural("S1E9", "s1e10"), natural("a", "A"), natural("x01", "x1"), natural("é", "z")), (Less, Greater, Less, Greater));
    println!("PASS files on a drive");
}

fn test_feeds() {
    // Which catalog goes where.
    let store = sample_store();
    let list = feed::list_catalogs(&store);
    let on = |f: fn(&feed::CatalogRef) -> bool| list.iter().filter(|c| f(c)).map(|c| format!("{}/{}", c.type_name, c.id)).collect::<Vec<_>>();
    assert_eq!(on(|c| c.on_home), ["movie/top", "series/top", "movie/mix"]);
    assert_eq!(on(|c| c.in_discover), ["movie/top", "series/top", "movie/year", "movie/hidden", "movie/mix"]);
    assert_eq!(on(|c| c.searchable), ["movie/top", "series/top", "movie/find"]);
    assert_eq!((list[0].skip_step, list[2].skip_step), (100, 20));
    assert_eq!(list[0].row_title(), "Popular - Movie");
    // The hidden flag survives a save.
    let back = addons::AddonStore::from_json(store.to_json().as_bytes());
    assert_eq!(feed::list_catalogs(&back), list);
    let old = store.to_json().replace("\"version\":2,", "\"version\":1,");
    assert!(addons::AddonStore::from_json(old.as_bytes()).addons.iter().all(|a| a.manifest.is_none()));

    // Home: rows keep add-on order and focus survives late answers.
    let mut st = AppState::new();
    let seeds = st.metas.len();
    st.set_catalogs(list.clone());
    let mix = list.iter().position(|c| c.id == "mix").unwrap();
    st.home_result(mix, &previews(0, 300, "movie"));
    assert_eq!(st.home_rows.len(), 2);
    assert_eq!(st.home_rows[1].indices.len(), feed::MAX_ROW);
    st.home_row = 1;
    st.home_col = 7;
    st.home_result(0, &previews(0, 5, "movie"));
    assert_eq!((st.home_row, st.home_col), (2, 7));
    assert_eq!(st.home_rows[1].title, "Popular - Movie");
    assert_eq!(st.metas.len(), seeds + feed::MAX_ROW); // shared titles are stored once
    st.home_result(1, &previews(0, 3, "channel"));
    assert_eq!(st.home_rows.len(), 3); // nothing playable: no row

    // The next start: the rows are there before any answer, new answers replace them, the focus stays on its title.
    let file = st.home_to_json();
    assert!(!file.contains(&list[0].base));
    let saved = feed::rows_from_json(file.as_bytes());
    let mut next = AppState::new();
    next.set_catalogs(list.clone());
    assert_eq!(next.home_saved(&saved), 2);
    assert_eq!(next.home_rows.iter().map(|r| r.title.clone()).collect::<Vec<_>>(), st.home_rows.iter().map(|r| r.title.clone()).collect::<Vec<_>>());
    let at = next.home_rows.iter().position(|r| r.indices.len() == 40).unwrap();
    next.home_row = at;
    next.home_col = 7;
    let id = next.metas[next.home_rows[at].indices[7]].id.clone();
    let mut fresh = previews(5, 30, "movie");
    fresh[2].description = Some(String::from("newer"));
    let name = fresh[2].id.clone();
    next.home_result(mix, &fresh);
    assert_eq!((next.home_row, next.home_col), (at, 2));
    assert_eq!(next.metas[next.home_rows[at].indices[2]].id, id);
    assert_eq!((name, next.metas[next.home_rows[at].indices[2]].description.as_str()), (id, "newer"));
    // The same add-ons again: nothing disappears. One goes away: only its rows do.
    next.set_catalogs(list.clone());
    assert_eq!((next.home_rows.len(), next.home_col), (st.home_rows.len(), 2));
    // Every row has its own place: a new one starts at its first title, and one seen before is where it was.
    {
        let mut s = AppState::new();
        s.set_catalogs(list.clone());
        s.home_saved(&saved);
        s.screen = Screen::Home;
        s.sidebar_focused = false;
        (s.home_row, s.home_col) = (0, 0);
        for k in [NavKey::Right, NavKey::Right, NavKey::Down] {
            s.handle_key(k);
        }
        assert_eq!((s.home_row, s.home_col, s.home_col_of(0)), (1, 0, 2));
        for k in [NavKey::Right, NavKey::Up] {
            s.handle_key(k);
        }
        assert_eq!((s.home_row, s.home_col, s.home_col_of(1)), (0, 2, 1));
        s.handle_key(NavKey::NextPage);
        assert_eq!((s.home_row, s.home_col), (1, 1));
    }
    next.set_catalogs(list[..1].to_vec());
    assert!(next.home_slots.len() == 1 && next.home_rows.iter().filter(|r| r.key.starts_with("addon")).count() == 1);
    assert!(feed::rows_from_json(b"{\"rows\":[{\"row\":3},7").is_empty());
    println!("PASS home from the last time");

    // Discover: first page, short pages, then the end.
    st.focus_screen(Screen::Discover);
    assert!(st.discover_dirty);
    assert_eq!(st.discover_options(0), ["Movies", "Series"]);
    assert_eq!(st.discover_options(2), ["Default", "Action", "Drama"]);
    let (_, genre, skip) = st.discover_request().unwrap();
    assert_eq!((genre, skip), (None, None));
    st.discover_dirty = false;
    st.discover_result(Some(&previews(1000, 50, "movie")));
    assert!(st.discover_has_more);
    assert_eq!(st.discover_request().unwrap().2, Some(50));
    st.discover_idx = 49;
    assert_eq!(st.handle_key(NavKey::Right), AppAction::LoadMoreDiscover);
    st.discover_loading = true;
    assert_eq!(st.handle_key(NavKey::Right), AppAction::None);
    st.discover_result(Some(&previews(1000, 50, "movie")));
    assert!(!st.discover_has_more && st.discover_items.len() == 50);
    // Right stops at the edge, and Down reaches a last line that is shorter.
    let cols = st.discover_columns();
    st.discover_idx = cols - 1;
    st.handle_key(NavKey::Right);
    assert_eq!(st.discover_idx, cols - 1);
    st.discover_idx = 49 / cols * cols - 1;
    st.handle_key(NavKey::Down);
    assert_eq!(st.discover_idx, 49);
    // Pick the third catalog: its genre is required, so the first one is used.
    st.discover_idx = 0;
    for k in [NavKey::Up, NavKey::Right, NavKey::Select, NavKey::Down, NavKey::Select] { st.handle_key(k); }
    assert!(st.discover_dirty && !st.discover_open);
    assert_eq!(st.discover_options(2), ["2026", "2025"]);
    assert_eq!(st.discover_request().unwrap().1.as_deref(), Some("2026"));

    // Search: too short, then rows in add-on order with focus on the first card.
    st.focus_screen(Screen::Search);
    st.search_query = String::from("d");
    st.search_kb_idx = app::SEARCH_KB.len() - 1;
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None);
    assert!(!st.search_full);
    st.search_query = String::from("dune ");
    assert_eq!(st.handle_key(NavKey::Select), AppAction::SearchAddons(String::from("dune")));
    assert!(st.search_full && st.search_pending == 3);
    let find = list.iter().position(|c| c.id == "find").unwrap();
    st.search_result(find, Some(&previews(5000, 4, "movie")));
    assert_eq!(st.search_row, find);
    st.search_result(0, Some(&previews(6000, 4, "movie")));
    assert_eq!(st.search_row, 0);
    st.search_result(1, None);
    assert_eq!((st.search_pending, st.visible_search_rows()), (0, vec![0, find]));
    for k in [NavKey::Down, NavKey::Right, NavKey::Right] { st.handle_key(k); }
    assert_eq!((st.search_row, st.search_rows[find].col), (find, 2));
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadDetailMeta);
    assert_eq!(st.current_detail_meta().unwrap().id, "tt905002");
    st.handle_key(NavKey::Back);
    assert!(st.screen == Screen::Search && st.search_full); // back on the same card
    st.handle_key(NavKey::Back);
    assert_eq!(st.search_rows[find].col, 0);
    st.handle_key(NavKey::Back);
    assert!(!st.search_full);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None); // same text: shown again at once
    assert!(st.search_full);
    st.search_full = false;
    // Recent searches.
    assert_eq!(st.recent_searches, ["dune"]);
    st.search_query.clear();
    st.search_kb_idx = 9;
    st.handle_key(NavKey::Right);
    assert_eq!(st.recent_focus, Some(1));
    st.handle_key(NavKey::TracksShortcut);
    assert!(st.recent_searches.is_empty() && st.recent_focus.is_none());
}

fn test_account() {
    let s = account::parse_login_session(br#"[{"device_code":"dc","user_code":"ABC123","verification_uri":"https://nuvio.tv/link","verification_uri_complete":"https://nuvio.tv/link?code=ABC123","expires_at":"2026-12-23T20:06:09.034268+00:00","poll_interval_seconds":3}]"#, "n").unwrap();
    assert_eq!((s.user_code.as_str(), s.interval_sec, s.expires_at), ("ABC123", 3, 1_798_056_369));
    assert_eq!(account::parse_time("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(account::parse_time("2024-02-29T12:00:00Z"), Some(1_709_208_000));
    assert!(account::parse_time("soon").is_none());
    let a = account::parse_tokens(br#"{"access_token":"a","refresh_token":"r","user":{"id":"u","email":"me@x.test"}}"#).unwrap();
    assert!(a.signed_in() && a.email == "me@x.test");
    assert_eq!(account::Account::from_json(a.to_json().as_bytes()), a);
    assert!(!account::Account::from_json(b"").signed_in());
    assert!(account::refresh_rejected(400, br#"{"error_code":"refresh_token_not_found","msg":"Invalid Refresh Token"}"#));
    assert!(!account::refresh_rejected(403, b"<html>blocked</html>") && !account::refresh_rejected(500, br#"{"msg":"session"}"#));
    assert_eq!(account::parse_owner(b"\"abc-1\"").as_deref(), Some("abc-1"));
    assert!(account::parse_owner(b"null").is_none());
    let p = account::parse_profiles(br##"[{"profile_index":2,"name":"","uses_primary_addons":true},{"profile_index":1,"name":"Sam","avatar_color_hex":"#FF0000"}]"##);
    assert_eq!((p[0].name.as_str(), p[0].color, p[1].name.as_str(), p[1].uses_primary_addons), ("Sam", 0xFFFF_0000, "Profile 2", true));
    assert!(account::parse_addons(br#"{"message":"no"}"#).is_none());
    let remote = account::parse_addons(br#"[{"url":"https://b.test/K2/manifest.json","sort_order":1,"enabled":false},{"url":"https://cine.test/manifest.json","sort_order":0,"name":"Mine"}]"#).unwrap();
    assert_eq!(remote[0].name, "Mine");

    // Merge: account order first, own add-ons kept, cached manifest reused.
    let mut store = sample_store();
    assert!(!store.apply_remote(&[]));
    assert!(store.apply_remote(&remote));
    let shown: Vec<(&str, bool, bool)> = store.addons.iter().map(|a| (a.url.as_str(), a.enabled, a.synced)).collect();
    assert_eq!(shown, [("https://cine.test", true, true), ("https://b.test/K2", false, true), ("https://lists.test/KEY", true, false)]);
    assert!(store.addons[0].manifest.is_some() && store.addons[0].shown_name() == "Mine");
    // A choice made here holds, also after a restart.
    store.addons[0].enabled = false;
    let mut store = addons::AddonStore::from_json(store.to_json().as_bytes());
    assert!(!store.apply_remote(&remote));
    assert!(!store.addons[0].enabled);
    // Gone from the account: gone here.
    assert!(store.apply_remote(&remote[..1]));
    assert_eq!(store.addons.len(), 2);
    store.remove_synced();
    assert_eq!(store.addons.len(), 1);

    // Screen flow.
    let mut st = AppState::new();
    st.screen = Screen::Settings;
    assert_eq!(st.handle_key(NavKey::Select), AppAction::AccountStart);
    assert_eq!(st.screen, Screen::Account);
    st.account_signed_in = true;
    st.account_profiles = p;
    st.account_profiles[0].locked = true;
    st.open_profile_picker();
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None);
    assert!(st.pin_open);
    for _ in 0..3 {
        assert_eq!(st.handle_key(NavKey::Select), AppAction::None);
    }
    assert_eq!(st.handle_key(NavKey::Select), AppAction::AccountPin); // 1111
    st.pin.clear();
    st.handle_key(NavKey::Back);
    assert!(!st.pin_open && st.account_picking);
    st.handle_key(NavKey::Right);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::AccountPickProfile(1));
    st.profile_gate = true;
    st.handle_key(NavKey::Back);
    assert!(st.account_picking); // nothing behind it at launch
    st.go_home();
    assert!(st.screen == Screen::Home && !st.profile_gate);
    st.focus_screen(Screen::Account);
    st.account_focus = 2;
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None); // asks first
    assert_eq!(st.handle_key(NavKey::Select), AppAction::AccountSignOut);
    st.handle_key(NavKey::Back);
    assert_eq!(st.screen, Screen::Settings);

    // Workers: results come back in order, whatever finishes first.
    assert!(bg::start() > 0);
    let jobs: Vec<bg::Work> = (0..12usize)
        .map(|i| {
            Box::new(move || {
                std::thread::sleep(std::time::Duration::from_millis(5 * (12 - i as u64)));
                bg::Got::Streams(vec![addons::StreamItem { name: Some(i.to_string()), ..Default::default() }])
            }) as bg::Work
        })
        .collect();
    for (i, g) in bg::run_all(1, jobs, 5000).into_iter().enumerate() {
        assert!(matches!(g, bg::Got::Streams(l) if l[0].name == Some(i.to_string())));
    }
}

fn test_first_launch_and_progress() {
    use app::{AccountButton, AppAction, AppState, NavKey, Screen};
    let mut st = AppState::new();
    st.onboarding = true;
    st.focus_screen(Screen::Account);
    assert_eq!(st.account_buttons(), vec![AccountButton::Refresh, AccountButton::Continue]);
    st.handle_key(NavKey::Back);
    assert!(st.onboarding);
    st.handle_key(NavKey::Right);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None);
    assert!(!st.onboarding && st.seen_sign_in && st.settings_dirty && st.screen == Screen::Home);
    let mut again = AppState::new();
    again.apply_settings_json(st.settings_to_json().as_bytes());
    assert!(again.seen_sign_in);

    assert_eq!(account::parse_pin_result(br#"[{"unlocked":true}]"#), account::PinResult::Open);
    assert_eq!(account::parse_pin_result(br#"[{"unlocked":false,"retry_after_seconds":30}]"#), account::PinResult::Wait(30));
    assert_eq!(account::parse_pin_result(b"nope"), account::PinResult::Wrong);

    // Real Continue Watching.
    let mut st = AppState::new();
    st.home_rows.clear();
    st.rebuild_home();
    assert!(st.home_rows.is_empty());
    let movie = 0;
    st.select_detail(movie);
    assert!(!st.record_progress(5_000, 6_000_000, false)); // too short to matter
    assert!(st.record_progress(600_000, 6_000_000, false));
    assert_eq!((st.home_rows[0].key.as_str(), st.resume_ms()), ("continue-watching", 600_000));
    let series = st.metas.iter().position(|m| m.media_type == models::MediaType::Series && m.episodes.len() > 2).unwrap();
    st.select_detail(series);
    st.record_progress(3_000_000, 3_000_000, true); // finished: next episode is up
    let e = st.progress.entries[0].clone();
    assert!(e.series && e.pos_ms == 0 && e.dur_ms == 0 && e.episode == 2);
    st.select_detail(series);
    assert_eq!(st.current_episode().unwrap().episode, 2);
    assert_eq!(st.home_rows[0].indices.len(), 2);
    assert_eq!(progress::parse(progress::to_json(&st.progress.entries).as_bytes()), st.progress.entries);
    st.select_detail(movie);
    st.record_progress(5_900_000, 6_000_000, false); // the credits count as finished
    assert_eq!(st.home_rows[0].indices.len(), 1);
    // The next episode is not out yet: the card says when, and nothing plays by itself.
    {
        let mut st = AppState::new();
        st.now = 1_798_000_000; // 2026-12-23
        let show = st.metas.iter().position(|m| m.media_type == models::MediaType::Series && m.episodes.len() > 2).unwrap();
        for (i, e) in st.metas[show].episodes.iter_mut().enumerate() {
            e.released = if i == 0 { "2026-12-20T00:00:00Z".into() } else { "2026-12-27T00:00:00Z".into() };
        }
        st.select_detail(show);
        assert!(!st.advance_episode() && st.current_episode().unwrap().episode == 1);
        st.record_progress(3_000_000, 3_000_000, true);
        let e = st.progress.entries[0].clone();
        assert_eq!((e.episode, e.badge(st.now * 1000).as_str(), e.can_mark(st.now * 1000)), (2, "Airs in 4 Days", false));
        assert_eq!(e.badge(1_798_400_000_000), "New Episode");
        st.now = 1_798_400_000; // 2026-12-27
        st.select_detail(show);
        (st.detail_season, st.detail_episode_idx) = (st.metas[show].seasons()[0], 0);
        assert!(st.advance_episode());
        // A new season far away: the show is watched for now.
        let first = st.metas[show].episodes[0].clone();
        let far = models::Episode { season: first.season + 1, released: "2027-06-01".into(), ..first.clone() };
        st.metas[show].episodes = vec![first, far];
        (st.detail_season, st.detail_episode_idx) = (st.metas[show].seasons()[0], 0);
        assert!(!st.advance_episode());
        st.record_progress(3_000_000, 3_000_000, true);
        assert!(st.progress.entries.is_empty());
    }
    // An add-on with its own IDs that also names IMDb's.
    {
        let mut st = AppState::new();
        st.now = 1_798_000_000;
        let movie = st.metas.iter().position(|m| m.media_type == models::MediaType::Movie).unwrap();
        (st.metas[movie].id, st.metas[movie].imdb) = ("kitsu:12".into(), "tt0000012".into());
        st.select_detail(movie);
        assert_eq!((st.title_ref().imdb(), st.title_ref().video.as_str()), (Some("tt0000012"), "tt0000012"));
        assert!(!st.in_library() && st.resume_ms() == 0);
        assert!(st.record_progress(600_000, 6_000_000, false));
        assert_eq!((st.progress.entries[0].id.as_str(), st.resume_ms()), ("kitsu:12", 600_000));
        // Stored by an older version: found, carried on, not doubled.
        st.progress.entries[0].id = "tt0000012".into();
        assert_eq!(st.resume_ms(), 600_000);
        assert!(st.record_progress(900_000, 6_000_000, false));
        assert_eq!((st.progress.entries.len(), st.progress.entries[0].id.as_str(), st.resume_ms()), (1, "tt0000012", 900_000));
        st.library.add(share::SavedItem { id: "tt0000012".into(), kind: "movie".into(), ..Default::default() });
        assert!(st.in_library());
    }
    // Options on a Continue Watching card.
    use app::CwOption::*;
    st.now = 1_800_000_000;
    st.select_detail(movie);
    st.record_progress(600_000, 6_000_000, false);
    st.go_home();
    (st.home_row, st.home_col) = (0, 0);
    let id = st.focused_watching().unwrap().id.clone();
    // Pressing the card goes on with the source used last, or shows the list.
    {
        let mut c = AppState::new();
        c.now = st.now;
        c.select_detail(movie);
        c.record_progress(600_000, 6_000_000, false);
        for known in [false, true] {
            if known {
                c.choices.set(choices::Choice { id: id.clone(), ..Default::default() });
            }
            c.go_home();
            (c.home_row, c.home_col) = (0, 0);
            assert_eq!(c.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
            assert!(c.from_card && c.resume_ms() == 600_000 && c.screen == app::Screen::Streams);
            assert_eq!(c.auto_source, known);
            assert_eq!(c.handle_key(NavKey::Back), AppAction::None);
            assert!(c.screen == app::Screen::Home && !c.from_card && !c.auto_source);
            assert!(c.focused_watching().is_some());
        }
        // Ask for a source on the card even when Play on the title page reuses it.
        c.settings_cw_start_last = false;
        c.settings_start_last = true;
        assert_eq!(c.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
        assert!(c.screen == Screen::Streams && !c.auto_source && c.resume_ms() == 600_000);
        assert_eq!(c.handle_key(NavKey::Back), AppAction::None);
        assert!(c.screen == Screen::Home && c.focused_watching().is_some());
        // A show goes back to its page.
        let show = c.metas.iter().position(|m| m.media_type == models::MediaType::Series).unwrap();
        c.select_detail(show);
        c.choices.set(choices::Choice { id: c.metas[show].id.clone(), ..Default::default() });
        c.record_progress(600_000, 6_000_000, false);
        c.go_home();
        (c.home_row, c.home_col) = (0, 0);
        assert_eq!(c.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
        assert!(!c.auto_source && c.resume_ms() == 600_000);
        assert_eq!(c.handle_key(NavKey::Back), AppAction::LoadDetailMeta);
        assert!(c.screen == app::Screen::Detail);
        assert_eq!(c.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
        assert!(c.auto_source);
        c.select_detail(movie);
        assert!(!c.from_card);
        // Not out yet: only the page.
        c.progress.entries.clear();
        c.progress.entries.push(progress::Entry { id: id.clone(), name: "x".into(), series: true, season: 1, episode: 2, seed: (1, 1), released: "2099-01-01".into(), ..Default::default() });
        c.rebuild_home();
        c.go_home();
        (c.home_row, c.home_col) = (0, 0);
        assert!(c.focused_watching().is_some());
        assert_eq!(c.handle_key(NavKey::Select), AppAction::LoadDetailMeta);
        assert!(!c.from_card);
    }
    st.settings_cw_start_last = false;
    st.choices.set(choices::Choice { id: id.clone(), ..Default::default() });
    st.toggle_cw_menu();
    assert_eq!(st.cw_options(), vec![Details, StartOver, MarkWatched, Remove]);
    st.handle_key(NavKey::Down);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
    assert!(st.start_over && st.resume_ms() == 0 && !st.auto_source && st.cw_menu.is_none());
    st.handle_key(NavKey::Back);
    assert_eq!(st.resume_ms(), 600_000);
    st.go_home();
    (st.home_row, st.home_col) = (0, 0);
    st.toggle_cw_menu();
    for k in [NavKey::Down, NavKey::Down, NavKey::Select] {
        st.handle_key(k);
    }
    assert!(st.watch_entry(&id).is_none() && st.progress_dirty);
    // An old position in the account must not bring it back, a newer one must.
    let row = |at: i64| account::WatchData { progress: vec![account::WatchRow { id: id.clone(), pos_ms: 600_000, dur_ms: 6_000_000, at, ..Default::default() }], ..Default::default() };
    st.progress.merge(&row(1_700_000_000_000), 1_800_000_000_000);
    assert!(st.progress.find(&id).is_none());
    st.progress.merge(&row(1_800_000_100_000), 1_800_000_200_000);
    assert!(st.progress.find(&id).is_some());
    // An episode: the next one takes its place; after the last one the show leaves.
    let show = st.progress.entries.iter().find(|e| e.series).unwrap().clone();
    let video = |e: u16| addons::MetaVideo { season: Some(1), episode: Some(e), name: Some(format!("Ep {}", e)), released: Some("2020-01-01".into()), ..Default::default() };
    let meta = addons::MetaDetail { name: "Show".into(), videos: vec![video(1), video(2), video(3)], ..Default::default() };
    st.progress.mark_watched(&show.id, 1_800_000_300_000);
    assert_eq!(st.progress.unresolved().len(), 1 + st.progress.entries.iter().filter(|e| e.name.is_empty()).count());
    st.progress.resolve(&show.id, &meta, 1_800_000_300_000);
    assert_eq!(st.progress.find(&show.id).map(|e| (e.episode, e.pending)), Some((3, false)));
    st.progress.mark_watched(&show.id, 1_800_000_400_000);
    st.progress.resolve(&show.id, &meta, 1_800_000_400_000);
    assert!(st.progress.find(&show.id).is_none());
    println!("PASS first launch + progress");
}

fn test_images() {
    // A visible picture must survive newer ones coming in.
    let tex = |n: u32| image::Texture::new(n, n, vec![0; (n * n) as usize]);
    let mut st = image::ImageStore::with_limits(3, 1 << 20);
    for u in ["a", "b", "c"] {
        st.insert(u, tex(4));
    }
    assert!(st.get("a").is_some());
    st.insert("d", tex(4));
    assert!(st.is_cached("a") && !st.is_cached("b"));
    assert_eq!(image::card_key(""), "");
    let webp: &[u8] = include_bytes!("../sample.webp");
    assert!(st.seed_from_bytes("webp", webp));
    let t = st.get("webp").unwrap();
    assert!(t.w > 8 && t.pixels.iter().any(|p| p >> 24 == 255));
    println!("PASS images (LRU, WebP {}x{})", t.w, t.h);
    test_image_retry(webp);
}

/// A download that failed is tried again later, a file that cannot be read is not.
fn test_image_retry(webp: &'static [u8]) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:8787").unwrap();
    let (tx, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut n = 0;
        // Exactly what is asked for below, then the port is free again.
        for c in l.incoming().take(5) {
            let mut c = c.unwrap();
            let mut b = [0u8; 4096];
            let got = c.read(&mut b).unwrap();
            let bad = String::from_utf8_lossy(&b[..got]).contains("bad");
            let gone = String::from_utf8_lossy(&b[..got]).contains("gone");
            n += (!bad && !gone) as u32;
            let (code, body): (u32, &[u8]) = if gone { (404, b"{}") } else if bad { (200, b"not a picture at all") } else if n < 3 { (502, b"{}") } else { (200, webp) };
            let _ = c.write_all(format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\n\r\n", code, body.len()).as_bytes());
            let _ = c.write_all(body);
            drop(c);
            tx.send(bad).unwrap();
        }
    });
    let (good, bad) = ("https://x.test/good.webp", "https://x.test/bad.webp");
    let mut st = image::ImageStore::new();
    let settle = |st: &mut image::ImageStore| {
        for _ in 0..500 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            st.pump();
            if st.pending_len() == 0 {
                return;
            }
        }
        panic!("no answer");
    };
    st.ensure(good);
    st.ensure(bad);
    settle(&mut st);
    assert!(st.has_failed(good) && st.has_failed(bad));
    assert_eq!(asked.try_iter().count(), 2);
    let t = image::ImageStore::now_ms();
    st.retry_failed(t + 2_000);
    assert_eq!(st.pending_len(), 0); // too early
    st.retry_failed(t + 31_000);
    assert!(st.has_failed(good)); // the backup picture stays while it tries
    settle(&mut st);
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), [false]);
    st.retry_failed(t + 31_000 + 600_000);
    assert_eq!(st.pending_len(), 0); // not drawn any more: left alone
    st.ensure(good);
    st.retry_failed(t + 15_000);
    assert_eq!(st.pending_len(), 0); // waits longer the second time
    st.retry_failed(t + 45_000);
    settle(&mut st);
    assert!(st.is_cached(good) && !st.has_failed(good));
    st.ensure(bad);
    st.retry_failed(i64::MAX);
    assert_eq!(st.pending_len(), 0); // cannot be read: never again
    let gone = "https://x.test/gone.jpg";
    st.ensure(gone);
    settle(&mut st);
    assert!(st.has_failed(gone));
    assert_eq!(st.fail_log.last().map(|f| f.1), Some(-14));
    st.ensure(gone);
    st.retry_failed(i64::MAX);
    assert_eq!(st.pending_len(), 0); // the site does not have it: never again
    println!("PASS images (retry after a failed download)");
}

/// Random buttons on every kind of start state must never crash the app.
fn test_random_buttons() {
    use app::{AppAction, AppState, NavKey};
    let keys = [NavKey::Up, NavKey::Down, NavKey::Left, NavKey::Right, NavKey::Select, NavKey::Back];
    let mut fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
    let mut images = image::ImageStore::new();
    let mut seed = 0x1234_5678u32;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for round in 0..40 {
        let mut st = AppState::new();
        if round % 2 == 0 {
            st.home_rows.clear();
        }
        if round % 4 == 0 {
            st.metas.clear();
        }
        st.home_loading = round % 3 == 0;
        st.onboarding = round % 5 == 0;
        if round % 5 < 2 {
            st.focus_screen(app::Screen::Account);
        }
        if round % 5 == 1 {
            st.account_signed_in = true;
            st.account_profiles = (0..round as u32 % 8).map(|i| account::Profile { index: i + 1, name: format!("P{}", i), locked: i % 2 == 0, ..Default::default() }).collect();
            st.open_profile_picker();
            st.profile_gate = round % 2 == 1;
        }
        for step in 0..1500 {
            if rnd(40) == 0 {
                st.toggle_cw_menu();
            }
            let a = st.handle_key(keys[rnd(keys.len())]);
            if let AppAction::AccountPin = a {
                st.pin.clear();
            }
            if rnd(200) == 0 {
                st.record_progress(700_000, 3_000_000, rnd(2) == 0);
            }
            if step % 150 == 0 {
                st.anim = rnd(100_000) as u32;
                gfx::render_app(&mut fb, &st, &mut images);
            }
        }
    }
    for ms in 0..2000 {
        gfx::draw_spinner(&mut fb, 960, 540, 64, ms, 0xFFFF_FFFF);
    }
    println!("PASS random buttons");

    // Menu sounds: a direction makes a sound when, and only when, the picture changes.
    let (mut heard, mut quiet, mut wrong) = (0, 0, 0);
    let screens = [Screen::Home, Screen::Discover, Screen::Search, Screen::Detail, Screen::Streams, Screen::Addons, Screen::UsenetSetup, Screen::Settings, Screen::Library, Screen::Files];
    let mut old = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
    for scr in screens {
        let mut st = AppState::new();
        st.focus_screen(scr);
        st.screen = scr;
        st.sidebar_focused = false;
        gfx::render_app(&mut old, &st, &mut images);
        for step in 0..60 {
            let k = [NavKey::Right, NavKey::Down, NavKey::Up, NavKey::Left, NavKey::NextPage, NavKey::Down, NavKey::PrevPage][rnd(7)];
            let before = st.focus_mark();
            let action = st.handle_key(k);
            let sound = action != AppAction::None || st.focus_mark() != before;
            st.settings_dirty = false;
            st.toast.clear();
            gfx::render_app(&mut fb, &st, &mut images);
            let seen = fb != old;
            if seen && !sound {
                wrong += 1;
                println!("NO SOUND {:?} step {} {:?}", scr, step, k);
            }
            if sound { heard += 1 } else { quiet += 1 }
            old.copy_from_slice(&fb);
        }
    }
    println!("menu sounds: {} heard, {} quiet", heard, quiet);
    assert_eq!(wrong, 0, "something moved without a sound");
    assert!(heard > 100 && quiet > 20);
    println!("PASS menu sounds follow the focus");
}

fn test_account_watch() {
    use account::{parse_watch, WatchData};
    let now = 1_800_000_000_000i64; // 2027-01-15
    let day = 86_400_000i64;
    let progress = parse_watch(format!(r#"[
        {{"content_id":"tt1","content_type":"movie","season":null,"episode":null,"position":600000,"duration":6000000,"last_watched":{}}},
        {{"content_id":"tt2","content_type":"series","season":1,"episode":3,"position":100000,"duration":3000000,"last_watched":{}}},
        {{"content_id":"tt2","content_type":"series","season":1,"episode":2,"position":90000,"duration":3000000,"last_watched":{}}},
        {{"content_id":"tt3","content_type":"movie","position":5900000,"duration":6000000,"last_watched":{}}}]"#,
        now - 5 * day, now - 2 * day, now - 3 * day, now - day).as_bytes(), "last_watched").unwrap();
    let watched = parse_watch(format!(r#"[
        {{"content_id":"tt4","content_type":"series","season":1,"episode":1,"watched_at":{}}},
        {{"content_id":"tt4","content_type":"series","season":1,"episode":2,"watched_at":{}}},
        {{"content_id":"tt5","content_type":"series","season":2,"episode":1,"watched_at":{}}},
        {{"content_id":"tt2","content_type":"series","season":1,"episode":1,"watched_at":{}}}]"#,
        now - 9 * day, now - 8 * day, now - 20 * day, now - 9 * day).as_bytes(), "watched_at").unwrap();
    assert!(parse_watch(br#"{"message":"no"}"#, "x").is_none());
    let w = WatchData { progress, watched };
    let mut p = progress::Progress::default();
    p.entries.push(progress::Entry { id: "local".into(), name: "Local".into(), pos_ms: 60_000, dur_ms: 600_000, ..Default::default() });
    p.merge(&w, now);
    let ids = |p: &progress::Progress| p.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&p), ["local", "tt2", "tt1", "tt4", "tt5"]); // newest first, finished movie gone
    assert_eq!((p.entries[1].episode, p.unresolved().len()), (3, 4));
    let detail = |eps: &[(u16, u16, &str)]| addons::MetaDetail {
        name: "Show".into(),
        videos: eps.iter().map(|&(s, e, r)| addons::MetaVideo { season: Some(s), episode: Some(e), name: Some(format!("Ep {}", e)), released: Some(r.into()), ..Default::default() }).collect(),
        ..Default::default()
    };
    p.resolve("tt4", &detail(&[(1, 1, "2020-01-01"), (1, 2, "2020-01-08"), (1, 3, "2027-01-14T00:00:00Z")]), now);
    let e = p.find("tt4").unwrap();
    assert_eq!((e.episode, e.ep_title.as_str(), e.badge(now).as_str(), e.visible()), (3, "Ep 3", "New Episode", true));
    assert_eq!(p.entries[1].id, "tt4"); // a new episode moves the show up
    // A season that is far away does not count, so tt5 is all watched.
    p.resolve("tt5", &detail(&[(2, 1, "2026-01-01"), (3, 1, "2028-01-01")]), now);
    assert!(p.find("tt5").is_none());
    p.resolve("tt2", &detail(&[(1, 3, "2020-01-01")]), now);
    assert_eq!(p.resume_ms("tt2", 1, 3), 100_000);
    // Same answer again: nothing to look up twice. Gone from the account: gone here.
    p.merge(&w, now);
    assert!(p.find("tt4").unwrap().visible() && p.find("tt2").unwrap().name == "Show");
    p.merge(&WatchData::default(), now);
    assert_eq!(ids(&p), ["local"]);
    // Finished here: an older position from the TV must not bring it back.
    p.record(progress::Entry { id: "tt1".into(), pos_ms: 1, dur_ms: 1, updated: now, ..Default::default() }, true, None);
    p.merge(&w, now);
    assert!(p.find("tt1").is_none());
    println!("PASS account watch progress");
}

fn test_live_sources() {
    use app::{AppState, ChipStatus, NavKey};
    let mk = |url: &str, title: &str, mb: u64| streams::StreamEntry { name: String::new(), title: title.into(), about: String::new(), url: url.into(), badge: String::new(), size_label: String::new(), size_mb: mb, quality_score: 0, torrent: None, ready: 0 };
    let mut st = AppState::new();
    st.settings_prefer_dv = false;
    st.screen = app::Screen::Streams;
    st.begin_sources(["USENET", "A", "B", "C"].iter().map(|s| s.to_string()).collect());
    assert!(st.sources_loading() && st.tab_loading() && st.filtered_stream_indices().is_empty());
    st.source_result(1, Some(vec![mk("http://a/1", "One", 100), mk("http://a/2", "Two", 50)]));
    assert_eq!(st.filtered_stream_indices().len(), 2);
    st.handle_key(NavKey::Down);
    st.source_result(0, Some(vec![mk("http://u/1", "One", 100), mk("http://u/9", "Nine", 900)]));
    // Focus stays on "Two"; the same release is listed once in All, but in both tabs.
    let list = st.filtered_stream_indices();
    assert_eq!((list.len(), st.streams[list[st.stream_idx]].title.as_str()), (3, "Two"));
    st.handle_key(NavKey::Right);
    assert_eq!(st.filtered_stream_indices().len(), 2);
    st.source_result(2, None);
    st.source_result(3, Some(vec![mk("http://c/1", "Three", 10)]));
    assert!(!st.sources_loading() && st.source_chips[2].status == ChipStatus::Failed);
    for _ in 0..9 {
        st.handle_key(NavKey::Right);
    }
    assert!(st.drop_failed_chips());
    assert_eq!((st.source_chips.len(), st.stream_filter_idx), (3, 3)); // still on C
    // The source used last comes first, whichever add-on answers when.
    use choices::{Choice, Pick, TrackKeep};
    let id = st.current_detail_meta().unwrap().id.clone();
    let mut nine = mk("", "Two", 50);
    nine.name = "A".into();
    let keep = TrackKeep { audio: Some(Pick { lang: "eng".into(), title: "Main \"7.1\"".into(), index: 2 }), sub: Some(None), sub_ms: -300, sub_auto: true };
    assert!(st.choices.set(Choice { keep: keep.clone(), ..Choice::new(&id, &nine) }));
    st.begin_sources(["USENET", "A"].iter().map(|s| s.to_string()).collect());
    st.source_result(0, Some(vec![mk("http://u/1", "One", 100), mk("http://u/9", "Nine", 900)]));
    st.source_result(1, Some(vec![mk("http://a/1", "One", 100), mk("http://a/2", "Two", 50)]));
    let first = st.filtered_stream_indices()[0];
    assert!(st.streams[first].title == "Two" && st.is_last_used(&st.streams[first]) && st.stream_idx == 0);
    st.sort_by(st.sort_order.toggle());
    assert_eq!(st.streams[st.filtered_stream_indices()[0]].title, "Two");
    // The next episode of the same release counts as alike, not as the same.
    let mut e1 = mk("", "Show.S01E01.1080p.WEB-GRP", 700);
    let mut e2 = mk("", "Show.S01E02.1080p.WEB-GRP", 750);
    (e1.name, e2.name) = ("A".into(), "A".into());
    let c = Choice::new("x", &e1);
    assert!(c.is(&e1) && !c.is(&e2) && c.like(&e2) && !c.like(&nine));
    let mut both = st.choices.list.clone();
    both.push(Choice { keep: TrackKeep { audio: None, sub: Some(Some(Pick::default())), sub_ms: 1200, sub_auto: false }, ..c });
    assert_eq!(choices::parse(choices::to_json(&both).as_bytes()), both);
    assert!(!choices::to_json(&both).contains("http") && !st.choices.set(both[0].clone()));
    println!("PASS live sources");

    // Copies of whole discs go last. The next source is one that can play and was not tried.
    for (t, mb, want) in [
        ("Predestination.2014.Blu-ray.CEE.1080p.AVC.DTS-HD.MA.5.1-NoGroup 45.30 GB", 46387, true),
        ("Film.2014.1080p.BluRay.AVC.DTS-HD.MA.5.1-RARBG", 43000, true), ("Film [FullBluRay 1080p][Castellano AC3 5.1]", 43000, true),
        ("Film.2020.COMPLETE.UHD.BLURAY-GRP", 70000, true), ("Film 2160p UHD BluRay HEVC TrueHD 7.1 Atmos-GRP", 80000, true), ("Film.iso", 0, true),
        ("Film.2014.1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-RARBG.mkv", 43000, false), ("Film (2014) BDRemux 1080p", 43000, false),
        ("Film.2014.1080p.BluRay.x265-RARBG.mp4", 2600, false), ("Film.2014.1080p.BluRay.AVC.AAC-GRP", 4000, false),
        ("Film 2160p BluRay HEVC DV TrueHD-GRP film.mkv", 60000, false), ("Isolation.2005.1080p.BluRay.x264", 9000, false), ("The.Isochron.2019.1080p.WEB-DL", 9000, false),
    ] {
        assert_eq!(streams::says_disc(t, mb), want, "{}", t);
    }
    assert!(streams::says_disc("Predestination [2014 Blu-ray disc (custom) 1080p] [USA Transfer] MVO + V", 37345));
    assert!(!streams::says_disc("Film.2014.Blu-ray.Disc.Remux.1080p.mkv", 37345));
    let mut st = AppState::new();
    st.settings_prefer_dv = false;
    st.screen = app::Screen::Streams;
    st.begin_sources(vec!["A".into()]);
    let mut wait = mk("http://a/w", "Wait", 500);
    wait.ready = -1;
    st.source_result(0, Some(vec![mk("http://a/d", "Film.1080p.BluRay.AVC.DTS-HD-X", 45000), mk("http://a/1", "One", 900), wait, mk("http://a/2", "Two", 800)]));
    let names = |st: &AppState| st.filtered_stream_indices().iter().map(|&i| st.streams[i].url.clone()).collect::<Vec<_>>();
    assert_eq!(names(&st), ["http://a/1", "http://a/2", "http://a/w", "http://a/d"]);
    st.stream_idx = 3; // the disc, picked by hand: from there back to the top
    let mut tried = vec!["http://a/d".to_string()];
    for want in ["http://a/1", "http://a/2"] {
        let i = st.next_source(&tried).unwrap();
        assert_eq!(st.streams[i].url, want);
        tried.push(want.into());
    }
    assert!(st.next_source(&tried).is_none() && st.stream_idx == 1);
    assert!(debrid::only_this_source("TorBox could not open this source. Try another one.") && !debrid::only_this_source("Connect TorBox in Settings first") && !debrid::only_this_source(""));
    println!("PASS next source");

    // Next episode of a show: one source like last time, then strictly by size.
    let mut st = AppState::new();
    st.settings_prefer_dv = false;
    st.screen = app::Screen::Streams;
    st.detail_meta_idx = st.metas.iter().position(|m| m.media_type == models::MediaType::Series).expect("a show");
    let id = st.current_detail_meta().unwrap().id.clone();
    let mut e1 = mk("", "Show.S01E03.1080p.WEB-GRP", 3500);
    e1.name = "T".into();
    st.choices.set(Choice::new(&id, &e1));
    st.begin_sources(["U", "T"].iter().map(|s| s.to_string()).collect());
    st.source_result(1, Some(vec![mk("http://t/1", "Show.S01E04.1080p.WEB-GRP", 3880), mk("http://t/2", "Show.S01E04.1080p.WEB-GRP", 3520), mk("http://t/3", "Show.S01E04.1080p.WEB-GRP", 3140)]));
    st.source_result(0, Some(vec![mk("http://u/1", "Show.S01E04.2160p.DV-FRESH", 9510), mk("http://u/2", "Show.S01E04.720p-X", 900)]));
    let sizes: Vec<u64> = st.filtered_stream_indices().iter().map(|&i| st.streams[i].size_mb).collect();
    assert_eq!(sizes, [3520, 9510, 3880, 3140, 900]);
    assert_eq!(st.stream_pinned, "http://t/2");
    // "Start the last source": plays it once, and any button on the list stops that.
    assert!(!st.auto_source_ready());
    st.auto_source = true;
    st.stream_idx = 3;
    assert!(st.auto_source_ready() && st.stream_idx == 0 && !st.auto_source);
    assert!(matches!(st.handle_key(NavKey::Select), app::AppAction::PlayStream(i) if st.streams[i].url == "http://t/2"));
    st.auto_source = true;
    st.handle_key(NavKey::Down);
    assert!(!st.auto_source_ready());
    st.stream_idx = 0;
    {
        let mut s2 = AppState::new();
        s2.select_detail(0);
        let id = s2.metas[0].id.clone();
        s2.detail_action_idx = 0;
        s2.settings_start_last = true;
        assert!(s2.handle_key(NavKey::Select) == app::AppAction::LoadStreamsForDetail && !s2.auto_source);
        s2.handle_key(NavKey::Back);
        s2.choices.set(Choice::new(&id, &e1));
        assert!(s2.handle_key(NavKey::Select) == app::AppAction::LoadStreamsForDetail && s2.auto_source);
        // Still looking, then everything answered without it.
        assert!(!s2.auto_source_ready() && s2.auto_source);
        s2.begin_sources(vec!["U".to_string()]);
        s2.source_result(0, Some(vec![mk("http://u/9", "Other.2160p", 9000)]));
        s2.loading = false;
        assert!(!s2.auto_source_ready() && !s2.auto_source);
    }
    let noon = 1_800_014_400 / 86_400 * 86_400 + 12 * 3600;
    assert_eq!([app::clock(noon, 0, true), app::clock(noon, 0, false), app::clock(noon, -725, false), app::clock(noon, 720, false), app::clock(noon, 330, true)], ["12:00", "12:00 PM", "11:55 PM", "12:00 AM", "17:30"]);
    println!("PASS one source like last time, the rest by size");

    // Square deletes on every keyboard.
    {
        let mut k = AppState::new();
        k.focus_screen(app::Screen::Search);
        k.search_query = "abc".into();
        k.handle_key(NavKey::TracksShortcut);
        assert_eq!(k.search_query, "ab");
        k.focus_screen(app::Screen::Addons);
        k.addon_input_mode = true;
        k.addon_url_input = "x.y".into();
        k.handle_key(NavKey::TracksShortcut);
        assert_eq!(k.addon_url_input, "x.");
        k.handle_key(NavKey::SearchShortcut); // does not leave for Search
        assert!(k.addon_input_mode && k.screen == app::Screen::Addons);
        k.handle_key(NavKey::Shift);
        assert!(k.addon_shift == app::ShiftState::Once);
        assert_eq!(k.handle_key(NavKey::Submit), AppAction::AddAddonSubmit("x.".into()));
        // Triangle is a space, R2 searches from any key, wide keys are one step.
        let mut k = AppState::new();
        k.focus_screen(app::Screen::Search);
        k.search_query = "du".into();
        k.handle_key(NavKey::SearchShortcut);
        assert_eq!(k.search_query, "du ");
        k.search_kb_idx = 50;
        for want in ["SPC", "DEL", "GO", "GO"] {
            k.handle_key(NavKey::Right);
            assert_eq!(app::SEARCH_KB[k.search_kb_idx], want);
        }
        for want in ["DEL", "SPC", "CLR"] {
            k.handle_key(NavKey::Left);
            assert_eq!(app::SEARCH_KB[k.search_kb_idx], want);
        }
        assert_eq!(k.handle_key(NavKey::Submit), AppAction::SearchAddons("du".into()));
        k.focus_screen(app::Screen::Home);
        assert_eq!(k.handle_key(NavKey::Submit), AppAction::None);
        assert!(app::SEARCH_KB.len() == 60 && app::URL_KB.len() == 60);
    }
    // An address with a letter of two bytes 14 bytes before the end.
    for pad in 10..16 {
        let _ = addons::canonicalize_addon_url(&format!("https://x.org/\u{e9}{}", "a".repeat(pad)));
    }
    assert_eq!(addons::canonicalize_addon_url("https://x.org/\u{e9}/manifest.json").as_deref(), addons::canonicalize_addon_url("https://x.org/\u{e9}").as_deref());
    // Arabic: joined letters are narrower than single ones, and vowel signs take no room.
    {
        let w = |t: &str| gfx::text_px(t, 48.0);
        assert!(w("\u{0633}\u{0644}\u{0627}\u{0645}") < w("\u{0633} \u{0644} \u{0627} \u{0645}") - 3 * w(" "));
        assert_eq!(w("\u{0645}\u{064F}\u{062D}\u{0645}\u{0651}\u{062F}"), w("\u{0645}\u{062D}\u{0645}\u{062F}"));
        for t in ["\u{0627}", "\u{0644}\u{0627}", ")\u{0627}(", "\u{200F}\u{0627}", "\u{0644}", "1\u{0627}2", "\u{064B}", "\u{0640}"] {
            let _ = w(t);
        }
    }
    println!("PASS keyboard, addresses and Arabic");

    // Pictures at screen size.
    let tex = |w: u32, h: u32, f: &dyn Fn(u32, u32) -> u32| image::Texture::new(w, h, (0..w * h).map(|i| f(i % w, i / w)).collect());
    let same = tex(40, 30, &|x, y| 0xFF00_0000 | x << 16 | y << 8 | 7);
    assert_eq!(image::cover(&same, 40, 30, image::Crop::Center), (same.pixels.clone(), true));
    let (small, solid) = image::cover(&tex(100, 50, &|x, _| if x < 50 { 0xFFFF_0000 } else { 0xFF00_00FF }), 20, 20, image::Crop::Center);
    assert!(solid && small[0] == 0xFFFF_0000 && small[19] == 0xFF00_00FF && small.len() == 400);
    let (right, _) = image::cover(&tex(100, 50, &|x, _| if x < 50 { 0xFFFF_0000 } else { 0xFF00_00FF }), 20, 20, image::Crop::TopEnd);
    assert!(right.iter().all(|&p| p == 0xFF00_00FF));
    let (clear, solid) = image::cover(&tex(8, 8, &|_, _| 0x8011_2233), 33, 9, image::Crop::Center);
    assert!(!solid && clear.iter().all(|&p| p == 0x8011_2233));
    for (w, h) in [(1, 1), (0, 5), (5, 0), (1920, 1)] {
        assert_eq!(image::cover(&tex(1, 1, &|_, _| 0xFF01_0203), w, h, image::Crop::Center).0.len(), w * h);
    }
    let mut store = image::ImageStore::new();
    for i in 0..60 {
        store.insert(&format!("card{}", i), tex(427, 640, &|_, _| 0xFF00_0000 | i));
        store.insert(&format!("big{}", i), tex(1920, 1080, &|_, _| 0xFF00_0000));
        assert!(store.is_cached("card0"), "backdrops must not push posters out");
    }
    assert!(!store.is_cached("big49") && store.is_cached("big50"));
    assert_eq!(store.fit("card1", 230, 343, image::Crop::Center).unwrap().px[0], 0xFF00_0001);
    store.insert("card1", tex(2, 2, &|_, _| 0xFF00_00EE));
    assert_eq!(store.fit("card1", 230, 343, image::Crop::Center).unwrap().px[0], 0xFF00_00EE);
    assert!(store.fit("not there", 10, 10, image::Crop::Center).is_none());
    // Saved pictures: the oldest go first, and nothing that is not ours.
    extern "C" {
        fn nuvio_img_cache_trim(dir: *const std::ffi::c_char, max: i64, low: i64);
    }
    let dir = std::env::temp_dir().join("nuvio-pictures");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..10u64 {
        let p = dir.join(format!("{:016x}.img", 99 - i));
        std::fs::write(&p, vec![0u8; 1000]).unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + i)).unwrap();
    }
    std::fs::write(dir.join("0123456789abcdef.new"), b"half").unwrap();
    std::fs::write(dir.join("somebody-elses.file"), vec![0u8; 9000]).unwrap();
    let c = std::ffi::CString::new(dir.to_str().unwrap()).unwrap();
    let left = || std::fs::read_dir(&dir).unwrap().count();
    unsafe { nuvio_img_cache_trim(c.as_ptr(), 10_000, 4_000) };
    assert_eq!(left(), 11);
    unsafe { nuvio_img_cache_trim(c.as_ptr(), 9_999, 4_000) };
    assert_eq!(left(), 5);
    assert!(dir.join("somebody-elses.file").exists() && dir.join(format!("{:016x}.img", 90)).exists() && !dir.join(format!("{:016x}.img", 99)).exists());
    unsafe { nuvio_img_cache_trim(c"/not/there".as_ptr(), 0, 0) };
    println!("PASS pictures");

    // The update notice.
    assert!(include_str!("../../src/main.rs").contains(&format!("v{} booted", app::VERSION)));
    let v = app::version_of(app::VERSION).unwrap();
    assert!(include_str!("../../pkg/PPSA98787/sce_sys/param.json").contains(&format!("\"{:02}.{:03}.{:03}\"", v[0] + 1, v[1], v[2])));
    assert_eq!(app::version_of("v1.20.3"), Some([1, 20, 3]));
    for bad in ["", "v", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta", "9999999.1.1", "1..2", "+1.2.3"] {
        assert_eq!(app::version_of(bad), None, "{}", bad);
    }
    let mut st = AppState::new();
    st.sidebar_focused = false;
    assert!(st.update_due(1_800_000_000) && st.update_bar().is_none());
    st.update_answer(b"{\"tag_name\":\"v0.0.9\"}", 1_800_000_000);
    assert!(st.update_bar().is_none() && !st.update_due(1_800_000_100) && st.update_due(1_800_086_400));
    st.update_answer(b"{\"tag_name\":\"v99.1.0\"}", 1_800_000_000);
    assert_eq!(st.update_bar(), Some("99.1.0"));
    for junk in [&b"<html>"[..], b"{\"tag_name\":\"visit evil.example\"}", b"{}"] {
        st.update_answer(junk, 1_800_000_000);
        assert_eq!(st.update_bar(), Some("99.1.0"));
    }
    let mut back = AppState::new();
    back.sidebar_focused = false;
    back.apply_settings_json(st.settings_to_json().as_bytes());
    assert_eq!((back.update_bar(), back.update_checked), (Some("99.1.0"), 1_800_000_000));
    // What is new: short points only, kept with the version.
    let news = app::release_news(include_str!("sample_notes.md"));
    assert_eq!(news, ["Sizes for the menus and the player", "SDR only, for TVs without HDR", "Faster lists with code and links", "A point without bold ends at its first sentence"]);
    assert!(app::release_news("").is_empty() && app::release_news("- no heading").is_empty() && app::release_news("**What's new**\n- **\n- [x](").len() < 3);
    st.update_answer(b"{\"tag_name\":\"v99.1.0\",\"body\":\"**What's new**\\r\\n- **One.** More.\\r\\n\\r\\n**Fixes**\\r\\n- Two\"}", 1_800_000_000);
    assert_eq!(st.update_news, ["One"]);
    back.apply_settings_json(st.settings_to_json().as_bytes());
    assert_eq!(back.update_news, ["One"]);
    // After an update, once: never on a first install, and not again after it was seen.
    assert_eq!(app::WHATS_NEW.0, app::VERSION, "write what is new");
    assert!((1..=4).contains(&app::WHATS_NEW.1.len()) && include_str!("../../CHANGELOG.md").contains(&format!("## {}\n", app::VERSION)));
    assert!(!AppState::new().whats_new && !back.whats_new);
    for old in [&b"{\"theme\":\"White\"}"[..], b"{\"seen_version\":\"0.14.8\"}"] {
        let mut up = AppState::new();
        up.apply_settings_json(old);
        assert!(up.whats_new && up.settings_dirty);
        up.screen = Screen::Home;
        let at = up.home_col;
        up.handle_key(NavKey::Right);
        assert!(up.whats_new && up.home_col == at);
        up.handle_key(NavKey::Select);
        assert!(!up.whats_new && up.screen == Screen::Home);
        let mut again = AppState::new();
        again.apply_settings_json(up.settings_to_json().as_bytes());
        assert!(!again.whats_new);
    }
    // It slides in, and is reached with Up from the first row.
    for ms in 0..40 {
        st.update_tick(1000 + ms * 10);
    }
    assert!(st.update_open == 1000 && !st.update_tick(1400));
    st.home_row = 0;
    let col = st.home_col;
    st.handle_key(NavKey::Up);
    assert_eq!(st.update_focus, 2);
    st.handle_key(NavKey::Left);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::UpdateStart);
    assert!(st.update_info && st.update_focus == 1);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None); // not twice
    st.update_progress(Some(b"{\"state\":\"download\",\"percent\":40}"));
    assert_eq!(st.update_stage, app::UpdateStage::Working(40));
    st.update_progress(Some(b"{\"state\":\"failed\",\"error\":\"signature\"}"));
    assert!(matches!(st.update_stage, app::UpdateStage::Failed(_)));
    assert_eq!(st.handle_key(NavKey::Select), AppAction::UpdateStart);
    st.update_progress(None);
    assert!(matches!(st.update_stage, app::UpdateStage::Failed(_)));
    st.update_progress(Some(b"{\"state\":\"ready\"}"));
    assert_eq!(st.handle_key(NavKey::Select), AppAction::Restart);
    st.update_stage = app::UpdateStage::Idle;
    // Opened again while a newer version is being put in, or just was.
    for (state, version, wait) in [("ready", "99.0.0", true), ("install", "99.0.0", true), ("done", "99.0.0", true), ("failed", "99.0.0", false), ("idle", "", false), ("done", app::VERSION, false), ("done", "0.1.0", false)] {
        let body = format!("{{\"state\":\"{}\",\"version\":\"{}\"}}", state, version);
        assert_eq!(AppState::update_in_the_way(body.as_bytes()), wait, "{}", body);
    }
    assert!(!AppState::update_in_the_way(b"") && !AppState::update_in_the_way(b"{\"state\":\"ready\"}"));
    // The switch for the picture brings a button to restart, and takes it away again.
    {
        let mut hs = AppState::new();
        hs.settings_category = app::SettingsCategory::Playback;
        hs.settings_open |= 1 << app::Section::Video as u16;
        let has = |hs: &AppState| hs.settings_rows().iter().position(|r| r.id == app::SettingId::Restart);
        assert!(has(&hs).is_none());
        hs.settings_hdr = !hs.settings_hdr;
        let at = has(&hs).expect("a restart button");
        assert!(hs.settings_rows()[at - 1].id == app::SettingId::Hdr);
        hs.settings_hdr = !hs.settings_hdr;
        assert!(has(&hs).is_none());
    }
    st.handle_key(NavKey::Back);
    st.handle_key(NavKey::Down);
    assert!(!st.update_info && st.update_focus == 0 && st.home_row == 0 && st.home_col == col && st.update_bar().is_some());
    // Close, Circle and Square all dismiss it, for this version only.
    for keys in [&[NavKey::Up, NavKey::Select][..], &[NavKey::Up, NavKey::Back], &[NavKey::TracksShortcut]] {
        st.update_hidden.clear();
        keys.iter().for_each(|&k| { st.handle_key(k); });
        assert!(st.update_bar().is_none() && st.newer_version().is_some() && st.update_focus == 0 && !st.sidebar_focused);
    }
    // Settings, About still leads to it, and does not load twice.
    {
        let stage = core::mem::replace(&mut st.update_stage, app::UpdateStage::Idle);
        st.screen = Screen::Settings;
        assert!(st.activate_setting(app::SettingId::Update) == app::AppAction::UpdateStart);
        assert!(st.screen == Screen::Home && st.update_info && st.update_bar().is_some());
        st.update_stage = app::UpdateStage::Ready;
        assert!(st.activate_setting(app::SettingId::Update) == app::AppAction::None && st.update_info);
        assert!(st.handle_key(NavKey::Select) == app::AppAction::Restart);
        st.handle_key(NavKey::Back);
        assert!(!st.update_info);
        st.handle_key(NavKey::Back);
        assert!(st.update_bar().is_none());
        st.update_stage = stage;
    }
    for ms in 0..40 {
        st.update_tick(2000 + ms * 10);
    }
    assert_eq!(st.update_open, 0);
    st.update_answer(b"{\"tag_name\":\"v99.1.1\"}", 1_800_000_000);
    assert!(st.update_bar().is_some()); // the next one is shown again
    st.update_on = false;
    assert!(st.update_bar().is_none() && !st.update_due(1_900_000_000));
    println!("PASS update notice");
}

fn run_tests() {
    test_account_watch();
    test_live_sources();
    test_random_buttons();
    test_first_launch_and_progress();
    test_images();
    // 1. Stream parser + sort orders.
    let mut list = sample_streams();
    assert_eq!(list.len(), 5);
    // A title cut inside an emoji must not cost the whole answer.
    assert_eq!(addons::parse_stream_response(br#"{"streams":[{"title":"one \ud83c"},{"title":"two"}]}"#).len(), 2);
    assert_eq!(list[0].size_label, "18.42 GB");
    streams::sort_streams(&mut list, SortOrder::QualityHdr);
    assert!(list[0].badge.contains("4K"));
    streams::sort_streams(&mut list, SortOrder::SizeAsc);
    assert_eq!(list[0].size_label, "1.20 GB");
    streams::sort_streams(&mut list, SortOrder::SizeDesc);
    assert_eq!(list[0].size_label, "18.42 GB");

    // 2. Subtitle parser/defaults.
    let srt = "1\n00:00:01,000 --> 00:00:04,500\n{\\an8}<i>Do not go gentle</i>\ninto that good night.\n\n2\n00:00:05,000 --> 00:00:07,000\nRage against the dying light.\n";
    let cues = parse_srt(srt);
    assert_eq!(cues.len(), 2);
    assert_eq!(active_cue(&cues, 2000).unwrap().text, "Do not go gentle\ninto that good night.");
    assert!(active_cue(&cues, 4800).is_none());
    let def_sub = subtitles::SubtitleStyle::netflix_default();
    assert_eq!(def_sub.bg_box_opacity, 0);
    assert_eq!(def_sub.shadow_offset_px, 2);
    assert_eq!(def_sub.font_size_1080p, 48);

    // 3. Built-in Usenet config + parser.
    let mut cfg = UsenetConfig::default();
    assert!(cfg.validate().is_ok());
    cfg.toggle_tls();
    assert!(!cfg.tls && cfg.port == 119);
    cfg.toggle_tls();
    assert!(cfg.tls && cfg.port == 563);
    cfg.cycle_conns();
    assert_eq!(cfg.conns, 12);
    let h = parse_health(br#"{"ok":true,"configured":true,"host":"news.example.com","conns":10,"indexers":2,"version":"0.4.2"}"#);
    assert!(h.ok && h.configured && h.conns == 10 && h.indexers_count == 2);
    let pr = parse_probe(br#"{"ok":true,"banner_code":200,"auth_code":281,"handshake_ms":392}"#);
    assert!(pr.ok && pr.banner_code == 200 && pr.auth_code == 281 && pr.handshake_ms == 392);

    // 4. App state machine: Home -> Detail hero (Nuvio MetaDetails) -> Streams (StreamScreen).
    let mut st = AppState::new();
    assert_eq!(st.metas.len(), 10);
    assert_eq!(st.metas[0].name, "Interstellar");
    assert_eq!(st.metas[8].media_type, MediaType::Series);
    assert!(!st.metas[0].logo.is_empty());
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadDetailMeta);
    assert_eq!(st.screen, Screen::Detail);
    assert_eq!(st.detail_section, DetailSection::Hero);
    assert_eq!(st.detail_action_idx, 0);
    // Press Play opens the separate full-screen Streams route.
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
    assert_eq!(st.screen, Screen::Streams);
    st.set_streams(sample_streams());
    assert_eq!(st.streams[0].size_label, "18.42 GB");
    // R1 and L1 go through the tabs, Triangle changes the order.
    st.handle_key(NavKey::NextPage);
    assert_eq!((st.stream_filter_idx, st.sort_order), (1, SortOrder::SizeDesc));
    st.handle_key(NavKey::PrevPage);
    st.handle_key(NavKey::PrevPage);
    assert_eq!(st.stream_filter_idx, 0);
    st.handle_key(NavKey::SearchShortcut);
    assert_eq!((st.sort_menu, st.sort_order), (Some(0), SortOrder::SizeDesc));
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Select);
    assert_eq!((st.sort_menu, st.sort_order), (None, SortOrder::SizeAsc));
    // It opens on the one in use, and closing it changes nothing.
    st.handle_key(NavKey::SearchShortcut);
    assert_eq!(st.sort_menu, Some(1));
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Back);
    assert_eq!((st.screen, st.sort_menu, st.sort_order), (Screen::Streams, None, SortOrder::SizeAsc));
    st.handle_key(NavKey::SearchShortcut);
    st.handle_key(NavKey::Up);
    st.handle_key(NavKey::Up);
    st.handle_key(NavKey::Select);
    assert_eq!(st.sort_order, SortOrder::SizeDesc);
    st.handle_key(NavKey::Back);
    assert_eq!(st.screen, Screen::Detail);
    st.handle_key(NavKey::Back);
    assert_eq!(st.screen, Screen::Home);
    // Move to series in Continue Watching row (index 8 = Breaking Bad) and open.
    st.handle_key(NavKey::Right);
    assert_eq!(st.current_home_meta_idx(), 8);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadDetailMeta);
    assert_eq!(st.screen, Screen::Detail);
    assert_eq!(st.detail_section, DetailSection::Hero);
    st.handle_key(NavKey::Down);
    assert_eq!(st.detail_section, DetailSection::Seasons);
    st.handle_key(NavKey::Down);
    assert_eq!(st.detail_section, DetailSection::Episodes);
    let ep0 = st.detail_episode_idx;
    st.handle_key(NavKey::Right);
    assert_eq!(st.detail_episode_idx, ep0 + 1);
    st.handle_key(NavKey::Down);
    assert_eq!((st.detail_section, st.current_tab()), (DetailSection::Tabs, 0));
    st.handle_key(NavKey::Down);
    assert_eq!(st.detail_section, DetailSection::Cast);
    st.handle_key(NavKey::NextPage);
    assert_eq!(st.detail_section, DetailSection::MoreLike);
    st.handle_key(NavKey::Up);
    st.handle_key(NavKey::Left);
    assert_eq!((st.detail_section, st.current_tab()), (DetailSection::Tabs, 0));
    st.handle_key(NavKey::Right);
    st.handle_key(NavKey::Select);
    assert_eq!(st.detail_section, DetailSection::MoreLike);
    let first = st.similar_indices()[0];
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadDetailMeta);
    assert_eq!((st.detail_section, st.detail_meta_idx), (DetailSection::Hero, first));
    st.select_detail(8);
    for _ in 0..3 {
        st.handle_key(NavKey::Down);
    }
    assert_eq!(st.detail_section, DetailSection::Tabs);
    st.handle_key(NavKey::Up);
    assert_eq!(st.detail_section, DetailSection::Episodes);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadStreamsForDetail);
    assert_eq!(st.screen, Screen::Streams);
    st.handle_key(NavKey::Back);
    st.handle_key(NavKey::Back);
    assert_eq!(st.screen, Screen::Home);
    // Sidebar navigation (legacy rail opens on Back / Left at edge).
    st.home_col = 0;
    st.handle_key(NavKey::Back);
    assert!(st.sidebar_focused);
    st.handle_key(NavKey::Down); // Discover
    st.handle_key(NavKey::Select);
    assert_eq!(st.screen, Screen::Discover);
    assert!(!st.sidebar_focused);
    st.handle_key(NavKey::Back);
    st.handle_key(NavKey::Down); // Search
    st.handle_key(NavKey::Select);
    assert_eq!(st.screen, Screen::Search);
    st.handle_key(NavKey::Right); // Q -> W
    st.handle_key(NavKey::Select);
    assert_eq!(st.search_query, "W");
    for _ in 0..8 { st.handle_key(NavKey::Down); }
    assert_eq!(app::SEARCH_KB[st.search_kb_idx], "CLR");
    st.search_kb_idx = app::KB_START; // so Back/menu checks below start clean
    assert!(!st.search_results.is_empty());
    st.handle_key(NavKey::Back);
    st.handle_key(NavKey::Down); // Library
    st.handle_key(NavKey::Down); // Settings
    st.handle_key(NavKey::Select);
    // Add-ons are in Settings, as on Android TV, and lead back there.
    assert!(st.open_setting(app::SettingId::OpenAddons));
    st.handle_key(NavKey::Select);
    assert_eq!((st.screen, st.addons_focus), (Screen::Addons, 0));
    st.set_addons(vec![
        AddonRow {
            name: String::from("Cinemeta"),
            version: String::from("3.0.14"),
            host_label: String::from("v3-cinemeta.strem.io"),
            description: String::from("Catalogs"),
            enabled: true,
            catalog_count: 8,
            stream_capable: false,
            logo: String::new(),
        },
        AddonRow {
            name: String::from("Torrentio"),
            version: String::from("0.0.15"),
            host_label: String::from("torrentio.strem.fun"),
            description: String::from("Streams"),
            enabled: true,
            catalog_count: 0,
            stream_capable: true,
            logo: String::new(),
        },
    ]);
    // The box at the top is the first thing with the focus, and opens the keyboard.
    assert_eq!(st.handle_key(NavKey::TracksShortcut), AppAction::None);
    st.handle_key(NavKey::Select);
    assert!(st.addon_input_mode);
    st.handle_key(NavKey::Back);
    assert!(!st.addon_input_mode && st.screen == Screen::Addons);
    st.handle_key(NavKey::Down);
    assert_eq!(st.handle_key(NavKey::Right), AppAction::None);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::ToggleAddon(0));
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Down);
    assert_eq!(st.handle_key(NavKey::TracksShortcut), AppAction::RemoveAddon(1));
    st.handle_key(NavKey::Back);
    assert_eq!((st.screen, st.focused_setting().map(|r| r.id)), (Screen::Settings, Some(app::SettingId::OpenAddons)));
    assert_eq!(st.sidebar_idx + 1, app::SidebarItem::ALL.len());
    st.settings_category = app::SettingsCategory::Account;
    // Usenet and films on a drive are opened from Settings, and lead back to their row.
    let row = |st: &AppState, id: app::SettingId| st.settings_rows().iter().position(|r| r.id == id).unwrap();
    for _ in 0..5 { st.handle_key(NavKey::NextPage); }
    assert_eq!(st.settings_category, app::SettingsCategory::Integrations);
    st.settings_focus = row(&st, app::SettingId::OpenUsenet);
    st.handle_key(NavKey::Select);
    assert_eq!(st.screen, Screen::UsenetSetup);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Down); // Probe row
    assert_eq!(st.handle_key(NavKey::Select), AppAction::ProbeUsenet);
    st.handle_key(NavKey::Back);
    assert!(st.screen == Screen::Settings && !st.sidebar_focused && st.settings_focus == row(&st, app::SettingId::OpenUsenet));
    st.handle_key(NavKey::PrevPage);
    st.handle_key(NavKey::PrevPage);
    st.settings_focus = row(&st, app::SettingId::OpenFiles);
    st.handle_key(NavKey::Select);
    assert_eq!(st.screen, Screen::Files);
    test_files(&mut st);
    st.handle_key(NavKey::Back);
    assert!(st.screen == Screen::Settings && st.settings_focus == row(&st, app::SettingId::OpenFiles));
    for _ in 0..3 { st.handle_key(NavKey::PrevPage); }
    assert_eq!(st.settings_category, app::SettingsCategory::Account);
    st.handle_key(NavKey::NextPage); // Account -> Appearance (no Profiles tab when signed out)
    // Row 0: App Theme cycle.
    assert_eq!(st.handle_key(NavKey::Select), AppAction::None);
    assert_eq!(st.theme, theme::ThemeId::Ocean);
    // Row 1: AMOLED toggle; Row 4: subtitle background box.
    st.settings_focus = 1;
    st.handle_key(NavKey::Select);
    assert!(st.oled_true_black);
    assert!(st.open_setting(app::SettingId::SubBox));
    st.handle_key(NavKey::Select);
    assert_eq!(st.sub_style.bg_box_opacity, 0);
    for _ in 0..12 { st.handle_key(NavKey::Right); }
    assert_eq!((st.sub_style.bg_box_opacity, st.focused_setting().unwrap().value.as_str()), (255, "100%"));
    for _ in 0..6 { st.handle_key(NavKey::Left); }
    assert_eq!((st.subtitle_look().background, st.subtitle_look().style().bg_box_opacity), (40, 102));
    let mut other = AppState::new();
    other.apply_settings_json(st.settings_to_json().as_bytes());
    assert_eq!(other.sub_style.box_percent(), 40);
    other.apply_settings_json(br#"{"sub_box":true,"sub_font":"../x.ttf"}"#);
    assert_eq!((other.sub_style.box_percent(), other.sub_font.as_str(), other.font_load), (60, "", false));
    // Subtitle font: none yet, then around the list. A font that is gone goes back to the built-in one.
    st.settings_focus = row(&st, app::SettingId::SubFont);
    st.handle_key(NavKey::Select);
    assert!(st.sub_font == "serif" && st.font_load && st.focused_setting().unwrap().value == "Serif");
    st.sub_font.clear();
    st.fonts = vec!["A b.ttf".into(), "c.otf".into()];
    let mut seen = Vec::new();
    for _ in 0..5 {
        st.handle_key(NavKey::Select);
        seen.push(st.focused_setting().unwrap().value);
    }
    assert_eq!((seen, st.font_load), (vec!["Serif".to_string(), "Mono".into(), "A b".into(), "c".into(), "Nuvio".into()], true));
    st.sub_font = "gone.ttf".into();
    st.handle_key(NavKey::Select);
    assert!(st.sub_font.is_empty());
    st.settings_focus = row(&st, app::SettingId::SubColor);
    st.handle_key(NavKey::Select);
    assert_eq!(st.sub_look.color, 1);
    st.settings_focus = row(&st, app::SettingId::SubShadow);
    for _ in 0..9 { st.handle_key(NavKey::Left); }
    assert_eq!(st.sub_style.shadow_offset_px, 0);
    st.settings_focus = row(&st, app::SettingId::SubShadow);
    for (id, n) in [(app::SettingId::Look(panel::Control::Outline), 3), (app::SettingId::SubBox, 3)] {
        st.settings_focus = row(&st, id);
        for _ in 0..n { st.handle_key(NavKey::Right); }
    }
    st.settings_focus = row(&st, app::SettingId::SubReset);
    let before = (st.settings_focus, st.subtitle_look(), st.sub_style, st.sub_font.clone());
    st.handle_key(NavKey::Select);
    assert!(st.settings_focus < before.0 && st.focused_setting().unwrap().id == app::SettingId::SubReset);
    st.set_subtitle_look(before.1);
    st.sub_font = before.3;
    for (id, n) in [(app::SettingId::Look(panel::Control::Outline), 3), (app::SettingId::SubBox, 3)] {
        st.settings_focus = row(&st, id);
        for _ in 0..n { st.handle_key(NavKey::Left); }
    }
    st.settings_focus = row(&st, app::SettingId::SubShadow);
    subtitle_looks();
    st.settings_focus = row(&st, app::SettingId::SubSize);
    st.handle_key(NavKey::Right);
    assert_eq!((st.sub_look.size.0, st.sub_style.font_size_1080p), (110, 52));
    for (old, want) in [("SMALL (40PX)", Some(80)), ("MEDIUM (48PX)", Some(100)), ("LARGE (56PX)", Some(120)), ("150%", Some(150)), ("900%", None), ("%", None), ("", None)] {
        assert_eq!(subtitles::SubtitleSize::parse(old).map(|s| s.0), want, "{}", old);
    }
    assert_eq!((subtitles::SubtitleSize(200).step(true).0, subtitles::SubtitleSize(50).step(false).0), (200, 50));
    // Settings category rail switches with L1/R1; Discover load-more action.
    st.handle_key(NavKey::NextPage);
    assert_eq!(st.settings_category, app::SettingsCategory::Integrations);
    test_settings_tabs();
    test_feeds();
    test_account();

    // 5. JSON + Stremio addon APIs.
    let v = json::parse_bytes(br#"{"a":1,"b":"x\n\u0041","c":[true,null,{"z":2}]}"#).expect("json");
    assert_eq!(v.get("b").and_then(json::Value::as_str), Some("x\nA"));
    assert_eq!(v.get("c").and_then(json::Value::as_array).map(|a| a.len()), Some(3));
    assert!(json::parse_bytes(b"{bad").is_err());
    assert_eq!(
        addons::canonicalize_addon_url("stremio://v3-cinemeta.strem.io/").unwrap(),
        "https://v3-cinemeta.strem.io"
    );
    assert_eq!(
        addons::canonicalize_addon_url("https://addon.test/config/manifest.json?token=T").unwrap(),
        "https://addon.test/config?token=T"
    );
    assert_eq!(net::redact_url("https://addon.test/config?token=SECRET"), "https://addon.test/config?<redacted>");
    assert!(net::redact_url("https://addon.test/config?token=SECRET").find("SECRET").is_none());
    let manifest = addons::parse_manifest(br#"{"id":"org.test","name":"Test Addon","version":"1.2.3","types":["movie","series"],"idPrefixes":["tt"],"resources":["catalog",{"name":"stream","types":["movie"],"idPrefixes":["tt"]}],"catalogs":[{"type":"movie","id":"top","name":"Top Movies","extra":[{"name":"search","isRequired":false}]}]}"#).unwrap();
    assert_eq!(manifest.name, "Test Addon");
    assert!(manifest.supports("stream", "movie", "tt0816692"));
    assert!(!manifest.supports("stream", "series", "tt0816692"));
    assert_eq!(manifest.catalogs.len(), 1);
    assert_eq!(
        models::normalize_image_url("https://images.metahub.space/poster/small/tt0816692/img"),
        "https://images.metahub.space/poster/small/tt0816692/img.jpg"
    );
    assert_eq!(
        models::normalize_image_url("https://image.tmdb.org/t/p/w500/gEU2QniE6E77NI6lCU6MxlNBvIx.jpg"),
        "https://image.tmdb.org/t/p/w500/gEU2QniE6E77NI6lCU6MxlNBvIx.jpg"
    );
    assert_eq!(models::normalize_image_url("https://image.tmdb.org/t/p/original/a.jpg"), "https://image.tmdb.org/t/p/w1920/a.jpg");
    assert_eq!(models::normalize_logo_url("https://image.tmdb.org/t/p/original/a.png"), "https://image.tmdb.org/t/p/w780/a.png");
    assert_eq!(models::normalize_logo_url("https://image.tmdb.org/t/p/original/a.svg"), "https://image.tmdb.org/t/p/w780/a.png");
    assert_eq!(models::normalize_logo_url("https://image.tmdb.org/t/p/w500/a.png"), "https://image.tmdb.org/t/p/w500/a.png");
    assert_eq!(models::normalize_logo_url("https://images.metahub.space/logo/medium/tt1/img"), "https://images.metahub.space/logo/medium/tt1/img");
    assert!(addons::DEFAULT_MAX_BYTES >= 2 * 1024 * 1024);
    let metas = addons::parse_catalog_response(br#"{"metas":[{"id":"tt0816692","type":"movie","name":"Interstellar","poster":"https://images.metahub.space/poster/small/tt0816692/img","releaseInfo":"2014","imdbRating":"8.7"}]}"#);
    assert_eq!(metas.len(), 1);
    assert_eq!(metas[0].poster.as_deref(), Some("https://images.metahub.space/poster/small/tt0816692/img.jpg"));
    {
        let d = addons::parse_meta_response(br#"{"meta":{"id":"tt1","type":"movie","name":"A","runtime":"2h35min","cast":[],"app_extras":{"cast":[{"name":"Ann One","character":"X","photo":null},{"name":" "},{"name":"Bo Two"}],"directors":[{"name":"Di Three"}],"certification":"PG-13"}}}"#).unwrap();
        assert_eq!((d.cast.join("|"), d.director.join("|"), d.age_rating.as_deref()), (String::from("Ann One|Bo Two"), String::from("Di Three"), Some("PG-13")));
        let d = addons::parse_meta_response(br#"{"meta":{"id":"tt1","type":"movie","name":"A","cast":["Own"],"ageRating":"R","app_extras":{"cast":[{"name":"Other"}],"certification":"PG"}}}"#).unwrap();
        assert_eq!((d.cast.join("|"), d.age_rating.as_deref()), (String::from("Own"), Some("R")));
        let v = json::parse_bytes(br#"[{"name":"Ann One","character":"X","photo":"https://image.tmdb.org/t/p/original/a.jpg"},{"name":"Ann One"},{"name":""},{"name":"Bo Two","photo":null}]"#).unwrap();
        let p = |name: &str, role: &str, photo: &str, id: u64| extras::Person { name: String::from(name), role: String::from(role), photo: String::from(photo), id };
        assert_eq!(extras::parse_extras_cast(&v), [p("Ann One", "X", "https://image.tmdb.org/t/p/w185/a.jpg", 0), p("Bo Two", "", "", 0)]);
        // Two people, one name: the one who acts.
        let hits = extras::parse_people(br#"[{"person":{"id":1,"name":"Ann One"}},{"person":{"id":2,"name":"Ann One","image":{"medium":"s"}}},{"person":{"id":3,"name":"ann one","image":{"medium":"a"}}},{"person":{"id":4,"name":"Ann Onely","image":{"medium":"b"}}}]"#, "Ann One");
        assert_eq!(hits.iter().map(|h| h.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(extras::parse_roles(br#"[{"self":true},{"self":false},{}]"#), 2);
        assert_eq!(extras::most_roles(hits.clone(), &[0, 5]).unwrap().id, 3);
        assert_eq!(extras::most_roles(hits, &[2, 2]).unwrap().id, 2);
        for (from, to) in [("2h35min", "2h 35m"), ("2h 35min", "2h 35m"), ("2 h 5 min", "2h 5m"), ("155 min", "2h 35m"), ("120min", "2h"), ("45 min", "45m"), ("1h 5m", "1h 5m"), ("2h", "2h"), ("", "")] {
            let mut m = models::MetaItem::empty();
            m.runtime = String::from(from);
            assert_eq!(m.runtime_display(), to, "{}", from);
        }
    }
    let detail = addons::parse_meta_response(br#"{"meta":{"id":"tt0903747","type":"series","name":"Breaking Bad","imdb_id":"tt0903747","genres":["Crime"],"videos":[{"id":"tt0903747:1:1","name":"Pilot","season":1,"episode":1}]}}"#).unwrap();
    assert_eq!(detail.videos.len(), 1);
    let items = addons::parse_stream_response(br#"{"streams":[{"name":"A","title":"Movie 2160p HDR 20 GB","url":"https://cdn/a.mkv"},{"name":"B","title":"Movie 1080p 5 GB","url":"https://cdn/b.mkv"}]}"#);
    assert_eq!(items.len(), 2);
    let groups = vec![
        addons::StreamGroup { source: "A", origin: "https://a.test", streams: &items[..1] },
        addons::StreamGroup { source: "B", origin: "https://b.test", streams: &items[1..] },
    ];
    let mut agg = addons::aggregate_streams(&groups);
    assert_eq!(agg.len(), 2);
    addons::sort_addon_streams(&mut agg, SortOrder::SizeDesc);
    assert_eq!(agg[0].source, "A");
    // Persistence with in-memory fs.
    struct MemFs;
    impl addons::AddonFs for MemFs {
        fn read_file(&self, _path: &str) -> Option<Vec<u8>> { None }
        fn write_file(&self, _path: &str, _data: &[u8]) -> bool { true }
    }
    let mut store = addons::AddonStore::default();
    store.install("https://addon.test/config/manifest.json?token=SECRET", Some(manifest));
    let saved = store.to_json();
    assert!(saved.find("SECRET").is_some()); // persisted locally, never logged/rendered
    let back = addons::AddonStore::from_json(saved.as_bytes());
    assert_eq!(back.addons.len(), 1);
    assert_eq!(back.addons[0].display_label(), "Test Addon");
    assert!(addons::save_addons_with(&MemFs, &store, "/tmp/x.json"));

    // 6. Bounded LRU image cache.
    let mut cache = ImageStore::with_limits(2, 1024 * 1024);
    cache.insert("u1", Texture::new(2, 2, vec![1; 4]));
    cache.insert("u2", Texture::new(2, 2, vec![2; 4]));
    cache.mark_used("u1");
    cache.insert("u3", Texture::new(2, 2, vec![3; 4]));
    assert_eq!(cache.len(), 2);
    assert!(cache.get("u2").is_none());
    assert!(cache.get("u1").is_some() && cache.get("u3").is_some());


    // 7. Shift on the add-on keyboard: one letter, then caps lock, then off.
    let mut st = AppState::new();
    st.screen = Screen::Addons;
    st.addon_input_mode = true;
    st.handle_key(NavKey::Select);
    st.handle_key(NavKey::Shift);
    st.handle_key(NavKey::Select);
    st.handle_key(NavKey::Select);
    st.handle_key(NavKey::Shift);
    st.addon_kb_idx = app::URL_KB.iter().position(|k| *k == "SHIFT").unwrap();
    st.handle_key(NavKey::Select);
    st.addon_kb_idx = app::KB_START;
    st.handle_key(NavKey::Select);
    st.handle_key(NavKey::Select);
    st.handle_key(NavKey::Shift);
    st.handle_key(NavKey::Select);
    assert_eq!(st.addon_url_input, "qQqQQq");

    // 8. Settings: sliders clamp, values survive a save/load, bad files are ignored.
    let mut st = AppState::new();
    st.screen = Screen::Settings;
    assert!(st.open_setting(app::SettingId::Connections));
    for _ in 0..20 { st.handle_key(NavKey::Right); }
    assert_eq!(st.net_conns, app::MAX_CONNS);
    for _ in 0..20 { st.handle_key(NavKey::Left); }
    assert_eq!(st.net_conns, 1);
    assert!(!st.sidebar_focused);
    assert!(st.open_setting(app::SettingId::BufferSize));
    for _ in 0..9 { st.handle_key(NavKey::Right); }
    assert_eq!(st.buffer_mb(), 128);
    assert!(st.open_setting(app::SettingId::StartBuffer));
    st.handle_key(NavKey::Right);
    st.handle_key(NavKey::Right);
    assert_eq!(st.start_buffer_sec(), 5);
    assert!(st.open_setting(app::SettingId::Theme));
    st.handle_key(NavKey::Select);
    assert!(st.open_setting(app::SettingId::SubShadow));
    st.handle_key(NavKey::Select);
    assert!(st.settings_dirty);
    st.settings_sub_lang = 1;
    assert!(st.open_setting(app::SettingId::AudioOutput));
    for _ in 0..3 { st.handle_key(NavKey::Select); }
    st.settings_focus += 1;
    for _ in 0..30 { st.handle_key(NavKey::Right); }
    assert_eq!((st.audio_output, st.audio_delay), (3, 15));
    assert!(st.settings_cw_start_last && st.open_setting(app::SettingId::CwStartLast));
    st.handle_key(NavKey::Select);
    assert!(!st.settings_cw_start_last);
    let saved = st.settings_to_json();
    let mut back = AppState::new();
    back.apply_settings_json(saved.as_bytes());
    assert!(!back.settings_cw_start_last);
    assert_eq!(back.settings_to_json(), saved);
    assert_eq!(back.theme, st.theme);
    let defaults = AppState::new().settings_to_json();
    let mut bad = AppState::new();
    bad.apply_settings_json(b"{broken");
    bad.apply_settings_json(br#"{"connections":999999,"buffer_mb":7,"sub_lang":400,"theme":5}"#);
    assert_eq!((bad.net_conns, bad.buffer_mb(), bad.settings_sub_lang), (app::MAX_CONNS, 32, 0));
    bad.net_conns = app::DEFAULT_CONNS;
    assert_eq!(bad.settings_to_json(), defaults);
    assert!(app::language_matches(1, "eng") && app::language_matches(1, "en-US"));
    assert!(!app::language_matches(0, "eng") && !app::language_matches(1, "fre"));

    // Sizes and the source filter, and the switch that was there before it.
    let mut old = AppState::new();
    old.apply_settings_json(br#"{"hdr_only":true,"menu_size":9}"#);
    assert!(old.settings_cw_start_last);
    assert_eq!((old.source_range, old.menu_zoom(), old.player_zoom()), (1, 100, 100));
    let cols = old.discover_columns();
    (old.source_range, old.menu_size, old.player_size) = (2, 2, 1);
    assert!(old.discover_columns() < cols);
    let mut same = AppState::new();
    same.apply_settings_json(old.settings_to_json().as_bytes());
    assert_eq!((same.source_range, same.menu_zoom(), same.player_zoom()), (2, 120, 125));
    for size in [100, 110, 120, 125, 150] {
        gfx::set_zoom(size);
        let (w, h) = gfx::canvas(size);
        assert!(gfx::zp(w) >= gfx::WIDTH && gfx::zp(h) >= gfx::HEIGHT);
        let mut fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
        gfx::fill_rect(&mut fb, 0, 0, w, h, 0xFFFF_FFFF);
        assert!(fb.iter().all(|&p| p == 0xFFFF_FFFF), "gap at {}", size);
        // Whatever is asked for, nothing may land outside.
        gfx::fill_rounded(&mut fb, w - 5, h - 5, 400, 400, 50, 1);
        gfx::draw_spinner(&mut fb, w, h, 64, 700, 0xFFFF_FFFF);
    }
    gfx::set_zoom(100);

    // 9. Stream preferences and next episode.
    st.source_range = 1;
    st.settings_prefer_dv = true;
    st.sort_order = SortOrder::SizeAsc;
    st.set_streams(sample_streams());
    assert!(st.streams[0].is_dv());
    assert_eq!(st.filtered_stream_indices().len(), 3);
    st.source_range = 2;
    assert!(st.filtered_stream_indices().iter().all(|&i| !st.streams[i].is_hdr()));
    assert_eq!(st.filtered_stream_indices().len(), 2);
    st.source_range = 1;
    st.streams.retain(|s| !s.is_hdr());
    assert_eq!(st.filtered_stream_indices().len(), 2);
    st.detail_meta_idx = 0;
    assert!(!st.advance_episode());
    st.detail_meta_idx = 8;
    st.detail_season = st.metas[8].seasons()[0];
    st.detail_episode_idx = 0;
    assert!(st.advance_episode());
    assert_eq!(st.detail_episode_idx, 1);
    let mut steps = 0;
    while st.advance_episode() { steps += 1; assert!(steps < 5000); }

    // 10. External links go through the local proxy; local ones do not.
    assert_eq!(net::playback_url("http://127.0.0.1:8788/stream/1", 6).unwrap(), "http://127.0.0.1:8788/stream/1");
    assert_eq!(
        net::playback_url("https://cdn.test/a b.mkv?t=1", 6).unwrap(),
        "http://127.0.0.1:8787/proxy?url=https%3A%2F%2Fcdn.test%2Fa%20b.mkv%3Ft%3D1&conns=6"
    );
    assert!(net::playback_url(&format!("https://cdn.test/{}", "x".repeat(9000)), 6).is_none());

    // 11. TorBox.
    let items = addons::parse_stream_response(br#"{"streams":[{"name":"Torrentio\n4k DV","title":"Show S01 Pack\n 12 GB","infoHash":"ABCDEF0123","fileIdx":3,"sources":["tracker:udp://t.test:80","dht:abc"],"behaviorHints":{"filename":"Show.S01E02.mkv"}},{"name":"X","ytId":"1"}]}"#);
    let agg = addons::aggregate_streams(&[addons::StreamGroup { source: "T", origin: "o", streams: &items }]);
    assert_eq!(agg.len(), 1);
    let t = agg[0].entry.torrent.clone().unwrap();
    assert_eq!((t.info_hash.as_str(), t.file_idx, agg[0].entry.size_mb), ("abcdef0123", Some(3), 12 * 1024));
    assert!(agg[0].entry.is_dv());
    assert_eq!(debrid::magnet(&t), "magnet:?xt=urn:btih:abcdef0123&dn=Show.S01E02.mkv&tr=udp%3A%2F%2Ft.test%3A80");
    assert!(debrid::is_episode_file("show.s01e02.mkv", 1, 2) && debrid::is_episode_file("Show 1x02.mkv", 1, 2));
    assert!(!debrid::is_episode_file("show.s01e020.mkv", 1, 2) && !debrid::is_episode_file("show.s11e02.mkv", 1, 2));
    assert!(!debrid::is_episode_file("xs01e02.mkv", 1, 2) && !debrid::is_episode_file("1920x1080.mkv", 1, 2));
    let files = debrid::parse_torrent_files(br#"{"success":true,"data":{"id":5,"files":[
        {"id":0,"name":"Pack/Show.S01E01.mkv","size":10},{"id":1,"name":"Pack/Show.S01E02.mkv","size":11},
        {"id":2,"name":"Pack/info.txt","size":99},{"id":3,"name":"Pack/Extra.bin","mimetype":"video/mp4","size":50}]}}"#);
    let pick = |name: &str, idx, ep| debrid::select_file(&files, name, idx, ep).map(|f| f.id);
    assert_eq!(pick("show.s01e02.MKV", None, None), Some(1));
    assert_eq!(pick("", None, Some((1, 1))), Some(0));
    assert_eq!(pick("", Some(0), Some((4, 9))), None); // never plays the wrong episode
    assert_eq!(pick("", Some(1), None), Some(1));
    assert_eq!(pick("", Some(2), None), None);
    assert_eq!(pick("", None, None), Some(3));
    // What TorBox answered is remembered for this account only, without names or the token.
    let mut known = debrid::Known::parse(b"", "SECRET");
    let key = debrid::known_key(&t, Some((1, 2)));
    assert!(key != debrid::known_key(&t, Some((1, 3))) && known.find(&key).is_none());
    known.set(&key, Some((5, 7)));
    for i in 0..250 { known.set(&format!("k{}", i), Some((i, 0))); }
    assert!(known.items.len() == 200 && known.find(&key).is_none());
    known.set(&key, Some((5, 8)));
    let file = known.to_json();
    assert!(!file.contains("SECRET") && !file.contains("Show"));
    assert_eq!(debrid::Known::parse(file.as_bytes(), "SECRET").find(&key), Some((5, 8)));
    assert_eq!(debrid::Known::parse(file.as_bytes(), "OTHER").find(&key), None);
    known.set(&key, None);
    assert_eq!(known.find(&key), None);
    let auth = debrid::parse_device_auth(br#"{"success":true,"data":{"device_code":"D","code":"123456","verification_url":"https://torbox.app/device","interval":5}}"#).unwrap();
    assert_eq!((auth.user_code.as_str(), auth.url.as_str()), ("123456", "https://torbox.app/device"));
    assert_eq!(debrid::parse_token_result(200, br#"{"success":true,"data":{"access_token":"T"}}"#), debrid::TokenResult::Authorized(String::from("T")));
    assert_eq!(debrid::parse_token_result(400, br#"{"success":false,"detail":"Device code has not been used"}"#), debrid::TokenResult::Pending);
    assert_eq!(debrid::parse_token_result(400, br#"{"success":false,"detail":"Code expired"}"#), debrid::TokenResult::Expired);
    assert_eq!(debrid::parse_token_result(500, b"oops"), debrid::TokenResult::Failed);
    assert_eq!(debrid::parse_cached(br#"{"success":true,"data":[]}"#), Some(vec![]));
    assert_eq!(debrid::parse_cached(br#"{"success":true,"data":{"AB":{"size":7}}}"#), Some(vec![(String::from("ab"), 7)]));
    assert_eq!(debrid::parse_cached(br#"{"success":false,"data":null}"#), None);
    let cfg = debrid::DebridConfig { torbox_token: String::from("SECRET"), resolve_links: false };
    let again = debrid::DebridConfig::from_json(cfg.to_json().as_bytes());
    assert!(again.connected() && !again.ready());

    // 12. QR codes for every size; decoded by tools outside this test.
    for (i, len) in [17usize, 32, 53, 78, 106, 134, 154, 192, 230, 271].iter().enumerate() {
        assert_eq!(qr::QrCode::encode(&"a".repeat(*len)).unwrap().size, 21 + 4 * i);
    }
    assert!(qr::QrCode::encode(&"a".repeat(272)).is_none());
    stdfs::create_dir_all("/work/previews/qr").unwrap();
    for len in [10usize, 30, 50, 75, 100, 130, 150, 190, 225, 270] {
        let text: String = "https://nuvio.test/link?code=".chars().chain("Ab3-9_xZ".chars().cycle()).take(len).collect();
        let code = qr::QrCode::encode(&text).unwrap();
        let mut out = String::new();
        for y in 0..code.size {
            for x in 0..code.size {
                out.push(if code.dark(x, y) { '1' } else { '0' });
            }
            out.push('\n');
        }
        stdfs::write(format!("/work/previews/qr/{}.txt", len), format!("{}\n{}", text, out)).unwrap();
    }

    println!("ALL HOST UNIT TESTS PASSED");
}

fn render_previews() {
    use gpu_soft as gfx; // every screen is also drawn the GPU way and compared
    let mut state = prepare_state();
    let mut images = ImageStore::with_limits(96, 256 * 1024 * 1024);
    seed_images(&mut images, &state);
    let mut fb = vec![0u32; W * H];
    let out = "/work/previews";
    stdfs::create_dir_all(out).expect("create previews");

    // Home (Modern layout): show catalog row focused so 2:3 posters are visible,
    // plus a second preview of the Continue Watching row at scroll origin.
    state.screen = Screen::Home;
    state.home_row = 1;
    state.home_col = 0;
    state.status_line.clear();
    (state.menu_size, state.player_size) = (preview_size(), preview_size());
    if preview_size() > 0 {
        std::fs::create_dir_all(format!("/work/previews/size{}", preview_size())).unwrap();
    }
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/home.png", &fb);
    {
        // Leaving the app, and the screen while the helpers start.
        let mut st = AppState::new();
        st.handle_key(NavKey::Back);
        st.handle_key(NavKey::Back);
        gfx::render_app(&mut fb, &st, &mut images);
        save_png("/work/previews/exit_home.png", &fb);
        let mut st = AppState::new();
        st.onboarding = true;
        st.screen = Screen::Account;
        st.handle_key(NavKey::Back);
        gfx::render_app(&mut fb, &st, &mut images);
        save_png("/work/previews/exit_signin.png", &fb);
        let mut sc = gfx::LoadingScreen::new(None);
        sc.draw(&mut fb, &mut images, 0, "Starting Nuvio.", None);
        sc.draw(&mut fb, &mut images, 2000, "Starting Nuvio.", None);
        save_png("/work/previews/boot.png", &fb);
    }
    println!("rendered /work/previews/home.png");
    state.home_row = 0;
    state.home_col = 0;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/home_continue_watching.png", &fb);
    println!("rendered /work/previews/home_continue_watching.png");
    if state.focused_watching().is_none() {
        state.select_detail(0);
        state.record_progress(2_400_000, 7_200_000, false);
        state.go_home();
        (state.home_row, state.home_col) = (0, 0);
    }
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/cw_card.png", &fb);
    state.toggle_cw_menu();
    state.handle_key(app::NavKey::Down);
    state.handle_key(app::NavKey::Down);
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/cw_menu.png", &fb);
    state.toggle_cw_menu();

    // Discover — 3 dropdown filters + adaptive 2:3 poster grid.
    state.screen = Screen::Discover;
    state.discover_idx = 0;
    state.discover_filter_focus = false;
    state.discover_filter_idx = 0;
    state.status_line.clear();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/discover.png", &fb);
    println!("rendered /work/previews/discover.png");

    // Search with live poster results + controller keyboard.
    state.screen = Screen::Search;
    state.search_query = String::from("a");
    state.search_kb_idx = app::KB_START;
    state.filter_search();
    state.status_line.clear();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/search.png", &fb);
    println!("rendered /work/previews/search.png");

    // Recent searches, full-screen results and its loading state.
    state.search_query.clear();
    state.recent_searches = ["interstellar", "breaking bad", "dune"].iter().map(|s| s.to_string()).collect();
    state.recent_focus = Some(1);
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/search_recent.png", &fb);
    state.recent_focus = None;
    state.search_query = String::from("interstellar");
    state.search_full = true;
    state.search_pending = 3;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/search_loading.png", &fb);
    state.search_pending = 0;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/search_none.png", &fb);
    let row = |t: &str, a: &str, i: Vec<usize>| app::SearchRow { title: t.to_string(), addon: a.to_string(), indices: i, col: 0 };
    state.search_rows = vec![
        row("Popular - Movie", "Cinemeta", vec![0, 1, 2, 3, 4, 5, 6, 7]),
        row("Popular - Series", "Cinemeta", vec![8, 9]),
        row("Search - Movie", "Lists", vec![4, 3, 2]),
    ];
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/search_results.png", &fb);
    state.search_row = 1;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/search_results2.png", &fb);
    state.search_full = false;
    state.search_rows.clear();

    // Account: QR, profile choice, signed in.
    state.screen = Screen::Account;
    state.now = 1_798_056_000;
    state.account_message = String::from("Waiting for approval on your phone.");
    state.account_login = Some(account::LoginSession {
        device_code: String::new(),
        user_code: String::from("ABC123"),
        page: String::from("https://nuvio.tv/link"),
        qr_url: String::from("https://nuvio.tv/link?code=ABC123"),
        nonce: String::new(),
        expires_at: 1_798_056_369,
        interval_sec: 3,
    });
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/account_qr.png", &fb);
    state.account_login = None;
    state.account_signed_in = true;
    state.account_email = String::from("you@example.com");
    state.account_profile_name = String::from("Sam");
    state.account_addons = 6;
    state.account_message = String::from("6 add-ons synced");
    state.account_profiles = [("Sam", 0xFF1E_88E5u32), ("Kids", 0xFFE5_391E), ("Guest", 0xFF43_A047)]
        .iter()
        .enumerate()
        .map(|(i, (n, c))| account::Profile { index: i as u32 + 1, name: n.to_string(), color: *c, avatar: if i == 0 { "https://api.nuvio.tv/storage/v1/object/public/avatars/animals/bram-v1.png".to_string() } else { String::new() }, uses_primary_addons: false, locked: i == 1 })
        .collect();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/account_signed_in.png", &fb);
    if let Ok(bytes) = stdfs::read("/work/previews/yt/av.png") {
        images.seed_from_bytes(&image::card_key(&state.account_profiles[0].avatar), &bytes);
    }
    state.open_profile_picker();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/account_profiles.png", &fb);
    state.account_focus = 1;
    state.pin_open = true;
    state.pin = String::from("12");
    state.pin_key = 4;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/account_pin.png", &fb);
    state.pin_open = false;
    state.account_picking = false;
    state.account_signed_in = false;
    state.onboarding = true;
    state.account_busy = true;
    state.account_message.clear();
    state.anim = 900;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/first_launch.png", &fb);
    state.onboarding = false;
    state.account_signed_in = true;
    state.account_busy = false;
    state.screen = Screen::Home;
    let rows = core::mem::take(&mut state.home_rows);
    state.home_loading = true;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/home_loading.png", &fb);
    state.home_loading = false;
    state.home_rows = rows;
    state.screen = Screen::Account;
    state.account_picking = false;

    // Discover with the catalog menu open.
    let keep = state.metas.len();
    state.screen = Screen::Discover;
    state.set_catalogs(feed::list_catalogs(&sample_store()));
    state.discover_dirty = false;
    state.discover_items = (0..8).collect();
    state.discover_filter_focus = true;
    state.discover_filter_idx = 1;
    state.discover_open = true;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/discover_menu.png", &fb);
    state.discover_open = false;
    state.discover_filter_focus = false;
    state.set_catalogs(Vec::new());
    assert_eq!(state.metas.len(), keep);

    // Detail (MetaDetails): full-screen hero with logo/actions/synopsis/meta.
    state.screen = Screen::Detail;
    state.detail_meta_idx = 0; // Interstellar
    state.detail_section = DetailSection::Hero;
    state.detail_action_idx = 0;
    state.detail_scroll = 0;
    state.status_line.clear();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/detail.png", &fb);
    println!("rendered /work/previews/detail.png");

    // Detail (series, scrolled to Season tabs + Episodes + Cast).
    state.detail_meta_idx = 8; // Breaking Bad
    state.detail_season = 1;
    state.detail_episode_idx = 0;
    state.detail_section = DetailSection::Episodes;
    for (e, (len, day)) in state.metas[8].episodes.iter_mut().zip([(58, "2008-01-20"), (48, "2008-01-27T00:00:00.000Z"), (65, "2008-02-10")]) {
        e.runtime = len;
        e.released = day.into();
    }
    state.detail_scroll = gfx::canvas(state.menu_zoom()).1 - 80;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/detail_series.png", &fb);
    println!("rendered /work/previews/detail_series.png");
    // details arriving: before, on the way and after
    {
        let i = state.detail_meta_idx;
        let full = state.metas[i].clone();
        state.detail_section = DetailSection::Hero;
        state.detail_scroll = 0;
        state.metas[i].director = String::new();
        state.metas[i].trailer = String::new();
        state.metas[i].status = String::new();
        state.metas[i].country = String::new();
        state.anim = 100_000;
        images.hero.idx = None;
        gfx::render_app(&mut fb, &state, &mut images);
        save_png("/work/previews/move_0.png", &fb);
        state.metas[i] = full;
        gfx::render_app(&mut fb, &state, &mut images);
        for (n, ms) in [(1, 160), (2, 320), (3, 2000)] {
            state.anim = 100_000 + ms;
            images.hero.moving = false;
            gfx::render_app(&mut fb, &state, &mut images);
            save_png(&format!("/work/previews/move_{}.png", n), &fb);
        }
        assert!(!images.hero.moving);
        state.anim = 0;
    }
    state.detail_section = DetailSection::Tabs;
    state.detail_scroll = gfx::canvas(state.menu_zoom()).1 + 640;
    state.detail_tab = 1;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/detail_more.png", &fb);
    state.detail_section = DetailSection::Cast;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/detail_cast.png", &fb);
    person_page(&mut fb, &mut images);
    state.trailer_open = true;
    state.metas[state.detail_meta_idx].trailer = String::from("HhesaQXLuRY");
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/trailer.png", &fb);
    state.trailer_open = false;
    {
        let keep = state.screen;
        state.library.items = state.metas.iter().take(9).enumerate().map(|(i, m)| share::SavedItem {
            id: m.id.clone(), kind: String::from(m.media_type.api_str()), name: m.name.clone(), poster: m.poster.clone(),
            release: format!("{}", m.year), added: 100 - i as i64, ..Default::default()
        }).collect();
        state.focus_screen(Screen::Library);
        gfx::render_app(&mut fb, &state, &mut images);
        save_png("/work/previews/library.png", &fb);
        state.library.items.clear();
        state.sidebar_focused = true;
        gfx::render_app(&mut fb, &state, &mut images);
        save_png("/work/previews/library_empty.png", &fb);
        state.sidebar_focused = false;
        state.screen = keep;
    }

    // Streams (StreamScreen): left logo/info + right source list sorted SIZE DESC.
    state.screen = Screen::Streams;
    state.streams = sample_streams();
    streams::sort_streams(&mut state.streams, state.sort_order);
    state.stream_idx = 0;
    state.stream_filter_idx = 0;
    state.loading = false;
    state.status_line.clear();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/detail_streams.png", &fb);
    println!("rendered /work/previews/detail_streams.png");
    state.sort_menu = Some(1);
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/sources_sort.png", &fb);
    state.sort_menu = None;
    own_text_previews(&mut fb, &mut state, &mut images);
    let title = core::mem::replace(&mut state.streams[0].title, String::from("The.Lord.of.the.Rings.The.Fellowship.of.the.Ring.2001.EXTENDED.2160p.UHD.BluRay.REMUX.DV.HDR10.HEVC.TrueHD.7.1.Atmos-GROUPNAME.mkv"));
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/detail_streams_long.png", &fb);
    state.streams[0].title = title;

    // Add-ons manager with manifest logos (Torrentio/OpenSubtitles) + fallback tiles.
    state.screen = Screen::Addons;
    state.status_line.clear();
    for (at, name) in [(state.addons.len(), "addons_end"), (0, "addons")] {
        state.addons_focus = at;
        gfx::render_app(&mut fb, &state, &mut images);
        save_png(&format!("/work/previews/{}.png", name), &fb);
    }
    println!("rendered /work/previews/addons.png");

    state.addon_input_mode = true;
    state.addon_url_input = String::from("https://v3-cinemeta.strem.io/manifest.json");
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/addon_input.png", &fb);
    state.addon_shift = app::ShiftState::Lock;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/addon_input_caps.png", &fb);
    state.addon_shift = app::ShiftState::Off;
    state.addon_input_mode = false;

    // Films on a drive: folder with films, no drive, loading.
    state.screen = Screen::Files;
    state.files.path = String::from("/mnt/usb0/Films");
    let film = |n: &str, d: bool, s: u64| files::FileItem { name: String::from(n), dir: d, size: s };
    state.files.result(Ok(files::Listing { more: false, items: vec![
        film("Series", true, 0), film("Old films", true, 0),
        film("Interstellar.2014.2160p.UHD.BluRay.REMUX.HDR.HEVC.TrueHD.7.1.Atmos-GROUP.mkv", false, 102_682_361_361),
        film("The Matrix (1999).mp4", false, 14_500_000_000), film("Holiday 2.m4v", false, 734_003_200), film("Holiday 10.m4v", false, 34_003_200),
        film("A very long name that goes on and on and on because someone put every single detail about the film in it, twice, and then some more.mkv", false, 9_000_000_000),
    ] }));
    state.files.idx = 3;
    for (n, pos, dur, end) in [(2usize, 0i64, 1i64, true), (4, 3_000_000, 10_140_000, false)] {
        let key = state.files.key(&state.files.items[n]);
        state.files.playing = Some(key);
        state.files.record(pos, dur, end);
    }
    state.files.playing = None;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/files.png", &fb);
    state.files.open("");
    state.files.result(Ok(files::Listing { more: false, items: Vec::new() }));
    state.sidebar_focused = true;
    state.sidebar_idx = 4;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/files_none.png", &fb);
    state.sidebar_focused = false;

    // Built-in Usenet setup.
    state.screen = Screen::UsenetSetup;
    state.usenet_focus = 5;
    state.status_line.clear();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/usenet_setup.png", &fb);
    println!("rendered /work/previews/usenet_setup.png");

    state.screen = Screen::Home;
    state.update_latest = String::from("0.99.0");
    state.update_news = app::release_news(include_str!("sample_notes.md"));
    for (open, focus, info, name) in [(1000, 0, false, "home_update"), (1000, 2, false, "home_update_close"), (1000, 1, false, "home_update_get"), (250, 0, false, "home_update_slide"), (1000, 1, true, "home_update_info")] {
        (state.update_open, state.update_focus, state.update_info) = (open, focus, info);
        gfx::render_app(&mut fb, &state, &mut images);
        save_png(&format!("/work/previews/{}.png", name), &fb);
    }
    for (stage, name) in [(app::UpdateStage::Working(42), "home_update_load"), (app::UpdateStage::Ready, "home_update_ready"), (app::UpdateStage::Failed("The download is damaged or not genuine. Nothing was changed."), "home_update_failed")] {
        (state.update_open, state.update_focus, state.update_info, state.update_stage) = (1000, 1, true, stage);
        gfx::render_app(&mut fb, &state, &mut images);
        save_png(&format!("/work/previews/{}.png", name), &fb);
    }
    state.update_stage = app::UpdateStage::Idle;
    (state.update_open, state.update_focus, state.update_info) = (0, 0, false);
    state.whats_new = true;
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/home_whats_new.png", &fb);
    state.whats_new = false;
    state.update_latest.clear();

    // Settings: Appearance, then the subtitle rows with their live preview.
    state.screen = Screen::Settings;
    state.settings_category = app::SettingsCategory::Appearance;
    state.settings_focus = 1;
    state.status_line.clear();
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/settings.png", &fb);
    println!("rendered /work/previews/settings.png");
    assert!(state.open_setting(app::SettingId::SubSize));
    let plain = state.sub_style;
    for size in [100, 200] {
        state.sub_style = plain.with_preset(subtitles::SubtitleSize(size));
        gfx::render_app(&mut fb, &state, &mut images);
        save_png(&format!("/work/previews/settings_subtitles_{}.png", size), &fb);
    }
    // A font with other letters shows at once that it is used, also in the 4K menus.
    let own = stdfs::read("/work/pkg/assets/inter_regular.ttf").unwrap();
    assert!(!font::set_own(own[..own.len() / 2].to_vec()) && !font::set_own(vec![7; 5000]) && !font::set_own(b"OTTO".to_vec()));
    let wide = |t: &str| { font::use_own(true); let w = gfx::text_px(t, 48.0); font::use_own(false); w };
    let normal = gfx::text_px("Subtitles", 48.0);
    if let Ok(other) = stdfs::read(std::env::var("OWN_FONT").unwrap_or_default()) {
        assert!(font::set_own(other));
        assert!(wide("Subtitles") != normal && gfx::text_px("Subtitles", 48.0) == normal);
        let mut film = vec![0xFF30_4050u32; gfx::WIDTH * gfx::HEIGHT];
        gfx::render_subtitle(&mut film, "\u{645}\u{631}\u{62D}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}\u{60C} \u{644}\u{627} \u{62A}\u{630}\u{647}\u{628} 2026!\nHello world", &state.sub_style.with_preset(subtitles::SubtitleSize(200)), 400);
        save_png("/work/previews/own_font_film.png", &film);
    } else {
        assert!(font::set_own(own));
        println!("OWN_FONT is not set: only Inter was tried");
    }
    state.sub_style.set_box(50);
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/settings_subtitles_own_font.png", &fb);
    assert!(font::set_own(Vec::new()) && wide("Subtitles") == normal);
    state.sub_style = plain;
    settings_pictures(&mut fb, &mut state, &mut images);
    state.debrid_dialog = true;
    state.debrid_message = String::from("Waiting for approval...");
    state.debrid_auth = Some(debrid::DeviceAuth {
        device_code: String::new(),
        user_code: String::from("482913"),
        url: String::from("https://torbox.app/devices?code=482913"),
        interval_sec: 5,
    });
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/torbox_dialog.png", &fb);
    state.debrid_auth = None;
    state.debrid_dialog = false;
    // Every reason the player gives must fit in the message box.
    let mut cut = 0;
    for part in include_str!("../../pkg/nuvio_engine.c").split('"').filter(|t| t.ends_with("ry another one.") || t.ends_with("ry again.")) {
        let msg = format!("Could not play this source: {}", part.replace("%s", "mpeg2video"));
        if !gfx::toast_fits(&msg) {
            println!("TOO LONG {}", msg);
            cut += 1;
        }
    }
    assert_eq!(cut, 0, "messages are cut off");
    println!("PASS player messages fit");
    state.toast = String::from("This source is not ready on TorBox. Try another one.");
    gfx::render_app(&mut fb, &state, &mut images);
    save_png("/work/previews/toast.png", &fb);
    state.toast.clear();

    // Player OSD + Netflix subtitle preview over a real backdrop.
    let hero = &state.metas[0].clone();
    gfx::set_zoom(state.player_zoom());
    gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    let style = subtitles::SubtitleStyle::netflix_default();
    let osd = gfx::PlayerOsd {
        title: "Interstellar",
        subtitle: "4K REMUX DV · DOLBY VISION",
        paused: false,
        progress: 0.42,
        position_text: "00:42:16",
        duration_text: "02:49:00",
        osd_visible: true,
        subtitle_text: "Do not go gentle\ninto that good night.",
        sub_style: &style,
        audio_label: "English",
        sub_label: "Off",
        spinner: None,
        stuck: false,
        scrubbing: false,
        chapters: true,
        list_open: false,
        preview: None,
        row: false,
    };
    gfx::render_player_overlay(&mut fb, &osd);
    gfx::render_player_clock(&mut fb, "21:14", "23:40");
    save_png("/work/previews/player_osd.png", &fb);
    {
        // The info screen, and the line with measurements.
        let mut meter = info::Meter::default();
        let start = info::Stats { net_bytes: 5_000_000, file_bytes: 92_464_000_000, ahead_bytes: 0, dropped: 4, buffer_ms: 9000, full: 0, kbps: 61_480, fps_milli: 23_976, width: 3840, height: 2160, bits: 10, dv_profile: 7, hdr_file: 16, hdr_out: 1, hardware: 1 };
        meter.step(&start, 1000);
        meter.step(&info::Stats { net_bytes: 5_000_000 + 14_750_000, buffer_ms: 3_200, full: 1, ahead_bytes: 292_030_000, ..start }, 2000);
        let words = |m: &info::Meter| m.line(false).iter().map(|i| format!("{} {}{}", i.label, i.value, if i.bad { "!" } else { "" })).collect::<Vec<_>>().join(" | ");
        assert_eq!(words(&meter), "DROPPED 0 | BITRATE 61.4 Mb/s | NET 118 Mb/s | BUFFER 41 s");
        let line = meter.line(false);
        gfx::render_stats(&mut fb, &line);
        save_png("/work/previews/player_osd_stats.png", &fb);
        meter.step(&info::Stats { net_bytes: 5_000_000 + 14_750_000, dropped: 6, buffer_ms: 1200, kbps: 0, ..start }, 3000);
        assert_eq!(words(&meter), "DROPPED 2! | NET 59.0 Mb/s | BUFFER 1 s!");
        // Not known (yet), and a helper that started again: no made-up number.
        meter.step(&info::Stats { net_bytes: -1, ..start }, 4000);
        assert!(!words(&meter).contains("NET"));
        meter.step(&info::Stats { net_bytes: 9_000_000, ..start }, 5000);
        meter.step(&info::Stats { net_bytes: 1_000_000, ..start }, 6000);
        assert!(!words(&meter).contains("NET"));
        let source = info::Source { addon: "TORRENTIO".into(), file: "Dune.2021.2160p.BluRay.REMUX.HEVC.DTS-HD.MA.TrueHD.7.1.Atmos-FGT.mkv".into(), drive: false };
        let audio = info::Track { format: "Dolby TrueHD 7.1 + Atmos".into(), language: "English".into(), name: String::new(), khz: 48 };
        let sub = info::Track { format: "PGS".into(), language: "English".into(), name: "SDH".into(), khz: 0 };
        let all = info::sections(&source, "hevc", &start, 9_326_000, Some(&audio), "Dolby Digital 5.1 (converted)", Some(&sub));
        assert_eq!(all.iter().map(|s| s.title).collect::<Vec<_>>(), ["SOURCE", "VIDEO", "FILE", "AUDIO", "SUBTITLES"]);
        assert_eq!(all[1].items[3].value, "Dolby Vision 7, shown as HDR10");
        assert_eq!(all[2].items.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["86.1 GB", "79.3 Mb/s"]);
        assert_eq!(all[3].items[3].value, "Dolby Digital 5.1");
        assert_eq!(info::sections(&info::Source::default(), "h264", &info::Stats::default(), 0, None, "", None).len(), 1);
        for zoom in [100, 150] {
            gfx::set_zoom(zoom);
            fb.fill(0);
            gfx::render_info(&mut fb, "Dune", &all, true);
            gfx::render_stats(&mut fb, &line);
            save_png(&format!("/work/previews/player_info_{}.png", zoom), &fb);
            gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
            gfx::render_player_overlay(&mut fb, &gfx::PlayerOsd { audio_label: "Portuguese (Brazil)", sub_label: "Portuguese (Brazil)", paused: true, ..osd });
            save_png(&format!("/work/previews/player_osd_{}.png", zoom), &fb);
        }
        gfx::set_zoom(state.player_zoom());
    }
    for size in [80, 100, 150, 200] {
        gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
        let style = style.with_preset(subtitles::SubtitleSize(size));
        gfx::render_player_overlay(&mut fb, &gfx::PlayerOsd { osd_visible: false, sub_style: &style, subtitle_text: "This is how a long line of subtitles looks on the screen.\nAnd this is the second one.", ..osd });
        save_png(&format!("/work/previews/subtitle_{}.png", size), &fb);
    }
    gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    let lines = ["\u{0645}\u{0631}\u{062D}\u{0628}\u{0627}\u{060C} \u{0643}\u{064A}\u{0641} \u{062D}\u{0627}\u{0644}\u{0643}\u{061F}", "\u{0648}\u{0635}\u{0644}\u{062A} \u{0627}\u{0644}\u{0633}\u{0627}\u{0639}\u{0629} 10:30 \u{0625}\u{0644}\u{0649} New York (\u{0623}\u{0645}\u{0633}).", "\u{0644}\u{0627} \u{0623}\u{0639}\u{0631}\u{0641}!", "\u{06CC}\u{06C1} \u{0627}\u{0631}\u{062F}\u{0648} \u{06C1}\u{06D2}", "He said \u{0634}\u{0643}\u{0631}\u{0627} to me \u{266A} Singing \u{266B} \u{266C} \u{2669} \u{266D} \u{266F}"];
    gfx::render_subtitle(&mut fb, &lines.join("\n"), &style, 200);
    save_png("/work/previews/arabic.png", &fb);
    gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    {
        let p = theme::Palette::for_theme(state.theme, state.oled_true_black);
        gfx::render_skip_button(&mut fb, "Skip Intro", None, false, &p);
        save_png("/work/previews/skip_osd.png", &fb);
        gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
        gfx::render_skip_button(&mut fb, "Skip Intro", Some(0.6), true, &p);
        save_png("/work/previews/skip.png", &fb);
    }
    // The next episode card: alone in the corner, and above the open controls.
    {
        let p = theme::Palette::for_theme(state.theme, state.oled_true_black);
        let picture = image::Texture::new(320, 180, (0..320 * 180).map(|i| 0xFF00_0000 | ((i % 320 * 255 / 320) << 16) | ((i / 320 * 255 / 180) << 8) | 0x60).collect());
        images.insert("test:next", picture);
        let style = subtitles::SubtitleStyle::netflix_default();
        for (name, zoom, controls, status) in [("alone", 100, false, ""), ("countdown", 100, false, "Playing in 3s"), ("controls", 100, true, ""), ("large", 150, true, "Playing in 2s")] {
            gfx::set_zoom(zoom);
            gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
            if controls {
                gfx::render_player_overlay(&mut fb, &gfx::PlayerOsd { subtitle_text: "", ..osd });
                gfx::render_player_clock(&mut fb, "9:14 PM", "11:40 PM");
            }
            gfx::render_next_card(&mut fb, &images, "S1 E2 \u{2022} Mother of Invention and a very long title that goes on and on", "test:next", status, controls, &p);
            gfx::render_subtitle(&mut fb, "Subtitles stay above the card\nwhile it is up.", &style, gfx::next_card_clearance(controls));
            save_png(&format!("/work/previews/next_{}.png", name), &fb);
        }
        gfx::set_zoom(state.player_zoom());
        gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    }
    println!("rendered /work/previews/player_osd.png");
    {
        let keep = state.screen;
        let list = state.streams.clone();
        state.screen = Screen::Streams;
        state.begin_sources(["USENET", "LOCALNNTP", "TORRENTIO", "COMET", "MEDIAFUSION", "LOCAL"].iter().map(|s| s.to_string()).collect());
        state.anim = 640;
        gfx::render_app(&mut fb, &state, &mut images);
        save_png("/work/previews/sources_loading.png", &fb);
        state.source_result(2, Some(list));
        state.source_result(1, None);
        state.stream_filter_idx = 0;
        gfx::render_app(&mut fb, &state, &mut images);
        save_png("/work/previews/sources_partial.png", &fb);
        state.stream_filter_idx = 5;
        gfx::render_app(&mut fb, &state, &mut images);
        save_png("/work/previews/sources_scrolled.png", &fb);
        state.screen = keep;
    }
    gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    let all: Vec<(i64, String)> = ["Prologue", "The Farm", "", "A very long name of a chapter that does not fit in one line of the list", "Docking", "Tesseract", "Epilogue"].iter().cycle().take(23).enumerate().map(|(i, s)| (i as i64 * 431_000, String::from(*s))).collect();
    for zoom in [80, 100, 150] {
        gfx::set_zoom(zoom);
        gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
        gfx::render_player_overlay(&mut fb, &gfx::PlayerOsd { list_open: true, ..osd });
        gfx::render_chapters(&mut fb, &all[..if zoom == 80 { 5 } else { 23 }], 2_536_000, 10_140_000, if zoom == 100 { 5 } else if zoom == 80 { 0 } else { 22 }, &theme::Palette::for_theme(state.theme, false));
        save_png(&format!("/work/previews/chapters_{}.png", zoom), &fb);
    }
    gfx::set_zoom(state.player_zoom());
    gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
    let seeking = gfx::PlayerOsd {
        position_text: "1:12:40",
        progress: 0.62,
        spinner: Some(700),
        scrubbing: true,
        subtitle_text: "This is a long line that used to be cut off at the edge of the screen but now it continues\non the next one.",
        ..osd
    };
    gfx::render_player_overlay(&mut fb, &seeking);
    save_png("/work/previews/player_seeking.png", &fb);
    // A picture over the bar: wide film, old shape, the one before, none yet, and at both ends.
    let shape = |w: u32, h: u32| image::Texture::new(w, h, (0..w * h).map(|i| 0xFF00_0000 | ((i % w * 255 / w) << 16) | ((i / w * 255 / h) << 8) | 0x60).collect());
    for (name, (w, h), here, at) in [("wide", (480, 200), true, 0.62), ("old", (360, 270), true, 0.0), ("before", (480, 270), false, 1.0), ("none", (0, 0), false, 0.3)] {
        for zoom in [80, 100, 150] {
            gfx::set_zoom(zoom);
            gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
            let picture = shape(w, h);
            gfx::render_player_overlay(&mut fb, &gfx::PlayerOsd { position_text: "1:12:40", progress: at, scrubbing: true, subtitle_text: "", preview: Some(gfx::Preview { picture: &picture, here }), ..osd });
            if zoom == 100 {
                save_png(&format!("/work/previews/player_preview_{}.png", name), &fb);
            }
        }
    }
    row_test::motion();
    for zoom in [100, 150] {
        gfx::set_zoom(zoom);
        row_test::pictures(&format!("{}", zoom), |fb, under| {
            gfx::render_still_bg(fb, &mut images, &hero.background, &hero.id);
            gpu_soft::over(fb, under);
            gfx::render_player_overlay(fb, &gfx::PlayerOsd { scrubbing: true, row: true, subtitle_text: "", ..osd });
        });
    }
    gfx::set_zoom(state.player_zoom());
    let mut ls = gfx::LoadingScreen::new(Some(hero));
    ls.draw(&mut fb, &mut images, 0, "Preparing stream.", None);
    ls.draw(&mut fb, &mut images, 1500, "Preparing stream.", None);
    save_png("/work/previews/player_loading.png", &fb);
    ls.draw(&mut fb, &mut images, 2500, "Buffering.", Some(0.45));
    save_png("/work/previews/player_buffering.png", &fb);

    // The layer over a picture, mixed the way the console does it.
    let pal = theme::Palette::for_theme(state.theme, state.oled_true_black);
    let mut shot = |name: &str, p: &panel::Panel, line: &str| {
        let mut layer = vec![0u32; W * H];
        gfx::render_track_panel(&mut layer, p, &pal);
        if !line.is_empty() {
            gfx::render_subtitle(&mut layer, line, &p.look.style(), if p.placing() { p.look.style().bottom_margin_px as usize } else { 30 });
        }
        gfx::render_still_bg(&mut fb, &mut images, &hero.background, &hero.id);
        for (d, s) in fb.iter_mut().zip(&layer) {
            let a = s >> 24;
            let mix = |sh: u32| (((s >> sh) & 255) * a + ((*d >> sh) & 255) * (255 - a)) / 255;
            *d = 0xFF00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0);
        }
        save_png(name, &fb);
    };
    let mut p = sample_panel();
    p.output = 3;
    p.open(1, 12);
    p.audio_row = 1;
    shot("/work/previews/player_tracks.png", &p, "");
    p.tab = panel::Tab::Subtitles;
    p.open(1, 12);
    shot("/work/previews/player_subtitles.png", &p, "This is how the subtitles look.");
    p.sub_sel = 11;
    p.col = 2;
    p.plus = true;
    shot("/work/previews/player_subtitles2.png", &p, "");
    p.sub_sel = 12;
    for (i, s) in [autosync::State::Working, autosync::State::Synced, autosync::State::NotNeeded, autosync::State::NoFit, autosync::State::NoReference, autosync::State::Failed].iter().enumerate() {
        p.sync = Some(*s);
        p.clock = 700;
        shot(&format!("/work/previews/auto_sync_{}.png", i), &p, "This is how the subtitles look.");
    }
    for (i, (font, look)) in [
        ("", panel::Look { outline: 3, shadow: 0, weight: 2, color: 1, ..panel::Look::NORMAL }),
        ("serif", panel::Look { weight: 2, background: 70, box_color: 4, round: 24, ..panel::Look::NORMAL }),
        ("mono", panel::Look { opacity: 50, outline: 2, place: 45, ..panel::Look::NORMAL }),
        ("", panel::Look { shadow_size: 6, shadow: 60, weight: 0, size: subtitles::SubtitleSize(150), ..panel::Look::NORMAL }),
    ].iter().enumerate() {
        font::set_own(panel::FONTS.iter().find(|f| f.0 == *font).map_or(Vec::new(), |f| f.2.to_vec()));
        p.font = (*font).into();
        p.look = *look;
        p.control_row = [7, 9, 6, 0][i];
        shot(&format!("/work/previews/subtitle_look_{}.png", i), &p, "This is how the subtitles look.\nAnd a second line.");
    }
    font::set_own(Vec::new());
}

/// Everything about how subtitles look: the values, saving, the normal look, and drawing.
fn subtitle_looks() {
    use panel::{Control, Look};
    // As before this could be changed.
    let was = subtitles::SubtitleStyle::netflix_default();
    assert_eq!(Look::NORMAL.style(), was);
    assert_eq!((was.bottom_margin_px, subtitles::bottom_px(0), subtitles::bottom_px(subtitles::PLACE_MAX)), (98, 0, 380));
    assert!((1..=70).all(|p| subtitles::bottom_px(p) >= subtitles::bottom_px(p - 1)));
    // To both ends, and saved and read again at every step.
    let mut st = AppState::new();
    for up in [1, -1] {
        for _ in 0..12 {
            for c in [Control::Size, Control::Color, Control::Background, Control::Shadow, Control::Weight, Control::Opacity, Control::Place, Control::Outline, Control::OutlineColor, Control::BoxColor, Control::Round, Control::ShadowSize, Control::Hdr] {
                let mut l = st.subtitle_look();
                l.change(c, up);
                assert!(!l.value(c).is_empty());
                st.set_subtitle_look(l);
            }
            let mut other = AppState::new();
            other.apply_settings_json(st.settings_to_json().as_bytes());
            assert_eq!((other.subtitle_look(), other.sub_style), (st.subtitle_look(), st.sub_style));
        }
    }
    // Settings from before, broken ones, and none.
    st.apply_settings_json(br#"{"sub_box":true,"sub_shadow":false,"sub_color":2}"#);
    let l = st.subtitle_look();
    assert_eq!((l.background, l.shadow, l.color, l.weight, l.place), (60, 0, 2, 1, subtitles::PLACE_NORMAL));
    st.apply_settings_json(br#"{"sub_weight":9,"sub_opacity":0,"sub_place":999,"sub_outline":77,"sub_shadow_size":0,"sub_box_round":500,"sub_hdr":4000}"#);
    let l = st.subtitle_look();
    assert_eq!((l.weight, l.opacity, l.place, l.outline, l.shadow_size, l.round, l.hdr), (1, 10, subtitles::PLACE_NORMAL, 0, 1, 8, 100));
    // Reset, also the font.
    st.sub_font = "serif".into();
    st.activate_setting(app::SettingId::SubReset);
    assert!(st.subtitle_look() == Look::NORMAL && st.sub_font.is_empty() && st.font_load);
    let mut p = sample_panel();
    p.fonts = vec!["x.ttf".into()];
    p.open(1, 12);
    p.tab = panel::Tab::Subtitles;
    p.open(1, 12);
    p.col = 2;
    p.plus = true;
    let mut go = |p: &mut panel::Panel, c: Control, n: usize| {
        p.control_row = p.controls().iter().position(|x| *x == c).unwrap();
        for _ in 0..n { assert_eq!(p.key(NavKey::Select, false), panel::Act::Changed(c)); assert_eq!(p.controls()[p.control_row], c); }
    };
    go(&mut p, Control::Font, 3);
    assert_eq!((p.font.as_str(), p.value(Control::Font).as_str(), p.value(Control::Reset).as_str()), ("x.ttf", "x", "Changed"));
    go(&mut p, Control::Outline, 9);
    assert!(p.controls().contains(&Control::OutlineColor) && p.look.outline == 5);
    p.plus = false;
    go(&mut p, Control::Outline, 9);
    assert!(!p.controls().contains(&Control::OutlineColor));
    go(&mut p, Control::Place, 1);
    assert!(p.placing());
    go(&mut p, Control::Reset, 1);
    assert!(p.look == Look::NORMAL && p.font.is_empty() && !p.placing());
    // HDR: 100 changes nothing, 0 leaves 30 percent.
    assert_eq!((was.dimmed(100), was.dimmed(0).color_rgba), (was, 0xFF4D_4D4D));
    // Drawn: opacity is right in the middle of a letter, nothing falls outside at any place and size.
    for (opacity, want) in [(100, 255), (50, 127), (10, 25)] {
        let mut fb = vec![0u32; W * H];
        gfx::render_subtitle(&mut fb, "MMMM", &Look { opacity, outline: 3, ..Look::NORMAL }.style(), 98);
        let most = fb.iter().map(|p| p >> 24).max().unwrap();
        assert_eq!(most, want, "{}", opacity);
        assert!(opacity == 100 || fb.iter().all(|p| p >> 24 <= want));
    }
    for place in [0, 25, 70] {
        for size in [50, 200] {
            for opacity in [50, 100] {
                let mut fb = vec![0u32; W * H];
                let s = Look { place, size: subtitles::SubtitleSize(size), opacity, outline: 5, background: 50, shadow_size: 8, ..Look::NORMAL }.style();
                for text in ["One line", "A long line that has to be cut into more than one because it is too wide for any screen at this size\nand another\nand one more\nand the last"] {
                    gfx::render_subtitle(&mut fb, text, &s, s.bottom_margin_px as usize);
                }
            }
        }
    }
    // Auto sync is on unless turned off, and the tolerance only shows with it.
    let mut st = AppState::new();
    let rows = st.settings_rows().len();
    assert!(st.auto_sync && autosync::TOLERANCES[st.sync_tolerance] == 300);
    st.activate_setting(app::SettingId::SyncTolerance);
    st.activate_setting(app::SettingId::AutoSync);
    let mut other = AppState::new();
    other.apply_settings_json(st.settings_to_json().as_bytes());
    assert!(!other.auto_sync && other.sync_tolerance == 4 && other.settings_rows().len() <= rows);
    other.apply_settings_json(br#"{"sync_tolerance":77}"#);
    assert!(other.auto_sync && other.sync_tolerance == 3);
    autosync_test::all();
    println!("PASS subtitle looks");
}

fn sample_panel() -> panel::Panel {
    let t = |id, lang: &str, title: &str, meta: &str, badge, forced| panel::Track { id, lang: lang.into(), title: title.into(), meta: meta.into(), badge, forced, picture: badge == "PGS" };
    let audio = vec![
        t(1, "English", "Surround 7.1 Atmos", "Dolby TrueHD 7.1 | 48 kHz", "", false),
        t(2, "English", "Commentary by the director and the cast, recorded in 2004 for the extended edition", "Dolby Digital Stereo | 48 kHz", "", false),
        t(3, "French", "", "Dolby Digital 5.1 | 48 kHz", "", false),
        t(4, "", "", "DTS 5.1 | 48 kHz", "", false),
        t(5, "Japanese", "", "AAC Stereo | 48 kHz", "", false),
    ];
    let mut subs = vec![
        t(10, "English", "", "", "PGS", true),
        t(11, "English", "SDH", "", "PGS", false),
        t(12, "English", "Full subtitles with a long name", "", "SRT", false),
        t(13, "Dutch", "", "", "PGS", false),
        t(14, "", "", "", "SRT", false),
    ];
    for (i, l) in ["Arabic", "Chinese", "Danish", "Finnish", "French", "German", "Greek", "Hebrew", "Spanish"].iter().enumerate() {
        subs.push(t(20 + i as i32, l, "", "", "PGS", false));
    }
    let look = panel::Look::NORMAL;
    panel::Panel::new(audio, subs, "English", 0, 0, look)
}

fn track_panel() {
    use panel::{Act, Control, Tab};
    let mut p = sample_panel();
    let k = |p: &mut panel::Panel, keys: &[NavKey]| keys.iter().fold(Act::None, |_, k| p.key(*k, false));
    use NavKey::*;
    p.open(1, -1);
    assert_eq!((p.tab, p.langs[1].name.as_str(), p.langs[1].count, p.langs.last().unwrap().name.as_str()), (Tab::Audio, "English", 3, ""));
    assert_eq!(k(&mut p, &[Down, Down, Select]), Act::Audio(3));
    // Stereo has no delay; passthrough does.
    assert_eq!(p.controls().len(), 1);
    assert_eq!(k(&mut p, &[Right, Right, Select]), Act::Changed(Control::Output));
    assert_eq!((p.output, p.controls().len()), (1, 2));
    assert_eq!(k(&mut p, &[Down, Select, Select]), Act::Changed(Control::ReceiverDelay));
    assert_eq!(p.receiver_ms, 40);
    // Subtitles: English has three, so Cross opens the list; Dutch has one.
    k(&mut p, &[NextPage]);
    assert_eq!((p.tab, p.col, p.lang_row), (Tab::Subtitles, 0, 1));
    assert_eq!(k(&mut p, &[Select, Down, Select]), Act::Subtitle(11));
    assert_eq!(p.controls().len(), 1); // pictures
    assert_eq!(k(&mut p, &[Down, Select]), Act::Subtitle(12));
    assert_eq!(k(&mut p, &[Right, Select, Select]), Act::Changed(Control::SubtitleDelay));
    assert_eq!((p.sub_ms, p.value(Control::SubtitleDelay).as_str()), (-200, "-0.2 s"));
    assert_eq!(k(&mut p, &[Down, Right, Select]), Act::Changed(Control::Size));
    assert_eq!((p.look.size.0, p.look.style().font_size_1080p), (110, 52));
    // Opened again: on the track that plays, in the tab used last.
    p.open(3, 12);
    assert_eq!((p.tab, p.col, p.sub_row), (Tab::Subtitles, 1, 2));
    assert_eq!(k(&mut p, &[Left, Up, Select]), Act::Subtitle(-1));
    assert_eq!(k(&mut p, &[Up, Left]), Act::None);
    assert_eq!((p.on_tabs, p.tab), (true, Tab::Audio));
    assert_eq!(k(&mut p, &[Back]), Act::Close);
    // Any buttons in any order must be safe.
    let all = [Up, Down, Left, Right, Select, PrevPage, NextPage];
    let mut n = 7u32;
    for _ in 0..200_000 {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        p.key(all[(n >> 16) as usize % all.len()], n & 64 != 0);
    }
    let mut empty = panel::Panel::new(vec![], vec![], "", 0, 0, p.look);
    empty.open(-1, -1);
    for _ in 0..20_000 {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        empty.key(all[(n >> 16) as usize % all.len()], false);
    }
    println!("PASS audio & subtitles screen");
}

const OWN_AIO: (&str, &str) = ("\u{26A1} 2160p \u{2022} AIOStreams", "\u{1F3AC} Big Buck Bunny (2008)\n\u{1F3A5} BluRay REMUX \u{1F39E}\u{FE0F} HEVC \u{1F4FA} DV \u{2022} HDR\n\u{1F3A7} TrueHD \u{2022} Atmos \u{1F50A} 7.1 \u{1F5E3}\u{FE0F} \u{1F1EC}\u{1F1E7} / \u{1F1E9}\u{1F1EA}\n\u{1F4DD} \u{1F1EC}\u{1F1E7} / \u{1F1EB}\u{1F1F7} / \u{1F1EA}\u{1F1F8}\n\u{1F4E6} 58.1 GB \u{1F4CA} 61 Mbps \u{26A1} Ready (TB)");
const OWN_TORRENTIO: (&str, &str) = ("Torrentio\n4k DV | HDR", "Big.Buck.Bunny.2008.2160p.mkv\n\u{1F464} 120 \u{1F4BE} 58.12 GB \u{2699}\u{FE0F} SomeTracker\nMulti Audio / \u{1F1E7}\u{1F1F7} / \u{1F1EA}\u{1F1F8} / \u{1F1EE}\u{1F1F3}");
const OWN_LONG: (&str, &str) = ("\u{1F4CB} Very detailed formatter", "\u{1F3AC} Big Buck Bunny (2008)\n\u{1F4C1} Big.Buck.Bunny.2008.2160p.UHD.BluRay.REMUX.DV.HDR10.HEVC.TrueHD.7.1.Atmos-GROUP.With.A.Very.Long.Name.That.Does.Not.End.Soon.mkv\n\u{1F3A5} BluRay REMUX\n\u{1F39E}\u{FE0F} HEVC 10bit\n\u{1F4FA} Dolby Vision \u{2022} HDR10\n\u{1F3A7} TrueHD Atmos\n\u{1F50A} 7.1\n\u{1F5E3}\u{FE0F} \u{1F1EC}\u{1F1E7} / \u{1F1E9}\u{1F1EA} / \u{1F1EB}\u{1F1F7}\n\u{1F4DD} \u{1F1EC}\u{1F1E7} / \u{1F1EA}\u{1F1F8}\n\n\u{1F4E6} 58.1 GB\n\u{1F4CA} 61 Mbps\n\u{23F1}\u{FE0F} 9m:56s\n\u{1F3F7}\u{FE0F} GROUP\n\u{26A1} Ready (TB)\n\u{1F50D} SomeIndex");
const OWN_SHORT: (&str, &str) = ("AIOStreams", "\u{26A1} 720p \u{1F4E6} 700 MB");

fn own_about(t: (&str, &str)) -> String {
    format!("{}\u{1}{}", t.0, t.1)
}

fn own_text_previews(fb: &mut [u32], state: &mut app::AppState, images: &mut image::ImageStore) {
    let keep = (state.streams.clone(), state.stream_idx, state.stream_pinned.clone(), state.menu_size);
    let many = |kinds: &[(&str, &str)]| -> Vec<streams::StreamEntry> {
        (0..10).map(|i| {
            let mut s = keep.0[i % keep.0.len()].clone();
            s.about = own_about(kinds[i % kinds.len()]);
            s.url = format!("https://example.invalid/{}.mkv", i);
            s
        }).collect()
    };
    state.source_text = true;
    let mixed = [OWN_AIO, OWN_TORRENTIO, OWN_SHORT, OWN_LONG, OWN_AIO];
    let shots: [(&str, &[(&str, &str)], usize, usize); 8] = [
        ("aio", &[OWN_AIO], 0, 0),
        ("torrentio", &[OWN_TORRENTIO], 0, 0),
        ("long", &[OWN_LONG, OWN_AIO], 0, 0),
        ("short", &[OWN_SHORT], 0, 0),
        ("mix_middle", &mixed, 3, 0),
        ("mix_end", &mixed, 9, 0),
        ("mix_up", &mixed, 5, 0),
        ("large_menus", &[OWN_AIO, OWN_TORRENTIO], 0, 2),
    ];
    for (name, kinds, focus, size) in shots {
        state.streams = many(kinds);
        state.stream_pinned = state.streams[1].url.clone();
        state.stream_idx = focus;
        state.menu_size = size;
        gpu_soft::render_app(fb, state, images);
        save_png(&format!("/work/previews/sources_own_text_{}.png", name), fb);
    }
    state.menu_size = keep.3;
    (state.streams, state.stream_idx, state.stream_pinned, state.source_text) = (keep.0, keep.1, keep.2, false);
}

/// Cards with the add-on's text: their heights, and the list that holds them.
fn own_cards() {
    let entry = |t: (&str, &str)| streams::StreamEntry { name: String::new(), title: String::new(), about: own_about(t), url: String::new(), badge: String::new(), size_label: String::new(), size_mb: 0, quality_score: 0, torrent: None, ready: 0 };
    // The list on a 1080p screen: 712 high, cards 896 wide.
    let (w, avail) = (896, 712);
    let h = |t, focused| gfx::own_card_height(&entry(t), w, avail, focused);
    for t in [OWN_AIO, OWN_TORRENTIO, OWN_LONG, OWN_SHORT] {
        assert!(3 * h(t, false) + 2 * 20 <= avail, "three fit");
        assert!(h(t, false) <= h(t, true) && h(t, true) <= avail);
        // The focused one and two others, whatever their text.
        if t.0 != OWN_LONG.0 {
            assert!(h(t, true) + 2 * h(OWN_AIO, false) + 2 * 20 <= avail);
        }
    }
    assert_eq!(h(OWN_SHORT, false), h(OWN_SHORT, true));
    assert!(h(OWN_SHORT, false) < h(OWN_AIO, false));
    assert!(h(OWN_LONG, true) > h(OWN_AIO, true));
    let endless = "line\n".repeat(500);
    assert!(h(("x", &endless), true) <= avail);

    // Every card stays fully visible, going down and up again.
    let sizes = [214usize, 130, 214, 186, 130, 130, 214, 600, 130, 214];
    let (len, gap) = (800, 20);
    let mut top = 0;
    let downs = (0..len).chain((0..len).rev()).chain([799, 0, 400, 397, 401]);
    for focus in downs {
        let asked = core::cell::Cell::new(0);
        let mut height = |i: usize| {
            asked.set(asked.get() + 1);
            if i == focus && sizes[i % 10] > 130 { sizes[i % 10] + 40 } else { sizes[i % 10] }
        };
        let before = top;
        top = gfx::list_top(top, focus, len, avail, gap, &mut height);
        assert!(asked.get() < 60, "only the cards near the screen: {}", asked.get());
        let used: usize = (top..=focus).map(|i| height(i) + gap).sum();
        assert!(top <= focus && used - gap <= avail, "focus {} from {}", focus, top);
        // Inside the list nothing moves.
        if focus > before && focus < len - 8 && (before..=focus).map(|i| height(i) + gap).sum::<usize>() - gap <= avail {
            assert_eq!(top, before);
        }
    }
    assert_eq!(gfx::list_top(5, 0, 1, avail, gap, &mut |_| 214), 0);
    // A list that fits is never scrolled.
    assert_eq!(gfx::list_top(2, 2, 3, avail, gap, &mut |_| 214), 0);
    println!("PASS source cards with the add-on's text");
}

fn own_words() {
    use emoji::{bits, Bit::*};
    let t = |s: &str| Text(s.to_string());
    let flag = |a: char, b: char| Pic((0x1F1E6 + a as u64 - 65) | (0x1F1E6 + b as u64 - 65) << 21);
    assert_eq!(bits("5.1 \u{1F1EC}\u{1F1E7} / \u{1F1F7}\u{1F1FA}"), [t("5.1 "), flag('G', 'B'), t(" / "), flag('R', 'U')]);
    assert_eq!(bits("\u{1F1FD}\u{1F1FD}!"), [t("XX!")]);
    assert_eq!(bits("\u{23F1}\u{FE0F}3"), [Pic(0x23F1), t("3")]);
    assert_eq!(bits("\u{1F468}\u{1F3FD}\u{200D}\u{1F4BB}x"), [Pic(0x1F468), t("x")]);
    assert_eq!(bits("7\u{FE0F}\u{20E3} 7"), [Pic(0x37 | 0x20E3 << 21), t(" 7")]);
    assert_eq!(bits("\u{1D5D4}\u{1D7EC}\u{FF21}\u{2192}\u{200B}\u{4E00}\u{645}"), [t("A0A\u{2192}\u{645}")]);
    assert!(bits("").is_empty() && bits("\u{1F1EC}").is_empty() && bits("\u{FE0F}\u{200D}").is_empty());
    for k in [0x26A1, 0x2728, 0x1F4BE, 0x1F50D, 0x1F3AC] {
        assert!(emoji::picture(k).unwrap().starts_with(b"\x89PNG"), "{:x}", k);
    }
    assert!(emoji::picture(0).is_none() && emoji::picture(u64::MAX).is_none());
    let one = |b: &emoji::Bit| if let Text(t) = b { t.chars().count() } else { 1 };
    let cut = emoji::wrap("one two three four five six", 9, 2, &one);
    assert_eq!(cut, [vec![t("one two ")], vec![t("three \u{2026}")]]);
    assert_eq!(emoji::wrap("A.Name.Without.Spaces", 10, 9, &one).len(), 3);
    let item = addons::StreamItem { name: Some("X".into()), title: Some("old".into()), description: Some("new\nline".into()), url: Some("https://a.b/c.mkv".into()), ..Default::default() };
    let e = addons::aggregate_streams(&[addons::StreamGroup { source: "S", origin: "o", streams: &[item] }]);
    assert_eq!(e[0].entry.about, "X\u{1}new\nline");
    println!("PASS the add-on's own words");
}

fn track_names() {
    assert_eq!(app::language_name("eng"), "English");
    assert_eq!(app::language_name("pt-BR"), "Portuguese");
    assert_eq!(app::language_name("nld"), "Dutch");
    assert_eq!(app::language_name("xyz"), "XYZ");
    assert_eq!(app::language_name("und"), "");
    assert_eq!(app::audio_format_name("truehd", 8), "Dolby TrueHD 7.1");
    assert_eq!(app::audio_format_name("pcm_s24le", 2), "PCM Stereo");
    println!("PASS track names");
    for (name, r) in [("[TB\u{26a1}] Comet 2160p", 1), ("[TB\u{2b07}\u{fe0f}] Comet 2160p", -1), ("[TB+] Torrentio 4k", 1), ("[TB download] Torrentio 4k", -1), ("USENET", 0)] {
        assert_eq!(streams::ready_mark(name), r, "{}", name);
    }
    println!("PASS ready marks");
}

/// Leaving the app: drawer, first sign-in and "Who's watching?".
fn exit_test() {
    let mut st = AppState::new();
    st.handle_key(NavKey::Back);
    assert!(st.sidebar_focused);
    assert_eq!(st.handle_key(NavKey::Back), AppAction::None);
    assert_eq!(st.toast, app::EXIT_TOAST);
    assert_eq!(st.handle_key(NavKey::Back), AppAction::ExitApp);
    st.toast.clear(); // the message went away: ask again
    assert_eq!(st.handle_key(NavKey::Back), AppAction::None);

    let mut st = AppState::new();
    st.onboarding = true;
    st.screen = Screen::Account;
    assert_eq!(st.handle_key(NavKey::Back), AppAction::None);
    assert_eq!(st.handle_key(NavKey::Back), AppAction::ExitApp);

    let mut st = AppState::new();
    st.screen = Screen::Account;
    st.account_picking = true;
    st.profile_gate = true;
    assert_eq!(st.handle_key(NavKey::Back), AppAction::None);
    assert_eq!(st.handle_key(NavKey::Back), AppAction::ExitApp);

    assert_eq!(net::elf_version(b"\x7fELF..NUVIO_HELPER_VERSION=0.4.5;.."), Some("0.4.5"));
    assert_eq!(net::elf_version(b"\x7fELF no mark"), None);
    println!("PASS leaving the app");
}

fn main() {
    exit_test();
    new_features::run();
    run_tests();
    own_words();
    own_cards();
    track_names();
    track_panel();
    render_previews();
    gpu_soft::test_pictures(prepare_state());
    println!("ALL PREVIEWS RENDERED");
}

/// Every tab and section of Settings: nothing lost, sections open and close.
fn test_settings_tabs() {
    use app::{Section, SettingId as Id, SettingKind, SettingsCategory as Cat};
    let all_open = |signed: bool| {
        let mut st = AppState::new();
        st.screen = Screen::Settings;
        (st.account_signed_in, st.share, st.settings_open) = (signed, true, u16::MAX);
        st.settings_hdr = !st.hdr_started;
        let mut titles = Vec::new();
        for c in st.settings_categories() {
            st.settings_category = c;
            let rows = st.settings_rows();
            assert!(!rows.is_empty(), "{}", c.label());
            titles.extend(rows.iter().filter(|r| !matches!(r.kind, SettingKind::Header(_))).map(|r| r.title));
        }
        titles.sort_unstable();
        titles
    };
    // Every settings row, each exactly once.
    let mut before = vec![
        "Nuvio account", "Sync now", "Switch profile", "Sync changes to your account", "Synced add-ons",
        "App Theme", "AMOLED black", "Menu size", "Player size", "Subtitle size", "Subtitle font", "Subtitle text color", "Subtitle background", "Subtitle drop shadow", "Auto sync subtitles", "Auto sync tolerance", "Subtitle thickness", "Subtitle text opacity", "Subtitle position", "Subtitle outline", "Subtitle shadow size", "Subtitle brightness in HDR", "Reset subtitle style", "Sharper menus", "Menu sounds", "4K menus (experimental)",
        "Home layout", "Poster card size",
        "Reuse last source in Continue Watching",
        "Default stream sort", "Prefer Dolby Vision", "Picture output", "Restart Nuvio", "TV brightness", "Sources to show", "Add-on's own source text", "Autoplay next episode", "Skip Intro", "Try the next source", "Start the last source", "Scrubbing previews", "Playback stats", "Preferred audio language", "Sound output", "Receiver delay", "Preferred subtitle language",
        "Parallel connections", "Playback buffer", "Buffer before playing", "Reset to default", "Streaming service", "Usenet connections",
        "TorBox", "Resolve playable links", "Usenet streaming", "USB drive", "Add-ons",
        "Image cache", "Diagnostics",
        "Version", "Tell me about updates", "Report a problem", "Title ID", "Renderer",
    ];
    before.sort_unstable();
    assert_eq!(all_open(true), before);
    assert_eq!(all_open(false).len(), before.len() - 4);
    let mut st = AppState::new();
    st.screen = Screen::Settings;
    let names = |st: &AppState| st.settings_categories().iter().map(|c| c.label()).collect::<Vec<_>>();
    assert_eq!(names(&st), ["Account", "Appearance", "Layout", "Content & Discovery", "Playback", "Integrations", "Advanced", "About"]);
    st.account_signed_in = true;
    assert_eq!(names(&st)[1], "Profiles");
    // Playback starts with the first section open; Cross on a heading opens and closes, the focus stays.
    st.settings_category = Cat::Playback;
    let headers = |st: &AppState| st.settings_rows().iter().filter_map(|r| if let SettingKind::Header(open) = r.kind { Some(open) } else { None }).collect::<Vec<_>>();
    assert_eq!(headers(&st), [true, false, false, false, false, false, false, false]);
    assert_eq!(st.settings_rows().len(), 8 + 6);
    st.handle_key(NavKey::Select);
    assert_eq!((st.settings_rows().len(), st.settings_focus), (8, 0));
    assert!(st.settings_rows().iter().all(|r| !r.value.is_empty()) && !st.settings_dirty);
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Select);
    assert!(st.section_open(Section::UpNext) && st.focused_setting().unwrap().id == Id::Section(Section::UpNext));
    st.handle_key(NavKey::Down);
    st.handle_key(NavKey::Select);
    assert!(st.settings_autoplay && st.settings_dirty);
    // Circle still opens the menu, L1 and R1 go round the tabs.
    st.handle_key(NavKey::Back);
    assert!(st.sidebar_focused);
    st.sidebar_focused = false;
    for _ in 0..names(&st).len() { st.handle_key(NavKey::NextPage); }
    assert_eq!(st.settings_category, Cat::Playback);
    // Signed out while on Profiles: back on Account.
    st.settings_category = Cat::Profiles;
    st.account_signed_in = false;
    st.focus_screen(Screen::Settings);
    assert_eq!(st.settings_category, Cat::Account);
}

/// A picture of every tab, of Playback closed and open, and of the tabs scrolled.
fn settings_pictures(fb: &mut Vec<u32>, state: &mut AppState, images: &mut ImageStore) {
    use app::{Section, SettingId as Id, SettingsCategory as Cat};
    let keep = (state.account_signed_in, state.account_email.clone(), state.account_profile_name.clone(), state.settings_open);
    state.account_signed_in = true;
    state.account_email = String::from("viewer@example.com");
    state.account_profile_name = String::from("Living room");
    state.status_line.clear();
    let mut shot = |state: &AppState, name: &str| {
        gfx::render_app(fb, state, images);
        save_png(&format!("/work/previews/settings_{}.png", name), fb);
    };
    for c in state.settings_categories() {
        state.settings_category = c;
        state.settings_focus = 0;
        state.settings_open = 1 << Section::StreamSelection as u16;
        let name = c.label().to_ascii_lowercase().replace(" & ", "_");
        shot(state, &name);
    }
    state.settings_category = Cat::Playback;
    state.settings_open = 0;
    shot(state, "playback_closed");
    state.settings_focus = 7;
    shot(state, "playback_closed_end");
    state.settings_focus = 4;
    state.handle_key(NavKey::Select);
    shot(state, "playback_audio_open");
    state.settings_open = u16::MAX;
    for (id, name) in [(Id::Section(Section::Video), "playback_video_heading"), (Id::SubBox, "playback_subtitle_row"), (Id::Info, "playback_end")] {
        assert!(id == Id::Info || state.open_setting(id));
        if id == Id::Info {
            state.settings_focus = state.settings_rows().len() - 1;
        }
        shot(state, name);
    }
    state.account_signed_in = false;
    state.settings_category = Cat::Account;
    state.settings_focus = 0;
    shot(state, "signed_out");
    (state.account_signed_in, state.account_email, state.account_profile_name, state.settings_open) = keep;
}
