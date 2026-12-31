//! Nuvio RS 1080p renderer: Nuvio Android TV design system (Inter TTF, rounded
//! glass cards, hero backdrop/scrims, floating sidebar, real poster/backdrop
//! textures via ImageStore, Add-ons, Usenet setup, Settings and Player OSD).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::app::{AppState, DetailSection, Screen, SettingKind, ShiftState, SidebarItem, UpdateStage, kb_span, KB_COLS, SEARCH_KB, URL_KB};
use crate::font::{
    draw_text_shadow_weight, draw_text_weight, line_height_px, text_width_px, WEIGHT_BOLD,
    WEIGHT_MEDIUM, WEIGHT_REGULAR, WEIGHT_SEMIBOLD,
};
use crate::emoji::{self, Bit};
use crate::gpu_ui;
use crate::image::{cover, crop_of, Crop, ImageStore, Texture};
use crate::models::{MediaType, MetaItem};
use crate::panel::{Panel, Tab};
use crate::people::Focus;
use crate::streams::StreamEntry;
use crate::subtitles::{SubtitleStyle, SubtitleCue};
use crate::theme::*;

pub const WIDTH: usize = 1920;
pub const HEIGHT: usize = 1080;

/// Size of everything that is drawn, in percent. Screens are laid out on a canvas that is
/// smaller when things are bigger; the functions that touch pixels bring it to the real size,
/// so text stays sharp.
static ZOOM: AtomicU32 = AtomicU32::new(100);

pub fn set_zoom(percent: usize) {
    ZOOM.store(percent.clamp(100, 200) as u32, Ordering::Relaxed);
}

pub fn zoom() -> usize {
    ZOOM.load(Ordering::Relaxed) as usize
}

/// zp() at a size that is not set now.
fn zp_at(v: usize, percent: usize) -> usize {
    v * percent / 100
}

/// Width and height of the canvas at a size. Rounded up: the last row must reach the edge.
pub fn canvas(percent: usize) -> (usize, usize) {
    ((WIDTH * 100 + percent - 1) / percent, (HEIGHT * 100 + percent - 1) / percent)
}

fn lw() -> usize {
    canvas(zoom()).0
}

fn lh() -> usize {
    canvas(zoom()).1
}

/// Canvas to screen.
#[inline]
pub fn zp(v: usize) -> usize {
    let z = zoom();
    if z == 100 { v } else { v.saturating_mul(z).saturating_add(50) / 100 }
}

fn zi(v: i32) -> i32 {
    if v < 0 { -(zp(v.unsigned_abs() as usize) as i32) } else { zp(v as usize) as i32 }
}

/// Edges are rounded, not sizes, so neighbours still touch. Nothing thins out to zero.
#[inline]
fn zr(x: usize, y: usize, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let (x0, y0) = (zp(x), zp(y));
    let side = |a: usize, n: usize, a0: usize| if n == 0 { 0 } else { (zp(a.saturating_add(n)) - a0).max(1) };
    (x0, y0, side(x, w, x0), side(y, h, y0))
}

// Compatibility color aliases used by older callers/tests.
pub const COLOR_OLED_BLACK: u32 = C_BLACK;
pub const COLOR_TEXT_MAIN: u32 = C_WHITE;
pub const COLOR_TEXT_DIM: u32 = C_NEUTRAL_400;
pub const COLOR_GREEN_OK: u32 = C_SUCCESS;
pub const COLOR_RED_ERR: u32 = C_ERROR;
pub const COLOR_ACCENT_PURP: u32 = C_VIOLET_500;
pub const COLOR_ACCENT_ORNG: u32 = C_AMBER_500;

#[inline]
pub fn blend_argb(bg: u32, fg: u32, alpha: u8) -> u32 {
    blend(bg, fg, alpha)
}

#[inline]
fn isqrt_u32(v: u32) -> u32 {
    if v < 2 {
        return v;
    }
    let mut x = 1u32 << ((32 - v.leading_zeros() + 1) / 2);
    loop {
        let nx = (x + v / x) / 2;
        if nx >= x {
            return x;
        }
        x = nx;
    }
}

fn row_inset(dy: usize, h: usize, r: usize) -> usize {
    if r == 0 || dy >= h {
        return 0;
    }
    let d = if dy < r {
        r - 1 - dy
    } else if dy >= h.saturating_sub(r) {
        dy - (h - r)
    } else {
        return 0;
    };
    let rr = (r * r) as u32;
    let dd = (d * d) as u32;
    if dd >= rr {
        r
    } else {
        r - isqrt_u32(rr - dd) as usize
    }
}

pub fn fill_rect(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, color: u32) {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return gpu_ui::fill(x, y, w, h, 0, color, 1.0);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let x0 = x.min(WIDTH);
    let y0 = y.min(HEIGHT);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for row in y0..y1 {
        let base = row * WIDTH;
        for col in x0..x1 {
            fb[base + col] = color;
        }
    }
}

fn fill_rect_alpha(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, color: u32, alpha: u8) {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return gpu_ui::fill(x, y, w, h, 0, color, alpha as f32 / 255.0);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 || alpha == 0 {
        return;
    }
    let x0 = x.min(WIDTH);
    let y0 = y.min(HEIGHT);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for row in y0..y1 {
        let base = row * WIDTH;
        for col in x0..x1 {
            fb[base + col] = blend(fb[base + col], color, alpha);
        }
    }
}

pub fn fill_rounded(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, r_in: usize, color: u32) {
    let (x, y, w, h) = zr(x, y, w, h);
    let r_in = zp(r_in);
    if gpu_ui::on() {
        return gpu_ui::fill(x, y, w, h, r_in, color, 1.0);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let r = r_in.min(w / 2).min(h / 2);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for (dy, row) in (y..y1).enumerate() {
        if row >= HEIGHT {
            break;
        }
        let ins = row_inset(dy, h, r);
        let l = x.saturating_add(ins).min(x1);
        let rr = x1.saturating_sub(ins).max(l);
        let base = row * WIDTH;
        for col in l..rr {
            fb[base + col] = color;
        }
    }
}

fn fill_rounded_alpha(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r_in: usize,
    color: u32,
    alpha: u8,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    let r_in = zp(r_in);
    if gpu_ui::on() {
        return gpu_ui::fill(x, y, w, h, r_in, color, alpha as f32 / 255.0);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 || alpha == 0 {
        return;
    }
    let r = r_in.min(w / 2).min(h / 2);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for (dy, row) in (y..y1).enumerate() {
        if row >= HEIGHT {
            break;
        }
        let ins = row_inset(dy, h, r);
        let l = x.saturating_add(ins).min(x1);
        let rr = x1.saturating_sub(ins).max(l);
        let base = row * WIDTH;
        for col in l..rr {
            fb[base + col] = blend(fb[base + col], color, alpha);
        }
    }
}

fn stroke_rounded(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r_in: usize,
    t: usize,
    color: u32,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    let (r_in, t) = (zp(r_in), zp(t));
    if gpu_ui::on() {
        return gpu_ui::stroke(x, y, w, h, r_in, t, color);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 || t == 0 {
        return;
    }
    let r = r_in.min(w / 2).min(h / 2);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for (dy, row) in (y..y1).enumerate() {
        if row >= HEIGHT {
            break;
        }
        let oi = row_inset(dy, h, r);
        let ol = x.saturating_add(oi).min(x1);
        let or = x1.saturating_sub(oi).max(ol);
        let base = row * WIDTH;
        let inside_y = dy >= t && dy + t < h && w > t * 2 && h > t * 2;
        if inside_y {
            let iw = w - t * 2;
            let ih = h - t * 2;
            let ir = r.saturating_sub(t).min(iw / 2).min(ih / 2);
            let ii = row_inset(dy - t, ih, ir);
            let il = x.saturating_add(t + ii).min(or);
            let irr = x1.saturating_sub(t + ii).max(il);
            for col in ol..il {
                fb[base + col] = color;
            }
            for col in irr..or {
                fb[base + col] = color;
            }
        } else {
            for col in ol..or {
                fb[base + col] = color;
            }
        }
    }
}

fn fill_round_gradient(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r_in: usize,
    c0: u32,
    c1: u32,
    diagonal: bool,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    let r_in = zp(r_in);
    if gpu_ui::on() {
        if !diagonal {
            return gpu_ui::fill_down(x, y, w, h, r_in, c0, c1);
        }
        let mut key = 2166136261u32;
        for v in [c0, c1, w as u32, h as u32] {
            key = (key ^ v).wrapping_mul(16777619);
            key ^= key >> 15;
        }
        let (fw, fh) = (w as f32, h as f32);
        return gpu_ui::made(key, 128, 128, [x as f32, y as f32, fw, fh], r_in, &|u, v| blend(c0, c1, ((u * fw + v * fh) * 255.0 / (fw + fh)) as u8));
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let r = r_in.min(w / 2).min(h / 2);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    let denom = if diagonal { w + h } else { h }.max(1);
    for (dy, row) in (y..y1).enumerate() {
        if row >= HEIGHT {
            break;
        }
        let ins = row_inset(dy, h, r);
        let l = x.saturating_add(ins).min(x1);
        let rr = x1.saturating_sub(ins).max(l);
        let base = row * WIDTH;
        for col in l..rr {
            let t = if diagonal {
                (((col - x) + dy) * 255 / denom).min(255) as u8
            } else {
                (dy * 255 / denom).min(255) as u8
            };
            fb[base + col] = blend(c0, c1, t);
        }
    }
}

fn fade_vertical(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    color: u32,
    a_start: u8,
    a_end: u8,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return gpu_ui::fade([x as f32, y as f32, w as f32, h as f32], color, a_start as f32, a_end as f32, false);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let x0 = x.min(WIDTH);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for row in y.min(HEIGHT)..y1 {
        let dy = row.saturating_sub(y);
        let t = if h > 1 { dy * 255 / (h - 1) } else { 0 };
        let a = (a_start as i32 + ((a_end as i32 - a_start as i32) * t as i32) / 255) as u8;
        if a == 0 {
            continue;
        }
        let base = row * WIDTH;
        for col in x0..x1 {
            fb[base + col] = blend(fb[base + col], color, a);
        }
    }
}

fn fade_horizontal(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    color: u32,
    a_start: u8,
    a_end: u8,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return gpu_ui::fade([x as f32, y as f32, w as f32, h as f32], color, a_start as f32, a_end as f32, true);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let x1 = x.saturating_add(w).min(WIDTH);
    let y0 = y.min(HEIGHT);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for row in y0..y1 {
        let base = row * WIDTH;
        for col in x.min(WIDTH)..x1 {
            let dx = col.saturating_sub(x);
            let t = if w > 1 { dx * 255 / (w - 1) } else { 0 };
            let a = (a_start as i32 + ((a_end as i32 - a_start as i32) * t as i32) / 255) as u8;
            if a > 0 {
                fb[base + col] = blend(fb[base + col], color, a);
            }
        }
    }
}

fn fill_circle(fb: &mut [u32], cx: usize, cy: usize, r: usize, color: u32) {
    let (cx, cy, r) = (zp(cx), zp(cy), zp(r));
    if gpu_ui::on() {
        return gpu_ui::dot(cx as f32, cy as f32, r as f32, color);
    }
    if r == 0 {
        return;
    }
    let r2 = (r * r) as i32;
    let y0 = cy.saturating_sub(r);
    let y1 = (cy + r).min(HEIGHT);
    for y in y0..y1 {
        let dy = y as i32 - cy as i32;
        let rem = r2 - dy * dy;
        if rem < 0 {
            continue;
        }
        let xspan = isqrt_u32(rem as u32) as usize;
        let l = cx.saturating_sub(xspan);
        let rr = (cx + xspan).min(WIDTH);
        let base = y * WIDTH;
        for x in l..rr {
            fb[base + x] = color;
        }
    }
}

fn stroke_circle(fb: &mut [u32], cx: usize, cy: usize, r: usize, t: usize, color: u32) {
    let (cx, cy, r, t) = (zp(cx), zp(cy), zp(r), zp(t));
    if gpu_ui::on() {
        return gpu_ui::stroke(cx.wrapping_sub(r), cy.wrapping_sub(r), r * 2, r * 2, r, t, color);
    }
    if r == 0 || t == 0 {
        return;
    }
    let ro = r as i32;
    let ri = (r.saturating_sub(t)) as i32;
    let ro2 = ro * ro;
    let ri2 = ri * ri;
    let y0 = cy.saturating_sub(r);
    let y1 = (cy + r).min(HEIGHT);
    for y in y0..y1 {
        let dy = y as i32 - cy as i32;
        let d2 = dy * dy;
        if d2 > ro2 {
            continue;
        }
        let xo = isqrt_u32((ro2 - d2).max(0) as u32) as i32;
        let xi = if d2 < ri2 {
            isqrt_u32((ri2 - d2).max(0) as u32) as i32
        } else {
            -1
        };
        let base = y * WIDTH;
        for x in cx.saturating_sub(xo as usize)..(cx + xo as usize).min(WIDTH) {
            let dx = x as i32 - cx as i32;
            if xi < 0 || dx.abs() >= xi {
                fb[base + x] = color;
            }
        }
    }
}

fn fill_triangle(
    fb: &mut [u32],
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
    cx: i32,
    cy: i32,
    color: u32,
) {
    let (ax, ay, bx, by, cx, cy) = (zi(ax), zi(ay), zi(bx), zi(by), zi(cx), zi(cy));
    if gpu_ui::on() {
        let (mx, my) = ((ax.min(bx).min(cx) + ax.max(bx).max(cx)) / 2, (ay.min(by).min(cy) + ay.max(by).max(cy)) / 2);
        let ext = (ax.max(bx).max(cx) - mx).max(ay.max(by).max(cy) - my) as usize + 2;
        let side = if (bx - ax) * (cy - ay) - (by - ay) * (cx - ax) > 0 { 1.0 } else { -1.0 };
        // Corners are the middle of a pixel, and the pixels on an edge belong to it.
        let at = |px: i32, py: i32| ((px - mx) as f32 + 0.5, (py - my) as f32 + 0.5);
        let c = [at(ax, ay), at(bx, by), at(cx, cy)];
        return gpu_ui::mask(mx, my, ext, color | 0xFF00_0000, &|x, y| {
            let mut far = f32::MIN;
            for i in 0..3 {
                let (p, q) = (c[i], c[(i + 1) % 3]);
                let (ex, ey) = (q.0 - p.0, q.1 - p.1);
                let len = sqrt_f32(ex * ex + ey * ey).max(0.001);
                far = far.max(side * (ey * (x - p.0) - ex * (y - p.1)) / len);
            }
            far - 0.5
        });
    }
    let minx = ax.min(bx).min(cx).max(0);
    let maxx = ax.max(bx).max(cx).min(WIDTH as i32 - 1);
    let miny = ay.min(by).min(cy).max(0);
    let maxy = ay.max(by).max(cy).min(HEIGHT as i32 - 1);
    let area = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
    if area == 0 {
        return;
    }
    for y in miny..=maxy {
        for x in minx..=maxx {
            let w0 = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
            let w1 = (cx - bx) * (y - by) - (cy - by) * (x - bx);
            let w2 = (ax - cx) * (y - cy) - (ay - cy) * (x - cx);
            if area > 0 {
                if w0 >= 0 && w1 >= 0 && w2 >= 0 {
                    fb[y as usize * WIDTH + x as usize] = color;
                }
            } else if w0 <= 0 && w1 <= 0 && w2 <= 0 {
                fb[y as usize * WIDTH + x as usize] = color;
            }
        }
    }
}

fn line_thick(
    fb: &mut [u32],
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: i32,
    color: u32,
) {
    let (x0, y0, x1, y1, radius) = (zi(x0), zi(y0), zi(x1), zi(y1), zi(radius));
    if gpu_ui::on() {
        let mid = |v: i32| v as f32 + 0.5;
        return gpu_ui::line(mid(x0), mid(y0), mid(x1), mid(y1), radius as f32 + 0.5, color);
    }
    let r2 = radius * radius;
    let minx = x0.min(x1) - radius;
    let maxx = x0.max(x1) + radius;
    let miny = y0.min(y1) - radius;
    let maxy = y0.max(y1) + radius;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = (dx * dx + dy * dy).max(1);
    for y in miny.max(0)..=maxy.min(HEIGHT as i32 - 1) {
        for x in minx.max(0)..=maxx.min(WIDTH as i32 - 1) {
            let t = (((x - x0) * dx + (y - y0) * dy).clamp(0, len2)) as f32 / len2 as f32;
            let px = x0 as f32 + dx as f32 * t;
            let py = y0 as f32 + dy as f32 * t;
            let ddx = x as f32 - px;
            let ddy = y as f32 - py;
            if ddx * ddx + ddy * ddy <= r2 as f32 {
                fb[y as usize * WIDTH + x as usize] = color;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Typography helpers
// ---------------------------------------------------------------------------

fn fit_text(text: &str, px: f32, weight: i32, max_w: usize) -> String {
    if text_width_px(text, px, weight) <= max_w {
        return String::from(text);
    }
    let ell_w = text_width_px("...", px, weight);
    let mut out = String::new();
    let mut w = 0usize;
    for ch in text.chars() {
        let mut tmp = [0u8; 4];
        let s = ch.encode_utf8(&mut tmp);
        let cw = text_width_px(s, px, weight);
        if w + cw + ell_w > max_w {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push_str("...");
    out
}

/// Compose lineHeight for the Nuvio type tokens (Type.kt); natural height for other sizes.
fn line_box_px(px: f32) -> usize {
    match px as usize {
        96 => 112,
        72 => 88,
        56 => 72,
        48 => 64,
        40 => 56,
        32 => 48,
        28 => 40,
        24 => 32,
        20 => 28,
        _ => line_height_px(px),
    }
}

/// Glyph-run top for a line box starting at `y`. Matches Compose's LineHeightSpan, which
/// scales ascent and descent in proportion to the line height.
fn line_top(y: usize, px: f32) -> usize {
    let lh = line_box_px(px);
    let descent = (lh * 494 + 2477) / 2478; // Inter: ascent 1984, descent 494
    let baseline = y as i32 + lh as i32 - descent as i32;
    (baseline - (px * 1984.0 / 2048.0 + 0.5) as i32).max(0) as usize
}

/// Glyph-run top that centres capital letters on `cy` (Inter cap height 1490/2048).
fn cap_top(cy: usize, px: f32) -> usize {
    let baseline = cy as f32 + px * 745.0 / 2048.0;
    (baseline - px * 1984.0 / 2048.0 + 0.5).max(0.0) as usize
}

fn text(fb: &mut [u32], x: usize, y: usize, s: &str, px: f32, color: u32, weight: i32) {
    draw_text_weight(fb, x, line_top(y, px), s, px, color, weight);
}

fn text_shadow(
    fb: &mut [u32],
    x: usize,
    y: usize,
    s: &str,
    px: f32,
    color: u32,
    weight: i32,
    shadow_px: usize,
) {
    draw_text_shadow_weight(fb, x, line_top(y, px), s, px, color, weight, shadow_px);
}

fn text_right(fb: &mut [u32], right_x: usize, y: usize, s: &str, px: f32, color: u32, weight: i32) {
    let w = text_width_px(s, px, weight);
    let x = right_x.saturating_sub(w);
    draw_text_weight(fb, x, line_top(y, px), s, px, color, weight);
}

fn text_center(fb: &mut [u32], cx: usize, y: usize, s: &str, px: f32, color: u32, weight: i32) {
    let w = text_width_px(s, px, weight);
    let x = cx.saturating_sub(w / 2);
    draw_text_weight(fb, x, line_top(y, px), s, px, color, weight);
}

fn pill(
    fb: &mut [u32],
    x: usize,
    y: usize,
    label: &str,
    bg: u32,
    fg: u32,
    px: f32,
    pad_x: usize,
    h: usize,
    weight: i32,
) -> usize {
    let tw = text_width_px(label, px, weight);
    let w = tw + pad_x * 2;
    fill_rounded(fb, x, y, w, h, h / 2, bg);
    let ty = y + (h.saturating_sub(line_box_px(px))) / 2;
    text(fb, x + pad_x, ty, label, px, fg, weight);
    w
}

fn pill_glass(fb: &mut [u32], x: usize, y: usize, label: &str, p: &Palette) -> usize {
    let tw = text_width_px(label, 14.0, WEIGHT_SEMIBOLD);
    let w = tw + 28;
    fill_rounded_alpha(fb, x, y, w, 30, 15, p.panel, 0xC0);
    stroke_rounded(fb, x, y, w, 30, 15, 1, alpha(p.divider, 0xB0));
    text(fb, x + 14, y + 7, label, 14.0, p.text_primary, WEIGHT_SEMIBOLD);
    w
}

fn button(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    label: &str,
    primary: bool,
    p: &Palette,
) {
    if primary {
        fill_rounded(fb, x, y, w, h, 12, p.text_primary);
        let tw = text_width_px(label, 18.0, WEIGHT_SEMIBOLD);
        text(
            fb,
            x + w.saturating_sub(tw) / 2,
            y + (h.saturating_sub(line_height_px(18.0))) / 2,
            label,
            18.0,
            p.background,
            WEIGHT_SEMIBOLD,
        );
    } else {
        fill_rounded_alpha(fb, x, y, w, h, 12, p.panel, 0xD8);
        stroke_rounded(fb, x, y, w, h, 12, 1, alpha(p.divider, 0xE0));
        let tw = text_width_px(label, 18.0, WEIGHT_SEMIBOLD);
        text(
            fb,
            x + w.saturating_sub(tw) / 2,
            y + (h.saturating_sub(line_height_px(18.0))) / 2,
            label,
            18.0,
            p.text_primary,
            WEIGHT_SEMIBOLD,
        );
    }
}

// ---------------------------------------------------------------------------
// Icons (crisp procedural symbols, no external icon fonts)
// ---------------------------------------------------------------------------

fn draw_icon(fb: &mut [u32], kind: usize, cx: usize, cy: usize, size: usize, color: u32) {
    let s = size as i32;
    let cx = cx as i32;
    let cy = cy as i32;
    match kind {
        0 => {
            // Home (roof + body)
            fill_triangle(fb, cx - s / 2, cy, cx, cy - s / 2, cx + s / 2, cy, color);
            fill_rounded(
                fb,
                (cx - s / 3) as usize,
                cy as usize,
                (s * 2 / 3) as usize,
                (s / 2) as usize,
                3,
                color,
            );
            fill_rounded(
                fb,
                (cx - s / 10) as usize,
                (cy + s / 6) as usize,
                (s / 5) as usize,
                (s / 3) as usize,
                2,
                C_BLACK,
            );
        }
        1 => {
            // Discover compass
            stroke_circle(fb, cx as usize, cy as usize, (s / 2) as usize, 2, color);
            fill_triangle(fb, cx, cy - s / 3, cx + s / 5, cy + s / 2, cx, cy + s / 6, color);
            fill_triangle(fb, cx, cy - s / 3, cx - s / 5, cy + s / 2, cx, cy + s / 6, color);
        }
        2 => {
            // Search magnifier
            stroke_circle(fb, (cx - s / 8) as usize, (cy - s / 8) as usize, (s / 3) as usize, 2, color);
            line_thick(fb, cx + s / 6, cy + s / 6, cx + s / 2, cy + s / 2, 2, color);
        }
        3 => {
            // Add-ons: rounded square + plus
            stroke_rounded(fb, (cx - s / 2) as usize, (cy - s / 2) as usize, s as usize, s as usize, 4, 2, color);
            let t = (s / 10).max(1);
            fill_rounded(fb, (cx - s / 4) as usize, (cy - t / 2) as usize, (s / 2) as usize, t as usize, 1, color);
            fill_rounded(fb, (cx - t / 2) as usize, (cy - s / 4) as usize, t as usize, (s / 2) as usize, 1, color);
        }
        4 => {
            // Usenet: stacked server layers
            for k in 0..3 {
                let yy = cy - s / 2 + k * (s / 3);
                fill_rounded(fb, (cx - s / 2) as usize, yy as usize, s as usize, (s / 4) as usize, 3, color);
                fill_circle(fb, (cx + s / 3) as usize, (yy + s / 8) as usize, 2, C_BLACK);
            }
        }
        5 => {
            // Settings: gear (ring + ticks + hub)
            stroke_circle(fb, cx as usize, cy as usize, (s / 3) as usize, 3, color);
            let dirs: [(i32, i32); 8] = [
                (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1),
            ];
            for (dx, dy) in dirs {
                let r0 = s / 2 - 2;
                let r1 = s / 2 - 5;
                let sx = if dx > 0 { 1 } else if dx < 0 { -1 } else { 0 };
                let sy = if dy > 0 { 1 } else if dy < 0 { -1 } else { 0 };
                line_thick(
                    fb,
                    cx + dx * r0,
                    cy + dy * r0,
                    cx + sx * (r0 - 3),
                    cy + sy * (r0 - 3),
                    2,
                    color,
                );
                let _ = r1;
            }
            fill_circle(fb, cx as usize, cy as usize, (s / 10) as usize, color);
        }
        6 => {
            // Play triangle
            fill_triangle(fb, cx - s / 3, cy - s / 2, cx - s / 3, cy + s / 2, cx + s / 2, cy, color);
        }
        7 => {
            // Pause bars
            let bw = (s / 4).max(2) as usize;
            fill_rounded(fb, (cx - s / 3) as usize, (cy - s / 2) as usize, bw, s as usize, 2, color);
            fill_rounded(fb, (cx + s / 3 - bw as i32) as usize, (cy - s / 2) as usize, bw, s as usize, 2, color);
        }
        8 => {
            // Plus
            let t = (s / 5).max(2);
            fill_rounded(fb, (cx - s / 2) as usize, (cy - t / 2) as usize, s as usize, t as usize, 2, color);
            fill_rounded(fb, (cx - t / 2) as usize, (cy - s / 2) as usize, t as usize, s as usize, 2, color);
        }
        9 => {
            // Check
            line_thick(fb, cx - s / 2, cy, cx - s / 8, cy + s / 3, 2, color);
            line_thick(fb, cx - s / 8, cy + s / 3, cx + s / 2, cy - s / 3, 2, color);
        }
        10 => {
            // Audio / volume
            fill_triangle(fb, cx - s / 2, cy - s / 6, cx - s / 2, cy + s / 6, cx - s / 6, cy + s / 2, color);
            fill_triangle(fb, cx - s / 2, cy - s / 6, cx - s / 6, cy - s / 2, cx - s / 6, cy + s / 2, color);
            line_thick(fb, cx, cy - s / 3, cx + s / 3, cy - s / 2, 2, color);
            line_thick(fb, cx, cy + s / 3, cx + s / 3, cy + s / 2, 2, color);
        }
        11 => {
            // Subtitles captions
            stroke_rounded(fb, (cx - s / 2) as usize, (cy - s / 3) as usize, s as usize, (s * 2 / 3) as usize, 4, 2, color);
            fill_rounded(fb, (cx - s / 3) as usize, (cy - s / 6) as usize, (s / 3) as usize, 2, 1, color);
            fill_rounded(fb, (cx + 0) as usize, (cy - s / 6) as usize, (s / 4) as usize, 2, 1, color);
            fill_rounded(fb, (cx - s / 3) as usize, (cy + s / 8) as usize, (s / 2) as usize, 2, 1, color);
        }
        _ => {
            fill_circle(fb, cx as usize, cy as usize, (s / 4) as usize, color);
        }
    }
}

// ---------------------------------------------------------------------------
// Image pipeline
// ---------------------------------------------------------------------------

fn straight_blend_px(dst: &mut u32, src: u32) {
    let sa = (src >> 24) & 0xFF;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        *dst = src;
        return;
    }
    let da = (*dst >> 24) & 0xFF;
    if da == 0 {
        *dst = src;
        return;
    }
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;
    let dr = (*dst >> 16) & 0xFF;
    let dg = (*dst >> 8) & 0xFF;
    let db = *dst & 0xFF;
    let inv = 255 - sa;
    let oa = sa + (da * inv + 127) / 255;
    let wd = da * inv;
    let r = ((sr * sa * 255 + dr * wd) / (oa * 255)).min(255);
    let g = ((sg * sa * 255 + dg * wd) / (oa * 255)).min(255);
    let b = ((sb * sa * 255 + db * wd) / (oa * 255)).min(255);
    *dst = (oa << 24) | (r << 16) | (g << 8) | b;
}

fn blit_cover(
    fb: &mut [u32],
    tex: &Texture,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r_in: usize,
    dim_pct: u8,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    let r_in = zp(r_in);
    if fb.len() < WIDTH * HEIGHT || tex.w == 0 || tex.h == 0 || w == 0 || h == 0 {
        return;
    }
    let r = r_in.min(w / 2).min(h / 2);
    let fw = w as f32;
    let fh = h as f32;
    let tw = tex.w as f32;
    let th = tex.h as f32;
    let dst_aspect = fw / fh;
    let tex_aspect = tw / th;
    let (crop_w, crop_h, off_x, off_y) = if tex_aspect > dst_aspect {
        let cw = th * dst_aspect;
        (cw, th, (tw - cw) * 0.5, 0.0)
    } else {
        let ch = tw / dst_aspect;
        (tw, ch, 0.0, (th - ch) * 0.5)
    };
    let y0 = y.min(HEIGHT);
    let x1 = (x + w).min(WIDTH);
    let y1 = (y + h).min(HEIGHT);
    let dim = (dim_pct as u32).min(100);
    if gpu_ui::on() {
        let uv = [off_x, off_y, off_x + crop_w, off_y + crop_h];
        return gpu_ui::image(tex, [x as f32, y as f32, fw, fh], uv, r, (100 - dim) as f32 / 100.0);
    }
    for row in y0..y1 {
        let dy = row - y;
        let ins = row_inset(dy, h, r);
        let l = (x + ins).min(x1);
        let rr = (x + w).saturating_sub(ins).max(l).min(x1);
        let mut v = ((dy as f32 + 0.5) / fh) * crop_h + off_y;
        let vmax = th - 0.001;
        if v < 0.0 { v = 0.0; } else if v > vmax { v = vmax; }
        let sy0 = v as u32;
        let sy1 = (sy0 + 1).min(tex.h - 1);
        let fy = v - sy0 as f32;
        let base = row * WIDTH;
        for col in l..rr {
            let mut u = (((col - x) as f32 + 0.5) / fw) * crop_w + off_x;
            let umax = tw - 0.001;
            if u < 0.0 { u = 0.0; } else if u > umax { u = umax; }
            let sx0 = u as u32;
            let sx1 = (sx0 + 1).min(tex.w - 1);
            let fx = u - sx0 as f32;
            let row0 = (sy0 as usize) * (tex.w as usize);
            let row1 = (sy1 as usize) * (tex.w as usize);
            let p00 = tex.pixels[row0 + sx0 as usize];
            let p10 = tex.pixels[row0 + sx1 as usize];
            let p01 = tex.pixels[row1 + sx0 as usize];
            let p11 = tex.pixels[row1 + sx1 as usize];
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let mut cr = ((p00 >> 16) & 0xFF) as f32 * w00
                + ((p10 >> 16) & 0xFF) as f32 * w10
                + ((p01 >> 16) & 0xFF) as f32 * w01
                + ((p11 >> 16) & 0xFF) as f32 * w11;
            let mut cg = ((p00 >> 8) & 0xFF) as f32 * w00
                + ((p10 >> 8) & 0xFF) as f32 * w10
                + ((p01 >> 8) & 0xFF) as f32 * w01
                + ((p11 >> 8) & 0xFF) as f32 * w11;
            let mut cb = (p00 & 0xFF) as f32 * w00
                + (p10 & 0xFF) as f32 * w10
                + (p01 & 0xFF) as f32 * w01
                + (p11 & 0xFF) as f32 * w11;
            if dim > 0 {
                let k = (100 - dim) as f32 / 100.0;
                cr *= k;
                cg *= k;
                cb *= k;
            }
            let a = (((p00 >> 24) & 0xFF) as f32 * w00
                + ((p10 >> 24) & 0xFF) as f32 * w10
                + ((p01 >> 24) & 0xFF) as f32 * w01
                + ((p11 >> 24) & 0xFF) as f32 * w11) as u32;
            let pix = ((a.min(255)) << 24)
                | ((cr as u32).min(255) << 16)
                | ((cg as u32).min(255) << 8)
                | (cb as u32).min(255);
            let dst = &mut fb[base + col];
            if a >= 250 {
                *dst = 0xFF00_0000 | (pix & 0x00FF_FFFF);
            } else if a > 0 {
                straight_blend_px(dst, pix);
            }
        }
    }
}

fn fallback_palette(seed: &str) -> (u32, u32) {
    let mut h: u32 = 2166136261;
    for b in seed.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    let pairs: [(u32, u32); 8] = [
        (0xFF12_1A2E, 0xFF3A_2D7A),
        (0xFF2B_1608, 0xFF9A_4811),
        (0xFF07_2426, 0xFF0F_6B5C),
        (0xFF2A_0C14, 0xFF7D_1D4F),
        (0xFF14_1C2E, 0xFF2B_5A8C),
        (0xFF24_1A08, 0xFFB5_6A14),
        (0xFF0D_252C, 0xFF2A_7A93),
        (0xFF22_1028, 0xFF8C_3B7B),
    ];
    pairs[(h as usize) % pairs.len()]
}

fn draw_fallback_art(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r: usize,
    seed: &str,
    dim_pct: u8,
) {
    let (c0, c1) = fallback_palette(seed);
    fill_round_gradient(fb, x, y, w, h, r, c0, c1, true);
    if dim_pct > 0 {
        fill_rounded_alpha(fb, x, y, w, h, r, C_BLACK, dim_pct.min(100) * 255 / 100);
    }
    // subtle decorative film rings
    let cx = x + w - w / 5;
    let cy = y + h / 4;
    let rr = (w.min(h) / 5).max(12);
    if cx > rr && cy > rr {
        stroke_circle(fb, cx, cy - rr / 2, rr, 2, alpha(C_WHITE, 26));
        stroke_circle(fb, cx - rr / 3, cy + rr / 2, rr / 2, 2, alpha(C_WHITE, 16));
    }
}

fn media_image(
    fb: &mut [u32],
    images: &mut ImageStore,
    url: &str,
    seed: &str,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r: usize,
    dim_pct: u8,
) {
    if !url.is_empty() {
        images.ensure(url);
        if let Some(tex) = images.get(url) {
            blit_cover(fb, tex, x, y, w, h, r, dim_pct);
            return;
        }
    }
    draw_fallback_art(fb, x, y, w, h, r, seed, dim_pct);
}

/// First link that has not failed, as a small card image.
fn first_working(images: &ImageStore, links: &[&str]) -> String {
    links
        .iter()
        .filter(|u| !u.is_empty())
        .map(|u| crate::image::card_key(u))
        .find(|k| !images.has_failed(k))
        .unwrap_or_default()
}

/// Poster for a card: the add-on's own, then MetaHub's for IMDb titles, then the backdrop.
fn poster_key(images: &ImageStore, meta: &MetaItem) -> String {
    let hub = if meta.lookup_id().starts_with("tt") {
        format!("https://images.metahub.space/poster/small/{}/img.jpg", meta.lookup_id())
    } else {
        String::new()
    };
    first_working(images, &[&meta.poster, &hub, &meta.background])
}

/// On a person's page a series has TVmaze's picture to fall back on, before the backdrop.
pub fn person_key(images: &ImageStore, meta: &MetaItem, page: &crate::people::PersonPage) -> String {
    let spare = match page.spare.iter().find(|s| s.0 == meta.id) {
        Some(s) => s.1.as_str(),
        None => return poster_key(images, meta),
    };
    let hub = format!("https://images.metahub.space/poster/small/{}/img.jpg", meta.id);
    first_working(images, &[&meta.poster, &hub, spare])
}

fn landscape_key(images: &ImageStore, meta: &MetaItem) -> String {
    let hub = if meta.lookup_id().starts_with("tt") {
        format!("https://images.metahub.space/background/medium/{}/img", meta.lookup_id())
    } else {
        String::new()
    };
    first_working(images, &[&meta.background, &hub, &meta.poster])
}

#[allow(dead_code)]
fn poster_art(
    fb: &mut [u32],
    images: &mut ImageStore,
    meta: &MetaItem,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r: usize,
) {
    let url = if !meta.poster.is_empty() {
        meta.poster.as_str()
    } else {
        meta.background.as_str()
    };
    media_image(fb, images, url, &meta.id, x, y, w, h, r, 0);
}

#[allow(dead_code)]
fn landscape_art(
    fb: &mut [u32],
    images: &mut ImageStore,
    meta: &MetaItem,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    r: usize,
) {
    let url = if !meta.background.is_empty() {
        meta.background.as_str()
    } else {
        meta.poster.as_str()
    };
    media_image(fb, images, url, &meta.id, x, y, w, h, r, 0);
}

// ---------------------------------------------------------------------------
// Shared chrome
// ---------------------------------------------------------------------------

// ===========================================================================
// Nuvio Android TV 1:1 layout translation.
// All dimensions are translated from nuvio-src Compose dp/sp tokens at the
// Android TV 1080p density (1dp = 2px, 1sp = 2px), matching nuvio-src/ui/theme.
// ===========================================================================

const SCALE: f32 = 2.0;
const RAIL_W_COLLAPSED: usize = 144; // 72dp legacyCollapsedWidth
const RAIL_W_EXPANDED: usize = 392; // 196dp legacyExpandedWidth
const ROOT_INSET: usize = 108; // 54dp sidebarContentOffset
const ROOT_PAD_X: usize = 96; // 48dp screen padding
const ROOT_X: usize = ROOT_INSET + ROOT_PAD_X; // 204
fn root_r() -> usize {
    lw() - ROOT_PAD_X // 1824
}

// Nuvio typography (Type.kt) at 1080p/2x.
const FS_DISPLAY_L: f32 = 96.0; // 48sp bold
const FS_DISPLAY_M: f32 = 72.0; // 36sp bold
const FS_DISPLAY_S: f32 = 72.0;
const FS_HEADLINE_L: f32 = 56.0; // 28sp semibold
const FS_HEADLINE_M: f32 = 48.0; // 24sp semibold
const FS_TITLE_L: f32 = 40.0; // 20sp medium
const FS_TITLE_M: f32 = 32.0; // 16sp medium
const FS_TITLE_S: f32 = 28.0; // 14sp medium
const FS_BODY_L: f32 = 32.0; // 16sp regular
const FS_BODY_M: f32 = 28.0; // 14sp regular
const FS_BODY_S: f32 = 24.0; // 12sp regular
const FS_LABEL_L: f32 = 28.0; // 14sp medium
const FS_LABEL_M: f32 = 24.0; // 12sp medium
const FS_LABEL_S: f32 = 20.0; // 10sp medium

const LH_HEADLINE_M: usize = 64;
const LH_TITLE_L: usize = 56;
const LH_TITLE_M: usize = 48;
const LH_TITLE_S: usize = 40;
const LH_BODY_L: usize = 48;
const LH_BODY_M: usize = 40;
const LH_BODY_S: usize = 32;
const LH_LABEL_L: usize = 40;
const LH_LABEL_M: usize = 32;
const LH_LABEL_S: usize = 28;

#[inline]
fn round_usize(v: f32) -> usize {
    let x = if v < 0.0 { v - 0.5 } else { v + 0.5 };
    x as usize
}

#[inline]
fn dp(v: f32) -> usize {
    round_usize(v * SCALE)
}

#[inline]
fn sp(v: f32) -> f32 {
    v * SCALE
}

// ---------------------------------------------------------------------------
// Typography/layout helpers
// ---------------------------------------------------------------------------

fn blend_stops_h(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, color: u32, stops: &[(f32, u8)]) {
    let (x, y, w, h) = zr(x, y, w, h);
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 || stops.is_empty() {
        return;
    }
    if gpu_ui::on() {
        return fade_stops(x, y, w, h, color, stops, true);
    }
    let x0 = x.min(WIDTH);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y0 = y.min(HEIGHT);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for row in y0..y1 {
        let base = row * WIDTH;
        for col in x0..x1 {
            let t = (col.saturating_sub(x)) as f32 / (w.max(2) - 1) as f32;
            let a = sample_stops(stops, t);
            if a > 0 {
                fb[base + col] = blend(fb[base + col], color, a);
            }
        }
    }
}

fn blend_stops_v(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, color: u32, stops: &[(f32, u8)]) {
    let (x, y, w, h) = zr(x, y, w, h);
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 || stops.is_empty() {
        return;
    }
    if gpu_ui::on() {
        return fade_stops(x, y, w, h, color, stops, false);
    }
    let x0 = x.min(WIDTH);
    let x1 = x.saturating_add(w).min(WIDTH);
    let y0 = y.min(HEIGHT);
    let y1 = y.saturating_add(h).min(HEIGHT);
    for row in y0..y1 {
        let t = (row.saturating_sub(y)) as f32 / (h.max(2) - 1) as f32;
        let a = sample_stops(stops, t);
        if a == 0 {
            continue;
        }
        let base = row * WIDTH;
        for col in x0..x1 {
            fb[base + col] = blend(fb[base + col], color, a);
        }
    }
}

/// The two above for a recording: one piece for every two stops.
fn fade_stops(x: usize, y: usize, w: usize, h: usize, color: u32, stops: &[(f32, u8)], right: bool) {
    let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
    for s in stops.windows(2) {
        let ((t0, a0), (t1, a1)) = (s[0], s[1]);
        let rect = if right { [x + w * t0, y, w * (t1 - t0), h] } else { [x, y + h * t0, w, h * (t1 - t0)] };
        gpu_ui::fade(rect, color, a0 as f32, a1 as f32, right);
    }
}

fn sample_stops(stops: &[(f32, u8)], t: f32) -> u8 {
    let tt = if t < 0.0 { 0.0 } else if t > 1.0 { 1.0 } else { t };
    let mut prev = stops[0];
    if tt <= prev.0 {
        return prev.1;
    }
    for &s in stops.iter().skip(1) {
        if tt <= s.0 {
            let d = (s.0 - prev.0).max(0.0001);
            let f = (tt - prev.0) / d;
            let a = prev.1 as f32 + (s.1 as f32 - prev.1 as f32) * f;
            return a.max(0.0).min(255.0) as u8;
        }
        prev = s;
    }
    prev.1
}

fn truncate_fit(text: &str, px: f32, weight: i32, max_w: usize) -> String {
    if text_width_px(text, px, weight) <= max_w {
        return String::from(text);
    }
    fit_text(text, px, weight, max_w)
}

/// Lines of a file name. It has no spaces, so it may also break after a dot, a dash or a bracket.
fn wrap_name(name: &str, px: f32, max_w: usize, max_lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for part in name.split_inclusive(|c: char| matches!(c, ' ' | '.' | '-' | '_' | ']' | ')')) {
        let longer = format!("{}{}", line, part);
        if line.is_empty() || text_width_px(longer.trim_end(), px, WEIGHT_REGULAR) <= max_w {
            line = longer;
            continue;
        }
        if out.len() + 1 == max_lines {
            // No room for the rest: the dots say so.
            line = format!("{}\u{2026}", line.trim_end());
            break;
        }
        out.push(String::from(line.trim_end()));
        line = String::from(part);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out.iter().map(|l| truncate_fit(l.trim_end(), px, WEIGHT_REGULAR, max_w)).collect()
}

fn wrap_lines(text: &str, px: f32, weight: i32, max_w: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    if max_lines == 0 || max_w == 0 {
        return lines;
    }
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let candidate = if cur.is_empty() {
            String::from(word)
        } else {
            format!("{} {}", cur, word)
        };
        if text_width_px(&candidate, px, weight) <= max_w {
            cur = candidate;
            continue;
        }
        if !cur.is_empty() {
            lines.push(cur);
            cur = String::from(word);
        } else {
            // Very long single token: hard-break by characters.
            let mut piece = String::new();
            for ch in word.chars() {
                let mut tmp = [0u8; 4];
                let s = ch.encode_utf8(&mut tmp);
                if text_width_px(&format!("{}{}", piece, s), px, weight) > max_w && !piece.is_empty() {
                    lines.push(piece);
                    piece = String::new();
                }
                piece.push(ch);
                if lines.len() >= max_lines {
                    break;
                }
            }
            cur = piece;
        }
        if lines.len() >= max_lines {
            cur.clear();
            break;
        }
    }
    if !cur.is_empty() && lines.len() < max_lines {
        lines.push(cur);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
    }
    // If content remained unplaced or more lines existed, ellipsize the last line.
    let letters = |t: &str| t.chars().filter(|c| !c.is_whitespace()).count();
    let overflow = lines.iter().map(|l| letters(l)).sum::<usize>() < letters(text);
    if overflow {
        if let Some(last) = lines.last_mut() {
            let l = String::from(last.trim_end());
            let with_dots = format!("{}...", l);
            if text_width_px(&with_dots, px, weight) <= max_w {
                *last = with_dots;
            } else {
                *last = fit_text(&with_dots, px, weight, max_w);
            }
        }
    }
    lines
}

fn draw_wrapped_lines(fb: &mut [u32], x: usize, y: usize, lines: &[String], px: f32, line_h: usize, color: u32, weight: i32) -> usize {
    let mut yy = y;
    for ln in lines {
        text(fb, x, yy, ln, px, color, weight);
        yy += line_h;
    }
    yy - y
}

fn meta_divider(fb: &mut [u32], x: usize, cy: usize, color: u32) {
    // Nuvio MetaInfoDivider: 1dp x 12dp (2 x 24 px) vertical bar in TextTertiary.
    fill_rect(fb, x, cy.saturating_sub(12), 2, 24, color);
}

/// Draw a bordered Nuvio HeroMetaBadge (rounded 6dp). Returns width.
fn hero_badge(fb: &mut [u32], x: usize, y: usize, label: &str, fg: u32, border: u32, p: &Palette) -> usize {
    let tw = text_width_px(label, FS_LABEL_M, WEIGHT_MEDIUM);
    let w = tw + dp(16.0); // horizontal padding 8dp
    let h = LH_LABEL_M + dp(8.0); // vertical padding 4dp
    stroke_rounded(fb, x, y, w, h, dp(6.0), 2, border);
    let _ = p;
    text(fb, x + dp(8.0), y + dp(4.0), label, FS_LABEL_M, fg, WEIGHT_MEDIUM);
    h.max(w.min(0)) as usize * 0 + w
}

fn hero_badge_h() -> usize {
    LH_LABEL_M + dp(8.0)
}

fn hero_combined_badge(fb: &mut [u32], x: usize, y: usize, left: &str, right: &str, p: &Palette) -> usize {
    let lw = text_width_px(left, FS_LABEL_M, WEIGHT_MEDIUM);
    let rw = text_width_px(right, FS_LABEL_M, WEIGHT_MEDIUM);
    let gap = dp(8.0);
    let pad = dp(8.0);
    let w = pad + lw + gap + 2 + gap + rw + pad;
    let h = hero_badge_h();
    let div_col = alpha(p.text_secondary, 0x8C);
    let border = alpha(p.text_secondary, 0x8C);
    stroke_rounded(fb, x, y, w, h, dp(6.0), 2, border);
    let ty = y + dp(4.0);
    text(fb, x + pad, ty, left, FS_LABEL_M, p.text_secondary, WEIGHT_MEDIUM);
    fill_rect(fb, x + pad + lw + gap, y + (h.saturating_sub(24)) / 2, 2, 24, div_col);
    text(fb, x + pad + lw + gap + 2 + gap, ty, right, FS_LABEL_M, p.text_primary, WEIGHT_MEDIUM);
    w
}

fn imdb_label(fb: &mut [u32], x: usize, y: usize, rating: &str, color: u32, log_size: usize) -> usize {
    let label = "IMDb";
    let px = FS_LABEL_M;
    let lw = text_width_px(label, px, WEIGHT_BOLD);
    text(fb, x, y, label, px, C_RATING, WEIGHT_BOLD);
    let nx = x + lw + dp(4.0);
    text(fb, nx, y, rating, px, color, WEIGHT_MEDIUM);
    let _ = log_size;
    lw + dp(4.0) + text_width_px(rating, px, WEIGHT_MEDIUM)
}

/// Draw media image fit-contained inside box, preserving alpha (TMDB/MetaHub clearlogos).
fn blit_contain(
    fb: &mut [u32],
    tex: &Texture,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    center_x: bool,
    center_y: bool,
) {
    let (x, y, w, h) = zr(x, y, w, h);
    if fb.len() < WIDTH * HEIGHT || tex.w == 0 || tex.h == 0 || w == 0 || h == 0 {
        return;
    }
    let tw = tex.w as f32;
    let th = tex.h as f32;
    let scale = (w as f32 / tw).min(h as f32 / th);
    let dw = (tw * scale).max(1.0);
    let dh = (th * scale).max(1.0);
    let ox = if center_x { x as f32 + (w as f32 - dw) * 0.5 } else { x as f32 };
    let oy = if center_y { y as f32 + (h as f32 - dh) * 0.5 } else { y as f32 };
    if gpu_ui::on() {
        return gpu_ui::image(tex, [ox, oy, dw, dh], [0.0, 0.0, tw, th], 0, 1.0);
    }
    let x0 = (ox as isize).max(0) as usize;
    let y0 = (oy as isize).max(0) as usize;
    let x1 = ((ox + dw) as usize).min(WIDTH).min(x.saturating_add(w).min(WIDTH));
    let y1 = ((oy + dh) as usize).min(HEIGHT).min(y.saturating_add(h).min(HEIGHT));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for row in y0..y1 {
        let v = ((row as f32 - oy) / dh) * (th - 0.001);
        let sy0 = v.max(0.0) as u32;
        let sy1 = (sy0 + 1).min(tex.h - 1);
        let fy = (v - sy0 as f32).max(0.0);
        let base = row * WIDTH;
        for col in x0..x1 {
            let u = ((col as f32 - ox) / dw) * (tw - 0.001);
            let sx0 = u.max(0.0) as u32;
            let sx1 = (sx0 + 1).min(tex.w - 1);
            let fx = (u - sx0 as f32).max(0.0);
            let r0 = (sy0 as usize) * (tex.w as usize);
            let r1 = (sy1 as usize) * (tex.w as usize);
            let p00 = tex.pixels[r0 + sx0 as usize];
            let p10 = tex.pixels[r0 + sx1 as usize];
            let p01 = tex.pixels[r1 + sx0 as usize];
            let p11 = tex.pixels[r1 + sx1 as usize];
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let cr = (((p00 >> 16) & 0xFF) as f32 * w00
                + ((p10 >> 16) & 0xFF) as f32 * w10
                + ((p01 >> 16) & 0xFF) as f32 * w01
                + ((p11 >> 16) & 0xFF) as f32 * w11) as u32;
            let cg = (((p00 >> 8) & 0xFF) as f32 * w00
                + ((p10 >> 8) & 0xFF) as f32 * w10
                + ((p01 >> 8) & 0xFF) as f32 * w01
                + ((p11 >> 8) & 0xFF) as f32 * w11) as u32;
            let cb = ((p00 & 0xFF) as f32 * w00
                + (p10 & 0xFF) as f32 * w10
                + (p01 & 0xFF) as f32 * w01
                + (p11 & 0xFF) as f32 * w11) as u32;
            let a = (((p00 >> 24) & 0xFF) as f32 * w00
                + ((p10 >> 24) & 0xFF) as f32 * w10
                + ((p01 >> 24) & 0xFF) as f32 * w01
                + ((p11 >> 24) & 0xFF) as f32 * w11) as u32;
            if a > 4 {
                let pix = (a.min(255) << 24)
                    | (cr.min(255) << 16)
                    | (cg.min(255) << 8)
                    | cb.min(255);
                let dst = &mut fb[base + col];
                if a >= 250 {
                    *dst = 0xFF00_0000 | (pix & 0x00FF_FFFF);
                } else {
                    straight_blend_px(dst, pix);
                }
            }
        }
    }
}

/// Draw a white-silhouette PNG asset tinted with `color` (Nuvio raw SVG icons pre-rendered).
fn blit_icon_tinted(fb: &mut [u32], tex: &Texture, x: usize, y: usize, w: usize, h: usize, color: u32) {
    let (x, y, w, h) = zr(x, y, w, h);
    if fb.len() < WIDTH * HEIGHT || tex.w == 0 || tex.h == 0 || w == 0 || h == 0 {
        return;
    }
    let tw = tex.w as f32;
    let th = tex.h as f32;
    let scale = (w as f32 / tw).min(h as f32 / th);
    let dw = (tw * scale).max(1.0);
    let dh = (th * scale).max(1.0);
    let ox = x as f32 + (w as f32 - dw) * 0.5;
    let oy = y as f32 + (h as f32 - dh) * 0.5;
    if gpu_ui::on() {
        return gpu_ui::icon(tex, [ox, oy, dw, dh], color);
    }
    let x0 = (ox as isize).max(0) as usize;
    let y0 = (oy as isize).max(0) as usize;
    let x1 = ((ox + dw) as usize).min(WIDTH).min(x.saturating_add(w).min(WIDTH));
    let y1 = ((oy + dh) as usize).min(HEIGHT).min(y.saturating_add(h).min(HEIGHT));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rgb = color & 0x00FF_FFFF;
    for row in y0..y1 {
        let v = ((row as f32 - oy) / dh) * (th - 0.001);
        let sy0 = v.max(0.0) as u32;
        let sy1 = (sy0 + 1).min(tex.h - 1);
        let fy = (v - sy0 as f32).max(0.0);
        let base = row * WIDTH;
        for col in x0..x1 {
            let u = ((col as f32 - ox) / dw) * (tw - 0.001);
            let sx0 = u.max(0.0) as u32;
            let sx1 = (sx0 + 1).min(tex.w - 1);
            let fx = (u - sx0 as f32).max(0.0);
            let r0 = (sy0 as usize) * (tex.w as usize);
            let r1 = (sy1 as usize) * (tex.w as usize);
            let a00 = ((tex.pixels[r0 + sx0 as usize] >> 24) & 0xFF) as f32;
            let a10 = ((tex.pixels[r0 + sx1 as usize] >> 24) & 0xFF) as f32;
            let a01 = ((tex.pixels[r1 + sx0 as usize] >> 24) & 0xFF) as f32;
            let a11 = ((tex.pixels[r1 + sx1 as usize] >> 24) & 0xFF) as f32;
            let a = (a00 * (1.0 - fx) * (1.0 - fy)
                + a10 * fx * (1.0 - fy)
                + a01 * (1.0 - fx) * fy
                + a11 * fx * fy) as u32;
            if a > 4 {
                let aa = (a.min(255) * ((color >> 24) & 0xFF)) / 255;
                let pix = (aa << 24) | rgb;
                straight_blend_px(&mut fb[base + col], pix);
            }
        }
    }
}

fn icon_art(fb: &mut [u32], images: &ImageStore, key: &str, x: usize, y: usize, size: usize, color: u32) -> bool {
    if let Some(tex) = images.get(key) {
        blit_icon_tinted(fb, tex, x, y, size, size, color);
        true
    } else {
        false
    }
}

/// Puts a picture that already has the right size on the screen, with round corners.
fn paste(fb: &mut [u32], px: &[u32], solid: bool, x: usize, y: usize, w: usize, h: usize, r: usize) {
    if fb.len() < WIDTH * HEIGHT || px.len() < w * h || x >= WIDTH {
        return;
    }
    let r = r.min(w / 2).min(h / 2);
    for dy in 0..h.min(HEIGHT.saturating_sub(y)) {
        let ins = row_inset(dy, h, r);
        let to = (w - ins).min(WIDTH - x);
        if to <= ins {
            continue;
        }
        let from = &px[dy * w + ins..dy * w + to];
        let at = (y + dy) * WIDTH + x;
        let row = &mut fb[at + ins..at + to];
        if solid {
            row.copy_from_slice(from);
        } else {
            for (d, &c) in row.iter_mut().zip(from) {
                straight_blend_px(d, c);
            }
        }
    }
}

/// The GPU cuts and sizes by itself. x to r are screen pixels.
fn gpu_cover(tex: &Texture, x: usize, y: usize, w: usize, h: usize, r: usize, crop: Crop) {
    if tex.w == 0 || tex.h == 0 || w == 0 || h == 0 {
        return;
    }
    let (ox, oy, cw, ch) = crop_of(tex, w, h, crop);
    gpu_ui::image(tex, [x as f32, y as f32, w as f32, h as f32], [ox, oy, ox + cw, oy + ch], r.min(w / 2).min(h / 2), 1.0);
}

/// A backdrop (ContentScale.Crop), made for this one time. Cards use `card_art`.
fn blit_cover_align(fb: &mut [u32], tex: &Texture, x: usize, y: usize, w: usize, h: usize, top_end: bool) {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return gpu_cover(tex, x, y, w, h, 0, if top_end { Crop::TopEnd } else { Crop::Center });
    }
    let (px, solid) = cover(tex, w, h, if top_end { Crop::TopEnd } else { Crop::Center });
    paste(fb, &px, solid, x, y, w, h, 0);
}

/// The picture of a card. False when it is not there (yet).
fn card_art(fb: &mut [u32], images: &mut ImageStore, key: &str, x: usize, y: usize, w: usize, h: usize, r: usize) -> bool {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return match images.get(key) {
            Some(tex) => {
                gpu_cover(tex, x, y, w, h, zp(r), Crop::Center);
                true
            }
            None => false,
        };
    }
    match images.fit(key, w, h, Crop::Center) {
        Some(f) => {
            paste(fb, &f.px, f.solid, x, y, w, h, zp(r));
            true
        }
        None => false,
    }
}

fn hero_media_image(fb: &mut [u32], images: &mut ImageStore, url: &str, seed: &str, x: usize, y: usize, w: usize, h: usize) {
    if !url.is_empty() {
        images.ensure(url);
        if let Some(tex) = images.get(url) {
            blit_cover_align(fb, tex, x, y, w, h, true);
            return;
        }
    }
    let vis_w = w.min(lw().saturating_sub(x));
    if vis_w > 0 {
        let (c0, c1) = fallback_palette(seed);
        fill_round_gradient(fb, x, y, vis_w, h, 0, c0, c1, true);
    }
}

/// Draw a clearlogo fitted in (x,y,w,h). Returns false when no texture is available.
fn logo_art(fb: &mut [u32], images: &mut ImageStore, url: &str, x: usize, y: usize, w: usize, h: usize, center_x: bool, center_y: bool) -> bool {
    if url.is_empty() {
        return false;
    }
    images.ensure(url);
    if let Some(tex) = images.get(url) {
        blit_contain(fb, tex, x, y, w, h, center_x, center_y);
        images.mark_used(url);
        true
    } else {
        false
    }
}

fn draw_brand_wordmark(fb: &mut [u32], images: &mut ImageStore, x: usize, y: usize, w: usize, h: usize, p: &Palette) -> bool {
    if let Some(tex) = images.get("asset:nuvio_wordmark") {
        blit_contain(fb, tex, x, y, w, h, true, true);
        return true;
    }
    let _ = p;
    false
}

// ---------------------------------------------------------------------------
// Sidebar — LegacySidebarScaffold / LegacySidebarButton translation
// ---------------------------------------------------------------------------

fn draw_sidebar(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    let expanded = state.sidebar_focused;
    let w = if expanded { RAIL_W_EXPANDED } else { RAIL_W_COLLAPSED };
    // Drawer surface: NuvioTheme.colors.Background, padding 12dp.
    fill_rect(fb, 0, 0, w, lh(), p.background);
    let pad = dp(12.0);

    if expanded {
        // Top: brand wordmark (42dp height) under 30dp top spacer within the padded drawer.
        let wy = pad + dp(30.0);
        if !draw_brand_wordmark(fb, images, pad, wy, w.saturating_sub(pad * 2), dp(42.0), p) {
            let label = "nuvio";
            text_center(fb, w / 2, wy + dp(8.0), label, FS_TITLE_L, p.text_primary, WEIGHT_BOLD);
        }
        // Only said when something is wrong: without this helper nothing loads.
        let sy = lh().saturating_sub(pad + dp(14.0));
        if !state.streambuf_ok {
            fill_circle(fb, pad + 10, sy + 10, 5, p.error);
            text(fb, pad + 24, sy, "Nuvio's helper is not running", FS_LABEL_S, p.text_tertiary, WEIGHT_MEDIUM);
        }
    }

    // Menu Column: items of 52dp, centered vertically + 28dp offset.
    let gap = dp(6.0);
    let n = SidebarItem::ALL.len();
    let top = dp(84.0); // below the logo
    let item_h = dp(48.0).min(lh().saturating_sub(top + dp(30.0)) / n - gap);
    let item_w = if expanded { dp(148.0) } else { dp(48.0) };
    let item_x = pad + dp(12.0);
    let total = n * item_h + (n - 1) * gap;
    let inner_h = lh().saturating_sub(pad * 2);
    let y0 = (pad + inner_h.saturating_sub(total) / 2 + dp(26.0)).min(lh().saturating_sub(total + dp(26.0)));
    for (i, item) in SidebarItem::ALL.iter().enumerate() {
        let iy = y0 + i * (item_h + gap);
        let active = i == SidebarItem::screen_index(state.screen);
        let focused = state.sidebar_focused && state.sidebar_idx == i;
        let bg = if focused {
            Some(p.focus_background)
        } else if expanded && active {
            Some(p.secondary)
        } else {
            None
        };
        if let Some(col) = bg {
            fill_rounded(fb, item_x, iy, item_w, item_h, item_h / 2, col);
        }
        let icon_tint = if focused {
            p.text_primary
        } else if expanded && active {
            p.on_secondary
        } else if active {
            p.secondary
        } else if !expanded {
            p.text_tertiary
        } else {
            p.text_secondary
        };
        // DrawerItemIcon: 22dp, CenterStart offset 13dp.
        let icon_size = dp(22.0);
        let ix0 = item_x + dp(13.0);
        let iy0 = iy + (item_h.saturating_sub(icon_size)) / 2;
        let icon_key = ["asset:icon_home", "asset:icon_discover", "asset:icon_search", "asset:icon_library", "asset:icon_settings"][i.min(4)];
        if !icon_art(fb, images, icon_key, ix0, iy0, icon_size, icon_tint) {
            let ix = ix0 + icon_size / 2;
            let iy_c = iy + item_h / 2;
            draw_icon(fb, if i == 4 { 7 } else { i }, ix, iy_c, icon_size, icon_tint);
        }
        if expanded {
            let label = item.label();
            let label_col = if focused {
                p.text_primary
            } else if active {
                p.on_secondary
            } else {
                p.text_secondary
            };
            let lx = item_x + dp(54.0);
            let max_w = item_x + item_w - dp(14.0) - lx;
            let fit = truncate_fit(label, FS_TITLE_M, WEIGHT_MEDIUM, max_w.max(40));
            let ly = iy + (item_h.saturating_sub(LH_TITLE_M)) / 2;
            text(fb, lx, ly, &fit, FS_TITLE_M, label_col, WEIGHT_MEDIUM);
        }
    }
}

// ---------------------------------------------------------------------------
// Home — ModernHomeContent / ModernHeroScene / HeroTitleBlock / ModernRowSection
// ---------------------------------------------------------------------------

fn home_rows_viewport() -> usize {
    // 52% of 540dp at 2x. Bigger: a row of posters with its title still has to fit.
    (562 * lh() / HEIGHT).max(530)
}
fn home_rows_y() -> usize {
    lh() - home_rows_viewport() // 518
}
fn home_hero_h() -> usize {
    home_rows_y() + 76 // (540 - 280.8 + 24 + 14)dp * 2
}

fn continue_watching_progress(mi: usize) -> f32 {
    match mi % 4 {
        0 => 0.62,
        1 => 0.35,
        2 => 0.78,
        _ => 0.48,
    }
}

fn draw_continue_watching_card(
    fb: &mut [u32],
    images: &mut ImageStore,
    meta: &MetaItem,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    focused: bool,
    entry: Option<&crate::progress::Entry>,
    now_ms: i64,
    sample: f32,
    p: &Palette,
) {
    let progress = entry.map_or(sample, |e| e.fraction());
    let r = dp(12.0);
    let key = landscape_key(images, meta);
    images.ensure(&key);
    if !card_art(fb, images, &key, x, y, w, h, r) {
        draw_fallback_art(fb, x, y, w, h, r, &meta.id, 0);
    }
    // Bottom gradient overlay: 45% -> 60% alpha .7 -> end alpha .95 of Background.
    let grad_rgb = p.background & 0x00FF_FFFF;
    let start_y = h * 45 / 100;
    blend_stops_v(fb, x, y + start_y, w, h - start_y, grad_rgb, &[(0.0, 0), (0.30, 178), (1.0, 242)]);

    if focused {
        stroke_rounded(fb, x, y, w, h, r, dp(2.0), p.focus_ring);
    }

    // Content info bottom-start padding 12dp.
    let pad = dp(12.0);
    let mut cy = y + h - pad;
    let is_series = meta.media_type == MediaType::Series;
    let ep_title: Option<(String, String)> = if is_series {
        let ep_no = ((meta.year as usize + progress as usize) % 3) + 1;
        let t = meta
            .episodes
            .iter()
            .find(|e| e.season == 1 && e.episode as usize == ep_no)
            .map(|e| e.title.clone())
            .unwrap_or_else(|| String::from("Episode"));
        match entry {
            Some(e) => Some((format!("S{:02} E{:02}", e.season, e.episode), if e.ep_title.is_empty() { String::from("Episode") } else { e.ep_title.clone() })),
            None => Some((format!("S01 E{:02}", ep_no), t)),
        }
    } else {
        None
    };
    if let Some((_, ref t)) = ep_title {
        let fit = truncate_fit(t, FS_BODY_S, WEIGHT_REGULAR, w.saturating_sub(pad * 2));
        cy -= LH_BODY_S;
        text(fb, x + pad, cy, &fit, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
    }
    let title_fit = truncate_fit(&meta.name, FS_TITLE_S, WEIGHT_MEDIUM, w.saturating_sub(pad * 2));
    cy -= LH_TITLE_S;
    text(fb, x + pad, cy, &title_fit, FS_TITLE_S, p.text_primary, WEIGHT_MEDIUM);
    if let Some((ref eps, _)) = ep_title {
        cy -= LH_LABEL_M;
        text(fb, x + pad, cy, eps, FS_LABEL_M, p.text_primary, WEIGHT_MEDIUM);
    }

    // Remaining time badge top-end, padding 8dp, labelSmall.
    let badge = match entry {
        Some(e) => e.badge(now_ms),
        None => format!("{}m left", (((1.0 - progress) * 169.0) as u32).max(1)),
    };
    let bw = text_width_px(&badge, FS_LABEL_S, WEIGHT_MEDIUM) + dp(16.0);
    let bh = LH_LABEL_S + dp(8.0);
    let bx = x + w.saturating_sub(dp(8.0) + bw);
    let by = y + dp(8.0);
    fill_rounded_alpha(fb, bx, by, bw, bh, dp(4.0), p.background, 204);
    text(fb, bx + dp(8.0), by + dp(4.0), &badge, FS_LABEL_S, p.text_primary, WEIGHT_MEDIUM);

    // Progress bar: horizontal 10dp, vertical 4dp, height 3dp rounded, secondary fill.
    if progress <= 0.0 {
        return;
    }
    let bar_x = x + dp(10.0);
    let bar_w = w.saturating_sub(dp(20.0));
    let bar_h = dp(3.0).max(4);
    let bar_y = y + h.saturating_sub(dp(4.0) + bar_h);
    fill_rounded_alpha(fb, bar_x, bar_y, bar_w, bar_h, bar_h / 2, C_BLACK, 92);
    let fill_w = ((bar_w as f32) * progress).max(6.0) as usize;
    fill_rounded(fb, bar_x, bar_y, fill_w.min(bar_w), bar_h, bar_h / 2, p.secondary);
}

fn draw_poster_card(
    fb: &mut [u32],
    images: &mut ImageStore,
    meta: &MetaItem,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    focused: bool,
    p: &Palette,
    show_subtitle: bool,
) {
    let key = poster_key(images, meta);
    draw_keyed_card(fb, images, meta, &key, x, y, w, h, focused, p, show_subtitle);
}

/// A poster card with the picture already chosen.
fn draw_keyed_card(
    fb: &mut [u32],
    images: &mut ImageStore,
    meta: &MetaItem,
    key: &str,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    focused: bool,
    p: &Palette,
    show_subtitle: bool,
) {
    let r = dp(12.0);
    images.ensure(key);
    if !card_art(fb, images, key, x, y, w, h, r) {
        draw_fallback_art(fb, x, y, w, h, r, &meta.id, 0);
    }
    if focused {
        stroke_rounded(fb, x, y, w, h, r, dp(2.0), p.focus_ring);
    }
    // Nuvio ModernCarouselCard labels: 8dp gap, titleMedium + optional labelMedium subtitle.
    let mut ly = y + h + dp(8.0);
    let title = truncate_fit(&meta.name, FS_TITLE_M, WEIGHT_MEDIUM, w.saturating_sub(dp(8.0)));
    text(fb, x + dp(4.0), ly, &title, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
    if show_subtitle && meta.year > 0 {
        ly += LH_TITLE_M + dp(2.0);
        let sub = if meta.media_type == MediaType::Series {
            format!("{}–", meta.year)
        } else {
            format!("{}", meta.year)
        };
        text(fb, x + dp(4.0), ly, &sub, FS_LABEL_M, p.text_secondary, WEIGHT_MEDIUM);
    }
}

fn draw_home(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    if state.metas.is_empty() || state.home_rows.is_empty() {
        background_fill(fb, state, p);
        if !state.home_loading {
            let _ = root_header(fb, p, "Home", "Nothing to show yet. Check the connection, or turn on a catalog in Add-ons.");
        }
        draw_sidebar(fb, state, images, p);
        return;
    }
    let hero_idx = state.current_home_meta_idx().min(state.metas.len() - 1);
    let hero = &state.metas[hero_idx];

    // ModernHeroMediaLayer: aligned TopEnd, offset x=+56dp, width 72% of screen, height heroBackdropHeight.
    let hero_w = round_usize(lw() as f32 * 0.72); // 1382
    let hero_x = lw() - hero_w + dp(56.0); // 650
    let bg_url = if !hero.background.is_empty() { hero.background.as_str() } else { hero.poster.as_str() };
    images.ensure(bg_url);
    let there = images.is_cached(bg_url);
    let key = format!("home|{}|{}|{:x}|{}|{}", if there { bg_url } else { hero.id.as_str() }, there, p.background, state.oled_true_black, zoom());
    if !gpu_ui::on() && images.scene_key == key && images.scene.len() == WIDTH * HEIGHT {
        fb[..WIDTH * HEIGHT].copy_from_slice(&images.scene);
        images.mark_used(bg_url);
    } else {
        background_fill(fb, state, p);
        hero_media_image(fb, images, bg_url, &hero.id, hero_x, 0, hero_w, home_hero_h());

        // ModernHeroGradientLayer (non-fullscreen): horizontal fade 0..45% of media width, then bottom strip 82%..100%.
        let fade_w = round_usize((hero_w as f32) * 0.45);
        let bg_rgb = p.background & 0x00FF_FFFF;
        blend_stops_h(
            fb,
            hero_x,
            0,
            fade_w,
            home_hero_h(),
            bg_rgb,
            &[(0.0, 255), (0.22, 219), (0.46, 143), (0.76, 41), (1.0, 0)],
        );
        let strip_y = round_usize((home_hero_h() as f32) * 0.82);
        blend_stops_v(
            fb,
            hero_x,
            strip_y,
            hero_w,
            home_hero_h() - strip_y,
            bg_rgb,
            &[(0.0, 0), (0.40, 64), (0.75, 166), (1.0, 255)],
        );
        // Below hero: root background.
        fill_rect(fb, 0, home_hero_h(), lw(), lh() - home_hero_h(), p.background);
        if !gpu_ui::on() {
            images.scene.clear();
            images.scene.extend_from_slice(&fb[..WIDTH * HEIGHT]);
            images.scene_key = key;
        }
    }

    // HeroTitleBlock: BottomStart padding start 52dp, bottom rowsViewport + 16dp, width 42%.
    let hx = ROOT_INSET + dp(52.0); // 212
    let block_w = round_usize((lw() - ROOT_INSET) as f32 * 0.42); // 761
    let block_bottom = lh() - (home_rows_viewport() + dp(16.0)); // 486

    let title_spacing = dp(8.0 * 0.92); // 14.7 -> 15
    let desc_px = sp(14.0 * 0.90); // 25.2
    let desc_lh = sp(20.0 * 0.90) as usize; // 36
    let desc_lines = if hero.description.is_empty() {
        Vec::new()
    } else {
        wrap_lines(&hero.description, desc_px, WEIGHT_REGULAR, block_w, if zoom() > 100 { 3 } else { 4 })
    };

    // Secondary metadata row content (Nuvio ModernHeroSecondaryMeta).
    let age = if !hero.rating.is_empty() && !hero.rating.chars().all(|c| c.is_ascii_digit()) {
        hero.rating.as_str()
    } else {
        ""
    };
    let status_badge = if hero.status.is_empty() {
        String::new()
    } else {
        hero.status.to_uppercase()
    };
    let has_secondary_badge = !age.is_empty() || !status_badge.is_empty();
    let has_imdb = !hero.imdb_rating.is_empty();
    let is_series = hero.media_type == MediaType::Series;
    let show_imdb_secondary = has_imdb && (is_series || has_secondary_badge);
    let show_imdb_primary = has_imdb && !is_series && !has_secondary_badge;
    let secondary_details: Vec<String> = {
        let mut d = Vec::new();
        if !hero.language.is_empty() {
            d.push(hero.language.to_uppercase());
        } else if !hero.country.is_empty() {
            d.push(hero.country.clone());
        }
        d
    };
    let has_secondary_row = show_imdb_secondary || has_secondary_badge || !secondary_details.is_empty();

    // Logo box: 100dp height, max 220dp width, min 100dp; text fallback headlineLarge * .92.
    let below = title_spacing * 3 + LH_LABEL_M + hero_badge_h() + desc_lines.len() * desc_lh;
    let logo_h = dp(100.0).min(block_bottom.saturating_sub(dp(12.0) + below));
    let logo_w = block_w.min(dp(220.0));
    let title_px = sp(28.0 * 0.92);
    let title_lh = sp(36.0 * 0.92) as usize;
    let logo_available = !hero.logo.is_empty() && {
        images.ensure(&hero.logo);
        images.get(&hero.logo).is_some()
    };
    let title_fallback_lines = if logo_available {
        Vec::new()
    } else {
        wrap_lines(&hero.name, title_px, WEIGHT_SEMIBOLD, logo_w, 2)
    };
    let head_h = if logo_available { logo_h } else { title_fallback_lines.len() * title_lh };

    let primary_h = LH_LABEL_M;
    let secondary_h = if has_secondary_row { hero_badge_h() } else { 0 };
    let desc_h = desc_lines.len() * desc_lh;
    let mut total_h = head_h + title_spacing + primary_h;
    if has_secondary_row {
        total_h += title_spacing + secondary_h;
    }
    if !desc_lines.is_empty() {
        total_h += title_spacing + desc_h;
    }
    let mut cy = block_bottom.saturating_sub(total_h).max(dp(12.0));

    // Head: clearlogo PNG (MetaHub) or fallback headline title.
    if logo_available {
        let _ = logo_art(fb, images, &hero.logo, hx, cy, logo_w, logo_h, false, true);
        // Subtle shadow behind clearlogos on bright backdrops is handled by blit over hero gradient.
    } else {
        let _ = draw_wrapped_lines(fb, hx, cy, &title_fallback_lines, title_px, title_lh, p.text_primary, WEIGHT_SEMIBOLD);
    }
    cy += head_h + title_spacing;

    // Primary meta row: "Movie • Sci-Fi | runtime | year | IMDb" (labelMedium 12sp).
    let mut mx = hx;
    let mut leading = String::from(hero.media_type.hero_label());
    if let Some(g) = hero.genres.first() {
        leading.push_str("  \u{2022}  ");
        leading.push_str(g);
    }
    text(fb, mx, cy, &leading, FS_LABEL_M, p.text_secondary, WEIGHT_MEDIUM);
    mx += text_width_px(&leading, FS_LABEL_M, WEIGHT_MEDIUM);
    let mut trailing: Vec<String> = Vec::new();
    let rt = hero.runtime_display();
    if !rt.is_empty() {
        trailing.push(rt);
    }
    if hero.year > 0 {
        trailing.push(format!("{}", hero.year));
    }
    for item in &trailing {
        mx += dp(8.0);
        meta_divider(fb, mx, cy + LH_LABEL_M / 2, p.text_tertiary);
        mx += 2 + dp(8.0);
        text(fb, mx, cy, item, FS_LABEL_M, p.text_secondary, WEIGHT_MEDIUM);
        mx += text_width_px(item, FS_LABEL_M, WEIGHT_MEDIUM);
    }
    if show_imdb_primary {
        mx += dp(8.0);
        meta_divider(fb, mx, cy + LH_LABEL_M / 2, p.text_tertiary);
        mx += 2 + dp(8.0);
        let _ = imdb_label(fb, mx, cy, &hero.imdb_rating, p.text_secondary, dp(24.0));
    }
    cy += primary_h + title_spacing;

    // Secondary meta row: badges + IMDb + language/country.
    if has_secondary_row {
        let mut sx = hx;
        let bh = hero_badge_h();
        let border = alpha(p.text_primary, 0x8C);
        if !age.is_empty() && !status_badge.is_empty() {
            sx += hero_combined_badge(fb, sx, cy, age, &status_badge, p) + dp(8.0);
        } else if !age.is_empty() {
            let w = hero_badge(fb, sx, cy, age, p.text_primary, border, p);
            sx += w + dp(8.0);
        } else if !status_badge.is_empty() {
            let w = hero_badge(fb, sx, cy, &status_badge, p.text_primary, border, p);
            sx += w + dp(8.0);
        }
        if show_imdb_secondary {
            if sx > hx {
                meta_divider(fb, sx, cy + bh / 2, p.text_tertiary);
                sx += 2 + dp(8.0);
            }
            sx += imdb_label(fb, sx, cy + dp(4.0), &hero.imdb_rating, p.text_secondary, dp(24.0)) + dp(8.0);
        }
        for d in &secondary_details {
            if sx > hx {
                meta_divider(fb, sx, cy + bh / 2, p.text_tertiary);
                sx += 2 + dp(8.0);
            }
            text(fb, sx, cy + dp(4.0), d, FS_LABEL_M, p.text_tertiary, WEIGHT_MEDIUM);
            sx += text_width_px(d, FS_LABEL_M, WEIGHT_MEDIUM) + dp(8.0);
        }
        cy += secondary_h + title_spacing;
    }

    // Synopsis: bodyMedium * 0.90, max 4 lines, TextPrimary.
    if !desc_lines.is_empty() {
        let _ = draw_wrapped_lines(fb, hx, cy, &desc_lines, desc_px, desc_lh, p.text_primary, WEIGHT_REGULAR);
    }

    // Rows viewport: ModernHomeRowsList aligned BottomStart, rowHorizontalPadding 52dp.
    // When a lower row is focused The bringIntoViewSpec anchors it at 40dp inset inside viewport.
    let row_x = ROOT_INSET + dp(52.0);
    let start_row = state.home_row.min(state.home_rows.len().saturating_sub(1));
    let mut ry = home_rows_y();
    let cw_post = round_usize((126.0 * 0.84 * 1.08) * SCALE); // 229
    let ch_post = cw_post * 3 / 2; // 343 (2:3 poster)
    let cw_cw = round_usize((126.0 * 1.24 * 1.34) * SCALE); // 419
    let ch_cw = round_usize(cw_cw as f32 / 1.77); // 237
    let row_gap = dp(12.0); // 24
    let item_gap = dp(12.0); // 24
    for ri in start_row..state.home_rows.len() {
        let row = &state.home_rows[ri];
        // Row title: titleMedium SemiBold, padding start 52dp, bottom 14dp.
        let title_y = ry;
        if title_y + LH_TITLE_M > lh() - 44 {
            break;
        }
        let title = truncate_fit(&row.title, FS_TITLE_M, WEIGHT_SEMIBOLD, root_r() - row_x);
        text(fb, row_x, title_y, &title, FS_TITLE_M, p.text_primary, WEIGHT_SEMIBOLD);
        let content_y = title_y + LH_TITLE_M + dp(14.0);
        if content_y >= lh() {
            break;
        }
        let is_cw = row.key.contains("continue");
        let (card_w, card_h) = if is_cw { (cw_cw, ch_cw) } else { (cw_post, ch_post) };
        let row_focus = !state.sidebar_focused && state.update_focus == 0 && state.home_row == ri;
        let mut cx = row_x;
        // Scroll horizontal LazyRow to keep focused column visible.
        let visible_cols = ((root_r() + 100 - row_x + item_gap) / (card_w + item_gap)).max(1);
        let first_col = (state.home_col_of(ri) + 1).saturating_sub(visible_cols);
        let mut drew_any = false;
        for ci in first_col..row.indices.len() {
            if cx + card_w > lw() + dp(48.0) {
                break;
            }
            let mi = row.indices[ci];
            if let Some(meta) = state.metas.get(mi) {
                let focused = row_focus && state.home_col == ci;
                if is_cw {
                    draw_continue_watching_card(fb, images, meta, cx, content_y, card_w, card_h, focused, state.watch_entry(&meta.id), state.now * 1000, continue_watching_progress(mi), p);
                } else {
                    draw_poster_card(fb, images, meta, cx, content_y, card_w, card_h, focused, p, true);
                }
                drew_any = true;
            }
            cx += card_w + item_gap;
            let _ = drew_any;
        }
        // Row height: row 0 (CW) height 76 + 237; catalog rows 76 + 343 + 16 + 48 + 4 + 32.
        let row_h = if is_cw {
            LH_TITLE_M + dp(14.0) + card_h
        } else {
            LH_TITLE_M + dp(14.0) + card_h + dp(8.0) + LH_TITLE_M + dp(2.0) + LH_LABEL_M
        };
        ry += row_h + row_gap;
        if ry >= lh() {
            break;
        }
    }
    prepare_home(state, images);

    draw_sidebar(fb, state, images, p);
}

/// First number of `ImageStore::ahead`, so that no screen takes another one's place for its own.
const AHEAD_DISCOVER: usize = usize::MAX;
const AHEAD_SEARCH: usize = usize::MAX - 1;
const AHEAD_LIBRARY: usize = usize::MAX - 2;
const AHEAD_PERSON: usize = usize::MAX - 3;

/// Asks for posters just outside the screen, nearest first. Once for each place.
fn prepare_titles(state: &AppState, images: &mut ImageStore, at: (usize, usize, usize, usize), list: impl Iterator<Item = usize>) {
    if images.ahead == at {
        return;
    }
    images.ahead = at;
    // The last one asked for comes first.
    let list: Vec<usize> = list.collect();
    for m in list.iter().rev().filter_map(|&i| state.metas.get(i)) {
        let key = poster_key(images, m);
        images.prepare(&key);
    }
}

/// Asks for what the next presses will show: more of these rows, the rows below, and the
/// backdrops and logos next to the focus.
fn prepare_home(state: &AppState, images: &mut ImageStore) {
    let at = (state.home_row, state.home_col, state.metas.len(), state.home_rows.len());
    if images.ahead == at {
        return;
    }
    images.ahead = at;
    let (row, col) = (state.home_row, state.home_col);
    let title = |r: usize, c: usize| state.home_rows.get(r).and_then(|x| x.indices.get(c)).and_then(|&i| state.metas.get(i));
    // The last one asked for comes first.
    for r in (row..(row + 4).min(state.home_rows.len())).rev() {
        let wide = state.home_rows[r].key.contains("continue");
        let col = state.home_col_of(r);
        for c in (col.saturating_sub(6)..col + 8).rev() {
            if let Some(m) = title(r, c) {
                let key = if wide { landscape_key(images, m) } else { poster_key(images, m) };
                images.prepare(&key);
            }
        }
    }
    for (r, c) in [(row.wrapping_sub(1), state.home_col_of(row.wrapping_sub(1))), (row, col.wrapping_sub(1)), (row + 1, state.home_col_of(row + 1)), (row, col + 1)] {
        if let Some(m) = title(r, c) {
            images.prepare(if m.background.is_empty() { &m.poster } else { &m.background });
            images.prepare(&m.logo);
        }
    }
}

fn background_fill(fb: &mut [u32], state: &AppState, p: &Palette) {
    let bg = if state.oled_true_black { C_BLACK } else { p.background };
    if gpu_ui::on() {
        return gpu_ui::fill(0, 0, WIDTH, HEIGHT, 0, bg, 1.0);
    }
    for px in fb.iter_mut() {
        *px = bg;
    }
}

fn root_header(fb: &mut [u32], p: &Palette, title: &str, subtitle: &str) -> usize {
    // Nuvio screen headers: headlineMedium 24sp semibold at top padding, bodyMedium subtitle.
    let _ = root_header;
    text(fb, ROOT_X, dp(20.0), title, FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    let mut y = dp(20.0) + dp(32.0) + dp(4.0);
    if !subtitle.is_empty() {
        text(fb, ROOT_X, y, subtitle, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        y += LH_BODY_M;
    }
    y
}

// ---------------------------------------------------------------------------
// Discover — DiscoverSection / DiscoverDropdownPicker / GridContentCard
// ---------------------------------------------------------------------------

fn draw_discover(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    // DiscoverScreen: padding(top = 16dp); DiscoverSection padding horizontal 48dp.
    let x0 = ROOT_X;
    let content_w = root_r() - x0;
    text(fb, x0, dp(16.0), "Discover", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    let mut y = dp(16.0) + LH_HEADLINE_M + dp(12.0); // DiscoverSection spacedBy(md = 12dp)

    let options: [Vec<String>; 3] = [state.discover_options(0), state.discover_options(1), state.discover_options(2)];
    let label = |i: usize| options[i].get(state.discover_choice(i)).map(|s| s.as_str()).unwrap_or("Default");
    let filters: [(&str, &str); 3] = [("Type", label(0)), ("Catalog", label(1)), ("Genre", label(2))];
    let gap = dp(12.0);
    let fw = (content_w - gap * 2) / 3;
    let fh = dp(10.0) * 2 + LH_LABEL_S + dp(2.0) + LH_TITLE_M; // padding 10dp + labelSmall + 2dp + titleMedium
    for (i, (title, value)) in filters.iter().enumerate() {
        let fx = x0 + i * (fw + gap);
        let focused = state.discover_filter_focus && state.discover_filter_idx == i;
        let bg = if focused { p.focus_background } else { p.background_card };
        fill_rounded(fb, fx, y, fw, fh, dp(14.0), bg);
        if focused {
            stroke_rounded(fb, fx, y, fw, fh, dp(14.0), dp(2.0), p.focus_ring);
        } else {
            stroke_rounded(fb, fx, y, fw, fh, dp(14.0), 2, alpha(p.divider, 0xCC));
        }
        let px = dp(14.0);
        let py = dp(10.0);
        text(fb, fx + px, y + py, title, FS_LABEL_S, p.text_tertiary, WEIGHT_MEDIUM);
        let val_y = y + py + LH_LABEL_S + dp(2.0);
        let val_fit = truncate_fit(value, FS_TITLE_M, WEIGHT_MEDIUM, fw.saturating_sub(px * 2 + dp(24.0)));
        text(fb, fx + px, val_y, &val_fit, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
        // Chevron down/up (20dp).
        let chx = fx + fw - px - dp(10.0);
        let chy = val_y + LH_TITLE_M / 2;
        let col = if focused { p.focus_ring } else { p.text_secondary };
        line_thick(fb, chx as i32 - 10, chy as i32 - 4, chx as i32, chy as i32 + 6, 3, col);
        line_thick(fb, chx as i32, chy as i32 + 6, chx as i32 + 10, chy as i32 - 4, 3, col);
    }
    y += fh + dp(12.0);

    // Catalog metadata line, textTertiary labelMedium.
    let menu_y = y;
    let mut meta = match state.discover_catalog() {
        Some(c) => c.addon_name.clone(),
        None => String::from("Offline titles"),
    };
    meta.push_str("  \u{2022}  ");
    meta.push_str(label(0));
    if state.discover_genre_idx > 0 {
        meta.push_str("  \u{2022}  ");
        meta.push_str(label(2));
    }
    text(fb, x0, y, &meta, FS_LABEL_M, p.text_tertiary, WEIGHT_MEDIUM);
    y += LH_LABEL_M + dp(14.0);

    let items = state.discover_filtered();
    let loading = state.discover_loading || state.discover_dirty;
    if items.is_empty() && loading {
        let cols = state.discover_columns();
        let hgap = dp(10.0);
        let cw = (content_w - hgap * (cols - 1)) / cols.max(1);
        for c in 0..cols {
            fill_rounded(fb, x0 + c * (cw + hgap), y, cw, cw * 3 / 2, dp(12.0), p.background_card);
        }
    } else if items.is_empty() {
        text_center(fb, x0 + content_w / 2, y + 120, "No content found", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
        text_center(fb, x0 + content_w / 2, y + 120 + LH_TITLE_L + dp(8.0), "Try a different genre or catalog", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    }

    // GridCells.Adaptive(minSize = 126dp = 252px), horizontal spacing 10dp, vertical 16dp.
    let cols = state.discover_columns();
    let hgap = dp(10.0);
    let cw = (content_w - hgap * (cols - 1)) / cols.max(1);
    let ch = cw * 3 / 2;
    let vgap = dp(16.0);
    let item_h = ch + dp(8.0) + LH_TITLE_M + dp(2.0) + LH_LABEL_M;
    let focus_row = state.discover_idx / cols;
    let grid_y = y;
    // Scroll so focused row remains in viewport (simple page window of rows).
    let rows_visible = ((lh().saturating_sub(grid_y)) / (item_h + vgap)).max(1);
    let first_row = if focus_row >= rows_visible {
        focus_row + 1 - rows_visible
    } else {
        0
    };
    let total_rows = (items.len() + cols - 1) / cols.max(1);
    let below = items.iter().skip((first_row + rows_visible + 1) * cols).take(2 * cols).copied();
    prepare_titles(state, images, (AHEAD_DISCOVER, first_row, items.len(), state.discover_catalog_idx), below);
    for r in first_row..(first_row + rows_visible + 1).min(total_rows) {
        let ry = grid_y + (r - first_row) * (item_h + vgap);
        if ry >= lh() {
            break;
        }
        for c in 0..cols {
            let li = r * cols + c;
            let mi = match items.get(li) {
                Some(&v) => v,
                None => continue,
            };
            let meta = match state.metas.get(mi) {
                Some(m) => m,
                None => continue,
            };
            let cx = x0 + c * (cw + hgap);
            let focused = !state.sidebar_focused && !state.discover_filter_focus && state.discover_idx == li;
            draw_poster_card(fb, images, meta, cx, ry, cw, ch, focused, p, true);
        }
    }

    // Open dropdown (Nuvio DropdownMenu): over the grid, scrolls with the focus.
    if state.discover_open {
        let idx = state.discover_filter_idx.min(options.len() - 1);
        let opts = &options[idx];
        let fx = x0 + idx * (fw + gap);
        let item_h = LH_BODY_L + dp(12.0);
        let visible = opts.len().min(((lh() - 80).saturating_sub(menu_y) / item_h).max(1));
        let first = (state.discover_option + 1).saturating_sub(visible);
        let dh = visible * item_h + dp(12.0);
        fill_rounded(fb, fx, menu_y, fw, dh, dp(14.0), p.background_card);
        stroke_rounded(fb, fx, menu_y, fw, dh, dp(14.0), 2, alpha(p.divider, 0xCC));
        for (row, oi) in (first..first + visible).enumerate() {
            let oy = menu_y + dp(6.0) + row * item_h;
            let ox = fx + dp(6.0);
            let ow = fw.saturating_sub(dp(12.0));
            if oi == state.discover_option {
                fill_rounded(fb, ox, oy, ow, item_h, dp(10.0), p.focus_background);
                stroke_rounded(fb, ox, oy, ow, item_h, dp(10.0), dp(2.0), p.focus_ring);
            }
            let ink = if oi == state.discover_choice(idx) { p.text_primary } else { p.text_secondary };
            let line = truncate_fit(&opts[oi], FS_BODY_L, WEIGHT_REGULAR, ow - dp(28.0));
            text(fb, ox + dp(14.0), oy + (item_h.saturating_sub(LH_BODY_L)) / 2, &line, FS_BODY_L, ink, WEIGHT_REGULAR);
        }
        if first > 0 {
            draw_more_arrow(fb, fx + fw - dp(16.0), menu_y + dp(14.0), (0, -1), p.text_secondary);
        }
        if first + visible < opts.len() {
            draw_more_arrow(fb, fx + fw - dp(16.0), menu_y + dh - dp(14.0), (0, 1), p.text_secondary);
        }
    }

    draw_sidebar(fb, state, images, p);
}

// ---------------------------------------------------------------------------
// Search — SearchScreen with controller keyboard + live poster results
// ---------------------------------------------------------------------------

/// The text field on top of both search views (SearchInputField).
fn draw_search_field(fb: &mut [u32], state: &AppState, y: usize, p: &Palette) {
    let w = root_r() - ROOT_X;
    let h = dp(56.0);
    fill_rounded(fb, ROOT_X, y, w, h, dp(12.0), p.background_card);
    stroke_rounded(fb, ROOT_X, y, w, h, dp(12.0), 2, alpha(p.divider, 0xCC));
    let icx = ROOT_X + dp(28.0);
    let icy = y + h / 2;
    stroke_circle(fb, icx, icy - 2, dp(9.0), 3, p.text_secondary);
    line_thick(fb, icx as i32 + 8, icy as i32 + 8, icx as i32 + 16, icy as i32 + 16, 3, p.text_secondary);
    let ty = y + (h - LH_TITLE_M) / 2;
    if state.search_query.is_empty() {
        text(fb, ROOT_X + dp(60.0), ty, "Search movies & series", FS_TITLE_M, p.text_tertiary, WEIGHT_REGULAR);
    } else {
        let q = truncate_fit(&state.search_query, FS_TITLE_M, WEIGHT_MEDIUM, w - dp(100.0));
        text(fb, ROOT_X + dp(60.0), ty, &q, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
    }
}

/// Full-screen results: the field, then one CatalogRowSection per add-on catalog.
/// More of the rows on screen, and the two rows after them.
fn prepare_search(state: &AppState, images: &mut ImageStore) {
    let rows = state.visible_search_rows();
    let at = rows.iter().position(|&r| r == state.search_row).unwrap_or(0);
    let mut list: Vec<usize> = Vec::new();
    for &ri in rows.iter().skip(at).take(4) {
        let row = &state.search_rows[ri];
        list.extend(row.indices.iter().skip(row.col.saturating_sub(6)).take(16));
    }
    let col = state.search_rows.get(state.search_row).map_or(0, |r| r.col);
    prepare_titles(state, images, (AHEAD_SEARCH, state.search_row, col, state.search_pending * 1000 + rows.len()), list.into_iter());
}

fn draw_search_results(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    prepare_search(state, images);
    const CARD_W: usize = 252; // 126dp
    const CARD_H: usize = 378; // 189dp
    const GAP: usize = 32; // spacing.lg
    const HEAD_H: usize = LH_HEADLINE_M + 8 + LH_LABEL_M + 24;
    const ROW_H: usize = HEAD_H + CARD_H + 16 + LH_TITLE_M + 4 + LH_LABEL_M;
    let rows = state.visible_search_rows();
    let at = rows.iter().position(|&r| r == state.search_row).unwrap_or(0);
    let mut y = dp(16.0);
    if at == 0 {
        draw_search_field(fb, state, y, p);
        y += dp(56.0) + GAP;
    }
    if rows.is_empty() && state.search_pending == 0 {
        let cx = (ROOT_X + root_r()) / 2;
        let cy = lh() / 2 - 60;
        stroke_circle(fb, cx - 4, cy - 90, dp(20.0), 5, p.text_tertiary);
        line_thick(fb, cx as i32 + 26, cy as i32 - 60, cx as i32 + 46, cy as i32 - 40, 6, p.text_tertiary);
        let (title, sub) = if state.catalogs.iter().any(|c| c.searchable) {
            ("No Results", "Try searching with different keywords")
        } else {
            ("No Results", "No searchable catalogs found in installed addons")
        };
        text_center(fb, cx, cy, title, FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
        text_center(fb, cx, cy + LH_TITLE_L + dp(4.0), sub, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        return;
    }
    let fits = (lw() - ROOT_X) / (CARD_W + GAP);
    for (n, &ri) in rows.iter().enumerate().skip(at) {
        if y + HEAD_H >= lh() {
            return;
        }
        let row = &state.search_rows[ri];
        let title = truncate_fit(&row.title, FS_HEADLINE_M, WEIGHT_SEMIBOLD, root_r() - ROOT_X);
        text(fb, ROOT_X, y, &title, FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
        let from = format!("from {}", row.addon);
        text(fb, ROOT_X, y + LH_HEADLINE_M + 8, &from, FS_LABEL_M, p.text_tertiary, WEIGHT_MEDIUM);
        let first = (row.col + 1).saturating_sub(fits);
        for (c, &mi) in row.indices.iter().enumerate().skip(first) {
            let x = ROOT_X + (c - first) * (CARD_W + GAP);
            if x >= lw() {
                break;
            }
            if let Some(meta) = state.metas.get(mi) {
                let focused = !state.sidebar_focused && n == at && c == row.col;
                draw_poster_card(fb, images, meta, x, y + HEAD_H, CARD_W, CARD_H, focused, p, true);
            }
        }
        y += ROW_H + GAP;
    }
    // Skeleton rows while add-ons are still answering.
    if state.search_pending > 0 {
        for _ in 0..if rows.is_empty() { 2 } else { 1 } {
            if y + HEAD_H >= lh() {
                return;
            }
            fill_rounded(fb, ROOT_X, y + 12, dp(180.0), dp(20.0), dp(6.0), p.background_card);
            fill_rounded(fb, ROOT_X, y + LH_HEADLINE_M + 12, dp(80.0), dp(10.0), dp(5.0), p.background_card);
            for c in 0..8 {
                let x = ROOT_X + c * (CARD_W + GAP);
                if x < lw() {
                    fill_rounded(fb, x, y + HEAD_H, CARD_W, CARD_H, dp(12.0), p.background_card);
                }
            }
            y += ROW_H + GAP;
        }
    }
}

/// RecentSearchesSection beside the keyboard.
fn draw_recent_searches(fb: &mut [u32], state: &AppState, x: usize, y: usize, w: usize, p: &Palette) {
    let focus = if state.sidebar_focused { None } else { state.recent_focus };
    let button = |fb: &mut [u32], bx: usize, by: usize, bw: usize, label: &str, on: bool| {
        let h = dp(40.0);
        fill_rounded(fb, bx, by, bw, h, dp(12.0), if on { p.focus_background } else { p.background_card });
        if on {
            stroke_rounded(fb, bx, by, bw, h, dp(12.0), dp(2.0), p.focus_ring);
        }
        let line = truncate_fit(label, FS_LABEL_L, WEIGHT_MEDIUM, bw - dp(32.0));
        text(fb, bx + dp(16.0), by + (h - LH_LABEL_L) / 2, &line, FS_LABEL_L, p.text_primary, WEIGHT_MEDIUM);
    };
    text(fb, x, y + (dp(40.0) - LH_TITLE_M) / 2, if zoom() > 100 { "Recent" } else { "Recent searches" }, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
    let cw = text_width_px("Clear history", FS_LABEL_L, WEIGHT_MEDIUM) + dp(32.0) + 2;
    button(fb, x + w - cw, y, cw, "Clear history", focus == Some(0));
    for (i, q) in state.recent_searches.iter().enumerate() {
        button(fb, x, y + (i + 1) * dp(46.0), w, q, focus == Some(i + 1));
    }
}

fn draw_search(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    if state.search_full {
        draw_search_results(fb, state, images, p);
        draw_sidebar(fb, state, images, p);
        return;
    }
    let x0 = ROOT_X;
    let content_w = root_r() - x0;
    let _ = content_w;
    text(fb, x0, dp(16.0), "Search", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    let field_y = dp(16.0) + LH_HEADLINE_M + dp(12.0);
    let field_h = dp(56.0);
    draw_search_field(fb, state, field_y, p);

    let top = field_y + field_h + dp(16.0);
    let kw = (dp(440.0) * (lw() - ROOT_X) / (WIDTH - ROOT_X)).min(dp(440.0)); // 880
    let kx = x0;
    let kh = dp(290.0);
    fill_rounded(fb, kx, top, kw, kh, dp(16.0), p.panel);
    stroke_rounded(fb, kx, top, kw, kh, dp(16.0), 2, alpha(p.divider, 0xCC));
    text(fb, kx + dp(24.0), top + dp(16.0), "ON-SCREEN KEYBOARD", FS_LABEL_M, p.text_tertiary, WEIGHT_SEMIBOLD);

    let cols = KB_COLS;
    let kgap = dp(4.0);
    let key_w = ((kw - dp(30.0) + kgap) / cols - kgap).min(dp(37.0));
    let key_h = dp(32.0);
    let grid_w = cols * key_w + (cols - 1) * kgap;
    let gx = kx + (kw.saturating_sub(grid_w)) / 2;
    let gy = top + dp(54.0);
    let focus = if state.sidebar_focused || state.recent_focus.is_some() { None } else { Some(state.search_kb_idx) };
    draw_keys(fb, SEARCH_KB, (gx, gy), (key_w, key_h), kgap, focus, ShiftState::Off, p);

    // Results panel: poster grid of live search results.
    let rx = kx + kw + dp(14.0);
    let rw = root_r() - rx;
    let rh = lh().saturating_sub(top + dp(32.0));
    fill_rounded(fb, rx, top, rw, rh, dp(16.0), p.panel);
    stroke_rounded(fb, rx, top, rw, rh, dp(16.0), 2, alpha(p.divider, 0xCC));
    if state.shows_recent_searches() {
        draw_recent_searches(fb, state, rx + dp(20.0), top + dp(16.0), rw - dp(40.0), p);
        draw_sidebar(fb, state, images, p);
        return;
    }
    let heading = if state.search_query.trim().is_empty() {
        String::from("Popular Now")
    } else {
        format!("Results  \u{2022}  {}", state.search_results.len())
    };
    text(fb, rx + dp(20.0), top + dp(16.0), &heading, FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
    let rgrid_y = top + dp(16.0) + LH_TITLE_L + dp(14.0);
    let rcols = 4usize;
    let rhgap = dp(10.0);
    let rpad = dp(20.0);
    let rcw = (rw.saturating_sub(rpad * 2 + rhgap * (rcols - 1))) / rcols;
    let rch = rcw * 3 / 2;
    let rvgap = dp(12.0);
    let row_h = rch + dp(4.0) + LH_TITLE_S + dp(2.0) + LH_LABEL_S + rvgap;
    let max_rows = ((top + rh).saturating_sub(rgrid_y + dp(16.0)) / row_h).max(1);
    let total_slots = rcols * max_rows;
    for (slot, &mi) in state.search_results.iter().take(total_slots).enumerate() {
        let meta = match state.metas.get(mi) {
            Some(m) => m,
            None => continue,
        };
        let c = slot % rcols;
        let r = slot / rcols;
        let cx = rx + rpad + c * (rcw + rhgap);
        let cy = rgrid_y + r * row_h;
        draw_poster_card(fb, images, meta, cx, cy, rcw, rch, false, p, true);
    }
    if state.search_results.is_empty() {
        text_center(fb, rx + rw / 2, top + rh / 2 - 20, "Nothing loaded yet matches", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
        text_center(fb, rx + rw / 2, top + rh / 2 + LH_TITLE_L, "Press GO to search all add-ons", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    }

    draw_sidebar(fb, state, images, p);
}

// ---------------------------------------------------------------------------
// Streams — StreamScreen (full-screen source picker)
// ---------------------------------------------------------------------------

fn push_badge(out: &mut Vec<String>, label: &str) {
    if !out.iter().any(|x| x == label) {
        out.push(String::from(label));
    }
}

fn stream_badge_list(stream: &StreamEntry) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if !stream.size_label.is_empty() {
        push_badge(&mut out, &stream.size_label);
    }
    let title_l = stream.title.to_ascii_lowercase();
    let badge_l = stream.badge.to_ascii_lowercase();
    let all = format!("{} {}", title_l, badge_l);
    if all.contains("2160p") || all.contains("4k") { push_badge(&mut out, "4K"); }
    if all.contains("1080p") { push_badge(&mut out, "1080P"); }
    if all.contains("720p") { push_badge(&mut out, "720P"); }
    if all.contains("remux") { push_badge(&mut out, "REMUX"); }
    if all.contains("bluray") || all.contains("blu-ray") || all.contains("blu.ray") { push_badge(&mut out, "BLURAY"); }
    if all.contains("web-dl") || all.contains("webdl") || all.contains("web.dl") { push_badge(&mut out, "WEB-DL"); }
    if all.contains("webrip") { push_badge(&mut out, "WEBRIP"); }
    if crate::streams::says_dv(&all) { push_badge(&mut out, "DV"); }
    if all.contains("hdr10+") { push_badge(&mut out, "HDR10+"); }
    if (crate::streams::says_hdr(&all) && !all.contains("hdr10+")) || badge_l.contains("hdr") { push_badge(&mut out, "HDR"); }
    if all.contains("hevc") || all.contains("x265") || all.contains("h.265") || all.contains("h265") { push_badge(&mut out, "HEVC"); }
    if all.contains("avc") || all.contains("x264") || all.contains("h.264") || all.contains("h264") { push_badge(&mut out, "H.264"); }
    if all.contains("av1") { push_badge(&mut out, "AV1"); }
    if all.contains("truehd") { push_badge(&mut out, "TRUEHD"); }
    if all.contains("atmos") { push_badge(&mut out, "ATMOS"); }
    if all.contains("dts-hd") || all.contains("dtshd") || all.contains("dts.hd") { push_badge(&mut out, "DTS-HD"); }
    if all.contains("ddp") || all.contains("dd+") || all.contains("eac3") { push_badge(&mut out, "DD+"); }
    if all.contains("aac") { push_badge(&mut out, "AAC"); }
    if all.contains("flac") { push_badge(&mut out, "FLAC"); }
    if stream.torrent.is_some() { push_badge(&mut out, "TORBOX"); }
    if stream.badge.is_empty() && all.contains("dts") && !out.iter().any(|x| x == "DTS-HD") {
        push_badge(&mut out, "DTS");
    }
    out
}

/// A picture between letters is a little bigger than they are.
fn bit_width(b: &Bit, px: f32, weight: i32) -> usize {
    match b {
        Bit::Text(t) => text_width_px(t, px, weight),
        Bit::Pic(_) => (px * 1.3) as usize,
    }
}

fn draw_bits(fb: &mut [u32], images: &mut ImageStore, x: usize, y: usize, line: &[Bit], px: f32, line_h: usize, color: u32, weight: i32) {
    let size = (px * 1.15) as usize;
    let ty = (y + line_h / 2).saturating_sub(line_box_px(px) / 2);
    let mut at = x;
    for b in line {
        match b {
            Bit::Text(t) => text(fb, at, ty, t, px, color, weight),
            Bit::Pic(n) => {
                let key = emoji::image_key(*n);
                if !images.is_cached(&key) {
                    if let Some(png) = emoji::picture(*n) {
                        let _ = images.seed_from_bytes(&key, png);
                    }
                }
                if let Some(tex) = images.get(&key) {
                    blit_contain(fb, tex, at + (px * 0.05) as usize, y + line_h.saturating_sub(size) / 2, size, size, true, true);
                }
            }
        }
        at += bit_width(b, px, weight);
    }
}

/// A source in the add-on's own words (StreamCard in StreamScreen.kt).
struct OwnText {
    /// Each line as it is drawn, and whether it belongs to the name.
    lines: Vec<(Vec<Bit>, bool)>,
}

const STREAM_CARD_H: usize = 204; // 102dp
/// Cards with the add-on's text are tighter, so that more of them fit.
const OWN_PAD: usize = 10;
const OWN_NAME_LH: usize = 32;
const OWN_LH: usize = 28;
const OWN_GAP: usize = 20;
/// Above and below the text: padding, gap and the row of chips.
const OWN_FRAME: usize = OWN_PAD * 2 + 4 + 40;

/// Lines until `room_h` is full, `each` at most for one line of the add-on.
fn own_text(stream: &StreamEntry, card_w: usize, room_h: usize, each: usize) -> Option<OwnText> {
    let (name, below) = stream.about.split_once('\u{1}')?;
    let room = card_w.saturating_sub(dp(16.0) * 2 + dp(110.0));
    let mut own = OwnText { lines: Vec::new() };
    let mut used = 0;
    'all: for (part, is_name) in [(name, true), (below, false)] {
        let (px, weight, lh) = if is_name { (FS_TITLE_S, WEIGHT_MEDIUM, OWN_NAME_LH) } else { (FS_BODY_S, WEIGHT_REGULAR, OWN_LH) };
        for l in part.lines() {
            // Room for the dots of a line that is cut.
            let mut wrapped = emoji::wrap(l, room.saturating_sub(dp(10.0)), each, &|b| bit_width(b, px, weight));
            // Empty lines only where there is room for everything.
            if wrapped.is_empty() && each > 2 && !own.lines.is_empty() {
                wrapped.push(Vec::new());
            }
            for line in wrapped {
                if used + lh > room_h {
                    if let Some((last, _)) = own.lines.last_mut() {
                        let dots = String::from("\u{2026}");
                        if !matches!(last.last(), Some(Bit::Text(t)) if t.ends_with(&dots)) {
                            last.push(Bit::Text(dots));
                        }
                    }
                    break 'all;
                }
                used += lh;
                own.lines.push((line, is_name));
            }
        }
    }
    (!own.lines.is_empty()).then_some(own)
}

/// The text and height of a card in a list `avail` high. At normal menu size three fit; the one with
/// the focus grows as far as its text needs.
fn own_card(stream: &StreamEntry, card_w: usize, avail: usize, focused: bool) -> (Option<OwnText>, usize) {
    let room = if focused { avail } else { avail.saturating_sub(OWN_GAP * 2) / 3 };
    // Five lines at least, also with the largest menu size.
    let room = room.saturating_sub(OWN_FRAME).max(OWN_NAME_LH + OWN_LH * 4);
    match own_text(stream, card_w, room, if focused { 40 } else { 2 }) {
        Some(own) => {
            let text: usize = own.lines.iter().map(|l| if l.1 { OWN_NAME_LH } else { OWN_LH }).sum();
            // Never lower than the add-on's logo and name.
            let h = (OWN_FRAME + text).max(OWN_PAD * 2 + dp(32.0) + dp(4.0) + LH_LABEL_S);
            (Some(own), h.min(avail))
        }
        None => (None, STREAM_CARD_H.min(avail)),
    }
}

/// The height of such a card, for the tests.
#[allow(dead_code)]
pub fn own_card_height(stream: &StreamEntry, card_w: usize, avail: usize, focused: bool) -> usize {
    own_card(stream, card_w, avail, focused).1
}

/// The card at the top of a list of cards of different heights. It stays where it was
/// (`top`) until the focus would leave the list.
pub fn list_top(top: usize, focus: usize, len: usize, avail: usize, gap: usize, height: &mut dyn FnMut(usize) -> usize) -> usize {
    // No card is so low that more than eight fit, so a far jump measures no more.
    let mut top = top.min(focus).max(focus.saturating_sub(7));
    let mut used: usize = (top..=focus).map(|i| height(i) + gap).sum();
    while top < focus && used > avail + gap {
        used -= height(top) + gap;
        top += 1;
    }
    // At the end of the list no room stays empty while cards are hidden above.
    for i in focus + 1..len {
        if used > avail + gap {
            break;
        }
        used += height(i) + gap;
    }
    while top > 0 && used + height(top - 1) <= avail {
        top -= 1;
        used += height(top) + gap;
    }
    top
}

/// The list with the add-on's own text: cards as high as their text, and the next one
/// peeking in up to `clip`.
#[allow(clippy::too_many_arguments)]
fn draw_own_cards(fb: &mut [u32], state: &AppState, images: &mut ImageStore, filtered: &[usize], x: usize, y: usize, w: usize, avail: usize, clip: usize, p: &Palette) {
    let gap = OWN_GAP;
    let focus = state.stream_idx.min(filtered.len() - 1);
    // Only the cards near the screen are laid out, each once.
    let mut seen: Vec<(usize, Option<OwnText>, usize)> = Vec::new();
    let card = |seen: &mut Vec<(usize, Option<OwnText>, usize)>, i: usize| {
        seen.iter().position(|c| c.0 == i).unwrap_or_else(|| {
            let (own, h) = state.streams.get(filtered[i]).map_or((None, 0), |s| own_card(s, w, avail, i == focus));
            seen.push((i, own, h));
            seen.len() - 1
        })
    };
    images.list_top = list_top(images.list_top, focus, filtered.len(), avail, gap, &mut |i| {
        let at = card(&mut seen, i);
        seen[at].2
    });
    // Whatever runs past the bottom is painted over with what was there before.
    let below = zp(clip).min(HEIGHT) * WIDTH..WIDTH * HEIGHT;
    let saved: Vec<u32> = if gpu_ui::on() {
        gpu_ui::only(0, 0, WIDTH, zp(clip));
        Vec::new()
    } else {
        fb[below.clone()].to_vec()
    };
    let mut sy = y;
    for i in images.list_top..filtered.len() {
        if sy >= clip {
            break;
        }
        let at = card(&mut seen, i);
        let (_, own, h) = &seen[at];
        if let Some(stream) = state.streams.get(filtered[i]) {
            draw_stream_card(fb, images, state, x, sy, w, *h, stream, own.as_ref(), focus == i, p);
        }
        sy += h + gap;
    }
    if gpu_ui::on() {
        gpu_ui::all();
    } else {
        fb[below].copy_from_slice(&saved);
    }
}

fn draw_stream_card(
    fb: &mut [u32],
    images: &mut ImageStore,
    state: &AppState,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    stream: &StreamEntry,
    own: Option<&OwnText>,
    focused: bool,
    p: &Palette,
) {
    let r = dp(12.0);
    fill_rounded(fb, x, y, w, h, r, p.background_elevated);
    if focused {
        stroke_rounded(fb, x.saturating_sub(dp(2.0)), y.saturating_sub(dp(2.0)), w + dp(4.0), h + dp(4.0), r + dp(2.0), dp(2.0), p.focus_ring);
    }
    let pad = dp(16.0);
    let pad_y = if own.is_some() { OWN_PAD } else { pad };
    let bx = x + pad;
    let by = y + pad_y;
    // Right addon column (logo 32dp + labelSmall addon name).
    let src = if stream.name.is_empty() { "Add-On" } else { stream.name.as_str() };
    let logo_url = state
        .addons
        .iter()
        .find(|a| {
            a.name.eq_ignore_ascii_case(src)
                || src.to_ascii_lowercase().contains(&a.name.to_ascii_lowercase())
        })
        .map(|a| a.logo.clone())
        .unwrap_or_default();
    let logo_sz = dp(32.0);
    let lx = x + w - pad - logo_sz;
    let drew_logo = !logo_url.is_empty() && logo_art(fb, images, &logo_url, lx, by, logo_sz, logo_sz, true, true);
    if !drew_logo {
        let (c0, c1) = fallback_palette(src);
        fill_round_gradient(fb, lx, by, logo_sz, logo_sz, dp(4.0), c0, c1, true);
        let initial = src.chars().next().unwrap_or('A').to_uppercase().next().unwrap_or('A');
        let mut tmp = [0u8; 4];
        let s = initial.encode_utf8(&mut tmp);
        let tw = text_width_px(s, FS_TITLE_S, WEIGHT_BOLD);
        text(fb, lx + (logo_sz.saturating_sub(tw)) / 2, by + (logo_sz.saturating_sub(LH_TITLE_S)) / 2, s, FS_TITLE_S, p.text_primary, WEIGHT_BOLD);
    }
    let src_fit = truncate_fit(src, FS_LABEL_S, WEIGHT_MEDIUM, dp(100.0));
    let sw = text_width_px(&src_fit, FS_LABEL_S, WEIGHT_MEDIUM);
    text(fb, x + w - pad - sw, by + logo_sz + dp(4.0), &src_fit, FS_LABEL_S, p.text_tertiary, WEIGHT_MEDIUM);

    // Left column: stream name (titleMedium), description (bodySmall), bottom badges (20dp chips).
    let content_w = w.saturating_sub(pad * 2 + dp(120.0));
    if let Some(own) = own {
        let mut ty = by;
        for (l, is_name) in &own.lines {
            let (px, lh, color, weight) = if *is_name {
                (FS_TITLE_S, OWN_NAME_LH, p.text_primary, WEIGHT_MEDIUM)
            } else {
                (FS_BODY_S, OWN_LH, p.text_secondary, WEIGHT_REGULAR)
            };
            draw_bits(fb, images, bx, ty, l, px, lh, color, weight);
            ty += lh;
        }
    } else {
        let name = truncate_fit(&crate::streams::one_line(&stream.title), FS_TITLE_M, WEIGHT_MEDIUM, content_w);
        text(fb, bx, by, &name, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
        let cy = by + LH_TITLE_M + dp(4.0);
        let desc = if stream.name.is_empty() {
            String::from("Selected source")
        } else {
            format!("{}  \u{2022}  {}", stream.name, if stream.size_label.is_empty() { "Unknown size" } else { stream.size_label.as_str() })
        };
        let desc_fit = truncate_fit(&desc, FS_BODY_S, WEIGHT_REGULAR, content_w);
        text(fb, bx, cy, &desc_fit, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
    }

    // Badge chips: height 20dp, radius 6dp, labelSmall, #0A0C0C bg.
    let mut badges = stream_badge_list(stream);
    if own.is_some() {
        // The rest is in the text already.
        badges.retain(|b| *b == stream.size_label || b == "TORBOX");
    }
    if stream.is_disc() {
        badges.insert(0, "FULL DISC, MAY NOT PLAY".into());
    }
    let last = state.is_last_used(stream);
    let alike = !last && !state.stream_pinned.is_empty() && state.stream_pinned == stream.url;
    if last {
        badges.insert(0, "LAST USED".into());
    } else if alike {
        badges.insert(0, "LIKE LAST TIME".into());
    }
    let mut chx = bx;
    let chip_h = dp(20.0);
    let chip_y = y + h - pad_y - chip_h;
    for (i, b) in badges.iter().take(8).enumerate() {
        let tw = text_width_px(b, FS_LABEL_S, WEIGHT_MEDIUM);
        let cw = tw + dp(12.0);
        if chx + cw > x + w - pad - dp(110.0) {
            break;
        }
        let (bg, ink) = if (last || alike) && i == 0 { (p.secondary, p.on_secondary) } else { (0xFF0A_0C0C, C_WHITE) };
        fill_rounded(fb, chx, chip_y, cw, chip_h, dp(6.0), bg);
        stroke_rounded(fb, chx, chip_y, cw, chip_h, dp(6.0), 2, bg);
        text(fb, chx + dp(6.0), chip_y + (chip_h.saturating_sub(LH_LABEL_S)) / 2, b, FS_LABEL_S, ink, WEIGHT_MEDIUM);
        chx += cw + dp(4.0);
    }
}

/// SourceStatusFilterChip.kt. Loading names shimmer, failed ones turn red.
fn draw_source_chips(fb: &mut [u32], state: &AppState, x: usize, y: usize, w: usize, p: &Palette) {
    use crate::app::ChipStatus;
    let (h, gap) = (dp(32.0), dp(16.0));
    let mut chips: Vec<(String, ChipStatus, usize)> = Vec::new();
    let names = state.unique_stream_sources();
    for (i, name) in core::iter::once("All").chain(names.iter().map(|n| n.as_str())).enumerate() {
        let status = match i {
            0 => ChipStatus::Ready,
            _ => state.source_chips.get(i - 1).map_or(ChipStatus::Ready, |c| c.status),
        };
        let fit = truncate_fit(name, FS_LABEL_L, WEIGHT_MEDIUM, dp(140.0));
        let cw = text_width_px(&fit, FS_LABEL_L, WEIGHT_MEDIUM) + dp(32.0);
        chips.push((fit, status, cw));
    }
    let sel = state.stream_filter_idx.min(chips.len() - 1);
    // Room for a glimpse of the next chip, so it is clear the row goes on.
    let peek = if sel + 1 < chips.len() { dp(40.0) } else { 0 };
    let span = |a: usize| chips[a..=sel].iter().map(|c| c.2 + gap).sum::<usize>() - gap;
    let mut first = 0;
    while first < sel && span(first) + peek > w {
        first += 1;
    }
    // Whatever runs past the edge is painted over with what was there before.
    let edge = x + w;
    let (edge_px, rows) = (zp(edge).min(WIDTH), zp(y)..zp(y + h + 2));
    let saved: Vec<Vec<u32>> = if gpu_ui::on() {
        gpu_ui::only(0, 0, edge_px, HEIGHT);
        Vec::new()
    } else {
        rows.clone().map(|r| fb[r * WIDTH + edge_px..(r + 1) * WIDTH].to_vec()).collect()
    };
    let mut cx = x;
    for (i, (name, status, cw)) in chips.iter().enumerate().skip(first) {
        if cx >= edge {
            break;
        }
        let on = i == sel;
        let failed = *status == ChipStatus::Failed;
        let r = dp(16.0);
        if failed {
            fill_rounded_alpha(fb, cx, y, *cw, h, r, p.error, 18);
            stroke_rounded(fb, cx, y, *cw, h, r, if on { dp(2.0) } else { 2 }, p.error);
        } else {
            fill_rounded(fb, cx, y, *cw, h, r, if on { p.secondary } else { p.background_card });
            stroke_rounded(fb, cx, y, *cw, h, r, if on { dp(2.0) } else { 2 }, if on { p.focus_ring } else { p.divider });
        }
        let ink = if failed { p.error } else if on { p.on_secondary } else { p.text_secondary };
        let ink = if *status == ChipStatus::Loading {
            // Breathes once a second, each chip a little later than the one before.
            let t = (state.anim.wrapping_add(4000 - (i as u32 * 120) % 1000) % 1000) as i32;
            let up = (t - 500).unsigned_abs().min(500);
            blend_argb(if on { p.secondary } else { p.background_card }, ink, 70 + (up * 185 / 500) as u8)
        } else {
            ink
        };
        text(fb, cx + dp(16.0), y + (h - LH_LABEL_L) / 2, name, FS_LABEL_L, ink, WEIGHT_MEDIUM);
        cx += cw + gap;
    }
    for (r, old) in rows.zip(saved.iter()) {
        fb[r * WIDTH + edge_px..(r + 1) * WIDTH].copy_from_slice(old);
    }
    if gpu_ui::on() {
        gpu_ui::all();
    }
}

/// StreamsSkeletonList from Skeletons.kt: empty cards with a light moving over them.
fn draw_stream_skeletons(fb: &mut [u32], x: usize, top: usize, w: usize, bottom: usize, ms: u32, p: &Palette) {
    let h = dp(98.0);
    let mut y = top;
    while y + h <= bottom {
        fill_rounded(fb, x, y, w, h, dp(12.0), p.background_elevated);
        let pad = dp(16.0);
        let (bx, by) = (x + pad, y + pad);
        let right = x + w - pad;
        let bars = [
            (bx, by, dp(180.0), dp(16.0), dp(8.0)),
            (bx, by + dp(24.0), dp(140.0), dp(12.0), dp(6.0)),
            (bx, by + dp(44.0), dp(64.0), dp(16.0), dp(8.0)),
            (bx + dp(72.0), by + dp(44.0), dp(52.0), dp(16.0), dp(8.0)),
            (right - dp(32.0), by, dp(32.0), dp(32.0), dp(4.0)),
            (right - dp(64.0), by + dp(38.0), dp(64.0), dp(10.0), dp(5.0)),
        ];
        for (rx, ry, rw, rh, r) in bars {
            fill_rounded_alpha(fb, rx, ry, rw, rh, r, C_WHITE, 16);
        }
        // The light: a soft band that crosses the card every 1.2 s, on the bars only.
        let band = dp(160.0) as i32;
        let head = (ms % 1200) as i32 * (w as i32 + 2 * band) / 1200 - band;
        for (rx, ry, rw, rh, _) in bars {
            if gpu_ui::on() {
                // Up to the head and down again, as far as it is on this bar.
                let mid = x as i32 + head;
                for (from, to) in [(mid - band, mid), (mid, mid + band)] {
                    let (l, r) = (from.max(rx as i32), to.min((rx + rw) as i32));
                    if l < r {
                        let a = |c: i32| (band - (c - mid).abs()) as f32 * 26.0 / band as f32;
                        gpu_ui::fade([l as f32, (ry + 2) as f32, (r - l) as f32, (rh - 4) as f32], C_WHITE, a(l), a(r), true);
                    }
                }
                continue;
            }
            for col in rx..rx + rw {
                let d = ((col - x) as i32 - head).abs();
                if d < band {
                    let a = ((band - d) * 26 / band) as u32;
                    ov_rect(fb, col, ry + 2, 1, rh - 4, (a << 24) | 0x00FF_FFFF);
                }
            }
        }
        y += h + dp(12.0);
    }
}

fn draw_streams(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    let meta = match state.current_detail_meta() {
        Some(m) => m,
        None => {
            text_center(fb, lw() / 2, lh() / 2, "No title selected", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
            return;
        }
    };
    // StreamBackdrop: full-screen backdrop at alpha ~0.5 + StreamGradientLayer.
    let bg_url = if !meta.background.is_empty() { meta.background.as_str() } else { meta.poster.as_str() };
    if !bg_url.is_empty() {
        images.ensure(bg_url);
    }
    let key = format!("{}|{}|{:x}", bg_url, images.is_cached(bg_url), p.background);
    if !gpu_ui::on() && images.scene_key == key && images.scene.len() == WIDTH * HEIGHT {
        fb[..WIDTH * HEIGHT].copy_from_slice(&images.scene);
    } else {
        background_fill(fb, state, p);
        if !bg_url.is_empty() {
            images.ensure(bg_url);
            if let Some(tex) = images.get(bg_url) {
                blit_cover_align(fb, tex, 0, 0, lw(), lh(), true);
            }
        }
        fill_rect_alpha(fb, 0, 0, lw(), lh(), p.background, 128);
        blend_stops_h(
            fb,
            0,
            0,
            lw(),
            lh(),
            p.background & 0x00FF_FFFF,
            &[(0.0, 255), (0.15, 216), (0.30, 102), (0.50, 38), (0.70, 102), (0.85, 216), (1.0, 255)],
        );
        if !gpu_ui::on() {
            images.scene = fb[..WIDTH * HEIGHT].to_vec();
            images.scene_key = key;
        }
    }

    // LeftContentSection: weight 0.4 = 768px, padding start 48dp, end 24dp; Column fillMaxWidth(0.8f).
    let left_w = round_usize(lw() as f32 * 0.4); // 768
    let lx0 = dp(48.0);
    let inner_w = left_w.saturating_sub(dp(48.0) + dp(24.0));
    let col_w = round_usize(inner_w as f32 * 0.8);
    let col_x = lx0;
    let cx_center = col_x + col_w / 2;

    // Compute column height to vertically center in full height.
    let logo_h = dp(120.0); // 240
    let is_series = meta.media_type == MediaType::Series;
    let mut texts: Vec<(String, f32, usize, u32, i32)> = Vec::new();
    if is_series {
        if let Some(ep) = state.current_episode() {
            let ep_label = format!("S{:02} E{:02}", ep.season, ep.episode);
            texts.push((ep_label, FS_TITLE_L, LH_TITLE_L, p.text_secondary, WEIGHT_MEDIUM));
            if !ep.title.is_empty() {
                texts.push((ep.title.clone(), FS_BODY_L, LH_BODY_L, p.text_primary, WEIGHT_REGULAR));
            }
        }
    }
    let info = {
        let mut s = String::new();
        if let Some(g) = meta.genres.first() {
            s.push_str(g);
        }
        if meta.year > 0 {
            if !s.is_empty() { s.push_str("  \u{2022}  "); }
            s.push_str(&format!("{}", meta.year));
        }
        s
    };
    if !is_series && !info.is_empty() {
        texts.push((info, FS_BODY_L, LH_BODY_L, p.text_secondary, WEIGHT_REGULAR));
    }
    let mut col_h = logo_h;
    if !texts.is_empty() {
        col_h += dp(8.0);
        for (_, _, lh, _, _) in &texts {
            col_h += lh + dp(4.0);
        }
    }
    let mut ly = lh().saturating_sub(col_h) / 2;
    let logo_failed = meta.logo.is_empty() || {
        images.ensure(&meta.logo);
        images.get(&meta.logo).is_none()
    };
    if !logo_failed {
        let _ = logo_art(fb, images, &meta.logo, col_x, ly, col_w, logo_h, true, true);
    } else {
        let lines = wrap_lines(&meta.name, FS_DISPLAY_S, WEIGHT_BOLD, col_w, 3);
        let total = lines.len() * line_box_px(FS_DISPLAY_S);
        let ty = ly + (logo_h.saturating_sub(total)) / 2;
        for (i, line) in lines.iter().enumerate() {
            let tw = text_width_px(line, FS_DISPLAY_S, WEIGHT_BOLD);
            text(fb, cx_center.saturating_sub(tw / 2), ty + i * line_box_px(FS_DISPLAY_S), line, FS_DISPLAY_S, p.text_primary, WEIGHT_BOLD);
        }
    }
    ly += logo_h + dp(8.0);
    for (s, px, lh, col, weight) in &texts {
        let fit = truncate_fit(s, *px, *weight, col_w);
        let tw = text_width_px(&fit, *px, *weight);
        text(fb, cx_center.saturating_sub(tw / 2), ly, &fit, *px, *col, *weight);
        ly += lh + dp(4.0);
    }

    // The card has room for the start of the file name only; here is all of it.
    if let Some(s) = state.filtered_stream_indices().get(state.stream_idx).and_then(|&i| state.streams.get(i)) {
        let lines = wrap_name(&crate::streams::one_line(&s.title), FS_BODY_S, inner_w, 4);
        let mut ny = lh().saturating_sub(dp(48.0) + lines.len() * LH_BODY_S);
        text_center(fb, cx_center, ny.saturating_sub(LH_BODY_S + dp(2.0)), "Selected source", FS_BODY_S, p.text_tertiary, WEIGHT_MEDIUM);
        for l in &lines {
            text_center(fb, cx_center, ny, l, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
            ny += LH_BODY_S;
        }
    }

    // RightStreamSection: weight 0.6 = 1152px at x=768; padding 48dp all sides.
    let rx = left_w;
    let rw = lw() - rx;
    let pad = dp(48.0);
    let card_x = rx + pad;
    let card_y = pad;
    let card_w = rw.saturating_sub(pad * 2);
    let card_h = lh().saturating_sub(pad * 2);
    fill_rounded_alpha(fb, card_x, card_y, card_w, card_h, dp(16.0), p.background_card, 158);
    let inner_pad = dp(16.0);
    let ix = card_x + inner_pad;
    let iw = card_w.saturating_sub(inner_pad * 2);
    let mut y = card_y + inner_pad;

    // AddonFilterChips: a LazyRow that scrolls so the chosen chip is always in view.
    draw_source_chips(fb, state, ix, y, iw, p);
    y += dp(56.0);

    let filtered = state.filtered_stream_indices();
    if filtered.is_empty() {
        if state.tab_loading() || state.loading {
            draw_stream_skeletons(fb, ix, y, iw, card_y + card_h - inner_pad, state.anim, p);
        } else {
            text_center(fb, ix + iw / 2, y + dp(120.0), "No streams found", FS_TITLE_M, p.text_secondary, WEIGHT_MEDIUM);
        }
        return;
    }

    // How it is now stands with the list; the button below only says what it does.
    let order = state.sort_order.label();
    let ow = text_width_px(order, FS_BODY_M, WEIGHT_MEDIUM);
    let (ox, oy) = (card_x + card_w - inner_pad - ow, card_y - LH_BODY_M - dp(6.0));
    let by = "Sorted by: ";
    text(fb, ox - text_width_px(by, FS_BODY_M, WEIGHT_REGULAR) - 6, oy, by, FS_BODY_M, p.text_tertiary, WEIGHT_REGULAR);
    text(fb, ox, oy, order, FS_BODY_M, p.text_primary, WEIGHT_MEDIUM);

    let avail = card_y + card_h - inner_pad - y;
    let focus_idx = state.stream_idx.min(filtered.len().saturating_sub(1));
    if state.source_text {
        draw_own_cards(fb, state, images, &filtered, ix, y, iw, avail, card_y + card_h, p);
        draw_sort_menu(fb, state, card_x + card_w - inner_pad, card_y, p);
        return;
    }
    let stream_card_h = STREAM_CARD_H;
    let stream_gap = dp(12.0); // 24
    let visible = ((avail + stream_gap) / (stream_card_h + stream_gap)).max(1);
    let first = if focus_idx >= visible {
        focus_idx + 1 - visible
    } else {
        0
    };
    for slot in 0..visible {
        let fi = first + slot;
        let real_idx = match filtered.get(fi) {
            Some(&v) => v,
            None => continue,
        };
        let stream = match state.streams.get(real_idx) {
            Some(s) => s,
            None => continue,
        };
        let sy = y + slot * (stream_card_h + stream_gap);
        if sy + stream_card_h > card_y + card_h - inner_pad + 4 {
            break;
        }
        draw_stream_card(fb, images, state, ix, sy, iw, stream_card_h, stream, None, focus_idx == fi, p);
    }
    draw_sort_menu(fb, state, card_x + card_w - inner_pad, card_y, p);
}

/// The orders to choose from, under "Sorted by", like the dropdowns of Discover.
fn draw_sort_menu(fb: &mut [u32], state: &AppState, right: usize, y: usize, p: &Palette) {
    let Some(at) = state.sort_menu else { return };
    let all = crate::streams::SortOrder::ALL;
    let item_h = LH_BODY_L + dp(12.0);
    let w = all.iter().map(|o| text_width_px(o.label(), FS_BODY_L, WEIGHT_REGULAR)).max().unwrap_or(0) + dp(72.0);
    let (x, h) = (right.saturating_sub(w), all.len() * item_h + dp(12.0));
    fill_rounded(fb, x, y, w, h, dp(14.0), p.background_card);
    stroke_rounded(fb, x, y, w, h, dp(14.0), 2, alpha(p.divider, 0xCC));
    for (i, order) in all.iter().enumerate() {
        let (ox, oy, ow) = (x + dp(6.0), y + dp(6.0) + i * item_h, w - dp(12.0));
        if i == at {
            fill_rounded(fb, ox, oy, ow, item_h, dp(10.0), p.focus_background);
            stroke_rounded(fb, ox, oy, ow, item_h, dp(10.0), dp(2.0), p.focus_ring);
        }
        let now = *order == state.sort_order;
        text(fb, ox + dp(14.0), oy + (item_h - LH_BODY_L) / 2, order.label(), FS_BODY_L, if now { p.text_primary } else { p.text_secondary }, WEIGHT_REGULAR);
        if now {
            // A tick at the one in use.
            let (tx, ty) = ((ox + ow - dp(24.0)) as i32, (oy + item_h / 2) as i32);
            line_thick(fb, tx - 9, ty, tx - 2, ty + 7, 3, p.text_primary);
            line_thick(fb, tx - 2, ty + 7, tx + 11, ty - 8, 3, p.text_primary);
        }
    }
}

// ---------------------------------------------------------------------------
// Detail — MetaDetailsScreen / HeroContentSection / EpisodesSection
// ---------------------------------------------------------------------------

fn draw_detail_hero(fb: &mut [u32], state: &AppState, images: &mut ImageStore, meta: &MetaItem, p: &Palette) {
    // Backdrop: fullscreen 1920x1080 TopEnd crop with horizontal + bottom gradient like Nuvio detail.
    let bg_url = if !meta.background.is_empty() { meta.background.as_str() } else { meta.poster.as_str() };
    let now = state.anim;
    let mut fx = core::mem::take(&mut images.hero);
    if fx.gpu != gpu_ui::on() {
        fx = Default::default();
        fx.gpu = gpu_ui::on();
    }
    // Another title starts in place; only later changes move.
    let jump = now == 0 || fx.idx != Some(state.detail_meta_idx);
    fx.idx = Some(state.detail_meta_idx);
    images.ensure(bg_url);
    let ready = images.get(bg_url).is_some();
    let key = format!("{} {} {:x} {}", ready, state.detail_meta_idx, p.background, bg_url);
    // While the next picture loads, the old one stays.
    // A recording is made again each time: the GPU may have dropped the picture meanwhile.
    let same = fx.gpu && !jump && fx.key == key;
    if jump || same || (fx.key != key && (ready || images.has_failed(bg_url) || bg_url.is_empty())) {
        let mark = if fx.gpu { gpu_ui::mark() } else { 0 };
        hero_media_image(fb, images, bg_url, &meta.id, 0, 0, lw(), lh());
        let bg_rgb = p.background & 0x00FF_FFFF;
        blend_stops_h(fb, 0, 0, lw(), lh(), bg_rgb, &[(0.0, 235), (0.28, 200), (0.52, 90), (0.80, 12), (1.0, 0)]);
        blend_stops_v(fb, 0, lh() / 3, lw(), lh() - lh() / 3, bg_rgb, &[(0.0, 0), (0.45, 130), (0.78, 225), (1.0, 255)]);
        fill_rect(fb, 0, lh() - 2, lw(), 2, p.background);
        if same {
            fx.scene_quads = gpu_ui::take(mark);
        } else if fx.gpu {
            fx.set_scene_quads(&key, gpu_ui::take(mark), now, jump);
        } else {
            fx.set_scene(&key, &fb[..WIDTH * HEIGHT], now, jump);
        }
    }
    if fx.gpu {
        fx.backdrop_quads(now);
    } else {
        fx.backdrop(now);
        fb[..WIDTH * HEIGHT].copy_from_slice(&fx.base);
    }

    // HeroContentSection: full height 540dp, Column bottom aligned padding start/end 48dp bottom 16dp.
    let x0 = dp(48.0);
    let content_w = lw() - dp(96.0);
    let bottom_y = lh() - 54; // keep clear of the controller helper bar
    let is_series = meta.media_type == MediaType::Series;

    // MetaInfoRow heights.
    let has_imdb = !meta.imdb_rating.is_empty();
    let primary_h = if has_imdb { dp(30.0).max(LH_LABEL_L) } else { LH_LABEL_L };
    let age = if !meta.rating.is_empty() && !meta.rating.chars().all(|c| c.is_ascii_digit()) {
        meta.rating.as_str()
    } else {
        ""
    };
    let status_badge = if meta.status.is_empty() { String::new() } else { meta.status.to_uppercase() };
    let secondary_items: Vec<String> = {
        let mut v = Vec::new();
        let rt = meta.runtime_display();
        if !rt.is_empty() && !is_series {
            v.push(rt);
        }
        if !meta.country.is_empty() {
            v.push(meta.country.clone());
        }
        if !meta.language.is_empty() {
            v.push(meta.language.to_uppercase());
        }
        v
    };
    let has_secondary = !age.is_empty() || !status_badge.is_empty() || !secondary_items.is_empty();
    let secondary_h = if has_secondary { hero_badge_h() } else { 0 };
    let meta_h = primary_h + if has_secondary { dp(8.0) + secondary_h } else { 0 };

    // Synopsis: fillMaxWidth 0.6f, padding bottom 12dp, max 4 lines.
    let syn_w = round_usize(content_w as f32 * 0.6f32);
    let syn_px = FS_BODY_M;
    let syn_lh = LH_BODY_M;
    let syn_lines = if meta.description.is_empty() {
        Vec::new()
    } else {
        wrap_lines(&meta.description, syn_px, WEIGHT_REGULAR, syn_w, 4)
    };
    let syn_h = if syn_lines.is_empty() { 0 } else { syn_lines.len() * syn_lh + dp(12.0) };

    // Credit line (director/creator): labelLarge, secondary, width 60%, + spacing 12dp.
    let credit = if !meta.director.is_empty() {
        let role = if is_series { "Creator" } else { "Director" };
        format!("{}  {}", role, meta.director)
    } else {
        String::new()
    };
    let credit_h = if credit.is_empty() { 0 } else { LH_LABEL_L + dp(12.0) };

    // Buttons row: Play pill + 2 ActionIconButtons (48dp circles), gap 12dp.
    let btn_h = dp(48.0);
    // HeroSection: Row(buttons) then Spacer(16dp) then credit/description/meta.
    let after_buttons_gap = dp(16.0);

    // Logo: 100dp height, width 40% of content, padding bottom 16dp; fallback displayMedium.
    let logo_h = dp(100.0);
    let logo_w = round_usize(content_w as f32 * 0.4f32);
    let logo_avail = !meta.logo.is_empty() && {
        images.ensure(&meta.logo);
        images.get(&meta.logo).is_some()
    };
    let title_lines = if logo_avail { Vec::new() } else { wrap_lines(&meta.name, FS_DISPLAY_M, WEIGHT_BOLD, content_w, 2) };
    let head_h = if logo_avail { logo_h + dp(16.0) } else { title_lines.len() * dp(46.0) + dp(8.0) };

    let total = head_h + btn_h + after_buttons_gap + credit_h + syn_h + meta_h;
    let top = bottom_y.saturating_sub(total).max(dp(8.0));

    let rise = dp(14.0);
    let mut moving = false;
    let mut at = top + head_h + btn_h + after_buttons_gap;

    let (cy, shown) = fx.credit.go(&credit, at, now, 60, rise, jump, &mut moving);
    at += credit_h;
    if !credit.is_empty() {
        let y = cy;
        let fit = truncate_fit(&credit, FS_LABEL_L, WEIGHT_MEDIUM, syn_w);
        text(fb, x0, y, &fit, FS_LABEL_L, p.text_secondary, WEIGHT_MEDIUM);
        fx.credit.show(fb, &fx.base, WIDTH, zp(x0), zp(y), zp(syn_w + dp(8.0)), zp(LH_LABEL_L + dp(4.0)), shown);
    }
    let (sy, shown) = fx.story.go(&meta.description, at, now, 120, rise, jump, &mut moving);
    at += syn_h;
    if !syn_lines.is_empty() {
        let y = sy;
        let _ = draw_wrapped_lines(fb, x0, y, &syn_lines, syn_px, syn_lh, p.text_primary, WEIGHT_REGULAR);
        fx.story.show(fb, &fx.base, WIDTH, zp(x0), zp(y), zp(syn_w + dp(8.0)), zp(syn_lines.len() * syn_lh + dp(4.0)), shown);
    }

    // MetaInfoRow.
    let mut mx = x0;
    let genres_text: String = {
        let mut s = String::new();
        for (i, g) in meta.genres.iter().take(6).enumerate() {
            if i > 0 { s.push_str("  \u{2022}  "); }
            s.push_str(g);
        }
        s
    };
    let told = if genres_text.is_empty() && meta.year == 0 && !has_imdb { String::new() } else { format!("{}|{}|{}", genres_text, meta.year, meta.imdb_rating) };
    let (iy, shown) = fx.info.go(&told, at, now, 180, rise, jump, &mut moving);
    at += primary_h + dp(8.0);
    let mut y = iy;
    if !genres_text.is_empty() {
        let fit = truncate_fit(&genres_text, FS_LABEL_L, WEIGHT_MEDIUM, syn_w);
        text(fb, mx, y, &fit, FS_LABEL_L, p.text_secondary, WEIGHT_MEDIUM);
        mx += text_width_px(&fit, FS_LABEL_L, WEIGHT_MEDIUM) + dp(12.0);
        if meta.year > 0 || has_imdb {
            meta_divider(fb, mx, y + LH_LABEL_L / 2, p.text_tertiary);
            mx += 2 + dp(12.0);
        }
    }
    if meta.year > 0 {
        let s = format!("{}", meta.year);
        text(fb, mx, y, &s, FS_LABEL_L, p.text_secondary, WEIGHT_MEDIUM);
        mx += text_width_px(&s, FS_LABEL_L, WEIGHT_MEDIUM) + dp(12.0);
        if has_imdb {
            meta_divider(fb, mx, y + LH_LABEL_L / 2, p.text_tertiary);
            mx += 2 + dp(12.0);
        }
    }
    if has_imdb {
        let _ = imdb_label(fb, mx, y + (LH_LABEL_L - LH_LABEL_M) / 2, &meta.imdb_rating, p.text_secondary, dp(30.0));
    }
    if !told.is_empty() {
        fx.info.show(fb, &fx.base, WIDTH, zp(x0), zp(y), zp(content_w), zp(primary_h), shown);
    }
    let told = if has_secondary { format!("{}|{}|{}", age, status_badge, secondary_items.join("|")) } else { String::new() };
    let (by, shown) = fx.badges.go(&told, at, now, 240, rise, jump, &mut moving);
    if has_secondary {
        y = by;
        let mut sx = x0;
        let border = alpha(p.text_secondary, 0x8C);
        if !age.is_empty() && !status_badge.is_empty() {
            sx += hero_combined_badge(fb, sx, y, age, &status_badge, p) + dp(12.0);
        } else if !age.is_empty() {
            sx += hero_badge(fb, sx, y, age, p.text_secondary, border, p) + dp(12.0);
        } else if !status_badge.is_empty() {
            sx += hero_badge(fb, sx, y, &status_badge, p.text_primary, border, p) + dp(12.0);
        }
        for (i, item) in secondary_items.iter().enumerate() {
            if sx > x0 || i > 0 {
                if sx > x0 {
                    meta_divider(fb, sx, y + secondary_h / 2, p.text_tertiary);
                    sx += 2 + dp(12.0);
                }
            }
            text(fb, sx, y + dp(4.0), item, FS_LABEL_M, p.text_primary, WEIGHT_REGULAR);
            sx += text_width_px(item, FS_LABEL_M, WEIGHT_REGULAR) + dp(12.0);
        }
        fx.badges.show(fb, &fx.base, WIDTH, zp(x0), zp(y), zp(content_w), zp(secondary_h + dp(2.0)), shown);
    }

    // The buttons lead; the name or logo keeps its distance to them.
    let mut y = fx.head.go(top + head_h, now, jump, &mut moving).saturating_sub(head_h);
    let (_, shown) = fx.logo.go(if logo_avail { "logo" } else { "name" }, 0, now, 0, 0, jump, &mut moving);
    let head_y = y;

    if logo_avail {
        let _ = logo_art(fb, images, &meta.logo, x0, y, logo_w, logo_h, false, true);
        y += logo_h + dp(16.0);
    } else {
        for line in title_lines.iter() {
            text(fb, x0, y, line, FS_DISPLAY_M, p.text_primary, WEIGHT_BOLD);
            y += dp(46.0);
        }
        y += dp(8.0);
    }
    fx.logo.show(fb, &fx.base, WIDTH, zp(x0), zp(head_y), zp(content_w), zp(head_h), shown);

    // Buttons row.
    let action = if is_series {
        match state.current_episode() {
            Some(ep) => format!("{}  S{:02} E{:02}", if state.resume_ms() > 0 { "Resume" } else { "Play" }, ep.season, ep.episode),
            None => String::from("Play"),
        }
    } else {
        String::from(if state.resume_ms() > 0 { "Resume" } else { "Play" })
    };
    let play_focused = state.detail_section == DetailSection::Hero && state.detail_action_idx == 0;
    let lbl_w = text_width_px(&action, FS_LABEL_L, WEIGHT_SEMIBOLD);
    let play_w = dp(24.0) * 2 + dp(18.0) + dp(8.0) + lbl_w;
    let py = y;
    let play_w = fx.play_w.go(play_w, now, jump, &mut moving);
    let radius = dp(20.0);
    fill_rounded(fb, x0, py, play_w, btn_h, radius, C_WHITE);
    if play_focused {
        stroke_rounded(fb, x0, py, play_w, btn_h, radius, dp(2.0), p.focus_ring);
    }
    // Play triangle icon 18dp in Black.
    let tri_x = x0 + dp(24.0) + dp(9.0);
    let tri_cy = py + btn_h / 2;
    let s9 = dp(9.0) as i32;
    fill_triangle(fb, tri_x as i32 - s9, tri_cy as i32 - s9, tri_x as i32 - s9, tri_cy as i32 + s9, tri_x as i32 + s9, tri_cy as i32, 0xFF00_0000);
    text(fb, x0 + dp(24.0) + dp(18.0) + dp(8.0), py + (btn_h.saturating_sub(LH_LABEL_L)) / 2, &action, FS_LABEL_L, 0xFF00_0000, WEIGHT_SEMIBOLD);

    // ActionIconButton: library (+/check), 48dp circle.
    let mut bx = x0 + play_w + dp(12.0);
    let lib_focused = state.detail_section == DetailSection::Hero && state.detail_action_idx == 1;
    let lib_bg = if lib_focused { p.secondary } else { p.background_card };
    let lib_fg = if lib_focused { p.on_secondary } else { p.text_primary };
    fill_circle(fb, bx + btn_h / 2, py + btn_h / 2, btn_h / 2, lib_bg);
    if lib_focused {
        stroke_circle(fb, bx + btn_h / 2, py + btn_h / 2, btn_h / 2 + dp(2.0), dp(2.0), p.focus_ring);
    }
    if state.in_library() {
        draw_icon(fb, 9, bx + btn_h / 2, py + btn_h / 2, dp(22.0), lib_fg);
    } else {
        draw_icon(fb, 8, bx + btn_h / 2, py + btn_h / 2, dp(22.0), lib_fg);
    }
    bx += btn_h + dp(12.0);
    let (tx, shown) = fx.trailer.go(&meta.trailer, bx, now, 0, 0, jump, &mut moving);
    if !meta.trailer.is_empty() {
        // Slides out from the button next to it.
        let bx = tx - dp(20.0) * (256 - shown as usize) / 256;
        let tr_focused = state.detail_section == DetailSection::Hero && state.detail_action_idx == 2;
        let tr_bg = if tr_focused { p.secondary } else { p.background_card };
        let tr_fg = if tr_focused { p.on_secondary } else { p.text_primary };
        // With its name: a second bare triangle next to Play says nothing.
        let tr_w = dp(20.0) * 2 + dp(18.0) + dp(8.0) + text_width_px("Trailer", FS_LABEL_L, WEIGHT_SEMIBOLD);
        fill_rounded(fb, bx, py, tr_w, btn_h, btn_h / 2, tr_bg);
        if tr_focused {
            let o = dp(2.0);
            stroke_rounded(fb, bx - o, py - o, tr_w + o * 2, btn_h + o * 2, btn_h / 2 + o, dp(2.0), p.focus_ring);
        }
        draw_icon(fb, 6, bx + dp(20.0) + dp(9.0), py + btn_h / 2, dp(18.0), tr_fg);
        text(fb, bx + dp(20.0) + dp(18.0) + dp(8.0), py + (btn_h.saturating_sub(LH_LABEL_L)) / 2, "Trailer", FS_LABEL_L, tr_fg, WEIGHT_SEMIBOLD);
        let o = dp(4.0);
        fx.trailer.show(fb, &fx.base, WIDTH, zp(bx - o), zp(py - o), zp(tr_w + o * 2), zp(btn_h + o * 2), shown);
    }
    fx.moving |= moving;
    images.hero = fx;
}

fn draw_detail_below_hero(fb: &mut [u32], state: &AppState, images: &mut ImageStore, meta: &MetaItem, p: &Palette, base_doc_y: i32) {
    // Sections below the full-screen hero: Season tabs, Episodes row, Cast / More Like This.
    let is_series = meta.media_type == MediaType::Series;
    let x0 = dp(48.0);
    let content_w = lw() - dp(96.0);

    let to_screen = |doc_y: usize| -> i32 { base_doc_y + doc_y as i32 };

    let mut doc_y = 0usize;
    if is_series {
        // Season tabs row.
        let tabs_y = doc_y + dp(16.0);
        let sy = to_screen(tabs_y);
        if sy > -(dp(32.0) as i32) && sy < lh() as i32 {
            let seasons = meta.seasons();
            let mut tx = x0;
            for &season in &seasons {
                let label = format!("Season {}", season);
                let selected = season == state.detail_season;
                let focused = state.detail_section == DetailSection::Seasons && selected;
                let tw = text_width_px(&label, FS_TITLE_S, WEIGHT_SEMIBOLD);
                let w = tw + dp(36.0);
                let h = dp(36.0);
                if sy >= 0 {
                    let bg = if selected { if focused { p.focus_ring } else { p.secondary } } else { p.background_card };
                    let fg = if selected { if focused { p.background } else { p.on_secondary } } else { p.text_secondary };
                    fill_rounded(fb, tx, sy as usize, w, h, dp(20.0), bg);
                    if !selected {
                        stroke_rounded(fb, tx, sy as usize, w, h, dp(20.0), 2, alpha(p.divider, 0xAA));
                    }
                    text(fb, tx + dp(18.0), sy as usize + (h.saturating_sub(LH_TITLE_S)) / 2, &label, FS_TITLE_S, fg, WEIGHT_SEMIBOLD);
                }
                tx += w + dp(10.0);
            }
        }
        doc_y = tabs_y + dp(36.0) + dp(16.0);

        // Episodes LazyRow: card 320dp x 207dp (640x414), spacing 16dp, horizontal padding 48dp.
        let ep_y = doc_y + dp(16.0);
        let ey = to_screen(ep_y);
        let card_w = dp(320.0);
        let card_h = dp(207.0);
        if ey > -(card_h as i32) && ey < lh() as i32 {
            let eps = meta.episodes_in_season(state.detail_season);
            let focus_ep = state.detail_episode_idx.min(eps.len().saturating_sub(1));
            let visible_cols = ((content_w + dp(16.0)) / (card_w + dp(16.0))).max(1);
            let first = if focus_ep >= visible_cols { focus_ep + 1 - visible_cols } else { 0 };
            let step = card_w + dp(16.0);
            let mut slot = 0usize;
            for ei in first..eps.len() {
                let cx = x0 + slot * step;
                if cx >= lw() {
                    break;
                }
                slot += 1;
                let ep_idx = eps[ei];
                let ep = match meta.episodes.get(ep_idx) {
                    Some(e) => e,
                    None => continue,
                };
                if ey + card_h as i32 <= 0 {
                    continue;
                }
                let clip_top = if ey < 0 { (-ey) as usize } else { 0 };
                let r = dp(12.0);
                let focused = state.detail_section == DetailSection::Episodes && ei == focus_ep;
                // Artwork: episode thumbnail or background, full card height crop.
                let image_url = if !ep.thumbnail.is_empty() { ep.thumbnail.as_str() } else { meta.background.as_str() };
                if !image_url.is_empty() {
                    let key = crate::image::card_key(image_url);
                    images.ensure(&key);
                    card_art(fb, images, &key, cx, ey.max(0) as usize, card_w, card_h - clip_top, r);
                }
                if focused {
                    stroke_rounded(fb, cx, ey.max(0) as usize, card_w, if ey < 0 { card_h - clip_top } else { card_h }, r, dp(2.0), p.focus_ring);
                }
                // Bottom gradient overlay with episode badge + title + description (Nuvio EpisodeCard).
                if ey >= 0 {
                    let cy0 = ey as usize;
                    let grad_start = card_h * 38 / 100;
                    let bg_rgb = p.background & 0x00FF_FFFF;
                    blend_stops_v(fb, cx, cy0 + grad_start, card_w, card_h - grad_start, bg_rgb, &[(0.0, 0), (0.55, 150), (1.0, 240)]);
                    let pad = dp(16.0);
                    let mut ty = cy0 + card_h - pad;
                    // Clock and length on the left, the date on the right.
                    let (length, date) = (ep.runtime_label(), ep.date_label());
                    if !length.is_empty() || !date.is_empty() {
                        ty -= LH_LABEL_S;
                        if !length.is_empty() {
                            let (ir, ix, iy) = (dp(6.0), cx + pad + dp(6.0), ty + LH_LABEL_S / 2);
                            stroke_circle(fb, ix, iy, ir, 2, p.text_secondary);
                            fill_rounded(fb, ix - 1, iy - dp(3.5), 2, dp(3.5) + 1, 0, p.text_secondary);
                            fill_rounded(fb, ix - 1, iy - 1, dp(3.0), 2, 0, p.text_secondary);
                            text(fb, cx + pad + dp(16.0), ty, &length, FS_LABEL_S, p.text_secondary, WEIGHT_MEDIUM);
                        }
                        text_right(fb, cx + card_w - pad, ty, &date, FS_LABEL_S, p.text_secondary, WEIGHT_MEDIUM);
                        ty -= dp(6.0);
                    }
                    let desc = if ep.overview.is_empty() { "Episode overview not available" } else { ep.overview.as_str() };
                    let dl = wrap_lines(desc, FS_BODY_S, WEIGHT_REGULAR, card_w.saturating_sub(pad * 2), 2);
                    ty -= dl.len() * LH_BODY_S;
                    let _ = draw_wrapped_lines(fb, cx + pad, ty, &dl, FS_BODY_S, LH_BODY_S, p.text_secondary, WEIGHT_REGULAR);
                    ty -= LH_TITLE_S;
                    let et = if ep.title.is_empty() { format!("Episode {}", ep.episode) } else { ep.title.clone() };
                    let fit = truncate_fit(&et, FS_TITLE_S, WEIGHT_SEMIBOLD, card_w.saturating_sub(pad * 2));
                    text(fb, cx + pad, ty, &fit, FS_TITLE_S, p.text_primary, WEIGHT_SEMIBOLD);
                    ty -= dp(30.0);
                    let badge = format!("S{:02} E{:02}", ep.season, ep.episode);
                    let bw = text_width_px(&badge, FS_LABEL_S, WEIGHT_SEMIBOLD) + dp(20.0);
                    fill_rounded_alpha(fb, cx + pad, ty, bw, dp(20.0), dp(6.0), C_BLACK, 204);
                    text(fb, cx + pad + dp(10.0), ty + (dp(20.0).saturating_sub(LH_LABEL_S)) / 2, &badge, FS_LABEL_S, p.text_primary, WEIGHT_SEMIBOLD);
                }
            }
        }
        doc_y = ep_y + card_h + dp(20.0);
    }

    // PeopleSectionTabs (Cast / More Like This).
    let tabs_doc = doc_y + dp(24.0);
    let ptabs_y = to_screen(tabs_doc);
    if ptabs_y > -(dp(40.0) as i32) && ptabs_y < lh() as i32 {
        let on_tabs = state.detail_section == DetailSection::Tabs;
        let tabs = state.detail_tabs();
        let mut tx = x0;
        if ptabs_y >= 0 {
            for &tab in &tabs {
                let label = if tab == 0 { "Cast" } else { "More Like This" };
                let active = tab == state.current_tab();
                let tw = text_width_px(label, FS_TITLE_S, WEIGHT_SEMIBOLD);
                let w = tw + dp(28.0);
                let h = dp(30.0);
                if active {
                    fill_rounded(fb, tx, ptabs_y as usize, w, h, h / 2, p.secondary);
                    text(fb, tx + dp(14.0), ptabs_y as usize + (h.saturating_sub(LH_TITLE_S)) / 2, label, FS_TITLE_S, p.on_secondary, WEIGHT_SEMIBOLD);
                    if on_tabs {
                        let o = dp(3.0);
                        stroke_rounded(fb, tx - o, (ptabs_y as usize).saturating_sub(o), w + o * 2, h + o * 2, h / 2 + o, dp(2.0), p.focus_ring);
                    }
                } else {
                    fill_rounded(fb, tx, ptabs_y as usize, w, h, h / 2, p.background_card);
                    text(fb, tx + dp(14.0), ptabs_y as usize + (h.saturating_sub(LH_TITLE_S)) / 2, label, FS_TITLE_S, p.text_secondary, WEIGHT_MEDIUM);
                }
                tx += w + dp(10.0);
            }
        }
    }
    doc_y = tabs_doc + dp(30.0) + dp(20.0);

    // Cast row (circular avatars + names).
    let cast_doc = doc_y;
    let cast_y = to_screen(cast_doc);
    if state.current_tab() == 0 && cast_y < lh() as i32 && cast_y >= 0 {
        let people = state.cast_list();
        let mut cx = x0;
        let first = panel_first(state.detail_cast_idx, people.len(), 8);
        for (i, who) in people.iter().enumerate().skip(first).take(8) {
            let person = &who.name;
            let focused = state.detail_section == DetailSection::Cast && state.detail_cast_idx == i;
            let av = dp(64.0);
            let (c0, c1) = fallback_palette(person);
            let key = crate::image::card_key(&who.photo);
            if !key.is_empty() {
                images.ensure(&key);
            }
            let photo = card_art(fb, images, &key, cx, cast_y as usize, av, av, av / 2);
            if !photo {
                fill_round_gradient(fb, cx, cast_y as usize, av, av, av / 2, c0, c1, true);
            }
            if focused {
                stroke_circle(fb, cx + av / 2, cast_y as usize + av / 2, av / 2 + dp(2.0), dp(2.0), p.focus_ring);
            }
            let initial = person.chars().next().unwrap_or('?').to_uppercase().next().unwrap_or('?');
            let mut tmp = [0u8; 4];
            let s = initial.encode_utf8(&mut tmp);
            let tw = text_width_px(s, FS_TITLE_L, WEIGHT_BOLD);
            if !photo {
                text(fb, cx + (av.saturating_sub(tw)) / 2, cast_y as usize + (av.saturating_sub(LH_TITLE_L)) / 2, s, FS_TITLE_L, C_WHITE, WEIGHT_BOLD);
            }
            let name_fit = truncate_fit(person, FS_TITLE_S, WEIGHT_MEDIUM, av + dp(28.0));
            text(fb, cx, cast_y as usize + av + dp(10.0), &name_fit, FS_TITLE_S, p.text_primary, WEIGHT_MEDIUM);
            text(fb, cx, cast_y as usize + av + dp(10.0) + LH_TITLE_S, &truncate_fit(if who.role.is_empty() { "Cast" } else { &who.role }, FS_LABEL_S, WEIGHT_REGULAR, av + dp(28.0)), FS_LABEL_S, p.text_tertiary, WEIGHT_REGULAR);
            cx += av + dp(40.0);
        }
    }
    // More Like This row (poster cards 2:3, same dimensions as Home catalog row).
    if state.current_tab() == 1 && cast_y < lh() as i32 {
        let cw = round_usize((126.0 * 0.84 * 1.08) * SCALE);
        let ch = cw * 3 / 2;
        if cast_y >= 0 {
            let sim = state.similar_indices();
            let mut cx = x0;
            let first = panel_first(state.detail_more_idx, sim.len(), 7);
            for (i, &mi) in sim.iter().enumerate().skip(first).take(7) {
                if let Some(m) = state.metas.get(mi) {
                    let focused = state.detail_section == DetailSection::MoreLike && state.detail_more_idx == i;
                    draw_poster_card(fb, images, m, cx, cast_y as usize, cw, ch, focused, p, true);
                }
                cx += cw + dp(12.0);
            }
        }
    }
}

/// Width and height of the photo, where the text starts, its width and how many lines fit.
/// Bigger menus leave less room: the photo gives way, the row below stays whole.
struct PersonSpace {
    w: usize,
    h: usize,
    x: usize,
    text_w: usize,
    lines: usize,
}

const PERSON_TOP: usize = 48;
const PERSON_CARD_W: usize = 224; // 112dp
const PERSON_ROW_H: usize = 88 + PERSON_CARD_W * 3 / 2 + 16 + LH_TITLE_M + 4 + LH_LABEL_M + 32;

fn person_space(percent: usize) -> PersonSpace {
    let (cw, ch) = canvas(percent);
    let h = ch.saturating_sub(PERSON_TOP + 16 + PERSON_ROW_H).clamp(180, 480);
    let w = h * 2 / 3;
    let x = dp(48.0) + w + dp(32.0);
    PersonSpace { w, h, x, text_w: cw - x - dp(48.0), lines: (h.saturating_sub(76 + LH_BODY_M + 20) / LH_BODY_M).clamp(1, 5) }
}

pub fn person_text_is_long(text: &str, percent: usize) -> bool {
    let s = person_space(percent);
    !text.is_empty() && wrap_lines(text, FS_BODY_M, WEIGHT_REGULAR, s.text_w, s.lines + 1).len() > s.lines
}

/// The accent colour from the left edge. So faint a change of colour shows as stripes, so the
/// steps are mixed; at the bottom it makes room for the button hints.
fn person_glow(fb: &mut [u32], state: &AppState, p: &Palette) {
    const STOPS: [(f32, u8); 5] = [(0.0, 255), (0.2, 178), (0.467, 100), (0.75, 39), (1.0, 0)];
    const MIX: [[u32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let wide = WIDTH * 6 / 10;
    let part = |v: u32, at: u32| (v >> at) & 255;
    // How much each colour goes up, in 1/65536.
    let across: Vec<u32> = (0..wide).map(|x| sample_stops(&STOPS, x as f32 / wide as f32) as u32 * 66).collect();
    let colour = |from: u32, x: usize, y: usize| {
        let down = ((HEIGHT - y) as u32 * 256 / 200).min(256);
        let a = (across[x] * down) >> 8;
        let mix = MIX[y & 3][x & 3] * 4096;
        let up = |at: u32| ((part(from, at) * (65_025 - a) + part(p.secondary, at) * a + mix) / 65_025).min(255) << at;
        0xFF00_0000 | up(16) | up(8) | up(0)
    };
    if gpu_ui::on() {
        let bg = if state.oled_true_black { C_BLACK } else { p.background };
        let mut key = 2166136261u32;
        for v in [bg, p.secondary, 0x0A08] {
            key = (key ^ v).wrapping_mul(16777619);
            key ^= key >> 15;
        }
        let at = |v: f32, n: usize| ((v * n as f32) as usize).min(n - 1);
        return gpu_ui::made(key, wide, HEIGHT, [0.0, 0.0, wide as f32, HEIGHT as f32], 0, &|u, v| colour(bg, at(u, wide), at(v, HEIGHT)));
    }
    for y in 0..HEIGHT {
        for (x, px) in fb[y * WIDTH..y * WIDTH + wide].iter_mut().enumerate() {
            *px = colour(*px, x, y);
        }
    }
}

/// CastDetailScreen.kt: photo and text, and below them what else the person is in.
fn draw_person(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    let page = match state.person() {
        Some(page) => page,
        None => return,
    };
    person_glow(fb, state, p);
    let s = person_space(zoom());
    let (x0, y0) = (dp(48.0), PERSON_TOP);
    let r = dp(12.0);
    // The big photo when it is here, the one from the cast row until then.
    let (big, small) = (crate::image::card_key(&page.facts.photo), crate::image::card_key(&page.who.photo));
    for key in [&small, &big] {
        if !key.is_empty() {
            images.ensure(key);
        }
    }
    if !card_art(fb, images, &big, x0, y0, s.w, s.h, r) && !card_art(fb, images, &small, x0, y0, s.w, s.h, r) {
        fill_rounded(fb, x0, y0, s.w, s.h, r, p.background_card);
        let first: String = page.who.name.chars().take(1).collect();
        text_center(fb, x0 + s.w / 2, y0 + s.h / 2 - 48, &first, FS_DISPLAY_L, p.text_tertiary, WEIGHT_BOLD);
    }
    stroke_rounded(fb, x0, y0, s.w, s.h, r, 2, p.divider);
    if page.focus == Focus::Bio {
        stroke_rounded(fb, x0, y0, s.w, s.h, r, dp(2.0), p.focus_ring);
    }

    text(fb, s.x, y0, &truncate_fit(&page.who.name, FS_HEADLINE_L, WEIGHT_BOLD, s.text_w), FS_HEADLINE_L, p.text_primary, WEIGHT_BOLD);
    let mut y = y0 + 76;
    let born = page.born_line();
    if !born.is_empty() {
        text(fb, s.x, y, &truncate_fit(&born, FS_BODY_M, WEIGHT_REGULAR, s.text_w), FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        y += LH_BODY_M + 20;
    }
    let lines = if page.open { (lh() - y - dp(56.0)) / LH_BODY_M } else { s.lines };
    if page.bio.is_empty() && page.wait & crate::people::BIO != 0 {
        for i in 0..s.lines.min(3) {
            fill_rounded(fb, s.x, y + i * LH_BODY_M + 6, s.text_w * (9 - i) / 10, 24, 8, p.background_card);
        }
    }
    for line in wrap_lines(&page.bio, FS_BODY_M, WEIGHT_REGULAR, s.text_w, lines) {
        text(fb, s.x, y, &line, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        y += LH_BODY_M;
    }
    if page.open {
        text(fb, s.x, y + 16, "From Wikipedia", FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
        return;
    }

    let view = state.person_titles();
    let mut y = y0 + s.h + 16;
    text(fb, x0, y + 8, "Filmography", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
    let mut x = x0 + text_width_px("Filmography", FS_TITLE_L, WEIGHT_SEMIBOLD) + dp(12.0);
    if !view.is_empty() {
        let n = format!("{}", view.len());
        let w = text_width_px(&n, FS_LABEL_M, WEIGHT_MEDIUM) + dp(16.0);
        fill_rounded(fb, x, y + 16, w, 40, 20, p.background_card);
        text(fb, x + dp(8.0), y + 20, &n, FS_LABEL_M, p.text_tertiary, WEIGHT_MEDIUM);
        x += w + dp(20.0);
    }
    if state.person_has_tabs() {
        for (i, label) in crate::people::TABS.iter().enumerate() {
            let (h, w) = (dp(30.0), text_width_px(label, FS_TITLE_S, WEIGHT_SEMIBOLD) + dp(28.0));
            let on = i == page.tab;
            let ty = y + 6;
            fill_rounded(fb, x, ty, w, h, h / 2, if on { p.secondary } else { p.background_card });
            text(fb, x + dp(14.0), ty + (h - LH_TITLE_S) / 2, label, FS_TITLE_S, if on { p.on_secondary } else { p.text_secondary }, if on { WEIGHT_SEMIBOLD } else { WEIGHT_MEDIUM });
            if on && page.focus == Focus::Tabs {
                stroke_rounded(fb, x - 6, ty - 6, w + 12, h + 12, h / 2 + 6, dp(2.0), p.focus_ring);
            }
            x += w + dp(10.0);
        }
    }
    y += 88;
    let (cw, ch, gap) = (PERSON_CARD_W, PERSON_CARD_W * 3 / 2, dp(12.0));
    let fits = (lw() - x0 * 2 + gap) / (cw + gap);
    if view.is_empty() {
        if page.wait & (crate::people::FILMS | crate::people::SERIES) != 0 {
            for c in 0..fits {
                fill_rounded(fb, x0 + c * (cw + gap), y, cw, ch, r, p.background_card);
            }
        } else {
            text(fb, x0, y + 40, "Nothing else found", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        }
        return;
    }
    let first = panel_first(page.idx, view.len(), fits);
    for (i, &mi) in view.iter().enumerate().skip(first).take(fits + 1) {
        let x = x0 + (i - first) * (cw + gap);
        if let Some(m) = state.metas.get(mi).filter(|_| x < lw()) {
            let key = person_key(images, m, page);
            draw_keyed_card(fb, images, m, &key, x, y, cw, ch, page.focus == Focus::Row && i == page.idx, p, true);
        }
    }
    prepare_person(state, images, page, &view, first, fits);
}

/// Asks for the next two screens of the row, and the first screen of the other tabs.
fn prepare_person(state: &AppState, images: &mut ImageStore, page: &crate::people::PersonPage, view: &[usize], first: usize, fits: usize) {
    // A picture that did not come asks for its backup, so that counts as a new place too.
    let at = (AHEAD_PERSON, page.idx * 4 + page.tab, view.len(), images.failures() * 16 + state.people.len());
    if images.ahead == at {
        return;
    }
    images.ahead = at;
    let mut list: Vec<usize> = view.iter().skip(first + fits + 1).take(fits * 2).copied().collect();
    if state.person_has_tabs() {
        for kind in [MediaType::Movie, MediaType::Series] {
            list.extend(page.titles().iter().copied().filter(|&i| state.metas.get(i).map_or(false, |m| m.media_type == kind)).take(fits));
        }
    }
    // The last one asked for comes first.
    for m in list.iter().rev().filter_map(|&i| state.metas.get(i)) {
        let key = person_key(images, m, page);
        images.prepare(&key);
    }
}

fn draw_detail(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    let meta = match state.current_detail_meta() {
        Some(m) => m,
        None => return,
    };
    if state.detail_scroll == 0 {
        draw_detail_hero(fb, state, images, meta, p);
    } else {
        // Scrolled below hero: draw sections positioned via base_doc_y = 1080 - scroll.
        let base_doc_y = lh() as i32 - state.detail_scroll as i32;
        draw_detail_below_hero(fb, state, images, meta, p, base_doc_y);
    }
}

// ---------------------------------------------------------------------------
// Add-ons manager — AddonManagerScreen / AddonCard
// ---------------------------------------------------------------------------

fn draw_addons(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    if state.addon_input_mode {
        draw_addon_input(fb, state, p);
        draw_sidebar(fb, state, images, p);
        return;
    }
    // AddonManagerScreen: content padding horizontal 36dp, vertical 28dp; Column spaced 20dp.
    let x0 = ROOT_INSET + dp(36.0); // 180
    let content_w = lw() - x0 - dp(36.0); // 1668
    let mut y = dp(28.0);
    text(fb, x0, y, "Add-ons", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    y += LH_HEADLINE_M + dp(20.0);

    // Install card: BackgroundCard padding 20dp.
    let card_r = dp(12.0);
    let install_h = dp(20.0) * 2 + LH_TITLE_M + dp(12.0) + dp(40.0); // padding + title + field
    fill_rounded(fb, x0, y, content_w, install_h, card_r, p.background_card);
    let ip = dp(20.0);
    let focused = !state.sidebar_focused && state.addons_focus == 0;
    if focused {
        stroke_rounded(fb, x0, y, content_w, install_h, card_r, dp(2.0), p.focus_ring);
    }
    text(fb, x0 + ip, y + ip, "Install add-on", FS_TITLE_M, p.text_primary, WEIGHT_BOLD);
    let field_y = y + ip + LH_TITLE_M + dp(12.0);
    let field_h = dp(40.0);
    let btn_w = dp(100.0);
    let field_w = content_w.saturating_sub(ip * 2 + btn_w + dp(12.0));
    fill_rounded(fb, x0 + ip, field_y, field_w, field_h, dp(12.0), p.background);
    stroke_rounded(fb, x0 + ip, field_y, field_w, field_h, dp(12.0), 2, alpha(p.divider, 0xCC));
    text(fb, x0 + ip + dp(14.0), field_y + (field_h.saturating_sub(LH_BODY_M)) / 2, "https://.../manifest.json", FS_BODY_M, p.text_tertiary, WEIGHT_REGULAR);
    let bx = x0 + ip + field_w + dp(12.0);
    fill_rounded(fb, bx, field_y, btn_w, field_h, dp(12.0), p.background_elevated);
    stroke_rounded(fb, bx, field_y, btn_w, field_h, dp(12.0), 2, alpha(p.divider, 0xCC));
    let lbl = "Install";
    let tw = text_width_px(lbl, FS_LABEL_L, WEIGHT_SEMIBOLD);
    text(fb, bx + (btn_w.saturating_sub(tw)) / 2, field_y + (field_h.saturating_sub(LH_LABEL_L)) / 2, lbl, FS_LABEL_L, p.text_primary, WEIGHT_SEMIBOLD);
    y += install_h + dp(16.0);

    // Installed section header.
    let enabled_count = state.addons.iter().filter(|a| a.enabled).count();
    let header = format!("Installed  \u{2022}  {} enabled", enabled_count);
    text(fb, x0, y, &header, FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
    y += LH_TITLE_L + dp(14.0);

    // Compact cards: padding 20dp, logo 48dp, name/desc/catalogs. The list moves by whole cards.
    let row_h = dp(76.0);
    let row_gap = dp(12.0);
    let fit = ((lh() - dp(24.0)).saturating_sub(y) + row_gap) / (row_h + row_gap);
    let first = state.addons_focus.min(state.addons.len()).saturating_sub(fit.max(1));
    let mut row_y = y;
    for i in first..state.addons.len() {
        let a = match state.addons.get(i) {
            Some(v) => v,
            None => continue,
        };
        if row_y >= lh() {
            break;
        }
        let focused = !state.sidebar_focused && state.addons_focus == i + 1;
        fill_rounded(fb, x0, row_y, content_w, row_h, card_r, p.background_card);
        if focused {
            stroke_rounded(fb, x0, row_y, content_w, row_h, card_r, dp(2.0), p.focus_ring);
        }
        // Addon logo (manifest logo, fit-contained) or fallback initial tile.
        let logo_sz = dp(50.0);
        let logo_area_w = dp(90.0);
        let lx = x0 + dp(20.0);
        let ly = row_y + (row_h.saturating_sub(logo_sz)) / 2;
        let drew = !a.logo.is_empty() && logo_art(fb, images, &a.logo, lx, row_y + dp(10.0), logo_area_w, row_h.saturating_sub(dp(20.0)), true, true);
        if !drew {
            let tile_x = lx + (logo_area_w.saturating_sub(logo_sz)) / 2;
            let (c0, c1) = fallback_palette(&a.name);
            let (ca, cb) = if a.enabled { (blend(c0, p.secondary, 40), blend(c1, p.secondary, 30)) } else { (C_NEUTRAL_800, C_NEUTRAL_750) };
            fill_round_gradient(fb, tile_x, ly, logo_sz, logo_sz, dp(10.0), ca, cb, true);
            let initial = a.name.chars().next().unwrap_or('A').to_uppercase().next().unwrap_or('A');
            let mut tmp = [0u8; 4];
            let s = initial.encode_utf8(&mut tmp);
            let tw = text_width_px(s, FS_TITLE_L, WEIGHT_BOLD);
            text(fb, tile_x + (logo_sz.saturating_sub(tw)) / 2, ly + (logo_sz.saturating_sub(LH_TITLE_L)) / 2, s, FS_TITLE_L, if a.enabled { p.text_primary } else { p.text_tertiary }, WEIGHT_BOLD);
        }
        let tx = lx + logo_area_w + dp(20.0);
        let name_w = content_w.saturating_sub((tx - x0) + dp(420.0));
        let name_fit = truncate_fit(&a.name, FS_TITLE_M, WEIGHT_BOLD, name_w.max(dp(200.0)));
        text(fb, tx, row_y + dp(14.0), &name_fit, FS_TITLE_M, if a.enabled { p.text_primary } else { p.text_secondary }, WEIGHT_BOLD);
        let ver = format!(
            "v{}  \u{2022}  {}  \u{2022}  {} catalogs{}",
            if a.version.is_empty() { "?" } else { a.version.as_str() },
            a.host_label,
            a.catalog_count,
            if a.stream_capable { "  \u{2022}  streams" } else { "" }
        );
        let ver_fit = truncate_fit(&ver, FS_BODY_S, WEIGHT_REGULAR, name_w.max(dp(200.0)));
        text(fb, tx, row_y + dp(14.0) + LH_TITLE_M + dp(2.0), &ver_fit, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
        let desc = if a.description.is_empty() { "Stremio add-on" } else { a.description.as_str() };
        let desc_fit = truncate_fit(desc, FS_BODY_S, WEIGHT_REGULAR, name_w.max(dp(200.0)));
        text(fb, tx, row_y + dp(14.0) + LH_TITLE_M + dp(2.0) + LH_BODY_S, &desc_fit, FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
        // Right side: enabled toggle pill / status + remove hint.
        let pill_lbl = if a.enabled { "ENABLED" } else { "DISABLED" };
        let pill_col = if a.enabled { blend(p.background_card, p.success, 80) } else { p.surface_variant };
        let pill_fg = if a.enabled { p.text_primary } else { p.text_secondary };
        let pw = pill(fb, x0 + content_w - dp(150.0), row_y + (row_h.saturating_sub(dp(28.0))) / 2, pill_lbl, pill_col, pill_fg, FS_LABEL_M, dp(12.0), dp(28.0), WEIGHT_SEMIBOLD);
        let _ = pw;
        row_y += row_h + row_gap;
    }

    draw_sidebar(fb, state, images, p);
}

/// Folders and films on a connected drive, in the look of the add-on list.
fn draw_files(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    let f = &state.files;
    let x0 = ROOT_INSET + dp(36.0);
    let w = lw() - x0 - dp(36.0);
    let mut y = dp(28.0);
    text(fb, x0, y, &truncate_fit(&f.heading(), FS_HEADLINE_M, WEIGHT_SEMIBOLD, w - dp(80.0)), FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    y += LH_HEADLINE_M;
    let films = f.items.iter().filter(|i| !i.dir).count();
    let info = if f.loading {
        String::from("Looking\u{2026}")
    } else if f.more {
        String::from("Showing the first 4000 items")
    } else if f.path.is_empty() || f.items.is_empty() {
        String::from("Films from a drive connected to this PS5")
    } else {
        let word = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {}", one) } else { format!("{} {}", n, many) };
        format!("{}  \u{2022}  {}", word(f.items.len() - films, "folder", "folders"), word(films, "video", "videos"))
    };
    text(fb, x0, y, &info, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    y += LH_BODY_M + dp(16.0);

    if f.items.is_empty() && !f.loading {
        let (head, body) = if !f.error.is_empty() {
            ("This did not work", f.error)
        } else if f.path.is_empty() {
            ("No drive found", "Connect a USB drive in exFAT or FAT32 format, then press Cross. The PS5 cannot read NTFS drives.")
        } else {
            ("No videos in this folder", "Nuvio plays MKV, MP4, M4V, MOV, WEBM, TS, M2TS, AVI and FLV files.")
        };
        fill_rounded(fb, x0, y, w, dp(100.0), dp(12.0), p.background_card);
        text(fb, x0 + dp(24.0), y + dp(22.0), head, FS_TITLE_M, p.text_primary, WEIGHT_BOLD);
        text(fb, x0 + dp(24.0), y + dp(22.0) + LH_TITLE_M + dp(4.0), body, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    }

    let row_h = dp(62.0);
    let step = row_h + dp(8.0);
    let visible = ((lh() - dp(32.0) - y) / step).max(1);
    let first = f.idx.saturating_sub(visible / 2).min(f.items.len().saturating_sub(visible));
    for (n, i) in f.items.iter().enumerate().skip(first).take(visible) {
        fill_rounded(fb, x0, y, w, row_h, dp(12.0), p.background_card);
        if !state.sidebar_focused && n == f.idx {
            stroke_rounded(fb, x0, y, w, row_h, dp(12.0), dp(2.0), p.focus_ring);
        }
        let tile = dp(40.0);
        let (tx, ty) = (x0 + dp(16.0), y + (row_h - tile) / 2);
        let (cx, cy) = (tx + tile / 2, ty + tile / 2);
        fill_rounded(fb, tx, ty, tile, tile, dp(10.0), blend(p.background_card, p.secondary, 45));
        if i.dir {
            icon_art(fb, images, "asset:icon_files", cx - dp(11.0), cy - dp(11.0), dp(22.0), p.text_primary);
        } else {
            let s = dp(8.0) as i32;
            let (cx, cy) = (cx as i32 + s / 6, cy as i32);
            fill_triangle(fb, cx - s * 2 / 3, cy - s, cx + s, cy, cx - s * 2 / 3, cy + s, p.text_primary);
        }
        let lx = tx + tile + dp(18.0);
        let lw = x0 + w - dp(24.0) - lx;
        if i.dir {
            let name = if f.path.is_empty() { crate::files::drive_label(&i.name) } else { i.name.clone() };
            text(fb, lx, y + (row_h - LH_TITLE_M) / 2, &truncate_fit(&name, FS_TITLE_M, WEIGHT_SEMIBOLD, lw), FS_TITLE_M, p.text_primary, WEIGHT_SEMIBOLD);
        } else {
            let mark = f.mark(&f.key(i));
            let mut line = format!("{}  \u{2022}  {}", crate::files::kind(&i.name), crate::files::size_text(i.size));
            match mark {
                Some(m) if m.pos_ms > 0 => line.push_str(&format!("  \u{2022}  {} min left", ((m.dur_ms - m.pos_ms) / 60_000).max(1))),
                Some(_) => line.push_str("  \u{2022}  Watched"),
                None => {}
            }
            text(fb, lx, y + dp(9.0), &truncate_fit(&crate::files::title(&i.name), FS_TITLE_M, WEIGHT_SEMIBOLD, lw), FS_TITLE_M, p.text_primary, WEIGHT_SEMIBOLD);
            text(fb, lx, y + dp(9.0) + LH_TITLE_M, &line, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
            if let Some(m) = mark.filter(|m| m.pos_ms > 0 && m.dur_ms > 0) {
                let bw = lw as i64;
                fill_rounded(fb, lx, y + row_h - dp(6.0), lw, dp(3.0), dp(1.0), p.surface_variant);
                fill_rounded(fb, lx, y + row_h - dp(6.0), (bw * m.pos_ms.min(m.dur_ms) / m.dur_ms).max(6) as usize, dp(3.0), dp(1.0), p.secondary);
            }
        }
        y += step;
    }
    draw_sidebar(fb, state, images, p);
}

/// LibraryScreen: headline with the source on the right, two boxes, poster grid.
fn draw_library(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    let x0 = ROOT_X;
    let content_w = root_r() - x0;
    let mut y = dp(16.0);
    text(fb, x0, y, "Library", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    let source = if state.account_signed_in { "NUVIO" } else { "LOCAL" };
    text_right(fb, root_r(), y + dp(8.0), source, FS_LABEL_L, p.text_tertiary, WEIGHT_MEDIUM);
    y += LH_HEADLINE_M + dp(12.0);

    let sort = crate::share::LibrarySort::ALL[state.library_sort % 4].label();
    let kind = crate::share::LIBRARY_TYPES[state.library_type % 3];
    let view = state.library_view();
    let gap = dp(12.0);
    let fw = (content_w - gap * 2) / 3;
    let fh = dp(10.0) * 2 + LH_LABEL_S + dp(2.0) + LH_TITLE_M;
    for (i, (title, value)) in [("Type", kind), ("Sort", sort)].iter().enumerate() {
        let fx = x0 + i * (fw + gap);
        let focused = !state.sidebar_focused && (state.library_filter == Some(i) || (i == 0 && view.is_empty() && state.library_filter.is_none()));
        fill_rounded(fb, fx, y, fw, fh, dp(14.0), if focused { p.focus_background } else { p.background_card });
        let (t, ring) = if focused { (dp(2.0), p.focus_ring) } else { (2, alpha(p.divider, 0xCC)) };
        stroke_rounded(fb, fx, y, fw, fh, dp(14.0), t, ring);
        text(fb, fx + dp(14.0), y + dp(10.0), title, FS_LABEL_S, p.text_tertiary, WEIGHT_MEDIUM);
        let fit = truncate_fit(value, FS_TITLE_M, WEIGHT_MEDIUM, fw - dp(28.0));
        text(fb, fx + dp(14.0), y + dp(10.0) + LH_LABEL_S + dp(2.0), &fit, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
    }
    y += fh + dp(20.0);

    if view.is_empty() && !is_busy(state) {
        let (head, body) = match state.library_type {
            _ if state.library.items.is_empty() => ("Your library is empty", "Press the plus on a film or series to keep it here"),
            1 => ("No movies here", "Your saved series are under Series"),
            _ => ("No series here", "Your saved films are under Movies"),
        };
        text_center(fb, x0 + content_w / 2, y + 160, head, FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
        text_center(fb, x0 + content_w / 2, y + 160 + LH_TITLE_L + dp(8.0), body, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    }
    let cols = state.discover_columns();
    let hgap = dp(10.0);
    let cw = (content_w - hgap * (cols - 1)) / cols.max(1);
    let ch = cw * 3 / 2;
    let step = ch + dp(8.0) + LH_TITLE_M + dp(2.0) + LH_LABEL_M + dp(16.0);
    let visible = ((lh() - y) / step).max(1);
    let first = (state.library_idx / cols + 1).saturating_sub(visible);
    let at = (AHEAD_LIBRARY, first, view.len(), state.library_type * 10 + state.library_sort);
    if images.ahead != at {
        images.ahead = at;
        for &i in view.iter().skip((first + visible + 1) * cols).take(2 * cols).rev() {
            let key = poster_key(images, &crate::app::saved_meta(&state.library.items[i]));
            images.prepare(&key);
        }
    }
    for (n, &i) in view.iter().enumerate().skip(first * cols).take((visible + 1) * cols) {
        let (r, c) = (n / cols - first, n % cols);
        let meta = crate::app::saved_meta(&state.library.items[i]);
        let focused = !state.sidebar_focused && state.library_filter.is_none() && n == state.library_idx;
        draw_poster_card(fb, images, &meta, x0 + c * (cw + hgap), y + r * step, cw, ch, focused, p, true);
    }
    draw_sidebar(fb, state, images, p);
}

/// When the trailer cannot be played here, the phone shows it.
/// UpdateBanner.kt: a strip across the top that pushes the screen down.
fn draw_update_banner(fb: &mut [u32], state: &AppState, images: &ImageStore, p: &Palette) {
    if state.screen != Screen::Home || state.update_open <= 0 {
        return;
    }
    let h = dp(76.0);
    let left = 1.0 - state.update_open as f32 / 1000.0;
    let h_px = zp(h);
    let open = (h_px as f32 * (1.0 - left * left * left)) as usize;
    let mut under = Vec::new();
    if gpu_ui::on() {
        gpu_ui::move_down(open);
        gpu_ui::only(0, 0, WIDTH, open);
    } else {
        under = fb[..WIDTH * h_px].to_vec();
        fb.copy_within(0..WIDTH * (HEIGHT - open), WIDTH * open);
    }
    fill_rect(fb, 0, 0, lw(), h, p.background_elevated);
    fill_rect(fb, 0, h - dp(1.0), lw(), dp(1.0), p.divider);
    let pad = dp(32.0);
    icon_art(fb, images, "asset:icon_update", pad, (h - dp(28.0)) / 2, dp(28.0), p.text_primary);
    let tx = pad + dp(40.0);
    let ty = (h - LH_TITLE_M - dp(2.0) - LH_BODY_S) / 2;
    text(fb, tx, ty, &format!("Nuvio RS v{}", state.update_latest), FS_TITLE_M, p.text_primary, WEIGHT_SEMIBOLD);

    let (r, cy) = (dp(22.0), h / 2);
    let cx = lw() - pad - r;
    let on = state.update_focus == 2;
    fill_circle(fb, cx, cy, r, if on { p.secondary } else { p.background_card });
    if on {
        stroke_circle(fb, cx, cy, r + dp(4.0), dp(2.0), p.focus_ring);
    }
    icon_art(fb, images, "asset:icon_close", cx - dp(11.0), cy - dp(11.0), dp(22.0), if on { p.on_secondary } else { p.text_primary });

    let label = state.update_label();
    let bw = text_width_px(label, FS_LABEL_L, WEIGHT_SEMIBOLD) + dp(36.0);
    let bh = LH_LABEL_L + dp(20.0);
    let (bx, by) = (cx - r - dp(12.0) - bw, (h - bh) / 2);
    fill_rounded(fb, bx, by, bw, bh, bh / 2, p.secondary);
    // What it brings, in the room left of the button.
    let news = format!("New: {}", state.update_news.join("  \u{b7}  "));
    let under_title = truncate_fit(
        match state.update_stage {
            UpdateStage::Ready => "Ready. Restart to install it",
            _ if state.update_news.is_empty() => "Update available",
            _ => &news,
        },
        FS_BODY_S,
        WEIGHT_REGULAR,
        bx.saturating_sub(tx + dp(20.0)),
    );
    text(fb, tx, ty + LH_TITLE_M + dp(2.0), &under_title, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
    if state.update_focus == 1 {
        stroke_rounded(fb, bx - dp(4.0), by - dp(4.0), bw + dp(8.0), bh + dp(8.0), bh / 2 + dp(4.0), dp(2.0), p.focus_ring);
    }
    text_center(fb, bx + bw / 2, by + dp(10.0), label, FS_LABEL_L, p.on_secondary, WEIGHT_SEMIBOLD);
    if gpu_ui::on() {
        gpu_ui::all();
    } else if open < h_px {
        fb[WIDTH * open..WIDTH * h_px].copy_from_slice(&under[..WIDTH * (h_px - open)]);
    }
}

/// Short points with a dot in front, as lines that fit `w`.
fn news_lines(points: &[impl AsRef<str>], w: usize) -> Vec<(bool, String)> {
    points.iter().flat_map(|n| wrap_lines(n.as_ref(), FS_BODY_M, WEIGHT_REGULAR, w - dp(100.0), 2).into_iter().enumerate().map(|(i, l)| (i == 0, l))).collect()
}

fn draw_news(fb: &mut [u32], lines: &[(bool, String)], x: usize, mut y: usize, p: &Palette) {
    for (first, l) in lines {
        if *first {
            fill_circle(fb, x + dp(3.0), y + LH_BODY_M / 2, dp(2.5), p.secondary);
        }
        text(fb, x + dp(16.0), y, l, FS_BODY_M, p.text_primary, WEIGHT_REGULAR);
        y += LH_BODY_M + dp(2.0);
    }
}

/// Once, after an update.
fn draw_whats_new(fb: &mut [u32], p: &Palette) {
    fill_rect_alpha(fb, 0, 0, lw(), lh(), C_BLACK, 170);
    let w = dp(520.0);
    let lines = news_lines(crate::app::WHATS_NEW.1, w);
    let list_h = lines.len() * (LH_BODY_M + dp(2.0));
    let btn_h = LH_LABEL_L + dp(20.0);
    let h = dp(24.0) + LH_HEADLINE_M + LH_BODY_M + dp(18.0) + list_h + dp(20.0) + btn_h + dp(24.0);
    let (x, y) = ((lw() - w) / 2, lh().saturating_sub(h) / 2);
    fill_rounded(fb, x, y, w, h, dp(20.0), p.background_elevated);
    stroke_rounded(fb, x, y, w, h, dp(20.0), 2, alpha(p.divider, 0xAA));
    let cx = lw() / 2;
    let mut ty = y + dp(24.0);
    text_center(fb, cx, ty, "What's new", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    ty += LH_HEADLINE_M;
    text_center(fb, cx, ty, &format!("Nuvio RS v{}", crate::app::VERSION), FS_BODY_M, p.text_tertiary, WEIGHT_REGULAR);
    ty += LH_BODY_M + dp(18.0);
    draw_news(fb, &lines, x + dp(40.0), ty, p);
    ty += list_h + dp(20.0);
    let bw = text_width_px("Got it", FS_LABEL_L, WEIGHT_SEMIBOLD) + dp(56.0);
    fill_rounded(fb, cx - bw / 2, ty, bw, btn_h, btn_h / 2, p.secondary);
    text_center(fb, cx, ty + dp(10.0), "Got it", FS_LABEL_L, p.on_secondary, WEIGHT_SEMIBOLD);
}

/// Downloads the new version and says when to close the app. Without that: where to get it.
fn draw_update_info(fb: &mut [u32], state: &AppState, p: &Palette) {
    fill_rect_alpha(fb, 0, 0, lw(), lh(), C_BLACK, 170);
    let failed = matches!(state.update_stage, UpdateStage::Failed(_));
    let w = dp(520.0);
    // Short lines on what is new, while it downloads.
    let news = if failed { Vec::new() } else { news_lines(&state.update_news, w) };
    let news_h = if news.is_empty() { 0 } else { LH_TITLE_M + news.len() * (LH_BODY_M + dp(2.0)) + dp(20.0) };
    let h = if failed { dp(396.0) } else if news_h > 0 { dp(176.0) + news_h } else { dp(196.0) };
    let (x, y) = ((lw() - w) / 2, lh().saturating_sub(h) / 2);
    fill_rounded(fb, x, y, w, h, dp(20.0), p.background_elevated);
    stroke_rounded(fb, x, y, w, h, dp(20.0), 2, alpha(p.divider, 0xAA));
    let cx = lw() / 2;
    let mut ty = y + dp(24.0);
    text_center(fb, cx, ty, &format!("Nuvio RS v{}", state.update_latest), FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    ty += LH_HEADLINE_M + dp(6.0);
    if !news.is_empty() {
        let nx = x + dp(40.0);
        text(fb, nx, ty, "What's new", FS_TITLE_S, p.text_tertiary, WEIGHT_MEDIUM);
        ty += LH_TITLE_M;
        draw_news(fb, &news, nx, ty, p);
        ty += news.len() * (LH_BODY_M + dp(2.0)) + dp(20.0);
    }
    let mut line = |fb: &mut [u32], t: &str| {
        text_center(fb, cx, ty, t, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        ty += LH_BODY_M;
    };
    match &state.update_stage {
        UpdateStage::Failed(why) => {
            line(fb, why);
            line(fb, "Update it in ProsperoStore, or scan the code.");
            ty += dp(14.0);
            let size = dp(184.0);
            if draw_qr(fb, "https://github.com/mutexfs/nuvio-rs-ps5/releases/latest", cx - size / 2, ty, size) {
                ty += size + dp(12.0);
            }
            text_center(fb, cx, ty, "github.com/mutexfs/nuvio-rs-ps5", FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
        }
        UpdateStage::Ready => {
            line(fb, "The update is ready.");
            line(fb, "Nuvio closes, installs it and opens again by itself.");
            line(fb, "With Later it is installed when you close Nuvio.");
        }
        UpdateStage::Idle | UpdateStage::Working(_) => {
            let done = if let UpdateStage::Working(n) = state.update_stage { n.min(100) as usize } else { 0 };
            line(fb, &if done < 100 { format!("Downloading  {} %", done) } else { String::from("Checking the download") });
            ty += dp(12.0);
            let (bx, bw, bh) = (x + dp(40.0), w - dp(80.0), dp(8.0));
            fill_rounded(fb, bx, ty, bw, bh, bh / 2, p.background_card);
            if done > 0 {
                fill_rounded(fb, bx, ty, (bw * done / 100).max(bh), bh, bh / 2, p.secondary);
            }
        }
    }
}

fn draw_trailer(fb: &mut [u32], state: &AppState, p: &Palette) {
    fill_rect_alpha(fb, 0, 0, lw(), lh(), C_BLACK, 170);
    let link = state.trailer_link();
    let w = dp(520.0);
    let h = if link.is_some() { dp(360.0) } else { dp(140.0) };
    let (x, y) = ((lw() - w) / 2, (lh() - h) / 2);
    fill_rounded(fb, x, y, w, h, dp(20.0), p.background_elevated);
    stroke_rounded(fb, x, y, w, h, dp(20.0), 2, alpha(p.divider, 0xAA));
    let cx = lw() / 2;
    let mut ty = y + dp(24.0);
    text_center(fb, cx, ty, "Trailer", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    ty += LH_HEADLINE_M + dp(6.0);
    let link = match link {
        Some(l) => l,
        None => {
            text_center(fb, cx, ty, "This trailer has no link.", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
            return;
        }
    };
    text_center(fb, cx, ty, "It could not be played here. Scan the code to watch it on your phone.", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    ty += LH_BODY_M + dp(14.0);
    let size = dp(196.0);
    if draw_qr(fb, &link, cx - size / 2, ty, size) {
        ty += size + dp(14.0);
    }
    text_center(fb, cx, ty, &truncate_fit(&link, FS_BODY_S, WEIGHT_REGULAR, w - dp(48.0)), FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
}

/// The keys of an on-screen keyboard. The wide ones show the button that does the same.
fn draw_keys(fb: &mut [u32], keys: &[&str], at: (usize, usize), size: (usize, usize), gap: usize, focus: Option<usize>, shift: ShiftState, p: &Palette) {
    let mut i = 0;
    while i < keys.len() {
        let (first, last) = kb_span(keys, i);
        i = last + 1;
        let x = at.0 + first % KB_COLS * (size.0 + gap);
        let y = at.1 + first / KB_COLS * (size.1 + gap);
        let w = (last - first + 1) * (size.0 + gap) - gap;
        let h = size.1;
        let focused = focus.map_or(false, |f| f >= first && f <= last);
        let (label, pad) = match keys[first] {
            "SHIFT" if shift == ShiftState::Lock => (String::from("Caps"), Some(Pad::L2)),
            "SHIFT" => (String::from("Shift"), Some(Pad::L2)),
            "SPC" => (String::from("Space"), Some(Pad::Triangle)),
            "DEL" => (String::from("Delete"), Some(Pad::Square)),
            "GO" => (String::from("Go"), Some(Pad::R2)),
            "CLR" => (String::from("Clear"), None),
            k if shift != ShiftState::Off => (k.to_ascii_uppercase(), None),
            k => (String::from(k), None),
        };
        let lit = keys[first] == "SHIFT" && shift != ShiftState::Off;
        fill_rounded(fb, x, y, w, h, dp(12.0), if focused { p.focus_ring } else if lit { p.text_secondary } else { p.surface_variant });
        if !focused {
            stroke_rounded(fb, x, y, w, h, dp(12.0), 2, alpha(p.divider, 0xAA));
        }
        let px = if label.len() > 1 { FS_LABEL_M } else { FS_TITLE_S };
        let ink = if focused || lit { p.background } else if keys[first] == "GO" { p.secondary } else { p.text_primary };
        let icon = pad.map_or(0, |b| pad_glyph_w(b) + dp(5.0));
        let tw = text_width_px(&label, px, WEIGHT_SEMIBOLD);
        let tx = x + w.saturating_sub(icon + tw) / 2;
        if let Some(b) = pad {
            draw_pad_glyph(fb, b, tx, y + h / 2);
        }
        text(fb, tx + icon, y + h.saturating_sub(line_box_px(px)) / 2, &label, px, ink, WEIGHT_SEMIBOLD);
    }
}

fn draw_addon_input(fb: &mut [u32], state: &AppState, p: &Palette) {
    background_fill(fb, state, p);
    let x0 = ROOT_X;
    let content_w = root_r() - x0;
    text(fb, x0, dp(24.0), "Add add-on by URL", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    text(fb, x0, dp(24.0) + LH_HEADLINE_M + dp(8.0), "Paste or type the manifest base URL, then press R2", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    let fy = dp(24.0) + LH_HEADLINE_M + dp(8.0) + LH_BODY_M + dp(16.0);
    let fh = dp(54.0); // 108
    fill_rounded_alpha(fb, x0, fy, content_w, fh, dp(14.0), p.panel, 0xF0);
    stroke_rounded(fb, x0, fy, content_w, fh, dp(14.0), dp(2.0), p.focus_ring);
    let shown = if state.addon_url_input.is_empty() { "https://..." } else { state.addon_url_input.as_str() };
    let col = if state.addon_url_input.is_empty() { p.text_tertiary } else { p.text_primary };
    let fit = truncate_fit(shown, FS_TITLE_M, WEIGHT_MEDIUM, content_w - dp(44.0));
    text(fb, x0 + dp(22.0), fy + (fh.saturating_sub(LH_TITLE_M)) / 2, &fit, FS_TITLE_M, col, WEIGHT_MEDIUM);

    let ky = fy + fh + dp(20.0);
        let cols = KB_COLS;
    let key_w = dp(48.0);
    let key_h = dp(32.0);
    let gap = dp(5.0);
    let grid_w = cols * key_w + (cols - 1) * gap;
    let gx = x0 + (content_w.saturating_sub(grid_w)) / 2;
    let focus = if state.sidebar_focused { None } else { Some(state.addon_kb_idx) };
    draw_keys(fb, URL_KB, (gx, ky), (key_w, key_h), gap, focus, state.addon_shift, p);
    let ty = ky + ((URL_KB.len() + cols - 1) / cols) * (key_h + gap) + dp(20.0);
    text(fb, x0, ty, "The add-on is fetched through ps5-streambuf and its manifest is cached locally.", FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
    text(fb, x0, ty + LH_BODY_S + dp(6.0), "Circle cancels  •  URL is stored locally and never printed to logs", FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
}

// ---------------------------------------------------------------------------
// Built-in Usenet setup
// ---------------------------------------------------------------------------

fn draw_usenet_setup(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    background_fill(fb, state, p);
    let x0 = ROOT_X;
    let content_w = root_r() - x0;
    let title_y = dp(20.0);
    text(fb, x0, title_y, "Built-in Usenet", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    let subtitle_y = title_y + dp(32.0) + dp(4.0);
    text(fb, x0, subtitle_y, "Private NNTP provider and Newznab indexers served by ps5-usenet on this console", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    let body_y = subtitle_y + LH_BODY_M + dp(20.0);

    let cfg = &state.usenet_cfg;
    let h = &state.usenet_health;
    let host_val = if !h.host_label.is_empty() { h.host_label.as_str() } else { cfg.host.as_str() };
    let port_val = format!("{}  \u{2022}  TLS {}", cfg.port, if cfg.tls { "ON" } else { "OFF" });
    let conns_val = format!("{} {}", if h.conns > 0 { h.conns } else { cfg.conns }, if cfg.tls { "secure connections" } else { "connections" });
    let user_val = if cfg.username.is_empty() { String::from("(configured in /data/usenet/config.json)") } else { cfg.username.clone() };
    let rows: [(&str, String, bool); 7] = [
        ("Provider host", String::from(host_val), false),
        ("Port / TLS", port_val, false),
        ("Connections", conns_val, false),
        ("Username", user_val, false),
        ("Password", String::from(cfg.password_mask()), false),
        ("Test provider", String::from("POST /probe  \u{2022}  handshake, TLS and auth"), true),
        ("Save & reload", String::from("POST /reload  \u{2022}  reload /data/usenet/config.json"), true),
    ];

    // Left panel: Provider & Connection (translated SettingsGroupCard style).
    let left_w = dp(500.0);
    let panel_h = lh() - body_y - dp(24.0);
    fill_rounded(fb, x0, body_y, left_w, panel_h, dp(18.0), p.background_card);
    stroke_rounded(fb, x0, body_y, left_w, panel_h, dp(18.0), 2, alpha(p.divider, 0x99));
    let pad = dp(20.0);
    text(fb, x0 + pad, body_y + dp(18.0), "Provider & Connection", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
    text(fb, x0 + pad, body_y + dp(18.0) + LH_TITLE_L + dp(4.0), "Credentials are stored only in /data/usenet/config.json (never displayed)", FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
    let rows_y = body_y + dp(18.0) + LH_TITLE_L + dp(4.0) + LH_BODY_S + dp(12.0);
    let row_h = dp(44.0);
    let row_gap = dp(4.0);
    for (i, (label, val, is_action)) in rows.iter().enumerate() {
        let ry = rows_y + i * (row_h + row_gap);
        let focused = !state.sidebar_focused && state.usenet_focus == i;
        if focused {
            fill_rounded(fb, x0 + dp(12.0), ry, left_w - dp(24.0), row_h, dp(12.0), p.focus_background);
            stroke_rounded(fb, x0 + dp(12.0), ry, left_w - dp(24.0), row_h, dp(12.0), dp(2.0), p.focus_ring);
        } else {
            fill_rounded(fb, x0 + dp(12.0), ry, left_w - dp(24.0), row_h, dp(12.0), p.background);
        }
        let tx = x0 + dp(28.0);
        text(fb, tx, ry + dp(5.0), label, FS_LABEL_S, p.text_tertiary, WEIGHT_SEMIBOLD);
        let val_fit = truncate_fit(val, FS_TITLE_S, WEIGHT_MEDIUM, left_w - dp(24.0) - dp(110.0));
        text(fb, tx, ry + dp(5.0) + LH_LABEL_S, &val_fit, FS_TITLE_S, if *is_action { p.secondary } else { p.text_primary }, if *is_action { WEIGHT_SEMIBOLD } else { WEIGHT_MEDIUM });
        if *is_action {
            draw_icon(fb, 6, x0 + left_w - dp(46.0), ry + row_h / 2, dp(14.0), p.secondary);
        }
    }

    // Right column: Live Status + Stream Endpoints.
    let rx = x0 + left_w + dp(20.0);
    let rw = x0 + content_w - rx;
    let stat_h = dp(250.0);
    fill_rounded(fb, rx, body_y, rw, stat_h, dp(18.0), p.background_card);
    stroke_rounded(fb, rx, body_y, rw, stat_h, dp(18.0), 2, alpha(p.divider, 0x99));
    text(fb, rx + dp(22.0), body_y + dp(18.0), "Live Status", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
    let mut py = body_y + dp(18.0) + LH_TITLE_L + dp(12.0);
    let w1 = pill(fb, rx + dp(22.0), py, if h.ok { "DAEMON ONLINE" } else { "DAEMON OFFLINE" }, blend(p.background_card, if h.ok { p.success } else { p.error }, 80), p.text_primary, FS_LABEL_S, dp(12.0), dp(28.0), WEIGHT_SEMIBOLD);
    pill(fb, rx + dp(22.0) + w1 + dp(8.0), py, if h.configured { "CONFIG LOADED" } else { "CONFIG MISSING" }, blend(p.background_card, if h.configured { p.success } else { p.warning }, 70), p.text_primary, FS_LABEL_S, dp(12.0), dp(28.0), WEIGHT_SEMIBOLD);
    py += dp(36.0) + dp(8.0);
    let stats = [
        ("Parallel connections", format!("{}", if h.conns > 0 { h.conns } else { cfg.conns })),
        ("Indexers", format!("{}", h.indexers_count)),
        ("Daemon version", if h.version.is_empty() { String::from("N/A") } else { h.version.clone() }),
    ];
    for (label, value) in stats {
        let sh = dp(34.0);
        fill_rounded(fb, rx + dp(22.0), py, rw - dp(44.0), sh, dp(10.0), p.background);
        text(fb, rx + dp(36.0), py + (sh.saturating_sub(LH_BODY_M)) / 2, label, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        text_right(fb, rx + rw - dp(36.0), py + (sh.saturating_sub(LH_LABEL_L)) / 2, &value, FS_LABEL_L, p.text_primary, WEIGHT_SEMIBOLD);
        py += sh + dp(6.0);
    }
    if let Some(ref pr) = state.usenet_probe {
        py += dp(2.0);
        let banner = format!("Banner {}", pr.banner_code);
        let auth = format!("Auth {}", pr.auth_code);
        let rtt = format!("{} ms", pr.handshake_ms);
        let mut bx = rx + dp(22.0);
        bx += pill_glass(fb, bx, py, &banner, p) + dp(8.0);
        bx += pill_glass(fb, bx, py, &auth, p) + dp(8.0);
        let _ = pill_glass(fb, bx, py, &rtt, p);
    }

    let ep_y = body_y + stat_h + dp(16.0);
    let ep_h = panel_h.saturating_sub(stat_h + dp(16.0));
    fill_rounded(fb, rx, ep_y, rw, ep_h, dp(18.0), p.background_card);
    stroke_rounded(fb, rx, ep_y, rw, ep_h, dp(18.0), 2, alpha(p.divider, 0x99));
    text(fb, rx + dp(22.0), ep_y + dp(18.0), "Stream Endpoints", FS_TITLE_L, p.text_primary, WEIGHT_SEMIBOLD);
    let lines = [
        "GET  /stream/movie/<imdb>.json",
        "GET  /stream/series/<imdb>:<s>:<e>.json",
        "GET  /play/<token>  ->  302  ->  /stream/<n>",
        "GET  /health | POST /probe | POST /reload",
    ];
    for (i, line) in lines.iter().enumerate() {
        let ly = ep_y + dp(18.0) + LH_TITLE_L + dp(8.0) + i * dp(22.0);
        fill_circle(fb, rx + dp(28.0), ly + LH_LABEL_M / 2, 3, p.secondary);
        text(fb, rx + dp(40.0), ly, &truncate_fit(line, FS_LABEL_M, WEIGHT_REGULAR, rw - dp(64.0)), FS_LABEL_M, p.text_secondary, WEIGHT_REGULAR);
    }

    draw_sidebar(fb, state, images, p);
}

// ---------------------------------------------------------------------------
// Settings — Horizon top tabs + SettingsDetailPane rows
// ---------------------------------------------------------------------------

fn settings_row_bg(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, focused: bool, p: &Palette) {
    if focused {
        fill_rounded_alpha(fb, x, y, w, h, dp(10.0), p.text_primary, 26);
    }
}

fn settings_toggle(fb: &mut [u32], right_x: usize, cy: usize, on: bool, p: &Palette) {
    // Material3 Switch at 2x: 52x32dp track, 24dp thumb.
    let tw = dp(52.0);
    let th = dp(32.0);
    let tx = right_x.saturating_sub(tw);
    let ty = cy.saturating_sub(th / 2);
    let track = if on { blend(p.background_card, p.secondary, 90) } else { p.surface_variant };
    fill_rounded(fb, tx, ty, tw, th, th / 2, track);
    let thumb = dp(24.0);
    let thumb_x = if on { tx + tw - thumb - dp(4.0) } else { tx + dp(4.0) };
    fill_circle(fb, thumb_x + thumb / 2, ty + th / 2, thumb / 2, if on { p.on_secondary } else { p.text_secondary });
}

fn draw_settings_row(
    fb: &mut [u32],
    x: usize,
    y: usize,
    w: usize,
    title: &str,
    subtitle: &str,
    value: &str,
    focused: bool,
    toggle: Option<bool>,
    p: &Palette,
    chevron: bool,
) {
    // SettingsToggleRow/ActionRow: horizontal padding 18dp, vertical 12dp, min height 62dp.
    let pad_x = dp(18.0);
    let pad_y = dp(10.0);
    let has_sub = !subtitle.is_empty();
    let h = (pad_y * 2 + if has_sub { LH_BODY_L + 2 + LH_BODY_S } else { LH_BODY_L }).max(dp(62.0));
    settings_row_bg(fb, x, y, w, h, focused, p);
    // Room for what is on the right.
    let taken = match (toggle, value) {
        (Some(_), _) => dp(90.0),
        (None, "") => dp(170.0),
        (None, v) => text_width_px(v, FS_LABEL_L, WEIGHT_MEDIUM).min(dp(260.0)) + dp(50.0),
    };
    let title_fit = truncate_fit(title, FS_BODY_L, WEIGHT_REGULAR, w.saturating_sub(pad_x * 2 + taken));
    text(fb, x + pad_x, y + (h.saturating_sub(if has_sub { LH_BODY_L + 2 + LH_BODY_S } else { LH_BODY_L })) / 2, &title_fit, FS_BODY_L, p.text_primary, WEIGHT_REGULAR);
    if has_sub {
        let sub_y = y + pad_y + LH_BODY_L + 2;
        let sub_fit = wrap_lines(subtitle, FS_BODY_S, WEIGHT_REGULAR, w.saturating_sub(pad_x * 2 + taken), 1);
        if let Some(line) = sub_fit.first() {
            text(fb, x + pad_x, sub_y, line, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
        }
    }
    let mut rright = x + w - pad_x;
    if chevron {
        draw_icon(fb, 6, rright - dp(9.0), y + h / 2, dp(14.0), p.text_tertiary);
        rright = rright.saturating_sub(dp(28.0));
    }
    if let Some(on) = toggle {
        settings_toggle(fb, rright, y + h / 2, on, p);
    } else if !value.is_empty() {
        let vw = dp(260.0).min(text_width_px(value, FS_LABEL_L, WEIGHT_MEDIUM));
        let val_fit = truncate_fit(value, FS_LABEL_L, WEIGHT_MEDIUM, dp(260.0));
        let wpx = text_width_px(&val_fit, FS_LABEL_L, WEIGHT_MEDIUM).min(vw.max(dp(40.0)));
        text_right(fb, rright, y + (h.saturating_sub(LH_LABEL_L)) / 2, &val_fit, FS_LABEL_L, p.text_secondary, WEIGHT_MEDIUM);
        let _ = wpx;
    }
}

/// Value with a left and right arrow, adjusted with the D-pad.
fn draw_settings_stepper(fb: &mut [u32], right_x: usize, cy: usize, value: &str, focused: bool, p: &Palette) {
    let w = dp(130.0);
    let h = dp(32.0);
    let x = right_x.saturating_sub(w);
    let y = cy.saturating_sub(h / 2);
    fill_rounded(fb, x, y, w, h, h / 2, p.surface_variant);
    if focused {
        stroke_rounded(fb, x, y, w, h, h / 2, 3, p.focus_ring);
    }
    let ink = if focused { p.text_primary } else { p.text_tertiary };
    let a = dp(4.0) as i32;
    for (cx, dir) in [(x + dp(16.0), 1i32), (x + w - dp(16.0), -1i32)] {
        let (cx, cy) = (cx as i32, cy as i32);
        let tip = cx - dir * a / 2;
        let back = cx + dir * a / 2;
        fill_shape(fb, cx as usize, cy as usize, dp(8.0), ink, |px, py| {
            let (dx, a) = ((tip - cx) as f32, a as f32);
            let bx = (back - cx) as f32;
            seg_dist(px, py, (dx, 0.0), (bx, -a)).min(seg_dist(px, py, (dx, 0.0), (bx, a))) - 2.0
        });
    }
    text_center(fb, x + w / 2, cy.saturating_sub(LH_LABEL_L / 2), value, FS_LABEL_L, p.text_primary, WEIGHT_MEDIUM);
}

/// DebridDeviceAuthDialog: QR code + user code, or the connected state.
fn draw_qr(fb: &mut [u32], data: &str, x: usize, y: usize, size: usize) -> bool {
    let qr = match crate::qr::QrCode::encode(data) {
        Some(q) => q,
        None => return false,
    };
    let m = size / (qr.size + 8);
    fill_rounded(fb, x, y, size, size, dp(8.0), C_WHITE);
    let off = (size - m * qr.size) / 2;
    for my in 0..qr.size {
        for mx in 0..qr.size {
            if qr.dark(mx, my) {
                fill_rect(fb, x + off + mx * m, y + off + my * m, m, m, C_BLACK);
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Nuvio account: AuthQrSignInScreen (brand panel left, sign-in pane right)
// ---------------------------------------------------------------------------

const AUTH_TEXT: u32 = 0xFFF5_F7F8;
const AUTH_TEXT_2: u32 = 0xFF96_9CA3;

/// Modifier.authGradientBackground(): 122 degree linear gradient, purple to black.
fn auth_gradient(fb: &mut [u32]) {
    const STOPS: [(f32, u32); 7] = [
        (0.0, 0x21113B),
        (0.14, 0x21113B),
        (0.26, 0x1A0E2F),
        (0.36, 0x130A23),
        (0.48, 0x0A060F),
        (0.60, 0x050408),
        (0.70, 0x000000),
    ];
    let (dx, dy) = (0.848_048f32, 0.529_919f32); // sin 122, -cos 122
    let half = (WIDTH as f32 * dx + HEIGHT as f32 * dy) / 2.0;
    let colour = |t: f32| {
        for w in STOPS.windows(2) {
            if t < w[1].0 {
                let k = ((t - w[0].0) / (w[1].0 - w[0].0)).clamp(0.0, 1.0);
                let mix = |s: u32| {
                    let (a, b) = ((w[0].1 >> s & 255) as f32, (w[1].1 >> s & 255) as f32);
                    ((a + (b - a) * k + 0.5) as u32) << s
                };
                return 0xFF00_0000 | mix(16) | mix(8) | mix(0);
            }
        }
        0xFF00_0000
    };
    if gpu_ui::on() {
        let (w, h) = (WIDTH as f32, HEIGHT as f32);
        return gpu_ui::made(0x0A07, WIDTH / 2, HEIGHT / 2, [0.0, 0.0, w, h], 0, &|u, v| {
            colour((((v - 0.5) * h) * dy + ((u - 0.5) * w) * dx + half) / (2.0 * half))
        });
    }
    for y in 0..HEIGHT {
        let row = &mut fb[y * WIDTH..(y + 1) * WIDTH];
        let base = (y as f32 - HEIGHT as f32 / 2.0) * dy - WIDTH as f32 / 2.0 * dx + half;
        for (x, px) in row.iter_mut().enumerate() {
            *px = colour((base + x as f32 * dx) / (2.0 * half));
        }
    }
}

fn draw_account(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    use crate::app::AccountButton;
    if state.account_picking {
        draw_profiles(fb, state, images, p);
        return;
    }
    auth_gradient(fb);
    let pane_w = dp(460.0);
    let pane_x = lw() - pane_w;
    fill_rect_alpha(fb, pane_x, 0, pane_w, lh(), C_WHITE, 6);
    fill_rect_alpha(fb, pane_x, 0, 2, lh(), C_WHITE, 18);
    let signed = state.account_signed_in;

    // Brand panel.
    let bx = dp(56.0);
    let tag = wrap_lines("Watch your library, anywhere", sp(40.0), WEIGHT_SEMIBOLD, dp(440.0), 3);
    let tag_h = tag.len() * dp(45.0);
    let mut total = dp(60.0) + dp(32.0) + tag_h;
    if signed {
        total += dp(18.0) + dp(26.0) + dp(24.0) + LH_TITLE_M + dp(6.0) + LH_BODY_S;
    }
    let mut y = (lh() - total) / 2;
    if let Some(tex) = images.get("asset:nuvio_wordmark") {
        blit_contain(fb, tex, bx, y, dp(300.0), dp(60.0), false, true);
    }
    y += dp(60.0) + dp(32.0);
    draw_wrapped_lines(fb, bx, y, &tag, sp(40.0), dp(45.0), AUTH_TEXT, WEIGHT_SEMIBOLD);
    y += tag_h;
    if signed {
        y += dp(18.0);
        text(fb, bx, y, "Your account is connected on this PS5.", sp(17.0), AUTH_TEXT_2, WEIGHT_REGULAR);
        y += dp(26.0) + dp(24.0);
        let mail = truncate_fit(&state.account_email, FS_TITLE_M, WEIGHT_MEDIUM, pane_x - bx - dp(40.0));
        text(fb, bx, y, &mail, FS_TITLE_M, 0xFF7C_FF9B, WEIGHT_MEDIUM);
        y += LH_TITLE_M + dp(6.0);
        if !state.account_profile_name.is_empty() {
            let line = format!("Profile: {}", state.account_profile_name);
            text(fb, bx, y, &line, FS_BODY_S, AUTH_TEXT_2, WEIGHT_REGULAR);
        }
    }

    // Sign-in pane.
    let cx = pane_x + pane_w / 2;
    let inner = pane_w - dp(96.0);
    let center = |fb: &mut [u32], y: usize, s: &str, px: f32, ink: u32, weight: i32| {
        let line = truncate_fit(s, px, weight, inner);
        text_center(fb, cx, y, &line, px, ink, weight);
    };

    let buttons = state.account_buttons();
    let btn_h = dp(40.0);
    let btn_rows = (buttons.len() + 1) / 2;
    let btn_total = btn_rows * btn_h + (btn_rows - 1) * dp(12.0);
    // 206dp on the TV; smaller here so the text stays clear of the top edge.
    let qr_px = dp(182.0);
    let mut y;
    if signed {
        y = (lh() - (dp(21.0) + dp(28.0) + dp(84.0) + dp(14.0) + LH_BODY_S + dp(28.0) + btn_total)) / 2;
        center(fb, y, "Your synced data", sp(15.0), AUTH_TEXT_2, WEIGHT_REGULAR);
        y += dp(21.0) + dp(28.0);
        let x = cx - inner / 2;
        fill_rect(fb, x, y, inner, 2, alpha(p.divider, 0xCC));
        let catalogs = state.catalogs.len();
        for (i, (value, label)) in [(format!("{}", state.account_addons), "addons"), (format!("{}", catalogs), "catalogs")].iter().enumerate() {
            let mx = x + inner / 4 + i * inner / 2;
            text_center(fb, mx, y + dp(16.0), value, FS_TITLE_M, p.text_primary, WEIGHT_MEDIUM);
            text_center(fb, mx, y + dp(16.0) + LH_TITLE_M + dp(2.0), label, FS_BODY_S, p.text_secondary, WEIGHT_REGULAR);
        }
        fill_rect(fb, cx, y + dp(20.0), 2, dp(44.0), alpha(p.divider, 0xBF));
        fill_rect(fb, x, y + dp(84.0), inner, 2, alpha(p.divider, 0xCC));
        y += dp(84.0) + dp(14.0);
    } else {
        let left = state.account_login.as_ref().map_or(0, |s| s.expires_at - state.now);
        let timer = left > 0 && left < 7200;
        let info_h = dp(18.0) + dp(21.0) + dp(8.0) + dp(32.0) + dp(4.0) + LH_BODY_S + dp(12.0) + dp(21.0);
        // The prompt bar takes the bottom 70 px, so the 28dp gaps shrink to 16dp.
        y = (lh() - 70 - (dp(21.0) + dp(16.0) + qr_px + info_h + dp(12.0) + dp(18.0) + dp(14.0) + LH_BODY_S + dp(16.0) + btn_total)) / 2;
        // A number in a circle, then what to do.
        let step = |fb: &mut [u32], y: usize, n: &str, s: &str| {
            let (d, gap) = (dp(20.0), dp(8.0));
            let line = truncate_fit(s, sp(15.0), WEIGHT_REGULAR, inner - d - gap);
            let x = cx - (d + gap + text_width_px(&line, sp(15.0), WEIGHT_REGULAR)) / 2;
            fill_circle(fb, x + d / 2, y + dp(10.0), d / 2, AUTH_TEXT);
            text_center(fb, x + d / 2, y + (dp(20.0) - LH_LABEL_L) / 2, n, FS_LABEL_L, C_BLACK, WEIGHT_SEMIBOLD);
            text(fb, x + d + gap, y, &line, sp(15.0), AUTH_TEXT, WEIGHT_REGULAR);
        };
        let page = state.account_login.as_ref().map_or("nuvio.tv/link", |s| s.page.trim_start_matches("https://").trim_end_matches('/'));
        step(fb, y, "1", &format!("Scan with your phone, or open {}", page));
        y += dp(21.0) + dp(16.0);
        let qx = cx - qr_px / 2;
        match &state.account_login {
            Some(s) => {
                draw_qr(fb, &s.qr_url, qx, y, qr_px);
                let mut iy = y + qr_px + dp(18.0);
                step(fb, iy, "2", "Sign in, and enter this code if asked");
                iy += dp(21.0) + dp(8.0);
                let code = if s.user_code.len() == 6 && s.user_code.is_ascii() {
                    format!("{}-{}", &s.user_code[..3], &s.user_code[3..])
                } else {
                    s.user_code.clone()
                };
                center(fb, iy, &code, sp(24.0), AUTH_TEXT, WEIGHT_SEMIBOLD);
                iy += dp(32.0) + dp(4.0);
                if timer {
                    center(fb, iy, &format!("Expires in {:02}:{:02}", left / 60, left % 60), FS_BODY_S, AUTH_TEXT_2, WEIGHT_REGULAR);
                }
                step(fb, iy + LH_BODY_S + dp(12.0), "3", "Approve it. Nuvio goes on by itself");
            }
            None => {
                fill_rounded_alpha(fb, qx, y, qr_px, qr_px, dp(8.0), C_WHITE, 13);
                if state.account_busy {
                    draw_spinner(fb, cx, y + qr_px / 2 - dp(44.0), dp(40.0), state.anim, AUTH_TEXT);
                }
                let lines = wrap_lines(
                    if state.account_busy { "Generating QR\u{2026}" } else { "QR unavailable. Refresh to retry." },
                    FS_BODY_M,
                    WEIGHT_REGULAR,
                    qr_px - dp(24.0),
                    3,
                );
                let mut ly = y + (qr_px - lines.len() * LH_BODY_M) / 2;
                for l in &lines {
                    text_center(fb, cx, ly, l, FS_BODY_M, AUTH_TEXT_2, WEIGHT_REGULAR);
                    ly += LH_BODY_M;
                }
            }
        }
        y += qr_px + info_h + dp(12.0);
        center(fb, y, "By signing in you agree to nuvio.tv/terms", sp(13.0), AUTH_TEXT_2, WEIGHT_REGULAR);
        y += dp(18.0) + dp(14.0);
    }
    let note = if state.account_confirm { "This also disconnects TorBox and clears your searches. Press again." } else { state.account_message.as_str() };
    center(fb, y, note, FS_BODY_S, if state.account_error { 0xFFFF_6E6E } else { AUTH_TEXT_2 }, WEIGHT_REGULAR);
    y += LH_BODY_S + dp(if signed { 28.0 } else { 16.0 });

    // Buttons, two per line.
    let name = |b: AccountButton| match b {
        AccountButton::SignOut if state.account_confirm => "Sign out?",
        AccountButton::Continue if state.account_signed_in => "Continue",
        AccountButton::Refresh if state.account_busy => "Please wait\u{2026}",
        AccountButton::Sync if state.account_busy => "Syncing\u{2026}",
        _ => b.label(),
    };
    for (r, pair) in buttons.chunks(2).enumerate() {
        let widths: Vec<usize> = pair.iter().map(|b| text_width_px(name(*b), FS_LABEL_L, WEIGHT_MEDIUM) + dp(48.0)).collect();
        let mut x = cx - (widths.iter().sum::<usize>() + (pair.len() - 1) * dp(12.0)) / 2;
        for (c, b) in pair.iter().enumerate() {
            let on = state.account_focus == r * 2 + c;
            if on {
                fill_rounded(fb, x, y, widths[c], btn_h, dp(16.0), C_WHITE);
            } else {
                fill_rounded_alpha(fb, x, y, widths[c], btn_h, dp(16.0), C_WHITE, 13);
            }
            text(fb, x + dp(24.0), y + (btn_h - LH_LABEL_L) / 2, name(*b), FS_LABEL_L, if on { C_BLACK } else { AUTH_TEXT }, WEIGHT_MEDIUM);
            x += widths[c] + dp(12.0);
        }
        y += btn_h + dp(12.0);
    }
}

/// ProfileSelectionScreen: logo, heading and a row of round avatars.
fn draw_profiles(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    let bg = p.background;
    fill_rect(fb, 0, 0, lw(), lh(), bg);
    let focus = state.account_profiles.get(state.account_focus);
    if let Some(prof) = focus {
        blend_stops_v(fb, 0, 0, lw(), lh(), prof.color & 0x00FF_FFFF, &[(0.0, 70), (0.45, 26), (0.85, 0), (1.0, 0)]);
    }
    let cx = lw() / 2;
    if state.pin_open {
        draw_pin(fb, state, p);
        return;
    }
    let cols = state.picker_columns();
    let rows = (state.account_profiles.len() + cols - 1) / cols.max(1);
    let (card_w, gap) = (dp(152.0), dp(28.0));
    let card_h = dp(8.0 + 126.0 + 12.0 + 24.0 + 8.0 + 16.0 + 8.0);
    let head_h = dp(44.0 + 28.0) + LH_HEADLINE_M + dp(12.0) + LH_BODY_M + dp(36.0);
    let shown = rows.clamp(1, 2);
    let mut y = lh().saturating_sub(head_h + shown * card_h) / 2;
    if let Some(tex) = images.get("asset:nuvio_wordmark") {
        blit_contain(fb, tex, cx - dp(150.0), y, dp(300.0), dp(44.0), true, true);
    }
    y += dp(44.0 + 28.0);
    text_center(fb, cx, y, "Who's watching?", FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    y += LH_HEADLINE_M + dp(12.0);
    text_center(fb, cx, y, "Select a profile to continue", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    y += LH_BODY_M + dp(36.0);
    if state.account_profiles.is_empty() {
        draw_spinner(fb, cx, y + dp(60.0), dp(48.0), state.anim, p.secondary);
        return;
    }
    let top = (state.account_focus / cols + 1).saturating_sub(shown);
    for r in top..(top + shown).min(rows) {
        let in_row = (state.account_profiles.len() - r * cols).min(cols);
        let mut x = cx - (in_row * card_w + (in_row - 1) * gap) / 2;
        for i in r * cols..r * cols + in_row {
            let prof = &state.account_profiles[i];
            let on = i == state.account_focus;
            let ax = x + card_w / 2;
            let ay = y + dp(8.0 + 63.0);
            let (outer, inner) = if on { (dp(63.5), dp(53.0)) } else { (dp(57.0), dp(48.0)) };
            stroke_circle(fb, ax, ay, outer, if on { dp(3.0) } else { 2 }, if on { p.focus_ring } else { p.divider });
            fill_circle(fb, ax, ay, inner, prof.color);
            let initial: String = prof.name.chars().take(1).flat_map(|c| c.to_uppercase()).collect();
            let px = sp(if on { 42.0 } else { 38.0 });
            let key = crate::image::kept_key(if prof.avatar.starts_with("https://") { &prof.avatar } else { "" });
            if !key.is_empty() {
                images.ensure(&key);
            }
            if !card_art(fb, images, &key, ax - inner, ay - inner, inner * 2, inner * 2, inner) {
                text_center(fb, ax, ay - line_box_px(px) / 2, &initial, px, C_WHITE, WEIGHT_BOLD);
            }
            if prof.locked {
                let (lx, ly) = (ax + dp(42.0), ay + dp(44.0));
                fill_circle(fb, lx, ly, dp(14.0), p.background_elevated);
                fill_rounded(fb, lx - dp(5.0), ly - dp(1.0), dp(10.0), dp(8.0), dp(2.0), p.text_primary);
                stroke_rounded(fb, lx - dp(3.5), ly - dp(7.0), dp(7.0), dp(10.0), dp(3.5), 3, p.text_primary);
            }
            let name = truncate_fit(&prof.name, sp(17.0), WEIGHT_SEMIBOLD, card_w);
            text_center(fb, ax, y + dp(8.0 + 126.0 + 12.0), &name, sp(17.0), if on { p.text_primary } else { p.text_secondary }, if on { WEIGHT_SEMIBOLD } else { WEIGHT_MEDIUM });
            if prof.index == 1 {
                text_center(fb, ax, y + dp(8.0 + 126.0 + 12.0 + 24.0 + 6.0), "PRIMARY", sp(11.0), 0xFFFF_B300, WEIGHT_SEMIBOLD);
            }
            x += card_w + gap;
        }
        y += card_h;
    }
}

/// ProfilePinOverlay, with a number pad for the controller.
fn draw_pin(fb: &mut [u32], state: &AppState, p: &Palette) {
    use crate::app::{PIN_KEYS, PIN_LEN};
    let cx = lw() / 2;
    let name = state.account_profiles.get(state.account_focus).map_or("", |x| x.name.as_str());
    let mut y = dp(46.0);
    let head = truncate_fit(&format!("Enter your PIN to access {}.", name), FS_HEADLINE_M, WEIGHT_SEMIBOLD, dp(800.0));
    text_center(fb, cx, y, &head, FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    y += LH_HEADLINE_M + dp(24.0);
    let (bs, gap) = (dp(76.0), dp(14.0));
    let mut x = cx - (PIN_LEN * bs + (PIN_LEN - 1) * gap) / 2;
    for i in 0..PIN_LEN {
        fill_rounded(fb, x, y, bs, bs, dp(14.0), p.background_elevated);
        stroke_rounded(fb, x, y, bs, bs, dp(14.0), if i == state.pin.len() { dp(2.0) } else { 2 }, if i == state.pin.len() { p.focus_ring } else { p.divider });
        if i < state.pin.len() {
            fill_circle(fb, x + bs / 2, y + bs / 2, dp(9.0), p.text_primary);
        }
        x += bs + gap;
    }
    y += bs + dp(14.0);
    let (note, ink) = if state.pin_note.is_empty() { ("Enter the 4-digit PIN to continue.", p.text_secondary) } else { (state.pin_note.as_str(), 0xFFFF_6E6E) };
    text_center(fb, cx, y, note, FS_BODY_M, ink, WEIGHT_REGULAR);
    y += LH_BODY_M + dp(18.0);
    let (kw, kh, kg) = (dp(84.0), dp(48.0), dp(10.0));
    let left = cx - (3 * kw + 2 * kg) / 2;
    for (i, k) in PIN_KEYS.iter().enumerate().filter(|(_, k)| !k.is_empty()) {
        let (kx, ky) = (left + (i % 3) * (kw + kg), y + (i / 3) * (kh + kg));
        let on = i == state.pin_key;
        fill_rounded(fb, kx, ky, kw, kh, dp(12.0), if on { C_WHITE } else { p.background_elevated });
        text_center(fb, kx + kw / 2, ky + (kh - LH_TITLE_M) / 2, if *k == "DEL" { "Delete" } else { k }, FS_TITLE_M, if on { C_BLACK } else { p.text_primary }, WEIGHT_MEDIUM);
    }
}

// ---------------------------------------------------------------------------
// Loading: LoadingIndicator.kt (spinner) and LoadingOverlay.kt (player)
// ---------------------------------------------------------------------------

/// Round-capped arc that grows, shrinks and turns once every 2 seconds.
pub fn draw_spinner(fb: &mut [u32], cx: usize, cy: usize, size: usize, ms: u32, color: u32) {
    let (cx, cy, size) = (zp(cx), zp(cy), zp(size));
    let half = size / 2;
    if fb.len() < WIDTH * HEIGHT || size < 8 || cx < half || cy < half || cx + half >= WIDTH || cy + half >= HEIGHT {
        return;
    }
    let ease = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let frame = (ms % 2000) as f32 * 0.03; // 0..60
    let start = 99.0 * ease((frame - 10.0) / 50.0);
    let end = 1.0 + 99.0 * ease(frame / 50.0);
    let from = -90.0 + frame / 60.0 * 363.0 + start * 3.6;
    let sweep = ((end - start) * 3.6).max(1.0);
    let k = size as f32 * 0.75 / 350.0;
    let (radius, stroke) = (150.0 * k, 25.0 * k);
    // Unit circle by repeated 1 degree turns: core has no sin or cos.
    let mut dots: Vec<(f32, f32)> = Vec::with_capacity(182);
    let (mut c, mut s) = (1.0f32, 0.0f32);
    let first = ((from as i32) % 360 + 360) % 360;
    for i in 0..first + sweep as i32 {
        if i >= first && ((i - first) % 2 == 0) {
            dots.push((half as f32 + radius * c, half as f32 + radius * s));
        }
        let (nc, ns) = (c * 0.999_847_7 - s * 0.017_452_406, s * 0.999_847_7 + c * 0.017_452_406);
        c = nc;
        s = ns;
    }
    if gpu_ui::on() {
        for (dx, dy) in dots {
            gpu_ui::dot((cx - half) as f32 + dx, (cy - half) as f32 + dy, stroke, color);
        }
        return;
    }
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut best = f32::MAX;
            for &(dx, dy) in &dots {
                let d = (fx - dx) * (fx - dx) + (fy - dy) * (fy - dy);
                if d < best {
                    best = d;
                }
            }
            let (lo, hi) = (stroke - 0.7, stroke + 0.7);
            let a = if best <= lo * lo { 255.0 } else if best >= hi * hi { 0.0 } else { (hi * hi - best) / (hi * hi - lo * lo) * 255.0 };
            if a > 0.0 {
                straight_blend_px(&mut fb[(cy - half + y) * WIDTH + cx - half + x], ((a as u32) << 24) | (color & 0x00FF_FFFF));
            }
        }
    }
}

/// True while something on this screen is waiting for the network.
pub fn is_busy(state: &AppState) -> bool {
    match state.screen {
        Screen::Home => state.home_rows.is_empty() && state.home_loading,
        // More titles for later need no sign.
        Screen::Discover => state.discover_loading && state.discover_idx + state.discover_columns() >= state.discover_items.len(),
        Screen::Files => state.files.loading,
        Screen::Library => state.account_busy && state.library.items.is_empty(),
        Screen::Search => state.search_full && state.search_pending > 0,
        Screen::Streams => state.sources_loading(),
        Screen::Account => state.account_busy || (state.account_picking && state.account_profiles.is_empty()),
        _ => false,
    }
}

/// Where the spinner of a blocking request goes on this screen.
pub fn wait_spot(state: &AppState) -> (usize, usize) {
    match state.screen {
        Screen::Streams => (lw() * 7 / 10, lh() / 2),
        Screen::Account => (lw() / 2, lh() - dp(34.0)),
        _ => (lw() / 2, lh() / 2),
    }
}

/// The full-screen picture between choosing a source and the first frame.
pub struct LoadingScreen {
    /// A second, smaller line: why another source is being tried.
    pub note: String,
    pub title: String,
    pub logo: String,
    pub backdrop: String,
    base: Vec<u32>,
    has_backdrop: bool,
    started: Option<u32>,
}

impl LoadingScreen {
    /// For a film that only has a name.
    pub fn titled(title: &str) -> Self {
        Self { title: String::from(title), ..Self::new(None) }
    }

    pub fn new(meta: Option<&MetaItem>) -> Self {
        Self {
            note: String::new(),
            title: meta.map(|m| m.name.clone()).unwrap_or_default(),
            logo: meta.map(|m| m.logo.clone()).unwrap_or_default(),
            backdrop: meta.map(|m| if m.background.is_empty() { m.poster.clone() } else { m.background.clone() }).unwrap_or_default(),
            base: Vec::new(),
            has_backdrop: false,
            started: None,
        }
    }

    /// `progress` fills the logo from left to right.
    pub fn draw(&mut self, fb: &mut [u32], images: &mut ImageStore, ms: u32, message: &str, progress: Option<f32>) {
        if fb.len() < WIDTH * HEIGHT {
            return;
        }
        let t0 = *self.started.get_or_insert(ms);
        images.ensure(&self.backdrop);
        if self.base.is_empty() || (!self.has_backdrop && images.get(&self.backdrop).is_some()) {
            for px in fb.iter_mut() {
                *px = C_BLACK;
            }
            if let Some(tex) = images.get(&self.backdrop) {
                blit_cover_align(fb, tex, 0, 0, lw(), lh(), true);
                self.has_backdrop = true;
            }
            blend_stops_v(fb, 0, 0, lw(), lh(), 0, &[(0.0, 0x4D), (0.35, 0x99), (0.7, 0xCC), (1.0, 0xE6)]);
            self.base = fb[..WIDTH * HEIGHT].to_vec();
        } else {
            fb[..WIDTH * HEIGHT].copy_from_slice(&self.base);
        }
        let el = ms.wrapping_sub(t0);
        let fade = (el.saturating_sub(400) as f32 / 700.0).min(1.0);
        let turn = (el % 4000) as f32 / 2000.0;
        let pulse = 1.0 + 0.04 * if turn > 1.0 { 2.0 - turn } else { turn };
        let (bw, bh) = (dp(320.0), dp(180.0));
        images.ensure(&self.logo);
        if let Some(tex) = images.get(&self.logo) {
            let k = if progress.is_some() { 1.0 } else { pulse };
            let (w, h) = ((bw as f32 * k) as usize, (bh as f32 * k) as usize);
            let (x, y) = ((lw() - w) / 2, (lh() - h) / 2);
            blit_contain(fb, tex, x, y, w, h, true, true);
            // Fade (or fill) by mixing the untouched picture back in.
            let (x, y, w, h) = zr(x, y, w, h);
            let split = progress.map(|f| x + (w as f32 * f.clamp(0.0, 1.0)) as usize);
            for row in y..(y + h).min(HEIGHT) {
                for col in x..(x + w).min(WIDTH) {
                    let a = match split {
                        Some(sx) if col < sx => 255,
                        Some(_) => 64,
                        None => (fade * 255.0) as u8,
                    };
                    if a < 255 {
                        let i = row * WIDTH + col;
                        fb[i] = blend_argb(self.base[i], fb[i], a);
                    }
                }
            }
        } else {
            let lines = wrap_lines(&self.title, FS_HEADLINE_M, WEIGHT_SEMIBOLD, dp(700.0), 2);
            let mut y = (lh() - lines.len() * LH_HEADLINE_M) / 2;
            for l in &lines {
                text_center(fb, lw() / 2, y, l, FS_HEADLINE_M, blend_argb(self.base[zp(y) * WIDTH + WIDTH / 2] | 0xFF00_0000, C_WHITE, (fade * 255.0) as u8), WEIGHT_SEMIBOLD);
                y += LH_HEADLINE_M;
            }
            if let Some(f) = progress {
                let (w, x, y) = (dp(240.0), lw() / 2 - dp(120.0), lh() / 2 + dp(150.0));
                ov_rounded(fb, x, y, w, dp(4.0), dp(2.0), 0x33FF_FFFF);
                ov_rounded(fb, x, y, ((w as f32 * f.clamp(0.0, 1.0)) as usize).max(dp(4.0)), dp(4.0), dp(2.0), 0xD9FF_FFFF);
            }
        }
        text_center(fb, lw() / 2, lh() / 2 + dp(120.0) - LH_LABEL_M / 2, message, FS_LABEL_M, 0xFFB8_B8B8, WEIGHT_MEDIUM);
        if !self.note.is_empty() {
            text_center(fb, lw() / 2, lh() / 2 + dp(172.0), &self.note, FS_BODY_M, C_WHITE, WEIGHT_MEDIUM);
        }
        draw_prompts(fb, lw() - 64 - prompts_width(&[(&[Pad::Circle], "Cancel")]), lh() - 34, &[(&[Pad::Circle], "Cancel")]);
    }
}

fn draw_debrid_dialog(fb: &mut [u32], state: &AppState, p: &Palette) {
    fill_rect_alpha(fb, 0, 0, lw(), lh(), C_BLACK, 170);
    let w = dp(620.0);
    let h = if state.debrid_auth.is_some() { dp(430.0) } else { dp(170.0) };
    let x = (lw() - w) / 2;
    let y = (lh() - h) / 2;
    let cx = lw() / 2;
    fill_rounded(fb, x, y, w, h, dp(20.0), p.background_elevated);
    stroke_rounded(fb, x, y, w, h, dp(20.0), 2, alpha(p.divider, 0xAA));
    let title = if state.debrid_connected { "Disconnect TorBox" } else { "Connect TorBox" };
    let mut ty = y + dp(24.0);
    text_center(fb, cx, ty, title, FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    ty += LH_HEADLINE_M + dp(8.0);
    if state.debrid_connected {
        text_center(fb, cx, ty, "TorBox is connected on this PS5.", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        return;
    }
    if let Some(auth) = &state.debrid_auth {
        text_center(fb, cx, ty, "Scan the QR and enter this code to approve Nuvio.", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        ty += LH_BODY_M + dp(14.0);
        let box_px = dp(196.0);
        if draw_qr(fb, &auth.url, cx - box_px / 2, ty, box_px) {
            ty += box_px + dp(14.0);
        }
        text_center(fb, cx, ty, &auth.user_code, FS_HEADLINE_M, p.text_primary, WEIGHT_BOLD);
        ty += LH_HEADLINE_M + dp(4.0);
        let link = truncate_fit(&auth.url, FS_BODY_S, WEIGHT_REGULAR, w - dp(48.0));
        text_center(fb, cx, ty, &link, FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
        ty += LH_BODY_S + dp(10.0);
    }
    let msg = truncate_fit(&state.debrid_message, FS_BODY_M, WEIGHT_REGULAR, w - dp(48.0));
    text_center(fb, cx, ty, &msg, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
}

/// ContinueWatchingOptionsDialog in a NuvioDialog (520dp wide).
fn draw_cw_menu(fb: &mut [u32], state: &AppState, p: &Palette) {
    let options = state.cw_options();
    let (name, focus) = match &state.cw_menu {
        Some((id, focus)) if !options.is_empty() => (state.watch_entry(id).map_or("", |e| e.name.as_str()), *focus),
        _ => return,
    };
    fill_rect_alpha(fb, 0, 0, lw(), lh(), C_BLACK, 153);
    let (pad, gap, bh) = (dp(24.0), dp(16.0), dp(40.0));
    let w = dp(520.0);
    let h = pad * 2 + dp(28.0) + gap + LH_BODY_M + options.len() * (gap + bh);
    let x = (lw() - w) / 2;
    let y = (lh() - h) / 2;
    fill_rounded(fb, x, y, w, h, dp(16.0), p.background_elevated);
    stroke_rounded(fb, x, y, w, h, dp(16.0), 2, C_NEUTRAL_750);
    let iw = w - pad * 2;
    let mut ty = y + pad;
    text(fb, x + pad, ty, &truncate_fit(name, 44.0, WEIGHT_MEDIUM, iw), 44.0, p.text_primary, WEIGHT_MEDIUM);
    ty += dp(28.0) + gap;
    text(fb, x + pad, ty, "Choose what you want to do with this item.", FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
    ty += LH_BODY_M;
    for (i, o) in options.iter().enumerate() {
        ty += gap;
        let on = i == focus.min(options.len() - 1);
        fill_rounded(fb, x + pad, ty, iw, bh, bh / 2, if on { p.text_primary } else { p.background_card });
        text_center(fb, lw() / 2, ty + 22, o.label(), FS_LABEL_L, if on { p.background } else { p.text_primary }, WEIGHT_MEDIUM);
        ty += bh;
    }
}

const TOAST_MAX_DP: f32 = 700.0;
#[allow(dead_code)] // for the tests
pub fn toast_fits(msg: &str) -> bool {
    text_width_px(msg, FS_BODY_M, WEIGHT_MEDIUM) <= dp(TOAST_MAX_DP)
}

fn draw_toast(fb: &mut [u32], msg: &str, p: &Palette) {
    let msg = truncate_fit(msg, FS_BODY_M, WEIGHT_MEDIUM, dp(TOAST_MAX_DP));
    let w = text_width_px(&msg, FS_BODY_M, WEIGHT_MEDIUM) + dp(40.0);
    let h = LH_BODY_M + dp(20.0);
    let x = (lw() - w) / 2;
    let y = lh() - dp(44.0) - h;
    fill_rounded(fb, x, y, w, h, h / 2, p.modal | 0xFF00_0000);
    stroke_rounded(fb, x, y, w, h, h / 2, 2, alpha(p.divider, 0xCC));
    text_center(fb, lw() / 2, y + dp(10.0), &msg, FS_BODY_M, p.text_primary, WEIGHT_MEDIUM);
}

/// The icons of the tabs and of the Playback sections.
fn settings_icon(fb: &mut [u32], icon: SettingsIcon, cx: usize, cy: usize, color: u32, bg: u32) {
    use crate::app::{Section as S, SettingsCategory as C};
    let (x, y) = (cx as i32, cy as i32);
    let u = dp(1.0) as i32;
    let bar = |fb: &mut [u32], dx: i32, dy: i32, w: i32, h: i32| {
        fill_rounded(fb, (x + dx * u) as usize, (y + dy * u) as usize, (w * u) as usize, (h * u) as usize, dp(1.0), color);
    };
    let tri = |fb: &mut [u32], dx: i32, dy: i32, w: i32, h: i32| {
        let (l, t) = (x + dx * u, y + dy * u);
        fill_triangle(fb, l, t - h * u, l, t + h * u, l + w * u, t, color);
    };
    let person = |fb: &mut [u32], dx: i32| {
        fill_circle(fb, (x + dx * u) as usize, cy - dp(4.0), dp(3.5), color);
        fill_rounded(fb, (x + (dx - 6) * u) as usize, cy + dp(1.0), dp(12.0), dp(7.0), dp(3.5), color);
    };
    match icon {
        SettingsIcon::Tab(C::Account) => person(fb, 0),
        SettingsIcon::Tab(C::Profiles) => {
            person(fb, -5);
            person(fb, 5);
        }
        SettingsIcon::Tab(C::Appearance) => {
            fill_circle(fb, cx, cy, dp(8.0), color);
            for (dx, dy) in [(-4, -1), (-1, -4), (3, -3)] {
                fill_circle(fb, (x + dx * u) as usize, (y + dy * u) as usize, dp(1.5), bg);
            }
            fill_circle(fb, (x + 3 * u) as usize, (y + 3 * u) as usize, dp(2.5), bg);
        }
        SettingsIcon::Tab(C::Layout) => {
            for (dx, dy) in [(-7, -7), (1, -7), (-7, 1), (1, 1)] {
                bar(fb, dx, dy, 6, 6);
            }
        }
        SettingsIcon::Tab(C::ContentDiscovery) => draw_icon(fb, 1, cx, cy, dp(16.0), color),
        SettingsIcon::Tab(C::Playback) => draw_icon(fb, 6, cx, cy, dp(16.0), color),
        SettingsIcon::Tab(C::Integrations) => draw_icon(fb, 3, cx, cy, dp(16.0), color),
        SettingsIcon::Tab(C::Advanced) => draw_icon(fb, 5, cx, cy, dp(16.0), color),
        SettingsIcon::Tab(C::About) => {
            fill_circle(fb, cx, cy, dp(8.0), color);
            fill_circle(fb, cx, cy - dp(4.0), dp(1.5), bg);
            fill_rounded(fb, cx - dp(1.0), cy - dp(1.0), dp(2.0), dp(6.0), dp(1.0), bg);
        }
        SettingsIcon::Part(S::StreamSelection) => {
            bar(fb, -8, -6, 14, 2);
            bar(fb, -8, -1, 8, 2);
            bar(fb, -8, 4, 8, 2);
            tri(fb, 2, 3, 6, 4);
        }
        SettingsIcon::Part(S::UpNext) => {
            tri(fb, -7, 0, 10, 7);
            bar(fb, 5, -7, 2, 14);
        }
        SettingsIcon::Part(S::SkipSegments) => {
            tri(fb, -8, 0, 8, 6);
            tri(fb, 0, 0, 8, 6);
        }
        SettingsIcon::Part(S::PlayerInterface) => {
            stroke_rounded(fb, cx - dp(8.0), cy - dp(7.0), dp(16.0), dp(14.0), dp(2.0), 3, color);
            bar(fb, -5, 2, 10, 2);
        }
        SettingsIcon::Part(S::Audio) => {
            // A speaker and two waves.
            bar(fb, -8, -3, 4, 6);
            fill_triangle(fb, x - 5 * u, y, x + u, y - 7 * u, x + u, y + 7 * u, color);
            bar(fb, 4, -3, 2, 6);
            bar(fb, 7, -6, 2, 12);
        }
        SettingsIcon::Part(S::Subtitles) => draw_icon(fb, 11, cx, cy, dp(18.0), color),
        SettingsIcon::Part(S::Video) => {
            stroke_rounded(fb, cx - dp(9.0), cy - dp(7.0), dp(18.0), dp(12.0), dp(2.0), 3, color);
            bar(fb, -4, 6, 8, 2);
        }
        SettingsIcon::Part(S::BufferNetwork) => {
            bar(fb, -7, 2, 3, 5);
            bar(fb, -1, -2, 3, 9);
            bar(fb, 5, -7, 3, 14);
        }
    }
}

#[derive(Copy, Clone)]
enum SettingsIcon {
    Tab(crate::app::SettingsCategory),
    Part(crate::app::Section),
}

/// The tabs in one row, the selected one towards the middle. Only whole tabs stand clear;
/// where there are more, the next one always shows in part and fades out.
fn draw_settings_tabs(fb: &mut [u32], state: &AppState, x: usize, y: usize, w: usize, h: usize, p: &Palette) {
    let tabs = state.settings_categories();
    let n = tabs.len();
    let widths: Vec<i32> = tabs.iter().map(|c| (text_width_px(c.label(), FS_TITLE_S, WEIGHT_SEMIBOLD) + dp(60.0)) as i32).collect();
    let gap = dp(8.0) as i32;
    let peek = dp(90.0) as i32; // the least room for a tab that shows in part
    let (left, right) = (x as i32, (x + w) as i32);
    let sel = tabs.iter().position(|&c| c == state.settings_category).unwrap_or(0);
    // The whole tabs: from the selected one, to the shorter side first.
    let (mut a, mut b) = (sel, sel);
    let (mut before, mut after) = (0, 0);
    let fits = |a: usize, b: usize| {
        let sum: i32 = widths[a..=b].iter().sum::<i32>() + gap * (b - a) as i32;
        sum + peek * ((a > 0) as i32 + (b + 1 < n) as i32) <= w as i32
    };
    loop {
        let to_left = a > 0 && fits(a - 1, b);
        let to_right = b + 1 < n && fits(a, b + 1);
        if to_right && (!to_left || after <= before) {
            b += 1;
            after += widths[b] + gap;
        } else if to_left {
            a -= 1;
            before += widths[a] + gap;
        } else {
            break;
        }
    }
    let sum: i32 = widths[a..=b].iter().sum::<i32>() + gap * (b - a) as i32;
    let from = match (a > 0, b + 1 < n) {
        (false, _) => left,
        (true, false) => right - sum,
        (true, true) => left + (w as i32 - sum) / 2,
    };
    let to = from + sum;
    // How strong something at `at` is drawn: all of it between the whole tabs, less towards a side.
    let strength = |at: i32| {
        let s = if at < from && a > 0 {
            (at - left) * 400 / (from - left).max(1)
        } else if at > to && b + 1 < n {
            (right - at) * 400 / (right - to).max(1)
        } else if at < left || at > right {
            0
        } else {
            255
        };
        s.clamp(0, 255) as u8
    };
    let mut start = from - widths[..a].iter().map(|&tw| tw + gap).sum::<i32>();
    for (i, &c) in tabs.iter().enumerate() {
        let label = c.label();
        let tw = widths[i];
        let tx = start;
        start += tw + gap;
        if tx + tw <= left || tx >= right {
            continue;
        }
        let selected = state.settings_category == c;
        let ink = if selected { p.text_primary } else { p.text_secondary };
        let weight = if selected { WEIGHT_SEMIBOLD } else { WEIGHT_MEDIUM };
        if selected {
            fill_rounded_alpha(fb, tx as usize, y, tw as usize, h, h / 2, p.secondary, 46);
        }
        let icon_x = tx + dp(26.0) as i32;
        let seen = strength(icon_x);
        if seen > 30 {
            let under = if selected { blend(p.background_elevated, p.secondary, 46) } else { p.background_elevated };
            settings_icon(fb, SettingsIcon::Tab(c), icon_x as usize, y + h / 2, blend(p.background_elevated, ink, seen), under);
        }
        let text_x = tx + dp(42.0) as i32;
        let text_y = y + h.saturating_sub(LH_TITLE_S) / 2;
        let end = text_x + text_width_px(label, FS_TITLE_S, weight) as i32;
        if strength(text_x) == 255 && strength(end) == 255 {
            text(fb, text_x as usize, text_y, label, FS_TITLE_S, ink, weight);
            continue;
        }
        // In the fade: letter by letter.
        for (i, ch) in label.char_indices() {
            let from = text_x + text_width_px(&label[..i], FS_TITLE_S, weight) as i32;
            let letter = &label[i..i + ch.len_utf8()];
            let seen = strength(from + text_width_px(letter, FS_TITLE_S, weight) as i32 / 2);
            if seen > 0 && from >= 0 {
                text(fb, from as usize, text_y, letter, FS_TITLE_S, blend(p.background_elevated, ink, seen), weight);
            }
        }
    }
}

/// A section heading: icon, name, what is inside while closed, and which way it goes.
fn draw_settings_header(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, part: crate::app::Section, summary: &str, open: bool, focused: bool, p: &Palette) {
    settings_row_bg(fb, x, y, w, h, focused, p);
    let cy = y + h / 2;
    settings_icon(fb, SettingsIcon::Part(part), x + dp(28.0), cy, p.text_primary, p.background_card);
    let title_x = x + dp(52.0);
    text(fb, title_x, y + h.saturating_sub(LH_BODY_L) / 2, part.title(), FS_BODY_L, p.text_primary, WEIGHT_SEMIBOLD);
    let right = x + w - dp(18.0);
    draw_more_arrow(fb, right - dp(6.0), cy, if open { (0, 1) } else { (1, 0) }, p.text_secondary);
    if !summary.is_empty() {
        let room = w.saturating_sub(dp(52.0 + 80.0) + text_width_px(part.title(), FS_BODY_L, WEIGHT_SEMIBOLD));
        let fit = truncate_fit(summary, FS_LABEL_L, WEIGHT_REGULAR, room);
        text_right(fb, right - dp(28.0), y + h.saturating_sub(LH_LABEL_L) / 2, &fit, FS_LABEL_L, p.text_secondary, WEIGHT_REGULAR);
    }
}

fn draw_settings(fb: &mut [u32], state: &AppState, images: &mut ImageStore, p: &Palette) {
    use crate::app::SettingId;
    background_fill(fb, state, p);
    // SettingsScreen: padding start/end 32dp, top 24dp, bottom 24dp (relative to root inset box).
    let sx = ROOT_INSET + dp(32.0); // 172
    let sw = lw() - sx - dp(32.0); // 1716
    let sy = dp(24.0);
    let sh = lh() - dp(48.0);
    // SettingsWorkspaceSurface: BackgroundElevated, radius 28dp, border hairline, padding 20dp.
    fill_rounded(fb, sx, sy, sw, sh, dp(28.0), p.background_elevated);
    stroke_rounded(fb, sx, sy, sw, sh, dp(28.0), 2, alpha(p.divider, 0xAA));
    let wp = dp(20.0);
    let ix = sx + wp;
    let iy = sy + wp;
    let iw = sw - wp * 2;
    let ih = sh - wp * 2;

    // Horizon top tab rail: spaced 8dp, padding v 4dp.
    let tab_h = LH_TITLE_S + dp(20.0); // vertical padding 10dp
    let ty = iy + dp(4.0);
    draw_settings_tabs(fb, state, ix, ty, iw, tab_h, p);
    // Detail pane max width 880dp = 1760 (full inner width here). The tab says where you
    // are, so there is no second heading and more rows fit.
    let pane_w = iw.min(dp(880.0));
    let pane_x = ix + (iw.saturating_sub(pane_w)) / 2;
    let rows = state.settings_rows();
    let focus = state.settings_focus.min(rows.len().saturating_sub(1));

    // Where each row is in the list. A heading and the rows of an open section have their own card.
    let sections = rows.first().map_or(false, |r| matches!(r.kind, SettingKind::Header(_)));
    let pad = if sections { dp(2.0) } else { dp(6.0) }; // all headings fit on one screen
    let mut places: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(rows.len()); // top, height, card, indent
    let (mut doc, mut card) = (pad, 0usize);
    for (i, r) in rows.iter().enumerate() {
        let header = matches!(r.kind, SettingKind::Header(_));
        let after_header = i > 0 && matches!(rows[i - 1].kind, SettingKind::Header(_));
        if i > 0 && (header || after_header) {
            doc += pad * 2 + dp(3.0);
            card += 1;
        }
        let h = if header { dp(40.0) } else { (dp(20.0) + if r.subtitle.is_empty() { LH_BODY_L } else { LH_BODY_L + 2 + LH_BODY_S }).max(dp(62.0)) };
        places.push((doc, h, card, if sections && !header { dp(16.0) } else { 0 }));
        doc += h;
    }
    let total = doc + pad;

    let clip_top = ty + tab_h + dp(16.0);
    let mut clip_bottom = iy + ih - dp(8.0);
    // On the subtitle rows the bottom shows a line exactly as it looks in a film.
    let looks = [SettingId::SubSize, SettingId::SubFont, SettingId::SubColor, SettingId::SubBox, SettingId::SubShadow, SettingId::SubReset];
    if !state.sidebar_focused && rows.get(focus).map_or(false, |r| looks.contains(&r.id) || matches!(r.id, SettingId::Look(_))) {
        let box_h = 184 * 100 / zoom();
        let box_y = iy + ih - box_h;
        fill_round_gradient(fb, pane_x, box_y, pane_w, box_h, dp(16.0), 0xFF5A_7C92, 0xFF22_3442, true);
        let line = line_height_px(state.sub_style.font_size_1080p as f32);
        let (mid_x, mid_y) = (zp(pane_x + pane_w / 2), zp(box_y + box_h / 2));
        let size = zoom();
        set_zoom(100);
        // The place, in a small screen: from the lower edge up.
        let mut below = HEIGHT - mid_y - line / 2;
        if rows[focus].id == SettingId::Look(crate::panel::Control::Place) {
            let tall = zp_at(box_h, size);
            below = (HEIGHT - mid_y - tall / 2 + 6 + state.sub_style.bottom_margin_px as usize * tall.saturating_sub(line + 12) / 620).min(HEIGHT - mid_y + (tall / 2).saturating_sub(line + 6));
        }
        subtitle_lines(fb, "This is how subtitles look", &state.sub_style, mid_x, below);
        set_zoom(size);
        clip_bottom = box_y - dp(18.0);
    }
    let max_h = clip_bottom.saturating_sub(clip_top);

    // The focused row is always in view, with the next one. An open heading brings its rows along.
    let mut scroll = 0;
    if let Some(&(top, h, card, _)) = places.get(focus) {
        let mut last = (focus + 1).min(rows.len() - 1);
        if matches!(rows[focus].kind, SettingKind::Header(true)) {
            last = places.iter().rposition(|r| r.2 == card + 1).unwrap_or(last);
        }
        let bottom = places[last].0 + places[last].1 + pad;
        scroll = bottom.saturating_sub(max_h).min(top.saturating_sub(pad)).max((top + h + pad).saturating_sub(max_h));
        // Start on a whole row, so no gap is left above the list.
        if scroll > 0 {
            scroll = places.iter().map(|r| r.0 - pad).find(|&at| at >= scroll).unwrap_or(scroll);
        }
    }

    let shown = |i: usize| {
        let (top, h, _, _) = places[i];
        top >= scroll + pad && top + h + pad <= scroll + max_h
    };
    let mut i = 0;
    while i < rows.len() {
        let card = places[i].2;
        let end = i + places[i..].iter().take_while(|r| r.2 == card).count();
        if let (Some(first), Some(last)) = ((i..end).find(|&k| shown(k)), (i..end).rfind(|&k| shown(k))) {
            let indent = places[first].3;
            let top = clip_top + places[first].0 - scroll - pad;
            let height = places[last].0 + places[last].1 - places[first].0 + pad * 2;
            fill_rounded(fb, pane_x + indent, top, pane_w - indent, height, dp(16.0), p.background_card);
        }
        i = end;
    }
    for (i, r) in rows.iter().enumerate() {
        if !shown(i) {
            continue;
        }
        let (top, h, _, indent) = places[i];
        let (x, y, w) = (pane_x + indent, clip_top + top - scroll, pane_w - indent);
        let focused = !state.sidebar_focused && state.settings_focus == i;
        if let (SettingKind::Header(open), SettingId::Section(part)) = (r.kind, r.id) {
            draw_settings_header(fb, x, y, w, h, part, &r.value, open, focused, p);
        } else if r.kind == SettingKind::Slider {
            draw_settings_row(fb, x, y, w, r.title, r.subtitle, "", focused, None, p, false);
            draw_settings_stepper(fb, x + w - dp(18.0), y + h / 2, &r.value, focused, p);
        } else {
            let toggle = if let SettingKind::Toggle(on) = r.kind { Some(on) } else { None };
            let chevron = matches!(r.kind, SettingKind::Choice | SettingKind::Action);
            draw_settings_row(fb, x, y, w, r.title, r.subtitle, &r.value, focused, toggle, p, chevron);
        }
    }

    let mid_x = pane_x + pane_w / 2;
    if scroll > 0 {
        draw_more_arrow(fb, mid_x, clip_top.saturating_sub(dp(5.0)), (0, -1), p.text_secondary);
    }
    if total > scroll + max_h {
        draw_more_arrow(fb, mid_x, clip_bottom + dp(6.0), (0, 1), p.text_secondary);
    }

    draw_sidebar(fb, state, images, p);
}

/// Small arrow meaning "more this way". `dir` is a unit step in x or y.
fn draw_more_arrow(fb: &mut [u32], cx: usize, cy: usize, dir: (i32, i32), ink: u32) {
    let (dx, dy) = (dir.0 as f32, dir.1 as f32);
    let (long, short) = (10.0f32, 3.0f32);
    let tip = (dx * short, dy * short);
    let a = (-dx * short + dy * long, -dy * short + dx * long);
    let b = (-dx * short - dy * long, -dy * short - dx * long);
    fill_shape(fb, cx, cy, dp(8.0), ink, |x, y| seg_dist(x, y, tip, a).min(seg_dist(x, y, tip, b)) - 2.0);
}

// ---------------------------------------------------------------------------
// Controller prompts (anti-aliased button glyphs + contextual hints)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Pad {
    Options,
    Cross,
    Circle,
    Triangle,
    Square,
    L1,
    R1,
    L2,
    R2,
    DpadH,
    DpadV,
}

const PROMPT_D: usize = 32;
const PROMPT_FS: f32 = 22.0;
const PROMPT_INK: u32 = 0xFFF2_F2F4;

fn sqrt_f32(v: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    let mut x = f32::from_bits((v.to_bits() >> 1) + 0x1FBD_1DF5);
    x = 0.5 * (x + v / x);
    x = 0.5 * (x + v / x);
    x
}

fn abs_f32(v: f32) -> f32 {
    if v < 0.0 { -v } else { v }
}

/// Distance from (x, y) to the segment a-b.
fn seg_dist(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).max(0.0).min(1.0);
    let (ex, ey) = (x - a.0 - dx * t, y - a.1 - dy * t);
    sqrt_f32(ex * ex + ey * ey)
}

/// Signed distance to a rounded box centred on the origin (half extents hw/hh, radius r).
fn rbox_dist(x: f32, y: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = abs_f32(x) - hw + r;
    let qy = abs_f32(y) - hh + r;
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    sqrt_f32(ox * ox + oy * oy) + qx.max(qy).min(0.0) - r
}

/// Fill a signed-distance shape centred on (cx, cy) with one pixel of edge smoothing.
/// Works on opaque screens and on the transparent player overlay.
fn fill_shape(fb: &mut [u32], cx: usize, cy: usize, ext: usize, color: u32, dist: impl Fn(f32, f32) -> f32) {
    if gpu_ui::on() {
        return gpu_ui::mask(cx as i32, cy as i32, ext, color, &dist);
    }
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let z = zoom() as f32 / 100.0;
    let (cx, cy, ext) = (zp(cx), zp(cy), zp(ext) + 1);
    let ca = (color >> 24) as f32;
    for row in cy.saturating_sub(ext)..(cy + ext).min(HEIGHT) {
        for col in cx.saturating_sub(ext)..(cx + ext).min(WIDTH) {
            let x = (col as f32 + 0.5 - cx as f32) / z;
            let y = (row as f32 + 0.5 - cy as f32) / z;
            let cov = (0.5 - dist(x, y) * z).max(0.0).min(1.0);
            let a = (ca * cov + 0.5) as u32;
            if a > 0 {
                straight_blend_px(&mut fb[row * WIDTH + col], (a << 24) | (color & 0x00FF_FFFF));
            }
        }
    }
}

fn pad_glyph_w(pad: Pad) -> usize {
    match pad {
        Pad::L1 | Pad::R1 | Pad::L2 | Pad::R2 => 42,
        _ => PROMPT_D,
    }
}

/// Draw a DualSense-style button: soft key cap with a thin, light symbol.
fn draw_pad_glyph(fb: &mut [u32], pad: Pad, x: usize, cy: usize) {
    let cx = x + pad_glyph_w(pad) / 2;
    const CAP: u32 = 0xE62A_2A2E;
    const RIM: u32 = 0x4DFF_FFFF;
    const HW: f32 = 1.15; // half stroke width
    match pad {
        Pad::L1 | Pad::R1 | Pad::L2 | Pad::R2 => {
            let key = |x: f32, y: f32| rbox_dist(x, y, 21.0, 14.0, 8.0);
            fill_shape(fb, cx, cy, 24, CAP, key);
            fill_shape(fb, cx, cy, 24, RIM, |x, y| abs_f32(key(x, y) + 0.75) - 0.75);
            let label = match pad {
                Pad::L1 => "L1",
                Pad::R1 => "R1",
                Pad::L2 => "L2",
                _ => "R2",
            };
            let tw = text_width_px(label, 18.0, WEIGHT_SEMIBOLD);
            draw_text_weight(fb, cx.saturating_sub(tw / 2), cap_top(cy, 18.0), label, 18.0, PROMPT_INK, WEIGHT_SEMIBOLD);
            return;
        }
        Pad::DpadH | Pad::DpadV => {
            let horizontal = pad == Pad::DpadH;
            let bar = |x: f32, y: f32| rbox_dist(x, y, 15.0, 5.5, 3.0);
            fill_shape(fb, cx, cy, 18, 0x59FF_FFFF, |x, y| if horizontal { bar(y, x) } else { bar(x, y) });
            fill_shape(fb, cx, cy, 18, PROMPT_INK, |x, y| if horizontal { bar(x, y) } else { bar(y, x) });
            return;
        }
        _ => {}
    }
    let disc = |x: f32, y: f32| sqrt_f32(x * x + y * y) - PROMPT_D as f32 * 0.5;
    fill_shape(fb, cx, cy, 18, CAP, disc);
    fill_shape(fb, cx, cy, 18, RIM, |x, y| abs_f32(disc(x, y) + 0.75) - 0.75);
    match pad {
        Pad::Options => fill_shape(fb, cx, cy, 18, PROMPT_INK, |x, y| {
            let line = |ly: f32| seg_dist(x, y, (-6.0, ly), (6.0, ly));
            line(-4.5).min(line(0.0)).min(line(4.5)) - HW
        }),
        Pad::Cross => fill_shape(fb, cx, cy, 18, PROMPT_INK, |x, y| {
            seg_dist(x, y, (-5.5, -5.5), (5.5, 5.5)).min(seg_dist(x, y, (-5.5, 5.5), (5.5, -5.5))) - HW
        }),
        Pad::Circle => fill_shape(fb, cx, cy, 18, PROMPT_INK, |x, y| abs_f32(sqrt_f32(x * x + y * y) - 7.0) - HW),
        Pad::Triangle => {
            let (t, l, r) = ((0.0, -7.6), (-7.2, 4.8), (7.2, 4.8));
            fill_shape(fb, cx, cy, 18, PROMPT_INK, |x, y| {
                seg_dist(x, y, t, l).min(seg_dist(x, y, l, r)).min(seg_dist(x, y, r, t)) - HW
            });
        }
        _ => fill_shape(fb, cx, cy, 18, PROMPT_INK, |x, y| abs_f32(rbox_dist(x, y, 6.2, 6.2, 0.6)) - HW),
    }
}

const PROMPT_GAP_KEY: usize = 6; // between paired keys
const PROMPT_GAP_LABEL: usize = 10;
const PROMPT_GAP_ITEM: usize = 32;

fn prompts_width(items: &[(&[Pad], &str)]) -> usize {
    let mut w = 0;
    for (i, (pads, label)) in items.iter().enumerate() {
        if i > 0 {
            w += PROMPT_GAP_ITEM;
        }
        for pad in pads.iter() {
            w += pad_glyph_w(*pad) + PROMPT_GAP_KEY;
        }
        w += PROMPT_GAP_LABEL - PROMPT_GAP_KEY + text_width_px(label, PROMPT_FS, WEIGHT_MEDIUM);
    }
    w
}

fn draw_prompts(fb: &mut [u32], x: usize, cy: usize, items: &[(&[Pad], &str)]) {
    let mut x = x;
    for (pads, label) in items.iter().filter(|i| !i.1.is_empty()) {
        for pad in pads.iter() {
            draw_pad_glyph(fb, *pad, x, cy);
            x += pad_glyph_w(*pad) + PROMPT_GAP_KEY;
        }
        x += PROMPT_GAP_LABEL - PROMPT_GAP_KEY;
        draw_text_shadow_weight(fb, x, cap_top(cy, PROMPT_FS), label, PROMPT_FS, 0xFFD6_D6DA, WEIGHT_MEDIUM, 1);
        x += text_width_px(label, PROMPT_FS, WEIGHT_MEDIUM) + PROMPT_GAP_ITEM;
    }
}

/// Contextual hints, bottom right. Only lists buttons that do something right now.
fn draw_helper_bar(fb: &mut [u32], state: &AppState, p: &Palette) {
    use Pad::*;
    let mut items: Vec<(&[Pad], &str)> = Vec::new();
    let on_detail = matches!(state.screen, Screen::Detail | Screen::Person | Screen::Streams);
    if state.debrid_dialog {
        if state.debrid_connected {
            items.push((&[Cross], "Disconnect"));
        } else if state.debrid_auth.is_none() {
            items.push((&[Cross], "Try again"));
        }
        items.push((&[Circle], "Cancel"));
    } else if state.trailer_open {
        items.push((&[Circle], "Close"));
    } else if state.cw_menu.is_some() {
        items.push((&[Cross], "Select"));
        items.push((&[Circle], "Close"));
    } else if state.whats_new && state.screen == Screen::Home {
        items.push((&[Cross], "Got it"));
    } else if state.update_info {
        match state.update_stage {
            UpdateStage::Ready => items.push((&[Cross], "Restart and update")),
            UpdateStage::Failed(_) => items.push((&[Cross], "Try again")),
            _ => {}
        }
        items.push((&[Circle], if state.update_stage == UpdateStage::Ready { "Later" } else { "Close" }));
    } else if state.update_focus > 0 {
        items.push((&[Cross], if state.update_focus == 1 { state.update_label() } else { "Dismiss" }));
        items.push((&[Circle], "Dismiss"));
    } else if state.sidebar_focused && !on_detail {
        items.push((&[Cross], "Open"));
        items.push((&[Circle], "Exit"));
    } else {
        match state.screen {
            Screen::Home => {
                if !state.home_rows.is_empty() {
                    items.push((&[Cross], "Details"));
                }
                if state.focused_watching().is_some() {
                    items.push((&[Options], "Options"));
                }
                if state.update_bar().is_some() {
                    items.push((&[Square], "Dismiss update"));
                }
                items.push((&[Triangle], "Search"));
                items.push((&[Circle], "Menu"));
            }
            Screen::Discover => {
                if state.discover_open {
                    items.push((&[Cross], "Choose"));
                    items.push((&[Circle], "Close"));
                } else {
                    items.push((&[Cross], if state.discover_filter_focus { "Change" } else { "Details" }));
                    items.push((&[Triangle], "Search"));
                    items.push((&[Circle], "Menu"));
                }
            }
            Screen::Search if state.search_full => {
                if !state.visible_search_rows().is_empty() {
                    items.push((&[Cross], "Details"));
                }
                items.push((&[Circle], "Back"));
            }
            Screen::Search if state.recent_focus.is_some() => {
                if state.recent_focus == Some(0) {
                    items.push((&[Cross], "Clear"));
                } else {
                    items.push((&[Cross], "Search"));
                    items.push((&[Square], "Remove"));
                }
                items.push((&[Circle], "Back"));
            }
            Screen::Account => {
                items.push((&[Cross], "Select"));
                let back = !state.onboarding && (!state.profile_gate || state.pin_open);
                items.push((&[Circle], if back { "Back" } else { "Exit" }));
            }
            Screen::Search => {
                items.push((&[Cross], "Type"));
                if !state.search_query.is_empty() {
                    items.push((&[Triangle], "Space"));
                    items.push((&[Square], "Delete"));
                    items.push((&[R2], "Go"));
                }
                if !state.search_results.is_empty() {
                    items.push((&[R1], "Open first result"));
                }
                items.push((&[Circle], "Menu"));
            }
            Screen::Detail => {
                match state.detail_section {
                    DetailSection::Hero => items.push((&[Cross], "Select")),
                    DetailSection::Seasons => items.push((&[Cross], "Episodes")),
                    DetailSection::Episodes => items.push((&[Cross], "Sources")),
                    DetailSection::MoreLike => items.push((&[Cross], "Details")),
                    DetailSection::Tabs => items.push((&[Cross], "Open")),
                    DetailSection::Cast => items.push((&[Cross], "Details")),
                }
                if matches!(state.detail_section, DetailSection::Tabs | DetailSection::Cast | DetailSection::MoreLike) && state.detail_tabs().len() > 1 {
                    items.push((&[L1, R1], if state.current_tab() == 0 { "More Like This" } else { "Cast" }));
                }
                items.push((&[Circle], "Back"));
            }
            Screen::Person => {
                let focus = state.person().map(|p| (p.focus, p.open));
                match focus {
                    Some((_, true)) => items.push((&[Cross], "Close")),
                    Some((Focus::Bio, _)) => items.push((&[Cross], "Read more")),
                    Some((Focus::Row, _)) if !state.person_titles().is_empty() => items.push((&[Cross], "Details")),
                    _ => {}
                }
                if focus.map_or(false, |f| !f.1) && state.person_has_tabs() {
                    items.push((&[L1, R1], "Movies / Series"));
                }
                items.push((&[Circle], "Back"));
            }
            Screen::Streams if state.sort_menu.is_some() => {
                items.push((&[Cross], "Choose"));
                items.push((&[Circle], "Close"));
            }
            Screen::Streams => {
                if !state.streams.is_empty() {
                    items.push((&[Cross], "Play"));
                }
                if state.unique_stream_sources().len() > 1 {
                    items.push((&[L1, R1], "Tabs"));
                }
                if !state.streams.is_empty() {
                    items.push((&[Triangle], "Sort"));
                }
                items.push((&[Square], "Reload"));
                items.push((&[Circle], "Back"));
            }
            Screen::Addons => {
                if state.addon_input_mode {
                    items.push((&[Cross], "Type"));
                    items.push((&[Square], "Delete"));
                    items.push((&[L2], "Shift"));
                    items.push((&[R2], "Go"));
                    items.push((&[Circle], "Cancel"));
                } else {
                    if state.addons_focus > 0 {
                        items.push((&[Cross], "On / Off"));
                        items.push((&[Square], "Remove"));
                    } else {
                        items.push((&[Cross], "Type the address"));
                    }
                    items.push((&[R1], "Refresh"));
                    items.push((&[Circle], "Back"));
                }
            }
            Screen::UsenetSetup => {
                match state.usenet_focus {
                    1 | 2 => items.push((&[Cross], "Change")),
                    5 => items.push((&[Cross], "Test")),
                    6 => items.push((&[Cross], "Reload")),
                    _ => {}
                }
                items.push((&[Circle], "Menu"));
            }
            Screen::Library => {
                let filter = state.library_filter.is_some() || state.library_view().is_empty();
                items.push((&[Cross], if filter { "Change" } else { "Details" }));
                items.push((&[Triangle], "Search"));
                items.push((&[Circle], "Menu"));
            }
            Screen::Files => {
                let f = &state.files;
                match f.items.get(f.idx) {
                    Some(i) if i.dir => items.push((&[Cross], "Open")),
                    Some(i) => {
                        items.push((&[Cross], "Play"));
                        if f.mark(&f.key(i)).map_or(false, |m| m.pos_ms > 0) {
                            items.push((&[Square], "From the start"));
                        }
                    }
                    None if !f.loading => items.push((&[Cross], "Look again")),
                    None => {}
                }
                items.push((&[Circle], if f.path.is_empty() { "Menu" } else { "Back" }));
            }
            Screen::Settings => {
                match state.focused_setting().map(|r| r.kind) {
                    Some(SettingKind::Slider) => items.push((&[DpadH], "Adjust")),
                    Some(SettingKind::Action) => items.push((&[Cross], "Select")),
                    Some(SettingKind::Choice | SettingKind::Toggle(_)) => items.push((&[Cross], "Change")),
                    Some(SettingKind::Header(open)) => items.push((&[Cross], if open { "Close" } else { "Open" })),
                    _ => {}
                }
                items.push((&[L1, R1], "Tabs"));
                items.push((&[Circle], "Menu"));
            }
        }
    }
    let bg = if state.oled_true_black || state.screen == Screen::Account { C_BLACK } else { p.background };
    blend_stops_v(fb, 0, lh() - 60, lw(), 60, bg, &[(0.0, 0), (0.35, 225), (1.0, 250)]);
    let x = (lw() - 64).saturating_sub(prompts_width(&items));
    draw_prompts(fb, x, lh() - 26, &items);
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

const WORDMARK_PNG: &[u8] = include_bytes!("../pkg/assets/app_logo_wordmark.png");
const ICON_ASSETS: [(&str, &[u8]); 9] = [
    ("asset:icon_home", include_bytes!("../pkg/assets/icons/icon_home.png")),
    ("asset:icon_discover", include_bytes!("../pkg/assets/icons/icon_discover.png")),
    ("asset:icon_search", include_bytes!("../pkg/assets/icons/icon_search.png")),
    ("asset:icon_library", include_bytes!("../pkg/assets/icons/icon_library.png")),
    ("asset:icon_addons", include_bytes!("../pkg/assets/icons/icon_addons.png")),
    ("asset:icon_files", include_bytes!("../pkg/assets/icons/icon_files.png")),
    ("asset:icon_settings", include_bytes!("../pkg/assets/icons/icon_settings.png")),
    ("asset:icon_update", include_bytes!("../pkg/assets/icons/icon_update.png")),
    ("asset:icon_close", include_bytes!("../pkg/assets/icons/icon_close.png")),
];

pub fn render_app(fb: &mut [u32], state: &AppState, images: &mut ImageStore) {
    set_zoom(state.screen_zoom());
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    if !images.is_cached("asset:nuvio_wordmark") {
        let _ = images.seed_from_bytes("asset:nuvio_wordmark", WORDMARK_PNG);
    }
    for (key, bytes) in ICON_ASSETS.iter() {
        if !images.is_cached(key) {
            let _ = images.seed_from_bytes(key, bytes);
        }
    }
    let p = Palette::for_theme(state.theme, state.oled_true_black);
    match state.screen {
        Screen::Home => draw_home(fb, state, images, &p),
        Screen::Discover => draw_discover(fb, state, images, &p),
        Screen::Search => draw_search(fb, state, images, &p),
        Screen::Detail => draw_detail(fb, state, images, &p),
        Screen::Person => draw_person(fb, state, images, &p),
        Screen::Streams => draw_streams(fb, state, images, &p),
        Screen::Addons => draw_addons(fb, state, images, &p),
        Screen::UsenetSetup => draw_usenet_setup(fb, state, images, &p),
        Screen::Files => draw_files(fb, state, images, &p),
        Screen::Library => draw_library(fb, state, images, &p),
        Screen::Settings => draw_settings(fb, state, images, &p),
        Screen::Account => draw_account(fb, state, images, &p),
    }
    draw_update_banner(fb, state, images, &p);
    if state.debrid_dialog {
        draw_debrid_dialog(fb, state, &p);
    }
    draw_cw_menu(fb, state, &p);
    if state.whats_new && state.screen == Screen::Home {
        draw_whats_new(fb, &p);
    } else if state.update_info {
        draw_update_info(fb, state, &p);
    }
    if state.trailer_open {
        draw_trailer(fb, state, &p);
    }
    if is_busy(state) && !matches!(state.screen, Screen::Account | Screen::Streams) {
        let (x, y) = if state.screen == Screen::Home { (lw() / 2, lh() / 2) } else { (lw() - dp(48.0), dp(44.0)) };
        draw_spinner(fb, x, y, dp(if state.screen == Screen::Home { 64.0 } else { 40.0 }), state.anim, p.secondary);
    }
    draw_helper_bar(fb, state, &p);
    if !state.toast.is_empty() {
        draw_toast(fb, &state.toast, &p);
    }
}

/// Draw a dimmed full-screen still (used by host-check player previews).
pub fn render_still_bg(fb: &mut [u32], images: &mut ImageStore, url: &str, seed: &str) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    for px in fb.iter_mut() {
        *px = C_BLACK;
    }
    media_image(fb, images, url, seed, 0, 0, lw(), lh(), 0, 26);
    fade_vertical(fb, 0, 0, lw(), lh(), C_BLACK, 40, 80);
}

// ---------------------------------------------------------------------------
// Player OSD overlay + Netflix subtitles
// ---------------------------------------------------------------------------

pub struct PlayerOsd<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub paused: bool,
    pub progress: f32,
    pub position_text: &'a str,
    pub duration_text: &'a str,
    pub osd_visible: bool,
    pub subtitle_text: &'a str,
    pub sub_style: &'a SubtitleStyle,
    pub audio_label: &'a str,
    pub sub_label: &'a str,
    /// Set while the picture is not moving because data is on its way.
    pub spinner: Option<u32>,
    /// It has waited so long that Circle leaves the video.
    pub stuck: bool,
    /// The bar shows a place that has not been jumped to yet.
    pub scrubbing: bool,
    /// The file has chapters to choose from.
    pub chapters: bool,
    /// That list is open: it has its own hints and covers the subtitles.
    pub list_open: bool,
    /// The film at that place. None when there are no pictures of this film.
    pub preview: Option<Preview<'a>>,
    /// The row of scrub.rs is drawn on top: it has the moving parts and the time.
    pub row: bool,
}

/// A small picture over the bar.
#[derive(Clone, Copy)]
pub struct Preview<'a> {
    /// Empty before the first one is there.
    pub picture: &'a Texture,
    /// It belongs to this place. Otherwise it is the one before, shown darker.
    pub here: bool,
}

/// Width of the picture over the bar.
const PREVIEW_W: usize = 480;

/// The bar under the row, from the lower edge.
const ROW_BAR: usize = 112;

/// Where the row of scrub.rs goes; it is drawn over these controls.
pub fn row_place() -> crate::scrub::Place {
    let (w, h) = (lw() as f32, lh() as f32);
    crate::scrub::Place { left: 84.0, right: w - 84.0, bar: h - ROW_BAR as f32, floor: h - 204.0, time: h - 188.0, width: w, height: h, zoom: zoom() as f32 / 100.0 }
}

/// The digits and the colon for the time in the row, larger than shown: white, with their shape in
/// the alpha. `fb` is used to draw them and left empty.
pub fn row_digits(fb: &mut [u32], mut put: impl FnMut(usize, &[u32], usize, usize)) -> [f32; 11] {
    use crate::scrub::{DIGIT_H, DIGIT_PAD, DIGIT_PX, DIGIT_SCALE};
    let old = zoom();
    set_zoom(100);
    let k = DIGIT_SCALE as f32;
    let mut widths = [0.0; 11];
    for (i, w) in widths.iter_mut().enumerate() {
        let c = [if i == 10 { b':' } else { b'0' + i as u8 }];
        let t = core::str::from_utf8(&c).unwrap_or("");
        let wide = text_width_px(t, DIGIT_PX * k, WEIGHT_SEMIBOLD);
        let (tw, th) = (wide + (2.0 * DIGIT_PAD * k) as usize, (DIGIT_H * k) as usize);
        for y in 0..th {
            fb[y * WIDTH..y * WIDTH + tw].fill(0);
        }
        draw_text_weight(fb, (DIGIT_PAD * k) as usize, 0, t, DIGIT_PX * k, C_WHITE, WEIGHT_SEMIBOLD);
        let mut px = Vec::with_capacity(tw * th);
        for y in 0..th {
            px.extend(fb[y * WIDTH..y * WIDTH + tw].iter().map(|p| p | 0x00FF_FFFF));
            fb[y * WIDTH..y * WIDTH + tw].fill(0);
        }
        put(i, &px, tw, th);
        *w = wide as f32 / k;
    }
    set_zoom(old);
    widths
}

fn draw_preview(fb: &mut [u32], p: &Preview, knob: usize, left: usize, right: usize, floor: usize) {
    let t = p.picture;
    // As wide as the bar allows, in the shape of the film.
    let w = PREVIEW_W.min(right.saturating_sub(left));
    let (w, h) = if t.w == 0 || t.h == 0 {
        (w, w * 9 / 16)
    } else {
        let h = w * t.h as usize / t.w as usize;
        let max = w * 9 / 16;
        if h > max { (max * t.w as usize / t.h as usize, max) } else { (w, h) }
    };
    if w < 16 || h < 16 || floor < h + 8 {
        return;
    }
    let x = knob.saturating_sub(w / 2).clamp(left, (right - w).max(left));
    let y = floor - h;
    ov_rounded(fb, x - 4, y - 4, w + 8, h + 8, 16, 0xFFFF_FFFF);
    ov_rounded(fb, x, y, w, h, 12, 0xFF14_1416);
    if t.w > 0 && t.h > 0 {
        blit_cover(fb, t, x, y, w, h, 12, if p.here { 0 } else { 60 });
    }
}

fn ov_rect(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, color: u32) {
    let (x, y, w, h) = zr(x, y, w, h);
    if gpu_ui::on() {
        return gpu_ui::fill(x, y, w, h, 0, color, (color >> 24) as f32 / 255.0);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let x0 = x.min(WIDTH);
    let x1 = (x + w).min(WIDTH);
    let y0 = y.min(HEIGHT);
    let y1 = (y + h).min(HEIGHT);
    for row in y0..y1 {
        let base = row * WIDTH;
        for col in x0..x1 {
            straight_blend_px(&mut fb[base + col], color);
        }
    }
}

fn ov_rounded(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, r_in: usize, color: u32) {
    let (x, y, w, h) = zr(x, y, w, h);
    let r_in = zp(r_in);
    if gpu_ui::on() {
        return gpu_ui::fill(x, y, w, h, r_in, color, (color >> 24) as f32 / 255.0);
    }
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let r = r_in.min(w / 2).min(h / 2);
    let x1 = (x + w).min(WIDTH);
    let y1 = (y + h).min(HEIGHT);
    for (dy, row) in (y..y1).enumerate() {
        let ins = row_inset(dy, h, r);
        let l = (x + ins).min(x1);
        let rr = (x + w).saturating_sub(ins).max(l).min(x1);
        let base = row * WIDTH;
        for col in l..rr {
            straight_blend_px(&mut fb[base + col], color);
        }
    }
}

fn ov_fade_v(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, rgb: u32, a_start: u8, a_end: u8) {
    let (x, y, w, h) = zr(x, y, w, h);
    if fb.len() < WIDTH * HEIGHT || w == 0 || h == 0 {
        return;
    }
    let x1 = (x + w).min(WIDTH);
    let y1 = (y + h).min(HEIGHT);
    for row in y.min(HEIGHT)..y1 {
        let dy = row - y;
        let t = if h > 1 { dy * 255 / (h - 1) } else { 0 };
        let a = (a_start as i32 + ((a_end as i32 - a_start as i32) * t as i32) / 255) as u8;
        if a == 0 {
            continue;
        }
        let color = ((a as u32) << 24) | (rgb & 0x00FF_FFFF);
        let base = row * WIDTH;
        for col in x.min(WIDTH)..x1 {
            straight_blend_px(&mut fb[base + col], color);
        }
    }
}

/// One subtitle line or more, `bottom_margin` above the edge.
/// Width of a line, for the tests.
#[allow(dead_code)]
pub fn text_px(t: &str, px: f32) -> usize {
    text_width_px(t, px, WEIGHT_REGULAR)
}

/// `bottom_margin` in screen pixels. Subtitles have a size of their own, so the player's is left out.
pub fn render_subtitle(fb: &mut [u32], line_text: &str, style: &SubtitleStyle, bottom_margin: usize) {
    let size = zoom();
    set_zoom(100);
    subtitle_lines(fb, line_text, style, WIDTH / 2, bottom_margin);
    set_zoom(size);
}

fn subtitle_lines(fb: &mut [u32], line_text: &str, style: &SubtitleStyle, cx: usize, bottom_margin: usize) {
    crate::font::use_own(true);
    let px = if style.font_size_1080p > 0 { style.font_size_1080p as f32 } else { 48.0 };
    let lh = line_height_px(px);
    // Own line breaks first, then wrap what is still too wide.
    let mut lines: Vec<String> = Vec::new();
    for part in line_text.split('\n').map(str::trim).filter(|l| !l.is_empty()) {
        lines.extend(wrap_lines(part, px, style.weight, 1700, 4));
    }
    lines.truncate(5);
    let top = HEIGHT.saturating_sub(bottom_margin + lh * lines.len());
    let at: Vec<(i32, i32)> = lines.iter().enumerate().map(|(i, line)| {
        let tw = text_width_px(line, px, style.weight);
        let (tx, ty) = (cx.saturating_sub(tw / 2), top + i * lh);
        if style.bg_box_opacity > 0 {
            ov_rounded(fb, tx.saturating_sub(16), ty.saturating_sub(2), tw + 32, lh + 2, style.box_round as usize, (style.bg_box_opacity as u32) << 24 | style.box_rgb & 0xFF_FFFF);
        }
        (tx as i32, ty as i32)
    }).collect();
    // Letters that shine through are put together first, or the outline would show inside them.
    let (gpu, alpha) = (gpu_ui::on(), style.opacity.min(100) as u32);
    let apart = alpha < 100 && !gpu;
    let edge = 48usize;
    let first = top.saturating_sub(edge);
    let rows = (lh * lines.len() + 2 * edge).min(HEIGHT - first.min(HEIGHT));
    let mut layer = if apart { alloc::vec![0u32; WIDTH * rows] } else { Vec::new() };
    let (to, height, up) = if apart { (&mut layer[..], rows, first as i32) } else { (&mut *fb, HEIGHT, 0) };
    let ink = |c: u32| if gpu { ((c >> 24) * alpha / 100) << 24 | c & 0xFF_FFFF } else { c };
    let mut put = |dx: i32, dy: i32, color: u32| {
        for (line, &(x, y)) in lines.iter().zip(&at) {
            crate::font::draw_line_at(to, height, x + dx, y + dy - up, line, px, ink(color), style.weight);
        }
    };
    let s = style.shadow_offset_px as i32;
    if s > 0 {
        put(s, s, style.shadow_argb);
    }
    let r = style.outline_px as i32;
    if r > 0 {
        // Around a circle; 0.7 is the cosine of 45 degrees, the rest is for thick ones.
        let (d, a, b) = ((r * 7 + 5) / 10, (r * 9 + 5) / 10, (r * 4 + 5) / 10);
        for (x, y) in [(r, 0), (-r, 0), (0, r), (0, -r), (d, d), (d, -d), (-d, d), (-d, -d)] {
            put(x, y, style.outline_argb);
        }
        if r > 2 {
            for (x, y) in [(a, b), (a, -b), (-a, b), (-a, -b), (b, a), (b, -a), (-b, a), (-b, -a)] {
                put(x, y, style.outline_argb);
            }
        }
    }
    put(0, 0, style.color_rgba);
    // Other fonts have one thickness: a second time next to it makes them bold.
    if style.weight > 600 && crate::font::has_own() {
        put(1.max(style.font_size_1080p as i32 / 32), 0, style.color_rgba);
    }
    if apart {
        for (d, &c) in fb[first * WIDTH..].iter_mut().zip(&layer) {
            if c >> 24 != 0 {
                straight_blend_px(d, ((c >> 24) * alpha / 100) << 24 | c & 0xFF_FFFF);
            }
        }
    }
    crate::font::use_own(false);
}

/// How much of the bottom the open controls take, with some air above the title.
const OSD_H: usize = 240;

/// Pictures of subtitles stay above this line while the controls are open.
pub fn osd_top() -> usize {
    HEIGHT - zp(OSD_H)
}

/// Renders transparent OSD scrim/content + live subtitles over the existing fb (which
/// may be transparent for PS5 compositor or a sample video frame in host-check).
pub fn render_player_overlay(fb: &mut [u32], osd: &PlayerOsd) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let osd_h = osd.osd_visible;
    if osd.row {
        row_controls(fb, osd);
    } else if osd_h {
        // Top + bottom scrims
        let bottom = lh();
        ov_fade_v(fb, 0, 0, lw(), 180, 0x000000, 150, 0);
        ov_fade_v(fb, 0, bottom - 400, lw(), 400, 0x000000, 0, 235);
        let left = 84usize;
        let right = lw() - 84;
        // Play / pause circle
        let bar_y = bottom - 118;
        let head = bar_y - 102;
        ov_rounded(fb, left, head + 4, 72, 72, 36, 0xE6FF_FFFF);
        draw_icon(fb, if osd.paused { 6 } else { 7 }, left + 36, head + 40, 28, 0xFF10_1012);
        let tx = left + 96;
        let one = osd.subtitle.is_empty();
        let title = fit_text(osd.title, 40.0, WEIGHT_SEMIBOLD, right - tx - 20);
        draw_text_shadow_weight(fb, tx, if one { head + 16 } else { head - 6 }, &title, 40.0, C_WHITE, WEIGHT_SEMIBOLD, 2);
        if !one {
            let subline = fit_text(osd.subtitle, 28.0, WEIGHT_REGULAR, right - tx - 20);
            draw_text_shadow_weight(fb, tx, head + 46, &subline, 28.0, C_NEUTRAL_200, WEIGHT_REGULAR, 1);
        }
        // Progress bar
        ov_rounded(fb, left, bar_y, right - left, 8, 4, 0x55FF_FFFF);
        let mut frac = osd.progress;
        if frac < 0.0 { frac = 0.0; } else if frac > 1.0 { frac = 1.0; }
        let fill_w = (((right - left) as f32) * frac) as usize;
        if fill_w > 8 {
            ov_rounded(fb, left, bar_y, fill_w, 8, 4, 0xFFFF_FFFF);
        }
        let knob_x = left + fill_w;
        let kx = knob_x.saturating_sub(11).clamp(0, lw() - 22);
        ov_rounded(fb, kx, bar_y - 7, 22, 22, 11, 0xFFFF_FFFF);
        if osd.scrubbing {
            // Target time in a bubble, above the title so that it never covers it.
            let tw = text_width_px(osd.position_text, 30.0, WEIGHT_SEMIBOLD);
            let bw = tw + 44;
            let bx = (left + fill_w).saturating_sub(bw / 2).clamp(left, right - bw);
            if let Some(p) = &osd.preview {
                draw_preview(fb, p, left + fill_w, left, right, head - 84);
            }
            ov_rounded(fb, bx, head - 72, bw, 56, 16, 0xF2FF_FFFF);
            draw_text_weight(fb, bx + 22, head - 64, osd.position_text, 30.0, 0xFF10_1012, WEIGHT_SEMIBOLD);
        }
        // One line: the times, and at the other end the buttons that cannot be guessed.
        let line = bar_y + 50;
        draw_text_shadow_weight(fb, left, cap_top(line, 28.0), osd.position_text, 28.0, C_WHITE, WEIGHT_MEDIUM, 1);
        let at = left + text_width_px(osd.position_text, 28.0, WEIGHT_MEDIUM) + 10;
        let whole = format!("/ {}", osd.duration_text);
        draw_text_shadow_weight(fb, at, cap_top(line, 28.0), &whole, 28.0, C_NEUTRAL_200, WEIGHT_MEDIUM, 1);
        if !osd.list_open {
            let room = right - at - text_width_px(&whole, 28.0, WEIGHT_MEDIUM) - 40;
            let mut spoken = format!("Audio: {}  \u{b7}  Subtitles: {}", osd.audio_label, osd.sub_label);
            for _ in 0..2 {
                let mut items: Vec<(&[Pad], &str)> = Vec::new();
                if osd.scrubbing {
                    items.push((&[Pad::Cross], "Go here"));
                    items.push((&[Pad::DpadH], "10 s"));
                    items.push((&[Pad::L1, Pad::R1], "60 s"));
                    items.push((&[Pad::Circle], "Cancel"));
                } else {
                    items.push((&[Pad::Square], &spoken));
                    if osd.chapters {
                        items.push((&[Pad::DpadV], "Chapters"));
                    }
                    items.push((&[Pad::Options], "Info"));
                    if osd.stuck {
                        items.push((&[Pad::Circle], "Back"));
                    }
                }
                let w = prompts_width(&items);
                if w <= room {
                    draw_prompts(fb, right - w, line, &items);
                    break;
                }
                spoken = String::from("Audio & Subtitles");
            }
        }
    }
    if let Some(ms) = osd.spinner {
        ov_rounded(fb, lw() / 2 - 72, lh() / 2 - 72, 144, 144, 72, 0x7300_0000);
        draw_spinner(fb, lw() / 2, lh() / 2, 112, ms, C_WHITE);
    }

    // Subtitles (always visible when cue active)
    if !osd.subtitle_text.is_empty() && !osd.list_open {
        render_subtitle(fb, osd.subtitle_text, osd.sub_style, (osd.sub_style.bottom_margin_px as usize).max(if osd_h { zp(OSD_H) } else { 0 }));
    }
}

/// Under the row of pictures: only what is needed to find a place. The row draws the time, the
/// filled part of the bar and the knob.
fn row_controls(fb: &mut [u32], osd: &PlayerOsd) {
    let (left, right, bottom) = (84usize, lw() - 84, lh());
    ov_fade_v(fb, 0, bottom - 300, lw(), 300, 0x000000, 0, 210);
    let mid = lw() / 2;
    let title = fit_text(osd.title, 32.0, WEIGHT_SEMIBOLD, mid - left - 140);
    draw_text_shadow_weight(fb, left, cap_top(bottom - 160, 32.0), &title, 32.0, C_WHITE, WEIGHT_SEMIBOLD, 2);
    let dur_w = text_width_px(osd.duration_text, 28.0, WEIGHT_MEDIUM);
    draw_text_shadow_weight(fb, right.saturating_sub(dur_w), cap_top(bottom - 160, 28.0), osd.duration_text, 28.0, C_NEUTRAL_200, WEIGHT_MEDIUM, 1);
    ov_rounded(fb, left, bottom - ROW_BAR, right - left, 8, 4, 0x55FF_FFFF);
    draw_prompts(fb, left, bottom - 44, &[
        (&[Pad::Cross], "Go here"),
        (&[Pad::DpadH], "10 s"),
        (&[Pad::L1, Pad::R1], "60 s"),
        (&[Pad::Circle], "Cancel"),
    ]);
}

/// StreamInfoOverlay.kt: everything about what is playing, over the video.
pub fn render_info(fb: &mut [u32], title: &str, sections: &[crate::info::Section], line_on: bool) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let size = zoom();
    set_zoom(100);
    panel_scrim(fb);
    let (left, right) = (84usize, lw() - 84);
    let row_h = LH_LABEL_M + 6 + LH_BODY_S + LH_TITLE_M + 26;
    let hints = lh() - 60;
    let mut y = (hints - 30).saturating_sub(sections.len() * row_h);
    draw_text_weight(fb, left, y.saturating_sub(76), &fit_text(title, 40.0, WEIGHT_SEMIBOLD, right - left), 40.0, C_WHITE, WEIGHT_SEMIBOLD);
    for s in sections {
        draw_text_weight(fb, left, y, s.title, 20.0, 0xFF8E_8E96, WEIGHT_SEMIBOLD);
        let top = y + LH_LABEL_M + 2;
        let mut x = left;
        for i in &s.items {
            if x + 120 > right {
                break;
            }
            let value = fit_text(&i.value, 30.0, WEIGHT_MEDIUM, right - x);
            draw_text_weight(fb, x, top, i.label, 22.0, 0xFFA8_A8B0, WEIGHT_REGULAR);
            draw_text_weight(fb, x, top + LH_BODY_S, &value, 30.0, C_WHITE, WEIGHT_MEDIUM);
            x += text_width_px(&value, 30.0, WEIGHT_MEDIUM).max(text_width_px(i.label, 22.0, WEIGHT_REGULAR)) + 64;
        }
        y += row_h;
    }
    draw_prompts(fb, left, hints, &[(&[Pad::Cross], if line_on { "Hide playback stats" } else { "Show playback stats" }), (&[Pad::Circle], "Close")]);
    set_zoom(size);
}

/// The measurements in one line, top left, small enough to watch a film with.
pub fn render_stats(fb: &mut [u32], items: &[crate::info::Item]) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let size = zoom();
    set_zoom(100);
    const PX: f32 = 20.0;
    let widths: Vec<(usize, usize)> = items.iter().map(|i| (text_width_px(i.label, PX, WEIGHT_MEDIUM), text_width_px(&i.value, PX, WEIGHT_SEMIBOLD))).collect();
    let w = widths.iter().map(|w| w.0 + 8 + w.1 + 24).sum::<usize>() + 8;
    let (x, y, h) = (24usize, 20usize, 36usize);
    ov_rounded(fb, x, y, w, h, 10, 0x9900_0000);
    let mut at = x + 16;
    for (i, (a, b)) in items.iter().zip(widths) {
        draw_text_weight(fb, at, cap_top(y + h / 2, PX), i.label, PX, 0xFFA0_A0A8, WEIGHT_MEDIUM);
        draw_text_weight(fb, at + a + 8, cap_top(y + h / 2, PX), &i.value, PX, if i.bad { 0xFFFF_B340 } else { C_WHITE }, WEIGHT_SEMIBOLD);
        at += a + 8 + b + 24;
    }
    set_zoom(size);
}

/// PlayerClockOverlay: the time, and when the video ends, top right with the controls.
pub fn render_player_clock(fb: &mut [u32], now: &str, ends: &str) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let right = lw() - 60;
    let tw = text_width_px(now, 26.0, WEIGHT_SEMIBOLD);
    draw_text_shadow_weight(fb, right.saturating_sub(tw), 52, now, 26.0, 0xF5FF_FFFF, WEIGHT_SEMIBOLD, 2);
    let line = format!("Ends at {}", ends);
    let tw = text_width_px(&line, 20.0, WEIGHT_REGULAR);
    draw_text_shadow_weight(fb, right.saturating_sub(tw), 86, &line, 20.0, 0xC7FF_FFFF, WEIGHT_REGULAR, 1);
}

const NEXT_CARD_H: usize = 164;

/// From the bottom to the card: above the open controls, else in the corner.
fn next_card_bottom(controls: bool) -> usize {
    if controls { OSD_H + 12 } else { 60 }
}

/// Screen pixels from the bottom that subtitles keep free while the card is up.
pub fn next_card_clearance(controls: bool) -> usize {
    zp(next_card_bottom(controls) + NEXT_CARD_H + 16)
}

/// PostPlayOverlay.kt: the next episode, bottom right. With the controls away it has
/// the focus and Cross plays it; with them open Cross pauses, so Triangle does it.
pub fn render_next_card(fb: &mut [u32], images: &ImageStore, label: &str, picture: &str, status: &str, controls: bool, p: &Palette) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let (w, h, r) = (840usize.min(lw() - 104), NEXT_CARD_H, 28);
    let (x, y) = (lw() - 52 - w, lh().saturating_sub(next_card_bottom(controls) + h));
    ov_rounded(fb, x, y, w, h, r, 0xE319_1919);
    if controls {
        stroke_rounded(fb, x, y, w, h, r, 2, 0xFF3E_3E3E);
    } else {
        stroke_rounded(fb, x, y, w, h, r, 4, p.focus_ring);
    }
    // Picture, 112 x 64 dp.
    let (ix, iy, iw, ih) = (x + 20, y + 18, 224, 128);
    ov_rounded(fb, ix, iy, iw, ih, 18, 0xFF2A_2A2E);
    if let Some(t) = images.get(picture) {
        blit_cover(fb, t, ix, iy, iw, ih, 18, 0);
    }
    // The pill on the right: play, and the button for it.
    let pad = if controls { Pad::Triangle } else { Pad::Cross };
    let tw = text_width_px("Play", 24.0, WEIGHT_MEDIUM);
    let gw = pad_glyph_w(pad);
    let (pw, ph) = (20 + 22 + 6 + tw + 14 + gw + 20, 56);
    let (px, cy) = (x + w - 20 - pw, y + h / 2);
    stroke_rounded(fb, px, cy - ph / 2, pw, ph, ph / 2, 2, 0xFF47_4747);
    fill_triangle(fb, (px + 22) as i32, cy as i32 - 10, (px + 39) as i32, cy as i32, (px + 22) as i32, cy as i32 + 10, C_WHITE);
    draw_text_weight(fb, px + 48, cap_top(cy, 24.0), "Play", 24.0, C_WHITE, WEIGHT_MEDIUM);
    draw_pad_glyph(fb, pad, px + 48 + tw + 14, cy);
    let tx = ix + iw + 20;
    let room = px.saturating_sub(tx + 16);
    let lines = if status.is_empty() { 2 } else { 3 };
    let mut ty = cy - if lines == 2 { 32 } else { 48 };
    draw_text_weight(fb, tx, ty, "Next Episode", 22.0, 0xCCFF_FFFF, WEIGHT_MEDIUM);
    ty += 32;
    draw_text_weight(fb, tx, ty, &fit_text(label, 28.0, WEIGHT_SEMIBOLD, room), 28.0, C_WHITE, WEIGHT_SEMIBOLD);
    ty += 40;
    if !status.is_empty() {
        draw_text_weight(fb, tx, ty, &fit_text(status, 22.0, WEIGHT_REGULAR, room), 22.0, 0xC7FF_FFFF, WEIGHT_REGULAR);
    }
}

/// SkipIntroButton: bottom left, with the time it has left as a line below.
/// `cross`: Cross skips. With the controls open Cross pauses, so Triangle does it.
pub fn render_skip_button(fb: &mut [u32], label: &str, left: Option<f32>, cross: bool, p: &Palette) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    let pad = if cross { Pad::Cross } else { Pad::Triangle };
    let (h, r) = (dp(46.0), dp(12.0));
    let (x, y) = (84, if cross { lh() - dp(56.0) - h } else { lh() - OSD_H - 12 - h });
    let gw = pad_glyph_w(pad);
    let tw = text_width_px(label, FS_LABEL_L, WEIGHT_MEDIUM);
    let icon = dp(20.0);
    let w = dp(18.0) * 2 + icon + dp(8.0) + tw + dp(12.0) + gw;
    let (bg, ink) = if cross { (p.secondary, p.on_secondary) } else { (0xD91A_1A1D, C_WHITE) };
    ov_rounded(fb, x, y, w, h, r, bg);
    // SkipNext: a triangle against a bar.
    let (ix, iy, s) = ((x + dp(18.0)) as i32, (y + h / 2) as i32, dp(6.0) as i32);
    fill_triangle(fb, ix + 4, iy - s, ix + 4 + s * 17 / 12, iy, ix + 4, iy + s, ink);
    fill_rect(fb, (ix + 4 + s * 17 / 12) as usize, (iy - s) as usize, dp(2.0), (s * 2) as usize, ink);
    let tx = x + dp(18.0) + icon + dp(8.0);
    draw_text_weight(fb, tx, y + (h - LH_LABEL_L) / 2, label, FS_LABEL_L, ink, WEIGHT_MEDIUM);
    draw_pad_glyph(fb, pad, tx + tw + dp(12.0), y + h / 2);
    if let Some(f) = left {
        let bw = ((w - r * 2) as f32 * f.clamp(0.0, 1.0)) as usize;
        ov_rect(fb, x + r, y + h - 6, bw, 6, alpha(ink, 0xB0));
    }
}

fn place_text(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// ChaptersSidePanel.kt: the chapters of the file, from the right edge.
pub fn render_chapters(fb: &mut [u32], all: &[(i64, String)], pos_ms: i64, dur_ms: i64, focus: usize, p: &Palette) {
    if fb.len() < WIDTH * HEIGHT || all.is_empty() {
        return;
    }
    let size = zoom();
    set_zoom(size.min(125));
    let w = dp(520.0);
    let x0 = lw() - w;
    let r = dp(16.0);
    fill_rounded(fb, x0, 0, w + r, lh(), r, p.background_elevated);
    let (x, w) = (x0 + dp(24.0), w - dp(48.0));
    text(fb, x, dp(24.0), &format!("Chapters ({})", all.len()), FS_HEADLINE_M, p.text_primary, WEIGHT_SEMIBOLD);
    let top = dp(24.0) + LH_HEADLINE_M + dp(16.0);
    let bottom = lh() - dp(56.0);
    let (h, more, gap) = (dp(24.0) + LH_TITLE_M, dp(8.0) + LH_BODY_S, dp(8.0));
    let now = crate::extras::chapter_at(all, pos_ms);
    let visible = ((bottom - top).saturating_sub(more) + gap) / (h + gap);
    let first = panel_first(focus, all.len(), visible);
    let mut y = top;
    for (i, (start, title)) in all.iter().enumerate().skip(first).take(visible) {
        let here = i == now;
        let card_h = if here { h + more } else { h };
        let on = i == focus;
        fill_rounded(fb, x, y, w, card_h, dp(12.0), if on { p.focus_background } else { p.background_card });
        if on {
            stroke_rounded(fb, x, y, w, card_h, dp(12.0), dp(2.0), p.focus_ring);
        }
        let (tx, ty) = (x + dp(14.0), y + dp(12.0));
        if here {
            let (cx, cy) = ((tx + dp(14.0)) as i32, (ty + LH_TITLE_M / 2) as i32);
            fill_triangle(fb, cx - 9, cy - 13, cx + 13, cy, cx - 9, cy + 13, p.secondary);
        } else {
            text_center(fb, tx + dp(14.0), ty + (LH_TITLE_M - LH_LABEL_L) / 2, &format!("{}", i + 1), FS_LABEL_L, p.text_tertiary, WEIGHT_MEDIUM);
        }
        let time = place_text(*start);
        let time_w = text_width_px(&time, FS_BODY_M, WEIGHT_REGULAR);
        let end = x + w - dp(14.0);
        text_right(fb, end, ty + (LH_TITLE_M - LH_BODY_M) / 2, &time, FS_BODY_M, p.text_secondary, WEIGHT_REGULAR);
        let name_x = tx + dp(40.0);
        let name = if title.trim().is_empty() { format!("Chapter {}", i + 1) } else { String::from(title.trim()) };
        let ink = if here { p.secondary } else { p.text_primary };
        text(fb, name_x, ty, &truncate_fit(&name, FS_TITLE_M, WEIGHT_MEDIUM, end - time_w - dp(12.0) - name_x), FS_TITLE_M, ink, WEIGHT_MEDIUM);
        if here {
            let stop = all.get(i + 1).map_or(dur_ms, |c| c.0);
            let left = format!("{} left", place_text(stop - pos_ms));
            let lw = text_width_px(&left, FS_BODY_S, WEIGHT_REGULAR);
            let ly = ty + LH_TITLE_M + dp(8.0);
            text_right(fb, end, ly, &left, FS_BODY_S, p.text_tertiary, WEIGHT_REGULAR);
            let bw = end - lw - dp(10.0) - name_x;
            let part = ((pos_ms - start) as f32 / (stop - start).max(1) as f32).clamp(0.0, 1.0);
            fill_rounded(fb, name_x, ly + 12, bw, 8, 4, 0xFF4A_4A4E);
            let done = (bw as f32 * part) as usize;
            if done >= 8 {
                fill_rounded(fb, name_x, ly + 12, done, 8, 4, p.secondary);
            }
        }
        y += card_h + gap;
    }
    panel_more(fb, x, w, top, bottom, first, visible, all.len());
    draw_prompts(fb, x, lh() - dp(28.0), &[(&[Pad::Cross], "Go here"), (&[Pad::Circle], "Close")]);
    set_zoom(size);
}

/// PlayerOverlayScaffold: black from the left and the top over a light tint.
/// Written straight into the empty layer, so it costs next to nothing.
fn panel_scrim(fb: &mut [u32]) {
    let mut across = [0u32; WIDTH];
    for (x, a) in across.iter_mut().enumerate() {
        *a = 256 - (225 * (WIDTH - x) / WIDTH) as u32;
    }
    for y in 0..HEIGHT {
        // 0.6, 0.4, 0.2, 0 at 0, 30, 60 and 100 % of the height.
        let t = y as f32 / HEIGHT as f32;
        let a = if t < 0.3 { 0.6 - 0.667 * t } else if t < 0.6 { 0.4 - 0.667 * (t - 0.3) } else { 0.2 - 0.5 * (t - 0.6) };
        let through = ((1.0 - a) * 0.66 * 256.0) as u32;
        for (px, h) in fb[y * WIDTH..(y + 1) * WIDTH].iter_mut().zip(across.iter()) {
            *px = (255 - ((through * h) >> 8).min(255)) << 24;
        }
    }
}

fn panel_card(fb: &mut [u32], x: usize, y: usize, w: usize, h: usize, selected: bool, focused: bool, p: &Palette) {
    if selected {
        fill_rounded(fb, x, y, w, h, dp(12.0), p.secondary);
    }
    if focused {
        // On a card of the same colour the ring needs a gap to be seen.
        if selected {
            stroke_rounded(fb, x.saturating_sub(8), y.saturating_sub(8), w + 16, h + 16, dp(12.0) + 8, dp(2.0), p.focus_ring);
        } else {
            stroke_rounded(fb, x, y, w, h, dp(12.0), dp(2.0), p.focus_ring);
        }
    }
}

fn panel_badge(fb: &mut [u32], x: usize, cy: usize, label: &str, selected: bool, p: &Palette) -> usize {
    let w = text_width_px(label, FS_LABEL_S, WEIGHT_MEDIUM) + dp(12.0);
    let (bg, fg) = if selected { (p.on_secondary, p.secondary) } else { (0xFF3A_3A3A, C_WHITE) };
    fill_rounded(fb, x, cy - 15, w, 30, dp(6.0), bg);
    text(fb, x + dp(6.0), cy - 14, label, FS_LABEL_S, fg, WEIGHT_MEDIUM);
    w
}

/// Title, then minus, value and plus (StepperRow / AdjustmentSection).
fn panel_control(fb: &mut [u32], x: usize, y: usize, w: usize, title: &str, value: &str, focus: Option<bool>, p: &Palette) {
    draw_text_shadow_weight(fb, x, y, title, FS_LABEL_L, if focus.is_some() { C_WHITE } else { C_NEUTRAL_400 }, WEIGHT_MEDIUM, 1);
    let (by, bw, bh) = (y + 44, dp(48.0), dp(34.0));
    for plus in [false, true] {
        let bx = if plus { x + w - bw } else { x };
        let on = focus == Some(plus);
        fill_rounded(fb, bx, by, bw, bh, dp(12.0), if on { p.secondary } else { 0xFF2A_2A2A });
        let ink = if on { p.on_secondary } else { C_WHITE };
        let (cx, cy) = (bx + bw / 2, by + bh / 2);
        fill_rect(fb, cx - 12, cy - 2, 24, 4, ink);
        if plus {
            fill_rect(fb, cx - 2, cy - 12, 4, 24, ink);
        }
    }
    let room = w - 2 * bw - dp(12.0);
    let fit = truncate_fit(value, FS_BODY_M, WEIGHT_MEDIUM, room);
    let tw = text_width_px(&fit, FS_BODY_M, WEIGHT_MEDIUM);
    draw_text_shadow_weight(fb, x + (w - tw) / 2, by + 14, &fit, FS_BODY_M, C_WHITE, WEIGHT_MEDIUM, 1);
}

/// First row to draw so that the focused one is in view, with its neighbour.
fn panel_first(focus: usize, total: usize, visible: usize) -> usize {
    (focus + 2).saturating_sub(visible).min(total.saturating_sub(visible)).min(focus)
}

fn panel_more(fb: &mut [u32], x: usize, w: usize, top: usize, bottom: usize, first: usize, visible: usize, total: usize) {
    if total <= visible {
        return;
    }
    let h = bottom - top;
    let bar = (h * visible / total).max(40);
    let y = top + (h - bar) * first / (total - visible).max(1);
    ov_rounded(fb, x + w + 8, top, 4, h, 2, 0x33FF_FFFF);
    ov_rounded(fb, x + w + 8, y, 4, bar, 2, 0xCCFF_FFFF);
}

/// Audio & Subtitles (Square in the player). The layer must be empty.
pub fn render_track_panel(fb: &mut [u32], panel: &Panel, p: &Palette) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    panel_scrim(fb);
    let size = zoom();
    set_zoom(size.min(125));
    let left = dp(52.0);
    // Three columns that need 1756: narrower ones when everything is bigger.
    let room = (lw() - left - dp(20.0)).min(1756) as f32 / 1756.0;
    let dp = |v: f32| if v >= 200.0 { round_usize(v * SCALE * room) } else { dp(v) };
    // Tabs
    let mut x = left;
    let ty = 96;
    for tab in [Tab::Audio, Tab::Subtitles] {
        let label = if tab == Tab::Audio { "Audio" } else { "Subtitles" };
        let on = panel.tab == tab;
        let w = text_width_px(label, FS_HEADLINE_M, WEIGHT_SEMIBOLD);
        if on && panel.on_tabs {
            stroke_rounded(fb, x - 24, ty - 14, w + 48, 92, dp(12.0), dp(2.0), p.focus_ring);
        }
        draw_text_shadow_weight(fb, x, ty, label, FS_HEADLINE_M, if on { C_WHITE } else { C_NEUTRAL_600 }, WEIGHT_SEMIBOLD, 1);
        if on {
            fill_rounded(fb, x, ty + 64, w, 6, 3, p.secondary);
        }
        x += w + dp(36.0);
    }
    // Up here, so that the subtitle that shows the choice has the lower edge to itself.
    let on_style = !panel.on_tabs && panel.col == if panel.tab == Tab::Audio { 1 } else { 2 };
    let apply = if on_style { "Change" } else { "Select" };
    draw_prompts(fb, x, ty + 30, &[(&[Pad::L1, Pad::R1], "Switch"), (&[Pad::DpadV, Pad::DpadH], "Move"), (&[Pad::Cross], apply), (&[Pad::Circle], "Close")]);
    // While the place is chosen the subtitle can be anywhere: only that control stays, at the top.
    let placing = panel.placing();
    let top = 220usize;
    let bottom = lh() - 120;
    let head = |fb: &mut [u32], x: usize, s: &str| draw_text_shadow_weight(fb, x, top, s, FS_LABEL_L, C_NEUTRAL_400, WEIGHT_MEDIUM, 1);
    let list_y = top + 52;
    let in_col = |c: usize| !panel.on_tabs && panel.col == c;

    let (cx, cw, control_col) = match panel.tab {
        Tab::Audio => {
            let w = dp(444.0);
            head(fb, left, "Tracks");
            let (h, gap) = (dp(74.0), dp(6.0));
            let visible = (bottom - list_y + gap) / (h + gap);
            let first = panel_first(panel.audio_row, panel.audio.len(), visible);
            for (i, t) in panel.audio.iter().enumerate().skip(first).take(visible) {
                let y = list_y + (i - first) * (h + gap);
                let sel = t.id == panel.audio_sel;
                panel_card(fb, left, y, w, h, sel, in_col(0) && i == panel.audio_row, p);
                let (c1, c2) = if sel { (p.on_secondary, p.on_secondary) } else { (C_WHITE, C_NEUTRAL_400) };
                let tw = w - dp(12.0) * 2 - if sel { dp(32.0) } else { 0 };
                let lang = if t.lang.is_empty() { "Unknown" } else { t.lang.as_str() };
                let tx = left + dp(12.0);
                text(fb, tx, y + 14, &truncate_fit(lang, FS_TITLE_M, WEIGHT_MEDIUM, tw), FS_TITLE_M, c1, WEIGHT_MEDIUM);
                text(fb, tx, y + 62, &truncate_fit(&t.meta, FS_BODY_S, WEIGHT_REGULAR, tw), FS_BODY_S, c1, WEIGHT_REGULAR);
                text(fb, tx, y + 98, &truncate_fit(&t.title, FS_BODY_S, WEIGHT_REGULAR, tw), FS_BODY_S, c2, WEIGHT_REGULAR);
                if sel {
                    draw_icon(fb, 9, left + w - dp(24.0), y + h / 2, 26, p.on_secondary);
                }
            }
            panel_more(fb, left, w, list_y, bottom, first, visible, panel.audio.len());
            (left + w + dp(40.0), dp(268.0), 1)
        }
        Tab::Subtitles => {
            let w = dp(200.0);
            if !placing {
                head(fb, left, "Languages");
            }
            let langs = if placing { &[][..] } else { &panel.langs[..] };
            let (h, gap) = (dp(40.0), dp(4.0));
            let visible = (bottom - list_y + gap) / (h + gap);
            let first = panel_first(panel.lang_row, langs.len(), visible);
            let playing = panel.subs.iter().find(|t| t.id == panel.sub_sel).map(|t| t.lang.as_str());
            for (i, l) in langs.iter().enumerate().skip(first).take(visible) {
                let y = list_y + (i - first) * (h + gap);
                let sel = if i == 0 { playing.is_none() } else { playing == Some(l.name.as_str()) };
                let here = i == panel.lang_row;
                if here && !sel && panel.col > 0 {
                    // Whose tracks the next column shows.
                    ov_rounded(fb, left, y, w, h, dp(12.0), 0x33FF_FFFF);
                }
                panel_card(fb, left, y, w, h, sel, in_col(0) && here, p);
                let ink = if sel { p.on_secondary } else { C_WHITE };
                let name = if l.name.is_empty() { "Unknown" } else { l.name.as_str() };
                text(fb, left + dp(10.0), y + 16, &truncate_fit(name, FS_BODY_L, WEIGHT_REGULAR, w - dp(60.0)), FS_BODY_L, ink, WEIGHT_REGULAR);
                if l.count > 1 {
                    let n = format!("{}", l.count);
                    let bw = text_width_px(&n, FS_LABEL_S, WEIGHT_MEDIUM) + dp(12.0);
                    panel_badge(fb, left + w - dp(10.0) - bw, y + h / 2, &n, sel, p);
                }
            }
            panel_more(fb, left, w, list_y, bottom, first, visible, langs.len());
            if panel.looking && !placing {
                draw_text_shadow_weight(fb, left, bottom + 12, "Asking your add-ons\u{2026}", FS_BODY_S, C_NEUTRAL_400, WEIGHT_REGULAR, 1);
            }
            let x = left + w + dp(24.0);
            let w = dp(300.0);
            let mut options = panel.options();
            if placing {
                options.clear();
            }
            if !options.is_empty() {
                head(fb, x, "Subtitles");
            }
            let (h, gap) = (dp(48.0), dp(6.0));
            let visible = (bottom - list_y + gap) / (h + gap);
            let first = panel_first(panel.sub_row, options.len(), visible);
            for (i, t) in options.iter().enumerate().skip(first).take(visible) {
                let y = list_y + (i - first) * (h + gap);
                let sel = t.id == panel.sub_sel;
                panel_card(fb, x, y, w, h, sel, in_col(1) && i == panel.sub_row, p);
                let ink = if sel { p.on_secondary } else { C_WHITE };
                let name = if !t.title.is_empty() { t.title.as_str() } else if !t.lang.is_empty() { t.lang.as_str() } else { "Subtitles" };
                let mut bx = x + w - dp(12.0) - if sel { dp(26.0) } else { 0 };
                let synced = sel && panel.sync == Some(crate::autosync::State::Synced);
                for label in [if t.forced { "Forced" } else { "" }, if synced { "Auto synced" } else { t.badge }] {
                    if !label.is_empty() {
                        bx -= text_width_px(label, FS_LABEL_S, WEIGHT_MEDIUM) + dp(12.0);
                        panel_badge(fb, bx, y + h / 2, label, sel, p);
                        bx -= dp(6.0);
                    }
                }
                let tx = x + dp(12.0);
                text(fb, tx, y + 24, &truncate_fit(name, FS_BODY_L, WEIGHT_REGULAR, bx.saturating_sub(tx + 8)), FS_BODY_L, ink, WEIGHT_REGULAR);
                if sel {
                    draw_icon(fb, 9, x + w - dp(22.0), y + h / 2, 24, p.on_secondary);
                }
            }
            panel_more(fb, x, w, list_y, bottom, first, visible, options.len());
            (x + w + dp(32.0), dp(240.0), 2)
        }
    };
    if panel.tab == Tab::Audio || panel.sub_sel >= 0 || panel.col == 2 {
        head(fb, cx, if panel.tab == Tab::Audio { "Output" } else { "Style" });
        let mut y = list_y + 14;
        // The focused one is always in view.
        let mut controls = panel.controls();
        let chosen = controls.get(panel.control_row).copied();
        if placing {
            controls.retain(|c| Some(*c) == chosen);
        }
        // Room below for the subtitle that shows the choice.
        let fit = ((lh() - if panel.tab == Tab::Subtitles { 200 } else { 90 } - y) / 140).max(1);
        let skip = if panel.tab == Tab::Subtitles && !placing { (panel.control_row + 1).saturating_sub(fit) } else { 0 };
        if panel.tab == Tab::Subtitles {
            panel_more(fb, cx, cw, list_y, bottom, skip, fit, controls.len());
        }
        for c in controls.iter().skip(skip).take(if panel.tab == Tab::Subtitles { fit } else { controls.len() }) {
            let focus = if in_col(control_col) && Some(*c) == chosen { Some(panel.plus) } else { None };
            panel_control(fb, cx, y, cw, c.title(), &panel.value(*c), focus, p);
            y += 132;
            for line in wrap_lines(panel.help(*c), FS_BODY_S, WEIGHT_REGULAR, cw, 3) {
                draw_text_shadow_weight(fb, cx, y - 6, &line, FS_BODY_S, C_NEUTRAL_400, WEIGHT_REGULAR, 1);
                y += 34;
            }
            y += 8;
        }
        if panel.tab == Tab::Subtitles && panel.picture() {
            for line in wrap_lines("These subtitles are pictures, so their look is fixed. Others can be changed.", FS_BODY_S, WEIGHT_REGULAR, cw, 3) {
                draw_text_shadow_weight(fb, cx, y, &line, FS_BODY_S, C_NEUTRAL_400, WEIGHT_REGULAR, 1);
                y += 34;
            }
        }
    }
    if let Some(state) = panel.sync.filter(|_| panel.tab == Tab::Subtitles && !placing) {
        sync_status(fb, left, lh() - 84, state, panel.clock);
    }
    set_zoom(size);
}

/// AutoSyncStatusIndicator()
fn sync_status(fb: &mut [u32], x: usize, y: usize, state: crate::autosync::State, clock: u32) {
    use crate::autosync::State;
    let (sign, color) = match state {
        State::Working => ("", 0xFFFF_B74D),
        State::Synced => ("", 0xFF4C_AF50),
        State::NotNeeded => ("\u{2192}", C_NEUTRAL_400),
        State::NoFit => ("!", 0xFFAB_47BC),
        State::NoReference => ("\u{2013}", C_NEUTRAL_400),
        State::Failed => ("\u{d7}", 0xFFCF_6679),
    };
    let d = dp(24.0);
    let (cx, cy) = (x + d / 2, y + 30);
    if state == State::Working {
        draw_spinner(fb, cx, cy, d, clock, color);
    } else {
        ov_rounded(fb, x, cy - d / 2, d, d, d / 2, 0x3300_0000 | color & 0xFF_FFFF);
    }
    if state == State::Synced {
        draw_icon(fb, 9, cx, cy, dp(15.0), color);
    } else if !sign.is_empty() {
        let w = text_width_px(sign, FS_BODY_L, WEIGHT_SEMIBOLD);
        text(fb, cx - w / 2, cy - 17, sign, FS_BODY_L, color, WEIGHT_SEMIBOLD);
    }
    let tx = x + d + dp(10.0);
    draw_text_shadow_weight(fb, tx, y, "Auto Sync Status", FS_LABEL_S, C_NEUTRAL_400, WEIGHT_MEDIUM, 1);
    draw_text_shadow_weight(fb, tx, y + 28, state.label(), FS_BODY_S, color, WEIGHT_SEMIBOLD, 1);
}

/// Convenience subtitle cue lookup helper for external sidecar cues (used by main).
pub fn pick_cue<'a>(cues: &'a [SubtitleCue], pos_ms: u64) -> Option<&'a str> {
    crate::subtitles::active_cue(cues, pos_ms).map(|c| c.text.as_str())
}
