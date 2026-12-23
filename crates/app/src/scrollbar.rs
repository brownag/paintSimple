//! The canvas area's scroll bars, drawn by the program in the Windows 98
//! style: arrow buttons, a thumb sized to the visible part, a track in
//! the theme's dither, and a plain box where the two bars meet. Sizes are
//! in pixels at 100%, Windows 98's 16-pixel bars, times the UI scale.
//!
//! The geometry and the press tracking are pure and tested here; ui.rs
//! owns the window, its timer and the mouse capture, and scrolls the view
//! to the positions these functions return.

use crate::chrome::{Painter, contains, inset, rc};
use crate::sys::RECT;
use paint_core::View;

/// A bar's thickness and an arrow button's length, at 100%.
pub const SIZE: i32 = 16;
/// The shortest thumb, at 100%.
const MIN_THUMB: i32 = 8;
/// Pixels one arrow click scrolls, at 100%.
pub const ARROW_STEP: i32 = 16;
/// A held arrow or track steps again after this many milliseconds, then
/// every [`REPEAT_MS`].
pub const FIRST_DELAY_MS: u32 = 250;
pub const REPEAT_MS: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The left or up arrow.
    Back,
    /// The right or down arrow.
    Forward,
    /// The track before the thumb.
    PageBack,
    /// The track after the thumb.
    PageForward,
    Thumb,
}

/// One bar: where it is in the canvas area and what it shows, all in
/// pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub axis: Axis,
    pub rect: RECT,
    /// The content's length, the visible part's, and the scroll position.
    pub content: i32,
    pub page: i32,
    pub pos: i32,
    pub scale: i32,
}

/// `a * b / c`, rounded to nearest, for non-negative values.
fn mul_div(a: i32, b: i32, c: i32) -> i32 {
    ((2 * a as i64 * b as i64 + c as i64) / (2 * c as i64)) as i32
}

impl Bar {
    /// The bar's start and end along its axis.
    fn along(&self) -> (i32, i32) {
        match self.axis {
            Axis::Horizontal => (self.rect.left, self.rect.right),
            Axis::Vertical => (self.rect.top, self.rect.bottom),
        }
    }

    /// A rectangle spanning the bar's thickness, from `a` to `b` along it.
    fn span(&self, a: i32, b: i32) -> RECT {
        match self.axis {
            Axis::Horizontal => rc(a, self.rect.top, b, self.rect.bottom),
            Axis::Vertical => rc(self.rect.left, a, self.rect.right, b),
        }
    }

    /// An arrow button's length: [`SIZE`], or half the bar where the bar
    /// is shorter than two buttons, as Windows shrinks them.
    pub fn arrow_len(&self) -> i32 {
        let (a, b) = self.along();
        (SIZE * self.scale).min((b - a) / 2)
    }

    /// The track between the arrows, along the axis.
    pub fn track(&self) -> (i32, i32) {
        let (a, b) = self.along();
        let n = self.arrow_len();
        (a + n, b - n)
    }

    pub fn max_pos(&self) -> i32 {
        (self.content - self.page).max(0)
    }

    /// The thumb's start and end along the axis: its length is the
    /// track's times the visible share of the content, at least
    /// `MIN_THUMB`; none when the track is shorter than that.
    pub fn thumb(&self) -> Option<(i32, i32)> {
        let (t0, t1) = self.track();
        let len = t1 - t0;
        let min = MIN_THUMB * self.scale;
        if len < min || self.content <= 0 {
            return None;
        }
        let size = mul_div(len, self.page.clamp(0, self.content), self.content).clamp(min, len);
        let max = self.max_pos();
        let off = if max == 0 { 0 } else { mul_div(len - size, self.pos.clamp(0, max), max) };
        Some((t0 + off, t0 + off + size))
    }

    /// The scroll position that puts the thumb's start at `start`, the
    /// inverse of [`thumb`](Self::thumb).
    pub fn pos_for_thumb(&self, start: i32) -> i32 {
        let Some((a, b)) = self.thumb() else { return self.pos };
        let (t0, t1) = self.track();
        let free = t1 - t0 - (b - a);
        if free <= 0 {
            return self.pos;
        }
        mul_div((start - t0).clamp(0, free), self.max_pos(), free)
    }

