//! The Windows 98 chrome around the canvas: the tool box with the options
//! box under its buttons, the colour box and the status bar. Every size is
//! in pixels at 100% and is multiplied by the integer UI scale. The chrome
//! is drawn with the CPU into plain memory, the art enlarged with
//! nearest-neighbour so it stays crisp at any DPI.
//!
//! The tool buttons, the options box and its choosers follow jspaint's
//! `classic.css`, `$ToolBox.js` and `tool-options.js` (MIT; see
//! THIRD-PARTY-NOTICES.md): each option's place is where Chrome draws it
//! at 100%, and each chooser draws its items as jspaint does. The bevels'
//! corners follow Paint 98's, which CSS borders cannot express.

use crate::art::{self, Sprite};
use crate::settings::Parts;
use crate::shared::Theme;
use crate::sys::{DRAW_TEXT_FORMAT, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, RECT};
use crate::uitext::{self, HFONT};
use paint_core::ToolId;
use paint_core::brush::{AIRBRUSH_SIZES, BRUSH_OPTIONS, Brush, ERASER_SIZES};
use paint_core::editor::{FillStyle, MAGNIFIER_ZOOMS, Options, STROKE_WIDTHS};
use paint_core::paint::Swatch;
use paint_core::render::{CHECKER_CELL, CHECKER_DARK, CHECKER_LIGHT};

/// Tool buttons; the Zoom To Window button follows them, and the Normal
/// Size button sits beside it.
pub const TOOLS: usize = 16;
/// The Normal Size button's index among the tool box's buttons.
pub const NORMAL_SIZE: usize = TOOLS + 1;
/// The status bar's text while the pointer is over the Zoom To Window
/// button (jspaint's View > Zoom > Zoom To Window).
pub const FIT_DESCRIPTION: &str = "Zooms image to fit within the view.";
/// The same over the Normal Size button: View > Zoom > Normal Size's.
pub const NORMAL_SIZE_DESCRIPTION: &str = "Zooms image to 100%.";
const TOOLBOX_W: i32 = 56;
/// The colour box: its rows (the current colours, the two rows of
/// swatches, the opacity sliders) start `COLORBOX_TOP` down, and the
/// swatches end 2 pixels above its bottom, which with the status bar's
/// own 2 pixels puts them 4 above the status panels' frames.
const COLORBOX_TOP: i32 = 4;
const COLORBOX_H: i32 = COLORBOX_TOP + 2 * SWATCH + 2;
const STATUS_H: i32 = 20;
const BUTTON: i32 = 25;
/// The first tool button's top-left corner in the tool box.
const TOOLS_X: i32 = 3;
const TOOLS_Y: i32 = 3;
/// jspaint's `.tool-options`: 41 x 66 with a one-pixel border, 3 pixels
/// under the buttons; Paint 98 puts it 4 pixels in from their left edge.
const OPTIONS_W: i32 = 41;
const OPTIONS_H: i32 = 66;
const OPTIONS_GAP: i32 = 3;
const OPTIONS_INDENT: i32 = 4;
const SWATCH: i32 = 16;
/// The colour box's swatches, two rows of 14.
pub const SWATCHES: usize = paint_core::editor::DEFAULT_PALETTE.len();
/// Where the swatches start, from the colour box's left edge; the
/// current colours end 4 pixels before.
const PALETTE_X: i32 = 40;
/// The opacity sliders' left edge: past the palette's 14 columns by the
/// gap between the current colours and the palette.
const ALPHA_X: i32 = PALETTE_X + 14 * SWATCH + 4;
/// The swatches' size in the colour box in the tool box's column, the
/// same as across the window's foot (PLAN.md, View).
const V_SWATCH: i32 = SWATCH;
/// The tool box's buttons and options box, from its top: where the
/// colour box in its column may start.
const TOOLBOX_CONTENT_H: i32 = TOOLS_Y + ((NORMAL_SIZE + 2) / 2) as i32 * BUTTON + OPTIONS_GAP + OPTIONS_H;
/// The colour box in the tool box's column: the horizontal one a quarter
/// turn anticlockwise, the current colours at its foot 4 pixels up, the
/// palette 4 above them, the opacity sliders 4 above that, their arrows'
/// overhang and 4 pixels clear of the options box. Each part is centred
/// across the column.
const V_COLORBOX_H: i32 = 4 + 32 + 4 + 14 * V_SWATCH + 4 + (ALPHA_STEPS + 2) + 3 + 4;
/// The two opacity sliders side by side: a bar, a pixel's gap and the
/// arrow's five columns each.
const V_ALPHA_W: i32 = 2 * ALPHA_ROW_H;
/// An opacity slider's steps, one pixel column each at 100%: step 0 is
/// transparent and the last opaque ([`step_alpha`]).
pub const ALPHA_STEPS: i32 = 129;
/// A slider's bar, its one-pixel frame included, and its row: the bar,
/// a pixel's gap and the five rows of the arrow under it.
const ALPHA_BAR_H: i32 = 10;
const ALPHA_ROW_H: i32 = 16;

/// The alpha of opacity step `i` (0 to `ALPHA_STEPS - 1`), rounded: 0
/// and 255 at the ends.
pub fn step_alpha(i: i32) -> u8 {
    let last = ALPHA_STEPS - 1;
    ((i.clamp(0, last) * 255 + last / 2) / last) as u8
}

/// The step nearest alpha `a`; the inverse of [`step_alpha`].
pub fn alpha_step(a: u8) -> i32 {
    let last = ALPHA_STEPS - 1;
    (i32::from(a) * last + 127) / 255
}

