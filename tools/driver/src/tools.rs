//! `tools`: each scenario through the program's window and through
//! `paint_core::Editor`, step by step, then the two pictures compared.
//!
//! The editor gets what `ui.rs` would give its own: the same pointer events
//! at the same view pixels, with a view built from what the program reports
//! (`layout`, `state`) and checked against the place it says the picture is.
//! After every step the driver waits for `state` to count all it sent.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use paint_core::editor::{Colors, Font, Key, Response, ToolId};
use paint_core::render::{ViewColors, render_region};
use paint_core::{Button, Document, Editor, Mods, Pointer, Rect, View};
use serde_json::Value;

use crate::input::{self, Button as Press};
use crate::scenarios::{self, Kind, Pt, SIZE, Scenario, Step};
use crate::session::{self, Backend, Program, Session};

/// Classic light, the bundled font (the program's HOME is empty, so no other
/// could be the same in both) and the colour box across the foot.
const SETTINGS: &str = "theme=classic-light\nfont=Liberation Sans\ncolor-box-in-tool-box=0\ntext-toolbar=0\n";
/// `shared.rs`'s classic light.
const COLORS: ViewColors = ViewColors { workspace: 0xFF80_8080, canvas_handles: 0xFF00_0080 };
const WHITE: u32 = 0xFFFF_FFFF;
/// How long the airbrush is held still.
const HOLD: Duration = Duration::from_millis(250);

/// Evdev's codes.
const KEY_G: u32 = 34;
const KEY_Y: u32 = 21;
const KEY_Z: u32 = 44;
const KEY_S: u32 = 31;
const KEY_SPACE: u32 = 57;
const KEY_F4: u32 = 62;

fn code(k: Key) -> u32 {
    match k {
        Key::Escape => 1,
        Key::Enter => 28,
        Key::Delete => 111,
        Key::Backspace => 14,
        Key::Left => 105,
        Key::Right => 106,
        Key::Up => 103,
        Key::Down => 108,
        Key::Home => 102,
        Key::End => 107,
        Key::Plus => 13,
        Key::Minus => 12,
    }
}

// ---- Pictures.

/// Pixels as the editor has them, `0xAARRGGBB`.
#[derive(Debug, PartialEq, Eq)]
pub struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u32>,
}

impl Picture {
    /// A picture of the output, or a part of one, as a picture of pixels.
    pub(crate) fn from_rgb(width: u32, height: u32, rgb: &[u8]) -> Self {
        let pixels = rgb.as_chunks::<3>().0.iter().map(|p| u32::from_be_bytes([255, p[0], p[1], p[2]])).collect();
        Self { width, height, pixels }
    }

    pub(crate) fn of(doc: &Document) -> Self {
        Self { width: doc.width(), height: doc.height(), pixels: doc.pixels().to_vec() }
    }
}

/// Reads a PNG with the `png` crate, not with the program's own codec.
pub(crate) fn read_png(data: &[u8]) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut bytes = vec![0; reader.output_buffer_size().ok_or("a PNG too large")?];
    let info = reader.next_frame(&mut bytes).map_err(|e| e.to_string())?;
    let samples = info.color_type.samples();
    let pixels = bytes[..info.buffer_size()]
        .chunks_exact(samples)
        .map(|p| {
            let (r, g, b, a) = match *p {
                [v] => (v, v, v, 255),
                [v, a] => (v, v, v, a),
                [r, g, b] => (r, g, b, 255),
                [r, g, b, a, ..] => (r, g, b, a),
                [] => (0, 0, 0, 0),
            };
            u32::from_be_bytes([a, r, g, b])
        })
        .collect();
    Ok(Picture { width: info.width, height: info.height, pixels })
}

pub(crate) fn write_png(path: &Path, p: &Picture) -> Result<(), String> {
    let text = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| text(&e))?;
    let mut encoder = png::Encoder::new(file, p.width, p.height);
    encoder.set_color(png::ColorType::Rgba);
    let bytes: Vec<u8> =
        p.pixels.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8, (c >> 24) as u8]).collect();
    encoder.write_header().and_then(|mut w| w.write_image_data(&bytes)).map_err(|e| text(&e))
}

/// How two pictures differ, if they do.
pub(crate) fn difference(program: &Picture, direct: &Picture) -> Option<String> {
    if (program.width, program.height) != (direct.width, direct.height) {
        return Some(format!(
            "the program's picture is {}x{}, the direct one {}x{}",
            program.width, program.height, direct.width, direct.height
        ));
    }
    let mut differing = program.pixels.iter().zip(&direct.pixels).enumerate().filter(|(_, (a, b))| a != b);
    let (first, (a, b)) = differing.next()?;
    let (x, y) = (first as u32 % program.width, first as u32 / program.width);
    Some(format!(
        "{} pixels differ, the first at ({x}, {y}): the program's {a:08X}, the direct one {b:08X}",
        1 + differing.count()
    ))
}

/// Keeps both pictures outside the session's folder, which goes away.
pub(crate) fn keep(label: &str, program: &Picture, direct: &Picture) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("paintsimple-driver-failures-{}", std::process::id())).join(label);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write_png(&dir.join("program.png"), program)?;
    write_png(&dir.join("direct.png"), direct)?;
    Ok(dir)
}