    /// The part at area point `(x, y)`, if it is on the bar.
    pub fn hit(&self, x: i32, y: i32) -> Option<Part> {
        if !contains(&self.rect, x, y) {
            return None;
        }
        let at = if self.axis == Axis::Horizontal { x } else { y };
        let (t0, t1) = self.track();
        Some(if at < t0 {
            Part::Back
        } else if at >= t1 {
            Part::Forward
        } else {
            match self.thumb() {
                Some((a, _)) if at < a => Part::PageBack,
                Some((_, b)) if at >= b => Part::PageForward,
                Some(_) => Part::Thumb,
                None if at < (t0 + t1) / 2 => Part::PageBack,
                None => Part::PageForward,
            }
        })
    }

    /// Where a part is drawn; none for a thumb the track cannot hold.
    pub fn part_rect(&self, part: Part) -> Option<RECT> {
        let (a, b) = self.along();
        let (t0, t1) = self.track();
        let thumb = self.thumb();
        let (lo, hi) = match (part, thumb) {
            (Part::Back, _) => (a, t0),
            (Part::Forward, _) => (t1, b),
            (Part::Thumb, Some(th)) => th,
            (Part::Thumb, None) => return None,
            (Part::PageBack, Some((s, _))) => (t0, s),
            (Part::PageForward, Some((_, e))) => (e, t1),
            (Part::PageBack, None) => (t0, (t0 + t1) / 2),
            (Part::PageForward, None) => ((t0 + t1) / 2, t1),
        };
        Some(self.span(lo, hi))
    }

    /// The position one step of `part` moves to, clamped.
    fn step(&self, part: Part) -> i32 {
        let d = match part {
            Part::Back => -ARROW_STEP * self.scale,
            Part::Forward => ARROW_STEP * self.scale,
            Part::PageBack => -self.page,
            Part::PageForward => self.page,
            Part::Thumb => 0,
        };
        (self.pos + d).clamp(0, self.max_pos())
    }
}

/// Which bars content `cw` x `ch` needs in an area `aw` x `ah`, with bars
/// `bar` thick: (horizontal, vertical). A bar takes room from the other
/// axis, which can make the other bar needed too.
pub fn needed(aw: i32, ah: i32, cw: i32, ch: i32, bar: i32) -> (bool, bool) {
    let (mut h, mut v) = (false, false);
    for _ in 0..3 {
        h = cw > aw - if v { bar } else { 0 };
        v = ch > ah - if h { bar } else { 0 };
    }
    (h, v)
}

/// A button press being tracked on a bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    axis: Axis,
    part: Part,
    /// For the thumb: the pointer's distance from the thumb's start.
    grab: i32,
    /// The pointer, in area coordinates.
    at: (i32, i32),
}

/// The canvas area's bars: the area's size, which bars show, and a press
/// on one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollBars {
    pub area_w: i32,
    pub area_h: i32,
    /// Horizontal, vertical.
    pub shown: (bool, bool),
    press: Option<Press>,
}

/// The scroll position a press or a drag asks for on one axis.
pub type Scroll = Option<(Axis, i32)>;

impl ScrollBars {
    /// Shows the bars content `cw` x `ch` needs; returns the viewport left
    /// for the view between them.
    pub fn fit(&mut self, cw: i32, ch: i32, s: i32) -> (i32, i32) {
        let bar = SIZE * s;
        self.shown = needed(self.area_w, self.area_h, cw, ch, bar);
        let vw = self.area_w - if self.shown.1 { bar } else { 0 };
        let vh = self.area_h - if self.shown.0 { bar } else { 0 };
        (vw.max(0), vh.max(0))
    }

    /// The bars shown, horizontal first, for `view` at UI scale `s`; the
    /// view's viewport must be what [`fit`](Self::fit) returned.
    pub fn bars(&self, view: &View, s: i32) -> [Option<Bar>; 2] {
        let (vw, vh) = (view.viewport_w, view.viewport_h);
        let bar = SIZE * s;
        let h = self.shown.0.then(|| Bar {
            axis: Axis::Horizontal,
            rect: rc(0, vh, vw, vh + bar),
            content: view.content_w(),
            page: vw,
            pos: view.scroll_x,
            scale: s,
        });
        let v = self.shown.1.then(|| Bar {
            axis: Axis::Vertical,
            rect: rc(vw, 0, vw + bar, vh),
            content: view.content_h(),
            page: vh,
            pos: view.scroll_y,
            scale: s,
        });
        [h, v]
    }

    /// The box where the two bars meet.
    pub fn corner(&self, view: &View) -> Option<RECT> {
        (self.shown.0 && self.shown.1).then(|| rc(view.viewport_w, view.viewport_h, self.area_w, self.area_h))
    }

    fn bar(&self, view: &View, s: i32, axis: Axis) -> Option<Bar> {
        self.bars(view, s)[usize::from(axis == Axis::Vertical)]
    }