pub(crate) fn rc(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

pub(crate) fn inset(r: RECT, d: i32) -> RECT {
    rc(r.left + d, r.top + d, r.right - d, r.bottom - d)
}

pub(crate) fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub(crate) fn intersects(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// What the options box shows for the chosen tool (jspaint's `$options`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chooser {
    /// The pencil, Fill With Color, and Pick Color while no button is
    /// held.
    #[default]
    Empty,
    /// Opaque or transparent: the selections and Text.
    Transparency,
    Eraser,
    Magnifier,
    Brush,
    Airbrush,
    /// Line widths: Line and Curve.
    Stroke,
    /// The box shapes and Polygon.
    FillStyle,
    /// Pick Color while a button is held: the colour it would take, over
    /// the whole box.
    Picked(u32),
}

/// The Magnifier's choices in percent: `MAGNIFIER_ZOOMS`, then 1000% in
/// two invisible rows under them, the hidden option jspaint and Paint
/// both have.
pub const MAGNIFIER_CHOICES: [u32; 5] =
    [MAGNIFIER_ZOOMS[0], MAGNIFIER_ZOOMS[1], MAGNIFIER_ZOOMS[2], MAGNIFIER_ZOOMS[3], 1000];
const FILL_STYLES: [FillStyle; 3] = [FillStyle::Outline, FillStyle::OutlineFill, FillStyle::Fill];

/// An item's rectangle `(x, y, w, h)` in pixels at 100%, from the options
/// box's inside top-left corner. The highlight of a chosen item covers
/// it, and a click inside it chooses it.
type Item = (i32, i32, i32, i32);

const TRANSPARENCY_ITEMS: [Item; 2] = [(0, 3, 39, 27), (0, 35, 39, 27)];
const ERASER_ITEMS: [Item; 4] = [(0, 0, 39, 16), (0, 16, 39, 16), (0, 32, 39, 16), (0, 48, 39, 16)];
/// The last reaches one row past the box, as jspaint's does.
const MAGNIFIER_ITEMS: [Item; 5] = [(0, 2, 39, 13), (0, 18, 39, 13), (0, 34, 39, 13), (0, 50, 39, 13), (0, 64, 39, 2)];
/// `BRUSH_OPTIONS` in rows of three.
const BRUSH_ITEMS: [Item; 12] = [
    (1, 3, 10, 10),
    (14, 3, 10, 10),
    (27, 3, 10, 10),
    (1, 19, 10, 10),
    (14, 19, 10, 10),
    (27, 19, 10, 10),
    (1, 35, 10, 10),
    (14, 35, 10, 10),
    (27, 35, 10, 10),
    (1, 51, 10, 10),
    (14, 51, 10, 10),
    (27, 51, 10, 10),
];
const AIRBRUSH_ITEMS: [Item; 3] = [(1, 5, 16, 23), (21, 5, 16, 23), (7, 37, 24, 23)];
/// Where each airbrush item comes from in its sprite: jspaint trims four
/// columns off each side of the two upper ones.
const AIRBRUSH_SOURCE_X: [i32; 3] = [4, 28, 48];
const STROKE_ITEMS: [Item; 5] = [(0, 0, 39, 12), (0, 13, 39, 12), (0, 26, 39, 12), (0, 39, 39, 12), (0, 52, 39, 12)];
const FILL_STYLE_ITEMS: [Item; 3] = [(0, 0, 39, 21), (0, 21, 39, 21), (0, 42, 39, 21)];

impl Chooser {
    /// The chooser for `tool`; `picked` is the colour Pick Color holds
    /// while a button is down.
    pub fn for_tool(tool: ToolId, picked: Option<u32>) -> Self {
        match tool {
            ToolId::FreeFormSelect | ToolId::Select | ToolId::Text => Chooser::Transparency,
            ToolId::Eraser => Chooser::Eraser,
            ToolId::Magnifier => Chooser::Magnifier,
            ToolId::Brush => Chooser::Brush,
            ToolId::Airbrush => Chooser::Airbrush,
            ToolId::Line | ToolId::Curve => Chooser::Stroke,
            ToolId::Rectangle | ToolId::Polygon | ToolId::Ellipse | ToolId::RoundedRectangle => Chooser::FillStyle,
            ToolId::PickColor => picked.map_or(Chooser::Empty, Chooser::Picked),
            ToolId::Pencil | ToolId::Fill => Chooser::Empty,
        }
    }

    fn items(self) -> &'static [Item] {
        match self {
            Chooser::Empty | Chooser::Picked(_) => &[],
            Chooser::Transparency => &TRANSPARENCY_ITEMS,
            Chooser::Eraser => &ERASER_ITEMS,
            Chooser::Magnifier => &MAGNIFIER_ITEMS,
            Chooser::Brush => &BRUSH_ITEMS,
            Chooser::Airbrush => &AIRBRUSH_ITEMS,
            Chooser::Stroke => &STROKE_ITEMS,
            Chooser::FillStyle => &FILL_STYLE_ITEMS,
        }
    }

    /// The item showing the current setting, if one does: a size set with
    /// `+` or `-`, or a zoom that is not a choice, shows none. The
    /// magnifier's items show the view's zoom, as jspaint's do.
    pub fn chosen(self, o: &Options, zoom_pct: u32) -> Option<usize> {
        match self {
            Chooser::Empty | Chooser::Picked(_) => None,
            Chooser::Transparency => Some(usize::from(!o.draw_opaque)),
            Chooser::Eraser => ERASER_SIZES.iter().position(|&n| n == o.eraser_size),
            Chooser::Magnifier => MAGNIFIER_CHOICES.iter().position(|&z| z == zoom_pct),
            Chooser::Brush => BRUSH_OPTIONS.iter().position(|&b| b == (o.brush_shape, o.brush_size)),
            Chooser::Airbrush => AIRBRUSH_SIZES.iter().position(|&n| n == o.airbrush_size),
            Chooser::Stroke => STROKE_WIDTHS.iter().position(|&n| n == o.stroke),
            Chooser::FillStyle => FILL_STYLES.iter().position(|&f| f == o.fill_style),
        }
    }

    /// `o` with item `i` chosen. The magnifier's items set the view's
    /// zoom instead, which the caller does.
    pub fn choose(self, i: usize, o: Options) -> Options {
        let mut o = o;
        match self {
            Chooser::Transparency => o.draw_opaque = i == 0,
            Chooser::Eraser => o.eraser_size = ERASER_SIZES[i],
            Chooser::Brush => (o.brush_shape, o.brush_size) = BRUSH_OPTIONS[i],
            Chooser::Airbrush => o.airbrush_size = AIRBRUSH_SIZES[i],
            Chooser::Stroke => o.stroke = STROKE_WIDTHS[i],
            Chooser::FillStyle => o.fill_style = FILL_STYLES[i],
            Chooser::Empty | Chooser::Picked(_) | Chooser::Magnifier => {}
        }
        o
    }
}

/// Where each part of the chrome goes. A part View hides gets an empty
/// rectangle and its room goes to the canvas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    pub scale: i32,
    /// The menu bar across the top, with the line under it.
    pub menu_bar: RECT,
    pub toolbox: RECT,
    pub colorbox: RECT,
    pub status: RECT,
    /// The sunken border around the canvas area.
    pub frame: RECT,
    /// Where the canvas-area window goes.
    pub area: RECT,
    /// The colour box stands in the tool box's column
    /// (`Parts::color_box_in_tool_box`), its parts anchored to its foot.
    pub vertical: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Tool button `i`, in `ToolId::ALL`'s order.
    Tool(usize),
    Fit,
    /// The button beside Zoom To Window, which zooms to 100%.
    NormalSize,
    /// Item `i` of the options box's chooser.
    Option(usize),
    /// The current colours, left of the palette: a click swaps them.
    Colors,
    Swatch(usize),
    /// Opacity slider `k`: 0 the primary colour's, 1 the secondary's.
    Alpha(usize),
    Nothing,
}

impl Layout {
    /// The chrome of a `w` x `h` client area at UI scale `s`, under a menu
    /// bar `menu_h` high, with the parts `parts` shows.
    pub fn new(w: i32, h: i32, s: i32, menu_h: i32, parts: &Parts) -> Self {
        let top = menu_h.clamp(0, h.max(0));
        let status_top = if parts.status_bar { (h - STATUS_H * s).max(top) } else { h.max(top) };
        let vertical = parts.color_box && parts.color_box_in_tool_box;
        let colorbox_top =
            if parts.color_box && !vertical { (status_top - COLORBOX_H * s).max(top) } else { status_top };
        let toolbox_w = if parts.tool_box || vertical { (TOOLBOX_W * s).min(w) } else { 0 };
        let frame = rc(toolbox_w, top, w.max(toolbox_w), colorbox_top);
        let mut area = inset(frame, 2 * s);
        area.right = area.right.max(area.left);
        area.bottom = area.bottom.max(area.top);
        let (toolbox, colorbox) = if vertical {
            // Anchored to the column's foot; in a window too short for
            // both, the tool box keeps its room and the colour box loses
            // its top, the sliders first.
            // Without the tool box the colour box takes the whole column.
            let cb_top = if parts.tool_box {
                (status_top - V_COLORBOX_H * s).max(top + TOOLBOX_CONTENT_H * s).min(status_top)
            } else {
                top
            };
            let toolbox_bottom = if parts.tool_box { cb_top } else { top };
            (rc(0, top, toolbox_w, toolbox_bottom), rc(0, cb_top, toolbox_w, status_top))
        } else {
            (rc(0, top, toolbox_w, colorbox_top), rc(0, colorbox_top, w, status_top))
        };
        Self {
            scale: s,
            menu_bar: rc(0, 0, w, top),
            toolbox,
            colorbox,
            status: rc(0, status_top, w, h.max(status_top)),
            frame,
            area,
            vertical,
        }
    }

    /// Tool button `i`; `i == TOOLS` is the Zoom To Window button.
    pub fn tool(&self, i: usize) -> RECT {
        let s = self.scale;
        let x = self.toolbox.left + TOOLS_X * s + (i % 2) as i32 * BUTTON * s;
        let y = self.toolbox.top + TOOLS_Y * s + (i / 2) as i32 * BUTTON * s;
        rc(x, y, x + BUTTON * s, y + BUTTON * s)
    }

    /// The options box, border included.
    pub fn options_box(&self) -> RECT {
        let s = self.scale;
        let x = self.toolbox.left + (TOOLS_X + OPTIONS_INDENT) * s;
        let y = self.tool(TOOLS).bottom + OPTIONS_GAP * s;
        rc(x, y, x + OPTIONS_W * s, y + OPTIONS_H * s)
    }

