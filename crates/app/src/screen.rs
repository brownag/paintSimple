//! View > Fullscreen Image: the picture alone over the whole screen. (View >
//! Fullscreen Paint is `ui`'s: the frame goes and the window covers its
//! screen.)
//!
//! It shows the picture alone at 100% in the middle of the screen, over the
//! theme's desktop colour as jspaint draws it, until a key (not a held key's
//! repeats, nor Space or a modifier) or a click. It shows the picture as
//! composed, a floating selection in place, without marks. It zooms as the
//! canvas does: Ctrl+wheel at the pointer, and the zoom shortcuts (Ctrl+=,
//! Ctrl+-, the keypad's + and -, Ctrl+PgUp, Ctrl+PgDn) about the middle,
//! which therefore do not close it. A picture larger than the screen scrolls
//! as the canvas does: the wheel, Shift+wheel and the tilt wheel, a
//! middle-button drag, or a left drag with Space held; a pan that never moved
//! is a click.
//!
//! It is a mode of the program's window: [`Bitmap`] holds its view and takes
//! the events, and `ui` enters and leaves it.

use paint_core::render::{Scene, ViewColors, render_region};
use paint_core::{Editor, Rect, View};

use crate::commands::{self, Command, KeyMods};
use crate::sys::{VK_MENU, VK_SPACE};
use crate::ui::{WHEEL_NOTCH, whole};
use crate::window::{Event, MouseButton};

/// The picture as composed, without the marks drawn over it: the trait's
/// `marks` gives none.
struct Bare<'a>(&'a Editor);

impl Scene for Bare<'_> {
    fn size(&self) -> (u32, u32) {
        self.0.size()
    }

    fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
        self.0.compose_row(y, x0, out);
    }
}

/// The zoom a zoom shortcut gives from `pct`: the canvas's own shortcuts
/// (`commands::accelerator`).
fn zoom_key(vk: u16, m: KeyMods, pct: u32) -> Option<u32> {
    Some(match commands::accelerator(vk, m)? {
        Command::ZoomIn => View::ladder_step(pct, 1),
        Command::ZoomOut => View::ladder_step(pct, -1),
        Command::ZoomNormal => 100,
        Command::ZoomLarge => 400,
        _ => return None,
    })
}

pub struct Bitmap {
    pub view: View,
    background: u32,
    /// Space is held: a left press pans.
    space: bool,
    /// A pan under way: the pointer's last point, and whether it has moved
    /// the picture (a pan that has not is a click).
    pan: Option<((i32, i32), bool)>,
    /// The button whose press was seen here: only its release closes, so
    /// that the click that chose the menu item does not.
    press: Option<MouseButton>,
    /// Wheel travel not yet a whole pixel, x and y.
    wheel: (f32, f32),
    /// Ctrl+wheel travel not yet a whole zoom step, in notches.
    zoom_rest: f32,
}

impl Bitmap {
    /// The picture, `image` pixels, at 100% in a screen of `size`: centred,
    /// and where it is larger, its middle.
    pub fn new(image: (i32, i32), size: (i32, i32), background: u32) -> Self {
        let mut b = Self {
            view: View::new(image.0, image.1, 0),
            background,
            space: false,
            pan: None,
            press: None,
            wheel: (0.0, 0.0),
            zoom_rest: 0.0,
        };
        b.resize(size);
        b
    }

    /// The screen is `w` x `h`: the picture goes to its middle.
    pub fn resize(&mut self, (w, h): (i32, i32)) {
        let v = &mut self.view;
        v.set_viewport(w, h);
        v.scroll_x = v.max_scroll_x() / 2;
        v.scroll_y = v.max_scroll_y() / 2;
    }

    /// Whether the pointer shows that a drag would pan.
    pub fn panning(&self) -> bool {
        self.space || self.pan.is_some()
    }

