//! nuvio-rs v0.15.0 — Nuvio Android TV port for PS5 (PPSA98787).
//! Native Rust UI (no browser) backed by the verified EVO AGC GPU 4K HDR10/DV
//! player, libSceVideodec2 hardware decode, FFmpeg/libdav1d, and libSceAudioOut.

#![no_std]
#![no_main]
#![allow(static_mut_refs)]

extern crate alloc;

mod account;
mod addons;
mod app;
mod autosync;
mod bg;
mod catalog;
mod choices;
mod debrid;
mod feed;
mod emoji;
mod files;
mod font;
mod fs;
mod gfx;
mod gpu_ui;
mod scrub;
mod info;
mod image;
mod json;
mod models;
mod net;
mod panel;
mod player_tracks;
mod progress;
mod ps5_io;
mod qr;
mod robot;
mod streams;
mod subtitles;
mod extras;
mod people;
mod share;
mod trailer;
mod motion;
mod theme;
mod usenet_cfg;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_char, c_int, c_void};
use core::panic::PanicInfo;

use account::{Account, LoginStep, PinResult};
use addons::AddonStore;
use app::{AddonRow, AppAction, AppState, NavKey, Screen};
use bg::{Got, Slot};
use debrid::{DebridConfig, TokenResult};
use gfx::PlayerOsd;
use image::ImageStore;
use choices::{Choice, Pick, TrackKeep};
use models::{parse_year, Episode, MediaType};
use panel::{Act, Control, Look, Panel};
use streams::StreamEntry;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
    fn mkdir(path: *const c_char, mode: u32) -> c_int;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn open(path: *const c_char, flags: c_int, mode: u32) -> c_int;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn _exit(status: c_int) -> !;

    fn sceUserServiceInitialize(params: *const c_void) -> c_int;
    fn sceUserServiceGetInitialUser(user_id: *mut i32) -> c_int;
    fn scePadInit() -> c_int;

    fn nuvio_gfx_init() -> c_int;
    fn nuvio_gfx_present_ui(argb_1080p: *const u32, w: c_int, h: c_int);
    fn nuvio_gfx_shutdown();
    fn evo_agc_runtime_log_output(when: *const c_char);

    fn nuvio_player_open_start(url: *const c_char, user_id: c_int) -> c_int;
    fn nuvio_player_open_poll() -> c_int;
    fn nuvio_player_open_cancel();
    fn nuvio_player_set_duration_hint(seconds: c_int);
    fn nuvio_player_state(pos_ms: *mut i64, dur_ms: *mut i64, file_bytes: *mut i64) -> c_int;
    fn nuvio_player_hold_start(on: c_int);
    fn nuvio_player_seek_to(pos_ms: i64) -> c_int;
    fn nuvio_gfx_menu_sharp(on: c_int);
    fn nuvio_preview_want(ms: i64);
    fn nuvio_preview_stop();
    fn nuvio_subtimes_ask();
    fn nuvio_subtimes_seen(stream: c_int, ms: *mut i64, cap: c_int) -> c_int;
    fn nuvio_subtimes(stream: c_int, ms: *mut i64, cap: c_int) -> c_int;
    fn nuvio_preview_take(ms: i64, have: c_int, px: *mut u32, w: *mut c_int, h: *mut c_int, exact: *mut c_int) -> c_int;
    fn nuvio_preview_ahead(on: c_int);
    fn nuvio_preview_row(ms: i64, step: i64);
    fn nuvio_preview_find(ms: i64, off: *mut i64) -> c_int;
    fn nuvio_player_row(quads: *const gpu_ui::Quad, back: c_int, n: c_int);
    fn nuvio_row_init() -> c_int;
    fn nuvio_player_stats(out: *mut info::Stats, helper: c_int);
    fn nuvio_player_codec() -> *const c_char;
    fn evo_agc_runtime_read_scanout(bgra: *mut u32, w: c_int, h: c_int);
    fn nuvio_ui_texture(id: u32, argb: *const u32, w: c_int, h: c_int, white: c_int) -> c_int;
    fn nuvio_player_frame_ready() -> c_int;
    fn nuvio_player_ended() -> c_int;
    fn nuvio_now_ms() -> i64;
    fn nuvio_player_present_tick(
        osd_argb: *const u32,
        osd_w: c_int,
        osd_h: c_int,
        show_osd: c_int,
        osd_dirty: c_int,
    ) -> c_int;
    fn nuvio_player_set_paused(paused: c_int);
    fn nuvio_player_set_buffer_mb(mb: c_int);
    fn nuvio_player_set_audio_output(setting: c_int, delay_ms: c_int);
    fn nuvio_player_set_hdr(on: c_int, peak: c_int);
    fn nuvio_player_audio_output() -> *const c_char;
    fn nuvio_player_set_subtitle_delay(ms: c_int);
    fn nuvio_player_subtitle_image_update(visible: *mut c_int) -> c_int;
    fn nuvio_player_subtitle_image_draw(fb: *mut u32, w: c_int, h: c_int, floor_y: c_int);
    fn nuvio_player_take_dropped() -> c_int;
    fn nuvio_player_chapter(i: c_int, start_ms: *mut i64, title: *mut c_char, cap: c_int) -> c_int;
    fn nuvio_player_buffered_ms(full: *mut c_int) -> c_int;
    fn nuvio_player_get_hud(buf: *mut c_char, cap: c_int);
    fn nuvio_player_close();
    fn nuvio_player_last_error() -> *const c_char;
    fn nuvio_player_stream_info() -> *const c_char;
    fn nuvio_sfx_play(kind: c_int, vol: c_int);
    fn nuvio_sfx_stop() -> c_int;
    fn nuvio_sfx_state() -> c_int;
}

struct LibcAlloc;
unsafe impl GlobalAlloc for LibcAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        malloc(layout.size()) as *mut u8
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        free(ptr as *mut c_void);
    }
    unsafe fn realloc(&self, ptr: *mut u8, _layout: Layout, new_size: usize) -> *mut u8 {
        realloc(ptr as *mut c_void, new_size) as *mut u8
    }
}

#[global_allocator]
static ALLOC: LibcAlloc = LibcAlloc;

static mut LOG_FD: c_int = -1;

fn write_u32_dec(buf: &mut [u8], pos: &mut usize, mut v: u32) {
    let mut tmp = [0u8; 16];
    let mut n = 0usize;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while v > 0 {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
    }
    for i in (0..n).rev() {
        if *pos < buf.len() {
            buf[*pos] = tmp[i];
            *pos += 1;
        }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    unsafe {
        let mut buf = [0u8; 256];
        let mut pos = 0usize;
        let prefix = b"[nuvio-rs] PANIC at ";
        for &b in prefix {
            if pos < buf.len() {
                buf[pos] = b;
                pos += 1;
            }
        }
        if let Some(loc) = info.location() {
            for &b in loc.file().as_bytes() {
                if pos + 24 < buf.len() {
                    buf[pos] = b;
                    pos += 1;
                }
            }
            if pos < buf.len() { buf[pos] = b':'; pos += 1; }
            write_u32_dec(&mut buf, &mut pos, loc.line());
            if pos < buf.len() { buf[pos] = b':'; pos += 1; }
            write_u32_dec(&mut buf, &mut pos, loc.column());
        } else {
            for &b in b"unknown" {
                if pos < buf.len() { buf[pos] = b; pos += 1; }
            }
        }
        log_bytes(LOG_FD, &buf[..pos]);
        loop {
            ps5_io::usleep(100_000);
        }
    }
}

fn log_bytes(fd: c_int, msg: &[u8]) {
    unsafe {
        if fd >= 0 {
            let _ = write(fd, msg.as_ptr() as *const c_void, msg.len());
            let _ = write(fd, b"\n".as_ptr() as *const c_void, 1);
        }
        let _ = write(1, msg.as_ptr() as *const c_void, msg.len());
        let _ = write(1, b"\n".as_ptr() as *const c_void, 1);
    }
}

unsafe fn cstr_to_str<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    let mut len = 0usize;
    while *p.add(len) != 0 && len < 240 {
        len += 1;
    }
    let bytes = core::slice::from_raw_parts(p as *const u8, len);
    core::str::from_utf8(bytes).unwrap_or("")
}

fn finish_via_system_exit() -> ! {
    unsafe {
        log_bytes(LOG_FD, b"[nuvio-rs] exit");
        nuvio_gfx_shutdown();
        let _ = ps5_io::sceSystemServiceLoadExec(
            b"exit\0".as_ptr() as *const c_char,
            core::ptr::null(),
        );
        ps5_io::usleep(3_000_000);
        // Still here: the system did not close the app, so it closes itself.
        log_bytes(LOG_FD, b"[nuvio-rs] exit: closing by hand");
        _exit(0)
    }
}

// ---------------------------------------------------------------------------
// Addons / network actions
// ---------------------------------------------------------------------------

fn host_label(url: &str) -> String {
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("http://") {
        r
    } else {
        url
    };
    let end = rest.find(|c| c == '/' || c == '?' || c == '#').unwrap_or(rest.len());
    let mut out = String::new();
    for ch in rest[..end].chars().take(40) {
        out.push(ch);
    }
    out
}

fn sync_addon_rows(state: &mut AppState, store: &AddonStore) {
    let mut rows = Vec::new();
    state.account_addons = store.addons.iter().filter(|a| a.synced).count();
    for a in &store.addons {
        let host = host_label(&a.url);
        if let Some(m) = &a.manifest {
            let stream_capable = m.resources.is_empty()
                || m.resources.iter().any(|r| r.name.eq_ignore_ascii_case("stream"));
            rows.push(AddonRow {
                name: if a.shown_name().is_empty() { host.clone() } else { a.shown_name() },
                version: m.version.clone(),
                host_label: host,
                description: m.description.clone().unwrap_or_default(),
                enabled: a.enabled,
                catalog_count: m.catalogs.len().min(u16::MAX as usize) as u16,
                stream_capable,
                logo: m.logo.clone().unwrap_or_default(),
            });
        } else {
            rows.push(AddonRow {
                name: if a.custom_name.is_empty() { host.clone() } else { a.custom_name.clone() },
                version: String::new(),
                host_label: host,
                description: String::from("Manifest not cached yet"),
                enabled: a.enabled,
                catalog_count: 0,
                stream_capable: false,
                logo: String::new(),
            });
        }
    }
    state.set_addons(rows);
}

/// The helpers do all networking, so they have to run before anything else.
fn start_helpers(fd: c_int) {
    let how = net::start_helper(net::STREAMBUF_PORT, "ps5-streambuf.elf");
    log_bytes(fd, format!("[nuvio-rs] helper streambuf: {}", how).as_bytes());
    // Usenet only for those who set it up.
    fs::ensure_dir("/data/usenet");
    if fs::read_file("/data/usenet/config.json", 1).is_some() {
        let how = net::start_helper(net::USENET_PORT, "ps5-usenet.elf");
        log_bytes(fd, format!("[nuvio-rs] helper usenet: {}", how).as_bytes());
    }
}

/// Closes, and the helper opens it again. Says so first, long enough to be read.
unsafe fn restart(fd: c_int, pad: c_int, fb: &mut Vec<u32>, images: &mut ImageStore) -> ! {
    // Without the helper it only closes.
    let ok = net::relaunch();
    log_bytes(fd, format!("[nuvio-rs] restart: helper opens it again={}", ok).as_bytes());
    let say = if ok { "Restarting. Nuvio opens again by itself." } else { "Closing. Please open Nuvio again." };
    let mut screen = gfx::LoadingScreen::new(None);
    let t0 = nuvio_now_ms();
    while nuvio_now_ms() - t0 < 1500 {
        screen.draw(fb, images, nuvio_now_ms() as u32, say, None);
        present(fb);
        ps5_io::usleep(16_000);
    }
    nuvio_sfx_stop();
    if pad >= 0 {
        ps5_io::scePadClose(pad);
    }
    finish_via_system_exit()
}

/// Opened again before the update was in place: this is still the old version. Waits for
/// the end, closes, and the helper opens the new one. Goes on when there is nothing to wait for.
unsafe fn finish_update(fd: c_int) {
    let ask = || net::get(net::STREAMBUF_PORT, "/update", &[], 2, 4096).filter(|r| r.ok()).map(|r| r.body);
    if !ask().map_or(false, |b| AppState::update_in_the_way(&b)) || !net::relaunch() {
        return;
    }
    log_bytes(fd, b"[nuvio-rs] opened during an update: waiting for it");
    let mut fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
    let mut images = ImageStore::new();
    let mut screen = gfx::LoadingScreen::new(None);
    let t0 = nuvio_now_ms();
    let mut asked = t0;
    while nuvio_now_ms() - t0 < 60_000 {
        let now = nuvio_now_ms();
        screen.draw(&mut fb, &mut images, now as u32, "Finishing the update.", None);
        present(&fb);
        if now - asked > 500 {
            asked = now;
            match ask() {
                Some(b) if b.windows(14).any(|w| w == b"\"state\":\"done\"") => {
                    log_bytes(fd, b"[nuvio-rs] the update is in place: restarting");
                    finish_via_system_exit();
                }
                Some(b) if AppState::update_in_the_way(&b) => {}
                // It failed: the old files are back and this version goes on.
                _ => break,
            }
        }
        ps5_io::usleep(16_000);
    }
}

/// Starts the helpers behind a loading screen. Circle goes on without them.
unsafe fn wait_for_helpers(fd: c_int, pad: c_int, state: &mut AppState) {
    let mut fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
    let mut images = ImageStore::new();
    let mut screen = gfx::LoadingScreen::new(None);
    let mut prev = u32::MAX;
    let t0 = nuvio_now_ms();
    let mut skipped = false;
    let mut job = || {
        net::waiter_begin();
        start_helpers(fd);
        refresh_health(fd, state);
        net::waiter_end();
    };
    let mut tick = || {
        if pad_pressed(pad, &mut prev).0 & ps5_io::BTN_CIRCLE != 0 {
            skipped = true;
            net::give_up();
        }
        let now = nuvio_now_ms();
        screen.draw(&mut fb, &mut images, now as u32, if skipped { "Stopping." } else { "Starting Nuvio." }, None);
        present(&fb);
    };
    bg::run_beside(&mut job, &mut tick);
    log_bytes(fd, format!("[nuvio-rs] helpers done in {} ms skipped={}", nuvio_now_ms() - t0, skipped).as_bytes());
}

fn refresh_health(fd: c_int, state: &mut AppState) {
    state.streambuf_ok = net::get(net::STREAMBUF_PORT, "/health", &[], 2, 2048)
        .map(|r| r.ok())
        .unwrap_or(false);
    if let Some(r) = net::get(net::USENET_PORT, "/health", &[], 2, 4096) {
        if r.ok() {
            state.usenet_health = usenet_cfg::parse_health(&r.body);
        }
    }
    log_bytes(
        fd,
        format!(
            "[nuvio-rs] services: streambuf={} usenet_ok={} configured={} conns={} indexers={}",
            state.streambuf_ok,
            state.usenet_health.ok,
            state.usenet_health.configured,
            state.usenet_health.conns,
            state.usenet_health.indexers_count
        )
        .as_bytes(),
    );
}

fn detail_to_meta_update(state: &mut AppState, idx: usize, detail: &addons::MetaDetail) {
    let item = match state.metas.get_mut(idx) {
        Some(m) => m,
        None => return,
    };
    item.saved = false;
    if !detail.name.is_empty() {
        item.name = detail.name.clone();
    }
    if let Some(d) = &detail.description {
        if !d.is_empty() {
            item.description = d.clone();
        }
    }
    if let Some(p) = &detail.poster {
        if !p.is_empty() {
            item.poster = models::normalize_image_url(p);
        }
    }
    if let Some(b) = &detail.background {
        if !b.is_empty() {
            item.background = models::normalize_image_url(b);
        }
    }
    if let Some(l) = &detail.logo {
        if !l.is_empty() {
            item.logo = models::normalize_logo_url(l);
        }
    }
    if let Some(r) = &detail.imdb_rating {
        item.imdb_rating = r.clone();
    }
    if let Some(rel) = &detail.release_info {
        item.year = parse_year(rel, item.year);
        if item.rating.is_empty() || item.rating.chars().all(|c| c.is_ascii_digit()) {
            item.rating = rel.clone();
        }
    }
    if let Some(ar) = &detail.age_rating {
        if !ar.is_empty() {
            item.rating = ar.clone();
        }
    }
    if let Some(rt) = &detail.runtime {
        if !rt.is_empty() {
            item.runtime = rt.clone();
        }
    }
    if let Some(st) = &detail.status {
        if !st.is_empty() {
            item.status = st.clone();
        }
    }
    if let Some(c) = &detail.country {
        item.country = c.clone();
    }
    if let Some(l) = &detail.language {
        item.language = l.clone();
    }
    if !detail.cast.is_empty() {
        item.cast = detail.cast.clone();
        item.people = detail.people.clone();
    }
    if !detail.director.is_empty() {
        item.director = detail.director.join(", ");
    } else if !detail.writer.is_empty() && item.director.is_empty() {
        item.director = detail.writer.join(", ");
    }
    if let Some(t) = &detail.trailer_source {
        item.trailer = t.clone();
    }
    if !detail.genres.is_empty() {
        item.genres = detail.genres.clone();
    }
    if item.media_type == MediaType::Series && !detail.videos.is_empty() {
        let mut eps: Vec<Episode> = Vec::new();
        for v in &detail.videos {
            if let (Some(s), Some(e)) = (v.season, v.episode) {
                if s == 0 && e == 0 {
                    continue;
                }
                eps.push(Episode {
                    id: v.id.clone(),
                    season: s,
                    episode: e,
                    title: v.name.clone().unwrap_or_default(),
                    overview: v.description.clone().unwrap_or_default(),
                    thumbnail: v.thumbnail.clone().unwrap_or_default(),
                    released: v.released.clone().unwrap_or_default(),
                    runtime: v.runtime.unwrap_or(0),
                });
            }
        }
        if !eps.is_empty() {
            eps.sort_by(|a, b| a.season.cmp(&b.season).then(a.episode.cmp(&b.episode)));
            item.episodes = eps;
        }
    }
    // Next to its own ID, never in its place: library and progress go by that one.
    if let Some(imdb) = &detail.imdb_id {
        if imdb.starts_with("tt") && !item.id.starts_with("tt") {
            item.imdb = imdb.clone();
        }
    }
}

/// Numbers that tell fresh answers from outdated ones.
#[derive(Default)]
struct Feeds {
    home: u32,
    discover: u32,
    search: u32,
    manifest: u32,
    login: u32,
    streams: u32,
    /// A sign-in check is on its way.
    login_checking: bool,
    /// The same for TorBox, and its answer.
    debrid: u32,
    debrid_checking: bool,
    debrid_step: Option<TokenResult>,
    manifests_left: usize,
    home_left: usize,
    /// Sources: found torrents, and when the last add-on answered.
    torrents: usize,
    torbox: bool,
    sources_done_at: i64,
    /// Continue Watching titles being looked up.
    meta: u32,
    meta_ids: Vec<String>,
    meta_left: usize,
    files: u32,
    /// Photos of the cast, and for which title.
    cast: u32,
    cast_for: String,
    /// The page of a person.
    person: u32,
    /// When it was asked for, when each answer came (facts, films, series, text), and
    /// whether the time of the pictures is still to be logged.
    person_t0: i64,
    person_ms: [i64; 4],
    person_pictures: bool,
    /// Not before this moment: the next try to send something, and the next sync.
    push_at: i64,
    sync_at: i64,
}

const PAGE_TIMEOUT: i64 = 15;
const WARM_EVERY_MS: i64 = 60_000;
const HOME_FILE_MAX: usize = 8 * 1024 * 1024;

/// Downloads the manifests that are missing; Home reloads when they are in.
/// `again`: also the ones that are there. The old one stays until a new one has arrived.
fn fetch_manifests(feeds: &mut Feeds, store: &AddonStore, again: bool) {
    bg::cancel(Slot::Manifest);
    feeds.manifest += 1;
    feeds.manifests_left = 0;
    for (i, a) in store.addons.iter().enumerate() {
        if a.enabled && (again || a.manifest.is_none()) {
            let url = a.url.clone();
            feeds.manifests_left += 1;
            bg::submit(Slot::Manifest, feeds.manifest, i, true, Box::new(move || {
                match addons::fetch_manifest(&url, PAGE_TIMEOUT, addons::DEFAULT_MAX_BYTES) {
                    Some(m) => Got::Manifest(Box::new(m)),
                    None => Got::Failed,
                }
            }));
        }
    }
}

/// Names, pictures and next episodes for what the account says was watched.
fn request_watch_meta(state: &AppState, feeds: &mut Feeds, store: &AddonStore) {
    bg::cancel(Slot::Meta);
    feeds.meta += 1;
    feeds.meta_ids.clear();
    for (i, (id, series, own)) in state.progress.unresolved().into_iter().enumerate() {
        let kind = if series { "series" } else { "movie" };
        let mut bases = addons::meta_sources(store, &own, kind, &id);
        bases.truncate(3);
        let cinemeta = String::from("https://v3-cinemeta.strem.io");
        if id.starts_with("tt") && !bases.contains(&cinemeta) {
            bases.push(cinemeta);
        }
        feeds.meta_ids.push(id.clone());
        // The first ones are on screen, so they go before the Home rows.
        bg::submit(Slot::Meta, feeds.meta, i, i < 6, Box::new(move || {
            for base in &bases {
                if let Some(m) = addons::fetch_meta(base, kind, &id, 10, addons::DEFAULT_MAX_BYTES) {
                    if !m.name.is_empty() && (!series || !m.videos.is_empty()) {
                        return Got::Meta(Box::new(m));
                    }
                }
            }
            Got::Failed
        }));
    }
    feeds.meta_left = feeds.meta_ids.len();
}

/// The add-on list changed: rebuild rows, then load every Home catalog.
fn reload_catalogs(fd: c_int, state: &mut AppState, feeds: &mut Feeds, store: &AddonStore) {
    sync_addon_rows(state, store);
    state.set_catalogs(feed::list_catalogs(store));
    // What was there the last time, until the add-ons have answered.
    if state.catalogs.iter().zip(&state.home_slots).any(|(c, r)| c.on_home && r.is_none()) {
        let t0 = unsafe { nuvio_now_ms() };
        let body = fs::read_file(&state.progress.beside("home"), HOME_FILE_MAX).unwrap_or_default();
        let n = state.home_saved(&feed::rows_from_json(&body));
        log_bytes(fd, format!("[nuvio-rs] home from the last time: rows={} in {} ms", n, unsafe { nuvio_now_ms() } - t0).as_bytes());
    }
    for s in [Slot::Home, Slot::Discover, Slot::Search] {
        bg::cancel(s);
    }
    feeds.home += 1;
    feeds.discover += 1;
    feeds.search += 1;
    feeds.home_left = 0;
    for (i, c) in state.catalogs.iter().enumerate().filter(|(_, c)| c.on_home) {
        feeds.home_left += 1;
        submit_catalog(Slot::Home, feeds.home, i, c, &[], None);
    }
    log_bytes(fd, format!("[nuvio-rs] catalogs: total={} home={} discover={} searchable={}",
        state.catalogs.len(),
        feeds.home_left,
        state.catalogs.iter().filter(|c| c.in_discover).count(),
        state.catalogs.iter().filter(|c| c.searchable).count(),
    ).as_bytes());
}

