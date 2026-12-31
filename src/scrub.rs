//! The row of pictures while the bar is moved.
//!
//! Everything that moves here is drawn by the GPU, over the film and over the controls, which
//! stay as they are. So one step costs a few boxes, and the row can follow the screen at 60 or
//! 120 pictures a second while the film underneath has 24.
//!
//! Places are counted in tiles: tile k is the film at k * step. The row glides while a button is
//! held and comes to rest on a tile.

use alloc::vec::Vec;

use crate::gpu_ui::Quad;

/// Tiles to each side of the middle that can be seen, one more while moving.
const SIDE: i64 = 4;
/// The middle picture at its widest, and the others compared with it.
const WIDE: f32 = 480.0;
const TALL: f32 = 270.0;
const SMALL: f32 = 0.75;
const GAP: f32 = 18.0;
/// How quickly the row settles: 1 / seconds.
const SPRING: f32 = 13.0;
const FADE: f32 = 0.16;
/// Digits are drawn this much larger than shown, for a 4K screen.
pub const DIGIT_SCALE: usize = 2;
pub const DIGIT_PX: f32 = 30.0;

/// Numbers of the textures: pictures of the film, and the digits.
pub const FILM: u32 = 0x2000_0000;
const DIGIT: u32 = 0x1000_0000;

/// Where the parts are, in the canvas of gfx.rs, and its size on the screen.
#[derive(Clone, Copy)]
pub struct Place {
    pub left: f32,
    pub right: f32,
    pub bar: f32,
    /// Lower edge of the pictures.
    pub floor: f32,
    /// Upper edge of the time.
    pub time: f32,
    pub width: f32,
    pub height: f32,
    pub zoom: f32,
}

/// What is known about the picture of a place.
pub struct Found {
    /// 0: nothing near.
    pub id: i32,
    /// How far away it was taken, ms.
    pub off: i64,
}

/// Where the pictures come from.
pub trait Pictures {
    fn find(&mut self, ms: i64) -> Found;
    /// The GPU has it, and it stays for this frame.
    fn there(&mut self, id: i32) -> bool;
    /// Bring it to the GPU. Its number and size, if that worked.
    fn load(&mut self, ms: i64) -> Option<(i32, u32, u32)>;
}

/// A tile that is or was just visible.
struct Cell {
    ms: i64,
    now: i32,
    before: i32,
    /// 0 to 1: how much of `now` covers `before`.
    mix: f32,
    light: f32,
    seen: bool,
}

pub struct Row {
    on: bool,
    /// ms between two tiles.
    step: i64,
    at: f32,
    speed: f32,
    goal: Option<f32>,
    /// Tiles per second wanted while held.
    push: f32,
    next_step: i64,
    end: i64,
    /// The row that is being replaced after a change of step: its step, and the tile both share.
    old: Option<(i64, i64, f32)>,
    show: f32,
    cells: Vec<Cell>,
    size: (f32, f32),
    digits: [f32; 11],
    quads: Vec<Quad>,
    back: usize,
    pub frames: u32,
}

fn floor(v: f32) -> f32 {
    let i = v as i64 as f32;
    if i > v { i - 1.0 } else { i }
}

fn near(v: f32) -> i64 {
    floor(v + 0.5) as i64
}

/// 1 - e^(-x), good enough for easing.
fn ease(x: f32) -> f32 {
    let x = x.max(0.0);
    1.0 - 1.0 / (1.0 + x + x * x * 0.5 + x * x * x / 6.0)
}

/// How fast the row moves after `held` ms: ms between tiles, and tiles per second.
/// `long` is for the shoulder buttons.
pub fn pace(held: i64, long: bool, turbo: bool) -> (i64, f32) {
    if long {
        return if held > 3000 { (300_000, 4.0) } else { (60_000, 4.0) };
    }
    match held {
        h if h > 8000 => (120_000, 6.0),
        h if h > 4000 => (60_000, 6.0),
        h if h > 1500 || turbo => (30_000, 6.0),
        _ => (10_000, 5.0),
    }
}

impl Row {
    pub fn new() -> Self {
        Row {
            on: false, step: 10_000, at: 0.0, speed: 0.0, goal: None, push: 0.0, next_step: 0, end: 0, old: None, show: 0.0,
            cells: Vec::new(), size: (WIDE, TALL), digits: [0.0; 11], quads: Vec::new(), back: 0, frames: 0,
        }
    }

    /// The bar is being moved with it.
    pub fn on(&self) -> bool {
        self.on
    }

    /// Something of it is still on the screen.
    pub fn visible(&self) -> bool {
        self.on || self.show > 0.02
    }

