//! The interface's text: its fonts, their measurements and drawing.
//!
//! Every position comes from [`Strike::run`], and every line break from
//! [`Strike::wrap`], so measuring and drawing cannot disagree. Text is
//! aliased, as Windows 98 draws it.

// User32's names keep upstream changes mergeable.
#![allow(clippy::upper_case_acronyms, non_camel_case_types)]

use std::cell::RefCell;
use std::collections::HashMap;

use crate::fonts::{self, Face};
use crate::sys::{
    DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_NOCLIP, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, RECT,
};

/// A UI font: the DPI it is sized for and its weight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HFONT {
    pub dpi: u32,
    pub bold: bool,
}

/// One character of a line, placed.
struct Placed {
    c: char,
    /// From the line's start.
    x: i32,
    advance: i32,
    /// Which of the strike's faces draws it; `None` for one that draws nothing.
    face: Option<usize>,
    underlined: bool,
}

/// An [`HFONT`]'s glyphs: the bundled font, then the installed fonts that
/// were needed for characters it lacks.
struct Strike {
    px: i32,
    bold: bool,
    bundled: Face,
    faces: Vec<fonts::Sized>,
    /// Each face's data and index, to size every face once.
    keys: Vec<(*const u8, u32)>,
    /// The face for each character seen that the bundled font lacks.
    others: HashMap<char, usize>,
}

impl Strike {
    fn new(font: HFONT) -> Self {
        // 8 points, as `lfHeight` had them.
        let px = (8 * font.dpi.max(48) as i32 + 36) / 72;
        let bundled = fonts::bundled(font.bold);
        let faces = vec![fonts::Sized::new(&bundled, px, false)];
        let keys = vec![(bundled.data().as_ptr(), bundled.index())];
        Self { px, bold: font.bold, bundled, faces, keys, others: HashMap::new() }
    }

    fn line(&self) -> i32 {
        self.faces[0].line
    }

    /// The face that draws `c`; the bundled one, with its box, when no
    /// installed font has it.
    fn face_for(&mut self, c: char) -> usize {
        if c.is_ascii() || self.bundled.has(c) {
            return 0;
        }
        if let Some(&i) = self.others.get(&c) {
            return i;
        }
        let i = fonts::fallback(c).map_or(0, |mut face| {
            face.fake_bold = self.bold;
            let key = (face.data().as_ptr(), face.index());
            self.keys.iter().position(|&k| k == key).unwrap_or_else(|| {
                self.faces.push(fonts::Sized::new(&face, self.px, false));
                self.keys.push(key);
                self.keys.len() - 1
            })
        });
        self.others.insert(c, i);
        i
    }

    fn place(&mut self, c: char, x: i32, underlined: bool) -> Placed {
        if c.is_control() {
            return Placed { c, x, advance: 0, face: None, underlined };
        }
        let face = self.face_for(c);
        let advance = self.faces[face].advance(c);
        Placed { c, x, advance, face: Some(face), underlined }
    }

    /// `text` as one line. With `prefix`, `&` is left out and marks the next
    /// character, and `&&` is one `&`.
    fn run(&mut self, text: &str, prefix: bool) -> Vec<Placed> {
        let mut out: Vec<Placed> = Vec::new();
        let mut marked = None;
        let mut x = 0;
        let mut chars = text.chars();
        while let Some(mut c) = chars.next() {
            if prefix && c == '&' {
                let Some(next) = chars.next() else { break };
                c = next;
                if c != '&' {
                    marked = Some(out.len());
                }
            }
            let placed = self.place(c, x, false);
            x += placed.advance;
            out.push(placed);
        }
        // Only the last mnemonic is underlined, as DrawText does.
        if let Some(i) = marked {
            out[i].underlined = true;
        }
        out
    }

    fn width(&mut self, text: &str, prefix: bool) -> i32 {
        self.run(text, prefix).last().map_or(0, |p| p.x + p.advance)
    }

