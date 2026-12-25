//! `menus`: every menu in the three themes, every command by mouse and by
//! keyboard, and the menu loop, in the program's own window.
//!
//! What an effect is checked against is what `layout` and `state` say, and the
//! picture only for what they cannot say. A check waits for its condition, so
//! that a slow machine is not a failure; the failures are collected and the
//! run goes on. A new menu item fails the run until [`COMMANDS`] has it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use paint_core::editor::ToolId;
use serde_json::Value;

pub mod dialogs;

use dialogs::{IDOK, ZOOM_400};

use crate::input::{self, Button, key_for};
use crate::session::{self, Backend, Program, Session};
use crate::tools::{self, Counts, Picture, State};

/// Every command, in the order the menus have them: the labels on the way to
/// it, `&` before each mnemonic (`commands.rs`'s).
const COMMANDS: &[&str] = &[
    "&File>&New",
    "&File>&Open...",
    "&File>&Save",
    "&File>Save &As...",
    "&File>E&xit",
    "&Edit>&Undo",
    "&Edit>&Repeat",
    "&Edit>&History",
    "&Edit>Cu&t",
    "&Edit>&Copy",
    "&Edit>&Paste",
    "&Edit>C&lear Selection",
    "&Edit>Select &All",
    "&Edit>C&opy To...",
    "&Edit>Paste &From...",
    "&View>&Tool Box",
    "&View>&Color Box",
    "&View>Color Bo&x in Tool Box",
    "&View>&Status Bar",
    "&View>T&ext Toolbar",
    "&View>&Zoom>&Normal Size",
    "&View>&Zoom>&Large Size",
    "&View>&Zoom>Zoom To &Window",
    "&View>&Zoom>C&ustom...",
    "&View>&Zoom>Show &Grid",
    "&View>&Zoom>Show T&humbnail",
    "&View>Fullscreen &Image",
    "&View>&Fullscreen Paint",
    "&Image>&Flip/Rotate...",
    "&Image>&Stretch/Skew...",
    "&Image>&Invert Colors",
    "&Image>&Attributes...",
    "&Image>&Clear Image",
    "&Image>&Draw Opaque",
    "&Colors>&Edit Colors...",
    "&Colors>&Get Colors...",
    "&Colors>&Save Colors...",
    "&Colors>&Blend Transparency",
    "E&xtras>&Themes>&Classic Light",
    "E&xtras>&Themes>Classic &Dark",
    "E&xtras>&Themes>&Occult",
    "E&xtras>&Themes>&Blank Image in Theme Color",
    "E&xtras>A&bout paintSimple",
];

/// Greyed until the clipboard and the palette files are there.
const GREYED: &[&str] = &[
    "&Edit>Cu&t",
    "&Edit>&Copy",
    "&Edit>&Paste",
    "&Edit>C&opy To...",
    "&Edit>Paste &From...",
    "&Colors>&Get Colors...",
    "&Colors>&Save Colors...",
];

/// The order the commands are chosen in, each finding what the ones before
/// left: a stroke to undo, a selection to clear, 400% for the grid. A toggle
/// comes twice; History, whose window stays over the canvas, and Exit last.
const ORDER: &[&str] = &[
    "&Edit>&Undo",
    "&Edit>&Repeat",
    "&Edit>Cu&t",
    "&Edit>&Copy",
    "&Edit>&Paste",
    "&Edit>C&opy To...",
    "&Edit>Paste &From...",
    "&Edit>C&lear Selection",
    "&Edit>Select &All",
    "&Edit>C&lear Selection",
    "&Image>&Invert Colors",
    "&Image>&Invert Colors",
    "&Image>&Clear Image",
    "&Image>&Draw Opaque",
    "&Image>&Draw Opaque",
    "&Colors>&Blend Transparency",
    "&Colors>&Blend Transparency",
    "&Colors>&Get Colors...",
    "&Colors>&Save Colors...",
    "&Colors>&Edit Colors...",
    "&View>&Tool Box",
    "&View>&Tool Box",
    "&View>&Color Box",
    "&View>&Color Box",
    "&View>Color Bo&x in Tool Box",
    "&View>Color Bo&x in Tool Box",
    "&View>&Status Bar",
    "&View>&Status Bar",
    "&View>T&ext Toolbar",
    "&View>T&ext Toolbar",
    "&View>&Zoom>Show &Grid",
    "&View>&Zoom>&Large Size",
    "&View>&Zoom>Show &Grid",
    "&View>&Zoom>Show &Grid",
    "&View>&Zoom>&Normal Size",
    "&View>&Zoom>&Large Size",
    "&View>&Zoom>Zoom To &Window",
    "&View>&Zoom>&Normal Size",
    "&View>&Zoom>C&ustom...",
    "&View>&Zoom>Show T&humbnail",
    "&View>&Zoom>Show T&humbnail",
    "&View>Fullscreen &Image",
    "&View>&Fullscreen Paint",
    "&Image>&Flip/Rotate...",
    "&Image>&Stretch/Skew...",
    "&Image>&Attributes...",
    "E&xtras>&Themes>Classic &Dark",
    "E&xtras>&Themes>&Occult",
    "E&xtras>&Themes>&Classic Light",
    "E&xtras>&Themes>&Blank Image in Theme Color",
    "E&xtras>&Themes>&Blank Image in Theme Color",
    "E&xtras>A&bout paintSimple",
    "&File>Save &As...",
    "&File>&Save",
    "&File>&New",
    "&File>&Open...",
    "&Edit>&History",
    "&File>E&xit",
];

const TITLES: [&str; 6] = ["&File", "&Edit", "&View", "&Image", "&Colors", "E&xtras"];
/// The themes: the mnemonic in Extras > Themes and the name in `shared.rs`.
const THEMES: [(char, &str); 3] = [('c', "CLASSIC_LIGHT"), ('d', "CLASSIC_DARK"), ('o', "OCCULT")];
/// The program's own colours, read from it, so that a change there is followed.
const SHARED: &str = include_str!("../../../crates/app/src/shared.rs");
/// `ui.rs`'s.
const SUBMENU_DELAY: Duration = Duration::from_millis(400);
/// How long a condition may take on a busy machine.
const PATIENCE: Duration = Duration::from_secs(10);

/// Classic light, the bundled font and the colour box across the foot.
const SETTINGS: &str = "theme=classic-light\nfont=Liberation Sans\ncolor-box-in-tool-box=0\n";

