//! What the `tools` run does, in picture coordinates: each scenario starts a
//! program of its own with a white 320x240 picture (or, for the last, a file)
//! and the same editor made directly, and gives both the same steps.

use paint_core::brush::{AIRBRUSH_SIZES, BRUSH_OPTIONS, ERASER_SIZES};
use paint_core::editor::{FillStyle, Key, Options, STROKE_WIDTHS, ToolId};
use paint_core::{Button, Mods};

/// The picture every scenario but the opened file starts with.
pub const SIZE: (u32, u32) = (320, 240);

// Swatches of the default palette.
const RED_AT: usize = 16;
const GREEN_AT: usize = 18;
const BLUE_AT: usize = 20;
const BLACK_AT: usize = 0;

/// A place on the screen: image pixel `(x, y)`, then `(dx, dy)` screen pixels
/// at a UI scale of 1, to reach the handles beside the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pt {
    pub x: i32,
    pub y: i32,
    pub dx: i32,
    pub dy: i32,
}

fn at(x: i32, y: i32) -> Pt {
    Pt { x, y, dx: 0, dy: 0 }
}

fn off(x: i32, y: i32, dx: i32, dy: i32) -> Pt {
    Pt { x, y, dx, dy }
}

/// The options box's list that item numbers are of.
#[derive(Clone, Copy, Debug)]
pub enum List {
    Brush,
    Eraser,
    Airbrush,
    Stroke,
    FillStyle,
    Transparency,
}

