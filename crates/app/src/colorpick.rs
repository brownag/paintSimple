//! Colors > Edit Colors: Windows 98's colour dialog, as jspaint rebuilt
//! it (`src/edit-colors.js`, ported; see THIRD-PARTY-NOTICES.md): 48
//! basic colours, 16 custom colours, and behind "Define Custom Colors >>"
//! a hue/saturation field, a luminosity bar and Hue/Sat/Lum and
//! Red/Green/Blue fields.
//!
//! As in jspaint, hue is in degrees (0 to 360) and saturation and
//! luminosity in percent, kept as fractions and shown rounded down;
//! Windows itself counted hue 0 to 239 and the others 0 to 240.
//!
//! Layout: the left side's places were measured from jspaint's snapshot
//! of the dialog (`cypress/snapshots/.../edit colors dialog.snap.png`),
//! which matches Windows' dialog template; the right side's come from
//! jspaint's style sheet.

use std::cell::RefCell;

use crate::draw::{Align, Painter, inset, rc, xywh};
use crate::panel::{self, Action, Control, Event, Form, IDCANCEL, IDOK, Kind, Logic, Mouse, Spec};
use crate::sys::{
    DT_LEFT, DT_SINGLELINE, DT_VCENTER, RECT, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use crate::widgets::Filter;
use crate::window;

/// Windows 98 SE's basic colours, as jspaint grabbed them from the screen.
const BASIC: [u32; 48] = [
    0xFF8080, 0xFFFF80, 0x80FF80, 0x00FF80, 0x80FFFF, 0x0080FF, 0xFF80C0, 0xFF80FF, //
    0xFF0000, 0xFFFF00, 0x80FF00, 0x00FF40, 0x00FFFF, 0x0080C0, 0x8080C0, 0xFF00FF, //
    0x804040, 0xFF8040, 0x00FF00, 0x008080, 0x004080, 0x8080FF, 0x800040, 0xFF0080, //
    0x800000, 0xFF8000, 0x008000, 0x008040, 0x0000FF, 0x0000A0, 0x800080, 0x8000FF, //
    0x400000, 0x804000, 0x004000, 0x004040, 0x000080, 0x000040, 0x400040, 0x400080, //
    0x000000, 0x808000, 0x808040, 0x808080, 0x408080, 0xC0C0C0, 0x400040, 0xFFFFFF, //
];

thread_local! {
    /// Custom colours in list order (down each column, then across), for
    /// the rest of the session.
    static CUSTOM: RefCell<[u32; 16]> = const { RefCell::new([0xFFFFFF; 16]) };
}

/// Hue (degrees), saturation and luminosity (fractions) of an RGB colour.
pub fn rgb_to_hsl(rgb: u32) -> (f64, f64, f64) {
    let ch = |shift: u32| f64::from((rgb >> shift) & 0xFF) / 255.0;
    let (r, g, b) = (ch(16), ch(8), ch(0));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0 * 360.0, s, l)
}

/// RGB of hue `h` (degrees), saturation and luminosity `s`, `l` (0 to 1),
/// as CSS's `hsl()` defines it, each channel rounded.
pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> u32 {
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let f = |n: f64| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        let a = s * l.min(1.0 - l);
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round().clamp(0.0, 255.0) as u32
    };
    f(0.0) << 16 | f(8.0) << 8 | f(4.0)
}

/// The custom grid's place `(row, column)` of list index `i`.
#[cfg(test)]
fn custom_place(i: usize) -> (usize, usize) {
    (i % 2, i / 2)
}

fn custom_index(row: usize, col: usize) -> usize {
    col * 2 + row
}

const BASIC_GRID: u32 = 10;
const CUSTOM_GRID: u32 = 11;
const DEFINE: u32 = 12;
const RAINBOW: u32 = 13;
const LUM: u32 = 14;
const RESULT: u32 = 15;
const SOLID: u32 = 16;
const ADD: u32 = 17;
/// Hue, Sat, Lum, Red, Green, Blue fields.
const FIELDS: [u32; 6] = [20, 21, 22, 23, 24, 25];
const FIELD_MAX: [f64; 6] = [360.0, 100.0, 100.0, 255.0, 255.0, 255.0];
/// The labels of the fields, which are disabled with them while the
/// dialog is folded.
const FIELD_LABELS: [u32; 6] = [30, 31, 32, 33, 34, 35];

