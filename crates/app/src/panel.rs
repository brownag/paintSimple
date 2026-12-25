//! Windows 98 dialog boxes and tool windows, drawn by the program: a
//! frame, a caption with a close button, and controls (push buttons,
//! check boxes, radio buttons, group boxes, labels, separators, edit
//! boxes, combo boxes with drop-down lists, list boxes, toggle buttons,
//! pictures and areas a dialog draws itself). Every control lives in one
//! window: a [`Form`] holds them, the focus and the layout; a dialog's
//! [`Logic`] answers their events.
//!
//! Keyboard handling follows Windows dialogs: Tab and Shift+Tab move
//! between tab stops, the arrow keys move within a group of radio
//! buttons, Space presses the focused button, Enter the default one (or
//! the focused one), Esc Cancel, and Alt with a label's underlined letter
//! (or the letter alone where the focus takes no text) acts on the
//! control the label names.
//!
//! A dialog is modal. Tool windows are modeless, do not take activation
//! from the main window unless a click lands in a text field, and draw
//! their caption active while the app is.
//!
//! A [`Panel`] takes [`window::Event`]s in its own pixels and calls no
//! window function itself: work that needs a window, or calls into the rest
//! of the app (opening the drop-down list, applying a dialog's choice, a
//! nested message box), is queued as an [`Op`] for [`run_ops`]. So a panel
//! need not own a window. [`modal`] gives a dialog one.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use paint_core::editor::Cursor;
use paint_core::{Mods, Rect};

use crate::art::Sprite;
use crate::commands::mnemonic;
use crate::draw::{
    self, ARROW_DOWN, Align, CAPTION_BUTTON, CHECK_SIZE, Caption, Fonts, Glyph, Painter, RADIO_SIZE,
    SMALL_CAPTION_BUTTON, Surface, contains, height, inset, offset, rc, scaled, width, xywh,
};
use crate::shared::Theme;
use crate::sys::{
    DT_END_ELLIPSIS, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, RECT, VIRTUAL_KEY, VK_BACK,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F4, VK_F10, VK_F11, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use crate::testing;
use crate::widgets::{Filter, ScrollBar, ScrollPart, TextField};
use crate::window::{self, MouseButton, Pointer, SystemPointer};

pub const IDOK: u32 = 1;
pub const IDCANCEL: u32 = 2;

/// A tool window whose picture takes longer than this is not drawn again while
/// a stroke goes on: the pointer comes first. It catches up on the release.
const SLOW_PICTURE: Duration = Duration::from_millis(2);
/// A scroll bar's width and its arrow buttons' height, at 100%.
const SCROLL_W: i32 = 16;
/// A combo box's drop-down button's width, at 100%.
const COMBO_BUTTON: i32 = 16;
/// The text box's left margin inside an edit box's border, at 100%.
const TEXT_MARGIN: i32 = 2;
const ARROW_UP: [&str; 4] = ["...k...", "..kkk..", ".kkkkk.", "kkkkkkk"];
/// How long the caret stays on, and off: Windows' default.
const BLINK: Duration = Duration::from_millis(530);
/// Lines a wheel notch scrolls.
const WHEEL_LINES: f32 = 3.0;

/// A panel's kind of window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// A modal dialog: a dialog frame, a full caption with a close
    /// button.
    Dialog,
    /// A tool window: a thin caption with a small close button.
    Tool,
    /// A tool window the user can resize by its border.
    ToolSizable,
}

impl Style {
    /// The frame's thickness at 100%: a dialog frame, or a sizing frame.
    fn border(self) -> i32 {
        if self == Style::Dialog { 3 } else { 4 }
    }

    fn caption(self) -> i32 {
        if self == Style::Dialog { 18 } else { 15 }
    }

    fn close_button(self) -> ((i32, i32), Glyph) {
        if self == Style::Dialog { (CAPTION_BUTTON, Glyph::Close) } else { (SMALL_CAPTION_BUTTON, Glyph::SmallClose) }
    }

    fn is_tool(self) -> bool {
        self != Style::Dialog
    }
}

/// What a panel looks like before its controls.
#[derive(Clone, Debug)]
pub struct Spec {
    pub title: String,
    pub style: Style,
    /// The content's size, at 100%.
    pub size: (i32, i32),
    /// The smallest content a sizable tool window keeps, at 100%.
    pub min_size: (i32, i32),
    /// The close button works (a message box asking Yes or No has none
    /// that does).
    pub can_close: bool,
}

impl Spec {
    pub fn dialog(title: &str, w: i32, h: i32) -> Self {
        Self { title: title.into(), style: Style::Dialog, size: (w, h), min_size: (w, h), can_close: true }
    }

    pub fn tool(title: &str, w: i32, h: i32, sizable: bool) -> Self {
        let style = if sizable { Style::ToolSizable } else { Style::Tool };
        Self { title: title.into(), style, size: (w, h), min_size: (w, h), can_close: true }
    }
}

/// Pixel art for a toggle button, a picture or a list item.
#[derive(Clone, Copy)]
pub enum Art {
    /// Part `(x, y, w, h)` of a sprite; its black pixels take the theme's
    /// text colour.
    Sprite(&'static Sprite, (i32, i32, i32, i32)),
    /// Rows of `k` (text colour) and `g` (shadow colour).
    Rows(&'static [&'static str]),
    /// A whole sprite in its own colours in every theme, black included, for
    /// a picture that would be unreadable recoloured.
    Picture(&'static Sprite),
}

impl Art {
    fn size(&self) -> (i32, i32) {
        match self {
            Art::Sprite(_, (_, _, w, h)) => (*w, *h),
            Art::Rows(rows) => (rows.first().map_or(0, |r| r.len() as i32), rows.len() as i32),
            Art::Picture(sp) => (sp.w, sp.h),
        }
    }

    fn draw(&self, p: &mut Painter, x: i32, y: i32, enabled: bool) {
        let t = p.t;
        let ink = |c: u32| if c == 0xFF00_0000 { t.text } else { c };
        if !enabled {
            let s = p.s;
            match self {
                Art::Sprite(sp, part) => {
                    p.sprite(sp, *part, x + s, y + s, |_| t.hilight);
                    p.sprite(sp, *part, x, y, |_| t.shadow);
                }
                Art::Picture(sp) => {
                    p.sprite(sp, (0, 0, sp.w, sp.h), x + s, y + s, |_| t.hilight);
                    p.sprite(sp, (0, 0, sp.w, sp.h), x, y, |_| t.shadow);
                }
                Art::Rows(rows) => {
                    p.glyph(rows, x + s, y + s, |ch| (ch != b'.').then_some(t.hilight));
                    p.glyph(rows, x, y, |ch| (ch != b'.').then_some(t.shadow));
                }
            }
            return;
        }
        match self {
            Art::Sprite(sp, part) => p.sprite(sp, *part, x, y, ink),
            Art::Rows(rows) => p.glyph(rows, x, y, |ch| match ch {
                b'k' => Some(t.text),
                b'g' => Some(t.shadow),
                _ => None,
            }),
            Art::Picture(sp) => p.sprite(sp, (0, 0, sp.w, sp.h), x, y, |c| c),
        }
    }
}

/// A list box's line.
#[derive(Clone, Default)]
pub struct Item {
    pub text: String,
    /// Pixels in from the left, at 100%.
    pub indent: i32,
    pub icon: Option<Art>,
    pub bold: bool,
    /// Greyed: not on the path to the current state.
    pub dim: bool,
}

pub enum Kind {
    Label {
        align: Align,
        wrap: bool,
    },
    /// A push button; the default one answers Enter.
    Button {
        default: bool,
    },
    Check {
        checked: bool,
    },
    /// A radio button; the buttons with the same `group` exclude each
    /// other and share one tab stop.
    Radio {
        checked: bool,
        group: u32,
    },
    Group,
    /// An etched horizontal line.
    Separator,
    Edit {
        field: TextField,
        scroll: i32,
    },
    Combo {
        field: TextField,
        scroll: i32,
        items: Vec<String>,
        editable: bool,
        rows: i32,
    },
    /// `highlight`: the chosen line shows in the selection colours;
    /// otherwise only the focus rectangle marks it.
    List {
        items: Vec<Item>,
        sel: Option<usize>,
        bar: ScrollBar,
        highlight: bool,
    },
    Toggle {
        on: bool,
        art: Art,
    },
    Image(Art),
    /// Drawn and handled by the dialog's [`Logic`]; `fill` makes it
    /// cover the whole content area.
    Custom {
        focusable: bool,
        fill: bool,
    },
}

pub struct Control {
    /// How the dialog's logic names it; 0 for controls it never asks
    /// about.
    pub id: u32,
    pub kind: Kind,
    /// At 100%, from the content's top-left corner.
    pub rect: RECT,
    pub text: String,
    pub enabled: bool,
    /// Takes no focus when clicked: a toolbar's button.
    pub no_focus: bool,
    /// A click on it while it is disabled still reaches the logic, as
    /// jspaint's greyed rotation angles choose Rotate by angle.
    pub wake: bool,
}

impl Control {
    pub fn new(id: u32, kind: Kind, (x, y, w, h): (i32, i32, i32, i32), text: &str) -> Self {
        Self { id, kind, rect: xywh(x, y, w, h), text: text.into(), enabled: true, no_focus: false, wake: false }
    }

    pub fn label(text: &str, r: (i32, i32, i32, i32)) -> Self {
        Self::new(0, Kind::Label { align: Align::Left, wrap: false }, r, text)
    }

    pub fn label_id(id: u32, text: &str, r: (i32, i32, i32, i32), align: Align) -> Self {
        Self::new(id, Kind::Label { align, wrap: false }, r, text)
    }

    pub fn wrapped(id: u32, text: &str, r: (i32, i32, i32, i32)) -> Self {
        Self::new(id, Kind::Label { align: Align::Left, wrap: true }, r, text)
    }

    pub fn button(id: u32, text: &str, r: (i32, i32, i32, i32)) -> Self {
        Self::new(id, Kind::Button { default: false }, r, text)
    }

    pub fn default_button(id: u32, text: &str, r: (i32, i32, i32, i32)) -> Self {
        Self::new(id, Kind::Button { default: true }, r, text)
    }

    #[expect(dead_code, reason = "no dialog uses a check box; the framework draws and runs one")]
    pub fn check(id: u32, text: &str, r: (i32, i32, i32, i32), checked: bool) -> Self {
        Self::new(id, Kind::Check { checked }, r, text)
    }

    pub fn radio(id: u32, text: &str, r: (i32, i32, i32, i32), group: u32, checked: bool) -> Self {
        Self::new(id, Kind::Radio { checked, group }, r, text)
    }

    pub fn group(text: &str, r: (i32, i32, i32, i32)) -> Self {
        Self::new(0, Kind::Group, r, text)
    }

    pub fn separator(r: (i32, i32, i32, i32)) -> Self {
        Self::new(0, Kind::Separator, r, "")
    }

    pub fn edit(id: u32, r: (i32, i32, i32, i32), text: &str, filter: Filter, max_len: usize) -> Self {
        Self::new(id, Kind::Edit { field: TextField::new(text, filter, max_len), scroll: 0 }, r, "")
    }

    pub fn combo(
        id: u32,
        r: (i32, i32, i32, i32),
        items: Vec<String>,
        text: &str,
        editable: bool,
        filter: Filter,
        rows: i32,
    ) -> Self {
        let field = TextField::new(text, filter, 0);
        Self::new(id, Kind::Combo { field, scroll: 0, items, editable, rows }, r, "")
    }

    pub fn list(id: u32, r: (i32, i32, i32, i32), highlight: bool) -> Self {
        Self::new(id, Kind::List { items: Vec::new(), sel: None, bar: ScrollBar::default(), highlight }, r, "")
    }

    pub fn toggle(id: u32, r: (i32, i32, i32, i32), art: Art, on: bool, tip: &str) -> Self {
        let mut c = Self::new(id, Kind::Toggle { on, art }, r, tip);
        c.no_focus = true;
        c
    }

    pub fn image(art: Art, (x, y): (i32, i32)) -> Self {
        let (w, h) = art.size();
        Self::new(0, Kind::Image(art), (x, y, w, h), "")
    }

    pub fn custom(id: u32, r: (i32, i32, i32, i32), focusable: bool) -> Self {
        Self::new(id, Kind::Custom { focusable, fill: false }, r, "")
    }