fn submit_catalog(slot: Slot, gen: u32, idx: usize, c: &feed::CatalogRef, extra: &[(&str, &str)], skip: Option<u32>) {
    let url = match addons::catalog_request_url(&c.base, &c.type_name, &c.id, extra, skip) {
        Some(u) => u,
        None => return,
    };
    bg::submit(slot, gen, idx, slot != Slot::Home, Box::new(move || {
        match addons::fetch_catalog_url(&url, PAGE_TIMEOUT, addons::DEFAULT_MAX_BYTES) {
            Some(list) => Got::Catalog(list),
            None => Got::Failed,
        }
    }));
}

fn request_discover(state: &mut AppState, feeds: &mut Feeds) {
    state.discover_dirty = false;
    feeds.discover += 1;
    bg::cancel(Slot::Discover);
    if let Some((cat, genre, skip)) = state.discover_request() {
        state.discover_loading = true;
        let extra: Vec<(&str, &str)> = genre.iter().map(|g| ("genre", g.as_str())).collect();
        submit_catalog(Slot::Discover, feeds.discover, 0, &cat, &extra, skip);
    }
}

/// Asks the helper what is in the folder on screen.
fn request_files(state: &mut AppState, feeds: &mut Feeds) {
    state.files.dirty = false;
    feeds.files += 1;
    bg::cancel(Slot::Files);
    let path = format!("/files/list?path={}", net::percent_encode(&state.files.path));
    bg::submit(Slot::Files, feeds.files, 0, true, Box::new(move || {
        // A drive that was asleep needs a moment.
        Got::Files(match net::get(net::STREAMBUF_PORT, &path, &[], 25, 4 * 1024 * 1024) {
            Some(r) if r.ok() => files::parse_listing(&r.body).ok_or("The folder could not be read. Press Cross to try again."),
            Some(_) => Err("The folder could not be opened. Is the drive still connected?"),
            None => Err("The streaming helper did not answer. Press Cross to try again."),
        })
    }));
}

/// Asks the helper for font files; it also copies them from USB drives.
fn request_fonts(state: &mut AppState) {
    state.fonts_dirty = false;
    bg::cancel(Slot::Fonts);
    bg::submit(Slot::Fonts, 0, 0, true, Box::new(|| {
        match net::get(net::STREAMBUF_PORT, "/fonts", &[], 25, 256 * 1024).filter(|r| r.ok()).and_then(|r| files::parse_listing(&r.body)) {
            Some(l) => Got::Fonts(l.items.into_iter().map(|i| i.name).collect()),
            None => Got::Failed,
        }
    }));
}

const FONTS: &str = "/data/nuvio-rs/fonts";
const FONT_MAX: usize = 32 * 1024 * 1024;

/// Loads the chosen subtitle font. A file that crashes the app is only tried once.
fn load_font(fd: c_int, state: &mut AppState) {
    state.font_load = false;
    let problem = try_font(fd, &state.sub_font);
    if !problem.is_empty() {
        state.sub_font.clear();
        state.settings_dirty = true;
        state.toast = String::from(problem);
    }
}

/// Empty when it is in use now. Otherwise what is wrong, and Nuvio's own is used.
fn try_font(fd: c_int, name: &str) -> &'static str {
    let mark = format!("{}/.trying", FONTS);
    let mut problem = "";
    if let Some(f) = panel::FONTS.iter().find(|f| f.0 == name) {
        font::set_own(f.2.to_vec());
        return "";
    }
    if name.is_empty() {
        font::set_own(Vec::new());
        return "";
    }
    if fs::read_file(&mark, 4).map_or(false, |b| !b.is_empty()) {
        problem = "That font does not work, so subtitles use Nuvio's own again.";
    } else {
        let file = fs::read_file(&format!("{}/{}", FONTS, name), FONT_MAX + 1).unwrap_or_default();
        let size = file.len();
        fs::write_file(&mark, b"1");
        if size == 0 || size > FONT_MAX || !font::set_own(file) {
            problem = "That font cannot be used, so subtitles use Nuvio's own.";
        }
        log_bytes(fd, format!("[nuvio-rs] subtitle font: {} bytes, {}", size, if problem.is_empty() { "ok" } else { "refused" }).as_bytes());
    }
    fs::write_file(&mark, b"");
    if !problem.is_empty() {
        font::set_own(Vec::new());
    }
    problem
}

fn request_search(state: &AppState, feeds: &mut Feeds, query: &str) {
    feeds.search += 1;
    bg::cancel(Slot::Search);
    for (i, c) in state.catalogs.iter().enumerate().filter(|(_, c)| c.searchable) {
        submit_catalog(Slot::Search, feeds.search, i, c, &[("search", query)], None);
    }
}

/// Photos and roles for the title on screen.
fn request_cast(state: &AppState, feeds: &mut Feeds) {
    let title = state.title_ref();
    let (names, known) = state.current_detail_meta().map(|m| (m.cast.clone(), m.people.clone())).unwrap_or_default();
    if title.id.is_empty() || state.cast_id == title.id || (names.is_empty() && !title.series) {
        return;
    }
    bg::cancel(Slot::Cast);
    feeds.cast += 1;
    feeds.cast_for = title.id.clone();
    bg::submit(Slot::Cast, feeds.cast, 0, false, Box::new(move || Got::Cast(extras::fetch_cast(&title, &names, known))));
}

/// Who the person on screen is, and what else they are in.
fn request_person(state: &mut AppState, feeds: &mut Feeds) {
    bg::cancel(Slot::Person);
    feeds.person += 1;
    feeds.person_t0 = unsafe { nuvio_now_ms() };
    feeds.person_ms = [0; 4];
    feeds.person_pictures = true;
    if let Some(p) = state.people.last_mut() {
        p.today = people::day_of(unix_now());
    }
    if let Some((who, series_now)) = state.person_asks(feeds.person) {
        submit_catalog(Slot::Person, feeds.person, 1, &feed::cinemeta("movie"), &[("search", &who.name)], None);
        if series_now {
            request_series(feeds, who.id);
        }
        bg::submit(Slot::Person, feeds.person, 0, true, Box::new(move || Got::Person(people::fetch_facts(&who).map(Box::new))));
    }
}

fn request_series(feeds: &Feeds, id: u64) {
    bg::submit(Slot::Person, feeds.person, 3, true, Box::new(move || Got::Shows(people::fetch_shows(id))));
}

/// Most add-ons do not say how long each episode is.
fn request_lengths(state: &AppState) {
    let title = state.title_ref();
    let imdb = match (state.current_detail_meta(), title.imdb()) {
        (Some(m), Some(i)) if !m.episodes.is_empty() && m.episodes.iter().any(|e| e.runtime == 0) => String::from(i),
        _ => return,
    };
    let id = state.current_detail_meta().map(|m| m.id.clone()).unwrap_or_default();
    bg::cancel(Slot::Lengths);
    bg::submit(Slot::Lengths, 0, 0, false, Box::new(move || Got::Lengths(id, extras::fetch_lengths(&imdb))));
}

/// Some add-ons (BingeCat) give no trailer: ask the others, then Cinemeta.
fn request_trailer(state: &AppState, store: &AddonStore) {
    let m = match state.current_detail_meta() {
        Some(m) if m.trailer.is_empty() && !m.id.is_empty() => m,
        _ => return,
    };
    let (kind, own, id) = (m.media_type.api_str(), m.id.clone(), String::from(m.lookup_id()));
    let mut bases = addons::meta_sources(store, "", kind, &id);
    bases.retain(|b| *b != m.addon_base);
    bases.truncate(4);
    let cinemeta = String::from(addons::DEFAULT_ADDON_URL);
    if id.starts_with("tt") && !bases.contains(&cinemeta) {
        bases.insert(0, cinemeta);
    }
    bg::cancel(Slot::Trailer);
    bg::submit(Slot::Trailer, 0, 0, true, Box::new(move || {
        let found = bases.iter().find_map(|b| addons::fetch_meta(b, kind, &id, 8, addons::DEFAULT_MAX_BYTES).and_then(|d| d.trailer_source));
        Got::Trailer(format!("{}\u{1}{}", own, found.unwrap_or_default()))
    }));
}

/// Writes the library and what waits to be sent, when they changed.
fn save_shared(state: &mut AppState) -> bool {
    if !state.share_dirty || robot::active() {
        return true;
    }
    state.share_dirty = false;
    let a = state.library.save();
    state.outbox.save() && a
}

/// How long to wait after something could not be sent, and between two syncs.
const PUSH_RETRY_MS: i64 = 120_000;
const SYNC_EVERY_MS: i64 = 30 * 60_000;

/// Sends what is waiting; only with sharing on, and one account request at a time.
fn start_push(state: &mut AppState, feeds: &mut Feeds, acc: &Account, now: i64) {
    if !state.share || state.outbox.ops.is_empty() || state.account_busy || !acc.signed_in() || acc.profile == 0 || now < feeds.push_at || robot::active() {
        return;
    }
    feeds.push_at = now + PUSH_RETRY_MS;
    state.account_busy = true;
    let mut mine = acc.clone();
    let ops = state.outbox.ops.clone();
    bg::submit(Slot::Sync, 0, 0, true, Box::new(move || {
        let (sent, error) = mine.push(&ops);
        Got::Pushed(Box::new(mine), sent, error)
    }));
}

fn finish_push(fd: c_int, state: &mut AppState, feeds: &mut Feeds, acc: &mut Account, fresh: Account, sent: &[u32], error: &str) {
    state.account_busy = false;
    if !acc.signed_in() {
        return;
    }
    if acc.profile == fresh.profile {
        state.sent_to_account(sent);
    }
    acc.access = fresh.access;
    acc.refresh = fresh.refresh;
    let _ = acc.save();
    log_bytes(fd, format!("[nuvio-rs] shared with the account: {} sent, {} waiting {}", sent.len(), state.outbox.ops.len(), error).as_bytes());
    if error.is_empty() {
        feeds.push_at = 0;
    }
    // Another profile was picked while this was on its way.
    if state.profile_pending.take().is_some() {
        start_sync(state, acc);
    }
}

// -- Nuvio account ----------------------------------------------------------

fn show_account(state: &mut AppState, acc: &Account) {
    state.account_signed_in = acc.signed_in();
    state.account_email = if acc.email.is_empty() && acc.signed_in() { String::from("Signed in") } else { acc.email.clone() };
    state.account_profile = acc.profile;
    state.account_profile_name = acc.profile_name.clone();
}

fn load_progress(state: &mut AppState, acc: &Account) {
    state.progress = progress::Progress::load(&acc.email, acc.profile);
    state.choices = choices::Choices::load(state.progress.choices_path());
    state.library = share::Library::load(state.progress.beside("library"));
    state.outbox = share::Outbox::load(state.progress.beside("outbox"));
    if !state.share {
        state.outbox.ops.clear();
    } else if acc.signed_in() && acc.profile != 0 {
        state.queue_saved();
    }
    state.files.load_marks();
    state.rebuild_home();
}

/// The TV asks who is watching when there is a choice or a lock.
fn needs_picker(state: &AppState, acc: &Account) -> bool {
    state.account_profiles.len() > 1 || state.account_profiles.iter().any(|p| p.index == acc.profile && p.locked)
}

fn open_gate(state: &mut AppState) {
    state.focus_screen(Screen::Account);
    state.open_profile_picker();
    state.profile_gate = true;
}

/// Switches to a profile and goes Home; its add-ons follow when the sync is done.
fn pick_profile(state: &mut AppState, acc: &mut Account, index: u32, name: String) {
    state.go_home();
    if acc.profile == index {
        return;
    }
    acc.profile = index;
    acc.profile_name = name;
    show_account(state, acc);
    state.home_rows.clear();
    load_progress(state, acc);
    state.toast = format!("Loading {}'s add-ons", acc.profile_name);
    if state.account_busy {
        state.profile_pending = Some(index);
    } else {
        let _ = acc.save();
        start_sync(state, acc);
    }
}

fn start_sync(state: &mut AppState, acc: &Account) {
    if !acc.signed_in() || state.account_busy {
        return;
    }
    state.account_busy = true;
    state.account_error = false;
    let mut mine = acc.clone();
    let ops = if state.share && !robot::active() { state.outbox.ops.clone() } else { Vec::new() };
    bg::submit(Slot::Sync, 0, 0, true, Box::new(move || {
        let r = mine.sync(&ops);
        Got::Synced(Box::new(mine), r)
    }));
}

fn sign_out(fd: c_int, state: &mut AppState, feeds: &mut Feeds, store: &mut AddonStore, acc: &mut Account) {
    *acc = Account::default();
    let _ = acc.save();
    // What was not sent stays behind with this account.
    state.outbox.ops.clear();
    state.share_dirty = true;
    let _ = save_shared(state);
    state.recent_searches.clear();
    state.settings_dirty = true;
    state.profile_pending = None;
    load_progress(state, acc);
    state.home_rows.clear();
    store.remove_synced();
    if store.addons.is_empty() {
        let _ = store.install(addons::DEFAULT_ADDON_URL, None);
    }
    let _ = addons::save_addons(store, addons::ADDONS_PATH);
    state.account_profiles.clear();
    state.account_picking = false;
    state.account_focus = 0;
    show_account(state, acc);
    fetch_manifests(feeds, store, false);
    reload_catalogs(fd, state, feeds, store);
    log_bytes(fd, b"[nuvio-rs] account signed out");
}

fn finish_sync(
    fd: c_int,
    state: &mut AppState,
    feeds: &mut Feeds,
    store: &mut AddonStore,
    acc: &mut Account,
    fresh: Account,
    result: Result<account::SyncData, &'static str>,
) {
    state.account_busy = false;
    if !acc.signed_in() {
        return;
    }
    let before = acc.profile;
    *acc = fresh;
    if !matches!(&result, Err(m) if *m == account::SIGNED_OUT) {
        if let Some(idx) = state.profile_pending.take() {
            // Another profile was picked while this one was loading.
            acc.profile = idx;
            acc.profile_name = acc.profiles.iter().find(|p| p.index == idx).map(|p| p.name.clone()).unwrap_or_default();
            let _ = acc.save();
            show_account(state, acc);
            start_sync(state, acc);
            return;
        }
    }
    let _ = acc.save();
    show_account(state, acc);
    if acc.profile != before {
        load_progress(state, acc);
    }
    let first_time = state.onboarding;
    if first_time {
        state.end_onboarding();
    }
    match result {
        Ok(data) => {
            if acc.profile == before {
                state.sent_to_account(&data.sent);
            }
            if !data.sent.is_empty() || !data.send_error.is_empty() {
                log_bytes(fd, format!("[nuvio-rs] shared with the account: {} sent, {} waiting {}", data.sent.len(), state.outbox.ops.len(), data.send_error).as_bytes());
            }
            if let Some(remote) = data.library {
                log_bytes(fd, format!("[nuvio-rs] library: {} titles in the account", remote.len()).as_bytes());
                state.library.merge(remote, &state.outbox);
                state.share_dirty = true;
            }
            let _ = save_shared(state);
            match &data.watch {
                Some(w) => {
                    state.now = unix_now();
                    state.progress.merge(w, state.now * 1000);
                    let _ = state.progress.save();
                    state.rebuild_home();
                    request_watch_meta(state, feeds, store);
                    log_bytes(fd, format!("[nuvio-rs] watch sync: progress={} watched={} titles={} to look up={}",
                        w.progress.len(), w.watched.len(), state.progress.entries.len(), feeds.meta_left).as_bytes());
                }
                None if data.addons.is_some() => log_bytes(fd, b"[nuvio-rs] watch sync: no answer"),
                None => {}
            }
            state.account_profiles = data.profiles;
            state.account_focus = state.account_focus.min(state.account_profiles.len().saturating_sub(1));
            let choose = needs_picker(state, acc);
            if first_time && choose {
                open_gate(state);
            } else if state.profile_gate && !choose {
                state.go_home();
            }
            match data.addons {
                None => {
                    state.account_message = String::from("Pick a profile to load its add-ons.");
                    open_gate(state);
                    log_bytes(fd, format!("[nuvio-rs] account sync: {} profiles, none chosen", state.account_profiles.len()).as_bytes());
                }
                Some(list) => {
                    let changed = store.apply_remote(&list);
                    log_bytes(fd, format!("[nuvio-rs] account sync ok: addons={} changed={}", list.len(), changed).as_bytes());
                    state.account_message = if list.is_empty() {
                        String::from("This profile has no add-ons yet.")
                    } else {
                        format!("{} add-ons synced", list.len())
                    };
                    if !changed && matches!(state.screen, Screen::Settings | Screen::Addons) {
                        state.toast = String::from("Add-ons are up to date");
                    }
                    if !changed {
                        state.rebuild_home();
                    }
                    if changed {
                        let _ = addons::save_addons(store, addons::ADDONS_PATH);
                        state.toast = state.account_message.clone();
                        fetch_manifests(feeds, store, false);
                        reload_catalogs(fd, state, feeds, store);
                    }
                    if core::mem::take(&mut state.share_notice) {
                        state.settings_dirty = true;
                        state.toast = String::from(app::SYNC_NOTICE);
                    }
                }
            }
        }
        Err(msg) => {
            log_bytes(fd, format!("[nuvio-rs] account sync failed: {}", msg).as_bytes());
            state.account_message = String::from(msg);
            state.account_error = true;
            if first_time || (state.profile_gate && state.account_profiles.is_empty()) {
                state.go_home();
                state.toast = String::from(msg);
            }
            if msg == account::SIGNED_OUT {
                // Keep the add-ons that are here; only the session is gone.
                acc.access.clear();
                acc.refresh.clear();
                let _ = acc.save();
                show_account(state, acc);
                state.account_focus = 0;
                state.toast = String::from(msg);
            } else if matches!(state.screen, Screen::Settings | Screen::Addons) {
                state.toast = String::from(msg);
            }
        }
    }
}

