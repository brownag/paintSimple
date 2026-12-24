//! The tool windows: the Fonts toolbar (View > Text Toolbar, shown while
//! a text box is open), the document history (Edit > History) and the
//! thumbnail (View > Zoom > Show Thumbnail). Each is a `panel` tool
//! window, inside the main window; this module opens and closes them as the app's state asks and
//! keeps what they show up to date.
//!
//! The history window follows jspaint's `show_document_history`
//! (`src/functions.js`; see THIRD-PARTY-NOTICES.md): a linear timeline
//! or a tree of every state, the current one bold, those off its branch
//! grey; choosing one goes to it. The thumbnail follows jspaint's: the
//! picture at 100%, a window's worth of it scrolled to the same fraction
//! as the main view ([`thumbnail_view`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use paint_core::editor::{Font, Mark};
use paint_core::render::{Scene, render_region};
use paint_core::{Editor, History, NodeId, Rect, ToolId, View};

use crate::art;
use crate::draw::Painter;
use crate::fonts::families;
use crate::panel::{self, Action, Art, Control, Event, Form, IDCANCEL, Item, Logic, Spec};
use crate::sys::RECT;
use crate::widgets::Filter;

const FONTS: &str = "fonts";
const HISTORY: &str = "history";
const THUMBNAIL: &str = "thumbnail";

thread_local! {
    /// Where each tool window was last, for the rest of the session.
    static PLACES: RefCell<HashMap<&'static str, (i32, i32)>> = RefCell::new(HashMap::new());
    static TREE_MODE: Cell<bool> = const { Cell::new(false) };
}

fn remember(key: &'static str) {
    if let Some(r) = panel::tool_rect(key) {
        PLACES.with(|p| p.borrow_mut().insert(key, (r.left, r.top)));
    }
}

/// Where a tool window opens: where it was, or at `(dx, dy)` (at 100%)
/// from the main window's top-left corner.
fn place(key: &'static str, dx: i32, dy: i32) -> (i32, i32) {
    if let Some(p) = PLACES.with(|p| p.borrow().get(key).copied()) {
        return p;
    }
    let s = crate::ui::scale();
    (dx * s, dy * s)
}

fn close(key: &'static str) {
    remember(key);
    panel::close_tool(key);
}

/// Opens or closes the tool windows to match View's settings and the
/// editor, and refreshes what they show. View's `parts` are the one truth
/// about the toolbar and the thumbnail. Called with the app state free.
pub fn sync() {
    let parts = crate::ui::parts();
    let Some((has_text, font)) = crate::ui::with_editor(|ed, _| (ed.has_text_box(), ed.font().clone())) else {
        return;
    };

    let fonts_wanted = parts.text_toolbar && has_text;
    match (fonts_wanted, panel::tool(FONTS)) {
        (true, false) => open_fonts(&font),
        (false, true) => close(FONTS),
        (true, true) => refresh_fonts(&font),
        (false, false) => {}
    }
    match (parts.thumbnail, panel::tool(THUMBNAIL)) {
        (true, false) => open_thumbnail(),
        (false, true) => close(THUMBNAIL),
        _ => {}
    }
    refresh_history(false);
}

/// The view or the picture changed: the thumbnail repaints. Safe inside
/// the app state's borrow: it only marks the picture stale.
pub fn view_moved() {
    panel::redraw_tool(THUMBNAIL);
}

// ---- The Fonts toolbar.

const FAMILY: u32 = 1;
const SIZE: u32 = 2;
const BOLD: u32 = 3;
const ITALIC: u32 = 4;
const UNDERLINE: u32 = 5;
const SMOOTH: u32 = 6;
const VERTICAL: u32 = 7;
/// The point sizes offered, as Paint's list; any from 8 to 72 can be typed.
const SIZES: [u32; 16] = [8, 9, 10, 11, 12, 14, 16, 18, 20, 22, 24, 26, 28, 36, 48, 72];
const MIN_SIZE: u32 = 8;
const MAX_SIZE: u32 = 72;