    pub fn fill(id: u32) -> Self {
        Self::new(id, Kind::Custom { focusable: false, fill: true }, (0, 0, 0, 0), "")
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub fn waking(mut self) -> Self {
        self.wake = true;
        self
    }

    /// An edit box's or combo box's text, or another control's label.
    pub fn shown_text(&self) -> String {
        match &self.kind {
            Kind::Edit { field, .. } | Kind::Combo { field, .. } => field.text(),
            _ => self.text.clone(),
        }
    }

    /// A check box, radio button or toggle that is on.
    pub fn is_checked(&self) -> bool {
        let kind = &self.kind;
        matches!(
            kind,
            Kind::Check { checked: true } | Kind::Radio { checked: true, .. } | Kind::Toggle { on: true, .. }
        )
    }

    fn interactive(&self) -> bool {
        !matches!(self.kind, Kind::Label { .. } | Kind::Group | Kind::Separator | Kind::Image(_))
    }

    fn takes_text(&self) -> bool {
        matches!(self.kind, Kind::Edit { .. } | Kind::Combo { editable: true, .. })
    }
}

/// What happened to a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A button was pressed; a check box, radio button or toggle changed.
    Click,
    /// An edit box's or combo box's text changed by typing.
    Changed,
    /// A combo box's or list box's line was chosen.
    Selected(usize),
    /// A list box's line was double-clicked, or Enter pressed on it.
    Activate(usize),
    /// Enter in a combo box: `Action::Pass` lets the default button have
    /// it. Enter in an edit box goes to the default button, as in Windows'
    /// dialogs.
    Commit,
    /// The pointer over a custom control: pixels from its top-left.
    Mouse(Mouse, i32, i32),
    /// A key while a custom control has the focus.
    Key(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Down,
    DoubleClick,
    Move,
    Up,
}

/// What the panel does after an event.
pub enum Action {
    None,
    /// Not handled: the panel's own handling goes ahead.
    Pass,
    /// Ends the dialog, or closes the tool window.
    Close,
    /// Runs once the panel's state is free: anything that calls into the
    /// rest of the app or opens another window.
    Later(Box<dyn FnOnce()>),
}

/// For getting a dialog's logic back as its own type.
pub trait AsAny: Any {
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Any> AsAny for T {
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// A dialog's behaviour: what its controls do, and how its custom
/// controls look.
pub trait Logic: AsAny {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action;

    /// Draws custom control `id` in `r` (client pixels).
    fn paint(&mut self, _p: &mut Painter, _form: &Form, _id: u32, _r: RECT) {}

    /// The panel's client area changed size (WM_SIZE): the user sized a
    /// tool window, or the panel was laid out or moved to another DPI.
    fn resized(&mut self, _form: &mut Form) {}
}

/// A panel's controls, focus and layout.
pub struct Form {
    /// The window the panel is in.
    pub hwnd: window::Id,
    /// The UI scale.
    pub s: i32,
    pub controls: Vec<Control>,
    pub focus: Option<usize>,
    pub fonts: Fonts,
    /// The content area, in client pixels.
    pub content: RECT,
    resize: Option<(i32, i32)>,
}

impl Form {
    pub fn new(controls: Vec<Control>, s: i32) -> Self {
        Self {
            hwnd: window::MAIN,
            s,
            controls,
            focus: None,
            fonts: draw::fonts(96 * s as u32),
            content: RECT::default(),
            resize: None,
        }
    }

    pub fn index(&self, id: u32) -> Option<usize> {
        if id == 0 { None } else { self.controls.iter().position(|c| c.id == id) }
    }

    pub fn get(&self, id: u32) -> Option<&Control> {
        self.index(id).map(|i| &self.controls[i])
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Control> {
        self.index(id).map(|i| &mut self.controls[i])
    }

    /// An edit box's or combo box's text, or another control's label.
    pub fn text(&self, id: u32) -> String {
        self.get(id).map(Control::shown_text).unwrap_or_default()
    }

    /// The text as a number, if it is one.
    pub fn number(&self, id: u32) -> Option<f64> {
        self.text(id).trim().parse::<f64>().ok().filter(|v| v.is_finite())
    }

    pub fn set_text(&mut self, id: u32, text: &str) {
        let Some(i) = self.index(id) else { return };
        match &mut self.controls[i].kind {
            Kind::Edit { field, scroll } | Kind::Combo { field, scroll, .. } => {
                field.set_text(text);
                *scroll = 0;
                self.fix_scroll(i);
            }
            _ => self.controls[i].text = text.into(),
        }
    }

    pub fn checked(&self, id: u32) -> bool {
        self.get(id).is_some_and(Control::is_checked)
    }

    /// Checks or clears a check box, radio button or toggle; checking a
    /// radio button clears the others of its group.
    pub fn set_checked(&mut self, id: u32, on: bool) {
        let Some(i) = self.index(id) else { return };
        self.set_checked_at(i, on);
    }

    fn set_checked_at(&mut self, i: usize, on: bool) {
        let group = match &mut self.controls[i].kind {
            Kind::Check { checked } => {
                *checked = on;
                None
            }
            Kind::Toggle { on: o, .. } => {
                *o = on;
                None
            }
            Kind::Radio { checked, group } => {
                *checked = on;
                on.then_some(*group)
            }
            _ => None,
        };
        if let Some(g) = group {
            for (j, c) in self.controls.iter_mut().enumerate() {
                if let Kind::Radio { checked, group } = &mut c.kind
                    && *group == g
                    && j != i
                {
                    *checked = false;
                }
            }
        }
    }

    pub fn set_enabled(&mut self, id: u32, on: bool) {
        if let Some(c) = self.get_mut(id) {
            c.enabled = on;
        }
    }

    pub fn enabled(&self, id: u32) -> bool {
        self.get(id).is_some_and(|c| c.enabled)
    }

    /// Moves the focus to `id`, selecting an edit box's text, as Tab does.
    pub fn focus_on(&mut self, id: u32) {
        if let Some(i) = self.index(id) {
            self.focus_select(i);
        }
    }

    fn focus_select(&mut self, i: usize) {
        self.focus = Some(i);
        if let Kind::Edit { field, .. } | Kind::Combo { field, editable: true, .. } = &mut self.controls[i].kind {
            field.select_all();
            self.fix_scroll(i);
        }
    }

    pub fn select_all(&mut self, id: u32) {
        if let Some(Kind::Edit { field, .. } | Kind::Combo { field, .. }) = self.get_mut(id).map(|c| &mut c.kind) {
            field.select_all();
        }
    }

    pub fn items(&self, id: u32) -> &[String] {
        match self.get(id).map(|c| &c.kind) {
            Some(Kind::Combo { items, .. }) => items,
            _ => &[],
        }
    }

    /// A list box's lines and chosen line, which scrolls into view.
    pub fn set_list(&mut self, id: u32, items: Vec<Item>, sel: Option<usize>) {
        let Some(i) = self.index(id) else { return };
        if let Kind::List { items: it, sel: s, .. } = &mut self.controls[i].kind {
            *it = items;
            *s = sel;
        }
        self.sync_list(i);
        if let (Some(k), Kind::List { bar, .. }) = (sel, &mut self.controls[i].kind) {
            bar.show(k as i32);
        }
    }

    /// Asks for the content to become `w` x `h` (at 100%).
    pub fn set_size(&mut self, w: i32, h: i32) {
        self.resize = Some((w, h));
    }

    /// A rectangle at 100% in content coordinates, in client pixels.
    pub fn px(&self, r: RECT) -> RECT {
        offset(scaled(r, self.s), self.content.left, self.content.top)
    }

    /// Control `i`'s rectangle in client pixels.
    pub fn rect(&self, i: usize) -> RECT {
        match self.controls[i].kind {
            Kind::Custom { fill: true, .. } => self.content,
            _ => self.px(self.controls[i].rect),
        }
    }

    fn focusable(&self, i: usize) -> bool {
        let c = &self.controls[i];
        c.enabled
            && !c.no_focus
            && match c.kind {
                Kind::Button { .. }
                | Kind::Check { .. }
                | Kind::Radio { .. }
                | Kind::Edit { .. }
                | Kind::Combo { .. }
                | Kind::List { .. }
                | Kind::Toggle { .. } => true,
                Kind::Custom { focusable, .. } => focusable,
                _ => false,
            }
    }

    /// A radio group has one tab stop: its checked button, or its first
    /// one while none is checked.
    fn tab_stop(&self, i: usize) -> bool {
        if !self.focusable(i) {
            return false;
        }
        let Kind::Radio { checked, group } = self.controls[i].kind else { return true };
        if checked {
            return true;
        }
        let members: Vec<usize> = (0..self.controls.len())
            .filter(|&j| matches!(self.controls[j].kind, Kind::Radio { group: g, .. } if g == group))
            .filter(|&j| self.focusable(j))
            .collect();
        let any_checked = members.iter().any(|&j| matches!(self.controls[j].kind, Kind::Radio { checked: true, .. }));
        !any_checked && members.first() == Some(&i)
    }

    /// Tab (forward) or Shift+Tab: the next tab stop, wrapping.
    pub fn tab(&mut self, back: bool) -> Option<usize> {
        let n = self.controls.len();
        if n == 0 {
            return None;
        }
        let start = self.focus.unwrap_or(if back { 0 } else { n - 1 });
        for k in 1..=n {
            let i = if back { (start + n * 2 - k) % n } else { (start + k) % n };
            if self.tab_stop(i) {
                self.focus_select(i);
                return Some(i);
            }
        }
        None
    }

    /// The radio button after (`dir` 1) or before (-1) `i` in its group,
    /// wrapping, skipping disabled ones.
    fn radio_step(&self, i: usize, dir: i32) -> Option<usize> {
        let Kind::Radio { group, .. } = self.controls[i].kind else { return None };
        let members: Vec<usize> = (0..self.controls.len())
            .filter(|&j| matches!(self.controls[j].kind, Kind::Radio { group: g, .. } if g == group))
            .filter(|&j| self.focusable(j) || j == i)
            .collect();
        let at = members.iter().position(|&j| j == i)? as i32;
        let n = members.len() as i32;
        let next = members[(at + dir).rem_euclid(n) as usize];
        (next != i).then_some(next)
    }

    /// The control a mnemonic letter acts on: the control itself, or for
    /// a label or group box the next control that takes the focus.
    /// Several with one letter take turns, from the focus on.
    fn mnemonic_target(&self, ch: char) -> Option<usize> {
        let ch = ch.to_ascii_lowercase();
        let n = self.controls.len();
        let start = self.focus.map_or(0, |f| f + 1);
        for k in 0..n {
            let j = (start + k) % n;
            let c = &self.controls[j];
            if !c.enabled || c.takes_text() || matches!(c.kind, Kind::List { .. }) || mnemonic(&c.text) != Some(ch) {
                continue;
            }
            return match c.kind {
                Kind::Label { .. } | Kind::Group => (j + 1..n).find(|&i| self.focusable(i)),
                _ => Some(j),
            };
        }
        None
    }

    fn default_button(&self) -> Option<usize> {
        self.controls.iter().position(|c| matches!(c.kind, Kind::Button { default: true }) && c.enabled)
    }

    /// The text box of an edit box or editable combo box, in client
    /// pixels.
    fn text_area(&self, i: usize) -> RECT {
        let r = self.rect(i);
        let s = self.s;
        let inner = inset(r, 2 * s);
        let right = match self.controls[i].kind {
            Kind::Combo { .. } => inner.right - COMBO_BUTTON * s - s,
            _ => inner.right - s,
        };
        rc(inner.left + TEXT_MARGIN * s, inner.top, right, inner.bottom)
    }

    fn combo_button(&self, i: usize) -> RECT {
        let inner = inset(self.rect(i), 2 * self.s);
        rc(inner.right - COMBO_BUTTON * self.s, inner.top, inner.right, inner.bottom)
    }

    /// Scrolls an edit box's text so its caret shows.
    fn fix_scroll(&mut self, i: usize) {
        let area = self.text_area(i);
        let font = self.fonts.normal;
        if let Kind::Edit { field, scroll } | Kind::Combo { field, scroll, .. } = &mut self.controls[i].kind {
            let edges = draw::char_edges(font, &field.text());
            let w = width(&area).max(1);
            let x = edges[field.caret().min(edges.len() - 1)];
            let total = *edges.last().unwrap_or(&0);
            if x - *scroll > w - self.s {
                *scroll = x - w + self.s;
            }
            if x < *scroll {
                *scroll = x;
            }
            *scroll = (*scroll).min((total - w + self.s).max(0)).max(0);
        }
    }

    /// The caret and the text's area in an edit box or editable combo
    /// box; `None` for other controls.
    fn field_caret(&self, i: usize) -> Option<(Rect, Rect)> {
        if !self.controls[i].takes_text() {
            return None;
        }
        let area = self.text_area(i);
        let (Kind::Edit { field, scroll } | Kind::Combo { field, scroll, .. }) = &self.controls[i].kind else {
            return None;
        };
        let edges = draw::char_edges(self.fonts.normal, &field.text());
        let x = area.left - *scroll + edges[field.caret().min(edges.len() - 1)];
        let y = area.top + (height(&area) - self.fonts.line) / 2;
        Some((Rect::new(x, y, 1, self.fonts.line), Rect::new(area.left, area.top, width(&area), height(&area))))
    }

    /// A list box's lines area, line height and lines shown.
    fn list_metrics(&self, i: usize) -> (RECT, i32, i32) {
        let inner = inset(self.rect(i), 2 * self.s);
        let Kind::List { items, bar, .. } = &self.controls[i].kind else { return (inner, 1, 1) };
        let line = list_line(items, self.fonts.line, self.s);
        let rows = (height(&inner) / line).max(1);
        let lines = if bar.total > rows {
            rc(inner.left, inner.top, inner.right - SCROLL_W * self.s, inner.bottom)
        } else {
            inner
        };
        (lines, line, rows)
    }

    fn sync_list(&mut self, i: usize) {
        let (_, _, rows) = self.list_metrics(i);
        if let Kind::List { items, bar, .. } = &mut self.controls[i].kind {
            bar.total = items.len() as i32;
            bar.page = rows;
            bar.set_pos(bar.pos);
        }
    }
}

/// A list's line height: room for a 16-pixel icon if any line has one.
fn list_line(items: &[Item], font_line: i32, s: i32) -> i32 {
    if items.iter().any(|it| it.icon.is_some()) { font_line.max(16 * s) + 4 * s } else { font_line }
}

/// What the mouse holds down in a panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// The close button, and whether the pointer is over it.
    Close(bool),
    /// A button, check box, radio button or toggle.
    Control(usize, bool),
    /// Selecting text in an edit box.
    Text(usize),
    /// A list's scroll-bar thumb: the position and pointer y it started at.
    Thumb(usize, i32, i32),
    /// A list's scroll-bar arrow or track.
    Bar(usize, ScrollPart),
    /// Choosing lines in a list.
    Rows(usize),
    Custom(usize),
}

/// A combo box's open drop-down list.
struct Drop {
    /// The popup showing it, once there is one.
    window: Option<window::Id>,
    ctl: usize,
    hover: Option<usize>,
    bar: ScrollBar,
    line: i32,
    /// Where the list is, in the panel's pixels.
    rect: RECT,
    /// The thumb held: position and pointer y it started at.
    thumb: Option<(i32, i32)>,
}

/// Work that runs after a panel's state is released.
enum Op {
    OpenDrop(usize),
    CloseDrop,
    Close,
    Later(Box<dyn FnOnce()>),
    /// Gives activation back to the main window: Esc in a tool window.
    ReturnFocus,
    Resize,
}

struct Panel {
    spec: Spec,
    form: Form,
    logic: Box<dyn Logic>,
    /// A dialog's caption is active.
    active: bool,
    has_focus: bool,
    press: Option<Press>,
    /// Space held on a button.
    key_press: Option<usize>,
    drop: Option<Drop>,
    ops: Vec<Op>,
    /// A dialog's modal loop ends.
    done: bool,
    caret_on: bool,
    /// The client area's size in pixels.
    size: (i32, i32),
    /// When the caret next turns on or off.
    blink: Instant,
    /// The part of a line the wheel has turned and not yet scrolled.
    wheel: f32,
    /// Alt was held at the last key: what is typed with it is a mnemonic.
    alt: bool,
    // ponytail: this panel only; SDL's clipboard in milestone 5
    clipboard: String,
}

fn scale_for(dpi: u32) -> i32 {
    (((dpi + 48) / 96) as i32).max(1)
}

impl Panel {
    /// A panel at `dpi`, with the focus on the control `focus` names, else on
    /// the first tab stop.
    fn new(spec: Spec, controls: Vec<Control>, focus: Option<u32>, logic: Box<dyn Logic>, dpi: u32) -> Self {
        let mut p = Panel {
            form: Form::new(controls, scale_for(dpi)),
            spec,
            logic,
            active: true,
            has_focus: true,
            press: None,
            key_press: None,
            drop: None,
            ops: Vec::new(),
            done: false,
            caret_on: true,
            size: (0, 0),
            blink: Instant::now() + BLINK,
            wheel: 0.0,
            alt: false,
            clipboard: String::new(),
        };
        p.set_scale(dpi);
        match focus.and_then(|id| p.form.index(id)) {
            Some(i) => p.form.focus_select(i),
            None => {
                if p.form.controls.iter().any(|c| !c.no_focus && c.interactive()) {
                    p.form.tab(false);
                }
            }
        }
        p
    }

    /// The scale, fonts and size for `dpi`, laid out.
    fn set_scale(&mut self, dpi: u32) {
        let s = scale_for(dpi);
        self.form.s = s;
        // The layouts are made for 96 dots per scale step: text at a higher
        // real dpi (120 at 1.25, where the scale is 1) would not fit its boxes.
        self.form.fonts = draw::fonts(dpi.min(96 * s as u32));
        self.size = Panel::window_size(self.spec.style, self.spec.size, s);
        self.layout();
    }

    fn s(&self) -> i32 {
        self.form.s
    }

    /// The window's size for a content size at 100%.
    fn window_size(style: Style, (w, h): (i32, i32), s: i32) -> (i32, i32) {
        let b = style.border() * s;
        (w * s + 2 * b, h * s + 2 * b + style.caption() * s)
    }

    fn caption_rect(&self) -> RECT {
        let s = self.s();
        let b = self.spec.style.border() * s;
        rc(b, b, self.size.0 - b, b + self.spec.style.caption() * s)
    }

    fn close_rect(&self) -> RECT {
        let s = self.s();
        let c = self.caption_rect();
        let ((bw, bh), _) = self.spec.style.close_button();
        let top = c.top + 2 * s;
        rc(c.right - 2 * s - bw * s, top, c.right - 2 * s, top + bh * s)
    }

    fn layout(&mut self) {
        let s = self.s();
        let b = self.spec.style.border() * s;
        let top = b + self.spec.style.caption() * s;
        self.form.content = rc(b, top, (self.size.0 - b).max(b), (self.size.1 - b).max(top));
        for i in 0..self.form.controls.len() {
            if matches!(self.form.controls[i].kind, Kind::List { .. }) {
                self.form.sync_list(i);
            }
        }
    }

    /// Focus cues show in a dialog, and in a tool window that has the
    /// keyboard.
    fn show_focus(&self) -> bool {
        !self.spec.style.is_tool() || self.has_focus
    }

    fn fire(&mut self, id: u32, e: Event) -> bool {
        let a = self.logic.event(&mut self.form, id, e);
        self.act(a)
    }

    /// Carries out an action; false when it was `Pass`.
    fn act(&mut self, a: Action) -> bool {
        match a {
            Action::None => {}
            Action::Pass => return false,
            Action::Close => self.ops.push(Op::Close),
            Action::Later(f) => self.ops.push(Op::Later(f)),
        }
        if self.form.resize.is_some() {
            self.ops.push(Op::Resize);
        }
        true
    }

    /// A button, check box, radio button or toggle was pressed.
    fn activate(&mut self, i: usize) {
        let id = self.form.controls[i].id;
        match self.form.controls[i].kind {
            Kind::Check { checked } => self.form.set_checked_at(i, !checked),
            Kind::Toggle { on, .. } => self.form.set_checked_at(i, !on),
            Kind::Radio { .. } => self.form.set_checked_at(i, true),
            _ => {}
        }
        self.fire(id, Event::Click);
    }

    /// Cancel: the close button, Esc, Alt+F4.
    fn cancel(&mut self) {
        if !self.spec.can_close {
            return;
        }
        if let Some(i) = self.form.index(IDCANCEL)
            && !self.form.controls[i].enabled
        {
            return;
        }
        self.fire(IDCANCEL, Event::Click);
    }

    /// The sizing border of a sizable tool window at `(x, y)`.
    fn border_at(&self, x: i32, y: i32) -> Option<u32> {
        let (s, (w, h)) = (self.s(), self.size);
        (self.spec.style == Style::ToolSizable).then(|| sizing_hit(x, y, w, h, 4 * s, 19 * s)).flatten()
    }

    fn hit_control(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.form.controls.len()).rev().find(|&i| {
            let c = &self.form.controls[i];
            c.interactive() && (c.enabled || c.wake) && contains(&self.form.rect(i), x, y)
        })
    }

    fn take_focus(&mut self, i: usize) {
        if self.form.focusable(i) {
            self.form.focus = Some(i);
        }
    }

    fn text_index(&self, i: usize, x: i32) -> usize {
        let area = self.form.text_area(i);
        match &self.form.controls[i].kind {
            Kind::Edit { field, scroll } | Kind::Combo { field, scroll, .. } => {
                let edges = draw::char_edges(self.form.fonts.normal, &field.text());
                TextField::index_at(&edges, x - area.left + scroll)
            }
            _ => 0,
        }
    }

    fn field_mut(&mut self, i: usize) -> Option<&mut TextField> {
        match &mut self.form.controls[i].kind {
            Kind::Edit { field, .. } | Kind::Combo { field, .. } => Some(field),
            _ => None,
        }
    }

    fn mouse_down(&mut self, x: i32, y: i32, double: bool, shift: bool) {
        self.caret_on = true;
        if self.drop.is_some() {
            self.ops.push(Op::CloseDrop);
            return;
        }
        if self.spec.can_close && contains(&self.close_rect(), x, y) {
            self.press = Some(Press::Close(true));
            return;
        }
        let Some(i) = self.hit_control(x, y) else { return };
        if !self.form.controls[i].enabled {
            let id = self.form.controls[i].id;
            self.fire(id, Event::Click);
            return;
        }
        let r = self.form.rect(i);
        let s = self.s();
        match &self.form.controls[i].kind {
            Kind::Button { .. } | Kind::Check { .. } | Kind::Radio { .. } | Kind::Toggle { .. } => {
                self.take_focus(i);
                self.press = Some(Press::Control(i, true));
            }
            Kind::Combo { editable, .. } if !*editable || contains(&self.form.combo_button(i), x, y) => {
                self.take_focus(i);
                self.ops.push(Op::OpenDrop(i));
            }
            Kind::Edit { .. } | Kind::Combo { .. } => {
                self.take_focus(i);
                let k = self.text_index(i, x);
                if let Some(f) = self.field_mut(i) {
                    if double { f.select_word(k) } else { f.move_to(k, shift) }
                }
                self.form.fix_scroll(i);
                self.press = Some(Press::Text(i));
            }
            Kind::List { .. } => {
                self.take_focus(i);
                let (lines, line, _) = self.form.list_metrics(i);
                let inner = inset(r, 2 * s);
                if x >= lines.right {
                    let Kind::List { bar, .. } = &mut self.form.controls[i].kind else { return };
                    let part = bar.part(y - inner.top, height(&inner), SCROLL_W * s);
                    if part == ScrollPart::Thumb {
                        self.press = Some(Press::Thumb(i, bar.pos, y));
                    } else {
                        bar.apply(part);
                        self.press = Some(Press::Bar(i, part));
                    }
                } else {
                    self.list_pick(i, y, lines, line, double);
                    self.press = Some(Press::Rows(i));
                }
            }
            Kind::Custom { .. } => {
                self.take_focus(i);
                let id = self.form.controls[i].id;
                let m = if double { Mouse::DoubleClick } else { Mouse::Down };
                self.fire(id, Event::Mouse(m, x - r.left, y - r.top));
                self.press = Some(Press::Custom(i));
            }
            _ => {}
        }
    }

    /// Chooses the list line at `y`.
    fn list_pick(&mut self, i: usize, y: i32, lines: RECT, line: i32, double: bool) {
        let id = self.form.controls[i].id;
        let Kind::List { items, sel, bar, .. } = &mut self.form.controls[i].kind else { return };
        if y < lines.top || y >= lines.bottom {
            return;
        }
        let k = ((y - lines.top) / line + bar.pos) as usize;
        if k >= items.len() {
            return;
        }
        let changed = *sel != Some(k);
        *sel = Some(k);
        if changed {
            self.fire(id, Event::Selected(k));
        }
        if double {
            self.fire(id, Event::Activate(k));
        }
    }

    fn mouse_move(&mut self, x: i32, y: i32) {
        let s = self.s();
        match self.press {
            Some(Press::Close(over)) => {
                let now = contains(&self.close_rect(), x, y);
                if now != over {
                    self.press = Some(Press::Close(now));
                }
            }
            Some(Press::Control(i, over)) => {
                let now = contains(&self.form.rect(i), x, y);
                if now != over {
                    self.press = Some(Press::Control(i, now));
                }
            }
            Some(Press::Text(i)) => {
                let k = self.text_index(i, x);
                if let Some(f) = self.field_mut(i) {
                    f.move_to(k, true);
                }
                self.form.fix_scroll(i);
            }
            Some(Press::Thumb(i, from, y0)) => {
                let inner = inset(self.form.rect(i), 2 * s);
                if let Kind::List { bar, .. } = &mut self.form.controls[i].kind {
                    let pos = bar.drag(from, y - y0, height(&inner), SCROLL_W * s);
                    bar.set_pos(pos);
                }
            }
            Some(Press::Rows(i)) => {
                let (lines, line, _) = self.form.list_metrics(i);
                self.list_pick(i, y, lines, line, false);
            }
            Some(Press::Custom(i)) => {
                let r = self.form.rect(i);
                let id = self.form.controls[i].id;
                self.fire(id, Event::Mouse(Mouse::Move, x - r.left, y - r.top));
            }
            Some(Press::Bar(..)) | None => {}
        }
    }

    fn mouse_up(&mut self, x: i32, y: i32) {
        let Some(press) = self.press.take() else { return };
        match press {
            Press::Close(true) => self.cancel(),
            Press::Control(i, true) => self.activate(i),
            Press::Custom(i) => {
                let r = self.form.rect(i);
                let id = self.form.controls[i].id;
                self.fire(id, Event::Mouse(Mouse::Up, x - r.left, y - r.top));
            }
            _ => {}
        }
    }

    fn wheel(&mut self, x: i32, y: i32, lines: i32) {
        let Some(i) = self.hit_control(x, y) else { return };
        if let Kind::List { bar, .. } = &mut self.form.controls[i].kind {
            bar.set_pos(bar.pos + lines);
        }
    }

    // ---- Keyboard.

    fn key(&mut self, vk: VIRTUAL_KEY, alt: bool, ctrl: bool, shift: bool) -> bool {
        self.caret_on = true;
        if self.drop.is_some() {
            return self.drop_key(vk, alt, ctrl, shift);
        }
        let focus = self.form.focus;
        let combo = focus.filter(|&i| matches!(self.form.controls[i].kind, Kind::Combo { .. }));
        if let Some(i) = combo
            && ((alt && (vk == VK_DOWN || vk == VK_UP)) || (vk == VK_F4 && !alt))
        {
            self.ops.push(Op::OpenDrop(i));
            return true;
        }
        if alt {
            if vk == VK_F4 {
                self.cancel();
                return true;
            }
            return false;
        }
        match vk {
            VK_TAB => {
                self.form.tab(shift);
                return true;
            }
            VK_ESCAPE => {
                if self.spec.style.is_tool() {
                    self.ops.push(Op::ReturnFocus);
                } else {
                    self.cancel();
                }
                return true;
            }
            VK_RETURN => {
                self.enter();
                return true;
            }
            _ => {}
        }
        let Some(i) = focus else { return false };
        let id = self.form.controls[i].id;
        if vk == VK_SPACE {
            match self.form.controls[i].kind {
                Kind::Button { .. } | Kind::Check { .. } | Kind::Toggle { .. } => {
                    self.key_press = Some(i);
                    return true;
                }
                Kind::Radio { checked: false, .. } => {
                    self.activate(i);
                    return true;
                }
                _ => {}
            }
        }
        match &self.form.controls[i].kind {
            Kind::Radio { .. } => {
                let dir = match vk {
                    VK_DOWN | VK_RIGHT => 1,
                    VK_UP | VK_LEFT => -1,
                    _ => return false,
                };
                if let Some(j) = self.form.radio_step(i, dir) {
                    self.form.focus = Some(j);
                    self.activate(j);
                }
                true
            }
            Kind::Combo { .. } if vk == VK_UP || vk == VK_DOWN => {
                self.combo_step(i, if vk == VK_DOWN { 1 } else { -1 });
                true
            }
            Kind::Edit { .. } | Kind::Combo { editable: true, .. } => self.edit_key(i, vk, ctrl, shift),
            Kind::List { items, sel, bar, .. } => {
                let n = items.len() as i32;
                if n == 0 {
                    return false;
                }
                let cur = sel.map_or(-1, |k| k as i32);
                let page = bar.page.max(1);
                let id = self.form.controls[i].id;
                let to = match vk {
                    VK_UP => cur - 1,
                    VK_DOWN => cur + 1,
                    VK_PRIOR => cur - page + 1,
                    VK_NEXT => cur + page - 1,
                    VK_HOME => 0,
                    VK_END => n - 1,
                    _ => return false,
                };
                let to = to.clamp(0, n - 1) as usize;
                if let Kind::List { sel, bar, .. } = &mut self.form.controls[i].kind {
                    *sel = Some(to);
                    bar.show(to as i32);
                }
                if to as i32 != cur {
                    self.fire(id, Event::Selected(to));
                }
                true
            }
            Kind::Custom { .. } => self.fire(id, Event::Key(vk.0)),
            _ => false,
        }
    }

    fn key_up(&mut self, vk: VIRTUAL_KEY) {
        if vk == VK_SPACE
            && let Some(i) = self.key_press.take()
        {
            self.activate(i);
        }
    }

    fn enter(&mut self) {
        if let Some(i) = self.form.focus {
            let id = self.form.controls[i].id;
            match &self.form.controls[i].kind {
                Kind::Button { .. } => {
                    self.activate(i);
                    return;
                }
                Kind::List { sel: Some(k), .. } => {
                    let k = *k;
                    self.fire(id, Event::Activate(k));
                    return;
                }
                _ => {}
            }
            // A combo box or a custom control may take Enter itself.
            let event = match self.form.controls[i].kind {
                Kind::Combo { .. } => Some(Event::Commit),
                Kind::Custom { .. } => Some(Event::Key(VK_RETURN.0)),
                _ => None,
            };
            if let Some(e) = event
                && self.fire(id, e)
            {
                return;
            }
        }
        if let Some(d) = self.form.default_button() {
            self.activate(d);
        }
    }

    fn edit_key(&mut self, i: usize, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
        let id = self.form.controls[i].id;
        // Borrowed from the form alone, so that the clipboard stays free.
        let (Kind::Edit { field: f, .. } | Kind::Combo { field: f, .. }) = &mut self.form.controls[i].kind else {
            return false;
        };
        let changed = match vk {
            VK_LEFT => {
                f.left(shift, ctrl);
                false
            }
            VK_RIGHT => {
                f.right(shift, ctrl);
                false
            }
            VK_HOME => {
                f.move_to(0, shift);
                false
            }
            VK_END => {
                let n = f.len();
                f.move_to(n, shift);
                false
            }
            VK_BACK => f.backspace(),
            VK_DELETE if shift => {
                set_clipboard_text(&mut self.clipboard, &f.selected());
                f.delete()
            }
            VK_DELETE => f.delete(),
            VK_INSERT if ctrl => {
                set_clipboard_text(&mut self.clipboard, &f.selected());
                false
            }
            VK_INSERT if shift => f.insert(&self.clipboard),
            _ if ctrl && vk.0 == u16::from(b'A') => {
                f.select_all();
                false
            }
            _ if ctrl && vk.0 == u16::from(b'C') => {
                set_clipboard_text(&mut self.clipboard, &f.selected());
                false
            }
            _ if ctrl && vk.0 == u16::from(b'X') => {
                let sel = f.selected();
                if !sel.is_empty() {
                    set_clipboard_text(&mut self.clipboard, &sel);
                }
                f.delete()
            }
            _ if ctrl && vk.0 == u16::from(b'V') => f.insert(&self.clipboard),
            _ => return false,
        };
        self.form.fix_scroll(i);
        if changed {
            self.fire(id, Event::Changed);
        }
        true
    }

    fn char(&mut self, ch: char) {
        self.caret_on = true;
        if (ch as u32) < 0x20 || ch == '\u{7F}' {
            return;
        }
        if let Some(d) = &self.drop {
            let i = d.ctl;
            if !self.form.controls[i].takes_text() {
                self.drop_jump(ch);
                return;
            }
        }
        let Some(i) = self.form.focus else {
            self.mnemonic(ch);
            return;
        };
        let id = self.form.controls[i].id;
        if self.form.controls[i].takes_text() {
            let mut buf = [0u8; 4];
            let changed = self.field_mut(i).is_some_and(|f| f.insert(ch.encode_utf8(&mut buf)));
            self.form.fix_scroll(i);
            if changed {
                self.fire(id, Event::Changed);
            }
            return;
        }
        if let Kind::Combo { items, .. } = &self.form.controls[i].kind {
            let cur = self.combo_sel(i);
            if let Some(k) = jump(items, cur, ch) {
                self.combo_choose(i, k);
            }
            return;
        }
        self.mnemonic(ch);
    }

    fn mnemonic(&mut self, ch: char) -> bool {
        let Some(i) = self.form.mnemonic_target(ch) else { return false };
        match self.form.controls[i].kind {
            Kind::Button { .. } => {
                self.take_focus(i);
                self.activate(i);
            }
            Kind::Check { .. } | Kind::Toggle { .. } => {
                self.take_focus(i);
                self.activate(i);
            }
            Kind::Radio { .. } => {
                self.take_focus(i);
                self.activate(i);
            }
            // A custom control that takes no focus acts at once.
            Kind::Custom { focusable: false, .. } => {
                let id = self.form.controls[i].id;
                self.fire(id, Event::Click);
            }
            _ => self.form.focus_select(i),
        }
        true
    }

    // ---- Combo boxes.

    /// The line matching a combo box's text.
    fn combo_sel(&self, i: usize) -> Option<usize> {
        let Kind::Combo { field, items, .. } = &self.form.controls[i].kind else { return None };
        let t = field.text();
        items.iter().position(|it| it.eq_ignore_ascii_case(&t))
    }

    fn combo_choose(&mut self, i: usize, k: usize) {
        let id = self.form.controls[i].id;
        if let Kind::Combo { field, items, scroll, .. } = &mut self.form.controls[i].kind {
            let Some(text) = items.get(k) else { return };
            field.set_text(text);
            field.select_all();
            *scroll = 0;
        }
        self.form.fix_scroll(i);
        self.fire(id, Event::Selected(k));
    }

    fn combo_step(&mut self, i: usize, dir: i32) {
        let n = self.form.items(self.form.controls[i].id).len() as i32;
        if n == 0 {
            return;
        }
        let k = match self.combo_sel(i) {
            Some(k) => (k as i32 + dir).clamp(0, n - 1),
            None => 0,
        } as usize;
        if Some(k) != self.combo_sel(i) {
            self.combo_choose(i, k);
        }
    }

    fn drop_key(&mut self, vk: VIRTUAL_KEY, alt: bool, ctrl: bool, shift: bool) -> bool {
        let Some(d) = &mut self.drop else { return false };
        let n = d.bar.total;
        let cur = d.hover.map_or(-1, |k| k as i32);
        let page = d.bar.page.max(1);
        let to = match vk {
            VK_UP if alt => return self.drop_choose(),
            VK_DOWN if alt => return self.drop_choose(),
            VK_F4 => return self.drop_choose(),
            VK_RETURN => return self.drop_choose(),
            VK_ESCAPE => {
                self.ops.push(Op::CloseDrop);
                return true;
            }
            VK_TAB => {
                self.drop_choose();
                self.form.tab(shift);
                return true;
            }
            VK_UP => cur - 1,
            VK_DOWN => cur + 1,
            VK_PRIOR => cur - page + 1,
            VK_NEXT => cur + page - 1,
            VK_HOME => 0,
            VK_END => n - 1,
            _ => {
                let i = d.ctl;
                return self.form.controls[i].takes_text() && self.edit_key(i, vk, ctrl, shift);
            }
        };
        if n > 0 {
            let to = to.clamp(0, n - 1);
            d.hover = Some(to as usize);
            d.bar.show(to);
        }
        true
    }

    fn drop_jump(&mut self, ch: char) {
        let Some(d) = &self.drop else { return };
        let (i, cur) = (d.ctl, d.hover);
        let Kind::Combo { items, .. } = &self.form.controls[i].kind else { return };
        if let Some(k) = jump(items, cur, ch)
            && let Some(d) = &mut self.drop
        {
            d.hover = Some(k);
            d.bar.show(k as i32);
        }
    }

    /// Takes the highlighted line and closes the list.
    fn drop_choose(&mut self) -> bool {
        let Some(d) = &self.drop else { return false };
        let (i, hover) = (d.ctl, d.hover);
        self.ops.push(Op::CloseDrop);
        if let Some(k) = hover {
            self.combo_choose(i, k);
        }
        true
    }

    fn drop_mouse(&mut self, m: Mouse, x: i32, y: i32) {
        let s = self.s();
        let Some(d) = &mut self.drop else { return };
        let r = rc(0, 0, width(&d.rect), height(&d.rect));
        let inner = inset(r, s);
        let need_bar = d.bar.total > d.bar.page;
        let lines = if need_bar { rc(inner.left, inner.top, inner.right - SCROLL_W * s, inner.bottom) } else { inner };
        let row = |y: i32, d: &Drop| {
            let k = (y - lines.top) / d.line + d.bar.pos;
            (y >= lines.top && y < lines.bottom && k < d.bar.total).then_some(k as usize)
        };
        match m {
            Mouse::Move => {
                if let Some((from, y0)) = d.thumb {
                    let pos = d.bar.drag(from, y - y0, height(&inner), SCROLL_W * s);
                    d.bar.set_pos(pos);
                } else if contains(&lines, x, y)
                    && let Some(k) = row(y, d)
                {
                    d.hover = Some(k);
                }
            }
            Mouse::Down | Mouse::DoubleClick => {
                if !contains(&r, x, y) {
                    self.ops.push(Op::CloseDrop);
                    return;
                }
                if need_bar && x >= lines.right {
                    let part = d.bar.part(y - inner.top, height(&inner), SCROLL_W * s);
                    if part == ScrollPart::Thumb {
                        d.thumb = Some((d.bar.pos, y));
                    } else {
                        d.bar.apply(part);
                    }
                } else if let Some(k) = row(y, d) {
                    d.hover = Some(k);
                }
            }
            Mouse::Up => {
                if d.thumb.take().is_some() {
                    return;
                }
                if contains(&lines, x, y) && row(y, d).is_some() {
                    self.drop_choose();
                }
            }
        }
    }

    fn drop_wheel(&mut self, lines: i32) {
        if let Some(d) = &mut self.drop {
            d.bar.set_pos(d.bar.pos + lines);
        }
    }

    // ---- Events.

    /// One event of the panel's own window, positions in its pixels.
    fn event(&mut self, e: &window::Event) {
        match *e {
            window::Event::Button { button, down, clicks, x, y, mods, .. } => {
                let left = button == MouseButton::Left;
                if self.drop.is_some() {
                    // An open list has the pointer, as with a capture: a
                    // press outside it, or in another window, closes it.
                    if left || down {
                        self.list_mouse(if down { Mouse::Down } else { Mouse::Up }, x, y);
                    }
                } else if left && down {
                    self.mouse_down(x, y, clicks >= 2 && clicks % 2 == 0, mods.shift);
                } else if left {
                    self.mouse_up(x, y);
                }
            }
            window::Event::Move { x, y, .. } => {
                if self.drop.is_some() {
                    self.list_mouse(Mouse::Move, x, y);
                } else {
                    self.mouse_move(x, y);
                }
            }
            window::Event::Wheel { dy, x, y, .. } => {
                let turned = self.wheel - dy * WHEEL_LINES;
                let lines = turned.trunc() as i32;
                self.wheel = turned.fract();
                if self.drop.is_some() {
                    self.drop_wheel(lines);
                } else {
                    self.wheel(x, y, lines);
                }
            }
            window::Event::Key { vk, down, mods, .. } => {
                self.alt = mods.alt;
                if !down {
                    self.key_up(vk);
                } else if !self.key(vk, mods.alt, mods.ctrl, mods.shift)
                    && mods.alt
                    && self.drop.is_none()
                    && let Ok(c) = u8::try_from(vk.0)
                    && (c.is_ascii_uppercase() || c.is_ascii_digit())
                {
                    self.mnemonic(char::from(c));
                }
            }
            window::Event::Text(ref text) => {
                if !self.alt {
                    text.chars().for_each(|c| self.char(c));
                }
            }
            window::Event::Focus(on) => {
                (self.active, self.has_focus) = (on, on);
                if on {
                    self.restart_caret();
                } else {
                    (self.press, self.key_press, self.alt) = (None, None, false);
                    if self.drop.is_some() {
                        self.ops.push(Op::CloseDrop);
                    }
                }
            }
            window::Event::Close => self.cancel(),
            _ => {}
        }
    }

    /// The pointer at a point of the panel, for the open list.
    fn list_mouse(&mut self, m: Mouse, x: i32, y: i32) {
        let Some(d) = &self.drop else { return };
        let (left, top) = (d.rect.left, d.rect.top);
        self.drop_mouse(m, x - left, y - top);
    }

    /// One event of the open list's popup, positions in its pixels.
    fn list_event(&mut self, e: &window::Event) {
        match *e {
            window::Event::Button { button: MouseButton::Left, down, x, y, .. } => {
                self.drop_mouse(if down { Mouse::Down } else { Mouse::Up }, x, y);
            }
            window::Event::Move { x, y, .. } => self.drop_mouse(Mouse::Move, x, y),
            window::Event::Wheel { .. } => self.event(e),
            // The system closes popups when another window gets the focus.
            window::Event::Close => self.ops.push(Op::CloseDrop),
            _ => {}
        }
    }

    fn restart_caret(&mut self) {
        self.caret_on = true;
        self.blink = Instant::now() + BLINK;
    }

    /// Turns the caret on or off when its time has come.
    fn tick(&mut self, now: Instant) {
        if self.has_focus && now >= self.blink {
            self.caret_on = !self.caret_on;
            self.blink = now + BLINK;
        }
    }

    // ---- Painting.

    fn paint(&mut self, p: &mut Painter) {
        let s = self.s();
        let t = p.t;
        let whole = rc(0, 0, self.size.0, self.size.1);
        p.fill(whole, t.face);
        p.window_edge(whole);
        let close = self.close_rect();
        let (_, glyph) = self.spec.style.close_button();
        let pressed = self.press == Some(Press::Close(true));
        let caption = Caption {
            rect: self.caption_rect(),
            title: &self.spec.title,
            active: self.active,
            icon: None,
            buttons: vec![(glyph, close, pressed)],
        };
        p.caption(&caption, self.form.fonts.bold);
        if !self.spec.can_close {
            p.caption_button(close, glyph, false, false);
        }
        let outline = match self.form.focus {
            Some(f) if matches!(self.form.controls[f].kind, Kind::Button { .. }) && self.show_focus() => Some(f),
            _ => self.form.default_button(),
        };
        for i in 0..self.form.controls.len() {
            self.paint_control(p, i, outline == Some(i));
        }
        let _ = s;
    }

    fn paint_control(&mut self, p: &mut Painter, i: usize, outline: bool) {
        let s = self.s();
        let t = p.t;
        let fonts = self.form.fonts;
        let focused = self.show_focus() && self.form.focus == Some(i);
        let pressed = self.press == Some(Press::Control(i, true)) || self.key_press == Some(i);
        let r = self.form.rect(i);
        let caret = focused && self.caret_on && self.has_focus;
        let c = &self.form.controls[i];
        match &c.kind {
            Kind::Label { align, wrap } => {
                // Wrapped text is prose, never a label with a mnemonic.
                let flags = if *wrap {
                    DT_WORDBREAK | DT_NOPREFIX | align.flags()
                } else {
                    DT_SINGLELINE | DT_VCENTER | align.flags()
                };
                p.label_with(r, &c.text, fonts.normal, c.enabled, flags);
            }
            Kind::Button { .. } => {
                let face = p.push_button(r, outline, pressed);
                let face = if pressed { offset(face, s, s) } else { face };
                p.label(face, &c.text, fonts.normal, c.enabled, Align::Center);
                if focused {
                    p.focus_rect(inset(offset(r, if pressed { s } else { 0 }, 0), 4 * s), t.text);
                }
            }
            Kind::Check { checked } => {
                p.check_box(r.left, r.top + (height(&r) - CHECK_SIZE * s) / 2, *checked, c.enabled, pressed);
                paint_option_text(p, rc(r.left + 17 * s, r.top, r.right, r.bottom), &c.text, fonts, c.enabled, focused);
            }
            Kind::Radio { checked, .. } => {
                p.radio(r.left, r.top + (height(&r) - RADIO_SIZE * s) / 2, *checked, c.enabled, pressed);
                paint_option_text(p, rc(r.left + 16 * s, r.top, r.right, r.bottom), &c.text, fonts, c.enabled, focused);
            }
            Kind::Group => p.group_box(r, &c.text, fonts.normal, fonts.line, c.enabled),
            Kind::Separator => {
                p.fill(rc(r.left, r.top, r.right, r.top + s), t.shadow);
                p.fill(rc(r.left, r.top + s, r.right, r.top + 2 * s), t.hilight);
            }
            Kind::Edit { field, scroll } => {
                p.sunken(r);
                p.fill(inset(r, 2 * s), if c.enabled { t.window } else { t.face });
                let area = self.form.text_area(i);
                paint_field(p, area, field, *scroll, fonts, c.enabled, focused, caret);
            }
            Kind::Combo { field, scroll, editable, .. } => {
                p.sunken(r);
                let inner = inset(r, 2 * s);
                p.fill(inner, if c.enabled { t.window } else { t.face });
                let btn = self.form.combo_button(i);
                let open = self.drop.as_ref().is_some_and(|d| d.ctl == i);
                p.fill(btn, t.face);
                let d = if open {
                    p.frame(btn, t.shadow);
                    s
                } else {
                    p.window_edge(btn);
                    0
                };
                let gx = btn.left + (width(&btn) - 7 * s) / 2 + d;
                let gy = btn.top + (height(&btn) - 4 * s) / 2 + d;
                let ink = if c.enabled { t.text } else { t.gray_text };
                p.glyph(&ARROW_DOWN, gx, gy, |ch| (ch == b'k').then_some(ink));
                if *editable {
                    let area = self.form.text_area(i);
                    paint_field(p, area, field, *scroll, fonts, c.enabled, focused, caret);
                } else {
                    let area = rc(inner.left + s, inner.top + s, btn.left - s, inner.bottom - s);
                    let mut ink = if c.enabled { t.window_text } else { t.gray_text };
                    if focused {
                        p.fill(area, t.selection);
                        ink = t.selection_text;
                    }
                    p.text(
                        rc(area.left + s, area.top, area.right, area.bottom),
                        &field.text(),
                        fonts.normal,
                        ink,
                        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
                    );
                    if focused {
                        p.focus_rect(area, t.selection_text);
                    }
                }
            }
            Kind::List { items, sel, bar, highlight } => {
                p.sunken(r);
                let inner = inset(r, 2 * s);
                let line = list_line(items, fonts.line, s);
                let shown = if *highlight { *sel } else { None };
                paint_list(p, inner, items, shown, *sel, focused, bar, line, fonts, c.enabled);
            }
            Kind::Toggle { on, art } => {
                p.fill(r, t.face);
                if *on {
                    p.toggled(r);
                } else if pressed {
                    p.ring(r, t.shadow, t.hilight);
                    p.ring(inset(r, s), t.dk_shadow, t.light);
                } else {
                    p.raised(r);
                }
                let (aw, ah) = art.size();
                let d = if *on || pressed { s } else { 0 };
                let x = r.left + (width(&r) - aw * s) / 2 + d;
                let y = r.top + (height(&r) - ah * s) / 2 + d;
                art.draw(p, x, y, c.enabled);
            }
            Kind::Image(art) => art.draw(p, r.left, r.top, c.enabled),
            Kind::Custom { .. } => {
                let id = c.id;
                self.logic.paint(p, &self.form, id, r);
            }
        }
    }

    fn paint_drop(&self, p: &mut Painter, w: i32, h: i32) {
        let Some(d) = &self.drop else { return };
        let s = self.s();
        let t = p.t;
        let whole = rc(0, 0, w, h);
        p.frame(whole, t.dk_shadow);
        let Kind::Combo { items, .. } = &self.form.controls[d.ctl].kind else { return };
        let items: Vec<Item> = items.iter().map(|it| Item { text: it.clone(), ..Default::default() }).collect();
        paint_list(p, inset(whole, s), &items, d.hover, None, false, &d.bar, d.line, self.form.fonts, true);
    }
}

/// A check box's or radio button's text, with its focus rectangle.
fn paint_option_text(p: &mut Painter, r: RECT, text: &str, fonts: Fonts, enabled: bool, focused: bool) {
    let s = p.s;
    p.label(r, text, fonts.normal, enabled, Align::Left);
    if focused {
        let (w, h) = draw::measure(fonts.normal, text, true);
        let top = r.top + (height(&r) - h) / 2;
        let t = p.t;
        p.focus_rect(rc(r.left - 2 * s, top - s, r.left + w + 2 * s, top + h + s), t.text);
    }
}

/// An edit box's text, selection and caret in `area`.
#[expect(clippy::too_many_arguments, reason = "the field's parts and how it shows")]
fn paint_field(
    p: &mut Painter,
    area: RECT,
    field: &TextField,
    scroll: i32,
    fonts: Fonts,
    enabled: bool,
    focused: bool,
    caret: bool,
) {
    let t = p.t;
    let s = p.s;
    let text = field.text();
    let edges = draw::char_edges(fonts.normal, &text);
    let line = fonts.line;
    let top = area.top + (height(&area) - line) / 2;
    let x0 = area.left - scroll;
    let flags = DT_SINGLELINE | DT_NOPREFIX | DT_LEFT | DT_NOCLIP;
    p.clip(Some(area));
    let ink = if enabled { t.window_text } else { t.gray_text };
    let end = *edges.last().unwrap_or(&0);
    p.text(rc(x0, top, x0 + end + 1, top + line), &text, fonts.normal, ink, flags);
    let sel = field.selection();
    if focused && !sel.is_empty() {
        let (a, b) = (x0 + edges[sel.start], x0 + edges[sel.end]);
        let band = rc(a.max(area.left), top, b.min(area.right), top + line);
        p.fill(band, t.selection);
        let part: String = text.chars().skip(sel.start).take(sel.len()).collect();
        p.text(rc(a, top, b + 1, top + line), &part, fonts.normal, t.selection_text, flags);
    }
    p.clip(None);
    if caret && sel.is_empty() {
        let x = x0 + edges[field.caret().min(edges.len() - 1)];
        if x >= area.left && x < area.right {
            p.fill(rc(x, top, x + s, top + line), t.window_text);
        }
    }
}

/// A list's lines and scroll bar inside `inner`: `hl` in the selection
/// colours, `focus` with the focus rectangle when `focused`.
#[expect(clippy::too_many_arguments, reason = "the list's parts and how it shows")]
fn paint_list(
    p: &mut Painter,
    inner: RECT,
    items: &[Item],
    hl: Option<usize>,
    focus: Option<usize>,
    focused: bool,
    bar: &ScrollBar,
    line: i32,
    fonts: Fonts,
    enabled: bool,
) {
    let s = p.s;
    let t = p.t;
    let need_bar = bar.total > bar.page;
    let lines = if need_bar { rc(inner.left, inner.top, inner.right - SCROLL_W * s, inner.bottom) } else { inner };
    p.fill(lines, if enabled { t.window } else { t.face });
    p.clip(Some(lines));
    for row in 0..bar.page + 1 {
        let k = (bar.pos + row) as usize;
        let Some(it) = items.get(k) else { break };
        let rr = rc(lines.left, lines.top + row * line, lines.right, lines.top + (row + 1) * line);
        if rr.top >= lines.bottom {
            break;
        }
        let lit = hl == Some(k);
        if lit {
            p.fill(rc(rr.left, rr.top, rr.right, rr.bottom.min(lines.bottom)), t.selection);
        }
        let mut x = rr.left + 2 * s + it.indent * s;
        if let Some(icon) = it.icon {
            let (_, ih) = icon.size();
            icon.draw(p, x, rr.top + (line - ih * s) / 2, true);
            x += 22 * s;
        }
        let ink = if lit {
            t.selection_text
        } else if !enabled || it.dim {
            t.gray_text
        } else {
            t.window_text
        };
        let font = if it.bold { fonts.bold } else { fonts.normal };
        p.text(
            rc(x, rr.top, rr.right - s, rr.bottom),
            &it.text,
            font,
            ink,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        if focused && focus == Some(k) {
            p.focus_rect(rr, if lit { t.selection_text } else { t.window_text });
        }
    }
    p.clip(None);
    if need_bar {
        paint_vbar(p, rc(lines.right, inner.top, inner.right, inner.bottom), bar);
    }
}

fn paint_vbar(p: &mut Painter, r: RECT, bar: &ScrollBar) {
    let s = p.s;
    let t = p.t;
    let aw = SCROLL_W * s;
    let up = rc(r.left, r.top, r.right, r.top + aw);
    let down = rc(r.left, r.bottom - aw, r.right, r.bottom);
    for (b, rows) in [(up, &ARROW_UP), (down, &ARROW_DOWN)] {
        p.fill(b, t.face);
        p.window_edge(b);
        let (gx, gy) = (b.left + (width(&b) - 7 * s) / 2, b.top + (height(&b) - 4 * s) / 2);
        p.glyph(rows, gx, gy, |ch| (ch == b'k').then_some(t.text));
    }
    p.dither(rc(r.left, up.bottom, r.right, down.top), t.hilight, t.face);
    let (top, len) = bar.thumb(height(&r), aw);
    let thumb = rc(r.left, r.top + top, r.right, r.top + top + len);
    p.fill(thumb, t.face);
    p.window_edge(thumb);
}

/// The next line after `cur` starting with `ch`, wrapping.
fn jump(items: &[String], cur: Option<usize>, ch: char) -> Option<usize> {
    let n = items.len();
    let start = cur.map_or(0, |c| c + 1);
    (0..n).map(|k| (start + k) % n).find(|&k| items[k].chars().next().is_some_and(|c| c.eq_ignore_ascii_case(&ch)))
}

// ---- Clipboard text.

/// Copies `text`; an empty selection leaves what was copied before.
fn set_clipboard_text(clipboard: &mut String, text: &str) {
    if !text.is_empty() {
        *clipboard = text.into();
    }
}

// ---- Windows.

type Shared = Rc<RefCell<Panel>>;
type Step = fn() -> Option<Instant>;

thread_local! {
    /// The open panels, the frontmost last.
    static PANELS: RefCell<Vec<(window::Id, Shared)>> = const { RefCell::new(Vec::new()) };
    static STEP: Cell<Option<Step>> = const { Cell::new(None) };
    /// The front dialog's caption and working close button, for [`hit`].
    static HIT: Cell<(RECT, Option<RECT>)> = const {
        Cell::new((RECT { left: 0, top: 0, right: 0, bottom: 0 }, None))
    };
    /// The dialogs opened so far.
    static OPENED: Cell<u32> = const { Cell::new(0) };
}

/// The caption drags the dialog, except over its close button. SDL calls
/// this from inside its own functions, so it reads nothing a caller holds.
fn hit(x: i32, y: i32) -> u32 {
    let (caption, close) = HIT.get();
    if contains(&caption, x, y) && !close.is_some_and(|r| contains(&r, x, y)) { HTCAPTION } else { HTCLIENT }
}

fn lookup(id: window::Id) -> Option<Shared> {
    PANELS.with(|p| p.borrow().iter().find(|e| e.0 == id).map(|e| e.1.clone()))
}

/// The system's dots per inch.
fn dpi() -> u32 {
    (96.0 * window::scale()).round() as u32
}

/// `f` runs after each step of a dialog's loop, once what the step changed is
/// on the screen and with no panel borrowed: it runs the program's timers and
/// answers a test's lines, and returns when the timers are next due, which the
/// loop then waits no longer than. The loop counts its own events for the
/// test (`testing::count`).
pub fn set_step(f: Step) {
    STEP.set(Some(f));
}

/// The open dialogs, the frontmost first.
pub fn open_panels() -> Vec<window::Id> {
    PANELS.with(|p| p.borrow().iter().rev().map(|e| e.0).collect())
}

/// A panel's open drop-down list: its rectangle, and the lines it shows,
/// each with its rectangle and whether it is highlighted, all in the panel's
/// pixels.
pub struct OpenList {
    pub rect: RECT,
    pub rows: Vec<(String, RECT, bool)>,
}

/// The list open in panel `id`, if any.
pub fn open_list(id: window::Id) -> Option<OpenList> {
    list_of(&lookup(id)?)
}

fn list_of(cell: &Shared) -> Option<OpenList> {
    let p = cell.try_borrow().ok()?;
    let d = p.drop.as_ref()?;
    let Kind::Combo { items, .. } = &p.form.controls[d.ctl].kind else { return None };
    let inner = inset(d.rect, p.s());
    let right = if d.bar.total > d.bar.page { inner.right - SCROLL_W * p.s() } else { inner.right };
    let rows = (0..d.bar.page)
        .filter_map(|row| {
            let k = (d.bar.pos + row) as usize;
            let top = inner.top + row * d.line;
            Some((items.get(k)?.clone(), rc(inner.left, top, right, top + d.line), d.hover == Some(k)))
        })
        .collect();
    Some(OpenList { rect: d.rect, rows })
}

/// Runs `f` on the controls of panel `id`, then repaints it; `None` if it is
/// gone or busy.
pub fn with_form<R>(id: window::Id, f: impl FnOnce(&mut Form) -> R) -> Option<R> {
    let cell = lookup(id)?;
    let r = {
        let mut p = cell.try_borrow_mut().ok()?;
        let r = f(&mut p.form);
        if p.form.resize.is_some() {
            p.ops.push(Op::Resize);
        }
        r
    };
    run_ops(Some(id), &cell);
    paint(id, &cell);
    Some(r)
}

/// Carries out what a panel queued, with its state free. `host` is the window
/// the panel is in, if it is in one.
fn run_ops(host: Option<window::Id>, cell: &Shared) {
    loop {
        let ops = match cell.try_borrow_mut() {
            Ok(mut p) => std::mem::take(&mut p.ops),
            Err(_) => return,
        };
        if ops.is_empty() {
            return;
        }
        for op in ops {
            match op {
                Op::OpenDrop(i) => open_drop(host, cell, i),
                Op::CloseDrop => close_drop(cell),
                Op::Close => {
                    close_drop(cell);
                    cell.borrow_mut().done = true;
                    remove_tool(cell);
                }
                Op::Later(f) => {
                    let opened = OPENED.get();
                    f();
                    // A dialog opened over this one took the releases of what
                    // was held here.
                    if OPENED.get() != opened {
                        let mut p = cell.borrow_mut();
                        (p.press, p.key_press, p.alt) = (None, None, false);
                        p.restart_caret();
                    }
                }
                // Only tool windows ask.
                Op::ReturnFocus => give_back_focus(),
                // A tool window's size is the pointer's to change, not its logic's.
                Op::Resize if origin(cell).is_some() => cell.borrow_mut().form.resize = None,
                Op::Resize => {
                    let size = {
                        let mut p = cell.borrow_mut();
                        p.form.resize.take().map(|to| {
                            p.spec.size = to;
                            Panel::window_size(p.spec.style, to, p.s())
                        })
                    };
                    if let Some((w, h)) = size {
                        if let Some(id) = host {
                            window::resize_dialog(id, w, h);
                        }
                        resized(host, cell, (w, h));
                    }
                }
            }
        }
    }
}

/// Lays out for the window's size, or for `asked` where there is no window.
fn resized(host: Option<window::Id>, cell: &Shared, asked: (i32, i32)) {
    let got = host.map(window::size_of).filter(|&(w, h)| w > 0 && h > 0);
    let p = &mut *cell.borrow_mut();
    p.size = got.unwrap_or(asked);
    p.layout();
    p.logic.resized(&mut p.form);
}

fn close_drop(cell: &Shared) {
    let drop = cell.borrow_mut().drop.take();
    if let Some(id) = drop.and_then(|d| d.window) {
        window::close_window(id);
    }
}

fn open_drop(host: Option<window::Id>, cell: &Shared, i: usize) {
    if cell.borrow().drop.is_some() {
        close_drop(cell);
        return;
    }
    let (below_of, rect) = {
        let p = &mut *cell.borrow_mut();
        let Kind::Combo { items, rows, .. } = &p.form.controls[i].kind else { return };
        let n = items.len() as i32;
        if n == 0 {
            return;
        }
        let shown = n.min((*rows).max(1));
        let sel = p.combo_sel(i);
        let r = p.form.rect(i);
        let line = p.form.fonts.line;
        let rect = rc(r.left, r.bottom, r.right, r.bottom + shown * line + 2 * p.s());
        let mut bar = ScrollBar { pos: 0, page: shown, total: n };
        if let Some(k) = sel {
            bar.show(k as i32);
        }
        p.drop = Some(Drop { window: None, ctl: i, hover: sel, bar, line, rect, thumb: None });
        (r, rect)
    };
    let Some(host) = host else { return };
    let (x, y) = origin(cell).unwrap_or_default();
    match window::open_popup(host, offset(rect, x, y)) {
        Ok(id) => {
            if let Some(d) = &mut cell.borrow_mut().drop {
                d.window = Some(id);
            }
            settle_drop(host, cell, below_of);
            paint_list_window(cell);
        }
        Err(e) => {
            eprintln!("paintSimple: no list can be opened: {e}");
            cell.borrow_mut().drop = None;
        }
    }
}

/// Takes the list's place from its popup. The system keeps a popup on the
/// screen by moving it: one moved up over its box `r` goes above the box
/// instead. Where a dialog is on the screen cannot be asked, so this is how a
/// lack of room below shows.
fn settle_drop(host: window::Id, cell: &Shared, r: RECT) {
    let Some((id, rect)) = cell.borrow().drop.as_ref().and_then(|d| Some((d.window?, d.rect))) else { return };
    // A tool window's panel is not at its host's corner.
    let (x, y) = origin(cell).unwrap_or_default();
    let place = |id| offset(window::rect_of(id), -x, -y);
    let mut got = place(id);
    let mut now = id;
    // Some pixels of rounding to whole points are no move.
    if rect.top >= r.bottom && got.top < r.bottom - height(&r) / 2 {
        window::close_window(id);
        let above = rc(r.left, r.top - height(&rect), r.right, r.top);
        let Ok(again) = window::open_popup(host, offset(above, x, y)) else {
            cell.borrow_mut().drop = None;
            return;
        };
        now = again;
        got = place(again);
    }
    if let Some(d) = &mut cell.borrow_mut().drop {
        (d.window, d.rect) = (Some(now), got);
    }
}

/// Draws with `f` on a picture of window `id`'s size and presents it.
fn present(id: window::Id, s: i32, f: impl FnOnce(&mut Painter, i32, i32)) {
    let (w, h) = window::size_of(id);
    if w <= 0 || h <= 0 {
        return;
    }
    // ponytail: a new picture each time; keep one per panel if a dialog ever
    // redraws often enough to matter.
    let mut surface = Surface::new();
    surface.reserve(w, h);
    f(&mut surface.painter(s, theme()), w, h);
    window::present_to(id, surface.pixels().0, w, h, &[rc(0, 0, w, h)]);
}

fn theme() -> &'static Theme {
    #[cfg(test)]
    if let Some(t) = tests::THEME.get() {
        return t.theme();
    }
    crate::ui::theme().theme()
}

fn paint_list_window(cell: &Shared) {
    let p = cell.borrow();
    if let Some(id) = p.drop.as_ref().and_then(|d| d.window) {
        present(id, p.s(), |painter, w, h| p.paint_drop(painter, w, h));
    }
}

/// Shows the panel, and its list, as they are now.
fn paint(id: window::Id, cell: &Shared) {
    {
        let p = &mut *cell.borrow_mut();
        HIT.set((p.caption_rect(), p.spec.can_close.then(|| p.close_rect())));
        present(id, p.s(), |painter, _, _| p.paint(painter));
    }
    paint_list_window(cell);
}

/// An event of the window `at`: the panel's host `id`, or its list's popup.
fn dispatch(id: Option<window::Id>, cell: &Shared, at: Option<window::Id>, e: &window::Event) {
    let list = cell.borrow().drop.as_ref().and_then(|d| d.window);
    match e {
        _ if at != id => {
            if at == list {
                cell.borrow_mut().list_event(e);
            }
        }
        window::Event::ScaleChanged => {
            close_drop(cell);
            let size = {
                let mut p = cell.borrow_mut();
                p.set_scale(dpi());
                p.size
            };
            if let Some(id) = id {
                window::resize_dialog(id, size.0, size.1);
            }
            resized(id, cell, size);
        }
        window::Event::Resized => {
            let size = cell.borrow().size;
            resized(id, cell, size);
        }
        e => cell.borrow_mut().event(e),
    }
    run_ops(id, cell);
}

/// The pointer's shape over a panel: the I-beam over text.
fn shape(p: &Panel, x: i32, y: i32) -> SystemPointer {
    let text = p.drop.is_none()
        && p.hit_control(x, y).is_some_and(|i| p.form.controls[i].takes_text() && contains(&p.form.text_area(i), x, y));
    if text { SystemPointer::IBeam } else { SystemPointer::Arrow }
}

/// Runs a modal dialog over `owner`, the main window or an open dialog, until
/// its logic closes it, and gives the logic back. `focus` names the control
/// that starts with the focus (else the first tab stop). Where no window can
/// be opened the logic comes back as if cancelled.
pub fn modal<L: Logic>(owner: window::Id, spec: Spec, controls: Vec<Control>, focus: Option<u32>, logic: L) -> L {
    let mut panel = Panel::new(spec, controls, focus, Box::new(logic), dpi());
    let (w, h) = panel.size;
    let before = HIT.get();
    let id = match window::open_dialog(owner, &panel.spec.title, w, h, hit) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("paintSimple: the dialog \"{}\" cannot be opened: {e}", panel.spec.title);
            panel.cancel();
            return own_logic(panel);
        }
    };
    OPENED.set(OPENED.get() + 1);
    panel.form.hwnd = id;
    let cell = Rc::new(RefCell::new(panel));
    PANELS.with(|p| p.borrow_mut().push((id, cell.clone())));
    // A logic may size itself to the window it got.
    resized(Some(id), &cell, (w, h));
    run(id, &cell);
    close_drop(&cell);
    // A button still held is released in the owner, which gets no press for
    // it (see `window::close_window`).
    window::close_window(id);
    window::set_pointer(Pointer::System(SystemPointer::Arrow));
    HIT.set(before);
    PANELS.with(|p| p.borrow_mut().retain(|e| e.0 != id));
    own_logic(Rc::try_unwrap(cell).ok().expect("no other reference to a closed dialog").into_inner())
}

fn own_logic<L: Logic>(panel: Panel) -> L {
    *panel.logic.into_any().downcast::<L>().expect("the dialog's own logic")
}

/// The dialog's loop.
fn run(id: window::Id, cell: &Shared) {
    let mut caret = None;
    let mut pointer = SystemPointer::Arrow;
    while !cell.borrow().done {
        paint(id, cell);
        // Text input stays on, for mnemonics and a list's first letters; an
        // input method is told where the caret is.
        let now = {
            let p = cell.borrow();
            let at = p.form.focus.and_then(|i| p.form.field_caret(i));
            at.map(|(c, _)| rc(c.x, c.y, c.x + c.w, c.y + c.h))
        };
        if caret != Some(now) {
            window::text_input_to(id, true, now);
            caret = Some(now);
        }
        let mut due = None;
        if let Some(step) = STEP.get() {
            due = step();
            run_ops(Some(id), cell);
        }
        if cell.borrow().done {
            break;
        }
        let blink = {
            let p = cell.borrow();
            p.has_focus.then_some(p.blink)
        };
        // The program's timers go on under a dialog that has no keyboard too.
        for (at, e) in &window::wait_nested(Some(id), blink.into_iter().chain(due).min()) {
            testing::count(e);
            dispatch(Some(id), cell, Some(*at), e);
            if cell.borrow().done {
                break;
            }
            if let window::Event::Move { x, y, .. } = *e {
                let now = if *at == id { shape(&cell.borrow(), x, y) } else { SystemPointer::Arrow };
                if now != pointer {
                    window::set_pointer(Pointer::System(now));
                    pointer = now;
                }
            }
        }
        cell.borrow_mut().tick(Instant::now());
        // Where the popup has ended up may be told only later.
        let open = {
            let p = cell.borrow();
            p.drop.as_ref().map(|d| p.form.rect(d.ctl))
        };
        if let Some(r) = open {
            settle_drop(id, cell, r);
        }
    }
}

// ---- Tool windows.
//
// They are panels inside the main window: each has a picture of its own, which
// the window copies over what lies under it. Places are in main-window pixels.
// The list is never borrowed while a panel's logic runs, which may ask for it.

struct Tool {
    key: &'static str,
    cell: Shared,
    rect: RECT,
    picture: Surface,
    /// The picture no longer shows the panel.
    stale: bool,
    /// How long the picture last took to draw.
    cost: Duration,
}

/// What a press on a tool window took hold of.
#[derive(Clone, Copy)]
enum Grip {
    /// A control or the close button.
    Inside,
    /// The caption, this far from the window's corner.
    Caption(i32, i32),
    /// A sizing border: which, the rectangle then, and where the pointer was.
    Border(u32, RECT, (i32, i32)),
}

#[derive(Default)]
struct Tools {
    /// The open tool windows, the frontmost last.
    open: Vec<Tool>,
    /// Where they may be: the frame's client area.
    area: RECT,
    /// What closed, moved or raised windows leave to be drawn again.
    uncovered: Vec<RECT>,
    /// The window whose text field has the keyboard.
    keyboard: Option<&'static str>,
    grip: Option<(&'static str, Grip)>,
    pointer: Option<(i32, i32)>,
    /// The theme the pictures are drawn in.
    theme: Option<&'static Theme>,
}

impl Tools {
    fn find(&mut self, key: &str) -> Option<&mut Tool> {
        self.open.iter_mut().find(|t| t.key == key)
    }