    /// An event of the window, at the UI scale `scale`. True when it closes
    /// the picture.
    pub fn event(&mut self, e: &Event, scale: i32) -> bool {
        match *e {
            Event::Key { vk, down, repeat, mods } => {
                let m = KeyMods { ctrl: mods.ctrl, shift: mods.shift, alt: mods.alt };
                if vk == VK_MENU {
                } else if down && let Some(pct) = zoom_key(vk.0, m, self.view.zoom_pct) {
                    self.zoom(pct, None);
                } else if vk == VK_SPACE {
                    self.space = down;
                } else {
                    return down && !repeat;
                }
            }
            Event::Button { button, down: true, x, y, .. } if self.press.is_none() => {
                self.press = Some(button);
                if button == MouseButton::Middle || (button == MouseButton::Left && self.space) {
                    self.pan = Some(((x, y), false));
                }
            }
            Event::Button { button, down: false, .. } if self.press == Some(button) => {
                self.press = None;
                return !self.pan.take().is_some_and(|(_, moved)| moved);
            }
            Event::Move { x, y, buttons, .. } => {
                let Some((last, moved)) = self.pan else { return false };
                // Without the button the release went elsewhere.
                if !(buttons.left || buttons.middle) {
                    (self.pan, self.press) = (None, None);
                } else if (x, y) != last {
                    self.view.scroll_by(last.0 - x, last.1 - y);
                    self.pan = Some(((x, y), true));
                } else {
                    self.pan = Some((last, moved));
                }
            }
            Event::Wheel { dx, dy, x, y, mods } => {
                if mods.ctrl && dy != 0.0 {
                    let steps = whole(&mut self.zoom_rest, dy);
                    if steps != 0 {
                        let inside = x >= 0 && y >= 0 && x < self.view.viewport_w && y < self.view.viewport_h;
                        self.zoom(View::ladder_step(self.view.zoom_pct, steps), inside.then_some((x, y)));
                    }
                } else {
                    // Wheel towards the user scrolls down, with Shift right.
                    let (x, y) = if mods.shift { (dx - dy, 0.0) } else { (dx, -dy) };
                    let notch = (WHEEL_NOTCH * scale) as f32;
                    let sx = whole(&mut self.wheel.0, x * notch);
                    let sy = whole(&mut self.wheel.1, y * notch);
                    self.view.scroll_by(sx, sy);
                }
            }
            Event::Focus(false) => {
                // The releases go to the window that has the focus.
                (self.space, self.pan, self.press) = (false, None, None);
            }
            _ => {}
        }
        false
    }

    /// Zooms to `pct` about the point `at`, or about the middle.
    fn zoom(&mut self, pct: u32, at: Option<(i32, i32)>) {
        let v = &mut self.view;
        let (x, y) = at.unwrap_or((v.viewport_w / 2, v.viewport_h / 2));
        v.zoom_at(pct, x, y);
    }

