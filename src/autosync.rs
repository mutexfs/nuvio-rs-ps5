//! Auto sync, as on Android TV: subtitles from outside the video get the timing of the ones inside it.
//!
//! Only times are compared, never words, so any language will do, and Blu-ray pictures as well. The
//! times inside the video come from the index of the file (see nuvio_subtimes() in nuvio_preview.inc).
//!
//! 1. Every line votes for the distances to all times near it. The right distance gets a vote from
//!    nearly every line, a wrong one only from a few by chance. The same for other film speeds.
//! 2. The best distances are the choices along the film. Changing from one to another costs
//!    something, so it only happens where the film was really cut differently.
//! 3. A result that chance could give is thrown away, and the subtitles stay as they were.
//!
//! Many files have an index without subtitles. Then live() compares what came by while the film plays,
//! again and again, with the lines around that place.

use alloc::vec::Vec;

use crate::subtitles::SubtitleCue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Working,
    Synced,
    NotNeeded,
    NoFit,
    NoReference,
    Failed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Working => "In progress",
            State::Synced => "Synced",
            State::NotNeeded => "Not needed",
            State::NoFit => "May not match",
            State::NoReference => "No subtitles in the video",
            State::Failed => "Failed",
        }
    }
}

/// A correction this small is left alone. Milliseconds, 0 corrects everything.
pub const TOLERANCES: [i64; 6] = [0, 100, 200, 300, 400, 500];
pub const TOLERANCE_NORMAL: usize = 3;

/// Subtitles inside the video: when something appears or goes away, in ms.
pub struct Track {
    pub same_language: bool,
    pub times: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// From this time in the subtitle file on.
    pub from: i64,
    pub offset: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub scale: f64,
    pub pieces: Vec<Piece>,
    /// Lines that met a time in the video, and all that were compared.
    pub hits: usize,
    pub of: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    NoReference,
    NoFit,
    Fit(Fit),
}

const RANGE: i64 = 600_000;
const BIN: i64 = 50;
const BINS: usize = (2 * RANGE / BIN) as usize + 1;
/// Bins that count as one distance: 300 ms.
const WIDE: usize = 6;
/// A line meets a time when they are this close.
const NEAR: i64 = 200;
const MIN_LINES: usize = 20;
const CHOICES: usize = 12;
const CHANGE_COST: i32 = 8;

/// 23.976, 24 and 25 pictures a second, from each to each.
const SCALES: [f64; 7] = [1.0, 1.001, 1.0 / 1.001, 25.0 / 24.0, 24.0 / 25.0, 25.025 / 24.0, 24.0 / 25.025];

fn whole(x: f64) -> i64 {
    if x < 0.0 { (x - 0.5) as i64 } else { (x + 0.5) as i64 }
}

/// Something is said, not only "[door closes]" or a note.
fn spoken(text: &str) -> bool {
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ if depth <= 0 && c.is_alphanumeric() => return true,
            _ => {}
        }
    }
    false
}

/// From `t` to the closest time, if it is close.
fn miss(refs: &[i64], t: i64) -> Option<i64> {
    let i = refs.partition_point(|r| *r < t);
    let mut best: Option<i64> = None;
    for r in refs[i.saturating_sub(1)..(i + 1).min(refs.len())].iter() {
        if best.map_or(true, |b| (r - t).abs() < b.abs()) {
            best = Some(r - t);
        }
    }
    best.filter(|d| d.abs() <= NEAR)
}

/// How many lines vote for each distance.
fn votes(lines: &[i64], refs: &[i64]) -> Vec<u32> {
    let mut bins = alloc::vec![0u32; BINS + WIDE];
    let mut first = 0;
    for t in lines {
        while first < refs.len() && refs[first] < t - RANGE {
            first += 1;
        }
        for r in refs[first..].iter().take_while(|r| **r <= t + RANGE) {
            bins[((r - t + RANGE) / BIN) as usize] += 1;
        }
    }
    // Each one with its neighbours.
    let mut sum: u32 = bins[..WIDE].iter().sum();
    for i in 0..BINS {
        let own = bins[i];
        bins[i] = sum;
        sum = sum + bins[i + WIDE] - own;
    }
    bins.truncate(BINS);
    bins
}

fn distance(bin: usize) -> i64 {
    bin as i64 * BIN - RANGE + WIDE as i64 * BIN / 2
}

fn at_scale(starts: &[i64], scale: f64) -> Vec<i64> {
    starts.iter().map(|t| whole(*t as f64 * scale)).collect()
}

/// More than chance gives: `p` is how often a line meets a time by accident.
fn certain(hits: usize, of: usize, p: f64) -> bool {
    let (h, n) = (hits as f64, of as f64);
    let over = h - n * p;
    h >= n * 0.4 && over > 0.0 && over * over >= 64.0 * n * p * (1.0 - p) && h >= n * p * 1.7
}