    fn cell(&self, key: &str) -> Option<Shared> {
        self.open.iter().find(|t| t.key == key).map(|t| t.cell.clone())
    }

    /// The frontmost window at `(x, y)`.
    fn at(&self, x: i32, y: i32) -> Option<&Tool> {
        self.open.iter().rev().find(|t| contains(&t.rect, x, y))
    }
}

thread_local! {
    static TOOLS: RefCell<Tools> = RefCell::new(Tools::default());
}

fn tools<R>(f: impl FnOnce(&mut Tools) -> R) -> R {
    TOOLS.with(|t| f(&mut t.borrow_mut()))
}

/// The corner of the tool window that shows `cell`; `None` for a dialog.
fn origin(cell: &Shared) -> Option<(i32, i32)> {
    tools(|t| t.open.iter().find(|e| Rc::ptr_eq(&e.cell, cell)).map(|e| (e.rect.left, e.rect.top)))
}

/// The tool window `key` is to be drawn again: what it shows has changed.
pub fn redraw_tool(key: &str) {
    tools(|t| {
        if let Some(tool) = t.find(key) {
            tool.stale = true;
        }
    });
}

/// A `w` x `h` window at `(x, y)`, brought within the area, so that its caption
/// stays within reach.
fn reach(x: i32, y: i32, w: i32, h: i32, area: RECT) -> RECT {
    let (x, y) = if area == RECT::default() { (x, y) } else { fit(x, y, w, h, area) };
    rc(x, y, x + w, y + h)
}

/// Opens the tool window named `key` with its corner at `pos`, without the
/// keyboard. One that is open already stays as it is.
pub fn open_tool(key: &'static str, spec: Spec, controls: Vec<Control>, logic: Box<dyn Logic>, pos: (i32, i32)) {
    if tool(key) {
        return;
    }
    let mut panel = Panel::new(spec, controls, None, logic, dpi());
    (panel.form.focus, panel.has_focus, panel.form.hwnd) = (None, false, window::MAIN);
    let (w, h) = panel.size;
    let cell = Rc::new(RefCell::new(panel));
    tools(|t| {
        let rect = reach(pos.0, pos.1, w, h, t.area);
        t.open.push(Tool { key, cell, rect, picture: Surface::new(), stale: true, cost: Duration::ZERO });
    });
}

/// Whether the tool window named `key` is open.
pub fn tool(key: &str) -> bool {
    tools(|t| t.open.iter().any(|e| e.key == key))
}

/// The open tool windows, the frontmost first.
pub fn tool_windows() -> Vec<&'static str> {
    tools(|t| t.open.iter().rev().map(|e| e.key).collect())
}

/// Where the tool window named `key` is, in main-window pixels.
pub fn tool_rect(key: &str) -> Option<RECT> {
    tools(|t| t.open.iter().find(|e| e.key == key).map(|e| e.rect))
}

/// The list open in the tool window `key`, as [`open_list`] gives a dialog's.
pub fn tool_list(key: &str) -> Option<OpenList> {
    list_of(&tools(|t| t.cell(key))?)
}

/// Closes the tool window named `key`; its logic hears nothing.
pub fn close_tool(key: &str) {
    if let Some(cell) = tools(|t| t.cell(key)) {
        close_drop(&cell);
        remove_tool(&cell);
    }
}

fn remove_tool(cell: &Shared) {
    tools(|t| {
        let Some(i) = t.open.iter().position(|e| Rc::ptr_eq(&e.cell, cell)) else { return };
        let gone = t.open.remove(i);
        t.uncovered.push(gone.rect);
        if t.keyboard == Some(gone.key) {
            t.keyboard = None;
        }
        if t.grip.is_some_and(|g| g.0 == gone.key) {
            t.grip = None;
        }
    });
}

/// Runs `f` on an open tool window's logic and controls, with nothing to be
/// drawn again: for looking. `None` if it is not open, or busy.
pub fn peek_tool<L: Logic, R>(key: &str, f: impl FnOnce(&mut L, &mut Form) -> R) -> Option<R> {
    let cell = tools(|t| t.cell(key))?;
    let p = &mut *cell.try_borrow_mut().ok()?;
    let logic = downcast::<L>(&mut p.logic)?;
    Some(f(logic, &mut p.form))
}

/// [`peek_tool`], then repaints it.
pub fn with_tool<L: Logic, R>(key: &str, f: impl FnOnce(&mut L, &mut Form) -> R) -> Option<R> {
    let r = peek_tool(key, f)?;
    let cell = tools(|t| t.cell(key))?;
    run_ops(Some(window::MAIN), &cell);
    redraw_tool(key);
    Some(r)
}

/// Runs `f` on the controls of the tool window `key`, as [`with_form`] does
/// for a dialog.
pub fn with_tool_form<R>(key: &str, f: impl FnOnce(&mut Form) -> R) -> Option<R> {
    let cell = tools(|t| t.cell(key))?;
    let r = f(&mut cell.try_borrow_mut().ok()?.form);
    run_ops(Some(window::MAIN), &cell);
    redraw_tool(key);
    Some(r)
}

/// Takes the keyboard back from the tool window that has it: keys go to the
/// picture again.
pub fn give_back_focus() {
    let Some((key, Some(cell))) = tools(|t| t.keyboard.take().map(|k| (k, t.cell(k)))) else { return };
    {
        let p = &mut *cell.borrow_mut();
        (p.has_focus, p.form.focus, p.key_press, p.alt) = (false, None, None, false);
    }
    close_drop(&cell);
    redraw_tool(key);
}

/// The windows stay within `area`, the frame's client area, at the system's
/// scale as it is now.
pub fn set_tool_area(area: RECT) {
    let dpi = dpi();
    for (key, cell, was) in tools(|t| {
        t.area = area;
        t.open.iter().map(|e| (e.key, e.cell.clone(), e.rect)).collect::<Vec<_>>()
    }) {
        let (w, h) = {
            let mut p = cell.borrow_mut();
            if p.s() != scale_for(dpi) {
                drop(p);
                close_drop(&cell);
                p = cell.borrow_mut();
                p.set_scale(dpi);
                let p = &mut *p;
                p.logic.resized(&mut p.form);
            }
            p.size
        };
        move_tool(key, was, reach(was.left, was.top, w, h, area));
    }
}

fn move_tool(key: &str, was: RECT, to: RECT) {
    if was == to {
        return;
    }
    tools(|t| {
        t.uncovered.extend([was, to]);
        if let Some(tool) = t.find(key) {
            tool.stale |= (width(&was), height(&was)) != (width(&to), height(&to));
            tool.rect = to;
        }
    });
}

/// Draws again the pictures that are stale, and returns the parts of the window
/// that changed. Called with the app state free: the thumbnail reads it.
/// `stroking`: a stroke goes on.
pub fn render_tools(stroking: bool) -> Vec<RECT> {
    if tools(|t| t.open.is_empty() && t.uncovered.is_empty()) {
        return Vec::new();
    }
    let theme = theme();
    let (stale, mut changed) = tools(|t| {
        let all = !t.theme.replace(theme).is_some_and(|was| std::ptr::eq(was, theme));
        let stale: Vec<_> = t
            .open
            .iter_mut()
            .filter_map(|e| {
                let stale = std::mem::take(&mut e.stale) || all;
                if stroking && e.cost > SLOW_PICTURE {
                    e.stale = stale;
                    return None;
                }
                stale.then(|| (e.key, e.cell.clone(), e.rect, std::mem::take(&mut e.picture)))
            })
            .collect();
        (stale, std::mem::take(&mut t.uncovered))
    });
    for (key, cell, rect, mut picture) in stale {
        let started = Instant::now();
        {
            let p = &mut *cell.borrow_mut();
            picture.reserve(p.size.0, p.size.1);
            p.paint(&mut picture.painter(p.s(), theme));
        }
        // Where the list's popup has ended up may be told only later.
        let listed = {
            let p = cell.borrow();
            p.drop.as_ref().map(|d| p.form.rect(d.ctl))
        };
        if let Some(r) = listed {
            settle_drop(window::MAIN, &cell, r);
        }
        paint_list_window(&cell);
        changed.push(rect);
        tools(|t| {
            if let Some(tool) = t.find(key) {
                (tool.picture, tool.cost) = (picture, started.elapsed());
            }
        });
    }
    changed
}

/// Hands `copy` each window's part within `r`, the back one first: the part,
/// the picture, the width of its rows and where its first pixel lies.
pub fn copy_tools(r: RECT, mut copy: impl FnMut(RECT, &[u32], i32, (i32, i32))) {
    tools(|t| {
        for e in &t.open {
            let part = rc(
                r.left.max(e.rect.left),
                r.top.max(e.rect.top),
                r.right.min(e.rect.right),
                r.bottom.min(e.rect.bottom),
            );
            let (px, stride) = e.picture.pixels();
            let drawn = stride >= width(&e.rect) && px.len() >= (stride * height(&e.rect)) as usize;
            if part.left < part.right && part.top < part.bottom && drawn {
                copy(part, px, stride, (e.rect.left, e.rect.top));
            }
        }
    });
}

/// Where the pointer was last seen in the main window; `None` once it left.
pub fn note_pointer(at: Option<(i32, i32)>) {
    tools(|t| t.pointer = at);
}

/// Whether a tool window covers `(x, y)`.
pub fn over_tool(x: i32, y: i32) -> bool {
    tools(|t| t.at(x, y).is_some())
}

/// The pointer's shape where a tool window has it; `None` elsewhere.
pub fn tool_pointer() -> Option<Cursor> {
    let (grip, at, hit) = tools(|t| {
        let hit = t.pointer.and_then(|(x, y)| t.at(x, y)).map(|e| (e.cell.clone(), e.rect));
        (t.grip.map(|g| g.1), t.pointer, hit)
    });
    let border = |ht| match ht {
        HTTOP | HTBOTTOM => Cursor::SizeNS,
        HTLEFT | HTRIGHT => Cursor::SizeWE,
        HTTOPLEFT | HTBOTTOMRIGHT => Cursor::SizeNWSE,
        _ => Cursor::SizeNESW,
    };
    if let Some(Grip::Border(ht, ..)) = grip {
        return Some(border(ht));
    }
    let ((cell, r), (x, y)) = (hit?, at?);
    let p = cell.try_borrow().ok()?;
    if let Some(ht) = p.border_at(x - r.left, y - r.top) {
        return Some(border(ht));
    }
    let text = shape(&p, x - r.left, y - r.top) == SystemPointer::IBeam;
    Some(if text { Cursor::IBeam } else { Cursor::Arrow })
}

/// The caret of the tool window with the keyboard, in main-window pixels:
/// `Some` while one has it.
pub fn tool_caret() -> Option<Option<RECT>> {
    let (cell, r) = tools(|t| {
        let key = t.keyboard?;
        t.find(key).map(|e| (e.cell.clone(), e.rect))
    })?;
    let p = cell.try_borrow().ok()?;
    let caret = p.form.focus.and_then(|i| p.form.field_caret(i));
    Some(caret.map(|(c, _)| offset(rc(c.x, c.y, c.x + c.w, c.y + c.h), r.left, r.top)))
}

/// When the caret of the tool window with the keyboard next turns.
pub fn tool_blink() -> Option<Instant> {
    let cell = tools(|t| t.keyboard.and_then(|k| t.cell(k)))?;
    let p = cell.try_borrow().ok()?;
    (p.has_focus && p.active).then_some(p.blink)
}

pub fn tool_tick(now: Instant) {
    let Some((key, Some(cell))) = tools(|t| t.keyboard.map(|k| (k, t.cell(k)))) else { return };
    let turned = {
        let mut p = cell.borrow_mut();
        let was = p.caret_on;
        if p.active {
            p.tick(now);
        }
        was != p.caret_on
    };
    if turned {
        redraw_tool(key);
    }
}

/// `e`, a pointer event of the main window, as the window at `r` takes it.
fn local(e: &window::Event, r: RECT) -> window::Event {
    let mut e = e.clone();
    if let window::Event::Move { x, y, .. } | window::Event::Button { x, y, .. } | window::Event::Wheel { x, y, .. } =
        &mut e
    {
        (*x, *y) = (*x - r.left, *y - r.top);
    }
    e
}

/// Gives the panel of window `key` an event, and carries out what it asks.
fn deliver(key: &str, cell: &Shared, e: &window::Event) {
    cell.borrow_mut().event(e);
    run_ops(Some(window::MAIN), cell);
    redraw_tool(key);
}

/// The window whose drop-down list is open.
fn listing() -> Option<(&'static str, Shared, RECT)> {
    tools(|t| {
        let e = t.open.iter().find(|e| e.cell.try_borrow().is_ok_and(|p| p.drop.is_some()))?;
        Some((e.key, e.cell.clone(), e.rect))
    })
}

/// An event of the main window, offered to the tool windows before the rest of
/// the program; true if it was theirs.
pub fn tool_input(e: &window::Event) -> bool {
    if tools(|t| t.open.is_empty()) {
        return false;
    }
    match *e {
        window::Event::Button { button, down, x, y, .. } => {
            if let Some((key, cell, r)) = listing() {
                deliver(key, &cell, &local(e, r));
                return true;
            }
            let grip = tools(|t| t.grip);
            if down {
                // A second button does nothing to what the first holds.
                grip.is_some() || press(e, button, x, y)
            } else if let Some((key, grip)) = grip {
                if button == MouseButton::Left {
                    tools(|t| t.grip = None);
                    if let (Grip::Inside, Some((cell, r))) =
                        (grip, tools(|t| t.find(key).map(|e| (e.cell.clone(), e.rect))))
                    {
                        deliver(key, &cell, &local(e, r));
                    }
                }
                true
            } else {
                false
            }
        }
        window::Event::Move { x, y, buttons, .. } => {
            if let Some((key, cell, r)) = listing() {
                deliver(key, &cell, &local(e, r));
                return true;
            }
            // Without the button the release went elsewhere.
            if !buttons.left {
                if let Some((key, Grip::Inside)) = tools(|t| t.grip.take())
                    && let Some(cell) = tools(|t| t.cell(key))
                {
                    cell.borrow_mut().press = None;
                    redraw_tool(key);
                }
                return over_tool(x, y);
            }
            let Some((key, grip)) = tools(|t| t.grip) else { return over_tool(x, y) };
            drag(key, grip, e, x, y);
            true
        }
        window::Event::Wheel { x, y, .. } => {
            let at = listing().or_else(|| tools(|t| t.at(x, y).map(|e| (e.key, e.cell.clone(), e.rect))));
            let Some((key, cell, r)) = at else { return false };
            deliver(key, &cell, &local(e, r));
            true
        }
        window::Event::Key { vk, down, mods, .. } => key_input(vk, down, mods),
        window::Event::Text(_) => {
            let Some((key, Some(cell))) = tools(|t| t.keyboard.map(|k| (k, t.cell(k)))) else { return false };
            deliver(key, &cell, e);
            true
        }
        window::Event::Focus(on) => {
            tool_focus(on);
            false
        }
        _ => false,
    }
}

/// A press: on a tool window it raises it and takes hold; off them all, the
/// keyboard goes back.
fn press(e: &window::Event, button: MouseButton, x: i32, y: i32) -> bool {
    let Some((key, cell, r)) = tools(|t| t.at(x, y).map(|e| (e.key, e.cell.clone(), e.rect))) else {
        give_back_focus();
        return false;
    };
    tools(|t| {
        if let Some(i) = t.open.iter().position(|e| e.key == key)
            && i + 1 != t.open.len()
        {
            let raised = t.open.remove(i);
            t.uncovered.push(raised.rect);
            t.open.push(raised);
        }
    });
    if tools(|t| t.keyboard.is_some_and(|k| k != key)) {
        give_back_focus();
    }
    if button != MouseButton::Left {
        return true;
    }
    let (x, y) = (x - r.left, y - r.top);
    let (grip, field) = {
        let p = cell.borrow();
        let grip = if let Some(ht) = p.border_at(x, y) {
            Grip::Border(ht, r, (x + r.left, y + r.top))
        } else if contains(&p.caption_rect(), x, y) && !(p.spec.can_close && contains(&p.close_rect(), x, y)) {
            Grip::Caption(x, y)
        } else {
            Grip::Inside
        };
        (grip, shape(&p, x, y) == SystemPointer::IBeam)
    };
    tools(|t| t.grip = Some((key, grip)));
    if field {
        tools(|t| t.keyboard = Some(key));
        let mut p = cell.borrow_mut();
        p.has_focus = true;
        p.restart_caret();
    } else if tools(|t| t.keyboard == Some(key)) {
        give_back_focus();
    }
    if matches!(grip, Grip::Inside) {
        deliver(key, &cell, &local(e, r));
    }
    true
}

/// The pointer moves with `grip` held.
fn drag(key: &'static str, grip: Grip, e: &window::Event, x: i32, y: i32) {
    let Some((cell, was, area)) = tools(|t| {
        let area = t.area;
        t.find(key).map(|e| (e.cell.clone(), e.rect, area))
    }) else {
        return;
    };
    match grip {
        Grip::Inside => deliver(key, &cell, &local(e, was)),
        Grip::Caption(dx, dy) => move_tool(key, was, reach(x - dx, y - dy, width(&was), height(&was), area)),
        Grip::Border(ht, from, at) => {
            let to = {
                let p = &mut *cell.borrow_mut();
                let s = p.s();
                let min = Panel::window_size(p.spec.style, p.spec.min_size, s);
                let to = sized(from, ht, (x - at.0, y - at.1), min, area);
                p.size = (width(&to), height(&to));
                // Kept for a change of scale.
                let frame = Panel::window_size(p.spec.style, (0, 0), s);
                p.spec.size = ((p.size.0 - frame.0) / s, (p.size.1 - frame.1) / s);
                p.layout();
                p.logic.resized(&mut p.form);
                to
            };
            move_tool(key, was, to);
        }
    }
}

/// `from` with the border `ht` moved by `d`: no smaller than `min`, and no
/// further than the area.
fn sized(from: RECT, ht: u32, d: (i32, i32), min: (i32, i32), area: RECT) -> RECT {
    let mut r = from;
    if matches!(ht, HTLEFT | HTTOPLEFT | HTBOTTOMLEFT) {
        r.left = (from.left + d.0).max(area.left).min(from.right - min.0);
    }
    if matches!(ht, HTRIGHT | HTTOPRIGHT | HTBOTTOMRIGHT) {
        r.right = (from.right + d.0).min(area.right).max(from.left + min.0);
    }
    if matches!(ht, HTTOP | HTTOPLEFT | HTTOPRIGHT) {
        r.top = (from.top + d.1).max(area.top).min(from.bottom - min.1);
    }
    if matches!(ht, HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT) {
        r.bottom = (from.bottom + d.1).min(area.bottom).max(from.top + min.1);
    }
    r
}

/// A key while a tool window has the keyboard. The menus' keys and the chords
/// its field has no use for stay the program's.
fn key_input(vk: VIRTUAL_KEY, down: bool, mods: Mods) -> bool {
    let Some((key, Some(cell))) = tools(|t| t.keyboard.map(|k| (k, t.cell(k)))) else { return false };
    let listed = cell.borrow().drop.is_some();
    if !listed && (vk == VK_MENU || vk == VK_F10) {
        return false;
    }
    let chord = mods.ctrl || mods.alt;
    if !down {
        cell.borrow_mut().key_up(vk);
        run_ops(Some(window::MAIN), &cell);
        redraw_tool(key);
        return !chord;
    }
    let taken = {
        let mut p = cell.borrow_mut();
        p.alt = mods.alt;
        p.key(vk, mods.alt, mods.ctrl, mods.shift)
    };
    run_ops(Some(window::MAIN), &cell);
    redraw_tool(key);
    // Enter ends the typing, whatever it chose.
    if vk == VK_RETURN && !listed {
        give_back_focus();
    }
    // Ctrl+Z and Ctrl+Y are the field's own: the picture stays as it is.
    let undo = mods.ctrl && !mods.alt && (vk.0 == u16::from(b'Z') || vk.0 == u16::from(b'Y'));
    taken || listed || undo || !(chord || vk == VK_F11)
}

/// Every caption follows the program's focus.
fn tool_focus(on: bool) {
    let all = tools(|t| {
        if !on {
            t.grip = None;
        }
        t.open.iter().map(|e| (e.key, e.cell.clone())).collect::<Vec<_>>()
    });
    for (key, cell) in all {
        {
            let mut p = cell.borrow_mut();
            p.active = on;
            if on {
                p.restart_caret();
            } else {
                (p.press, p.key_press, p.alt) = (None, None, false);
            }
        }
        if !on {
            close_drop(&cell);
        }
        redraw_tool(key);
    }
}

/// An event of the window `id`, if it is the popup of a tool window's list.
pub fn tool_popup(id: window::Id, e: &window::Event) -> bool {
    let Some((key, cell, _)) = listing() else { return false };
    if cell.borrow().drop.as_ref().and_then(|d| d.window) != Some(id) {
        return false;
    }
    testing::count(e);
    cell.borrow_mut().list_event(e);
    run_ops(Some(window::MAIN), &cell);
    redraw_tool(key);
    true
}

/// `(x, y)` moved so a `w` x `h` window fits in `area` where it can.
fn fit(x: i32, y: i32, w: i32, h: i32, area: RECT) -> (i32, i32) {
    let x = x.min(area.right - w).max(area.left);
    let y = y.min(area.bottom - h).max(area.top);
    (x, y)
}

/// The logic in `logic`, as its own type `L`. Through the trait object:
/// `logic.as_any_mut()` would pick `AsAny`'s blanket impl for the Box
/// itself, and no downcast would match (pinned by a test).
fn downcast<L: Logic>(logic: &mut Box<dyn Logic>) -> Option<&mut L> {
    (**logic).as_any_mut().downcast_mut::<L>()
}

/// `HT*` for a client point of a sizable tool window's border.
fn sizing_hit(x: i32, y: i32, w: i32, h: i32, b: i32, corner: i32) -> Option<u32> {
    let (left, right, top, bottom) = (x < b, x >= w - b, y < b, y >= h - b);
    if !(left || right || top || bottom) {
        return None;
    }
    let (nl, nr, nt, nb) = (x < corner, x >= w - corner, y < corner, y >= h - corner);
    Some(match () {
        _ if (top && nl) || (left && nt) => HTTOPLEFT,
        _ if (top && nr) || (right && nt) => HTTOPRIGHT,
        _ if (bottom && nl) || (left && nb) => HTBOTTOMLEFT,
        _ if (bottom && nr) || (right && nb) => HTBOTTOMRIGHT,
        _ if top => HTTOP,
        _ if bottom => HTBOTTOM,
        _ if left => HTLEFT,
        _ => HTRIGHT,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use paint_core::Mods;
    use sdl3_sys::everything::*;

    use super::*;
    use crate::shared::ThemeId;

    #[test]
    fn logic_downcasts_to_its_type() {
        struct Seven(u8);
        impl Logic for Seven {
            fn event(&mut self, _: &mut Form, _: u32, _: Event) -> Action {
                Action::None
            }
        }
        let mut b: Box<dyn Logic> = Box::new(Seven(7));
        assert_eq!(downcast::<Seven>(&mut b).map(|l| l.0), Some(7));
    }

    fn form() -> Form {
        Form::new(
            vec![
                Control::group("Flip or rotate", (0, 0, 100, 100)),
                Control::radio(10, "&Flip horizontal", (0, 0, 10, 10), 1, true),
                Control::radio(11, "Flip &vertical", (0, 0, 10, 10), 1, false),
                Control::radio(12, "&Rotate by angle", (0, 0, 10, 10), 1, false),
                Control::radio(20, "&90", (0, 0, 10, 10), 2, true).disabled(),
                Control::radio(21, "&180", (0, 0, 10, 10), 2, false).disabled(),
                Control::label("&Width:", (0, 0, 10, 10)),
                Control::edit(30, (0, 0, 10, 10), "12", Filter::Digits, 0),
                Control::default_button(IDOK, "OK", (0, 0, 10, 10)),
                Control::button(IDCANCEL, "Cancel", (0, 0, 10, 10)),
            ],
            1,
        )
    }

    /// Tab visits the checked radio button of a group, skips the disabled
    /// group and the labels, and wraps; Shift+Tab goes back.
    #[test]
    fn tab_order() {
        let mut f = form();
        let ids = |f: &mut Form, back: bool, n: usize| {
            (0..n).map(|_| f.tab(back).map(|i| f.controls[i].id).unwrap_or(0)).collect::<Vec<_>>()
        };
        assert_eq!(ids(&mut f, false, 5), [10, 30, IDOK, IDCANCEL, 10]);
        assert_eq!(ids(&mut f, true, 2), [IDCANCEL, IDOK]);
        f.set_checked(12, true);
        assert!(!f.checked(10));
        f.focus = None;
        assert_eq!(ids(&mut f, false, 1), [12]);
    }

    #[test]
    fn tabbing_into_an_edit_selects_it() {
        let mut f = form();
        f.focus_on(10);
        f.tab(false);
        let Kind::Edit { field, .. } = &f.controls[7].kind else { panic!() };
        assert_eq!(field.selection(), 0..2);
    }

    #[test]
    fn arrows_walk_a_radio_group() {
        let f = form();
        assert_eq!(f.radio_step(1, 1), Some(2));
        assert_eq!(f.radio_step(3, 1), Some(1), "wraps");
        assert_eq!(f.radio_step(1, -1), Some(3));
    }

    #[test]
    fn mnemonics_find_their_controls() {
        let mut f = form();
        assert_eq!(f.mnemonic_target('v'), Some(2));
        assert_eq!(f.mnemonic_target('R'), Some(3));
        // A label hands on to the next control that takes the focus.
        assert_eq!(f.mnemonic_target('w'), Some(7));
        // Disabled controls do not answer.
        assert_eq!(f.mnemonic_target('9'), None);
        f.set_enabled(20, true);
        assert_eq!(f.mnemonic_target('9'), Some(4));
        assert_eq!(f.default_button(), Some(8));
    }

    #[test]
    fn sizing_hits() {
        assert_eq!(sizing_hit(0, 0, 100, 100, 4, 19), Some(HTTOPLEFT));
        assert_eq!(sizing_hit(99, 50, 100, 100, 4, 19), Some(HTRIGHT));
        assert_eq!(sizing_hit(99, 90, 100, 100, 4, 19), Some(HTBOTTOMRIGHT));
        assert_eq!(sizing_hit(50, 50, 100, 100, 4, 19), None);
    }

    #[test]
    fn first_letter_jumps() {
        let items: Vec<String> = ["Arial", "Courier", "Calibri", "Tahoma"].map(String::from).to_vec();
        assert_eq!(jump(&items, None, 'c'), Some(1));
        assert_eq!(jump(&items, Some(1), 'c'), Some(2));
        assert_eq!(jump(&items, Some(2), 'c'), Some(1), "wraps");
        assert_eq!(jump(&items, Some(0), 'z'), None);
    }

    /// Typing, cutting, copying and pasting in an edit box go through the
    /// panel's own clipboard, and each change of the text is reported.
    #[test]
    fn edit_box_cuts_and_pastes() {
        #[derive(Default)]
        struct Seen(Vec<(u32, Event)>);
        impl Logic for Seen {
            fn event(&mut self, _: &mut Form, id: u32, e: Event) -> Action {
                self.0.push((id, e));
                Action::None
            }
        }
        let controls = vec![Control::edit(30, (0, 0, 60, 20), "", Filter::Any, 0)];
        let mut p = Panel::new(Spec::dialog("Test", 100, 40), controls, None, Box::new(Seen::default()), 96);
        p.form.focus_on(30);
        let ctrl = |p: &mut Panel, c: u8| assert!(p.key(VIRTUAL_KEY(u16::from(c)), false, true, false));
        for ch in "ab\u{8}c".chars() {
            p.char(ch);
        }
        assert_eq!(p.form.text(30), "abc", "a control character types nothing");
        ctrl(&mut p, b'A');
        ctrl(&mut p, b'X');
        assert_eq!((p.form.text(30).as_str(), p.clipboard.as_str()), ("", "abc"));
        ctrl(&mut p, b'V');
        ctrl(&mut p, b'V');
        ctrl(&mut p, b'C');
        assert_eq!((p.form.text(30).as_str(), p.clipboard.as_str()), ("abcabc", "abc"), "nothing was selected");
        // Three characters typed, one cut, two pastes; a copy changes nothing.
        assert_eq!(downcast::<Seen>(&mut p.logic).unwrap().0, [(30, Event::Changed); 6]);
        assert!(p.ops.is_empty(), "editing asks nothing of the window");
    }

    thread_local! {
        /// The theme the pictures of the example dialog are drawn in.
        pub(super) static THEME: Cell<Option<ThemeId>> = const { Cell::new(None) };
    }

    const NAME: u32 = 40;
    const KIND: u32 = 41;
    const NESTED: u32 = 42;
    const CLOSES_ON_PRESS: u32 = 43;

    /// Records its events; OK and Cancel close. `NESTED` opens a dialog over
    /// this one, and a press on `CLOSES_ON_PRESS` closes while it is held.
    #[derive(Default)]
    struct Record {
        events: Vec<(u32, Event)>,
        closed_by: u32,
        inner: u32,
    }

    impl Logic for Record {
        fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
            self.events.push((id, e));
            match (id, e) {
                (IDOK | IDCANCEL, Event::Click) => {
                    self.closed_by = id;
                    Action::Close
                }
                (CLOSES_ON_PRESS, Event::Mouse(Mouse::Down, ..)) => {
                    self.closed_by = id;
                    Action::Close
                }
                // Typing "!" opens one too, with the focus left in the box.
                (NAME, Event::Changed) if !form.text(NAME).ends_with('!') => Action::None,
                (NESTED, Event::Click) | (NAME, Event::Changed) => {
                    let owner = form.hwnd;
                    self.inner += 1;
                    Action::Later(Box::new(move || {
                        modal(owner, Spec::dialog("Inner", 120, 40), buttons(), None, Record::default());
                    }))
                }
                _ => Action::None,
            }
        }
    }

    fn buttons() -> Vec<Control> {
        vec![
            Control::default_button(IDOK, "OK", (10, 10, 50, 23)),
            Control::button(IDCANCEL, "Cancel", (65, 10, 50, 23)),
        ]
    }

    /// Two edit boxes' worth of controls, at scale 1.
    fn fields() -> Vec<Control> {
        let kinds = ["Ant", "Bee", "Cat", "Dog", "Eel", "Fox", "Gnu", "Hen"].map(String::from).to_vec();
        vec![
            Control::label("&Name:", (5, 5, 40, 20)),
            Control::edit(NAME, (50, 5, 100, 20), "two words", Filter::Any, 0),
            Control::combo(KIND, (50, 30, 100, 20), kinds, "Bee", false, Filter::Any, 4),
            Control::default_button(IDOK, "OK", (10, 100, 50, 23)),
            Control::button(IDCANCEL, "&Cancel", (65, 100, 50, 23)),
        ]
    }

    fn shared() -> Shared {
        let spec = Spec::dialog("Test", 160, 130);
        Rc::new(RefCell::new(Panel::new(spec, fields(), None, Box::new(Record::default()), 96)))
    }

    fn send(cell: &Shared, e: window::Event) {
        dispatch(None, cell, None, &e);
    }

    fn key_event(vk: VIRTUAL_KEY, down: bool, mods: Mods) -> window::Event {
        window::Event::Key { vk, down, repeat: false, mods }
    }

    fn press(cell: &Shared, vk: VIRTUAL_KEY) {
        send(cell, key_event(vk, true, Mods::default()));
        send(cell, key_event(vk, false, Mods::default()));
    }

    fn button_event(down: bool, clicks: u8, (x, y): (i32, i32)) -> window::Event {
        let time = Duration::ZERO;
        window::Event::Button { button: MouseButton::Left, down, clicks, x, y, mods: Mods::default(), time }
    }

    fn click(cell: &Shared, at: (i32, i32)) {
        send(cell, button_event(true, 1, at));
        send(cell, button_event(false, 1, at));
    }

    /// The middle of control `id`, in the panel's pixels.
    fn middle(cell: &Shared, id: u32) -> (i32, i32) {
        let p = cell.borrow();
        let r = p.form.rect(p.form.index(id).unwrap());
        ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
    }

    fn focused(cell: &Shared) -> u32 {
        let p = cell.borrow();
        p.form.focus.map_or(0, |i| p.form.controls[i].id)
    }

    fn closed_by(cell: &Shared) -> Option<u32> {
        let p = &mut *cell.borrow_mut();
        let by = downcast::<Record>(&mut p.logic).unwrap().closed_by;
        p.done.then_some(by)
    }

    #[test]
    fn a_tool_window_dragged_or_shrunk_around_stays_within_reach() {
        let area = rc(3, 22, 603, 422);
        set_tool_area(area);
        let mut spec = Spec::tool("Test", 160, 80, true);
        spec.min_size = (100, 36);
        open_tool("test", spec, vec![Control::fill(1)], Box::new(Record::default()), (50, 50));
        let within = |a: RECT| {
            let r = tool_rect("test").unwrap();
            assert!(r.left >= a.left && r.top >= a.top && r.right <= a.right && r.bottom <= a.bottom, "{r:?} in {a:?}");
            r
        };
        let held = window::Held { left: true, ..Default::default() };
        let drag = |from: (i32, i32), to: (i32, i32)| {
            assert!(tool_input(&button_event(true, 1, from)));
            let time = Duration::ZERO;
            tool_input(&window::Event::Move { x: to.0, y: to.1, buttons: held, mods: Mods::default(), time });
            tool_input(&button_event(false, 1, to));
        };
        for to in [(-500, -500), (5000, -500), (5000, 5000), (-500, 5000)] {
            let r = within(area);
            drag((r.left + 20, r.top + 8), to);
            within(area);
        }
        // The border resizes it, no smaller than it may be and no wider than
        // the area.
        let r = within(area);
        drag((r.right - 1, r.top + 40), (-900, r.top + 40));
        assert_eq!(width(&within(area)), 100 + 2 * 4, "no narrower than its least width");
        // The main window shrinks under it.
        let small = rc(3, 22, 203, 122);
        set_tool_area(small);
        let r = tool_rect("test").unwrap();
        assert_eq!((r.left.max(small.left), r.top), (r.left, r.top.max(small.top)));
        assert!(r.top + 15 < small.bottom && r.left + 20 < small.right, "the caption: {r:?}");
        close_tool("test");
        assert!(tool_windows().is_empty());
    }

    #[test]
    fn tab_and_shift_tab_move_the_focus() {
        let cell = shared();
        assert_eq!(focused(&cell), NAME);
        let shift = Mods { shift: true, ..Default::default() };
        press(&cell, VK_TAB);
        press(&cell, VK_TAB);
        assert_eq!(focused(&cell), IDOK);
        send(&cell, key_event(VK_TAB, true, shift));
        assert_eq!(focused(&cell), KIND);
    }

    #[test]
    fn enter_esc_and_alt_close() {
        let cell = shared();
        press(&cell, VK_RETURN);
        assert_eq!(closed_by(&cell), Some(IDOK));
        let cell = shared();
        press(&cell, VK_ESCAPE);
        assert_eq!(closed_by(&cell), Some(IDCANCEL));
        let cell = shared();
        let alt = Mods { alt: true, ..Default::default() };
        send(&cell, key_event(VIRTUAL_KEY(u16::from(b'C')), true, alt));
        send(&cell, window::Event::Text("c".into()));
        assert_eq!(closed_by(&cell), Some(IDCANCEL));
        assert_eq!(cell.borrow().form.text(NAME), "two words", "Alt's letter is not typed");
    }

    #[test]
    fn typing_replaces_and_a_double_click_selects_a_word() {
        let cell = shared();
        send(&cell, window::Event::Text("one two".into()));
        assert_eq!(cell.borrow().form.text(NAME), "one two");
        let (x, y) = {
            let p = cell.borrow();
            let area = p.form.text_area(p.form.index(NAME).unwrap());
            (area.left + 2, (area.top + area.bottom) / 2)
        };
        send(&cell, button_event(true, 1, (x, y)));
        send(&cell, button_event(false, 1, (x, y)));
        send(&cell, button_event(true, 2, (x, y)));
        send(&cell, button_event(false, 2, (x, y)));
        send(&cell, window::Event::Text("1".into()));
        assert!(cell.borrow().form.text(NAME).starts_with('1'));
        assert!(cell.borrow().form.text(NAME).ends_with("two"));
    }

    #[test]
    fn a_list_opens_scrolls_chooses_and_closes() {
        let cell = shared();
        let combo = middle(&cell, KIND);
        click(&cell, combo);
        let (rect, line) = {
            let p = cell.borrow();
            let d = p.drop.as_ref().expect("the list stays open after the click that opened it");
            assert_eq!((d.bar.page, d.bar.total, d.hover), (4, 8, Some(1)));
            assert_eq!(d.rect.top, p.form.rect(p.form.index(KIND).unwrap()).bottom);
            (d.rect, d.line)
        };
        let wheel =
            window::Event::Wheel { dx: 0.0, dy: -1.0, x: rect.left + 5, y: rect.top + 5, mods: Mods::default() };
        send(&cell, wheel);
        assert_eq!(cell.borrow().drop.as_ref().unwrap().bar.pos, 3);
        // The second line shown, by a press and release in it.
        click(&cell, (rect.left + 5, rect.top + 1 + line + line / 2));
        assert!(cell.borrow().drop.is_none());
        assert_eq!(cell.borrow().form.text(KIND), "Eel");
        // Pressed outside, in the panel and as handed back from another window.
        for outside in [(5, 100), (-1, -1)] {
            click(&cell, combo);
            assert!(cell.borrow().drop.is_some());
            send(&cell, button_event(true, 1, outside));
            assert!(cell.borrow().drop.is_none());
            assert!(cell.borrow().press.is_none(), "it closes the list and does nothing else");
        }
    }

    /// A handed-back press with no list open neither presses nor selects.
    #[test]
    fn a_press_from_another_window_does_nothing() {
        let cell = shared();
        send(&cell, button_event(true, 2, (-1, -1)));
        assert!(cell.borrow().press.is_none() && cell.borrow().ops.is_empty());
        assert_eq!(focused(&cell), NAME);
    }

    #[test]
    fn a_dialog_with_no_window_comes_back_cancelled() {
        let got = modal(window::MAIN, Spec::dialog("None", 120, 40), buttons(), None, Record::default());
        assert_eq!(got.closed_by, IDCANCEL);
    }

    const CHILD: &str = "PAINTSIMPLE_PANEL_CHILD";

    /// SDL wants one thread, and `window`'s test has it: the dialogs on the
    /// `dummy` driver run in a process of their own.
    #[test]
    fn dialogs_open_and_close() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "panel::tests::dialogs_in_a_child", "--ignored", "--nocapture"])
            .env(CHILD, "1")
            // Its "test result" is not this run's; a panic goes to stderr.
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if Instant::now() >= end {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("a dialog did not close");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What the child's steps do, in turn. A dialog's loop also steps for
    /// events the script did not push, so each answers whether what it waited
    /// for had come, and is asked again if not.
    type Act = fn() -> bool;

    thread_local! {
        static SCRIPT: RefCell<VecDeque<Act>> = const { RefCell::new(VecDeque::new()) };
    }

    thread_local! {
        /// What `script_step` says the program's timers are next due.
        static DUE: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    fn script_step() -> Option<Instant> {
        let act = SCRIPT.with(|s| s.borrow().front().copied());
        // Popped only once done: an act that opens a dialog would otherwise
        // run again under it.
        if let Some(act) = act
            && act()
        {
            SCRIPT.with(|s| s.borrow_mut().pop_front());
        }
        DUE.get()
    }

    /// SDL's windows, the oldest (the main window) first.
    fn sdl_windows() -> Vec<*mut SDL_Window> {
        let mut n = 0;
        // SAFETY: SDL gives an array of `n` windows, copied and then freed.
        let mut all = unsafe {
            let list = SDL_GetWindows(&mut n);
            let all = std::slice::from_raw_parts(list, n as usize).to_vec();
            SDL_free(list.cast());
            all
        };
        // SAFETY: live windows.
        all.sort_by_key(|&w| unsafe { SDL_GetWindowID(w).0 });
        all
    }

    fn main_id() -> SDL_WindowID {
        // SAFETY: a live window.
        unsafe { SDL_GetWindowID(sdl_windows()[0]) }
    }

    fn push(mut e: SDL_Event) {
        // SAFETY: SDL copies the event.
        assert!(unsafe { SDL_PushEvent(&mut e) });
    }

    /// Pushes a key to the main window, which hands it to the front dialog.
    fn push_key(key: SDL_Keycode) {
        let id = main_id();
        push(SDL_Event {
            key: SDL_KeyboardEvent { r#type: SDL_EVENT_KEY_DOWN, windowID: id, key, down: true, ..Default::default() },
        });
    }

    fn push_press() {
        let id = main_id();
        push(SDL_Event {
            button: SDL_MouseButtonEvent {
                r#type: SDL_EVENT_MOUSE_BUTTON_DOWN,
                windowID: id,
                button: SDL_BUTTON_LEFT as u8,
                down: true,
                clicks: 1,
                ..Default::default()
            },
        });
    }

    /// Where the oldest dialog, the window after the main one, has its caret
    /// for an input method; `None` while it takes no text.
    fn outer_caret() -> Option<(i32, i32)> {
        let window = sdl_windows()[1];
        let (mut area, mut cursor) = (SDL_Rect::default(), 0);
        // SAFETY: a live window, and locals to write to.
        unsafe {
            let known = SDL_TextInputActive(window) && SDL_GetTextInputArea(window, &mut area, &mut cursor);
            known.then_some((area.x, area.y))
        }
    }

    fn front() -> window::Id {
        open_panels()[0]
    }

    #[test]
    #[ignore = "run by `dialogs_open_and_close`, in a process of its own"]
    fn dialogs_in_a_child() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        // SAFETY: static strings. No window of this test may reach a desktop.
        unsafe { SDL_SetHintWithPriority(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr(), SDL_HINT_OVERRIDE) };
        open_main((320, 240));
        set_step(script_step);
        let run = |script: &[Act], controls: Vec<Control>| {
            SCRIPT.with(|s| *s.borrow_mut() = script.iter().copied().collect());
            let got = modal(window::MAIN, Spec::dialog("Outer", 160, 130), controls, None, Record::default());
            assert!(SCRIPT.with(|s| s.borrow().is_empty()), "closed before the script's end");
            assert!(open_panels().is_empty());
            got
        };

        // A pushed Enter, read back through `with_form` from the step.
        let got = run(
            &[|| {
                assert_eq!(with_form(front(), |f| f.text(NAME)).as_deref(), Some("two words"));
                push_key(SDLK_RETURN);
                true
            }],
            fields(),
        );
        assert_eq!(got.closed_by, IDOK);

        // A list on its popup, closed by a press on the main window.
        let got = run(
            &[
                || {
                    push_key(SDLK_TAB);
                    push_key(SDLK_F4);
                    true
                },
                || {
                    let Some(list) = open_list(front()) else { return false };
                    assert_eq!(list.rows.len(), 4);
                    assert!(list.rows[1].2 && list.rows[1].0 == "Bee");
                    push_press();
                    true
                },
                || {
                    let closed = open_list(front()).is_none();
                    if closed {
                        push_key(SDLK_ESCAPE);
                    }
                    closed
                },
            ],
            fields(),
        );
        assert_eq!(got.closed_by, IDCANCEL);

        // A dialog over a dialog, from the outer's own loop.
        let got = run(
            &[
                || {
                    assert!(outer_caret().is_some_and(|at| at != (0, 0)));
                    push(SDL_Event {
                        text: SDL_TextInputEvent {
                            r#type: SDL_EVENT_TEXT_INPUT,
                            windowID: main_id(),
                            text: c"!".as_ptr(),
                            ..Default::default()
                        },
                    });
                    true
                },
                || {
                    if open_panels().len() < 2 {
                        return false;
                    }
                    assert_eq!(outer_caret(), Some((0, 0)), "the dialog on top has no caret");
                    push_key(SDLK_ESCAPE);
                    true
                },
                || {
                    if open_panels().len() > 1 {
                        return false;
                    }
                    assert!(outer_caret().is_some_and(|at| at != (0, 0)), "given back");
                    let p = lookup(front()).unwrap();
                    assert!(p.borrow().caret_on && p.borrow().has_focus);
                    push_key(SDLK_ESCAPE);
                    true
                },
            ],
            fields(),
        );
        assert_eq!((got.inner, got.closed_by), (1, IDCANCEL));

        // A dialog without the keyboard has no caret to blink, and still wakes
        // when a timer is due.
        let got = run(
            &[
                || {
                    DUE.set(Some(Instant::now() + Duration::from_millis(100)));
                    lookup(front()).unwrap().borrow_mut().has_focus = false;
                    true
                },
                || {
                    // Anew each step: the dialog may be told of its focus late.
                    lookup(front()).unwrap().borrow_mut().has_focus = false;
                    let due = DUE.get().is_some_and(|at| Instant::now() >= at);
                    if due {
                        DUE.set(None);
                        push_key(SDLK_ESCAPE);
                    }
                    due
                },
            ],
            fields(),
        );
        assert_eq!(got.closed_by, IDCANCEL);
        window::close();
    }

    fn open_main(size: (i32, i32)) {
        window::open(&window::Options {
            title: "panel test".into(),
            size: Some(size),
            position: None,
            min_size: (100, 100),
            maximized: false,
            topmost: false,
            activate: true,
        })
        .unwrap();
        window::show();
        paint_main();
    }

    fn paint_main() {
        let (w, h) = window::size();
        window::present(&vec![0xFF00_8080; (w * h) as usize], w, h, &[]);
    }

    fn one_of_each() -> Vec<Control> {
        const DOTS: &[&str] = &["kk..kk", "kk..kk", "..gg..", "..gg..", "kk..kk", "kk..kk"];
        let mut c = fields();
        c.truncate(3);
        let items = ["Ant", "Bee", "Cat", "Dog", "Eel"].map(|t| Item { text: t.into(), ..Default::default() });
        let mut all = Form::new(vec![Control::list(50, (170, 5, 90, 60), true)], 1);
        all.set_list(50, items.to_vec(), Some(1));
        c.append(&mut all.controls);
        let editable = ["8", "10", "12", "14"].map(String::from).to_vec();
        c.extend([
            Control::label("&Size:", (5, 55, 40, 20)),
            Control::combo(51, (50, 55, 100, 20), editable, "12", true, Filter::Any, 4),
            Control::new(52, Kind::Check { checked: true }, (5, 80, 80, 14), "&Bold"),
            Control::radio(53, "&One", (5, 96, 60, 14), 1, true),
            Control::radio(54, "&Two", (65, 96, 60, 14), 1, false),
            Control::group("A group", (170, 70, 90, 45)),
            Control::toggle(55, (180, 85, 24, 22), Art::Rows(DOTS), false, "toggle"),
            Control::toggle(56, (210, 85, 24, 22), Art::Rows(DOTS), true, "toggle"),
            Control::image(Art::Rows(DOTS), (245, 92)),
            Control::separator((5, 118, 255, 2)),
            Control::wrapped(0, "Wrapped text goes on to a second line.", (5, 123, 140, 30)),
            Control::custom(CLOSES_ON_PRESS, (150, 123, 30, 23), true),
            Control::button(NESTED, "&More", (185, 123, 75, 23)),
            Control::default_button(IDOK, "OK", (105, 155, 75, 23)),
            Control::button(IDCANCEL, "Cancel", (185, 155, 75, 23)),
        ]);
        c
    }

    /// An example dialog with one of each control. The environment says the
    /// theme (`PAINTSIMPLE_THEME`, 0 to 2) and whether it is larger than the
    /// screen (`PAINTSIMPLE_PANEL_BIG`). It prints the controls' rectangles
    /// and what the main window then gets. Run it only in a sway of one's own.
    #[test]
    #[ignore = "opens a window: run it in a private sway"]
    fn shows_an_example_in_a_private_sway() {
        assert!(std::env::var_os("PAINTSIMPLE_PRIVATE_SWAY").is_some(), "not in a private sway");
        // SAFETY: the script runs this test alone, before SDL starts.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "disabled:") };
        let theme = std::env::var("PAINTSIMPLE_THEME").ok().and_then(|v| v.parse().ok());
        THEME.set(Some(ThemeId::ALL[theme.unwrap_or(0)]));
        open_main((900, 600));
        // A tiling system gives the window its size only now, and what has no
        // picture there takes no press.
        let settled = Instant::now() + Duration::from_millis(300);
        while Instant::now() < settled {
            window::wait(Some(settled));
            paint_main();
        }
        set_step(|| {
            thread_local!(static LAST: RefCell<String> = const { RefCell::new(String::new()) });
            let id = front();
            let mut now = with_form(id, |f| {
                (0..f.controls.len())
                    .map(|i| {
                        let (c, r) = (&f.controls[i], f.rect(i));
                        let at = (r.left, r.top, r.right, r.bottom);
                        format!("{} {:?} {:?} {}\n", c.id, at, c.shown_text(), f.focus == Some(i))
                    })
                    .collect::<String>()
            })
            .unwrap_or_default();
            if let Some(list) = open_list(id) {
                let r = list.rect;
                now += &format!("list {:?}\n", (r.left, r.top, r.right, r.bottom));
            }
            LAST.with(|l| {
                if *l.borrow() != now {
                    println!("size {:?}\n{now}--", window::size_of(id));
                    *l.borrow_mut() = now;
                }
            });
            None
        });
        let big = std::env::var_os("PAINTSIMPLE_PANEL_BIG").is_some();
        let (w, h) = if big { (1600, 1100) } else { (265, 183) };
        let spec = Spec::dialog("One of each", w, h);
        let got = modal(window::MAIN, spec, one_of_each(), None, Record::default());
        println!("closed by {}", got.closed_by);
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            for (w, e) in window::wait(Some(end)) {
                if matches!(e, window::Event::Button { .. } | window::Event::Move { .. }) {
                    println!("main after {w:?} {e:?}");
                }
            }
        }
        window::close();
    }
}
