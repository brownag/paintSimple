//! The interface's text: its fonts, their measurements and drawing.

// ponytail: fixed metrics, no ink; skrifa in milestone 2

// User32's names keep upstream changes mergeable.
#![allow(clippy::upper_case_acronyms, non_camel_case_types)]

use crate::sys::{DRAW_TEXT_FORMAT, RECT};

/// A UI font: the DPI it is sized for and its weight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HFONT {
    pub dpi: u32,
    pub bold: bool,
}

impl HFONT {
    /// Every character's width in pixels.
    fn advance(self) -> i32 {
        6 * self.dpi as i32 / 96
    }

    /// A line's height in pixels.
    fn line(self) -> i32 {
        13 * self.dpi as i32 / 96
    }

    fn width(self, chars: usize) -> i32 {
        chars as i32 * self.advance()
    }
}

/// The UI font: 8 pt "Microsoft Sans Serif" at `dpi`, regular or bold
/// (Windows 98's dialog and caption fonts), and its line height.
#[derive(Clone, Copy, Debug)]
pub struct Fonts {
    pub normal: HFONT,
    pub bold: HFONT,
    /// The regular font's cell height in pixels.
    pub line: i32,
}

pub fn fonts(dpi: u32) -> Fonts {
    let dpi = dpi.max(48);
    let normal = HFONT { dpi, bold: false };
    Fonts { normal, bold: HFONT { dpi, bold: true }, line: normal.line() }
}

/// The width and height `text` takes in `font`, `&` mnemonics left out
/// when `prefix` is set.
pub fn measure(font: HFONT, text: &str, prefix: bool) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    let mut chars = text.chars();
    let mut n = 0;
    while let Some(c) = chars.next() {
        // A mnemonic's `&` takes no room; the character after it does,
        // even when that is a second `&`.
        if !(prefix && c == '&') || chars.next().is_some() {
            n += 1;
        }
    }
    (font.width(n), font.line())
}

/// The x of each character boundary of `text` in `font`: `text.chars()`
/// plus one entries, the first 0.
pub fn char_edges(font: HFONT, text: &str) -> Vec<i32> {
    (0..=text.chars().count()).map(|i| font.width(i)).collect()
}

/// Lines of `text` broken to fit `max_w` pixels in `font` (DrawText's
/// word break), as the rectangle they need. A single word longer than
/// `max_w` is not broken: it widens the result, as `DrawTextW` does.
pub fn measure_wrapped(font: HFONT, text: &str, max_w: i32) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    let (mut widest, mut lines) = (0, 0);
    for paragraph in text.split('\n') {
        // The characters on the line so far; `None` before its first word.
        let mut line: Option<usize> = None;
        lines += 1;
        for word in paragraph.split(' ') {
            let len = word.chars().count();
            let joined = line.map_or(len, |n| n + 1 + len);
            let n = if line.is_some() && font.width(joined) > max_w {
                lines += 1;
                len
            } else {
                joined
            };
            widest = widest.max(font.width(n));
            line = Some(n);
        }
    }
    (widest, lines * font.line())
}

/// `text` in `r` of the `w` x `h` pixels `px`, inside `clip`, with
/// DrawText's `flags`, in `color`. Draws nothing yet.
#[expect(clippy::too_many_arguments)]
pub fn draw(
    _px: &mut [u32],
    _w: i32,
    _h: i32,
    _clip: RECT,
    _r: RECT,
    _text: &str,
    _font: HFONT,
    _color: u32,
    _flags: DRAW_TEXT_FORMAT,
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_wrapping() {
        let font = fonts(96).normal;
        let text = "one two three four";
        assert_eq!(char_edges(font, text).len(), text.chars().count() + 1);
        for max_w in [30, 48, 100, 1000] {
            let (w, h) = measure_wrapped(font, text, max_w);
            assert!(w <= max_w, "{w} > {max_w}");
            assert_eq!(h > 13, w < measure(font, text, false).0, "{max_w}: one line only when it all fits");
        }
        assert_eq!(measure_wrapped(font, "a wonderful day", 30), (9 * 6, 3 * 13), "a long word widens");
        assert_eq!(measure(font, "&File && &x", true), (8 * 6, 13));
    }
}
