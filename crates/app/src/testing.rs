//! The verbs a test sends on standard input, with `--unattended`, each line
//! answered by one line on standard output: `answer`, `file` and `command`
//! (`files::test_command`), `layout` (where the window's parts are) and
//! `state` (what the program has handled and shows). Without `--unattended`
//! standard input is not read and nothing is printed.
//!
//! `layout` and `state` answer in JSON on one line. Rectangles are
//! `[x,y,width,height]` in window pixels, zero-sized where a part is hidden.
//! `layout` lists the menu bar's titles and, for each open menu, its items
//! (separators left out). `dialogs` (the front one first) and `toolwindows` list each
//! window's controls, in that window's own pixels, and its open drop-down list;
//! a dialog has its `size`, a tool window its `rect` in the main window.
//! Under a dialog the verbs are answered too, but `command` with `error dialog`.
//! The counts in `state` let a test wait until all it sent has been handled:
//! a line is answered only once what came before it has been presented.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::Mutex;

use crate::chrome::{Chooser, Hit, Layout, NORMAL_SIZE, SWATCHES, TOOLS};
use crate::draw::{offset, rc};
use crate::frame::Geometry;
use crate::panel::{self, Form, OpenList};
use crate::scrollbar::{Bar, Part};
use crate::sys::{RECT, VK_MENU};
use crate::window::{self, Event};

/// What the reader thread hands to the UI thread.
#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Line(Vec<u8>),
    /// The test that had sent lines is gone.
    End,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verb<'a> {
    Layout,
    State,
    /// For `files::test_command`, which knows the rest.
    Files(&'a str),
}

/// The events handled since start-up.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    moves: u64,
    /// Presses and releases.
    buttons: u64,
    wheels: u64,
    /// Presses and releases; Shift, Ctrl and Alt alone make none.
    keys: u64,
    /// Typed characters.
    chars: u64,
    pointer: Option<(i32, i32)>,
}

static QUEUE: Mutex<VecDeque<Input>> = Mutex::new(VecDeque::new());

thread_local! {
    static COUNTS: Cell<Counts> = Cell::default();
}

fn push(input: Input) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(input);
    window::wake();
}

/// Reads standard input on a thread of its own, which is never joined: the
/// process's end ends a read that is still waiting.
pub fn start() {
    std::thread::spawn(|| read(std::io::stdin().lock(), push));
}

/// Hands on each line, then [`Input::End`]; but not if there was no line, as
/// with no pipe at all, which must not close the program.
fn read(mut from: impl BufRead, mut to: impl FnMut(Input)) {
    let mut any = false;
    loop {
        let mut line = Vec::new();
        match from.read_until(b'\n', &mut line) {
            Ok(1..) => to(Input::Line(line)),
            Ok(0) | Err(_) => break,
        }
        any = true;
    }
    if any {
        to(Input::End);
    }
}

/// The oldest input not yet handled.
pub fn take() -> Option<Input> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
}

/// Returns a taken input to the head of the queue, without waking anyone: it
/// is met again after whatever happens next.
pub fn put_back(input: Input) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_front(input);
}

/// What `line` asks for, or the reply that says why nothing.
pub fn parse(line: &[u8]) -> Result<Verb<'_>, &'static str> {
    let line = std::str::from_utf8(line).map_err(|_| "error not UTF-8")?.trim_end_matches(['\r', '\n']);
    Ok(match line {
        "layout" => Verb::Layout,
        "state" => Verb::State,
        _ => Verb::Files(line),
    })
}

/// Answers a line. A test that has gone is not an error.
pub fn reply(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

/// Counts an event the program is about to handle.
pub fn count(e: &Event) {
    let mut c = COUNTS.get();
    match *e {
        Event::Move { x, y, .. } => {
            c.moves += 1;
            c.pointer = Some((x, y));
        }
        Event::Button { x, y, .. } => {
            c.buttons += 1;
            c.pointer = Some((x, y));
        }
        Event::Wheel { x, y, .. } => {
            c.wheels += 1;
            c.pointer = Some((x, y));
        }
        Event::Key { vk, .. } if vk != VK_MENU => c.keys += 1,
        Event::Text(ref s) => c.chars += s.chars().count() as u64,
        _ => return,
    }
    COUNTS.set(c);
}

/// What `state` says beside the counts.
#[derive(Debug)]
pub struct State<'a> {
    pub busy: bool,
    pub jobs: usize,
    pub zoom: u32,
    pub scroll: (i32, i32),
    pub image: (i32, i32),
    /// The tool's place in `ToolId::ALL`.
    pub tool: usize,
    pub textbox: bool,
    /// The menus have the mouse and the keyboard.
    pub menus: bool,
    pub title: &'a str,
    /// Fullscreen Paint.
    pub fullscreen: bool,
    /// Fullscreen Image's zoom and scroll, while it shows.
    pub bitmap: Option<(u32, i32, i32)>,
}