    /// Width of every digit and of the colon, on the canvas.
    pub fn set_digits(&mut self, widths: [f32; 11]) {
        self.digits = widths;
    }

    pub fn digit_texture(i: usize) -> u32 {
        DIGIT | (i as u32 + 1)
    }

    /// Opens at `ms` of a film that can be watched up to `end`.
    pub fn start(&mut self, ms: i64, end: i64) {
        let size = self.size;
        let digits = self.digits;
        *self = Row { size, digits, on: true, end: end.max(0), ..Row::new() };
        self.at = ms.clamp(0, self.end) as f32 / self.step as f32;
    }

    pub fn stop(&mut self) {
        self.on = false;
        self.speed = 0.0;
        self.push = 0.0;
        self.goal = Some(self.at);
    }

    /// The place the row stands for.
    pub fn target(&self) -> i64 {
        (near(self.goal.unwrap_or(self.at)) * self.step).clamp(0, self.end)
    }

    /// The tile in the middle right now.
    pub fn middle(&self) -> i64 {
        (near(self.at) * self.step).clamp(0, self.end)
    }

    /// Step between tiles, negative on the way back.
    pub fn heading(&self) -> i64 {
        if self.speed < 0.0 || self.push < 0.0 { -self.step } else { self.step }
    }

    fn last(&self) -> f32 {
        (self.end / self.step) as f32
    }

    /// One press: one tile, in the finest steps.
    pub fn tap(&mut self, dir: i32, step: i64) {
        self.push = 0.0;
        self.next_step = 0;
        self.change(step);
        let from = self.goal.unwrap_or(near(self.at) as f32);
        self.goal = Some((from + dir.signum() as f32).clamp(0.0, self.last()));
    }

    /// Held: `step` and `tiles` a second from pace().
    pub fn hold(&mut self, dir: i32, step: i64, tiles: f32) {
        // Close to an end the steps are fine again, so that it can be reached.
        let here = (self.at * self.step as f32) as i64;
        let room = if dir > 0 { self.end - here } else { here };
        self.goal = None;
        self.push = dir.signum() as f32 * tiles;
        self.next_step = if room < step * 2 { 10_000 } else { step };
    }

    /// Let go: comes to rest on the next tile.
    pub fn release(&mut self) {
        if self.push == 0.0 {
            return;
        }
        // Far enough ahead that it never swings back.
        let to = self.at + self.speed / SPRING;
        let to = if self.push > 0.0 { -floor(-to) } else { floor(to) };
        self.push = 0.0;
        self.next_step = 0;
        self.goal = Some(to.clamp(0.0, self.last()));
    }

    /// Other steps are only possible where both rows have a tile: the picture in the middle stays.
    fn change(&mut self, step: i64) {
        let here = near(self.at);
        let ms = here * self.step;
        if step == self.step || step <= 0 || ms % step != 0 {
            return;
        }
        let rest = self.at - here as f32;
        let to_goal = self.goal.map(|g| g - here as f32);
        self.old = Some((self.step, ms, 1.0));
        self.step = step;
        self.at = (ms / step) as f32 + rest;
        self.goal = to_goal.map(|_| (ms / step) as f32);
    }

    /// Moves on by `n` times 1/120 s: whole refreshes of a screen with 60 or 120 Hz, so that the
    /// clock's own small errors cannot be seen.
    pub fn tick(&mut self, n: i64) {
        let dt = n.clamp(1, 8) as f32 / 120.0;
        self.frames += 1;
        self.show += ((self.on as i32 as f32) - self.show) * ease(dt / 0.07);
        if !self.on {
            return;
        }
        let was = self.at;
        match self.goal {
            Some(goal) => {
                // A spring without swinging, worked out exactly so that any dt is fine.
                let d = self.at - goal;
                let e = 1.0 - ease(SPRING * dt);
                let b = self.speed + SPRING * d;
                self.at = goal + (d + b * dt) * e;
                self.speed = (self.speed - SPRING * b * dt) * e;
                if (self.at - goal).abs() < 0.0015 && self.speed.abs() < 0.02 {
                    self.at = goal;
                    self.speed = 0.0;
                }
            }
            None => {
                self.speed += (self.push - self.speed) * ease(dt / 0.13);
                self.at += self.speed * dt;
            }
        }
        // A new step waits for the next tile that both have.
        if self.next_step > 0 && self.next_step != self.step && near(was) != near(self.at) {
            self.change(self.next_step);
        }
        let last = self.last();
        if self.goal.is_none() && (self.at < 0.0 || self.at > last) {
            self.at = self.at.clamp(0.0, last);
            self.speed = 0.0;
        }
        if let Some((_, _, left)) = &mut self.old {
            *left -= dt / 0.2;
            if *left <= 0.0 {
                self.old = None;
            }
        }
        for c in self.cells.iter_mut() {
            c.mix = (c.mix + dt / FADE).min(1.0);
            c.seen = false;
        }
    }

