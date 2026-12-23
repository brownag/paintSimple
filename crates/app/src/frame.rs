//! The main window's frame, drawn by the program: a Windows 98 border, the
//! caption with its gradient, icon, title and minimise,
//! maximise-or-restore and close buttons.
//!
//! This module holds the frame's geometry, its hit test and its drawing.
//! The window code that drives them arrives in cross-platform milestone 3;
//! the Win32 version is `git show master:crates/app/src/frame.rs`. The hit
//! test answers `HTMAXBUTTON` over the maximise button, which is what makes
//! Windows 11 offer its snap layouts there.
//!
//! Geometry at 100%, measured from Windows 98 (jspaint's
//! `images/mspaint-win98-reference.png`): a 4-pixel border (two bevel
//! rings and two of ActiveBorder, or InactiveBorder while the app is
//! inactive), an 18-pixel caption, the icon 2 pixels in, 16 x 14
//! buttons 2 pixels from the caption's top and right with 2 between
//! Maximise and Close.

use crate::art;
use crate::draw::{self, CAPTION_BUTTON, Caption, Glyph, contains, rc};
use crate::shared::Theme;
use crate::sys::{
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTNOWHERE,
    HTRIGHT, HTSYSMENU, HTTOP, HTTOPLEFT, HTTOPRIGHT, RECT,
};
use crate::uitext::HFONT;

/// The border's thickness and the caption's height, at 100%.
pub const BORDER: i32 = 4;
pub const CAPTION: i32 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// Where the parts of the frame are, in screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub scale: i32,
    /// The window rectangle.
    pub window: RECT,
    /// The part of it that shows: a maximised window overhangs its
    /// monitor's work area by the system's frame width.
    pub visible: RECT,
    pub maximized: bool,
    /// The border's thickness; 0 when maximised or hidden (fullscreen).
    pub border: i32,
    pub caption: RECT,
    pub icon: RECT,
    pub minimize: RECT,
    pub maximize: RECT,
    pub close: RECT,
    pub client: RECT,
}

impl Geometry {
    /// The frame of a window at `window` (screen pixels), at `scale`;
    /// `work` is the monitor's work area when maximised.
    pub fn new(window: RECT, scale: i32, maximized: bool, work: RECT, hidden: bool) -> Self {
        let s = scale;
        let visible = if maximized && !hidden { intersect(window, work) } else { window };
        let border = if maximized || hidden { 0 } else { BORDER * s };
        let caption_h = if hidden { 0 } else { CAPTION * s };
        let caption =
            rc(visible.left + border, visible.top + border, visible.right - border, visible.top + border + caption_h);
        let (bw, bh) = (CAPTION_BUTTON.0 * s, CAPTION_BUTTON.1 * s);
        let top = caption.top + 2 * s;
        let close = rc(caption.right - 2 * s - bw, top, caption.right - 2 * s, top + bh);
        let maximize = rc(close.left - 2 * s - bw, top, close.left - 2 * s, top + bh);
        let minimize = rc(maximize.left - bw, top, maximize.left, top + bh);
        let icon_top = caption.top + (caption_h - 16 * s) / 2;
        let icon = rc(caption.left + 2 * s, icon_top, caption.left + 18 * s, icon_top + 16 * s);
        let mut client = rc(visible.left + border, caption.bottom, visible.right - border, visible.bottom - border);
        client.right = client.right.max(client.left);
        client.bottom = client.bottom.max(client.top);
        Self { scale, window, visible, maximized, border, caption, icon, minimize, maximize, close, client }
    }

    fn button(&self, b: Button) -> RECT {
        match b {
            Button::Minimize => self.minimize,
            Button::Maximize => self.maximize,
            Button::Close => self.close,
        }
    }

    /// What is at screen point `(x, y)`: an `HT*` value.
    pub fn hit(&self, x: i32, y: i32, hidden: bool) -> u32 {
        if !contains(&self.window, x, y) {
            return HTNOWHERE;
        }
        if hidden {
            return HTCLIENT;
        }
        if contains(&self.close, x, y) {
            return HTCLOSE;
        }
        if contains(&self.maximize, x, y) {
            return HTMAXBUTTON;
        }
        if contains(&self.minimize, x, y) {
            return HTMINBUTTON;
        }
        if self.border > 0 {
            let v = &self.visible;
            let b = self.border;
            // Corners reach along each edge as far as the border and the
            // caption together, so they are easy to grab.
            let corner = (CAPTION + BORDER) * self.scale;
            let (top, bottom) = (y < v.top + b, y >= v.bottom - b);
            let (left, right) = (x < v.left + b, x >= v.right - b);
            let near_left = x < v.left + corner;
            let near_right = x >= v.right - corner;
            let near_top = y < v.top + corner;
            let near_bottom = y >= v.bottom - corner;
            if top || bottom || left || right {
                return match () {
                    _ if (top && near_left) || (left && near_top) => HTTOPLEFT,
                    _ if (top && near_right) || (right && near_top) => HTTOPRIGHT,
                    _ if (bottom && near_left) || (left && near_bottom) => HTBOTTOMLEFT,
                    _ if (bottom && near_right) || (right && near_bottom) => HTBOTTOMRIGHT,
                    _ if top => HTTOP,
                    _ if bottom => HTBOTTOM,
                    _ if left => HTLEFT,
                    _ => HTRIGHT,
                };
            }
        }
        if contains(&self.icon, x, y) {
            return HTSYSMENU;
        }
        if contains(&self.caption, x, y) {
            return HTCAPTION;
        }
        HTCLIENT
    }
}

