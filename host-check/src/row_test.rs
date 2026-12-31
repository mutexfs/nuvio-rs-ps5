//! The row of pictures while the bar is moved: how it moves, and what it looks like.

use std::collections::HashMap;

use crate::gfx::{self, HEIGHT, WIDTH};
use crate::gpu_soft;
use crate::gpu_soft::nuvio_ui_texture;
use crate::gpu_ui::Quad;
use crate::save_png;
use crate::scrub::{pace, Found, Pictures, Row, DIGIT_SCALE, FILM, TILE};

const END: i64 = 10_139_000;

/// A film with a picture every `every` ms, up to `known`.
struct Film {
    every: i64,
    known: i64,
    there: HashMap<i32, bool>,
    loads: u32,
    most: u32,
}

impl Film {
    fn new(every: i64, known: i64) -> Self {
        Film { every, known, there: HashMap::new(), loads: 0, most: 0 }
    }
}

impl Pictures for Film {
    fn find(&mut self, ms: i64) -> Found {
        let at = ((ms + self.every / 2) / self.every * self.every).min(self.known / self.every * self.every);
        let off = (at - ms).abs();
        Found { id: if off < 45_000 { (at / 1000) as i32 + 1 } else { 0 }, off }
    }
    fn there(&mut self, id: i32) -> bool {
        self.there.contains_key(&id)
    }
    fn load(&mut self, ms: i64) -> Option<(i32, u32, u32)> {
        let id = self.find(ms).id;
        self.loads += 1;
        self.there.insert(id, true);
        // A scene per minute: hills in front of a sky, moved a little every time.
        let (w, h) = (480u32, 200u32);
        let n = id as u32;
        let scene = n / 60 * 2_654_435 % 360;
        let px: Vec<u32> = (0..w * h).map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let hill = 120.0 + 30.0 * ((x + n as f32 * 3.0) / 60.0).sin() + 14.0 * (x / 23.0 + scene as f32).cos();
            let sun = (x - 380.0 + (n % 60) as f32 * 4.0).hypot(y - 60.0) < 24.0;
            let (r, g, b) = if sun { (250, 220, 150) } else if y > hill { (30 + scene / 5, 50 + scene / 9, 40) } else { (60 + scene / 3 + y as u32 / 3, 90 + y as u32 / 2, 200 - scene / 3) };
            0xFF00_0000 | r << 16 | g << 8 | b
        }).collect();
        nuvio_ui_texture(FILM | id as u32, px.as_ptr(), w as i32, h as i32, 0);
        Some((id, w, h))
    }
}

fn film_id(q: &Quad) -> Option<i32> {
    (q.tex & FILM != 0).then_some((q.tex & !FILM) as i32)
}

/// Middle of the box of a tile, by its picture.
fn places(row: &Row) -> HashMap<i32, f32> {
    row.quads().1.iter().filter_map(|q| Some((film_id(q)?, q.rect[0] + q.rect[2] / 2.0))).collect()
}