/// Applies finished downloads. Returns true when the screen changed.
fn pump_background(fd: c_int, state: &mut AppState, feeds: &mut Feeds, store: &mut AddonStore, acc: &mut Account) -> bool {
    let mut changed = false;
    // A few per pass, so a burst of answers never stalls the controller.
    for _ in 0..3 {
        let done = match bg::take() {
            Some(d) => d,
            None => break,
        };
        changed = true;
        match (done.slot, done.got) {
            (Slot::Home, got) if done.gen == feeds.home => {
                match &got {
                    Got::Catalog(list) => state.home_result(done.idx, list),
                    _ => log_bytes(fd, format!("[nuvio-rs] home catalog {} did not answer", done.idx).as_bytes()),
                }
                feeds.home_left = feeds.home_left.saturating_sub(1);
                if feeds.home_left == 0 {
                    log_bytes(fd, format!("[nuvio-rs] home ready: rows={} titles={}", state.home_rows.len(), state.metas.len()).as_bytes());
                    let _ = fs::write_file_str(&state.progress.beside("home"), &state.home_to_json());
                }
            }
            (Slot::Discover, got) if done.gen == feeds.discover => {
                state.discover_result(if let Got::Catalog(l) = &got { Some(l.as_slice()) } else { None });
                if state.screen == Screen::Discover && state.discover_near_end() {
                    request_discover(state, feeds);
                }
            }
            (Slot::Search, got) if done.gen == feeds.search => {
                state.search_result(done.idx, if let Got::Catalog(l) = &got { Some(l.as_slice()) } else { None });
                if state.search_pending == 0 {
                    log_bytes(fd, format!("[nuvio-rs] search done: rows={}", state.visible_search_rows().len()).as_bytes());
                }
            }
            (Slot::Manifest, got) if done.gen == feeds.manifest => {
                match (got, store.addons.get_mut(done.idx)) {
                    (Got::Manifest(m), Some(a)) => a.manifest = Some(*m),
                    _ => log_bytes(fd, format!("[nuvio-rs] add-on {} did not answer", done.idx).as_bytes()),
                }
                feeds.manifests_left = feeds.manifests_left.saturating_sub(1);
                if feeds.manifests_left == 0 {
                    let _ = addons::save_addons(store, addons::ADDONS_PATH);
                    // Asking for every row again only when there is something new.
                    if feed::list_catalogs(store) != state.catalogs {
                        reload_catalogs(fd, state, feeds, store);
                    } else {
                        sync_addon_rows(state, store);
                    }
                    if !state.progress.unresolved().is_empty() {
                        request_watch_meta(state, feeds, store);
                    }
                }
            }
            (Slot::Meta, got) if done.gen == feeds.meta => {
                if let (Got::Meta(m), Some(id)) = (got, feeds.meta_ids.get(done.idx)) {
                    state.progress.resolve(id, &m, state.now * 1000);
                    state.rebuild_home();
                }
                feeds.meta_left = feeds.meta_left.saturating_sub(1);
                if feeds.meta_left == 0 {
                    if !robot::active() {
                        let _ = state.progress.save();
                    }
                    log_bytes(fd, format!("[nuvio-rs] continue watching ready: shown={} without details={}",
                        state.progress.entries.iter().filter(|e| e.visible()).count(), state.progress.unresolved().len()).as_bytes());
                }
            }
            (Slot::Source, got) if done.gen == feeds.streams => {
                let name = state.source_chips.get(done.idx).map(|c| c.name.clone()).unwrap_or_default();
                let list = match got {
                    Got::Sources(list, torrents) => {
                        log_bytes(fd, format!("[nuvio-rs] {}: {} sources (torrents found={})", name, list.len(), torrents).as_bytes());
                        feeds.torrents += torrents;
                        Some(list)
                    }
                    _ => {
                        log_bytes(fd, format!("[nuvio-rs] {}: no answer", name).as_bytes());
                        None
                    }
                };
                state.source_result(done.idx, list);
                if !state.sources_loading() {
                    finish_sources(fd, state, feeds);
                }
            }
            (Slot::Login, got) if done.gen == feeds.login => {
                feeds.login_checking = false;
                match got {
                    // The user left before the code arrived.
                    Got::LoginStarted(_) if state.screen != Screen::Account => state.account_busy = false,
                    Got::LoginStarted(Ok(s)) => {
                        state.account_busy = false;
                        log_bytes(fd, b"[nuvio-rs] account sign-in started");
                        state.account_message = String::from("Scan QR and sign in on your phone");
                        state.account_login = Some(s);
                    }
                    Got::LoginStarted(Err(msg)) => {
                        state.account_busy = false;
                        log_bytes(fd, format!("[nuvio-rs] account sign-in failed: {}", msg).as_bytes());
                        state.account_message = String::from(msg);
                        state.account_error = true;
                    }
                    Got::LoginStep(LoginStep::Pending) if state.account_login.is_some() => {
                        state.account_message = String::from("Waiting for approval on your phone.");
                    }
                    Got::LoginStep(LoginStep::Ended(msg)) => {
                        log_bytes(fd, format!("[nuvio-rs] account sign-in ended: {}", msg).as_bytes());
                        state.account_login = None;
                        state.account_message = String::from(msg);
                        state.account_error = true;
                    }
                    Got::LoginStep(LoginStep::SignedIn(a)) => {
                        *acc = a;
                        let saved = acc.save();
                        log_bytes(fd, format!("[nuvio-rs] account signed in, saved={}", saved).as_bytes());
                        state.account_login = None;
                        state.account_focus = 0;
                        state.account_message = String::from("Loading sync data\u{2026}");
                        show_account(state, acc);
                        start_sync(state, acc);
                    }
                    _ => {}
                }
            }
            (Slot::Debrid, Got::DebridStep(step)) if done.gen == feeds.debrid => {
                feeds.debrid_checking = false;
                feeds.debrid_step = Some(step);
            }
            (Slot::Fonts, Got::Fonts(list)) => state.fonts = list,
            (Slot::Files, Got::Files(list)) if done.gen == feeds.files => {
                state.files.result(list);
                log_bytes(fd, format!("[nuvio-rs] files: {} items {}", state.files.items.len(), state.files.error).as_bytes());
            }
            (Slot::Sync, Got::Synced(fresh, result)) => {
                feeds.sync_at = unsafe { nuvio_now_ms() } + SYNC_EVERY_MS;
                finish_sync(fd, state, feeds, store, acc, *fresh, result)
            }
            (Slot::Sync, Got::Pushed(fresh, sent, error)) => finish_push(fd, state, feeds, acc, *fresh, &sent, &error),
            (Slot::Detail, Got::Detail(id, d)) => detail_arrived(state, feeds, store, &id, d.as_deref()),
            (Slot::Trailer, Got::Trailer(s)) => {
                let (id, link) = s.split_once('\u{1}').unwrap_or(("", ""));
                log_bytes(fd, format!("[nuvio-rs] trailer from another add-on: {}", if link.is_empty() { "none" } else { "found" }).as_bytes());
                for m in state.metas.iter_mut().filter(|m| !link.is_empty() && m.id == id && m.trailer.is_empty()) {
                    m.trailer = String::from(link);
                    changed = true;
                }
            }
            (Slot::Lengths, Got::Lengths(id, list)) => {
                let mut n = 0;
                for m in state.metas.iter_mut().filter(|m| m.id == id) {
                    for e in m.episodes.iter_mut().filter(|e| e.runtime == 0) {
                        if let Some(l) = list.iter().find(|l| l.0 == e.season && l.1 == e.episode) {
                            e.runtime = l.2;
                            n += 1;
                        }
                    }
                }
                changed |= n > 0;
                log_bytes(fd, format!("[nuvio-rs] episode lengths: {} known, {} filled in", list.len(), n).as_bytes());
            }
            (Slot::Update, got) if done.idx == 1 => {
                state.update_progress(if let Got::Bytes(b) = &got { Some(b) } else { None });
                if !matches!(state.update_stage, app::UpdateStage::Working(_)) {
                    log_bytes(fd, format!("[nuvio-rs] update: {:?}", state.update_stage).as_bytes());
                }
            }
            (Slot::Update, got) => {
                // Without an answer it is tried again at the next start.
                if let Got::Bytes(body) = got {
                    state.update_answer(&body, unix_now());
                    if !robot::active() && fs::write_file_str(app::SETTINGS_PATH, &state.settings_to_json()) {
                        state.settings_dirty = false;
                    }
                }
                log_bytes(fd, format!("[nuvio-rs] newest version: {} (this is {})", if state.update_latest.is_empty() { "unknown" } else { &state.update_latest }, app::VERSION).as_bytes());
            }
            (Slot::Person, got) if done.gen == feeds.person && state.person().map_or(false, |p| p.asked == done.gen) => {
                let (at, answer) = match got {
                    Got::Person(facts) => (0, people::Answer::Facts(facts.map(|f| *f))),
                    Got::Catalog(list) => (1, people::Answer::Films(list)),
                    // The films are the only answer that can fail this way.
                    Got::Failed => (1, people::Answer::Films(Vec::new())),
                    Got::Shows(list) => (2, people::Answer::Series(list)),
                    Got::Bio(s) => (3, people::Answer::Bio(s)),
                    _ => continue,
                };
                feeds.person_ms[at] = unsafe { nuvio_now_ms() } - feeds.person_t0;
                for next in state.person_answer(answer) {
                    match next {
                        people::Next::Series(id) => request_series(feeds, id),
                        people::Next::Bio(name, born) => bg::submit(Slot::Person, feeds.person, 2, true, Box::new(move || Got::Bio(people::fetch_bio(&name, &born)))),
                    }
                }
                if let Some(p) = state.person().filter(|p| p.wait == 0) {
                    let [facts, films, series, bio] = feeds.person_ms;
                    log_bytes(fd, format!("[nuvio-rs] person: {} titles, {} letters of text, photo {}", p.titles().len(), p.bio.len(), !p.facts.photo.is_empty()).as_bytes());
                    log_bytes(fd, format!("[nuvio-rs] person answers after ms: facts={} films={} series={} bio={}", facts, films, series, bio).as_bytes());
                }
            }
            (Slot::Cast, Got::Cast(list)) if done.gen == feeds.cast => {
                log_bytes(fd, format!("[nuvio-rs] cast: {} people, {} photos", list.len(), list.iter().filter(|p| !p.photo.is_empty()).count()).as_bytes());
                state.cast = list;
                state.cast_id = feeds.cast_for.clone();
            }
            _ => {}
        }
    }
    changed
}

/// Asks for the details of a title: its own add-on first, then the others.
/// Some catalogs only list titles and leave the details to another add-on.
fn load_meta_detail(state: &mut AppState, store: &AddonStore, idx: usize) {
    let (own, kind, id) = match state.metas.get(idx) {
        Some(m) => (m.addon_base.clone(), m.media_type.api_str(), m.id.clone()),
        None => return,
    };
    if let Some(detail) = find_meta(&addons::meta_sources(store, &own, kind, &id), kind, &id) {
        detail_to_meta_update(state, idx, &detail);
    }
}

fn find_meta(bases: &[String], kind: &str, id: &str) -> Option<addons::MetaDetail> {
    bases.iter().take(3).find_map(|b| addons::fetch_meta(b, kind, id, 8, addons::DEFAULT_MAX_BYTES).filter(|d| !d.name.is_empty()))
}

/// The page of a title opens at once with what its card knew; this brings the rest.
fn request_detail(state: &AppState, store: &AddonStore) {
    if let Some(m) = state.current_detail_meta() {
        let (kind, id) = (m.media_type.api_str(), m.id.clone());
        let bases = addons::meta_sources(store, &m.addon_base, kind, &id);
        bg::cancel(Slot::Detail);
        bg::submit(Slot::Detail, 0, 0, true, Box::new(move || {
            let found = find_meta(&bases, kind, &id);
            Got::Detail(id, found.map(Box::new))
        }));
    }
}

fn detail_arrived(state: &mut AppState, feeds: &mut Feeds, store: &AddonStore, id: &str, detail: Option<&addons::MetaDetail>) {
    let here = state.screen == app::Screen::Detail && state.current_detail_meta().map_or(false, |m| m.id == id);
    let idx = if here { Some(state.detail_meta_idx) } else { state.metas.iter().position(|m| m.id == id) };
    if let (Some(i), Some(d)) = (idx, detail) {
        detail_to_meta_update(state, i, d);
    }
    if !here {
        return;
    }
    // Someone who already went down to the episodes keeps the place.
    if state.detail_section == app::DetailSection::Hero {
        let seasons = state.metas[state.detail_meta_idx].seasons();
        if !seasons.is_empty() && !seasons.contains(&state.detail_season) {
            state.detail_season = seasons[0];
            state.detail_episode_idx = 0;
        }
        state.go_to_resume_episode();
    }
    request_cast(state, feeds);
    request_lengths(state);
    request_trailer(state, store);
}

fn load_streams_for_detail(fd: c_int, state: &mut AppState, feeds: &mut Feeds, store: &AddonStore, dcfg: &DebridConfig) {
    let idx = state.detail_meta_idx;
    // The seed titles come with episodes; add-on series get them from the details.
    let needs_detail = state.needs_detail();
    let media_type = match state.metas.get(idx) {
        Some(m) => m.media_type,
        None => return,
    };
    let type_str = media_type.api_str();

    if needs_detail {
        load_meta_detail(state, store, idx);
        if let Some(item) = state.metas.get(idx) {
            let seasons = item.seasons();
            if !seasons.contains(&state.detail_season) {
                state.detail_season = seasons.first().copied().unwrap_or(1);
                state.detail_episode_idx = 0;
            }
        }
        // Play was pressed before the episodes were there.
        state.go_to_resume_episode();
    }
    let id_base = state.metas.get(idx).map(|m| String::from(m.lookup_id())).unwrap_or_default();
    let own_id = state.metas.get(idx).map(|m| m.id.clone()).unwrap_or_default();

    let (episode_id, season, ep_num) = match state.metas.get(idx) {
        Some(m) if m.media_type == MediaType::Series => {
            if let Some(ep) = state.current_episode() {
                (ep.id.clone(), ep.season, ep.episode)
            } else {
                (String::new(), state.detail_season, 1)
            }
        }
        _ => (String::new(), 0, 0),
    };
    let req_id = if media_type == MediaType::Series {
        if !episode_id.is_empty() {
            episode_id.clone()
        } else {
            format!("{}:{}:{}", id_base, season, ep_num)
        }
    } else {
        id_base.clone()
    };

    // Every source is asked at once and shows up as soon as it answers.
    let mut names: Vec<String> = Vec::new();
    let mut jobs: Vec<bg::Work> = Vec::new();
    // Built-in PS5 Usenet comes first, like the servers on the TV.
    if state.usenet_health.ok && id_base.starts_with("tt") {
        let path = if media_type == MediaType::Series {
            format!("/stream/series/{}:{}:{}.json", id_base, season, ep_num)
        } else {
            format!("/stream/movie/{}.json", id_base)
        };
        names.push(String::from("USENET"));
        jobs.push(Box::new(move || match net::get(net::USENET_PORT, &path, &[], 40, 1024 * 1024) {
            Some(r) if r.ok() => Got::Sources(streams::parse_streams(&r.body), 0),
            _ => Got::Failed,
        }));
    }
    let mut asks: Vec<(addons::StreamSource, String)> = addons::stream_sources(store, type_str, &req_id).into_iter().map(|s| (s, req_id.clone())).collect();
    // The add-on that lists a film under its own ID is asked with that one.
    if media_type != MediaType::Series && own_id != req_id {
        for s in addons::stream_sources(store, type_str, &own_id) {
            if !asks.iter().any(|(a, _)| a.base == s.base) {
                asks.push((s, own_id.clone()));
            }
        }
    }
    for (mut src, ask_id) in asks {
        let plain = src.label.clone();
        let mut n = 2;
        while names.contains(&src.label) {
            src.label = format!("{} {}", plain, n);
            n += 1;
        }
        names.push(src.label.clone());
        let (id, dcfg, order) = (ask_id, dcfg.clone(), state.sort_order);
        jobs.push(Box::new(move || {
            let list = match addons::fetch_streams(&src.base, type_str, &id, 20, addons::DEFAULT_MAX_BYTES) {
                Some(l) => l,
                None => return Got::Failed,
            };
            let mut list: Vec<StreamEntry> = addons::combine_streams(&[(src, list)], order).into_iter().map(|a| a.entry).collect();
            let torrents = list.iter().filter(|s| s.torrent.is_some()).count();
            if torrents > 0 {
                if dcfg.ready() {
                    list = debrid::keep_cached(&dcfg, list);
                } else {
                    list.retain(|s| s.torrent.is_none());
                }
            }
            Got::Sources(list, torrents)
        }));
    }
    bg::cancel(Slot::Source);
    feeds.streams += 1;
    feeds.torrents = 0;
    feeds.torbox = dcfg.ready();
    feeds.sources_done_at = 0;
    log_bytes(fd, format!("[nuvio-rs] looking for sources: {}", names.join(", ")).as_bytes());
    state.begin_sources(names);
    for (i, job) in jobs.into_iter().enumerate() {
        bg::submit(Slot::Source, feeds.streams, i, true, job);
    }
    if state.source_chips.is_empty() {
        finish_sources(fd, state, feeds);
    }
}

/// Everything has answered.
fn finish_sources(fd: c_int, state: &mut AppState, feeds: &mut Feeds) {
    state.loading = false;
    feeds.sources_done_at = unsafe { nuvio_now_ms() };
    log_bytes(fd, format!("[nuvio-rs] sources ready: total={} usenet={} torrents found={} torbox={}",
        state.streams.len(),
        state.streams.iter().filter(|s| s.name == "USENET").count(),
        feeds.torrents,
        feeds.torbox,
    ).as_bytes());
    if state.streams.is_empty() && state.screen == Screen::Streams {
        state.toast = String::from(if feeds.torrents > 0 && !feeds.torbox {
            "Only torrent sources found. Connect TorBox in Settings to play them."
        } else {
            "No sources found"
        });
    }
}

fn handle_action(
    fd: c_int,
    state: &mut AppState,
    store: &mut AddonStore,
    dcfg: &mut DebridConfig,
    acc: &mut Account,
    feeds: &mut Feeds,
    action: AppAction,
) -> Option<(String, String)> {
    match action {
        AppAction::None => None,
        AppAction::ExitApp | AppAction::Restart => None,
        AppAction::UpdateStart => {
            let version = state.update_latest.clone();
            log_bytes(fd, format!("[nuvio-rs] update to {} started", version).as_bytes());
            state.update_asked = unsafe { nuvio_now_ms() };
            bg::submit(Slot::Update, 0, 1, false, Box::new(move || {
                if net::start_update(&version, app::VERSION) { Got::Bytes(b"{\"state\":\"download\"}".to_vec()) } else { Got::Failed }
            }));
            None
        }
        AppAction::LoadDetailMeta => {
            request_detail(state, store);
            None
        }
        AppAction::LoadPerson => {
            request_person(state, feeds);
            None
        }
        AppAction::LoadStreamsForDetail => {
            load_streams_for_detail(fd, state, feeds, store, dcfg);
            None
        }
        AppAction::PlayStream(idx) => {
            if idx >= state.streams.len() {
                return None;
            }
            let stream = state.streams[idx].clone();
            let meta_name = state
                .metas
                .get(state.detail_meta_idx)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| String::from("Nuvio"));
            let sub_label = match state.current_episode() {
                Some(ep) => format!("S{:02} E{:02} · {}", ep.season, ep.episode, if ep.title.is_empty() { "Episode" } else { ep.title.as_str() }),
                None => state.metas.get(state.detail_meta_idx).filter(|m| m.year > 0).map(|m| format!("{}", m.year)).unwrap_or_default(),
            };
            let title = fit_owned(&meta_name, 42);
            let gap = if sub_label.is_empty() || stream.badge.is_empty() { "" } else { "  ·  " };
            let subtitle = fit_owned(&format!("{}{}{}", sub_label, gap, stream.badge), 56);
            log_bytes(
                fd,
                format!(
                    "[nuvio-rs] play: title={} source={} size={}",
                    meta_name, stream.name, stream.size_label
                )
                .as_bytes(),
            );
            let direct = match &stream.torrent {
                None => Ok(stream.url.clone()),
                Some(t) => {
                    let episode = state.current_episode().map(|e| (e.season, e.episode));
                    let t0 = unsafe { nuvio_now_ms() };
                    let link = debrid::resolve(dcfg, t, episode);
                    log_bytes(fd, format!("[nuvio-rs] torbox link after {} ms", unsafe { nuvio_now_ms() } - t0).as_bytes());
                    link
                }
            };
            let url = match direct {
                Ok(link) => match net::playback_url(&link, state.net_conns) {
                    Some(u) => u,
                    None => {
                        state.toast = String::from("This link is too long to play. Try another source.");
                        return None;
                    }
                },
                Err(msg) => {
                    log_bytes(fd, format!("[nuvio-rs] torbox resolve failed: {}", msg).as_bytes());
                    state.toast = String::from(msg);
                    return None;
                }
            };
            state.status_line = format!("Playing {} ({})", meta_name, stream.size_label);
            Some((url, format!("{}\u{1}{}", title, subtitle)))
        }
        AppAction::PlayTrailer => {
            let t0 = unsafe { nuvio_now_ms() };
            let link = state.trailer_link().unwrap_or_default();
            let done = trailer::video_id(&link).ok_or_else(|| String::from("no YouTube link")).and_then(|id| trailer::prepare(&id));
            let said = match &done { Ok(s) | Err(s) => s.as_str() };
            log_bytes(fd, format!("[nuvio-rs] trailer: {} in {} ms", said, unsafe { nuvio_now_ms() } - t0).as_bytes());
            if done.is_err() {
                state.trailer_open = true;
                return None;
            }
            let name = state.current_detail_meta().map(|m| fit_owned(&m.name, 42)).unwrap_or_default();
            Some((format!("http://127.0.0.1:{}/files/get?path={}&total={}", net::STREAMBUF_PORT, net::percent_encode(trailer::PATH), trailer::total()), format!("{}\u{1}Trailer", name)))
        }
        AppAction::PlayFile(i, _) => {
            let item = state.files.items.get(i)?.clone();
            let url = format!("http://127.0.0.1:{}/files/get?path={}", net::STREAMBUF_PORT, net::percent_encode(&state.files.full_path(&item)));
            // The player keeps the address in 8 KB.
            if url.len() > 8000 {
                state.toast = String::from("The name of this file or its folders is too long.");
                return None;
            }
            let about = format!("{}  \u{b7}  {}", files::kind(&item.name), files::size_text(item.size));
            log_bytes(fd, format!("[nuvio-rs] play file: {}", about).as_bytes());
            Some((url, format!("{}\u{1}{}", fit_owned(&files::title(&item.name), 42), about)))
        }
        AppAction::DebridConnect => {
            state.debrid_auth = debrid::start_device_auth();
            state.debrid_message = String::from(if state.debrid_auth.is_some() {
                "Waiting for approval..."
            } else {
                "Could not start sign-in."
            });
            log_bytes(fd, format!("[nuvio-rs] torbox sign-in started ok={}", state.debrid_auth.is_some()).as_bytes());
            None
        }
        AppAction::DebridDisconnect => {
            dcfg.torbox_token.clear();
            let _ = dcfg.save();
            state.debrid_connected = false;
            state.toast = String::from("TorBox disconnected");
            None
        }
        AppAction::DebridToggle => {
            dcfg.resolve_links = !dcfg.resolve_links;
            let _ = dcfg.save();
            state.debrid_resolve = dcfg.resolve_links;
            None
        }
        AppAction::ProbeUsenet => {
            if let Some(r) = net::post(net::USENET_PORT, "/probe", &[], &[], 5, 4096) {
                if r.ok() {
                    let pr = usenet_cfg::parse_probe(&r.body);
                    state.status_line = format!("Probe: banner {} · auth {} · {} ms", pr.banner_code, pr.auth_code, pr.handshake_ms);
                    state.usenet_probe = Some(pr);
                } else {
                    state.status_line = String::from("Probe failed (daemon rejected request)");
                }
            } else {
                state.status_line = String::from("Probe failed (ps5-usenet unreachable)");
            }
            log_bytes(fd, format!("[nuvio-rs] usenet probe: {}", state.status_line).as_bytes());
            None
        }
        AppAction::ReloadUsenet => {
            let ok = net::post(net::USENET_PORT, "/reload", &[], &[], 5, 2048).map(|r| r.ok()).unwrap_or(false);
            refresh_health(fd, state);
            state.status_line = format!("Usenet config reload: {} (configured={})", if ok { "OK" } else { "FAILED" }, state.usenet_health.configured);
            log_bytes(fd, format!("[nuvio-rs] usenet reload ok={}", ok).as_bytes());
            None
        }
        AppAction::ToggleAddon(row_idx) => {
            if row_idx < store.addons.len() {
                let new_state = !store.addons[row_idx].enabled;
                store.addons[row_idx].enabled = new_state;
                let _ = addons::save_addons(store, addons::ADDONS_PATH);
                fetch_manifests(feeds, store, false);
                reload_catalogs(fd, state, feeds, store);
                state.status_line = if new_state { String::from("Add-on enabled") } else { String::from("Add-on disabled") };
                log_bytes(fd, format!("[nuvio-rs] addon toggled enabled={}", new_state).as_bytes());
            }
            None
        }
        AppAction::RemoveAddon(row_idx) => {
            if store.addons.get(row_idx).map_or(false, |a| a.synced) {
                state.toast = String::from("From your Nuvio account. Turn it off here, or remove it on your TV.");
            } else if row_idx < store.addons.len() {
                let url = store.addons[row_idx].url.clone();
                let removed = store.remove(&url);
                if removed {
                    let _ = addons::save_addons(store, addons::ADDONS_PATH);
                    // Waiting manifests are numbered by position, which just changed.
                    fetch_manifests(feeds, store, false);
                    reload_catalogs(fd, state, feeds, store);
                    state.status_line = String::from("Add-on removed");
                    log_bytes(fd, b"[nuvio-rs] addon removed");
                }
            }
            None
        }
        AppAction::AddAddonSubmit(url) => {
            match addons::install_from_manifest(store, &url, addons::DEFAULT_TIMEOUT_SEC, addons::DEFAULT_MAX_BYTES) {
                Some(_) => {
                    let _ = addons::save_addons(store, addons::ADDONS_PATH);
                    fetch_manifests(feeds, store, false);
                    reload_catalogs(fd, state, feeds, store);
                    state.addon_input_mode = false;
                    state.addon_url_input.clear();
                    state.status_line = String::from("Add-on installed and catalogs loaded");
                    log_bytes(fd, b"[nuvio-rs] addon installed");
                }
                None => {
                    state.status_line = String::from("Could not fetch add-on manifest");
                    log_bytes(fd, b"[nuvio-rs] addon manifest fetch failed");
                }
            }
            None
        }
        AppAction::RefreshAddons => {
            fetch_manifests(feeds, store, true);
            sync_addon_rows(state, store);
            start_sync(state, acc);
            state.toast = String::from("Refreshing add-ons");
            None
        }
        AppAction::AccountStart => {
            state.account_login = None;
            state.account_error = false;
            state.account_busy = true;
            state.account_message = String::from("Preparing QR login...");
            feeds.login += 1;
            feeds.login_checking = false;
            bg::cancel(Slot::Login);
            bg::submit(Slot::Login, feeds.login, 0, true, Box::new(|| {
                // Refresh also tries the helper again.
                if !net::is_up(net::STREAMBUF_PORT) {
                    net::start_helper(net::STREAMBUF_PORT, "ps5-streambuf.elf");
                    if !net::is_up(net::STREAMBUF_PORT) {
                        return Got::LoginStarted(Err("Start your ELF loader (port 9021), then refresh."));
                    }
                }
                Got::LoginStarted(account::start_login())
            }));
            None
        }
        AppAction::AccountSync => {
            state.account_message = String::from("Loading sync data\u{2026}");
            start_sync(state, acc);
            None
        }
        AppAction::AccountPickProfile(i) => {
            if let Some(p) = state.account_profiles.get(i).cloned() {
                pick_profile(state, acc, p.index, p.name);
            }
            None
        }
        AppAction::AccountPin => {
            let pin = core::mem::take(&mut state.pin);
            let p = match state.account_profiles.get(state.account_focus).cloned() {
                Some(p) => p,
                None => return None,
            };
            if state.account_busy {
                state.pin_note = String::from("Still syncing. Try again in a moment.");
                return None;
            }
            match acc.verify_pin(p.index, &pin) {
                Ok(PinResult::Open) => pick_profile(state, acc, p.index, p.name),
                Ok(PinResult::Wrong) => state.pin_note = String::from("Wrong PIN. Try again."),
                Ok(PinResult::Wait(s)) => state.pin_note = format!("Too many tries. Wait {} seconds.", s),
                Err(msg) => state.pin_note = String::from(msg),
            }
            None
        }
        AppAction::AccountSignOut => {
            sign_out(fd, state, feeds, store, acc);
            dcfg.torbox_token.clear();
            let _ = dcfg.save();
            state.debrid_connected = false;
            // Back to the first screen, ready for someone else.
            state.onboarding = true;
            state.seen_sign_in = false;
            state.toast = String::from("Signed out");
            handle_action(fd, state, store, dcfg, acc, feeds, AppAction::AccountStart)
        }
        AppAction::SearchAddons(query) => {
            request_search(state, feeds, &query);
            None
        }
        AppAction::LoadMoreDiscover => {
            request_discover(state, feeds);
            None
        }
    }
}