fn compare(starts: &[i64], refs: &[i64]) -> Option<Fit> {
    let n = starts.len();
    let span = (refs[refs.len() - 1] - refs[0]).max(1);
    let chance = |wide: i64| ((refs.len() as i64 * wide) as f64 / span as f64).min(0.95);

    let mut best: Option<(u32, f64, Vec<u32>)> = None;
    for scale in SCALES {
        let v = votes(&at_scale(starts, scale), refs);
        let top = v.iter().copied().max().unwrap_or(0);
        if best.as_ref().map_or(true, |b| top > b.0) {
            best = Some((top, scale, v));
        }
    }
    let (_, mut scale, mut v) = best?;

    // The distances with the most votes, each well apart from the others.
    let enough = ((n as f64 * chance(WIDE as i64 * BIN)) as u32 + 8).max(n as u32 / 25);
    let mut choices: Vec<i64> = Vec::new();
    while choices.len() < CHOICES {
        let (i, top) = v.iter().enumerate().fold((0, 0), |b, (i, x)| if *x > b.1 { (i, *x) } else { b });
        if top < enough {
            break;
        }
        choices.push(distance(i));
        for x in v[i.saturating_sub(8)..(i + 9).min(BINS)].iter_mut() {
            *x = 0;
        }
    }
    let main = *choices.first()?;

    // A speed a little beside the usual ones: the distance grows along the film.
    let mut lines = at_scale(starts, scale);
    let mut shift = main;
    for _ in 0..3 {
        let met: Vec<(f64, f64)> = lines.iter().filter_map(|t| miss(refs, t + shift).map(|d| (*t as f64, d as f64))).collect();
        if met.len() < 40 || met.len() * 2 < n {
            break;
        }
        let k = met.len() as f64;
        let (mt, md) = (met.iter().map(|m| m.0).sum::<f64>() / k, met.iter().map(|m| m.1).sum::<f64>() / k);
        let (mut a, mut b) = (0.0, 0.0);
        for (t, d) in &met {
            a += (t - mt) * (d - md);
            b += (t - mt) * (t - mt);
        }
        let slope = if b > 0.0 { a / b } else { 0.0 };
        let grows = slope * (lines[n - 1] - lines[0]) as f64;
        if grows.abs() < 100.0 {
            break;
        }
        scale *= 1.0 + slope;
        shift += whole(md - slope * mt);
        lines = at_scale(starts, scale);
        choices[0] = shift;
    }

    // The best way along the film.
    let k = choices.len();
    let mut score = alloc::vec![0i32; k];
    let mut came = alloc::vec![0u8; n * k];
    for (i, t) in lines.iter().enumerate() {
        let lead = (0..k).max_by_key(|c| score[*c]).unwrap_or(0);
        let change = score[lead] - CHANGE_COST;
        let mut next = alloc::vec![0i32; k];
        for c in 0..k {
            let (from, base) = if score[c] >= change { (c, score[c]) } else { (lead, change) };
            came[i * k + c] = from as u8;
            next[c] = base + miss(refs, t + choices[c]).is_some() as i32;
        }
        score = next;
    }
    let mut at = (0..k).max_by_key(|c| score[*c]).unwrap_or(0);
    let mut way = alloc::vec![0usize; n];
    for i in (0..n).rev() {
        way[i] = at;
        at = came[i * k + at] as usize;
    }

    let mut fit = Fit { scale, pieces: Vec::new(), hits: 0, of: n };
    let mut i = 0;
    while i < n {
        let end = (i..n).find(|j| way[*j] != way[i]).unwrap_or(n);
        let offset = choices[way[i]];
        let mut off: Vec<i64> = lines[i..end].iter().filter_map(|t| miss(refs, t + offset)).collect();
        off.sort_unstable();
        fit.hits += off.len();
        let offset = offset + off.get(off.len() / 2).copied().unwrap_or(0);
        if fit.pieces.last().map_or(true, |p| (p.offset - offset).abs() > 60) {
            fit.pieces.push(Piece { from: if i == 0 { i64::MIN } else { starts[i] }, offset });
        }
        i = end;
    }
    // Every change of distance was a free choice, so it has to bring more than chance would.
    let sure = fit.hits.saturating_sub(10 * (fit.pieces.len() - 1));
    if certain(sure, n, chance(2 * NEAR)) { Some(fit) } else { None }
}

/// Times seen while playing that are needed before something can be said.
pub const LIVE_LINES: usize = 20;
/// With this many it would have been found.
pub const LIVE_SURE: usize = 45;
const LIVE_MOST: usize = 60;
const LIVE_AROUND: i64 = 900_000;

fn spoken_starts(cues: &[SubtitleCue]) -> Vec<i64> {
    let mut starts: Vec<i64> = cues.iter().filter(|c| spoken(&c.text)).map(|c| c.start_ms as i64).collect();
    starts.sort_unstable();
    starts.dedup();
    starts
}