/// `s` as a JSON string.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn state_line(s: &State) -> String {
    let c = COUNTS.get();
    let pointer = c.pointer.map_or("null".to_string(), |(x, y)| format!("[{x},{y}]"));
    format!(
        "{{\"moves\":{},\"buttons\":{},\"wheels\":{},\"keys\":{},\"chars\":{},\"pointer\":{pointer},\"busy\":{},\
         \"jobs\":{},\"zoom\":{},\"scroll\":[{},{}],\"image\":[{},{}],\"tool\":{},\"textbox\":{},\"menus\":{},\"title\":{},\
         \"fullscreen\":{},\"bitmap\":{}}}",
        c.moves,
        c.buttons,
        c.wheels,
        c.keys,
        c.chars,
        u8::from(s.busy),
        s.jobs,
        s.zoom,
        s.scroll.0,
        s.scroll.1,
        s.image.0,
        s.image.1,
        s.tool,
        u8::from(s.textbox),
        u8::from(s.menus),
        quoted(s.title),
        u8::from(s.fullscreen),
        s.bitmap.map_or("null".to_string(), |(zoom, x, y)| format!("[{zoom},{x},{y}]")),
    )
}

/// What `layout` says.
pub struct Places<'a> {
    pub window: (i32, i32),
    pub geometry: &'a Geometry,
    /// The chrome, from the origin of the frame's client area.
    pub layout: &'a Layout,
    pub chooser: Chooser,
    pub area: RECT,
    pub view: RECT,
    /// The whole picture as it lies, scrolled out of the view or not.
    pub canvas: RECT,
    /// The scroll bars shown, horizontal first, from the canvas area's
    /// origin.
    pub bars: [Option<Bar>; 2],
    /// The menu bar's titles, from the same origin as [`Self::layout`].
    pub titles: Vec<RECT>,
    /// The items of each open menu, the bar's first.
    pub popups: Vec<Vec<Row>>,
}

/// An item of an open menu.
pub struct Row {
    /// From the same origin as [`Places::layout`].
    pub rect: RECT,
    /// As shown, without the mnemonic's mark.
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub highlighted: bool,
}

fn rect(r: RECT) -> String {
    format!("[{},{},{},{}]", r.left, r.top, (r.right - r.left).max(0), (r.bottom - r.top).max(0))
}

fn list(rects: impl Iterator<Item = String>) -> String {
    format!("[{}]", rects.collect::<Vec<_>>().join(","))
}

/// The options box's items, found by the hit test that a click on them
/// takes (`chrome` keeps their places to itself).
fn options(l: &Layout, chooser: Chooser) -> Vec<RECT> {
    let (area, mut items) = (l.options_box(), Vec::<RECT>::new());
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            let Hit::Option(i) = l.hit(x, y, chooser) else { continue };
            if items.len() <= i {
                items.resize(i + 1, RECT::default());
            }
            let r = &mut items[i];
            if r.left == r.right {
                *r = rc(x, y, x + 1, y + 1);
            }
            *r = rc(r.left.min(x), r.top.min(y), r.right.max(x + 1), r.bottom.max(y + 1));
        }
    }
    items
}

