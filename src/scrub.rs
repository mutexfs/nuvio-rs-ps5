//! The row of pictures while the bar is moved.
//!
//! Everything that moves here is drawn by the GPU, over the film and over the controls, which
//! stay as they are. So one step costs a few boxes, and the row can follow the screen at 60 or
//! 120 pictures a second while the film underneath has 24.
//!
//! Places are counted in tiles, ten seconds each, always: tile k is the film at k * TILE. The row
//! glides while a button is held and comes to rest on a tile.

use alloc::vec::Vec;

use crate::gpu_ui::Quad;

/// ms from one tile to the next.
pub const TILE: i64 = 10_000;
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
    at: f32,
    speed: f32,
    goal: Option<f32>,
    /// `goal` comes from a press: the time shows it at once.
    pressed: bool,
    /// Tiles per second wanted while held.
    push: f32,
    end: i64,
    /// Tiles the bar is still behind after a long step.
    lag: f32,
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

/// How fast the row moves after `held` ms, in tiles per second. `long` is for the shoulder buttons.
pub fn pace(held: i64, long: bool) -> f32 {
    match held {
        h if h > 5000 || long && h > 1200 => 30.0,
        h if h > 2800 || long => 18.0,
        h if h > 1200 => 11.0,
        _ => 6.0,
    }
}

impl Row {
    pub fn new() -> Self {
        Row {
            on: false, at: 0.0, speed: 0.0, goal: None, pressed: false, push: 0.0, end: 0, lag: 0.0, show: 0.0,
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
        self.at = ms.clamp(0, self.end) as f32 / TILE as f32;
    }

    pub fn stop(&mut self) {
        self.on = false;
        self.speed = 0.0;
        self.push = 0.0;
        self.goal = Some(self.at);
    }

    /// The place the row stands for.
    pub fn target(&self) -> i64 {
        (near(self.goal.unwrap_or(self.at)) * TILE).clamp(0, self.end)
    }

    /// The tile in the middle right now.
    pub fn middle(&self) -> i64 {
        (near(self.at) * TILE).clamp(0, self.end)
    }

    /// What the clock says: after a press where it goes, while gliding what is in the middle.
    pub fn time(&self) -> i64 {
        if self.pressed { self.target() } else { self.middle() }
    }

    /// Where the next pictures are needed, ms from here: further apart when it moves fast.
    pub fn heading(&self) -> i64 {
        let v = if self.push != 0.0 { self.push } else { self.speed };
        let far = (v.abs() / 6.0) as i64;
        far.max(1) * if v < 0.0 { -TILE } else { TILE }
    }

    fn last(&self) -> f32 {
        (self.end / TILE) as f32
    }

    /// One press: so many tiles on. From between two tiles, more than one is never less than that.
    pub fn tap(&mut self, dir: i32, tiles: i64) {
        self.push = 0.0;
        let from = self.goal.unwrap_or(self.at);
        let by = tiles as f32;
        let to = match (tiles > 1, dir > 0) {
            (false, _) => near(from) as f32 + dir.signum() as f32,
            (true, true) => -floor(-(from + by) + 0.001),
            (true, false) => floor(from - by + 0.001),
        };
        let to = to.clamp(0.0, self.last());
        self.goal = Some(to);
        self.pressed = true;
        if tiles > 1 {
            self.skip(near((to - from).abs()), dir);
        }
    }

    /// A long step: every picture turns into the one that takes its place, and the row does not slide.
    fn skip(&mut self, tiles: i64, dir: i32) {
        if tiles <= 0 {
            return;
        }
        let by = tiles * dir.signum() as i64;
        self.at += by as f32;
        self.lag -= by as f32;
        for c in self.cells.iter_mut() {
            c.ms += by * TILE;
            if c.now > 0 {
                c.before = c.now;
                c.now = 0;
            }
            c.mix = 0.0;
        }
    }

    /// Held: tiles a second from pace().
    pub fn hold(&mut self, dir: i32, tiles: f32) {
        self.goal = None;
        self.pressed = false;
        self.push = dir.signum() as f32 * tiles;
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
        self.goal = Some(to.clamp(0.0, self.last()));
    }

    /// Moves on by `n` times 1/120 s: whole refreshes of a screen with 60 or 120 Hz, so that the
    /// clock's own small errors cannot be seen.
    pub fn tick(&mut self, n: i64) {
        let dt = n.clamp(1, 8) as f32 / 120.0;
        self.frames += 1;
        self.show += ((self.on as i32 as f32) - self.show) * ease(dt / 0.07);
        self.lag -= self.lag * ease(dt / 0.08);
        if !self.on {
            return;
        }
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
        let last = self.last();
        if self.goal.is_none() && (self.at < 0.0 || self.at > last) {
            self.at = self.at.clamp(0.0, last);
            self.speed = 0.0;
        }
        for c in self.cells.iter_mut() {
            // The old picture stays until the new one is there.
            if c.now > 0 || c.before == 0 {
                c.mix = (c.mix + dt / FADE).min(1.0);
            }
            c.seen = false;
        }
    }

    /// The pictures for one tile: looked up, and at most one brought in per frame.
    fn cell(&mut self, ms: i64, from: &mut dyn Pictures, loads: &mut i32) -> usize {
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
            if c.now > 0 {
                c.before = c.now;
            }
            c.now = id;
            c.mix = 0.0;
        }
        // One from further away only stands in for the right one.
        let want = if found.off <= TILE / 2 { 1.0 } else { 0.42 };
        c.light = if c.mix == 0.0 && c.before == 0 { want } else { c.light + (want - c.light) * 0.2 };
        // The GPU may have needed the room.
        if c.now > 0 && !from.there(c.now) {
            c.now = 0;
        }
        if c.before > 0 && (c.mix >= 1.0 || found.id == 0 || !from.there(c.before)) {
            c.before = 0;
        }
        i
    }