    /// `text` broken at spaces into lines at most `max_w` wide. A single
    /// word wider than that has a line to itself.
    fn wrap<'a>(&mut self, text: &'a str, max_w: i32) -> Vec<&'a str> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let paragraph = paragraph.trim_end_matches('\r');
            // Where the line starts and, once it has a word, where it ends.
            let (mut start, mut end) = (0, None);
            let mut at = 0;
            for word in paragraph.split(' ') {
                let to = at + word.len();
                if !word.is_empty() {
                    match end {
                        Some(e) if self.width(&paragraph[start..to], false) > max_w => {
                            lines.push(&paragraph[start..e]);
                            start = at;
                        }
                        _ => {}
                    }
                    end = Some(to);
                }
                at = to + 1;
            }
            lines.push(&paragraph[start..end.unwrap_or(start)]);
        }
        lines
    }

    /// `run` cut to fit `max_w` with "..." after it.
    fn ellipsize(&mut self, mut run: Vec<Placed>, max_w: i32) -> Vec<Placed> {
        if run.last().is_none_or(|p| p.x + p.advance <= max_w) {
            return run;
        }
        let dots = self.width("...", false);
        run.truncate(run.iter().take_while(|p| p.x + p.advance + dots <= max_w).count());
        let mut x = run.last().map_or(0, |p| p.x + p.advance);
        for _ in 0..3 {
            let dot = self.place('.', x, false);
            x += dot.advance;
            run.push(dot);
        }
        run
    }

    /// `run` with its line's top-left at `(x, y)`, inside `clip`, which lies
    /// within the buffer of rows `stride` long.
    fn paint(&mut self, px: &mut [u32], stride: i32, clip: RECT, (x, y): (i32, i32), run: &[Placed], color: u32) {
        let baseline = y + self.faces[0].ascent;
        let (under, thickness) = self.faces[0].underline();
        let mut set = |x: i32, y: i32| {
            if x >= clip.left && x < clip.right && y >= clip.top && y < clip.bottom {
                px[y as usize * stride as usize + x as usize] = 0xFF00_0000 | color;
            }
        };
        for p in run {
            let pen = x.saturating_add(p.x);
            let Some(face) = p.face else { continue };
            let glyph = self.faces[face].glyph(p.c);
            let w = glyph.w.max(1) as usize;
            for (i, _) in glyph.coverage.iter().enumerate().filter(|&(_, &v)| v >= 128) {
                set(
                    pen.saturating_add(glyph.left + (i % w) as i32),
                    baseline.saturating_add(glyph.top + (i / w) as i32),
                );
            }
            if p.underlined {
                for dy in 0..thickness {
                    for dx in 0..p.advance {
                        set(pen.saturating_add(dx), baseline.saturating_add(under + dy));
                    }
                }
            }
        }
    }
}

/// `f` with this thread's glyphs for `font`.
fn with_strike<R>(font: HFONT, f: impl FnOnce(&mut Strike) -> R) -> R {
    thread_local! {
        static STRIKES: RefCell<HashMap<(u32, bool), Strike>> = RefCell::default();
    }
    STRIKES.with_borrow_mut(|s| f(s.entry((font.dpi, font.bold)).or_insert_with(|| Strike::new(font))))
}

/// The UI font: Liberation Sans at 8 pt and `dpi`, regular or bold, and its
/// line height.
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
    Fonts { normal, bold: HFONT { dpi, bold: true }, line: with_strike(normal, |s| s.line()) }
}

/// The width and height `text` takes in `font`, `&` mnemonics left out
/// when `prefix` is set.
pub fn measure(font: HFONT, text: &str, prefix: bool) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    with_strike(font, |s| (s.width(text, prefix), s.line()))
}

/// The x of each character boundary of `text` in `font`: `text.chars()`
/// plus one entries, the first 0.
pub fn char_edges(font: HFONT, text: &str) -> Vec<i32> {
    with_strike(font, |s| [0].into_iter().chain(s.run(text, false).iter().map(|p| p.x + p.advance)).collect())
}

/// Lines of `text` broken to fit `max_w` pixels in `font` (DrawText's
/// word break), as the rectangle they need. A single word longer than
/// `max_w` is not broken: it widens the result, as `DrawTextW` does.
pub fn measure_wrapped(font: HFONT, text: &str, max_w: i32) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    with_strike(font, |s| {
        let lines = s.wrap(text, max_w);
        let widest = lines.iter().map(|l| s.width(l, false)).max().unwrap_or(0);
        (widest, lines.len() as i32 * s.line())
    })
}

