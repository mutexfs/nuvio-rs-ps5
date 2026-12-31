//! Stands in for pkg/nuvio_ui_gpu.c on the PC: runs the quads of gpu_ui.rs
//! through a copy of the ui_sdf shader, at 4K, and compares the result with the
//! picture that the CPU draws. It cannot tell whether the PS5 accepts the commands.
#![allow(static_mut_refs)]

use std::collections::HashMap;
use std::ffi::c_int;

pub use crate::gfx::*;
use crate::app::AppState;
use crate::gpu_ui::{self, Quad, PAGE};
use crate::image::ImageStore;
use crate::motion::Hero;

const S: usize = 2;
const SW: usize = WIDTH * S;
const SH: usize = HEIGHT * S;

struct Pic {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

#[derive(Default)]
struct Soft {
    pages: Vec<Vec<u8>>,
    pics: HashMap<u32, Pic>,
    screen: Vec<[f32; 3]>,
    hero: Hero,
    count: usize,
}

static mut SOFT: Option<Soft> = None;

fn soft() -> &'static mut Soft {
    unsafe { SOFT.get_or_insert_with(Soft::default) }
}

#[no_mangle]
extern "C" fn nuvio_ui_init() -> c_int {
    soft().pages = vec![vec![0; PAGE * PAGE]; 4];
    SW as c_int
}

#[no_mangle]
extern "C" fn nuvio_ui_page(page: c_int) -> *mut u8 {
    soft().pages[page as usize].as_mut_ptr()
}

#[no_mangle]
extern "C" fn nuvio_ui_page_flush(_page: c_int, _y: c_int, _h: c_int) {}

#[no_mangle]
extern "C" fn nuvio_ui_skip() {}

#[no_mangle]
pub extern "C" fn nuvio_ui_texture(id: u32, argb: *const u32, w: c_int, h: c_int, white: c_int) -> c_int {
    let s = soft();
    if s.pics.contains_key(&id) {
        return 1;
    }
    if argb.is_null() {
        return 0;
    }
    let src = unsafe { std::slice::from_raw_parts(argb, (w * h) as usize) };
    let c = |p: u32, s: u32| if white != 0 && s != 24 { 1.0 } else { ((p >> s) & 255) as f32 / 255.0 };
    let px = src.iter().map(|&p| [c(p, 16), c(p, 8), c(p, 0), c(p, 24)]).collect();
    s.pics.insert(id, Pic { w: w as usize, h: h as usize, px });
    1
}

/// Clamp to edge, bilinear.
fn sample<const N: usize>(w: usize, h: usize, u: f32, v: f32, at: impl Fn(usize) -> [f32; N]) -> [f32; N] {
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let cx = |x: f32| x.clamp(0.0, w as f32 - 1.0) as usize;
    let cy = |y: f32| y.clamp(0.0, h as f32 - 1.0) as usize;
    let p = [at(cy(y0) * w + cx(x0)), at(cy(y0) * w + cx(x0 + 1.0)), at(cy(y0 + 1.0) * w + cx(x0)), at(cy(y0 + 1.0) * w + cx(x0 + 1.0))];
    std::array::from_fn(|i| (p[0][i] * (1.0 - fx) + p[1][i] * fx) * (1.0 - fy) + (p[2][i] * (1.0 - fx) + p[3][i] * fx) * fy)
}

fn round_box(p: [f32; 2], b: [f32; 2], r: f32) -> f32 {
    let q = [p[0].abs() - b[0] + r, p[1].abs() - b[1] + r];
    q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - r
}

fn lerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

#[no_mangle]
extern "C" fn nuvio_ui_present(quads: *const Quad, n: c_int) -> c_int {
    let s = soft();
    let quads = unsafe { std::slice::from_raw_parts(quads, n as usize) };
    s.screen.clear();
    s.screen.resize(SW * SH, [0.05, 0.05, 0.06]);
    paint(quads);
    0
}

