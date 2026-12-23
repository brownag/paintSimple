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
//! Work that needs a window, or calls into the rest of the app (capturing
//! the pointer, opening the drop-down list, applying a dialog's choice, a
//! nested message box), is queued as an [`Op`] for the window code.

use std::any::Any;

use paint_core::Rect;

use crate::art::Sprite;
use crate::commands::mnemonic;
use crate::draw::{
    self, ARROW_DOWN, Align, CAPTION_BUTTON, CHECK_SIZE, Caption, Fonts, Glyph, Painter, RADIO_SIZE,
    SMALL_CAPTION_BUTTON, contains, height, inset, offset, rc, scaled, width, xywh,
};
use crate::sys::{
    DT_END_ELLIPSIS, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND, RECT, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F4, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
    VK_UP,
};
use crate::widgets::{Filter, ScrollBar, ScrollPart, TextField};

pub const IDOK: u32 = 1;
pub const IDCANCEL: u32 = 2;

/// A scroll bar's width and its arrow buttons' height, at 100%.
const SCROLL_W: i32 = 16;
/// A combo box's drop-down button's width, at 100%.
const COMBO_BUTTON: i32 = 16;
/// The text box's left margin inside an edit box's border, at 100%.
const TEXT_MARGIN: i32 = 2;
const ARROW_UP: [&str; 4] = ["...k...", "..kkk..", ".kkkkk.", "kkkkkkk"];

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
}

impl Art {
    fn size(&self) -> (i32, i32) {
        match self {
            Art::Sprite(_, (_, _, w, h)) => (*w, *h),
            Art::Rows(rows) => (rows.first().map_or(0, |r| r.len() as i32), rows.len() as i32),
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
    pub hwnd: HWND,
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
            hwnd: HWND::default(),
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
        match self.get(id).map(|c| (&c.kind, &c.text)) {
            Some((Kind::Edit { field, .. } | Kind::Combo { field, .. }, _)) => field.text(),
            Some((_, t)) => t.clone(),
            None => String::new(),
        }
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
        matches!(
            self.get(id).map(|c| &c.kind),
            Some(Kind::Check { checked: true } | Kind::Radio { checked: true, .. } | Kind::Toggle { on: true, .. })
        )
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
    hwnd: HWND,
    ctl: usize,
    hover: Option<usize>,
    bar: ScrollBar,
    line: i32,
    /// The list's size in pixels.
    size: (i32, i32),
    /// The thumb held: position and pointer y it started at.
    thumb: Option<(i32, i32)>,
}

/// Work that runs after a panel's state is released.
enum Op {
    Capture,
    Release,
    OpenDrop(usize),
    CloseDrop,
    Close,
    Later(Box<dyn FnOnce()>),
    /// Gives activation back to the main window: Esc in a tool window.
    ReturnFocus,
    Resize,
    Caret(bool),
    Repaint(HWND),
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
    // ponytail: this panel only; SDL's clipboard in milestone 4
    clipboard: String,
}

fn scale_for(dpi: u32) -> i32 {
    (((dpi + 48) / 96) as i32).max(1)
}

impl Panel {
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
            self.ops.push(Op::Capture);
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
                self.ops.push(Op::Capture);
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
                self.ops.push(Op::Capture);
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
                self.ops.push(Op::Capture);
            }
            Kind::Custom { .. } => {
                self.take_focus(i);
                let id = self.form.controls[i].id;
                let m = if double { Mouse::DoubleClick } else { Mouse::Down };
                self.fire(id, Event::Mouse(m, x - r.left, y - r.top));
                self.press = Some(Press::Custom(i));
                self.ops.push(Op::Capture);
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
        self.ops.push(Op::Release);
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

    fn wheel(&mut self, x: i32, y: i32, delta: i32) {
        let Some(i) = self.hit_control(x, y) else { return };
        let steps = -delta / 40;
        if let Kind::List { bar, .. } = &mut self.form.controls[i].kind {
            bar.set_pos(bar.pos + steps);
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
            self.ops.push(Op::Repaint(d.hwnd));
        }
        true
    }

    fn drop_jump(&mut self, ch: char) {
        let Some(d) = &self.drop else { return };
        let (i, cur, hwnd) = (d.ctl, d.hover, d.hwnd);
        let Kind::Combo { items, .. } = &self.form.controls[i].kind else { return };
        if let Some(k) = jump(items, cur, ch)
            && let Some(d) = &mut self.drop
        {
            d.hover = Some(k);
            d.bar.show(k as i32);
            self.ops.push(Op::Repaint(hwnd));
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
        let r = rc(0, 0, d.size.0, d.size.1);
        let inner = inset(r, s);
        let need_bar = d.bar.total > d.bar.page;
        let lines = if need_bar { rc(inner.left, inner.top, inner.right - SCROLL_W * s, inner.bottom) } else { inner };
        let row = |y: i32, d: &Drop| {
            let k = (y - lines.top) / d.line + d.bar.pos;
            (y >= lines.top && y < lines.bottom && k < d.bar.total).then_some(k as usize)
        };
        let hwnd = d.hwnd;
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
                self.ops.push(Op::Repaint(hwnd));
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
                self.ops.push(Op::Repaint(hwnd));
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

    fn drop_wheel(&mut self, delta: i32) {
        if let Some(d) = &mut self.drop {
            d.bar.set_pos(d.bar.pos - delta / 40);
            self.ops.push(Op::Repaint(d.hwnd));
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
    use super::*;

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
        let mut p = Panel {
            spec: Spec::dialog("Test", 100, 40),
            form: Form::new(vec![Control::edit(30, (0, 0, 60, 20), "", Filter::Any, 0)], 1),
            logic: Box::new(Seen::default()),
            active: true,
            has_focus: true,
            press: None,
            key_press: None,
            drop: None,
            ops: Vec::new(),
            done: false,
            caret_on: true,
            size: (106, 64),
            clipboard: String::new(),
        };
        p.layout();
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
}