/// The vertical text toggle's picture: an "A" on its side and an arrow
/// down.
const VERTICAL_ART: [&str; 10] = [
    "..........k..",
    "..........k..",
    "k.........k..",
    "kkk.......k..",
    "..kkkk....k..",
    "..k..kkk..k..",
    "..kkkk....k..",
    "kkk.....k.k.k",
    "k........kkk.",
    "..........k..",
];

/// The antialiasing toggle's picture: an "A" with grey edges.
const SMOOTH_ART: [&str; 11] = [
    "......k......",
    ".....gkg.....",
    ".....kgk.....",
    "....gk.kg....",
    "....k...k....",
    "...gk...kg...",
    "...kkkkkkk...",
    "..gk.....kg..",
    "..k.......k..",
    ".gk.......kg.",
    "kkk.......kkk",
];

struct FontsLogic {
    /// The font the toolbar shows: the editor's.
    shown: Font,
}

impl FontsLogic {
    /// Applies `font` to the text box once the toolbar is free, then
    /// gives the keyboard back to the picture. Not while a file is read
    /// or written, when the picture must not change (`files::busy`).
    fn apply(&mut self, form: &mut Form, font: Font) -> Action {
        if crate::files::busy() {
            self.show(form);
            return Action::None;
        }
        self.shown = font.clone();
        Action::Later(Box::new(move || {
            crate::ui::editor_do(|ed, _| ed.set_font(font));
            panel::give_back_focus();
        }))
    }

    fn show(&self, form: &mut Form) {
        let f = &self.shown;
        form.set_text(FAMILY, &f.family);
        form.set_text(SIZE, &f.size_pt.to_string());
        form.set_checked(BOLD, f.bold);
        form.set_checked(ITALIC, f.italic);
        form.set_checked(UNDERLINE, f.underline);
        form.set_checked(VERTICAL, f.vertical);
        form.set_checked(SMOOTH, f.antialias);
    }
}

impl Logic for FontsLogic {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        let mut font = self.shown.clone();
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Later(Box::new(|| {
                let p = crate::ui::parts();
                crate::ui::set_parts(crate::ui::Parts { text_toolbar: false, ..p });
            })),
            (FAMILY, Event::Selected(_) | Event::Commit) => {
                let typed = form.text(FAMILY);
                match families().iter().find(|f| f.eq_ignore_ascii_case(typed.trim())) {
                    Some(name) => {
                        font.family = name.clone();
                        self.apply(form, font)
                    }
                    None => {
                        self.show(form);
                        Action::None
                    }
                }
            }
            (SIZE, Event::Selected(_) | Event::Commit) => match form.text(SIZE).trim().parse::<u32>() {
                Ok(n) if (MIN_SIZE..=MAX_SIZE).contains(&n) => {
                    font.size_pt = n;
                    self.apply(form, font)
                }
                _ => {
                    self.show(form);
                    Action::None
                }
            },
            (BOLD, Event::Click) => {
                font.bold = form.checked(BOLD);
                self.apply(form, font)
            }
            (ITALIC, Event::Click) => {
                font.italic = form.checked(ITALIC);
                self.apply(form, font)
            }
            (UNDERLINE, Event::Click) => {
                font.underline = form.checked(UNDERLINE);
                self.apply(form, font)
            }
            (VERTICAL, Event::Click) => {
                font.vertical = form.checked(VERTICAL);
                self.apply(form, font)
            }
            (SMOOTH, Event::Click) => {
                font.antialias = form.checked(SMOOTH);
                self.apply(form, font)
            }
            _ => Action::None,
        }
    }
}

