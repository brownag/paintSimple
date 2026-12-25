//! Dialogs as a test drives them, and the `dialogs` run: every dialog, message
//! box, tool window and fullscreen mode. A child of `menus`, whose [`Run`]
//! talks to the program.
//!
//! What a dialog does to the picture is compared, pixel for pixel, with the
//! same call on `paint_core::Editor`: the program saves the picture and the
//! direct editor, given the same one, is asked for the same change.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use paint_core::editor::{Attributes, Editor, FlipRotate, Resampling, StretchSkew, ToolId};
use paint_core::{Button as Direct, Document, Mods, Pointer, Turn, View};
use serde_json::Value;

use super::{Check, How, KEY_DOWN, KEY_ENTER, KEY_ESC, Run, finish, run_checks, start};
use crate::input::{self, Button};
use crate::session::{self, Backend, Session, WindowInfo};
use crate::tools::{self, Picture};

pub(super) const IDOK: u32 = 1;
/// `dialogs.rs`'s radio button for 400%.
pub(super) const ZOOM_400: u32 = 12;
/// `colorpick.rs`'s basic colours: the control, its width, the room around the
/// grid, the pitch of its boxes and their size, at 100%.
const BASIC_GRID: u32 = 10;
const GRID: (i32, i32, (i32, i32), (i32, i32)) = (201, 3, (25, 22), (20, 17));

impl Run<'_> {
    /// The open dialogs, the front one first.
    pub(super) fn dialogs(&mut self) -> Result<Vec<Value>, String> {
        Ok(self.layout()?["dialogs"].as_array().cloned().ok_or("layout has no dialogs")?)
    }

    /// Waits for `count` dialogs to be open.
    pub(super) fn dialog_count(&mut self, what: &str, count: usize) -> Result<bool, String> {
        let ok = self.until(&format!("{what}: {count} dialogs are open"), |r| Ok(r.dialogs()?.len() == count))?;
        // The pointer may be aimed at a dialog that has gone.
        if ok && count == 0 {
            self.back()?;
        }
        Ok(ok)
    }

    /// Chooses `path`'s item, which opens a dialog.
    pub(super) fn open_dialog(&mut self, path: &str, how: How) -> Result<(), String> {
        self.switching = true;
        let opened = self.choose(path, how).and_then(|()| self.dialog_count(path, 1));
        self.switching = false;
        if !opened? {
            return Err(format!("{path}: no dialog"));
        }
        self.closed(path).map(drop)
    }

    /// Presses a key that closes a dialog.
    pub(super) fn tap_closing(&mut self, key: u32) -> Result<(), String> {
        self.switching = true;
        let tapped = self.tap(0, key);
        self.switching = false;
        tapped
    }

    /// The control `id` of the front dialog: the last with it, since About's
    /// list of notices has the number of OK.
    pub(super) fn control(&mut self, id: u32) -> Result<Value, String> {
        let dialogs = self.dialogs()?;
        let controls = dialogs.first().and_then(|d| d["controls"].as_array()).ok_or("no dialog is open")?;
        controls.iter().rfind(|c| c["id"] == id).cloned().ok_or_else(|| format!("the dialog has no control {id}"))
    }

    /// Sway's window of the front dialog: the program's newest one of the size
    /// `layout` gives, which is not the main window.
    fn dialog_window(&mut self) -> Result<WindowInfo, String> {
        let dialogs = self.dialogs()?;
        let size = &dialogs.first().ok_or("no dialog is open")?["size"];
        let size = (size[0].as_i64().unwrap_or(0), size[1].as_i64().unwrap_or(0));
        let near = |a: u32, b: i64| (i64::from(a) - b).abs() <= 2;
        session::poll("the dialog's window", || {
            let windows = self.s.windows_of(&self.app)?;
            Ok(windows
                .into_iter()
                .filter(|w| {
                    let (width, height) = self.s.pixels((w.rect.2, w.rect.3));
                    w.id != self.window && near(width, size.0) && near(height, size.1)
                })
                .max_by_key(|w| w.id))
        })
    }

    /// Aims the pointer's positions at the front dialog. Sway centres it, at
    /// half a point where the space left over is odd, which would put every
    /// position one off: it is moved to a whole point first.
    pub(super) fn aim(&mut self) -> Result<(), String> {
        let WindowInfo { id, rect: (x, y, ..), .. } = self.dialog_window()?;
        self.s.sway(&format!("[con_id={id}] move absolute position {x} {y}"))?;
        self.s.window(id)?;
        self.pointer = None;
        Ok(())
    }

    /// Puts the pointer on pixel `at` of the window the session aims at, and
    /// waits for the program to have it there: two moves, since sway tells
    /// nothing of one to where the pointer is, and under it an X11 window
    /// takes the pointer only once it has moved inside.
    pub(super) fn enter(&mut self, at: (u32, u32)) -> Result<(), String> {
        let before = self.state()?.counts.moves;
        self.s.move_to((at.0 + 1, at.1))?;
        // Windows merges moves a program has not fetched yet, and two that end
        // where the pointer began would leave nothing.
        if self.s.wine {
            session::poll("the pointer a pixel aside", || {
                let state = self.state()?;
                Ok((state.idle && state.pointer == Some((at.0 as i32 + 1, at.1 as i32))).then_some(()))
            })?;
        }
        self.s.move_to(at)?;
        let want = Some((at.0 as i32, at.1 as i32));
        let start = Instant::now();
        loop {
            let state = self.state()?;
            if state.counts.moves > before && state.pointer == want && state.idle {
                break;
            }
            if start.elapsed() > super::PATIENCE {
                let (has, moves) = (state.pointer, state.counts.moves - before);
                return Err(format!(
                    "the pointer was sent to {want:?}, the program has it at {has:?} after {moves} moves"
                ));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.sent = self.state()?.counts;
        self.pointer = Some(at);
        Ok(())
    }

    /// Aims the pointer's positions at the main window again, and puts it on
    /// the menu bar.
    pub(super) fn back(&mut self) -> Result<(), String> {
        self.s.window(self.window)?;
        let bar = tools::rect(&self.layout()?["menu"])?;
        self.enter(((bar.x + bar.w - 100) as u32, (bar.y + bar.h / 2) as u32))
    }

    /// A left click on pixel `at` of the front dialog.
    pub(super) fn click_dialog(&mut self, at: (u32, u32)) -> Result<(), String> {
        self.aim()?;
        self.enter(at)?;
        self.button(true)?;
        self.button(false)?;
        self.wait().map(drop)
    }

    pub(super) fn click_control(&mut self, id: u32) -> Result<(), String> {
        let at = tools::centre(tools::rect(&self.control(id)?["rect"])?)?;
        self.click_dialog(at)
    }

    /// Clicks the basic colour in column `col` and row `row` of Edit Colors.
    pub(super) fn click_basic(&mut self, col: i32, row: i32) -> Result<(), String> {
        let grid = tools::rect(&self.control(BASIC_GRID)?["rect"])?;
        let (width, pad, pitch, size) = GRID;
        let s = (grid.w + width / 2) / width;
        let x = grid.x + (pad + col * pitch.0 + size.0 / 2) * s;
        let y = grid.y + (pad + row * pitch.1 + size.1 / 2) * s;
        self.click_dialog((x as u32, y as u32))
    }

    /// Types `text`, which the program counts.
    pub(super) fn type_text(&mut self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        self.s.text(text)?;
        let n = text.chars().count() as u64;
        self.sent.keys += 2 * n;
        self.sent.chars += n;
        self.wait().map(drop)
    }
}

// ---- The run.

const CANCEL: u32 = 2;
const YES: u32 = 6;
const NO: u32 = 7;
/// `dialogs.rs`'s controls.
const ZOOM_CUSTOM: u32 = 15;
const ZOOM_FIELD: u32 = 16;
const FLIP_V: u32 = 11;
const ROTATE: u32 = 12;
const HALF_TURN: u32 = 21;
const ANGLE_FIELD: u32 = 24;
const STRETCH_X: u32 = 10;
const STRETCH_Y: u32 = 11;
const SKEW_X: u32 = 12;
const SKEW_Y: u32 = 13;
const METHOD: u32 = 14;
const WIDTH: u32 = 10;
const HEIGHT: u32 = 11;
const MONO: u32 = 30;
const SLIDER: u32 = 10;
/// `colorpick.rs`'s "Define Custom Colors".
const DEFINE: u32 = 12;
/// The colour of the basic grid's column 2, row 1 (`BASIC`).
const PICKED: u32 = 0xFF80_FF00;
/// `toolwin.rs`'s controls.
const FAMILY: u32 = 1;
const SIZE: u32 = 2;
const BOLD: u32 = 3;
const VERTICAL: u32 = 7;
const LIST: u32 = 2;

const KEY_A: u32 = 30;
const KEY_I: u32 = 23;
const KEY_F11: u32 = 87;
const KEY_HOME: u32 = 102;
const KEY_PAGE_UP: u32 = 104;
const KEY_DELETE: u32 = 111;
const KEY_SPACE: u32 = 57;
const KEY_EQUALS: u32 = 13;

const SETTINGS: &str = "theme=classic-light\nfont=Liberation Sans\ncolor-box-in-tool-box=0\ntext-toolbar=0\n";
const SEED: (u32, u32) = (120, 80);
/// A row of the toolbar's list of families: its label and where to click it.
type Family = (String, (u32, u32));
/// The verbs that open each dialog of one step.
const DIALOGS: [&str; 6] = ["custom-zoom", "flip-rotate", "stretch-skew", "attributes", "edit-colors", "about"];

/// A picture with every pixel its own colour, so that a turn, a mirror or a
/// threshold shows.
fn seed() -> Picture {
    let (width, height) = SEED;
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            u32::from_be_bytes([255, (2 * x) as u8, (3 * y) as u8, (x + y) as u8])
        })
        .collect();
    Picture { width, height, pixels }
}

