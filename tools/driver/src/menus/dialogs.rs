//! Dialogs as a test drives them, and the `dialogs` run. A child of `menus`,
//! whose [`Run`] talks to the program.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::{How, Run};
use crate::session::{self, WindowInfo};
use crate::tools;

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
        let main = self.window;
        session::poll("the dialog's window", || {
            let mut fitting = None;
            for w in self.s.windows_of(&self.app)? {
                self.s.window(w.id)?;
                let (width, height) = self.s.window_pixels();
                let near = |a: u32, b: i64| (i64::from(a) - b).abs() <= 2;
                if w.id != main && near(width, size.0) && near(height, size.1) {
                    fitting = fitting.max(Some(w.id));
                }
            }
            fitting.map(|id| self.s.window(id)).transpose()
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