    /// Makes the boxes of one frame.
    pub fn draw(&mut self, p: &Place, from: &mut dyn Pictures) {
        self.quads.clear();
        let show = self.show.clamp(0.0, 1.0);
        let z = p.zoom;
        self.quads.push(Quad { top: [0.0; 4], ..boxed([0.0, 400.0, 1920.0, 680.0], 0.0, [0.0, 0.0, 0.0, 0.8 * show]) });
        self.back = self.quads.len();
        let (w, h) = self.size;
        let mid = p.width / 2.0;
        let line = p.floor - h / 2.0 + (1.0 - show) * 22.0;
        let mut loads = 1;

        // The outer ones first, so that the middle lies on top; pictures are looked for the other way round.
        let here = near(self.at);
        let mut tiles: Vec<(i64, f32)> = Vec::new();
        for n in 0..=SIDE {
            for k in if n == 0 { [here, i64::MIN] } else if self.speed < 0.0 { [here - n, here + n] } else { [here + n, here - n] } {
                if k != i64::MIN && k >= 0 && k * TILE <= self.end {
                    tiles.push((k * TILE, k as f32 - self.at));
                }
            }
        }
        let place = |d: f32| mid + d * (w * SMALL + GAP) + d.clamp(-1.0, 1.0) * w * (1.0 - SMALL) / 2.0;
        let mut found: Vec<(usize, f32)> = Vec::new();
        for &(ms, d) in &tiles {
            if (place(d) - mid).abs() - w * SMALL / 2.0 < mid {
                found.push((self.cell(ms, from, &mut loads), d));
            }
        }
        found.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        let a = show;
        for &(i, d) in &found {
            let c = &self.cells[i];
            let close = (1.0 - d.abs()).max(0.0);
            let k = SMALL + (1.0 - SMALL) * close * close * (3.0 - 2.0 * close);
            let (tw, th) = (w * k, h * k);
            let x = place(d);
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
        let part = if self.end > 0 { ((self.at + self.lag) * TILE as f32 / self.end as f32).clamp(0.0, 1.0) } else { 0.0 };
        let fill = (p.right - p.left) * part;
        if fill > 8.0 {
            self.quads.push(boxed([p.left * z, p.bar * z, fill * z, 8.0 * z], 4.0 * z, [1.0; 4]));
        }
        self.quads.push(boxed([(p.left + fill - 11.0) * z, (p.bar - 7.0) * z, 22.0 * z, 22.0 * z], 11.0 * z, [1.0; 4]));

        let (text, n) = clock(self.time() / 1000);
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