    /// A button went down at `(x, y)`: tracks it if it is on a bar and
    /// returns the position its first step scrolls to.
    pub fn press(&mut self, view: &View, s: i32, x: i32, y: i32) -> Scroll {
        for b in self.bars(view, s).into_iter().flatten() {
            let Some(part) = b.hit(x, y) else { continue };
            let along = if b.axis == Axis::Horizontal { x } else { y };
            let grab = b.thumb().map_or(0, |(a, _)| along - a);
            self.press = Some(Press { axis: b.axis, part, grab, at: (x, y) });
            return (part != Part::Thumb).then(|| (b.axis, b.step(part)));
        }
        None
    }

    /// Whether a press is being tracked.
    pub fn pressing(&self) -> bool {
        self.press.is_some()
    }

    /// Whether the pressed arrow or track piece shows pressed: the
    /// pointer is still over it.
    fn pressed_part(&self, view: &View, s: i32) -> Option<(Axis, Part)> {
        let p = self.press?;
        let b = self.bar(view, s, p.axis)?;
        (p.part == Part::Thumb || b.hit(p.at.0, p.at.1) == Some(p.part)).then_some((p.axis, p.part))
    }

    /// The pointer moved to `(x, y)` with the button held: a dragged
    /// thumb asks for the position under it.
    pub fn drag(&mut self, view: &View, s: i32, x: i32, y: i32) -> Scroll {
        let p = self.press.as_mut()?;
        p.at = (x, y);
        let p = *p;
        if p.part != Part::Thumb {
            return None;
        }
        let b = self.bar(view, s, p.axis)?;
        let along = if p.axis == Axis::Horizontal { x } else { y };
        Some((p.axis, b.pos_for_thumb(along - p.grab)))
    }

    /// The repeat timer fired: one more step while the pointer stays on
    /// the pressed arrow, or on the track piece on the same side of the
    /// thumb, which stops the paging once the thumb reaches the pointer.
    pub fn repeat(&mut self, view: &View, s: i32) -> Scroll {
        let p = self.press?;
        if p.part == Part::Thumb {
            return None;
        }
        let b = self.bar(view, s, p.axis)?;
        (b.hit(p.at.0, p.at.1) == Some(p.part)).then(|| (p.axis, b.step(p.part)))
    }

    /// The button came up or the capture was lost; returns whether a
    /// press was being tracked.
    pub fn release(&mut self) -> bool {
        self.press.take().is_some()
    }

    /// Draws the bars and the corner box: buttons and the thumb raised as
    /// Windows 98's `EDGE_RAISED`, a pressed arrow flat with its arrow
    /// moved down and right, the track in the dither of ButtonHilight and
    /// ButtonFace (jspaint's `--checker`), a pressed track piece inverted.
    pub fn paint(&self, p: &mut Painter, view: &View, s: i32) {
        let t = p.theme();
        let pressed = self.pressed_part(view, s);
        for b in self.bars(view, s).into_iter().flatten() {
            let down = |part| pressed == Some((b.axis, part));
            for part in [Part::PageBack, Part::PageForward] {
                if let Some(r) = b.part_rect(part) {
                    let (a, c) = if down(part) { (!t.hilight, !t.face) } else { (t.hilight, t.face) };
                    p.checker(r, b.rect.left, b.rect.top, 0xFF00_0000 | a, 0xFF00_0000 | c);
                }
            }
            if let Some(r) = b.part_rect(Part::Thumb) {
                raised_button(p, r);
            }
            let (back, forward) = match b.axis {
                Axis::Horizontal => (&LEFT[..], &RIGHT[..]),
                Axis::Vertical => (&UP[..], &DOWN[..]),
            };
            for (part, glyph) in [(Part::Back, back), (Part::Forward, forward)] {
                let Some(r) = b.part_rect(part) else { continue };
                let on = down(part);
                if on {
                    p.fill(r, t.face);
                    p.ring(r, t.shadow, t.shadow);
                } else {
                    raised_button(p, r);
                }
                let (gw, gh) = (glyph[0].len() as i32, glyph.len() as i32);
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                if w >= (gw + 2) * s && h >= (gh + 2) * s {
                    let shift = if on { s } else { 0 };
                    let x = r.left + (w / s - gw) / 2 * s + shift;
                    let y = r.top + (h / s - gh) / 2 * s + shift;
                    p.mask(glyph, x, y, t.text);
                }
            }
        }
        if let Some(r) = self.corner(view) {
            p.fill(r, t.face);
        }
    }
}

