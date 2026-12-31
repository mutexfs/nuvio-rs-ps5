//! Menus drawn by the GPU at the resolution of the screen.
//!
//! The drawing functions in gfx.rs and font.rs stay the only description of a
//! screen. While a recording is open they add a quad here instead of writing
//! pixels, and pkg/nuvio_ui_gpu.c hands the finished list to EVO's ui_sdf
//! shader. When anything does not fit, the caller draws that frame the old way.
#![allow(static_mut_refs)]

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_int;

use crate::gfx::{HEIGHT, WIDTH};
use crate::image::Texture;

type GlyphSink = extern "C" fn(c_int, c_int, c_int, f32, f32, f32, u32);

extern "C" {
    /// Width of the screen in pixels, 0 when the GPU path cannot be used.
    fn nuvio_ui_init() -> c_int;
    /// Memory of one glyph page (PAGE x PAGE bytes) that the shader reads.
    fn nuvio_ui_page(page: c_int) -> *mut u8;
    fn nuvio_ui_page_flush(page: c_int, y: c_int, h: c_int);
    /// Keeps a picture for the frame being recorded; copies it on first use.
    /// Pixels may be null to ask for one that is already there. 0 when there is no room.
    fn nuvio_ui_texture(id: u32, argb: *const u32, w: c_int, h: c_int, white: c_int) -> c_int;
    fn nuvio_ui_present(quads: *const Quad, n: c_int) -> c_int;
    /// The CPU draws this frame.
    fn nuvio_ui_skip();

    fn nuvio_font_set_sink(sink: Option<GlyphSink>);
    fn nuvio_font_glyph(font: c_int, glyph: c_int, px: f32, shift: f32, w: *mut c_int, h: *mut c_int, xoff: *mut c_int, yoff: *mut c_int) -> *mut u8;
    fn nuvio_font_glyph_free(p: *mut u8);
}

pub const PAGE: usize = 2048;
const PAGES: usize = 4;
/// The GPU may still read what was used this many frames ago.
const IN_FLIGHT: u32 = 4;
/// Vertices for this many fit in one frame's share of the transient ring.
const MAX_QUADS: usize = 40_000;

const BOX: f32 = 0.0;
const GLYPH: f32 = 1.0;
const IMAGE: f32 = 3.0;
const LINE: f32 = 4.0;

/// Picture numbers: bit 31 for generated ones, bit 30 for white copies of icons.
const MADE: u32 = 0x8000_0000;
const WHITE: u32 = 0x4000_0000;

/// One shape: the 96 bytes the shader reads, then what nuvio_ui_gpu.c needs.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Quad {
    pub rect: [f32; 4],
    pub top: [f32; 4],
    pub bottom: [f32; 4],
    pub border: [f32; 4],
    pub params: [f32; 4],
    pub extra: [f32; 4],
    /// Left, top, right, bottom.
    pub clip: [f32; 4],
    pub tex: u32,
    /// Which filling of the glyph page this belongs to.
    pub filled: u32,
    pub pad: [u32; 2],
}

#[derive(Clone, Copy)]
struct Glyph {
    page: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    xoff: i32,
    yoff: i32,
}

struct Page {
    mem: *mut u8,
    x: usize,
    y: usize,
    row: usize,
    used: u32,
    filled: u32,
}

struct Rec {
    quads: Vec<Quad>,
    /// Length of the last recording, without what again() put on top.
    base: usize,
    clip: [f32; 4],
    scale: f32,
    frame: u32,
    pages: Vec<Page>,
    page: usize,
    glyphs: BTreeMap<u64, Glyph>,
    failed: bool,
}

static mut ON: bool = false;
static mut DEAD: bool = false;
static mut SHOWN: bool = false;
static mut REC: Option<Box<Rec>> = None;

const NO_CLIP: [f32; 4] = [0.0, 0.0, WIDTH as f32, HEIGHT as f32];

fn rec() -> &'static mut Rec {
    unsafe { REC.as_mut().expect("gpu_ui") }
}

/// True while drawing calls are recorded instead of painted.
#[inline]
pub fn on() -> bool {
    unsafe { ON }
}

/// True when the picture on the screen came from here.
pub fn shown() -> bool {
    unsafe { SHOWN }
}

