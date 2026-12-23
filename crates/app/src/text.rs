//! The text tool's glyphs, measured and drawn from font files ([`fonts`]),
//! the same on every system. Sizes are points at 96 pixels per inch, the
//! image's resolution, whatever the screen's.
//!
//! The editor breaks lines from `advances` and `render` draws each character
//! at the x those gave it, so the caret and the glyphs agree. Characters are
//! placed one by one, without shaping. One the font lacks comes from another
//! font, its line centred on the line.
//!
//! Vertical text is drawn lying down, for the editor to turn a quarter
//! clockwise ([`TextRenderer`]): East Asian characters lie on their backs, so
//! the turn stands them upright, and the others stand, so it lays them on
//! their sides. The East Asian ones take the shapes the font has for vertical
//! text (its `vert` feature, which only `harfrust` is asked about), at the
//! same advances.

use std::collections::HashMap;

use harfrust::font::{Blob, Font as ShaperData};
use paint_core::editor::{Font, TextImage, TextRenderer, TextRun, east_asian};
use skrifa::FontRef;
use skrifa::raw::TableProvider;

use crate::fonts::{self, Face, Glyph};

/// A face in use, at the selected size.
struct Slot {
    face: Face,
    sized: fonts::Sized,
    /// How far above the baseline the middle of the em box is, in pixels:
    /// what vertical text centres an East Asian character by.
    mid: f32,
}

impl Slot {
    fn new(face: Face, px: i32, antialias: bool) -> Self {
        let sized = fonts::Sized::new(&face, px, antialias);
        let em_middle = FontRef::from_index(face.data(), face.index()).ok().and_then(|f| {
            let (os2, head) = (f.os2().ok()?, f.head().ok()?);
            let sum = i32::from(os2.s_typo_ascender()) + i32::from(os2.s_typo_descender());
            Some(sum as f32 / 2.0 * px as f32 / f32::from(head.units_per_em().max(1)))
        });
        let mid = em_middle.unwrap_or((sized.ascent - sized.descent) as f32 / 2.0);
        Self { face, sized, mid }
    }

    /// Whether this slot is for `face`'s font.
    fn is(&self, face: &Face) -> bool {
        self.face.data().as_ptr() == face.data().as_ptr() && self.face.index() == face.index()
    }
}

#[derive(Default)]
pub struct FontText {
    /// What `slots`, `chars` and `vertical` were made for.
    font: Option<Font>,
    /// The font's own face, then those its missing characters come from.
    slots: Vec<Slot>,
    /// Each character's slot and glyph.
    chars: HashMap<char, (usize, u32)>,
    /// The glyph each character takes in vertical text.
    vertical: HashMap<char, u32>,
    /// The fonts as `harfrust` takes them, by their data and face index; each
    /// keeps its data alive.
    shapers: HashMap<(usize, u32), Option<ShaperData>>,
}

impl FontText {
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes `font`'s face unless it is the one already there.
    fn select(&mut self, font: &Font) {
        if self.font.as_ref() == Some(font) {
            return;
        }
        self.chars.clear();
        self.vertical.clear();
        self.slots.clear();
        let face = fonts::find(&font.family, font.bold, font.italic);
        self.slots.push(Slot::new(face, font.size_px(), font.antialias));
        self.font = Some(font.clone());
    }

    /// The slot and glyph for `c`: the selected font's, else another's, else
    /// the selected font's box for a missing character. [`FontText::select`]
    /// comes first.
    fn pick(&mut self, font: &Font, c: char) -> (usize, u32) {
        if let Some(&found) = self.chars.get(&c) {
            return found;
        }
        let other = if self.slots[0].face.has(c) { None } else { fonts::fallback(c) };
        let slot = match other {
            None => 0,
            Some(mut face) => self.slots.iter().position(|s| s.is(&face)).unwrap_or_else(|| {
                (face.fake_bold, face.fake_italic) = (font.bold, font.italic);
                self.slots.push(Slot::new(face, font.size_px(), font.antialias));
                self.slots.len() - 1
            }),
        };
        let found = (slot, self.slots[slot].sized.glyph_id(c));
        self.chars.insert(c, found);
        found
    }