fn intersect(a: RECT, b: RECT) -> RECT {
    let r = rc(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom));
    if r.left >= r.right || r.top >= r.bottom { a } else { r }
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn draw_frame(
    p: &mut draw::Painter,
    g: &Geometry,
    t: &Theme,
    sh: impl Fn(RECT) -> RECT,
    title: &str,
    font: HFONT,
    active: bool,
    pressed: impl Fn(Button) -> bool,
) {
    let s = g.scale;
    if g.border > 0 {
        let v = sh(g.visible);
        p.window_edge(v);
        let border = if active { t.active_border } else { t.inactive_border };
        p.frame(draw::inset(v, 2 * s), border);
        p.frame(draw::inset(v, 3 * s), border);
    }
    let maximize = if g.maximized { Glyph::Restore } else { Glyph::Maximize };
    let caption = Caption {
        rect: sh(g.caption),
        title,
        active,
        icon: Some(&art::ICON_16),
        buttons: vec![
            (Glyph::Minimize, sh(g.minimize), pressed(Button::Minimize)),
            (maximize, sh(g.maximize), pressed(Button::Maximize)),
            (Glyph::Close, sh(g.close), pressed(Button::Close)),
        ],
    };
    p.caption(&caption, font);
}

fn button_at(g: &Geometry, x: i32, y: i32) -> Option<Button> {
    [Button::Minimize, Button::Maximize, Button::Close].into_iter().find(|&b| contains(&g.button(b), x, y))
}

fn button_for_hit(hit: u32) -> Option<Button> {
    match hit {
        HTMINBUTTON => Some(Button::Minimize),
        HTMAXBUTTON => Some(Button::Maximize),
        HTCLOSE => Some(Button::Close),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(s: i32) -> Geometry {
        Geometry::new(rc(100, 50, 100 + 567 * s, 50 + 402 * s), s, false, RECT::default(), false)
    }

    /// The Windows 98 screenshot's frame at 100%: caption rows 4 to 21,
    /// buttons at x 511, 527 and 545 of a 567-pixel window, 6 to 19 high.
    #[test]
    fn matches_windows_98() {
        let g = Geometry::new(rc(0, 0, 567, 402), 1, false, RECT::default(), false);
        assert_eq!(g.caption, rc(4, 4, 563, 22));
        assert_eq!(g.client, rc(4, 22, 563, 398));
        assert_eq!(g.minimize, rc(511, 6, 527, 20));
        assert_eq!(g.maximize, rc(527, 6, 543, 20));
        assert_eq!(g.close, rc(545, 6, 561, 20));
        assert_eq!(g.icon, rc(6, 5, 22, 21));
    }

    #[test]
    fn hit_test_finds_each_part() {
        for s in [1, 2] {
            let g = geo(s);
            let mid = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            let at = |(x, y): (i32, i32)| g.hit(x, y, false);
            assert_eq!(at(mid(g.close)), HTCLOSE);
            assert_eq!(at(mid(g.maximize)), HTMAXBUTTON);
            assert_eq!(at(mid(g.minimize)), HTMINBUTTON);
            assert_eq!(at(mid(g.icon)), HTSYSMENU);
            assert_eq!(at(mid(g.caption)), HTCAPTION);
            assert_eq!(at(mid(g.client)), HTCLIENT);
            let w = g.window;
            assert_eq!(at((w.left, w.top)), HTTOPLEFT);
            assert_eq!(at((w.right - 1, w.bottom - 1)), HTBOTTOMRIGHT);
            assert_eq!(at((w.left, (w.top + w.bottom) / 2)), HTLEFT);
            assert_eq!(at(((w.left + w.right) / 2, w.top)), HTTOP);
            assert_eq!(at(((w.left + w.right) / 2, w.bottom - 1)), HTBOTTOM);
            assert_eq!(at((w.right - 1, (w.top + w.bottom) / 2)), HTRIGHT);
            assert_eq!(at((w.right, w.bottom)), HTNOWHERE);
            // The top-right corner zone reaches down the right edge.
            assert_eq!(at((w.right - 1, w.top + 10 * s)), HTTOPRIGHT);
            // Every pixel of the maximise button answers HTMAXBUTTON, the
            // hit snap layouts look for.
            for y in g.maximize.top..g.maximize.bottom {
                for x in g.maximize.left..g.maximize.right {
                    assert_eq!(at((x, y)), HTMAXBUTTON, "{x},{y} at scale {s}");
                }
            }
        }
    }

    /// Maximised, the frame's border is off the screen and the caption
    /// sits at the work area's top; nothing resizes.
    #[test]
    fn maximised_frame() {
        let work = rc(0, 0, 1920, 1040);
        let g = Geometry::new(rc(-8, -8, 1928, 1048), 1, true, work, false);
        assert_eq!(g.visible, work);
        assert_eq!(g.caption, rc(0, 0, 1920, 18));
        assert_eq!(g.client, rc(0, 18, 1920, 1040));
        assert_eq!(g.hit(0, 500, false), HTCLIENT);
        assert_eq!(g.hit(5, 5, false), HTSYSMENU);
    }

    #[test]
    fn hidden_frame_is_all_client() {
        let g = Geometry::new(rc(0, 0, 800, 600), 2, false, RECT::default(), true);
        assert_eq!(g.client, rc(0, 0, 800, 600));
        assert_eq!(g.hit(1, 1, true), HTCLIENT);
    }
}