/// The menus on the screen have more pixels than 1080p.
pub fn in_4k() -> bool {
    unsafe { SHOWN && REC.as_ref().map_or(false, |r| r.scale > 1.0) }
}

/// Something else was put on the screen.
pub fn forget() {
    unsafe { SHOWN = false }
}

fn open() -> bool {
    unsafe {
        if DEAD {
            return false;
        }
        if REC.is_none() {
            let width = nuvio_ui_init();
            if width <= 0 {
                DEAD = true;
                return false;
            }
            let pages = (0..PAGES).map(|i| Page { mem: nuvio_ui_page(i as c_int), x: 1, y: 1, row: 0, used: 0, filled: 0 }).collect();
            REC = Some(Box::new(Rec {
                quads: Vec::with_capacity(4096),
                base: 0,
                clip: NO_CLIP,
                scale: width as f32 / WIDTH as f32,
                frame: IN_FLIGHT + 1,
                pages,
                page: 0,
                glyphs: BTreeMap::new(),
                failed: false,
            }));
        }
        true
    }
}

/// Records what paint draws and shows it. False: nothing was shown, draw it with the CPU.
pub fn draw(paint: &mut dyn FnMut()) -> bool {
    if !open() {
        return false;
    }
    let r = rec();
    r.quads.clear();
    r.clip = NO_CLIP;
    r.failed = false;
    record(paint);
    let r = rec();
    r.base = r.quads.len();
    present()
}

/// Shows the last recording once more, with something on top.
pub fn again(on_top: &mut dyn FnMut()) -> bool {
    if !shown() || !open() {
        return false;
    }
    let r = rec();
    r.quads.truncate(r.base);
    for p in r.pages.iter_mut().filter(|p| p.used + 1 == r.frame) {
        p.used = r.frame;
    }
    record(on_top);
    present()
}

fn record(paint: &mut dyn FnMut()) {
    unsafe {
        ON = true;
        nuvio_font_set_sink(Some(glyph_sink));
        paint();
        nuvio_font_set_sink(None);
        ON = false;
    }
}

fn present() -> bool {
    let r = rec();
    unsafe {
        SHOWN = false;
        r.frame += 1;
        if r.failed || r.quads.is_empty() || r.quads.len() > MAX_QUADS {
            nuvio_ui_skip();
            return false;
        }
        if nuvio_ui_present(r.quads.as_ptr(), r.quads.len() as c_int) != 0 {
            DEAD = true;
            return false;
        }
        SHOWN = true;
    }
    true
}

// ---------------------------------------------------------------------------
// Shapes. All positions are in the 1920 x 1080 of gfx.rs.
// ---------------------------------------------------------------------------

fn rgba(color: u32, a: f32) -> [f32; 4] {
    let c = |s: u32| ((color >> s) & 0xFF) as f32 / 255.0;
    [c(16), c(8), c(0), a]
}

fn alpha_of(color: u32) -> f32 {
    (color >> 24) as f32 / 255.0
}

fn push(q: Quad) {
    let r = rec();
    let [x, y, w, h] = q.rect;
    let c = r.clip;
    // Also drops the huge numbers that a negative place becomes as usize.
    if !(w > 0.0 && h > 0.0) || x >= c[2] || y >= c[3] || x + w <= c[0] || y + h <= c[1] {
        return;
    }
    r.quads.push(Quad { clip: c, ..q });
}

fn quad(rect: [f32; 4], top: [f32; 4], bottom: [f32; 4], params: [f32; 4], extra: [f32; 4]) -> Quad {
    Quad { rect, top, bottom, border: top, params, extra, clip: NO_CLIP, tex: 0, filled: 0, pad: [0; 2] }
}

fn rect_of(x: usize, y: usize, w: usize, h: usize) -> [f32; 4] {
    [x as f32, y as f32, w.min(2 * WIDTH) as f32, h.min(2 * WIDTH) as f32]
}

/// A box with round corners in one colour.
pub fn fill(x: usize, y: usize, w: usize, h: usize, r: usize, color: u32, a: f32) {
    let c = rgba(color, a);
    push(quad(rect_of(x, y, w, h), c, c, [r as f32, 0.0, 0.0, BOX], [0.0; 4]));
}