/// Boxes on top of a finished picture, as the player does with the row.
pub fn over(fb: &mut [u32], quads: &[Quad]) {
    let s = soft();
    s.screen.clear();
    for i in 0..SW * SH {
        let p = fb[i / SW / S * WIDTH + i % SW / S];
        s.screen.push([16, 8, 0].map(|b| ((p >> b) & 255) as f32 / 255.0));
    }
    paint(quads);
    for (i, p) in fb.iter_mut().enumerate() {
        let (x, y) = (i % WIDTH, i / WIDTH);
        *p = [16, 8, 0].iter().enumerate().fold(0xFF00_0000, |all, (c, b)| {
            let v: f32 = (0..S * S).map(|k| s.screen[(y * S + k / S) * SW + x * S + k % S][c]).sum();
            all | ((v / (S * S) as f32 * 255.0 + 0.5) as u32) << b
        });
    }
}

fn paint(quads: &[Quad]) {
    let s = soft();
    let scale = S as f32;
    let px = 1.0 / scale;
    for q in quads {
        for v in [q.rect, q.top, q.bottom, q.border, q.params, q.extra, q.clip].iter().flatten() {
            assert!(v.is_finite());
        }
        let shape = (q.params[3] + 0.5) as i32;
        let [x, y, w, h] = q.rect;
        let pad = if shape == 1 || shape == 3 { 0.0 } else { q.params[2] + px };
        let (half, r) = ([w / 2.0, h / 2.0], q.params[0].min(w / 2.0).min(h / 2.0));
        let edge = |v: f32, lim: usize| ((v * scale - 0.5).ceil().max(0.0) as usize).min(lim);
        let (x0, x1) = (edge((x - pad).max(q.clip[0]), SW), edge((x + w + pad).min(q.clip[2]), SW));
        let (y0, y1) = (edge((y - pad).max(q.clip[1]), SH), edge((y + h + pad).min(q.clip[3]), SH));
        for py in y0..y1 {
            for pxl in x0..x1 {
                let at = [(pxl as f32 + 0.5) * px, (py as f32 + 0.5) * px];
                let local = [at[0] - x - half[0], at[1] - y - half[1]];
                let t = if shape == 0 && q.extra[1] > 0.5 { local[0] / w } else { local[1] / h } + 0.5;
                let fill = lerp(q.top, q.bottom, t.clamp(0.0, 1.0));
                let uv = [q.extra[0] + (q.extra[2] - q.extra[0]) * (at[0] - x) / w, q.extra[1] + (q.extra[3] - q.extra[1]) * (at[1] - y) / h];
                let c = match shape {
                    0 => {
                        let d = round_box(local, half, r);
                        let mut c = fill;
                        if q.params[1] > 0.0 {
                            c = lerp(q.border, fill, (0.5 - (d + q.params[1]) / px).clamp(0.0, 1.0));
                        }
                        c[3] *= (0.5 - d / px).clamp(0.0, 1.0);
                        c
                    }
                    1 => {
                        let page = &s.pages[q.params[2] as usize - 1];
                        let sdf = sample(PAGE, PAGE, uv[0], uv[1], |i| [page[i] as f32 / 255.0])[0];
                        let d = (sdf - 0.5) * 2.0 * q.params[0];
                        [fill[0], fill[1], fill[2], fill[3] * (d / px + 0.5).clamp(0.0, 1.0)]
                    }
                    3 => {
                        let p = &s.pics[&q.tex];
                        let c = sample(p.w, p.h, uv[0], uv[1], |i| p.px[i]);
                        let mut c: [f32; 4] = std::array::from_fn(|i| c[i] * fill[i]);
                        if q.params[0] > 0.0 {
                            c[3] *= (0.5 - round_box(local, half, r) / px).clamp(0.0, 1.0);
                        }
                        c
                    }
                    4 => {
                        let (pa, ba) = ([at[0] - q.extra[0], at[1] - q.extra[1]], [q.extra[2] - q.extra[0], q.extra[3] - q.extra[1]]);
                        let k = ((pa[0] * ba[0] + pa[1] * ba[1]) / (ba[0] * ba[0] + ba[1] * ba[1]).max(1e-6)).clamp(0.0, 1.0);
                        let d = (pa[0] - ba[0] * k).hypot(pa[1] - ba[1] * k) - 0.5 * q.params[1];
                        [fill[0], fill[1], fill[2], fill[3] * (0.5 - d / px).clamp(0.0, 1.0)]
                    }
                    _ => panic!("shape {}", shape),
                };
                let dst = &mut s.screen[py * SW + pxl];
                for i in 0..3 {
                    dst[i] = c[i] * c[3] + dst[i] * (1.0 - c[3]);
                }
            }
        }
    }
}