pub fn layout_line(p: &Places) -> String {
    let (l, g, main) = (p.layout, p.geometry, p.geometry.client);
    let at = |r: RECT| rect(offset(r, main.left, main.top));
    // Fullscreen has no caption, so no buttons.
    let caption = |r: RECT| rect(if g.caption.bottom > g.caption.top { r } else { RECT::default() });
    // A part of a box that is hidden or too small is not there.
    let within = |r: RECT, of: RECT| {
        let (left, top) = (r.left.max(of.left), r.top.max(of.top));
        let (right, bottom) = (r.right.min(of.right), r.bottom.min(of.bottom));
        at(if left < right && top < bottom { rc(left, top, right, bottom) } else { rc(r.left, r.top, r.left, r.top) })
    };
    let tool = |i| within(l.tool(i), l.toolbox);
    let color = |r| within(r, l.colorbox);
    let bar = |b: Option<Bar>| {
        let Some(b) = b else { return "null".to_string() };
        let part = |part| b.part_rect(part).unwrap_or_default();
        let (before, after) = (part(Part::PageBack), part(Part::PageForward));
        let track = rc(before.left, before.top, after.right, after.bottom);
        let in_area = |r: RECT| rect(offset(r, p.area.left, p.area.top));
        format!(
            "{{\"less\":{},\"track\":{},\"thumb\":{},\"more\":{}}}",
            in_area(part(Part::Back)),
            in_area(track),
            in_area(part(Part::Thumb)),
            in_area(part(Part::Forward))
        )
    };
    let row = |r: &Row| {
        format!(
            "{{\"rect\":{},\"label\":{},\"enabled\":{},\"checked\":{},\"highlighted\":{}}}",
            at(r.rect),
            quoted(&r.label),
            u8::from(r.enabled),
            u8::from(r.checked),
            u8::from(r.highlighted)
        )
    };
    format!(
        "{{\"window\":[{},{}],\"scale\":{},\"view\":{},\"canvas\":{},\"area\":{},\"menu\":{},\"toolbox\":{},\"colorbox\":{},\
         \"status\":{},\"tools\":{},\"fit\":{},\"normal\":{},\"options\":{},\"colors\":{},\"swatches\":{},\
         \"alpha\":{},\"hscroll\":{},\"vscroll\":{},\"minimize\":{},\"maximize\":{},\"close\":{},\"titles\":{},\"popups\":{}}}",
        p.window.0,
        p.window.1,
        l.scale,
        rect(p.view),
        rect(p.canvas),
        rect(p.area),
        at(l.menu_bar),
        at(l.toolbox),
        at(l.colorbox),
        at(l.status),
        list((0..TOOLS).map(tool)),
        tool(TOOLS),
        tool(NORMAL_SIZE),
        list(options(l, p.chooser).into_iter().map(at)),
        color(l.current_colors()),
        list((0..SWATCHES).map(|i| color(l.swatch(i)))),
        list((0..2).map(|k| color(l.alpha_bar(k)))),
        bar(p.bars[0]),
        bar(p.bars[1]),
        caption(g.minimize),
        caption(g.maximize),
        caption(g.close),
        list(p.titles.iter().map(|&r| at(r))),
        list(p.popups.iter().map(|rows| list(rows.iter().map(row)))),
    )
}

/// One window's controls, and its open drop-down list.
fn panel_fields(form: &Form, open: Option<OpenList>) -> String {
    let controls = list_of_controls(form);
    let open = open.map_or("null".to_string(), |l| {
        let rows = l.rows.iter().map(|(label, r, highlighted)| {
            format!("{{\"label\":{},\"rect\":{},\"highlighted\":{}}}", quoted(label), rect(*r), u8::from(*highlighted))
        });
        format!("{{\"rect\":{},\"rows\":{}}}", rect(l.rect), list(rows))
    });
    format!("\"controls\":{controls},\"list\":{open}")
}

fn list_of_controls(form: &Form) -> String {
    list(form.controls.iter().enumerate().map(|(i, c)| {
        format!(
            "{{\"id\":{},\"rect\":{},\"text\":{},\"checked\":{},\"enabled\":{},\"focus\":{}}}",
            c.id,
            rect(form.rect(i)),
            quoted(&c.shown_text()),
            u8::from(c.is_checked()),
            u8::from(c.enabled),
            u8::from(form.focus == Some(i))
        )
    }))
}

