//! The window: its layout, painting, event loop and input.
//!
//! There is one window and one buffer of its size. Three rectangles of it
//! ([`Rects`]) take the place of the Win32 program's nested windows: the
//! client of the program's own frame (the menu bar and the chrome), the
//! canvas area in it (the scroll bars) and the view in that (the canvas).
//! A change marks a rectangle of the buffer ([`App::damage`]); once the
//! events that were queued are handled, [`flush`] draws what was marked and
//! presents it.
//!
//! The editor (`paint_core::Editor`) holds every tool's behaviour;
//! [`App::apply`] carries out the `Response` each event returns. The
//! modules behind the menus reach the app through the `pub(crate)`
//! functions here.
//!
//! State lives in a thread-local `App`. It is never borrowed across a call
//! that pumps events (a file window, a message box): what runs under such a
//! call borrows it again. The hit test, which SDL calls from inside its own
//! calls, reads only [`HIT`].

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use paint_core::editor::MARK_MARGIN;
use paint_core::render::render_region;
use paint_core::{Editor, Rect, Response, ToolId, View};

use crate::args::Args;
use crate::chrome::{self, Backbuffer, Chooser, Layout, intersects};
use crate::draw::{self, offset, rc};
use crate::frame::{self, Geometry};
use crate::menu::{self, Menus};
use crate::scrollbar::{self, Axis, ScrollBars};
pub(crate) use crate::settings::Parts;
use crate::settings::Settings;
use crate::shared::ThemeId;
use crate::sys::{HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTSYSMENU, RECT};
use crate::uitext::{self, Fonts};
use crate::window::{self, Event, MouseButton};
use crate::{jobs, timing};

/// The smallest the window can be made, in pixels.
const MIN_SIZE: (i32, i32) = (300, 200);

/// The title until there are files.
const UNTITLED: &str = "untitled - paintSimple";

/// The most rectangles kept apart before they become one.
const MAX_DAMAGE: usize = 8;

/// The most uncompressed bytes one history compression job takes, so a
/// job's result comes back while the user is still drawing.
const COMPRESS_JOB_BYTES: usize = 64 << 20;

/// The main screen's height, in pixels at 100% (its pixels over the UI
/// scale), from which View > Color Box in Tool Box starts on when no
/// settings say otherwise.
pub const COLOR_BOX_IN_TOOL_BOX_SCREEN_H: i32 = 850;

/// The three rectangles of the window, in window pixels.
#[derive(Clone, Copy, Debug, Default)]
struct Rects {
    /// The frame's client area: the origin of every [`Layout`] rectangle.
    main: RECT,
    /// The canvas area, with its scroll bars: the origin of [`ScrollBars`].
    area: RECT,
    /// The canvas view: the origin of the editor's view pixels.
    view: RECT,
}

/// When the loop must wake without an event.
#[derive(Clone, Copy, Debug, Default)]
struct Timers {
    /// [`paint_core::Editor::tick`].
    tick: Option<Instant>,
    /// A held scroll-bar arrow or track.
    scroll: Option<Instant>,
    /// The files' second (crash recovery).
    files: Option<Instant>,
}

impl Timers {
    fn earliest(&self) -> Option<Instant> {
        [self.tick, self.scroll, self.files].into_iter().flatten().min()
    }
}

struct App {
    args: Args,
    editor: Editor,
    view: View,
    theme: ThemeId,
    /// Extras > Themes > Blank Image in Theme Color.
    theme_blank: bool,
    /// Extras > Low-Latency Drawing: kept only for the settings file.
    low_latency: bool,
    /// What the View menu shows: the boxes, the status bar, the tool
    /// windows and fullscreen.
    parts: Parts,
    title: String,
    scale: i32,
    fonts: Fonts,
    menus: Menus,
    geometry: Geometry,
    layout: Layout,
    rects: Rects,
    /// The canvas area's scroll bars.
    scroll: ScrollBars,
    /// The window's picture and its size.
    screen: Vec<u32>,
    size: (i32, i32),
    /// The parts of `screen` to draw and present again.
    damage: Vec<RECT>,
    /// What is on the screen is stale, though `screen` may not be.
    exposed: bool,
    chrome_buf: Backbuffer,
    area_buf: Backbuffer,
    frame_buf: draw::Surface,
    /// What the status bar and the boxes show, to repaint them only on
    /// change.
    shown_status: chrome::State,
    /// The image pixel under the pointer, while it is over the image.
    cursor: Option<(i32, i32)>,
    /// The pointer is over the view: the status bar shows the editor's
    /// status text (the tool's description by default); off it, none.
    over_view: bool,
    /// The tool button (`chrome::TOOLS` for Zoom To Window) under the
    /// pointer: the status bar shows what it does.
    hover_button: Option<usize>,
    /// The opacity slider under the pointer or held: the status bar shows
    /// its colour's opacity.
    hover_alpha: Option<usize>,
    /// The window has the focus: its caption is drawn active.
    active: bool,
    /// The caption button held down, and whether the pointer is over it.
    pressed: Option<(frame::Button, bool)>,
    timers: Timers,
    quit: bool,
}

