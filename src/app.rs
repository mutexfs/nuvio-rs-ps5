//! Nuvio Android TV navigation state machine for nuvio-rs (#![no_std]).
//! Mirrors the TV app's routes and controller behavior:
//! Root rail: Home, Discover, Search, Library, Add-ons, Settings.
//! Detail (MetaDetails) -> Streams (StreamScreen) -> Player.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::account::{LoginSession, Profile};
use crate::progress::{Entry, Progress};
use crate::addons::MetaPreview;
use crate::catalog;
use crate::debrid::DeviceAuth;
use crate::feed::{self, CatalogRef};
use crate::extras::{Person, TitleRef};
use crate::json::{self, Value};
use crate::models::{Episode, HomeRowData, MediaType, MetaItem};
use crate::share::{Library, LibrarySort, Op, Outbox, SavedItem, What, LIBRARY_TYPES};
use crate::streams::{self, SortOrder, StreamEntry};
use crate::subtitles::{SubtitleSize, SubtitleStyle};
use crate::theme::ThemeId;
use crate::usenet_cfg::{ProbeResult, UsenetConfig, UsenetHealth};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Discover,
    Search,
    Detail,
    /// Someone from the cast (CastDetailScreen).
    Person,
    Streams,
    Addons,
    UsenetSetup,
    Files,
    Library,
    Settings,
    Account,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SidebarItem {
    Home = 0,
    Discover = 1,
    Search = 2,
    Library = 3,
    Settings = 4,
}

impl SidebarItem {
    pub const ALL: [SidebarItem; 5] = [
        SidebarItem::Home,
        SidebarItem::Discover,
        SidebarItem::Search,
        SidebarItem::Library,
        SidebarItem::Settings,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            SidebarItem::Home => "Home",
            SidebarItem::Discover => "Discover",
            SidebarItem::Search => "Search",
            SidebarItem::Library => "Library",
            SidebarItem::Settings => "Settings",
        }
    }

    pub const fn icon(self) -> &'static str {
        match self {
            SidebarItem::Home => "H",
            SidebarItem::Discover => "D",
            SidebarItem::Search => "S",
            SidebarItem::Library => "L",
            SidebarItem::Settings => "G",
        }
    }

    pub const fn screen(self) -> Screen {
        match self {
            SidebarItem::Home => Screen::Home,
            SidebarItem::Discover => Screen::Discover,
            SidebarItem::Search => Screen::Search,
            SidebarItem::Library => Screen::Library,
            SidebarItem::Settings => Screen::Settings,
        }
    }

    pub fn screen_index(screen: Screen) -> usize {
        match screen {
            Screen::Home => 0,
            Screen::Discover => 1,
            Screen::Search => 2,
            Screen::Library => 3,
            // These are opened from Settings.
            Screen::Settings | Screen::Account | Screen::Addons | Screen::UsenetSetup | Screen::Files => 4,
            Screen::Detail | Screen::Person | Screen::Streams => 0,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Left,
    Right,
    Select,         // Cross
    Back,           // Circle
    PrevPage,       // L1
    NextPage,       // R1
    SearchShortcut, // Triangle
    TracksShortcut, // Square
    Shift,          // L2, only on a keyboard
    Submit,         // R2, only on a keyboard
}

/// ContinueWatchingOptionsDialog.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CwOption {
    Details,
    StartOver,
    MarkWatched,
    Remove,
}

impl CwOption {
    pub fn label(self) -> &'static str {
        match self {
            CwOption::Details => "Go to details",
            CwOption::StartOver => "Start from beginning",
            CwOption::MarkWatched => "Mark as watched",
            CwOption::Remove => "Remove",
        }
    }
}

/// Sections of the MetaDetails (detail) screen, matching Nuvio's vertical focus order.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DetailSection {
    Hero,
    Seasons,
    Episodes,
    /// "Cast" and "More Like This" themselves; below them the one that is open.
    Tabs,
    Cast,
    MoreLike,
}

#[derive(Clone, Debug)]
pub struct AddonRow {
    pub name: String,
    pub version: String,
    pub host_label: String,
    pub description: String,
    pub enabled: bool,
    pub catalog_count: u16,
    pub stream_capable: bool,
    pub logo: String,
}

pub const EXIT_TOAST: &str = "Press Circle again to exit";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppAction {
    None,
    ExitApp,
    /// Close, and be opened again by the stream helper.
    Restart,
    LoadDetailMeta,
    LoadPerson,
    LoadStreamsForDetail,
    PlayStream(usize),
    /// A film on a drive, and whether to start at the beginning.
    PlayFile(usize, bool),
    PlayTrailer,
    ProbeUsenet,
    ReloadUsenet,
    ToggleAddon(usize),
    RemoveAddon(usize),
    AddAddonSubmit(String),
    RefreshAddons,
    SearchAddons(String),
    LoadMoreDiscover,
    DebridConnect,
    DebridDisconnect,
    DebridToggle,
    AccountStart,
    AccountSync,
    AccountSignOut,
    AccountPickProfile(usize),
    AccountPin,
    UpdateStart,
}

/// One catalog's answer on the search results screen.
#[derive(Clone, Debug, Default)]
pub struct SearchRow {
    pub title: String,
    pub addon: String,
    pub indices: Vec<usize>,
    pub col: usize,
}

/// How far the update from inside the app is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStage {
    Idle,
    /// Percent of the download; 100 while it is checked.
    Working(u8),
    /// Installed as soon as the app is closed.
    Ready,
    Failed(&'static str),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AccountButton {
    Refresh,
    Sync,
    Profiles,
    SignOut,
    Back,
    Continue,
}

impl AccountButton {
    pub const fn label(self) -> &'static str {
        match self {
            AccountButton::Refresh => "Refresh QR",
            AccountButton::Sync => "Sync now",
            AccountButton::Profiles => "Switch profile",
            AccountButton::SignOut => "Sign Out",
            AccountButton::Back => "Back",
            AccountButton::Continue => "Continue without account",
        }
    }
}

/// SourceStatusFilterChip.kt
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChipStatus {
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Debug)]
pub struct SourceChip {
    pub name: String,
    pub status: ChipStatus,
}

/// What the player sends over HDMI. The order matches `OUT_*` in the engine.
pub const AUDIO_OUTPUTS: [(&str, &str); 5] = [
    ("Stereo", "Works everywhere"),
    ("Dolby Digital 5.1", "Best for most soundbars, also through the TV. Other formats are converted"),
    ("Dolby Digital + DTS", "For soundbars and receivers with DTS. Many TVs block DTS: plug the PS5 into the soundbar"),
    ("Full passthrough", "For Atmos receivers. TrueHD and Dolby are sent untouched, DTS-HD as 7.1 PCM"),
    ("7.1 PCM", "For 7.1 receivers. Everything is unpacked by the PS5, without the Atmos height sound"),
];
pub const AUDIO_DELAY_STEP_MS: usize = 20;
/// Sources tried for one press, the first one included.
pub const SOURCE_TRIES: usize = 5;
/// How bright the TV gets, in nits. 0: the TV fits the picture itself.
pub const HDR_PEAKS: [usize; 11] = [0, 400, 600, 800, 1000, 1200, 1400, 1700, 2000, 2500, 3000];

pub const PIN_LEN: usize = 4;
pub const PIN_KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "0", "DEL"];

pub const MIN_SEARCH_LEN: usize = 2;
pub const MAX_RECENT_SEARCHES: usize = 8;

/// What a settings row changes. Rows are built once in `settings_rows()` and
/// used by both the renderer and the controller handler.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SettingId {
    Restart,
    SwitchProfile,
    Theme,
    Amoled,
    GpuMenus,
    MenuSounds,
    MenuSharp,
    UpdateNotice,
    SubSize,
    SubFont,
    SubColor,
    SubBox,
    SubShadow,
    /// The rest of how subtitles look.
    Look(crate::panel::Control),
    SubReset,
    Sort,
    AutoplayNext,
    SkipIntro,
    NextSource,
    StartLast,
    CwStartLast,
    Previews,
    Update,
    StatsLine,
    Share,
    PreferDv,
    Hdr,
    HdrPeak,
    SourceRange,
    SourceText,
    MenuSize,
    PlayerSize,
    SubLang,
    AutoSync,
    SyncTolerance,
    AudioLang,
    AudioOutput,
    AudioDelay,
    Connections,
    BufferSize,
    StartBuffer,
    ResetNetwork,
    TorBox,
    ResolveLinks,
    OpenUsenet,
    OpenFiles,
    OpenAddons,
    Account,
    SyncNow,
    Info,
    /// The heading of a part that opens and closes.
    Section(Section),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// Cross steps to the next choice.
    Choice,
    Toggle(bool),
    /// Left / Right move through an ordered range.
    Slider,
    Action,
    Info,
    /// A section heading; true while it is open. Its value says what is inside.
    Header(bool),
}

#[derive(Clone, Debug)]
pub struct SettingRow {
    pub id: SettingId,
    pub kind: SettingKind,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub value: String,
}

/// Preferred track languages: label + the codes files use.
pub const LANGUAGES: &[(&str, &[&str])] = &[
    ("English", &["eng", "en"]),
    ("Spanish", &["spa", "es"]),
    ("French", &["fre", "fra", "fr"]),
    ("German", &["ger", "deu", "de"]),
    ("Italian", &["ita", "it"]),
    ("Portuguese", &["por", "pt"]),
    ("Arabic", &["ara", "ar"]),
    ("Hindi", &["hin", "hi"]),
    ("Urdu", &["urd", "ur"]),
    ("Japanese", &["jpn", "ja"]),
    ("Korean", &["kor", "ko"]),
];

/// Names only, for tracks in languages that cannot be preferred in Settings.
const MORE_LANGUAGES: &[(&str, &[&str])] = &[
    ("Dutch", &["dut", "nld", "nl"]),
    ("Swedish", &["swe", "sv"]),
    ("Norwegian", &["nor", "nob", "nno", "no", "nb"]),
    ("Danish", &["dan", "da"]),
    ("Finnish", &["fin", "fi"]),
    ("Icelandic", &["ice", "isl", "is"]),
    ("Polish", &["pol", "pl"]),
    ("Czech", &["cze", "ces", "cs"]),
    ("Slovak", &["slo", "slk", "sk"]),
    ("Slovenian", &["slv", "sl"]),
    ("Croatian", &["hrv", "hr"]),
    ("Serbian", &["srp", "sr"]),
    ("Hungarian", &["hun", "hu"]),
    ("Romanian", &["rum", "ron", "ro"]),
    ("Bulgarian", &["bul", "bg"]),
    ("Greek", &["gre", "ell", "el"]),
    ("Turkish", &["tur", "tr"]),
    ("Russian", &["rus", "ru"]),
    ("Ukrainian", &["ukr", "uk"]),
    ("Estonian", &["est", "et"]),
    ("Latvian", &["lav", "lv"]),
    ("Lithuanian", &["lit", "lt"]),
    ("Hebrew", &["heb", "he"]),
    ("Persian", &["per", "fas", "fa"]),
    ("Chinese", &["chi", "zho", "zh"]),
    ("Thai", &["tha", "th"]),
    ("Vietnamese", &["vie", "vi"]),
    ("Indonesian", &["ind", "id"]),
    ("Malay", &["may", "msa", "ms"]),
    ("Tamil", &["tam", "ta"]),
    ("Telugu", &["tel", "te"]),
    ("Bengali", &["ben", "bn"]),
    ("Punjabi", &["pan", "pa"]),
    ("Portuguese (Brazil)", &["pob", "pb"]),
    ("Chinese", &["zhe", "zht"]),
    ("Catalan", &["cat", "ca"]),
    ("Bosnian", &["bos", "bs"]),
    ("Macedonian", &["mac", "mkd", "mk"]),
    ("Albanian", &["alb", "sqi", "sq"]),
    ("Malayalam", &["mal", "ml"]),
    ("Sinhala", &["sin", "si"]),
    ("Belarusian", &["bel", "be"]),
    ("Basque", &["baq", "eus", "eu"]),
    ("Filipino", &["fil", "tgl", "tl"]),
];

/// "eng" to "English". Empty when the file does not say.
pub fn language_name(code: &str) -> String {
    let base = code.split('-').next().unwrap_or(code);
    if base.is_empty() || base.eq_ignore_ascii_case("und") {
        return String::new();
    }
    LANGUAGES
        .iter()
        .chain(MORE_LANGUAGES)
        .find(|(_, codes)| codes.iter().any(|c| c.eq_ignore_ascii_case(base)))
        .map_or_else(|| base.to_ascii_uppercase(), |(name, _)| String::from(*name))
}

/// "truehd", 8 to "Dolby TrueHD 7.1".
pub fn audio_format_name(codec: &str, channels: i32) -> String {
    let name = match codec {
        "ac3" => "Dolby Digital",
        "eac3" => "Dolby Digital Plus",
        "truehd" => "Dolby TrueHD",
        "dts" => "DTS",
        "aac" | "aac_latm" => "AAC",
        "flac" => "FLAC",
        "opus" => "Opus",
        "mp3" => "MP3",
        c if c.starts_with("pcm") => "PCM",
        c => c,
    };
    match channels {
        1 => format!("{} Mono", name),
        2 => format!("{} Stereo", name),
        6 => format!("{} 5.1", name),
        7 => format!("{} 6.1", name),
        8 => format!("{} 7.1", name),
        n if n > 0 => format!("{} {} channels", name, n),
        _ => String::from(name),
    }
}

/// `idx` 0 means "no preference"; 1.. index into LANGUAGES.
pub fn language_matches(idx: usize, code: &str) -> bool {
    idx > 0
        && LANGUAGES.get(idx - 1).map_or(false, |(_, codes)| {
            let base = code.split('-').next().unwrap_or(code);
            codes.iter().any(|c| c.eq_ignore_ascii_case(base))
        })
}

pub const DEFAULT_CONNS: u8 = 4;
pub const MAX_CONNS: u8 = 8;
pub const BUFFER_SIZES_MB: [u16; 3] = [32, 64, 128];
pub const START_BUFFER_SEC: [u8; 7] = [0, 2, 5, 10, 15, 20, 30];
pub const SETTINGS_PATH: &str = "/data/nuvio-rs/settings.json";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShiftState {
    Off,
    /// Next letter only.
    Once,
    Lock,
}

/// On-screen keyboards: QWERTY rows of KB_COLS keys. Focus starts on Q.
pub const KB_COLS: usize = 10;
pub const KB_START: usize = 10;

pub const SEARCH_KB: &[&str] = &[
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "0",
    "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P",
    "A", "S", "D", "F", "G", "H", "J", "K", "L", "'",
    "Z", "X", "C", "V", "B", "N", "M", "-", "&", ":",
    ".", ",", "!", "?", "_", "@", "#", "/", "+", "*",
    "CLR", "CLR", "SPC", "SPC", "SPC", "SPC", "DEL", "DEL", "GO", "GO",
];

pub const URL_KB: &[&str] = &[
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "0",
    "q", "w", "e", "r", "t", "y", "u", "i", "o", "p",
    "a", "s", "d", "f", "g", "h", "j", "k", "l", "!",
    "z", "x", "c", "v", "b", "n", "m", ".", "-", "_",
    ":", "/", "?", "=", "&", "%", "+", "@", "~", "#",
    "SHIFT", "SHIFT", "CLR", "CLR", "DEL", "DEL", "DEL", "GO", "GO", "GO",
];

/// First and last place of a key. A wide key is in the list once per column.
pub fn kb_span(keys: &[&str], idx: usize) -> (usize, usize) {
    let row = idx / KB_COLS * KB_COLS;
    let (mut a, mut b) = (idx, idx);
    while a > row && keys[a - 1] == keys[idx] {
        a -= 1;
    }
    while b + 1 < (row + KB_COLS).min(keys.len()) && keys[b + 1] == keys[idx] {
        b += 1;
    }
    (a, b)
}

/// One row down, clamped to the last key when the last row is shorter.
fn kb_down(idx: usize, len: usize) -> usize {
    if idx / KB_COLS < (len - 1) / KB_COLS {
        (idx + KB_COLS).min(len - 1)
    } else {
        idx
    }
}

pub const SUBTITLE_COLORS: [u32; 7] = [
    0xFFFF_FFFF, // white (Netflix default)
    0xFFFF_EB3B, // yellow
    0xFF64_FFDA, // cyan
    0xFF69_F0AE, // green
    0xFFFF_B74D, // amber
    0xFFD9_D9D9, // grey and red, as on Nuvio TV
    0xFFFF_5C5C,
];

pub const SUBTITLE_COLOR_LABELS: [&str; 7] = ["WHITE", "YELLOW", "CYAN", "GREEN", "AMBER", "GREY", "RED"];

/// The tabs of Settings: Android TV's categories, names and order. It also has Tracking;
/// nothing here would go in it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SettingsCategory {
    Account,
    Profiles,
    Appearance,
    Layout,
    ContentDiscovery,
    Playback,
    Integrations,
    Advanced,
    About,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 9] = [Self::Account, Self::Profiles, Self::Appearance, Self::Layout, Self::ContentDiscovery, Self::Playback, Self::Integrations, Self::Advanced, Self::About];

    pub fn label(self) -> &'static str {
        match self {
            Self::Account => "Account",
            Self::Profiles => "Profiles",
            Self::Appearance => "Appearance",
            Self::Layout => "Layout",
            Self::ContentDiscovery => "Content & Discovery",
            Self::Playback => "Playback",
            Self::Integrations => "Integrations",
            Self::Advanced => "Advanced",
            Self::About => "About",
        }
    }
}

/// The parts of Playback, as on Android TV (its "Player" has nothing here).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Section {
    StreamSelection,
    UpNext,
    SkipSegments,
    PlayerInterface,
    Audio,
    Subtitles,
    Video,
    BufferNetwork,
}

impl Section {
    pub const ALL: [Section; 8] = [Self::StreamSelection, Self::UpNext, Self::SkipSegments, Self::PlayerInterface, Self::Audio, Self::Subtitles, Self::Video, Self::BufferNetwork];

    pub fn title(self) -> &'static str {
        match self {
            Self::StreamSelection => "Stream Selection",
            Self::UpNext => "Up Next",
            Self::SkipSegments => "Skip Segments",
            Self::PlayerInterface => "Player Interface",
            Self::Audio => "Audio",
            Self::Subtitles => "Subtitles",
            Self::Video => "Video",
            Self::BufferNetwork => "Buffer & Network",
        }
    }
}

pub const VERSION: &str = "0.15.0";

/// Shown once on Home after an update: the version these points are about, and at most four of them.
pub const WHATS_NEW: (&str, &[&str]) = (
    "0.15.0",
    &[
        "Scrubbing previews: Left or Right shows the scenes before you jump",
        "Slimmer player controls, with an Info screen and playback stats",
        "Press Cross on someone in the cast to see what else they are in",
        "Smoother playback, and a short network outage no longer ends a film",
    ],
);
pub const SYNC_NOTICE: &str = "Changes now sync to your Nuvio account. Turn it off in Settings.";
/// How often GitHub is asked for the newest version, in seconds.
pub const UPDATE_EVERY: i64 = 24 * 3600;

/// The episode after the one that plays.
pub struct NextUp {
    /// "S1 E2 • Title"
    pub label: String,
    /// Key of its picture, empty without one.
    pub picture: String,
}

/// Unix seconds as the time on the wall.
pub fn clock(utc: i64, zone_min: i64, day24: bool) -> String {
    let m = (utc.div_euclid(60) + zone_min).rem_euclid(1440);
    let (h, m) = (m / 60, m % 60);
    if day24 {
        format!("{:02}:{:02}", h, m)
    } else {
        format!("{}:{:02} {}", (h + 11) % 12 + 1, m, if h < 12 { "AM" } else { "PM" })
    }
}

/// When the controls of the player are on screen.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerBar {
    until: i64,
    hidden: bool,
}

impl PlayerBar {
    /// Any button brings them back.
    pub fn show(&mut self, until: i64) {
        self.until = self.until.max(until);
        self.hidden = false;
    }

    /// Circle: away at once, also while paused.
    pub fn hide(&mut self) {
        self.until = 0;
        self.hidden = true;
    }