/// The other way round: which lines are where these few times are.
fn meet(starts: &[i64], shows: &[i64]) -> Option<Fit> {
    let n = shows.len();
    let mut best: Option<(usize, f64, i64)> = None;
    for scale in SCALES {
        let lines = at_scale(starts, scale);
        let v = votes(shows, &lines);
        let i = v.iter().enumerate().fold((0, 0), |b, (i, x)| if *x > b.1 { (i, *x) } else { b }).0;
        let (mut shift, mut hits) = (distance(i), 0);
        for _ in 0..3 {
            let mut off: Vec<i64> = shows.iter().filter_map(|t| miss(&lines, t + shift)).collect();
            off.sort_unstable();
            hits = off.len();
            shift += off.get(off.len() / 2).copied().unwrap_or(0);
        }
        // Another speed has to be clearly better than the film's own.
        if best.map_or(true, |b| hits > if b.1 == 1.0 { b.0 + b.0 / 10 } else { b.0 }) {
            best = Some((hits, scale, shift));
        }
    }
    let (hits, scale, shift) = best?;
    let lines = at_scale(starts, scale);
    // How close together the lines are, there and in the whole film.
    let chance = |from: i64, to: i64| {
        let k = lines.partition_point(|t| *t <= to) - lines.partition_point(|t| *t < from);
        (k as i64 * 2 * NEAR) as f64 / (to - from).max(1) as f64
    };
    let p = chance(lines[0], lines[lines.len() - 1]).max(chance(shows[0] + shift, shows[n - 1] + shift)).clamp(0.02, 0.95);
    if hits * 20 >= n * 11 && certain(hits, n, p) {
        Some(Fit { scale, pieces: alloc::vec![Piece { from: i64::MIN, offset: -shift }], hits, of: n })
    } else {
        None
    }
}

/// Those near this place in the film, at most LIVE_MOST.
fn around(mut times: Vec<i64>, pos: i64) -> Vec<i64> {
    times.retain(|t| (t - pos).abs() <= LIVE_AROUND);
    times.sort_unstable();
    times.dedup_by(|b, a| *b - *a < 20);
    times.sort_by_key(|t| (t - pos).abs());
    times.truncate(LIVE_MOST);
    times.sort_unstable();
    times
}

/// With the times seen until now, `pos` is where the film is. NoReference: still too few.
/// The second value is how many times there were.
pub fn live(cues: &[SubtitleCue], tracks: Vec<Track>, pos: i64) -> (Outcome, usize) {
    let starts = spoken_starts(cues);
    let mut most = 0;
    let mut best: Option<Fit> = None;
    for t in tracks {
        let shows = around(t.times, pos);
        most = most.max(shows.len());
        if shows.len() < LIVE_LINES || starts.len() < MIN_LINES {
            continue;
        }
        if let Some(f) = meet(&starts, &shows) {
            if best.as_ref().map_or(true, |b| f.hits * b.of > b.hits * f.of) {
                best = Some(f);
            }
        }
    }
    let o = match best {
        Some(f) => Outcome::Fit(f),
        None if most < LIVE_LINES => Outcome::NoReference,
        None => Outcome::NoFit,
    };
    (o, most)
}

pub fn run(cues: &[SubtitleCue], tracks: Vec<Track>) -> Outcome {
    let mut tracks: Vec<Track> = tracks
        .into_iter()
        .map(|mut t| {
            t.times.sort_unstable();
            t.times.dedup_by(|b, a| *b - *a < 20);
            t
        })
        .filter(|t| t.times.len() >= MIN_LINES)
        .collect();
    // Tracks with only the signs or the foreign parts say little.
    let most = tracks.iter().map(|t| t.times.len()).max().unwrap_or(0);
    tracks.retain(|t| t.times.len() * 5 >= most);
    if tracks.is_empty() {
        return Outcome::NoReference;
    }
    tracks.sort_by_key(|t| (!t.same_language, usize::MAX - t.times.len()));
    let starts = spoken_starts(cues);
    if starts.len() < MIN_LINES {
        return Outcome::NoFit;
    }
    let mut best: Option<Fit> = None;
    for t in tracks.iter().take(8) {
        if let Some(f) = compare(&starts, &t.times) {
            if best.as_ref().map_or(true, |b| f.hits > b.hits) {
                best = Some(f);
            }
        }
        if best.as_ref().map_or(false, |b| b.hits * 5 >= b.of * 4) {
            break;
        }
    }
    best.map_or(Outcome::NoFit, Outcome::Fit)
}

impl Fit {
    fn place(&self, start: i64, t: i64) -> i64 {
        let p = self.pieces.iter().rev().find(|p| p.from <= start).or(self.pieces.first());
        whole(t as f64 * self.scale) + p.map_or(0, |p| p.offset)
    }

    /// The largest correction, in ms.
    pub fn most(&self, cues: &[SubtitleCue]) -> i64 {
        cues.iter().map(|c| (self.place(c.start_ms as i64, c.start_ms as i64) - c.start_ms as i64).abs()).max().unwrap_or(0)
    }

    pub fn apply(&self, cues: &mut Vec<SubtitleCue>) {
        for c in cues.iter_mut() {
            let (a, b) = (c.start_ms as i64, c.end_ms as i64);
            c.start_ms = self.place(a, a).max(0) as u64;
            c.end_ms = self.place(a, b).max(0) as u64;
        }
        cues.retain(|c| c.end_ms > 0);
        cues.sort_by_key(|c| c.start_ms);
    }
}