/// `layout` with the open dialogs and tool windows. Call it with the app state
/// free: reading a window draws it again.
pub fn add_panels(mut layout: String) -> String {
    let dialogs = panel::open_panels().into_iter().filter_map(|id| {
        let open = panel::open_list(id);
        let (w, h) = window::size_of(id);
        let fields = panel::with_form(id, |f| panel_fields(f, open))?;
        Some(format!("{{\"size\":[{w},{h}],{fields}}}"))
    });
    let dialogs = list(dialogs);
    let tools = panel::tool_windows().into_iter().filter_map(|key| {
        let (r, open) = (panel::tool_rect(key)?, panel::tool_list(key));
        let fields = panel::with_tool_form(key, |f| panel_fields(f, open))?;
        Some(format!("{{\"key\":{},\"rect\":{},{fields}}}", quoted(key), rect(r)))
    });
    let tools = list(tools);
    if layout.pop() == Some('}') {
        layout.push_str(&format!(",\"dialogs\":{dialogs},\"toolwindows\":{tools}}}"));
    }
    layout
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use paint_core::Mods;

    use super::*;
    use crate::panel::Control;

    #[test]
    fn every_line_is_a_verb_or_says_why_not() {
        assert_eq!(parse(b"layout\n"), Ok(Verb::Layout));
        assert_eq!(parse(b"state\r\n"), Ok(Verb::State));
        assert_eq!(parse(b"command save"), Ok(Verb::Files("command save")));
        assert_eq!(parse(b"nonsense\n"), Ok(Verb::Files("nonsense")));
        assert_eq!(parse(b"file \xff\n"), Err("error not UTF-8"));
    }

    #[test]
    fn the_end_is_told_only_after_a_line() {
        let all = |input: &[u8]| {
            let mut got = Vec::new();
            read(input, |i| got.push(i));
            got
        };
        assert_eq!(all(b""), []);
        assert_eq!(
            all(b"state\nlayout"),
            [Input::Line(b"state\n".to_vec()), Input::Line(b"layout".to_vec()), Input::End]
        );
    }

    #[test]
    fn state_counts_what_was_handled_and_quotes_the_title() {
        let (mods, time) = (Mods::default(), Duration::ZERO);
        count(&Event::Move { x: 3, y: 4, buttons: Default::default(), mods, time });
        count(&Event::Text("a+".to_string()));
        count(&Event::Wake);
        let line = state_line(&State {
            busy: true,
            jobs: 2,
            zoom: 100,
            scroll: (5, 6),
            image: (7, 8),
            tool: 9,
            textbox: false,
            menus: false,
            title: "a \"b\" \\\n é",
            fullscreen: false,
            bitmap: None,
        });
        assert_eq!(
            line,
            "{\"moves\":1,\"buttons\":0,\"wheels\":0,\"keys\":0,\"chars\":2,\"pointer\":[3,4],\"busy\":1,\
             \"jobs\":2,\"zoom\":100,\"scroll\":[5,6],\"image\":[7,8],\"tool\":9,\"textbox\":0,\"menus\":0,\
             \"title\":\"a \\\"b\\\" \\\\\\u000a é\",\"fullscreen\":0,\"bitmap\":null}"
        );
    }

    #[test]
    fn a_window_s_controls_and_list_are_told_as_they_are() {
        let mut off = Control::button(2, "No", (5, 30, 20, 10)).disabled();
        off.no_focus = true;
        let mut form = Form::new(vec![Control::radio(1, "&Yes", (5, 5, 40, 14), 1, true), off], 1);
        form.focus = Some(0);
        let open = OpenList { rect: rc(1, 2, 3, 4), rows: vec![("a".into(), rc(1, 2, 3, 3), true)] };
        let [first, second] = [0, 1].map(|i| rect(form.rect(i)));
        assert_eq!(
            panel_fields(&form, Some(open)),
            format!(
                "\"controls\":[{{\"id\":1,\"rect\":{first},\"text\":\"&Yes\",\"checked\":1,\"enabled\":1,\"focus\":1}},\
                 {{\"id\":2,\"rect\":{second},\"text\":\"No\",\"checked\":0,\"enabled\":0,\"focus\":0}}],\
                 \"list\":{{\"rect\":[1,2,2,2],\"rows\":[{{\"label\":\"a\",\"rect\":[1,2,2,1],\"highlighted\":1}}]}}"
            )
        );
        assert!(panel_fields(&form, None).ends_with("\"list\":null"));
    }
}