/// What an event at the frame leads to, once the app state is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Not the frame's.
    Pass,
    Taken,
    Minimize,
    Maximize,
    Close,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The frame's geometry for the hit test, apart from [`APP`].
    static HIT: Cell<Option<Geometry>> = const { Cell::new(None) };
    /// A history compression job is on a worker (`compress_history`).
    static COMPRESSING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` on the app state; `None` before the state exists, and when a
/// handler re-entered while another holds it (a bug, caught in debug).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut app) => app.as_mut().map(f),
        Err(_) => {
            debug_assert!(false, "app state borrowed re-entrantly");
            None
        }
    })
}

fn scale_for(dpi: u32) -> i32 {
    // round(dpi / 96), halves up, at least 1.
    (((dpi + 48) / 96) as i32).max(1)
}

/// The dots per inch of the system's scale: 1.0 is 96.
fn dpi_for(scale: f32) -> u32 {
    (96.0 * scale).round() as u32
}

/// Whether View > Color Box in Tool Box starts on, at a first start:
/// whether the main screen is at least [`COLOR_BOX_IN_TOOL_BOX_SCREEN_H`]
/// tall at its UI scale.
fn color_box_in_tool_box_default(scale: f32) -> bool {
    window::screen_height() / scale_for(dpi_for(scale)) >= COLOR_BOX_IN_TOOL_BOX_SCREEN_H
}

fn overlap(a: RECT, b: RECT) -> RECT {
    rc(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

fn is_empty(r: RECT) -> bool {
    r.left >= r.right || r.top >= r.bottom
}

/// Whether all of `inner` is in `outer`.
fn covers(outer: RECT, inner: RECT) -> bool {
    overlap(outer, inner) == inner
}

/// Adds the part of `r` inside `bounds` to the changed rectangles, joined
/// with those it overlaps.
fn add_damage(list: &mut Vec<RECT>, r: RECT, bounds: RECT) {
    let mut r = overlap(r, bounds);
    if is_empty(r) {
        return;
    }
    let union =
        |a: RECT, b: RECT| rc(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom));
    while let Some(i) = list.iter().position(|o| intersects(o, &r)) {
        r = union(r, list.swap_remove(i));
    }
    if list.len() >= MAX_DAMAGE {
        r = list.drain(..).fold(r, union);
    }
    list.push(r);
}

/// Copies the part `r` of the window from `src`, whose rows are `stride`
/// pixels and whose first pixel is at `origin` in the window.
fn blit(dst: &mut [u32], size: (i32, i32), r: RECT, src: &[u32], stride: i32, origin: (i32, i32)) {
    let have = rc(origin.0, origin.1, origin.0 + stride, origin.1 + src.len() as i32 / stride.max(1));
    let r = overlap(overlap(r, rc(0, 0, size.0, size.1)), have);
    if is_empty(r) {
        return;
    }
    let n = (r.right - r.left) as usize;
    for y in r.top..r.bottom {
        let to = (y * size.0 + r.left) as usize;
        let from = ((y - origin.1) * stride + r.left - origin.0) as usize;
        dst[to..to + n].copy_from_slice(&src[from..from + n]);
    }
}

/// View > Zoom > Zoom To Window: the zoom that fits the picture in the
/// whole canvas area, which then needs no scroll bars; the caller fits
/// the bars and the viewport again.
fn fit(v: &mut View, area: &ScrollBars) {
    v.set_viewport(area.area_w, area.area_h);
    v.zoom_pct = v.fit_zoom();
    v.scroll_x = 0;
    v.scroll_y = 0;
    v.clamp_scroll();
}

impl App {
    /// The app before its window has a size: [`resize`](Self::resize) lays
    /// it out.
    fn new(args: Args, settings: &Settings, editor: Editor) -> Self {
        let mut view = View::new(editor.doc().width() as i32, editor.doc().height() as i32, 4);
        view.zoom_pct = View::legal_zoom(args.zoom_pct);
        Self {
            args,
            editor,
            view,
            theme: settings.theme,
            theme_blank: settings.theme_blank,
            low_latency: settings.low_latency,
            parts: settings.parts,
            title: UNTITLED.to_string(),
            scale: 1,
            fonts: uitext::fonts(96),
            menus: Menus::default(),
            geometry: Geometry::new(RECT::default(), 1, false, RECT::default(), false),
            layout: Layout::default(),
            rects: Rects::default(),
            scroll: ScrollBars::default(),
            screen: Vec::new(),
            size: (0, 0),
            damage: Vec::new(),
            exposed: false,
            chrome_buf: Backbuffer::new(),
            area_buf: Backbuffer::new(),
            frame_buf: draw::Surface::new(),
            shown_status: chrome::State::default(),
            cursor: None,
            over_view: false,
            hover_button: None,
            hover_alpha: None,
            active: true,
            pressed: None,
            timers: Timers::default(),
            quit: false,
        }
    }

    /// The window is `w` x `h` pixels at the system's `scale`: sets the UI
    /// scale and fonts, and lays everything out.
    fn resize(&mut self, w: i32, h: i32, scale: f32, maximized: bool) {
        let (w, h) = (w.max(0), h.max(0));
        let dpi = dpi_for(scale);
        self.scale = scale_for(dpi);
        self.fonts = uitext::fonts(dpi);
        let font = self.fonts.normal;
        self.menus.set_metrics(self.scale, self.fonts.line, &|t| uitext::measure(font, t, true).0);
        self.view.set_pad(4 * self.scale);
        self.view.ui_scale = self.scale;
        self.size = (w, h);
        self.screen.resize(w as usize * h as usize, 0);
        let all = rc(0, 0, w, h);
        self.geometry = Geometry::new(all, self.scale, maximized, all, false);
        self.frame_buf.reserve(w, h);
        self.layout_parts();
    }

    /// Lays out the chrome in the frame's client area.
    fn layout_parts(&mut self) {
        let main = self.geometry.client;
        let (w, h) = (main.right - main.left, main.bottom - main.top);
        self.rects.main = main;
        self.layout = Layout::new(w, h, self.scale, self.menus.bar_h(), &self.parts);
        self.chrome_buf.reserve(w, h);
        self.sync_scrollbars();
        self.damage_all();
    }

    /// Shows the scroll bars the content needs and sizes the view to the
    /// room between them. The content's size does not depend on the
    /// viewport, so one pass settles both bars.
    fn sync_scrollbars(&mut self) {
        let main = self.rects.main;
        let area = offset(self.layout.area, main.left, main.top);
        (self.scroll.area_w, self.scroll.area_h) = (area.right - area.left, area.bottom - area.top);
        let (w, h) = self.scroll.fit(self.view.content_w(), self.view.content_h(), self.scale);
        self.view.set_viewport(w, h);
        self.rects.area = area;
        self.rects.view =
            overlap(rc(area.left, area.top, area.left + w, area.top + h), rc(0, 0, self.size.0, self.size.1));
        self.area_buf.reserve(self.scroll.area_w, self.scroll.area_h);
        self.damage(area);
    }

    /// Marks the part `r` of the window, in window pixels, to be drawn and
    /// presented again.
    fn damage(&mut self, r: RECT) {
        add_damage(&mut self.damage, r, rc(0, 0, self.size.0, self.size.1));
    }

    fn damage_all(&mut self) {
        self.damage(rc(0, 0, self.size.0, self.size.1));
    }

    /// Marks a rectangle of the [`Layout`].
    fn damage_chrome(&mut self, r: RECT) {
        let main = self.rects.main;
        self.damage(offset(r, main.left, main.top));
    }

    fn damage_caption(&mut self) {
        self.damage(self.geometry.caption);
    }

    /// Draws the changed rectangles into `screen` and returns them.
    fn paint(&mut self) -> Vec<RECT> {
        self.refresh_status();
        let dirty = std::mem::take(&mut self.damage);
        let Rects { main, area, view } = self.rects;
        let theme = self.theme.theme();
        let (size, s) = (self.size, self.scale);
        let mut framed = false;
        for &d in &dirty {
            if !covers(main, d) {
                if !std::mem::replace(&mut framed, true) {
                    let pressed = self.pressed;
                    frame::draw_frame(
                        &mut self.frame_buf.painter(s, theme),
                        &self.geometry,
                        theme,
                        |r| r,
                        &self.title,
                        self.fonts.bold,
                        self.active,
                        |b| pressed == Some((b, true)),
                    );
                }
                let (px, stride) = self.frame_buf.pixels();
                blit(&mut self.screen, size, d, px, stride, (0, 0));
            }
            let chrome = overlap(d, main);
            if !is_empty(chrome) && !covers(area, chrome) {
                let local = offset(chrome, -main.left, -main.top);
                let font = self.fonts.normal;
                chrome::paint(
                    &mut self.chrome_buf,
                    &self.layout,
                    theme,
                    font,
                    self.fonts.line,
                    &self.shown_status,
                    local,
                );
                menu::paint_bar(&mut self.chrome_buf, &self.menus, font, self.layout.menu_bar, theme, local);
                let (px, stride) = self.chrome_buf.pixels();
                blit(&mut self.screen, size, chrome, px, stride, (main.left, main.top));
            }
            let bars = overlap(d, area);
            if !is_empty(bars) && !covers(view, bars) {
                if let Some(mut canvas) = self.area_buf.canvas() {
                    self.scroll.paint(&mut chrome::Painter::new(&mut canvas, s, theme), &self.view, s);
                }
                let (px, stride) = self.area_buf.pixels();
                blit(&mut self.screen, size, bars, px, stride, (area.left, area.top));
            }
            let canvas = overlap(d, view);
            if !is_empty(canvas) {
                let r = Rect::new(
                    canvas.left - view.left,
                    canvas.top - view.top,
                    canvas.right - canvas.left,
                    canvas.bottom - canvas.top,
                );
                // The view lies in the window, so its first pixel does too,
                // and its rows are the window's.
                let first = (view.top * size.0 + view.left) as usize;
                let colors = theme.view_colors();
                render_region(&self.editor, &self.view, r, colors, &mut self.screen[first..], size.0 as usize);
            }
        }
        dirty
    }

    /// Carries out what an editor event asked for.
    fn apply(&mut self, r: &Response) {
        if r.view_changed {
            // Undo, a crop or a canvas resize may have changed the image's
            // size.
            let (w, h) = (self.editor.doc().width() as i32, self.editor.doc().height() as i32);
            if (self.view.image_w, self.view.image_h) != (w, h) {
                self.view.image_w = w;
                self.view.image_h = h;
                self.view.clamp_scroll();
            }
        }
        self.show(r);
        if r.view_changed {
            self.sync_scrollbars();
            self.view_changed();
        }
    }

    /// Marks the repaints, timer and status a response asks for.
    fn show(&mut self, r: &Response) {
        if let Some(t) = r.tick {
            self.timers.tick = Some(Instant::now() + t.max(Duration::from_millis(1)));
        }
        if r.capture == Some(false) {
            self.timers.tick = None;
        }
        if r.chrome {
            self.damage_chrome(self.layout.toolbox);
            self.damage_chrome(self.layout.colorbox);
        }
        self.refresh_status();
        let view = self.rects.view;
        if r.redraw_all || r.view_changed {
            self.damage(view);
        } else if let Some(d) = r.dirty {
            // Marks reach past the image rectangle they belong to.
            let m = MARK_MARGIN * self.scale;
            let s = self.view.image_rect_on_screen(d);
            let grown = rc(s.x - m, s.y - m, s.right() + m, s.bottom() + m);
            self.damage(overlap(offset(grown, view.left, view.top), view));
        }
    }

    /// Repaints whatever shows the view, the scroll bars included.
    fn view_changed(&mut self) {
        self.damage(self.rects.area);
        self.refresh_status();
    }

    /// Repaints the status bar if what it shows changed.
    fn refresh_status(&mut self) {
        let st = self.chrome_state();
        if st != self.shown_status {
            self.shown_status = st;
            self.damage_chrome(self.layout.status);
        }
    }

    fn chrome_state(&self) -> chrome::State {
        let ed = &self.editor;
        let message = if let Some(i) = self.hover_button {
            match i {
                chrome::TOOLS => chrome::FIT_DESCRIPTION,
                chrome::NORMAL_SIZE => chrome::NORMAL_SIZE_DESCRIPTION,
                _ => ToolId::ALL[i].description(),
            }
            .to_string()
        } else if let Some(k) = self.hover_alpha {
            let c = ed.colors();
            let (button, sw) = if k == 0 { ("left", c.primary) } else { ("right", c.secondary) };
            format!("Opacity of {button} mouse button's color: {}%", (u32::from(sw.alpha()) * 100 + 127) / 255)
        } else if self.over_view {
            ed.status().to_string()
        } else {
            // Paint 98's idle text sends the reader to the Help menu,
            // which this program does not have.
            String::new()
        };
        let under = self.cursor.filter(|_| !ed.resizing_canvas());
        let position = under.map_or(String::new(), |(x, y)| format!("{x},{y}"));
        let color = under.and_then(|(x, y)| ed.doc().get(x, y)).map_or(String::new(), chrome::hex);
        let size = {
            let (w, h) = ed.shown_size();
            format!("{w}x{h}")
        };
        let zoom = format!("{}%", self.view.zoom_pct);
        let tool = ToolId::ALL.iter().position(|&t| t == ed.tool()).unwrap_or(0);
        let chooser = Chooser::for_tool(ed.tool(), ed.picked_color());
        let chosen = chooser.chosen(&ed.options(), self.view.zoom_pct);
        let c = ed.colors();
        chrome::State {
            tool,
            chooser,
            chosen,
            message,
            position,
            color,
            size,
            zoom,
            primary: c.primary,
            secondary: c.secondary,
            palette: ed.palette().to_vec(),
        }
    }

    /// The app changed the zoom: scroll bars, repaint, and the editor's
    /// magnifier and previews.
    fn zoomed(&mut self) {
        self.sync_scrollbars();
        self.view_changed();
        let r = self.editor.view_zoomed(&self.view);
        self.apply(&r);
    }

    fn scroll_by(&mut self, dx: i32, dy: i32) {
        self.view.scroll_by(dx, dy);
        self.view_changed();
    }

    /// Scrolls one axis to `pos`, as a scroll bar asks.
    fn scroll_to(&mut self, axis: Axis, pos: i32) {
        match axis {
            Axis::Horizontal => self.view.scroll_x = pos,
            Axis::Vertical => self.view.scroll_y = pos,
        }
        self.view.clamp_scroll();
        self.view_changed();
    }

    /// The frame's part of an event: its caption buttons and its icon.
    fn frame_event(&mut self, e: &Event) -> Action {
        let button_of = |ht| match ht {
            HTMINBUTTON => Some(frame::Button::Minimize),
            HTMAXBUTTON => Some(frame::Button::Maximize),
            HTCLOSE => Some(frame::Button::Close),
            _ => None,
        };
        let g = self.geometry;
        match *e {
            Event::Button { button, down: true, clicks, x, y, .. } => {
                let ht = g.hit(x, y, false);
                if self.pressed.is_some() {
                    return Action::Taken;
                }
                if ht == HTCLIENT {
                    return Action::Pass;
                }
                if button == MouseButton::Left {
                    // A double click on the icon closes, as Windows does;
                    // its menu is not there yet.
                    if ht == HTSYSMENU && clicks == 2 {
                        return Action::Close;
                    }
                    if let Some(b) = button_of(ht) {
                        self.pressed = Some((b, true));
                        self.damage_caption();
                    }
                }
                Action::Taken
            }
            Event::Button { button: MouseButton::Left, down: false, x, y, .. } => {
                let Some((b, _)) = self.pressed.take() else { return Action::Pass };
                self.damage_caption();
                match button_of(g.hit(x, y, false)) {
                    Some(over) if over == b => match b {
                        frame::Button::Minimize => Action::Minimize,
                        frame::Button::Maximize => Action::Maximize,
                        frame::Button::Close => Action::Close,
                    },
                    _ => Action::Taken,
                }
            }
            Event::Move { buttons, x, y, .. } => {
                let Some((b, over)) = self.pressed else { return Action::Pass };
                // Without the button the release went elsewhere.
                let now = button_of(g.hit(x, y, false)) == Some(b);
                self.pressed = buttons.left.then_some((b, now));
                if over != now || !buttons.left {
                    self.damage_caption();
                }
                Action::Taken
            }
            _ => Action::Pass,
        }
    }

    fn focus(&mut self, active: bool) {
        self.active = active;
        if !active {
            self.pressed = None;
        }
        // The caption and the border change colour.
        self.damage_all();
    }
}

// ---- The loop.

/// What is at window pixel `(x, y)`, for the system to move and resize by.
fn hit(x: i32, y: i32) -> u32 {
    HIT.get().map_or(HTCLIENT, |g| g.hit(x, y, false))
}

/// Lays out for the window's size, scale and state as they are now.
fn relayout() {
    let (w, h) = window::size();
    let (scale, maximized) = (window::scale(), window::is_maximized());
    with_app(|a| {
        a.resize(w, h, scale, maximized);
        HIT.set(Some(a.geometry));
    });
}

/// Draws what changed and presents it.
fn flush() {
    // Maximising need not change the size, but changes the frame.
    let maximized = window::is_maximized();
    if with_app(|a| a.geometry.maximized != maximized) == Some(true) {
        relayout();
    }
    with_app(|a| {
        if a.damage.is_empty() && !std::mem::take(&mut a.exposed) {
            return;
        }
        let dirty = a.paint();
        window::present(&a.screen, a.size.0, a.size.1, &dirty);
    });
}

fn event(e: Event) {
    match e {
        Event::Resized | Event::ScaleChanged => relayout(),
        Event::Exposed => {
            with_app(|a| a.exposed = true);
        }
        Event::Wake => jobs::run_finished(),
        Event::Close => quit(),
        Event::Focus(active) => {
            with_app(|a| a.focus(active));
            input(&e);
        }
        _ => match with_app(|a| a.frame_event(&e)).unwrap_or(Action::Pass) {
            Action::Pass => input(&e),
            Action::Taken => {}
            Action::Minimize => window::minimize(),
            Action::Maximize => window::toggle_maximize(),
            Action::Close => quit(),
        },
    }
}

/// The mouse and the keyboard, past the frame.
fn input(_e: &Event) {}

/// What a file window's own loop does with what happens: all but the
/// timers. A request to close is only remembered, for [`run`]'s loop.
fn idle(e: Event) {
    event(e);
    flush();
}

fn run_timers(now: Instant) {
    let response = with_app(|a| {
        let due = |t: &mut Option<Instant>| t.take_if(|t| *t <= now).is_some();
        if due(&mut a.timers.scroll)
            && let Some(step) = a.scroll.repeat(&a.view, a.scale)
        {
            a.scroll_to(step.0, step.1);
        }
        if a.scroll.pressing() && a.timers.scroll.is_none() {
            a.timers.scroll = Some(now + Duration::from_millis(scrollbar::REPEAT_MS.into()));
        }
        // Crash recovery's second comes with the files.
        due(&mut a.timers.files);
        due(&mut a.timers.tick).then(|| a.editor.tick(window::now()))
    })
    .flatten();
    if let Some(r) = response {
        apply(r);
    }
}

/// Closes the window however [`run`] is left, after writing the timing log.
struct Closer(Option<std::path::PathBuf>);

impl Drop for Closer {
    fn drop(&mut self) {
        if let Some(log) = &self.0 {
            timing::write_log(log, "sdl");
        }
        window::close();
    }
}

/// Opens the window and runs the program until it is closed.
pub(crate) fn run(args: Args, settings: Settings, editor: Editor) -> Result<(), String> {
    let _closer = Closer(args.timing_log.clone());
    // `--pos`, else where the window was when the program last closed.
    let saved = if args.pos.is_none() { settings.window } else { None };
    window::open(&window::Options {
        title: UNTITLED.to_string(),
        size: args.pos.map(|p| (p.2, p.3)).or(saved.map(|p| (p.w, p.h))),
        position: args.pos.map(|p| (p.0, p.1)).or(saved.map(|p| (p.x, p.y))),
        min_size: MIN_SIZE,
        maximized: saved.is_some_and(|p| p.maximized),
        topmost: args.topmost,
        activate: !args.noactivate,
    })?;
    timing::mark("window");
    jobs::set_waker(window::wake);
    window::set_hit_test(hit);
    window::set_idle(idle);
    let exit_after_first_frame = args.exit_after_first_frame;
    let mut app = App::new(args, &settings, editor);
    if !settings.color_box_placed {
        app.parts.color_box_in_tool_box = color_box_in_tool_box_default(window::scale());
    }
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    window::show();
    timing::mark("shown");
    relayout();
    let mut first = true;
    loop {
        flush();
        if std::mem::take(&mut first) {
            timing::mark("frame");
            if exit_after_first_frame {
                quit();
            }
        }
        let Some((false, until)) = with_app(|a| (a.quit, a.timers.earliest())) else { break };
        for e in window::wait(until) {
            event(e);
        }
        run_timers(Instant::now());
    }
    APP.with(|cell| cell.borrow_mut().take());
    Ok(())
}

// ---- The app's internal API, for the modules behind the menus.

/// Ends the program.
pub(crate) fn quit() {
    with_app(|a| a.quit = true);
}

/// The UI scale of the window.
pub(crate) fn scale() -> i32 {
    with_app(|a| a.scale).unwrap_or(1)
}

/// Runs `f` on the editor and the view.
pub(crate) fn with_editor<R>(f: impl FnOnce(&mut Editor, &mut View) -> R) -> Option<R> {
    with_app(|a| f(&mut a.editor, &mut a.view))
}

/// Runs an editor call and carries out its response.
pub(crate) fn editor_do(f: impl FnOnce(&mut Editor, &mut View) -> Response) {
    if let Some(r) = with_editor(f) {
        apply(r);
    }
}

/// Carries out what an editor event asked for.
fn apply(r: Response) {
    with_app(|a| a.apply(&r));
    compress_history();
}

/// Hands the history's uncompressed deltas to a worker, one job at a
/// time, so past steps are held as LZ4 blocks rather than raw pixels
/// (`History::take_compress_job`). Each finished job starts the next.
fn compress_history() {
    if COMPRESSING.get() {
        return;
    }
    let Some(job) = with_app(|a| a.editor.history_mut().take_compress_job(COMPRESS_JOB_BYTES)).flatten() else {
        return;
    };
    COMPRESSING.set(true);
    jobs::spawn(
        move || job.run(),
        |done| {
            COMPRESSING.set(false);
            with_app(|a| a.editor.history_mut().finish_compress_job(done));
            compress_history();
        },
    );
}

/// Zooms to `pct` about the view's top-left corner, as jspaint's
/// `set_magnification` does.
pub(crate) fn set_zoom(pct: u32) {
    with_app(|a| {
        a.view.zoom_at(pct, 0, 0);
        a.zoomed();
    });
    compress_history();
}

/// Ctrl+= and Ctrl+-: `steps` along Ctrl+wheel's ladder about the
/// middle of the view, where no pointer says where to zoom.
fn zoom_step(steps: i32) {
    with_app(|a| {
        let (cx, cy) = (a.view.viewport_w / 2, a.view.viewport_h / 2);
        a.view.zoom_at(View::ladder_step(a.view.zoom_pct, steps), cx, cy);
        a.zoomed();
    });
    compress_history();
}

/// The document was replaced (File > New, Open): 100%, unscrolled, and
/// the title names it.
pub(crate) fn document_replaced() {
    with_app(|a| {
        a.view.image_w = a.editor.doc().width() as i32;
        a.view.image_h = a.editor.doc().height() as i32;
        a.view.zoom_pct = 100;
        a.view.scroll_x = 0;
        a.view.scroll_y = 0;
        a.view.clamp_scroll();
        a.zoomed();
    });
    apply(Response { redraw_all: true, chrome: true, ..Default::default() });
    update_title();
}

/// Shows the title in the caption and gives it to the system.
pub(crate) fn update_title() {
    with_app(|a| {
        window::set_title(&a.title);
        a.damage_caption();
    });
}

/// Repaints the status bar if what it shows changed, as when a file
/// operation starts or ends.
pub(crate) fn refresh_status() {
    with_app(App::refresh_status);
}

/// Extras > Themes' choice.
pub(crate) fn theme() -> ThemeId {
    with_app(|a| a.theme).unwrap_or(ThemeId::ClassicLight)
}

/// What View shows.
pub(crate) fn parts() -> Parts {
    with_app(|a| a.parts).unwrap_or_default()
}

/// Extras > Low-Latency Drawing.
pub(crate) fn low_latency() -> bool {
    with_app(|a| a.low_latency).unwrap_or(true)
}

/// Shows or hides parts of the window and lays it out again.
pub(crate) fn set_parts(p: Parts) {
    with_app(|a| {
        a.parts = p;
        a.layout_parts();
    });
}

/// The colour of a blank picture: the theme's (white, black, pure red)
/// with Extras > Themes > Blank Image in Theme Color on, else white.
pub(crate) fn blank_color(theme: ThemeId, on: bool) -> u32 {
    match (on, theme) {
        (true, ThemeId::ClassicDark) => 0xFF00_0000,
        (true, ThemeId::Occult) => 0xFFFF_0000,
        _ => 0xFFFF_FFFF,
    }
}

pub(crate) fn theme_blank() -> bool {
    with_app(|a| a.theme_blank).unwrap_or(true)
}

/// After the theme or the option changed from a blank colour of `old`:
/// Clear Image takes the new one, and a picture from no file that is
/// still its untouched blank turns that colour.
fn blank_changed(old: u32) {
    let on = theme_blank();
    let new = blank_color(theme(), on);
    editor_do(|ed, _| ed.set_blank(on.then_some(new)));
    // Every picture is from no file until there are files.
    editor_do(|ed, _| ed.recolor_blank(old, new).1);
}

/// Extras > Themes: repaints the chrome and the canvas in the new theme.
pub(crate) fn set_theme(id: ThemeId) {
    let old = blank_color(theme(), theme_blank());
    with_app(|a| {
        a.theme = id;
        a.damage_all();
    });
    blank_changed(old);
}

#[cfg(test)]
mod tests {
    use paint_core::{Button, Document, Mods, Pointer};

    use super::*;

    /// Magenta with no alpha, which nothing draws: opaque magenta is in the
    /// palette.
    const UNPAINTED: u32 = 0x00FF_00FF;

    fn app() -> App {
        let editor = Editor::new(Document::new(100, 80, 0xFFFF_FFFF), Box::new(crate::text::FontText::new()));
        let args = Args {
            pos: None,
            noactivate: false,
            topmost: false,
            zoom_pct: 100,
            size: (100, 80),
            exit_after_first_frame: false,
            timing_log: None,
            file: None,
            data_dir: None,
            unattended: false,
        };
        App::new(args, &Settings::default(), editor)
    }

    /// Fills every buffer with a colour nothing draws, so a pixel no layer
    /// draws shows.
    fn soil(a: &mut App) {
        a.screen.fill(UNPAINTED);
        let all = rc(0, 0, i32::MAX, i32::MAX);
        a.frame_buf.painter(1, a.theme.theme()).fill(all, UNPAINTED);
        for buf in [&mut a.chrome_buf, &mut a.area_buf] {
            if let Some(mut c) = buf.canvas() {
                chrome::Painter::new(&mut c, 1, a.theme.theme()).fill(all, UNPAINTED);
            }
        }
    }

    fn size_of_rect(r: RECT) -> i64 {
        i64::from((r.right - r.left).max(0)) * i64::from((r.bottom - r.top).max(0))
    }

    #[test]
    fn the_rectangles_tile_the_window() {
        let shown = Parts::default();
        let in_column = Parts { color_box_in_tool_box: true, ..shown };
        let none = Parts { tool_box: false, color_box: false, status_bar: false, ..shown };
        for scale in [1.0, 1.8, 2.0] {
            for maximized in [false, true] {
                for parts in [shown, in_column, none] {
                    for (w, h) in [(1600, 1400), (640, 480), (300, 200), (30, 20), (1, 1), (0, 0)] {
                        let case = format!("{w}x{h} at {scale}, maximized {maximized}, {parts:?}");
                        let mut a = app();
                        a.parts = parts;
                        a.resize(w, h, scale, maximized);
                        soil(&mut a);
                        a.paint();
                        let left = a.screen.iter().filter(|&&p| p == UNPAINTED).count();
                        assert_eq!(left, 0, "pixels never painted: {case}");

                        let Rects { main, area, view } = a.rects;
                        if w < 640 {
                            continue;
                        }
                        let g = a.geometry;
                        assert_eq!(g.border == 0, maximized, "{case}");
                        assert_eq!(main, rc(g.border, g.caption.bottom, w - g.border, h - g.border), "{case}");
                        let l = a.layout;
                        let tiles = [l.menu_bar, l.toolbox, l.frame, l.colorbox, l.status]
                            .map(|r| offset(r, main.left, main.top));
                        for (i, &t) in tiles.iter().enumerate() {
                            assert!(covers(main, t) || size_of_rect(t) == 0, "{i}: {case}");
                            for &u in &tiles[i + 1..] {
                                assert_eq!(size_of_rect(overlap(t, u)), 0, "{i}: {case}");
                            }
                        }
                        assert_eq!(tiles.iter().map(|&t| size_of_rect(t)).sum::<i64>(), size_of_rect(main), "{case}");
                        assert!(covers(main, area) && covers(area, view) && !is_empty(view), "{case}");
                        assert_eq!((view.left, view.top), (area.left, area.top), "{case}");
                        assert_eq!(view.right - view.left, a.view.viewport_w, "{case}");
                        assert_eq!(view.bottom - view.top, a.view.viewport_h, "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn changed_rectangles_merge_and_clip() {
        let bounds = rc(0, 0, 100, 100);
        let mut list = Vec::new();
        add_damage(&mut list, rc(-5, 90, 10, 120), bounds);
        add_damage(&mut list, rc(200, 0, 300, 10), bounds);
        add_damage(&mut list, rc(50, 50, 50, 60), bounds);
        assert_eq!(list, [rc(0, 90, 10, 100)]);
        add_damage(&mut list, rc(20, 0, 30, 10), bounds);
        assert_eq!(list.len(), 2, "apart, they stay apart");
        // One rectangle that reaches both takes both in.
        add_damage(&mut list, rc(5, 5, 25, 95), bounds);
        assert_eq!(list, [rc(0, 0, 30, 100)]);
        for i in 0..MAX_DAMAGE as i32 {
            add_damage(&mut list, rc(40 + 4 * i, 0, 41 + 4 * i, 1), bounds);
        }
        assert_eq!(list.len(), 1, "past the limit they become one");
        assert_eq!(list[0], rc(0, 0, 41 + 4 * (MAX_DAMAGE as i32 - 1), 100));
    }

    #[test]
    fn the_wait_is_the_earliest_timer() {
        let now = Instant::now();
        let at = |ms| Some(now + Duration::from_millis(ms));
        assert_eq!(Timers::default().earliest(), None);
        assert_eq!(Timers { tick: at(30), scroll: at(10), files: at(20) }.earliest(), at(10));
        assert_eq!(Timers { files: at(1000), ..Timers::default() }.earliest(), at(1000));
        assert_eq!(Timers { tick: at(5), files: at(20), scroll: None }.earliest(), at(5));
    }

    #[test]
    fn a_stroke_marks_and_paints_its_pixels() {
        let mut a = app();
        a.resize(640, 480, 1.0, false);
        a.paint();
        let view = a.rects.view;
        let spot = a.view.image_rect_on_screen(Rect::new(10, 20, 1, 1));
        let (x, y) = (spot.x + view.left, spot.y + view.top);
        let pixel = |a: &App| a.screen[(y * a.size.0 + x) as usize];
        assert_eq!(pixel(&a), 0xFFFF_FFFF);

        let p = Pointer::at(&a.view, spot.x, spot.y, Mods::default(), Duration::ZERO);
        let r = a.editor.pointer_down(&mut a.view, p, Button::Left);
        a.apply(&r);
        assert!(a.damage.iter().any(|&d| covers(d, rc(x, y, x + 1, y + 1))), "{:?}", a.damage);
        assert!(a.damage.iter().all(|&d| covers(view, d) || covers(a.geometry.client, d)), "{:?}", a.damage);
        a.paint();
        assert_eq!(pixel(&a), 0xFF00_0000);
    }

    #[test]
    fn a_caption_button_acts_on_release_over_it() {
        let mut a = app();
        a.resize(640, 480, 1.0, false);
        let mid = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let button = |(x, y): (i32, i32), down, clicks| Event::Button {
            button: MouseButton::Left,
            down,
            clicks,
            x,
            y,
            mods: Mods::default(),
            time: Duration::ZERO,
        };
        let moved = |(x, y): (i32, i32)| Event::Move {
            x,
            y,
            buttons: window::Held { left: true, ..Default::default() },
            mods: Mods::default(),
            time: Duration::ZERO,
        };
        let (close, away) = (mid(a.geometry.close), mid(a.rects.view));
        assert_eq!(a.frame_event(&button(close, true, 1)), Action::Taken);
        assert_eq!(a.frame_event(&moved(away)), Action::Taken);
        assert_eq!(a.pressed, Some((frame::Button::Close, false)));
        assert_eq!(a.frame_event(&button(away, false, 1)), Action::Taken);
        assert_eq!(a.frame_event(&button(close, true, 1)), Action::Taken);
        assert_eq!(a.frame_event(&button(close, false, 1)), Action::Close);
        // Losing the focus gives the press up.
        assert_eq!(a.frame_event(&button(close, true, 1)), Action::Taken);
        a.focus(false);
        assert_eq!(a.frame_event(&button(close, false, 1)), Action::Pass);
        assert_eq!(a.frame_event(&button(mid(a.geometry.icon), true, 1)), Action::Taken);
        assert_eq!(a.frame_event(&button(mid(a.geometry.icon), true, 2)), Action::Close);
        assert_eq!(a.frame_event(&button(away, true, 1)), Action::Pass);
    }
}
