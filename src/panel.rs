//! Audio & Subtitles screen of the player: AudioSelectionOverlay.kt and
//! SubtitleSelectionOverlay.kt side by side as two tabs. State only, no drawing.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::app::{NavKey, AUDIO_DELAY_STEP_MS, AUDIO_OUTPUTS, SUBTITLE_COLORS, SUBTITLE_COLOR_LABELS};
use crate::subtitles::{box_label, box_step, SubtitleSize, SubtitleStyle};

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

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Control {
    Output,
    ReceiverDelay,
    SubtitleDelay,
    Size,
    Color,
    Background,
    Shadow,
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
        }
    }
}

const AUDIO_CONTROLS: [Control; 2] = [Control::Output, Control::ReceiverDelay];
const STYLE_CONTROLS: [Control; 5] = [Control::SubtitleDelay, Control::Size, Control::Color, Control::Background, Control::Shadow];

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
    pub shadow: bool,
}

impl Look {
    pub fn style(self) -> SubtitleStyle {
        let mut s = SubtitleStyle::netflix_default().with_preset(self.size);
        s.color_rgba = SUBTITLE_COLORS[self.color % SUBTITLE_COLORS.len()];
        s.set_box(self.background);
        s.shadow_offset_px = if self.shadow { 2 } else { 0 };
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
    preferred: String,
    /// Add-ons that still have to say which subtitles they have.
    pub looking: bool,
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
            preferred: String::from(preferred),
            looking: false,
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

    pub fn controls(&self) -> &'static [Control] {
        match self.tab {
            // The delay belongs to the receiver; stereo needs none.
            Tab::Audio if self.output == 0 => &AUDIO_CONTROLS[..1],
            Tab::Audio => &AUDIO_CONTROLS,
            Tab::Subtitles if self.picture() => &STYLE_CONTROLS[..1],
            Tab::Subtitles => &STYLE_CONTROLS,
        }
    }

    fn controls_col(&self) -> usize {
        if self.tab == Tab::Audio { 1 } else { 2 }
    }

    /// Holding Cross repeats here.
    pub fn on_control(&self) -> bool {
        !self.on_tabs && self.col == self.controls_col()
    }

    pub fn value(&self, c: Control) -> String {
        let on = |v: bool| String::from(if v { "On" } else { "Off" });
        match c {
            Control::Output => String::from(AUDIO_OUTPUTS[self.output % AUDIO_OUTPUTS.len()].0),
            Control::ReceiverDelay => format!("{} ms", self.receiver_ms),
            Control::SubtitleDelay => {
                let ms = self.sub_ms.abs();
                format!("{}{}.{} s", if self.sub_ms < 0 { "-" } else if ms > 0 { "+" } else { "" }, ms / 1000, ms % 1000 / 100)
            }
            Control::Size => self.look.size.label(),
            Control::Color => {
                let name = SUBTITLE_COLOR_LABELS[self.look.color % SUBTITLE_COLOR_LABELS.len()];
                format!("{}{}", &name[..1], name[1..].to_ascii_lowercase())
            }
            Control::Background => box_label(self.look.background),
            Control::Shadow => on(self.look.shadow),
        }
    }

    pub fn help(&self, c: Control) -> &'static str {
        match c {
            Control::Output => AUDIO_OUTPUTS[self.output % AUDIO_OUTPUTS.len()].1,
            Control::ReceiverDelay => "Raise it when the sound comes too late",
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
            Control::Size => self.look.size = self.look.size.step(dir > 0),
            Control::Color => self.look.color = around(self.look.color, SUBTITLE_COLORS.len()),
            Control::Background => self.look.background = box_step(self.look.background, dir > 0),
            Control::Shadow => self.look.shadow = !self.look.shadow,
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
