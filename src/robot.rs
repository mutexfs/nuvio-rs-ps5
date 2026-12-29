//! A controller without hands: presses buttons from a script, for tests.
//!
//! `/data/nuvio-rs/robot.txt` is read at start and emptied. While a script runs, a
//! new one put there takes its place within a second. Words, split by
//! spaces: `U D L R X O S T L1 R1 L2 R2` press a button, `R*5` five times, `R:2000`
//! holds it for 2 s, `w:500` waits, `pic:60000` waits for the first picture,
//! `stop` leaves the player, `mark:name` writes the measurements to the log and
//! `mark:shot1` saves the layer over the video.
//! `open:tt123`, `sources`, `big:0`, `out:3`, `play:url`, `follow` and `end` are handled by
//! the menu loop. When the player closes early the script goes on after `next`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{fs, ps5_io as io};

const PATH: &str = "/data/nuvio-rs/robot.txt";

#[derive(Debug)]
enum Step {
    Press(u32, i64),
    Wait(i64),
    Picture(i64),
    Stop,
    Cmd(String),
    Mark(String),
    Next,
}

struct Robot {
    steps: Vec<Step>,
    at: usize,
    since: i64,
}

static mut ROBOT: Option<Robot> = None;
static mut PLAYING: bool = false;
/// Somebody pressed a button: the script is over, but the run still saves nothing.
static mut TAKEN: bool = false;
/// Sources that did not open since the last picture.
static mut FAILED: usize = 0;
static mut LOOKED: i64 = 0;
static mut FOLLOW: bool = false;

fn parse(text: &str) -> Vec<Step> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let (body, times) = match word.split_once('*') {
            Some((b, n)) => (b, n.parse::<usize>().unwrap_or(1).min(500)),
            None => (word, 1),
        };
        let (name, arg) = body.split_once(':').unwrap_or((body, ""));
        let ms = arg.parse::<i64>().unwrap_or(0);
        let btn = match name {
            "U" => io::BTN_UP,
            "D" => io::BTN_DOWN,
            "L" => io::BTN_LEFT,
            "R" => io::BTN_RIGHT,
            "X" => io::BTN_CROSS,
            "O" => io::BTN_CIRCLE,
            "S" => io::BTN_SQUARE,
            "T" => io::BTN_TRIANGLE,
            "OPT" => io::BTN_OPTIONS,
            "L1" => io::BTN_L1,
            "R1" => io::BTN_R1,
            "L2" => io::BTN_L2,
            "R2" => io::BTN_R2,
            _ => 0,
        };
        for _ in 0..times {
            match name {
                _ if btn != 0 => {
                    out.push(Step::Press(btn, if ms > 0 { ms } else { 70 }));
                    out.push(Step::Wait(130));
                }
                "w" => out.push(Step::Wait(ms)),
                "pic" => out.push(Step::Picture(ms.max(1000))),
                "stop" => out.push(Step::Stop),
                "mark" => out.push(Step::Mark(String::from(arg))),
                "next" => out.push(Step::Next),
                _ => out.push(Step::Cmd(String::from(body))),
            }
        }
    }
    out
}

pub unsafe fn load(now: i64) {
    let text = fs::read_file_string(PATH, 16384).unwrap_or_default();
    if !text.trim().is_empty() {
        let _ = fs::write_file_str(PATH, "");
        ROBOT = Some(Robot { steps: parse(&text), at: 0, since: now });
    }
}

pub fn active() -> bool {
    unsafe { ROBOT.is_some() }
}

/// The script decides what plays, not "Try the next source" or autoplay.
pub fn leads() -> bool {
    active() && !taken() && unsafe { !FOLLOW }
}

pub fn follow() {
    unsafe { FOLLOW = true }
}

pub fn taken() -> bool {
    unsafe { TAKEN }
}

pub fn take() {
    unsafe { TAKEN = true }
}

pub fn finish() {
    unsafe { ROBOT = None }
}

/// Fills in the buttons. Returns a `mark` that has just been reached.
pub unsafe fn pad(now: i64, pd: &mut io::PadData) -> Option<String> {
    if ROBOT.is_some() && !TAKEN && now - LOOKED >= 1000 {
        LOOKED = now;
        load(now);
    }
    let r = ROBOT.as_mut()?;
    let held = now - r.since;
    let done = match r.steps.get(r.at) {
        Some(Step::Press(b, ms)) => {
            pd.buttons = *b;
            held >= *ms
        }
        Some(Step::Wait(ms)) => held >= *ms,
        Some(Step::Picture(ms)) => {
            if !PLAYING && held >= *ms {
                skip(r, now);
                return None;
            }
            PLAYING
        }
        Some(Step::Stop) => {
            if held % 700 < 70 {
                pd.buttons = io::BTN_CIRCLE;
            }
            false
        }
        Some(Step::Mark(name)) => {
            let name = name.clone();
            r.at += 1;
            r.since = now;
            return Some(name);
        }
        Some(Step::Next) => true,
        Some(Step::Cmd(_)) | None => false,
    };
    if done {
        r.at += 1;
        r.since = now;
    }
    None
}

/// The command the script is waiting at. `done_cmd` moves on.
pub fn command() -> Option<String> {
    unsafe {
        if TAKEN {
            return None;
        }
        match ROBOT.as_ref().map(|r| r.steps.get(r.at)) {
            Some(Some(Step::Cmd(c))) => Some(c.clone()),
            Some(None) => Some(String::from("end")),
            _ => None,
        }
    }
}

/// How long the current step has been waiting.
pub fn waited(now: i64) -> i64 {
    unsafe { ROBOT.as_ref().map_or(0, |r| now - r.since) }
}

pub fn done_cmd(now: i64) {
    unsafe {
        if let Some(r) = ROBOT.as_mut() {
            r.at += 1;
            r.since = now;
        }
    }
}

fn skip(r: &mut Robot, now: i64) {
    while r.at < r.steps.len() && !matches!(r.steps[r.at], Step::Next) {
        r.at += 1;
    }
    r.since = now;
}

pub fn picture_shown() {
    unsafe {
        PLAYING = true;
        FAILED = 0;
    }
}

pub fn failed() -> usize {
    unsafe { FAILED }
}

pub fn player_closed(now: i64) {
    unsafe {
        PLAYING = false;
        if let Some(r) = ROBOT.as_mut() {
            let big = r.steps[..r.at.min(r.steps.len())].iter().rposition(|s| matches!(s, Step::Cmd(c) if c.starts_with("big")));
            if let (Some(Step::Picture(_)), Some(at), true) = (r.steps.get(r.at), big, FAILED < 7) {
                // Not playable: the same again with the next source.
                FAILED += 1;
                r.at = at;
                r.since = now;
            } else if matches!(r.steps.get(r.at), Some(Step::Stop)) {
                r.at += 1;
                r.since = now;
            } else {
                skip(r, now);
            }
        }
    }
}