fn unix_now() -> i64 {
    extern "C" {
        fn time(t: *mut i64) -> i64;
    }
    unsafe { time(core::ptr::null_mut()) }
}

/// The time zone (with summer time) in minutes and the 24-hour clock, as set on the PS5.
fn wall_clock() -> Option<(i64, bool)> {
    let get = |id: c_int| {
        let mut v: c_int = 0;
        (unsafe { ps5_io::sceSystemServiceParamGetInt(id, &mut v) } == 0).then_some(v as i64)
    };
    let zone = get(4).filter(|z| (-840..=840).contains(z))?;
    Some((zone + if get(5).unwrap_or(0) == 1 { 60 } else { 0 }, get(3).unwrap_or(1) == 1))
}

/// Applies the answer of a sign-in check. Returns true when the screen changed.
fn debrid_answer(fd: c_int, state: &mut AppState, dcfg: &mut DebridConfig, step: TokenResult) -> bool {
    match step {
        TokenResult::Pending => return false,
        TokenResult::Authorized(token) => {
            dcfg.torbox_token = token;
            let saved = dcfg.save();
            state.debrid_connected = true;
            state.debrid_dialog = false;
            state.debrid_message.clear();
            state.toast = String::from(if saved { "TorBox connected" } else { "TorBox connected, but it could not be saved" });
            log_bytes(fd, b"[nuvio-rs] torbox connected");
        }
        TokenResult::Expired => state.debrid_message = String::from("This code expired. Try again."),
        TokenResult::Failed => state.debrid_message = String::from("Sign-in failed. Try again."),
    }
    state.debrid_auth = None;
    true
}

/// Runs a slow action on its own thread with a spinner on the screen it left
/// (or the player's loading screen). True when Circle was pressed meanwhile.
unsafe fn run_waiting(
    fd: c_int,
    pad: c_int,
    prev_btns: &mut u32,
    fb: &mut [u32],
    still: &mut [u32],
    images: &mut ImageStore,
    screen: Option<&mut gfx::LoadingScreen>,
    ctx: (&mut AppState, &mut AddonStore, &mut DebridConfig, &mut Account, &mut Feeds),
    action: AppAction,
) -> (Option<(String, String)>, bool) {
    let (state, store, dcfg, acc, feeds) = ctx;
    let spot = gfx::wait_spot(state);
    let t0 = nuvio_now_ms();
    let mut back = false;
    let mut out = None;
    let mut todo = Some(action);
    let mut screen = screen;
    if screen.is_none() {
        images.pump();
        show_app(fb, state, images);
        still.copy_from_slice(fb);
    }
    {
        let mut job = || {
            if let Some(a) = todo.take() {
                net::waiter_begin();
                out = handle_action(fd, state, store, dcfg, acc, feeds, a);
                net::waiter_end();
            }
        };
        let mut tick = || {
            if pad_pressed(pad, prev_btns).0 & ps5_io::BTN_CIRCLE != 0 {
                back = true;
                net::give_up();
            }
            let now = nuvio_now_ms();
            images.pump();
            if let Some(s) = screen.as_mut() {
                s.draw(fb, images, now as u32, if back { "Stopping." } else { "Preparing stream." }, None);
            } else if now - t0 > 200 && gpu_ui::shown() {
                gpu_ui::again(&mut || gfx::draw_spinner(fb, spot.0, spot.1, 128, now as u32, 0xFFFF_FFFF));
                return;
            } else if now - t0 > 200 {
                fb.copy_from_slice(still);
                gfx::draw_spinner(fb, spot.0, spot.1, 128, now as u32, 0xFFFF_FFFF);
            } else {
                return;
            }
            present(fb);
        };
        bg::run_beside(&mut job, &mut tick);
    }
    if back {
        // "No answer" is no news to someone who stopped waiting.
        state.toast.clear();
    }
    (out, back)
}

/// A source did not start: says so and picks the next one, or tells why none is left.
fn try_another(fd: c_int, state: &mut AppState, tried: &[String], source: &str, error: &str, note: &mut String) -> Option<AppAction> {
    let list = state.filtered_stream_indices();
    let disc = list.get(state.stream_idx).and_then(|&i| state.streams.get(i)).map_or(false, |s| s.is_disc());
    let next = state.next_source(tried);
    log_bytes(fd, format!("[nuvio-rs] did not start ({}), tried={} another={}", error, tried.len(), next.is_some()).as_bytes());
    if let Some(i) = next.filter(|_| state.settings_next_source && tried.len() < app::SOURCE_TRIES && !robot::leads()) {
        let why = if disc { "is a full disc, not a video file" } else { "did not start" };
        *note = format!("The {} source {}. Trying the next one, from {}", source, why, state.streams[i].name);
        state.toast.clear();
        return Some(AppAction::PlayStream(i));
    }
    state.toast = if tried.len() > 1 { format!("{} sources did not start. {}: {}", tried.len(), source, error) } else { String::from(error) };
    None
}

/// Actions that wait on the network: the new screen is drawn before they run.
fn is_slow(a: &AppAction) -> bool {
    matches!(
        a,
        AppAction::LoadDetailMeta
            | AppAction::LoadStreamsForDetail
            | AppAction::PlayStream(_)
            | AppAction::PlayTrailer
            | AppAction::ProbeUsenet
            | AppAction::ReloadUsenet
            | AppAction::AddAddonSubmit(_)
            | AppAction::DebridConnect
            | AppAction::AccountPin
    )
}

fn fit_owned(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in s.chars().take(max_chars) {
        out.push(ch);
    }
    out
}

// ---------------------------------------------------------------------------
// Player loop: OSD + live subtitles + audio/subtitle track switcher
// ---------------------------------------------------------------------------

fn fmt_time(sec: u32) -> String {
    if sec >= 3600 {
        format!("{}:{:02}:{:02}", sec / 3600, sec / 60 % 60, sec % 60)
    } else {
        format!("{:02}:{:02}", sec / 60, sec % 60)
    }
}

fn join_dot(a: String, b: &str) -> String {
    if a.is_empty() || b.is_empty() {
        return if a.is_empty() { String::from(b) } else { a };
    }
    format!("{} \u{b7} {}", a, b)
}

fn audio_track_name(t: &player_tracks::NuvioTrackInfo) -> String {
    let mut format = app::audio_format_name(&t.codec_name(), t.channels);
    if t.atmos() {
        format.push_str(" + Atmos");
    }
    join_dot(app::language_name(&t.language()), &format)
}

fn subtitle_track_name(t: &player_tracks::NuvioTrackInfo) -> String {
    let lang = app::language_name(&t.language());
    let title = t.title();
    let mut name = if title.eq_ignore_ascii_case(&lang) { lang } else { join_dot(lang, &title) };
    if name.is_empty() {
        name = String::from("Subtitles");
    }
    if t.is_forced != 0 && !name.to_ascii_lowercase().contains("forced") {
        name.push_str(" (forced)");
    }
    name
}

/// The rows of the Audio & Subtitles screen.
fn panel_tracks(tracks: &[player_tracks::NuvioTrackInfo], kind: i32) -> Vec<panel::Track> {
    let mut out = Vec::new();
    for t in tracks.iter().filter(|t| t.kind == kind && t.decodable != 0) {
        let codec = t.codec_name();
        let badge = match codec.as_str() {
            _ if kind == player_tracks::TRACK_KIND_AUDIO => "",
            "hdmv_pgs_subtitle" => "PGS",
            "dvd_subtitle" => "DVD",
            "subrip" => "SRT",
            "ass" | "ssa" => "ASS",
            "webvtt" => "VTT",
            _ => "TEXT",
        };
        let mut meta = String::new();
        if kind == player_tracks::TRACK_KIND_AUDIO {
            meta = app::audio_format_name(&codec, t.channels);
            if t.atmos() {
                meta.push_str(" + Atmos");
            }
            if t.sample_rate > 0 {
                meta.push_str(&format!(" | {} kHz", t.sample_rate / 1000));
            }
        }
        out.push(panel::Track {
            id: t.stream_index,
            lang: app::language_name(&t.language()),
            title: t.title(),
            meta,
            badge,
            forced: t.is_forced != 0,
            picture: badge == "PGS" || badge == "DVD",
        });
    }
    out
}

/// Settings the player applies when a video opens.
struct PlayPrefs {
    /// Auto sync: corrections up to this many ms are not made. None is off.
    auto_sync: Option<i64>,
    sub_font: String,
    fonts: Vec<String>,
    look: Look,
    palette: theme::Palette,
    buffer_mb: u16,
    /// Collect the small pictures for the bar while the film plays.
    /// Number in app::PREVIEWS.
    previews: usize,
    /// The line with measurements.
    stats_line: bool,
    source: info::Source,
    start_buffer_sec: u8,
    audio_lang: usize,
    audio_output: usize,
    audio_delay_ms: usize,
    hdr: bool,
    hdr_peak: usize,
    /// Size of the controls, in percent.
    size: usize,
    sub_lang: usize,
    /// Continue from here, 0 for the start.
    resume_ms: i64,
    /// Size the add-on promised, 0 when unknown.
    listed_mb: u64,
    /// Length from the catalog, for files that do not carry one.
    runtime_sec: u32,
    keep: TrackKeep,
    /// What plays, to look up parts to skip.
    title: Option<extras::TitleRef>,
    /// Add-ons with subtitles: name and link. The links can hold keys.
    sub_links: Vec<(String, String)>,
    /// Folder and name of a film on a drive.
    file: Option<(String, String)>,
    /// The episode after this one, when it is out.
    next: Option<app::NextUp>,
    /// It starts by itself.
    auto_next: bool,
}

/// Text on an HDR film can be much brighter than on others, so it has a brightness of its own.
fn looks(look: &Look, film_hdr: bool) -> subtitles::SubtitleStyle {
    if film_hdr { look.style().dimmed(look.hdr) } else { look.style() }
}

/// What is worth keeping about a running video.
struct Watched<'a> {
    pos_ms: i64,
    dur_ms: i64,
    ended: bool,
    keep: &'a TrackKeep,
    sound: Option<(usize, usize)>,
    look: Option<(Look, &'a str)>,
    stats_line: bool,
}

/// Saves the place, the picks and the settings. Runs while the video plays too,
/// because closing the app from the PS5 menu gives no warning.
fn note_watched(fd: c_int, state: &mut AppState, played: &Option<Choice>, w: &Watched) {
    if let Some((output, delay_ms)) = w.sound {
        state.audio_output = output;
        state.audio_delay = delay_ms / app::AUDIO_DELAY_STEP_MS;
        state.settings_dirty = true;
    }
    if state.stats_line != w.stats_line {
        state.stats_line = w.stats_line;
        state.settings_dirty = true;
    }
    if let Some((look, font)) = w.look {
        state.set_subtitle_look(look);
        state.sub_font = String::from(font); // in use already
        state.settings_dirty = true;
    }
    if robot::active() || w.pos_ms <= 0 {
        return;
    }
    state.now = unix_now();
    // A film from a drive has nothing to do with the title opened last.
    let mut ok = if state.files.playing.is_some() {
        !state.files.record(w.pos_ms, w.dur_ms, w.ended) || state.files.save_marks()
    } else {
        !state.record_progress(w.pos_ms, w.dur_ms, w.ended) || state.progress.save()
    };
    if let Some(c) = played {
        ok &= !state.choices.set(Choice { keep: w.keep.clone(), ..c.clone() }) || state.choices.save();
    }
    ok &= save_shared(state);
    if state.settings_dirty {
        state.settings_dirty = false;
        ok &= fs::write_file_str(app::SETTINGS_PATH, &state.settings_to_json());
    }
    if !ok {
        log_bytes(fd, b"[nuvio-rs] progress could not be saved");
    }
}

#[derive(Default)]
struct PlayResult {
    status: String,
    /// Shown to the user; empty when they stopped it themselves.
    error: String,
    ended: bool,
    /// The next episode was chosen, or its countdown ran out.
    next: bool,
    pos_ms: i64,
    dur_ms: i64,
    keep: TrackKeep,
    /// Sound output and receiver delay in ms, when changed in the player.
    sound: Option<(usize, usize)>,
    /// The same for the look of the subtitles.
    look: Option<(Look, String)>,
    /// None when nothing was played.
    stats_line: Option<bool>,
}

/// "2h 49min", "169 min" or "49m" to seconds.
fn runtime_secs(s: &str) -> u32 {
    let (mut total, mut n, mut any) = (0u32, 0u32, false);
    for c in s.chars() {
        if let Some(d) = c.to_digit(10) {
            n = n.saturating_mul(10).saturating_add(d);
            any = true;
        } else if any && (c == 'h' || c == 'H') {
            total += n.min(24) * 3600;
            n = 0;
            any = false;
        } else if any && (c == 'm' || c == 'M') {
            total += n.min(1500) * 60;
            n = 0;
            any = false;
        }
    }
    if any && total == 0 {
        total = n.min(1500) * 60;
    }
    total
}

/// Turns a held direction into repeated steps, faster the longer it is held.
struct Hold {
    dir: i32,
    since: i64,
    last: i64,
}

impl Hold {
    const fn new() -> Self {
        Self { dir: 0, since: 0, last: 0 }
    }

    /// Held time in ms when a step is due now.
    fn step(&mut self, dir: i32, now: i64) -> Option<i64> {
        if dir != self.dir {
            self.dir = dir;
            self.since = now;
            self.last = now;
            return if dir != 0 { Some(0) } else { None };
        }
        if dir == 0 || now - self.since < 400 || now - self.last < 110 {
            return None;
        }
        self.last = now;
        Some(now - self.since)
    }
}

/// Pictures for the row, from pkg/nuvio_preview.inc to the GPU.
struct RowPictures {
    px: Vec<u32>,
}

impl scrub::Pictures for RowPictures {
    fn find(&mut self, ms: i64) -> scrub::Found {
        let mut off = 0;
        let id = unsafe { nuvio_preview_find(ms, &mut off) };
        scrub::Found { id: id.max(0), off }
    }

    fn there(&mut self, id: i32) -> bool {
        unsafe { nuvio_ui_texture(scrub::FILM | id as u32, core::ptr::null(), 0, 0, 0) != 0 }
    }

    fn load(&mut self, ms: i64) -> Option<(i32, u32, u32)> {
        self.px.resize(480 * 270, 0);
        let (mut w, mut h, mut exact) = (0, 0, 0);
        unsafe {
            let id = nuvio_preview_take(ms, 0, self.px.as_mut_ptr(), &mut w, &mut h, &mut exact);
            if id <= 0 || w <= 0 || h <= 0 || nuvio_ui_texture(scrub::FILM | id as u32, self.px.as_ptr(), w, h, 0) == 0 {
                return None;
            }
            Some((id, w as u32, h as u32))
        }
    }
}

/// How smooth the row was.
#[derive(Default)]
struct RowStats {
    last: i64,
    frames: u32,
    late: u32,
    longest: i64,
    time: i64,
    work: i64,
    work_max: i64,
}

impl RowStats {
    /// Time since the last call in 1/120 s.
    fn frame(&mut self, now: i64) -> i64 {
        let gap = if self.last > 0 { now - self.last } else { 17 };
        self.last = now;
        self.frames += 1;
        self.time += gap;
        // The first one also draws the controls.
        if self.frames > 2 {
            self.late += (gap > 20) as u32;
            self.longest = self.longest.max(gap);
        }
        ((gap * 120 + 500) / 1000).max(1)
    }

    fn work(&mut self, ms: i64) {
        self.work += ms;
        self.work_max = self.work_max.max(ms);
    }

    fn log(&self, fd: c_int) {
        let n = self.frames.max(1) as i64;
        log_bytes(fd, format!("[row] {} pictures in {} ms, {} late, longest {} ms, work avg {} max {} ms", self.frames, self.time, self.late, self.longest, self.work / n, self.work_max).as_bytes());
    }
}

const PLAYER_SEEKING: c_int = 2;
const PLAYER_STALLED: c_int = 4;
const OSD_MS: i64 = 5000;
/// Waiting for data this long: Circle leaves the video at once.
const STUCK_MS: i64 = 2500;
/// A still screen is drawn again this often. The system expects to hear from the
/// graphics side of an app all the time, also when nothing moves.
const STILL_MS: i64 = 500;

unsafe fn present(fb: &[u32]) {
    gpu_ui::forget();
    nuvio_gfx_present_ui(fb.as_ptr(), gfx::WIDTH as c_int, gfx::HEIGHT as c_int);
}

/// Draws the menus and shows them.
unsafe fn show_app(fb: &mut [u32], state: &AppState, images: &mut ImageStore) {
    if state.gpu_menus && gpu_ui::draw(&mut || gfx::render_app(fb, state, images)) {
        return;
    }
    gfx::render_app(fb, state, images);
    present(fb);
}

/// How smooth things ran; written to the log by a test script.
struct Perf {
    ui: Took,
    osd: Took,
    subs: Took,
    pictures: u32,
    last_picture: i64,
    gap_max: i64,
    /// Pictures that came more than 100 ms after the one before.
    late: u32,
}

struct Took {
    n: u32,
    sum: i64,
    max: i64,
}

impl Took {
    const fn new() -> Self {
        Self { n: 0, sum: 0, max: 0 }
    }
    fn add(&mut self, ms: i64) {
        self.n += 1;
        self.sum += ms;
        self.max = self.max.max(ms);
    }
    fn text(&self) -> String {
        format!("{}x avg {} max {} ms", self.n, self.sum / self.n.max(1) as i64, self.max)
    }
}

impl Perf {
    const fn new() -> Self {
        Self { ui: Took::new(), osd: Took::new(), subs: Took::new(), pictures: 0, last_picture: 0, gap_max: 0, late: 0 }
    }
}

static mut PERF: Perf = Perf::new();
/// Tells answers for this video from late ones for the video before.
static mut PLAY_GEN: u32 = 0;
/// Set by a test script: save the layer over the video as raw pixels.
static mut SHOT: String = String::new();

unsafe fn save_shot(fb: &[u32]) {
    let path = format!("/data/nuvio-rs/{}.raw\0", SHOT);
    SHOT.clear();
    let f = open(path.as_ptr() as *const c_char, 0x601, 0o666);
    if f >= 0 {
        let (mut at, len) = (0usize, fb.len() * 4);
        while at < len {
            let n = write(f, (fb.as_ptr() as *const u8).add(at) as *const c_void, len - at);
            if n <= 0 {
                break;
            }
            at += n as usize;
        }
        close(f);
    }
}

unsafe fn perf_log(name: &str) {
    let p = &PERF;
    log_bytes(
        LOG_FD,
        format!(
            "[robot] {}: menu {} | overlay {} | subtitle {} | pictures {} dropped {} late {} longest gap {} ms",
            name,
            p.ui.text(),
            p.osd.text(),
            p.subs.text(),
            p.pictures,
            nuvio_player_take_dropped(),
            p.late,
            p.gap_max
        )
        .as_bytes(),
    );
    PERF = Perf::new();
}

unsafe fn open_pad(user_id: i32) -> c_int {
    if user_id >= 0 { ps5_io::scePadOpen(user_id, 0, 0, core::ptr::null()) } else { -1 }
}

/// The controller, or the test script in its place until a real button is pressed.
unsafe fn read_pad(pad: c_int, pd: &mut ps5_io::PadData) -> bool {
    let real = pad >= 0 && ps5_io::scePadReadState(pad, pd) == 0;
    if robot::active() && !robot::taken() {
        // The top bits are the console's own (its menu is open).
        if real && pd.buttons & 0x1F_FFFF != 0 {
            robot::take();
            perf_log("a controller took over");
            return true;
        }
        *pd = ps5_io::PadData::default();
        if let Some(mark) = robot::pad(nuvio_now_ms(), pd) {
            if mark.starts_with("shot") {
                SHOT = mark;
            } else {
                perf_log(&mark);
            }
        }
        return true;
    }
    real
}

/// New button presses since the last call.
unsafe fn pad_pressed(pad: c_int, prev: &mut u32) -> (u32, ps5_io::PadData) {
    let mut pd = ps5_io::PadData::default();
    if !read_pad(pad, &mut pd) {
        return (0, ps5_io::PadData::default());
    }
    let pressed = pd.buttons & !*prev;
    *prev = pd.buttons;
    (pressed, pd)
}