pub fn motion() {
    gfx::set_zoom(100);
    let place = gfx::row_place();
    let frame = |row: &mut Row, film: &mut Film| {
        row.tick(2);
        let before = film.loads;
        row.draw(&place, film);
        film.most = film.most.max(film.loads - before);
        for q in row.quads().1 {
            for v in q.rect.iter().chain(&q.top).chain(&q.params) {
                assert!(v.is_finite());
            }
        }
    };

    // Held for 12 s through every pace, then let go: no jump, never back, rests on a tile.
    let (mut row, mut film) = (Row::new(), Film::new(10_000, END));
    row.start(1_234_000, END);
    let (mut last, mut seen, mut was) = (row.middle(), places(&row), 0.0f32);
    for f in 0..720 {
        if f % 7 == 0 {
            row.hold(1, pace(f * 1000 / 60, false));
        }
        frame(&mut row, &mut film);
        let now = places(&row);
        // Every picture that stays on the screen moves on evenly, also while it gets faster.
        let moved: Vec<f32> = now.iter().filter_map(|(id, x)| Some(seen.get(id)? - x)).collect();
        if !moved.is_empty() {
            let (low, high) = moved.iter().fold((f32::MAX, f32::MIN), |m, v| (m.0.min(*v), m.1.max(*v)));
            assert!(low > -0.5 && high < 230.0, "frame {}: {} to {}", f, low, high);
            assert!(f < 3 || (high - was).abs() < 24.0, "frame {}: from {} to {}", f, was, high);
            was = high;
        }
        seen = now;
        assert!(row.middle() >= last, "went back");
        last = row.middle();
    }
    assert!(film.most <= 1, "{} pictures in one frame", film.most);
    row.release();
    let target = row.target();
    assert!(target >= last && target % TILE == 0);
    for _ in 0..90 {
        frame(&mut row, &mut film);
        assert!(row.middle() >= last && row.middle() <= target);
        last = row.middle();
        assert_eq!(row.target(), target);
    }
    assert_eq!(row.middle(), target);
    let x = places(&row)[&(target as i32 / 1000 + 1)];
    assert!((x - 960.0).abs() < 0.01, "rests at {}", x);

    // One press after that is ten seconds, and quick presses add up.
    row.tap(1, 1);
    assert_eq!((row.target(), row.time()), (target + 10_000, target + 10_000));
    row.tap(1, 1);
    row.tap(-1, 1);
    row.tap(-1, 1);
    row.tap(-1, 1);
    assert_eq!(row.target(), target - 10_000);
    for _ in 0..90 {
        frame(&mut row, &mut film);
    }
    assert_eq!(row.middle(), target - 10_000);

    // A minute is six tiles on, and from between two tiles never less than a minute.
    for (from, dir, to) in [(370_000, 1, 430_000), (363_000, 1, 430_000), (363_000, -1, 300_000), (430_000, -1, 370_000), (20_000, -1, 0)] {
        row.start(from, END);
        row.tap(dir, 6);
        assert_eq!((row.target(), row.time()), (to, to));
        row.tap(1, 6);
        assert_eq!(row.target(), to + 60_000);
        for _ in 0..120 {
            frame(&mut row, &mut film);
        }
        // Another one: straight there, nothing slides, and no tile that was filled is ever empty.
        row.tap(-1, 6);
        assert_eq!((row.middle(), row.time()), (to, to));
        row.tap(1, 6);
        for _ in 0..120 {
            frame(&mut row, &mut film);
            assert_eq!((row.middle(), row.time()), (to + 60_000, to + 60_000));
            assert!(places(&row).len() >= 3, "empty");
        }
        // The neighbours are ten seconds away, as always.
        let at = places(&row);
        assert_eq!(row.middle(), to + 60_000);
        assert!(at.contains_key(&((to + 70_000) as i32 / 1000 + 1)) && at.contains_key(&((to + 50_000) as i32 / 1000 + 1)));
    }

    // Both ends can be reached, also at full speed, and nothing goes past them.
    for (dir, long, end) in [(1, false, END), (1, true, END), (-1, false, 0), (-1, true, 0)] {
        row.start(5_000_000, END);
        for f in 0..3600 {
            row.hold(dir, pace(f * 1000 / 60, long));
            frame(&mut row, &mut film);
            assert!((0..=END).contains(&row.middle()));
        }
        row.release();
        for _ in 0..90 {
            frame(&mut row, &mut film);
        }
        assert!((row.target() - end).abs() < 10_000 && row.middle() == row.target(), "{} {}: {}", dir, long, row.target());
    }
    row.stop();
    let mut left = 0;
    while row.visible() {
        frame(&mut row, &mut film);
        left += 1;
    }
    assert!(left < 40, "{} frames to go away", left);

    // A short clip, and a screen that is late.
    row.start(3_000, 6_000);
    for f in 0..400 {
        row.hold(1, 30.0);
        row.tick(1 + f % 13);
        row.draw(&place, &mut film);
        assert!(row.target() <= 6_000);
    }
    println!("PASS row of pictures moves evenly");
}

pub fn pictures(name: &str, mut under: impl FnMut(&mut [u32], &[Quad])) {
    let mut fb = vec![0u32; WIDTH * HEIGHT];
    let mut row = Row::new();
    row.set_digits(gfx::row_digits(&mut fb, |i, px, w, h| {
        assert_eq!(h, 40 * DIGIT_SCALE);
        nuvio_ui_texture(Row::digit_texture(i), px.as_ptr(), w as i32, h as i32, 0);
    }));
    assert!(fb.iter().all(|&p| p == 0));
    let mut show = |row: &mut Row, what: &str| {
        let (back, quads) = row.quads();
        under(&mut fb, &quads[..back]);
        gpu_soft::over(&mut fb, &quads[back..]);
        save_png(&format!("/work/previews/row_{}_{}.png", what, name), &fb);
    };
    let place = gfx::row_place();
    let mut film = Film::new(10_000, 4_000_000);
    row.start(3_800_000, END);
    for f in 0..140i64 {
        if f < 100 {
            row.hold(1, pace(f * 1000 / 60, false));
        } else {
            row.release();
        }
        row.tick(2);
        row.draw(&place, &mut film);
        match f {
            40 => show(&mut row, "gliding"),
            97 => show(&mut row, "faster"),
            _ => {}
        }
    }
    show(&mut row, "resting");
    row.tap(1, 6);
    for _ in 0..8 {
        row.tick(2);
        row.draw(&place, &mut film);
    }
    show(&mut row, "minute");
    // Only one picture per minute is known: the others stand in, darker.
    let mut film = Film::new(60_000, 4_100_000);
    row.start(4_040_000, END);
    for _ in 0..60 {
        row.tick(2);
        row.draw(&place, &mut film);
    }
    show(&mut row, "waiting");
}