    /// Item `i` of `chooser` in the options box.
    pub fn option(&self, chooser: Chooser, i: usize) -> RECT {
        let s = self.scale;
        let inside = inset(self.options_box(), s);
        let (x, y, w, h) = chooser.items()[i];
        let (x, y) = (inside.left + x * s, inside.top + y * s);
        rc(x, y, x + w * s, y + h * s)
    }

    pub fn current_colors(&self) -> RECT {
        let s = self.scale;
        let (x, y) = if self.vertical {
            (self.colorbox.left + (TOOLBOX_W - 32) / 2 * s, self.colorbox.bottom - (4 + 32) * s)
        } else {
            (self.colorbox.left + 4 * s, self.colorbox.top + COLORBOX_TOP * s)
        };
        rc(x, y, x + 32 * s, y + 32 * s)
    }

    /// Swatch `i`: across the window's foot, row `i / 14` from the top and
    /// column `i % 14` from the left; in the tool box's column, turned a
    /// quarter anticlockwise, so column `i / 14` from the left and row
    /// `i % 14` from the foot.
    pub fn swatch(&self, i: usize) -> RECT {
        let s = self.scale;
        let (along, across) = ((i % 14) as i32, (i / 14) as i32);
        if self.vertical {
            let n = V_SWATCH * s;
            let x = self.colorbox.left + (TOOLBOX_W - 2 * V_SWATCH) / 2 * s + across * n;
            let bottom = self.palette_foot() - along * n;
            return rc(x, bottom - n, x + n, bottom);
        }
        let x = self.colorbox.left + PALETTE_X * s + along * SWATCH * s;
        let y = self.colorbox.top + (COLORBOX_TOP + across * SWATCH) * s;
        rc(x, y, x + SWATCH * s, y + SWATCH * s)
    }

    /// In the tool box's column: the palette's bottom edge.
    fn palette_foot(&self) -> i32 {
        self.colorbox.bottom - (4 + 32 + 4) * self.scale
    }

    /// Opacity slider `k`'s bar, frame included: 0 for the primary
    /// colour's, level with the first row of swatches, 1 for the
    /// secondary's, level with the second.
    /// In the tool box's column, turned with the rest: the primary's
    /// left of the secondary's, transparent at the foot, each arrow to
    /// the right of its bar.
    pub fn alpha_bar(&self, k: usize) -> RECT {
        let s = self.scale;
        if self.vertical {
            let x = self.colorbox.left + ((TOOLBOX_W - V_ALPHA_W) / 2 + k as i32 * ALPHA_ROW_H) * s;
            let bottom = self.palette_foot() - (14 * V_SWATCH + 4) * s;
            return rc(x, bottom - (ALPHA_STEPS + 2) * s, x + ALPHA_BAR_H * s, bottom);
        }
        let x = self.colorbox.left + ALPHA_X * s;
        let y = self.colorbox.top + (COLORBOX_TOP + k as i32 * ALPHA_ROW_H) * s;
        rc(x, y, x + (ALPHA_STEPS + 2) * s, y + ALPHA_BAR_H * s)
    }

    /// Where a press takes hold of slider `k`: its bar and its arrow's
    /// rows, wide enough for the arrow at either end.
    fn alpha_row(&self, k: usize) -> RECT {
        let (b, s) = (self.alpha_bar(k), self.scale);
        if self.vertical {
            return rc(b.left, b.top - 3 * s, b.left + ALPHA_ROW_H * s, b.bottom + 3 * s);
        }
        rc(b.left - 3 * s, b.top, b.right + 3 * s, b.top + ALPHA_ROW_H * s)
    }

    /// The alpha slider `k` gives at client point `(x, y)`: the step under
    /// it, clamped to the ends, so a drag past them holds there.
    pub fn alpha_at(&self, k: usize, x: i32, y: i32) -> u8 {
        let (b, s) = (self.alpha_bar(k), self.scale);
        if self.vertical {
            return step_alpha((b.bottom - s - 1 - y).div_euclid(s));
        }
        step_alpha((x - b.left - s).div_euclid(s))
    }

    /// Status bar panels, left to right: message, cursor position, the
    /// colour under the pointer, the size of what is being made or dragged
    /// or else of the picture, zoom.
    pub fn status_panels(&self) -> [RECT; 5] {
        let s = self.scale;
        let (t, b) = (self.status.top + 2 * s, self.status.bottom);
        let zoom = rc(self.status.right - 64 * s, t, self.status.right - 2 * s, b);
        let size = rc(zoom.left - 98 * s, t, zoom.left - 2 * s, b);
        let color = rc(size.left - 70 * s, t, size.left - 2 * s, b);
        let pos = rc(color.left - 98 * s, t, color.left - 2 * s, b);
        let msg = rc(self.status.left + 2 * s, t, (pos.left - 2 * s).max(self.status.left + 2 * s), b);
        [msg, pos, color, size, zoom]
    }

    /// What is at client point `(x, y)`, with `chooser` in the options
    /// box.
    pub fn hit(&self, x: i32, y: i32, chooser: Chooser) -> Hit {
        if contains(&self.toolbox, x, y) {
            for i in 0..=NORMAL_SIZE {
                if contains(&self.tool(i), x, y) {
                    return match i {
                        TOOLS => Hit::Fit,
                        NORMAL_SIZE => Hit::NormalSize,
                        _ => Hit::Tool(i),
                    };
                }
            }
            for i in 0..chooser.items().len() {
                if contains(&self.option(chooser, i), x, y) {
                    return Hit::Option(i);
                }
            }
        }
        if contains(&self.colorbox, x, y) {
            if contains(&self.current_colors(), x, y) {
                return Hit::Colors;
            }
            for i in 0..SWATCHES {
                if contains(&self.swatch(i), x, y) {
                    return Hit::Swatch(i);
                }
            }
            for k in 0..2 {
                if contains(&self.alpha_row(k), x, y) {
                    return Hit::Alpha(k);
                }
            }
        }
        Hit::Nothing
    }
}

/// A pixel (0xAARRGGBB) as the status bar shows it: `#RRGGBB`, the form
/// colour fields take, and `#RRGGBBAA` where it is not opaque.
pub fn hex(argb: u32) -> String {
    let rgb = argb & 0x00FF_FFFF;
    match argb >> 24 {
        255 => format!("#{rgb:06X}"),
        a => format!("#{rgb:06X}{a:02X}"),
    }
}

/// What the chrome shows that changes: the chosen tool and its options,
/// the status bar's text and the current colours.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The chosen tool's button.
    pub tool: usize,
    pub chooser: Chooser,
    /// The chooser's item that is highlighted.
    pub chosen: Option<usize>,
    pub message: String,
    pub position: String,
    /// The colour under the pointer, as [`hex`] writes it.
    pub color: String,
    pub size: String,
    pub zoom: String,
    pub primary: Swatch,
    pub secondary: Swatch,
    /// The colour box's swatches.
    pub palette: Vec<Swatch>,
}

/// The Zoom To Window button's glyph, drawn here in the tool icons' style
/// (not from jspaint): four arrows from a small picture out to the
/// corners. `k` the text colour, `w` white, `.` transparent ([`glyph_ink`]).
const FIT_GLYPH: [&str; 16] = [
    "................",
    ".kkkk......kkkk.",
    ".kkk........kkk.",
    ".kk.k......k.kk.",
    ".k...k....k...k.",
    "................",
    "......kkkk......",
    "......kwwk......",
    "......kwwk......",
    "......kkkk......",
    "................",
    ".k...k....k...k.",
    ".kk.k......k.kk.",
    ".kkk........kkk.",
    ".kkkk......kkkk.",
    "................",
];

/// The Normal Size button's glyph, in [`FIT_GLYPH`]'s style: "1:1".
const NORMAL_SIZE_GLYPH: [&str; 16] = [
    "................",
    "................",
    "................",
    "..kk........kk..",
    ".kkk.......kkk..",
    "..kk...kk...kk..",
    "..kk...kk...kk..",
    "..kk........kk..",
    "..kk...kk...kk..",
    "..kk...kk...kk..",
    "..kk........kk..",
    ".kkkk......kkkk.",
    "................",
    "................",
    "................",
    "................",
];

