//! Audio & Subtitles screen of the player: AudioSelectionOverlay.kt and
//! SubtitleSelectionOverlay.kt side by side as two tabs. State only, no drawing.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::app::{NavKey, AUDIO_DELAY_STEP_MS, AUDIO_OUTPUTS, SUBTITLE_COLORS, SUBTITLE_COLOR_LABELS};
use crate::subtitles::{bottom_px, box_label, box_step, SubtitleSize, SubtitleStyle, PLACE_MAX, PLACE_NORMAL};

/// SubtitleColorPresets.kt
pub const OUTLINE_COLORS: [(&str, u32); 4] = [("Black", 0xFF00_0000), ("White", 0xFFFF_FFFF), ("Cyan", 0xFF00_E5FF), ("Red", 0xFFFF_5C5C)];
pub const BOX_COLORS: [(&str, u32); 5] = [("Black", 0), ("Grey", 0x3A_3A3A), ("White", 0xFF_FFFF), ("Yellow", 0xFF_D700), ("Blue", 0x1E_3A8A)];
pub const WEIGHTS: [(&str, i32); 3] = [("Normal", 400), ("Semi-bold", 600), ("Bold", 700)];

/// Fonts inside the app next to Nuvio's own. Files always end in .ttf or .otf.
pub const FONTS: [(&str, &str, &[u8]); 2] = [
    ("serif", "Serif", include_bytes!("fonts/NotoSerif.ttf")),
    ("mono", "Mono", include_bytes!("fonts/NotoSansMono.ttf")),
];

pub fn font_name(font: &str) -> String {
    if font.is_empty() {
        return String::from("Nuvio");
    }
    if let Some(f) = FONTS.iter().find(|f| f.0 == font) {
        return String::from(f.1);
    }
    String::from(font.rsplit_once('.').map_or(font, |f| f.0))
}

/// Nuvio's own, the others inside the app, then every file, and around again.
pub fn next_font(now: &str, files: &[String], dir: i32) -> String {
    let all: Vec<&str> = core::iter::once("").chain(FONTS.iter().map(|f| f.0)).chain(files.iter().map(String::as_str)).collect();
    match all.iter().position(|f| *f == now) {
        Some(i) => String::from(all[(i as i32 + dir).rem_euclid(all.len() as i32) as usize]),
        None => String::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Audio,
    Subtitles,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: i32,
    /// "English"; empty when the file does not say.
    pub lang: String,
    pub title: String,
    pub meta: String,
    /// "SRT", "PGS"
    pub badge: &'static str,
    pub forced: bool,
    /// Blu-ray and DVD subtitles are pictures: their look cannot change.
    pub picture: bool,
}

#[derive(Clone, Debug)]
pub struct Language {
    pub name: String,
    pub count: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Output,
    ReceiverDelay,
    SubtitleDelay,
    Size,
    Color,
    Background,
    Shadow,
    Font,
    Weight,
    Opacity,
    Place,
    Outline,
    OutlineColor,
    BoxColor,
    Round,
    ShadowSize,
    Hdr,
    Reset,
}

impl Control {
    pub fn title(self) -> &'static str {
        match self {
            Control::Output => "Sound output",
            Control::ReceiverDelay => "Audio Delay",
            Control::SubtitleDelay => "Delay",
            Control::Size => "Font Size",
            Control::Color => "Text Color",
            Control::Background => "Background",
            Control::Shadow => "Shadow",
            Control::Font => "Font",
            Control::Weight => "Thickness",
            Control::Opacity => "Text Opacity",
            Control::Place => "Position",
            Control::Outline => "Outline",
            Control::OutlineColor => "Outline Color",
            Control::BoxColor => "Background Color",
            Control::Round => "Background Corners",
            Control::ShadowSize => "Shadow Size",
            Control::Hdr => "Brightness (HDR)",
            Control::Reset => "Reset Style",
        }
    }

    /// Name and explanation in Settings.
    pub fn setting(self) -> (&'static str, &'static str) {
        match self {
            Control::Size => ("Subtitle size", "100% is the normal size of Nuvio on Android TV"),
            Control::Font => ("Subtitle font", "Your own: put .ttf or .otf files in a folder named fonts on a USB drive"),
            Control::Weight => ("Subtitle thickness", "How bold the letters are"),
            Control::Color => ("Subtitle text color", "Netflix default is white"),
            Control::Opacity => ("Subtitle text opacity", "Lower lets the film shine through the letters"),
            Control::Place => ("Subtitle position", "Higher or lower on the screen"),
            Control::Outline => ("Subtitle outline", "A line around the letters"),
            Control::OutlineColor => ("Subtitle outline color", ""),
            Control::Background => ("Subtitle background", "A box behind the text. 100% lets nothing shine through"),
            Control::BoxColor => ("Subtitle background color", ""),
            Control::Round => ("Subtitle background corners", "How round they are"),
            Control::Shadow => ("Subtitle drop shadow", "Soft dark shadow behind subtitle text"),
            Control::ShadowSize => ("Subtitle shadow size", ""),
            Control::Hdr => ("Subtitle brightness in HDR", "Lower when subtitles are too bright in HDR films"),
            Control::Reset => ("Reset subtitle style", "Back to how subtitles looked at first"),
            _ => ("", ""),
        }
    }

    /// Has a lowest and a highest value; the others go around.
    pub fn slider(self) -> bool {
        !matches!(self, Control::Color | Control::OutlineColor | Control::BoxColor | Control::Weight | Control::Font | Control::Reset)
    }
}