/// The outline of a box, t wide, inside its edge.
pub fn stroke(x: usize, y: usize, w: usize, h: usize, r: usize, t: usize, color: u32) {
    let c = rgba(color, 0.0);
    push(Quad { border: rgba(color, 1.0), ..quad(rect_of(x, y, w, h), c, c, [r as f32, t as f32, 0.0, BOX], [0.0; 4]) });
}

/// A round box that goes from c0 at the top to c1 at the bottom.
pub fn fill_down(x: usize, y: usize, w: usize, h: usize, r: usize, c0: u32, c1: u32) {
    push(quad(rect_of(x, y, w, h), rgba(c0, 1.0), rgba(c1, 1.0), [r as f32, 0.0, 0.0, BOX], [0.0; 4]));
}

pub fn dot(cx: f32, cy: f32, r: f32, color: u32) {
    let c = rgba(color, 1.0);
    push(quad([cx - r, cy - r, 2.0 * r, 2.0 * r], c, c, [r, 0.0, 0.0, BOX], [0.0; 4]));
}

/// One colour whose alpha (0 to 255) goes from a0 to a1, to the right or down.
pub fn fade(rect: [f32; 4], color: u32, a0: f32, a1: f32, right: bool) {
    if a0 <= 0.0 && a1 <= 0.0 {
        return;
    }
    // Pieces of one gradient have to meet on a pixel.
    let s = rec().scale;
    let snap = |v: f32| ((v * s + 0.5) as i32) as f32 / s;
    let (x0, y0) = (snap(rect[0]), snap(rect[1]));
    let (x1, y1) = (snap(rect[0] + rect[2]), snap(rect[1] + rect[3]));
    let dir = if right { 1.0 } else { 0.0 };
    push(quad([x0, y0, x1 - x0, y1 - y0], rgba(color, a0 / 255.0), rgba(color, a1 / 255.0), [0.0, 0.0, 0.0, BOX], [0.0, dir, 0.0, 0.0]));
}

/// A line with round ends, r to each side.
pub fn line(x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: u32) {
    let c = rgba(color, 1.0);
    let (l, t) = (x0.min(x1) - r, y0.min(y1) - r);
    let rect = [l, t, x0.max(x1) + r - l, y0.max(y1) + r - t];
    push(quad(rect, c, c, [0.0, 2.0 * r, 0.0, LINE], [x0, y0, x1, y1]));
}