fn open_fonts(font: &Font) {
    let tt = |i: i32| Art::Sprite(&art::TEXT_TOOLS, (16 * i, 0, 16, 15));
    let sizes: Vec<String> = SIZES.iter().map(u32::to_string).collect();
    let controls = vec![
        Control::combo(FAMILY, (4, 4, 160, 21), families().to_vec(), &font.family, true, Filter::Any, 12),
        Control::combo(SIZE, (168, 4, 40, 21), sizes, &font.size_pt.to_string(), true, Filter::Digits, 10),
        Control::toggle(BOLD, (214, 3, 23, 22), tt(0), font.bold, "Bold"),
        Control::toggle(ITALIC, (237, 3, 23, 22), tt(1), font.italic, "Italic"),
        Control::toggle(UNDERLINE, (260, 3, 23, 22), tt(2), font.underline, "Underline"),
        Control::toggle(VERTICAL, (283, 3, 23, 22), Art::Rows(&VERTICAL_ART), font.vertical, "Vertical"),
        Control::toggle(SMOOTH, (312, 3, 23, 22), Art::Rows(&SMOOTH_ART), font.antialias, "Smooth"),
    ];
    let spec = Spec::tool("Fonts", 339, 29, false);
    let pos = place(FONTS, 72, 64);
    panel::open_tool(FONTS, spec, controls, Box::new(FontsLogic { shown: font.clone() }), pos);
}

fn refresh_fonts(font: &Font) {
    if panel::peek_tool::<FontsLogic, _>(FONTS, |logic, _| logic.shown == *font) != Some(false) {
        return;
    }
    panel::with_tool::<FontsLogic, _>(FONTS, |logic, form| {
        if logic.shown != *font {
            logic.shown = font.clone();
            logic.show(form);
        }
    });
}

// ---- The history window.

const MODE: u32 = 1;
const LIST: u32 = 2;

struct HistoryLogic {
    /// The states in the list's order.
    ids: Vec<NodeId>,
    /// What the list was built from: the current state and the count.
    built: Option<(NodeId, usize)>,
}

impl Logic for HistoryLogic {
    fn event(&mut self, _form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => {
                remember(HISTORY);
                Action::Close
            }
            (MODE, Event::Selected(k)) => {
                TREE_MODE.set(k == 1);
                self.built = None;
                Action::Later(Box::new(|| refresh_history(true)))
            }
            (LIST, Event::Selected(k) | Event::Activate(k)) => {
                let Some(&node) = self.ids.get(k) else { return Action::None };
                // While a file is read or written the picture must not
                // change: the list goes back to the current state.
                if crate::files::busy() {
                    self.built = None;
                    return Action::Later(Box::new(|| refresh_history(true)));
                }
                Action::Later(Box::new(move || {
                    crate::ui::editor_do(|ed, _| ed.go_to(node));
                }))
            }
            _ => Action::None,
        }
    }
}

/// The history's states in the window's order, as jspaint lists them:
/// each state after its children (post-order), then reversed for the
/// tree, or sorted oldest first for the timeline. With each, its depth.
pub fn history_order<M>(h: &History<M>, tree: bool) -> Vec<(NodeId, i32)> {
    let mut out = Vec::new();
    let mut stack = vec![(h.root(), 0, false)];
    while let Some((id, depth, expanded)) = stack.pop() {
        if expanded {
            out.push((id, depth));
            continue;
        }
        stack.push((id, depth, true));
        for &c in h.children(id).iter().rev() {
            stack.push((c, depth + 1, false));
        }
    }
    if tree {
        out.reverse();
    } else {
        out.sort_by_key(|&(id, _)| id);
    }
    out
}