impl List {
    /// What a click on item `i` must set.
    pub fn choose(self, i: usize, o: &mut Options) {
        match self {
            List::Brush => (o.brush_shape, o.brush_size) = BRUSH_OPTIONS[i],
            List::Eraser => o.eraser_size = ERASER_SIZES[i],
            List::Airbrush => o.airbrush_size = AIRBRUSH_SIZES[i],
            List::Stroke => o.stroke = STROKE_WIDTHS[i],
            List::FillStyle => o.fill_style = [FillStyle::Outline, FillStyle::OutlineFill, FillStyle::Fill][i],
            List::Transparency => o.draw_opaque = i == 0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Step {
    Tool(ToolId),
    Option(List, usize),
    /// A swatch of the colour box; true with Ctrl.
    Swatch(usize, Button, bool),
    SwapColors,
    /// Opacity slider `k` set to step `n` of 0 to 128.
    Alpha(usize, i32),
    Move(Pt),
    Down(Pt, Button),
    Up(Pt, Button),
    /// Two clicks with nothing waited for between them.
    Double(Pt, Button),
    /// A stroke whose moves are sent without waiting for the program.
    Burst(Vec<Pt>, Button),
    Mods(Mods),
    Key(Key),
    Undo,
    Redo,
    /// F4, the other Repeat.
    F4,
    Grid,
    Type(&'static str),
    /// Item `i` of the magnifier's choices, which zooms to `pct`.
    Magnify(usize, u32),
    /// Ctrl+wheel: notches, positive zooming in.
    Zoom(i32),
    /// Wheel notches down, or with Shift right.
    Wheel(i32, bool),
    /// A drag of the view by `(dx, dy)` screen pixels, with the middle button
    /// or with Space and the left one.
    Pan {
        space: bool,
        from: Pt,
        by: (i32, i32),
    },
    /// Both scroll bars' arrows, track and thumb.
    ScrollBars,
    /// The canvas on the screen is what `render_region` draws.
    Screen,
    /// The airbrush held at `from`, then moved to `to`; checked by itself.
    Spray {
        from: Pt,
        to: Pt,
        button: Button,
        size: u32,
        colour: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The two pictures must be equal.
    Compare,
    /// The dots depend on time: the program's picture is checked alone.
    Spray,
    /// The program opens a file the driver wrote and saves it with Ctrl+S.
    OpenSave,
}

pub struct Scenario {
    pub name: &'static str,
    pub kind: Kind,
    pub steps: Vec<Step>,
}

/// Steps under construction.
#[derive(Default)]
struct Script(Vec<Step>);

impl Script {
    fn push(&mut self, s: Step) -> &mut Self {
        self.0.push(s);
        self
    }

    fn tool(&mut self, t: ToolId) -> &mut Self {
        self.push(Step::Tool(t))
    }

    /// Press at the first point, move through the rest, release at the last.
    fn drag_at(&mut self, b: Button, points: &[Pt]) -> &mut Self {
        let (first, last) = (points[0], points[points.len() - 1]);
        self.push(Step::Down(first, b));
        for &p in &points[1..] {
            self.push(Step::Move(p));
        }
        self.push(Step::Up(last, b))
    }

    fn drag(&mut self, b: Button, points: &[(i32, i32)]) -> &mut Self {
        let points: Vec<Pt> = points.iter().map(|&(x, y)| at(x, y)).collect();
        self.drag_at(b, &points)
    }

    fn left(&mut self, points: &[(i32, i32)]) -> &mut Self {
        self.drag(Button::Left, points)
    }

    fn right(&mut self, points: &[(i32, i32)]) -> &mut Self {
        self.drag(Button::Right, points)
    }

    fn click(&mut self, x: i32, y: i32, b: Button) -> &mut Self {
        self.drag(b, &[(x, y)])
    }

    fn key(&mut self, k: Key) -> &mut Self {
        self.push(Step::Key(k))
    }

    fn shift(&mut self, on: bool) -> &mut Self {
        self.push(Step::Mods(Mods { shift: on, ..Mods::default() }))
    }

    fn ctrl(&mut self, on: bool) -> &mut Self {
        self.push(Step::Mods(Mods { ctrl: on, ..Mods::default() }))
    }

    /// Red for the right button, so that what it draws shows on white.
    fn red(&mut self) -> &mut Self {
        self.push(Step::Swatch(RED_AT, Button::Right, false))
    }

    fn colour(&mut self, i: usize) -> &mut Self {
        self.push(Step::Swatch(i, Button::Left, false))
    }

    /// Some lines of three colours to fill, erase and select.
    fn picture(&mut self) -> &mut Self {
        self.tool(ToolId::Brush);
        self.colour(BLUE_AT).left(&[(20, 30), (140, 60), (60, 120)]);
        self.colour(GREEN_AT).left(&[(30, 100), (150, 40)]);
        self.colour(BLACK_AT).left(&[(10, 50), (160, 110)])
    }
}

fn scenario(name: &'static str, build: impl FnOnce(&mut Script)) -> Scenario {
    let mut s = Script::default();
    build(&mut s);
    Scenario { name, kind: Kind::Compare, steps: s.0 }
}

fn pencil() -> Scenario {
    scenario("pencil", |s| {
        s.red().tool(ToolId::Pencil);
        s.left(&[(10, 10), (57, 31), (62, 90), (20, 77), (19, 76)]);
        s.right(&[(80, 10), (130, 23), (81, 95)]);
        s.push(Step::Swatch(BLUE_AT, Button::Left, true));
        s.ctrl(true).left(&[(150, 10), (200, 90)]).ctrl(false);
        s.key(Key::Plus).key(Key::Plus).left(&[(210, 20), (300, 40), (230, 100)]);
        s.right(&[(20, 150), (300, 200)]);
    })
}

fn brush() -> Scenario {
    scenario("brush", |s| {
        s.red().tool(ToolId::Brush);
        for i in 0..BRUSH_OPTIONS.len() {
            let (x, y) = (15 + 75 * (i as i32 % 4), 20 + 75 * (i as i32 / 4));
            s.push(Step::Option(List::Brush, i));
            s.left(&[(x, y), (x + 31, y + 13), (x + 7, y + 27)]);
            s.right(&[(x + 40, y + 5), (x + 57, y + 49)]);
        }
    })
}

fn eraser() -> Scenario {
    scenario("eraser", |s| {
        s.picture().red().tool(ToolId::Eraser);
        for i in 0..ERASER_SIZES.len() {
            let x = 25 + 35 * i as i32;
            s.push(Step::Option(List::Eraser, i));
            s.left(&[(x, 20), (x + 9, 125)]);
        }
        // The colour eraser turns only black into red.
        s.colour(BLACK_AT).right(&[(10, 55), (90, 80), (165, 112)]);
        s.key(Key::Minus).key(Key::Minus).left(&[(20, 80), (170, 85)]);
    })
}

fn fill_pick() -> Scenario {
    scenario("fill-pick", |s| {
        s.red().tool(ToolId::Rectangle).left(&[(20, 20), (140, 120)]);
        s.tool(ToolId::Ellipse).left(&[(80, 60), (220, 180)]);
        s.tool(ToolId::Fill).colour(BLUE_AT).click(40, 40, Button::Left).click(5, 5, Button::Right);
        s.colour(GREEN_AT).click(100, 90, Button::Left);
        s.tool(ToolId::Pencil).colour(BLACK_AT);
        // Picked, the colour draws with the tool Pick Color came from.
        s.tool(ToolId::PickColor).click(40, 40, Button::Left);
        s.left(&[(230, 20), (300, 60)]);
        s.tool(ToolId::PickColor).click(100, 90, Button::Right);
        s.right(&[(230, 80), (300, 120)]);
    })
}

fn colours() -> Scenario {
    scenario("colours", |s| {
        s.tool(ToolId::Brush);
        s.colour(BLUE_AT).push(Step::Swatch(RED_AT, Button::Right, false));
        s.push(Step::Swatch(GREEN_AT, Button::Left, true));
        s.left(&[(10, 20), (100, 20)]).right(&[(10, 40), (100, 40)]);
        s.ctrl(true).left(&[(10, 60), (100, 60)]).ctrl(false);
        s.push(Step::SwapColors);
        s.left(&[(10, 80), (100, 80)]).right(&[(10, 100), (100, 100)]);
        s.push(Step::Alpha(0, 70)).push(Step::Alpha(1, 25));
        s.left(&[(20, 10), (20, 110)]).right(&[(60, 10), (60, 110)]);
        s.push(Step::Alpha(0, 128)).push(Step::Alpha(1, 0));
        s.left(&[(30, 10), (30, 110)]).right(&[(70, 10), (70, 110)]);
    })
}

fn line_curve() -> Scenario {
    scenario("line-curve", |s| {
        s.red().tool(ToolId::Line);
        for i in 0..STROKE_WIDTHS.len() {
            let y = 10 + 14 * i as i32;
            s.push(Step::Option(List::Stroke, i));
            s.left(&[(10, y), (90, y + 9)]).right(&[(100, y + 9), (180, y)]);
        }
        s.shift(true).left(&[(10, 90), (60, 133)]).right(&[(70, 90), (150, 99)]).shift(false);
        s.tool(ToolId::Curve);
        s.left(&[(20, 160), (150, 160)]).click(60, 110, Button::Left).click(110, 220, Button::Left);
        s.right(&[(170, 160), (300, 160)]).drag(Button::Right, &[(200, 100), (210, 120)]).click(
            270,
            230,
            Button::Right,
        );
        // Escape drops a curve half made.
        s.left(&[(200, 20), (300, 30)]).key(Key::Escape);
        s.left(&[(200, 50), (300, 60)]).click(250, 90, Button::Left).click(250, 90, Button::Left);
    })
}

fn shapes() -> Scenario {
    scenario("rect-ellipse-rounded", |s| {
        s.red().tool(ToolId::Line).push(Step::Option(List::Stroke, 2));
        for (row, tool) in [ToolId::Rectangle, ToolId::Ellipse, ToolId::RoundedRectangle].into_iter().enumerate() {
            let y = 5 + 78 * row as i32;
            s.tool(tool);
            for style in 0..3 {
                let x = 5 + 90 * style as i32;
                s.push(Step::Option(List::FillStyle, style));
                s.left(&[(x, y), (x + 51, y + 33)]).right(&[(x + 30, y + 20), (x + 83, y + 71)]);
            }
            s.shift(true).left(&[(280, y), (315, y + 60)]).shift(false);
        }
    })
}

fn polygon() -> Scenario {
    scenario("polygon", |s| {
        s.red().tool(ToolId::Polygon);
        // Closed by a click on its start.
        s.left(&[(20, 20), (120, 30)]).click(140, 110, Button::Left).click(70, 70, Button::Left);
        s.click(20, 100, Button::Left).click(20, 20, Button::Left);
        // Closed by a double click.
        s.right(&[(180, 20), (300, 40)]).click(220, 90, Button::Right).click(290, 130, Button::Right);
        s.push(Step::Double(at(180, 140), Button::Right));
        s.left(&[(30, 150), (150, 160)]).push(Step::Double(at(60, 220), Button::Left));
    })
}

fn select() -> Scenario {
    scenario("select", |s| {
        s.picture().red().tool(ToolId::Select);
        s.left(&[(30, 30), (90, 90)]);
        s.left(&[(60, 60), (190, 70)]);
        s.ctrl(true).left(&[(190, 70), (230, 90)]).ctrl(false);
        s.shift(true).left(&[(230, 90), (240, 120), (260, 150)]).shift(false);
        // The bottom right handle, then the arrow keys and Delete.
        s.drag_at(Button::Left, &[off(291, 181, 1, 1), off(311, 201, 1, 1)]);
        s.key(Key::Right).key(Key::Right).key(Key::Down).key(Key::Left).key(Key::Up).key(Key::Up);
        s.push(Step::Screen);
        s.key(Key::Delete);
        s.left(&[(40, 40), (100, 100)]).left(&[(70, 70), (80, 130)]).key(Key::Enter);
        s.right(&[(120, 30), (170, 80)]).right(&[(145, 55), (200, 30)]);
        s.push(Step::Option(List::Transparency, 1));
        s.colour(14).left(&[(20, 20), (100, 80)]).left(&[(60, 50), (120, 100)]);
        s.push(Step::Option(List::Transparency, 0));
        s.left(&[(120, 100), (150, 130)]).click(300, 10, Button::Left);
    })
}

fn free_form() -> Scenario {
    scenario("free-form", |s| {
        s.picture().red().tool(ToolId::FreeFormSelect);
        s.left(&[(30, 30), (80, 20), (110, 60), (90, 110), (40, 100), (50, 60), (31, 31)]);
        s.left(&[(70, 60), (200, 80)]);
        s.click(300, 10, Button::Left);
        s.right(&[(40, 40), (140, 45), (100, 125), (41, 41)]).right(&[(90, 65), (180, 170)]);
        s.push(Step::Option(List::Transparency, 1));
        s.colour(14).left(&[(20, 40), (100, 30), (120, 100), (21, 41)]).left(&[(80, 60), (230, 130)]);
        s.click(300, 10, Button::Left);
    })
}

fn text() -> Scenario {
    scenario("text", |s| {
        s.red().tool(ToolId::Text).colour(BLUE_AT);
        s.left(&[(20, 20), (160, 110)]);
        s.push(Step::Type("Hello, world")).key(Key::Enter);
        s.push(Step::Type("a second line that is long enough to wrap twice"));
        s.key(Key::Backspace).key(Key::Backspace).key(Key::Up).key(Key::Home).push(Step::Type("X"));
        s.key(Key::Right).key(Key::Right).key(Key::Delete).key(Key::Down).key(Key::End).push(Step::Type("Y"));
        s.key(Key::Left).push(Step::Type("Z"));
        s.click(300, 220, Button::Left);
        // A second box, dragged by its frame, resized by its corner, with
        // the picture showing behind it.
        s.picture().tool(ToolId::Text);
        s.right(&[(20, 130), (180, 200)]);
        s.push(Step::Type("Over the lines 0123456789"));
        s.drag_at(Button::Left, &[off(60, 130, 0, -2), off(90, 60, 0, -2)]);
        s.drag_at(Button::Left, &[off(211, 131, 1, 1), off(250, 170, 1, 1)]);
        s.push(Step::Option(List::Transparency, 1));
        s.push(Step::Screen);
        s.click(300, 220, Button::Left);
    })
}

fn magnifier() -> Scenario {
    scenario("magnifier", |s| {
        s.red().tool(ToolId::Magnifier);
        for (i, pct) in [(1, 200), (2, 600), (3, 800), (4, 1000), (0, 100)] {
            s.push(Step::Magnify(i, pct));
        }
        // A click zooms in and goes back to the pencil.
        s.click(160, 120, Button::Left);
        s.left(&[(150, 110), (170, 125), (158, 131)]);
        s.tool(ToolId::Magnifier).click(160, 120, Button::Left);
        s.left(&[(10, 10), (40, 30)]);
        s.tool(ToolId::Magnifier).click(40, 40, Button::Right);
        s.right(&[(30, 45), (60, 50)]);
        s.tool(ToolId::Magnifier).click(40, 40, Button::Right);
        s.right(&[(200, 200), (260, 210)]);
    })
}

fn airbrush() -> Scenario {
    let mut s = Script::default();
    s.red().tool(ToolId::Airbrush);
    for (i, &size) in AIRBRUSH_SIZES.iter().enumerate() {
        let x = 40 + 100 * i as i32;
        s.push(Step::Option(List::Airbrush, i));
        for (button, y, colour) in [(Button::Left, 40, 0xFF00_0000), (Button::Right, 140, 0xFFFF_0000)] {
            s.push(Step::Spray { from: at(x, y), to: at(x + 10, y + 40), button, size, colour });
        }
    }
    Scenario { name: "airbrush", kind: Kind::Spray, steps: s.0 }
}

fn undo_redo() -> Scenario {
    scenario("undo-redo", |s| {
        s.red().tool(ToolId::Pencil).left(&[(10, 10), (100, 40)]);
        s.tool(ToolId::Rectangle).left(&[(30, 30), (130, 100)]);
        s.tool(ToolId::Fill).colour(BLUE_AT).click(60, 60, Button::Left);
        s.tool(ToolId::Brush).right(&[(10, 120), (200, 130)]);
        s.push(Step::Undo).push(Step::Undo).push(Step::Undo).push(Step::Redo).push(Step::F4);
        s.tool(ToolId::Pencil).left(&[(200, 20), (210, 90)]);
        s.tool(ToolId::Select).left(&[(20, 20), (80, 80)]).left(&[(50, 50), (220, 150)]);
        s.push(Step::Undo);
    })
}

fn canvas() -> Scenario {
    scenario("canvas", |s| {
        s.picture().red();
        // The right, bottom and corner handles: grown, then shrunk.
        s.drag_at(Button::Left, &[off(320, 120, 1, 0), off(350, 120, 1, 0), off(370, 118, 1, 0)]);
        s.drag_at(Button::Left, &[off(185, 240, 0, 1), off(185, 275, 0, 1)]);
        s.drag_at(Button::Left, &[off(370, 275, 1, 1), off(260, 180, 1, 1)]);
        s.drag_at(Button::Left, &[off(260, 180, 1, 1), off(300, 210, 1, 1)]);
        s.tool(ToolId::Pencil).left(&[(250, 170), (290, 200)]);
    })
}

fn zoom_in() -> Scenario {
    scenario("zoom-200", |s| {
        s.red().push(Step::Zoom(4));
        s.left(&[(120, 90), (170, 110), (131, 140)]);
        s.tool(ToolId::Line).right(&[(100, 100), (200, 133)]);
        s.push(Step::Screen);
        s.push(Step::Zoom(6));
        s.push(Step::Wheel(1, false)).push(Step::Wheel(-2, false)).push(Step::Wheel(1, true));
        s.push(Step::ScrollBars);
        s.tool(ToolId::Pencil).left(&[(5, 5), (40, 30), (22, 41)]);
        s.push(Step::Screen);
    })
}

fn zoom_out() -> Scenario {
    scenario("zoom-50", |s| {
        s.red().push(Step::Zoom(-4));
        s.tool(ToolId::Pencil).left(&[(11, 11), (101, 41), (60, 200)]);
        s.tool(ToolId::Brush).right(&[(150, 30), (301, 211)]);
        s.tool(ToolId::Rectangle).left(&[(21, 121), (141, 191)]);
        s.push(Step::Screen);
    })
}

fn pan() -> Scenario {
    scenario("pan", |s| {
        s.red().push(Step::Zoom(10));
        s.push(Step::Pan { space: false, from: at(160, 120), by: (-100, -60) });
        s.push(Step::Pan { space: true, from: at(160, 120), by: (40, 30) });
        s.tool(ToolId::Pencil).left(&[(150, 112), (170, 128)]);
        s.push(Step::Pan { space: false, from: at(165, 122), by: (35, -20) });
        s.right(&[(152, 130), (172, 115)]);
    })
}

fn view() -> Scenario {
    scenario("view", |s| {
        s.red().push(Step::Zoom(8)).push(Step::Grid);
        s.tool(ToolId::Ellipse).left(&[(140, 100), (180, 135)]);
        s.tool(ToolId::Select).left(&[(145, 105), (165, 125)]).left(&[(155, 115), (162, 119)]);
        s.push(Step::Screen);
    })
}

fn burst() -> Scenario {
    // Back and forth over the picture, no two points in a row the same.
    let path = |top: i32| -> Vec<Pt> {
        (0..500)
            .map(|i| {
                let across = (i * 7) % 590;
                at(10 + across.min(590 - across), top + (i / 8) + (i % 3) * 4)
            })
            .collect()
    };
    scenario("burst", |s| {
        s.red().tool(ToolId::Pencil).push(Step::Burst(path(10), Button::Left));
        s.tool(ToolId::Brush).push(Step::Burst(path(110), Button::Right));
    })
}

fn open_save() -> Scenario {
    let mut s = Script::default();
    s.red().tool(ToolId::Pencil).left(&[(10, 10), (300, 200)]).right(&[(300, 10), (10, 200)]);
    s.tool(ToolId::Fill).colour(BLUE_AT).click(150, 20, Button::Left);
    Scenario { name: "open-save", kind: Kind::OpenSave, steps: s.0 }
}

pub fn all() -> Vec<Scenario> {
    vec![
        pencil(),
        brush(),
        eraser(),
        fill_pick(),
        colours(),
        line_curve(),
        shapes(),
        polygon(),
        select(),
        free_form(),
        text(),
        magnifier(),
        airbrush(),
        undo_redo(),
        canvas(),
        zoom_in(),
        zoom_out(),
        pan(),
        view(),
        burst(),
        open_save(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_used_with_both_buttons() {
        let mut used = std::collections::HashSet::new();
        for scenario in all() {
            let (mut tool, mut before) = (ToolId::Pencil, ToolId::Pencil);
            for step in scenario.steps {
                match step {
                    Step::Tool(t) => {
                        before = tool;
                        tool = t;
                    }
                    Step::Down(_, b) | Step::Double(_, b) | Step::Burst(_, b) | Step::Spray { button: b, .. } => {
                        used.insert((tool, b == Button::Right));
                    }
                    Step::Up(..) if tool.returns_after_use() => tool = before,
                    _ => {}
                }
            }
        }
        for tool in ToolId::ALL {
            for right in [false, true] {
                assert!(used.contains(&(tool, right)), "{tool:?}, right button: {right}");
            }
        }
    }
}