    /// The glyph `c` takes in vertical text: the font's substitute for it,
    /// else `nominal`.
    fn vertical_glyph(&mut self, slot: usize, c: char, nominal: u32) -> u32 {
        if let Some(&id) = self.vertical.get(&c) {
            return id;
        }
        let face = &self.slots[slot].face;
        let key = (face.data().as_ptr() as usize, face.index());
        let data = self.shapers.entry(key).or_insert_with(|| ShaperData::new(Blob::from(face.shared()), face.index()));
        let id = data.as_ref().and_then(|data| substitute(data, c)).unwrap_or(nominal);
        self.vertical.insert(c, id);
        id
    }
}

/// The one glyph `c` shapes to from top to bottom, if it is one the font has.
fn substitute(data: &ShaperData, c: char) -> Option<u32> {
    let mut buffer = harfrust::Buffer::new();
    buffer.push_str(c.encode_utf8(&mut [0; 4]));
    buffer.set_direction(harfrust::Direction::TopToBottom);
    buffer.guess_segment_properties();
    harfrust::shape(&harfrust::ShaperFont::new(data), &mut buffer, harfrust::ShapeOptions::new()).ok()?;
    match buffer.glyph_infos() {
        [glyph] if glyph.glyph_id != 0 => Some(glyph.glyph_id),
        _ => None,
    }
}

/// Lays `glyph` over `img` with its pen at `(x, y)`, cut to the image.
fn blit(img: &mut TextImage, glyph: &Glyph, x: i32, y: i32) {
    let (left, top) = (x.saturating_add(glyph.left), y.saturating_add(glyph.top));
    for (row, line) in glyph.coverage.chunks_exact(glyph.w.max(1) as usize).enumerate() {
        for (column, &value) in line.iter().enumerate() {
            cover(img, left.saturating_add(column as i32), top.saturating_add(row as i32), value);
        }
    }
}

/// Raises the pixel at `(x, y)`, if the image has it, to at least `value`.
fn cover(img: &mut TextImage, x: i32, y: i32, value: u8) {
    if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y))
        && x < img.w
        && y < img.h
    {
        let pixel = &mut img.coverage[y as usize * img.w as usize + x as usize];
        *pixel = (*pixel).max(value);
    }
}

impl TextRenderer for FontText {
    fn line_height(&mut self, font: &Font) -> i32 {
        self.select(font);
        self.slots[0].sized.line
    }

    fn advances(&mut self, font: &Font, text: &str, out: &mut Vec<i32>) {
        self.select(font);
        out.clear();
        let mut x = 0i32;
        for c in text.chars() {
            let (slot, id) = self.pick(font, c);
            x = x.saturating_add(self.slots[slot].sized.advance_id(id));
            out.push(x);
        }
    }