/// The backbuffer's pixels for drawing with the CPU: rows of `0xAARRGGBB`
/// (whoever presents them ignores alpha), `w` apart.
pub struct Canvas<'a> {
    px: &'a mut [u32],
    w: i32,
    h: i32,
}

impl Canvas<'_> {
    fn fill(&mut self, r: RECT, c: u32) {
        let (x0, x1) = (r.left.max(0), r.right.min(self.w));
        let (y0, y1) = (r.top.max(0), r.bottom.min(self.h));
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            let row = (y * self.w) as usize;
            self.px[row + x0 as usize..row + x1 as usize].fill(c);
        }
    }

    /// `text` in `r` with DrawText's `flags`, in `color`.
    pub fn text(&mut self, r: RECT, text: &str, font: HFONT, color: u32, flags: DRAW_TEXT_FORMAT) {
        let all = rc(0, 0, self.w, self.h);
        uitext::draw(self.px, self.w, self.h, all, r, text, font, color, flags);
    }
}

/// The colour of a Magnifier or Airbrush picture's pixel `c`: inverted on
/// a chosen item's selection colour, as jspaint draws it; otherwise its
/// black in the theme's text colour, which shows on Classic Dark's and
/// Occult's dark faces as well as on Classic Light's grey.
fn option_ink(c: u32, chosen: bool, t: &Theme) -> u32 {
    if chosen {
        c ^ 0x00FF_FFFF
    } else if c == 0xFF00_0000 {
        t.text
    } else {
        c
    }
}

/// The colour of a tool box glyph's letter ([`FIT_GLYPH`]): `k` the
/// theme's text colour, so the glyph shows on the dark themes' faces,
/// `w` white; `None` leaves the pixel.
fn glyph_ink(ch: u8, t: &Theme) -> Option<u32> {
    match ch {
        b'k' => Some(t.text),
        b'w' => Some(0xFFFF_FFFF),
        _ => None,
    }
}

/// Draws Windows 98 chrome into a [`Canvas`] at UI scale `s`, in the
/// colours of theme `t`.
pub(crate) struct Painter<'a, 'b> {
    c: &'a mut Canvas<'b>,
    s: i32,
    t: &'a Theme,
    /// Nothing is drawn outside it: each part of the chrome is drawn
    /// clipped to its own rectangle, so a part a short window cuts off
    /// never draws over its neighbour.
    clip: RECT,
}

impl<'a, 'b> Painter<'a, 'b> {
    pub(crate) fn new(c: &'a mut Canvas<'b>, s: i32, t: &'a Theme) -> Self {
        Self { c, s, t, clip: rc(i32::MIN, i32::MIN, i32::MAX, i32::MAX) }
    }

    fn set_clip(&mut self, r: RECT) {
        self.clip = r;
    }

    pub(crate) fn scale(&self) -> i32 {
        self.s
    }

