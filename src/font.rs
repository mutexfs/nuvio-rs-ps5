//! Crisp TrueType (Inter) text renderer backed by the shared C/PS5 stb_truetype module.
//! Works identically in host-check (C object linked by build.rs) and on PS5 (pkg build).

use alloc::vec::Vec;
use core::ffi::{c_int, c_void};

use crate::gfx::{zoom, zp, HEIGHT, WIDTH};

/// Sizes and places are canvas units; the letters are made at their real size.
fn zf(px: f32) -> f32 {
    px * zoom() as f32 / 100.0
}

/// Screen to canvas, rounded up so that text always fits the room it asked for.
fn back(v: usize) -> usize {
    let z = zoom();
    if z == 100 { v } else { (v * 100 + z - 1) / z }
}

extern "C" {
    fn nuvio_font_draw_ex(
        fb: *mut u32,
        fb_w: c_int,
        fb_h: c_int,
        x: c_int,
        y: c_int,
        utf8: *const u8,
        px: f32,
        color: u32,
        weight: c_int,
        max_width: c_int,
        align: c_int,
        shadow_px: c_int,
        shadow_color: u32,
    ) -> c_int;
    fn nuvio_font_width_px(utf8: *const u8, px: f32, weight: c_int) -> c_int;
    fn nuvio_font_line_height_px(px: f32) -> c_int;
    fn nuvio_font_has(cp: c_int, weight: c_int) -> c_int;
    fn nuvio_font_set_own(data: *const u8, len: usize) -> c_int;
    fn nuvio_font_use_own(on: c_int);
}

pub const WEIGHT_REGULAR: i32 = 400;
pub const WEIGHT_MEDIUM: i32 = 500;
pub const WEIGHT_SEMIBOLD: i32 = 600;
pub const WEIGHT_BOLD: i32 = 700;

#[inline]
fn with_cstr<R>(text: &str, f: impl FnOnce(*const u8) -> R) -> R {
    let bytes = text.as_bytes();
    if bytes.len() < 512 {
        let mut buf = [0u8; 512];
        buf[..bytes.len()].copy_from_slice(bytes);
        buf[bytes.len()] = 0;
        f(buf.as_ptr())
    } else {
        let mut v = Vec::with_capacity(bytes.len() + 1);
        v.extend_from_slice(bytes);
        v.push(0);
        f(v.as_ptr())
    }
}

/// The file the letters of the user's own font are read from.
static mut OWN: Vec<u8> = Vec::new();

/// A font file for the subtitles; empty means the built-in one. False when it cannot be used.
#[allow(static_mut_refs)]
pub fn set_own(file: Vec<u8>) -> bool {
    unsafe {
        nuvio_font_set_own(core::ptr::null(), 0);
        OWN = file;
        if OWN.is_empty() {
            return true;
        }
        let ok = nuvio_font_set_own(OWN.as_ptr(), OWN.len()) != 0;
        if !ok {
            OWN = Vec::new();
        }
        ok
    }
}

/// Another font than Nuvio's is in use for subtitles.
#[allow(static_mut_refs)]
pub fn has_own() -> bool {
    unsafe { !OWN.is_empty() }
}

/// While on, text is written in the user's own font. Only subtitles do that.
pub fn use_own(on: bool) {
    unsafe { nuvio_font_use_own(on as c_int) }
}

/// False when it would only be a box.
pub fn has(c: char) -> bool {
    unsafe { nuvio_font_has(c as c_int, WEIGHT_REGULAR) != 0 }
}

/// Width in pixels of the widest line at `px`.
pub fn text_width_px(text: &str, px: f32, weight: i32) -> usize {
    with_cstr(text, |p| unsafe {
        let w = nuvio_font_width_px(p, zf(px), weight as c_int);
        if w > 0 { back(w as usize) } else { 0 }
    })
}

pub fn line_height_px(px: f32) -> usize {
    unsafe {
        let h = nuvio_font_line_height_px(zf(px));
        if h > 0 { back(h as usize) } else { px as usize + 2 }
    }
}