    /// The pictures for one tile: looked up, and at most one brought in per frame.
    fn cell(&mut self, ms: i64, step: i64, from: &mut dyn Pictures, loads: &mut i32) -> usize {
        let i = match self.cells.iter().position(|c| c.ms == ms) {
            Some(i) => i,
            None => {
                self.cells.push(Cell { ms, now: 0, before: 0, mix: 1.0, light: 1.0, seen: true });
                self.cells.len() - 1
            }
        };
        let found = from.find(ms);
        let mut id = found.id;
        if id > 0 && !from.there(id) {
            id = 0;
            if *loads > 0 {
                *loads -= 1;
                if let Some((got, w, h)) = from.load(ms) {
                    id = got;
                    if w > 0 && h > 0 {
                        let k = (WIDE / w as f32).min(TALL / h as f32);
                        self.size = (w as f32 * k, h as f32 * k);
                    }
                }
            }
        }
        let c = &mut self.cells[i];
        c.seen = true;
        if id > 0 && id != c.now {
            c.before = c.now;
            c.now = id;
            c.mix = 0.0;
        }
        // One from further away only stands in for the right one.
        let want = if found.off <= (step * 2 / 5).max(5_000) { 1.0 } else { 0.42 };
        c.light = if c.mix == 0.0 && c.before == 0 { want } else { c.light + (want - c.light) * 0.2 };
        // The GPU may have needed the room.
        if c.now > 0 && !from.there(c.now) {
            c.now = 0;
        }
        if c.before > 0 && (c.mix >= 1.0 || !from.there(c.before)) {
            c.before = 0;
        }
        i
    }

    /// Makes the boxes of one frame.
    pub fn draw(&mut self, p: &Place, from: &mut dyn Pictures) {
        self.quads.clear();
        let show = self.show.clamp(0.0, 1.0);
        let z = p.zoom;
        self.quads.push(boxed([0.0, 0.0, 1920.0, 1080.0], 0.0, [0.0, 0.0, 0.0, 0.5 * show]));
        self.back = self.quads.len();
        let (w, h) = self.size;
        let mid = p.width / 2.0;
        let line = p.floor - h / 2.0 + (1.0 - show) * 22.0;
        let mut loads = 1;

        // The outer ones first, so that the middle lies on top; pictures are looked for the other way round.
        let here = near(self.at);
        let mut tiles: Vec<(i64, i64, f32, f32)> = Vec::new();
        for n in 0..=SIDE {
            for k in if n == 0 { [here, i64::MIN] } else if self.speed < 0.0 { [here - n, here + n] } else { [here + n, here - n] } {
                if k != i64::MIN && k >= 0 && k * self.step <= self.end {
                    tiles.push((k * self.step, self.step, k as f32 - self.at, show));
                }
            }
        }
        if let Some((step, shared, left)) = self.old {
            let off = (shared / self.step) as f32 - self.at;
            for n in 1..=SIDE {
                for k in [n, -n] {
                    let ms = shared + k * step;
                    if ms >= 0 && ms <= self.end {
                        // Below the new ones.
                        tiles.push((ms, step, off + k as f32, -show * left));
                    }
                }
            }
        }
        let place = |d: f32| mid + d * (w * SMALL + GAP) + d.clamp(-1.0, 1.0) * w * (1.0 - SMALL) / 2.0;
        let shared = self.old.map_or(-1, |o| o.1);
        let mut found: Vec<(usize, f32, f32)> = Vec::new();
        for &(ms, step, d, a) in &tiles {
            if (place(d) - mid).abs() - w * SMALL / 2.0 < mid {
                // The row that goes away takes no time from the new one.
                let mut none = 0;
                let i = self.cell(ms, step, from, if a < 0.0 { &mut none } else { &mut loads });
                found.push((i, d, a));
            }
        }
        let fresh = self.old.map_or(1.0, |o| 1.0 - o.2);
        found.sort_by(|a, b| (a.2 >= 0.0).cmp(&(b.2 >= 0.0)).then(b.1.abs().total_cmp(&a.1.abs())));
        for &(i, d, a) in &found {
            let c = &self.cells[i];
            let close = (1.0 - d.abs()).max(0.0);
            let k = SMALL + (1.0 - SMALL) * close * close * (3.0 - 2.0 * close);
            let (tw, th) = (w * k, h * k);
            let x = place(d);
            // While the steps change, only the one in the middle is there the whole time.
            let a = if a < 0.0 { -a } else if c.ms == shared { a } else { a * fresh };
            let rect = [(x - tw / 2.0) * z, (line - th / 2.0) * z, tw * z, th * z];
            let r = 12.0 * z;
            let edge = (close * 2.0 - 1.0).max(0.0) * a;
            if edge > 0.01 {
                let e = 4.0 * z;
                self.quads.push(boxed([rect[0] - e, rect[1] - e, rect[2] + 2.0 * e, rect[3] + 2.0 * e], r + e, [1.0, 1.0, 1.0, edge]));
            }
            self.quads.push(boxed(rect, r, [0.10, 0.10, 0.115, a]));
            let l = c.light * (0.72 + 0.28 * close);
            if c.before > 0 {
                self.quads.push(picture(rect, r, FILM | c.before as u32, [l, l, l, a]));
            }
            if c.now > 0 {
                self.quads.push(picture(rect, r, FILM | c.now as u32, [l, l, l, a * c.mix]));
            }
        }
        self.cells.retain(|c| c.seen);
        if self.on {
            self.bar(p);
        }
    }