    pub(crate) fn theme(&self) -> &'a Theme {
        self.t
    }

    pub(crate) fn fill(&mut self, r: RECT, c: u32) {
        let k = self.clip;
        self.c.fill(rc(r.left.max(k.left), r.top.max(k.top), r.right.min(k.right), r.bottom.min(k.bottom)), c);
    }

    /// Fills `r` with a dither of `a` and `b` in `s` x `s` cells, `a` in
    /// the cell at `(ox, oy)`: jspaint's `--checker` when `a` and `b` are
    /// ButtonHilight and ButtonFace.
    pub(crate) fn checker(&mut self, r: RECT, ox: i32, oy: i32, a: u32, b: u32) {
        let s = self.s;
        let cell = |v: i32, o: i32| (v - o).div_euclid(s);
        let mut y = r.top;
        while y < r.bottom {
            let y1 = (oy + (cell(y, oy) + 1) * s).min(r.bottom);
            let mut x = r.left;
            while x < r.right {
                let x1 = (ox + (cell(x, ox) + 1) * s).min(r.right);
                let even = (cell(x, ox) + cell(y, oy)) & 1 == 0;
                self.fill(rc(x, y, x1, y1), if even { a } else { b });
                x = x1;
            }
            y = y1;
        }
    }

    /// Pixel art: each `#` in `rows` is an `s` x `s` block of `c`, the
    /// first row's first character at `(x, y)`.
    pub(crate) fn mask(&mut self, rows: &[&str], x: i32, y: i32, c: u32) {
        let s = self.s;
        for (j, row) in rows.iter().enumerate() {
            for (i, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    let (px, py) = (x + i as i32 * s, y + j as i32 * s);
                    self.fill(rc(px, py, px + s, py + s), c);
                }
            }
        }
    }

    /// A rectangle `(x, y, w, h)` in pixels at 100% from `(ox, oy)`.
    fn fill_at(&mut self, ox: i32, oy: i32, (x, y, w, h): Item, c: u32) {
        let s = self.s;
        self.fill(rc(ox + x * s, oy + y * s, ox + (x + w) * s, oy + (y + h) * s), c);
    }

    /// One ring of a bevel, `s` pixels thick, as Windows draws one: the
    /// top-left colour on the top and left edges, which stop one step
    /// short of the far corners, and the bottom-right colour on the rest.
    pub(crate) fn ring(&mut self, r: RECT, tl: u32, br: u32) {
        let s = self.s;
        self.fill(rc(r.left, r.top, r.right - s, r.top + s), tl);
        self.fill(rc(r.left, r.top, r.left + s, r.bottom - s), tl);
        self.fill(rc(r.left, r.bottom - s, r.right, r.bottom), br);
        self.fill(rc(r.right - s, r.top, r.right, r.bottom), br);
    }

    /// As [`ring`](Self::ring), but the top-left colour runs the full
    /// length of its edges: a raised tool button's inner ring in Paint 98.
    fn ring_tl_over(&mut self, r: RECT, tl: u32, br: u32) {
        let s = self.s;
        self.fill(rc(r.left + s, r.bottom - s, r.right, r.bottom), br);
        self.fill(rc(r.right - s, r.top + s, r.right, r.bottom), br);
        self.fill(rc(r.left, r.top, r.right, r.top + s), tl);
        self.fill(rc(r.left, r.top, r.left + s, r.bottom), tl);
    }

    fn raised(&mut self, r: RECT) {
        let t = self.t;
        self.ring(r, t.hilight, t.dk_shadow);
        self.ring(inset(r, self.s), t.light, t.shadow);
    }

    fn sunken(&mut self, r: RECT) {
        let t = self.t;
        self.ring(r, t.shadow, t.hilight);
        self.ring(inset(r, self.s), t.dk_shadow, t.light);
    }

    /// A tool button (jspaint's `.tool`): raised with a dark outer bottom
    /// and right edge; pressed, sunken over a dither of the face and the
    /// highlight. Returns where its 16 x 16 icon goes, one pixel lower and
    /// further right when pressed.
    fn tool_button(&mut self, r: RECT, pressed: bool) -> (i32, i32) {
        let (s, t) = (self.s, self.t);
        if pressed {
            self.ring(r, t.dk_shadow, t.hilight);
            self.ring(inset(r, s), t.shadow, t.face);
            // jspaint's `--checker` behind the button's padding box: its
            // corner pixel is the highlight.
            self.checker(inset(r, 2 * s), r.left + s, r.top + s, t.hilight, t.face);
            (r.left + 5 * s, r.top + 5 * s)
        } else {
            self.fill(r, t.face);
            self.ring(r, t.face, t.dk_shadow);
            self.ring_tl_over(rc(r.left, r.top, r.right - s, r.bottom - s), t.hilight, t.shadow);
            (r.left + 4 * s, r.top + 4 * s)
        }
    }

    /// Part `(sx, sy, w, h)` of `sprite` with its top-left at `(x, y)`,
    /// each pixel an `s` x `s` block; `map` gives the colour drawn for
    /// each opaque one.
    fn sprite(&mut self, sprite: &Sprite, (sx, sy, w, h): Item, x: i32, y: i32, map: impl Fn(u32) -> u32) {
        let s = self.s;
        for j in 0..h.min(sprite.h - sy) {
            for i in 0..w.min(sprite.w - sx) {
                let c = sprite.at(sx + i, sy + j);
                if c != 0 {
                    let (px, py) = (x + i * s, y + j * s);
                    self.fill(rc(px, py, px + s, py + s), map(c));
                }
            }
        }
    }

    fn glyph(&mut self, rows: &[&str], x: i32, y: i32) {
        let s = self.s;
        for (j, row) in rows.iter().enumerate() {
            for (i, ch) in row.bytes().enumerate() {
                let Some(c) = glyph_ink(ch, self.t) else { continue };
                let (px, py) = (x + i as i32 * s, y + j as i32 * s);
                self.fill(rc(px, py, px + s, py + s), c);
            }
        }
    }

    fn toolbox(&mut self, l: &Layout, st: &State) {
        let (s, t) = (self.s, self.t);
        let b = l.toolbox;
        self.fill(b, t.face);
        // Paint 98's etched line under the menu bar; the canvas frame's
        // top edge continues it.
        self.fill(rc(b.left, b.top, b.right, b.top + s), t.shadow);
        self.fill(rc(b.left, b.top + s, b.right, b.top + 2 * s), t.hilight);
        let icons = art::tools(t.icons);
        for i in 0..TOOLS {
            let (x, y) = self.tool_button(l.tool(i), i == st.tool);
            self.sprite(icons, (16 * i as i32, 0, 16, 16), x, y, |c| c);
        }
        let (x, y) = self.tool_button(l.tool(TOOLS), false);
        self.glyph(&FIT_GLYPH, x, y);
        let (x, y) = self.tool_button(l.tool(NORMAL_SIZE), false);
        self.glyph(&NORMAL_SIZE_GLYPH, x, y);
        self.options(l, st);
    }

    /// The options box and what its chooser shows (jspaint's
    /// `tool-options.js`): a chosen item gets the selection colour behind
    /// it, its drawn shapes the selection's text colour, and its sprites
    /// inverted, except the transparency pictures, which jspaint never
    /// inverts. The Magnifier's and Airbrush's black is the theme's text
    /// colour while not chosen ([`option_ink`]).
    fn options(&mut self, l: &Layout, st: &State) {
        let (s, t) = (self.s, self.t);
        let b = l.options_box();
        self.ring(b, t.shadow, t.hilight);
        let ch = st.chooser;
        if let Chooser::Picked(c) = ch {
            self.fill(inset(b, s), over(c, t.face));
            return;
        }
        for i in 0..ch.items().len() {
            if ch == Chooser::Magnifier && i >= MAGNIFIER_ZOOMS.len() {
                // The hidden item: clickable, never drawn, even chosen.
                continue;
            }
            let r = l.option(ch, i);
            let on = st.chosen == Some(i);
            let (bg, fg) = if on { (t.selection, t.selection_text) } else { (t.face, t.text) };
            let ink = move |c: u32| option_ink(c, on, t);
            self.fill(r, bg);
            let (x, y) = (r.left, r.top);
            match ch {
                Chooser::Transparency => {
                    let sy = if i == 0 { 0 } else { 22 };
                    self.sprite(art::transparency(t.icons), (0, sy, 35, 23), x + 2 * s, y + 2 * s, |c| c);
                }
                Chooser::Eraser => {
                    // jspaint's `render_brush` of a square in a 39 x 16
                    // canvas, centred on (20, 8).
                    let n = ERASER_SIZES[i] as i32;
                    self.fill_at(x, y, (20 - n / 2, 8 - n / 2, n, n), fg);
                }
                Chooser::Magnifier => {
                    self.sprite(&art::MAGNIFICATION, (23 * i as i32, 0, 23, 9), x + 8 * s, y + 2 * s, ink);
                }
                Chooser::Brush => {
                    // The brush stamped at (5, 5) of a 10 x 10 canvas.
                    let (shape, size) = BRUSH_OPTIONS[i];
                    for &(dy, x0, x1) in Brush::new(shape, size).runs() {
                        let row = 5 + dy;
                        let (x0, x1) = ((5 + x0).max(0), (5 + x1).min(10));
                        if (0..10).contains(&row) && x0 < x1 {
                            self.fill_at(x, y, (x0, row, x1 - x0, 1), fg);
                        }
                    }
                }
                Chooser::Airbrush => {
                    let (_, _, w, h) = AIRBRUSH_ITEMS[i];
                    self.sprite(&art::AIRBRUSH_SIZES, (AIRBRUSH_SOURCE_X[i], 0, w, h), x, y, ink);
                }
                Chooser::Stroke => {
                    let n = STROKE_WIDTHS[i] as i32;
                    self.fill_at(x, y, (5, (12 - n) / 2, 29, n), fg);
                }
                Chooser::FillStyle => {
                    let style = FILL_STYLES[i];
                    if style != FillStyle::Fill {
                        self.fill_at(x, y, (5, 5, 29, 11), fg);
                    }
                    let inside = if style == FillStyle::Outline { bg } else { t.shadow };
                    self.fill_at(x, y, (6, 6, 27, 9), inside);
                }
                Chooser::Empty | Chooser::Picked(_) => {}
            }
        }
    }

    fn colorbox(&mut self, l: &Layout, st: &State) {
        let (s, t) = (self.s, self.t);
        self.fill(l.colorbox, t.face);
        if l.vertical && l.colorbox.top == l.menu_bar.bottom {
            // The tool box is hidden: the column takes over its etched
            // line under the menu bar.
            let b = l.colorbox;
            self.fill(rc(b.left, b.top, b.right, b.top + s), t.shadow);
            self.fill(rc(b.left, b.top + s, b.right, b.top + 2 * s), t.hilight);
        }
        let cc = l.current_colors();
        self.sunken(cc);
        // jspaint's `--checker` behind the two colours; Paint 98's corner
        // pixel is the face.
        let inside = inset(cc, 2 * s);
        self.checker(inside, inside.left + s, inside.top, t.hilight, t.face);
        let sec = rc(cc.left + 13 * s, cc.top + 13 * s, cc.left + 28 * s, cc.top + 28 * s);
        self.raised(sec);
        self.swatch(inset(sec, 2 * s), &st.secondary);
        let pri = rc(cc.left + 5 * s, cc.top + 5 * s, cc.left + 20 * s, cc.top + 20 * s);
        self.raised(pri);
        self.swatch(inset(pri, 2 * s), &st.primary);
        for (i, c) in st.palette.iter().take(SWATCHES).enumerate() {
            let r = l.swatch(i);
            self.sunken(r);
            self.swatch(inset(r, 2 * s), c);
        }
        self.alpha_slider(l, 0, &st.primary);
        self.alpha_slider(l, 1, &st.secondary);
    }

    /// Fills `r` with a colour, or with a pattern from `r`'s top-left
    /// corner, a pattern pixel `s` x `s` screen pixels, as jspaint fills
    /// a swatch's canvas with the pattern. A colour less than opaque shows
    /// over the canvas's checkerboard ([`checker_at`]).
    fn swatch(&mut self, r: RECT, sw: &Swatch) {
        let s = self.s;
        if let Swatch::Color(c) = *sw
            && c >> 24 == 0xFF
        {
            self.fill(r, c);
            return;
        }
        for (j, y) in (r.top..r.bottom).step_by(s as usize).enumerate() {
            for (i, x) in (r.left..r.right).step_by(s as usize).enumerate() {
                let (i, j) = (i as i32, j as i32);
                let c = over(sw.at(i, j), checker_at(i, j));
                self.fill(rc(x, y, (x + s).min(r.right), (y + s).min(r.bottom)), c);
            }
        }
    }

    /// Opacity slider `k` for swatch `sw`: Edit Colors' luminosity bar on
    /// its side. The bar shows the swatch's colour at each step's alpha
    /// over the canvas's checkerboard, transparent at the left, and the
    /// arrow under it points up at the step of its alpha.
    fn alpha_slider(&mut self, l: &Layout, k: usize, sw: &Swatch) {
        let (s, t) = (self.s, self.t);
        let bar = l.alpha_bar(k);
        self.ring(bar, t.shadow, t.hilight);
        let inner = inset(bar, s);
        let c = sw.color();
        for i in 0..ALPHA_STEPS {
            let a = u32::from(step_alpha(i)) << 24;
            for j in 0..ALPHA_BAR_H - 2 {
                let ink = over((c & 0x00FF_FFFF) | a, checker_at(i, j));
                let (x, y) = if l.vertical {
                    (inner.left + j * s, inner.bottom - (i + 1) * s)
                } else {
                    (inner.left + i * s, inner.top + j * s)
                };
                self.fill(rc(x, y, x + s, y + s), ink);
            }
        }
        let step = alpha_step(sw.alpha());
        if l.vertical {
            // Right of the bar, pointing left at the step.
            let tip = inner.bottom - (step + 1) * s;
            for r in 0..5 {
                let x = bar.right + (1 + r) * s;
                self.fill(rc(x, tip - r * s, x + s, tip + (r + 1) * s), t.text);
            }
            return;
        }
        let tip = inner.left + step * s;
        for r in 0..5 {
            let y = bar.bottom + (1 + r) * s;
            self.fill(rc(tip - r * s, y, tip + (r + 1) * s, y + s), t.text);
        }
    }
}