/// Draw text at top-left (x,y), no wrapping, alignment relative to x itself.
pub fn draw_text_px(fb: &mut [u32], x: usize, y: usize, text: &str, px: f32, color: u32) {
    draw_text_weight(fb, x, y, text, px, color, WEIGHT_REGULAR);
}

pub fn draw_text_weight(fb: &mut [u32], x: usize, y: usize, text: &str, px: f32, color: u32, weight: i32) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    with_cstr(text, |p| unsafe {
        let _ = nuvio_font_draw_ex(
            fb.as_mut_ptr(),
            WIDTH as c_int,
            HEIGHT as c_int,
            zp(x) as c_int,
            zp(y) as c_int,
            p,
            zf(px),
            color,
            weight as c_int,
            0,
            0,
            0,
            0,
        );
    });
}

/// One line in real pixels, for subtitles: may start outside, and the layer may be lower than the screen.
pub fn draw_line_at(fb: &mut [u32], rows: usize, x: i32, y: i32, text: &str, px: f32, color: u32, weight: i32) {
    if fb.len() < WIDTH * rows || color >> 24 == 0 {
        return;
    }
    with_cstr(text, |p| unsafe {
        let _ = nuvio_font_draw_ex(fb.as_mut_ptr(), WIDTH as c_int, rows as c_int, x, y, p, px, color, weight as c_int, 0, 0, 0, 0);
    });
}

/// Draw with a soft drop shadow (Netflix subtitle default: 2 px).
pub fn draw_text_shadow_px(fb: &mut [u32], x: usize, y: usize, text: &str, px: f32, color: u32, shadow_px: usize) {
    draw_text_shadow_weight(fb, x, y, text, px, color, WEIGHT_REGULAR, shadow_px);
}

pub fn draw_text_shadow_weight(
    fb: &mut [u32],
    x: usize,
    y: usize,
    text: &str,
    px: f32,
    color: u32,
    weight: i32,
    shadow_px: usize,
) {
    if fb.len() < WIDTH * HEIGHT {
        return;
    }
    with_cstr(text, |p| unsafe {
        let _ = nuvio_font_draw_ex(
            fb.as_mut_ptr(),
            WIDTH as c_int,
            HEIGHT as c_int,
            zp(x) as c_int,
            zp(y) as c_int,
            p,
            zf(px),
            color,
            weight as c_int,
            0,
            0,
            zp(shadow_px) as c_int,
            0xCC00_0000,
        );
    });
}

/// Draw wrapped text within max_width. align: 0 left, 1 center, 2 right. Returns block height.
pub fn draw_text_wrapped(
    fb: &mut [u32],
    x: usize,
    y: usize,
    text: &str,
    px: f32,
    color: u32,
    weight: i32,
    max_width: usize,
    align: i32,
    shadow_px: usize,
) -> usize {
    if fb.len() < WIDTH * HEIGHT {
        return 0;
    }
    with_cstr(text, |p| unsafe {
        let h = nuvio_font_draw_ex(
            fb.as_mut_ptr(),
            WIDTH as c_int,
            HEIGHT as c_int,
            zp(x) as c_int,
            zp(y) as c_int,
            p,
            zf(px),
            color,
            weight as c_int,
            zp(max_width) as c_int,
            align as c_int,
            zp(shadow_px) as c_int,
            0xCC00_0000,
        );
        if h > 0 { back(h as usize) } else { 0 }
    })
}

/// Backwards-compatible aliases (scale = old 8 px bitmap unit).
pub fn draw_text(fb: &mut [u32], x: usize, y: usize, text: &str, scale: usize, color: u32) {
    draw_text_px(fb, x, y, text, (16 * scale) as f32, color);
}

pub fn draw_text_shadow(
    fb: &mut [u32],
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
    color: u32,
    shadow_px: usize,
) {
    draw_text_shadow_px(fb, x, y, text, (16 * scale) as f32, color, shadow_px);
}

pub fn text_width(text: &str, scale: usize) -> usize {
    text_width_px(text, (16 * scale) as f32, WEIGHT_REGULAR)
}

#[allow(dead_code)]
pub fn _assert_ffi_link() -> *const c_void {
    core::ptr::null()
}