/// The editor on `picture`, as the program has it after opening its file.
fn direct(picture: &Picture) -> Editor {
    let mut doc = Document::new(picture.width, picture.height, 0xFFFF_FFFF);
    for (i, &c) in picture.pixels.iter().enumerate() {
        doc.put((i as u32 % picture.width) as i32, (i as u32 / picture.width) as i32, c);
    }
    tools::editor(doc, false)
}

/// Writes [`seed`] outside the data folder, which is emptied for each program.
fn seed_file(session: &Session) -> Result<PathBuf, String> {
    let path = session.dir().join("seed.png");
    tools::write_png(&path, &seed())?;
    Ok(path)
}

/// A program of this run's, on `args`, with `settings`.
fn program<'a>(
    session: &'a mut Session,
    exe: &Path,
    settings: &str,
    args: &[&str],
    tag: &str,
    out: Option<&'a Path>,
) -> Result<Run<'a>, String> {
    session.fresh_data(settings)?;
    start(session, exe, args, tag.to_owned(), out)
}

/// The view as the program has it, and where its corner is in the window.
struct Seen {
    view: View,
    origin: (i32, i32),
}

impl Run<'_> {
    fn verb_command(&mut self, name: &str) -> Result<(), String> {
        self.say(&format!("command {name}"))
    }

    /// Opens the dialog of the verb `name`.
    fn opened(&mut self, name: &str) -> Result<(), String> {
        self.verb_command(name)?;
        self.dialog_count(name, 1).map(drop)
    }

    /// Clicks `ok` and waits for `left` dialogs to stay.
    fn close_with(&mut self, ok: u32, left: usize) -> Result<(), String> {
        self.click_control(ok)?;
        self.dialog_count("closing", left).map(drop)
    }

    fn escape(&mut self, left: usize) -> Result<(), String> {
        self.tap_closing(KEY_ESC)?;
        self.dialog_count("Esc", left).map(drop)
    }

    /// Replaces what field `id` of the front dialog holds with `text`.
    fn set_field(&mut self, id: u32, text: &str) -> Result<(), String> {
        self.click_control(id)?;
        self.tap(input::CTRL, KEY_A)?;
        if text.is_empty() {
            self.tap(0, KEY_DELETE)?;
        } else {
            self.type_text(text)?;
        }
        let has = self.control(id)?["text"].as_str().unwrap_or_default().to_owned();
        self.expect(has == text, &format!("field {id} holds {has:?}, not {text:?}"));
        Ok(())
    }

    /// The picture as File > Save As writes it, under `name`.
    fn saved(&mut self, name: &str) -> Result<Picture, String> {
        let path = self.s.dir().join("data").join(name);
        self.say(&format!("file {}", path.display()))?;
        self.verb_command("save-as")?;
        session::poll("the saved picture", || {
            let state = self.state()?;
            Ok((state.idle && state.title.starts_with(name)).then_some(()))
        })?;
        tools::read_png(&std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?)
    }

    /// The program's picture is the direct editor's, pixel for pixel.
    fn same(&mut self, what: &str, editor: &mut Editor) -> Result<(), String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let program = self.saved(&format!("same-{n}.png"))?;
        let _ = editor.commit_pending();
        let direct = tools::as_saved(Picture::of(editor.doc()));
        if let Some(how) = tools::difference(&program, &direct) {
            let dir = tools::keep(&format!("{}-{n}", self.tag.replace(' ', "-")), &program, &direct)?;
            self.fail(&format!("{what}: {how}; both in {}", dir.display()));
        }
        Ok(())
    }

    // ---- The canvas, in the picture's pixels.

    fn seen(&mut self) -> Result<Seen, String> {
        let state = self.wait()?;
        let layout = self.layout()?;
        let port = tools::rect(&layout["view"])?;
        let ui = layout["scale"].as_i64().ok_or("layout has no scale")? as i32;
        let mut view = View::new(state.image.0, state.image.1, 4 * ui);
        view.ui_scale = ui;
        view.zoom_pct = state.zoom;
        view.viewport_w = port.w;
        view.viewport_h = port.h;
        (view.scroll_x, view.scroll_y) = state.scroll;
        Ok(Seen { view, origin: (port.x, port.y) })
    }

    /// Drags with `button` from `from` to `to`, in the program and, if given,
    /// in the direct editor.
    fn drag(
        &mut self,
        button: Button,
        from: (i32, i32),
        to: (i32, i32),
        editor: Option<&mut Editor>,
    ) -> Result<(), String> {
        let Seen { mut view, origin } = self.seen()?;
        let screen = [from, to].map(|p| view.image_to_screen(p.0, p.1));
        let window = screen.map(|(x, y)| ((x + origin.0) as u32, (y + origin.1) as u32));
        self.move_to(window[0])?;
        tools::on_target(self.s, &mut self.app, self.pointer)?;
        self.sent.buttons += 1;
        self.s.button(button, true)?;
        self.move_to(window[1])?;
        self.sent.buttons += 1;
        self.s.button(button, false)?;
        if let Some(editor) = editor {
            let which = if matches!(button, Button::Right) { Direct::Right } else { Direct::Left };
            let at = |view: &View, s: (i32, i32), t: u64| {
                Pointer::at(view, s.0, s.1, Mods::default(), Duration::from_secs(t))
            };
            let p = at(&view, screen[0], 1);
            let _ = editor.pointer_down(&mut view, p, which);
            let p = at(&view, screen[1], 2);
            let _ = editor.pointer_move(&mut view, p);
            let _ = editor.pointer_up(&mut view, p, which);
        }
        Ok(())
    }

    fn tool(&mut self, tool: ToolId) -> Result<(), String> {
        let i = ToolId::ALL.iter().position(|&t| t == tool).ok_or("no such tool")?;
        let at = tools::centre(tools::rect(&self.layout()?["tools"][i])?)?;
        self.click(at)
    }

    // ---- Tool windows.

    /// The tool window `key`, if it is open.
    fn tool_window(&mut self, key: &str) -> Result<Option<Value>, String> {
        let layout = self.layout()?;
        let all = layout["toolwindows"].as_array().ok_or("layout has no toolwindows")?;
        Ok(all.iter().find(|w| w["key"] == key).cloned())
    }

    fn tool_opens(&mut self, key: &str, open: bool) -> Result<(), String> {
        let what = format!("the {key} window {}", if open { "opens" } else { "closes" });
        self.until(&what, |r| Ok(r.tool_window(key)?.is_some() == open)).map(drop)
    }

    /// Where control `id` of the tool window `key` is, in the main window.
    fn tool_control(&mut self, key: &str, id: u32) -> Result<paint_core::Rect, String> {
        let window = self.tool_window(key)?.ok_or_else(|| format!("no {key} window"))?;
        let at = tools::rect(&window["rect"])?;
        let controls = window["controls"].as_array().ok_or("a tool window with no controls")?;
        let control = controls.iter().find(|c| c["id"] == id).ok_or_else(|| format!("{key} has no control {id}"))?;
        let r = tools::rect(&control["rect"])?;
        Ok(paint_core::Rect::new(at.x + r.x, at.y + r.y, r.w, r.h))
    }

    fn click_tool(&mut self, key: &str, id: u32) -> Result<(), String> {
        let at = tools::centre(self.tool_control(key, id)?)?;
        self.click(at)
    }
}

