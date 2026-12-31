//! Text as add-ons write it: letters with colour pictures (flags, symbols) between them.
//! The pictures come from Noto Emoji, packed by tools/make_emoji.py.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::font;

static PACK: &[u8] = include_bytes!("../pkg/assets/emoji.pack");

#[derive(Clone, Debug, PartialEq)]
pub enum Bit {
    Text(String),
    /// Number of a picture, see `picture`.
    Pic(u64),
}

fn number(at: usize, n: usize) -> u64 {
    PACK.get(at..at + n).map_or(0, |b| b.iter().rev().fold(0, |v, &c| v << 8 | c as u64))
}

/// The PNG file of a picture.
pub fn picture(key: u64) -> Option<&'static [u8]> {
    let (mut lo, mut hi) = (0, number(4, 4) as usize);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let at = 8 + 16 * mid;
        let k = number(at, 8);
        if k == key {
            let (from, len) = (number(at + 8, 4) as usize, number(at + 12, 4) as usize);
            return PACK.get(from..from + len);
        }
        if k < key {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

/// Its name in the image store.
pub fn image_key(key: u64) -> String {
    format!("asset:emoji{:x}", key)
}

fn pair(a: char, b: char) -> u64 {
    a as u64 | (b as u64) << 21
}

/// Fancy letters (bold, italic, wide ...) are not in the font; the plain ones are.
fn plain(c: char) -> char {
    let n = c as u32;
    let letter = |i: u32| char::from(if i < 26 { b'A' + i as u8 } else { b'a' + (i - 26) as u8 });
    match n {
        0x1D400..=0x1D6A3 => letter((n - 0x1D400) % 52),
        0x1D7CE..=0x1D7FF => char::from(b'0' + ((n - 0x1D7CE) % 10) as u8),
        0xFF01..=0xFF5E => char::from((n - 0xFEE0) as u8),
        0x1F130..=0x1F149 => letter(n - 0x1F130),
        0xA0 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000 | 0x09 => ' ',
        _ => c,
    }
}

/// Changes the look of the character before it, or joins two.
fn is_helper(c: char) -> bool {
    matches!(c as u32, 0x200B..=0x200F | 0x2060 | 0x20E3 | 0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0000..=0xE007F)
}

/// Arrows and simple shapes look better as letters, when the font has them.
fn rather_text(c: char) -> bool {
    matches!(c as u32, 0..=0x21FF | 0x25A0..=0x25FF)
}

/// One line. What neither the font nor the pack has is left out.
pub fn bits(line: &str) -> Vec<Bit> {
    let mut out: Vec<Bit> = Vec::new();
    let mut text = String::new();
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        let flag = |c: char| matches!(c as u32, 0x1F1E6..=0x1F1FF);
        let mut pic = 0;
        if let Some(&n) = it.peek() {
            if flag(c) && flag(n) {
                it.next();
                pic = pair(c, n);
                if picture(pic).is_none() {
                    pic = 0;
                    text.extend([c, n].iter().map(|&f| char::from((f as u32 - 0x1F1E6) as u8 + b'A')));
                }
            } else if c.is_ascii_digit() || c == '#' || c == '*' {
                // A key of a phone: 1, maybe U+FE0F, then U+20E3.
                let mut ahead = it.clone();
                if ahead.peek() == Some(&'\u{FE0F}') {
                    ahead.next();
                }
                if ahead.next() == Some('\u{20E3}') {
                    pic = pair(c, '\u{20E3}');
                }
            }
        }
        let n = c as u32;
        if pic == 0 && !flag(c) && !is_helper(c) {
            let p = plain(c);
            let known = p == ' ' || font::has(p);
            let as_text = known && (p != c || rather_text(c) && it.peek() != Some(&'\u{FE0F}'));
            if !as_text && n >= 0xA9 && picture(n as u64).is_some() {
                pic = n as u64;
            } else if known {
                text.push(p);
            }
        }
        if pic != 0 {
            if !text.is_empty() {
                out.push(Bit::Text(core::mem::take(&mut text)));
            }
            out.push(Bit::Pic(pic));
            // Of people and things joined into one picture, the first one stands for all.
            while let Some(&h) = it.peek() {
                if !is_helper(h) {
                    break;
                }
                it.next();
                if h == '\u{200D}' {
                    it.next();
                }
            }
        }
    }
    if !text.is_empty() {
        out.push(Bit::Text(text));
    }
    out
}

/// Breaks a line in as many as it needs, at most `max`. `width` measures one bit.
pub fn wrap(line: &str, room: usize, max: usize, width: &dyn Fn(&Bit) -> usize) -> Vec<Vec<Bit>> {
    let mut out: Vec<Vec<Bit>> = Vec::new();
    let mut now: Vec<Bit> = Vec::new();
    let mut used = 0;
    for bit in bits(line.trim()) {
        // File names have no spaces, so a line may also end after a dot or a dash.
        let parts: Vec<Bit> = match bit {
            Bit::Text(t) => t.split_inclusive(|c: char| matches!(c, ' ' | '.' | '-' | '_' | ']' | ')' | '|')).map(|p| Bit::Text(String::from(p))).collect(),
            pic => alloc::vec![pic],
        };
        for part in parts {
            let w = width(&part);
            if used + w > room && !now.is_empty() {
                if out.len() + 1 >= max {
                    now.push(Bit::Text(String::from("\u{2026}")));
                    out.push(join(now));
                    return out;
                }
                out.push(join(core::mem::take(&mut now)));
                used = 0;
            }
            used += w;
            now.push(part);
        }
    }
    if !now.is_empty() {
        out.push(join(now));
    }
    out
}

/// Words next to each other become one text again.
fn join(list: Vec<Bit>) -> Vec<Bit> {
    let mut out: Vec<Bit> = Vec::new();
    for b in list {
        match (out.last_mut(), b) {
            (Some(Bit::Text(a)), Bit::Text(t)) => a.push_str(&t),
            (_, b) => out.push(b),
        }
    }
    out
}