/// The list's lines and the current state's place in it.
fn history_items<M>(h: &History<M>, tree: bool) -> (Vec<NodeId>, Vec<Item>, Option<usize>) {
    let current = h.current();
    let mut ancestors = Vec::new();
    let mut at = h.parent(current);
    while let Some(a) = at {
        ancestors.push(a);
        at = h.parent(a);
    }
    let order = history_order(h, tree);
    let mut ids = Vec::with_capacity(order.len());
    let mut items = Vec::with_capacity(order.len());
    let mut sel = None;
    for (k, &(id, depth)) in order.iter().enumerate() {
        let name = h.name(id);
        let text = if id == h.root() { format!("{name} (Start of History)") } else { name.to_string() };
        let icon = ToolId::ALL
            .iter()
            .position(|t| t.name() == name)
            .map(|i| Art::Sprite(&art::TOOLS, (16 * i as i32, 0, 16, 16)));
        if id == current {
            sel = Some(k);
        }
        ids.push(id);
        items.push(Item {
            text,
            indent: if tree { depth * 8 } else { 0 },
            icon,
            bold: id == current,
            dim: id != current && !ancestors.contains(&id),
        });
    }
    (ids, items, sel)
}

/// Rebuilds the history list if the history moved or grew (or `force`).
fn refresh_history(force: bool) {
    if !panel::tool(HISTORY) {
        return;
    }
    let tree = TREE_MODE.get();
    let Some(stamp) = crate::ui::with_editor(|ed, _| (ed.history().current(), ed.history().node_count())) else {
        return;
    };
    let stale = panel::peek_tool::<HistoryLogic, _>(HISTORY, |logic, _| force || logic.built != Some(stamp));
    if stale != Some(true) {
        return;
    }
    let Some((ids, items, sel)) = crate::ui::with_editor(|ed: &mut Editor, _| history_items(ed.history(), tree)) else {
        return;
    };
    panel::with_tool::<HistoryLogic, _>(HISTORY, |logic, form| {
        logic.ids = ids;
        logic.built = Some(stamp);
        form.set_list(LIST, items, sel);
    });
}

/// Edit > History: opens the history window, or refreshes it when it is
/// open.
pub fn show_history() {
    if panel::tool(HISTORY) {
        refresh_history(true);
        return;
    }
    let modes = vec!["Linear timeline".to_string(), "Tree".to_string()];
    let mode = if TREE_MODE.get() { "Tree" } else { "Linear timeline" };
    let controls = vec![
        Control::combo(MODE, (10, 10, 140, 21), modes, mode, false, Filter::Any, 2),
        Control::list(LIST, (10, 40, 270, 290), false),
    ];
    let spec = Spec::tool("Document History", 290, 340, false);
    let pos = place(HISTORY, 300, 60);
    let logic = HistoryLogic { ids: Vec::new(), built: None };
    panel::open_tool(HISTORY, spec, controls, Box::new(logic), pos);
    refresh_history(true);
}

// ---- The thumbnail.

/// The editor as the thumbnail shows it: the picture with the selection's
/// and the text box's outlines, as jspaint's thumbnail draws them, but no
/// handles or other marks.
struct Thumb<'a> {
    ed: &'a Editor,
    outlines: Vec<Mark>,
}

impl<'a> Thumb<'a> {
    fn new(ed: &'a Editor) -> Self {
        let outlines = ed.marks().iter().filter(|m| matches!(m, Mark::Outline { .. })).cloned().collect();
        Self { ed, outlines }
    }
}

impl Scene for Thumb<'_> {
    fn size(&self) -> (u32, u32) {
        Scene::size(self.ed)
    }

    fn compose_row(&self, y: u32, x0: u32, out: &mut [u32]) {
        Scene::compose_row(self.ed, y, x0, out);
    }

    fn marks(&self) -> &[Mark] {
        &self.outlines
    }
}

/// The view a thumbnail `w` x `h` pixels shows at 100%: scrolled to the
/// same fraction as the main view, as jspaint's thumbnail is.
pub fn thumbnail_view(main: &View, w: i32, h: i32) -> View {
    let mut v = View::new(main.image_w, main.image_h, 0);
    v.zoom_pct = 100;
    v.set_viewport(w, h);
    let frac = |scroll: i32, max: i32| if max > 0 { f64::from(scroll) / f64::from(max) } else { 0.0 };
    v.scroll_x = (frac(main.scroll_x, main.max_scroll_x()) * f64::from(v.max_scroll_x())).round() as i32;
    v.scroll_y = (frac(main.scroll_y, main.max_scroll_y()) * f64::from(v.max_scroll_y())).round() as i32;
    v.clamp_scroll();
    v
}