const AUDIO_CONTROLS: [Control; 2] = [Control::Output, Control::ReceiverDelay];

/// What the player has to do after a button.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    None,
    Close,
    Audio(i32),
    /// -1 turns them off.
    Subtitle(i32),
    /// The value in the panel has changed already.
    Changed(Control),
}

/// How text subtitles look.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub size: SubtitleSize,
    pub color: usize,
    /// Percent.
    pub background: usize,
    /// Percent, 0 is none.
    pub shadow: usize,
    pub shadow_size: usize,
    /// Numbers in the lists above.
    pub box_color: usize,
    pub weight: usize,
    pub outline_color: usize,
    pub round: usize,
    /// Percent of the text.
    pub opacity: usize,
    /// See bottom_px().
    pub place: usize,
    pub outline: usize,
    /// Percent, only for HDR films.
    pub hdr: usize,
}

impl Look {
    pub const NORMAL: Look = Look {
        size: SubtitleSize::NORMAL, color: 0, background: 0, shadow: 80, shadow_size: 2, box_color: 0, weight: 1, outline_color: 0,
        round: 8, opacity: 100, place: PLACE_NORMAL, outline: 0, hdr: 100,
    };

    /// What can be changed now: the color of an outline only when there is one.
    pub fn controls(&self) -> Vec<Control> {
        use Control::*;
        let mut v = alloc::vec![Size, Font, Weight, Color, Opacity, Place, Outline];
        if self.outline > 0 {
            v.push(OutlineColor);
        }
        v.push(Background);
        if self.background > 0 {
            v.extend([BoxColor, Round]);
        }
        v.push(Shadow);
        if self.shadow > 0 {
            v.push(ShadowSize);
        }
        v.extend([Hdr, Reset]);
        v
    }

    pub fn change(&mut self, c: Control, dir: i32) {
        let around = |v: usize, n: usize| (v as i32 + dir).rem_euclid(n as i32) as usize;
        let slide = |v: usize, step: i32, from: i32, to: i32| (v as i32 + dir * step).clamp(from, to) as usize;
        match c {
            Control::Size => self.size = self.size.step(dir > 0),
            Control::Color => self.color = around(self.color, SUBTITLE_COLORS.len()),
            Control::Background => self.background = box_step(self.background, dir > 0),
            Control::Shadow => self.shadow = box_step(self.shadow, dir > 0),
            Control::ShadowSize => self.shadow_size = slide(self.shadow_size, 1, 1, 8),
            Control::Weight => self.weight = around(self.weight, WEIGHTS.len()),
            Control::Opacity => self.opacity = slide(self.opacity, 10, 10, 100),
            Control::Place => self.place = slide(self.place, 5, 0, PLACE_MAX as i32),
            Control::Outline => self.outline = slide(self.outline, 1, 0, 5),
            Control::OutlineColor => self.outline_color = around(self.outline_color, OUTLINE_COLORS.len()),
            Control::BoxColor => self.box_color = around(self.box_color, BOX_COLORS.len()),
            Control::Round => self.round = slide(self.round, 4, 0, 24),
            Control::Hdr => self.hdr = slide(self.hdr, 10, 0, 100),
            Control::Reset => *self = Look::NORMAL,
            _ => {}
        }
    }