unsafe fn run_playback_loop(
    fd: c_int,
    pad_handle: c_int,
    user_id: i32,
    url: &str,
    title: &str,
    subtitle_label: &str,
    prev_btns: &mut u32,
    prefs: &PlayPrefs,
    osd_fb: &mut [u32],
    images: &mut ImageStore,
    screen: &mut gfx::LoadingScreen,
    save: &mut dyn FnMut(&Watched),
) -> PlayResult {
    let mut url_z = Vec::with_capacity(url.len() + 1);
    url_z.extend_from_slice(url.as_bytes());
    url_z.push(0);
    // The menu sounds give the audio output back first.
    let quiet = nuvio_sfx_stop() == 1;
    log_bytes(fd, format!("[nuvio-rs] menu sounds: port 0x{:x} closed={}", nuvio_sfx_state(), quiet).as_bytes());
    log_bytes(fd, format!("[nuvio-rs] player opening: {}", title).as_bytes());
    let fail = |msg: &str| PlayResult { status: format!("Could not play this source: {}", msg), error: format!("Could not play this source: {}", msg), ..PlayResult::default() };
    nuvio_player_set_buffer_mb(prefs.buffer_mb as c_int);
    nuvio_preview_ahead(prefs.previews as c_int - 1);
    nuvio_player_set_audio_output(prefs.audio_output as c_int, prefs.audio_delay_ms as c_int);
    nuvio_player_set_hdr(prefs.hdr as c_int, prefs.hdr_peak as c_int);
    nuvio_player_set_duration_hint(prefs.runtime_sec as c_int);

    // Opening runs beside this loop, so the screen moves and Circle works.
    let t0 = nuvio_now_ms();
    nuvio_player_hold_start(1);
    if nuvio_player_open_start(url_z.as_ptr() as *const c_char, user_id) != 0 {
        return fail("not enough memory.");
    }
    let rc = loop {
        let rc = nuvio_player_open_poll();
        if rc != 1 {
            break rc;
        }
        if pad_pressed(pad_handle, prev_btns).0 & ps5_io::BTN_CIRCLE != 0 {
            log_bytes(fd, format!("[nuvio-rs] opening cancelled after {} ms", nuvio_now_ms() - t0).as_bytes());
            nuvio_player_open_cancel();
            return PlayResult { status: String::from("Cancelled"), ..PlayResult::default() };
        }
        images.pump();
        let now = nuvio_now_ms();
        let msg = if now - t0 > 12_000 { "Still waiting for this source." } else { "Preparing stream." };
        screen.draw(osd_fb, images, now as u32, msg, None);
        present(osd_fb);
        ps5_io::usleep(8_000);
    };
    if rc != 0 {
        let err = String::from(cstr_to_str(nuvio_player_last_error()));
        log_bytes(fd, format!("[nuvio-rs] player open FAILED rc={} err={} after {} ms", rc, err, nuvio_now_ms() - t0).as_bytes());
        return fail(&err);
    }
    let info = cstr_to_str(nuvio_player_stream_info());
    log_bytes(fd, format!("[nuvio-rs] player OPENED: {} in {} ms", info, nuvio_now_ms() - t0).as_bytes());

    let (mut pos_ms, mut dur_ms, mut bytes) = (0i64, 0i64, 0i64);
    nuvio_player_state(&mut pos_ms, &mut dur_ms, &mut bytes);
    // Debrid add-ons answer with a short clip while the real file is not ready.
    // The listed size alone proves nothing: for a pack it is the size of all its films.
    let clip = (bytes as u64 >> 20) < 300 || (dur_ms > 0 && dur_ms < 600_000);
    if prefs.listed_mb > 300 && bytes > 0 && (bytes as u64 >> 20) < prefs.listed_mb / 20 && clip {
        log_bytes(fd, format!("[nuvio-rs] placeholder clip: {} bytes, listed {} MB", bytes, prefs.listed_mb).as_bytes());
        nuvio_player_close();
        return PlayResult { status: String::from("Source not ready"), error: String::from("This source is not ready on the server yet. Try another one."), ..PlayResult::default() };
    }

    let tracks = player_tracks::all_tracks();
    let mut audio_sel = player_tracks::active_audio();
    let mut sub_sel = player_tracks::active_subtitle();
    if audio_sel < 0 {
        audio_sel = tracks.iter().find(|t| t.kind == player_tracks::TRACK_KIND_AUDIO).map(|t| t.stream_index).unwrap_or(-1);
    }
    let wanted = |kind: i32, lang: usize| {
        let fits = |t: &&player_tracks::NuvioTrackInfo| t.kind == kind && t.decodable != 0 && t.is_forced == 0 && app::language_matches(lang, &t.language());
        tracks
            .iter()
            .filter(fits)
            .find(|t| !t.title().to_ascii_lowercase().contains("comment"))
            .or_else(|| tracks.iter().find(fits))
            .map(|t| t.stream_index)
    };
    let like = |kind: i32, k: &Pick| {
        let same = |t: &&player_tracks::NuvioTrackInfo| t.kind == kind && t.decodable != 0 && t.language() == k.lang;
        let named = |t: &&player_tracks::NuvioTrackInfo| same(t) && t.title() == k.title;
        let hit = tracks.iter().filter(named).find(|t| t.stream_index == k.index);
        hit.or_else(|| tracks.iter().find(named)).or_else(|| tracks.iter().find(same)).map(|t| t.stream_index)
    };
    let pick_of = |t: i32, outside: &[extras::OutsideSub]| match outside.get((t - extras::OUTSIDE).max(0) as usize) {
        Some(o) if t >= extras::OUTSIDE => Some(Pick { lang: o.lang.clone(), title: o.title.clone(), index: t }),
        _ => tracks.iter().find(|x| x.stream_index == t).map(|x| Pick { lang: x.language(), title: x.title(), index: t }),
    };
    let mut keep = prefs.keep.clone();
    // Subtitles outside the video follow a moment later; the pick may be one of them.
    let outside_pick = keep.sub.clone().flatten().filter(|k| k.index >= extras::OUTSIDE);
    let sub_pick = match &keep.sub {
        Some(None) => None,
        Some(Some(k)) if k.index >= extras::OUTSIDE => None,
        Some(Some(k)) => like(player_tracks::TRACK_KIND_SUBTITLE, k).or_else(|| wanted(player_tracks::TRACK_KIND_SUBTITLE, prefs.sub_lang)),
        None => wanted(player_tracks::TRACK_KIND_SUBTITLE, prefs.sub_lang),
    };
    if let Some(t) = sub_pick {
        let _ = player_tracks::select_subtitle(t);
        sub_sel = t;
    }
    let audio_ok = tracks
        .iter()
        .any(|t| t.stream_index == audio_sel && app::language_matches(prefs.audio_lang, &t.language()));
    let kept_audio = keep.audio.as_ref().and_then(|k| like(player_tracks::TRACK_KIND_AUDIO, k));
    if kept_audio.is_some() || !audio_ok {
        if let Some(t) = kept_audio.or_else(|| wanted(player_tracks::TRACK_KIND_AUDIO, prefs.audio_lang)) {
            if player_tracks::select_audio(t) == 0 {
                audio_sel = t;
            }
        }
    }
    if prefs.resume_ms > 0 && (dur_ms == 0 || prefs.resume_ms < dur_ms - 10_000) {
        log_bytes(fd, format!("[nuvio-rs] resuming at {} s", prefs.resume_ms / 1000).as_bytes());
        nuvio_player_seek_to(prefs.resume_ms);
        pos_ms = prefs.resume_ms;
    }
    nuvio_player_hold_start(0);

    // Asked in the background while the video starts.
    PLAY_GEN = PLAY_GEN.wrapping_add(1);
    let gen = PLAY_GEN;
    for s in [Slot::Skips, Slot::Subs, Slot::SubFile, Slot::SubSync] {
        bg::cancel(s);
        while bg::take_slot(s).is_some() {}
    }
    let mut chapters: Vec<(i64, String)> = Vec::new();
    let mut name_buf = [0u8; 200];
    let mut start_ms = 0i64;
    while (prefs.title.is_some() || prefs.file.is_some()) && chapters.len() < 400 && nuvio_player_chapter(chapters.len() as c_int, &mut start_ms, name_buf.as_mut_ptr() as *mut c_char, name_buf.len() as c_int) == 0 {
        chapters.push((start_ms, String::from(cstr_to_str(name_buf.as_ptr() as *const c_char))));
    }
    let chapters = extras::chapter_list(chapters);
    let named_parts = extras::from_chapters(&chapters, dur_ms);
    let mut skips = named_parts.clone();
    if let Some(t) = prefs.title.clone() {
        bg::submit(Slot::Skips, gen, 0, true, Box::new(move || Got::Skips(extras::fetch_skips(&t))));
    }
    let mut outside: Vec<extras::OutsideSub> = Vec::new();
    let mut outside_left = prefs.sub_links.len();
    for (i, (name, link)) in prefs.sub_links.iter().cloned().enumerate() {
        bg::submit(Slot::Subs, gen, i, true, Box::new(move || Got::Subs(extras::fetch_addon_subs(&link, &name))));
    }
    if let Some((folder, film)) = prefs.file.clone() {
        outside_left += 1;
        bg::submit(Slot::Subs, gen, 0, true, Box::new(move || Got::Subs(extras::find_files(&folder, &film))));
    }
    // Nothing fitting inside the video: take one from outside when it comes.
    let mut want_outside = outside_pick.is_some() || (keep.sub.is_none() && sub_pick.is_none() && prefs.sub_lang > 0);
    let mut cues: Vec<subtitles::SubtitleCue> = Vec::new();
    // Auto sync: since when it waits for the times inside the video, 0 when it does not.
    let mut sync_since = 0i64;
    // Subtitles nobody picked by hand: when they do not fit, some others are tried. Then back to the first.
    let mut sync_more = if outside_pick.is_none() { 5 } else { 0 };
    let mut sync_first: Option<i32> = None;
    let mut sync_last = false;
    // The index says nothing about subtitles: compared with what comes by while playing.
    let mut live = false;
    let mut live_at = 0i64;
    let mut live_cues: Vec<subtitles::SubtitleCue> = Vec::new();
    let mut live_fit: Option<(f64, i64)> = None;
    let mut choose: Option<i32> = None;
    // Shown in place of a subtitle until this moment.
    let mut note: (&'static str, i64) = ("", 0);
    // The skip button: which part, and how long it still shows.
    const SKIP_SHOW_MS: i64 = 10_000;
    let mut skip_part: Option<extras::Skip> = None;
    let mut skip_left = 0i64;
    let mut skip_shown = false;
    let mut skip_drawn = 0i64;
    let mut osd_was_on = false;
    let mut last_pass = nuvio_now_ms();

    // The next episode card: put away with Circle, and the time until it starts.
    const NEXT_COUNT_MS: i64 = 3000;
    let mut card_on = false;
    let mut card_dismissed = false;
    let mut card_left = NEXT_COUNT_MS;
    // Seen before that time: only then may it start by itself, not when picked up near the end.
    let mut card_armed = false;
    let mut card_picture = false;
    let early = if prefs.auto_next { 0 } else { extras::EARLY_MS };

    let mut ended = false;
    let mut go_next = false;
    let mut error = String::new();
    // The loading screen stays until the first picture (and the start buffer) is there.
    let mut loading = true;
    let mut filling = prefs.start_buffer_sec > 0;
    if filling {
        nuvio_player_set_paused(1);
    }
    let fill_t0 = nuvio_now_ms();
    let mut paused = false;
    let mut bar = app::PlayerBar::default();
    let wall = wall_clock();
    log_bytes(fd, format!("[nuvio-rs] clock: {:?} now {}", wall, wall.map_or_else(String::new, |(z, h)| app::clock(unix_now(), z, h))).as_bytes());
    let mut hud_buf = [0u8; 256];
    let mut hud = String::new();
    let mut hud_at = 0i64;
    let mut subtitle = String::new();
    let mut sub_at = 0i64;
    let mut track_menu = false;
    // The screen with everything about the file, and the line with measurements.
    let mut info_open = false;
    let mut stats_line = prefs.stats_line;
    let mut meter = info::Meter::default();
    let mut stats = info::Stats::default();
    // The list of chapters is open, with this one in focus.
    let mut chapter_menu: Option<usize> = None;
    let mut tracks_panel = Panel::new(
        panel_tracks(&tracks, player_tracks::TRACK_KIND_AUDIO),
        panel_tracks(&tracks, player_tracks::TRACK_KIND_SUBTITLE),
        app::LANGUAGES.get(prefs.sub_lang.wrapping_sub(1)).map_or("English", |l| l.0),
        prefs.audio_output,
        prefs.audio_delay_ms,
        prefs.look,
    );
    tracks_panel.sub_ms = keep.sub_ms;
    tracks_panel.font = prefs.sub_font.clone();
    tracks_panel.fonts = prefs.fonts.clone();
    tracks_panel.looking = outside_left > 0;
    nuvio_player_set_subtitle_delay(keep.sub_ms);
    let mut save_at = 0i64;
    let mut sub_style = prefs.look.style();
    // The sound changes over a moment after the last press, not at every step.
    let mut tune_at = 0i64;
    let mut sound: Option<(usize, usize)> = None;
    let mut look: Option<Look> = None;
    let mut film_hdr = false;
    let mut cross_hold = Hold::new();
    let mut sub_image = false;
    let mut dirty = true;
    let mut was_shown = false;
    let mut shown_sec = -1i64;
    let mut spin_at = 0i64;
    let mut wait_since = 0i64;
    let mut wait_logged = false;
    // A place on the bar that is not jumped to yet.
    let mut scrub: Option<i64> = None;
    let mut scrub_at = 0i64;
    // Moved by holding a button: it waits for X, so there is time to look at the picture.
    let mut scrub_waits = false;
    let mut look_px: Vec<u32> = Vec::new();
    let mut look_pic = image::Texture::new(0, 0, Vec::new());
    // Number of the picture over the bar, and what is known of the place: -1 no pictures, 0 on its way, 1 here.
    let mut look_id: c_int = 0;
    let mut look_state: c_int = -1;
    let mut hold = Hold::new();
    let mut menu_hold = Hold::new();
    let mut row = scrub::Row::new();
    // -1: not tried yet, 0: not possible, 1: ready.
    let mut row_ok: c_int = -1;
    let mut row_pics = RowPictures { px: Vec::new() };
    let mut row_stats = RowStats::default();
    let mut row_from = 0i64;

    loop {
        let now = nuvio_now_ms();
        let st = nuvio_player_state(&mut pos_ms, &mut dur_ms, &mut bytes);
        if !loading && now >= save_at {
            // Not in the middle of a jump: the place is not final then.
            if save_at > 0 && scrub.is_none() && st != PLAYER_SEEKING {
                save(&Watched { pos_ms, dur_ms, ended: false, keep: &keep, sound, look: look.map(|l| (l, tracks_panel.font.as_str())), stats_line });
            }
            save_at = now + 60_000;
        }
        let (pressed, pd) = pad_pressed(pad_handle, prev_btns);
        let held = pd.buttons;

        if loading {
            if pressed & ps5_io::BTN_CIRCLE != 0 {
                break;
            }
            let mut full: c_int = 0;
            let queued = nuvio_player_buffered_ms(&mut full);
            let want = prefs.start_buffer_sec as c_int * 1000;
            if filling && (queued >= want || full != 0 || now - fill_t0 > 40_000 || pressed & ps5_io::BTN_CROSS != 0) {
                filling = false;
                nuvio_player_set_paused(0);
                log_bytes(fd, format!("[nuvio-rs] start buffer: {} ms queued (wanted {}) full={}", queued, want, full).as_bytes());
            }
            if !filling && nuvio_player_frame_ready() != 0 {
                loading = false;
                robot::picture_shown();
                bar.show(now + OSD_MS);
                dirty = true;
                log_bytes(fd, format!("[nuvio-rs] first picture after {} ms", now - t0).as_bytes());
            } else if nuvio_player_ended() != 0 {
                error = String::from("This source ended before it started. Try another one.");
                break;
            } else if now - fill_t0 > 60_000 {
                error = String::from("This source is too slow to start. Try another one.");
                break;
            } else {
                images.pump();
                if filling {
                    screen.draw(osd_fb, images, now as u32, "Buffering.", Some(queued.max(0) as f32 / want.max(1) as f32));
                } else {
                    screen.draw(osd_fb, images, now as u32, "Starting stream.", None);
                }
                present(osd_fb);
                ps5_io::usleep(6_000);
                continue;
            }
        }

        // Answers from the background.
        if let Some(d) = bg::take_slot(Slot::Skips).filter(|d| d.gen == gen) {
            if let Got::Skips(found) = d.got {
                skips = extras::merge_skips(&found, &named_parts, prefs.title.as_ref().map_or(false, |t| t.series));
                log_bytes(fd, format!("[nuvio-rs] parts to skip: {} online, {} from chapters", found.len(), named_parts.len()).as_bytes());
            }
        }
        if let Some(d) = bg::take_slot(Slot::Subs).filter(|d| d.gen == gen) {
            outside_left = outside_left.saturating_sub(1);
            if let Got::Subs(found) = d.got {
                let first = outside.len() as i32 + extras::OUTSIDE;
                log_bytes(fd, format!("[nuvio-rs] subtitles outside the video: {} more", found.len()).as_bytes());
                tracks_panel.add_subs(found.iter().enumerate().map(|(i, s)| panel::Track {
                    id: first + i as i32,
                    lang: app::language_name(&s.lang),
                    title: s.title.clone(),
                    meta: String::new(),
                    badge: if s.file { "FILE" } else { "ADD-ON" },
                    forced: s.forced,
                    picture: false,
                }).collect());
                outside.extend(found);
            }
            tracks_panel.looking = outside_left > 0;
            dirty = true;
            if want_outside && sub_sel < 0 {
                let at = match &outside_pick {
                    Some(k) => outside.iter().position(|o| o.lang == k.lang && o.title == k.title).or_else(|| {
                        if outside_left == 0 { outside.iter().position(|o| o.lang == k.lang) } else { None }
                    }),
                    None if outside_left == 0 => outside.iter().position(|o| !o.forced && app::language_matches(prefs.sub_lang, &o.lang)),
                    None => None,
                };
                if let Some(i) = at {
                    want_outside = false;
                    choose = Some(extras::OUTSIDE + i as i32);
                }
            }
        }
        if let Some(d) = bg::take_slot(Slot::SubFile).filter(|d| d.gen == gen && d.idx as i32 == sub_sel) {
            match d.got {
                Got::Cues(Some(c)) => {
                    log_bytes(fd, format!("[nuvio-rs] outside subtitles loaded: {} lines", c.len()).as_bytes());
                    cues = c;
                    if sync_last {
                        sync_last = false;
                        tracks_panel.sync = Some(autosync::State::NoFit);
                    } else if prefs.auto_sync.is_some() {
                        tracks_panel.sync = Some(autosync::State::Working);
                        sync_since = now;
                        nuvio_subtimes_ask();
                    }
                    dirty = true;
                }
                _ => {
                    log_bytes(fd, b"[nuvio-rs] outside subtitles could not be loaded");
                    note = ("These subtitles could not be loaded. Try another one.", now + 4000);
                }
            }
        }
        if sync_since > 0 {
            let there = nuvio_subtimes(-1, core::ptr::null_mut(), 0);
            if there == -2 {
                sync_since = 0;
                bg::submit(Slot::SubSync, gen, sub_sel as usize, true, Box::new(|| Got::Sync(autosync::Outcome::NoReference)));
            } else if there >= 0 {
                sync_since = 0;
                let lang = outside.get((sub_sel - extras::OUTSIDE).max(0) as usize).map_or_else(String::new, |o| app::language_name(&o.lang));
                let inside: Vec<autosync::Track> = tracks
                    .iter()
                    .filter(|t| t.kind == player_tracks::TRACK_KIND_SUBTITLE)
                    .map(|t| {
                        let n = nuvio_subtimes(t.stream_index, core::ptr::null_mut(), 0).max(0);
                        let mut times = alloc::vec![0i64; n as usize];
                        let _ = nuvio_subtimes(t.stream_index, times.as_mut_ptr(), n);
                        autosync::Track { same_language: app::language_name(&t.language()) == lang, times }
                    })
                    .collect();
                let lines = cues.clone();
                bg::submit(Slot::SubSync, gen, sub_sel as usize, true, Box::new(move || Got::Sync(autosync::run(&lines, inside))));
            } else if now - sync_since > 60_000 {
                sync_since = 0;
                log_bytes(fd, b"[nuvio-rs] auto sync: the index did not come");
                bg::submit(Slot::SubSync, gen, sub_sel as usize, true, Box::new(|| Got::Sync(autosync::Outcome::NoReference)));
            }
        }
        if live && tracks_panel.sync.is_some() && now >= live_at {
            live_at = i64::MAX; // until the answer is here
            let seen: Vec<autosync::Track> = tracks
                .iter()
                .filter(|t| t.kind == player_tracks::TRACK_KIND_SUBTITLE)
                .map(|t| {
                    let mut times = alloc::vec![0i64; 600];
                    let n = nuvio_subtimes_seen(t.stream_index, times.as_mut_ptr(), times.len() as c_int);
                    times.truncate(n.max(0) as usize);
                    autosync::Track { same_language: false, times }
                })
                .filter(|t| t.times.len() >= autosync::LIVE_LINES)
                .collect();
            if seen.is_empty() {
                live_at = now + 2000;
            } else {
                let (lines, at) = (live_cues.clone(), pos_ms);
                bg::submit(Slot::SubSync, gen, sub_sel as usize, true, Box::new(move || {
                    let (o, n) = autosync::live(&lines, seen, at);
                    Got::LiveSync(o, n)
                }));
            }
        }
        if let Some(d) = bg::take_slot(Slot::SubSync).filter(|d| d.gen == gen && d.idx as i32 == sub_sel && (live || tracks_panel.sync == Some(autosync::State::Working))) {
            use autosync::{Outcome, State};
            let before = tracks_panel.sync.unwrap_or(State::Working);
            let state = match d.got {
                Got::Sync(Outcome::NoReference) if !live && tracks.iter().any(|t| t.kind == player_tracks::TRACK_KIND_SUBTITLE) => {
                    log_bytes(fd, b"[nuvio-rs] auto sync: nothing in the index, compares while playing");
                    live = true;
                    live_at = now;
                    live_fit = None;
                    live_cues = cues.clone();
                    State::Working
                }
                Got::LiveSync(Outcome::Fit(fit), _) => {
                    live_at = now + 20_000;
                    let offset = fit.pieces.first().map_or(0, |p| p.offset);
                    let same = live_fit.map_or(false, |(s, o)| s == fit.scale && (o - offset).abs() <= 80);
                    if same {
                        before
                    } else {
                        live_fit = Some((fit.scale, offset));
                        // How far off it is here: at another speed the whole film says little.
                        let here = (pos_ms as f64 * (1.0 / fit.scale - 1.0)) as i64 - offset;
                        log_bytes(fd, format!("[nuvio-rs] auto sync while playing: {} of {} fit, speed {}/100000, {} ms, off by {} ms", fit.hits, fit.of, (fit.scale * 100_000.0) as i64, offset, here).as_bytes());
                        if !keep.sub_auto {
                            keep.sub_auto = true;
                            keep.sub_ms = 0;
                            tracks_panel.sub_ms = 0;
                            nuvio_player_set_subtitle_delay(0);
                            save_at = now + 2000;
                        }
                        cues = live_cues.clone();
                        if fit.scale == 1.0 && offset.abs() <= prefs.auto_sync.unwrap_or(0) {
                            State::NotNeeded
                        } else {
                            fit.apply(&mut cues);
                            State::Synced
                        }
                    }
                }
                Got::LiveSync(o, n) => {
                    // Found once, or not enough seen yet: that stays.
                    live_at = now + if before == State::Working { 3000 } else { 20_000 };
                    if before == State::Working && o == Outcome::NoFit && n >= autosync::LIVE_SURE { State::NoFit } else { before }
                }
                Got::Sync(Outcome::Fit(fit)) => {
                    let most = fit.most(&cues);
                    log_bytes(fd, format!("[nuvio-rs] auto sync: {} of {} lines fit, speed {}/100000, {} parts, first {} ms, most {} ms", fit.hits, fit.of, (fit.scale * 100_000.0) as i64, fit.pieces.len(), fit.pieces.first().map_or(0, |p| p.offset), most).as_bytes());
                    // A delay from before auto sync was there for the same reason.
                    if !keep.sub_auto {
                        keep.sub_auto = true;
                        keep.sub_ms = 0;
                        tracks_panel.sub_ms = 0;
                        nuvio_player_set_subtitle_delay(0);
                        save_at = now + 2000;
                    }
                    if most <= prefs.auto_sync.unwrap_or(0) {
                        State::NotNeeded
                    } else {
                        fit.apply(&mut cues);
                        State::Synced
                    }
                }
                Got::Sync(Outcome::NoReference) => State::NoReference,
                Got::Sync(Outcome::NoFit) => State::NoFit,
                _ => State::Failed,
            };
            if state != before && !matches!(state, State::Synced | State::NotNeeded) {
                log_bytes(fd, format!("[nuvio-rs] auto sync: {}", state.label()).as_bytes());
            }
            tracks_panel.sync = Some(state);
            dirty = true;
            if state == State::NoFit && before != state && sync_more > 0 {
                let first = *sync_first.get_or_insert(sub_sel);
                sync_more -= 1;
                let after = (sub_sel - extras::OUTSIDE + 1).max(0) as usize;
                let next = outside.iter().enumerate().skip(after).find(|(_, o)| !o.forced && app::language_matches(prefs.sub_lang, &o.lang)).map(|(i, _)| i);
                match next.filter(|_| sync_more > 0) {
                    Some(i) => choose = Some(extras::OUTSIDE + i as i32),
                    None if first != sub_sel => {
                        choose = Some(first);
                        sync_last = true;
                        sync_more = 0;
                    }
                    None => sync_more = 0,
                }
            }
        }
        if let Some(t) = choose.take() {
            sync_since = 0;
            live = false;
            tracks_panel.sync = None;
            bg::cancel(Slot::SubSync);
            if let Some(o) = outside.get((t - extras::OUTSIDE) as usize).cloned() {
                let _ = player_tracks::select_subtitle(-1);
                sub_sel = t;
                tracks_panel.sub_sel = t;
                cues.clear();
                bg::cancel(Slot::SubFile);
                bg::submit(Slot::SubFile, gen, t as usize, true, Box::new(move || Got::Cues(extras::load_sub(&o))));
            }
        }

        // A part that can be skipped: the button counts down while the controls are away.
        let part = extras::active_early(&skips, pos_ms, early).map(|i| skips[i]).filter(|_| scrub.is_none());
        if part.map(|s| s.part) != skip_part.map(|s| s.part) {
            skip_left = SKIP_SHOW_MS;
        }
        if part.is_some() && !osd_was_on && !track_menu && chapter_menu.is_none() && !paused {
            skip_left -= now - last_pass;
        }
        let passed = now - last_pass;
        last_pass = now;
        skip_part = part;

        // The next episode card. It stands where the ending would be skipped to the same place.
        let due = prefs.next.is_some() && extras::next_card_due(&skips, pos_ms, dur_ms, prefs.auto_next);
        if !due {
            card_left = NEXT_COUNT_MS;
            card_armed |= st & PLAYER_SEEKING == 0 && dur_ms > 0;
        }
        let card_now = due && !card_dismissed && !track_menu && chapter_menu.is_none() && scrub.is_none();
        dirty |= card_now != card_on;
        card_on = card_now;
        let mut pressed = pressed;
        if let Some(n) = prefs.next.as_ref().filter(|_| card_on) {
            images.ensure(&n.picture);
            images.pump();
            if images.is_cached(&n.picture) != card_picture {
                card_picture = !card_picture;
                dirty = true;
            }
            if prefs.auto_next && card_armed && !paused && st & (PLAYER_SEEKING | PLAYER_STALLED) == 0 {
                let second = (card_left + 999) / 1000;
                card_left -= passed;
                dirty |= (card_left + 999) / 1000 != second;
            }
            // With the controls open Cross pauses, as with the skip button.
            let button = if osd_was_on { ps5_io::BTN_TRIANGLE } else { ps5_io::BTN_CROSS | ps5_io::BTN_TRIANGLE };
            if pressed & button != 0 || card_left <= 0 {
                log_bytes(fd, format!("[nuvio-rs] next episode at {} s, {}", pos_ms / 1000, if pressed & button != 0 { "chosen" } else { "countdown" }).as_bytes());
                ended = true;
                go_next = true;
                break;
            }
            // A stuck video is still left at once.
            if pressed & ps5_io::BTN_CIRCLE != 0 && !(wait_since != 0 && now - wait_since > STUCK_MS) {
                card_dismissed = true;
                card_on = false;
                dirty = true;
                pressed &= !ps5_io::BTN_CIRCLE;
            }
        }
        let skip_now = part.is_some() && !info_open && !row.on() && !card_on && !track_menu && chapter_menu.is_none() && (skip_left > 0 || osd_was_on);
        if skip_now != skip_shown || (skip_now && !osd_was_on && now - skip_drawn > 200) {
            skip_shown = skip_now;
            skip_drawn = now;
            dirty = true;
        }
        let mut skipped = false;
        if let Some(s) = part.filter(|_| skip_now) {
            let button = if osd_was_on { ps5_io::BTN_TRIANGLE } else { ps5_io::BTN_CROSS | ps5_io::BTN_TRIANGLE };
            if pressed & button != 0 && prefs.next.is_some() && extras::ends_the_file(&s, dur_ms) {
                // Nothing is left to watch: finished, not parked on the last second.
                log_bytes(fd, format!("[nuvio-rs] ending skipped at {} s: episode finished", pos_ms / 1000).as_bytes());
                ended = true;
                break;
            }
            if pressed & button != 0 {
                nuvio_player_seek_to(s.end_ms);
                pos_ms = s.end_ms;
                wait_since = now;
                wait_logged = true;
                skip_part = None;
                skip_shown = false;
                skipped = true;
                dirty = true;
                log_bytes(fd, format!("[nuvio-rs] {} to {} s", extras::label(&s, &skips), s.end_ms / 1000).as_bytes());
            }
        }
        let pressed = if skipped { 0 } else { pressed };
        if pressed != 0 {
            bar.show(now + OSD_MS);
            dirty = true;
        }
        let stick = |v: u8| if v < 50 { -1 } else if v > 205 { 1 } else { 0 };
        if info_open {
            if pressed & ps5_io::BTN_CROSS != 0 {
                stats_line = !stats_line;
                save_at = now + 2000;
            }
            if pressed & (ps5_io::BTN_CIRCLE | ps5_io::BTN_OPTIONS) != 0 {
                info_open = false;
            }
        } else if let Some(at) = chapter_menu {
            let dir = if held & ps5_io::BTN_UP != 0 || stick(pd.left_stick_y) < 0 {
                1
            } else if held & ps5_io::BTN_DOWN != 0 || stick(pd.left_stick_y) > 0 {
                2
            } else {
                0
            };
            let last = chapters.len() - 1;
            let mut to = at;
            if menu_hold.step(dir, now).is_some() {
                to = if dir == 1 { at.saturating_sub(1) } else { (at + 1).min(last) };
            }
            if pressed & ps5_io::BTN_L1 != 0 {
                to = at.saturating_sub(5);
            }
            if pressed & ps5_io::BTN_R1 != 0 {
                to = (at + 5).min(last);
            }
            dirty |= to != at;
            chapter_menu = Some(to);
            if pressed & ps5_io::BTN_CIRCLE != 0 {
                chapter_menu = None;
            } else if pressed & ps5_io::BTN_CROSS != 0 {
                chapter_menu = None;
                pos_ms = chapters[to].0;
                nuvio_player_seek_to(pos_ms);
                if core::mem::take(&mut paused) {
                    nuvio_player_set_paused(0);
                }
                wait_since = now;
                wait_logged = true;
                log_bytes(fd, format!("[nuvio-rs] chapter {} of {}: {} s", to + 1, chapters.len(), pos_ms / 1000).as_bytes());
            }
        } else if track_menu {
            let (dir, key) = if held & ps5_io::BTN_UP != 0 || stick(pd.left_stick_y) < 0 {
                (1, NavKey::Up)
            } else if held & ps5_io::BTN_DOWN != 0 || stick(pd.left_stick_y) > 0 {
                (2, NavKey::Down)
            } else if held & ps5_io::BTN_LEFT != 0 || stick(pd.left_stick_x) < 0 {
                (3, NavKey::Left)
            } else if held & ps5_io::BTN_RIGHT != 0 || stick(pd.left_stick_x) > 0 {
                (4, NavKey::Right)
            } else {
                (0, NavKey::Up)
            };
            let mut todo: Vec<(NavKey, bool)> = Vec::new();
            if menu_hold.step(dir, now).is_some() {
                todo.push((key, false));
            }
            // Holding Cross on a minus or plus keeps going.
            if let Some(ms) = cross_hold.step((held & ps5_io::BTN_CROSS != 0) as i32, now) {
                if ms == 0 || tracks_panel.on_control() {
                    todo.push((NavKey::Select, ms > 1500));
                }
            }
            for (btn, key) in [
                (ps5_io::BTN_L1, NavKey::PrevPage),
                (ps5_io::BTN_R1, NavKey::NextPage),
                (ps5_io::BTN_CIRCLE, NavKey::Back),
                (ps5_io::BTN_SQUARE, NavKey::TracksShortcut),
            ] {
                if pressed & btn != 0 {
                    todo.push((key, false));
                }
            }
            for (key, fast) in todo {
                dirty = true;
                match tracks_panel.key(key, fast) {
                    Act::None => {}
                    Act::Close => track_menu = false,
                    Act::Audio(t) => {
                        if player_tracks::select_audio(t) == 0 {
                            audio_sel = t;
                            keep.audio = pick_of(t, &[]);
                            save_at = now + 2000;
                            log_bytes(fd, format!("[nuvio-rs] audio track selected: {}", t).as_bytes());
                        }
                        tracks_panel.audio_sel = audio_sel;
                    }
                    Act::Subtitle(t) if t >= extras::OUTSIDE => {
                        want_outside = false;
                        sync_more = 0;
                        sync_last = false;
                        choose = Some(t);
                        keep.sub = Some(pick_of(t, &outside));
                        keep.sub_auto = false;
                        save_at = now + 2000;
                    }
                    Act::Subtitle(t) => {
                        want_outside = false;
                        if player_tracks::select_subtitle(t) == 0 {
                            sub_sel = t;
                            sync_since = 0;
                            live = false;
                            sync_more = 0;
                            tracks_panel.sync = None;
                            keep.sub = Some(pick_of(t, &outside));
                            keep.sub_auto = false;
                            save_at = now + 2000;
                        }
                        tracks_panel.sub_sel = sub_sel;
                    }
                    Act::Changed(Control::Output | Control::ReceiverDelay) => {
                        tune_at = now;
                        save_at = now + 2000;
                        sound = Some((tracks_panel.output, tracks_panel.receiver_ms));
                    }
                    Act::Changed(Control::SubtitleDelay) => {
                        nuvio_player_set_subtitle_delay(tracks_panel.sub_ms);
                        keep.sub_ms = tracks_panel.sub_ms;
                        save_at = now + 2000;
                    }
                    Act::Changed(c) => {
                        if c == Control::Font || c == Control::Reset {
                            if !try_font(fd, &tracks_panel.font).is_empty() {
                                tracks_panel.font.clear();
                            }
                        }
                        look = Some(tracks_panel.look);
                        save_at = now + 2000;
                        sub_style = looks(&tracks_panel.look, film_hdr);
                    }
                }
            }
        } else {
            if pressed & ps5_io::BTN_CIRCLE != 0 {
                if scrub.take().is_none() {
                    // First the controls go away, then the player. A stuck video is left at once.
                    if !osd_was_on || wait_since != 0 && now - wait_since > STUCK_MS {
                        break;
                    }
                    bar.hide();
                }
            }
            let mut commit = false;
            if pressed & ps5_io::BTN_CROSS != 0 {
                if scrub.is_some() {
                    commit = true;
                } else {
                    paused = !paused;
                    nuvio_player_set_paused(if paused { 1 } else { 0 });
                }
            }
            if pressed & ps5_io::BTN_OPTIONS != 0 {
                scrub = None;
                info_open = true;
                hud_at = 0;
            }
            if pressed & ps5_io::BTN_SQUARE != 0 {
                scrub = None;
                track_menu = true;
                // Atmos is only known once the sound has been read.
                tracks_panel.audio = panel_tracks(&tracks, player_tracks::TRACK_KIND_AUDIO);
                tracks_panel.open(audio_sel, sub_sel);
                menu_hold = Hold::new();
            }
            if pressed & (ps5_io::BTN_UP | ps5_io::BTN_DOWN) != 0 && !chapters.is_empty() {
                scrub = None;
                chapter_menu = Some(extras::chapter_at(&chapters, pos_ms));
                // The press that opened the list does not move in it.
                menu_hold = Hold::new();
                menu_hold.step(if pressed & ps5_io::BTN_UP != 0 { 1 } else { 2 }, now);
            }
            // Left / Right and L1 / R1 open the row of pictures, and Cross goes there. A film
            // without pictures has a marker, and jumps when the buttons have been still for a moment.
            let dir = if held & ps5_io::BTN_LEFT != 0 || pd.left_stick_x < 40 {
                -1
            } else if held & ps5_io::BTN_RIGHT != 0 || pd.left_stick_x > 215 {
                1
            } else if held & ps5_io::BTN_L1 != 0 {
                -2
            } else if held & ps5_io::BTN_R1 != 0 {
                2
            } else {
                0
            };
            if let Some(ms) = hold.step(dir, now) {
                let turbo = held & ps5_io::BTN_TOUCHPAD != 0;
                let sec = if dir.abs() == 2 {
                    if ms > 3000 { 300 } else { 60 }
                } else if ms > 4000 {
                    60
                } else if ms > 1500 || turbo {
                    30
                } else {
                    10
                };
                let long = dir.abs() == 2;
                if !row.on() && row_ok != 0 && dur_ms > 10_000 && nuvio_preview_find(0, &mut 0) >= 0 {
                    if row_ok < 0 {
                        row_ok = nuvio_row_init();
                    }
                    if row_ok > 0 {
                        // Room for the next digits may have been taken by the menus.
                        row.set_digits(gfx::row_digits(osd_fb, |i, px, w, h| {
                            nuvio_ui_texture(scrub::Row::digit_texture(i), px.as_ptr(), w as c_int, h as c_int, 0);
                        }));
                        row_from = pos_ms;
                        row.start(scrub.unwrap_or(pos_ms), dur_ms - 5000);
                        row_stats = RowStats::default();
                    }
                }
                if row.on() {
                    if ms == 0 {
                        row.tap(dir, if long { 6 } else { 1 });
                    } else {
                        row.hold(dir, scrub::pace(ms, long || turbo));
                    }
                }
                let mut to = (scrub.unwrap_or(pos_ms) + dir.signum() as i64 * sec * 1000).max(0);
                if dur_ms > 0 {
                    to = to.min((dur_ms - 5000).max(0));
                }
                scrub_waits = ms > 0 || row.on() || scrub_waits && scrub.is_some();
                scrub = Some(to);
                scrub_at = now;
                dirty = true;
            }
            if row.on() {
                if dir == 0 {
                    row.release();
                }
                if scrub.is_some() {
                    scrub = Some(row.target());
                }
            }
            if scrub.is_some() && (commit || (!scrub_waits && dir == 0 && now - scrub_at > 450)) {
                let to = scrub.take().unwrap_or(0);
                nuvio_player_seek_to(to);
                // Chosen with Cross: that is where it goes on.
                if commit && core::mem::take(&mut paused) {
                    nuvio_player_set_paused(0);
                }
                pos_ms = to;
                wait_since = now;
                wait_logged = true;
                log_bytes(fd, format!("[nuvio-rs] seek to {} s", to / 1000).as_bytes());
                dirty = true;
            }
        }

        // The row of pictures, or without it the picture of the place the bar is at.
        if row.on() && (scrub.is_none() || nuvio_preview_find(0, &mut 0) < 0) {
            row.stop();
            row_stats.log(fd);
            nuvio_preview_stop();
            dirty = true;
        }
        if row.visible() {
            let t = nuvio_now_ms();
            row.tick(row_stats.frame(now));
            if row.on() {
                nuvio_preview_row(row.middle(), row.heading());
            }
            gfx::set_zoom(prefs.size);
            row.draw(&gfx::row_place(), &mut row_pics);
            let (back, quads) = row.quads();
            nuvio_player_row(quads.as_ptr(), back as c_int, quads.len() as c_int);
            row_stats.work(nuvio_now_ms() - t);
            if !row.visible() {
                nuvio_player_row(core::ptr::null(), 0, 0);
                row_pics.px = Vec::new();
            }
        }
        match scrub.filter(|_| scrub_waits && !row.on()) {
            Some(to) => {
                if look_px.is_empty() {
                    look_px.resize(480 * 270, 0);
                }
                nuvio_preview_want(to);
                let (mut w, mut h, mut exact) = (0, 0, 0);
                let id = nuvio_preview_take(to, look_id, look_px.as_mut_ptr(), &mut w, &mut h, &mut exact);
                if id > 0 && id != look_id && w > 0 && h > 0 {
                    look_id = id;
                    look_pic = image::Texture::new(w as u32, h as u32, look_px[..(w * h) as usize].to_vec());
                    dirty = true;
                }
                if id.signum() != look_state {
                    look_state = id.signum();
                    dirty = true;
                }
            }
            None if look_px.is_empty() => {}
            None => {
                nuvio_preview_stop();
                look_px = Vec::new();
                look_pic = image::Texture::new(0, 0, Vec::new());
                look_id = 0;
                look_state = -1;
            }
        }

        // Waiting for data: say so when it lasts longer than a blink.
        let waiting = st & (PLAYER_SEEKING | PLAYER_STALLED) != 0;
        if waiting && wait_since == 0 {
            wait_since = now;
            wait_logged = false;
        } else if !waiting && wait_since != 0 && scrub.is_none() {
            if now - wait_since > 700 || wait_logged {
                log_bytes(fd, format!("[nuvio-rs] picture back after {} ms", now - wait_since).as_bytes());
            }
            wait_since = 0;
            bar.linger(now + 1500);
            dirty = true;
        }
        let spinner = if waiting && now - wait_since > 250 { Some(now as u32) } else { None };
        if track_menu && tracks_panel.sync == Some(autosync::State::Working) && now - spin_at > 80 {
            spin_at = now;
            tracks_panel.clock = now as u32;
            dirty = true;
        }
        if spinner.is_some() && now - spin_at > 40 || paused && now - spin_at > STILL_MS {
            spin_at = now;
            dirty = true;
        }

        if now - hud_at > 1000 {
            hud_at = now;
            nuvio_player_stats(&mut stats, (stats_line && !prefs.source.drive) as c_int);
            meter.step(&stats, now);
            if film_hdr != (stats.hdr_out > 0) {
                film_hdr = !film_hdr;
                sub_style = looks(&tracks_panel.look, film_hdr);
                dirty = true;
            }
            if stats_line && robot::active() {
                let words: Vec<String> = meter.line(prefs.source.drive).iter().map(|i| format!("{} {}{}", i.label, i.value, if i.bad { "!" } else { "" })).collect();
                log_bytes(fd, format!("[stats] {} (player {} ms, helper {} MB)", words.join(" | "), stats.buffer_ms, stats.ahead_bytes >> 20).as_bytes());
            }
            dirty |= stats_line || info_open;
            nuvio_player_get_hud(hud_buf.as_mut_ptr() as *mut c_char, hud_buf.len() as c_int);
            let first = hud.is_empty();
            hud.clear();
            hud.push_str(cstr_to_str(hud_buf.as_ptr() as *const c_char));
            if first {
                log_bytes(fd, format!("[nuvio-rs] picture: {}", hud).as_bytes());
            }
        }
        if now - sub_at > 60 {
            sub_at = now;
            let t_sub = nuvio_now_ms();
            let mut visible: c_int = 0;
            if nuvio_player_subtitle_image_update(&mut visible) != 0 {
                dirty = true;
                PERF.subs.add(nuvio_now_ms() - t_sub);
            }
            sub_image = visible != 0;
            let line = if now < note.1 {
                String::from(note.0)
            } else if sub_sel >= extras::OUTSIDE && !waiting {
                subtitles::text_at(&cues, (pos_ms - keep.sub_ms as i64).max(0) as u64)
            } else if sub_sel >= 0 && !waiting { player_tracks::subtitle_now().unwrap_or_default() } else { String::new() };
            if line != subtitle {
                subtitle = line;
                dirty = true;
            }
        }

        let osd_on = info_open || bar.on(now, paused) || scrub.is_some() || chapter_menu.is_some() || waiting && now - wait_since > 250;
        let shown_pos = if row.on() { row_from } else { scrub.unwrap_or(pos_ms) };
        if osd_on && shown_pos / 1000 != shown_sec {
            shown_sec = shown_pos / 1000;
            dirty = true;
        }
        if tune_at > 0 && (now - tune_at > 700 || !track_menu) {
            tune_at = 0;
            nuvio_player_set_audio_output(tracks_panel.output as c_int, tracks_panel.receiver_ms as c_int);
            log_bytes(fd, format!("[nuvio-rs] sound output: {} delay={} ms", tracks_panel.value(Control::Output), tracks_panel.receiver_ms).as_bytes());
        }
        osd_was_on = osd_on;
        let show = stats_line || track_menu || osd_on || !subtitle.is_empty() || sub_image || skip_shown || card_on;
        if show != was_shown || (was_shown && !osd_on && shown_sec >= 0) {
            was_shown = show;
            if !osd_on {
                shown_sec = -1;
            }
            dirty = true;
        }
        // The controls below the row stay as they are: drawing them takes longer than one refresh.
        if row.on() && row.frames > 1 {
            dirty = false;
        }
        let t_osd = nuvio_now_ms();
        if dirty {
            for px in osd_fb.iter_mut() {
                *px = 0;
            }
            gfx::set_zoom(prefs.size);
            if track_menu {
                gfx::render_track_panel(osd_fb, &tracks_panel, &prefs.palette);
                // What the choice looks like, right away.
                if !subtitle.is_empty() {
                    gfx::render_subtitle(osd_fb, &subtitle, &sub_style, if tracks_panel.placing() { sub_style.bottom_margin_px as usize } else { 30 });
                }
            } else if info_open {
                let track = |sel: i32| tracks.iter().find(|t| t.stream_index == sel);
                let audio = track(audio_sel).map(|t| {
                    let mut format = app::audio_format_name(&t.codec_name(), t.channels);
                    if t.atmos() {
                        format.push_str(" + Atmos");
                    }
                    info::Track { format, language: app::language_name(&t.language()), name: String::new(), khz: t.sample_rate / 1000 }
                });
                let sub = match outside.get((sub_sel - extras::OUTSIDE).max(0) as usize) {
                    Some(o) if sub_sel >= extras::OUTSIDE => Some(info::Track { format: String::from("Outside the video"), language: app::language_name(&o.lang), name: o.title.clone(), khz: 0 }),
                    _ => track(sub_sel).map(|t| info::Track {
                        format: panel_tracks(core::slice::from_ref(t), player_tracks::TRACK_KIND_SUBTITLE).first().map_or_else(String::new, |p| String::from(p.badge)),
                        language: app::language_name(&t.language()),
                        name: t.title(),
                        khz: 0,
                    }),
                };
                let all = info::sections(&prefs.source, cstr_to_str(nuvio_player_codec()), &stats, dur_ms, audio.as_ref(), cstr_to_str(nuvio_player_audio_output()), sub.as_ref());
                gfx::render_info(osd_fb, title, &all, stats_line);
            } else {
                let pos_text = fmt_time((shown_pos / 1000).max(0) as u32);
                let name_of = |sel: i32| tracks.iter().find(|t| t.stream_index == sel);
                let spoken = |lang: String, else_: &str| if lang.is_empty() { String::from(else_) } else { lang };
                // Everything else about them is in the info screen and behind Square.
                let audio_label = spoken(name_of(audio_sel).map_or_else(String::new, |t| app::language_name(&t.language())), "Default");
                let sub_label = match outside.get((sub_sel - extras::OUTSIDE).max(0) as usize) {
                    Some(o) if sub_sel >= extras::OUTSIDE => spoken(app::language_name(&o.lang), "On"),
                    _ => name_of(sub_sel).map_or_else(|| String::from("Off"), |t| spoken(app::language_name(&t.language()), "On")),
                };
                let dur_text = if dur_ms > 0 { fmt_time((dur_ms / 1000) as u32) } else { String::from("--:--") };
                gfx::render_player_overlay(osd_fb, &PlayerOsd {
                    title,
                    subtitle: subtitle_label,
                    paused,
                    progress: if dur_ms > 0 { shown_pos as f32 / dur_ms as f32 } else { 0.0 },
                    position_text: pos_text.as_str(),
                    duration_text: dur_text.as_str(),
                    osd_visible: osd_on,
                    // The picture is where the subtitle would be.
                    subtitle_text: if look_state >= 0 || row.on() || card_on { "" } else { subtitle.as_str() },
                    sub_style: &sub_style,
                    audio_label: audio_label.as_str(),
                    sub_label: sub_label.as_str(),
                    spinner: spinner.filter(|_| !row.on()),
                    stuck: waiting && now - wait_since > STUCK_MS,
                    scrubbing: scrub.is_some(),
                    chapters: !chapters.is_empty(),
                    list_open: chapter_menu.is_some(),
                    preview: if look_state >= 0 { Some(gfx::Preview { picture: &look_pic, here: look_state > 0 }) } else { None },
                    row: row.on(),
                });
                if let Some(s) = skip_part.filter(|_| skip_shown) {
                    let left = if osd_on { None } else { Some(skip_left as f32 / SKIP_SHOW_MS as f32) };
                    gfx::render_skip_button(osd_fb, extras::label(&s, &skips), left, !osd_on, &prefs.palette);
                }
                if osd_on && chapter_menu.is_none() && !row.on() {
                    show_clock(osd_fb, wall, dur_ms, shown_pos);
                }
                if let Some(n) = prefs.next.as_ref().filter(|_| card_on) {
                    let status = if prefs.auto_next && card_armed { format!("Playing in {}s", (card_left + 999) / 1000) } else { String::new() };
                    gfx::render_next_card(osd_fb, images, &n.label, &n.picture, &status, osd_on, &prefs.palette);
                    if !subtitle.is_empty() {
                        gfx::render_subtitle(osd_fb, &subtitle, &sub_style, gfx::next_card_clearance(osd_on).max(sub_style.bottom_margin_px as usize));
                    }
                }
                if sub_image && !waiting && look_state < 0 && !row.on() && chapter_menu.is_none() {
                    let floor = if card_on { gfx::HEIGHT - gfx::next_card_clearance(osd_on) } else if osd_on { gfx::osd_top() } else { gfx::HEIGHT };
                    nuvio_player_subtitle_image_draw(osd_fb.as_mut_ptr(), gfx::WIDTH as c_int, gfx::HEIGHT as c_int, floor as c_int);
                }
                if let Some(at) = chapter_menu {
                    gfx::render_chapters(osd_fb, &chapters, pos_ms, dur_ms, at, &prefs.palette);
                }
            }
        }
        if dirty && stats_line && !row.on() && !track_menu {
            gfx::render_stats(osd_fb, &meter.line(prefs.source.drive));
        }
        let screen_shot = SHOT.starts_with("shotscreen");
        if !SHOT.is_empty() && !screen_shot {
            save_shot(osd_fb);
        }
        let tr = nuvio_player_present_tick(
            osd_fb.as_ptr(),
            gfx::WIDTH as c_int,
            gfx::HEIGHT as c_int,
            if show { 1 } else { 0 },
            if dirty { 1 } else { 0 },
        );
        if screen_shot {
            // What is really on the screen, film and all.
            let mut all = vec![0u32; 3840 * 2160];
            evo_agc_runtime_read_scanout(all.as_mut_ptr(), 3840, 2160);
            save_shot(&all);
        }
        let after = nuvio_now_ms();
        if dirty {
            PERF.osd.add(after - t_osd);
        }
        if paused || waiting {
            PERF.last_picture = 0;
        } else if tr == 1 {
            PERF.pictures += 1;
            if PERF.last_picture > 0 {
                let gap = after - PERF.last_picture;
                PERF.gap_max = PERF.gap_max.max(gap);
                PERF.late += (gap > 100) as u32;
            }
            PERF.last_picture = after;
        }
        dirty = false;
        if tr < 0 {
            log_bytes(fd, format!("[nuvio-rs] player ended: {}", cstr_to_str(nuvio_player_last_error())).as_bytes());
            // A dropped connection also ends here; only the last minutes count as finished.
            ended = dur_ms > 0 && pos_ms + (dur_ms / 20).max(20_000) >= dur_ms;
            if !ended {
                error = String::from("The connection to this source was lost. Press play to continue.");
            }
            break;
        }
        // With the row every turn ends with a refresh of the screen.
        if !row.visible() || tr == 0 {
            ps5_io::usleep(if paused { 10_000 } else { 3_000 });
        }
    }
    nuvio_player_row(core::ptr::null(), 0, 0);

    nuvio_player_state(&mut pos_ms, &mut dur_ms, &mut bytes);
    nuvio_player_close();
    if loading {
        pos_ms = 0;
    }
    PlayResult { status: format!("STOPPED {}", title), error, ended, next: go_next, pos_ms, dur_ms, keep, sound, look: look.map(|l| (l, tracks_panel.font.clone())), stats_line: Some(stats_line) }
}

/// The time and when the video ends, in the top right corner. This player has one speed.
fn show_clock(fb: &mut [u32], wall: Option<(i64, bool)>, dur_ms: i64, pos_ms: i64) {
    if let Some((zone, day24)) = wall {
        let now = unix_now();
        let ends = if dur_ms > 0 { app::clock(now + (dur_ms - pos_ms).max(0) / 1000, zone, day24) } else { String::from("--:--") };
        gfx::render_player_clock(fb, &app::clock(now, zone, day24), &ends);
    }
}

// ---------------------------------------------------------------------------
// Interactive UI loop
// ---------------------------------------------------------------------------

fn run_interactive_ui(
    fd: c_int,
    user_id: i32,
    pad: c_int,
    state: &mut AppState,
    store: &mut AddonStore,
    dcfg: &mut DebridConfig,
    acc: &mut Account,
    feeds: &mut Feeds,
) {
    let mut warm_at = 0i64;
    let mut hdr_told: Option<bool> = None;
    let (home_t0, mut home_seen) = (unsafe { nuvio_now_ms() }, 0);
    unsafe {
        let mut pad_handle = pad;
        log_bytes(
            fd,
            format!("[nuvio-rs] entering AGC GPU UI loop (pad=0x{:x})", pad_handle as u32).as_bytes(),
        );

        let mut prev_btns: u32 = 0;
        let mut held_dir: Option<NavKey> = None;
        let mut hold_ticks: u32 = 0;
        let mut cross_since = 0i64;
        let mut dirty = true;
        let (mut hero_frames, mut hero_logs, mut hero_from) = (0u32, 0u32, 0);
        let mut linear_fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
        let mut still_fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
        let mut images = ImageStore::new();
        let mut last_img_counter: u32 = 0;
        let mut img_fails = 0u32;
        let mut pass = 0u32;
        // One pass is ~12 ms (the usleep below).
        const PASSES_PER_SEC: u32 = 80;
        let mut auth_wait: u32 = 0;
        let mut login_wait: u32 = 0;
        let mut toast_left: u32 = 0;
        let mut toast_shown = String::new();
        let mut drawn_at = 0i64;

        // Tracks picked by hand, for the title they belong to.
            robot::load(nuvio_now_ms());

        loop {
            let pass_at = nuvio_now_ms();
            // Without a controller there is no way out, so keep trying.
            if pass == 10 * PASSES_PER_SEC {
                evo_agc_runtime_log_output(b"in the menus\0".as_ptr() as *const c_char);
            }
            if pad_handle < 0 && pass % PASSES_PER_SEC == 0 {
                pad_handle = open_pad(user_id);
                if pad_handle >= 0 {
                    log_bytes(fd, b"[nuvio-rs] controller opened late");
                }
            }
            if let Some(cmd) = robot::command() {
                let (name, arg) = cmd.split_once(':').unwrap_or((cmd.as_str(), ""));
                let mut waiting = false;
                match name {
                    "open" => {
                        let at = state.metas.iter().position(|m| m.id == arg).unwrap_or_else(|| {
                            let mut m = models::MetaItem::empty();
                            m.id = String::from(arg);
                            m.name = String::from(arg);
                            state.metas.push(m);
                            state.metas.len() - 1
                        });
                        let action = state.select_detail(at);
                        let _ = handle_action(fd, state, store, dcfg, acc, feeds, action);
                    }
                    "sources" => {
                        let action = state.start_streams();
                        let _ = handle_action(fd, state, store, dcfg, acc, feeds, action);
                    }
                    // Puts the focus on the biggest source, or the one after it. `big:0:USENET:playWEB` only looks at some.
                    "big" => {
                        waiting = state.sources_loading() && robot::waited(nuvio_now_ms()) < 45_000;
                        if !waiting {
                            let list = state.filtered_stream_indices();
                            let mut order: Vec<usize> = (0..list.len()).collect();
                            let mut words = arg.split(':');
                            let nth = words.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
                            order.retain(|&i| state.streams[list[i]].ready >= 0);
                            order.retain(|&i| words.clone().all(|w| state.streams[list[i]].name.contains(w) || state.streams[list[i]].title.contains(w)));
                            order.sort_by_key(|&i| core::cmp::Reverse(state.streams[list[i]].size_mb));
                            let pick = nth + robot::failed();
                            for &i in order.iter().skip(pick).take(if pick == 0 { 6 } else { 1 }) {
                                let s = &state.streams[list[i]];
                                log_bytes(fd, format!("[robot] source: {} {} {} ready={} {}", s.name, s.size_label, s.badge, s.ready, fit_owned(&s.title.replace('\n', " "), 90)).as_bytes());
                            }
                            log_bytes(fd, format!("[robot] {} sources, {} not ready", list.len(), list.len() - order.len()).as_bytes());
                            state.stream_idx = order.get(pick).copied().unwrap_or(0);
                        }
                    }
                    "out" => state.audio_output = arg.parse::<usize>().unwrap_or(0).min(app::AUDIO_OUTPUTS.len() - 1),
                    "home" => state.go_home(),
                    // From here on "Try the next source" works as it does for a person.
                    "follow" => robot::follow(),
                    // The same screen twenty times: how long drawing it and handing it over take.
                    "bench" => {
                        let (mut draw, mut show) = (0, 0);
                        for _ in 0..20 {
                            let t0 = nuvio_now_ms();
                            gfx::render_app(&mut linear_fb, state, &mut images);
                            let t1 = nuvio_now_ms();
                            present(&linear_fb);
                            draw += t1 - t0;
                            show += nuvio_now_ms() - t1;
                        }
                        log_bytes(fd, format!("[robot] bench {}: 20 screens, drawing {} ms, showing {} ms", arg, draw, show).as_bytes());
                    }
                    // Waits until every picture that was asked for is there.
                    "tiles" => {
                        let ms = robot::waited(nuvio_now_ms());
                        waiting = (images.missing() > 0 || ms < 50) && ms < 30_000;
                        if !waiting {
                            log_bytes(fd, format!("[robot] tiles {}: {} ms, {} pictures in memory, {} missing | {}", arg, ms, images.len(), images.missing(), images.stats()).as_bytes());
                        }
                    }
                    "shot" => {
                        SHOT = format!("shot-{}", arg);
                        gfx::render_app(&mut linear_fb, state, &mut images);
                        save_shot(&linear_fb);
                    }
                    // A folder on a drive, percent-encoded.
                    "files" => {
                        state.focus_screen(Screen::Files);
                        state.files.open(&net::percent_decode(arg).unwrap_or_default());
                    }
                    "end" => {
                        log_bytes(fd, b"[robot] end");
                        robot::finish();
                    }
                    "play" => {
                        robot::done_cmd(nuvio_now_ms());
                        waiting = true;
                        if let Some(url) = net::playback_url(arg, state.net_conns) {
                            let prefs = PlayPrefs {
                                look: state.subtitle_look(),
                                sub_font: state.sub_font.clone(),
                                fonts: state.fonts.clone(),
                                palette: theme::Palette::for_theme(state.theme, state.oled_true_black),
                                buffer_mb: state.buffer_mb(),
                                previews: 1,
                                stats_line: state.stats_line, auto_sync: if state.auto_sync { Some(autosync::TOLERANCES[state.sync_tolerance % autosync::TOLERANCES.len()]) } else { None },
                                source: info::Source::default(),
                                start_buffer_sec: 0,
                                audio_lang: 0,
                                audio_output: state.audio_output,
                                audio_delay_ms: 0,
                                hdr: state.settings_hdr && state.hdr_started,
                                    hdr_peak: app::HDR_PEAKS[state.hdr_peak % app::HDR_PEAKS.len()],
                                    size: state.player_zoom(),
                                sub_lang: 0,
                                resume_ms: 0,
                                listed_mb: 0,
                                runtime_sec: 0,
                                keep: TrackKeep::default(),
                                title: None,
                                sub_links: Vec::new(),
                                file: None,
                                next: None,
                                auto_next: false,
                            };
                            let mut screen = gfx::LoadingScreen::new(None);
                            let r = run_playback_loop(fd, pad_handle, user_id, &url, "Self-test", "", &mut prev_btns, &prefs, &mut linear_fb, &mut images, &mut screen, &mut |_| {});
                            robot::player_closed(nuvio_now_ms());
                            log_bytes(fd, format!("[robot] player closed: pos={} ms of {} ms {}", r.pos_ms, r.dur_ms, r.error).as_bytes());
                        }
                    }
                    _ => log_bytes(fd, format!("[robot] unknown: {}", name).as_bytes()),
                }
                if !waiting {
                    robot::done_cmd(nuvio_now_ms());
                }
                dirty = true;
            }
            {
                let mut pd = ps5_io::PadData::default();
                if read_pad(pad_handle, &mut pd) {
                    let pressed = pd.buttons & !prev_btns;
                    let held = pd.buttons;
                    prev_btns = held;
                    let turbo = (held & ps5_io::BTN_TOUCHPAD) != 0;
                    let stick_up = pd.left_stick_y < 64;
                    let stick_down = pd.left_stick_y > 192;
                    let stick_left = pd.left_stick_x < 64;
                    let stick_right = pd.left_stick_x > 208;
                    let cur_dir = if (held & ps5_io::BTN_UP) != 0 || stick_up {
                        Some(NavKey::Up)
                    } else if (held & ps5_io::BTN_DOWN) != 0 || stick_down {
                        Some(NavKey::Down)
                    } else if (held & ps5_io::BTN_LEFT) != 0 || stick_left {
                        Some(NavKey::Left)
                    } else if (held & ps5_io::BTN_RIGHT) != 0 || stick_right {
                        Some(NavKey::Right)
                    } else if (held & ps5_io::BTN_SQUARE) != 0 && state.typing() {
                        Some(NavKey::TracksShortcut) // keeps deleting
                    } else {
                        None
                    };
                    // On a Continue Watching card Cross acts when it is let go: holding it opens the options.
                    let on_card = state.cw_menu.is_none() && state.focused_watching().is_some();
                    let mut tapped = false;
                    if (pressed & ps5_io::BTN_CROSS) != 0 && on_card {
                        cross_since = nuvio_now_ms();
                    } else if cross_since > 0 && (held & ps5_io::BTN_CROSS) == 0 {
                        cross_since = 0;
                        tapped = on_card;
                    }
                    let long = cross_since > 0 && nuvio_now_ms() - cross_since >= 500;
                    if long || (pressed & ps5_io::BTN_OPTIONS) != 0 {
                        cross_since = 0;
                        state.toggle_cw_menu();
                        nuvio_sfx_play(1, app::MENU_SOUNDS[state.menu_sounds % app::MENU_SOUNDS.len()].1);
                        dirty = true;
                    }
                    let mut nav_key: Option<NavKey> = if tapped || ((pressed & ps5_io::BTN_CROSS) != 0 && !on_card) {
                        Some(NavKey::Select)
                    } else if (pressed & ps5_io::BTN_CIRCLE) != 0 {
                        Some(NavKey::Back)
                    } else if (pressed & ps5_io::BTN_L1) != 0 {
                        Some(NavKey::PrevPage)
                    } else if (pressed & ps5_io::BTN_R1) != 0 {
                        Some(NavKey::NextPage)
                    } else if (pressed & ps5_io::BTN_TRIANGLE) != 0 {
                        Some(NavKey::SearchShortcut)
                    } else if (pressed & ps5_io::BTN_SQUARE) != 0 {
                        Some(NavKey::TracksShortcut)
                    } else if (pressed & ps5_io::BTN_L2) != 0 {
                        Some(NavKey::Shift)
                    } else if (pressed & ps5_io::BTN_R2) != 0 {
                        Some(NavKey::Submit)
                    } else {
                        None
                    };
                    if nav_key.is_none() {
                        if cur_dir != held_dir {
                            held_dir = cur_dir;
                            hold_ticks = 0;
                            nav_key = cur_dir;
                        } else if cur_dir.is_some() {
                            hold_ticks += 1;
                            let delay = if turbo { 4 } else { 12 };
                            let repeat = if turbo { 2 } else { 4 };
                            if hold_ticks >= delay && (hold_ticks - delay) % repeat == 0 {
                                nav_key = cur_dir;
                            }
                        }
                    } else {
                        // Square was just pressed: it repeats only when it is held.
                        held_dir = nav_key.filter(|k| *k == NavKey::TracksShortcut && state.typing());
                        hold_ticks = 0;
                    }

                    if let Some(k) = nav_key {
                        let steps = if turbo && matches!(k, NavKey::Up | NavKey::Down | NavKey::Left | NavKey::Right) { 2 } else { 1 };
                        for step in 0..steps {
                            let before = state.focus_mark();
                            let action = state.handle_key(k);
                            if step == 0 {
                                let vol = app::MENU_SOUNDS[state.menu_sounds % app::MENU_SOUNDS.len()].1;
                                match k {
                                    NavKey::Select => nuvio_sfx_play(1, vol),
                                    NavKey::Back => nuvio_sfx_play(2, vol),
                                    // Quieter while a direction is held.
                                    _ if action != AppAction::None || state.focus_mark() != before => nuvio_sfx_play(0, if hold_ticks > 0 { vol / 2 } else { vol }),
                                    _ => {}
                                }
                            }
                            if action == AppAction::Restart {
                                restart(fd, pad_handle, &mut linear_fb, &mut images);
                            }
                            if action == AppAction::ExitApp {
                                nuvio_sfx_stop();
                                if pad_handle >= 0 {
                                    ps5_io::scePadClose(pad_handle);
                                }
                                finish_via_system_exit();
                            }
                            dirty = true;
                            let mut next = Some(action);
                            // The sources that did not start, and what is said about the last one.
                            let mut tried: Vec<String> = Vec::new();
                            let mut note = String::new();
                            // The source used last starts without showing the list.
                            let mut quiet = false;
                            let mut carry: Option<gfx::LoadingScreen> = None;
                            while let Some(action) = next.take() {
                                let mut screen = None;
                                let mut source = String::new();
                                let mut listed_mb = 0;
                                let mut release = String::new();
                                let mut played: Option<Choice> = None;
                                let mut file_from = None;
                                state.files.playing = None;
                                let is_trailer = action == AppAction::PlayTrailer;
                                let is_source = matches!(action, AppAction::PlayStream(_));
                                let mut link = String::new();
                                if is_trailer {
                                    file_from = Some(0);
                                    screen = Some(gfx::LoadingScreen::new(state.current_detail_meta()));
                                }
                                if let AppAction::PlayFile(i, from_start) = &action {
                                    if let Some(f) = state.files.items.get(*i) {
                                        let key = state.files.key(f);
                                        release = f.name.clone();
                                        let left_at = state.files.mark(&key).map_or(0, |m| m.pos_ms);
                                        file_from = Some(if *from_start { 0 } else { left_at });
                                        screen = Some(gfx::LoadingScreen::titled(&files::title(&f.name)));
                                        // Remembers the sound, subtitles and their delay for this file.
                                        played = Some(Choice { id: format!("file:{}", key), size_mb: f.size >> 20, ..Choice::default() });
                                        state.files.playing = Some(key);
                                    }
                                }
                                let find_last = action == AppAction::LoadStreamsForDetail && state.auto_source;
                                if find_last {
                                    quiet = true;
                                    screen = Some(gfx::LoadingScreen::new(state.current_detail_meta()));
                                }
                                if let AppAction::PlayStream(i) = &action {
                                    release = state.streams.get(*i).map_or_else(String::new, |s| s.title.clone());
                                    screen = Some(carry.take().unwrap_or_else(|| gfx::LoadingScreen::new(state.current_detail_meta())));
                                    if let Some(sc) = screen.as_mut() {
                                        sc.note = core::mem::take(&mut note);
                                    }
                                    if let Some(s) = state.streams.get(*i) {
                                        source = s.name.clone();
                                        link = s.url.clone();
                                        listed_mb = s.size_mb;
                                        played = state.current_detail_meta().map(|m| Choice::new(&m.id, s));
                                    }
                                }
                                // Sources load in the background, unless the episode list is missing.
                                let known = action == AppAction::LoadDetailMeta || action == AppAction::LoadStreamsForDetail && !state.needs_detail();
                                let (playback, mut back) = if is_slow(&action) && !known {
                                    run_waiting(
                                        fd,
                                        pad_handle,
                                        &mut prev_btns,
                                        &mut linear_fb,
                                        &mut still_fb,
                                        &mut images,
                                        screen.as_mut(),
                                        (&mut *state, &mut *store, &mut *dcfg, &mut *acc, &mut *feeds),
                                        action,
                                    )
                                } else {
                                    (handle_action(fd, state, store, dcfg, acc, feeds, action), false)
                                };
                                if let (true, Some(mut sc)) = (find_last && !back, screen.as_mut()) {
                                    let t0 = nuvio_now_ms();
                                    let mut found = false;
                                    while state.auto_source && nuvio_now_ms() - t0 < 30_000 {
                                        found = state.auto_source_ready();
                                        if found {
                                            break;
                                        }
                                        if pad_pressed(pad_handle, &mut prev_btns).0 & ps5_io::BTN_CIRCLE != 0 {
                                            back = true;
                                            break;
                                        }
                                        pump_background(fd, state, feeds, store, acc);
                                        images.pump();
                                        sc.draw(&mut linear_fb, &mut images, nuvio_now_ms() as u32, "Preparing stream.", None);
                                        present(&linear_fb);
                                        ps5_io::usleep(12_000);
                                    }
                                    state.auto_source = false;
                                    if !back {
                                        log_bytes(fd, if found { b"[nuvio-rs] starting the source used last" as &[u8] } else { b"[nuvio-rs] the source used last is not there" });
                                        next = if found { state.filtered_stream_indices().get(state.stream_idx).map(|&i| AppAction::PlayStream(i)) } else { None };
                                        quiet = next.is_some();
                                        carry = screen.take().filter(|_| quiet);
                                        continue;
                                    }
                                }
                                if back && quiet {
                                    quiet = false;
                                    next = Some(state.handle_key(NavKey::Back));
                                    continue;
                                }
                                // No link for this source: the same as one that does not open.
                                if is_source && !back && playback.is_none() && debrid::only_this_source(&state.toast) {
                                    tried.push(link);
                                    let error = core::mem::take(&mut state.toast);
                                    next = try_another(fd, state, &tried, &source, &error, &mut note);
                                    continue;
                                }
                                let (url, payload, mut screen) = match (playback, screen) {
                                    (Some((u, p)), Some(sc)) if !back => (u, p, sc),
                                    (_, None) if back => {
                                        // Circle during the wait means "go back".
                                        let _ = state.handle_key(NavKey::Back);
                                        break;
                                    }
                                    _ => break,
                                };
                                let mut parts = payload.split('\u{1}');
                                let title = parts.next().unwrap_or("Nuvio");
                                let subtitle = parts.next().unwrap_or("");
                                let same = played.as_ref().and_then(|c| state.choices.find(&c.id).map(|old| (old.clone(), c)));
                                // The delay belongs to one release, the languages to the title.
                                let kept = same.map_or_else(TrackKeep::default, |(old, c)| TrackKeep {
                                    sub_ms: if (&old.source, &old.release, old.size_mb) == (&c.source, &c.release, c.size_mb) { old.keep.sub_ms } else { 0 },
                                    sub_auto: old.keep.sub_auto && (&old.source, &old.release, old.size_mb) == (&c.source, &c.release, c.size_mb),
                                    ..old.keep
                                });
                                state.now = unix_now();
                                // Films, trailers and files from a drive have none.
                                let next_up = if is_trailer || file_from.is_some() { None } else { state.next_up() };
                                let prefs = PlayPrefs {
                                    look: state.subtitle_look(),
                                sub_font: state.sub_font.clone(),
                                fonts: state.fonts.clone(),
                                    palette: theme::Palette::for_theme(state.theme, state.oled_true_black),
                                    buffer_mb: state.buffer_mb(),
                                    start_buffer_sec: state.start_buffer_sec(),
                                    audio_lang: state.settings_audio_lang,
                                    audio_output: state.audio_output,
                                    audio_delay_ms: state.audio_delay * crate::app::AUDIO_DELAY_STEP_MS,
                                    hdr: state.settings_hdr && state.hdr_started,
                                    hdr_peak: app::HDR_PEAKS[state.hdr_peak % app::HDR_PEAKS.len()],
                                    size: state.player_zoom(),
                                    sub_lang: state.settings_sub_lang,
                                    resume_ms: if robot::active() && !state.from_card { 0 } else { file_from.unwrap_or_else(|| state.resume_ms()) },
                                    listed_mb,
                                    runtime_sec: if is_trailer { trailer::seconds() } else if file_from.is_some() { 0 } else { state.current_detail_meta().map_or(0, |m| runtime_secs(&m.runtime)) },
                                    keep: kept,
                                    previews: if is_trailer { state.previews.min(1) } else { state.previews },
                                    stats_line: state.stats_line, auto_sync: if state.auto_sync { Some(autosync::TOLERANCES[state.sync_tolerance % autosync::TOLERANCES.len()]) } else { None },
                                    source: info::Source {
                                        addon: if is_trailer { String::from("Trailer") } else if file_from.is_some() { String::from("USB drive") } else { source.clone() },
                                        file: release.clone(),
                                        drive: file_from.is_some() && !is_trailer,
                                    },
                                    title: if file_from.is_none() && state.settings_skip { Some(state.title_ref()) } else { None },
                                    sub_links: if file_from.is_none() {
                                        let t = state.title_ref();
                                        addons::subtitle_sources(store, if t.series { "series" } else { "movie" }, &t.video)
                                    } else {
                                        Vec::new()
                                    },
                                    file: file_from.filter(|_| !is_trailer).and_then(|_| state.files.items.get(state.files.idx).map(|f| (state.files.path.clone(), f.name.clone()))),
                                    next: next_up,
                                    auto_next: state.settings_autoplay && !robot::leads(),
                                };
                                let r = run_playback_loop(
                                    fd,
                                    pad_handle,
                                    user_id,
                                    &url,
                                    title,
                                    subtitle,
                                    &mut prev_btns,
                                    &prefs,
                                    &mut linear_fb,
                                    &mut images,
                                    &mut screen,
                                    &mut |w| {
                                        if !is_trailer {
                                            note_watched(fd, state, &played, w)
                                        }
                                    },
                                );
                                log_bytes(fd, format!("[nuvio-rs] playback over: pos={} s of {} s ended={}", r.pos_ms / 1000, r.dur_ms / 1000, r.ended).as_bytes());
                                state.now = unix_now();
                                robot::player_closed(nuvio_now_ms());
                                if r.pos_ms > 0 && file_from.is_none() {
                                    state.start_over = false;
                                }
                                // A trailer leaves no trace, apart from changed sound settings.
                                note_watched(fd, state, &played, &Watched { pos_ms: if is_trailer { 0 } else { r.pos_ms }, dur_ms: r.dur_ms, ended: r.ended, keep: &r.keep, sound: r.sound, look: r.look.as_ref().map(|l| (l.0, l.1.as_str())), stats_line: r.stats_line.unwrap_or(state.stats_line) });
                                if robot::active() {
                                    log_bytes(fd, format!("[robot] player closed: {} {}", r.status, r.error).as_bytes());
                                }
                                if is_trailer {
                                    trailer::stop();
                                }
                                if !r.error.is_empty() {
                                    state.toast = r.error.clone();
                                    if r.pos_ms == 0 && file_from.is_none() {
                                        let at = state.filtered_stream_indices().get(state.stream_idx).copied();
                                        if let Some(t) = at.and_then(|i| state.streams.get(i)).and_then(|s| s.torrent.as_ref()) {
                                            debrid::forget(dcfg, t, state.current_episode().map(|e| (e.season, e.episode)));
                                        }
                                    }
                                    // Nothing was shown: put the focus on the next source.
                                    if r.pos_ms == 0 && is_source {
                                        tried.push(link);
                                        next = try_another(fd, state, &tried, &source, &r.error, &mut note);
                                    }
                                }
                                state.status_line = r.status;
                                // Buttons still held from the player must not act on this screen.
                                prev_btns = u32::MAX;
                                held_dir = None;
                                hold_ticks = 0;
                                if (r.next || r.ended && state.settings_autoplay && !robot::leads()) && file_from.is_none() && state.advance_episode() {
                                    let load = state.start_streams();
                                    let _ = handle_action(fd, state, store, dcfg, acc, feeds, load);
                                    // Go on as soon as the same source has the next episode.
                                    let t0 = nuvio_now_ms();
                                    let mut back = false;
                                    while state.sources_loading()
                                        && nuvio_now_ms() - t0 < 25_000
                                        && !state.streams.iter().any(|s| s.name == source)
                                    {
                                        if pad_pressed(pad_handle, &mut prev_btns).0 & ps5_io::BTN_CIRCLE != 0 {
                                            back = true;
                                            break;
                                        }
                                        pump_background(fd, state, feeds, store, acc);
                                        images.pump();
                                        state.anim = nuvio_now_ms() as u32;
                                        show_app(&mut linear_fb, state, &mut images);
                                        ps5_io::usleep(12_000);
                                    }
                                    if back {
                                        let _ = state.handle_key(NavKey::Back);
                                        break;
                                    }
                                    tried.clear();
                                    // Stay with the same source when it has this episode too.
                                    let list = state.filtered_stream_indices();
                                    next = list
                                        .iter()
                                        .copied()
                                        .find(|&i| state.streams[i].name == source)
                                        .or_else(|| list.first().copied())
                                        .map(AppAction::PlayStream);
                                } else if r.ended && prefs.next.is_some() && !robot::leads() && state.advance_episode() {
                                    // Without autoplay the next episode's sources open, as on Android TV.
                                    let load = state.start_streams();
                                    let _ = handle_action(fd, state, store, dcfg, acc, feeds, load);
                                    quiet = false;
                                }
                                // The list was never seen, so it is not where to go back to.
                                if quiet && next.is_none() && r.error.is_empty() {
                                    quiet = false;
                                    next = Some(state.handle_key(NavKey::Back));
                                }
                            }
                            if state.progress_dirty {
                                state.progress_dirty = false;
                                if !robot::active() && !state.progress.save() {
                                    log_bytes(fd, b"[nuvio-rs] progress could not be saved");
                                }
                                if !state.progress.unresolved().is_empty() {
                                    request_watch_meta(state, feeds, store);
                                }
                            }
                            if state.settings_dirty {
                                state.settings_dirty = false;
                                if !robot::active() && !fs::write_file_str(app::SETTINGS_PATH, &state.settings_to_json()) {
                                    log_bytes(fd, b"[nuvio-rs] settings could not be saved");
                                }
                            }
                        }
                    }
                }
            }

            if let Some(a) = &state.debrid_auth {
                auth_wait += 1;
                if auth_wait >= a.interval_sec * PASSES_PER_SEC && !feeds.debrid_checking {
                    auth_wait = 0;
                    feeds.debrid_checking = true;
                    let code = a.device_code.clone();
                    bg::submit(Slot::Debrid, feeds.debrid, 0, true, Box::new(move || Got::DebridStep(debrid::poll_device_auth(&code))));
                }
            } else {
                auth_wait = 0;
                // Answers that are still on their way belong to a closed sign-in.
                if feeds.debrid_checking {
                    feeds.debrid_checking = false;
                    feeds.debrid += 1;
                }
            }
            dirty |= pump_background(fd, state, feeds, store, acc);
            dirty |= state.update_tick(nuvio_now_ms());
            if matches!(state.update_stage, app::UpdateStage::Working(_)) && nuvio_now_ms() - state.update_asked > 700 {
                state.update_asked = nuvio_now_ms();
                bg::submit(Slot::Update, 0, 1, false, Box::new(|| match net::get(net::STREAMBUF_PORT, "/update", &[], 5, 4096) {
                    Some(r) if r.ok() => Got::Bytes(r.body),
                    _ => Got::Failed,
                }));
            }
            if let Some(step) = feeds.debrid_step.take() {
                if state.debrid_auth.is_some() {
                    dirty |= debrid_answer(fd, state, dcfg, step);
                }
            }
            if state.share_dirty && !save_shared(state) {
                log_bytes(fd, b"[nuvio-rs] library could not be saved");
            }
            start_push(state, feeds, acc, pass_at);
            // "SDR only" is for the menus too, from the next start on.
            if state.streambuf_ok && hdr_told != Some(state.settings_hdr) && (hdr_told.is_none() || !robot::active()) {
                let was = net::set_app_hdr(state.settings_hdr);
                log_bytes(fd, format!("[nuvio-rs] app with HDR: wanted={} was={:?}", state.settings_hdr, was).as_bytes());
                if hdr_told.is_none() {
                    // Where it cannot be changed, only the films follow the setting.
                    state.hdr_started = was.unwrap_or(state.settings_hdr);
                }
                hdr_told = Some(state.settings_hdr);
                dirty = true;
            }
            // The Usenet helper stays logged in as long as it hears this.
            if pass_at >= warm_at && state.usenet_health.ok && state.usenet_health.configured {
                warm_at = pass_at + WARM_EVERY_MS;
                bg::submit(Slot::Warm, 0, 0, true, Box::new(|| {
                    let _ = net::get(net::USENET_PORT, "/warm", &[], 3, 1024);
                    Got::Failed
                }));
            }
            // The TV may have been used since: look again now and then.
            if feeds.sync_at > 0 && pass_at > feeds.sync_at && state.screen == Screen::Home && !robot::active() {
                feeds.sync_at = pass_at + SYNC_EVERY_MS;
                start_sync(state, acc);
            }
            if state.files.dirty {
                request_files(state, feeds);
                dirty = true;
            }
            if state.fonts_dirty {
                request_fonts(state);
            }
            if state.font_load {
                load_font(fd, state);
                dirty = true;
            }
            unsafe { nuvio_gfx_menu_sharp(state.menu_sharp as c_int) };
            if state.discover_dirty && state.screen == Screen::Discover {
                request_discover(state, feeds);
                dirty = true;
            }
            if let Some(s) = &state.account_login {
                login_wait += 1;
                let now = unix_now();
                if now != state.now {
                    state.now = now;
                    dirty = true;
                }
                if login_wait >= s.interval_sec * PASSES_PER_SEC && !feeds.login_checking {
                    login_wait = 0;
                    feeds.login_checking = true;
                    let s = s.clone();
                    bg::submit(Slot::Login, feeds.login, 0, true, Box::new(move || Got::LoginStep(account::login_step(&s))));
                }
            } else {
                login_wait = 0;
                if pass % PASSES_PER_SEC == 0 {
                    state.now = unix_now();
                }
            }
            // Failed tabs stay red for a moment, then go (scheduleErrorChipRemoval).
            if feeds.sources_done_at > 0 && nuvio_now_ms() - feeds.sources_done_at > 1600 {
                feeds.sources_done_at = 0;
                dirty |= state.drop_failed_chips();
            }
            if state.settings_dirty {
                state.settings_dirty = false;
                if !robot::active() {
                    let _ = fs::write_file_str(app::SETTINGS_PATH, &state.settings_to_json());
                }
            }
            if state.toast != toast_shown {
                toast_shown = state.toast.clone();
                toast_left = 5 * PASSES_PER_SEC;
                dirty = true;
            } else if toast_left > 0 {
                toast_left -= 1;
                if toast_left == 0 {
                    state.toast.clear();
                    toast_shown.clear();
                    dirty = true;
                }
            }

            images.pump();
            for (host, code) in images.fail_log.drain(..) {
                img_fails += 1;
                if img_fails <= 40 {
                    log_bytes(fd, format!("[nuvio-rs] picture failed: host={} code={}", host, code).as_bytes());
                }
            }
            pass = pass.wrapping_add(1);
            state.anim = nuvio_now_ms() as u32;
            let home_loading = feeds.home_left > 0 || feeds.manifests_left > 0;
            // For the log: when the first add-on row was there, and when all answers were in.
            if home_seen < 2 && (if home_seen == 0 { state.home_rows.iter().any(|r| r.key.starts_with("addon")) } else { !home_loading }) {
                home_seen += 1;
                log_bytes(fd, format!("[nuvio-rs] home {} after {} ms", if home_seen == 1 { "rows shown" } else { "complete" }, nuvio_now_ms() - home_t0).as_bytes());
            }
            if home_loading != state.home_loading {
                state.home_loading = home_loading;
                dirty = true;
            }
            if pass % 3 == 0 && gfx::is_busy(state) {
                dirty = true;
            }
            let img_counter = images.decode_ok + images.decode_fail;
            if img_counter != last_img_counter {
                last_img_counter = img_counter;
                dirty = true;
            }
            if images.hero.moving {
                dirty = true;
                hero_frames += 1;
                if hero_frames == 1 {
                    hero_from = nuvio_now_ms();
                }
            } else if hero_frames > 0 {
                if hero_logs < 20 {
                    hero_logs += 1;
                    log_bytes(fd, format!("[nuvio-rs] page moved: {} pictures in {} ms", hero_frames, nuvio_now_ms() - hero_from).as_bytes());
                }
                hero_frames = 0;
            }
            if dirty {
                images.hero.moving = false;
                let t_ui = nuvio_now_ms();
                drawn_at = t_ui;
                show_app(&mut linear_fb, state, &mut images);
                PERF.ui.add(nuvio_now_ms() - t_ui);
                dirty = false;
            } else if pass_at - drawn_at > STILL_MS {
                drawn_at = pass_at;
                if gpu_ui::shown() {
                    dirty = !gpu_ui::again(&mut || {});
                } else {
                    present(&linear_fb);
                }
            }
            // For the log: when the posters on a person's page were all there.
            if feeds.person_pictures && !dirty && state.screen == Screen::Person && state.person().map_or(false, |p| p.wait & (people::FILMS | people::SERIES) == 0) && images.missing() == 0 {
                feeds.person_pictures = false;
                log_bytes(fd, format!("[nuvio-rs] person pictures after {} ms", nuvio_now_ms() - feeds.person_t0).as_bytes());
            }
            // Drawing takes longer than a pass, so there is nothing left to wait for.
            ps5_io::usleep(if nuvio_now_ms() - pass_at >= 12 { 1_000 } else { 12_000 });
        }
    }
}

// ---------------------------------------------------------------------------
// Boot
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    unsafe {
        mkdir(b"/data/nuvio-rs\0".as_ptr() as *const c_char, 0o777);
        let fd = open(
            b"/data/nuvio-rs/nuvio-rs.log\0".as_ptr() as *const c_char,
            0x209,
            0o666,
        );
        LOG_FD = fd;
        // The log is for finding problems, not a diary: start over when it gets big.
        if lseek(fd, 0, 2) > 4 * 1024 * 1024 {
            let _ = ftruncate(fd, 0);
        }

        let mut state = AppState::new();
        if let Some(saved) = fs::read_file(app::SETTINGS_PATH, 65536) {
            state.apply_settings_json(&saved);
        }
        let mut dcfg = DebridConfig::load();
        state.debrid_connected = dcfg.connected();
        state.debrid_resolve = dcfg.resolve_links;
        let mut store = addons::load_addons(addons::ADDONS_PATH);
        let mut acc = Account::load();
        show_account(&mut state, &acc);
        state.account_profiles = acc.profiles.clone();
        // Built-in sample rows are only for tests; the real ones are on their way.
        state.home_rows.clear();
        state.now = unix_now();
        load_progress(&mut state, &acc);
        let mut feeds = Feeds::default();
        // With an account, its own list decides whether Cinemeta is there.
        if !store.addons.iter().any(|a| a.synced)
            && store.find(addons::DEFAULT_ADDON_URL).is_none()
            && store.install(addons::DEFAULT_ADDON_URL, None).is_some()
        {
            // Its details follow in the background: nothing here may wait for the network.
            let _ = addons::save_addons(&store, addons::ADDONS_PATH);
            log_bytes(fd, b"[nuvio-rs] default Cinemeta addon installed");
        }
        sync_addon_rows(&mut state, &store);

        log_bytes(
            fd,
            format!(
                "[nuvio-rs] v0.15.0 booted (metas={} addons={} theme={})",
                state.metas.len(),
                store.addons.len(),
                state.theme.label()
            )
            .as_bytes(),
        );

        let gfx_rc = nuvio_gfx_init();
        let us_rc = sceUserServiceInitialize(core::ptr::null());
        let mut user_id: i32 = -1;
        let gu_rc = sceUserServiceGetInitialUser(&mut user_id);
        let pad_rc = scePadInit();
        log_bytes(
            fd,
            format!(
                "[nuvio-rs] init: gfx={} user_svc=0x{:x} get_user=0x{:x}(uid={}) pad=0x{:x}",
                gfx_rc, us_rc as u32, gu_rc as u32, user_id, pad_rc as u32
            )
            .as_bytes(),
        );

        // The first picture is up before anything that can take long.
        let pad = open_pad(user_id);
        if gfx_rc == 0 {
            nuvio_gfx_menu_sharp(state.menu_sharp as c_int);
            finish_update(fd);
            wait_for_helpers(fd, pad, &mut state);
        } else {
            start_helpers(fd);
            refresh_health(fd, &mut state);
        }
        if !state.streambuf_ok {
            state.toast = String::from("Nuvio's helper is not running. Start your ELF loader (port 9021), then reopen Nuvio.");
        }
        let workers = bg::start();
        log_bytes(fd, format!("[nuvio-rs] background workers: {}", workers).as_bytes());
        fetch_manifests(&mut feeds, &store, false);
        reload_catalogs(fd, &mut state, &mut feeds, &store);
        start_sync(&mut state, &acc);
        if state.update_due(unix_now()) {
            bg::submit(Slot::Update, 0, 0, false, Box::new(|| {
                let path = net::streambuf_fetch_path("https://api.github.com/repos/mutexfs/nuvio-rs-ps5/releases/latest");
                match net::get(net::STREAMBUF_PORT, &path, &[], 10, 512 * 1024) {
                    Some(r) if r.ok() => Got::Bytes(r.body),
                    _ => Got::Failed,
                }
            }));
        }
        state.filter_search();
        // Same order as the TV: sign-in once, then "Who's watching?", then Home.
        if acc.signed_in() {
            if state.account_profiles.is_empty() || needs_picker(&state, &acc) {
                open_gate(&mut state);
            }
        } else if !state.seen_sign_in {
            state.onboarding = true;
            state.focus_screen(Screen::Account);
            let _ = handle_action(fd, &mut state, &mut store, &mut dcfg, &mut acc, &mut feeds, AppAction::AccountStart);
        }
        log_bytes(fd, format!("[nuvio-rs] start: signed_in={} first_time={} picker={}", acc.signed_in(), state.onboarding, state.profile_gate).as_bytes());

        if gfx_rc == 0 {
            run_interactive_ui(fd, user_id, pad, &mut state, &mut store, &mut dcfg, &mut acc, &mut feeds);
            if fd >= 0 {
                close(fd);
            }
            finish_via_system_exit();
        } else {
            // Headless self-test mode: render every screen and log status.
            let mut images = ImageStore::new();
            let mut fb = vec![0u32; gfx::WIDTH * gfx::HEIGHT];
            let screens = [
                Screen::Home,
                Screen::Discover,
                Screen::Search,
                Screen::Detail,
                Screen::Person,
                Screen::Streams,
                Screen::Addons,
                Screen::UsenetSetup,
                Screen::Settings,
            ];
            for scr in screens {
                state.screen = scr;
                gfx::render_app(&mut fb, &state, &mut images);
            }
            log_bytes(
                fd,
                format!(
                    "[nuvio-rs] headless v0.15.0 rendered {}/{} screens ok (metas={} streams={})",
                    8,
                    8,
                    state.metas.len(),
                    state.streams.len()
                )
                .as_bytes(),
            );
            if fd >= 0 {
                close(fd);
            }
            finish_via_system_exit();
        }
    }
}