/// A swatch grid: its first box, the boxes' pitch and size, at 100%.
const GRID_X: i32 = 9;
const PITCH: (i32, i32) = (25, 22);
const BOX: (i32, i32) = (20, 17);
/// Room around a grid for the focus rectangle.
const GRID_PAD: i32 = 3;
const RAINBOW_SIZE: (i32, i32) = (175, 187);
const RIGHT_X: i32 = 217;
const FOLDED_W: i32 = 219;
const OPEN_W: i32 = 445;
const HEIGHT: i32 = 298;

/// A grid of swatches in rows of 8: how many rows, and the place with the
/// keyboard focus. The chosen swatch is `EditColors::selected`.
struct Grid {
    rows: usize,
    focus: usize,
}

struct EditColors {
    h: f64,
    s: f64,
    l: f64,
    /// Where the next added custom colour goes, in list order.
    custom_next: usize,
    /// The chosen swatch: `(grid id, place)`.
    selected: Option<(u32, usize)>,
    basic: Grid,
    custom: Grid,
    /// The pointer is held on the hue/saturation field: its crosshair
    /// hides, as jspaint's does.
    dragging_rainbow: bool,
    open: bool,
    result: Option<u32>,
}

impl EditColors {
    fn rgb(&self) -> u32 {
        hsl_to_rgb(self.h, self.s / 100.0, self.l / 100.0)
    }

    fn set_rgb(&mut self, rgb: u32) {
        let (h, s, l) = rgb_to_hsl(rgb);
        self.h = h;
        self.s = s * 100.0;
        self.l = l * 100.0;
    }

    /// Writes the fields named by their indices from the colour.
    fn show(&self, form: &mut Form, which: &[usize]) {
        let rgb = self.rgb();
        let v = [
            self.h,
            self.s,
            self.l,
            f64::from((rgb >> 16) & 0xFF),
            f64::from((rgb >> 8) & 0xFF),
            f64::from(rgb & 0xFF),
        ];
        for &k in which {
            form.set_text(FIELDS[k], &(v[k].floor() as i64).to_string());
        }
    }

    fn grid(&mut self, id: u32) -> &mut Grid {
        if id == BASIC_GRID { &mut self.basic } else { &mut self.custom }
    }

    fn colors(id: u32) -> Vec<u32> {
        if id == BASIC_GRID {
            BASIC.to_vec()
        } else {
            let list = CUSTOM.with(|c| *c.borrow());
            (0..16).map(|place| list[custom_index(place / 8, place % 8)]).collect()
        }
    }

    /// Chooses swatch `place` of grid `id`.
    fn select(&mut self, form: &mut Form, id: u32, place: usize) {
        let colors = Self::colors(id);
        let Some(&c) = colors.get(place) else { return };
        self.selected = Some((id, place));
        self.grid(id).focus = place;
        if id == CUSTOM_GRID {
            self.custom_next = custom_index(place / 8, place % 8);
        }
        self.set_rgb(c);
        self.show(form, &[0, 1, 2, 3, 4, 5]);
    }

    /// The swatch place under `(x, y)` (pixels from the grid control's
    /// corner), if any.
    fn place_at(&self, id: u32, x: i32, y: i32, s: i32) -> Option<usize> {
        let rows = if id == BASIC_GRID { self.basic.rows } else { self.custom.rows };
        let (x, y) = (x / s - GRID_PAD, y / s - GRID_PAD);
        if x < 0 || y < 0 {
            return None;
        }
        let (col, row) = ((x / PITCH.0) as usize, (y / PITCH.1) as usize);
        let inside = x % PITCH.0 < BOX.0 && y % PITCH.1 < BOX.1;
        (inside && col < 8 && row < rows).then_some(row * 8 + col)
    }

    fn open(&mut self, form: &mut Form) {
        self.open = true;
        form.set_enabled(DEFINE, false);
        for id in [RAINBOW, LUM, SOLID, ADD].into_iter().chain(FIELDS).chain(FIELD_LABELS) {
            form.set_enabled(id, true);
        }
        form.set_size(OPEN_W, HEIGHT);
        form.focus_on(FIELDS[0]);
    }

    fn pick_hue_sat(&mut self, form: &mut Form, x: i32, y: i32) {
        let s = form.s;
        let (w, h) = RAINBOW_SIZE;
        // The field's inside starts one pixel in, past its border.
        let fx = f64::from(x - s) / f64::from(w * s);
        let fy = f64::from(y - s) / f64::from(h * s);
        self.h = fx.clamp(0.0, 1.0) * 360.0;
        self.s = (1.0 - fy).clamp(0.0, 1.0) * 100.0;
        self.selected = None;
        self.show(form, &[0, 1, 3, 4, 5]);
    }