/// A scroll bar button or thumb: ButtonLight and ButtonDkShadow outside,
/// ButtonHilight and ButtonShadow inside.
fn raised_button(p: &mut Painter, r: RECT) {
    let (s, t) = (p.scale(), p.theme());
    p.fill(r, t.face);
    p.ring(r, t.light, t.dk_shadow);
    p.ring(inset(r, s), t.hilight, t.shadow);
}

/// The arrows, as Windows 98 draws them in a 16-pixel button.
const UP: [&str; 4] = ["...#...", "..###..", ".#####.", "#######"];
const DOWN: [&str; 4] = ["#######", ".#####.", "..###..", "...#..."];
const LEFT: [&str; 7] = ["...#", "..##", ".###", "####", ".###", "..##", "...#"];
const RIGHT: [&str; 7] = ["#...", "##..", "###.", "####", "###.", "##..", "#..."];

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(len: i32, content: i32, page: i32, pos: i32) -> Bar {
        Bar { axis: Axis::Vertical, rect: rc(0, 0, SIZE, len), content, page, pos, scale: 1 }
    }

    #[test]
    fn bars_appear_when_the_content_needs_them() {
        assert_eq!(needed(500, 400, 500, 400, 16), (false, false), "exactly fits");
        assert_eq!(needed(500, 400, 501, 300, 16), (true, false));
        // The horizontal bar takes 16 rows, which the content then needs.
        assert_eq!(needed(500, 400, 501, 390, 16), (true, true));
        assert_eq!(needed(500, 400, 490, 401, 16), (true, true), "and the other way round");
        assert_eq!(needed(500, 400, 484, 401, 16), (false, true));
        assert_eq!(needed(10, 10, 100, 100, 16), (true, true), "an area smaller than a bar");
    }

    #[test]
    fn fit_leaves_the_viewport_between_the_bars() {
        let mut sb = ScrollBars { area_w: 500, area_h: 400, ..Default::default() };
        assert_eq!(sb.fit(400, 300, 2), (500, 400));
        assert_eq!(sb.fit(600, 300, 2), (500, 400 - 32));
        assert_eq!(sb.fit(600, 900, 2), (500 - 32, 400 - 32));
        let mut v = View::new(10, 10, 0);
        v.set_viewport(468, 368);
        assert_eq!(sb.corner(&v), Some(rc(468, 368, 500, 400)));
    }

    #[test]
    fn thumb_spans_the_track_by_the_visible_share() {
        // A 216-pixel bar: arrows of 16, a track of 184.
        let b = bar(216, 400, 200, 0);
        assert_eq!(b.track(), (16, 200));
        assert_eq!(b.thumb(), Some((16, 108)), "half the content shows: half the track");
        assert_eq!(bar(216, 400, 200, 200).thumb(), Some((108, 200)), "at the end");
        assert_eq!(bar(216, 100_000, 200, 0).thumb(), Some((16, 24)), "never shorter than 8");
        assert_eq!(bar(20, 400, 200, 0).thumb(), None, "no room between the arrows");
        assert_eq!(bar(20, 400, 200, 0).arrow_len(), 10, "arrows share a short bar");
    }

    #[test]
    fn dragging_the_thumb_inverts_its_placement() {
        for (content, page) in [(400, 200), (1000, 150), (100_000, 200), (190, 180)] {
            let b = bar(216, content, page, 0);
            let (a, _) = b.thumb().unwrap();
            assert_eq!(b.pos_for_thumb(a), 0);
            assert_eq!(b.pos_for_thumb(a - 50), 0, "clamped before the track");
            let end = bar(216, content, page, b.max_pos()).thumb().unwrap().0;
            assert_eq!(b.pos_for_thumb(end), b.max_pos());
            assert_eq!(b.pos_for_thumb(end + 50), b.max_pos(), "clamped past it");
            for pos in 0..=b.max_pos() {
                let at = bar(216, content, page, pos).thumb().unwrap().0;
                let back = b.pos_for_thumb(at);
                // Where the track has fewer free pixels than positions, a
                // pixel stands for several, all within one pixel's worth.
                let per_px = b.max_pos() / (184 - (b.thumb().unwrap().1 - a)).max(1) + 1;
                assert!((back - pos).abs() <= per_px, "{content}/{page}: {pos} -> {at} -> {back}");
                assert_eq!(bar(216, content, page, back).thumb().unwrap().0, at);
            }
        }
    }

    #[test]
    fn hit_finds_each_part() {
        let b = bar(216, 400, 200, 100);
        let (a, e) = b.thumb().unwrap();
        assert_eq!(b.hit(8, 0), Some(Part::Back));
        assert_eq!(b.hit(8, 15), Some(Part::Back));
        assert_eq!(b.hit(8, 16), Some(Part::PageBack));
        assert_eq!(b.hit(8, a), Some(Part::Thumb));
        assert_eq!(b.hit(8, e - 1), Some(Part::Thumb));
        assert_eq!(b.hit(8, e), Some(Part::PageForward));
        assert_eq!(b.hit(8, 200), Some(Part::Forward));
        assert_eq!(b.hit(8, 216), None);
        assert_eq!(b.hit(16, 100), None);
        for part in [Part::Back, Part::PageBack, Part::Thumb, Part::PageForward, Part::Forward] {
            let r = b.part_rect(part).unwrap();
            assert_eq!(b.hit(r.left, r.top), Some(part), "{part:?}");
            assert_eq!(b.hit(r.right - 1, r.bottom - 1), Some(part), "{part:?}");
        }
    }

    /// A view whose content needs a vertical bar only: 2000 rows of
    /// content in a 300 x 400 area.
    fn tall() -> (ScrollBars, View) {
        let mut sb = ScrollBars { area_w: 300, area_h: 400, ..Default::default() };
        let mut v = View::new(100, 2000, 0);
        let (vw, vh) = sb.fit(v.content_w(), v.content_h(), 1);
        v.set_viewport(vw, vh);
        assert_eq!(sb.shown, (false, true));
        (sb, v)
    }

    #[test]
    fn arrows_step_and_repeat_while_held_over_them() {
        let (mut sb, mut v) = tall();
        let down = (300 - 8, 400 - 8);
        let Some((Axis::Vertical, pos)) = sb.press(&v, 1, down.0, down.1) else { panic!() };
        assert_eq!(pos, ARROW_STEP);
        v.scroll_y = pos;
        assert_eq!(sb.repeat(&v, 1), Some((Axis::Vertical, 2 * ARROW_STEP)));
        // Off the arrow: no steps, and it no longer shows pressed.
        assert_eq!(sb.drag(&v, 1, 100, 100), None);
        assert_eq!(sb.repeat(&v, 1), None);
        assert_eq!(sb.pressed_part(&v, 1), None);
        // Back on it: stepping resumes.
        sb.drag(&v, 1, down.0, down.1);
        assert_eq!(sb.pressed_part(&v, 1), Some((Axis::Vertical, Part::Forward)));
        assert!(sb.repeat(&v, 1).is_some());
        assert!(sb.release());
        assert_eq!(sb.repeat(&v, 1), None);
        assert!(!sb.release());
    }

    #[test]
    fn the_track_pages_until_the_thumb_reaches_the_pointer() {
        let (mut sb, mut v) = tall();
        let at = (300 - 8, 300);
        let mut pages = 0;
        let mut step = sb.press(&v, 1, at.0, at.1);
        while let Some((_, pos)) = step {
            assert_eq!(pos, (v.scroll_y + v.viewport_h).min(v.max_scroll_y()));
            v.scroll_y = pos;
            pages += 1;
            step = sb.repeat(&v, 1);
        }
        let b = sb.bars(&v, 1)[1].unwrap();
        assert!(pages > 1, "{pages} pages");
        assert_eq!(b.hit(at.0, at.1), Some(Part::Thumb), "stopped with the thumb under the pointer");
        assert!(v.scroll_y < v.max_scroll_y(), "short of the end");
    }

    #[test]
    fn a_dragged_thumb_follows_the_pointer() {
        let (mut sb, v) = tall();
        let b = sb.bars(&v, 1)[1].unwrap();
        let (a, _) = b.thumb().unwrap();
        assert_eq!(sb.press(&v, 1, 292, a + 3), None, "pressing the thumb scrolls nothing");
        let Some((Axis::Vertical, pos)) = sb.drag(&v, 1, 292, a + 3 + 100) else { panic!() };
        assert_eq!(pos, b.pos_for_thumb(a + 100));
        assert!(pos > 0);
        assert_eq!(sb.drag(&v, 1, 292, 10_000), Some((Axis::Vertical, b.max_pos())));
        assert_eq!(sb.drag(&v, 1, 292, -10_000), Some((Axis::Vertical, 0)));
        // Far to the side of the bar it still follows the pointer's height.
        assert_eq!(sb.drag(&v, 1, 0, a + 3 + 100), Some((Axis::Vertical, pos)));
    }
}