    fn render(&mut self, font: &Font, runs: &[TextRun<'_>], w: u32, h: u32) -> TextImage {
        self.select(font);
        let mut img = TextImage { w, h, coverage: vec![0; w as usize * h as usize] };
        let line = self.slots[0].sized.line;
        for run in runs {
            for (c, &x) in run.text.chars().zip(run.xs) {
                let (slot, id) = self.pick(font, c);
                if font.vertical && east_asian(c) {
                    let id_down = self.vertical_glyph(slot, c, id);
                    let Slot { sized, mid, .. } = &mut self.slots[slot];
                    // The glyph lies with its foot to the right: its height
                    // runs along the line and its width across it.
                    let advance = sized.advance_id(id);
                    let along = (advance as f32 / 2.0 + *mid).round() as i32;
                    let glyph = sized.glyph_by_id(id_down).turned();
                    blit(&mut img, &glyph, x.saturating_add(along), run.y.saturating_add((line + advance) / 2));
                } else {
                    let sized = &mut self.slots[slot].sized;
                    let baseline = run.y.saturating_add((line - sized.line) / 2 + sized.ascent);
                    blit(&mut img, sized.glyph_by_id(id), x, baseline);
                }
            }
            let end = run.xs.get(run.text.chars().count());
            if font.underline
                && let (Some(&from), Some(&to)) = (run.xs.first(), end)
            {
                let sized = &self.slots[0].sized;
                let (below, thickness) = sized.underline();
                let top = run.y.saturating_add(sized.ascent + below);
                for y in top..top.saturating_add(thickness) {
                    for x in from.max(0)..to.min(w.min(i32::MAX as u32) as i32) {
                        cover(&mut img, x, y, 255);
                    }
                }
            }
        }
        img
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use paint_core::{Button, Document, Editor, Mods, Pointer, ToolId, View};

    use super::*;

    /// The bundled font, so that no test depends on the machine.
    fn font(size_pt: u32) -> Font {
        Font { family: "Liberation Sans".into(), size_pt, ..Font::default() }
    }

    /// Where each character boundary of `text` is when it is drawn from
    /// x = 0, as the editor's layout takes them.
    fn bounds(t: &mut FontText, font: &Font, text: &str) -> Vec<i32> {
        let mut adv = Vec::new();
        t.advances(font, text, &mut adv);
        std::iter::once(0).chain(adv).collect()
    }

    /// `text` on one line, in an image just its size.
    fn line(t: &mut FontText, font: &Font, text: &str) -> TextImage {
        let xs = bounds(t, font, text);
        let (w, h) = (xs[xs.len() - 1] as u32, t.line_height(font) as u32);
        t.render(font, &[TextRun { text, y: 0, xs: &xs }], w, h)
    }

    /// The smallest rectangle `(x0, y0, x1, y1)`, ends excluded, holding
    /// every covered pixel.
    fn ink_box(img: &TextImage) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for y in 0..img.h {
            for x in 0..img.w {
                if img.coverage[(y * img.w + x) as usize] > 0 {
                    b = Some(match b {
                        None => (x, y, x + 1, y + 1),
                        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)),
                    });
                }
            }
        }
        b
    }

    fn picture(img: &TextImage) -> Vec<String> {
        let row = |r: &[u8]| r.iter().map(|&v| if v >= 128 { '#' } else { '.' }).collect();
        img.coverage.chunks(img.w as usize).map(row).collect()
    }

    /// A quarter clockwise, as the editor turns vertical text.
    fn turned(img: &TextImage) -> TextImage {
        let coverage = (0..img.w)
            .flat_map(|y| (0..img.h).map(move |x| img.coverage[((img.h - 1 - x) * img.w + y) as usize]))
            .collect();
        TextImage { w: img.h, h: img.w, coverage }
    }

    #[test]
    fn a_reference_picture() {
        let mut t = FontText::new();
        let expected = [
            ".............................",
            ".............................",
            ".##.....##..##............#..",
            ".##.....##................#..",
            ".##.....##................#..",
            ".##.....##..##...####.#...#..",
            ".##.....##..##..##..#.#...#..",
            ".#########..##..#....##...#..",
            ".##.....##..##..#....##...#..",
            ".##.....##..##..#....##...#..",
            ".##.....##..##..#....##...#..",
            ".##.....##..##..#....##......",
            ".##.....##..##..##..###...#..",
            ".##.....##..##...###.##...#..",
            ".....................##......",
            "................##...#.......",
            ".................####........",
        ];
        assert_eq!(picture(&line(&mut t, &font(12), "Hig!")), expected);
    }

    #[test]
    fn a_known_string_inks_its_line_and_nothing_else() {
        let mut t = FontText::new();
        let f = font(12);
        let lh = t.line_height(&f);
        assert_eq!(lh, 17);
        let a = bounds(&mut t, &f, "Hello");
        let b = bounds(&mut t, &f, "World");
        assert!(a.windows(2).all(|p| p[1] > p[0]), "every glyph advances: {a:?}");
        let (w, h) = (100u32, 3 * lh as u32);
        let runs = [TextRun { text: "Hello", y: 0, xs: &a }, TextRun { text: "World", y: 2 * lh, xs: &b }];
        let img = t.render(&f, &runs, w, h);
        let row = |y0: i32| TextImage {
            w,
            h: lh as u32,
            coverage: img.coverage[(y0 as u32 * w) as usize..((y0 + lh) as u32 * w) as usize].to_vec(),
        };
        let (x0, y0, x1, y1) = ink_box(&row(0)).expect("Hello is drawn");
        assert!(x0 <= 2 && x1 as i32 <= a[5] + 1 && x1 as i32 >= a[5] - 3, "Hello spans 0..{}: {x0}..{x1}", a[5]);
        assert!(y0 >= 1 && y1 as i32 <= lh - 2, "rows {y0}..{y1} of {lh}");
        assert!(ink_box(&row(lh)).is_none(), "the empty line between");
        let (_, _, x1, _) = ink_box(&row(2 * lh)).expect("World is drawn");
        assert!(x1 as i32 <= b[5] + 1);
        // Each glyph alone lies in its cell, give or take a pixel.
        for i in 0..5 {
            let one = &"Hello"[i..=i];
            let img = t.render(&f, &[TextRun { text: one, y: 0, xs: &a[i..=i + 1] }], w, lh as u32);
            let (x0, _, x1, _) = ink_box(&img).expect("a glyph");
            assert!(x0 as i32 >= a[i] - 1 && x1 as i32 <= a[i + 1] + 1, "{one}: ink {x0}..{x1}");
        }
    }

    #[test]
    fn a_line_drawn_in_two_pieces_is_the_same() {
        let mut t = FontText::new();
        let text = "Hello, wavy World! AVA Wo 0123";
        for f in [font(12), Font { antialias: true, ..font(9) }, Font { bold: true, underline: true, ..font(20) }] {
            let xs = bounds(&mut t, &f, text);
            let (w, h) = ((xs[xs.len() - 1] + 16) as u32, t.line_height(&f) as u32);
            let whole = t.render(&f, &[TextRun { text, y: 0, xs: &xs }], w, h);
            let (a, b) = text.split_at(12);
            let pieces = [TextRun { text: a, y: 0, xs: &xs[..=12] }, TextRun { text: b, y: 0, xs: &xs[12..] }];
            assert!(t.render(&f, &pieces, w, h) == whole, "{f:?}");
            // A box too small cuts the same picture off.
            let cut = t.render(&f, &[TextRun { text, y: -3, xs: &xs }], 20, 5);
            assert_eq!(cut.coverage.len(), 100);
            assert_eq!(cut.coverage[..20], whole.coverage[3 * w as usize..3 * w as usize + 20], "{f:?}");
        }
    }

    #[test]
    fn underline_runs_under_the_whole_line() {
        let mut t = FontText::new();
        let plain = line(&mut t, &font(12), "a b");
        let under = line(&mut t, &Font { underline: true, ..font(12) }, "a b");
        let full = |img: &TextImage| picture(img).iter().filter(|r| !r.contains('.')).count();
        assert_eq!((full(&plain), full(&under)), (0, 1));
    }

    #[test]
    fn antialiasing_is_grey_only_when_asked() {
        let mut t = FontText::new();
        for antialias in [false, true] {
            let img = line(&mut t, &Font { antialias, ..font(16) }, "Rounded glyphs");
            let grey = img.coverage.iter().filter(|&&c| c > 0 && c < 255).count();
            assert_eq!(grey > 20, antialias, "{grey} grey pixels");
            assert!(antialias || grey == 0);
        }
    }

    #[test]
    fn sizes_are_points_at_96_dpi() {
        let mut t = FontText::new();
        let (small, big) = (t.line_height(&font(12)), t.line_height(&font(24)));
        assert!((2 * small - big).abs() <= 2, "12 pt: {small}, 24 pt: {big}");
        // 72 pt is an inch: 96 pixels to the em.
        let xs = bounds(&mut t, &font(72), "M");
        assert!((70..=90).contains(&xs[1]), "an M at 72 pt advances {}", xs[1]);
    }

    #[test]
    fn a_character_no_font_has_is_a_box() {
        let mut t = FontText::new();
        let img = line(&mut t, &font(12), "\u{10FFFF}");
        assert!(ink_box(&img).is_some());
        assert_eq!(t.slots.len(), 1);
    }

    /// Vertical text in an installed East Asian font. The pictures are of
    /// each character's cell as the editor turns it.
    #[test]
    fn vertical_east_asian_characters_stand_upright_after_the_turn() {
        let family = "Noto Sans CJK JP";
        if !fonts::families().iter().any(|f| f == family) {
            println!("skipped: {family} is not installed");
            return;
        }
        let mut t = FontText::new();
        for antialias in [false, true] {
            let flat = Font { family: family.into(), antialias, ..font(12) };
            let down = Font { vertical: true, ..flat.clone() };
            let mut cell = |c: &str| {
                assert_eq!(bounds(&mut t, &flat, c), bounds(&mut t, &down, c), "{c}");
                let page = turned(&line(&mut t, &down, c));
                if !antialias {
                    println!("{c}:\n{}", picture(&page).join("\n"));
                }
                (ink_box(&page).expect("drawn"), page.w, page.h)
            };
            // "One", a single level bar: level on the page, and in the middle.
            let ((x0, y0, x1, y1), w, h) = cell("\u{4E00}");
            assert!(x1 - x0 > 4 * (y1 - y0), "{x0} {y0} {x1} {y1}");
            assert!((x0 + x1).abs_diff(w) <= 3 && (y0 + y1).abs_diff(h) <= 4, "{x0} {y0} {x1} {y1} in {w}x{h}");
            // The long vowel mark is level across and upright down.
            let ((x0, y0, x1, y1), ..) = cell("\u{30FC}");
            assert!(y1 - y0 > 4 * (x1 - x0), "{x0} {y0} {x1} {y1}");
            // The comma moves from the lower left to the upper right.
            let ((x0, y0, x1, y1), w, h) = cell("\u{3001}");
            assert!(x0 + x1 > w && y0 + y1 < h, "{x0} {y0} {x1} {y1} in {w}x{h}");
            // Latin letters stay as they are.
            assert!(line(&mut t, &flat, "Ag") == line(&mut t, &down, "Ag"));
        }
    }

    /// The bundled font takes the characters it lacks from others.
    #[test]
    fn mixed_text_measures_and_draws_across_faces() {
        if fonts::fallback('\u{3042}').is_none() || fonts::fallback('\u{D55C}').is_none() {
            println!("skipped: no installed font has U+3042 and U+D55C");
            return;
        }
        let mut t = FontText::new();
        for vertical in [false, true] {
            let f = Font { vertical, ..font(24) };
            let text = "A\u{3042}b\u{D55C}";
            let xs = bounds(&mut t, &f, text);
            assert!(xs.len() == 5 && xs.windows(2).all(|p| p[1] > p[0]), "{xs:?}");
            let img = line(&mut t, &f, text);
            assert!(t.slots.len() > 1);
            for (i, c) in text.chars().enumerate() {
                let ink =
                    (xs[i]..xs[i + 1]).any(|x| (0..img.h).any(|y| img.coverage[(y * img.w) as usize + x as usize] > 0));
                assert!(ink, "{c} is drawn in its cell");
            }
        }
    }

    fn at(view: &View, x: i32, y: i32) -> Pointer {
        Pointer::at(view, x, y, Mods::default(), Duration::ZERO)
    }

    #[test]
    fn the_editor_wraps_and_writes_the_text() {
        fn send<T: Send>() {}
        send::<FontText>();
        let mut ed = Editor::new(Document::new(200, 100, 0xFFFF_FFFF), Box::new(FontText::new()));
        let mut view = View::new(200, 100, 0);
        // Exactly the image: centred with no room to spare, it sits at the
        // view's top-left corner, so screen and image points agree.
        view.set_viewport(200, 100);
        let _ = ed.set_font(font(12));
        let _ = ed.select_tool(ToolId::Text);
        let p = at(&view, 10, 10);
        let _ = ed.pointer_down(&mut view, p, Button::Left);
        let p = at(&view, 70, 20);
        let _ = ed.pointer_move(&mut view, p);
        let _ = ed.pointer_up(&mut view, p, Button::Left);
        let _ = ed.text_input("word word word");
        let (_, h) = ed.status_size().expect("a box is open");
        let lh = FontText::new().line_height(ed.font());
        assert_eq!(h, 3 * lh, "three lines of one word each");
        let _ = ed.commit_pending();
        assert_eq!(ed.history().name(ed.history().current()), "Finish Text");
        let doc = ed.doc();
        let black_in = |y0: i32, y1: i32| (y0..y1).any(|y| (10..71).any(|x| doc.get(x, y) == Some(0xFF00_0000)));
        for k in 0..3 {
            assert!(black_in(10 + k * lh, 10 + (k + 1) * lh), "line {k}");
        }
        assert!(!black_in(10 + 3 * lh, 100));
        assert!((0..200).all(|x| (0..10).all(|y| doc.get(x, y) == Some(0xFFFF_FFFF))), "nothing above the box");
    }
}