    fn pick_lum(&mut self, form: &mut Form, y: i32) {
        let s = form.s;
        let fy = f64::from(y - s) / f64::from(RAINBOW_SIZE.1 * s);
        self.l = (1.0 - fy).clamp(0.0, 1.0) * 100.0;
        self.selected = None;
        self.show(form, &[2, 3, 4, 5]);
    }

    /// A field's text changed: a number within its range sets the colour;
    /// one out of range is pulled in.
    fn field_changed(&mut self, form: &mut Form, k: usize) {
        let id = FIELDS[k];
        let text = form.text(id);
        if text.is_empty() {
            return;
        }
        let Ok(n) = text.parse::<f64>() else {
            self.show(form, &[k]);
            form.select_all(id);
            return;
        };
        let n = n.clamp(0.0, FIELD_MAX[k]);
        if n.to_string() != text {
            form.set_text(id, &(n as i64).to_string());
        }
        self.selected = None;
        match k {
            0 => self.h = n,
            1 => self.s = n,
            2 => self.l = n,
            _ => {
                let rgb = self.rgb();
                let shift = [16, 8, 0][k - 3];
                let rgb = (rgb & !(0xFF << shift)) | ((n as u32) << shift);
                self.set_rgb(rgb);
            }
        }
        let others: Vec<usize> = if k < 3 { vec![3, 4, 5] } else { vec![0, 1, 2] };
        self.show(form, &others);
    }

    fn grid_key(&mut self, form: &mut Form, id: u32, vk: u16) -> Action {
        let rows = if id == BASIC_GRID { self.basic.rows } else { self.custom.rows };
        let n = rows * 8;
        let at = self.grid(id).focus;
        let to = match vk {
            v if v == VK_RIGHT.0 && at % 8 != 7 => at + 1,
            v if v == VK_LEFT.0 && !at.is_multiple_of(8) => at - 1,
            v if v == VK_DOWN.0 && at + 8 < n => at + 8,
            v if v == VK_UP.0 && at >= 8 => at - 8,
            v if v == VK_HOME.0 => 0,
            v if v == VK_END.0 => n - 1,
            v if v == VK_SPACE.0 => {
                self.select(form, id, at);
                return Action::None;
            }
            // Enter takes the focused swatch, then OK has it.
            v if v == VK_RETURN.0 => {
                self.select(form, id, at);
                return Action::Pass;
            }
            v if [VK_RIGHT.0, VK_LEFT.0, VK_DOWN.0, VK_UP.0].contains(&v) => at,
            _ => return Action::Pass,
        };
        self.grid(id).focus = to;
        Action::None
    }

    fn paint_grid(&self, p: &mut Painter, form: &Form, id: u32, r: RECT) {
        let s = p.s;
        let t = p.t;
        let grid = if id == BASIC_GRID { &self.basic } else { &self.custom };
        let colors = Self::colors(id);
        let focused = form.focus.is_some_and(|f| form.controls[f].id == id);
        for (place, &c) in colors.iter().enumerate().take(grid.rows * 8) {
            let (row, col) = ((place / 8) as i32, (place % 8) as i32);
            let x = r.left + (GRID_PAD + col * PITCH.0) * s;
            let y = r.top + (GRID_PAD + row * PITCH.1) * s;
            let b = xywh(x, y, BOX.0 * s, BOX.1 * s);
            p.sunken(b);
            p.fill(inset(b, 2 * s), 0xFF00_0000 | c);
            if self.selected == Some((id, place)) {
                p.frame(inset(b, -s), t.text);
            }
            if focused && grid.focus == place {
                p.focus_rect(inset(b, -3 * s), t.text);
            }
        }
    }