// ---- The parts.

/// Every dialog, a message box, the tool windows and an open list, in the
/// three themes, for `--out`.
fn looks(session: &mut Session, exe: &Path, tag: &str, out: Option<&Path>) -> Result<Vec<String>, String> {
    let seed = seed_file(session)?;
    let seed = seed.to_string_lossy();
    let mut failed = Vec::new();
    for theme in ["classic-light", "classic-dark", "occult"] {
        let settings = SETTINGS.replace("classic-light", theme).replace("text-toolbar=0", "text-toolbar=1");
        let mut run = program(session, exe, &settings, &[&seed], &format!("{tag} {theme}"), out)?;
        let result = run.dialog_looks();
        failed.extend(finish(run, result)?);
    }
    Ok(failed)
}

impl Run<'_> {
    fn dialog_looks(&mut self) -> Result<(), String> {
        for name in DIALOGS {
            self.opened(name)?;
            self.keep(name)?;
            if name == "edit-colors" {
                self.click_control(DEFINE)?;
                self.wait()?;
                self.keep("edit-colors-unfolded")?;
            }
            self.escape(0)?;
        }
        self.threshold()?;
        self.keep("threshold")?;
        self.escape(0)?;
        self.opened("custom-zoom")?;
        self.set_field(ZOOM_FIELD, "")?;
        self.close_with(IDOK, 2)?;
        self.keep("message")?;
        self.tap_closing(KEY_ENTER)?;
        self.dialog_count("the message's OK", 1)?;
        self.escape(0)?;

        // The box first: the other two windows may lie over the picture.
        self.tool(ToolId::Text)?;
        self.drag(Button::Left, (10, 40), (110, 75), None)?;
        self.tool_opens("fonts", true)?;
        self.verb_command("history")?;
        self.verb_command("show-thumbnail")?;
        for key in ["history", "thumbnail", "fonts"] {
            self.tool_opens(key, true)?;
        }
        // History lies over the thumbnail.
        self.move_aside("history")?;
        self.keep("tool-windows")?;
        self.open_family_list()?;
        self.keep("family-list")
    }

    /// Image > Attributes to black and white, up to the threshold's dialog.
    fn threshold(&mut self) -> Result<(), String> {
        self.opened("attributes")?;
        self.click_control(MONO)?;
        self.click_control(IDOK)?;
        self.until("the threshold's dialog opens", |r| {
            let dialogs = r.dialogs()?;
            let controls = dialogs.first().and_then(|d| d["controls"].as_array());
            Ok(controls.is_some_and(|c| c.iter().all(|c| c["id"] != MONO)))
        })
        .map(drop)
    }

    /// Opens the toolbar's list of families by its arrow, and gives its rows:
    /// each label and where to click it in the main window.
    fn open_family_list(&mut self) -> Result<Vec<Family>, String> {
        let field = self.tool_control("fonts", FAMILY)?;
        let arrow = (field.x + field.w - field.h / 2, field.y + field.h / 2);
        self.click((arrow.0 as u32, arrow.1 as u32))?;
        self.until("the list of families opens", |r| {
            Ok(r.tool_window("fonts")?.is_some_and(|w| w["list"].is_object()))
        })?;
        let window = self.tool_window("fonts")?.ok_or("no fonts window")?;
        let at = tools::rect(&window["rect"])?;
        let rows = window["list"]["rows"].as_array().ok_or("no list")?;
        rows.iter()
            .map(|row| {
                let (x, y) = tools::centre(tools::rect(&row["rect"])?)?;
                let label = row["label"].as_str().unwrap_or_default().to_owned();
                Ok((label, (x + at.x as u32, y + at.y as u32)))
            })
            .collect()
    }

    /// Clicks a row of a drop-down list, which is a popup window: what the
    /// program says of the pointer there is in the popup's pixels, so
    /// `on_target` cannot tell, and after it the pointer enters the main window
    /// anew.
    fn click_popup(&mut self, at: (u32, u32)) -> Result<(), String> {
        self.hover(at)?;
        self.sent.buttons += 2;
        self.s.button(Button::Left, true)?;
        self.s.button(Button::Left, false)?;
        self.wait()?;
        self.pointer = None;
        Ok(())
    }

    // ---- Effects.

    fn effects(&mut self) -> Result<(), String> {
        let mut editor = direct(&seed());
        self.same("the opened file", &mut editor)?;

        let turns: [(&str, &[u32], FlipRotate); 4] = [
            ("flip horizontal", &[], FlipRotate::FlipHorizontal),
            ("flip vertical", &[FLIP_V], FlipRotate::FlipVertical),
            ("rotate 180", &[ROTATE, HALF_TURN], FlipRotate::Rotate(Turn::Half)),
            ("rotate 90", &[ROTATE, 20], FlipRotate::Rotate(Turn::Cw90)),
        ];
        for (what, clicks, op) in turns {
            self.opened("flip-rotate")?;
            for &id in clicks {
                self.click_control(id)?;
            }
            self.close_with(IDOK, 0)?;
            let _ = editor.flip_rotate(op);
            self.same(what, &mut editor)?;
        }
        self.opened("flip-rotate")?;
        self.set_field(ANGLE_FIELD, "30")?;
        self.close_with(IDOK, 0)?;
        let _ = editor.flip_rotate(FlipRotate::RotateDegrees(30.0));
        self.same("rotate by a typed 30 degrees", &mut editor)?;

        for (i, method) in Resampling::ALL.into_iter().enumerate() {
            let (x, y) = if i % 2 == 0 { (130, 70) } else { (70, 130) };
            self.opened("stretch-skew")?;
            self.set_field(STRETCH_X, &x.to_string())?;
            self.set_field(STRETCH_Y, &y.to_string())?;
            // The list, by keyboard: it opens with a click on the box.
            self.click_control(METHOD)?;
            self.tap(0, KEY_HOME)?;
            for _ in 0..i {
                self.tap(0, KEY_DOWN)?;
            }
            self.tap(0, KEY_ENTER)?;
            let chosen = self.control(METHOD)?["text"].as_str().unwrap_or_default().to_owned();
            self.expect(chosen == method.name(), &format!("the Method list gave {chosen:?}, not {:?}", method.name()));
            self.close_with(IDOK, 0)?;
            let _ = editor.stretch_skew(StretchSkew { stretch_x: x, stretch_y: y, method, ..StretchSkew::default() });
            self.same(&format!("stretch by {}", method.name()), &mut editor)?;
        }

        self.opened("stretch-skew")?;
        self.set_field(SKEW_X, "20")?;
        self.set_field(SKEW_Y, "-10")?;
        self.close_with(IDOK, 0)?;
        let _ = editor.stretch_skew(StretchSkew { skew_x: 20, skew_y: -10, ..StretchSkew::default() });
        self.same("skew", &mut editor)?;

        self.opened("attributes")?;
        self.set_field(WIDTH, "90")?;
        self.set_field(HEIGHT, "70")?;
        self.close_with(IDOK, 0)?;
        let size = Attributes { width: 90, height: 70, ..editor.attributes() };
        let _ = editor.set_attributes(size);
        self.same("attributes' size", &mut editor)?;

        self.threshold()?;
        // A click gives the slider the focus; Home and two pages: 0.2.
        self.click_control(SLIDER)?;
        for key in [KEY_HOME, KEY_PAGE_UP, KEY_PAGE_UP] {
            self.tap(0, key)?;
        }
        self.close_with(IDOK, 0)?;
        let _ = editor.set_attributes(Attributes { monochrome: true, ..size });
        let _ = editor.make_monochrome(0.2);
        let _ = editor.end_make_monochrome(true);
        self.same("black and white at 0.2", &mut editor)
    }

    // ---- Refusals, Cancel, and what a dialog keeps out.

    /// A value the front dialog refuses: a message saying `says`, then the
    /// field again.
    fn refused(&mut self, verb: &str, field: u32, value: &str, says: &str) -> Result<(), String> {
        let what = format!("{verb} with {value:?}");
        self.opened(verb)?;
        self.set_field(field, value)?;
        self.click_control(IDOK)?;
        if !self.dialog_count(&format!("{what}: a message shows"), 2)? {
            return Err(format!("{what}: not refused"));
        }
        let message = self.dialogs()?[0]["controls"].to_string();
        self.expect(message.replace("\\n", " ").contains(says), &format!("{what}: the message says {message}"));
        self.tap_closing(KEY_ENTER)?;
        self.dialog_count(&format!("{what}: its OK"), 1)?;
        let focused = self.control(field)?["focus"] == 1;
        self.expect(focused, &format!("{what}: the field has the focus again"));
        self.escape(0)
    }

    fn refusals(&mut self) -> Result<(), String> {
        for (verb, field, value, says) in [
            ("custom-zoom", ZOOM_FIELD, "2", "3% to 8000%"),
            ("custom-zoom", ZOOM_FIELD, "", "a number"),
            ("flip-rotate", ANGLE_FIELD, "", "a number"),
            ("stretch-skew", STRETCH_X, "5001", "1% to 5000%"),
            ("stretch-skew", STRETCH_Y, "0", "1% to 5000%"),
            ("stretch-skew", SKEW_X, "91", "-90 to 90"),
            ("stretch-skew", SKEW_Y, "-", "a number"),
            ("attributes", WIDTH, "0", "1 to 65535"),
            ("attributes", HEIGHT, "70000", "1 to 65535"),
            ("attributes", HEIGHT, "", "a number"),
        ] {
            self.refused(verb, field, value, says)?;
        }
        self.opened("attributes")?;
        self.set_field(WIDTH, "65000")?;
        self.set_field(HEIGHT, "65000")?;
        self.close_with(IDOK, 2)?;
        self.tap_closing(KEY_ENTER)?;
        self.dialog_count("too large a picture: the message's OK", 1)?;
        self.escape(0)?;
        // A whole turn closes the dialog and changes nothing.
        self.opened("flip-rotate")?;
        self.set_field(ANGLE_FIELD, "360")?;
        self.close_with(IDOK, 0)?;

        // Cancel and Esc, after a change in each dialog.
        let colors = self.layout()?["colors"].clone();
        let before = self.pixels(&colors)?;
        for button in [true, false] {
            for verb in DIALOGS.into_iter().filter(|&v| v != "about") {
                self.opened(verb)?;
                match verb {
                    "custom-zoom" => self.click_control(ZOOM_400)?,
                    "flip-rotate" => self.click_control(FLIP_V)?,
                    "stretch-skew" => self.set_field(STRETCH_X, "50")?,
                    "attributes" => self.set_field(WIDTH, "10")?,
                    _ => self.click_basic(2, 1)?,
                }
                if button {
                    self.close_with(CANCEL, 0)?;
                } else {
                    self.escape(0)?;
                }
            }
        }
        let zoom = self.state()?.zoom;
        self.expect(zoom == 100, &format!("cancelled, the zoom is {zoom}%"));
        let after = self.pixels(&colors)?;
        self.expect(after == before, "cancelled, the colours are as before");
        let mut editor = direct(&seed());
        self.same("every dialog refused or cancelled", &mut editor)?;

        for button in [true, false] {
            self.threshold()?;
            self.click_control(SLIDER)?;
            self.tap(0, KEY_PAGE_UP)?;
            if button {
                self.close_with(CANCEL, 0)?;
            } else {
                self.escape(0)?;
            }
            let _ = editor.set_attributes(Attributes { monochrome: true, ..editor.attributes() });
            let _ = editor.make_monochrome(0.5);
            let _ = editor.end_make_monochrome(false);
            self.same("the threshold cancelled: the colours are back", &mut editor)?;
        }

        // Custom Zoom by a radio button and by a typed number.
        self.opened("custom-zoom")?;
        self.click_control(ZOOM_400)?;
        self.close_with(IDOK, 0)?;
        self.until("Custom Zoom's 400%", |r| Ok(r.state()?.zoom == 400))?;
        self.opened("custom-zoom")?;
        self.set_field(ZOOM_FIELD, "250")?;
        let custom = self.control(ZOOM_CUSTOM)?["checked"] == 1;
        self.expect(custom, "typing a zoom chooses the typed one");
        self.close_with(IDOK, 0)?;
        self.until("a typed zoom of 250%", |r| Ok(r.state()?.zoom == 250))?;

        self.no_menu_under_a_dialog()
    }

    fn no_menu_under_a_dialog(&mut self) -> Result<(), String> {
        let title = self.title("&File")?;
        self.opened("attributes")?;
        let shown = self.dialog_window()?.id;
        self.alt()?;
        self.tap(0, super::KEY_F10)?;
        self.tap(input::ALT, super::mnemonic("&File").unwrap_or(0))?;
        // A press on the main window's File: the program counts it as the
        // dialog's and drops it. Windows disables a dialog's owner, which
        // then hears nothing, so there is nothing to wait for under Wine.
        if !self.s.wine {
            self.press_main_under_a_dialog(title, shown)?;
        }
        let menus = self.state()?.menus;
        let popups = self.layout()?["popups"].as_array().map_or(0, Vec::len);
        self.expect(!menus && popups == 0, "no menu opens under a dialog");
        let reply = self.app.verb("command about")?;
        self.expect(reply == "error dialog", &format!("`command` under a dialog answers {reply:?}"));
        self.dialog_count("the dialog stays", 1)?;
        self.click_control(CANCEL)?;
        self.dialog_count("Cancel", 0).map(drop)
    }

    fn press_main_under_a_dialog(&mut self, title: (u32, u32), shown: u64) -> Result<(), String> {
        self.s.window(self.window)?;
        self.s.move_to(title)?;
        // The release may go nowhere, the press does not.
        let pressed = self.state()?.counts.buttons + 1;
        self.s.button(Button::Left, true)?;
        self.s.button(Button::Left, false)?;
        session::poll("the press on the main window", || {
            let state = self.state()?;
            Ok((state.counts.buttons >= pressed && state.idle).then_some(()))
        })?;
        self.sent = self.state()?.counts;
        // Left without the keyboard, the dialog is soon hidden and shown anew.
        session::poll("the dialog shown anew", || Ok((self.dialog_window()?.id != shown).then_some(())))
    }

    // ---- Edit Colors.

    /// Chooses the basic colour in column `col`, row 1, and OK.
    fn pick(&mut self, col: i32) -> Result<(), String> {
        self.click_basic(col, 1)?;
        self.close_with(IDOK, 0)
    }

    /// Moves to swatch `i` and sends `button`, down or up, without waiting.
    fn on_swatch(&mut self, i: usize, button: Button, downs: &[bool]) -> Result<(), String> {
        let at = tools::centre(tools::rect(&self.layout()?["swatches"][i])?)?;
        self.move_to(at)?;
        tools::on_target(self.s, &mut self.app, self.pointer)?;
        for &down in downs {
            self.sent.buttons += 1;
            self.s.button(button, down)?;
        }
        Ok(())
    }

    /// A stroke drawn with `button` along row `y` has `colour` in the saved
    /// picture: the screen would not do, since sway smooths an X11 program's
    /// enlarged one.
    fn draws(&mut self, what: &str, button: Button, y: i32, colour: u32) -> Result<(), String> {
        self.drag(button, (20, y), (80, y), None)?;
        self.park()?;
        let picture = self.saved(&format!("draws-{y}.png"))?;
        let got = picture.pixels[(y as u32 * picture.width + 50) as usize] & 0x00FF_FFFF;
        self.expect(got == colour & 0x00FF_FFFF, &format!("{what}: the stroke is {got:06X}, not {colour:06X}"));
        Ok(())
    }

    fn colours(&mut self) -> Result<(), String> {
        self.pencil()?;
        self.opened("edit-colors")?;
        self.pick(2)?;
        self.draws("Edit Colors from the menu", Button::Left, 20, PICKED)?;

        // BASIC's row 1: column 1 yellow, column 4 cyan.
        for (swatch, button, col, colour, y) in
            [(3, Button::Left, 1, 0x00FF_FF00, 40), (5, Button::Right, 4, 0x0000_FFFF, 60)]
        {
            let what = format!("swatch {swatch} pressed twice, {button:?}");
            let rect = self.layout()?["swatches"][swatch].clone();
            let before = self.pixels(&rect)?;
            // The second press opens the dialog, which is there before the
            // button comes up, as under a hand.
            self.on_swatch(swatch, button, &[true, false, true])?;
            if !self.dialog_count(&what, 1)? {
                continue;
            }
            // The program lets that release go by uncounted.
            self.s.button(button, false)?;
            self.pick(col)?;
            self.park()?;
            let after = self.pixels(&rect)?;
            self.expect(after != before, &format!("{what}: the swatch changes"));
            self.draws(&what, button, y, colour)?;
        }

        self.on_swatch(6, Button::Left, &[true, false])?;
        self.on_swatch(7, Button::Left, &[true, false])?;
        self.wait()?;
        let open = self.dialogs()?.len();
        self.expect(open == 0, "presses on two swatches open nothing");
        Ok(())
    }

    // ---- Message boxes and crash recovery.

    /// Ctrl+I: a change to save, the same in the direct editor.
    fn change(&mut self) -> Result<(), String> {
        let before = self.view()?;
        self.tap(input::CTRL, KEY_I)?;
        self.view_becomes("Ctrl+I changes the picture", &before, false).map(drop)
    }

    /// Asks to close, and lets the box show.
    fn ask_to_close(&mut self) -> Result<(), String> {
        self.say("answer show")?;
        self.verb_command("exit")?;
        self.dialog_count("closing with changes asks", 1).map(drop)
    }

    /// Clicks button `id` of the box, which ends the program.
    fn click_to_end(&mut self, id: u32) -> Result<(), String> {
        let at = tools::centre(tools::rect(&self.control(id)?["rect"])?)?;
        self.aim()?;
        self.enter(at)?;
        self.s.button(Button::Left, true)?;
        self.s.button(Button::Left, false)?;
        session::poll("the program to end", || self.app.exited()).map(drop)
    }

    /// Cancel keeps the program, No closes it and writes nothing.
    fn close_without(&mut self) -> Result<(), String> {
        let file = self.s.dir().join("data").join("no.png");
        self.change()?;
        self.say(&format!("file {}", file.display()))?;
        self.ask_to_close()?;
        self.close_with(CANCEL, 0)?;
        let alive = self.app.exited()?.is_none();
        self.expect(alive && !file.exists(), "Cancel keeps the program, nothing saved");
        self.ask_to_close()?;
        self.click_to_end(NO)?;
        self.expect(!file.exists(), "No saves nothing");
        Ok(())
    }

    /// Yes saves what is there.
    fn close_saving(&mut self) -> Result<(), String> {
        let file = self.s.dir().join("data").join("yes.png");
        self.change()?;
        self.say(&format!("file {}", file.display()))?;
        self.ask_to_close()?;
        self.click_to_end(YES)?;
        let saved = tools::read_png(&std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?)?;
        let mut editor = tools::editor(Document::new(400, 300, 0xFFFF_FFFF), true);
        let _ = editor.invert_colors();
        if let Some(how) = tools::difference(&saved, &tools::as_saved(Picture::of(editor.doc()))) {
            self.fail(&format!("Yes saved a wrong picture: {how}"));
        }
        Ok(())
    }

    fn replace_and_recovery(&mut self) -> Result<(), String> {
        let data = self.s.dir().join("data");
        let kept = data.join("keep.png");
        tools::write_png(&kept, &seed())?;
        let old = std::fs::read(&kept).map_err(|e| e.to_string())?;
        self.change()?;
        // The name without `.png`: the program adds it, and has to ask.
        self.say(&format!("file {}", data.join("keep").display()))?;
        self.say("answer show")?;
        self.verb_command("save-as")?;
        self.dialog_count("saving over a file asks", 1)?;
        let focused = self.control(NO)?["focus"] == 1;
        self.expect(focused, "the replace question starts on No");
        self.tap_closing(KEY_ENTER)?;
        self.dialog_count("Enter on the replace question", 0)?;
        self.wait()?;
        self.expect(std::fs::read(&kept).map_err(|e| e.to_string())? == old, "Enter keeps the old file");

        // The copy is written while a dialog is open that has not even the
        // keyboard.
        self.opened("attributes")?;
        self.s.sway(&format!("[con_id={}] focus", self.window))?;
        session::poll("a recovery copy under a dialog", || {
            let copy = std::fs::read_dir(data.join("recovery"))
                .is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "png")));
            Ok(copy.then_some(()))
        })?;
        self.dialog_count("the dialog is still open", 1)?;
        self.click_control(CANCEL)?;
        self.dialog_count("Cancel", 0).map(drop)
    }

    // ---- The Text toolbar.

    /// Types `text` into the box of both.
    fn write(&mut self, editor: &mut Editor, text: &str) -> Result<(), String> {
        self.type_text(text)?;
        for c in text.chars() {
            let _ = editor.text_input(c.encode_utf8(&mut [0; 4]));
        }
        Ok(())
    }

    /// Replaces what the toolbar's field `id` holds, and Enter.
    fn type_in_toolbar(&mut self, id: u32, text: &str) -> Result<(), String> {
        // Near the field's left end: `click` moves a pixel on under X11, and
        // the size's arrow begins near its middle.
        let field = self.tool_control("fonts", id)?;
        self.click(((field.x + field.h / 3) as u32, (field.y + field.h / 2) as u32))?;
        self.tap(input::CTRL, KEY_A)?;
        self.type_text(text)?;
        self.tap(0, KEY_ENTER)
    }

    fn text_toolbar(&mut self) -> Result<(), String> {
        let mut editor = tools::editor(Document::new(400, 300, 0xFFFF_FFFF), true);
        let mut font = editor.font().clone();
        let cases: &[&str] = if self.s.wine {
            &["size", "bold", "vertical"]
        } else {
            &["family by list", "family by typing", "size", "bold", "vertical"]
        };
        self.tool(ToolId::Text)?;
        let _ = editor.select_tool(ToolId::Text);
        for &case in cases {
            self.drag(Button::Left, (20, 110), (380, 290), Some(&mut editor))?;
            self.tool_opens("fonts", true)?;
            match case {
                "family by list" => {
                    let rows = self.open_family_list()?;
                    let others = rows.iter().filter(|r| r.0 != font.family);
                    let (name, at) = others
                        .clone()
                        .find(|r| r.0.contains("Serif"))
                        .or_else(|| others.clone().next())
                        .cloned()
                        .ok_or("the list has no other family")?;
                    self.click_popup(at)?;
                    font.family = name;
                }
                "family by typing" => {
                    self.type_in_toolbar(FAMILY, "Liberation Sans")?;
                    font.family = "Liberation Sans".into();
                }
                "size" => {
                    self.type_in_toolbar(SIZE, "24")?;
                    font.size_pt = 24;
                }
                "bold" => {
                    self.click_tool("fonts", BOLD)?;
                    font.bold = true;
                }
                _ => {
                    self.click_tool("fonts", VERTICAL)?;
                    font.vertical = true;
                }
            }
            let _ = editor.set_font(font.clone());
            self.write(&mut editor, "Hello, world")?;
            // A press beside the box puts the text down.
            self.drag(Button::Left, (390, 20), (390, 20), Some(&mut editor))?;
            self.tool_opens("fonts", false)?;
            self.same(case, &mut editor)?;
        }

        // A letter typed right after a box is dragged out. The pause is what
        // the check is about: a hand is not quicker.
        self.drag(Button::Left, (20, 110), (380, 290), Some(&mut editor))?;
        std::thread::sleep(Duration::from_millis(80));
        self.write(&mut editor, "a")?;
        self.drag(Button::Left, (390, 20), (390, 20), Some(&mut editor))?;
        self.same("a letter typed 80 ms after the drag", &mut editor)
    }

    // ---- History, the thumbnail and fullscreen.

    /// Closes the tool window `key` with its caption's button.
    fn close_tool(&mut self, key: &str) -> Result<(), String> {
        let window = self.tool_window(key)?.ok_or_else(|| format!("no {key} window"))?;
        let at = tools::rect(&window["rect"])?;
        let s = self.layout()?["scale"].as_i64().unwrap_or(1) as i32;
        self.click(((at.x + at.w - 12 * s) as u32, (at.y + 11 * s) as u32))?;
        self.tool_opens(key, false)
    }

    /// Drags the tool window `key` by its caption to the window's right edge,
    /// clear of the picture's left part.
    fn move_aside(&mut self, key: &str) -> Result<(), String> {
        let layout = self.layout()?;
        let s = layout["scale"].as_i64().unwrap_or(1) as i32;
        let width = layout["window"][0].as_i64().unwrap_or(0) as i32;
        let at = tools::rect(&self.tool_window(key)?.ok_or_else(|| format!("no {key} window"))?["rect"])?;
        let grip = (at.x + 40 * s, at.y + 10 * s);
        let want = width - at.w - 8 * s;
        self.move_to((grip.0 as u32, grip.1 as u32))?;
        self.button(true)?;
        self.move_to(((grip.0 + want - at.x) as u32, grip.1 as u32))?;
        self.button(false)?;
        self.until(&format!("the {key} window is dragged aside"), |r| {
            let moved = r.tool_window(key)?.ok_or("it has gone")?["rect"].clone();
            Ok((tools::rect(&moved)?.x - want).abs() <= s)
        })
        .map(drop)
    }

    fn history_and_thumbnail(&mut self) -> Result<(), String> {
        self.pencil()?;
        self.park()?;
        // The part of the canvas that no tool window covers.
        let corner = self.on_canvas((0, 0))?;
        let part = serde_json::json!([corner.0, corner.1, 70, 80]);
        let blank = self.pixels(&part)?;
        self.drag(Button::Left, (10, 10), (60, 30), None)?;
        self.drag(Button::Left, (10, 40), (60, 60), None)?;
        self.park()?;
        let both = self.pixels(&part)?;
        self.expect(both != blank, "two strokes show");

        self.verb_command("history")?;
        self.tool_opens("history", true)?;
        self.move_aside("history")?;
        let list = self.tool_control("history", LIST)?;
        let s = self.layout()?["scale"].as_i64().unwrap_or(1) as i32;
        // A line of the list is 20 pixels at 100%.
        let line = |i: i32| ((list.x + 30 * s) as u32, (list.y + (10 + 20 * i) * s) as u32);
        self.click(line(0))?;
        self.until("History's first line: the blank picture", |r| Ok(r.pixels(&part)? == blank))?;
        self.click(line(2))?;
        self.until("History's last line: both strokes", |r| Ok(r.pixels(&part)? == both))?;
        self.close_tool("history")?;

        self.verb_command("show-thumbnail")?;
        self.tool_opens("thumbnail", true)?;
        self.move_aside("thumbnail")?;
        let at = self.tool_window("thumbnail")?.ok_or("no thumbnail")?["rect"].clone();
        let before = self.pixels(&at)?;
        self.drag(Button::Left, (10, 70), (60, 90), None)?;
        self.park()?;
        self.until("the thumbnail follows a stroke", |r| Ok(r.pixels(&at)? != before))?;
        self.close_tool("thumbnail")
    }

    fn fullscreen_paint(&mut self) -> Result<(), String> {
        let before = self.layout()?;
        for round in ["F11", "F11 again"] {
            self.tap(0, KEY_F11)?;
            self.until(&format!("{round}: fullscreen, no caption"), |r| {
                Ok(r.state()?.fullscreen && r.layout()?["close"][2] == 0)
            })?;
            self.tap(0, KEY_F11)?;
            self.until(&format!("{round}: back to the same layout"), |r| {
                Ok(!r.state()?.fullscreen && r.layout()? == before)
            })?;
        }
        Ok(())
    }

    /// Fullscreen Image's zoom and scroll, `null` when it does not show.
    fn bitmap(&mut self) -> Result<Value, String> {
        let line = self.app.verb("state")?;
        let state: Value = serde_json::from_str(&line).map_err(|e| format!("state: {e}: {line}"))?;
        Ok(state["bitmap"].clone())
    }

    fn bitmap_changes(&mut self, what: &str, from: &Value) -> Result<Value, String> {
        self.until(&format!("Fullscreen Image: {what}"), |r| {
            let now = r.bitmap()?;
            Ok(now != *from && !now.is_null())
        })?;
        self.bitmap()
    }

    /// A drag by (-100, -60) pixels with `button`.
    fn pan(&mut self, button: Button) -> Result<(), String> {
        self.move_to((800, 500))?;
        tools::on_target(self.s, &mut self.app, self.pointer)?;
        self.sent.buttons += 1;
        self.s.button(button, true)?;
        self.move_to((700, 440))?;
        self.sent.buttons += 1;
        self.s.button(button, false)
    }

    /// One notch of the wheel. SDL throws away the first XInput2 scroll of
    /// each direction after the pointer enters a window, as the base of the
    /// next, so under X11 one goes ahead.
    fn turn(&mut self, x: i32, y: i32) -> Result<(), String> {
        if self.s.backend == Backend::X11 && !self.s.wine {
            self.s.wheel(x, y)?;
        }
        self.sent.wheels += 1;
        self.s.wheel(x, y)?;
        self.wait().map(drop)
    }

    fn fullscreen_image(&mut self) -> Result<(), String> {
        let path = "&View>Fullscreen &Image";
        self.park()?;
        let before = self.view()?;
        for leave in ["a key", "a click"] {
            self.choose(path, How::Mouse)?;
            self.until("Fullscreen Image shows", |r| Ok(!r.bitmap()?.is_null() && !r.state()?.menus))?;
            let mut at = self.bitmap()?;
            // The menu's window has gone and the screen's is new to the
            // pointer.
            self.pointer = None;
            self.move_to((800, 500))?;
            self.turn(0, 1)?;
            at = self.bitmap_changes("the wheel scrolls", &at)?;
            self.turn(1, 0)?;
            at = self.bitmap_changes("the wheel scrolls sideways", &at)?;
            self.pan(Button::Middle)?;
            at = self.bitmap_changes("a middle drag pans", &at)?;
            self.sent.keys += 1;
            self.s.key(KEY_SPACE, true)?;
            self.pan(Button::Left)?;
            self.sent.keys += 1;
            self.s.key(KEY_SPACE, false)?;
            at = self.bitmap_changes("Space and a left drag pan", &at)?;
            self.tap(input::CTRL, KEY_EQUALS)?;
            self.bitmap_changes("Ctrl+= zooms", &at)?;
            if leave == "a key" {
                self.tap(0, KEY_A)?;
            } else {
                self.button(true)?;
                self.button(false)?;
            }
            self.until(&format!("Fullscreen Image: {leave} leaves"), |r| Ok(r.bitmap()?.is_null()))?;
            self.park()?;
            self.view_becomes(&format!("Fullscreen Image left by {leave}: as before"), &before, true)?;
        }
        Ok(())
    }
}

