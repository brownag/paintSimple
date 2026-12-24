//! The verbs a test sends on standard input, with `--unattended`, each line
//! answered by one line on standard output: `answer`, `file` and `command`
//! (`files::test_command`), `layout` (where the window's parts are) and
//! `state` (what the program has handled and shows). Without `--unattended`
//! standard input is not read and nothing is printed.
//!
//! `layout` and `state` answer in JSON on one line. Rectangles are
//! `[x,y,width,height]` in window pixels, zero-sized where a part is hidden.
//! `layout` lists the menu bar's titles and, for each open menu, its items
//! (separators left out).
//! The counts in `state` let a test wait until all it sent has been handled:
//! a line is answered only once what came before it has been presented.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::Mutex;

use crate::chrome::{Chooser, Hit, Layout, NORMAL_SIZE, SWATCHES, TOOLS};
use crate::draw::{offset, rc};
use crate::frame::Geometry;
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
         \"jobs\":{},\"zoom\":{},\"scroll\":[{},{}],\"image\":[{},{}],\"tool\":{},\"textbox\":{},\"menus\":{},\"title\":{}}}",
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
        rect(g.minimize),
        rect(g.maximize),
        rect(g.close),
        list(p.titles.iter().map(|&r| at(r))),
        list(p.popups.iter().map(|rows| list(rows.iter().map(row)))),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use paint_core::Mods;

    use super::*;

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
        });
        assert_eq!(
            line,
            "{\"moves\":1,\"buttons\":0,\"wheels\":0,\"keys\":0,\"chars\":2,\"pointer\":[3,4],\"busy\":1,\
             \"jobs\":2,\"zoom\":100,\"scroll\":[5,6],\"image\":[7,8],\"tool\":9,\"textbox\":0,\"menus\":0,\
             \"title\":\"a \\\"b\\\" \\\\\\u000a é\"}"
        );
    }
}