    fn paint_rainbow(&self, p: &mut Painter, r: RECT) {
        let s = p.s;
        p.shallow(r);
        let inner = inset(r, s);
        let (w, h) = RAINBOW_SIZE;
        p.clip(Some(inner));
        let mut y = 0;
        while y < h {
            let mut x = -1;
            while x < w {
                let hue = f64::from(x) / f64::from(w) * 360.0;
                let sat = 1.0 - f64::from(y) / f64::from(h);
                let c = 0xFF00_0000 | hsl_to_rgb(hue, sat, 0.5);
                let cell = xywh(inner.left + x * s, inner.top + y * s, 3 * s, 6 * s);
                p.fill(clip(cell, inner), c);
                x += 3;
            }
            y += 6;
        }
        p.clip(None);
        if !self.dragging_rainbow {
            let x = (self.h / 360.0 * f64::from(w)) as i32;
            let y = ((1.0 - self.s / 100.0) * f64::from(h)) as i32;
            for (dx, dy, bw, bh) in [(-1, -9, 3, 5), (-1, 5, 3, 5), (-9, -1, 5, 3), (5, -1, 5, 3)] {
                let bar = xywh(inner.left + (x + dx) * s, inner.top + (y + dy) * s, bw * s, bh * s);
                p.fill(clip(bar, inner), 0xFF00_0000);
            }
        }
    }

    fn paint_lum(&self, p: &mut Painter, r: RECT) {
        let s = p.s;
        let t = p.t;
        p.shallow(r);
        let inner = inset(r, s);
        let h = RAINBOW_SIZE.1;
        let mut y = -2;
        while y < h {
            let l = 1.0 - f64::from(y) / f64::from(h);
            let c = 0xFF00_0000 | hsl_to_rgb(self.h, self.s / 100.0, l);
            p.fill(clip(xywh(inner.left, inner.top + y * s, width(inner), 6 * s), inner), c);
            y += 6;
        }
        // The arrow beside the bar, its tip at the luminosity.
        let top = r.top - 7 * s + 3 * s + ((1.0 - self.l / 100.0) * f64::from(h)) as i32 * s;
        let left = r.right + s;
        for x in 0..5 {
            p.fill(xywh(left + x * s, top + (4 - x) * s, s, (1 + 2 * x) * s), t.text);
        }
    }
}

fn width(r: RECT) -> i32 {
    r.right - r.left
}