/// Screens with real pictures, the spinner on top, and glyph pages that fill up.
pub fn test_pictures(mut state: AppState) {
    use crate::app::Screen;
    use crate::image::{card_key, Texture};
    let mut images = ImageStore::with_limits(200, 256 * 1024 * 1024);
    let picture = |w: u32, h: u32, n: u32| {
        let px = (0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            let ring = ((x as f32 - w as f32 / 3.0).hypot(y as f32 - h as f32 / 2.0) / 40.0) as u32 % 2 * 60;
            0xFF00_0000 | (x * 190 / w + ring) << 16 | (y * 190 / h + ring) << 8 | (n * 37 % 190 + ring)
        });
        Texture::new(w, h, px.collect())
    };
    for (n, m) in state.metas.iter_mut().enumerate() {
        m.background = format!("test:bg{}", n);
        m.poster = format!("test:poster{}", n);
        m.logo = format!("test:logo{}", n);
        let n = n as u32;
        images.insert(&m.background, picture(1280, 720, n));
        images.insert(&card_key(&m.background), picture(420, 236, n));
        images.insert(&card_key(&m.poster), picture(230, 345, n));
        let mut logo = picture(500, 180, n);
        for (i, p) in logo.pixels.iter_mut().enumerate() {
            *p = *p & 0x00FF_FFFF | ((i as u32 % 500) * 255 / 499) << 24;
        }
        images.insert(&m.logo, logo);
    }
    let mut fb = vec![0u32; WIDTH * HEIGHT];
    for (screen, row) in [(Screen::Home, 0), (Screen::Home, 1), (Screen::Detail, 0), (Screen::Streams, 0), (Screen::Library, 0), (Screen::Discover, 0)] {
        state.screen = screen;
        state.home_row = row;
        render_app(&mut fb, &state, &mut images);
    }

    // The GPU copies of the pictures were dropped while another screen was open.
    state.screen = Screen::Detail;
    soft().pics.clear();
    render_app(&mut fb, &state, &mut images);

    let before = soft().screen.clone();
    assert!(gpu_ui::again(&mut || draw_spinner(&mut fb, 960, 540, 128, 700, 0xFFFF_FFFF)));
    let changed: Vec<usize> = (0..before.len()).filter(|&i| before[i] != soft().screen[i]).collect();
    assert!(changed.len() > 500 && changed.iter().all(|i| (i % SW).abs_diff(SW / 2) <= 130 && (i / SW).abs_diff(SH / 2) <= 130));
    assert!(gpu_ui::again(&mut || {}) && soft().screen == before);

    // Letters from the other fonts: joined Arabic, and music signs.
    for (text, size) in [("Hello world", 60.0), ("\u{645}\u{631}\u{62D}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}", 60.0), ("\u{266A} la \u{266B}", 60.0), ("\u{633}\u{644}\u{627}\u{645} 2026", 27.0)] {
        let mut cpu = vec![0xFF0D_0D0Fu32; WIDTH * HEIGHT];
        crate::font::draw_text_px(&mut cpu, 100, 100, text, size, 0xFFFF_FFFF);
        assert!(gpu_ui::draw(&mut || crate::font::draw_text_px(&mut fb, 100, 100, text, size, 0xFFFF_FFFF)));
        let (mut ink, mut off) = (0.0f32, 0.0f32);
        for i in 0..WIDTH * HEIGHT {
            let (x, y) = (i % WIDTH, i / WIDTH);
            let four: f32 = (0..S * S).map(|k| soft().screen[(y * S + k / S) * SW + x * S + k % S][0]).sum();
            let want = ((cpu[i] >> 16) & 255) as f32 / 255.0;
            ink += (want - 0.05).max(0.0);
            let d = (four / (S * S) as f32 - want).abs();
            off += if d > 0.01 { d } else { 0.0 };
        }
        assert!(ink > 100.0 && off < ink * 0.25, "{}: {} of {} differs", text, off, ink);
    }

    // More text sizes than four pages hold: pages start over, and what is drawn stays right.
    let pages = soft().pages.clone();
    let mut skipped = 0;
    for size in 60..400 {
        let ok = gpu_ui::draw(&mut || crate::font::draw_text_px(&mut fb, 10, 10, "ABCDEFGHKLMNOPQRS", size as f32 / 2.0, 0xFFFF_FFFF));
        skipped += !ok as u32;
    }
    assert!(skipped < 20, "{} frames did not fit", skipped);
    assert!(pages.iter().zip(&soft().pages).all(|(a, b)| a != b), "not every page was used");
    render_app(&mut fb, &state, &mut images);
    gpu_ui::forget();
    assert!(!gpu_ui::again(&mut || {}));
    println!("GPU menus: pictures and glyph pages ok");
}