/// Any shape from its signed distance: drawn once per look, then kept with the glyphs.
pub fn mask(cx: i32, cy: i32, ext: usize, color: u32, dist: &dyn Fn(f32, f32) -> f32) {
    let s = rec().scale;
    let n = (2.0 * ext as f32 * s) as usize;
    let mut cover = Vec::with_capacity(n * n);
    let mut key = 0xCBF2_9CE4_8422_2325u64 ^ n as u64;
    for row in 0..n {
        for col in 0..n {
            let at = |i: usize| (i as f32 + 0.5) / s - ext as f32;
            let c = ((0.5 - dist(at(col), at(row)) * s).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            key = (key ^ c as u64).wrapping_mul(0x0000_0100_0000_01B3);
            cover.push(c);
        }
    }
    let key = key | 1 << 63;
    let g = match find(key) {
        Some(g) => g,
        None => match keep(key, &cover, n, n, 0, 0) {
            Some(g) => g,
            None => return,
        },
    };
    let (x, y) = (((cx - ext as i32) as f32 * s) as i32, ((cy - ext as i32) as f32 * s) as i32);
    put_glyph(&g, x, y, color);
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

fn picture(id: u32, argb: *const u32, w: u32, h: u32, white: bool) -> bool {
    let ok = unsafe { nuvio_ui_texture(id, argb, w as c_int, h as c_int, white as c_int) != 0 };
    if !ok {
        rec().failed = true;
    }
    ok
}

/// Part uv (in pixels: left, top, right, bottom) of a picture, times light (0 to 1).
pub fn image(tex: &Texture, rect: [f32; 4], uv: [f32; 4], r: usize, light: f32) {
    if picture(tex.id, tex.pixels.as_ptr(), tex.w, tex.h, false) {
        let c = [light, light, light, 1.0];
        let (w, h) = (tex.w as f32, tex.h as f32);
        push(Quad { tex: tex.id, ..quad(rect, c, c, [r as f32, 0.0, 0.0, IMAGE], [uv[0] / w, uv[1] / h, uv[2] / w, uv[3] / h]) });
    }
}

/// The shape of an icon in one colour.
pub fn icon(tex: &Texture, rect: [f32; 4], color: u32) {
    let id = tex.id | WHITE;
    if picture(id, tex.pixels.as_ptr(), tex.w, tex.h, true) {
        let c = rgba(color, alpha_of(color));
        push(Quad { tex: id, ..quad(rect, c, c, [0.0, 0.0, 0.0, IMAGE], [0.0, 0.0, 1.0, 1.0]) });
    }
}

/// A picture that is worked out: at(x, y) gives the colour for 0 to 1 across and down.
pub fn made(key: u32, w: usize, h: usize, rect: [f32; 4], r: usize, at: &dyn Fn(f32, f32) -> u32) {
    let id = key | MADE;
    let there = unsafe { nuvio_ui_texture(id, core::ptr::null(), 0, 0, 0) != 0 };
    if !there {
        let mut px = vec![0u32; w * h];
        for (i, p) in px.iter_mut().enumerate() {
            *p = 0xFF00_0000 | at(((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32);
        }
        if !picture(id, px.as_ptr(), w as u32, h as u32, false) {
            return;
        }
    }
    push(Quad { tex: id, ..quad(rect, [1.0; 4], [1.0; 4], [r as f32, 0.0, 0.0, IMAGE], [0.0, 0.0, 1.0, 1.0]) });
}

// ---------------------------------------------------------------------------
// Glyphs
// ---------------------------------------------------------------------------

fn find(key: u64) -> Option<Glyph> {
    let r = rec();
    let g = *r.glyphs.get(&key)?;
    r.pages[g.page].used = r.frame;
    Some(g)
}

/// Puts a drawn glyph in a page. When all are full, one that the GPU is done with starts over.
fn keep(key: u64, cover: &[u8], w: usize, h: usize, xoff: i32, yoff: i32) -> Option<Glyph> {
    let r = rec();
    if w + 2 > PAGE || h + 2 > PAGE {
        r.failed = true;
        return None;
    }
    for turn in 0..=PAGES {
        let frame = r.frame;
        let p = &mut r.pages[r.page];
        if p.x + w + 1 > PAGE {
            p.x = 1;
            p.y += p.row + 1;
            p.row = 0;
        }
        if p.y + h + 1 <= PAGE {
            let g = Glyph { page: r.page, x: p.x, y: p.y, w, h, xoff, yoff };
            for row in 0..h {
                unsafe { core::ptr::copy_nonoverlapping(cover[row * w..].as_ptr(), p.mem.add((g.y + row) * PAGE + g.x), w) };
            }
            unsafe { nuvio_ui_page_flush(g.page as c_int, g.y as c_int, h as c_int) };
            p.x += w + 1;
            p.row = p.row.max(h);
            p.used = frame;
            r.glyphs.insert(key, g);
            return Some(g);
        }
        if turn == PAGES {
            break;
        }
        r.page = (r.page + 1) % PAGES;
        let page = r.page;
        let p = &mut r.pages[page];
        if p.used + IN_FLIGHT < frame {
            unsafe {
                core::ptr::write_bytes(p.mem, 0, PAGE * PAGE);
                nuvio_ui_page_flush(page as c_int, 0, PAGE as c_int);
            }
            *p = Page { mem: p.mem, x: 1, y: 1, row: 0, used: frame, filled: p.filled + 1 };
            r.glyphs.retain(|_, g| g.page != page);
        }
    }
    r.failed = true;
    None
}

/// x and y in pixels of the screen, so that a glyph is copied one to one.
fn put_glyph(g: &Glyph, x: i32, y: i32, color: u32) {
    let r = rec();
    let s = r.scale;
    let c = rgba(color, alpha_of(color));
    let uv = |v: usize| v as f32 / PAGE as f32;
    let q = quad(
        [x as f32 / s, y as f32 / s, g.w as f32 / s, g.h as f32 / s],
        c,
        c,
        // The page holds coverage, not distance: with this range the shader gives it back as it is.
        [0.5 / s, 0.0, (g.page + 1) as f32, GLYPH],
        [uv(g.x), uv(g.y), uv(g.x + g.w), uv(g.y + g.h)],
    );
    push(Quad { filled: r.pages[g.page].filled, ..q });
}

extern "C" fn glyph_sink(font: c_int, glyph: c_int, joined: c_int, pen: f32, baseline: f32, px: f32, color: u32) {
    let s = rec().scale;
    // Joined letters are kept in eight places between two pixels, all others in one.
    let (x, eighths) = if joined != 0 {
        let at = (pen * s * 8.0 + 0.5) as i32;
        (at >> 3, at & 7)
    } else {
        ((pen * s + 0.5) as i32, 0)
    };
    let key = (eighths as u64) << 52 | (font as u64) << 48 | (glyph as u64) << 24 | (px * s * 8.0 + 0.5) as u64;
    let g = match find(key) {
        Some(g) => g,
        None => {
            let (mut w, mut h, mut xoff, mut yoff) = (0, 0, 0, 0);
            let made = unsafe {
                let p = nuvio_font_glyph(font, glyph, px * s, eighths as f32 / 8.0, &mut w, &mut h, &mut xoff, &mut yoff);
                if p.is_null() || w <= 0 || h <= 0 {
                    if !p.is_null() {
                        nuvio_font_glyph_free(p);
                    }
                    keep(key, &[], 0, 0, 0, 0)
                } else {
                    let g = keep(key, core::slice::from_raw_parts(p, (w * h) as usize), w as usize, h as usize, xoff, yoff);
                    nuvio_font_glyph_free(p);
                    g
                }
            };
            match made {
                Some(g) => g,
                None => return,
            }
        }
    };
    if g.w > 0 {
        put_glyph(&g, x + g.xoff, (baseline * s + 0.5) as i32 + g.yoff, color);
    }
}

// ---------------------------------------------------------------------------
// Things done to what was already drawn
// ---------------------------------------------------------------------------

/// Only this part of the screen changes until all().
pub fn only(x0: usize, y0: usize, x1: usize, y1: usize) {
    rec().clip = [x0 as f32, y0 as f32, x1.min(WIDTH) as f32, y1.min(HEIGHT) as f32];
}

pub fn all() {
    rec().clip = NO_CLIP;
}

/// Moves everything drawn so far down.
pub fn move_down(by: usize) {
    let by = by as f32;
    for q in rec().quads.iter_mut() {
        q.rect[1] += by;
        if q.params[3] == LINE {
            q.extra[1] += by;
            q.extra[3] += by;
        }
        q.clip[1] += by;
        q.clip[3] = (q.clip[3] + by).min(HEIGHT as f32);
    }
}

pub fn mark() -> usize {
    rec().quads.len()
}

pub fn since(mark: usize) -> Vec<Quad> {
    let q = &rec().quads;
    q[mark.min(q.len())..].to_vec()
}

pub fn take(mark: usize) -> Vec<Quad> {
    let out = since(mark);
    rec().quads.truncate(mark);
    out
}

/// Lets only a part (0 to 1) of what came after mark show.
pub fn thin(mark: usize, part: f32) {
    for q in rec().quads.iter_mut().skip(mark) {
        q.top[3] *= part;
        q.bottom[3] *= part;
        q.border[3] *= part;
    }
}

/// Draws quads of an earlier frame again; those whose picture is gone are left out.
pub fn replay(quads: &[Quad], part: f32) {
    let from = mark();
    for q in quads {
        let r = rec();
        if q.params[3] == GLYPH {
            let (page, frame) = (q.params[2] as usize - 1, r.frame);
            let p = &mut r.pages[page];
            if p.filled != q.filled {
                continue;
            }
            p.used = frame;
        } else if q.tex != 0 && unsafe { nuvio_ui_texture(q.tex, core::ptr::null(), 0, 0, 0) == 0 } {
            continue;
        }
        r.quads.push(*q);
    }
    thin(from, part);
}