    /// Draws the whole screen into `out`, its rows `stride` pixels apart.
    pub fn paint(&self, editor: &Editor, out: &mut [u32], stride: usize) {
        let all = Rect::new(0, 0, self.view.viewport_w, self.view.viewport_h);
        // `Bare` gives no marks, so no handle is drawn in its colour.
        let colors = ViewColors { workspace: self.background, canvas_handles: self.background };
        render_region(&Bare(editor), &self.view, all, colors, out, stride);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use paint_core::Mods;

    use super::*;
    use crate::sys::{VIRTUAL_KEY, VK_ADD, VK_ESCAPE, VK_NEXT, VK_OEM_PLUS, VK_PRIOR};
    use crate::window::Held;

    const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false };
    const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true };
    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false };

    /// A 4000 x 3000 picture on a 800 x 600 screen.
    fn large() -> Bitmap {
        Bitmap::new((4000, 3000), (800, 600), 0)
    }

    fn key(b: &mut Bitmap, vk: VIRTUAL_KEY, down: bool, repeat: bool, mods: Mods) -> bool {
        b.event(&Event::Key { vk, down, repeat, mods }, 1)
    }

    fn button(b: &mut Bitmap, button: MouseButton, down: bool, (x, y): (i32, i32)) -> bool {
        b.event(&Event::Button { button, down, clicks: 1, x, y, mods: NONE, time: Duration::ZERO }, 1)
    }

    fn drag(b: &mut Bitmap, (x, y): (i32, i32)) -> bool {
        let buttons = Held { left: true, ..Default::default() };
        b.event(&Event::Move { x, y, buttons, mods: NONE, time: Duration::ZERO }, 1)
    }

    fn roll(b: &mut Bitmap, (dx, dy): (f32, f32), (x, y): (i32, i32), mods: Mods) {
        assert!(!b.event(&Event::Wheel { dx, dy, x, y, mods }, 1));
    }

    fn scroll(b: &Bitmap) -> (i32, i32) {
        (b.view.scroll_x, b.view.scroll_y)
    }

    #[test]
    fn the_bitmap_sits_in_the_middle_at_100_percent() {
        let v = Bitmap::new((300, 200), (1920, 1080), 0).view;
        assert_eq!(v.zoom_pct, 100);
        assert_eq!(v.origin(), ((1920 - 300) / 2, (1080 - 200) / 2));
        // Larger than the screen: its middle shows, cut evenly.
        let v = Bitmap::new((4000, 1080), (1920, 1080), 0).view;
        assert_eq!(v.origin(), (-(4000 - 1920) / 2, 0));
        assert_eq!(v.screen_to_image(960, 540), (2000, 540));
    }

    #[test]
    fn zoom_keys_zoom_and_repeat_and_other_keys_close() {
        let mut b = large();
        assert!(!key(&mut b, VK_OEM_PLUS, true, false, CTRL));
        let one = b.view.zoom_pct;
        assert!(one > 100);
        assert!(!key(&mut b, VK_OEM_PLUS, true, true, CTRL));
        assert!(b.view.zoom_pct > one, "a held key zooms on");
        assert!(!key(&mut b, VK_PRIOR, true, false, CTRL));
        assert_eq!(b.view.zoom_pct, 100);
        assert!(!key(&mut b, VK_NEXT, true, false, CTRL));
        assert_eq!(b.view.zoom_pct, 400);
        assert!(!key(&mut b, VK_ADD, true, false, NONE));
        assert!(b.view.zoom_pct > 400);
        // Space and Alt do nothing, nor do releases or repeats.
        for (vk, down, repeat) in [(VK_SPACE, true, false), (VK_SPACE, false, false), (VK_MENU, true, false)] {
            assert!(!key(&mut b, vk, down, repeat, NONE));
        }
        assert!(!key(&mut b, VK_ESCAPE, true, true, NONE));
        assert!(!key(&mut b, VK_ESCAPE, false, false, NONE));
        assert!(key(&mut b, VK_ESCAPE, true, false, NONE));
    }

    #[test]
    fn a_click_closes_on_release_and_only_after_its_press() {
        for mouse in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            let mut b = large();
            assert!(!button(&mut b, mouse, false, (5, 5)), "the release of the press that opened it");
            assert!(!button(&mut b, mouse, true, (5, 5)));
            assert!(button(&mut b, mouse, false, (5, 5)));
        }
    }

    #[test]
    fn a_pan_that_moved_stays_and_one_that_did_not_is_a_click() {
        for (mouse, space) in [(MouseButton::Middle, false), (MouseButton::Left, true)] {
            let mut b = large();
            if space {
                key(&mut b, VK_SPACE, true, false, NONE);
            }
            let at = scroll(&b);
            assert!(!button(&mut b, mouse, true, (100, 100)));
            assert!(b.panning());
            assert!(!drag(&mut b, (90, 70)));
            assert_eq!(scroll(&b), (at.0 + 10, at.1 + 30));
            assert!(!button(&mut b, mouse, false, (90, 70)), "a pan is no click");
            button(&mut b, mouse, true, (100, 100));
            drag(&mut b, (100, 100));
            assert!(button(&mut b, mouse, false, (100, 100)));
        }
        // A left drag without Space does not pan.
        let mut b = large();
        let at = scroll(&b);
        button(&mut b, MouseButton::Left, true, (100, 100));
        drag(&mut b, (50, 50));
        assert_eq!(scroll(&b), at);
        // A lost focus ends a pan and forgets its press.
        key(&mut b, VK_SPACE, true, false, NONE);
        b.event(&Event::Focus(false), 1);
        assert!(!b.panning());
        assert!(!button(&mut b, MouseButton::Left, false, (50, 50)));
    }

    #[test]
    fn the_wheel_scrolls_and_with_ctrl_zooms_about_the_pointer() {
        let mut b = large();
        let (x, y) = scroll(&b);
        roll(&mut b, (0.0, -1.0), (0, 0), NONE);
        assert_eq!(scroll(&b), (x, y + WHEEL_NOTCH));
        roll(&mut b, (0.0, -1.0), (0, 0), SHIFT);
        assert_eq!(scroll(&b), (x + WHEEL_NOTCH, y + WHEEL_NOTCH));
        roll(&mut b, (-1.0, 0.0), (0, 0), NONE);
        assert_eq!(scroll(&b), (x, y + WHEEL_NOTCH));
        // The image pixel under the pointer stays under it.
        let under = b.view.screen_to_image(100, 100);
        roll(&mut b, (0.0, 1.0), (100, 100), CTRL);
        assert!(b.view.zoom_pct > 100);
        let now = b.view.screen_to_image(100, 100);
        assert!((now.0 - under.0).abs() <= 1 && (now.1 - under.1).abs() <= 1, "{under:?} {now:?}");
    }
}