/// render_app of gfx.rs, and the same screen through gpu_ui.rs next to it.
pub fn render_app(fb: &mut [u32], state: &AppState, images: &mut ImageStore) {
    let fresh = images.hero.idx.is_none();
    crate::gfx::render_app(fb, state, images);

    // Each way remembers its own movement.
    let s = soft();
    std::mem::swap(&mut images.hero, &mut s.hero);
    if fresh {
        images.hero.idx = None;
    }
    let mut spare = vec![0x1234_5678u32; WIDTH * HEIGHT];
    assert!(gpu_ui::draw(&mut || crate::gfx::render_app(&mut spare, state, images)), "nothing fits on the GPU");
    std::mem::swap(&mut images.hero, &mut s.hero);
    assert!(spare.iter().all(|&p| p == 0x1234_5678), "something painted pixels during a recording");

    let (mut sum, mut far) = (0.0f64, 0usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let mut most = 0.0f32;
            for (i, shift) in [16, 8, 0].into_iter().enumerate() {
                let four: f32 = (0..S * S).map(|k| s.screen[(y * S + k / S) * SW + x * S + k % S][i]).sum();
                let d = (four / (S * S) as f32 * 255.0 - ((fb[y * WIDTH + x] >> shift) & 255) as f32).abs();
                sum += d as f64;
                most = most.max(d);
            }
            far += (most > 64.0) as usize;
        }
    }
    let mean = (sum / (WIDTH * HEIGHT * 3) as f64) as f32;
    let far = far as f32 * 100.0 / (WIDTH * HEIGHT) as f32;
    // Edges are smooth on one side only, so a little always differs.
    assert!(mean < 2.5 && far < 1.5, "GPU picture {} ({:?}) is off: mean {:.2}, {:.2}% far", s.count, state.screen, mean, far);
    if std::env::var_os("GPU_PREVIEWS").is_some() {
        println!("gpu {:3} {:?} mean {:.3} far {:.3}%", s.count, state.screen, mean, far);
        let ppm: Vec<u8> = s.screen.iter().flat_map(|c| c.map(|v| (v * 255.0 + 0.5) as u8)).collect();
        let _ = std::fs::create_dir_all("/work/previews/gpu");
        let mut out = format!("P6\n{} {}\n255\n", SW, SH).into_bytes();
        out.extend(ppm);
        std::fs::write(format!("/work/previews/gpu/{:03}.ppm", s.count), out).unwrap();
    }
    s.count += 1;
}