struct ThumbnailLogic {
    buf: Vec<u32>,
}

impl Logic for ThumbnailLogic {
    fn event(&mut self, _form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Later(Box::new(|| {
                let p = crate::ui::parts();
                crate::ui::set_parts(crate::ui::Parts { thumbnail: false, ..p });
            })),
            _ => Action::None,
        }
    }

    fn paint(&mut self, p: &mut Painter, _form: &Form, _id: u32, r: RECT) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return;
        }
        self.buf.resize((w * h) as usize, 0);
        let colors = p.t.view_colors();
        let buf = &mut self.buf;
        let drawn = crate::ui::with_editor(|ed, view| {
            let tv = thumbnail_view(view, w, h);
            render_region(&Thumb::new(ed), &tv, Rect::new(0, 0, w, h), colors, buf, w as usize);
        });
        if drawn.is_some() {
            p.put(r.left, r.top, w, h, &self.buf, w as usize);
        } else {
            p.fill(r, colors.workspace);
        }
    }
}

fn open_thumbnail() {
    let mut spec = Spec::tool("Thumbnail", 256, 256, true);
    spec.min_size = (52, 36);
    let pos = place(THUMBNAIL, 420, 90);
    let logic = ThumbnailLogic { buf: Vec::new() };
    panel::open_tool(THUMBNAIL, spec, vec![Control::fill(1)], Box::new(logic), pos);
}

#[cfg(test)]
mod tests {
    use super::*;
    use paint_core::Document;

    /// A history root -> a -> b, then back to a and a new branch c:
    /// the timeline lists by age, the tree each branch's newest first.
    #[test]
    fn history_orders() {
        let mut doc = Document::new(4, 4, 0xFFFF_FFFF);
        let mut h: History<()> = History::new(&doc, "New", ());
        let step = |h: &mut History<()>, doc: &mut Document, name: &str| {
            h.begin(doc);
            h.commit(doc, name, ())
        };
        let a = step(&mut h, &mut doc, "Pencil");
        let b = step(&mut h, &mut doc, "Brush");
        h.undo(&mut doc);
        let c = step(&mut h, &mut doc, "Text");
        let root = h.root();
        let linear: Vec<NodeId> = history_order(&h, false).into_iter().map(|(id, _)| id).collect();
        assert_eq!(linear, [root, a, b, c]);
        let tree = history_order(&h, true);
        assert_eq!(tree, [(root, 0), (a, 1), (c, 2), (b, 2)]);

        let (ids, items, sel) = history_items(&h, true);
        assert_eq!(ids[sel.unwrap()], c);
        assert_eq!(items[0].text, "New (Start of History)");
        assert!(items[sel.unwrap()].bold);
        // b is off the current branch: grey; a is an ancestor: not.
        let at = |id| ids.iter().position(|&x| x == id).unwrap();
        assert!(items[at(b)].dim && !items[at(a)].dim);
        assert_eq!(items[at(c)].indent, 16);
        assert!(items[at(a)].icon.is_some() && items[0].icon.is_none());
    }

    #[test]
    fn thumbnail_follows_the_scroll_fraction() {
        let mut main = View::new(1000, 800, 4);
        main.set_viewport(300, 200);
        main.zoom_pct = 200;
        main.scroll_x = main.max_scroll_x();
        main.scroll_y = 0;
        let t = thumbnail_view(&main, 108, 92);
        assert_eq!((t.scroll_x, t.scroll_y), (1000 - 108, 0));
        // An image the thumbnail holds whole is not scrolled.
        let small = View::new(50, 40, 4);
        let t = thumbnail_view(&small, 108, 92);
        assert_eq!((t.scroll_x, t.scroll_y), (0, 0));
    }
}