// ---- What the program says.

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Counts {
    pub(crate) moves: u64,
    pub(crate) buttons: u64,
    pub(crate) wheels: u64,
    pub(crate) keys: u64,
    pub(crate) chars: u64,
}

impl Counts {
    pub(crate) fn reached(self, sent: Self) -> bool {
        self.moves >= sent.moves
            && self.buttons >= sent.buttons
            && self.wheels >= sent.wheels
            && self.keys >= sent.keys
            && self.chars >= sent.chars
    }
}

pub(crate) struct State {
    pub(crate) counts: Counts,
    pub(crate) idle: bool,
    pub(crate) zoom: u32,
    pub(crate) scroll: (i32, i32),
    pub(crate) image: (i32, i32),
    tool: usize,
    textbox: bool,
    pub(crate) menus: bool,
    /// The window pixel of the last pointer event the program handled.
    pub(crate) pointer: Option<(i32, i32)>,
    pub(crate) title: String,
    pub(crate) fullscreen: bool,
    /// Fullscreen Image shows.
    pub(crate) bitmap: bool,
}

pub(crate) fn parse_state(line: &str) -> Result<State, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("state: {e}: {line}"))?;
    let n = |k: &str| v[k].as_u64().ok_or_else(|| format!("state has no {k}: {line}"));
    let pair = |k: &str| -> Result<(i32, i32), String> {
        let at = |i: usize| v[k][i].as_i64().ok_or_else(|| format!("state has no {k}: {line}"));
        Ok((at(0)? as i32, at(1)? as i32))
    };
    Ok(State {
        counts: Counts {
            moves: n("moves")?,
            buttons: n("buttons")?,
            wheels: n("wheels")?,
            keys: n("keys")?,
            chars: n("chars")?,
        },
        idle: n("busy")? == 0 && n("jobs")? == 0,
        zoom: n("zoom")? as u32,
        scroll: pair("scroll")?,
        image: pair("image")?,
        tool: n("tool")? as usize,
        textbox: n("textbox")? == 1,
        menus: n("menus")? == 1,
        pointer: v["pointer"][0].as_i64().zip(v["pointer"][1].as_i64()).map(|(x, y)| (x as i32, y as i32)),
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        fullscreen: n("fullscreen")? == 1,
        bitmap: !v["bitmap"].is_null(),
    })
}

// ---- The pointer: `tools` and `menus` move it and press through these.

/// Whether a press can land somewhere else than where the pointer was sent:
/// Xwayland does that to the first press after the pointer jumps into a window.
fn jumps(s: &Session) -> bool {
    s.backend == Backend::X11 && !s.wine
}

/// Moves the pointer from `from` (`None`: not yet in this window) to `to`, and
/// says how many moves were sent.
pub(crate) fn go(s: &mut Session, from: Option<(u32, u32)>, to: (u32, u32)) -> Result<u64, String> {
    // A move to where the pointer is may send nothing.
    if from == Some(to) {
        return Ok(0);
    }
    // Into a window in two moves, the last by one pixel.
    let enter = from.is_none() && jumps(s);
    if enter {
        s.move_to((to.0 + 1, to.1))?;
    }
    s.move_to(to)?;
    Ok(1 + u64::from(enter))
}