/// `text` in `r` of the `w` x `h` pixels `px`, inside `clip`, with
/// DrawText's `flags`, in `color`.
#[expect(clippy::too_many_arguments)]
pub fn draw(
    px: &mut [u32],
    w: i32,
    h: i32,
    clip: RECT,
    r: RECT,
    text: &str,
    font: HFONT,
    color: u32,
    flags: DRAW_TEXT_FORMAT,
) {
    let has = |f: DRAW_TEXT_FORMAT| flags.0 & f.0 != 0;
    let rows = if w > 0 { (px.len() / w as usize).min(h.max(0) as usize) as i32 } else { 0 };
    let mut clip =
        RECT { left: clip.left.max(0), top: clip.top.max(0), right: clip.right.min(w), bottom: clip.bottom.min(rows) };
    if !has(DT_NOCLIP) {
        clip = RECT {
            left: clip.left.max(r.left),
            top: clip.top.max(r.top),
            right: clip.right.min(r.right),
            bottom: clip.bottom.min(r.bottom),
        };
    }
    if text.is_empty() || clip.left >= clip.right || clip.top >= clip.bottom {
        return;
    }
    let place_x = |width: i32| {
        if has(DT_CENTER) {
            (r.left + r.right - width) / 2
        } else if has(DT_RIGHT) {
            r.right - width
        } else {
            r.left
        }
    };
    with_strike(font, |s| {
        let line = s.line();
        if has(DT_WORDBREAK) && !has(DT_SINGLELINE) {
            let mut y = r.top;
            for part in s.wrap(text, r.right - r.left) {
                let run = s.run(part, !has(DT_NOPREFIX));
                let x = place_x(run.last().map_or(0, |p| p.x + p.advance));
                s.paint(px, w, clip, (x, y), &run, color);
                y += line;
            }
            return;
        }
        let mut run = s.run(text, !has(DT_NOPREFIX));
        if has(DT_END_ELLIPSIS) {
            run = s.ellipsize(run, r.right - r.left);
        }
        let x = place_x(run.last().map_or(0, |p| p.x + p.advance));
        // DrawText's rounding: each half on its own.
        let y = if has(DT_VCENTER) { r.top + (r.bottom - r.top) / 2 - line / 2 } else { r.top };
        s.paint(px, w, clip, (x, y), &run, color);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::DT_LEFT;

    const W: i32 = 200;
    const H: i32 = 60;
    const INK: u32 = 0xFF00_0000;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    fn drawn(clip: RECT, r: RECT, text: &str, font: HFONT, flags: DRAW_TEXT_FORMAT) -> Vec<u32> {
        let mut px = vec![0; (W * H) as usize];
        draw(&mut px, W, H, clip, r, text, font, 0, flags);
        px
    }

    /// Drawn in the whole buffer, with its line's top-left at `(0, 0)`.
    fn plain(text: &str, flags: DRAW_TEXT_FORMAT) -> Vec<u32> {
        drawn(rect(0, 0, W, H), rect(0, 0, W, H), text, fonts(96).normal, flags)
    }

    /// The smallest rectangle around the ink.
    fn ink(px: &[u32]) -> RECT {
        let at = || px.iter().enumerate().filter(|p| *p.1 != 0).map(|p| (p.0 as i32 % W, p.0 as i32 / W));
        assert!(at().next().is_some(), "no ink");
        let (xs, ys) = (|| at().map(|p| p.0), || at().map(|p| p.1));
        rect(xs().min().unwrap(), ys().min().unwrap(), xs().max().unwrap() + 1, ys().max().unwrap() + 1)
    }

    fn picture(px: &[u32]) -> Vec<String> {
        let b = ink(px);
        (b.top..b.bottom)
            .map(|y| (b.left..b.right).map(|x| if px[(y * W + x) as usize] == INK { '#' } else { '.' }).collect())
            .collect()
    }

    #[test]
    fn edges_and_wrapping() {
        let font = fonts(96).normal;
        let line = fonts(96).line;
        let text = "one two three four";
        assert_eq!(char_edges(font, text).len(), text.chars().count() + 1);
        for max_w in [30, 48, 100, 1000] {
            let (w, h) = measure_wrapped(font, text, max_w);
            assert!(w <= max_w, "{w} > {max_w}");
            assert_eq!(h > line, w < measure(font, text, false).0, "{max_w}: one line only when it all fits");
        }
        let long = measure(font, "wonderful", false).0;
        assert_eq!(measure_wrapped(font, "a wonderful day", 30), (long, 3 * line), "a long word widens");
        assert_eq!(measure(font, "&File && &x", true), (measure(font, "File & x", false).0, line));
        assert_eq!(measure_wrapped(font, "a\r\n\nb", 100).1, 3 * line);
        assert_eq!(measure_wrapped(font, "one   ", 100).0, measure(font, "one", false).0);
    }

    #[test]
    fn reference_pictures() {
        let file = [
            ".#####.#.#......",
            ".#.......#......",
            ".#.....#.#.####.",
            ".#.....#.#.#..#.",
            ".####..#.#######",
            ".#.....#.###....",
            ".#.....#.#.#..#.",
            ".#.....#.#.####.",
            "######..........",
        ];
        assert_eq!(picture(&plain("&File", DT_SINGLELINE)), file);
    }

    #[test]
    fn nothing_outside_the_clip_or_the_buffer() {
        let font = fonts(192).bold;
        let text = "&Wide text that runs well past every edge of the picture, gjpqy";
        for clip in [rect(3, 4, 50, 17), rect(-50, -50, 500, 500), rect(190, 55, 300, 90), rect(9, 9, 9, 40)] {
            for r in [rect(-30, -7, 40, 9), rect(10, 10, 60, 30), rect(150, 40, 400, 100), rect(0, 0, 0, 0)] {
                for flags in [DT_LEFT, DT_CENTER, DT_RIGHT, DT_NOCLIP] {
                    let px = drawn(clip, r, text, font, DT_SINGLELINE | DT_VCENTER | flags);
                    for (i, _) in px.iter().enumerate().filter(|p| *p.1 != 0) {
                        let (x, y) = (i as i32 % W, i as i32 / W);
                        for c in [clip].into_iter().chain((flags != DT_NOCLIP).then_some(r)) {
                            assert!(x >= c.left && x < c.right && y >= c.top && y < c.bottom, "{x},{y}");
                        }
                    }
                }
            }
        }
        // A buffer shorter than it claims, and none at all.
        let mut short = vec![0; (W * 3) as usize + 5];
        draw(&mut short, W, H, rect(0, 0, W, H), rect(0, 0, W, H), text, font, 0, DT_SINGLELINE);
        draw(&mut [], 0, 0, rect(0, 0, W, H), rect(0, 0, W, H), text, font, 0, DT_NOCLIP);
    }

    #[test]
    fn alignment_and_ellipsis() {
        let f = fonts(96);
        let left = ink(&plain("Hill", DT_SINGLELINE));
        let width = measure(f.normal, "Hill", false).0;
        let r = rect(10, 5, 101, 40);
        for (flags, x, y) in [
            (DT_LEFT, 10, 5),
            (DT_CENTER, (10 + 101 - width) / 2, 5),
            (DT_RIGHT, 101 - width, 5),
            (DT_VCENTER, 10, 5 + 35 / 2 - f.line / 2),
        ] {
            let got = ink(&drawn(rect(0, 0, W, H), r, "Hill", f.normal, DT_SINGLELINE | flags));
            assert_eq!((got.left, got.top), (left.left + x, left.top + y), "{flags:?}");
        }
        assert_eq!(plain("A && B", DT_SINGLELINE), plain("A & B", DT_SINGLELINE | DT_NOPREFIX));
        assert_eq!(plain("Edit&", DT_SINGLELINE), plain("Edit", DT_SINGLELINE), "a lone & at the end");
        assert_eq!(plain("&a&b", DT_SINGLELINE), plain("a&b", DT_SINGLELINE), "only the last is underlined");

        // The longest start that fits with the dots, and all of it when it fits.
        let text = "abcdefgh";
        let fits = measure(f.normal, "abc...", false).0;
        let cut = |w, t| drawn(rect(0, 0, W, H), rect(0, 0, w, H), t, f.normal, DT_SINGLELINE | DT_END_ELLIPSIS);
        assert_eq!(cut(fits, text), plain("abc...", DT_SINGLELINE));
        assert_eq!(cut(fits - 1, text), plain("ab...", DT_SINGLELINE));
        assert_eq!(cut(measure(f.normal, text, false).0, text), plain(text, DT_SINGLELINE));
        let nothing_fits = cut(2, text);
        assert!(ink(&nothing_fits).right <= 2);
    }

    #[test]
    fn measures_match_the_ink() {
        let f = fonts(120);
        for font in [f.normal, f.bold] {
            let bar = ink(&drawn(rect(0, 0, W, H), rect(0, 0, W, H), "|", font, DT_SINGLELINE));
            for text in ["W", "&File", "gjpqy 12", "a  b"] {
                let (w, _) = measure(font, &format!("{text}|"), true);
                assert_eq!(w, measure(font, text, true).0 + measure(font, "|", false).0);
                let both = drawn(rect(0, 0, W, H), rect(0, 0, W, H), &format!("{text}|"), font, DT_SINGLELINE);
                assert_eq!(ink(&both).right, measure(font, text, true).0 + bar.right, "{text}");
                let edges = char_edges(font, text);
                assert_eq!(*edges.last().unwrap(), measure(font, text, false).0);
            }
        }
    }

    #[test]
    fn wrapped_text_is_drawn_where_it_was_measured() {
        let font = fonts(96).normal;
        let text = "one two three four\nfive";
        let (w, h) = measure_wrapped(font, text, 50);
        let b = ink(&drawn(rect(0, 0, W, H), rect(0, 0, 50, H), text, font, DT_WORDBREAK));
        assert!(b.right <= w && b.bottom <= h && b.bottom > h - fonts(96).line, "{b:?} in {w}x{h}");
    }

    #[test]
    fn characters_the_bundled_font_lacks() {
        let font = fonts(96).bold;
        assert_eq!(char_edges(font, "a\tb")[1], char_edges(font, "a\tb")[2], "a control takes no room");
        if fonts::fallback('中').is_none() {
            println!("skipped: no installed font has U+4E2D");
            return;
        }
        let w = measure(font, "中", false).0;
        assert!(w > measure(font, "a", false).0);
        let got = ink(&drawn(rect(0, 0, W, H), rect(0, 0, W, H), "中", font, DT_SINGLELINE));
        assert!(got.right <= w + 1 && got.right - got.left > w / 2, "{got:?} for {w}");
    }
}
