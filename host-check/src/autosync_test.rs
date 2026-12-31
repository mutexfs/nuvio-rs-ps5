//! Auto sync with made-up films: other translations, other speeds, other cuts, and other films.

use crate::autosync::{run, Fit, Outcome, Track};
use crate::subtitles::SubtitleCue;

struct Dice(u64);
impl Dice {
    fn next(&mut self, n: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as i64 % n
    }
}

/// Lines of a film: start and end.
fn film(seed: u64, lines: usize) -> Vec<(i64, i64)> {
    let mut d = Dice(seed * 7919 + 13);
    let mut at = 20_000;
    (0..lines)
        .map(|_| {
            at += if d.next(12) == 0 { 8_000 + d.next(60_000) } else { 80 + d.next(2_500) };
            let start = at;
            at += 900 + d.next(3_500);
            (start, at)
        })
        .collect()
}

/// Another translation: some lines are missing, some are split, and nobody starts at the same moment.
fn other(seed: u64, film: &[(i64, i64)], loose: i64) -> Vec<(i64, i64)> {
    let mut d = Dice(seed * 104_729 + 7);
    let mut out = Vec::new();
    for &(a, b) in film {
        let j = d.next(2 * loose + 1) - loose;
        match d.next(20) {
            0 | 1 => {}
            2 | 3 if b - a > 2_000 => {
                out.push((a + j, (a + b) / 2));
                out.push(((a + b) / 2 + 40, b));
            }
            _ => out.push((a + j, b + d.next(300))),
        }
    }
    out
}

/// A Blu-ray says when a picture appears and when it goes away.
fn pictures(film: &[(i64, i64)]) -> Track {
    Track { same_language: false, times: film.iter().flat_map(|l| [l.0, l.1]).collect() }
}

fn texts(film: &[(i64, i64)]) -> Track {
    Track { same_language: true, times: film.iter().map(|l| l.0).collect() }
}

fn cues(film: &[(i64, i64)], place: impl Fn(i64) -> i64) -> Vec<SubtitleCue> {
    film.iter().map(|l| SubtitleCue { start_ms: place(l.0).max(0) as u64, end_ms: place(l.1).max(1) as u64, text: "Words".into() }).collect()
}

/// The share of lines that is within `near` ms of where it belongs.
fn right(fit: &Fit, wrong: &[SubtitleCue], good: &[SubtitleCue], near: i64) -> f64 {
    let mut w = wrong.to_vec();
    fit.apply(&mut w);
    assert_eq!(w.len(), good.len());
    w.iter().zip(good).filter(|(a, b)| (a.start_ms as i64 - b.start_ms as i64).abs() <= near).count() as f64 / good.len() as f64
}

pub fn all() {
    let t0 = std::time::Instant::now();
    let mut runs = 0;
    for seed in 1..=12u64 {
        let f = film(seed, 1_100);
        let mine = other(seed, &f, 120);
        let good = cues(&mine, |t| t);
        let ends = f[f.len() - 1].1;
        type Move = Box<dyn Fn(i64) -> i64>;
        let moves: Vec<(&str, Move)> = vec![
            ("in time", Box::new(|t| t)),
            ("late", Box::new(|t| t + 7_350)),
            ("early", Box::new(|t| t - 15_800)),
            ("far", Box::new(|t| t + 304_000)),
            ("PAL", Box::new(|t| (t as f64 * 24.0 / 25.025) as i64 - 2_000)),
            ("24 for 23.976", Box::new(|t| (t as f64 / 1.001) as i64 + 1_200)),
            ("a bit slow", Box::new(|t| (t as f64 * 1.00006) as i64 + 900)),
            ("one more scene", Box::new(move |t| if t > ends / 2 { t + 41_000 } else { t + 2_500 })),
            ("breaks", Box::new(move |t| t + 1_000 + t * 5 / ends * 12_000)),
        ];
        for (name, m) in &moves {
            for (kind, reference) in [("pictures", pictures(&f)), ("texts", texts(&f)), ("another language", pictures(&other(seed + 50, &f, 150)))] {
                let wrong = cues(&mine, m);
                runs += 1;
                match run(&wrong, vec![reference]) {
                    Outcome::Fit(fit) => {
                        let share = right(&fit, &wrong, &good, 250);
                        assert!(share > 0.97, "{} {} {}: {:.3} {:?}", seed, name, kind, share, fit);
                        if *name == "in time" {
                            assert!(fit.most(&wrong) <= 300, "{} {}: {:?}", seed, kind, fit);
                        }
                        if matches!(*name, "late" | "early" | "far" | "in time") {
                            assert!(fit.pieces.len() == 1, "{} {} {}: {:?}", seed, name, kind, fit);
                        }
                    }
                    o => panic!("{} {} {}: {:?}", seed, name, kind, o),
                }
            }
        }
    }
    // Another film never fits, however long or short the subtitles are.
    for seed in 1..=60u64 {
        for lines in [25, 60, 300, 1_100] {
            let (f, wrong) = (film(seed, 1_100), cues(&film(seed + 1_000, lines), |t| t));
            runs += 1;
            let o = run(&wrong, vec![pictures(&f), texts(&f)]);
            assert_eq!(o, Outcome::NoFit, "{} {}", seed, lines);
        }
    }
    // Nothing to compare with, only signs, and sounds without words.
    let f = film(5, 900);
    let good = cues(&f, |t| t + 5_000);
    assert_eq!(run(&good, vec![]), Outcome::NoReference);
    assert_eq!(run(&good, vec![texts(&f[..12])]), Outcome::NoReference);
    assert_eq!(run(&good[..10], vec![texts(&f)]), Outcome::NoFit);
    assert_eq!(run(&[], vec![texts(&f)]), Outcome::NoFit);
    let mut noisy = good.clone();
    for (i, c) in noisy.iter_mut().enumerate() {
        if i % 3 == 0 {
            c.text = "[door closes]\n(music)".into();
        }
    }
    match run(&noisy, vec![texts(&f[..200]), texts(&f)]) {
        Outcome::Fit(x) => assert!(x.of < 610 && x.pieces[0].offset == -5_000, "{:?}", x),
        o => panic!("{:?}", o),
    }
    println!("PASS auto sync: {} runs, {} ms each", runs, t0.elapsed().as_millis() as usize / runs);
}