    pub fn value(&self, c: Control) -> String {
        let name = |list: &[(&str, u32)], i: usize| String::from(list[i % list.len()].0);
        match c {
            Control::Size => self.size.label(),
            Control::Color => {
                let name = SUBTITLE_COLOR_LABELS[self.color % SUBTITLE_COLOR_LABELS.len()];
                format!("{}{}", &name[..1], name[1..].to_ascii_lowercase())
            }
            Control::Background => box_label(self.background),
            Control::Shadow => box_label(self.shadow),
            Control::ShadowSize => format!("{}", self.shadow_size),
            Control::Weight => String::from(WEIGHTS[self.weight % WEIGHTS.len()].0),
            Control::Opacity => format!("{}%", self.opacity),
            Control::Place => match self.place as i32 - PLACE_NORMAL as i32 {
                0 => String::from("Normal"),
                n => format!("{}{}%", if n > 0 { "+" } else { "" }, n),
            },
            Control::Outline if self.outline == 0 => String::from("Off"),
            Control::Outline => format!("{}", self.outline),
            Control::OutlineColor => name(&OUTLINE_COLORS, self.outline_color),
            Control::BoxColor => name(&BOX_COLORS, self.box_color),
            Control::Round if self.round == 0 => String::from("Square"),
            Control::Round => format!("{}", self.round),
            Control::Hdr => format!("{}%", self.hdr),
            Control::Reset => String::from(if *self == Look::NORMAL { "Normal" } else { "Changed" }),
            _ => String::new(),
        }
    }

    pub fn style(self) -> SubtitleStyle {
        let mut s = SubtitleStyle::netflix_default().with_preset(self.size);
        s.color_rgba = SUBTITLE_COLORS[self.color % SUBTITLE_COLORS.len()];
        s.set_box(self.background);
        s.shadow_offset_px = if self.shadow > 0 { self.shadow_size as u8 } else { 0 };
        s.shadow_argb = (self.shadow as u32 * 255 / 100) << 24;
        s.weight = WEIGHTS[self.weight % WEIGHTS.len()].1;
        s.opacity = self.opacity as u8;
        s.bottom_margin_px = bottom_px(self.place) as u16;
        s.outline_px = self.outline as u8;
        s.outline_argb = OUTLINE_COLORS[self.outline_color % OUTLINE_COLORS.len()].1;
        s.box_rgb = BOX_COLORS[self.box_color % BOX_COLORS.len()].1;
        s.box_round = self.round as u8;
        s
    }
}

pub struct Panel {
    pub tab: Tab,
    /// The tab names have the focus.
    pub on_tabs: bool,
    /// Column with the focus: 0 is the left one.
    pub col: usize,
    pub audio: Vec<Track>,
    pub subs: Vec<Track>,
    /// Index 0 is "None".
    pub langs: Vec<Language>,
    pub audio_sel: i32,
    pub sub_sel: i32,
    pub audio_row: usize,
    pub lang_row: usize,
    pub sub_row: usize,
    pub control_row: usize,
    /// Of the two buttons of a control: the plus.
    pub plus: bool,
    pub output: usize,
    pub receiver_ms: usize,
    pub sub_ms: i32,
    pub look: Look,
    /// Font of the subtitles, and the files there are.
    pub font: String,
    pub fonts: Vec<String>,
    preferred: String,
    /// Add-ons that still have to say which subtitles they have.
    pub looking: bool,
    /// Auto sync of the chosen subtitles, and a clock that turns its sign.
    pub sync: Option<crate::autosync::State>,
    pub clock: u32,
}

