//! Subtitles outside the video, parts to skip, cast, library and sharing.
use crate::app::{self, AppAction, AppState, NavKey, Screen};
use crate::{account, addons, extras, files, models, panel, share, streams, subtitles};

pub fn run() {
    subtitle_files();
    skip_parts();
    next_episode();
    sharing();
    trailers();
    episode_lengths();
    source_badges();
}

fn subtitle_files() {
    use subtitles::*;
    let ms = parse_timestamp_ms;
    assert_eq!((ms("00:01:02,345"), ms("01:02.5"), ms("1:00:00.25 align:start"), ms("12"), ms("a:b"), ms("")), (Some(62_345), Some(62_500), Some(3_600_250), None, None, None));
    let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:05,800\r\n<i>One</i>\r\n{\\an8}Two\r\n\r\n2\r\n00:00:04,000 --> 00:00:06,000\r\nThree\r\n";
    let c = parse_any(&decode_text(srt.as_bytes()));
    assert_eq!((c.len(), c[0].text.as_str(), c[1].start_ms), (2, "One\nTwo", 4000));
    assert_eq!((text_at(&c, 500).as_str(), text_at(&c, 5000).as_str(), text_at(&c, 5900).as_str(), text_at(&c, 9000).as_str()), ("", "One\nTwo\nThree", "Three", ""));
    let vtt = "WEBVTT\n\nNOTE x\n\nintro\n00:02.000 --> 00:03.000 line:80%\nHi\n";
    assert_eq!(parse_any(vtt), [SubtitleCue { start_ms: 2000, end_ms: 3000, text: String::from("Hi") }]);
    let ass = "[Script Info]\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.50,0:00:02.00,D,,0,0,0,,{\\i1}Well, yes\\Nno\n";
    assert_eq!(parse_any(ass), [SubtitleCue { start_ms: 1500, end_ms: 2000, text: String::from("Well, yes\nno") }]);
    assert_eq!(decode_text(b"caf\xe9 \x93x\x94"), "caf\u{e9} \u{201C}x\u{201D}");
    assert_eq!((decode_text(b"\xff\xfeH\0i\0"), decode_text(b"\xfe\xff\0H\0i")), (String::from("Hi"), String::from("Hi")));
    let clean = |s: &str| { let mut o = String::new(); strip_markup(s, &mut o); o };
    assert_eq!((clean("I <3 you").as_str(), clean("a < b, <i>c</i> > d").as_str(), clean("<00:01.500><c.x>Hi</c> <").as_str()), ("I <3 you", "a < b, c > d", "Hi <"));
    assert!(parse_any("<html>nothing</html>").is_empty() && parse_any("").is_empty());

    let item = |n: &str, d: bool| files::FileItem { name: String::from(n), dir: d, size: 9 };
    let l = files::Listing { more: false, items: ["Film.mkv", "film.en.srt", "Film.en.hi.srt", "Film.eng.forced.ass", "Film.srt", "Film 2.srt", "Other.fr.srt", "Film.hin.srt"].iter().map(|n| item(n, false)).collect() };
    let got = extras::pick_files(&l, "/mnt/usb0/A b", "Film.mkv", false);
    let find = |n: &str| got.iter().find(|s| s.title == n).map(|s| (s.lang.as_str(), s.forced));
    assert_eq!(got.len(), 5);
    assert_eq!((find("film.en.srt"), find("Film.en.hi.srt"), find("Film.eng.forced.ass")), (Some(("eng", false)), Some(("eng", false)), Some(("eng", true))));
    assert_eq!((find("Film.hin.srt"), find("Film.srt"), find("Film 2.srt")), (Some(("hin", false)), Some(("", false)), None));
    assert!(got.iter().any(|s| s.from == "/files/get?path=%2Fmnt%2Fusb0%2FA%20b%2Ffilm.en.srt"));
    assert_eq!(extras::pick_files(&l, "/mnt/usb0", "Film.mkv", true).len(), 7);
    let two = files::Listing { more: false, items: vec![item("2_English.srt", false), item("3_German.srt", false)] };
    assert_eq!(extras::pick_files(&two, "/x", "Whatever.mkv", true).iter().map(|s| s.lang.clone()).collect::<Vec<_>>(), ["eng", "ger"]);

    let a = extras::parse_addon_subs(br#"{"subtitles":[{"url":"https://a/1","lang":"eng","movieReleaseName":"Film.1080p"},{"url":"https://a/2","lang":"eng"},{"url":"file:///etc","lang":"eng"},{"url":"https://a/3","language":"pob"}]}"#, "Subs");
    assert_eq!(a.iter().map(|s| (s.lang.as_str(), s.title.as_str())).collect::<Vec<_>>(), [("eng", "Film.1080p"), ("eng", "Subs 2"), ("pob", "Subs 1")]);
    assert_eq!(app::language_name("pob"), "Portuguese (Brazil)");
    assert_eq!(addons::subtitles_request_url("https://x.org/k?a=1", "series", "tt1:1:2").unwrap(), "https://x.org/k/subtitles/series/tt1%3A1%3A2.json?a=1");

    // found while the panel is open: the focus stays where it was
    let track = |id: i32, lang: &str| panel::Track { id, lang: String::from(lang), title: String::new(), meta: String::new(), badge: "", forced: false, picture: false };
    let mut p = panel::Panel::new(vec![], vec![track(3, "French")], "English", 0, 0, AppState::new().subtitle_look());
    p.tab = panel::Tab::Subtitles;
    p.open(-1, -1);
    p.add_subs(vec![track(10_000, "English"), track(10_001, "French")]);
    assert_eq!((p.langs[p.lang_row].name.as_str(), p.options().len(), p.langs[1].name.as_str()), ("French", 2, "English"));
    p.key(NavKey::Up, false);
    assert_eq!(p.key(NavKey::Select, false), panel::Act::Subtitle(10_000));
    println!("PASS files: subtitles outside the video");
}

fn skip_parts() {
    use extras::*;
    let s = |part, a: i64, b: i64| Skip { part, start_ms: a, end_ms: b };
    let show = parse_introdb(br#"{"intro":{"start_sec":314.5,"end_sec":331},"recap":null,"outro":{"start_ms":2843000,"end_ms":2901000}}"#, true);
    assert_eq!(show, [s(Part::Intro, 314_500, 331_000), s(Part::Ending, 2_843_000, 2_901_000)]);
    assert_eq!((active(&show, 314_499), active(&show, 314_500), active(&show, 330_500)), (None, Some(0), None));
    let film = parse_introdb(br#"{"outro":{"start_sec":100,"end_sec":200},"post_credits":{"start_sec":180,"end_sec":190}}"#, false);
    assert_eq!(film, [s(Part::Credits, 100_000, 180_000), s(Part::PostCredits, 180_000, 190_000)]);
    assert_eq!((label(&film[0], &film), label(&film[0], &[]), active(&film, 185_000)), ("Skip to Post-Credits", "Skip Credits", None));
    assert!(parse_introdb(b"no", true).is_empty());
    let c = |v: &[(i64, &str)]| from_chapters(&v.iter().map(|(a, t)| (*a, String::from(*t))).collect::<Vec<_>>(), 1_400_000);
    assert_eq!(c(&[(0, "Recap"), (30_000, "Opening 1"), (120_000, "The Opening Scene"), (500_000, "Intro"), (1_300_000, "End Credits")]),
        [s(Part::Recap, 0, 30_000), s(Part::Intro, 30_000, 120_000), s(Part::Ending, 1_300_000, 1_400_000)]);
    assert!(c(&[(0, "Chapter 1"), (9_000, "Chapter 2")]).is_empty());
    let ch = [s(Part::Intro, 1, 2)];
    assert_eq!((merge_skips(&show, &ch, true)[0], merge_skips(&film, &ch, false)), (ch[0], film.clone()));
    assert_eq!(parse_aniskip(br#"{"results":[{"interval":{"startTime":47.5,"endTime":137.5},"skipType":"op"},{"skipType":"ed"}]}"#), [s(Part::Intro, 47_500, 137_500)]);
    assert_eq!(parse_kitsu_mal(br#"{"data":[{"attributes":{"externalSite":"myanimelist/anime","externalId":"16498"}}]}"#).as_deref(), Some("16498"));
    let cast = parse_show_cast(br#"[{"person":{"name":"A B","image":{"medium":"https://p/1.jpg"}},"character":{"name":"Walt"}},{"person":{"name":"A B"}},{"person":{"name":"C","image":null}}]"#);
    assert_eq!((cast.len(), cast[0].role.as_str(), cast[1].photo.as_str()), (2, "Walt", ""));
    let people = br#"[{"person":{"name":"Ann Other","image":{"medium":"x"}}},{"person":{"name":"ann lee","image":{"medium":"y"}}}]"#;
    assert_eq!((parse_people(people, "Ann Lee").pop().map(|p| p.photo), parse_people(people, "Ann").len()), (Some(String::from("y")), 0));
    println!("PASS files: parts to skip and cast");
}

fn next_episode() {
    use extras::*;
    let s = |part, a: i64, b: i64| Skip { part, start_ms: a, end_ms: b };
    // 44 minutes: 99% is at 2 613 600 ms.
    let (dur, at99) = (2_640_000, 2_613_600);
    let first = |list: &[Skip], dur: i64, auto: bool| (0..=dur).step_by(100).find(|&p| next_card_due(list, p, dur, auto));
    // No ending known.
    assert_eq!((first(&[], dur, true), first(&[], dur, false)), (Some(at99), Some(at99 - EARLY_MS)));
    // The ending runs to the end of the file: at its start, a bit earlier when nothing plays by itself.
    let end = [s(Part::Intro, 10_000, 70_000), s(Part::Ending, 2_500_000, dur)];
    assert_eq!((first(&end, dur, true), first(&end, dur, false)), (Some(2_500_000), Some(2_495_000)));
    // A preview follows: at 99%, when the ending is over.
    let preview = [s(Part::Ending, 2_400_000, 2_500_000)];
    assert_eq!((first(&preview, dur, true), first(&preview, dur, false)), (Some(at99), Some(at99 - EARLY_MS)));
    // Something short follows: it plays on at the end by itself, else there is still a card.
    let short = [s(Part::Ending, 2_500_000, dur - 15_000)];
    assert_eq!((first(&short, dur, true), first(&short, dur, false)), (None, Some(at99 - EARLY_MS)));
    // Very short episodes, nonsense lists and no length.
    assert_eq!((first(&[], 8_000, false), first(&[], 8_000, true)), (Some(4_000), Some(8_000)));
    assert_eq!(first(&[s(Part::Ending, 0, dur)], dur, true), Some(dur / 2));
    assert!(!next_card_due(&end, 0, 0, false) && !next_card_due(&end, dur + 2_000, dur, false));
    // The skip button comes as early as the card, and only for the ending.
    assert_eq!((active_early(&end, 2_495_000, EARLY_MS), active_early(&end, 2_494_999, EARLY_MS), active_early(&end, 2_495_000, 0), active_early(&end, 9_000, EARLY_MS)), (Some(1), None, None, None));
    assert!(ends_the_file(&end[1], dur) && !ends_the_file(&short[0], dur) && !ends_the_file(&end[0], dur) && !ends_the_file(&end[1], 0));

    // What the card shows.
    let mut st = AppState::new();
    st.now = 1_798_000_000; // 2026-12-23
    let show = st.metas.iter().position(|m| m.media_type == models::MediaType::Series && m.episodes.len() > 2).unwrap();
    let mut one = st.metas[show].episodes[0].clone();
    (one.season, one.episode, one.released) = (1, 1, "2026-01-01".into());
    let mut two = one.clone();
    (two.episode, two.title, two.thumbnail) = (2, "Trouble".into(), "https://p/2.jpg".into());
    let mut three = one.clone();
    (three.episode, three.title, three.released) = (3, String::new(), "2027-03-01".into());
    st.metas[show].episodes = vec![one, two, three];
    st.select_detail(show);
    (st.detail_season, st.detail_episode_idx) = (1, 0);
    let n = st.next_up().unwrap();
    assert_eq!((n.label.as_str(), n.picture.ends_with("https://p/2.jpg"), st.detail_episode_idx), ("S1 E2 \u{2022} Trouble", true, 0));
    st.detail_episode_idx = 1;
    assert!(st.next_up().is_none() && st.detail_episode_idx == 1); // not out yet
    st.detail_episode_idx = 2;
    assert!(st.next_up().is_none()); // the last one
    let film = st.metas.iter().position(|m| m.media_type == models::MediaType::Movie).unwrap();
    st.select_detail(film);
    assert!(st.next_up().is_none());
    println!("PASS next episode card");
}

fn sharing() {
    use share::*;
    let mut st = AppState::new();
    st.now = 1_800_000_000;
    st.account_signed_in = true;
    let film = st.metas.iter().position(|m| m.media_type == models::MediaType::Movie).unwrap();
    st.select_detail(film);
    st.detail_action_idx = 1;
    let id = st.metas[film].id.clone();
    // off: stays here, nothing to send
    assert!(st.share);
    st.set_share(false);
    st.handle_key(NavKey::Select);
    assert!(st.in_library() && st.outbox.ops.is_empty() && st.library.items[0].local);
    assert!(st.record_progress(600_000, 6_000_000, false) && st.outbox.ops.is_empty());
    // on: what is here goes too
    let saved = |st: &AppState| st.outbox.ops.iter().filter(|o| o.what == What::Save).count();
    // the default after an update: saved titles go, old positions stay
    st.queue_saved();
    st.queue_saved();
    assert_eq!((saved(&st), st.outbox.ops.len()), (1, 1));
    st.outbox.ops.clear();
    st.set_share(true);
    let kinds = |st: &AppState| st.outbox.ops.iter().map(|o| o.what).collect::<Vec<_>>();
    assert_eq!(kinds(&st), [What::Save, What::Progress]);
    let r = requests(&st.outbox.ops, 2, "nuvio-ps5-test");
    assert_eq!(r[1].body, format!(r#"{{"p_entries":[{{"content_id":"{0}","content_type":"movie","video_id":"{0}","position":600000,"duration":6000000,"last_watched":1800000000000,"progress_key":"{0}"}}],"p_profile_id":2,"p_origin_client_id":"nuvio-ps5-test"}}"#, id));
    assert!(r[0].body.contains(r#""addon_base_url":null"#) && r[0].body.contains(r#""added_at":1800000000000"#));
    println!("SENT {}\n{}", r[0].path, r[0].body);
    // watched further while the first one is on its way: only the new one is left
    let first: Vec<u32> = st.outbox.ops.iter().map(|o| o.seq).collect();
    assert!(st.record_progress(900_000, 6_000_000, false));
    st.sent_to_account(&first);
    assert_eq!((kinds(&st), st.outbox.ops[0].pos_ms, st.library.items[0].local), (vec![What::Progress], 900_000, false));
    // finished: position at the end, and marked as watched
    assert!(st.record_progress(5_990_000, 6_000_000, false));
    assert_eq!((kinds(&st), st.outbox.ops[1].pos_ms), (vec![What::Watched, What::Progress], 6_000_000));
    assert!(requests(&st.outbox.ops, 1, "x")[1].body.contains(r#""season":null,"episode":null"#));
    // removed while shared: a late answer does not bring it back
    st.outbox.ops.clear();
    let old = st.library.items[0].clone();
    st.handle_key(NavKey::Select);
    assert_eq!((st.in_library(), kinds(&st)), (false, vec![What::Unsave]));
    let other = SavedItem { id: String::from("tt9"), kind: String::from("series"), name: String::from("Zed"), added: 5, ..SavedItem::default() };
    st.library.merge(vec![old.clone(), other.clone()], &st.outbox);
    assert_eq!(st.library.items, [other.clone()]);
    // removed with sharing off: hidden here only
    st.set_share(false);
    st.library.merge(vec![old.clone(), other.clone()], &st.outbox);
    assert!(st.in_library());
    st.handle_key(NavKey::Select);
    st.library.merge(vec![old.clone(), other.clone()], &st.outbox);
    assert_eq!((st.library.items.len(), st.outbox.ops.len()), (1, 0));
    // series episode
    let e = Op { what: What::Progress, item: other.clone(), video: String::from("tt9:1:3"), season: 1, episode: 3, pos_ms: 5, dur_ms: 9, at: 70, ..Op::default() };
    let mut out = Outbox::default();
    out.push(e.clone());
    out.push(Op { episode: 4, ..e.clone() });
    out.push(Op { what: What::Watched, ..e.clone() });
    out.push(Op { what: What::Forget, ..e.clone() });
    assert_eq!(out.ops.iter().map(|o| o.what).collect::<Vec<_>>(), [What::Watched, What::Forget]);
    let row = |n, at| account::WatchRow { id: String::from("tt9"), series: true, season: 1, episode: n, at, ..Default::default() };
    assert_eq!(account::keys_to_forget(&[row(2, 60), row(3, 70)], &[&e]), ["tt9_s1e3", "tt9", "tt9_s1e2"]);
    assert_eq!(account::keys_to_forget(&[row(2, 60), row(5, 90)], &[&e]), ["tt9_s1e3", "tt9_s1e2"]);
    // the account's list, without the address that can hold a key
    let got = parse_remote(br#"[{"content_id":"tt1","content_type":"movie","name":"A","poster":null,"imdb_rating":8.7,"genres":["Drama"],"addon_base_url":"https://x/SECRET","added_at":12}]"#).unwrap();
    assert_eq!((got[0].rating.as_str(), got[0].added), ("8.7", 12));
    assert!(!format!("{:?}", got).contains("SECRET") && parse_remote(b"{}").is_none());
    // keys on the library screen
    st.library.items = (0..9).map(|i| SavedItem { id: format!("x{}", i), kind: String::from(if i % 3 == 0 { "series" } else { "movie" }), name: format!("T{}", 9 - i), added: i, ..SavedItem::default() }).collect();
    st.focus_screen(Screen::Library);
    assert_eq!((st.sidebar_idx, st.library.items[st.library_view()[0]].id.as_str()), (3, "x8"));
    st.handle_key(NavKey::Down);
    assert_eq!(st.library_idx, st.discover_columns());
    st.handle_key(NavKey::Up);
    st.handle_key(NavKey::Up);
    st.handle_key(NavKey::Select);
    st.handle_key(NavKey::Select);
    assert_eq!(st.library_view().len(), 3);
    st.handle_key(NavKey::Down);
    assert_eq!(st.handle_key(NavKey::Select), AppAction::LoadDetailMeta);
    st.handle_key(NavKey::Back);
    assert_eq!((st.screen, st.sidebar_idx), (Screen::Library, 3));
    let mut again = AppState::new();
    assert!(again.share && again.settings_skip && again.settings_next_source);
    st.share = false;
    st.settings_skip = false;
    st.settings_next_source = false;
    st.settings_start_last = true;
    again.apply_settings_json(st.settings_to_json().as_bytes());
    assert!(!again.share && !again.share_notice && !again.settings_skip && !again.settings_next_source && again.settings_start_last);
    // settings from 0.14.6: on for everyone, and only who had it off is told
    for (old, told) in [(&b"{\"share\":false}"[..], true), (b"{\"share\":true}", false), (b"{}", false)] {
        again.apply_settings_json(old);
        assert_eq!((again.share, again.share_notice), (true, told));
    }
    assert!(crate::gfx::toast_fits(crate::app::SYNC_NOTICE));
    // controls of the player: Circle sends them away, also while paused; a button brings them back
    let mut bar = crate::app::PlayerBar::default();
    assert!(!bar.on(0, false) && bar.on(0, true));
    bar.show(5000);
    assert!(bar.on(4999, false) && !bar.on(5000, false));
    bar.hide();
    bar.linger(9000);
    assert!(!bar.on(100, false) && !bar.on(100, true));
    bar.show(5000);
    assert!(bar.on(100, false) && bar.on(6000, true));
    println!("PASS files: library and sharing");
}

fn trailers() {
    use crate::{streams, trailer::*};
    assert_eq!(streams::one_line("\u{1F3AC} \n\u{1F4C4} The Office - S2.avi\n \u{1F5E3}\u{FE0F} English"), "The Office - S2.avi");
    let id = Some(String::from("HhesaQXLuRY"));
    assert_eq!((video_id("https://youtu.be/HhesaQXLuRY?t=1"), video_id("HhesaQXLuRY"), video_id("https://x.org/a")), (id.clone(), id, None));
    assert_eq!(visitor(br#"x"VISITOR_DATA":"CgtA%3D%3D"y"#).as_deref(), Some("CgtA=="));
    let m = r##"#EXTM3U
#EXT-X-MEDIA:URI="https://a/de",TYPE=AUDIO,GROUP-ID="234",LANGUAGE="de",NAME="Deutsch, x - dubbed-auto"
#EXT-X-MEDIA:URI="https://a/en",TYPE=AUDIO,GROUP-ID="234",NAME="English - original"
#EXT-X-STREAM-INF:BANDWIDTH=5,CODECS="avc1.4D,mp4a",RESOLUTION=1280x720,AUDIO="234"
https://v/720
#EXT-X-STREAM-INF:BANDWIDTH=9,CODECS="avc1.64,mp4a",RESOLUTION=1920x1080,AUDIO="234"
https://v/1080
#EXT-X-STREAM-INF:BANDWIDTH=99,CODECS="vp09",RESOLUTION=1920x1080,AUDIO="234"
https://v/vp9
"##;
    let v = variants(m);
    assert_eq!(v.iter().map(|v| (v.height, v.video.as_str(), v.sound.as_str())).collect::<Vec<_>>(), [(1080, "https://v/1080", "https://a/en"), (720, "https://v/720", "https://a/en")]);
    assert_eq!(pieces("#EXTINF:3.5,\nhttps://p/1\n#EXTINF:2,\nhttps://p/2\n").1, 5500);
    // real pieces, when they were fetched: joined for ffprobe to look at
    let (mut j, mut out, mut i) = (Joiner::default(), Vec::new(), 0);
    while let (Ok(v), Ok(a)) = (std::fs::read(format!("/work/previews/yt/v{}.ts", i)), std::fs::read(format!("/work/previews/yt/a{}.aac", i))) {
        j.add(&v, &a, &mut out);
        i += 1;
    }
    j.finish(&mut out);
    assert_eq!(out.len() % 188, 0);
    if i > 0 {
        assert!(j.frames > 100);
        std::fs::write("/work/previews/yt/joined.ts", &out).unwrap();
    }
    let mut st = AppState::new();
    assert_eq!(st.settings_audio_lang, 1);
    st.apply_settings_json(br#"{"audio_lang":0}"#);
    assert_eq!(st.settings_audio_lang, 1);
    st.apply_settings_json(br#"{"audio_language":0,"audio_lang":3}"#);
    assert_eq!(st.settings_audio_lang, 0);
    let mut p = account::parse_profiles(br##"[{"profile_index":1,"name":"A","avatar_id":"av1"},{"profile_index":2,"name":"B","avatar_id":"x","avatar_url":"https://i/b.png"},{"profile_index":3,"name":"C","avatar_id":"member"},{"profile_index":4,"name":"D","avatar_url":null}]"##);
    let old = account::Profile { index: 1, avatar: String::from("https://old"), ..Default::default() };
    let mut offline = p.clone();
    account::find_avatars(&mut offline, b"", &[old]);
    assert_eq!((offline[0].avatar.as_str(), offline[2].avatar.as_str()), ("https://old", ""));
    account::find_avatars(&mut p, br#"[{"id":"av1","storage_path":"animals/a.png"}]"#, &[]);
    assert_eq!(p.iter().map(|p| p.avatar.as_str()).collect::<Vec<_>>(), ["https://api.nuvio.tv/storage/v1/object/public/avatars/animals/a.png", "https://i/b.png", "", ""]);
    let kept = account::Account { profiles: p.clone(), ..Default::default() };
    assert_eq!(account::Account::from_json(kept.to_json().as_bytes()).profiles, p);
    let of = |t: &str| crate::addons::parse_meta_response(format!("{{\"meta\":{{\"id\":\"tt1\",\"type\":\"movie\",\"name\":\"A\"{}}}}}", t).as_bytes()).unwrap().trailer_source;
    assert_eq!(of(r#","trailers":[{"source":"aa"}]"#).as_deref(), Some("aa"));
    assert_eq!(of(r#","trailers":[],"trailerStreams":[{"title":"x","ytId":"bb"}]"#).as_deref(), Some("bb"));
    assert_eq!(of(""), None);
    // gliding and fading
    use crate::motion::*;
    let (mut e, mut b, mut m) = (Ease::default(), Block::default(), false);
    assert_eq!((e.go(100, 5, true, &mut m), m), (100, false));
    assert_eq!((e.go(300, 10, false, &mut m), m), (100, true));
    let half = e.go(300, 270, false, &mut m);
    assert!(half > 150 && half < 290);
    m = false;
    assert_eq!((e.go(300, 900, false, &mut m), m), (300, false));
    assert_eq!(b.go("", 50, 0, 0, 14, true, &mut m).1, 0);
    assert_eq!((b.go("x", 80, 1000, 60, 14, false, &mut m), m), ((94, 0), true));
    m = false;
    assert_eq!((b.go("x", 80, 1500, 60, 14, false, &mut m), m), ((80, 256), false));
    // a changed line blends from the old one, it never disappears
    let (base, white, red) = (vec![0xFF000000u32; 64], vec![0xFFFFFFFFu32; 64], vec![0xFFFF0000u32; 64]);
    let mut fb = white.clone();
    b.show(&mut fb, &base, 8, 1, 1, 4, 4, 256);
    let (y, shown) = b.go("xy", 80, 2000, 60, 14, false, &mut m);
    assert_eq!((y, shown), (80, 0));
    fb = red.clone();
    b.show(&mut fb, &base, 8, 1, 1, 6, 4, shown);
    assert_eq!((fb[9], fb[14], fb[15]), (0xFFFFFFFF, 0xFF000000, 0xFFFF0000));
    assert_eq!((mix(0xFF102030, 0xFF405060, 0), mix(0xFF102030, 0xFF405060, 256)), (0xFF102030, 0xFF405060));
    println!("PASS files: trailers and names ({} pieces)", i);
}

fn episode_lengths() {
    let rt = |s: &str| addons::runtime_minutes(&crate::json::parse_bytes(s.as_bytes()).unwrap());
    assert_eq!((rt("\"1h 5m\""), rt("\"65 min\""), rt("48"), rt("\"\""), rt("0"), rt("\"2h\"")), (Some(65), Some(65), Some(48), None, None, Some(120)));
    let l = extras::parse_lengths(br#"[{"season":1,"number":2,"runtime":56},{"season":1,"number":null,"runtime":5},{"season":1,"number":3,"runtime":null}]"#);
    assert_eq!(l, vec![(1, 2, 56)]);
    assert!(extras::parse_lengths(b"<html>").is_empty());
}

fn source_badges() {
    let tag = |t: &str| streams::extract_badge_and_score(t).0;
    for t in ["The.Adventures.of.Tintin.1080p.x264", "Advent.1080p.DVD.Remaster", "Old.1080p.DVDRip", "Old.1080p.HDRip"] {
        assert_eq!(tag(t), "1080P", "{}", t);
    }
    for t in ["A.2160p.DV.HDR.mkv", "A 2160p [DV]", "A.2160p.DoVi", "A 2160p Dolby Vision", "A.2160p.DV", "A 4K HDR10+|DV"] {
        assert_eq!(tag(t), "4K DV", "{}", t);
    }
    for t in ["A.2160p.HDR", "A.2160p.HDR10.x265", "A 2160p HDR10+", "A.2160p.HDR10Plus", "A 2160p [HDR]"] {
        assert_eq!(tag(t), "4K HDR", "{}", t);
    }
    // A direct link knows as much as a torrent with the same details.
    let one = |name: &str, title: &str, file: &str, size: Option<u64>| {
        let s = |t: &str| Some(String::from(t));
        let items = [addons::StreamItem { name: s(name), title: s(title), filename: s(file), video_size: size, url: s("https://h/1"), ..Default::default() }];
        let e = addons::aggregate_streams(&[addons::StreamGroup { source: "T", origin: "o", streams: &items }]).remove(0).entry;
        (e.badge, e.size_label, e.size_mb)
    };
    let is = |b: &str, l: &str, mb: u64| (String::from(b), String::from(l), mb);
    assert_eq!(one("Addon", "Cached", "A.2160p.DV.REMUX.mkv", Some(60 << 30)), is("4K REMUX DV", "60.00 GB", 61440));
    assert_eq!(one("[TB+] Addon\n4k HDR", "A film 12 GB", "", Some(60 << 30)), is("4K HDR", "12 GB", 12288));
    assert_eq!(one("Addon 4K Dolby Vision", "A film", "", None), is("4K DV", "SIZE ?", 0));
    assert_eq!(one("4KHDHub", "A.1080p", "", Some(0)), is("1080P", "SIZE ?", 0));
    assert_eq!(one("4K Adventure HDRezka", "A.1080p", "", None), is("1080P", "SIZE ?", 0));
    assert_eq!(one("4KHDHub DVDs", "A film", "", None), is("HD", "SIZE ?", 0));
    println!("PASS source badges");
}