/// A part that is one program, on the file [`seed`] writes or on a blank
/// picture of `size`.
fn one(
    session: &mut Session,
    exe: &Path,
    (tag, out): (&str, Option<&Path>),
    (settings, size): (&str, Option<&str>),
    checks: fn(&mut Run) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let file = seed_file(session)?;
    let file = file.to_string_lossy();
    let args: &[&str] = match size {
        Some(size) => &["--size", size],
        None => &[&file],
    };
    let mut run = program(session, exe, settings, args, tag, out)?;
    let result = checks(&mut run);
    finish(run, result)
}

/// All the parts in one session; a line for each.
pub fn run(exe: &Path, backend: Backend, scale: f64, wine: bool, out: Option<&Path>) -> (bool, String) {
    let toolbar = SETTINGS.replace("text-toolbar=0", "text-toolbar=1");
    let blank = (SETTINGS, Some("400x300"));
    let mut report = String::new();
    if wine {
        report += &format!(
            "{backend:?} at {scale}: the toolbar's family is not compared under Wine, \
             whose fonts the direct run does not have\n"
        );
        report += &format!(
            "{backend:?} at {scale}: no press on the main window under a dialog under Wine, \
             which hears none\n"
        );
    }
    let mut checks: Vec<Check> = vec![
        ("looks", Box::new(move |s, tag| looks(s, exe, &tag, out))),
        ("effects", Box::new(move |s, tag| one(s, exe, (&tag, out), (SETTINGS, None), |r| r.effects()))),
        ("refusals", Box::new(move |s, tag| one(s, exe, (&tag, out), (SETTINGS, None), |r| r.refusals()))),
        ("colours", Box::new(move |s, tag| one(s, exe, (&tag, out), blank, |r| r.colours()))),
        ("close without", Box::new(move |s, tag| one(s, exe, (&tag, out), blank, |r| r.close_without()))),
        ("close saving", Box::new(move |s, tag| one(s, exe, (&tag, out), blank, |r| r.close_saving()))),
        ("replace, recovery", Box::new(move |s, tag| one(s, exe, (&tag, out), blank, |r| r.replace_and_recovery()))),
    ];
    checks.push((
        "text",
        Box::new(move |s, tag| one(s, exe, (&tag, out), (&toolbar, Some("400x300")), |r| r.text_toolbar())),
    ));
    checks.push((
        "history, thumbnail",
        Box::new(move |s, tag| one(s, exe, (&tag, out), blank, |r| r.history_and_thumbnail())),
    ));
    checks
        .push(("fullscreen paint", Box::new(move |s, tag| one(s, exe, (&tag, out), blank, |r| r.fullscreen_paint()))));
    checks.push((
        "fullscreen image",
        Box::new(move |s, tag| one(s, exe, (&tag, out), (SETTINGS, Some("2500x1500")), |r| r.fullscreen_image())),
    ));
    run_checks(backend, scale, wine, report, checks)
}