    /// After a wait they stay a little longer, unless they were sent away.
    pub fn linger(&mut self, until: i64) {
        if !self.hidden {
            self.until = self.until.max(until);
        }
    }

    pub fn on(&self, now: i64, paused: bool) -> bool {
        now < self.until || paused && !self.hidden
    }
}

/// "v0.14.6" or "0.14.6" as numbers. Anything else is not a version.
pub fn version_of(text: &str) -> Option<[u32; 3]> {
    let mut out = [0u32; 3];
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    for n in out.iter_mut() {
        *n = parts.next().filter(|p| !p.is_empty() && p.len() < 6 && p.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Size of the menus, and of the player's controls, in percent.
pub const MENU_SIZES: [(&str, usize); 3] = [("Normal", 100), ("Large", 110), ("Extra large", 120)];
/// Scrubbing previews: what is loaded for them, and what it costs.
pub const PREVIEWS: [(&str, &str); 3] = [
    ("Off", "Left and Right move the plain bar. Nothing extra is loaded"),
    ("When skipping", "Pictures of the scenes load while you skip. Choose Off if a slow connection has trouble with it"),
    ("Load ahead", "Ready sooner. Also loads while a film plays: 100 MB to 1 GB more per film"),
];

pub const PLAYER_SIZES: [(&str, usize); 3] = [("Normal", 100), ("Large", 125), ("Extra large", 150)];

/// Which sources the list shows.
pub const SOURCE_RANGES: [&str; 3] = ["All", "HDR only", "SDR only"];

/// The short version of release notes: up to four points under "What's new", and of each only
/// the bold start or the first sentence. The rest is for GitHub.
pub fn release_news(notes: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut on = false;
    for l in notes.lines().map(str::trim) {
        let point = l.strip_prefix("- ").or_else(|| l.strip_prefix("* "));
        match point {
            None if l.is_empty() => {}
            None if on => break,
            None => on = l.to_ascii_lowercase().contains("what's new") || l.to_ascii_lowercase().contains("what\u{2019}s new"),
            Some(t) if on && out.len() < 4 => {
                let bold = t.strip_prefix("**").and_then(|r| r.split("**").next());
                let short = bold.unwrap_or_else(|| t.find(". ").map_or(t, |i| &t[..i]));
                // [text](link) to text, and no other signs of Markdown.
                let mut plain = String::new();
                let mut rest = short;
                while let Some(i) = rest.find("](") {
                    plain.push_str(&rest[..i]);
                    rest = rest[i..].find(')').map_or("", |e| &rest[i + e + 1..]);
                }
                plain.push_str(rest);
                let plain: String = plain.chars().filter(|c| !matches!(c, '*' | '`' | '[' | ']') && !c.is_control()).take(120).collect();
                let plain = plain.trim().trim_end_matches('.');
                if !plain.is_empty() {
                    out.push(String::from(plain));
                }
            }
            Some(_) => {}
        }
    }
    out
}

/// How loud the menu sounds are, in percent.
pub const MENU_SOUNDS: [(&str, i32); 3] = [("Off", 0), ("Soft", 50), ("Normal", 100)];

pub struct AppState {
    pub screen: Screen,
    pub previous_screen: Screen,
    pub sidebar_focused: bool,
    pub sidebar_collapsed: bool,
    pub sidebar_idx: usize,

    pub theme: ThemeId,
    pub oled_true_black: bool,
    /// Menus drawn by the GPU at the resolution of the screen.
    pub gpu_menus: bool,
    /// Index in `MENU_SOUNDS`.
    pub menu_sounds: usize,
    /// Menus are enlarged to 4K with sharp edges.
    pub menu_sharp: bool,
    /// The update notice: on or off, the newest version seen, the one that was hidden, last look.
    pub update_on: bool,
    pub update_latest: String,
    /// What it brings, in a few words each.
    pub update_news: Vec<String>,
    /// Index in `MENU_SIZES` and `PLAYER_SIZES`.
    pub menu_size: usize,
    pub player_size: usize,
    pub update_hidden: String,
    pub update_checked: i64,
    /// The banner: how far it is open (0..=1000), its focused button (1 get, 2 close), the box with the code.
    pub update_open: i64,
    pub update_tick_at: i64,
    pub update_focus: usize,
    pub update_info: bool,
    /// The box with `WHATS_NEW`, the first time a new version is opened.
    pub whats_new: bool,
    pub update_stage: UpdateStage,
    update_action: AppAction,
    /// When the helper was asked last.
    pub update_asked: i64,

    // Catalog data (seed + addon metas)
    pub metas: Vec<MetaItem>,
    pub home_rows: Vec<HomeRowData>,
    pub home_row: usize,
    pub home_col: usize,
    /// Where the other rows were left, by their key. A row that is not here starts at its first title.
    home_places: Vec<(String, usize)>,
    pub hero_idx: usize,

    /// Usable catalogs of the enabled add-ons, and the Home row each one filled.
    pub catalogs: Vec<CatalogRef>,
    pub home_slots: Vec<Option<HomeRowData>>,

    // Discover (Nuvio DiscoverSection: type / catalog / genre filters + adaptive grid)
    pub discover_type_filter: usize, // index into discover_types()
    pub discover_genre_idx: usize,   // index into discover_genres()
    pub discover_filter_focus: bool,
    pub discover_filter_idx: usize, // 0 type, 1 catalog, 2 genre
    pub discover_catalog_idx: usize,
    pub discover_idx: usize,
    pub discover_skip: u32,
    pub discover_has_more: bool,
    pub discover_items: Vec<usize>,
    pub discover_loading: bool,
    /// The selection changed; the main loop asks for its first page.
    pub discover_dirty: bool,
    /// Films on a connected drive.
    pub files: crate::files::Files,
    /// The dropdown under the focused filter is open.
    pub discover_open: bool,
    pub discover_option: usize,

    // Search results screen (one row per add-on catalog)
    pub search_full: bool,
    pub search_rows: Vec<SearchRow>,
    pub search_row: usize,
    /// Until the user moves, focus stays on the first card of the first row.
    pub search_moved: bool,
    pub search_pending: usize,
    pub search_submitted: String,
    pub recent_searches: Vec<String>,
    /// Focus inside the recent list: 0 is "Clear history", then the entries.
    pub recent_focus: Option<usize>,

    // Search
    pub search_query: String,
    pub search_kb_idx: usize,
    pub search_results: Vec<usize>,

    // Detail / Streams
    pub detail_meta_idx: usize,
    pub detail_season: u16,
    pub detail_episode_idx: usize,
    pub detail_action_idx: usize,
    pub detail_section: DetailSection,
    pub detail_cast_idx: usize,
    /// 0 = Cast, 1 = More Like This.
    pub detail_tab: usize,
    pub detail_more_idx: usize,
    pub detail_scroll: usize,
    /// The QR code of the trailer is open.
    pub trailer_open: bool,
    /// Cast with photos, and the title they belong to.
    pub cast: Vec<Person>,
    pub cast_id: String,
    /// Pages of people that are open, the one on screen last.
    pub people: Vec<crate::people::PersonPage>,

    // Library, and what is sent to the account when sharing is on
    pub library: Library,
    pub library_type: usize,
    pub library_sort: usize,
    pub library_idx: usize,
    /// The box above the grid that has the focus.
    pub library_filter: Option<usize>,
    pub outbox: Outbox,
    pub share: bool,
    /// Say once that changes go to the account now.
    pub share_notice: bool,
    /// The library or the outbox has to be saved.
    pub share_dirty: bool,
    pub streams: Vec<StreamEntry>,
    pub stream_idx: usize,
    pub sort_order: SortOrder,
    /// The list of orders over the sources is open, with the focus on this one.
    pub sort_menu: Option<usize>,
    pub stream_filter_idx: usize,
    /// One tab per add-on, there from the start of the search.
    pub source_chips: Vec<SourceChip>,
    /// Matches `streams`: the same release is already listed higher up in "All".
    pub stream_dup: Vec<bool>,
    /// Link of the source that is on top because it was used last.
    pub stream_pinned: String,

    // Add-ons
    pub addons: Vec<AddonRow>,
    /// 0 is the box to install one, then come the add-ons.
    pub addons_focus: usize,
    pub addon_input_mode: bool,
    pub addon_url_input: String,
    pub addon_kb_idx: usize,
    pub addon_shift: ShiftState,

    // Built-in Usenet
    pub usenet_cfg: UsenetConfig,
    pub usenet_focus: usize,
    pub usenet_health: UsenetHealth,
    pub usenet_probe: Option<ProbeResult>,

    // Settings (Horizon top-tab settings from nuvio-src)
    pub settings_category: SettingsCategory,
    pub settings_focus: usize,
    /// The sections that are open, one bit each. Not saved.
    pub settings_open: u16,
    pub sub_look: crate::panel::Look,
    pub sub_style: SubtitleStyle,
    /// File name of the font for subtitles, empty for the built-in one, and which ones there are.
    pub sub_font: String,
    pub fonts: Vec<String>,
    /// Look for font files; load the chosen one.
    pub fonts_dirty: bool,
    pub font_load: bool,
    pub settings_autoplay: bool,
    pub settings_skip: bool,
    /// Number in PREVIEWS.
    pub previews: usize,
    /// The line with measurements over a video.
    pub stats_line: bool,
    /// Subtitles from outside the video get the timing of the ones inside.
    pub auto_sync: bool,
    /// Number in autosync::TOLERANCES.
    pub sync_tolerance: usize,
    /// A source that does not start: go on with the next one.
    pub settings_next_source: bool,
    /// Play on a title page uses the last source instead of waiting for a choice.
    pub settings_start_last: bool,
    /// Continue Watching cards can reuse a source independently of the title page.
    pub settings_cw_start_last: bool,
    /// That source is being waited for; any button on the list ends it.
    pub auto_source: bool,
    /// Opened from a Continue Watching card: straight to the sources, without the page.
    pub from_card: bool,
    pub settings_prefer_dv: bool,
    pub settings_hdr: bool,
    /// The console was told at the start that this app has HDR. A change waits for the next start.
    pub hdr_started: bool,
    /// Index in `HDR_PEAKS`.
    pub hdr_peak: usize,
    /// Index in `SOURCE_RANGES`.
    pub source_range: usize,
    /// Sources in the add-on's own words.
    pub source_text: bool,
    pub settings_sub_lang: usize,
    pub settings_audio_lang: usize,
    /// Index in `AUDIO_OUTPUTS`.
    pub audio_output: usize,
    /// How much later the receiver plays, in steps of `AUDIO_DELAY_STEP_MS`.
    pub audio_delay: usize,
    pub net_conns: u8,
    pub buffer_idx: usize,
    pub start_buffer_idx: usize,
    /// Set when a saved setting changed; the main loop writes the file.
    pub settings_dirty: bool,

    // TorBox (token itself lives in DebridConfig, never here)
    pub debrid_connected: bool,
    pub debrid_resolve: bool,
    pub debrid_dialog: bool,
    /// Options of a Continue Watching card: the title and the focused button.
    pub cw_menu: Option<(String, usize)>,
    pub choices: crate::choices::Choices,
    /// The next video starts at 0:00 whatever was saved.
    pub start_over: bool,
    /// Continue Watching was changed by hand and has to be saved.
    pub progress_dirty: bool,
    pub debrid_auth: Option<DeviceAuth>,
    pub debrid_message: String,

    // Nuvio account (tokens live in account::Account, never here)
    pub account_signed_in: bool,
    pub account_email: String,
    pub account_profile: u32,
    pub account_profile_name: String,
    pub account_profiles: Vec<Profile>,
    pub account_login: Option<LoginSession>,
    pub account_message: String,
    pub account_error: bool,
    pub account_busy: bool,
    pub account_focus: usize,
    pub account_picking: bool,
    pub account_confirm: bool,
    pub account_addons: usize,
    /// First launch: sign in, or go on without an account (MainActivity's Setup step).
    pub onboarding: bool,
    pub seen_sign_in: bool,
    /// "Who's watching?" at launch: there is nothing to go back to.
    pub profile_gate: bool,
    /// Picked while a sync was running; applied when it ends.
    pub profile_pending: Option<u32>,
    pub pin_open: bool,
    pub pin: String,
    pub pin_key: usize,
    pub pin_note: String,

    /// Resume points of the current profile.
    pub progress: Progress,
    /// Home catalogs are still on their way.
    pub home_loading: bool,
    /// Milliseconds, drives the loading animations.
    pub anim: u32,
    /// Unix seconds, updated by the main loop for the code countdown.
    pub now: i64,

    /// Short message shown above the prompts; the main loop times it out.
    pub toast: String,
    pub streambuf_ok: bool,
    pub status_line: String,
    pub loading: bool,
}

fn look_control(id: SettingId) -> Option<crate::panel::Control> {
    use crate::panel::Control;
    match id {
        SettingId::SubSize => Some(Control::Size),
        SettingId::SubColor => Some(Control::Color),
        SettingId::SubBox => Some(Control::Background),
        SettingId::SubShadow => Some(Control::Shadow),
        SettingId::Look(c) => Some(c),
        _ => None,
    }
}

impl AppState {
    pub fn new() -> Self {
        let metas = catalog::seed_metas();
        let rows = catalog::seed_home_rows(&metas);
        let mut results = Vec::new();
        filter_search_local(&metas, "", &mut results);
        Self {
            screen: Screen::Home,
            previous_screen: Screen::Home,
            sidebar_focused: false,
            sidebar_collapsed: false,
            sidebar_idx: 0,
            theme: ThemeId::White,
            oled_true_black: false,
            gpu_menus: false,
            menu_sounds: 1,
            menu_sharp: true,
            update_on: true,
            update_latest: String::new(),
            update_news: Vec::new(),
            menu_size: 0,
            player_size: 0,
            update_hidden: String::new(),
            update_checked: 0,
            update_open: 0,
            update_tick_at: 0,
            update_focus: 0,
            update_info: false,
            whats_new: false,
            update_stage: UpdateStage::Idle,
            update_action: AppAction::None,
            update_asked: 0,
            metas,
            home_rows: rows,
            home_row: 0,
            home_col: 0,
            home_places: Vec::new(),
            hero_idx: 0,
            discover_type_filter: 0,
            discover_genre_idx: 0,
            discover_filter_focus: false,
            discover_filter_idx: 0,
            discover_catalog_idx: 0,
            discover_idx: 0,
            discover_skip: 0,
            discover_has_more: false,
            catalogs: Vec::new(),
            home_slots: Vec::new(),
            discover_items: Vec::new(),
            discover_loading: false,
            discover_dirty: false,
            files: Default::default(),
            discover_open: false,
            discover_option: 0,
            search_full: false,
            search_rows: Vec::new(),
            search_row: 0,
            search_moved: false,
            search_pending: 0,
            search_submitted: String::new(),
            recent_searches: Vec::new(),
            recent_focus: None,
            search_query: String::new(),
            search_kb_idx: KB_START,
            search_results: results,
            detail_meta_idx: 0,
            detail_season: 1,
            detail_episode_idx: 0,
            detail_action_idx: 0,
            detail_section: DetailSection::Hero,
            detail_cast_idx: 0,
            detail_tab: 0,
            detail_more_idx: 0,
            detail_scroll: 0,
            trailer_open: false,
            cast: Vec::new(),
            cast_id: String::new(),
            people: Vec::new(),
            library: Library::default(),
            library_type: 0,
            library_sort: 0,
            library_idx: 0,
            library_filter: None,
            outbox: Outbox::default(),
            share: true,
            share_notice: false,
            share_dirty: false,
            streams: Vec::new(),
            stream_idx: 0,
            sort_order: SortOrder::SizeDesc,
            sort_menu: None,
            stream_filter_idx: 0,
            source_chips: Vec::new(),
            stream_dup: Vec::new(),
            stream_pinned: String::new(),
            addons: Vec::new(),
            addons_focus: 0,
            addon_input_mode: false,
            addon_url_input: String::new(),
            addon_kb_idx: KB_START,
            addon_shift: ShiftState::Off,
            usenet_cfg: UsenetConfig::default(),
            usenet_focus: 0,
            usenet_health: UsenetHealth::default(),
            usenet_probe: None,
            settings_category: SettingsCategory::Account,
            settings_focus: 0,
            settings_open: 1 << Section::StreamSelection as u16,
            sub_look: crate::panel::Look::NORMAL,
            sub_style: SubtitleStyle::netflix_default(),
            sub_font: String::new(),
            fonts: Vec::new(),
            fonts_dirty: false,
            font_load: false,
            settings_autoplay: false,
            settings_skip: true,
            previews: 1,
            stats_line: false,
            auto_sync: true,
            sync_tolerance: crate::autosync::TOLERANCE_NORMAL,
            settings_next_source: true,
            settings_start_last: false,
            settings_cw_start_last: true,
            auto_source: false,
            from_card: false,
            settings_prefer_dv: false,
            settings_hdr: true,
            hdr_started: true,
            hdr_peak: 0,
            source_range: 0,
            source_text: false,
            settings_sub_lang: 0,
            settings_audio_lang: 1,
            audio_output: 0,
            audio_delay: 0,
            net_conns: DEFAULT_CONNS,
            buffer_idx: 0,
            start_buffer_idx: 0,
            settings_dirty: false,
            debrid_connected: false,
            debrid_resolve: true,
            debrid_dialog: false,
            cw_menu: None,
            choices: Default::default(),
            start_over: false,
            progress_dirty: false,
            debrid_auth: None,
            debrid_message: String::new(),
            account_signed_in: false,
            account_email: String::new(),
            account_profile: 0,
            account_profile_name: String::new(),
            account_profiles: Vec::new(),
            account_login: None,
            account_message: String::new(),
            account_error: false,
            account_busy: false,
            account_focus: 0,
            account_picking: false,
            account_confirm: false,
            account_addons: 0,
            onboarding: false,
            seen_sign_in: false,
            profile_gate: false,
            profile_pending: None,
            pin_open: false,
            pin: String::new(),
            pin_key: 0,
            pin_note: String::new(),
            progress: Progress::default(),
            home_loading: false,
            anim: 0,
            now: 0,
            toast: String::new(),
            streambuf_ok: false,
            status_line: String::new(),
            loading: false,
        }
    }

    pub fn current_home_meta_idx(&self) -> usize {
        if self.home_rows.is_empty() || self.metas.is_empty() {
            return 0;
        }
        let row = &self.home_rows[self.home_row.min(self.home_rows.len() - 1)];
        if row.indices.is_empty() {
            return 0;
        }
        row.indices[self.home_col.min(row.indices.len() - 1)].min(self.metas.len() - 1)
    }

    pub fn home_row_len(&self, row: usize) -> usize {
        self.home_rows
            .get(row)
            .map(|r| r.indices.len())
            .unwrap_or(0)
    }

    pub fn current_detail_meta(&self) -> Option<&MetaItem> {
        self.metas.get(self.detail_meta_idx)
    }

    pub fn current_episode(&self) -> Option<&Episode> {
        let item = self.current_detail_meta()?;
        if item.media_type != MediaType::Series {
            return None;
        }
        let eps = item.episodes_in_season(self.detail_season);
        if eps.is_empty() {
            return None;
        }
        let idx = eps[self.detail_episode_idx.min(eps.len() - 1)];
        item.episodes.get(idx)
    }

    /// Similar titles (More Like This) sharing at least one genre, excluding current.
    pub fn similar_indices(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let cur = match self.metas.get(self.detail_meta_idx) {
            Some(m) => m,
            None => return out,
        };
        for (i, m) in self.metas.iter().enumerate() {
            if i == self.detail_meta_idx || m.id == cur.id {
                continue;
            }
            if m.genres.iter().any(|g| cur.genres.iter().any(|c| c.eq_ignore_ascii_case(g))) {
                out.push(i);
            }
        }
        // The closest first: the same kind, then the most genres in common.
        out.sort_by_key(|&i| {
            let m = &self.metas[i];
            let same = m.genres.iter().filter(|g| cur.genres.iter().any(|c| c.eq_ignore_ascii_case(g))).count();
            (m.media_type != cur.media_type, core::cmp::Reverse(same))
        });
        out.truncate(20);
        out
    }

    /// Which of Cast (0) and More Like This (1) have something to show.
    pub fn detail_tabs(&self) -> Vec<usize> {
        let mut out = Vec::new();
        if !self.cast_list().is_empty() {
            out.push(0);
        }
        if !self.similar_indices().is_empty() {
            out.push(1);
        }
        out
    }

    pub fn current_tab(&self) -> usize {
        match self.detail_section {
            DetailSection::Cast => 0,
            DetailSection::MoreLike => 1,
            _ if self.detail_tab == 0 && self.cast_list().is_empty() => 1,
            _ => self.detail_tab,
        }
    }

    pub fn detail_action_count(&self) -> usize {
        match self.current_detail_meta() {
            Some(m) if !m.trailer.is_empty() => 3,
            _ => 2,
        }
    }

    pub fn select_detail(&mut self, idx: usize) -> AppAction {
        if self.metas.is_empty() {
            return AppAction::None;
        }
        let idx = idx.min(self.metas.len() - 1);
        self.start_over = false;
        self.from_card = false;
        self.trailer_open = false;
        self.detail_meta_idx = idx;
        if !matches!(self.screen, Screen::Detail | Screen::Streams | Screen::Person) {
            self.people.clear();
        }
        self.previous_screen = match self.screen {
            Screen::Detail | Screen::Streams => self.previous_screen,
            s => s,
        };
        self.screen = Screen::Detail;
        self.sidebar_focused = false;
        self.streams.clear();
        self.stream_idx = 0;
        self.stream_filter_idx = 0;
        self.detail_action_idx = 0;
        self.detail_section = DetailSection::Hero;
        self.detail_cast_idx = 0;
        self.detail_tab = 0;
        self.detail_more_idx = 0;
        self.detail_scroll = 0;
        self.loading = false;
        let is_series = self.metas[idx].media_type == MediaType::Series;
        if is_series {
            let seasons = self.metas[idx].seasons();
            self.detail_season = seasons.first().copied().unwrap_or(1);
            self.detail_episode_idx = 0;
            self.go_to_resume_episode();
        } else {
            self.detail_season = 1;
            self.detail_episode_idx = 0;
        }
        self.status_line = String::new();
        AppAction::LoadDetailMeta
    }

    /// Starts the Nuvio StreamScreen route (separate from MetaDetails) and loads sources.
    pub fn start_streams(&mut self) -> AppAction {
        if self.metas.is_empty() {
            return AppAction::None;
        }
        self.screen = Screen::Streams;
        self.sidebar_focused = false;
        self.streams.clear();
        self.stream_pinned.clear();
        self.auto_source = false;
        self.stream_idx = 0;
        self.stream_filter_idx = 0;
        self.loading = true;
        self.status_line = format!(
            "Finding sources for {}...",
            self.metas.get(self.detail_meta_idx).map(|m| m.name.as_str()).unwrap_or("title")
        );
        AppAction::LoadStreamsForDetail
    }

    /// From a Continue Watching card, show the list unless we can reuse the last source.
    fn go_on(&mut self, idx: usize, start_over: bool) -> AppAction {
        self.select_detail(idx);
        self.from_card = true;
        self.start_over = start_over;
        let action = self.start_streams();
        self.auto_source = self.settings_cw_start_last && self.has_last_source();
        action
    }

    /// The sources cannot be asked for before the add-on has told more about the title.
    pub fn needs_detail(&self) -> bool {
        self.current_detail_meta().map_or(false, |m| match m.media_type {
            MediaType::Series => m.episodes.is_empty(),
            _ => self.from_card && m.imdb.is_empty() && !m.id.starts_with("tt"),
        })
    }

    fn has_last_source(&self) -> bool {
        self.current_detail_meta().map_or(false, |m| self.choices.find(&m.id).is_some())
    }

    /// Shows a complete list at once (previews and tests).
    #[allow(dead_code)]
    pub fn set_streams(&mut self, list: Vec<StreamEntry>) {
        self.streams = list;
        self.source_chips.clear();
        self.sort_sources();
        self.stream_idx = 0;
        self.stream_filter_idx = 0;
        self.loading = false;
    }

    fn sort_sources(&mut self) {
        streams::sort_streams(&mut self.streams, self.sort_order);
        self.apply_dv_preference();
        // What cannot play yet goes last, then copies of whole discs, in the same order.
        self.streams.sort_by_cached_key(|s| if s.is_disc() { 2u8 } else { (s.ready < 0) as u8 });
        // The source used last for this title comes first, or for the next episode its kind of release.
        // Only one of them: the rest stays in the order that was asked for.
        self.stream_pinned.clear();
        if let Some(last) = self.current_detail_meta().and_then(|m| self.choices.find(&m.id)).cloned() {
            let series = self.current_detail_meta().map_or(false, |m| m.media_type == MediaType::Series);
            let can = |s: &StreamEntry| s.ready >= 0 && (last.is(s) || series && last.like(s));
            let best = (0..self.streams.len()).filter(|&i| can(&self.streams[i])).min_by_key(|&i| self.streams[i].size_mb.abs_diff(last.size_mb));
            if let Some(i) = best {
                self.stream_pinned = self.streams[i].url.clone();
                self.streams[..=i].rotate_right(1);
            }
        }
        let mut urls = alloc::collections::BTreeSet::new();
        let mut releases = alloc::collections::BTreeSet::new();
        self.stream_dup = self
            .streams
            .iter()
            .map(|s| {
                let new_url = urls.insert(crate::addons::normalized_playback_url(&s.url));
                let new_release = s.size_mb == 0 || releases.insert(crate::addons::release_signature(&s.title, s.size_mb));
                !(new_url && new_release)
            })
            .collect();
    }

    /// A search starts: every add-on gets its tab right away.
    pub fn begin_sources(&mut self, names: Vec<String>) {
        self.streams.clear();
        self.stream_dup.clear();
        self.stream_idx = 0;
        self.stream_filter_idx = 0;
        self.loading = !names.is_empty();
        self.source_chips = names.into_iter().map(|name| SourceChip { name, status: ChipStatus::Loading }).collect();
    }

    /// One add-on answered (`None`: it did not). The focused source stays focused.
    pub fn source_result(&mut self, idx: usize, list: Option<Vec<StreamEntry>>) {
        let list = list.unwrap_or_default();
        match self.source_chips.get_mut(idx) {
            Some(chip) => chip.status = if list.is_empty() { ChipStatus::Failed } else { ChipStatus::Ready },
            None => return,
        }
        let name = self.source_chips[idx].name.clone();
        // On the first row the focus stays on whatever is best, as on the TV.
        let focused = if self.stream_idx > 0 {
            self.filtered_stream_indices().get(self.stream_idx).map(|&i| self.streams[i].url.clone())
        } else {
            None
        };
        self.streams.extend(list.into_iter().filter(|s| !s.url.is_empty()).map(|mut s| {
            s.name = name.clone();
            s
        }));
        self.sort_sources();
        if let Some(url) = focused {
            let now = self.filtered_stream_indices();
            self.stream_idx = now.iter().position(|&i| self.streams[i].url == url).unwrap_or(0);
        }
        self.loading = self.sources_loading();
    }

    pub fn is_last_used(&self, s: &StreamEntry) -> bool {
        self.current_detail_meta().and_then(|m| self.choices.find(&m.id)).map_or(false, |c| c.is(s))
    }

    /// True once, when the source used last is there: the list then has the focus on it.
    pub fn auto_source_ready(&mut self) -> bool {
        if !self.auto_source || self.screen != Screen::Streams {
            return false;
        }
        if self.stream_pinned.is_empty() {
            // Everything answered without it: the choice is the user's.
            self.auto_source = self.loading || self.sources_loading();
            return false;
        }
        self.auto_source = false;
        let list = self.filtered_stream_indices();
        match list.iter().position(|&i| self.streams[i].url == self.stream_pinned) {
            Some(at) => {
                self.stream_idx = at;
                true
            }
            None => false,
        }
    }

    pub fn sources_loading(&self) -> bool {
        self.source_chips.iter().any(|c| c.status == ChipStatus::Loading)
    }

    /// Tabs without sources go away once everything has answered.
    pub fn drop_failed_chips(&mut self) -> bool {
        let tab = self.unique_stream_sources().get(self.stream_filter_idx.wrapping_sub(1)).cloned();
        let before = self.source_chips.len();
        self.source_chips.retain(|c| c.status != ChipStatus::Failed);
        if self.source_chips.len() == before {
            return false;
        }
        self.stream_filter_idx = tab.and_then(|t| self.source_chips.iter().position(|c| c.name == t)).map_or(0, |i| i + 1);
        self.stream_idx = self.stream_idx.min(self.filtered_stream_indices().len().saturating_sub(1));
        true
    }

    /// The open tab is still waiting for its add-on.
    pub fn tab_loading(&self) -> bool {
        match self.stream_filter_idx {
            0 => self.sources_loading(),
            i => self.source_chips.get(i - 1).map_or(false, |c| c.status == ChipStatus::Loading),
        }
    }

    /// Stable: keeps the chosen order inside the Dolby Vision and other groups.
    fn apply_dv_preference(&mut self) {
        if self.settings_prefer_dv {
            self.streams.sort_by_key(|s| !s.is_dv());
        }
    }

    /// Moves to the next episode if it is out. False at the end.
    pub fn advance_episode(&mut self) -> bool {
        let keep = (self.detail_season, self.detail_episode_idx);
        let moved = self.step_episode();
        let out = self.current_episode().and_then(|e| crate::progress::day_ms(&e.released)).map_or(true, |t| self.now <= 0 || t <= self.now * 1000);
        if moved && !out {
            (self.detail_season, self.detail_episode_idx) = keep;
        }
        moved && out
    }

    /// What the next episode card shows. None for films, after the last one and
    /// while the next one is not out.
    pub fn next_up(&mut self) -> Option<NextUp> {
        let keep = (self.detail_season, self.detail_episode_idx);
        let out = self.advance_episode();
        let next = self.current_episode().filter(|_| out).map(|e| {
            let label = if e.title.is_empty() { format!("S{} E{}", e.season, e.episode) } else { format!("S{} E{} \u{2022} {}", e.season, e.episode, e.title) };
            (label, e.thumbnail.clone())
        });
        (self.detail_season, self.detail_episode_idx) = keep;
        next.map(|(label, thumbnail)| {
            let url = if thumbnail.is_empty() { self.current_detail_meta().map_or("", |m| m.background.as_str()) } else { thumbnail.as_str() };
            NextUp { label, picture: crate::image::card_key(url) }
        })
    }

    /// The next episode, also when it has yet to air. A new season with a date
    /// only counts once that is less than a week away, as in `progress::next_after`.
    fn step_episode(&mut self) -> bool {
        let item = match self.metas.get(self.detail_meta_idx) {
            Some(m) if m.media_type == MediaType::Series => m,
            _ => return false,
        };
        if self.detail_episode_idx + 1 < item.episodes_in_season(self.detail_season).len() {
            self.detail_episode_idx += 1;
            return true;
        }
        match item.seasons().into_iter().filter(|&n| n > self.detail_season).min() {
            Some(n) if self.detail_season > 0 => {
                let first = item.episodes_in_season(n).first().and_then(|&i| crate::progress::day_ms(&item.episodes[i].released));
                if self.now > 0 && first.map_or(false, |t| t > self.now * 1000 + 7 * crate::progress::DAY_MS) {
                    return false;
                }
                self.detail_season = n;
                self.detail_episode_idx = 0;
                true
            }
            _ => false,
        }
    }

    pub fn sort_by(&mut self, order: SortOrder) {
        if order == self.sort_order {
            return;
        }
        self.sort_order = order;
        self.sort_sources();
        self.stream_idx = 0;
        self.status_line = format!("Sort: {}", self.sort_order.label());
    }

    pub fn unique_stream_sources(&self) -> Vec<String> {
        if !self.source_chips.is_empty() {
            return self.source_chips.iter().map(|c| c.name.clone()).collect();
        }
        let mut out: Vec<String> = Vec::new();
        for s in &self.streams {
            if !s.name.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(&s.name)) {
                out.push(s.name.clone());
            }
        }
        out
    }

    pub fn filtered_stream_indices(&self) -> Vec<usize> {
        let sources = self.unique_stream_sources();
        let target = if self.stream_filter_idx == 0 || sources.is_empty() {
            None
        } else {
            Some(&sources[(self.stream_filter_idx - 1).min(sources.len() - 1)])
        };
        let in_source: Vec<usize> = (0..self.streams.len())
            .filter(|&i| target.map_or_else(|| !self.stream_dup.get(i).copied().unwrap_or(false), |t| self.streams[i].name.eq_ignore_ascii_case(t)))
            .collect();
        if self.source_range > 0 {
            let want = self.source_range == 1;
            let some: Vec<usize> = in_source.iter().copied().filter(|&i| self.streams[i].is_hdr() == want).collect();
            // Never leave the list empty just because nothing fits.
            if !some.is_empty() {
                return some;
            }
        }
        in_source
    }

    /// Puts the focus on the next source that was not tried: down the list first, then from the top.
    pub fn next_source(&mut self, tried: &[String]) -> Option<usize> {
        let list = self.filtered_stream_indices();
        let from = (self.stream_idx + 1).min(list.len());
        let at = (from..list.len()).chain(0..from).find(|&n| {
            let s = &self.streams[list[n]];
            s.ready >= 0 && !s.is_disc() && !tried.contains(&s.url)
        })?;
        self.stream_idx = at;
        Some(list[at])
    }

    pub fn set_addons(&mut self, rows: Vec<AddonRow>) {
        let focus = self.addons_focus.min(rows.len());
        self.addons = rows;
        self.addons_focus = focus;
    }

    pub fn filter_search(&mut self) {
        let q = self.search_query.clone();
        filter_search_local(&self.metas, &q, &mut self.search_results);
    }

    // -- Catalog feeds -----------------------------------------------------

    /// New add-on list: Home rows and Discover start over, titles stay.
    pub fn set_catalogs(&mut self, list: Vec<CatalogRef>) {
        // Rows of add-ons that are still there stay until their new answer.
        let had = core::mem::take(&mut self.catalogs);
        let mut old = core::mem::take(&mut self.home_slots);
        self.home_slots = list
            .iter()
            .map(|c| {
                let i = had.iter().position(|h| c.on_home && h.base == c.base && h.type_name == c.type_name && h.id == c.id)?;
                Some(HomeRowData { title: c.row_title(), ..old.get_mut(i)?.take()? })
            })
            .collect();
        self.catalogs = list;
        self.arrange_rows();
        self.search_rows.clear();
        self.search_pending = 0;
        self.search_submitted.clear();
        self.search_full = false;
        self.discover_type_filter = 0;
        self.discover_select(0, 0);
    }

    /// One Home catalog answered. Rows keep add-on order whatever answers first,
    /// and focus stays on the row and card it was on.
    pub fn home_result(&mut self, slot: usize, previews: &[MetaPreview]) {
        let cat = match self.catalogs.get(slot) {
            Some(c) => c.clone(),
            None => return,
        };
        let indices = feed::merge(&mut self.metas, previews, &cat, feed::MAX_ROW);
        let key = format!("addon:{}", cat.tag());
        // The title under the focus stays there, wherever it is in the new row.
        let at = self.home_rows.get(self.home_row).filter(|r| r.key == key).and_then(|r| r.indices.get(self.home_col)).copied();
        let col = at.and_then(|m| indices.iter().position(|&i| i == m));
        self.home_slots[slot] = if indices.is_empty() { None } else { Some(HomeRowData { key, title: cat.row_title(), indices, show_addon_name: true }) };
        self.arrange_rows();
        if let Some(c) = col {
            self.home_col = c;
        }
    }

    /// Fills rows that have no answer yet with what they showed the last time.
    pub fn home_saved(&mut self, rows: &[(String, Vec<MetaPreview>)]) -> usize {
        let mut n = 0;
        for i in 0..self.catalogs.len() {
            if !self.catalogs[i].on_home || self.home_slots[i].is_some() {
                continue;
            }
            let tag = self.catalogs[i].tag();
            let Some((_, list)) = rows.iter().find(|(t, _)| *t == tag) else { continue };
            let indices = feed::merge_saved(&mut self.metas, list, &self.catalogs[i]);
            if !indices.is_empty() {
                self.home_slots[i] = Some(HomeRowData { key: format!("addon:{}", tag), title: self.catalogs[i].row_title(), indices, show_addon_name: true });
                n += 1;
            }
        }
        if n > 0 {
            self.arrange_rows();
        }
        n
    }

    /// Home for the next start.
    pub fn home_to_json(&self) -> String {
        let rows: Vec<(String, Vec<&MetaItem>)> = self
            .catalogs
            .iter()
            .zip(&self.home_slots)
            .filter_map(|(c, r)| Some((c.tag(), r.as_ref()?.indices.iter().filter_map(|&i| self.metas.get(i)).collect())))
            .collect();
        feed::rows_to_json(&rows)
    }

    fn arrange_rows(&mut self) {
        let watching = self.home_rows.iter().find(|r| r.key == "continue-watching").cloned();
        self.arrange_home(watching);
    }

    /// Continue Watching from the saved progress, then the add-on rows.
    pub fn rebuild_home(&mut self) {
        let mut indices = Vec::new();
        for e in self.progress.entries.iter().filter(|e| e.visible()).cloned().collect::<Vec<_>>() {
            let idx = match self.metas.iter().position(|m| m.id == e.id) {
                Some(i) => i,
                None => {
                    self.metas.push(MetaItem {
                        id: e.id,
                        media_type: if e.series { MediaType::Series } else { MediaType::Movie },
                        name: e.name,
                        poster: e.poster,
                        background: e.background,
                        logo: e.logo,
                        addon_base: e.base,
                        ..MetaItem::empty()
                    });
                    self.metas.len() - 1
                }
            };
            indices.push(idx);
        }
        let watching = if indices.is_empty() {
            None
        } else {
            Some(HomeRowData { key: String::from("continue-watching"), title: String::from("Continue Watching"), indices, show_addon_name: false })
        };
        self.arrange_home(watching);
    }

    fn arrange_home(&mut self, watching: Option<HomeRowData>) {
        let had_watching = self.home_rows.iter().any(|r| r.key == "continue-watching");
        // Still at the very top: a new Continue Watching row takes the focus, as on the TV.
        let at = if !had_watching && self.home_row == 0 && self.home_col == 0 {
            String::new()
        } else {
            self.home_rows.get(self.home_row).map(|r| r.key.clone()).unwrap_or_default()
        };
        self.home_rows = watching.into_iter().chain(self.home_slots.iter().flatten().cloned()).collect();
        match self.home_rows.iter().position(|r| r.key == at) {
            Some(i) => self.home_row = i,
            None => {
                self.home_row = 0;
                self.home_col = 0;
            }
        }
        self.home_col = self.home_col.min(self.home_row_len(self.home_row).saturating_sub(1));
    }

    /// The saved point for this title, whatever the episode.
    pub fn watch_entry(&self, id: &str) -> Option<&Entry> {
        self.progress.find(id)
    }

    fn watched_as<'a>(&self, m: &'a MetaItem) -> &'a str {
        m.stored_id(|id| self.progress.find(id).is_some())
    }

    /// Opens a series on the episode that was being watched.
    pub fn go_to_resume_episode(&mut self) {
        let (s, e) = match self.current_detail_meta().and_then(|m| self.watch_entry(self.watched_as(m))) {
            Some(w) if w.series => (w.season, w.episode),
            _ => return,
        };
        let at = self.metas[self.detail_meta_idx]
            .episodes_in_season(s)
            .iter()
            .position(|&i| self.metas[self.detail_meta_idx].episodes[i].episode == e);
        if let Some(i) = at {
            self.detail_season = s;
            self.detail_episode_idx = i;
        }
    }

    /// Where Play continues for what is selected on the details page.
    pub fn resume_ms(&self) -> i64 {
        if self.start_over {
            return 0;
        }
        let (s, e) = self.current_episode().map_or((0, 0), |e| (e.season, e.episode));
        self.current_detail_meta().map_or(0, |m| self.progress.resume_ms(self.watched_as(m), s, e))
    }

    /// The Continue Watching card with the focus.
    pub fn focused_watching(&self) -> Option<&Entry> {
        if self.screen != Screen::Home || self.sidebar_focused || self.debrid_dialog || self.update_focus > 0 || self.update_info || self.whats_new {
            return None;
        }
        let row = self.home_rows.get(self.home_row).filter(|r| r.key == "continue-watching")?;
        self.watch_entry(&self.metas.get(*row.indices.get(self.home_col)?)?.id)
    }

    /// Options button, or Cross held down.
    pub fn toggle_cw_menu(&mut self) {
        self.cw_menu = match (&self.cw_menu, self.focused_watching()) {
            (None, Some(e)) => Some((e.id.clone(), 0)),
            _ => None,
        };
    }

    pub fn cw_options(&self) -> Vec<CwOption> {
        let e = match self.cw_menu.as_ref().and_then(|(id, _)| self.watch_entry(id)) {
            Some(e) => e,
            None => return Vec::new(),
        };
        let mut out = alloc::vec![CwOption::Details];
        if e.dur_ms > 0 {
            out.push(CwOption::StartOver);
        }
        if e.can_mark(self.now * 1000) {
            out.push(CwOption::MarkWatched);
        }
        out.push(CwOption::Remove);
        out
    }

    fn handle_cw_menu(&mut self, key: NavKey) -> AppAction {
        let options = self.cw_options();
        let (id, focus) = match self.cw_menu.clone() {
            Some(m) if !options.is_empty() => m,
            _ => {
                self.cw_menu = None;
                return AppAction::None;
            }
        };
        let focus = focus.min(options.len() - 1);
        match key {
            NavKey::Up => self.cw_menu = Some((id, focus.saturating_sub(1))),
            NavKey::Down => self.cw_menu = Some((id, (focus + 1).min(options.len() - 1))),
            NavKey::Back => self.cw_menu = None,
            NavKey::Select => {
                self.cw_menu = None;
                let now = self.now * 1000;
                self.share_cw(&id, options[focus], now);
                match options[focus] {
                    CwOption::Details | CwOption::StartOver => {
                        if let Some(i) = self.metas.iter().position(|m| m.id == id) {
                            return if options[focus] == CwOption::StartOver { self.go_on(i, true) } else { self.select_detail(i) };
                        }
                    }
                    CwOption::MarkWatched => {
                        self.progress.mark_watched(&id, now);
                        self.toast = String::from("Marked as watched");
                        self.progress_dirty = true;
                        self.rebuild_home();
                    }
                    CwOption::Remove => {
                        self.progress.remove(&id, now);
                        self.toast = String::from("Removed from Continue Watching");
                        self.progress_dirty = true;
                        self.rebuild_home();
                    }
                }
            }
            _ => {}
        }
        AppAction::None
    }

    // -- library and sharing ------------------------------------------------

    pub fn in_library(&self) -> bool {
        self.current_detail_meta().map_or(false, |m| self.library.has(m.stored_id(|id| self.library.has(id))))
    }

    fn toggle_library(&mut self) {
        let m = match self.current_detail_meta() {
            Some(m) => m.clone(),
            None => return,
        };
        let op = |what, item| Op { what, item, ..Op::default() };
        if self.in_library() {
            if let Some(item) = self.library.remove(m.stored_id(|id| self.library.has(id)), self.share) {
                if self.share {
                    self.outbox.push(op(What::Unsave, item));
                }
            }
            self.toast = String::from("Removed from library");
        } else {
            let item = SavedItem {
                id: m.id,
                kind: String::from(m.media_type.api_str()),
                name: m.name,
                poster: m.poster,
                background: m.background,
                description: m.description,
                release: if m.year > 0 { format!("{}", m.year) } else { String::new() },
                rating: m.imdb_rating,
                genres: m.genres,
                added: self.now * 1000,
                local: true,
            };
            self.library.add(item.clone());
            if self.share {
                self.outbox.push(op(What::Save, item));
            }
            self.toast = String::from(if self.share || !self.account_signed_in { "Added to library" } else { "Added to the library on this PS5" });
        }
        self.share_dirty = true;
    }

    /// Turning it on also sends what was saved and watched here before.
    pub fn set_share(&mut self, on: bool) {
        self.share = on;
        self.share_dirty = true;
        if !on {
            self.outbox.ops.clear();
            return;
        }
        for item in self.library.items.iter().rev().filter(|i| i.local).cloned().collect::<Vec<_>>() {
            self.outbox.push(Op { what: What::Save, item, ..Op::default() });
        }
        for e in self.progress.entries.iter().rev().filter(|e| !e.remote && !e.pending && e.dur_ms > 0).cloned().collect::<Vec<_>>() {
            self.outbox.push(Self::entry_op(&e, What::Progress));
        }
    }

    /// Titles saved here that the account does not know yet. Old positions are not
    /// sent: the account may have newer ones.
    pub fn queue_saved(&mut self) {
        for item in self.library.items.iter().rev().filter(|i| i.local).cloned().collect::<Vec<_>>() {
            if !self.outbox.ops.iter().any(|o| o.what == What::Save && o.item.id == item.id) {
                self.outbox.push(Op { what: What::Save, item, ..Op::default() });
                self.share_dirty = true;
            }
        }
    }

    fn entry_op(e: &Entry, what: What) -> Op {
        Op {
            what,
            video: if e.series { format!("{}:{}:{}", e.id, e.season, e.episode) } else { e.id.clone() },
            item: SavedItem { id: e.id.clone(), kind: String::from(if e.series { "series" } else { "movie" }), name: e.name.clone(), ..SavedItem::default() },
            season: e.season,
            episode: e.episode,
            pos_ms: e.pos_ms,
            dur_ms: e.dur_ms,
            at: e.updated,
            ..Op::default()
        }
    }

    /// A finished one is also marked as watched, like on the TV.
    fn share_progress(&mut self, op: Op) {
        if op.pos_ms >= op.dur_ms / 10 * 9 {
            self.outbox.push(Op { what: What::Watched, ..op.clone() });
        }
        self.outbox.push(op);
        self.share_dirty = true;
    }

    fn share_cw(&mut self, id: &str, o: CwOption, now: i64) {
        let e = match self.watch_entry(id) {
            Some(e) if self.share => e.clone(),
            _ => return,
        };
        match o {
            CwOption::MarkWatched => {
                let op = Op { at: now, pos_ms: e.dur_ms, ..Self::entry_op(&e, What::Progress) };
                if e.dur_ms > 0 {
                    self.share_progress(op);
                } else {
                    self.outbox.push(Op { what: What::Watched, ..op });
                }
            }
            // A next episode that was not started has no place in the account.
            CwOption::Remove if e.dur_ms > 0 => self.outbox.push(Op { at: now, ..Self::entry_op(&e, What::Forget) }),
            _ => return,
        }
        self.share_dirty = true;
    }

    /// These arrived at the account.
    pub fn sent_to_account(&mut self, seqs: &[u32]) {
        for o in self.outbox.ops.iter().filter(|o| o.what == What::Save && seqs.contains(&o.seq)) {
            if let Some(i) = self.library.items.iter_mut().find(|i| i.id == o.item.id) {
                i.local = false;
            }
        }
        self.outbox.sent(seqs);
        self.share_dirty = true;
    }

    pub fn library_view(&self) -> Vec<usize> {
        self.library.view(self.library_type, LibrarySort::ALL[self.library_sort % LibrarySort::ALL.len()])
    }

    fn handle_library(&mut self, key: NavKey) -> AppAction {
        if key == NavKey::SearchShortcut {
            self.focus_screen(Screen::Search);
            return AppAction::None;
        }
        let view = self.library_view();
        if let Some(f) = self.library_filter.or(if view.is_empty() { Some(0) } else { None }) {
            self.library_filter = Some(f);
            match key {
                NavKey::Left if f == 0 => self.open_sidebar(3),
                NavKey::Left => self.library_filter = Some(f - 1),
                NavKey::Right => self.library_filter = Some(1),
                NavKey::Select => {
                    if f == 0 {
                        self.library_type = (self.library_type + 1) % LIBRARY_TYPES.len();
                    } else {
                        self.library_sort = (self.library_sort + 1) % LibrarySort::ALL.len();
                    }
                    self.library_idx = 0;
                }
                NavKey::Down if !view.is_empty() => self.library_filter = None,
                NavKey::Back => self.open_sidebar(3),
                _ => {}
            }
            return AppAction::None;
        }
        let cols = self.discover_columns();
        self.library_idx = self.library_idx.min(view.len() - 1);
        match key {
            NavKey::Left if self.library_idx % cols == 0 => self.open_sidebar(3),
            NavKey::Left => self.library_idx -= 1,
            NavKey::Right if self.library_idx % cols == cols - 1 => {}
            NavKey::Right => self.library_idx = (self.library_idx + 1).min(view.len() - 1),
            NavKey::Up if self.library_idx < cols => self.library_filter = Some(0),
            NavKey::Up => self.library_idx -= cols,
            // The last row can be shorter than the one above it.
            NavKey::Down if self.library_idx / cols < (view.len() - 1) / cols => self.library_idx = (self.library_idx + cols).min(view.len() - 1),
            NavKey::Select => {
                let item = saved_meta(&self.library.items[view[self.library_idx]]);
                let at = self.metas.iter().position(|m| m.id == item.id).unwrap_or_else(|| {
                    self.metas.push(item);
                    self.metas.len() - 1
                });
                return self.select_detail(at);
            }
            NavKey::Back => self.open_sidebar(3),
            _ => {}
        }
        AppAction::None
    }

    /// The people of the title on screen, with photos once they are here.
    pub fn cast_list(&self) -> Vec<Person> {
        match self.current_detail_meta() {
            Some(m) if m.lookup_id() == self.cast_id && !self.cast.is_empty() => self.cast.clone(),
            Some(m) => m.cast.iter().map(|n| Person { name: n.clone(), ..Person::default() }).collect(),
            None => Vec::new(),
        }
    }

    pub fn title_ref(&self) -> TitleRef {
        let m = match self.current_detail_meta() {
            Some(m) => m,
            None => return TitleRef::default(),
        };
        let ep = self.current_episode();
        TitleRef {
            id: String::from(m.lookup_id()),
            video: ep.map_or_else(|| String::from(m.lookup_id()), |e| if e.id.is_empty() { format!("{}:{}:{}", m.lookup_id(), e.season, e.episode) } else { e.id.clone() }),
            series: m.media_type == MediaType::Series,
            season: ep.map_or(0, |e| e.season),
            episode: ep.map_or(0, |e| e.episode),
        }
    }

    /// Page of the trailer, for the QR code.
    pub fn trailer_link(&self) -> Option<String> {
        let t = self.current_detail_meta()?.trailer.as_str();
        if t.starts_with("https://") {
            return Some(String::from(t));
        }
        let plain = !t.is_empty() && t.len() <= 20 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        plain.then(|| format!("https://youtu.be/{}", t))
    }

    /// Playback stopped: remember the place.
    pub fn record_progress(&mut self, pos_ms: i64, dur_ms: i64, ended: bool) -> bool {
        let m = match self.current_detail_meta() {
            Some(m) => m,
            None => return false,
        };
        let series = m.media_type == MediaType::Series;
        let ep = self.current_episode();
        let entry = Entry {
            id: String::from(self.watched_as(m)),
            series,
            name: m.name.clone(),
            poster: m.poster.clone(),
            background: m.background.clone(),
            logo: m.logo.clone(),
            base: m.addon_base.clone(),
            season: ep.map_or(0, |e| e.season),
            episode: ep.map_or(0, |e| e.episode),
            ep_title: ep.map(|e| e.title.clone()).unwrap_or_default(),
            pos_ms,
            dur_ms,
            updated: self.now * 1000,
            ..Entry::default()
        };
        let keep = (self.detail_season, self.detail_episode_idx);
        let next = if series && self.step_episode() {
            self.current_episode().map(|e| (e.season, e.episode, e.title.clone(), e.released.clone()))
        } else {
            None
        };
        (self.detail_season, self.detail_episode_idx) = keep;
        let op = self.share.then(|| {
            let done = ended || (dur_ms > 0 && pos_ms >= dur_ms / 100 * 92);
            Op {
                what: What::Progress,
                item: SavedItem { id: entry.id.clone(), kind: String::from(if series { "series" } else { "movie" }), name: entry.name.clone(), ..SavedItem::default() },
                video: self.current_episode().map_or_else(|| entry.id.clone(), |e| e.id.clone()),
                season: entry.season,
                episode: entry.episode,
                pos_ms: if done { dur_ms } else { pos_ms },
                dur_ms,
                at: entry.updated,
                ..Op::default()
            }
        });
        if !self.progress.record(entry, ended, next) {
            return false;
        }
        if let Some(op) = op.filter(|o| o.dur_ms > 0) {
            self.share_progress(op);
        }
        self.rebuild_home();
        true
    }

    /// Catalog types with something to browse, movies and series first.
    pub fn discover_types(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for want in ["movie", "series"] {
            if self.catalogs.is_empty() || self.catalogs.iter().any(|c| c.in_discover && c.type_name == want) {
                out.push(String::from(want));
            }
        }
        for c in self.catalogs.iter().filter(|c| c.in_discover) {
            if !out.contains(&c.type_name) {
                out.push(c.type_name.clone());
            }
        }
        out
    }

    /// Positions in `catalogs` for the selected type.
    pub fn discover_catalogs(&self) -> Vec<usize> {
        let types = self.discover_types();
        let want = match types.get(self.discover_type_filter) {
            Some(t) => t,
            None => return Vec::new(),
        };
        (0..self.catalogs.len())
            .filter(|&i| self.catalogs[i].in_discover && self.catalogs[i].type_name == *want)
            .collect()
    }

    pub fn discover_catalog(&self) -> Option<&CatalogRef> {
        let i = *self.discover_catalogs().get(self.discover_catalog_idx)?;
        self.catalogs.get(i)
    }

    /// Choices of the genre filter. "Default" only when the catalog works without one.
    pub fn discover_genres(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(c) = self.discover_catalog() {
            if !c.genre_required {
                out.push(String::from("Default"));
            }
            out.extend(c.genres.iter().cloned());
        }
        if out.is_empty() {
            out.push(String::from("Default"));
        }
        out
    }

    pub fn discover_options(&self, filter: usize) -> Vec<String> {
        match filter {
            0 => self
                .discover_types()
                .iter()
                .map(|t| if t == "movie" { String::from("Movies") } else { feed::type_label(t) })
                .collect(),
            1 => {
                let list = self.discover_catalogs();
                if list.is_empty() {
                    return alloc::vec![String::from("Popular")];
                }
                let many = list.iter().any(|&i| self.catalogs[i].base != self.catalogs[list[0]].base);
                list.iter()
                    .map(|&i| {
                        let c = &self.catalogs[i];
                        if many { format!("{} \u{2022} {}", feed::capitalize(&c.name), c.addon_name) } else { feed::capitalize(&c.name) }
                    })
                    .collect()
            }
            _ => self.discover_genres(),
        }
    }

    pub fn discover_choice(&self, filter: usize) -> usize {
        match filter {
            0 => self.discover_type_filter,
            1 => self.discover_catalog_idx,
            _ => self.discover_genre_idx,
        }
    }

    /// Picks a catalog and genre of the current type; the first page follows.
    fn discover_select(&mut self, catalog: usize, genre: usize) {
        self.discover_catalog_idx = catalog;
        self.discover_genre_idx = genre;
        self.discover_idx = 0;
        self.discover_items.clear();
        self.discover_skip = 0;
        self.discover_has_more = false;
        self.discover_loading = false;
        self.discover_dirty = !self.catalogs.is_empty();
    }

    /// What to download for the next page: catalog, genre and skip.
    pub fn discover_request(&self) -> Option<(CatalogRef, Option<String>, Option<u32>)> {
        let cat = self.discover_catalog()?.clone();
        let genre = if self.discover_genre_idx == 0 && !cat.genre_required {
            None
        } else {
            self.discover_genres().get(self.discover_genre_idx).cloned()
        };
        let skip = if self.discover_skip == 0 { None } else { Some(self.discover_skip) };
        Some((cat, genre, skip))
    }

    pub fn discover_result(&mut self, previews: Option<&[MetaPreview]>) {
        self.discover_loading = false;
        let cat = self.discover_catalog().cloned();
        let (cat, previews) = match (cat, previews) {
            (Some(c), Some(p)) => (c, p),
            _ => {
                self.discover_has_more = false;
                return;
            }
        };
        let mut fresh = 0;
        for i in feed::merge(&mut self.metas, previews, &cat, usize::MAX) {
            if !self.discover_items.contains(&i) {
                self.discover_items.push(i);
                fresh += 1;
            }
        }
        // Short pages (Cinemeta sends 50) must not skip the titles in between.
        self.discover_skip += (previews.len() as u32).min(cat.skip_step.max(1));
        self.discover_has_more = cat.supports_skip && fresh > 0;
    }

    /// Time to ask for the next page, so that it is there before the end is.
    pub fn discover_near_end(&self) -> bool {
        self.discover_has_more && !self.discover_loading && self.discover_idx + 4 * self.discover_columns() >= self.discover_items.len()
    }

    pub fn discover_filtered(&self) -> Vec<usize> {
        if !self.catalogs.is_empty() {
            return self.discover_items.clone();
        }
        let want = if self.discover_type_filter == 1 { MediaType::Series } else { MediaType::Movie };
        (0..self.metas.len()).filter(|&i| self.metas[i].media_type == want).collect()
    }

    /// Opens the results screen for the typed text. Returns the text to search,
    /// or `None` when those results are already loaded.
    fn begin_search(&mut self) -> Option<String> {
        let q = String::from(self.search_query.trim());
        self.recent_focus = None;
        self.search_full = true;
        self.recent_searches.retain(|r| !r.eq_ignore_ascii_case(&q));
        self.recent_searches.insert(0, q.clone());
        self.recent_searches.truncate(MAX_RECENT_SEARCHES);
        self.settings_dirty = true;
        let known = self.search_submitted == q && (self.search_pending > 0 || !self.visible_search_rows().is_empty());
        if known {
            return None;
        }
        self.search_submitted = q.clone();
        self.search_rows = self
            .catalogs
            .iter()
            .map(|c| SearchRow { title: c.row_title(), addon: c.addon_name.clone(), ..SearchRow::default() })
            .collect();
        self.search_pending = self.catalogs.iter().filter(|c| c.searchable).count();
        self.search_row = 0;
        self.search_moved = false;
        Some(q)
    }

    pub fn search_result(&mut self, slot: usize, previews: Option<&[MetaPreview]>) {
        self.search_pending = self.search_pending.saturating_sub(1);
        if let (Some(p), Some(cat)) = (previews, self.catalogs.get(slot).cloned()) {
            let indices = feed::merge(&mut self.metas, p, &cat, feed::MAX_ROW);
            if let Some(row) = self.search_rows.get_mut(slot) {
                row.indices = indices;
            }
        }
        if !self.search_moved {
            self.search_row = self.visible_search_rows().first().copied().unwrap_or(0);
        }
    }

    /// Rows that found something, in add-on order.
    pub fn visible_search_rows(&self) -> Vec<usize> {
        (0..self.search_rows.len()).filter(|&i| !self.search_rows[i].indices.is_empty()).collect()
    }

    pub fn discover_current_meta(&self) -> Option<usize> {
        let list = self.discover_filtered();
        if list.is_empty() {
            None
        } else {
            Some(list[self.discover_idx.min(list.len() - 1)])
        }
    }

    pub fn menu_zoom(&self) -> usize {
        MENU_SIZES[self.menu_size % MENU_SIZES.len()].1
    }

    /// Signing in, profiles and the Usenet page are full as they are, so they keep their size.
    pub fn screen_zoom(&self) -> usize {
        if matches!(self.screen, Screen::Account | Screen::UsenetSetup) { 100 } else { self.menu_zoom() }
    }

    pub fn player_zoom(&self) -> usize {
        PLAYER_SIZES[self.player_size % PLAYER_SIZES.len()].1
    }

    pub fn discover_columns(&self) -> usize {
        // Nuvio GridCells.Adaptive(minSize = 126dp). At 1080p/2x: card 252px + 20px gap in
        // content width (screen - sidebar inset - 2*48dp padding).
        let content_w = crate::gfx::canvas(self.menu_zoom()).0.saturating_sub(108).saturating_sub(4 * 48);
        let card = 252usize;
        let gap = 20usize;
        ((content_w + gap) / (card + gap)).max(2)
    }

    pub fn set_discover_idx(&mut self, idx: usize) {
        let list = self.discover_filtered();
        if list.is_empty() {
            self.discover_idx = 0;
        } else {
            self.discover_idx = idx.min(list.len() - 1);
        }
    }

    pub fn focus_screen(&mut self, target: Screen) {
        self.previous_screen = self.screen;
        self.screen = target;
        self.sidebar_focused = false;
        self.search_full = false;
        self.recent_focus = None;
        self.discover_open = false;
        self.sidebar_idx = SidebarItem::screen_index(target);
        match target {
            Screen::Search => {
                self.filter_search();
            }
            Screen::Addons => {
                self.addon_input_mode = false;
                self.addons_focus = 0;
            }
            Screen::Discover => {
                self.discover_idx = 0;
                self.discover_dirty = !self.catalogs.is_empty() && self.discover_items.is_empty() && !self.discover_loading;
                self.discover_filter_focus = false;
                self.discover_filter_idx = 0;
            }
            // Drives come and go, so look again every time.
            Screen::Files => self.files.open(""),
            Screen::Library => {
                self.library_idx = 0;
                self.library_filter = None;
            }
            Screen::Settings => {
                self.settings_focus = 0;
                self.check_settings_category();
                self.fonts_dirty = true;
            }
            _ => {}
        }
    }

    /// The newest version, when it is newer than this one.
    pub fn newer_version(&self) -> Option<&str> {
        let new = version_of(&self.update_latest)?;
        (self.update_on && new > version_of(VERSION)?).then_some(self.update_latest.as_str())
    }

    /// The version in the banner on Home, until it is dismissed.
    pub fn update_bar(&self) -> Option<&str> {
        self.newer_version().filter(|&v| self.screen == Screen::Home && v != self.update_hidden)
    }

    /// Slides the banner in (300 ms) or out (240 ms). True while it moves.
    pub fn update_tick(&mut self, now_ms: i64) -> bool {
        let dt = (now_ms - self.update_tick_at).clamp(0, 50);
        self.update_tick_at = now_ms;
        if self.screen != Screen::Home {
            return false;
        }
        let to = if self.update_bar().is_some() { self.update_open + dt * 1000 / 300 } else { self.update_open - dt * 1000 / 240 }.clamp(0, 1000);
        let moved = to != self.update_open;
        self.update_open = to;
        moved
    }

    fn update_dismiss(&mut self) {
        self.update_hidden = self.update_latest.clone();
        self.update_focus = 0;
        self.settings_dirty = true;
    }

    /// Up from the first row reaches the banner; Square closes it from anywhere on Home.
    fn handle_update_banner(&mut self, key: NavKey) -> bool {
        if self.update_info {
            match (key, &self.update_stage) {
                (NavKey::Select, UpdateStage::Ready) => self.update_action = AppAction::Restart,
                (NavKey::Select, UpdateStage::Failed(_)) => self.update_begin(),
                (NavKey::Back, _) => self.update_info = false,
                _ => {}
            }
            return true;
        }
        if self.update_bar().is_none() {
            self.update_focus = 0;
            return false;
        }
        match (self.update_focus, key) {
            (_, NavKey::TracksShortcut) => self.update_dismiss(),
            (0, NavKey::Up) if !self.sidebar_focused && self.home_row == 0 => self.update_focus = 2,
            (0, _) => return false,
            (_, NavKey::Left) => self.update_focus = 1,
            (_, NavKey::Right) => self.update_focus = 2,
            (_, NavKey::Down) => self.update_focus = 0,
            (1, NavKey::Select) => {
                self.update_open_info();
            }
            (_, NavKey::Select | NavKey::Back) => self.update_dismiss(),
            (_, NavKey::Up) => {}
            _ => {
                self.update_focus = 0;
                return false;
            }
        }
        true
    }

    /// The window of the update. Starts the download, or goes on where it was.
    fn update_open_info(&mut self) {
        self.update_focus = 1;
        self.update_info = true;
        if matches!(self.update_stage, UpdateStage::Idle | UpdateStage::Failed(_)) {
            self.update_begin();
        }
    }

    fn update_begin(&mut self) {
        self.update_stage = UpdateStage::Working(0);
        self.update_action = AppAction::UpdateStart;
    }

    /// The button in the banner.
    pub fn update_label(&self) -> &'static str {
        match self.update_stage {
            UpdateStage::Idle | UpdateStage::Failed(_) => "Update now",
            UpdateStage::Working(_) => "Show progress",
            UpdateStage::Ready => "Finish update",
        }
    }

    /// The stream helper's answer about the update; `None` when it did not take it.
    pub fn update_progress(&mut self, body: Option<&[u8]>) {
        let v = match body.and_then(|b| json::parse_bytes(b).ok()) {
            Some(v) => v,
            None => {
                self.update_stage = UpdateStage::Failed("Nuvio's helper could not start the update.");
                return;
            }
        };
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        self.update_stage = match text("state") {
            "download" => UpdateStage::Working((v.get("percent").and_then(Value::as_f64).unwrap_or(0.0) as i64).clamp(0, 99) as u8),
            "check" | "unpack" => UpdateStage::Working(100),
            "ready" | "install" | "done" => UpdateStage::Ready,
            // Asked before the helper has begun.
            "idle" if self.update_stage == UpdateStage::Working(0) => return,
            _ => UpdateStage::Failed(match text("error") {
                "place" => "Nuvio is not in its usual folder, so it cannot update itself.",
                "unsigned" => "This version can only be installed by hand.",
                "signature" => "The download is damaged or not genuine. Nothing was changed.",
                "unpack" => "The update could not be unpacked. Is the drive full?",
                _ => "The download did not finish. Press Cross to try again.",
            }),
        };
    }

    /// This version was opened while the helper is putting in a newer one, or just did.
    pub fn update_in_the_way(body: &[u8]) -> bool {
        let v = match json::parse_bytes(body) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        matches!(text("state"), "ready" | "install" | "done") && version_of(text("version")) > version_of(VERSION)
    }

    pub fn update_due(&self, now: i64) -> bool {
        self.update_on && (now - self.update_checked >= UPDATE_EVERY || now < self.update_checked)
    }

    /// GitHub's answer about the newest release: its number, and the short points of its notes.
    pub fn update_answer(&mut self, body: &[u8], now: i64) {
        self.update_checked = now;
        self.settings_dirty = true;
        let v = json::parse_bytes(body).ok();
        let field = |k: &str| v.as_ref().and_then(|v| v.get(k)).and_then(Value::as_str).unwrap_or("");
        let tag = field("tag_name");
        if version_of(tag).is_some() {
            self.update_latest = String::from(tag.trim_start_matches('v'));
            self.update_news = release_news(field("body"));
        }
    }

    /// Changes whenever a button moved something: at the end of a list it stays quiet.
    pub fn focus_mark(&self) -> u64 {
        let opt = |v: Option<usize>| v.map_or(0, |i| i + 1);
        let parts = [
            self.screen as usize, self.update_hidden.len(), self.update_focus, self.update_info as usize, self.whats_new as usize, self.sidebar_focused as usize, self.sidebar_collapsed as usize, self.sidebar_idx,
            self.home_row, self.home_col, self.hero_idx,
            self.discover_type_filter, self.discover_genre_idx, self.discover_filter_focus as usize, self.discover_filter_idx,
            self.discover_catalog_idx, self.discover_idx, self.discover_open as usize, self.discover_option,
            self.files.idx, self.files.items.len(),
            self.search_full as usize, self.search_row, self.search_rows.get(self.search_row).map_or(0, |r| r.col), self.search_moved as usize, opt(self.recent_focus), self.search_query.len(), self.search_kb_idx,
            self.detail_meta_idx, self.detail_season as usize, self.detail_episode_idx, self.detail_action_idx, self.detail_section as usize,
            self.people.len(), self.person().map_or(0, |p| p.idx * 100 + p.tab * 10 + p.focus as usize * 2 + p.open as usize),
            self.detail_cast_idx, self.detail_tab, self.detail_more_idx, self.detail_scroll, self.trailer_open as usize,
            self.library_type, self.library_sort, self.library_idx, opt(self.library_filter),
            self.stream_idx, self.sort_order as usize, opt(self.sort_menu), self.stream_filter_idx,
            self.addons_focus, self.addon_input_mode as usize, self.addon_kb_idx, self.addon_shift as usize, self.addon_url_input.len(),
            self.usenet_focus, self.usenet_cfg.tls as usize, self.usenet_cfg.conns as usize, self.settings_category as usize, self.settings_focus, self.settings_open as usize, self.settings_dirty as usize,
            self.audio_delay, self.net_conns as usize, self.buffer_idx, self.start_buffer_idx,
            self.debrid_dialog as usize, self.cw_menu.as_ref().map_or(0, |m| m.1 + 1),
            self.account_focus, self.account_picking as usize, self.account_confirm as usize, self.pin_open as usize, self.pin.len(), self.pin_key,
        ];
        parts.iter().fold(1469598103934665603, |h, &v| (h ^ v as u64).wrapping_mul(1099511628211))
    }

    pub fn handle_key(&mut self, key: NavKey) -> AppAction {
        if matches!(key, NavKey::Shift | NavKey::Submit) && !self.typing() {
            return AppAction::None;
        }
        if self.debrid_dialog {
            return self.handle_debrid_dialog(key);
        }
        if self.cw_menu.is_some() {
            return self.handle_cw_menu(key);
        }
        if self.trailer_open {
            if matches!(key, NavKey::Back | NavKey::Select) {
                self.trailer_open = false;
            }
            return AppAction::None;
        }
        if self.whats_new && self.screen == Screen::Home {
            self.whats_new = !matches!(key, NavKey::Select | NavKey::Back);
            return AppAction::None;
        }
        if self.handle_update_banner(key) {
            return core::mem::replace(&mut self.update_action, AppAction::None);
        }
        if self.screen == Screen::Account {
            return self.handle_account(key);
        }
        if self.screen != Screen::Detail && self.screen != Screen::Streams {
            if key == NavKey::SearchShortcut && !self.typing() {
                self.focus_screen(Screen::Search);
                return AppAction::None;
            }
            if self.screen == Screen::Addons && self.addon_input_mode {
                return self.handle_addon_input(key);
            }
        }

        if self.sidebar_focused {
            return match key {
                NavKey::Up => {
                    self.sidebar_idx = self.sidebar_idx.saturating_sub(1);
                    AppAction::None
                }
                NavKey::Down => {
                    self.sidebar_idx = (self.sidebar_idx + 1).min(SidebarItem::ALL.len() - 1);
                    AppAction::None
                }
                NavKey::Right | NavKey::Select => {
                    let target = SidebarItem::ALL[self.sidebar_idx].screen();
                    if target == Screen::Search && self.screen == Screen::Search && self.search_full {
                        self.sidebar_focused = false;
                        return AppAction::None;
                    }
                    self.focus_screen(target);
                    AppAction::None
                }
                // MainActivity: Back opens the drawer, and Back again leaves the app.
                NavKey::Back => self.ask_exit(),
                _ => AppAction::None,
            };
        }

        match self.screen {
            Screen::Home => self.handle_home(key),
            Screen::Discover => self.handle_discover(key),
            Screen::Search => self.handle_search(key),
            Screen::Detail => {
                let action = self.handle_detail(key);
                if action == AppAction::LoadStreamsForDetail && self.settings_start_last {
                    self.auto_source = self.has_last_source();
                }
                action
            }
            Screen::Person => self.handle_person(key),
            Screen::Streams => {
                self.auto_source = false;
                self.handle_streams(key)
            }
            Screen::Addons => self.handle_addons(key),
            Screen::UsenetSetup => self.handle_usenet(key),
            Screen::Files => self.handle_files(key),
            Screen::Library => self.handle_library(key),
            Screen::Settings => self.handle_settings(key),
            Screen::Account => self.handle_account(key),
        }
    }

    // -- Nuvio account (AuthQrSignInScreen) ---------------------------------

    pub fn account_buttons(&self) -> Vec<AccountButton> {
        if self.onboarding {
            return if self.account_signed_in { alloc::vec![AccountButton::Continue] } else { alloc::vec![AccountButton::Refresh, AccountButton::Continue] };
        }
        if !self.account_signed_in {
            return alloc::vec![AccountButton::Refresh, AccountButton::Back];
        }
        let mut out = alloc::vec![AccountButton::Sync];
        if self.account_profiles.len() > 1 {
            out.push(AccountButton::Profiles);
        }
        out.push(AccountButton::SignOut);
        out.push(AccountButton::Back);
        out
    }

    fn open_account(&mut self) -> AppAction {
        self.focus_screen(Screen::Account);
        self.account_focus = 0;
        self.account_confirm = false;
        if self.account_signed_in {
            // Signed in but no profile yet: that choice is still open.
            self.account_picking = self.account_profile == 0 && !self.account_profiles.is_empty();
            return AppAction::None;
        }
        self.account_picking = false;
        AppAction::AccountStart
    }

    fn leave_account(&mut self) {
        self.account_login = None;
        self.account_message.clear();
        self.account_error = false;
        self.account_picking = false;
        self.account_confirm = false;
        self.back_to_settings();
    }

    /// From a page that Settings opened: the same row has the focus again.
    fn back_to_settings(&mut self) {
        self.screen = Screen::Settings;
        self.sidebar_focused = false;
        self.sidebar_idx = SidebarItem::screen_index(Screen::Settings);
        self.check_settings_category();
    }

    pub fn open_profile_picker(&mut self) {
        self.account_picking = true;
        self.pin_open = false;
        self.account_focus = self.account_profiles.iter().position(|p| p.index == self.account_profile).unwrap_or(0);
    }

    /// First launch is done, signed in or not; it does not come back.
    pub fn end_onboarding(&mut self) {
        self.onboarding = false;
        self.seen_sign_in = true;
        self.settings_dirty = true;
        self.leave_account();
        self.go_home();
    }

    pub fn go_home(&mut self) {
        self.account_picking = false;
        self.profile_gate = false;
        self.pin_open = false;
        self.account_focus = 0;
        self.home_row = 0;
        self.home_col = 0;
        self.home_places.clear();
        self.focus_screen(Screen::Home);
    }

    /// Cards per line in "Who's watching?".
    pub fn picker_columns(&self) -> usize {
        self.account_profiles.len().clamp(1, 5)
    }

    fn handle_picker(&mut self, key: NavKey) -> AppAction {
        let last = self.account_profiles.len().saturating_sub(1);
        let cols = self.picker_columns();
        match key {
            NavKey::Left => self.account_focus = self.account_focus.saturating_sub(1),
            NavKey::Right => self.account_focus = (self.account_focus + 1).min(last),
            NavKey::Up if self.account_focus >= cols => self.account_focus -= cols,
            NavKey::Down if self.account_focus / cols < last / cols => self.account_focus = (self.account_focus + cols).min(last),
            NavKey::Select => match self.account_profiles.get(self.account_focus) {
                Some(p) if p.locked => {
                    self.pin_open = true;
                    self.pin.clear();
                    self.pin_note.clear();
                    self.pin_key = 0;
                }
                Some(_) => return AppAction::AccountPickProfile(self.account_focus),
                None => {}
            },
            NavKey::Back if !self.profile_gate => {
                self.account_picking = false;
                self.account_focus = 0;
            }
            NavKey::Back => return self.ask_exit(),
            _ => {}
        }
        AppAction::None
    }

    fn handle_pin(&mut self, key: NavKey) -> AppAction {
        let k = self.pin_key;
        match key {
            NavKey::Left if k % 3 > 0 && k != 10 => self.pin_key -= 1,
            NavKey::Right if k % 3 < 2 => self.pin_key += 1,
            NavKey::Up if k >= 3 => self.pin_key -= 3,
            NavKey::Down if k < 9 => self.pin_key = if k == 6 { 10 } else { k + 3 },
            NavKey::Select => {
                match PIN_KEYS[k] {
                    "" => {}
                    "DEL" => {
                        self.pin.pop();
                    }
                    d if self.pin.len() < PIN_LEN => self.pin.push_str(d),
                    _ => {}
                }
                if PIN_KEYS[k] != "DEL" && self.pin.len() == PIN_LEN {
                    return AppAction::AccountPin;
                }
            }
            NavKey::TracksShortcut => {
                self.pin.pop();
            }
            NavKey::Back => {
                if self.pin.pop().is_none() {
                    self.pin_open = false;
                }
            }
            _ => {}
        }
        AppAction::None
    }

    fn handle_account(&mut self, key: NavKey) -> AppAction {
        if self.account_picking {
            return if self.pin_open { self.handle_pin(key) } else { self.handle_picker(key) };
        }
        let buttons = self.account_buttons();
        let last = buttons.len() - 1;
        self.account_focus = self.account_focus.min(last);
        if !matches!(key, NavKey::Select) {
            self.account_confirm = false;
        }
        match key {
            NavKey::Left => self.account_focus = self.account_focus.saturating_sub(1),
            NavKey::Right => self.account_focus = (self.account_focus + 1).min(last),
            NavKey::Up if self.account_focus >= 2 => self.account_focus -= 2,
            NavKey::Down if self.account_focus + 2 <= last => self.account_focus += 2,
            NavKey::Back if self.onboarding => return self.ask_exit(),
            NavKey::Back => self.leave_account(),
            NavKey::Select => match buttons[self.account_focus] {
                AccountButton::Continue => self.end_onboarding(),
                AccountButton::Back => self.leave_account(),
                _ if self.account_busy => {}
                AccountButton::Refresh => return AppAction::AccountStart,
                AccountButton::Sync => return AppAction::AccountSync,
                AccountButton::Profiles => self.open_profile_picker(),
                AccountButton::SignOut => {
                    if self.account_confirm {
                        self.account_confirm = false;
                        return AppAction::AccountSignOut;
                    }
                    self.account_confirm = true;
                }
            },
            _ => {}
        }
        AppAction::None
    }

    /// Closing the app takes a second press, like the TV's "Confirm exit".
    /// The message on screen is the reminder that the first press counted.
    fn ask_exit(&mut self) -> AppAction {
        if self.toast == EXIT_TOAST {
            return AppAction::ExitApp;
        }
        self.toast = String::from(EXIT_TOAST);
        AppAction::None
    }

    fn open_sidebar(&mut self, idx: usize) {
        self.sidebar_focused = true;
        self.sidebar_idx = idx;
    }

    /// The title a row stands on.
    pub fn home_col_of(&self, row: usize) -> usize {
        if row == self.home_row {
            return self.home_col;
        }
        let key = self.home_rows.get(row).map_or("", |r| r.key.as_str());
        self.home_places.iter().find(|p| p.0 == key).map_or(0, |p| p.1).min(self.home_row_len(row).saturating_sub(1))
    }

    /// To another row: each one keeps its own place.
    fn home_go(&mut self, row: usize) {
        if row == self.home_row || row >= self.home_rows.len() {
            return;
        }
        let col = self.home_col_of(row);
        if let Some(key) = self.home_rows.get(self.home_row).map(|r| r.key.clone()) {
            self.home_places.retain(|p| p.0 != key);
            self.home_places.push((key, self.home_col));
        }
        self.home_row = row;
        self.home_col = col;
    }

    fn handle_home(&mut self, key: NavKey) -> AppAction {
        let row_len = self.home_row_len(self.home_row);
        match key {
            NavKey::Shift | NavKey::Submit => {}
            NavKey::Left => {
                if self.home_col == 0 {
                    self.open_sidebar(0);
                } else {
                    self.home_col -= 1;
                }
            }
            NavKey::Right => {
                if self.home_col + 1 < row_len {
                    self.home_col += 1;
                }
            }
            NavKey::Up => {
                self.home_go(self.home_row.saturating_sub(1));
            }
            NavKey::Down => {
                self.home_go(self.home_row + 1);
            }
            NavKey::Select if self.home_rows.is_empty() => {}
            NavKey::Select => {
                let idx = self.current_home_meta_idx();
                // An episode that is not out yet only has its page.
                let go_on = self.focused_watching().map_or(false, |e| e.can_mark(self.now * 1000));
                return if go_on { self.go_on(idx, false) } else { self.select_detail(idx) };
            }
            NavKey::PrevPage | NavKey::NextPage => {
                // Nuvio Modern home: L1/R1 jump rows like fast vertical paging.
                if key == NavKey::NextPage {
                    self.home_go(self.home_row + 1);
                } else {
                    self.home_go(self.home_row.saturating_sub(1));
                }
            }
            NavKey::Back => {
                self.open_sidebar(0);
            }
            NavKey::SearchShortcut => {
                self.focus_screen(Screen::Search);
            }
            NavKey::TracksShortcut => {}
        }
        AppAction::None
    }

    fn handle_discover(&mut self, key: NavKey) -> AppAction {
        if self.discover_open {
            let filter = self.discover_filter_idx;
            let count = self.discover_options(filter).len();
            match key {
                NavKey::Up => self.discover_option = self.discover_option.saturating_sub(1),
                NavKey::Down => self.discover_option = (self.discover_option + 1).min(count.saturating_sub(1)),
                NavKey::Select => {
                    self.discover_open = false;
                    if self.discover_option != self.discover_choice(filter) {
                        match filter {
                            0 => {
                                self.discover_type_filter = self.discover_option;
                                self.discover_select(0, 0);
                            }
                            1 => self.discover_select(self.discover_option, 0),
                            _ => self.discover_select(self.discover_catalog_idx, self.discover_option),
                        }
                    }
                }
                NavKey::Back | NavKey::Left | NavKey::Right => self.discover_open = false,
                _ => {}
            }
            return AppAction::None;
        }
        if self.discover_filter_focus {
            match key {
                NavKey::Left => {
                    if self.discover_filter_idx > 0 {
                        self.discover_filter_idx -= 1;
                    } else {
                        self.open_sidebar(1);
                    }
                }
                NavKey::Right => {
                    if self.discover_filter_idx < 2 {
                        self.discover_filter_idx += 1;
                    }
                }
                NavKey::Select => {
                    self.discover_open = true;
                    self.discover_option = self.discover_choice(self.discover_filter_idx);
                }
                NavKey::Down => {
                    self.discover_filter_focus = false;
                }
                NavKey::Back => self.open_sidebar(1),
                _ => {}
            }
            return AppAction::None;
        }
        let filtered = self.discover_filtered();
        let cols = self.discover_columns();
        match key {
            NavKey::Left => {
                if self.discover_idx % cols == 0 {
                    self.open_sidebar(1);
                } else {
                    self.discover_idx -= 1;
                }
            }
            // The next line is below, not to the right.
            NavKey::Right if self.discover_idx % cols == cols - 1 => {}
            NavKey::Right => {
                if self.discover_idx + 1 < filtered.len() {
                    self.discover_idx += 1;
                    if self.discover_near_end() {
                        return AppAction::LoadMoreDiscover;
                    }
                } else if self.discover_has_more && !self.discover_loading {
                    return AppAction::LoadMoreDiscover;
                }
            }
            NavKey::Up => {
                if self.discover_idx < cols {
                    self.discover_filter_focus = true;
                    self.discover_filter_idx = 0;
                } else {
                    self.discover_idx -= cols;
                }
            }
            NavKey::Down => {
                if self.discover_idx + cols < filtered.len() {
                    self.discover_idx += cols;
                    if self.discover_near_end() {
                        return AppAction::LoadMoreDiscover;
                    }
                } else if self.discover_has_more && !self.discover_loading {
                    return AppAction::LoadMoreDiscover;
                } else if self.discover_idx / cols < filtered.len().saturating_sub(1) / cols {
                    // The last line can be shorter than the one above it.
                    self.discover_idx = filtered.len() - 1;
                }
            }
            NavKey::Select => {
                if let Some(idx) = self.discover_current_meta() {
                    return self.select_detail(idx);
                }
            }
            NavKey::Back => self.open_sidebar(1),
            NavKey::PrevPage | NavKey::NextPage | NavKey::SearchShortcut | NavKey::TracksShortcut | NavKey::Shift | NavKey::Submit => {}
        }
        AppAction::None
    }

    fn submit_search(&mut self) -> AppAction {
        if self.search_query.trim().chars().count() < MIN_SEARCH_LEN {
            self.toast = String::from("Enter at least 2 characters");
            return AppAction::None;
        }
        match self.begin_search() {
            Some(q) => AppAction::SearchAddons(q),
            None => AppAction::None,
        }
    }

    pub fn shows_recent_searches(&self) -> bool {
        self.search_query.is_empty() && !self.recent_searches.is_empty()
    }

    fn handle_recent(&mut self, focus: usize, key: NavKey) -> AppAction {
        match key {
            NavKey::Left | NavKey::Back => self.recent_focus = None,
            NavKey::Up => self.recent_focus = Some(focus.saturating_sub(1)),
            NavKey::Down => self.recent_focus = Some((focus + 1).min(self.recent_searches.len())),
            NavKey::Select if focus == 0 => {
                self.recent_searches.clear();
                self.recent_focus = None;
                self.settings_dirty = true;
            }
            NavKey::Select => {
                self.search_query = self.recent_searches[focus - 1].clone();
                self.filter_search();
                return self.submit_search();
            }
            NavKey::TracksShortcut if focus > 0 => {
                self.recent_searches.remove(focus - 1);
                self.settings_dirty = true;
                self.recent_focus = if self.recent_searches.is_empty() { None } else { Some(focus.min(self.recent_searches.len())) };
            }
            _ => {}
        }
        AppAction::None
    }

    fn handle_search_results(&mut self, key: NavKey) -> AppAction {
        let rows = self.visible_search_rows();
        let at = match rows.iter().position(|&r| r == self.search_row) {
            Some(i) => i,
            None => {
                match key {
                    NavKey::Left => self.open_sidebar(2),
                    NavKey::Up | NavKey::Back | NavKey::Select => self.search_full = false,
                    _ => {}
                }
                return AppAction::None;
            }
        };
        self.search_moved = true;
        let row = &mut self.search_rows[rows[at]];
        match key {
            NavKey::Left if row.col == 0 => self.open_sidebar(2),
            NavKey::Left => row.col -= 1,
            NavKey::Right => row.col = (row.col + 1).min(row.indices.len() - 1),
            NavKey::Up if at == 0 => self.search_full = false,
            NavKey::Up | NavKey::PrevPage => self.search_row = rows[at.saturating_sub(1)],
            NavKey::Down | NavKey::NextPage => self.search_row = rows[(at + 1).min(rows.len() - 1)],
            // Back goes to the first card, then to the text field.
            NavKey::Back if row.col > 0 => row.col = 0,
            NavKey::Back => self.search_full = false,
            NavKey::Select => {
                let idx = row.indices[row.col];
                return self.select_detail(idx);
            }
            NavKey::SearchShortcut | NavKey::TracksShortcut | NavKey::Shift | NavKey::Submit => {}
        }
        AppAction::None
    }

    fn handle_search(&mut self, key: NavKey) -> AppAction {
        if self.search_full {
            return self.handle_search_results(key);
        }
        if let Some(focus) = self.recent_focus {
            return self.handle_recent(focus, key);
        }
        let cols = KB_COLS;
        let (first, last) = kb_span(SEARCH_KB, self.search_kb_idx);
        match key {
            NavKey::Right if last % cols == cols - 1 && self.shows_recent_searches() => {
                self.recent_focus = Some(1);
            }
            NavKey::Left => {
                if first % cols == 0 {
                    self.open_sidebar(2);
                } else {
                    self.search_kb_idx = first - 1;
                }
            }
            NavKey::Right => {
                if last % cols != cols - 1 {
                    self.search_kb_idx = last + 1;
                }
            }
            NavKey::Up => {
                if self.search_kb_idx >= cols {
                    self.search_kb_idx -= cols;
                }
            }
            NavKey::Down => {
                self.search_kb_idx = kb_down(self.search_kb_idx, SEARCH_KB.len());
            }
            NavKey::Select => {
                let k = SEARCH_KB[self.search_kb_idx];
                match k {
                    "SPC" => {
                        if self.search_query.len() < 48 {
                            self.search_query.push(' ');
                        }
                    }
                    "DEL" => {
                        self.search_query.pop();
                    }
                    "CLR" => {
                        self.search_query.clear();
                    }
                    "GO" => return self.submit_search(),
                    ch => {
                        if self.search_query.len() < 48 {
                            self.search_query.push_str(ch);
                        }
                    }
                }
                self.filter_search();
            }
            NavKey::NextPage => {
                if let Some(&idx) = self.search_results.first() {
                    return self.select_detail(idx);
                }
            }
            NavKey::Back => self.open_sidebar(2),
            // The buttons of the console's own keyboard.
            NavKey::Submit => return self.submit_search(),
            NavKey::SearchShortcut => {
                if self.search_query.len() < 48 {
                    self.search_query.push(' ');
                }
                self.filter_search();
            }
            NavKey::TracksShortcut => {
                self.search_query.pop();
                self.filter_search();
            }
            NavKey::PrevPage | NavKey::Shift => {}
        }
        AppAction::None
    }

    pub fn detail_scroll_for(&self, section: DetailSection) -> usize {
        let is_series = self
            .current_detail_meta()
            .map(|m| m.media_type == MediaType::Series)
            .unwrap_or(false);
        let page = crate::gfx::canvas(self.menu_zoom()).1;
        match section {
            DetailSection::Hero => 0,
            DetailSection::Seasons => page - 80,
            DetailSection::Tabs | DetailSection::Cast | DetailSection::MoreLike if is_series => page + 640,
            _ => page,
        }
    }

    fn handle_detail(&mut self, key: NavKey) -> AppAction {
        let meta = match self.current_detail_meta() {
            Some(m) => m.clone(),
            None => return AppAction::None,
        };
        let is_series = meta.media_type == MediaType::Series;
        let cast_len = self.cast_list().len();
        let tabs = self.detail_tabs();
        let has_tabs = !tabs.is_empty();
        if key == NavKey::SearchShortcut {
            self.focus_screen(Screen::Search);
            return AppAction::None;
        }
        if key == NavKey::Back {
            let prev = self.previous_screen;
            self.screen = if matches!(prev, Screen::Detail | Screen::Streams) || (prev == Screen::Person && self.people.is_empty()) {
                Screen::Home
            } else {
                prev
            };
            self.sidebar_idx = SidebarItem::screen_index(self.screen);
            // Left before everything about the person was there.
            if self.screen == Screen::Person && self.person().map_or(false, |p| p.wait != 0) {
                return AppAction::LoadPerson;
            }
            return AppAction::None;
        }
        // L1 and R1 change between Cast and More Like This from anywhere in them.
        let on_tabs = self.detail_section == DetailSection::Tabs;
        let in_tabs = on_tabs || matches!(self.detail_section, DetailSection::Cast | DetailSection::MoreLike);
        let page = matches!(key, NavKey::PrevPage | NavKey::NextPage);
        if in_tabs && (page || (on_tabs && matches!(key, NavKey::Left | NavKey::Right))) {
            let to = if page { 1 - self.current_tab() } else { (key == NavKey::Right) as usize };
            if tabs.contains(&to) {
                self.detail_tab = to;
                if !on_tabs {
                    self.detail_section = if to == 0 { DetailSection::Cast } else { DetailSection::MoreLike };
                }
            }
            return AppAction::None;
        }
        match self.detail_section {
            DetailSection::Tabs => match key {
                NavKey::Up => {
                    self.detail_section = if is_series { DetailSection::Episodes } else { DetailSection::Hero };
                    self.detail_scroll = self.detail_scroll_for(self.detail_section);
                }
                NavKey::Down | NavKey::Select => {
                    self.detail_tab = self.current_tab();
                    self.detail_section = if self.detail_tab == 0 { DetailSection::Cast } else { DetailSection::MoreLike };
                }
                _ => {}
            },
            DetailSection::Hero => match key {
                NavKey::Left => {
                    self.detail_action_idx = self.detail_action_idx.saturating_sub(1);
                }
                NavKey::Right => {
                    if self.detail_action_idx + 1 < self.detail_action_count() {
                        self.detail_action_idx += 1;
                    }
                }
                NavKey::Down => {
                    if is_series {
                        self.detail_section = DetailSection::Seasons;
                    } else if has_tabs {
                        self.detail_section = DetailSection::Tabs;
                    }
                    self.detail_scroll = self.detail_scroll_for(self.detail_section);
                }
                NavKey::Select => match self.detail_action_idx {
                    0 => return self.start_streams(),
                    1 => {
                        self.toggle_library();
                    }
                    _ => return AppAction::PlayTrailer,
                },
                NavKey::Up => {}
                NavKey::PrevPage | NavKey::NextPage | NavKey::TracksShortcut | NavKey::Back | NavKey::SearchShortcut | NavKey::Shift | NavKey::Submit => {}
            },
            DetailSection::Seasons => match key {
                NavKey::Left => {
                    let seasons = meta.seasons();
                    if let Some(pos) = seasons.iter().position(|&s| s == self.detail_season) {
                        if pos > 0 {
                            self.detail_season = seasons[pos - 1];
                            self.detail_episode_idx = 0;
                        }
                    }
                }
                NavKey::Right => {
                    let seasons = meta.seasons();
                    if let Some(pos) = seasons.iter().position(|&s| s == self.detail_season) {
                        if pos + 1 < seasons.len() {
                            self.detail_season = seasons[pos + 1];
                            self.detail_episode_idx = 0;
                        }
                    }
                }
                NavKey::Down | NavKey::Select => {
                    self.detail_section = DetailSection::Episodes;
                    self.detail_scroll = self.detail_scroll_for(self.detail_section);
                }
                NavKey::Up => {
                    self.detail_section = DetailSection::Hero;
                    self.detail_scroll = 0;
                }
                _ => {}
            },
            DetailSection::Episodes => {
                let eps = meta.episodes_in_season(self.detail_season);
                match key {
                    NavKey::Left => {
                        if self.detail_episode_idx > 0 {
                            self.detail_episode_idx -= 1;
                        }
                    }
                    NavKey::Right => {
                        if self.detail_episode_idx + 1 < eps.len() {
                            self.detail_episode_idx += 1;
                        }
                    }
                    NavKey::Up => {
                        self.detail_section = DetailSection::Seasons;
                        self.detail_scroll = self.detail_scroll_for(self.detail_section);
                    }
                    NavKey::Down => {
                        if has_tabs {
                            self.detail_section = DetailSection::Tabs;
                            self.detail_scroll = self.detail_scroll_for(self.detail_section);
                        }
                    }
                    NavKey::Select => return self.start_streams(),
                    _ => {}
                }
            }
            DetailSection::Cast => {
                match key {
                    NavKey::Left => {
                        self.detail_cast_idx = self.detail_cast_idx.saturating_sub(1);
                    }
                    NavKey::Right => {
                        if self.detail_cast_idx + 1 < cast_len {
                            self.detail_cast_idx += 1;
                        }
                    }
                    NavKey::Up => self.detail_section = DetailSection::Tabs,
                    NavKey::Select => return self.open_person(),
                    _ => {}
                }
            }
            DetailSection::MoreLike => {
                let sim = self.similar_indices();
                match key {
                    NavKey::Left => {
                        self.detail_more_idx = self.detail_more_idx.saturating_sub(1);
                    }
                    NavKey::Right => {
                        if self.detail_more_idx + 1 < sim.len() {
                            self.detail_more_idx += 1;
                        }
                    }
                    NavKey::Up => self.detail_section = DetailSection::Tabs,
                    NavKey::Select => {
                        if let Some(&mi) = sim.get(self.detail_more_idx) {
                            return self.select_detail(mi);
                        }
                    }
                    NavKey::Down => {}
                    _ => {}
                }
            }
        }
        AppAction::None
    }

    fn handle_streams(&mut self, key: NavKey) -> AppAction {
        if let Some(at) = self.sort_menu {
            match key {
                NavKey::Up => self.sort_menu = Some(at.saturating_sub(1)),
                NavKey::Down => self.sort_menu = Some((at + 1).min(SortOrder::ALL.len() - 1)),
                NavKey::Select => {
                    self.sort_menu = None;
                    self.sort_by(SortOrder::ALL[at.min(SortOrder::ALL.len() - 1)]);
                }
                NavKey::Back | NavKey::SearchShortcut => self.sort_menu = None,
                _ => {}
            }
            return AppAction::None;
        }
        if key == NavKey::Back {
            self.start_over = false;
            self.auto_source = false;
            self.screen = Screen::Detail;
            self.sidebar_idx = 0;
            if core::mem::take(&mut self.from_card) {
                // A film goes back to Home, a show to its page, which was not loaded yet.
                if self.current_detail_meta().map_or(false, |m| m.media_type == MediaType::Series) {
                    return AppAction::LoadDetailMeta;
                }
                self.screen = Screen::Home;
            }
            return AppAction::None;
        }
        if key == NavKey::SearchShortcut {
            if !self.streams.is_empty() {
                self.sort_menu = SortOrder::ALL.iter().position(|&o| o == self.sort_order);
            }
            return AppAction::None;
        }
        if key == NavKey::TracksShortcut {
            return self.start_streams();
        }
        if key == NavKey::Select {
            let filtered = self.filtered_stream_indices();
            if let Some(&real_idx) = filtered.get(self.stream_idx) {
                return AppAction::PlayStream(real_idx);
            }
            return AppAction::None;
        }
        let sources = self.unique_stream_sources();
        let filtered = self.filtered_stream_indices();
        match key {
            NavKey::Up => {
                self.stream_idx = self.stream_idx.saturating_sub(1);
            }
            NavKey::Down => {
                if self.stream_idx + 1 < filtered.len() {
                    self.stream_idx += 1;
                }
            }
            NavKey::Left | NavKey::PrevPage => {
                if self.stream_filter_idx > 0 {
                    self.stream_filter_idx -= 1;
                    self.stream_idx = 0;
                }
            }
            NavKey::Right | NavKey::NextPage => {
                if self.stream_filter_idx < sources.len() {
                    self.stream_filter_idx += 1;
                    self.stream_idx = 0;
                }
            }
            NavKey::Back | NavKey::SearchShortcut | NavKey::TracksShortcut | NavKey::Select | NavKey::Shift | NavKey::Submit => {}
        }
        AppAction::None
    }

    fn handle_addons(&mut self, key: NavKey) -> AppAction {
        if self.addon_input_mode {
            return self.handle_addon_input(key);
        }
        let at = self.addons_focus.checked_sub(1).filter(|&i| i < self.addons.len());
        match key {
            NavKey::Shift | NavKey::Submit | NavKey::Right => {}
            NavKey::Up => {
                self.addons_focus = self.addons_focus.saturating_sub(1);
            }
            NavKey::Down => {
                self.addons_focus = (self.addons_focus + 1).min(self.addons.len());
            }
            NavKey::Select => {
                if let Some(i) = at {
                    return AppAction::ToggleAddon(i);
                } else {
                    self.addon_input_mode = true;
                    self.addon_url_input.clear();
                    self.addon_kb_idx = KB_START;
                    self.addon_shift = ShiftState::Off;
                }
            }
            NavKey::TracksShortcut => {
                if let Some(i) = at {
                    return AppAction::RemoveAddon(i);
                }
            }
            NavKey::PrevPage | NavKey::NextPage => {
                return AppAction::RefreshAddons;
            }
            NavKey::Left | NavKey::Back => self.back_to_settings(),
            NavKey::SearchShortcut => self.focus_screen(Screen::Search),
        }
        AppAction::None
    }

    fn handle_addon_input(&mut self, key: NavKey) -> AppAction {
        let cols = KB_COLS;
        let (first, last) = kb_span(URL_KB, self.addon_kb_idx);
        match key {
            NavKey::Left => {
                if first % cols != 0 {
                    self.addon_kb_idx = first - 1;
                }
            }
            NavKey::Right => {
                if last % cols != cols - 1 {
                    self.addon_kb_idx = last + 1;
                }
            }
            NavKey::Up => {
                if self.addon_kb_idx >= cols {
                    self.addon_kb_idx -= cols;
                }
            }
            NavKey::Down => {
                self.addon_kb_idx = kb_down(self.addon_kb_idx, URL_KB.len());
            }
            NavKey::Select => {
                let k = URL_KB[self.addon_kb_idx.min(URL_KB.len() - 1)];
                match k {
                    "GO" => return self.submit_addon_url(),
                    "DEL" => {
                        self.addon_url_input.pop();
                    }
                    "CLR" => {
                        self.addon_url_input.clear();
                    }
                    "SHIFT" => self.cycle_shift(),
                    ch => {
                        if self.addon_url_input.len() < 1500 {
                            if self.addon_shift == ShiftState::Off {
                                self.addon_url_input.push_str(ch);
                            } else {
                                self.addon_url_input.push_str(&ch.to_ascii_uppercase());
                            }
                        }
                        let letter = ch.as_bytes().first().map_or(false, |b| b.is_ascii_alphabetic());
                        if letter && self.addon_shift == ShiftState::Once {
                            self.addon_shift = ShiftState::Off;
                        }
                    }
                }
            }
            NavKey::Back => {
                self.addon_input_mode = false;
                self.addon_url_input.clear();
            }
            NavKey::TracksShortcut => {
                self.addon_url_input.pop();
            }
            NavKey::Shift => self.cycle_shift(),
            NavKey::Submit => return self.submit_addon_url(),
            _ => {}
        }
        AppAction::None
    }

    fn submit_addon_url(&mut self) -> AppAction {
        let url = String::from(self.addon_url_input.trim());
        if url.is_empty() {
            return AppAction::None;
        }
        self.status_line = String::from("Fetching add-on manifest...");
        AppAction::AddAddonSubmit(url)
    }

    /// A keyboard is open: Triangle, Square, L2 and R2 type.
    pub fn typing(&self) -> bool {
        !self.sidebar_focused
            && ((self.screen == Screen::Search && !self.search_full && self.recent_focus.is_none())
                || (self.screen == Screen::Addons && self.addon_input_mode))
    }

    /// Off -> next letter -> caps lock -> off.
    fn cycle_shift(&mut self) {
        self.addon_shift = match self.addon_shift {
            ShiftState::Off => ShiftState::Once,
            ShiftState::Once => ShiftState::Lock,
            ShiftState::Lock => ShiftState::Off,
        };
    }

    fn handle_debrid_dialog(&mut self, key: NavKey) -> AppAction {
        match key {
            NavKey::Back => {
                self.debrid_dialog = false;
                self.debrid_auth = None;
                self.debrid_message.clear();
            }
            NavKey::Select if self.debrid_connected => {
                self.debrid_dialog = false;
                return AppAction::DebridDisconnect;
            }
            NavKey::Select if self.debrid_auth.is_none() => {
                self.debrid_message = String::from("Starting secure sign-in...");
                return AppAction::DebridConnect;
            }
            _ => {}
        }
        AppAction::None
    }

    fn handle_files(&mut self, key: NavKey) -> AppAction {
        let f = &mut self.files;
        let last = f.items.len().saturating_sub(1);
        let on_dir = f.items.get(f.idx).map(|i| i.dir);
        match key {
            NavKey::Up => f.idx = f.idx.saturating_sub(1),
            NavKey::Down => f.idx = (f.idx + 1).min(last),
            NavKey::PrevPage => f.idx = f.idx.saturating_sub(6),
            NavKey::NextPage => f.idx = (f.idx + 6).min(last),
            NavKey::Select | NavKey::Right if on_dir == Some(true) => f.enter(),
            NavKey::Select if on_dir == Some(false) => return AppAction::PlayFile(f.idx, false),
            NavKey::Select if !f.loading => f.reload(),
            NavKey::TracksShortcut if on_dir == Some(false) => return AppAction::PlayFile(f.idx, true),
            NavKey::Back => {
                if !f.leave() {
                    self.back_to_settings();
                }
            }
            NavKey::Left => self.back_to_settings(),
            NavKey::SearchShortcut => self.focus_screen(Screen::Search),
            _ => {}
        }
        AppAction::None
    }

    fn handle_usenet(&mut self, key: NavKey) -> AppAction {
        match key {
            NavKey::Left | NavKey::Back => {
                self.back_to_settings();
            }
            NavKey::Up => self.usenet_focus = self.usenet_focus.saturating_sub(1),
            NavKey::Down => self.usenet_focus = (self.usenet_focus + 1).min(6),
            NavKey::Select | NavKey::Right => match self.usenet_focus {
                1 => self.usenet_cfg.toggle_tls(),
                2 => self.usenet_cfg.cycle_conns(),
                5 => {
                    self.status_line = String::from("Probing NNTP handshake...");
                    return AppAction::ProbeUsenet;
                }
                6 => {
                    self.status_line = String::from("Reloading /data/usenet/config.json...");
                    return AppAction::ReloadUsenet;
                }
                _ => {
                    self.status_line = String::from("NNTP credentials are configured in /data/usenet/config.json");
                }
            },
            NavKey::SearchShortcut => self.focus_screen(Screen::Search),
            _ => {}
        }
        AppAction::None
    }

    /// The tabs that have something in them.
    pub fn settings_categories(&self) -> Vec<SettingsCategory> {
        SettingsCategory::ALL.iter().copied().filter(|&c| c != SettingsCategory::Profiles || self.account_signed_in).collect()
    }

    /// Signed out: the Profiles tab is gone.
    fn check_settings_category(&mut self) {
        if !self.settings_categories().contains(&self.settings_category) {
            self.settings_category = SettingsCategory::Account;
            self.settings_focus = 0;
        }
    }

    pub fn section_open(&self, part: Section) -> bool {
        self.settings_open & (1 << part as u16) != 0
    }

    pub fn settings_rows(&self) -> Vec<SettingRow> {
        use SettingsCategory as Cat;
        use SettingId as Id;
        use SettingKind::*;
        let row = |id, kind, title, subtitle, value| SettingRow { id, kind, title, subtitle, value };
        let none = String::new;
        match self.settings_category {
            Cat::Account => {
                let mut rows = alloc::vec![row(
                    Id::Account,
                    Action,
                    if self.account_signed_in { "Nuvio account" } else { "Sign In with QR" },
                    "Brings the add-ons from your TV to this PS5",
                    String::from(if self.account_signed_in { self.account_email.as_str() } else { "Not signed in" }),
                )];
                if self.account_signed_in {
                    rows.push(row(Id::SyncNow, Action, "Sync now", "Get add-on changes made on another device", String::from(if self.account_busy { "Syncing..." } else { "" })));
                    rows.push(row(Id::Share, Toggle(self.share), "Sync changes to your account", "Shows what you watch and save here in your other Nuvio apps", none()));
                    if self.share && !self.outbox.ops.is_empty() {
                        rows.push(row(Id::Info, Info, "Waiting to be sent", "Goes out by itself when Nuvio can be reached", format!("{}", self.outbox.ops.len())));
                    }
                    rows.push(row(Id::Info, Info, "Synced add-ons", "Changes on this PS5 stay on this PS5", format!("{}", self.account_addons)));
                }
                rows
            }
            Cat::Profiles if self.account_signed_in => alloc::vec![
                    row(Id::SwitchProfile, Action, "Switch profile", "Each profile has its own add-ons and Continue Watching", if self.account_profile_name.is_empty() { String::from("Not chosen") } else { self.account_profile_name.clone() }),
                ],
            Cat::Profiles => Vec::new(),
            Cat::Appearance => alloc::vec![
                    row(Id::Theme, Choice, "App Theme", "Accent and surface palette for the whole app", String::from(self.theme.label())),
                    row(Id::Amoled, Toggle(self.oled_true_black), "AMOLED black", "Use pure #000000 surfaces", none()),
                    row(Id::MenuSounds, Choice, "Menu sounds", "Short sounds when you move, select or go back. Never during a video", String::from(MENU_SOUNDS[self.menu_sounds % MENU_SOUNDS.len()].0)),
                ],
            Cat::Layout => alloc::vec![
                    row(Id::Info, Info, "Home layout", "Large hero with poster rows", String::from("Modern")),
                    row(Id::Info, Info, "Poster card size", "Width and height at 1080p", String::from("126 x 189 dp")),
                    row(Id::MenuSize, Choice, "Menu size", "Text, posters and buttons in the menus", String::from(MENU_SIZES[self.menu_size % MENU_SIZES.len()].0)),
                    row(Id::SourceText, Toggle(self.source_text), "Add-on's own source text", "Shows sources the way the add-on writes them, with flags for sound and subtitles", none()),
                ],
            Cat::ContentDiscovery => alloc::vec![
                    row(Id::OpenAddons, Action, "Add-ons", "Manage Stremio add-ons and catalogs", none()),
                    row(Id::OpenFiles, Action, "USB drive", "Play films from a drive in exFAT or FAT32 format", none()),
                ],
            Cat::Playback => {
                let mut rows = Vec::new();
                for part in Section::ALL {
                    let open = self.section_open(part);
                    let summary = if open { String::new() } else { self.section_summary(part) };
                    rows.push(row(Id::Section(part), Header(open), part.title(), "", summary));
                    if open {
                        rows.extend(self.section_rows(part));
                    }
                }
                rows
            }
            Cat::Integrations => alloc::vec![
                    row(Id::TorBox, Action, "TorBox", "Play cached torrent sources from your add-ons", String::from(if self.debrid_connected { "Connected" } else { "Not connected" })),
                    row(Id::ResolveLinks, Toggle(self.debrid_resolve), "Resolve playable links", "Ask TorBox for a link when a source needs it. May add the item to TorBox", none()),
                    row(Id::OpenUsenet, Action, "Usenet streaming", "Provider, indexers and connection test", none()),
                ],
            Cat::Advanced => alloc::vec![
                    row(Id::MenuSharp, Toggle(self.menu_sharp), "Sharper menus", "Clearer text and edges on a 4K TV", none()),
                    row(Id::GpuMenus, Toggle(self.gpu_menus), "4K menus (experimental)", "The graphics chip draws the menus, sharp on a 4K TV. Turn it off if something looks wrong", none()),
                    row(Id::Info, Info, "Image cache", "Posters and backdrops, cleaned automatically", String::from("Automatic")),
                    row(Id::Info, Info, "Diagnostics", "App and player log", String::from("/data/nuvio-rs/nuvio-rs.log")),
                ],
            Cat::About => alloc::vec![
                match self.newer_version() {
                    Some(v) => row(Id::Update, Action, "Version", "An update is available. Press Cross to install it", format!("v{} (new: v{})", VERSION, v)),
                    None => row(Id::Info, Info, "Version", "Native PS5 client", format!("v{}", VERSION)),
                },
                row(Id::UpdateNotice, Toggle(self.update_on), "Tell me about updates", "Asks GitHub for the newest version once a day. Sends nothing about you", none()),
                row(Id::Info, Info, "Report a problem", "Send your firmware and /data/nuvio-rs/nuvio-rs.log, no other files", String::from("github.com/mutexfs/nuvio-rs-ps5")),
                row(Id::Info, Info, "Title ID", "PS5 application", String::from("PPSA98787")),
                row(Id::Info, Info, "Renderer", "Inter font and GPU video output", String::from(if crate::gpu_ui::in_4k() { "4K UI, 4K HDR player" } else { "1080p UI, 4K HDR player" })),
            ],
        }
    }

    fn section_rows(&self, part: Section) -> Vec<SettingRow> {
        use SettingId as Id;
        use SettingKind::*;
        let row = |id, kind, title, subtitle, value| SettingRow { id, kind, title, subtitle, value };
        let none = String::new;
        let lang = |idx: usize, unset: &str| {
            String::from(if idx == 0 { unset } else { LANGUAGES[(idx - 1) % LANGUAGES.len()].0 })
        };
        match part {
            Section::StreamSelection => alloc::vec![
                    row(Id::Sort, Choice, "Default stream sort", "Order of the source list", String::from(self.sort_order.label())),
                    row(Id::SourceRange, Choice, "Sources to show", "The list still shows everything when nothing fits", String::from(SOURCE_RANGES[self.source_range % SOURCE_RANGES.len()])),
                    row(Id::PreferDv, Toggle(self.settings_prefer_dv), "Prefer Dolby Vision", "List Dolby Vision sources first", none()),
                    row(Id::StartLast, Toggle(self.settings_start_last), "Start the last source", "Play on a title page uses the last source. Circle stops it", none()),
                    row(Id::CwStartLast, Toggle(self.settings_cw_start_last), "Reuse last source in Continue Watching", "Turn off to choose a source each time", none()),
                    row(Id::NextSource, Toggle(self.settings_next_source), "Try the next source", "Tries up to four more when a source does not start", none()),
                ],
            Section::UpNext => alloc::vec![
                    row(Id::AutoplayNext, Toggle(self.settings_autoplay), "Autoplay next episode", "Start the next episode when one ends", none()),
                ],
            Section::SkipSegments => alloc::vec![
                    row(Id::SkipIntro, Toggle(self.settings_skip), "Skip Intro", "A button to skip intros, recaps and credits. Asks introdb.app by title", none()),
                ],
            Section::PlayerInterface => alloc::vec![
                    row(Id::PlayerSize, Choice, "Player size", "Title, times and buttons during a video", String::from(PLAYER_SIZES[self.player_size % PLAYER_SIZES.len()].0)),
                    row(Id::Previews, Choice, "Scrubbing previews", PREVIEWS[self.previews % PREVIEWS.len()].1, String::from(PREVIEWS[self.previews % PREVIEWS.len()].0)),
                    row(Id::StatsLine, Toggle(self.stats_line), "Playback stats", "One line at the top of a video: dropped pictures (not after a jump or a wait), bitrate, speed, buffer. Also in the player under Info", none()),
                ],
            Section::Audio => alloc::vec![
                    row(Id::AudioLang, Choice, "Preferred audio language", "Used when the file has a matching track", lang(self.settings_audio_lang, "File default")),
                    row(Id::AudioOutput, Choice, "Sound output", AUDIO_OUTPUTS[self.audio_output % AUDIO_OUTPUTS.len()].1, String::from(AUDIO_OUTPUTS[self.audio_output % AUDIO_OUTPUTS.len()].0)),
                    row(Id::AudioDelay, Slider, "Receiver delay", "Raise it when the sound comes later than the picture. Not used for stereo", format!("{} ms", self.audio_delay * AUDIO_DELAY_STEP_MS)),
                ],
            Section::Subtitles => {
                let mut rows = alloc::vec![
                    row(Id::SubLang, Choice, "Preferred subtitle language", "Turns on matching subtitles when playback starts", lang(self.settings_sub_lang, "Off")),
                    row(Id::AutoSync, Toggle(self.auto_sync), "Auto sync subtitles", "Add-on subtitles take over the timing of the subtitles inside the video", none()),
                ];
                if self.auto_sync {
                    rows.push(row(Id::SyncTolerance, Choice, "Auto sync tolerance", "Keeps the timing when it is off by this much or less", match crate::autosync::TOLERANCES[self.sync_tolerance % crate::autosync::TOLERANCES.len()] {
                        0 => String::from("Off"),
                        n => format!("{} ms", n),
                    }));
                }
                rows.extend(self.look_rows());
                rows
            }
            Section::Video => {
                let mut rows = alloc::vec![
                    row(Id::Hdr, Choice, "Picture output", if self.settings_hdr != self.hdr_started { "Restart Nuvio to finish the change" } else if self.settings_hdr { "For a TV without HDR choose SDR only. HDR films are then converted" } else { "HDR films are converted. If the TV stays in HDR, set HDR on the PS5 to On When Supported" }, String::from(if self.settings_hdr { "HDR" } else { "SDR only" })),
                    row(Id::HdrPeak, Choice, "TV brightness", "Fits bright scenes to what your TV can show, per scene with Dolby Vision. Auto leaves it to the TV", match HDR_PEAKS[self.hdr_peak % HDR_PEAKS.len()] {
                    0 => String::from("Auto"),
                    n => format!("{} nits", n),
                }),
                ];
                if self.settings_hdr != self.hdr_started {
                    rows.insert(1, row(Id::Restart, Action, "Restart Nuvio", "Nuvio closes and opens again by itself", none()));
                }
                rows
            }
            Section::BufferNetwork => alloc::vec![
                    row(Id::Connections, Slider, "Parallel connections", "For web and TorBox links. Raise it if you see buffering on fast internet", format!("{}", self.net_conns)),
                    row(Id::BufferSize, Slider, "Playback buffer", "Video kept in memory. Bigger helps large 4K files", format!("{} MB", self.buffer_mb())),
                    row(Id::StartBuffer, Slider, "Buffer before playing", "Fills up first, then starts. Long waits need a bigger buffer", match self.start_buffer_sec() {
                    0 => String::from("Off"),
                    n => format!("{} s", n),
                }),
                    row(Id::ResetNetwork, Action, "Reset to default", "4 connections, 32 MB, no wait", none()),
                    row(Id::Info, Info, "Streaming service", "Local proxy that downloads links", String::from(if self.streambuf_ok { "Running" } else { "Not running" })),
                    row(Id::Info, Info, "Usenet connections", "Set in the Usenet service", format!("{}", self.usenet_health.conns)),
                ],
        }
    }

    /// The main values of a closed section.
    fn section_summary(&self, part: Section) -> String {
        let rows = self.section_rows(part);
        let value = |id: SettingId| rows.iter().find(|r| r.id == id).map_or("", |r| r.value.as_str());
        let on = |on: bool| if on { "On" } else { "Off" };
        match part {
            Section::StreamSelection => format!("{}  \u{b7}  {}", value(SettingId::Sort), value(SettingId::SourceRange)),
            Section::UpNext => format!("Autoplay next episode: {}", on(self.settings_autoplay)),
            Section::SkipSegments => format!("Skip Intro: {}", on(self.settings_skip)),
            Section::PlayerInterface => format!("Player size: {}  \u{b7}  Previews: {}", value(SettingId::PlayerSize), value(SettingId::Previews)),
            Section::Audio => format!("{}  \u{b7}  {}", value(SettingId::AudioLang), value(SettingId::AudioOutput)),
            Section::Subtitles => format!("{}  \u{b7}  {}", value(SettingId::SubLang), value(SettingId::SubSize)),
            Section::Video if self.settings_hdr != self.hdr_started => String::from("Restart Nuvio to finish the change"),
            Section::Video => format!("{}  \u{b7}  Brightness: {}", value(SettingId::Hdr), value(SettingId::HdrPeak)),
            Section::BufferNetwork => format!("{} connections  \u{b7}  {} buffer", value(SettingId::Connections), value(SettingId::BufferSize)),
        }
    }

    /// Goes to the tab of a setting, opens its section and puts the focus on it.
    #[allow(dead_code)] // for the tests
    pub fn open_setting(&mut self, id: SettingId) -> bool {
        let (category, open) = (self.settings_category, self.settings_open);
        for c in self.settings_categories() {
            self.settings_category = c;
            for part in core::iter::once(None).chain(Section::ALL.iter().copied().map(Some)) {
                self.settings_open = open | part.map_or(0, |p| 1 << p as u16);
                if let Some(at) = self.settings_rows().iter().position(|r| r.id == id) {
                    self.settings_focus = at;
                    return true;
                }
            }
        }
        (self.settings_category, self.settings_open) = (category, open);
        false
    }

    pub fn focused_setting(&self) -> Option<SettingRow> {
        self.settings_rows().into_iter().nth(self.settings_focus)
    }

    /// Font, size and so on: the same list as in the player.
    fn look_rows(&self) -> Vec<SettingRow> {
        use crate::panel::Control;
        let mut rows = Vec::new();
        for c in self.sub_look.controls() {
            let id = match c {
                Control::Size => SettingId::SubSize,
                Control::Color => SettingId::SubColor,
                Control::Background => SettingId::SubBox,
                Control::Shadow => SettingId::SubShadow,
                Control::Font => SettingId::SubFont,
                Control::Reset => SettingId::SubReset,
                _ => SettingId::Look(c),
            };
            let (title, about) = c.setting();
            let (kind, value) = match c {
                Control::Font => (SettingKind::Choice, crate::panel::font_name(&self.sub_font)),
                Control::Reset => (SettingKind::Action, String::new()),
                _ => (if c.slider() { SettingKind::Slider } else { SettingKind::Choice }, self.sub_look.value(c)),
            };
            rows.push(SettingRow { id, kind, title, subtitle: about, value });
        }
        rows
    }

    fn change_look(&mut self, c: crate::panel::Control, up: bool) {
        let mut look = self.sub_look;
        look.change(c, if up { 1 } else { -1 });
        self.set_subtitle_look(look);
    }

    pub fn subtitle_look(&self) -> crate::panel::Look {
        self.sub_look
    }

    pub fn set_subtitle_look(&mut self, look: crate::panel::Look) {
        self.sub_look = look;
        self.sub_style = look.style();
    }

    pub fn buffer_mb(&self) -> u16 {
        BUFFER_SIZES_MB[self.buffer_idx.min(BUFFER_SIZES_MB.len() - 1)]
    }

    pub fn start_buffer_sec(&self) -> u8 {
        START_BUFFER_SEC[self.start_buffer_idx.min(START_BUFFER_SEC.len() - 1)]
    }

    fn adjust_slider(&mut self, id: SettingId, up: bool) {
        let step = |v: usize, len: usize| if up { (v + 1).min(len - 1) } else { v.saturating_sub(1) };
        match id {
            SettingId::Connections => self.net_conns = step(self.net_conns.max(1) as usize - 1, MAX_CONNS as usize) as u8 + 1,
            SettingId::SubSize | SettingId::SubBox | SettingId::SubShadow | SettingId::Look(_) => {
                if let Some(c) = look_control(id) {
                    self.change_look(c, up);
                }
            }
            SettingId::AudioDelay => self.audio_delay = step(self.audio_delay, 16),
            SettingId::BufferSize => self.buffer_idx = step(self.buffer_idx, BUFFER_SIZES_MB.len()),
            SettingId::StartBuffer => self.start_buffer_idx = step(self.start_buffer_idx, START_BUFFER_SEC.len()),
            _ => return,
        }
        self.settings_dirty = true;
    }

    fn handle_settings(&mut self, key: NavKey) -> AppAction {
        let row = self.focused_setting();
        let slider = row.as_ref().map_or(false, |r| r.kind == SettingKind::Slider);
        match key {
            NavKey::Shift | NavKey::Submit => {}
            NavKey::Left | NavKey::Right if slider => {
                if let Some(r) = row {
                    self.adjust_slider(r.id, key == NavKey::Right);
                }
            }
            NavKey::Left | NavKey::Back => self.open_sidebar(4),
            NavKey::Up => self.settings_focus = self.settings_focus.saturating_sub(1),
            NavKey::Down => {
                let max = self.settings_rows().len().saturating_sub(1);
                self.settings_focus = (self.settings_focus + 1).min(max);
            }
            NavKey::PrevPage | NavKey::NextPage => {
                let tabs = self.settings_categories();
                let n = tabs.len();
                let step = if key == NavKey::NextPage { 1 } else { n - 1 };
                let at = tabs.iter().position(|&c| c == self.settings_category).unwrap_or(0);
                self.settings_category = tabs[(at + step) % n];
                self.settings_focus = 0;
            }
            NavKey::Select | NavKey::Right => {
                if let Some(r) = row {
                    return self.activate_setting(r.id);
                }
            }
            NavKey::SearchShortcut => self.focus_screen(Screen::Search),
            NavKey::TracksShortcut => {}
        }
        AppAction::None
    }

    pub fn activate_setting(&mut self, id: SettingId) -> AppAction {
        match id {
            SettingId::Theme => self.theme = self.theme.next(),
            SettingId::Amoled => self.oled_true_black = !self.oled_true_black,
            SettingId::GpuMenus => self.gpu_menus = !self.gpu_menus,
            SettingId::UpdateNotice => self.update_on = !self.update_on,
            SettingId::MenuSharp => self.menu_sharp = !self.menu_sharp,
            SettingId::MenuSounds => self.menu_sounds = (self.menu_sounds + 1) % MENU_SOUNDS.len(),
            // A slider moves with Left and Right.
            SettingId::SubColor | SettingId::Look(_) => match look_control(id) {
                Some(c) if !c.slider() => self.change_look(c, true),
                _ => return AppAction::None,
            },
            SettingId::SubReset => {
                self.set_subtitle_look(crate::panel::Look::NORMAL);
                self.font_load |= !self.sub_font.is_empty();
                self.sub_font.clear();
                self.toast = String::from("Subtitles look as they did at first.");
                // The list may be shorter now.
                if let Some(i) = self.settings_rows().iter().position(|r| r.id == SettingId::SubReset) {
                    self.settings_focus = i;
                }
            }
            SettingId::SubFont => {
                self.fonts_dirty |= self.fonts.is_empty();
                self.sub_font = crate::panel::next_font(&self.sub_font, &self.fonts, 1);
                self.font_load = true;
            }
            SettingId::Sort => self.sort_by(self.sort_order.toggle()),
            SettingId::AutoplayNext => self.settings_autoplay = !self.settings_autoplay,
            SettingId::Previews => self.previews = (self.previews + 1) % PREVIEWS.len(),
            SettingId::StatsLine => self.stats_line = !self.stats_line,
            SettingId::AutoSync => self.auto_sync = !self.auto_sync,
            SettingId::SyncTolerance => self.sync_tolerance = (self.sync_tolerance + 1) % crate::autosync::TOLERANCES.len(),
            SettingId::SkipIntro => self.settings_skip = !self.settings_skip,
            SettingId::NextSource => self.settings_next_source = !self.settings_next_source,
            SettingId::StartLast => self.settings_start_last = !self.settings_start_last,
            SettingId::CwStartLast => self.settings_cw_start_last = !self.settings_cw_start_last,
            SettingId::Share => self.set_share(!self.share),
            SettingId::PreferDv => self.settings_prefer_dv = !self.settings_prefer_dv,
            SettingId::Hdr => self.settings_hdr = !self.settings_hdr,
            SettingId::Restart => return AppAction::Restart,
            // Also for who closed the banner on Home.
            SettingId::Update => {
                self.update_hidden.clear();
                self.settings_dirty = true;
                self.go_home();
                self.update_open_info();
                return core::mem::replace(&mut self.update_action, AppAction::None);
            }
            SettingId::HdrPeak => self.hdr_peak = (self.hdr_peak + 1) % HDR_PEAKS.len(),
            SettingId::SourceText => self.source_text = !self.source_text,
            SettingId::SourceRange => self.source_range = (self.source_range + 1) % SOURCE_RANGES.len(),
            SettingId::MenuSize => self.menu_size = (self.menu_size + 1) % MENU_SIZES.len(),
            SettingId::PlayerSize => self.player_size = (self.player_size + 1) % PLAYER_SIZES.len(),
            SettingId::SubLang => self.settings_sub_lang = (self.settings_sub_lang + 1) % (LANGUAGES.len() + 1),
            SettingId::AudioOutput => self.audio_output = (self.audio_output + 1) % AUDIO_OUTPUTS.len(),
            SettingId::AudioLang => self.settings_audio_lang = (self.settings_audio_lang + 1) % (LANGUAGES.len() + 1),
            SettingId::ResetNetwork => {
                self.net_conns = DEFAULT_CONNS;
                self.buffer_idx = 0;
                self.start_buffer_idx = 0;
                self.toast = String::from("Network settings reset");
            }
            SettingId::TorBox => {
                self.debrid_dialog = true;
                self.debrid_auth = None;
                self.debrid_message.clear();
                if self.debrid_connected {
                    return AppAction::None;
                }
                self.debrid_message = String::from("Starting secure sign-in...");
                return AppAction::DebridConnect;
            }
            SettingId::ResolveLinks => return AppAction::DebridToggle,
            SettingId::Account => return self.open_account(),
            SettingId::SwitchProfile => {
                if self.account_profiles.len() < 2 {
                    self.toast = String::from("This account has one profile. Add more on your TV or phone.");
                } else {
                    self.focus_screen(Screen::Account);
                    self.open_profile_picker();
                }
                return AppAction::None;
            }
            SettingId::SyncNow => return if self.account_busy { AppAction::None } else { AppAction::AccountSync },
            SettingId::OpenUsenet => {
                self.focus_screen(Screen::UsenetSetup);
                return AppAction::None;
            }
            SettingId::OpenFiles => {
                self.focus_screen(Screen::Files);
                return AppAction::None;
            }
            SettingId::OpenAddons => {
                self.focus_screen(Screen::Addons);
                return AppAction::None;
            }
            SettingId::Section(part) => {
                self.settings_open ^= 1 << part as u16;
                return AppAction::None;
            }
            SettingId::SubSize | SettingId::SubBox | SettingId::SubShadow | SettingId::AudioDelay | SettingId::Connections | SettingId::BufferSize | SettingId::StartBuffer | SettingId::Info => {
                return AppAction::None;
            }
        }
        self.settings_dirty = true;
        AppAction::None
    }

    pub fn settings_to_json(&self) -> String {
        let n = |v: usize| json::num(v as f64);
        json::to_string(&json::object(&[
            ("theme", json::s(self.theme.label())),
            ("amoled", json::boolean(self.oled_true_black)),
            ("gpu_menus", json::boolean(self.gpu_menus)),
            ("menu_sounds", n(self.menu_sounds)),
            ("menu_sharp", json::boolean(self.menu_sharp)),
            ("update_notice", json::boolean(self.update_on)),
            ("update_latest", json::s(&self.update_latest)),
            ("update_news", json::array(self.update_news.iter().map(|r| json::s(r)).collect())),
            ("update_hidden", json::s(&self.update_hidden)),
            ("seen_version", json::s(VERSION)),
            ("update_checked", json::num(self.update_checked as f64)),
            ("sub_size", json::s(&self.sub_look.size.label())),
            ("sub_color", n(self.sub_look.color)),
            ("sub_box", json::boolean(self.sub_look.background > 0)),
            ("sub_box_percent", n(self.sub_look.background)),
            ("sub_box_color", n(self.sub_look.box_color)),
            ("sub_box_round", n(self.sub_look.round)),
            ("sub_weight", n(self.sub_look.weight)),
            ("sub_opacity", n(self.sub_look.opacity)),
            ("sub_place", n(self.sub_look.place)),
            ("sub_outline", n(self.sub_look.outline)),
            ("sub_outline_color", n(self.sub_look.outline_color)),
            ("sub_shadow_percent", n(self.sub_look.shadow)),
            ("sub_shadow_size", n(self.sub_look.shadow_size)),
            ("sub_hdr", n(self.sub_look.hdr)),
            ("sub_font", json::s(&self.sub_font)),
            ("sub_shadow", json::boolean(self.sub_look.shadow > 0)),
            ("sort", json::s(self.sort_order.label())),
            ("autoplay_next", json::boolean(self.settings_autoplay)),
            ("previews", n(self.previews)),
            ("stats_line", json::boolean(self.stats_line)),
            ("auto_sync", json::boolean(self.auto_sync)),
            ("sync_tolerance", n(self.sync_tolerance)),
            ("skip_intro", json::boolean(self.settings_skip)),
            ("next_source", json::boolean(self.settings_next_source)),
            ("start_last", json::boolean(self.settings_start_last)),
            ("cw_start_last", json::boolean(self.settings_cw_start_last)),
            ("sync_changes", json::boolean(self.share)),
            ("prefer_dv", json::boolean(self.settings_prefer_dv)),
            ("hdr", json::boolean(self.settings_hdr)),
            ("hdr_nits", n(HDR_PEAKS[self.hdr_peak % HDR_PEAKS.len()])),
            ("source_range", n(self.source_range)),
            ("source_text", json::boolean(self.source_text)),
            ("menu_size", n(self.menu_size)),
            ("player_size", n(self.player_size)),
            ("sub_lang", n(self.settings_sub_lang)),
            ("audio_language", n(self.settings_audio_lang)),
            ("audio_output", n(self.audio_output)),
            ("audio_delay", n(self.audio_delay)),
            ("connections", n(self.net_conns as usize)),
            ("buffer_mb", n(self.buffer_mb() as usize)),
            ("start_buffer_sec", n(self.start_buffer_sec() as usize)),
            ("seen_sign_in", json::boolean(self.seen_sign_in)),
            ("recent_searches", json::array(self.recent_searches.iter().map(|r| json::s(r)).collect())),
        ]))
    }

    /// Missing or invalid values keep their defaults.
    pub fn apply_settings_json(&mut self, body: &[u8]) {
        let v = match json::parse_bytes(body) {
            Ok(v) => v,
            Err(_) => return,
        };
        let text = |k: &str| v.get(k).and_then(Value::as_str);
        let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        let num = |k: &str| v.get(k).and_then(Value::as_u64).map(|n| n.min(100_000) as usize);
        if let Some(want) = text("theme") {
            let mut t = self.theme;
            for _ in 0..16 {
                if t.label() == want {
                    self.theme = t;
                    break;
                }
                t = t.next();
            }
        }
        if let Some(size) = text("sub_size").and_then(SubtitleSize::parse) {
            self.sub_look.size = size;
        }
        if let Some(want) = text("sort") {
            for o in [SortOrder::SizeDesc, SortOrder::SizeAsc, SortOrder::QualityHdr] {
                if o.label() == want {
                    self.sort_order = o;
                }
            }
        }
        if let Some(list) = v.get("recent_searches").and_then(Value::as_array) {
            self.recent_searches = list.iter().filter_map(Value::as_str).take(MAX_RECENT_SEARCHES).map(String::from).collect();
        }
        self.oled_true_black = flag("amoled", self.oled_true_black);
        self.gpu_menus = flag("gpu_menus", false);
        self.update_on = flag("update_notice", true);
        let version = |k: &str| v.get(k).and_then(Value::as_str).filter(|t| version_of(t).is_some()).map(String::from).unwrap_or_default();
        self.update_latest = version("update_latest");
        self.update_news = v.get("update_news").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).take(4).map(String::from).collect()).unwrap_or_default();
        self.update_hidden = version("update_hidden");
        // Settings from an older version: this is the first start after an update.
        if version_of(&version("seen_version")) < version_of(VERSION) {
            self.whats_new = true;
            self.settings_dirty = true;
        }
        self.update_checked = v.get("update_checked").and_then(Value::as_f64).unwrap_or(0.0) as i64;
        self.menu_sounds = num("menu_sounds").filter(|&i| i < MENU_SOUNDS.len()).unwrap_or(self.menu_sounds);
        self.seen_sign_in = flag("seen_sign_in", false);
        {
            use crate::panel as pn;
            let was = pn::Look::NORMAL;
            let pick = |k: &str, len: usize, else_: usize| num(k).filter(|&i| i < len).unwrap_or(else_);
            let ten = |k: &str, else_: usize| num(k).map_or(else_, |p| p.min(100) / 10 * 10);
            self.sub_look = pn::Look {
                size: self.sub_look.size,
                color: pick("sub_color", SUBTITLE_COLORS.len(), self.sub_look.color),
                // Up to 0.14.9 these two were only on or off.
                background: ten("sub_box_percent", if flag("sub_box", false) { 60 } else { 0 }),
                shadow: ten("sub_shadow_percent", if flag("sub_shadow", true) { was.shadow } else { 0 }),
                shadow_size: pick("sub_shadow_size", 9, was.shadow_size).max(1),
                box_color: pick("sub_box_color", pn::BOX_COLORS.len(), 0),
                round: pick("sub_box_round", 25, was.round) / 4 * 4,
                weight: pick("sub_weight", pn::WEIGHTS.len(), was.weight),
                opacity: ten("sub_opacity", 100).max(10),
                place: pick("sub_place", crate::subtitles::PLACE_MAX + 1, was.place) / 5 * 5,
                outline: pick("sub_outline", 6, 0),
                outline_color: pick("sub_outline_color", pn::OUTLINE_COLORS.len(), 0),
                hdr: ten("sub_hdr", 100),
            };
            self.sub_style = self.sub_look.style();
        }
        self.sub_font = text("sub_font").filter(|f| !f.contains('/') && !f.starts_with('.')).map(String::from).unwrap_or_default();
        self.font_load = !self.sub_font.is_empty();
        self.settings_autoplay = flag("autoplay_next", self.settings_autoplay);
        self.settings_skip = flag("skip_intro", true);
        self.previews = num("previews").filter(|&i| i < PREVIEWS.len()).unwrap_or(if flag("previews_ahead", false) { 2 } else { 1 });
        self.stats_line = flag("stats_line", false);
        self.auto_sync = flag("auto_sync", true);
        self.sync_tolerance = num("sync_tolerance").filter(|&i| i < crate::autosync::TOLERANCES.len()).unwrap_or(crate::autosync::TOLERANCE_NORMAL);
        self.settings_next_source = flag("next_source", true);
        self.settings_start_last = flag("start_last", false);
        self.settings_cw_start_last = flag("cw_start_last", true);
        // Up to 0.14.6 this was "share" and off unless turned on. Who had it off is told once.
        self.share = flag("sync_changes", true);
        self.share_notice = v.get("sync_changes").is_none() && v.get("share").and_then(Value::as_bool) == Some(false);
        self.settings_prefer_dv = flag("prefer_dv", self.settings_prefer_dv);
        self.settings_hdr = flag("hdr", self.settings_hdr);
        self.menu_sharp = flag("menu_sharp", self.menu_sharp);
        self.hdr_peak = num("hdr_nits").and_then(|n| HDR_PEAKS.iter().position(|&p| p == n)).unwrap_or(0);
        // Up to 0.14.8 there was only a switch for HDR.
        self.source_range = num("source_range").filter(|&i| i < SOURCE_RANGES.len()).unwrap_or(flag("hdr_only", false) as usize);
        self.source_text = flag("source_text", false);
        self.menu_size = num("menu_size").filter(|&i| i < MENU_SIZES.len()).unwrap_or(0);
        self.player_size = num("player_size").filter(|&i| i < PLAYER_SIZES.len()).unwrap_or(0);
        self.settings_sub_lang = num("sub_lang").filter(|&i| i <= LANGUAGES.len()).unwrap_or(0);
        // Before v0.14.1 "audio_lang" was 0 unless changed; now English is the start.
        self.settings_audio_lang = num("audio_language").or(num("audio_lang").filter(|&i| i > 0)).filter(|&i| i <= LANGUAGES.len()).unwrap_or(1);
        self.audio_output = num("audio_output").filter(|&i| i < AUDIO_OUTPUTS.len()).unwrap_or(0);
        self.audio_delay = num("audio_delay").filter(|&i| i < 16).unwrap_or(0);
        self.net_conns = num("connections").map_or(DEFAULT_CONNS, |n| n.clamp(1, MAX_CONNS as usize) as u8);
        self.buffer_idx = num("buffer_mb")
            .and_then(|n| BUFFER_SIZES_MB.iter().position(|&b| b as usize == n))
            .unwrap_or(0);
        self.start_buffer_idx = num("start_buffer_sec")
            .and_then(|n| START_BUFFER_SEC.iter().position(|&b| b as usize == n))
            .unwrap_or(0);
    }
}