fn languages(subs: &[Track], preferred: &str) -> Vec<Language> {
    let mut langs: Vec<Language> = Vec::new();
    for t in subs {
        match langs.iter_mut().find(|l| l.name == t.lang) {
            Some(l) => l.count += 1,
            None => langs.push(Language { name: t.lang.clone(), count: 1 }),
        }
    }
    langs.sort_by(|a, b| {
        let rank = |l: &Language| if l.name == preferred && !preferred.is_empty() { 0 } else if l.name.is_empty() { 2 } else { 1 };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    langs.insert(0, Language { name: String::from("None"), count: 0 });
    langs
}

impl Panel {
    pub fn new(audio: Vec<Track>, subs: Vec<Track>, preferred: &str, output: usize, receiver_ms: usize, look: Look) -> Self {
        let langs = languages(&subs, preferred);
        Self {
            tab: Tab::Audio,
            on_tabs: false,
            col: 0,
            audio,
            subs,
            langs,
            audio_sel: -1,
            sub_sel: -1,
            audio_row: 0,
            lang_row: 0,
            sub_row: 0,
            control_row: 0,
            plus: false,
            output,
            receiver_ms,
            sub_ms: 0,
            look,
            font: String::new(),
            fonts: Vec::new(),
            preferred: String::from(preferred),
            looking: false,
            sync: None,
            clock: 0,
        }
    }

    /// Subtitles found later. The focus stays on the same language and track.
    pub fn add_subs(&mut self, more: Vec<Track>) {
        let lang = self.langs.get(self.lang_row).filter(|_| self.lang_row > 0).map(|l| l.name.clone());
        let first = self.subs.is_empty();
        self.subs.extend(more);
        self.langs = languages(&self.subs, &self.preferred);
        match lang {
            Some(name) => self.lang_row = self.langs.iter().skip(1).position(|l| l.name == name).map_or(0, |i| i + 1),
            // Off and nothing to choose until now: one press from the first language.
            None if first && self.col == 0 && self.langs.len() > 1 => self.lang_row = 1,
            None => {}
        }
    }

    /// Focus on what is playing now. The tab stays the one used last.
    pub fn open(&mut self, audio_sel: i32, sub_sel: i32) {
        self.audio_sel = audio_sel;
        self.sub_sel = sub_sel;
        self.on_tabs = false;
        self.col = 0;
        self.control_row = 0;
        self.plus = false;
        self.audio_row = self.audio.iter().position(|t| t.id == audio_sel).unwrap_or(0);
        self.lang_row = 0;
        self.sub_row = 0;
        if let Some(t) = self.subs.iter().find(|t| t.id == sub_sel) {
            self.lang_row = self.langs.iter().skip(1).position(|l| l.name == t.lang).map_or(0, |i| i + 1);
            self.sub_row = self.options().iter().position(|t| t.id == sub_sel).unwrap_or(0);
            if self.tab == Tab::Subtitles {
                self.col = 1;
            }
        } else if self.langs.len() > 1 {
            // Off: one press away from the first language.
            self.lang_row = 1;
        }
    }

    /// The tracks of the language with the focus.
    pub fn options(&self) -> Vec<&Track> {
        match self.langs.get(self.lang_row) {
            Some(l) if self.lang_row > 0 => self.subs.iter().filter(|t| t.lang == l.name).collect(),
            _ => Vec::new(),
        }
    }

    /// The chosen subtitles are pictures.
    pub fn picture(&self) -> bool {
        self.subs.iter().any(|t| t.id == self.sub_sel && t.picture)
    }

    pub fn controls(&self) -> Vec<Control> {
        match self.tab {
            // The delay belongs to the receiver; stereo needs none.
            Tab::Audio if self.output == 0 => AUDIO_CONTROLS[..1].to_vec(),
            Tab::Audio => AUDIO_CONTROLS.to_vec(),
            Tab::Subtitles => {
                let mut v = alloc::vec![Control::SubtitleDelay];
                if !self.picture() {
                    v.extend(self.look.controls());
                }
                v
            }
        }
    }

    fn controls_col(&self) -> usize {
        if self.tab == Tab::Audio { 1 } else { 2 }
    }

    /// The position is being changed: then it is shown where it will be.
    pub fn placing(&self) -> bool {
        self.on_control() && self.tab == Tab::Subtitles && self.controls().get(self.control_row) == Some(&Control::Place)
    }

    /// Holding Cross repeats here.
    pub fn on_control(&self) -> bool {
        !self.on_tabs && self.col == self.controls_col()
    }

    pub fn value(&self, c: Control) -> String {
        match c {
            Control::Output => String::from(AUDIO_OUTPUTS[self.output % AUDIO_OUTPUTS.len()].0),
            Control::ReceiverDelay => format!("{} ms", self.receiver_ms),
            Control::SubtitleDelay => {
                let ms = self.sub_ms.abs();
                format!("{}{}.{} s", if self.sub_ms < 0 { "-" } else if ms > 0 { "+" } else { "" }, ms / 1000, ms % 1000 / 100)
            }
            Control::Font => font_name(&self.font),
            Control::Reset if !self.font.is_empty() => String::from("Changed"),
            _ => self.look.value(c),
        }
    }

    pub fn help(&self, c: Control) -> &'static str {
        match c {
            Control::Output => AUDIO_OUTPUTS[self.output % AUDIO_OUTPUTS.len()].1,
            Control::ReceiverDelay => "Raise it when the sound comes too late",
            Control::Hdr => "Only in HDR films",
            _ => "",
        }
    }

    fn change(&mut self, c: Control, dir: i32, fast: bool) {
        let around = |v: usize, n: usize| (v as i32 + dir).rem_euclid(n as i32) as usize;
        match c {
            Control::Output => self.output = around(self.output, AUDIO_OUTPUTS.len()),
            Control::ReceiverDelay => {
                let step = AUDIO_DELAY_STEP_MS as i32;
                self.receiver_ms = (self.receiver_ms as i32 + dir * step).clamp(0, 15 * step) as usize;
            }
            Control::SubtitleDelay => self.sub_ms = (self.sub_ms + dir * if fast { 500 } else { 100 }).clamp(-60_000, 60_000),
            Control::Font => self.font = next_font(&self.font, &self.fonts, dir),
            _ => {
                if c == Control::Reset {
                    self.font.clear();
                }
                self.look.change(c, dir);
            }
        }
    }

    fn switch_tab(&mut self) {
        self.tab = if self.tab == Tab::Audio { Tab::Subtitles } else { Tab::Audio };
        let tabs = self.on_tabs;
        self.open(self.audio_sel, self.sub_sel);
        self.on_tabs = tabs;
    }

    /// `fast`: Cross has been held for a while.
    pub fn key(&mut self, key: NavKey, fast: bool) -> Act {
        match key {
            NavKey::PrevPage | NavKey::NextPage => {
                self.switch_tab();
                return Act::None;
            }
            NavKey::Back | NavKey::TracksShortcut => return Act::Close,
            _ => {}
        }
        if self.on_tabs {
            match key {
                NavKey::Left if self.tab == Tab::Subtitles => self.switch_tab(),
                NavKey::Right if self.tab == Tab::Audio => self.switch_tab(),
                NavKey::Down | NavKey::Select => self.on_tabs = false,
                _ => {}
            }
            return Act::None;
        }
        if self.on_control() {
            let list = self.controls();
            self.control_row = self.control_row.min(list.len() - 1);
            match key {
                NavKey::Up if self.control_row == 0 => self.on_tabs = true,
                NavKey::Up => self.control_row -= 1,
                NavKey::Down => self.control_row = (self.control_row + 1).min(list.len() - 1),
                NavKey::Right => self.plus = true,
                NavKey::Left if self.plus => self.plus = false,
                NavKey::Left => self.col = if self.tab == Tab::Subtitles && !self.options().is_empty() { 1 } else { 0 },
                NavKey::Select => {
                    let c = list[self.control_row];
                    self.change(c, if self.plus { 1 } else { -1 }, fast);
                    // The list is shorter without an outline and so on.
                    self.control_row = self.controls().iter().position(|x| *x == c).unwrap_or(0);
                    return Act::Changed(c);
                }
                _ => {}
            }
            return Act::None;
        }
        let n = match (self.tab, self.col) {
            (Tab::Audio, _) => self.audio.len(),
            (_, 0) => self.langs.len(),
            _ => self.options().len(),
        };
        let row = match (self.tab, self.col) {
            (Tab::Audio, _) => &mut self.audio_row,
            (_, 0) => &mut self.lang_row,
            _ => &mut self.sub_row,
        };
        match key {
            NavKey::Up if *row == 0 => self.on_tabs = true,
            NavKey::Up => *row -= 1,
            NavKey::Down => *row = (*row + 1).min(n.saturating_sub(1)),
            _ => {}
        }
        let lang_moved = self.tab == Tab::Subtitles && self.col == 0 && matches!(key, NavKey::Up | NavKey::Down);
        if lang_moved {
            let sel = self.sub_sel;
            self.sub_row = self.options().iter().position(|t| t.id == sel).unwrap_or(0);
        }
        match (self.tab, self.col, key) {
            (_, _, NavKey::Right) => {
                self.col = if self.tab == Tab::Subtitles && self.col == 0 && self.options().is_empty() { 2 } else { self.col + 1 };
                self.plus = false;
                self.control_row = 0;
            }
            (Tab::Subtitles, 1, NavKey::Left) => self.col = 0,
            (Tab::Audio, _, NavKey::Select) => {
                if let Some(t) = self.audio.get(self.audio_row) {
                    self.audio_sel = t.id;
                    return Act::Audio(t.id);
                }
            }
            (Tab::Subtitles, 0, NavKey::Select) => {
                let only = match self.options().as_slice() {
                    [] => Some(-1),
                    [t] => Some(t.id),
                    _ => None,
                };
                match only {
                    Some(id) => {
                        self.sub_sel = id;
                        return Act::Subtitle(id);
                    }
                    None => self.col = 1,
                }
            }
            (Tab::Subtitles, _, NavKey::Select) => {
                if let Some(id) = self.options().get(self.sub_row).map(|t| t.id) {
                    // Once more turns them off, like the long press on the TV.
                    self.sub_sel = if self.sub_sel == id { -1 } else { id };
                    return Act::Subtitle(self.sub_sel);
                }
            }
            _ => {}
        }
        Act::None
    }
}