/// The canvas's checkerboard (`paint_core::render`) at pixel `(x, y)`
/// of a swatch or a slider at 100%: what shows through a colour less
/// than opaque.
fn checker_at(x: i32, y: i32) -> u32 {
    if (x / CHECKER_CELL + y / CHECKER_CELL) & 1 == 0 { CHECKER_LIGHT } else { CHECKER_DARK }
}

/// `c` drawn over `under` with its alpha.
fn over(c: u32, under: u32) -> u32 {
    let a = c >> 24;
    let mix = |shift: u32| {
        let (f, b) = ((c >> shift) & 0xFF, (under >> shift) & 0xFF);
        ((f * a + b * (255 - a) + 127) / 255) << shift
    };
    0xFF00_0000 | mix(16) | mix(8) | mix(0)
}

/// Draws the parts of the chrome that `dirty` touches into `buf`, which
/// must cover the layout. What `dirty` misses keeps what the buffer
/// held, so a change to the status bar redraws only the status bar.
pub fn paint(buf: &mut Backbuffer, l: &Layout, t: &Theme, font: HFONT, font_h: i32, st: &State, dirty: RECT) {
    let s = l.scale;
    let panels = l.status_panels();
    if let Some(mut canvas) = buf.canvas() {
        let mut p = Painter::new(&mut canvas, s, t);
        if intersects(&l.toolbox, &dirty) {
            p.set_clip(l.toolbox);
            p.toolbox(l, st);
        }
        if intersects(&l.frame, &dirty) {
            p.set_clip(l.frame);
            p.sunken(l.frame);
        }
        if intersects(&l.colorbox, &dirty) {
            p.set_clip(l.colorbox);
            p.colorbox(l, st);
        }
        if intersects(&l.status, &dirty) {
            p.set_clip(l.status);
            p.fill(l.status, t.face);
            for r in &panels {
                if r.right - r.left > 2 * s {
                    p.ring(*r, t.shadow, t.hilight);
                }
            }
        }
        if !intersects(&l.status, &dirty) {
            return;
        }
        for (r, text) in panels.iter().zip([&st.message, &st.position, &st.color, &st.size, &st.zoom]) {
            if r.right - r.left <= 2 * s {
                continue;
            }
            let y = r.top + (r.bottom - r.top - font_h) / 2;
            let at = rc(r.left + 3 * s, y, canvas.w, y + font_h);
            canvas.text(at, text, font, t.text, DT_LEFT | DT_SINGLELINE | DT_NOCLIP | DT_NOPREFIX);
        }
    }
}

/// An off-screen buffer the chrome is drawn into before it is presented
/// whole, so a repaint never shows half-drawn chrome.
pub struct Backbuffer {
    px: Vec<u32>,
    w: i32,
    h: i32,
}

impl Backbuffer {
    pub fn new() -> Self {
        Self { px: Vec::new(), w: 0, h: 0 }
    }

    /// Makes the buffer at least `w` x `h`; a new one starts black, so
    /// the caller repaints all of it.
    pub fn reserve(&mut self, w: i32, h: i32) {
        if w <= self.w && h <= self.h && !self.px.is_empty() {
            return;
        }
        let (w, h) = (w.max(1), h.max(1));
        self.px = vec![0; (w * h) as usize];
        self.w = w;
        self.h = h;
    }

    /// The pixels, for drawing into; `None` before the first
    /// [`reserve`](Self::reserve).
    pub fn canvas(&mut self) -> Option<Canvas<'_>> {
        if self.px.is_empty() {
            return None;
        }
        Some(Canvas { px: &mut self.px, w: self.w, h: self.h })
    }

    /// The pixels and their width, for whoever presents them.
    pub fn pixels(&self) -> (&[u32], i32) {
        (&self.px, self.w)
    }
}

#[cfg(test)]
mod tests {
    use paint_core::brush::Shape;

    use super::*;

    /// Every chooser's items lie inside the options box (the magnifier's
    /// hidden one apart), one per choice, and none overlap.
    #[test]
    fn items_fit_the_box() {
        let counts = [
            (Chooser::Transparency, 2),
            (Chooser::Eraser, ERASER_SIZES.len()),
            (Chooser::Magnifier, MAGNIFIER_CHOICES.len()),
            (Chooser::Brush, BRUSH_OPTIONS.len()),
            (Chooser::Airbrush, AIRBRUSH_SIZES.len()),
            (Chooser::Stroke, STROKE_WIDTHS.len()),
            (Chooser::FillStyle, FILL_STYLES.len()),
        ];
        for (ch, n) in counts {
            let items = ch.items();
            assert_eq!(items.len(), n, "{ch:?}");
            for (i, &(x, y, w, h)) in items.iter().enumerate() {
                let hidden = ch == Chooser::Magnifier && i == 4;
                if !hidden {
                    assert!(x >= 0 && y >= 0 && x + w <= OPTIONS_W - 2 && y + h <= OPTIONS_H - 2, "{ch:?} {i}");
                }
                for &(x2, y2, w2, h2) in &items[i + 1..] {
                    assert!(x + w <= x2 || x2 + w2 <= x || y + h <= y2 || y2 + h2 <= y, "{ch:?} {i} overlaps");
                }
            }
        }
    }

    /// A click on an item finds it, at every scale, and choosing it makes
    /// it the chosen one.
    #[test]
    fn options_hit_and_choose() {
        for s in [1, 2, 3] {
            let l = Layout::new(800 * s, 600 * s, s, 20 * s, &Parts::default());
            for ch in [
                Chooser::Transparency,
                Chooser::Eraser,
                Chooser::Brush,
                Chooser::Airbrush,
                Chooser::Stroke,
                Chooser::FillStyle,
            ] {
                for i in 0..ch.items().len() {
                    let r = l.option(ch, i);
                    assert_eq!(l.hit(r.left, r.top, ch), Hit::Option(i));
                    assert_eq!(l.hit(r.right - 1, r.bottom - 1, ch), Hit::Option(i));
                    let o = ch.choose(i, Options::default());
                    assert_eq!(ch.chosen(&o, 100), Some(i), "{ch:?} {i}");
                }
            }
            for (i, &z) in MAGNIFIER_CHOICES.iter().enumerate() {
                let r = l.option(Chooser::Magnifier, i);
                assert_eq!(l.hit(r.left, r.bottom - 1, Chooser::Magnifier), Hit::Option(i));
                assert_eq!(Chooser::Magnifier.chosen(&Options::default(), z), Some(i));
            }
            // The tool buttons still win where they are.
            let r = l.tool(3);
            assert_eq!(l.hit(r.left, r.top, Chooser::Brush), Hit::Tool(3));
            assert_eq!(l.hit(l.tool(TOOLS).left, l.tool(TOOLS).top, Chooser::Brush), Hit::Fit);
            // Normal Size sits right of Zoom To Window, inside the box.
            let (f, n) = (l.tool(TOOLS), l.tool(NORMAL_SIZE));
            assert_eq!((n.left, n.top), (f.right, f.top));
            assert!(n.right <= l.toolbox.right);
            assert_eq!(l.hit(n.right - 1, n.bottom - 1, Chooser::Brush), Hit::NormalSize);
            let c = l.current_colors();
            assert_eq!(l.hit(c.left, c.top, Chooser::Brush), Hit::Colors);
            assert_eq!(l.hit(c.right - 1, c.bottom - 1, Chooser::Brush), Hit::Colors);
            assert_eq!(l.hit(l.swatch(0).left, l.swatch(0).top, Chooser::Brush), Hit::Swatch(0));
        }
    }