const KEY_ESC: u32 = 1;
const KEY_T: u32 = 20;
const KEY_Z: u32 = 44;
const KEY_ENTER: u32 = 28;
const KEY_F10: u32 = 68;
const KEY_UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;
const KEY_DOWN: u32 = 108;

/// A label as `layout` gives it.
fn shown(label: &str) -> String {
    label.replace('&', "")
}

/// The key that is a label's mnemonic.
fn mnemonic(label: &str) -> Option<u32> {
    let c = label.split_once('&')?.1.chars().next()?;
    Some(key_for(c.to_ascii_lowercase())?.0)
}

/// The labels of the menu that the labels `under` lead to, as [`COMMANDS`] has
/// them, each once.
fn labels(under: &[&str]) -> Vec<&'static str> {
    let mut out: Vec<&str> = Vec::new();
    for path in COMMANDS {
        let parts: Vec<&str> = path.split('>').collect();
        if parts.len() > under.len() && parts[..under.len()] == *under && !out.contains(&parts[under.len()]) {
            out.push(parts[under.len()]);
        }
    }
    out
}

/// What the program must have counted of `sent`: when a key opens or closes a
/// dialog, its release may go to the window that is not there, and that one
/// alone may be missing.
fn due(mut sent: Counts, switching: bool) -> Counts {
    if switching {
        sent.keys = sent.keys.saturating_sub(1);
    }
    sent
}