/// A saved title as the cards and the details page want it.
pub fn saved_meta(i: &SavedItem) -> MetaItem {
    MetaItem {
        id: i.id.clone(),
        media_type: MediaType::parse(&i.kind),
        name: i.name.clone(),
        description: i.description.clone(),
        poster: i.poster.clone(),
        background: i.background.clone(),
        year: crate::models::parse_year(&i.release, 0),
        imdb_rating: i.rating.clone(),
        genres: i.genres.clone(),
        ..MetaItem::empty()
    }
}

/// "en", "eng" or "English" to the first code of that language.
pub fn language_code(word: &str) -> Option<String> {
    LANGUAGES
        .iter()
        .chain(MORE_LANGUAGES)
        .find(|(name, codes)| name.eq_ignore_ascii_case(word) || codes.iter().any(|c| c.eq_ignore_ascii_case(word)))
        .map(|(_, codes)| String::from(codes[0]))
}

pub fn filter_search_local(metas: &[MetaItem], query: &str, out: &mut Vec<usize>) {
    out.clear();
    let q = query.trim();
    if q.is_empty() {
        for i in 0..metas.len() {
            out.push(i);
        }
        return;
    }
    let ql = q.to_ascii_lowercase();
    for (i, m) in metas.iter().enumerate() {
        let name = m.name.to_ascii_lowercase();
        let id = m.id.to_ascii_lowercase();
        let genre_match = m.genres.iter().any(|g| g.to_ascii_lowercase().contains(&ql));
        if name.contains(&ql) || id.contains(&ql) || genre_match {
            out.push(i);
        }
    }
}