    /// A pattern swatch shows its pattern from the swatch's corner, each
    /// pattern pixel a UI-scale square; a colour fills it.
    #[test]
    fn pattern_swatches_show_their_pattern() {
        use paint_core::paint::Pattern;
        let p = Pattern::dither(0.5, 0xFF00_0000, 0xFFFF_FFFF);
        for s in [1, 2, 3] {
            let (w, h) = (40 * s, 30 * s);
            let mut px = vec![0u32; (w * h) as usize];
            let mut canvas = Canvas { px: &mut px, w, h };
            let r = rc(5, 7, 5 + 13 * s, 7 + 13 * s);
            Painter::new(&mut canvas, s, &crate::shared::CLASSIC_LIGHT).swatch(r, &Swatch::Pattern(p));
            for y in r.top..r.bottom {
                for x in r.left..r.right {
                    let want = p.at((x - r.left) / s, (y - r.top) / s);
                    assert_eq!(px[(y * w + x) as usize], want, "s {s} at {x},{y}");
                }
            }
            assert_eq!(px[(6 * w + 5) as usize], 0, "nothing outside");
            let mut canvas = Canvas { px: &mut px, w, h };
            Painter::new(&mut canvas, s, &crate::shared::CLASSIC_LIGHT).swatch(r, &Swatch::Color(0xFF12_3456));
            assert_eq!(px[(r.top * w + r.left) as usize], 0xFF12_3456);
        }
    }

    /// A hidden part gives its room to the canvas; the menu bar stays.
    #[test]
    fn opacity_steps_run_from_transparent_to_opaque() {
        assert_eq!((step_alpha(0), step_alpha(ALPHA_STEPS - 1)), (0, 255));
        assert_eq!((step_alpha(-5), step_alpha(ALPHA_STEPS + 5)), (0, 255), "clamped");
        for i in 0..ALPHA_STEPS {
            assert_eq!(alpha_step(step_alpha(i)), i, "step {i}");
            if i > 0 {
                assert!(step_alpha(i) > step_alpha(i - 1), "step {i} rises");
            }
        }
        assert_eq!(alpha_step(0x80), 64, "half opaque is the middle step");
    }

    /// The sliders sit right of the palette by the current colours' gap,
    /// level with the swatch rows, a step a pixel at 100% and `s` pixels
    /// at UI scale `s`; a press anywhere on a slider's row takes it, and a
    /// drag past its ends holds there.
    #[test]
    fn opacity_sliders_lie_beside_the_palette() {
        for s in [1, 2] {
            let l = Layout::new(800 * s, 600 * s, s, 20 * s, &Parts::default());
            let gap = l.swatch(0).left - l.current_colors().right;
            assert_eq!(l.alpha_bar(0).left - l.swatch(13).right, gap, "scale {s}");
            for k in 0..2 {
                let (b, row) = (l.alpha_bar(k), l.swatch(14 * k));
                assert_eq!(b.top, row.top, "scale {s}, slider {k}");
                assert_eq!(b.right - b.left, (ALPHA_STEPS + 2) * s, "a frame and a pixel a step");
                let first = b.left + s;
                let y = b.top;
                assert_eq!(l.alpha_at(k, first, y), 0);
                assert_eq!(l.alpha_at(k, first + s - 1, y), 0, "a step is s pixels wide");
                assert_eq!(l.alpha_at(k, first + s, y), step_alpha(1));
                assert_eq!(l.alpha_at(k, first + (ALPHA_STEPS - 1) * s, y), 255);
                assert_eq!((l.alpha_at(k, 0, y), l.alpha_at(k, 10_000, y)), (0, 255));
                assert_eq!(l.hit(first, b.top, Chooser::Brush), Hit::Alpha(k));
                assert_eq!(l.hit(first, b.bottom + 2 * s, Chooser::Brush), Hit::Alpha(k), "on the arrow's row");
            }
            assert!(l.alpha_bar(0).bottom + 5 * s < l.alpha_bar(1).top, "the first arrow clears the second bar");
            assert!(l.alpha_bar(1).bottom + 6 * s <= l.colorbox.bottom, "the second arrow fits the box");
        }
    }

    fn in_column() -> Parts {
        Parts { color_box_in_tool_box: true, ..Parts::default() }
    }

    /// View > Color Box in Tool Box: the colour box leaves the window's
    /// foot for the foot of the tool box's column, which reaches the
    /// status bar; turned a quarter anticlockwise, the current colours
    /// are at its foot, swatch 0 just above them on the left, the palette
    /// rising from there, the sliders above it with transparent at their
    /// foot, and every part centred across the column.
    #[test]
    fn the_colour_box_in_the_tool_box_turns_a_quarter_anticlockwise() {
        for s in [1, 2] {
            let l = Layout::new(800 * s, 900 * s, s, 20 * s, &in_column());
            assert!(l.vertical);
            let (col, st) = (l.colorbox, l.status.top);
            assert_eq!((col.left, col.right, col.bottom), (0, TOOLBOX_W * s, st), "scale {s}");
            assert_eq!(l.toolbox.bottom, col.top, "the tool box meets it");
            assert_eq!((l.frame.left, l.frame.bottom), (TOOLBOX_W * s, st), "the canvas reaches the status bar");
            assert_eq!(col.bottom - col.top, V_COLORBOX_H * s, "a tall window leaves the rest to the tool box");
            assert!(l.options_box().bottom <= col.top);
            let centred = |r: RECT| (col.left + col.right) - (r.left + r.right);
            let cc = l.current_colors();
            assert_eq!(col.bottom - cc.bottom, 4 * s);
            assert!(centred(cc).abs() <= s, "the current colours are centred");
            assert_eq!(cc.top - l.swatch(0).bottom, 4 * s);
            assert_eq!(l.swatch(14).left, l.swatch(0).right, "row 2 is the right column");
            assert!(centred(rc(l.swatch(0).left, 0, l.swatch(14).right, 0)).abs() <= s, "the palette is centred");
            for i in 0..SWATCHES {
                let r = l.swatch(i);
                assert_eq!((r.right - r.left, r.bottom - r.top), (V_SWATCH * s, V_SWATCH * s));
                if i % 14 > 0 {
                    assert_eq!(r.bottom, l.swatch(i - 1).top, "swatch {i} is above swatch {}", i - 1);
                }
                assert_eq!(l.hit((r.left + r.right) / 2, (r.top + r.bottom) / 2, Chooser::Brush), Hit::Swatch(i));
            }
            assert_eq!(l.hit((cc.left + cc.right) / 2, (cc.top + cc.bottom) / 2, Chooser::Brush), Hit::Colors);
            assert_eq!(l.swatch(13).top - l.alpha_bar(0).bottom, 4 * s, "the sliders sit 4 above the palette");
            assert_eq!(l.alpha_bar(0).top - col.top, 7 * s, "the arrow's overhang and 4 pixels clear");
            assert_eq!(
                l.alpha_bar(1).left - l.alpha_bar(0).left,
                ALPHA_ROW_H * s,
                "the secondary's right of the primary's"
            );
            for k in 0..2 {
                let b = l.alpha_bar(k);
                assert_eq!((b.right - b.left, b.bottom - b.top), (ALPHA_BAR_H * s, (ALPHA_STEPS + 2) * s));
                let (x, foot) = (b.left + s, b.bottom - s - 1);
                assert_eq!(l.alpha_at(k, x, foot), 0, "transparent at the foot");
                assert_eq!(l.alpha_at(k, x, foot - (s - 1)), 0, "a step is s pixels tall");
                assert_eq!(l.alpha_at(k, x, foot - s), step_alpha(1));
                assert_eq!(l.alpha_at(k, x, b.top + s), 255, "opaque at the top");
                assert_eq!((l.alpha_at(k, x, 10_000), l.alpha_at(k, x, -10_000)), (0, 255), "clamped");
                assert_eq!(l.hit(b.right + 3 * s, foot, Chooser::Brush), Hit::Alpha(k), "on the arrow's column");
            }
        }
    }