/// Before a press: the program must have the pointer on `to`, where it was
/// sent, or the press is not made.
pub(crate) fn on_target(s: &Session, app: &mut Program, to: Option<(u32, u32)>) -> Result<(), String> {
    if !jumps(s) {
        return Ok(());
    }
    let want = to.map(|(x, y)| (x as i32, y as i32));
    let start = Instant::now();
    loop {
        let at = parse_state(&app.verb("state")?)?.pointer;
        if at == want {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err(format!("not pressing: the pointer was sent to {want:?}, the program has it at {at:?}"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits until the program is idle and has heard the size sway gave its window.
/// It can be up before that, at the size it asked for: a `layout` read then has
/// its parts where they will not stay, and a press on one misses.
pub(crate) fn ready(s: &Session, app: &mut Program) -> Result<(), String> {
    let (w, h) = s.window_pixels();
    session::poll("the program to be ready at its window's size", || {
        let idle = parse_state(&app.verb("state")?)?.idle;
        let line = app.verb("layout")?;
        let layout: Value = serde_json::from_str(&line).map_err(|e| format!("layout: {e}: {line}"))?;
        Ok((idle && layout["window"] == serde_json::json!([w, h])).then_some(()))
    })
}

/// `[x,y,width,height]` of `layout`.
pub(crate) fn rect(v: &Value) -> Result<Rect, String> {
    let n = |i: usize| v[i].as_i64().map(|n| n as i32).ok_or_else(|| format!("layout: not a rectangle: {v}"));
    Ok(Rect::new(n(0)?, n(1)?, n(2)?, n(3)?))
}

pub(crate) fn centre(r: Rect) -> Result<(u32, u32), String> {
    if r.w <= 0 || r.h <= 0 {
        return Err("layout: the part to click is hidden".into());
    }
    Ok(((r.x + r.w / 2) as u32, (r.y + r.h / 2) as u32))
}

/// The view's part of the window, the view on it and the window's layout.
struct Seen {
    layout: Value,
    state: State,
    origin: (i32, i32),
    view: View,
}

// ---- One scenario's two runs.

/// A pixel of the window, and the same as the view has it.
type Place = ((u32, u32), (i32, i32));

/// An airbrush stroke: its two points, its size and its colour.
type Spray = ([(i32, i32); 2], u32, u32);

struct Run<'a> {
    s: &'a mut Session,
    app: Program,
    editor: Editor,
    ui: i32,
    grid: bool,
    /// What the program must have counted.
    sent: Counts,
    /// Moves the program counted beyond those sent.
    extra: u64,
    /// The wheel has turned once.
    wheeled: bool,
    /// The window pixel the pointer is on.
    pointer: Option<(u32, u32)>,
    mods: Mods,
    clock: Duration,
    /// As `ui.rs` has them: the pointer is over the view; the canvas holds it.
    over_view: bool,
    held: bool,
    /// The airbrush's strokes: the points, the size and the colour.
    sprays: Vec<Spray>,
}

impl Run<'_> {
    // ---- Talking.

    fn state(&mut self) -> Result<State, String> {
        parse_state(&self.app.verb("state")?)
    }

    /// Waits until the program has handled all that was sent and is idle.
    fn wait(&mut self) -> Result<State, String> {
        let start = Instant::now();
        loop {
            let state = self.state()?;
            if state.idle && state.counts.reached(self.sent) {
                self.extra += state.counts.moves - self.sent.moves;
                self.sent = state.counts;
                return Ok(state);
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err(format!("sent {:?}, the program counted {:?}", self.sent, state.counts));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The view as the program has it now, built here from its parts, and
    /// checked against where the program says the picture is.
    fn see(&mut self) -> Result<Seen, String> {
        let state = self.wait()?;
        let line = self.app.verb("layout")?;
        let layout: Value = serde_json::from_str(&line).map_err(|e| format!("layout: {e}: {line}"))?;
        let doc = (self.editor.doc().width() as i32, self.editor.doc().height() as i32);
        if state.image != doc {
            return Err(format!("the program's picture is {:?}, the direct one {doc:?}", state.image));
        }
        let port = rect(&layout["view"])?;
        let mut view = View::new(doc.0, doc.1, 4 * self.ui);
        view.ui_scale = self.ui;
        view.zoom_pct = state.zoom;
        view.viewport_w = port.w;
        view.viewport_h = port.h;
        (view.scroll_x, view.scroll_y) = state.scroll;
        view.grid = self.grid;
        let here = view.image_rect_on_screen(Rect::new(0, 0, doc.0, doc.1));
        let here = Rect::new(here.x + port.x, here.y + port.y, here.w, here.h);
        let there = rect(&layout["canvas"])?;
        if here != there {
            return Err(format!("the program has the picture at {there:?}, the view's rules at {here:?}"));
        }
        Ok(Seen { layout, state, origin: (port.x, port.y), view })
    }

    fn move_window(&mut self, to: (u32, u32)) -> Result<(), String> {
        let moves = go(self.s, self.pointer, to)?;
        if moves > 0 {
            self.sent.moves += moves;
            self.pointer = Some(to);
            // Windows merges the moves a program has not fetched yet, and a
            // busy machine leaves them waiting longer than any pause would
            // cover: the next is sent once this one has arrived.
            if self.s.wine {
                self.wait()?;
            }
        }
        Ok(())
    }

    fn button(&mut self, b: Press, down: bool) -> Result<(), String> {
        if down {
            on_target(self.s, &mut self.app, self.pointer)?;
        }
        self.sent.buttons += 1;
        self.s.button(b, down)
    }

    /// Presses and releases a key that the program counts.
    fn tap(&mut self, mods: u32, key: u32) -> Result<(), String> {
        let held = self.held_mods();
        self.s.set_mods(mods)?;
        self.s.tap(key)?;
        self.sent.keys += 2;
        self.s.set_mods(held)
    }

    fn held_mods(&self) -> u32 {
        u32::from(self.mods.shift) * input::SHIFT + u32::from(self.mods.ctrl) * input::CTRL
    }

    // ---- The direct editor, as `ui.rs` drives its own.

    fn took(&mut self, r: &Response) {
        if let Some(capture) = r.capture {
            self.held = capture;
        }
    }

    fn leave(&mut self) {
        if std::mem::take(&mut self.over_view) {
            let r = self.editor.pointer_leave();
            self.took(&r);
        }
    }

    fn event(&mut self, view: &View, (sx, sy): (i32, i32)) -> Pointer {
        Pointer::at(view, sx, sy, self.mods, self.clock)
    }

    fn direct_move(&mut self, view: &View, at: (i32, i32)) {
        let inside = at.0 >= 0 && at.1 >= 0 && at.0 < view.viewport_w && at.1 < view.viewport_h;
        if !(self.held || inside) {
            return self.leave();
        }
        self.over_view = true;
        let (mut view, p) = (*view, self.event(view, at));
        let r = self.editor.pointer_move(&mut view, p);
        self.took(&r);
    }

    fn direct_button(&mut self, view: &View, at: (i32, i32), b: Button, down: bool) {
        let (mut view, p) = (*view, self.event(view, at));
        let r = if down { self.editor.pointer_down(&mut view, p, b) } else { self.editor.pointer_up(&mut view, p, b) };
        self.took(&r);
    }

    // ---- Pointer steps.

    /// The window pixel and view pixel of `p`.
    fn place(&self, seen: &Seen, p: Pt) -> Result<Place, String> {
        let (x, y) = seen.view.image_to_screen(p.x, p.y);
        let (x, y) = (x + p.dx * self.ui, y + p.dy * self.ui);
        if x < 0 || y < 0 || x >= seen.view.viewport_w || y >= seen.view.viewport_h {
            return Err(format!("{p:?} is out of sight, at view pixel ({x}, {y})"));
        }
        Ok((((x + seen.origin.0) as u32, (y + seen.origin.1) as u32), (x, y)))
    }

    fn pointer_step(&mut self, p: Pt, button: Option<(Button, bool)>) -> Result<(), String> {
        let seen = self.see()?;
        let (window, view) = self.place(&seen, p)?;
        if self.pointer != Some(window) {
            self.move_window(window)?;
            self.direct_move(&seen.view, view);
        }
        if let Some((b, down)) = button {
            if down {
                self.clock += Duration::from_secs(1);
            }
            self.button(press(b), down)?;
            self.direct_button(&seen.view, view, b, down);
            if !down {
                self.after_release()?;
            }
        }
        Ok(())
    }

    /// The program and the direct editor agree on what a release changed.
    fn after_release(&mut self) -> Result<(), String> {
        let state = self.wait()?;
        let tool = ToolId::ALL.iter().position(|&t| t == self.editor.tool()).unwrap_or(0);
        if (state.tool, state.textbox) != (tool, self.editor.has_text_box()) {
            return Err(format!(
                "tool {} and text box {}, the direct run's {tool} and {}",
                state.tool,
                state.textbox,
                self.editor.has_text_box()
            ));
        }
        Ok(())
    }

    /// A click on a part of the chrome.
    fn chrome(&mut self, part: (u32, u32), b: Press) -> Result<(), String> {
        self.move_window(part)?;
        self.leave();
        self.button(b, true)?;
        self.button(b, false)
    }

    fn burst(&mut self, path: &[Pt], b: Button) -> Result<(), String> {
        self.pointer_step(path[0], Some((b, true)))?;
        let seen = self.see()?;
        let before = seen.state.counts.moves;
        let mut sent = 0;
        for &p in &path[1..] {
            let (window, view) = self.place(&seen, p)?;
            if self.pointer != Some(window) {
                self.move_window(window)?;
                self.direct_move(&seen.view, view);
                sent += 1;
            }
        }
        let got = self.wait().map_err(|e| format!("a burst of {sent} moves: {e}"))?.counts.moves - before;
        if got != sent {
            return Err(format!("a burst of {sent} moves arrived as {got}"));
        }
        self.pointer_step(path[path.len() - 1], Some((b, false)))
    }

    fn pan(&mut self, space: bool, from: Pt, by: (i32, i32)) -> Result<(), String> {
        self.pointer_step(from, None)?;
        let seen = self.see()?;
        let (start, view) = self.place(&seen, from)?;
        let button = if space { Press::Left } else { Press::Middle };
        if space {
            self.s.key(KEY_SPACE, true)?;
            self.sent.keys += 1;
        }
        self.button(button, true)?;
        for i in 1..=4 {
            self.move_window(((start.0 as i32 + by.0 * i / 4) as u32, (start.1 as i32 + by.1 * i / 4) as u32))?;
        }
        self.button(button, false)?;
        if space {
            self.s.key(KEY_SPACE, false)?;
            self.sent.keys += 1;
        }
        let after = self.wait()?;
        let mut expected = seen.view;
        expected.scroll_by(-by.0, -by.1);
        if after.scroll != (expected.scroll_x, expected.scroll_y) || expected == seen.view {
            return Err(format!("a drag of {by:?} scrolled from {:?} to {:?}", seen.state.scroll, after.scroll));
        }
        let now = self.see()?;
        self.direct_move(&now.view, (view.0 + by.0, view.1 + by.1));
        Ok(())
    }

    fn scroll_bars(&mut self) -> Result<(), String> {
        for (name, axis) in [("hscroll", 0), ("vscroll", 1)] {
            let scroll = |s: &State| if axis == 0 { s.scroll.0 } else { s.scroll.1 };
            // Each part in turn, from the start: what it must do to the
            // position.
            for (part, end, want) in [
                ("thumb", Some(false), "0"),
                ("more", None, "more"),
                ("less", None, "less"),
                ("track", None, "more"),
                ("thumb", Some(true), "max"),
                ("thumb", Some(false), "0"),
            ] {
                let seen = self.see()?;
                let bar = &seen.layout[name];
                if bar.is_null() {
                    return Err(format!("no {name}"));
                }
                let r = rect(&bar[part])?;
                // The track is clicked past the thumb.
                let from = if part == "track" {
                    let t = rect(&bar["thumb"])?;
                    let after = if axis == 0 {
                        Rect::new(t.right(), r.y, r.right() - t.right(), r.h)
                    } else {
                        Rect::new(r.x, t.bottom(), r.w, r.bottom() - t.bottom())
                    };
                    centre(after)?
                } else {
                    centre(r)?
                };
                self.move_window(from)?;
                self.leave();
                self.button(Press::Left, true)?;
                if let Some(to_end) = end {
                    // Past the track's end, within the window.
                    let track = rect(&bar["track"])?;
                    let far = if axis == 0 {
                        (if to_end { track.right() + 40 } else { track.x - 40 }, from.1 as i32)
                    } else {
                        (from.0 as i32, if to_end { track.bottom() + 40 } else { track.y - 40 })
                    };
                    let (w, h) = self.s.window_pixels();
                    self.move_window((far.0.clamp(0, w as i32 - 1) as u32, far.1.clamp(0, h as i32 - 1) as u32))?;
                }
                self.button(Press::Left, false)?;
                let after = self.wait()?;
                let (old, new) = (scroll(&seen.state), scroll(&after));
                let max = if axis == 0 { seen.view.max_scroll_x() } else { seen.view.max_scroll_y() };
                let good = match want {
                    "more" => new > old,
                    "less" => new < old,
                    "max" => new == max,
                    _ => new == 0,
                };
                if !good {
                    return Err(format!("{name} {part}: {old} became {new}, of {max}; wanted {want}"));
                }
            }
        }
        Ok(())
    }

    /// The view's part of the screen against `render_region`'s picture of the
    /// direct editor.
    fn screen(&mut self) -> Result<(), String> {
        // sway enlarges an X11 program's picture, so no pixel is exact.
        if self.s.backend == Backend::X11 && self.s.scale() != 1.0 {
            return Ok(());
        }
        let seen = self.see()?;
        // Off the view, so that no preview follows the pointer and the pointer
        // itself, which grim's picture has, covers nothing compared.
        self.move_window(centre(rect(&seen.layout["status"])?)?)?;
        self.leave();
        let seen = self.see()?;
        let (w, h) = (seen.view.viewport_w, seen.view.viewport_h);
        let mut want = vec![0u32; (w * h) as usize];
        render_region(&self.editor, &seen.view, Rect::new(0, 0, w, h), COLORS, &mut want, w as usize);
        let shown = self.s.settled()?;
        let mut wrong = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let at = self.s.in_grab(((x + seen.origin.0) as u32, (y + seen.origin.1) as u32));
                let [r, g, b] = shown.at(at);
                let got = u32::from_be_bytes([255, r, g, b]);
                if got != want[(y * w + x) as usize] {
                    wrong.push((x, y, got, want[(y * w + x) as usize]));
                }
            }
        }
        match wrong.first() {
            None => Ok(()),
            Some(&(x, y, got, want)) => Err(format!(
                "the screen: {} pixels of the view are wrong, the first at ({x}, {y}): {got:08X}, not {want:08X}",
                wrong.len()
            )),
        }
    }

    fn spray(&mut self, from: Pt, to: Pt, b: Button, size: u32, colour: u32) -> Result<(), String> {
        // Time is what is tested, so a fixed hold, at each end. The screen is
        // not watched: the airbrush's own pointer is in grim's picture and
        // covers the spot.
        self.pointer_step(from, Some((b, true)))?;
        std::thread::sleep(HOLD);
        self.pointer_step(to, None)?;
        std::thread::sleep(HOLD);
        self.pointer_step(to, Some((b, false)))?;
        self.sprays.push(([(from.x, from.y), (to.x, to.y)], size, colour));
        Ok(())
    }

    fn step(&mut self, step: &Step) -> Result<(), String> {
        match *step {
            Step::Tool(t) => {
                let seen = self.see()?;
                let i = ToolId::ALL.iter().position(|&x| x == t).unwrap_or(0);
                self.chrome(centre(rect(&seen.layout["tools"][i])?)?, Press::Left)?;
                let _ = self.editor.select_tool(t);
                self.after_release()?;
            }
            Step::Option(list, i) => {
                let seen = self.see()?;
                self.chrome(centre(rect(&seen.layout["options"][i])?)?, Press::Left)?;
                let mut o = self.editor.options();
                list.choose(i, &mut o);
                if o != self.editor.options() {
                    let _ = self.editor.set_options(o);
                }
            }
            Step::Swatch(i, b, ctrl) => {
                let seen = self.see()?;
                let part = centre(rect(&seen.layout["swatches"][i])?)?;
                if ctrl {
                    self.s.set_mods(input::CTRL)?;
                }
                self.chrome(part, press(b))?;
                self.s.set_mods(self.held_mods())?;
                let _ = self.editor.pick_swatch(i, b, ctrl);
            }
            Step::SwapColors => {
                let seen = self.see()?;
                self.chrome(centre(rect(&seen.layout["colors"])?)?, Press::Left)?;
                let c = self.editor.colors();
                let _ = self.editor.set_colors(Colors { primary: c.secondary, secondary: c.primary, ..c });
            }
            Step::Alpha(k, step) => {
                let seen = self.see()?;
                let bar = rect(&seen.layout["alpha"][k])?;
                // `chrome.rs`'s bar: a step a pixel at 100%, one in from the
                // left; 129 steps.
                let x = bar.x + (1 + step) * self.ui;
                self.chrome((x as u32, (bar.y + bar.h / 2) as u32), Press::Left)?;
                let alpha = ((step * 255 + 64) / 128) as u8;
                let slot = if k == 0 {
                    paint_core::editor::ColorSlot::Primary
                } else {
                    paint_core::editor::ColorSlot::Secondary
                };
                let _ = self.editor.set_alpha(slot, alpha);
            }
            Step::Move(p) => self.pointer_step(p, None)?,
            Step::Down(p, b) => self.pointer_step(p, Some((b, true)))?,
            Step::Up(p, b) => self.pointer_step(p, Some((b, false)))?,
            Step::Double(p, b) => {
                self.pointer_step(p, None)?;
                let seen = self.see()?;
                let (_, view) = self.place(&seen, p)?;
                self.clock += Duration::from_secs(1);
                for _ in 0..2 {
                    for down in [true, false] {
                        self.button(press(b), down)?;
                        self.direct_button(&seen.view, view, b, down);
                    }
                    self.clock += Duration::from_millis(1);
                }
                self.after_release()?;
            }
            Step::Burst(ref path, b) => self.burst(path, b)?,
            Step::Mods(m) => {
                self.wait()?;
                self.mods = m;
                self.s.set_mods(self.held_mods())?;
            }
            Step::Key(k) => {
                let seen = self.see()?;
                self.tap(self.held_mods(), code(k))?;
                let mut view = seen.view;
                if let Some(r) = self.editor.key(&mut view, k, self.mods) {
                    self.took(&r);
                }
                self.after_release()?;
            }
            Step::Undo => {
                self.tap(input::CTRL, KEY_Z)?;
                let _ = self.editor.undo();
            }
            Step::Redo => {
                self.tap(input::CTRL, KEY_Y)?;
                let _ = self.editor.redo();
            }
            Step::F4 => {
                self.tap(0, KEY_F4)?;
                let _ = self.editor.redo();
            }
            Step::Grid => {
                self.tap(input::CTRL, KEY_G)?;
                self.grid = !self.grid;
            }
            Step::Type(text) => {
                self.s.text(text)?;
                let n = text.chars().count() as u64;
                self.sent.keys += 2 * n;
                self.sent.chars += n;
                for c in text.chars() {
                    let _ = self.editor.text_input(c.encode_utf8(&mut [0; 4]));
                }
            }
            Step::Magnify(i, pct) => {
                let seen = self.see()?;
                self.chrome(centre(rect(&seen.layout["options"][i])?)?, Press::Left)?;
                self.zoomed(pct)?;
            }
            Step::Zoom(notches) => {
                let seen = self.see()?;
                let port = rect(&seen.layout["view"])?;
                let middle = (port.w / 2, port.h / 2);
                self.move_window(((port.x + middle.0) as u32, (port.y + middle.1) as u32))?;
                self.direct_move(&seen.view, middle);
                self.s.set_mods(input::CTRL)?;
                // SDL throws away the first XInput2 scroll after the pointer
                // enters the window, as the base of the next. Had it arrived,
                // the zoom below would be wrong.
                // SDL on Windows keeps it.
                if !std::mem::replace(&mut self.wheeled, true) && self.s.backend == Backend::X11 && !self.s.wine {
                    self.s.wheel(0, -1)?;
                }
                self.s.wheel(0, -notches)?;
                self.sent.wheels += self.wheel_events(notches);
                self.s.set_mods(self.held_mods())?;
                self.zoomed(View::ladder_step(seen.view.zoom_pct, notches))?;
            }
            Step::Wheel(notches, shift) => {
                let seen = self.see()?;
                if shift {
                    self.s.set_mods(input::SHIFT)?;
                }
                self.s.wheel(0, notches)?;
                self.sent.wheels += self.wheel_events(notches);
                self.s.set_mods(self.held_mods())?;
                let after = self.wait()?;
                let (dx, dy) = (after.scroll.0 - seen.state.scroll.0, after.scroll.1 - seen.state.scroll.1);
                let (moved, other) = if shift { (dx, dy) } else { (dy, dx) };
                if moved.signum() != notches.signum() || other != 0 {
                    return Err(format!("the wheel ({notches}, Shift {shift}) scrolled by ({dx}, {dy})"));
                }
            }
            Step::Pan { space, from, by } => self.pan(space, from, by)?,
            Step::ScrollBars => self.scroll_bars()?,
            Step::Screen => self.screen()?,
            Step::Spray { from, to, button, size, colour } => self.spray(from, to, button, size, colour)?,
        }
        Ok(())
    }

    /// The wheel events the program counts for one turn of `notches`: under
    /// Wine one a notch.
    fn wheel_events(&self, notches: i32) -> u64 {
        if self.s.wine { u64::from(notches.unsigned_abs()) } else { 1 }
    }

    /// The program's zoom is now `pct`; tells the direct editor.
    fn zoomed(&mut self, pct: u32) -> Result<(), String> {
        let seen = self.see()?;
        if seen.state.zoom != pct {
            return Err(format!("the zoom is {}%, not {pct}%", seen.state.zoom));
        }
        let _ = self.editor.view_zoomed(&seen.view);
        Ok(())
    }

    // ---- The ends.

    /// Saves through File > Save As to a file of the session's, and reads it.
    fn save_as(&mut self) -> Result<Picture, String> {
        let path = self.s.dir().join("data").join("out.png");
        self.say(&format!("file {}", path.display()))?;
        self.say("command save-as")?;
        self.saved(&path, "out.png")
    }

    fn say(&mut self, verb: &str) -> Result<(), String> {
        match self.app.verb(verb)?.as_str() {
            "ok" => Ok(()),
            other => Err(format!("{verb}: {other}")),
        }
    }

    fn saved(&mut self, path: &Path, name: &str) -> Result<Picture, String> {
        session::poll("the saved picture", || {
            let state = self.state()?;
            Ok((state.idle && state.title.starts_with(name)).then_some(()))
        })?;
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}; the log: {}", path.display(), self.app.log()))?;
        read_png(&data)
    }

    fn end(&mut self) -> Result<(), String> {
        self.say("command exit")?;
        let status = session::poll("the program to end", || self.app.exited())?;
        if status.success() { Ok(()) } else { Err(format!("the program ended with {status}")) }
    }
}

fn press(b: Button) -> Press {
    match b {
        Button::Left => Press::Left,
        Button::Right => Press::Right,
    }
}

/// The editor as `main.rs` makes it, on `doc`.
pub(crate) fn editor(doc: Document, new: bool) -> Editor {
    let mut editor = Editor::new(doc, Box::new(crate::text::FontText::new()));
    let _ = editor.set_blank(new.then_some(WHITE));
    let _ = editor.set_font(Font { family: "Liberation Sans".into(), ..Font::default() });
    editor
}

/// The airbrush's own check: every dot has a stroke's colour and lies within
/// half the size of one of its two points, and each point has more dots than
/// the one tick a press or a move can give (at most 9), so holding sprayed.
fn check_sprays(p: &Picture, sprays: &[Spray]) -> Result<(), String> {
    if (p.width, p.height) != SIZE {
        return Err(format!("the picture is {}x{}", p.width, p.height));
    }
    let mut dots = vec![[0; 2]; sprays.len()];
    for (i, &colour) in p.pixels.iter().enumerate() {
        if colour == WHITE {
            continue;
        }
        let (x, y) = (i as i32 % p.width as i32, i as i32 / p.width as i32);
        let of = sprays.iter().enumerate().find_map(|(k, &(points, size, c))| {
            let end =
                points.iter().position(|&(px, py)| 4 * ((x - px).pow(2) + (y - py).pow(2)) <= (size * size) as i32)?;
            (c == colour).then_some((k, end))
        });
        match of {
            Some((k, end)) => dots[k][end] += 1,
            None => return Err(format!("a dot of {colour:08X} at ({x}, {y}), of no stroke")),
        }
    }
    match dots.iter().position(|ends| ends.iter().any(|&n| n <= 12)) {
        None => Ok(()),
        Some(k) => Err(format!("stroke {k} left only {:?} dots at its two points", dots[k])),
    }
}

/// `p` as the program writes it to a file: `codec.rs`'s `encode_bytes` writes
/// every pixel of alpha 0 as 0, whatever its colour.
pub(crate) fn as_saved(mut p: Picture) -> Picture {
    for c in &mut p.pixels {
        if *c >> 24 == 0 {
            *c = 0;
        }
    }
    p
}

/// Runs `scenario` in `session`. Returns the moves the program counted beyond
/// those sent.
fn run_one(session: &mut Session, exe: &Path, scenario: &Scenario, label: &str) -> Result<u64, String> {
    session.fresh_data(SETTINGS)?;
    let data = session.dir().join("data");
    let opened = data.join("opened.png");
    let (args, editor) = if scenario.kind == Kind::OpenSave {
        // Every pixel its own colour, so a wrong channel or row shows.
        let pixels = (0..SIZE.0 * SIZE.1)
            .map(|i| {
                let (x, y) = (i % SIZE.0, i / SIZE.0);
                u32::from_be_bytes([255, 200 + (x % 56) as u8, 190 + (y % 61) as u8, 230])
            })
            .collect();
        let picture = Picture { width: SIZE.0, height: SIZE.1, pixels };
        write_png(&opened, &picture)?;
        let mut doc = Document::new(SIZE.0, SIZE.1, WHITE);
        for (i, &c) in picture.pixels.iter().enumerate() {
            doc.put((i as u32 % SIZE.0) as i32, (i as u32 / SIZE.0) as i32, c);
        }
        (vec![opened.to_string_lossy().into_owned()], editor(doc, false))
    } else {
        let args = vec!["--size".to_owned(), format!("{}x{}", SIZE.0, SIZE.1)];
        (args, editor(Document::new(SIZE.0, SIZE.1, WHITE), true))
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let app = session.spawn_app(exe, &args, &[])?;
    session.wait_for_window(&app)?;
    let ui = match session.backend {
        Backend::Wayland => session.scale().round().max(1.0) as i32,
        Backend::X11 => 1,
    };
    let mut run = Run {
        s: session,
        app,
        editor,
        ui,
        grid: false,
        sent: Counts::default(),
        extra: 0,
        wheeled: false,
        pointer: None,
        mods: Mods::default(),
        clock: Duration::ZERO,
        over_view: false,
        held: false,
        sprays: Vec::new(),
    };
    // A file on the command line is read while the window opens.
    ready(run.s, &mut run.app)?;
    run.sent = run.state()?.counts;
    let result = (|| {
        for (i, step) in scenario.steps.iter().enumerate() {
            run.step(step).map_err(|e| format!("step {i}, {}: {e}", short(step)))?;
        }
        run.wait()?;
        let program = if scenario.kind == Kind::OpenSave {
            run.tap(input::CTRL, KEY_S)?;
            run.wait()?;
            run.saved(&opened, "opened.png")?
        } else {
            run.save_as()?
        };
        if scenario.kind == Kind::Spray {
            check_sprays(&program, &run.sprays)?;
        } else {
            let _ = run.editor.commit_pending();
            let direct = as_saved(Picture::of(run.editor.doc()));
            if let Some(how) = difference(&program, &direct) {
                let dir = keep(label, &program, &direct)?;
                return Err(format!("{how}; both in {}", dir.display()));
            }
        }
        run.end()
    })();
    let extra = run.extra;
    if result.is_err() {
        let log = run.app.log();
        run.app.kill();
        return Err(format!("{}\nthe program's log: {log}", result.err().unwrap_or_default()));
    }
    Ok(extra)
}

/// A step for a message, without a burst's hundreds of points.
fn short(step: &Step) -> String {
    match step {
        Step::Burst(path, b) => format!("Burst of {} points, {b:?}", path.len()),
        other => format!("{other:?}"),
    }
}

/// All scenarios (or those `only` names) in one session; a line for each.
pub fn run(exe: &Path, backend: Backend, scale: f64, wine: bool, only: Option<&str>) -> (bool, String) {
    let name = format!("{backend:?} at {scale}");
    let started = Instant::now();
    let mut report = String::new();
    let mut failed = false;
    if let Some(o) = only
        && !scenarios::all().iter().any(|s| s.name == o)
    {
        return (true, format!("{name}: no scenario is named {o}\n"));
    }
    let mut session = match Session::start(backend, scale, (1600, 1000), wine) {
        Ok(s) => s,
        Err(e) => return (true, format!("{name}: FAILED: {e}\n")),
    };
    for scenario in scenarios::all() {
        if only.is_some_and(|o| o != scenario.name) {
            continue;
        }
        let t = Instant::now();
        let label = format!("{}-{scale}-{}", format!("{backend:?}").to_lowercase(), scenario.name);
        let result = run_one(&mut session, exe, &scenario, &label);
        let secs = t.elapsed().as_secs_f32();
        match result {
            Ok(0) => report += &format!("{name}: {}: passed ({secs:.1} s)\n", scenario.name),
            Ok(n) => report += &format!("{name}: {}: passed ({secs:.1} s), {n} extra moves\n", scenario.name),
            Err(e) => {
                failed = true;
                report += &format!("{name}: {}: FAILED ({secs:.1} s): {e}\n", scenario.name);
            }
        }
    }
    if backend == Backend::X11 && scale != 1.0 {
        report += &format!("{name}: the screen is not compared: sway enlarges an X11 program's picture\n");
    }
    let dir = session.dir().to_owned();
    drop(session);
    let left = session::processes_of(&dir);
    if !left.is_empty() || dir.exists() {
        failed = true;
        report += &format!("{name}: left behind: processes {left:?}, folder {}\n", dir.display());
    }
    report += &format!("{name}: {:.1} s\n", started.elapsed().as_secs_f32());
    (failed, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_difference_is_counted_and_placed() {
        let a = Picture { width: 3, height: 2, pixels: vec![1, 2, 3, 4, 5, 6] };
        let mut b = Picture { width: 3, height: 2, pixels: a.pixels.clone() };
        assert_eq!(difference(&a, &b), None);
        b.pixels[4] = 9;
        b.pixels[5] = 9;
        let how = difference(&a, &b).unwrap();
        assert!(how.starts_with("2 pixels differ, the first at (1, 1): the program's 00000005"), "{how}");
        b.width = 2;
        assert!(difference(&a, &b).unwrap().contains("3x2, the direct one 2x2"));
    }

    #[test]
    fn png_kinds_are_read() {
        for (color, data, want) in [
            (png::ColorType::Grayscale, vec![7u8], 0xFF07_0707),
            (png::ColorType::GrayscaleAlpha, vec![7, 9], 0x0907_0707),
            (png::ColorType::Rgb, vec![1, 2, 3], 0xFF01_0203),
            (png::ColorType::Rgba, vec![1, 2, 3, 4], 0x0401_0203),
            (png::ColorType::Indexed, vec![0], 0xFF0A_0B0C),
        ] {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(color);
            if color == png::ColorType::Indexed {
                encoder.set_palette(vec![10, 11, 12]);
            }
            encoder.write_header().unwrap().write_image_data(&data).unwrap();
            assert_eq!(read_png(&bytes).unwrap().pixels, [want], "{color:?}");
        }
    }

    #[test]
    fn stray_dots_and_thin_strokes_are_found() {
        let mut pixels = vec![WHITE; (SIZE.0 * SIZE.1) as usize];
        let stroke = [([(10, 10), (50, 50)], 9, 0xFF00_0000)];
        for (cx, cy) in [(10, 10), (50, 50)] {
            for x in cx - 3..=cx + 3 {
                for y in cy - 1..=cy + 1 {
                    pixels[(y * SIZE.0 + x) as usize] = 0xFF00_0000;
                }
            }
        }
        let mut p = Picture { width: SIZE.0, height: SIZE.1, pixels };
        check_sprays(&p, &stroke).unwrap();
        // Five columns out is past a radius of 4.5.
        p.pixels[(10 * SIZE.0 + 15) as usize] = 0xFF00_0000;
        assert!(check_sprays(&p, &stroke).unwrap_err().contains("(15, 10)"));
        p.pixels[(10 * SIZE.0 + 15) as usize] = WHITE;
        // One end with no more than a press gives.
        for y in 49..=51 {
            for x in 47..=51 {
                p.pixels[(y * SIZE.0 + x) as usize] = WHITE;
            }
        }
        assert!(check_sprays(&p, &stroke).unwrap_err().contains("[21, 6]"));
    }
}