fn clip(a: RECT, b: RECT) -> RECT {
    rc(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

impl Logic for EditColors {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Close,
            (IDOK, Event::Click) => {
                self.result = Some(0xFF00_0000 | self.rgb());
                Action::Close
            }
            (DEFINE, Event::Click) => {
                self.open(form);
                Action::None
            }
            (ADD, Event::Click) => {
                let c = self.rgb();
                let i = self.custom_next;
                CUSTOM.with(|cc| cc.borrow_mut()[i] = c);
                self.custom_next = (i + 1) % 16;
                Action::None
            }
            // Alt+O: Color|Solid takes the colour as the fields hold it.
            (SOLID, Event::Click) => {
                let rgb = self.rgb();
                self.set_rgb(rgb);
                self.show(form, &[0, 1, 2, 3, 4, 5]);
                Action::None
            }
            (BASIC_GRID | CUSTOM_GRID, Event::Mouse(Mouse::Down | Mouse::DoubleClick, x, y)) => {
                if let Some(place) = self.place_at(id, x, y, form.s) {
                    self.select(form, id, place);
                }
                Action::None
            }
            (BASIC_GRID | CUSTOM_GRID, Event::Key(vk)) => self.grid_key(form, id, vk),
            (RAINBOW, Event::Mouse(m, x, y)) => {
                self.dragging_rainbow = matches!(m, Mouse::Down | Mouse::DoubleClick | Mouse::Move);
                self.pick_hue_sat(form, x, y);
                Action::None
            }
            (LUM, Event::Mouse(_, _, y)) => {
                self.pick_lum(form, y);
                Action::None
            }
            (20..=25, Event::Changed) => {
                self.field_changed(form, (id - 20) as usize);
                Action::None
            }
            _ => Action::None,
        }
    }

    fn paint(&mut self, p: &mut Painter, form: &Form, id: u32, r: RECT) {
        let enabled = form.enabled(id);
        match id {
            BASIC_GRID | CUSTOM_GRID => self.paint_grid(p, form, id, r),
            RAINBOW if enabled => self.paint_rainbow(p, r),
            LUM if enabled => self.paint_lum(p, r),
            RESULT if self.open => {
                let s = p.s;
                p.shallow(r);
                p.fill(inset(r, s), 0xFF00_0000 | self.rgb());
            }
            SOLID if self.open => {
                let fonts = form.fonts;
                p.label_with(r, "Color|S&olid", fonts.normal, true, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
            }
            _ => {}
        }
    }
}

/// Runs the dialog from `initial` (0xAARRGGBB); the chosen colour.
pub fn run(owner: window::Id, initial: u32) -> Option<u32> {
    let (spec, controls, focus, logic) = dialog(initial);
    panel::modal(owner, spec, controls, Some(focus), logic).result
}

/// The dialog as it opens: its window, controls, focus and logic.
fn dialog(initial: u32) -> (Spec, Vec<Control>, u32, EditColors) {
    let initial = initial & 0xFF_FFFF;
    let mut ec = EditColors {
        h: 0.0,
        s: 50.0,
        l: 50.0,
        custom_next: 0,
        selected: None,
        basic: Grid { rows: 6, focus: 0 },
        custom: Grid { rows: 2, focus: 0 },
        dragging_rainbow: false,
        open: false,
        result: None,
    };
    let grid_w = 7 * PITCH.0 + BOX.0 + 2 * GRID_PAD;
    let grid_h = |rows: i32| (rows - 1) * PITCH.1 + BOX.1 + 2 * GRID_PAD;
    let mut controls = vec![
        Control::label("&Basic colors:", (6, 6, 200, 16)),
        Control::custom(BASIC_GRID, (GRID_X - GRID_PAD, 26 - GRID_PAD, grid_w, grid_h(6)), true),
        Control::label("&Custom colors:", (6, 170, 200, 16)),
        Control::custom(CUSTOM_GRID, (GRID_X - GRID_PAD, 192 - GRID_PAD, grid_w, grid_h(2)), true),
        Control::button(DEFINE, "&Define Custom Colors >>", (6, 244, 210, 23)),
        Control::default_button(IDOK, "OK", (6, 270, 66, 23)),
        Control::button(IDCANCEL, "Cancel", (78, 270, 66, 23)),
        // The right side, greyed until the dialog unfolds.
        Control::custom(RAINBOW, (RIGHT_X + 10, 7, RAINBOW_SIZE.0 + 2, RAINBOW_SIZE.1 + 2), false).disabled(),
        Control::custom(LUM, (RIGHT_X + 202, 7, 12, RAINBOW_SIZE.1 + 2), false).disabled(),
        Control::custom(RESULT, (RIGHT_X + 10, 198, 60, 42), false),
        // Drawn by the logic; its text gives Alt+O.
        Control::new(
            SOLID,
            Kind::Custom { focusable: false, fill: false },
            (RIGHT_X + 10, 243, 60, 16),
            "Color|S&olid",
        )
        .disabled(),
    ];
    for (k, (label, field)) in ["Hu&e:", "&Sat:", "&Lum:", "&Red:", "&Green:", "Bl&ue:"].iter().zip(FIELDS).enumerate()
    {
        let (col, row) = ((k / 3) as i32, (k % 3) as i32);
        let y = 202 + row * 22;
        controls.push(
            Control::label_id(FIELD_LABELS[k], label, (RIGHT_X + 63 + col * 80, y, 40, 20), Align::Right).disabled(),
        );
        let fy = y + i32::from(row > 1);
        controls.push(Control::edit(field, (RIGHT_X + 106 + col * 80, fy, 25, 18), "", Filter::Digits, 3).disabled());
    }
    controls.push(Control::button(ADD, "&Add To Custom Colors", (RIGHT_X + 10, HEIGHT - 28, 213, 23)).disabled());

    // The first swatch holding the colour starts chosen and focused (the
    // basic ones first); with none, the first basic swatch has the focus.
    let mut form = Form::new(Vec::new(), 1);
    let mut focus = BASIC_GRID;
    let custom_places = EditColors::colors(CUSTOM_GRID);
    if let Some(p) = BASIC.iter().position(|&c| c == initial) {
        ec.selected = Some((BASIC_GRID, p));
        ec.basic.focus = p;
    } else if let Some(p) = custom_places.iter().position(|&c| c == initial) {
        ec.selected = Some((CUSTOM_GRID, p));
        ec.custom.focus = p;
        ec.custom_next = custom_index(p / 8, p % 8);
        focus = CUSTOM_GRID;
    }
    ec.set_rgb(initial);
    // The fields start filled in.
    form.controls = controls;
    ec.show(&mut form, &[0, 1, 2, 3, 4, 5]);
    let controls = std::mem::take(&mut form.controls);
    (Spec::dialog("Edit Colors", FOLDED_W, HEIGHT), controls, focus, ec)
}

/// The dialog with its right side showing, for the pictures of it.
#[cfg(test)]
pub(crate) fn show_unfolded(owner: window::Id, initial: u32) {
    let (_, controls, focus, mut ec) = dialog(initial);
    let mut form = Form::new(controls, 1);
    ec.open(&mut form);
    panel::modal(owner, Spec::dialog("Edit Colors", OPEN_W, HEIGHT), form.controls, Some(focus), ec);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_round_trips_the_basic_colours() {
        for c in BASIC {
            let (h, s, l) = rgb_to_hsl(c);
            assert_eq!(hsl_to_rgb(h, s, l), c, "{c:06X}");
        }
    }

    #[test]
    fn hsl_matches_css() {
        assert_eq!(hsl_to_rgb(0.0, 1.0, 0.5), 0xFF0000);
        assert_eq!(hsl_to_rgb(120.0, 1.0, 0.25), 0x008000);
        assert_eq!(hsl_to_rgb(240.0, 1.0, 0.5), 0x0000FF);
        assert_eq!(hsl_to_rgb(360.0, 1.0, 0.5), 0xFF0000);
        assert_eq!(hsl_to_rgb(0.0, 0.0, 0.75), 0xBFBFBF);
        assert_eq!(hsl_to_rgb(60.0, 1.0, 0.75), 0xFFFF80);
        let (h, s, l) = rgb_to_hsl(0x0080C0);
        assert_eq!(((h * 10.0).round(), (s * 100.0).round(), (l * 100.0).round()), (2000.0, 100.0, 38.0));
    }

    /// Custom colours fill down each column first, as Windows adds them.
    #[test]
    fn custom_order() {
        assert_eq!(custom_index(0, 0), 0);
        assert_eq!(custom_index(1, 0), 1);
        assert_eq!(custom_index(0, 1), 2);
        assert_eq!(custom_index(1, 7), 15);
        for i in 0..16 {
            let (r, c) = custom_place(i);
            assert_eq!(custom_index(r, c), i);
        }
    }

    #[test]
    fn grid_hits() {
        let ec = EditColors {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            custom_next: 0,
            selected: None,
            basic: Grid { rows: 6, focus: 0 },
            custom: Grid { rows: 2, focus: 0 },
            dragging_rainbow: false,
            open: false,
            result: None,
        };
        // The first box starts GRID_PAD in; its next neighbour a pitch on.
        assert_eq!(ec.place_at(BASIC_GRID, 3, 3, 1), Some(0));
        assert_eq!(ec.place_at(BASIC_GRID, 2, 3, 1), None);
        assert_eq!(ec.place_at(BASIC_GRID, 3 + 25, 3 + 22, 1), Some(9));
        assert_eq!(ec.place_at(BASIC_GRID, 3 + 21, 3, 1), None, "the gap between boxes");
        assert_eq!(ec.place_at(BASIC_GRID, (3 + 7 * 25 + 19) * 2, (3 + 5 * 22 + 16) * 2, 2), Some(47));
        assert_eq!(ec.place_at(CUSTOM_GRID, 3, 3 + 2 * 22, 1), None, "two rows only");
    }

    /// Typed values set the colour, ones out of range are pulled in; OK
    /// gives the colour and Cancel none.
    #[test]
    fn typed_fields_clamp_and_ok_gives_the_colour() {
        let (_, controls, _, mut ec) = dialog(0xFF00_0000);
        let mut form = Form::new(controls, 1);
        ec.event(&mut form, DEFINE, Event::Click);
        for (k, text, shown) in [(3, "999", "255"), (4, "128", "128"), (5, "0", "0")] {
            form.set_text(FIELDS[k], text);
            ec.event(&mut form, FIELDS[k], Event::Changed);
            assert_eq!(form.text(FIELDS[k]), shown);
        }
        form.set_text(FIELDS[0], "400");
        ec.event(&mut form, FIELDS[0], Event::Changed);
        assert_eq!(form.text(FIELDS[0]), "360");
        assert!(matches!(ec.event(&mut form, IDOK, Event::Click), Action::Close));
        assert_eq!(ec.result, Some(0xFF00_0000 | ec.rgb()));

        let (_, controls, _, mut ec) = dialog(0xFF12_3456);
        let mut form = Form::new(controls, 1);
        assert!(matches!(ec.event(&mut form, IDCANCEL, Event::Click), Action::Close));
        assert_eq!(ec.result, None);
    }
}