/// The Menu colour of the theme `name` in `shared.rs`.
fn menu_colour(name: &str) -> Option<[u8; 3]> {
    let theme = SHARED.split_once(&format!("const {name}: Theme"))?.1;
    let hex = theme.split_once(" menu: 0x")?.1.split_once(',')?.0.replace('_', "");
    let [_, r, g, b] = u32::from_str_radix(&hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

/// A row of an open menu.
struct Row {
    at: (u32, u32),
    label: String,
    enabled: bool,
    checked: bool,
    highlighted: bool,
}

fn rows(popup: &Value) -> Result<Vec<Row>, String> {
    let rows = popup.as_array().ok_or("layout: no menu")?;
    rows.iter()
        .map(|r| {
            Ok(Row {
                at: tools::centre(tools::rect(&r["rect"])?)?,
                label: r["label"].as_str().unwrap_or_default().to_owned(),
                enabled: r["enabled"] == 1,
                checked: r["checked"] == 1,
                highlighted: r["highlighted"] == 1,
            })
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Mouse,
    Keyboard,
}

struct Run<'a> {
    s: &'a mut Session,
    app: Program,
    /// sway's number for the program's window.
    window: u64,
    /// What the program must have counted.
    sent: Counts,
    /// The window pixel the pointer is on.
    pointer: Option<(u32, u32)>,
    /// A key that opens or closes a dialog is being sent: its release may be
    /// lost between the two windows.
    switching: bool,
    /// What this run is, for messages and pictures.
    tag: String,
    out: Option<&'a Path>,
    failed: Vec<String>,
}

impl Run<'_> {
    // ---- Talking.

    fn state(&mut self) -> Result<State, String> {
        tools::parse_state(&self.app.verb("state")?)
    }

    fn layout(&mut self) -> Result<Value, String> {
        let line = self.app.verb("layout")?;
        serde_json::from_str(&line).map_err(|e| format!("layout: {e}: {line}"))
    }

    /// Waits until the program has handled all that was sent and is idle.
    fn wait(&mut self) -> Result<State, String> {
        let start = Instant::now();
        loop {
            let state = self.state()?;
            if state.idle && state.counts.reached(due(self.sent, self.switching)) {
                self.sent = state.counts;
                return Ok(state);
            }
            if start.elapsed() > PATIENCE {
                return Err(format!("sent {:?}, the program counted {:?}", self.sent, state.counts));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn say(&mut self, verb: &str) -> Result<(), String> {
        match self.app.verb(verb)?.as_str() {
            "ok" => Ok(()),
            other => Err(format!("{verb}: {other}")),
        }
    }

    fn fail(&mut self, what: &str) {
        let what = format!("{}: {what}", self.tag);
        // A picture of what was there, if one is wanted.
        if let Some(out) = self.out
            && let Ok(image) = self.s.grab()
        {
            let name = format!("{}-failure-{}.png", self.tag.replace(' ', "-"), self.failed.len());
            let _ = tools::write_png(&out.join(name), &Picture::from_rgb(image.width, image.height, &image.rgb));
        }
        self.failed.push(what);
    }

    fn expect(&mut self, ok: bool, what: &str) {
        if !ok {
            self.fail(what);
        }
    }

    /// Waits for `ready`; records `what` as a failure if it does not come.
    fn until(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> Result<bool, String>) -> Result<bool, String> {
        self.wait()?;
        let start = Instant::now();
        while !ready(self)? {
            if start.elapsed() > PATIENCE {
                self.fail(what);
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(true)
    }

    /// Waits for `count` menus to be open, with the menus active or not.
    fn menus(&mut self, what: &str, active: bool, count: usize) -> Result<bool, String> {
        self.until(what, |r| {
            Ok(r.state()?.menus == active && r.layout()?["popups"].as_array().is_some_and(|p| p.len() == count))
        })
    }

    fn closed(&mut self, what: &str) -> Result<bool, String> {
        self.menus(&format!("{what}: the menus close"), false, 0)
    }

    // ---- Input.

    fn move_to(&mut self, to: (u32, u32)) -> Result<(), String> {
        let moves = tools::go(self.s, self.pointer, to)?;
        if moves > 0 {
            self.sent.moves += moves;
            self.pointer = Some(to);
            // Windows merges the moves a program has not fetched yet.
            if self.s.wine {
                self.wait()?;
            }
        }
        Ok(())
    }

    /// Moves onto `to` in an open menu.
    fn hover(&mut self, to: (u32, u32)) -> Result<(), String> {
        self.move_to(to)?;
        // Under sway, a menu of an X11 program takes the pointer only once it
        // has moved inside it.
        if self.s.backend == Backend::X11 {
            self.move_to((to.0 + 1, to.1))?;
        }
        Ok(())
    }

    fn button(&mut self, down: bool) -> Result<(), String> {
        if down {
            tools::on_target(self.s, &mut self.app, self.pointer)?;
        }
        self.sent.buttons += 1;
        self.s.button(Button::Left, down)
    }

    fn click(&mut self, at: (u32, u32)) -> Result<(), String> {
        self.hover(at)?;
        self.button(true)?;
        self.button(false)?;
        self.wait().map(drop)
    }

    /// Presses and releases a key that the program counts, with `mods` held.
    fn tap(&mut self, mods: u32, key: u32) -> Result<(), String> {
        self.s.set_mods(mods)?;
        self.s.tap(key)?;
        self.sent.keys += 2;
        self.s.set_mods(0)?;
        self.wait().map(drop)
    }

    fn alt(&mut self) -> Result<(), String> {
        self.s.set_mods(input::ALT)?;
        self.s.set_mods(0)
    }

    /// Puts the pointer on the empty end of the menu bar, where it changes
    /// nothing in a picture.
    fn park(&mut self) -> Result<(), String> {
        let bar = tools::rect(&self.layout()?["menu"])?;
        self.move_to(((bar.x + bar.w - 100) as u32, (bar.y + bar.h / 2) as u32))?;
        self.wait().map(drop)
    }

    fn title(&mut self, label: &str) -> Result<(u32, u32), String> {
        let i = TITLES.iter().position(|&t| t == label).ok_or_else(|| format!("no title {label}"))?;
        tools::centre(tools::rect(&self.layout()?["titles"][i])?)
    }

    /// The row `label` of the open menu at `level`.
    fn row(&mut self, level: usize, label: &str) -> Result<Row, String> {
        let layout = self.layout()?;
        let all = rows(&layout["popups"][level])?;
        let wanted = shown(label);
        all.into_iter().find(|r| r.label == wanted).ok_or_else(|| format!("menu {level} has no {wanted}"))
    }

    /// Opens the menus down to the one that holds `path`'s item.
    fn open(&mut self, path: &str, how: How) -> Result<(), String> {
        let parts: Vec<&str> = path.split('>').collect();
        let title = TITLES.iter().position(|&t| t == parts[0]).unwrap_or(0);
        let key = |label: &str| mnemonic(label).ok_or_else(|| format!("{label} has no mnemonic"));
        if how == How::Mouse {
            let at = self.title(parts[0])?;
            self.click(at)?;
        } else if title % 2 == 0 {
            // Half the titles open with Alt and the letter, half with a tap of
            // Alt and then the letter.
            self.tap(input::ALT, key(parts[0])?)?;
        } else {
            self.alt()?;
            self.tap(0, key(parts[0])?)?;
        }
        self.menus(&format!("{path}: {} opens", parts[0]), true, 1)?;
        for (level, label) in parts[1..parts.len() - 1].iter().enumerate() {
            if how == How::Mouse {
                // A press on a submenu's item opens it at once.
                let at = self.row(level, label)?.at;
                self.click(at)?;
            } else {
                self.tap(0, key(label)?)?;
            }
            self.menus(&format!("{path}: {label} opens"), true, level + 2)?;
        }
        Ok(())
    }

    /// Chooses `path`'s item.
    fn choose(&mut self, path: &str, how: How) -> Result<(), String> {
        self.open(path, how)?;
        let parts: Vec<&str> = path.split('>').collect();
        let label = parts[parts.len() - 1];
        if how == How::Mouse {
            let at = self.row(parts.len() - 2, label)?.at;
            self.click(at)?;
        } else {
            self.tap(0, mnemonic(label).ok_or_else(|| format!("{label} has no mnemonic"))?)?;
        }
        Ok(())
    }

    /// Chooses an item that runs: the menus close.
    fn run_item(&mut self, path: &str, how: How) -> Result<(), String> {
        self.choose(path, how)?;
        self.closed(path)?;
        self.park()
    }

    /// Chooses a greyed item: nothing but its highlight happens.
    fn greyed(&mut self, path: &str, how: How) -> Result<(), String> {
        let before = self.untouched()?;
        self.choose(path, how)?;
        let parts: Vec<&str> = path.split('>').collect();
        let row = self.row(parts.len() - 2, parts[parts.len() - 1])?;
        self.expect(!row.enabled && row.highlighted, &format!("{path}: greyed and highlighted"));
        self.menus(&format!("{path}: the menus stay open"), true, parts.len() - 1)?;
        self.alt()?;
        self.closed(path)?;
        self.park()?;
        let after = self.untouched()?;
        self.expect(after == before, &format!("{path}: greyed, it changes nothing"));
        Ok(())
    }

    /// The item's row as its menu shows it, the menu closed again.
    fn peek(&mut self, path: &str) -> Result<Row, String> {
        self.open(path, How::Mouse)?;
        let parts: Vec<&str> = path.split('>').collect();
        let row = self.row(parts.len() - 2, parts[parts.len() - 1])?;
        self.alt()?;
        self.closed(path)?;
        self.park()?;
        Ok(row)
    }

    // ---- Pictures.

    /// The pixels of the window's rectangle `r`, once they stay.
    fn pixels(&mut self, r: &Value) -> Result<Vec<u8>, String> {
        let r = tools::rect(r)?;
        self.wait()?;
        let image = self.s.settled()?;
        let (x0, y0) = self.s.in_grab((r.x as u32, r.y as u32));
        let (x1, y1) = self.s.in_grab(((r.x + r.w) as u32, (r.y + r.h) as u32));
        let mut out = Vec::new();
        for y in y0..y1.min(image.height) {
            for x in x0..x1.min(image.width) {
                out.extend(image.at((x, y)));
            }
        }
        Ok(out)
    }

    fn view(&mut self) -> Result<Vec<u8>, String> {
        let layout = self.layout()?;
        self.pixels(&layout["view"])
    }

    /// The window's parts and its picture, to see that nothing changed.
    fn untouched(&mut self) -> Result<(Value, Vec<u8>), String> {
        let layout = self.layout()?;
        let size = &layout["window"];
        let all = serde_json::json!([0, 0, size[0], size[1]]);
        let pixels = self.pixels(&all)?;
        Ok((layout, pixels))
    }

    /// Waits for the view's picture to be `want`, or for `same` false to differ.
    fn view_becomes(&mut self, what: &str, want: &[u8], same: bool) -> Result<bool, String> {
        self.until(what, |r| Ok((r.view()? == want) == same))
    }

    fn keep(&mut self, name: &str) -> Result<(), String> {
        if let Some(out) = self.out {
            let image = self.s.settled()?;
            let path = out.join(format!("{}-{name}.png", self.tag.replace(' ', "-")));
            tools::write_png(&path, &Picture::from_rgb(image.width, image.height, &image.rgb))?;
        }
        Ok(())
    }

    /// The menu bar's colour right of the titles.
    fn bar_colour(&mut self) -> Result<[u8; 3], String> {
        let bar = tools::rect(&self.layout()?["menu"])?;
        let at = self.s.in_grab(((bar.x + bar.w - 20) as u32, (bar.y + bar.h / 2) as u32));
        Ok(self.s.grab()?.at(at))
    }

    fn theme_shows(&mut self, what: &str, name: &str) -> Result<(), String> {
        let want = menu_colour(name).ok_or_else(|| format!("shared.rs has no Menu colour of {name}"))?;
        self.until(&format!("{what}: the menu bar is {name}'s {want:?}"), |r| Ok(r.bar_colour()? == want)).map(drop)
    }

    // ---- The canvas.

    /// A pixel of the window at `(x, y)` pixels from the picture's corner.
    fn on_canvas(&mut self, (x, y): (i32, i32)) -> Result<(u32, u32), String> {
        let canvas = tools::rect(&self.layout()?["canvas"])?;
        Ok(((canvas.x + x) as u32, (canvas.y + y) as u32))
    }

    fn pencil(&mut self) -> Result<(), String> {
        let tool = ToolId::ALL.iter().position(|&t| t == ToolId::Pencil).unwrap_or(0);
        let at = tools::centre(tools::rect(&self.layout()?["tools"][tool])?)?;
        self.click(at)
    }

    /// Draws a stroke that stays off the picture's middle.
    fn stroke(&mut self) -> Result<(), String> {
        self.pencil()?;
        self.park()?;
        let before = self.view()?;
        let from = self.on_canvas((20, 20))?;
        let to = self.on_canvas((120, 60))?;
        self.move_to(from)?;
        self.button(true)?;
        self.move_to(to)?;
        self.button(false)?;
        self.park()?;
        self.view_becomes("a stroke shows", &before, false).map(drop)
    }

    // ---- What each command does.

    fn command(&mut self, path: &str, how: How, marks: &mut Marks) -> Result<(), String> {
        if GREYED.contains(&path) {
            return self.greyed(path, how);
        }
        let name = path.rsplit('>').next().map(shown).unwrap_or_default();
        match name.as_str() {
            "Undo" => {
                self.greyed(path, how)?;
                self.stroke()?;
                marks.stroke = self.view()?;
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: the canvas is blank again"), &marks.blank, true)?;
            }
            "Repeat" => {
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: the stroke is back"), &marks.stroke, true)?;
                self.greyed(path, how)?;
            }
            "Clear Selection" if !marks.selected => {
                self.greyed(path, how)?;
            }
            "Clear Selection" => {
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: the canvas is blank"), &marks.blank, true)?;
                marks.selected = false;
                self.pencil()?;
                self.park()?;
            }
            "Select All" => {
                let before = self.view()?;
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: the selection shows"), &before, false)?;
                marks.selected = true;
            }
            "History" => {
                let before = self.view()?;
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: its window shows over the canvas"), &before, false)?;
            }
            "Invert Colors" => {
                // Chosen twice, so that the strokes after it show: white turns
                // black and black turns white.
                let middle = self.on_canvas((200, 150))?;
                let at = self.s.in_grab(middle);
                let want = self.s.grab()?.at(at).map(|c| 255 - c);
                self.run_item(path, how)?;
                self.until(&format!("{path}: the middle turns {want:?}"), |r| Ok(r.s.grab()?.at(at) == want))?;
            }
            "Clear Image" => {
                self.stroke()?;
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: the canvas is blank"), &marks.blank, true)?;
            }
            "Draw Opaque" | "Blend Transparency" | "Blank Image in Theme Color" | "Text Toolbar" | "Show Thumbnail" => {
                let before = self.peek(path)?.checked;
                self.run_item(path, how)?;
                let after = self.peek(path)?.checked;
                self.expect(after != before, &format!("{path}: its check mark changes"));
            }
            "Tool Box" | "Color Box" | "Status Bar" => {
                let part = match name.as_str() {
                    "Tool Box" => "toolbox",
                    "Color Box" => "colorbox",
                    _ => "status",
                };
                let there = |layout: &Value| tools::rect(&layout[part]).map(|r| r.w > 0 && r.h > 0);
                let before = there(&self.layout()?)?;
                self.run_item(path, how)?;
                self.until(&format!("{path}: the part comes or goes"), |r| Ok(there(&r.layout()?)? != before))?;
                let checked = self.peek(path)?.checked;
                self.expect(checked != before, &format!("{path}: its check mark follows"));
            }
            "Color Box in Tool Box" => {
                let before = self.layout()?["colorbox"].clone();
                self.run_item(path, how)?;
                self.until(&format!("{path}: the colour box moves"), |r| Ok(r.layout()?["colorbox"] != before))?;
            }
            "Normal Size" | "Large Size" => {
                let want = if name == "Normal Size" { 100 } else { 400 };
                self.run_item(path, how)?;
                self.until(&format!("{path}: the zoom is {want}%"), |r| Ok(r.state()?.zoom == want))?;
            }
            "Zoom To Window" => {
                let before = self.state()?.zoom;
                self.run_item(path, how)?;
                self.until(&format!("{path}: the whole picture is in view"), |r| {
                    let layout = r.layout()?;
                    let (canvas, view) = (tools::rect(&layout["canvas"])?, tools::rect(&layout["view"])?);
                    let inside = canvas.x >= view.x
                        && canvas.y >= view.y
                        && canvas.x + canvas.w <= view.x + view.w
                        && canvas.y + canvas.h <= view.y + view.h;
                    Ok(r.state()?.zoom != before && inside)
                })?;
            }
            "Show Grid" => {
                if self.state()?.zoom < 400 {
                    return self.greyed(path, how);
                }
                let before = self.view()?;
                let checked = self.peek(path)?.checked;
                self.run_item(path, how)?;
                self.view_becomes(&format!("{path}: the canvas changes"), &before, false)?;
                let after = self.peek(path)?.checked;
                self.expect(after != checked, &format!("{path}: its check mark changes"));
            }
            "Classic Dark" | "Occult" | "Classic Light" => {
                let theme = match name.as_str() {
                    "Classic Light" => THEMES[0].1,
                    "Classic Dark" => THEMES[1].1,
                    _ => THEMES[2].1,
                };
                self.run_item(path, how)?;
                self.theme_shows(path, theme)?;
                let checked = self.peek(path)?.checked;
                self.expect(checked, &format!("{path}: it has the dot"));
            }
            "Save As..." => {
                self.stroke()?;
                marks.stroke = self.view()?;
                let file = self.s.dir().join("data").join("saved.png");
                self.say(&format!("file {}", file.display()))?;
                self.run_item(path, how)?;
                self.until(&format!("{path}: saved.png is written and named"), |r| {
                    Ok(file.exists() && r.state()?.title.starts_with("saved.png"))
                })?;
            }
            "Save" => {
                let file = self.s.dir().join("data").join("saved.png");
                std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                self.run_item(path, how)?;
                self.until(&format!("{path}: the file is written again"), |_| Ok(file.exists()))?;
            }
            "New" => {
                self.run_item(path, how)?;
                self.until(&format!("{path}: a new picture"), |r| {
                    Ok(!r.state()?.title.starts_with("saved.png") && r.view()? == marks.blank)
                })?;
            }
            "Open..." => {
                let file = self.s.dir().join("data").join("saved.png");
                self.say(&format!("file {}", file.display()))?;
                self.run_item(path, how)?;
                self.until(&format!("{path}: saved.png is open"), |r| {
                    Ok(r.state()?.title.starts_with("saved.png") && r.view()? == marks.stroke)
                })?;
            }
            "Custom..." => {
                self.open_dialog(path, how)?;
                if how == How::Mouse {
                    self.click_control(ZOOM_400)?;
                    self.click_control(IDOK)?;
                } else {
                    self.tap(0, key_for('4').map_or(0, |k| k.0))?;
                    self.tap_closing(KEY_ENTER)?;
                }
                self.dialog_count(path, 0)?;
                self.until(&format!("{path}: the zoom is 400%"), |r| Ok(r.state()?.zoom == 400))?;
                self.run_item("&View>&Zoom>&Normal Size", how)?;
                self.view_becomes(&format!("{path}: 100% again"), &marks.blank, true)?;
            }
            "Flip/Rotate..." | "Stretch/Skew..." | "Attributes..." => {
                if name == "Flip/Rotate..." {
                    // Something to mirror.
                    self.stroke()?;
                }
                let before = self.view()?;
                self.open_dialog(path, how)?;
                // The first field has the focus, its text selected.
                let (typed, want) = match name.as_str() {
                    "Stretch/Skew..." => ("50", (200, 300)),
                    "Attributes..." => ("123", (123, 300)),
                    _ => ("", (400, 300)),
                };
                self.type_text(typed)?;
                if how == How::Mouse {
                    self.click_control(IDOK)?;
                } else {
                    self.tap_closing(KEY_ENTER)?;
                }
                self.dialog_count(path, 0)?;
                self.until(&format!("{path}: the picture is {want:?}, changed"), |r| {
                    Ok(r.state()?.image == want && r.view()? != before)
                })?;
                self.tap(input::CTRL, KEY_Z)?;
                if name == "Flip/Rotate..." {
                    self.tap(input::CTRL, KEY_Z)?;
                }
                self.view_becomes(&format!("{path}: undone, the canvas is blank"), &marks.blank, true)?;
            }
            "Edit Colors..." => {
                let colors = self.layout()?["colors"].clone();
                let before = self.pixels(&colors)?;
                self.open_dialog(path, how)?;
                if how == How::Mouse {
                    self.click_basic(2, 1)?;
                    self.click_control(IDOK)?;
                } else {
                    // The focus is on black's swatch: Enter takes the one
                    // right of it.
                    self.tap(0, KEY_RIGHT)?;
                    self.tap_closing(KEY_ENTER)?;
                }
                self.dialog_count(path, 0)?;
                self.until(&format!("{path}: the colour drawn with changes"), |r| Ok(r.pixels(&colors)? != before))?;
            }
            "About paintSimple" => {
                let before = self.view()?;
                self.open_dialog(path, how)?;
                if how == How::Mouse {
                    self.click_control(IDOK)?;
                } else {
                    self.tap_closing(KEY_ENTER)?;
                }
                self.dialog_count(path, 0)?;
                self.view_becomes(&format!("{path}: nothing has changed"), &before, true)?;
            }
            "Fullscreen Paint" => {
                let window = self.layout()?["close"].clone();
                self.run_item(path, how)?;
                self.until(&format!("{path}: no caption"), |r| {
                    Ok(r.state()?.fullscreen && r.layout()?["close"] != window)
                })?;
                self.run_item(path, how)?;
                self.until(&format!("{path}: the caption is back"), |r| {
                    Ok(!r.state()?.fullscreen && r.layout()?["close"] == window)
                })?;
                self.view_becomes(&format!("{path}: the canvas is as before"), &marks.blank, true)?;
            }
            "Fullscreen Image" => {
                let before = self.view()?;
                self.choose(path, how)?;
                self.until(&format!("{path}: the picture alone"), |r| {
                    let state = r.state()?;
                    Ok(state.bitmap && !state.menus)
                })?;
                if how == How::Mouse {
                    self.button(true)?;
                    self.button(false)?;
                } else {
                    self.tap(0, key_for('a').map_or(0, |k| k.0))?;
                }
                self.until(&format!("{path}: left"), |r| Ok(!r.state()?.bitmap))?;
                self.park()?;
                self.view_becomes(&format!("{path}: the canvas is as before"), &before, true)?;
            }
            "Exit" => {
                self.open(path, how)?;
                // Nothing may be asked of a program that is ending.
                if how == How::Mouse {
                    let at = self.row(0, "E&xit")?.at;
                    self.hover(at)?;
                    self.button(true)?;
                    self.button(false)?;
                } else {
                    self.s.tap(mnemonic("E&xit").unwrap_or(0))?;
                }
                session::poll("the program to end", || self.app.exited())?;
            }
            _ => self.fail(&format!("{path}: no check knows it")),
        }
        Ok(())
    }

    // ---- The parts.

    /// Every menu and submenu open, in each theme.
    fn looks(&mut self) -> Result<(), String> {
        for (letter, theme) in THEMES {
            if letter != 'c' {
                self.tap(input::ALT, mnemonic(TITLES[5]).unwrap_or(0))?;
                self.tap(0, KEY_T)?;
                self.tap(0, key_for(letter).map_or(0, |k| k.0))?;
                self.closed(theme)?;
            }
            self.park()?;
            self.theme_shows("looks", theme)?;
            for title in TITLES {
                self.menu_looks(theme, title)?;
            }
        }
        Ok(())
    }

    fn menu_looks(&mut self, theme: &str, title: &str) -> Result<(), String> {
        let what = format!("{theme}-{}", shown(title));
        let at = self.title(title)?;
        self.click(at)?;
        self.menus(&format!("{what}: a click opens it"), true, 1)?;
        self.has_rows(&what, 0, &[title])?;
        // A greyed item takes the highlight.
        let greyed = labels(&[title]).into_iter().find(|l| ["Cu&t", "&Get Colors..."].contains(l));
        if let Some(label) = greyed {
            let at = self.row(0, label)?.at;
            self.hover(at)?;
            self.wait()?;
            let row = self.row(0, label)?;
            self.expect(row.highlighted && !row.enabled, &format!("{what}: {label} is greyed and highlighted"));
        }
        self.keep(&what)?;
        for label in labels(&[title]) {
            let under = labels(&[title, label]);
            if under.is_empty() {
                continue;
            }
            let at = self.row(0, label)?.at;
            let rested = Instant::now();
            self.hover(at)?;
            self.menus(&format!("{what}: resting on {label} opens it"), true, 2)?;
            // The delay: a slow machine only makes it longer.
            self.expect(rested.elapsed() >= SUBMENU_DELAY, &format!("{what}: {label} opens only after a rest"));
            self.has_rows(&what, 1, &[title, label])?;
            if let Some(last) = under.last() {
                let at = self.row(1, last)?.at;
                self.hover(at)?;
            }
            self.keep(&format!("{what}-{}", shown(label)))?;
        }
        let at = self.title(title)?;
        self.click(at)?;
        self.menus(&format!("{what}: a click on its title closes it"), false, 0)?;
        self.park()
    }

    fn has_rows(&mut self, what: &str, level: usize, under: &[&str]) -> Result<(), String> {
        let layout = self.layout()?;
        // The recent files' rows begin with their numbers.
        let got: Vec<String> = rows(&layout["popups"][level])?
            .into_iter()
            .map(|r| r.label)
            .filter(|l| !l.starts_with(|c: char| c.is_ascii_digit()))
            .collect();
        let want: Vec<String> = labels(under).into_iter().map(shown).collect();
        self.expect(got == want, &format!("{what}: the menu has {got:?}, COMMANDS has {want:?}"));
        Ok(())
    }

    /// Every command, chosen by `how`.
    fn items(&mut self, how: How) -> Result<(), String> {
        self.park()?;
        let mut marks = Marks { blank: self.view()?, stroke: Vec::new(), selected: false };
        for path in ORDER {
            self.command(path, how, &mut marks).map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(())
    }

    /// The status bar's message, left of the coordinates.
    fn status(&mut self) -> Result<Vec<u8>, String> {
        let r = tools::rect(&self.layout()?["status"])?;
        self.pixels(&serde_json::json!([r.x, r.y, r.w / 2, r.h]))
    }

    /// The highlighted row of the deepest open menu.
    fn highlighted(&mut self) -> Result<String, String> {
        let layout = self.layout()?;
        let Some(last) = layout["popups"].as_array().and_then(|p| p.last()) else { return Ok(String::new()) };
        Ok(rows(last)?.into_iter().find(|r| r.highlighted).map(|r| r.label).unwrap_or_default())
    }

    fn highlight(&mut self, what: &str, label: &str) -> Result<bool, String> {
        let want = shown(label);
        self.until(&format!("{what}: {want} is highlighted"), |r| Ok(r.highlighted()? == want))
    }

    /// Where the open menu at `level` begins, from the window's left.
    fn menu_left(&mut self, level: usize) -> Result<i32, String> {
        let layout = self.layout()?;
        tools::rect(&layout["popups"][level][0]["rect"]).map(|r| r.x)
    }

    /// The menu loop.
    fn navigation(&mut self) -> Result<(), String> {
        self.park()?;
        // F10: the bar has the keyboard, no menu is open, the status is empty.
        self.tap(0, KEY_F10)?;
        self.menus("F10: the bar takes the focus", true, 0)?;
        let empty = self.status()?;
        // Left wraps to the last title.
        self.tap(0, KEY_LEFT)?;
        self.tap(0, KEY_DOWN)?;
        self.menus("F10, Left, Down: a menu opens", true, 1)?;
        self.has_rows("Left from the first title wraps to the last", 0, &[TITLES[5]])?;
        self.highlight("Down", "&Themes")?;
        let first = self.status()?;
        self.expect(first != empty, "the status bar describes the highlighted item");
        self.tap(0, KEY_RIGHT)?;
        self.menus("Right on a submenu's item opens it", true, 2)?;
        let second = self.status()?;
        self.expect(second != first && second != empty, "the submenu's item has its own description");
        self.tap(0, KEY_LEFT)?;
        self.menus("Left closes the submenu", true, 1)?;
        self.tap(0, KEY_ESC)?;
        self.menus("Esc closes the menu, not the bar", true, 0)?;
        self.tap(0, KEY_ESC)?;
        self.closed("Esc on the bar")?;
        // The keys are the window's again.
        let toolbox = self.layout()?["toolbox"].clone();
        self.tap(input::CTRL, KEY_T)?;
        self.until("Ctrl+T works after the menus", |r| Ok(r.layout()?["toolbox"] != toolbox))?;
        self.tap(input::CTRL, KEY_T)?;
        self.until("Ctrl+T brings the tool box back", |r| Ok(r.layout()?["toolbox"] == toolbox))?;

        // Alt and Alt again.
        self.alt()?;
        self.menus("Alt focuses the bar", true, 0)?;
        self.alt()?;
        self.closed("Alt on the bar")?;

        // Alt+V, then right and left along the bar.
        self.tap(input::ALT, mnemonic(TITLES[2]).unwrap_or(0))?;
        self.menus("Alt+V opens View", true, 1)?;
        self.highlight("Alt+V", "&Tool Box")?;
        let view = self.menu_left(0)?;
        self.tap(0, KEY_RIGHT)?;
        self.until("Right from an item opens the next menu", |r| Ok(r.menu_left(0)? > view))?;
        self.tap(0, KEY_LEFT)?;
        self.until("Left comes back to View", |r| Ok(r.menu_left(0)? == view))?;
        // Up wraps to the last item, Down to the first; separators are skipped.
        self.tap(0, KEY_UP)?;
        self.highlight("Up from the first", "&Fullscreen Paint")?;
        self.tap(0, KEY_DOWN)?;
        self.highlight("Down from the last", "&Tool Box")?;
        for _ in 0..5 {
            self.tap(0, KEY_DOWN)?;
        }
        self.highlight("Down five times", "&Zoom")?;
        self.tap(0, KEY_ENTER)?;
        self.menus("Enter on Zoom opens it", true, 2)?;
        self.keep("navigation-zoom")?;
        self.tap(0, KEY_ESC)?;
        self.menus("Esc closes Zoom only", true, 1)?;
        self.alt()?;
        self.closed("Alt with a menu open")?;

        // Moving along the bar switches the open menu.
        let file = self.title(TITLES[0])?;
        self.click(file)?;
        self.menus("a click on File", true, 1)?;
        let at = self.title(TITLES[2])?;
        self.move_to(at)?;
        self.until("moving along the bar opens View", |r| Ok(r.row(0, "&Tool Box").is_ok()))?;
        // A click outside closes, and on the canvas draws nothing.
        let at = self.on_canvas((300, 200))?;
        self.click(at)?;
        self.closed("a click on the canvas")?;
        self.park()?;
        let blank = self.view()?;
        let view_title = self.title(TITLES[2])?;
        self.click(view_title)?;
        self.click(at)?;
        self.closed("a second click on the canvas")?;
        self.park()?;
        self.view_becomes("a click that closes the menus draws nothing", &blank, true)?;

        // A drag from the title chooses where the button comes up.
        self.move_to(view_title)?;
        self.button(true)?;
        self.menus("a press on View", true, 1)?;
        let at = self.row(0, "&Tool Box")?.at;
        self.hover(at)?;
        self.button(false)?;
        self.closed("a drag onto Tool Box")?;
        self.until("a drag from View onto Tool Box runs it", |r| Ok(r.layout()?["toolbox"] != toolbox))?;
        Ok(())
    }

    /// Two recent files: the older chosen by mouse, then the other by number.
    fn recent(&mut self, files: &[PathBuf; 2]) -> Result<(), String> {
        self.park()?;
        let log = self.s.dir().join("data").join("messages.log");
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.open("&File>&New", How::Mouse)?;
        let layout = self.layout()?;
        let recent: Vec<Row> = rows(&layout["popups"][0])?
            .into_iter()
            .filter(|r| r.label.starts_with(|c: char| c.is_ascii_digit()))
            .collect();
        self.expect(recent.len() == 2, &format!("File lists 2 recent files, not {}", recent.len()));
        let [newest, older] = &recent[..] else { return Ok(()) };
        self.expect(newest.label.ends_with(&name(&files[0])), "the newest is first");
        self.hover(older.at)?;
        self.keep("recent")?;
        self.click(older.at)?;
        self.closed("a recent file by mouse")?;
        let want = name(&files[1]);
        self.until("the older file opens", |r| Ok(r.state()?.title.starts_with(&want)))?;
        // It is now the newest: the other is number 2.
        self.park()?;
        self.tap(input::ALT, mnemonic(TITLES[0]).unwrap_or(0))?;
        self.tap(0, key_for('2').map_or(0, |k| k.0))?;
        self.closed("a recent file by number")?;
        let want = name(&files[0]);
        self.until("the file numbered 2 opens", |r| Ok(r.state()?.title.starts_with(&want)))?;
        self.expect(!log.exists(), "no message box showed");
        Ok(())
    }

    /// Another window takes the focus: the menus close.
    fn focus(&mut self, exe: &Path) -> Result<(), String> {
        let first = self.window;
        let full = self.layout()?["window"].clone();
        let mut other = self.s.spawn_app(exe, &[], &[])?;
        let id = self.s.other_window(first)?;
        // Out of the way of the menus, so that the pointer is never on it.
        let (w, h) = self.s.output_size();
        self.s.sway(&format!(
            "[con_id={id}] floating enable, resize set 300 200, move position {} {}",
            w - 300,
            h - 200
        ))?;
        self.s.sway(&format!("[con_id={first}] focus"))?;
        self.s.window(first)?;
        self.until("the first window has the whole output again", |r| Ok(r.layout()?["window"] == full))?;
        session::poll("the second program to be ready", || {
            Ok(tools::parse_state(&other.verb("state")?)?.idle.then_some(()))
        })?;
        self.park()?;
        let at = self.title(TITLES[0])?;
        self.click(at)?;
        self.menus("a click on File", true, 1)?;
        self.s.sway(&format!("[con_id={id}] focus"))?;
        self.closed("another window takes the focus")?;
        // Ended by itself: under Wine a kill would end both programs.
        match other.verb("command exit")?.as_str() {
            "ok" => {}
            reply => return Err(format!("command exit: {reply}")),
        }
        session::poll("the second program to end", || other.exited())?;
        Ok(())
    }

    /// The first press on a floating X11 window arrives.
    fn floating(&mut self) -> Result<(), String> {
        let id = self.window;
        self.s.sway(&format!("[con_id={id}] floating enable, resize set 800 500, move position 60 40"))?;
        self.until("the window floats", |r| {
            let at = r.s.window(id)?.rect;
            let size = r.s.window_pixels();
            let layout = r.layout()?;
            Ok((at.2, at.3) == (800, 500) && layout["window"] == serde_json::json!([size.0, size.1]))
        })?;
        self.s.settled()?;
        // The window has moved: the pointer enters it anew.
        self.pointer = None;
        let at = self.title(TITLES[0])?;
        self.move_to(at)?;
        self.button(true)?;
        self.button(false)?;
        self.menus("the first press on a floating window opens File", true, 1)?;
        Ok(())
    }
}

/// What the commands' checks compare the view with.
struct Marks {
    blank: Vec<u8>,
    stroke: Vec<u8>,
    selected: bool,
}

#[derive(Clone, Copy)]
enum Part {
    Looks,
    Items(How),
    Navigation,
    Recent,
    Focus,
    Floating,
}

/// Two small pictures in the data folder, named by the settings as the recent
/// files, newest first.
fn seed_recent(session: &Session) -> Result<[PathBuf; 2], String> {
    let data = session.dir().join("data");
    let files = [data.join("menus-newest.png"), data.join("menus-older.png")];
    let mut settings = SETTINGS.to_owned();
    for file in &files {
        tools::write_png(file, &Picture::from_rgb(40, 30, &[200; 40 * 30 * 3]))?;
        let path = file.display().to_string();
        // Linux's paths are on Wine's drive Z.
        let path = if session.wine { format!("Z:{}", path.replace('/', "\\")) } else { path };
        settings += &format!("recent={path}\n");
    }
    std::fs::write(data.join("settings.ini"), settings).map_err(|e| e.to_string())?;
    Ok(files)
}

/// Starts the program with `args` in `session`, whose data folder the caller
/// has filled, and waits until it is ready.
fn start<'a>(
    session: &'a mut Session,
    exe: &Path,
    args: &[&str],
    tag: String,
    out: Option<&'a Path>,
) -> Result<Run<'a>, String> {
    // Out of the way of the first move: sway tells a program nothing of a move
    // to where the pointer already is, which the part before may have left it.
    session.move_to((5, 300))?;
    let app = session.spawn_app(exe, args, &[])?;
    let window = session.wait_for_window(&app)?;
    let mut run = Run {
        s: session,
        app,
        window: window.id,
        sent: Counts::default(),
        pointer: None,
        switching: false,
        tag,
        out,
        failed: Vec::new(),
    };
    tools::ready(run.s, &mut run.app)?;
    run.sent = run.state()?.counts;
    Ok(run)
}

/// Ends the program of `run`, whose part ended in `result`, and gives what
/// failed.
fn finish(mut run: Run, result: Result<(), String>) -> Result<Vec<String>, String> {
    if let Err(e) = result {
        let log = run.app.log();
        run.fail(&format!("{e}\nthe program's log: {log}"));
    }
    if run.app.exited()?.is_none() {
        run.app.kill();
    }
    run.s.gone(run.window)?;
    Ok(run.failed)
}

/// One part, in a program of its own.
fn part(session: &mut Session, exe: &Path, part: Part, tag: String, out: Option<&Path>) -> Result<Vec<String>, String> {
    session.fresh_data(SETTINGS)?;
    let files = match part {
        Part::Recent => Some(seed_recent(session)?),
        _ => None,
    };
    let mut run = start(session, exe, &["--size", "400x300"], tag, out)?;
    // A busy machine leaves sway showing the window before it has the program's
    // picture; pictures are compared from then on.
    session::poll("the window's picture", || {
        let middle = run.on_canvas((200, 150))?;
        Ok((run.s.grab()?.at(run.s.in_grab(middle)) == [255, 255, 255]).then_some(()))
    })?;
    let result = match part {
        Part::Looks => run.looks(),
        Part::Items(how) => run.items(how),
        Part::Navigation => run.navigation(),
        Part::Recent => files.map_or(Ok(()), |f| run.recent(&f)),
        Part::Focus => run.focus(exe),
        Part::Floating => run.floating(),
    };
    finish(run, result)
}

/// A part of a run, given the session and what to call itself.
type Check<'a> = (&'a str, Box<dyn Fn(&mut Session, String) -> Result<Vec<String>, String> + 'a>);

/// All the parts in one session; a line for each.
pub fn run(exe: &Path, backend: Backend, scale: f64, wine: bool, out: Option<&Path>) -> (bool, String) {
    let mut parts = vec![
        ("looks", Part::Looks),
        ("mouse", Part::Items(How::Mouse)),
        ("keyboard", Part::Items(How::Keyboard)),
        ("navigation", Part::Navigation),
        ("recent", Part::Recent),
        ("focus", Part::Focus),
    ];
    let mut report = String::new();
    // Wine loses track of a window that sway floats (`wait_for_window`), and
    // the pointer's moves then go nowhere; it is the Linux program's check.
    if backend == Backend::X11 && !wine {
        parts.push(("floating", Part::Floating));
    } else if wine {
        report += &format!("{backend:?} at {scale}: floating: not run under Wine\n");
    }
    let checks = parts
        .into_iter()
        .map(|(title, which)| -> Check { (title, Box::new(move |s, tag| part(s, exe, which, tag, out))) });
    run_checks(backend, scale, wine, report, checks.collect())
}

/// Runs `checks` one after another in a session of their own.
fn run_checks(backend: Backend, scale: f64, wine: bool, mut report: String, checks: Vec<Check>) -> (bool, String) {
    let name = format!("{backend:?} at {scale}");
    let started = Instant::now();
    let mut failed = false;
    let mut session = match Session::start(backend, scale, (1600, 1000), wine) {
        Ok(s) => s,
        Err(e) => return (true, format!("{name}: FAILED: {e}\n")),
    };
    for (title, check) in checks {
        let t = Instant::now();
        let tag = format!("{}-{scale} {title}", format!("{backend:?}").to_lowercase());
        let failures = check(&mut session, tag).unwrap_or_else(|e| vec![format!("{e}\n{}", session.logs())]);
        let secs = t.elapsed().as_secs_f32();
        if failures.is_empty() {
            report += &format!("{name}: {title}: passed ({secs:.1} s)\n");
        } else {
            failed = true;
            report += &format!("{name}: {title}: FAILED ({secs:.1} s)\n");
            for f in failures {
                report += &format!("    {f}\n");
            }
        }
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
    fn every_command_is_chosen_and_listed_once() {
        for (i, path) in COMMANDS.iter().enumerate() {
            assert!(!COMMANDS[..i].contains(path), "{path} twice");
            assert!(ORDER.contains(path), "{path} is never chosen");
        }
        for path in ORDER.iter().chain(GREYED) {
            assert!(COMMANDS.contains(path), "{path} is not in COMMANDS");
        }
        assert_eq!(labels(&[]), TITLES);
        for under in [&[][..], &["&View"], &["&View", "&Zoom"], &["E&xtras", "&Themes"], &["&Edit"]] {
            let keys: Vec<_> = labels(under).iter().map(|l| mnemonic(l).unwrap()).collect();
            assert!(keys.iter().enumerate().all(|(i, k)| !keys[..i].contains(k)), "{under:?}");
        }
    }

    #[test]
    fn a_dialog_s_key_may_lose_its_release_and_no_more() {
        let sent = Counts { keys: 6, buttons: 2, ..Counts::default() };
        let got = |keys, buttons| Counts { keys, buttons, ..Counts::default() };
        assert!(got(5, 2).reached(due(sent, true)));
        assert!(!got(4, 2).reached(due(sent, true)));
        assert!(!got(5, 1).reached(due(sent, true)));
        assert!(!got(5, 2).reached(due(sent, false)));
    }

    #[test]
    fn a_label_gives_its_text_and_key() {
        assert_eq!(shown("Color Bo&x in Tool Box"), "Color Box in Tool Box");
        assert_eq!(mnemonic("Color Bo&x in Tool Box"), Some(45));
        assert_eq!(mnemonic("E&xtras"), Some(45));
        assert_eq!(mnemonic("Plain"), None);
    }

    #[test]
    fn the_themes_menu_colours_are_read() {
        let colours: Vec<_> = THEMES.iter().map(|t| menu_colour(t.1).unwrap()).collect();
        assert!(colours[0] != colours[1] && colours[1] != colours[2] && colours[0] != colours[2]);
    }
}