    /// The filled part of the bar, its knob and the time under the middle picture.
    fn bar(&mut self, p: &Place) {
        let z = p.zoom;
        let part = if self.end > 0 { (self.at * self.step as f32 / self.end as f32).clamp(0.0, 1.0) } else { 0.0 };
        let fill = (p.right - p.left) * part;
        if fill > 8.0 {
            self.quads.push(boxed([p.left * z, p.bar * z, fill * z, 8.0 * z], 4.0 * z, [1.0; 4]));
        }
        self.quads.push(boxed([(p.left + fill - 11.0) * z, (p.bar - 7.0) * z, 22.0 * z, 22.0 * z], 11.0 * z, [1.0; 4]));

        let (text, n) = clock(self.middle() / 1000);
        let wide: f32 = text[..n].iter().map(|&d| self.digits[d]).sum();
        let mid = p.width / 2.0;
        self.quads.push(boxed([(mid - wide / 2.0 - 22.0) * z, p.time * z, (wide + 44.0) * z, 56.0 * z], 16.0 * z, [1.0, 1.0, 1.0, 0.95]));
        let mut x = mid - wide / 2.0;
        for &d in &text[..n] {
            // Textures have the height of the line and some air to each side.
            let rect = [(x - DIGIT_PAD) * z, (p.time + 8.0) * z, (self.digits[d] + 2.0 * DIGIT_PAD) * z, DIGIT_H * z];
            self.quads.push(picture(rect, 0.0, Row::digit_texture(d), [0.063, 0.063, 0.07, 1.0]));
            x += self.digits[d];
        }
    }

    /// The boxes under the controls, and all of them.
    pub fn quads(&self) -> (usize, &[Quad]) {
        (self.back, &self.quads)
    }
}

/// Air around a digit in its texture, and the height of that, on the canvas.
pub const DIGIT_PAD: f32 = 2.0;
pub const DIGIT_H: f32 = 40.0;

/// h:mm:ss or m:ss as numbers of digits, 10 is the colon.
fn clock(s: i64) -> ([usize; 9], usize) {
    let (h, m, s) = ((s / 3600) as usize, (s / 60 % 60) as usize, (s % 60) as usize);
    let mut out = [0; 9];
    let mut n = 0;
    let mut put = |d: usize| {
        if n < 9 {
            out[n] = d;
            n += 1;
        }
    };
    if h > 0 {
        if h > 9 {
            put(h / 10 % 10);
        }
        put(h % 10);
        put(10);
        put(m / 10);
    } else if m > 9 {
        put(m / 10);
    }
    put(m % 10);
    put(10);
    put(s / 10);
    put(s % 10);
    (out, n)
}

fn boxed(rect: [f32; 4], r: f32, c: [f32; 4]) -> Quad {
    Quad { rect, top: c, bottom: c, border: c, params: [r, 0.0, 0.0, 0.0], extra: [0.0; 4], clip: [0.0, 0.0, 1920.0, 1080.0], tex: 0, filled: 0, pad: [0; 2] }
}

fn picture(rect: [f32; 4], r: f32, tex: u32, c: [f32; 4]) -> Quad {
    Quad { params: [r, 0.0, 0.0, 3.0], extra: [0.0, 0.0, 1.0, 1.0], tex, ..boxed(rect, r, c) }
}