    /// Too short a window for both: the tool box keeps its room and the
    /// colour box loses its top; the current colours stay at its foot.
    #[test]
    fn a_short_window_cuts_the_colour_box_from_the_top() {
        let l = Layout::new(800, 500, 1, 20, &in_column());
        assert_eq!(l.colorbox.top, l.toolbox.top + TOOLBOX_CONTENT_H);
        assert_eq!(l.colorbox.bottom - l.current_colors().bottom, 4);
        let b = l.alpha_bar(0);
        assert!(b.bottom <= l.colorbox.top, "the sliders are cut off");
        assert_ne!(l.hit(b.left + 1, b.bottom - 2, Chooser::Brush), Hit::Alpha(0), "and take no press");
    }

    /// Each part is drawn clipped to its rectangle: in a window too short
    /// for the tool box, its buttons draw nothing into the colour box.
    #[test]
    fn a_cut_off_tool_box_draws_nothing_below_it() {
        let (w, h) = (800, 250);
        let l = Layout::new(w, h, 1, 20, &Parts::default());
        assert!(l.tool(NORMAL_SIZE).bottom > l.colorbox.top, "the buttons reach past the tool box");
        let mut px = vec![0u32; (w * h) as usize];
        let mut canvas = Canvas { px: &mut px, w, h };
        let mut p = Painter::new(&mut canvas, 1, &crate::shared::CLASSIC_LIGHT);
        p.set_clip(l.toolbox);
        p.toolbox(&l, &State::default());
        let c = l.colorbox;
        assert!((c.top..c.bottom).all(|y| (c.left..c.right).all(|x| px[(y * w + x) as usize] == 0)));
    }

    /// The colour box's place is kept while it is hidden, and changes
    /// nothing then; with the tool box hidden the column holds the colour
    /// box alone, and takes over the etched line under the menu bar.
    #[test]
    fn the_column_with_one_part_hidden() {
        let hidden = Layout::new(800, 900, 1, 20, &Parts { color_box: false, ..in_column() });
        let plain = Layout::new(800, 900, 1, 20, &Parts { color_box: false, ..Parts::default() });
        assert!(!hidden.vertical);
        assert_eq!((hidden.frame, hidden.toolbox, hidden.colorbox), (plain.frame, plain.toolbox, plain.colorbox));
        let l = Layout::new(800, 900, 1, 20, &Parts { tool_box: false, ..in_column() });
        assert_eq!(l.toolbox.bottom - l.toolbox.top, 0);
        assert_eq!((l.colorbox.top, l.colorbox.right, l.frame.left), (20, TOOLBOX_W, TOOLBOX_W));
        assert_eq!(l.colorbox.bottom - l.current_colors().bottom, 4);
    }

    #[test]
    fn colours_show_as_hex_with_alpha_only_when_not_opaque() {
        assert_eq!(hex(0xFF12_ABEF), "#12ABEF");
        assert_eq!(hex(0x8000_00FF), "#0000FF80");
        assert_eq!(hex(0x0000_0000), "#00000000");
    }

    #[test]
    fn the_status_panels_are_in_order_and_apart() {
        let l = Layout::new(1000, 600, 1, 20, &Parts::default());
        let p = l.status_panels();
        for w in p.windows(2) {
            assert_eq!(w[1].left - w[0].right, 2, "{p:?}");
        }
        assert_eq!(p[2].right - p[2].left, 68, "the colour panel");
    }

    #[test]
    fn the_palette_sits_4_pixels_from_the_colour_box_top_and_the_status_frames() {
        for s in [1, 2] {
            let l = Layout::new(800 * s, 600 * s, s, 20 * s, &Parts::default());
            assert_eq!(l.swatch(0).top - l.colorbox.top, 4 * s, "scale {s}");
            assert_eq!(l.current_colors().top, l.swatch(0).top, "scale {s}");
            assert_eq!(l.status_panels()[0].top - l.swatch(14).bottom, 4 * s, "scale {s}");
        }
    }

    #[test]
    fn hidden_parts_give_their_room_to_the_canvas() {
        let s = 2;
        let (w, h, menu) = (800 * s, 600 * s, 20 * s);
        let all = Layout::new(w, h, s, menu, &Parts::default());
        assert_eq!(all.menu_bar, rc(0, 0, w, menu));
        assert_eq!((all.frame.left, all.frame.top), (TOOLBOX_W * s, menu));
        assert_eq!(all.frame.bottom, h - (STATUS_H + COLORBOX_H) * s);
        let hide = |f: fn(&mut Parts)| {
            let mut p = Parts::default();
            f(&mut p);
            Layout::new(w, h, s, menu, &p)
        };
        let l = hide(|p| p.tool_box = false);
        assert_eq!((l.frame.left, l.toolbox.right - l.toolbox.left), (0, 0));
        assert_eq!(l.hit(l.tool(0).left, l.tool(0).top, Chooser::Brush), Hit::Nothing);
        let l = hide(|p| p.color_box = false);
        assert_eq!(l.frame.bottom, h - STATUS_H * s);
        assert_eq!(l.colorbox.bottom - l.colorbox.top, 0);
        assert_eq!(l.hit(l.swatch(0).left, l.swatch(0).top, Chooser::Brush), Hit::Nothing);
        let l = hide(|p| p.status_bar = false);
        assert_eq!((l.status.top, l.status.bottom), (h, h));
        assert_eq!(l.frame.bottom, h - COLORBOX_H * s);
        let l = hide(|p| {
            p.tool_box = false;
            p.color_box = false;
            p.status_bar = false;
        });
        assert_eq!(l.frame, rc(0, menu, w, h));
        assert_eq!(l.area, rc(2 * s, menu + 2 * s, w - 2 * s, h - 2 * s));
        // A window too small for the chrome lays out without overlaps.
        let l = Layout::new(30, 50, 1, 20, &Parts::default());
        assert!(l.toolbox.top >= l.menu_bar.bottom && l.status.bottom == 50 && l.area.bottom >= l.area.top);
    }

    /// Options set another way (`+` and `-`) highlight nothing.
    #[test]
    fn off_list_sizes_choose_nothing() {
        let o = Options { brush_shape: Shape::Circle, brush_size: 9, eraser_size: 7, stroke: 6, ..Options::default() };
        assert_eq!(Chooser::Brush.chosen(&o, 100), None);
        assert_eq!(Chooser::Eraser.chosen(&o, 100), None);
        assert_eq!(Chooser::Stroke.chosen(&o, 100), None);
        assert_eq!(Chooser::Magnifier.chosen(&o, 400), None);
    }

    /// The Magnifier's and Airbrush's pictures show on every theme's
    /// face: black is the text colour (white on the dark themes), and a
    /// chosen item's picture is inverted.
    #[test]
    fn option_pictures_follow_the_theme() {
        use crate::shared::{CLASSIC_DARK, CLASSIC_LIGHT, OCCULT};
        for t in [&CLASSIC_LIGHT, &CLASSIC_DARK, &OCCULT] {
            assert_eq!(option_ink(0xFF00_0000, false, t), t.text);
            assert_eq!(option_ink(0xFF00_0000, true, t), 0xFFFF_FFFF);
            assert_eq!(option_ink(0xFF80_8080, false, t), 0xFF80_8080);
        }
        assert_eq!(option_ink(0xFF00_0000, false, &CLASSIC_DARK), 0xFFFF_FFFF);
        // The Zoom To Window glyph's black likewise.
        for t in [&CLASSIC_LIGHT, &CLASSIC_DARK, &OCCULT] {
            assert_eq!(glyph_ink(b'k', t), Some(t.text));
            assert_eq!(glyph_ink(b'.', t), None);
        }
        assert_eq!(glyph_ink(b'k', &CLASSIC_DARK), Some(0xFFFF_FFFF));
    }

    #[test]
    fn picked_colour_blends_over_the_face() {
        assert_eq!(over(0xFF12_3456, 0xFFC0_C0C0), 0xFF12_3456);
        assert_eq!(over(0x0012_3456, 0xFFC0_C0C0), 0xFFC0_C0C0);
        assert_eq!(over(0x80FF_FFFF, 0xFF00_0000), 0xFF80_8080);
    }
}
