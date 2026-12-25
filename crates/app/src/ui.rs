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
//! The pointer goes by rectangle: the view to the editor or a pan, the rest
//! of the canvas area to the scroll bars, the rest of the client area to the
//! chrome. A press holds what took it ([`Hold`]) until its button is
//! released, wherever the pointer goes, as the Win32 program's capture did.
//! The handlers on `App` only record what the system should show (the
//! pointer's shape, text input); [`sync`] hands it over, so that tests need
//! no window.
//!
//! State lives in a thread-local `App`. It is never borrowed across a call
//! that pumps events (a file window, a message box): what runs under such a
//! call borrows it again. The hit test, which SDL calls from inside its own
//! calls, reads only [`HIT`].

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use paint_core::editor::{ColorSlot, Colors, Cursor, FlipRotate, Key, MARK_MARGIN, Options};
use paint_core::render::render_region;
use paint_core::view::GRID_MIN_ZOOM;
use paint_core::{Button, Editor, Mods, Pointer, Rect, Response, ToolId, Turn, View};

use crate::args::Args;
use crate::chrome::{self, Backbuffer, Chooser, Hit, Layout, contains, intersects};
use crate::commands::{self, Command, KeyMods};
use crate::cursor;
use crate::draw::{self, offset, rc};
use crate::frame::{self, Geometry};
use crate::menu::{self, Menus};
use crate::scrollbar::{self, Axis, ScrollBars};
pub(crate) use crate::settings::Parts;
use crate::settings::Settings;
use crate::shared::ThemeId;
use crate::sys::{
    HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTSYSMENU, RECT, VIRTUAL_KEY, VK_ADD, VK_BACK, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F4, VK_F10, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_OEM_MINUS, VK_OEM_PLUS, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_SUBTRACT, VK_UP,
};
use crate::uitext::{self, Fonts};
use crate::window::{self, Event, Held, MouseButton, SystemPointer};
use crate::{dialogs, files, jobs, panel, screen, testing, timing, toolwin};

/// The smallest the window can be made, in pixels.
const MIN_SIZE: (i32, i32) = (300, 200);

/// The most rectangles kept apart before they become one.
const MAX_DAMAGE: usize = 8;

/// The most uncompressed bytes one history compression job takes, so a
/// job's result comes back while the user is still drawing.
const COMPRESS_JOB_BYTES: usize = 64 << 20;

/// The main screen's height, in pixels at 100% (its pixels over the UI
/// scale), from which View > Color Box in Tool Box starts on when no
/// settings say otherwise.
pub const COLOR_BOX_IN_TOOL_BOX_SCREEN_H: i32 = 850;

/// The pixels one wheel notch scrolls at UI scale 1: Windows' default of
/// three lines of 32. SDL tells no setting of the system's.
pub(crate) const WHEEL_NOTCH: i32 = 3 * 32;

/// How long the pointer rests before a submenu opens or closes: Windows'
/// default menu show delay.
const SUBMENU_DELAY: Duration = Duration::from_millis(400);

/// What holds the pointer from a press to its release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    /// The editor's press: a stroke, a selection, a handle.
    Canvas(MouseButton),
    /// A pan, with the pointer's last position.
    Pan(MouseButton, (i32, i32)),
    /// A scroll bar's arrow, track or thumb.
    Scroll,
    /// Opacity slider `.1`.
    Alpha(MouseButton, usize),
    /// Any other press on the chrome; `.1`: it began on an item of the
    /// options box, and chooses what it glides over.
    Chrome(MouseButton, bool),
}

impl Hold {
    /// The button whose release ends it.
    fn button(self) -> MouseButton {
        match self {
            Hold::Canvas(b) | Hold::Pan(b, _) | Hold::Alpha(b, _) | Hold::Chrome(b, _) => b,
            Hold::Scroll => MouseButton::Left,
        }
    }
}

/// The pointer's shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Tool(Cursor),
    /// Panning, or Space held ready to pan.
    Pan,
    /// A file is being read or written.
    Busy,
}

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
    /// The submenu delay.
    menu: Option<Instant>,
    /// The files' second (crash recovery).
    files: Option<Instant>,
}

impl Timers {
    fn earliest(&self) -> Option<Instant> {
        [self.tick, self.scroll, self.menu, self.files].into_iter().flatten().min()
    }
}

struct App {
    args: Args,
    editor: Editor,
    view: View,
    theme: ThemeId,
    /// Extras > Themes > Blank Image in Theme Color.
    theme_blank: bool,
    /// What the View menu shows: the boxes, the status bar, the tool
    /// windows and fullscreen.
    parts: Parts,
    title: String,
    scale: i32,
    fonts: Fonts,
    menus: Menus,
    /// The windows that show the open menus.
    popups: menu::Popups,
    /// View > Fullscreen Image, while it shows: it covers the window and takes
    /// all input. The layout under it is left as it was.
    bitmap: Option<screen::Bitmap>,
    /// Whether the window was fullscreen when last looked at (`flush`).
    fullscreen: bool,
    /// The swatch last pressed, and whether with the right button.
    last_swatch: Option<(usize, bool)>,
    /// A double click asks for Edit Colors on this swatch, for this slot,
    /// which runs once the app state is released.
    edit_swatch: Option<(usize, ColorSlot)>,
    /// Alt went down and nothing has happened since: its release gives the
    /// bar the focus.
    alt_tap: bool,
    /// The button whose press the menus took as they closed: its release
    /// is theirs too.
    menu_press: Option<MouseButton>,
    /// Where the pointer was last seen, in window pixels.
    pointer_at: Option<(i32, i32)>,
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
    hold: Option<Hold>,
    /// Space is held: a left drag over the view pans.
    space: bool,
    /// The parts of a wheel notch not yet a step of zoom.
    zoom_rest: f32,
    /// The parts of a pixel the wheel has not yet scrolled, x and y.
    scroll_rest: (f32, f32),
    /// The pointer's shape and scale as last given to the system.
    shown_pointer: Option<(Shape, i32)>,
    /// Text input as last given to the system: on, with the caret's
    /// rectangle.
    shown_text: Option<Option<RECT>>,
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
            parts: settings.parts,
            title: files::title(),
            scale: 1,
            fonts: uitext::fonts(96),
            menus: Menus::default(),
            bitmap: None,
            fullscreen: false,
            last_swatch: None,
            edit_swatch: None,
            popups: menu::Popups::default(),
            alt_tap: false,
            menu_press: None,
            pointer_at: None,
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
            hold: None,
            space: false,
            zoom_rest: 0.0,
            scroll_rest: (0.0, 0.0),
            shown_pointer: None,
            shown_text: None,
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
        self.size = (w, h);
        self.screen.resize(w as usize * h as usize, 0);
        if let Some(b) = &mut self.bitmap {
            b.resize((w, h));
            return self.damage_all();
        }
        let font = self.fonts.normal;
        self.menus.set_metrics(self.scale, self.fonts.line, &|t| uitext::measure(font, t, true).0);
        self.view.set_pad(4 * self.scale);
        self.view.ui_scale = self.scale;
        self.geometry.maximized = maximized;
        self.frame_buf.reserve(w, h);
        self.layout_parts();
    }

    /// Lays out the chrome in the frame's client area.
    fn layout_parts(&mut self) {
        let all = rc(0, 0, self.size.0, self.size.1);
        // Fullscreen has no frame and no caption.
        self.geometry = Geometry::new(all, self.scale, self.geometry.maximized, all, self.parts.fullscreen);
        let main = self.geometry.client;
        let (w, h) = (main.right - main.left, main.bottom - main.top);
        self.rects.main = main;
        self.layout = Layout::new(w, h, self.scale, self.menus.bar_h(), &self.parts);
        self.chrome_buf.reserve(w, h);
        panel::set_tool_area(main);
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
        if let Some(b) = &self.bitmap {
            if dirty.is_empty() {
                return dirty;
            }
            b.paint(&self.editor, &mut self.screen, self.size.0 as usize);
            return vec![rc(0, 0, self.size.0, self.size.1)];
        }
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
            // The tool windows lie over all of it.
            panel::copy_tools(d, |part, px, stride, origin| blit(&mut self.screen, size, part, px, stride, origin));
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
        if r.capture == Some(false) && matches!(self.hold, Some(Hold::Canvas(_))) {
            self.hold = None;
        }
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
        if r.redraw_all || r.view_changed || r.dirty.is_some() {
            toolwin::view_moved();
        }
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
        toolwin::view_moved();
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
        // The highlighted menu item's description, as the user is reading
        // the menu, comes before the busy file operation's.
        let message = if let Some(m) = self.menus.status() {
            m.to_string()
        } else if let Some(m) = files::busy_message() {
            m
        } else if let Some(i) = self.hover_button {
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
        let full = self.parts.fullscreen;
        match *e {
            Event::Button { button, down: true, clicks, x, y, .. } => {
                let ht = g.hit(x, y, full);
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
                match button_of(g.hit(x, y, full)) {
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
                let now = button_of(g.hit(x, y, full)) == Some(b);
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

    /// Returns whether the files' second has come: `files::on_timer` can show
    /// a message box, so the caller runs it once the app state is released.
    fn run_timers(&mut self, now: Instant) -> bool {
        let due = |t: &mut Option<Instant>| t.take_if(|t| *t <= now).is_some();
        if due(&mut self.timers.scroll)
            && let Some((axis, pos)) = self.scroll.repeat(&self.view, self.scale)
        {
            self.scroll_to(axis, pos);
        }
        if self.scroll.pressing() && self.timers.scroll.is_none() {
            self.timers.scroll = Some(now + Duration::from_millis(scrollbar::REPEAT_MS.into()));
        }
        let second = due(&mut self.timers.files);
        if second {
            self.timers.files = Some(now + files::TIMER);
        }
        if due(&mut self.timers.menu) {
            // The delay opens and closes submenus; it chooses nothing.
            self.menu_do(Menus::timer);
        }
        if due(&mut self.timers.tick) {
            let r = self.editor.tick(window::now());
            self.apply(&r);
        }
        second
    }

    // ---- The mouse and the keyboard.

    /// An event past the frame; returns the command a shortcut asks for,
    /// which runs once the app state is released.
    fn input(&mut self, e: &Event) -> Option<Command> {
        if let Some(command) = self.menu_input(e) {
            return command;
        }
        match *e {
            Event::Move { x, y, buttons, mods, time } => self.pointer_moved((x, y), buttons, mods, time),
            Event::Button { button, down: true, clicks, x, y, mods, time } => {
                self.button_down(button, clicks, (x, y), mods, time);
            }
            Event::Button { button, down: false, x, y, mods, time, .. } => {
                self.button_up(button, (x, y), mods, time);
            }
            // A held press follows the pointer out of the window.
            Event::Leave if self.hold.is_none() => {
                self.leave_view();
                self.hover_button = None;
                self.hover_alpha = None;
                self.refresh_status();
            }
            Event::Wheel { dx, dy, x, y, mods } => self.wheel((dx, dy), (x, y), mods),
            Event::Key { vk, down, mods, .. } => return self.key(vk, down, mods),
            Event::Text(ref s) => self.typed(s),
            Event::Focus(false) => {
                self.lose_hold();
                // Space's release goes to the window that has the focus.
                self.space = false;
            }
            _ => {}
        }
        None
    }

    fn pointer_moved(&mut self, at: (i32, i32), buttons: Held, mods: Mods, time: Duration) {
        // Without the holding button its release went elsewhere.
        let held = |b| match b {
            MouseButton::Left => buttons.left,
            MouseButton::Middle => buttons.middle,
            MouseButton::Right => buttons.right,
        };
        if self.hold.is_some_and(|h| !held(h.button())) {
            self.lose_hold();
        }
        match self.hold {
            Some(Hold::Canvas(_)) => self.canvas_move(at, mods, time),
            Some(Hold::Pan(button, last)) => {
                self.hold = Some(Hold::Pan(button, at));
                if at != last {
                    self.scroll_by(last.0 - at.0, last.1 - at.1);
                }
            }
            Some(Hold::Scroll) => {
                let area = self.rects.area;
                // Over the pressed arrow or not: it shows pressed or not.
                self.damage(area);
                let step = self.scroll.drag(&self.view, self.scale, at.0 - area.left, at.1 - area.top);
                if let Some((axis, pos)) = step {
                    self.scroll_to(axis, pos);
                }
            }
            Some(Hold::Alpha(_, k)) => self.set_alpha(k, at),
            Some(Hold::Chrome(_, glide)) => {
                if let Hit::Option(i) = self.chrome_hover(at)
                    && glide
                {
                    self.choose_option(i);
                }
            }
            None => self.hover(at, mods, time),
        }
    }

    /// The pointer went onto a tool window, which takes it from all under it.
    fn under_tool(&mut self) {
        self.leave_view();
        self.hover_button = None;
        self.hover_alpha = None;
        if !self.menus.active {
            self.menu_do(|m, _| {
                m.leave();
                Default::default()
            });
        }
    }

    /// The pointer is at `at` with nothing held.
    fn hover(&mut self, at: (i32, i32), mods: Mods, time: Duration) {
        if panel::over_tool(at.0, at.1) {
            self.under_tool();
        } else if contains(&self.rects.view, at.0, at.1) {
            self.hover_button = None;
            self.hover_alpha = None;
            self.canvas_move(at, mods, time);
        } else {
            self.leave_view();
            self.chrome_hover(at);
        }
    }

    fn button_down(&mut self, button: MouseButton, clicks: u8, at: (i32, i32), mods: Mods, time: Duration) {
        if let Some(hold) = self.hold {
            // A second button cancels what the first began, as in Paint.
            if matches!(hold, Hold::Canvas(_)) {
                self.canvas_button(button, true, at, mods, time);
            }
            return;
        }
        if contains(&self.rects.view, at.0, at.1) {
            if button == MouseButton::Middle || (button == MouseButton::Left && self.space) {
                self.hold = Some(Hold::Pan(button, at));
            } else if !files::busy() {
                // No stroke starts while a file is read or written.
                self.canvas_button(button, true, at, mods, time);
            }
        } else if contains(&self.rects.area, at.0, at.1) {
            if button == MouseButton::Left {
                self.scroll_press(at);
            }
        } else if button != MouseButton::Middle {
            self.chrome_press(button, clicks, at, mods.ctrl);
        }
    }

    fn button_up(&mut self, button: MouseButton, at: (i32, i32), mods: Mods, time: Duration) {
        let over_view = contains(&self.rects.view, at.0, at.1);
        match self.hold {
            Some(hold) if hold.button() == button => {
                self.hold = None;
                match hold {
                    Hold::Canvas(_) => self.canvas_button(button, false, at, mods, time),
                    Hold::Scroll => self.scroll_release(),
                    Hold::Pan(..) | Hold::Alpha(..) | Hold::Chrome(..) => {}
                }
                // What is now under the pointer, as Windows told once the
                // capture was gone.
                if !over_view || !matches!(hold, Hold::Canvas(_)) || panel::over_tool(at.0, at.1) {
                    self.hover(at, mods, time);
                }
            }
            Some(Hold::Canvas(_)) => self.canvas_button(button, false, at, mods, time),
            None if over_view => self.canvas_button(button, false, at, mods, time),
            _ => {}
        }
    }

    /// The hold ends without its release.
    fn lose_hold(&mut self) {
        match self.hold.take() {
            Some(Hold::Canvas(_)) => {
                let r = self.editor.cancel();
                self.apply(&r);
            }
            Some(Hold::Scroll) => self.scroll_release(),
            Some(Hold::Pan(..) | Hold::Alpha(..) | Hold::Chrome(..)) | None => {}
        }
    }

    /// The pointer at window pixel `at`, as the editor takes it.
    fn pointer(&self, at: (i32, i32), mods: Mods, time: Duration) -> Pointer {
        let view = self.rects.view;
        Pointer::at(&self.view, at.0 - view.left, at.1 - view.top, mods, time)
    }

    fn canvas_move(&mut self, at: (i32, i32), mods: Mods, time: Duration) {
        let p = self.pointer(at, mods, time);
        self.over_view = true;
        let inside = p.x >= 0 && p.y >= 0 && p.x < self.view.image_w && p.y < self.view.image_h;
        self.cursor = inside.then_some((p.x, p.y));
        let r = self.editor.pointer_move(&mut self.view, p);
        self.apply(&r);
    }

    /// The left or right button over the view, or with the canvas held.
    fn canvas_button(&mut self, button: MouseButton, down: bool, at: (i32, i32), mods: Mods, time: Duration) {
        let b = match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => return,
        };
        let p = self.pointer(at, mods, time);
        let r = if down {
            self.editor.pointer_down(&mut self.view, p, b)
        } else {
            self.editor.pointer_up(&mut self.view, p, b)
        };
        if r.capture == Some(true) {
            self.hold = Some(Hold::Canvas(button));
        }
        self.apply(&r);
    }

    fn leave_view(&mut self) {
        if std::mem::take(&mut self.over_view) {
            self.cursor = None;
            let r = self.editor.pointer_leave();
            self.apply(&r);
        }
    }

    /// A press on the canvas area, which only the scroll bars show: an
    /// arrow or the track steps at once and again while held, the thumb
    /// follows the pointer.
    fn scroll_press(&mut self, at: (i32, i32)) {
        let area = self.rects.area;
        let step = self.scroll.press(&self.view, self.scale, at.0 - area.left, at.1 - area.top);
        if !self.scroll.pressing() {
            return;
        }
        self.hold = Some(Hold::Scroll);
        self.damage(area);
        if let Some((axis, pos)) = step {
            self.timers.scroll = Some(Instant::now() + Duration::from_millis(scrollbar::FIRST_DELAY_MS.into()));
            self.scroll_to(axis, pos);
        }
    }

    fn scroll_release(&mut self) {
        if self.scroll.release() {
            self.timers.scroll = None;
            self.damage(self.rects.area);
        }
    }

    /// The chooser the options box shows.
    fn chooser(&self) -> Chooser {
        Chooser::for_tool(self.editor.tool(), self.editor.picked_color())
    }

    /// What of the chrome is at window pixel `at`.
    fn chrome_hit(&self, at: (i32, i32)) -> Hit {
        let main = self.rects.main;
        self.layout.hit(at.0 - main.left, at.1 - main.top, self.chooser())
    }

    /// The status bar describes the tool button or slider under the
    /// pointer; returns what is there.
    fn chrome_hover(&mut self, at: (i32, i32)) -> Hit {
        let hit = self.chrome_hit(at);
        self.hover_button = match hit {
            Hit::Tool(i) => Some(i),
            Hit::Fit => Some(chrome::TOOLS),
            Hit::NormalSize => Some(chrome::NORMAL_SIZE),
            _ => None,
        };
        self.hover_alpha = match hit {
            Hit::Alpha(k) => Some(k),
            _ => None,
        };
        self.refresh_status();
        hit
    }

    fn chrome_press(&mut self, button: MouseButton, clicks: u8, at: (i32, i32), ctrl: bool) {
        let right = button == MouseButton::Right;
        let mut hold = Hold::Chrome(button, false);
        match self.chrome_hit(at) {
            Hit::Option(i) => {
                hold = Hold::Chrome(button, !right);
                self.choose_option(i);
            }
            Hit::Swatch(i) => {
                // A double click: the same swatch and button again. The
                // system's count alone would take a neighbouring swatch for
                // the same place. Its first press chose the colour already,
                // and Edit Colors waits while a file is read or written.
                if clicks >= 2 && self.last_swatch == Some((i, right)) && !files::busy() {
                    self.last_swatch = None;
                    let slot = match (ctrl, right) {
                        (true, _) => ColorSlot::Ternary,
                        (false, false) => ColorSlot::Primary,
                        (false, true) => ColorSlot::Secondary,
                    };
                    self.edit_swatch = Some((i, slot));
                } else {
                    self.last_swatch = Some((i, right));
                    let b = if right { Button::Right } else { Button::Left };
                    let r = self.editor.pick_swatch(i, b, ctrl);
                    self.apply(&r);
                }
            }
            Hit::Alpha(k) => {
                hold = Hold::Alpha(button, k);
                self.hover_alpha = Some(k);
                self.set_alpha(k, at);
            }
            Hit::Colors => {
                let c = self.editor.colors();
                let r = self.editor.set_colors(Colors { primary: c.secondary, secondary: c.primary, ..c });
                self.apply(&r);
            }
            Hit::Tool(i) => {
                let r = self.editor.select_tool(ToolId::ALL[i]);
                self.apply(&r);
            }
            Hit::Fit => {
                fit(&mut self.view, &self.scroll);
                self.zoomed();
            }
            // As View > Zoom > Normal Size does (`set_zoom`).
            Hit::NormalSize => {
                self.view.zoom_at(100, 0, 0);
                self.zoomed();
            }
            Hit::Nothing => {}
        }
        self.hold = Some(hold);
    }

    /// Chooses item `i` of the options box's chooser, unless it is chosen
    /// already. The magnifier's items zoom the view, as jspaint's
    /// `set_magnification` does: about the view's top-left corner.
    fn choose_option(&mut self, i: usize) {
        let chooser = self.chooser();
        if chooser.chosen(&self.editor.options(), self.view.zoom_pct) == Some(i) {
            return;
        }
        if chooser == Chooser::Magnifier {
            self.view.zoom_at(chrome::MAGNIFIER_CHOICES[i], 0, 0);
            self.zoomed();
        } else {
            let o = chooser.choose(i, self.editor.options());
            let r = self.editor.set_options(o);
            self.apply(&r);
        }
    }

    /// Opacity slider `k` (0 the primary colour's, 1 the secondary's) takes
    /// the value at window pixel `at`.
    fn set_alpha(&mut self, k: usize, at: (i32, i32)) {
        let main = self.rects.main;
        let alpha = self.layout.alpha_at(k, at.0 - main.left, at.1 - main.top);
        let slot = if k == 0 { ColorSlot::Primary } else { ColorSlot::Secondary };
        let r = self.editor.set_alpha(slot, alpha);
        self.apply(&r);
    }

    /// The wheel, in notches: `dx` right, `dy` away from the user. It
    /// scrolls from anywhere in the window; with Ctrl it zooms about the
    /// pointer, or about the middle of the view if the pointer is off it.
    fn wheel(&mut self, (dx, dy): (f32, f32), at: (i32, i32), mods: Mods) {
        if mods.ctrl && dy != 0.0 {
            let view = self.rects.view;
            let (x, y) = if contains(&view, at.0, at.1) {
                (at.0 - view.left, at.1 - view.top)
            } else {
                (self.view.viewport_w / 2, self.view.viewport_h / 2)
            };
            let steps = whole(&mut self.zoom_rest, dy);
            if steps != 0 {
                self.view.zoom_at(View::ladder_step(self.view.zoom_pct, steps), x, y);
                self.zoomed();
            }
            return;
        }
        // Wheel towards the user scrolls down, with Shift right.
        let (x, y) = if mods.shift { (dx - dy, 0.0) } else { (dx, -dy) };
        let notch = (WHEEL_NOTCH * self.scale) as f32;
        let sx = whole(&mut self.scroll_rest.0, x * notch);
        let sy = whole(&mut self.scroll_rest.1, y * notch);
        if (sx, sy) != (0, 0) {
            self.scroll_by(sx, sy);
        }
    }

    /// A key for the editor, Space for panning, or one of jspaint's
    /// shortcuts (research/jspaint-map.md section 2.3).
    fn key(&mut self, vk: VIRTUAL_KEY, down: bool, mods: Mods) -> Option<Command> {
        // SDL leaves Alt+F4 to the program.
        if down && vk == VK_F4 && mods.alt {
            return Some(Command::Exit);
        }
        // A text box takes Space as a character.
        if vk == VK_SPACE && !(down && self.editor.has_text_box()) {
            self.space = down;
            return None;
        }
        if !down {
            return None;
        }
        // The floating selection and the text box take their keys first;
        // Shift+Del and Shift+Ins are Cut and Paste.
        let shortcut_first = mods.ctrl || mods.alt || (mods.shift && (vk == VK_DELETE || vk == VK_INSERT));
        if !shortcut_first && !files::busy() {
            let text = self.editor.has_text_box();
            let key = match vk {
                VK_ESCAPE => Some(Key::Escape),
                VK_RETURN => Some(Key::Enter),
                VK_DELETE => Some(Key::Delete),
                VK_BACK => Some(Key::Backspace),
                VK_LEFT => Some(Key::Left),
                VK_RIGHT => Some(Key::Right),
                VK_UP => Some(Key::Up),
                VK_DOWN => Some(Key::Down),
                VK_HOME => Some(Key::Home),
                VK_END => Some(Key::End),
                VK_OEM_PLUS => Some(Key::Plus),
                VK_OEM_MINUS => Some(Key::Minus),
                // The keypad's + and - zoom (`commands::accelerator`),
                // but a text box takes them, so the characters they type
                // arrive.
                VK_ADD if text => Some(Key::Plus),
                VK_SUBTRACT if text => Some(Key::Minus),
                _ => None,
            };
            let m = Mods { shift: mods.shift, ctrl: false, alt: false };
            if let Some(r) = key.and_then(|k| self.editor.key(&mut self.view, k, m)) {
                self.apply(&r);
                return None;
            }
        }
        // Ctrl+A in a text box belongs to the text box, which has no text
        // selection: nothing happens.
        if mods.ctrl && vk.0 == u16::from(b'A') && self.editor.has_text_box() {
            return None;
        }
        commands::accelerator(vk.0, KeyMods { ctrl: mods.ctrl, shift: mods.shift, alt: mods.alt })
    }

    /// Typed characters, for the text tool. Control characters arrive as
    /// keys instead ([`key`](Self::key)).
    fn typed(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        if !s.is_empty() && !files::busy() {
            let r = self.editor.text_input(&s);
            self.apply(&r);
        }
    }

    /// The shape the pointer should have, and the scale it is drawn at.
    fn wanted_pointer(&self) -> (Shape, i32) {
        if let Some(b) = &self.bitmap {
            let shape = if b.panning() { Shape::Pan } else { Shape::Tool(Cursor::Arrow) };
            return (shape, self.scale);
        }
        let tool = (self.hold.is_none() && !self.menus.active).then(panel::tool_pointer).flatten();
        let shape = if files::busy() {
            Shape::Busy
        } else if let Some(c) = tool {
            Shape::Tool(c)
        } else if matches!(self.hold, Some(Hold::Pan(..))) || (self.space && self.over_view) {
            Shape::Pan
        } else if self.over_view {
            Shape::Tool(self.editor.cursor())
        } else {
            Shape::Tool(Cursor::Arrow)
        };
        (shape, self.scale)
    }

    /// `Some` while a text box is open, with the caret's rectangle in window
    /// pixels, where an input method puts its window.
    fn wanted_text_input(&self) -> Option<Option<RECT>> {
        // Fullscreen Image takes no text.
        if self.bitmap.is_some() {
            return None;
        }
        // Not under the menus, whose keys an input method must not eat.
        if !self.menus.active
            && let Some(caret) = panel::tool_caret()
        {
            return Some(caret);
        }
        // On already while the Text tool drags a box out: the keys typed right
        // after the release may be read with it, and bring text only if the
        // system was asked for it before.
        let dragging = matches!(self.hold, Some(Hold::Canvas(_))) && self.editor.tool() == ToolId::Text;
        ((self.editor.has_text_box() || dragging) && !self.menus.active).then(|| {
            self.editor.text_caret().map(|(caret, _)| {
                let s = self.view.image_rect_on_screen(caret);
                offset(rc(s.x, s.y, s.right(), s.bottom()), self.rects.view.left, self.rects.view.top)
            })
        })
    }
}

/// What the menus ask of the app while they work.
struct Live<'a>(&'a App);

impl menu::Env for Live<'_> {
    fn entries(&self, items: &'static [commands::Item]) -> Vec<menu::Entry> {
        menu::entries(items, &files::recent_files(), &|c| self.0.command_state(c))
    }

    fn measure(&self, text: &str) -> i32 {
        uitext::measure(self.0.fonts.normal, text, true).0
    }

    fn work_area(&self) -> RECT {
        let main = self.0.rects.main;
        offset(window::room(), -main.left, -main.top)
    }
}

// ---- The menus. They work in the coordinates of the [`Layout`].

impl App {
    /// Whether command `c`'s item is greyed or checked.
    fn command_state(&self, c: Command) -> commands::State {
        let on = |enabled: bool| commands::State { enabled, checked: false };
        let check = |checked: bool| commands::State { enabled: true, checked };
        if files::busy() && !files::allowed_while_busy(c) {
            return on(false);
        }
        let ed = &self.editor;
        match c {
            Command::Undo => on(ed.history().can_undo()),
            Command::Repeat => on(ed.history().can_redo()),
            Command::ClearSelection => on(ed.has_selection()),
            // Milestone 5: the clipboard, Copy To, Paste From, Get and Save
            // Colors.
            Command::Cut
            | Command::Copy
            | Command::Paste
            | Command::CopyTo
            | Command::PasteFrom
            | Command::GetColors
            | Command::SaveColors => on(false),
            Command::ToolBox => check(self.parts.tool_box),
            Command::ColorBox => check(self.parts.color_box),
            Command::ColorBoxInToolBox => {
                commands::State { enabled: self.parts.color_box, checked: self.parts.color_box_in_tool_box }
            }
            Command::StatusBar => check(self.parts.status_bar),
            Command::TextToolbar => check(self.parts.text_toolbar),
            Command::ShowThumbnail => check(self.parts.thumbnail),
            Command::Fullscreen => check(self.parts.fullscreen),
            // Paint shows the grid from 400%; the item is greyed below it.
            Command::ShowGrid => {
                commands::State { enabled: self.view.zoom_pct >= GRID_MIN_ZOOM, checked: self.view.grid }
            }
            Command::DrawOpaque => check(ed.options().draw_opaque),
            Command::BlendTransparency => check(ed.options().blend),
            Command::Theme(t) => check(t == self.theme),
            Command::ThemeBlank => check(self.theme_blank),
            _ => on(true),
        }
    }

    /// The menus' part of an event: `Some` when they took it, with the
    /// command it chose.
    fn menu_input(&mut self, e: &Event) -> Option<Option<Command>> {
        let main = self.rects.main;
        let local = |x: i32, y: i32| (x - main.left, y - main.top);
        // A held stroke or scroll bar is not cut short.
        let busy = self.hold.is_some();
        let taken = |yes: bool| yes.then_some(None);
        match *e {
            Event::Move { x, y, .. } => {
                self.pointer_at = Some((x, y));
                if busy {
                    return None;
                }
                let (x, y) = local(x, y);
                let active = self.menus.active;
                self.menu_do(|m, env| m.hover(x, y, env));
                taken(active)
            }
            Event::Button { button, down, x, y, .. } => {
                self.alt_tap = false;
                let (x, y) = local(x, y);
                let active = self.menus.active;
                if !down && self.menu_press == Some(button) {
                    self.menu_press = None;
                    if !active {
                        return Some(None);
                    }
                }
                let takes = active || (down && !busy && button == MouseButton::Left && self.menus.on_title(x, y));
                if !takes {
                    return None;
                }
                if down {
                    self.menu_press = Some(button);
                }
                match (button, down) {
                    (MouseButton::Left, true) => Some(self.menu_do(|m, env| m.press(x, y, env))),
                    (MouseButton::Left, false) => Some(self.menu_do(|m, env| m.release(x, y, env))),
                    // The right button closes the menus from outside them.
                    (MouseButton::Right, true) if self.menus.off_menus(x, y) => {
                        self.close_menus();
                        Some(None)
                    }
                    _ => Some(None),
                }
            }
            Event::Wheel { .. } => {
                self.alt_tap = false;
                None
            }
            Event::Leave => {
                if !busy {
                    self.menu_do(|m, _| {
                        m.leave();
                        Default::default()
                    });
                }
                None
            }
            Event::Focus(false) => {
                self.alt_tap = false;
                self.menu_press = None;
                self.close_menus();
                None
            }
            Event::Key { vk, down, repeat, mods } => self.menu_key(vk, down, repeat, mods),
            // Under the menus, the keys below are the mnemonics.
            Event::Text(_) => taken(self.menus.active),
            _ => None,
        }
    }

    /// A key: Alt let go with nothing in between and F10 give the bar the
    /// focus or take it away; Alt with a title's letter opens its menu; and
    /// while the menus are active every key is theirs.
    fn menu_key(&mut self, vk: VIRTUAL_KEY, down: bool, repeat: bool, mods: Mods) -> Option<Option<Command>> {
        let busy = self.hold.is_some();
        // AltGr is Ctrl and the right Alt on Windows.
        let chord = mods.ctrl || mods.shift;
        if vk == VK_MENU {
            if down {
                if !repeat {
                    self.alt_tap = !self.alt_tap && !chord && !busy;
                }
            } else if std::mem::take(&mut self.alt_tap) && !chord && !busy {
                self.toggle_menus();
            }
            return Some(None);
        }
        self.alt_tap = false;
        // Shift+F10 is the context menu's key.
        if vk == VK_F10 && !mods.shift {
            if down && !repeat && (self.menus.active || !busy) {
                self.toggle_menus();
            }
            return Some(None);
        }
        if !down {
            return None;
        }
        // A letter's or digit's code is its character in upper case; the
        // codes of other keys, F4's among them, are lower-case letters' too.
        let character = u8::try_from(vk.0)
            .ok()
            .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            .map(|c| char::from(c.to_ascii_lowercase()));
        if self.menus.active {
            let key = match vk {
                VK_LEFT => Some(menu::Key::Left),
                VK_RIGHT => Some(menu::Key::Right),
                VK_UP => Some(menu::Key::Up),
                VK_DOWN => Some(menu::Key::Down),
                VK_RETURN => Some(menu::Key::Enter),
                VK_ESCAPE => Some(menu::Key::Escape),
                _ => character.map(menu::Key::Char),
            };
            return Some(key.and_then(|k| self.menu_do(|m, env| m.key(k, env))));
        }
        let c = character.filter(|_| mods.alt && !chord && !busy)?;
        let mut opened = false;
        self.menu_do(|m, env| {
            opened = m.open_by_mnemonic(c, env);
            Default::default()
        });
        opened.then_some(None)
    }

    fn toggle_menus(&mut self) {
        self.menu_do(|m, _| {
            m.toggle();
            Default::default()
        });
    }

    fn close_menus(&mut self) {
        self.menu_do(|m, _| {
            m.cancel();
            Default::default()
        });
    }

    /// Runs an event on the menus and carries out what it asks, but for the
    /// chosen command, which is returned to be run without the app's state.
    /// The popup windows follow in [`sync`].
    fn menu_do(&mut self, f: impl FnOnce(&mut Menus, &dyn menu::Env) -> menu::Effects) -> Option<Command> {
        // Out of the app while they read it.
        let mut m = std::mem::take(&mut self.menus);
        let (was, looks) = (m.active, m.looks());
        let effects = f(&mut m, &Live(self));
        let (active, changed) = (m.active, m.looks() != looks);
        if active && let Some((x, y)) = self.pointer_at {
            m.seed((x - self.rects.main.left, y - self.rects.main.top));
        }
        self.menus = m;
        match effects.timer {
            menu::Timer::Start => self.timers.menu = Some(Instant::now() + SUBMENU_DELAY),
            menu::Timer::Stop => self.timers.menu = None,
            menu::Timer::Keep => {}
        }
        if !active {
            self.timers.menu = None;
        } else if !was {
            // The pointer and the status bar are the menus' now.
            self.leave_view();
            self.hover_button = None;
            self.hover_alpha = None;
        }
        if changed {
            self.damage_chrome(self.layout.menu_bar);
        }
        self.refresh_status();
        effects.run
    }

    /// Brings the popup windows in line with the menus.
    fn sync_popups(&mut self) {
        let origin = (self.rects.main.left, self.rects.main.top);
        let (theme, font) = (self.theme.theme(), self.fonts.normal);
        if let Err(e) = self.popups.sync(&mut self.menus, origin, theme, font) {
            eprintln!("paintSimple: no menu can be opened: {e}");
            self.close_menus();
            self.popups.close();
        }
    }

    /// What happened to a popup: the pointer's place becomes the main
    /// window's. What names a popup already closed is dropped.
    fn popup_event(&mut self, id: window::Id, e: Event) -> Option<Command> {
        let level = self.popups.level(&self.menus, id)?;
        let at = window::rect_of(id);
        let e = match e {
            Event::Move { x, y, buttons, mods, time } => {
                Event::Move { x: x + at.left, y: y + at.top, buttons, mods, time }
            }
            Event::Button { button, down, clicks, x, y, mods, time } => {
                Event::Button { button, down, clicks, x: x + at.left, y: y + at.top, mods, time }
            }
            Event::Exposed | Event::Resized | Event::ScaleChanged => {
                self.popups.stale(level);
                return None;
            }
            // sway closes popups when another window gets the focus.
            Event::Close => {
                self.close_menus();
                return None;
            }
            Event::Key { .. } | Event::Text(_) => e,
            _ => return None,
        };
        testing::count(&e);
        // The menu is where its window is.
        let p = &mut self.menus.popups[level];
        (p.x, p.y) = (at.left - self.rects.main.left, at.top - self.rects.main.top);
        self.input(&e)
    }

    /// The menu bar's titles and the open menus' items, for a test.
    fn menu_places(&self) -> (Vec<RECT>, Vec<Vec<testing::Row>>) {
        let titles = (0..commands::MENUS.len()).map(|i| self.menus.title_box(i)).collect();
        let rows = |p: &menu::Popup| {
            let items = p.entries.iter().enumerate().filter(|(_, e)| e.kind != menu::Kind::Separator);
            items
                .map(|(i, e)| testing::Row {
                    rect: rc(p.x, p.y + p.geom.rows[i].0, p.x + p.geom.w, p.y + p.geom.rows[i].1),
                    label: e.label.replace("&&", "\0").replace('&', "").replace('\0', "&"),
                    enabled: e.enabled,
                    checked: e.mark != menu::Mark::None,
                    highlighted: p.hot == Some(i),
                })
                .collect()
        };
        (titles, self.menus.popups.iter().map(rows).collect())
    }
}

impl App {
    /// The answer to a test's `layout`.
    fn layout_line(&self) -> String {
        let all = Rect::new(0, 0, self.view.image_w, self.view.image_h);
        let s = self.view.image_rect_on_screen(all);
        let (titles, popups) = self.menu_places();
        testing::layout_line(&testing::Places {
            titles,
            popups,
            window: self.size,
            geometry: &self.geometry,
            layout: &self.layout,
            chooser: self.chooser(),
            area: self.rects.area,
            view: self.rects.view,
            canvas: offset(rc(s.x, s.y, s.right(), s.bottom()), self.rects.view.left, self.rects.view.top),
            bars: self.scroll.bars(&self.view, self.scale),
        })
    }

    /// The answer to a test's `state`.
    fn state_line(&self) -> String {
        let tool = self.editor.tool();
        testing::state_line(&testing::State {
            busy: files::busy(),
            jobs: jobs::waiting(),
            zoom: self.view.zoom_pct,
            scroll: (self.view.scroll_x, self.view.scroll_y),
            image: (self.view.image_w, self.view.image_h),
            tool: ToolId::ALL.iter().position(|&t| t == tool).unwrap_or(0),
            textbox: self.editor.has_text_box(),
            menus: self.menus.active,
            title: &self.title,
            fullscreen: self.parts.fullscreen,
            bitmap: self.bitmap.as_ref().map(|b| (b.view.zoom_pct, b.view.scroll_x, b.view.scroll_y)),
        })
    }
}

/// Adds `add` to what is left over in `rest` and takes the whole steps out.
/// What was left of the other direction is dropped.
pub(crate) fn whole(rest: &mut f32, add: f32) -> i32 {
    if *rest * add < 0.0 {
        *rest = 0.0;
    }
    *rest += add;
    let steps = rest.trunc();
    *rest -= steps;
    steps as i32
}

/// Gives the system the pointer's shape.
fn set_pointer(shape: Shape, scale: i32) {
    let system = match shape {
        Shape::Pan => SystemPointer::Move,
        Shape::Busy => SystemPointer::WaitArrow,
        Shape::Tool(c) => {
            if let Some(d) = cursor::drawn(c, scale) {
                let key = (c as u64) << 32 | scale as u64;
                window::set_pointer(window::Pointer::Drawn { key, w: d.w, h: d.h, hot: d.hot, pixels: &d.pixels });
                return;
            }
            match c {
                Cursor::IBeam => SystemPointer::IBeam,
                Cursor::Cross => SystemPointer::Cross,
                Cursor::Move => SystemPointer::Move,
                Cursor::SizeNS => SystemPointer::SizeNS,
                Cursor::SizeWE => SystemPointer::SizeWE,
                Cursor::SizeNWSE => SystemPointer::SizeNWSE,
                Cursor::SizeNESW => SystemPointer::SizeNESW,
                _ => SystemPointer::Arrow,
            }
        }
    };
    window::set_pointer(window::Pointer::System(system));
}

/// Gives the system what the handlers want of it, where that changed.
fn sync() {
    with_app(|a| {
        a.sync_popups();
        // Under the menus the system takes no press for itself: one on the
        // caption closes them, as under the Win32 program's capture.
        // Nor in fullscreen, where the window is not moved or resized.
        HIT.set((!a.menus.active && !a.parts.fullscreen && a.bitmap.is_none()).then_some(a.geometry));
    });
    let under_dialog = !panel::open_panels().is_empty();
    let Some((pointer, text)) = with_app(|a| {
        let p = a.wanted_pointer();
        let t = a.wanted_text_input();
        // Under a dialog the pointer is the dialog's, and is given again once
        // it has closed.
        let pointer = if under_dialog {
            a.shown_pointer = None;
            None
        } else {
            (a.shown_pointer.replace(p) != Some(p)).then_some(p)
        };
        let text = (std::mem::replace(&mut a.shown_text, t) != t).then_some(t);
        (pointer, text)
    }) else {
        return;
    };
    if let Some((shape, scale)) = pointer {
        set_pointer(shape, scale);
    }
    if let Some(t) = text {
        window::text_input(t.is_some(), t.flatten());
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
    // No window, as in the tests: nothing to follow.
    if (w, h) == (0, 0) {
        return;
    }
    let (scale, maximized) = (window::scale(), window::is_maximized());
    with_app(|a| {
        a.resize(w, h, scale, maximized);
        HIT.set(Some(a.geometry));
    });
}

/// Draws what changed and presents it.
fn flush() {
    // Every way to change the editor or View's parts (input, a command, a
    // file, a timer, a dialog's choice) ends in a flush, before anything is
    // shown: here the tool windows follow, for all of them.
    toolwin::sync();
    let stroking = with_app(|a| matches!(a.hold, Some(Hold::Canvas(_)))) == Some(true);
    let tools = panel::render_tools(stroking);
    with_app(|a| tools.into_iter().for_each(|r| a.damage(r)));
    follow_fullscreen(window::is_fullscreen());
    // Maximising need not change the size, but changes the frame.
    let maximized = window::is_maximized();
    if with_app(|a| a.bitmap.is_none() && a.geometry.maximized != maximized) == Some(true) {
        relayout();
    }
    sync();
    with_app(|a| {
        if a.damage.is_empty() && !std::mem::take(&mut a.exposed) {
            return;
        }
        let dirty = a.paint();
        window::present(&a.screen, a.size.0, a.size.1, &dirty);
    });
}

/// Takes up what the system has done with fullscreen: it may leave it, or
/// enter it, by itself. Only a change counts, since the window may be told of
/// the program's own request after the program looks. Fullscreen Image covers
/// the window in its own way.
fn follow_fullscreen(full: bool) {
    with_app(|a| {
        if a.bitmap.is_none() && std::mem::replace(&mut a.fullscreen, full) != full && a.parts.fullscreen != full {
            a.parts.fullscreen = full;
            a.layout_parts();
        }
    });
}

fn event(e: Event) {
    testing::count(&e);
    match e {
        Event::Resized | Event::ScaleChanged => relayout(),
        Event::Exposed => {
            with_app(|a| a.exposed = true);
        }
        Event::Wake => jobs::run_finished(),
        Event::Close => close(),
        Event::Focus(active) => {
            with_app(|a| a.focus(active));
            input(&e);
        }
        // While the menus are active the frame's buttons are not pressed.
        _ => {
            let framed = |a: &mut App| {
                if a.menus.active || a.bitmap.is_some() { Action::Pass } else { a.frame_event(&e) }
            };
            match with_app(framed).unwrap_or(Action::Pass) {
                Action::Pass => input(&e),
                Action::Taken => {}
                Action::Minimize => window::minimize(),
                Action::Maximize => window::toggle_maximize(),
                Action::Close => close(),
            }
        }
    }
}

/// Every way to close but the program's own [`quit`]: the request, the
/// caption button, the icon, Alt+F4, File > Exit and the end of a test's
/// input. A held stroke is dropped, then `files::exit` asks and saves; it
/// waits for a file operation and does nothing under a system window.
fn close() {
    leave_bitmap();
    close_menus();
    with_app(App::lose_hold);
    files::exit();
}

/// The mouse and the keyboard, past the frame.
fn input(e: &Event) {
    if with_app(|a| a.bitmap.is_some()) == Some(true) {
        bitmap_input(e);
    } else if !tool_input(e) {
        let command = with_app(|a| a.input(e)).flatten();
        if let Some((i, slot)) = with_app(|a| a.edit_swatch.take()).flatten() {
            edit_swatch(i, slot);
        }
        if let Some(c) = command {
            run_command(c);
        }
    }
    compress_history();
}

/// An event while Fullscreen Image shows: all of it is the picture's.
fn bitmap_input(e: &Event) {
    let close = with_app(|a| {
        let b = a.bitmap.as_mut()?;
        let was = (b.view.zoom_pct, b.view.scroll_x, b.view.scroll_y);
        let close = b.event(e, a.scale);
        if was != (b.view.zoom_pct, b.view.scroll_x, b.view.scroll_y) {
            a.damage_all();
        }
        Some(close)
    });
    if close.flatten() == Some(true) {
        leave_bitmap();
    }
}

/// View > Fullscreen Image: the picture alone over the whole screen. The tool
/// windows are neither shown nor offered events until it is left.
fn view_bitmap() {
    panel::give_back_focus();
    with_app(|a| {
        a.lose_hold();
        a.space = false;
        a.alt_tap = false;
        let (w, h) = (a.editor.doc().width(), a.editor.doc().height());
        let background = a.theme.theme().background;
        a.bitmap = Some(screen::Bitmap::new((w as i32, h as i32), a.size, background));
        a.damage_all();
    });
    // After the mode is set, so that the new size does not lay out what it
    // covers.
    window::set_fullscreen(true);
}

/// Back to what was there before.
fn leave_bitmap() {
    let Some(full) = with_app(|a| a.bitmap.take().map(|_| a.parts.fullscreen)).flatten() else { return };
    if !full {
        window::set_fullscreen(false);
    }
    with_app(App::damage_all);
    relayout();
}

/// A double click on swatch `i`: Edit Colors on it, and OK sets it and the
/// slot the press chooses, as jspaint's colour box does (`$ColorBox.js`).
fn edit_swatch(i: usize, slot: ColorSlot) {
    // The dialog gets the release of the press that is still held.
    with_app(App::lose_hold);
    let Some(initial) = with_editor(|ed, _| ed.palette().get(i).map(|s| s.color())).flatten() else { return };
    if let Some(c) = dialogs::edit_colors(window::MAIN, initial) {
        editor_do(|ed, _| ed.edit_color(i, slot, c));
    }
}

/// The commands that ask in a dialog.
fn dialog_command(c: Command) {
    // As the Win32 program's dialogs took the capture, and the stroke with it.
    with_app(App::lose_hold);
    let owner = window::MAIN;
    match c {
        Command::ZoomCustom => {
            let current = with_app(|a| a.view.zoom_pct).unwrap_or(100);
            if let Some(p) = dialogs::custom_zoom(owner, current) {
                set_zoom(p);
            }
        }
        Command::FlipRotate => {
            if let Some(op) = dialogs::flip_rotate(owner) {
                editor_do(|ed, _| ed.flip_rotate(op));
            }
        }
        Command::StretchSkew => {
            if let Some(s) = dialogs::stretch_skew(owner) {
                editor_do(|ed, _| ed.stretch_skew(s));
            }
        }
        Command::Attributes => {
            let Some(current) = with_editor(|ed, _| ed.attributes()) else { return };
            if let Some(a) = dialogs::attributes(owner, current) {
                editor_do(|ed, _| ed.set_attributes(a));
                if with_editor(|ed, _| ed.needs_monochrome_conversion()) == Some(true) {
                    dialogs::black_and_white(owner);
                }
            }
        }
        Command::EditColors => {
            let Some(initial) = with_editor(|ed, _| ed.colors().primary.color()) else { return };
            if let Some(c) = dialogs::edit_colors(owner, initial) {
                editor_do(|ed, _| ed.edit_color(ed.edited_swatch(), ColorSlot::Primary, c));
            }
        }
        Command::About => dialogs::about(owner),
        _ => {}
    }
}

/// Offers an event to the tool windows, which lie over the program: not while
/// the menus are active, and no pointer while a press is held on what is under
/// them. True if one took it.
fn tool_input(e: &Event) -> bool {
    match *e {
        Event::Move { x, y, .. } | Event::Button { x, y, .. } => panel::note_pointer(Some((x, y))),
        Event::Leave => panel::note_pointer(None),
        _ => {}
    }
    let theirs = with_app(|a| {
        let pointer = matches!(e, Event::Move { .. } | Event::Button { .. } | Event::Wheel { .. });
        let release = matches!(e, Event::Button { down: false, button, .. } if a.menu_press == Some(*button));
        !a.menus.active && !(pointer && a.hold.is_some()) && !release
    });
    if theirs != Some(true) || !panel::tool_input(e) {
        return false;
    }
    with_app(|a| match *e {
        Event::Move { x, y, .. } => {
            a.pointer_at = Some((x, y));
            a.under_tool();
        }
        Event::Button { .. } => {
            a.alt_tap = false;
            a.under_tool();
        }
        _ => {}
    });
    true
}

/// Closes the menus and their windows at once, before anything opens a
/// window of the system's.
fn close_menus() {
    with_app(|a| {
        a.close_menus();
        a.popups.close();
    });
}

/// What happens to a menu's window.
fn popup_event(id: window::Id, e: Event) {
    if let Some(c) = with_app(|a| a.popup_event(id, e)).flatten() {
        run_command(c);
    }
    compress_history();
}

/// What a file window's own loop does with what happens: all but the
/// timers. `files::exit` ignores a request to close meanwhile.
fn idle(window: window::Id, e: Event) {
    // Popups and dialogs are their own loops' to answer.
    if window == window::MAIN {
        event(e);
    }
    flush();
}

fn run_timers(now: Instant) {
    if with_app(|a| a.run_timers(now)) == Some(true) {
        files::on_timer();
    }
    panel::tool_tick(now);
    compress_history();
}

/// What a dialog's loop leaves to this one, after each of its steps: menus and
/// held presses give way to it, the timers go on, and a test's lines are
/// answered. Returns when the timers are next due.
fn dialog_step() -> Option<Instant> {
    close_menus();
    with_app(App::lose_hold);
    run_timers(Instant::now());
    flush();
    while with_app(|a| a.quit) == Some(false) && answer_line() {
        flush();
    }
    with_app(|a| a.timers.earliest()).flatten()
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
        title: files::title(),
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
    panel::set_step(dialog_step);
    let exit_after_first_frame = args.exit_after_first_frame;
    let mut app = App::new(args, &settings, editor);
    if !settings.color_box_placed {
        app.parts.color_box_in_tool_box = color_box_in_tool_box_default(window::scale());
    }
    let unattended = app.args.unattended;
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    files::set_closer(quit);
    window::show();
    timing::mark("shown");
    relayout();
    files::window_started();
    with_app(|a| a.timers.files = Some(Instant::now() + files::TIMER));
    if unattended {
        testing::start();
    }
    let mut first = true;
    loop {
        flush();
        if std::mem::take(&mut first) {
            timing::mark("frame");
            // No input has been taken, so nothing is unsaved and no
            // question is asked; a file named on the command line that is
            // still being read is waited for, as with any close.
            if exit_after_first_frame {
                close();
            }
        }
        // After the flush, so that what a reply counts has been presented.
        while with_app(|a| a.quit) == Some(false) && answer_line() {
            flush();
        }
        let Some((false, until)) = with_app(|a| (a.quit, a.timers.earliest())) else { break };
        let until = until.into_iter().chain(panel::tool_blink()).min();
        for (window, e) in window::wait(until) {
            // A dialog runs a loop of its own, so the other windows here are
            // menus and the tool windows' lists.
            if window == window::MAIN {
                event(e);
            } else if !panel::tool_popup(window, &e) {
                popup_event(window, e);
            }
        }
        run_timers(Instant::now());
    }
    APP.with(|cell| cell.borrow_mut().take());
    Ok(())
}

// ---- A test's lines (`testing`).

/// Handles the oldest line waiting; false when there is none, or it must wait
/// for the dialog to close.
fn answer_line() -> bool {
    let Some(input) = testing::take() else { return false };
    let under_dialog = !panel::open_panels().is_empty();
    let testing::Input::Line(line) = input else {
        // A request to close is ignored under a dialog, so the end waits.
        if under_dialog {
            testing::put_back(input);
            return false;
        }
        close();
        return true;
    };
    match testing::parse(&line) {
        // The dialogs and tool windows are read with the app state free.
        Ok(testing::Verb::Layout) => {
            testing::reply(&testing::add_panels(with_app(|a| a.layout_line()).unwrap_or_default()));
        }
        Ok(testing::Verb::State) => testing::reply(&with_app(|a| a.state_line()).unwrap_or_default()),
        Ok(testing::Verb::Files(line)) => match files::test_command(line) {
            // It would open over the dialog, or change the picture under it.
            Some(Some(_)) if under_dialog => testing::reply("error dialog"),
            Some(command) => {
                // Before the command, which may end the program.
                testing::reply("ok");
                if let Some(c) = command {
                    run_command(c);
                }
            }
            None => testing::reply("error unknown"),
        },
        Err(why) => testing::reply(why),
    }
    true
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
#[cfg_attr(test, expect(dead_code, reason = "tests stand in for it, in files::host"))]
pub(crate) fn document_replaced() {
    leave_bitmap();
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
        a.title = files::title();
        window::set_title(&a.title);
        a.damage_caption();
    });
}

/// Repaints the status bar if what it shows changed, as when a file
/// operation starts or ends. A stroke held when one starts is dropped: it
/// must not go on into the picture being read or written.
pub(crate) fn refresh_status() {
    with_app(|a| {
        if files::busy() && matches!(a.hold, Some(Hold::Canvas(_))) {
            a.lose_hold();
        }
        a.refresh_status();
    });
}

/// Extras > Themes' choice.
pub(crate) fn theme() -> ThemeId {
    with_app(|a| a.theme).unwrap_or(ThemeId::ClassicLight)
}

/// What View shows.
pub(crate) fn parts() -> Parts {
    with_app(|a| a.parts).unwrap_or_default()
}

/// Shows or hides parts of the window and lays it out again.
pub(crate) fn set_parts(p: Parts) {
    let was = with_app(|a| {
        let was = a.parts.fullscreen;
        a.parts = p;
        a.layout_parts();
        was
    });
    if was.is_some_and(|was| was != p.fullscreen) {
        window::set_fullscreen(p.fullscreen);
    }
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
    if files::has_no_file() {
        editor_do(|ed, _| ed.recolor_blank(old, new).1);
    }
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

/// Runs a menu command, from the menu bar, a shortcut or a button.
pub(crate) fn run_command(c: Command) {
    leave_bitmap();
    close_menus();
    if files::busy() && !files::allowed_while_busy(c) {
        return;
    }
    match c {
        Command::New | Command::Open | Command::Save | Command::SaveAs | Command::Recent(_) | Command::Exit => {
            file_command(c)
        }
        Command::Undo => editor_do(|ed, _| ed.undo()),
        Command::Repeat => editor_do(|ed, _| ed.redo()),
        Command::ClearSelection => editor_do(|ed, _| ed.clear_selection()),
        Command::SelectAll => editor_do(|ed, _| ed.select_all()),
        Command::ToolBox => set_parts(Parts { tool_box: !parts().tool_box, ..parts() }),
        Command::ColorBox => set_parts(Parts { color_box: !parts().color_box, ..parts() }),
        Command::ColorBoxInToolBox if parts().color_box => {
            set_parts(Parts { color_box_in_tool_box: !parts().color_box_in_tool_box, ..parts() })
        }
        Command::ColorBoxInToolBox => {}
        Command::StatusBar => set_parts(Parts { status_bar: !parts().status_bar, ..parts() }),
        Command::ZoomNormal => set_zoom(100),
        Command::ZoomLarge => set_zoom(400),
        Command::ZoomIn => zoom_step(1),
        Command::ZoomOut => zoom_step(-1),
        Command::History => toolwin::show_history(),
        Command::TextToolbar => set_parts(Parts { text_toolbar: !parts().text_toolbar, ..parts() }),
        Command::ShowThumbnail => set_parts(Parts { thumbnail: !parts().thumbnail, ..parts() }),
        Command::ZoomToWindow => {
            with_app(|a| {
                fit(&mut a.view, &a.scroll);
                a.zoomed();
            });
            compress_history();
        }
        Command::ShowGrid => {
            with_app(|a| {
                a.view.grid = !a.view.grid;
                a.view_changed();
            });
        }
        Command::InvertColors => editor_do(|ed, _| ed.invert_colors()),
        Command::ClearImage => editor_do(|ed, _| ed.clear_image()),
        Command::DrawOpaque => editor_do(|ed, _| {
            let o = ed.options();
            ed.set_options(Options { draw_opaque: !o.draw_opaque, ..o })
        }),
        Command::BlendTransparency => editor_do(|ed, _| {
            let o = ed.options();
            ed.set_options(Options { blend: !o.blend, ..o })
        }),
        Command::Theme(t) => set_theme(t),
        Command::ThemeBlank => {
            let old = blank_color(theme(), theme_blank());
            with_app(|a| a.theme_blank = !a.theme_blank);
            blank_changed(old);
        }
        Command::RotateLeft => editor_do(|ed, _| ed.flip_rotate(FlipRotate::Rotate(Turn::Ccw90))),
        Command::RotateRight => editor_do(|ed, _| ed.flip_rotate(FlipRotate::Rotate(Turn::Cw90))),
        Command::ViewBitmap => view_bitmap(),
        Command::Fullscreen => set_parts(Parts { fullscreen: !parts().fullscreen, ..parts() }),
        Command::ZoomCustom
        | Command::FlipRotate
        | Command::StretchSkew
        | Command::Attributes
        | Command::EditColors
        | Command::About => dialog_command(c),
        // Not there yet. Milestone 5: the clipboard, Copy To, Paste From, Get
        // and Save Colors.
        Command::Cut
        | Command::Copy
        | Command::Paste
        | Command::CopyTo
        | Command::PasteFrom
        | Command::GetColors
        | Command::SaveColors => {}
    }
}

/// New, Open, Save, Save As, the recent files and Exit. Called without the
/// app state, which `files` borrows back and its windows run under.
fn file_command(command: Command) {
    if command == Command::Exit {
        return close();
    }
    // As the Win32 program's windows took the capture, and the stroke with it.
    with_app(App::lose_hold);
    match command {
        Command::New => files::new_document(),
        Command::Open => files::open(),
        Command::Save => {
            files::save();
        }
        Command::SaveAs => {
            files::save_as();
        }
        Command::Recent(i) => files::open_recent(i),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use paint_core::{Button, Document, Mods, Pointer};

    use super::*;
    use crate::sys::{VK_NEXT, VK_TAB};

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
        assert_eq!(Timers { tick: at(30), scroll: at(10), menu: None, files: at(20) }.earliest(), at(10));
        assert_eq!(Timers { files: at(1000), ..Timers::default() }.earliest(), at(1000));
        assert_eq!(Timers { tick: at(5), files: at(20), scroll: None, menu: None }.earliest(), at(5));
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

    const L: MouseButton = MouseButton::Left;
    const R: MouseButton = MouseButton::Right;
    const M: MouseButton = MouseButton::Middle;

    /// An app in a 640 x 480 window at scale 1, the 100 x 80 picture at
    /// `zoom`.
    fn shown(zoom: u32) -> App {
        let mut a = app();
        a.resize(640, 480, 1.0, false);
        a.view.zoom_pct = zoom;
        a.zoomed();
        a
    }

    /// The window pixel of the middle of image pixel `(x, y)`.
    fn at(a: &App, x: i32, y: i32) -> (i32, i32) {
        let s = a.view.image_rect_on_screen(Rect::new(x, y, 1, 1));
        (s.x + s.w / 2 + a.rects.view.left, s.y + s.h / 2 + a.rects.view.top)
    }

    /// The window pixel of the middle of a rectangle of the layout.
    fn chrome_at(a: &App, r: RECT) -> (i32, i32) {
        ((r.left + r.right) / 2 + a.rects.main.left, (r.top + r.bottom) / 2 + a.rects.main.top)
    }

    fn button(a: &mut App, button: MouseButton, (x, y): (i32, i32), down: bool) {
        a.input(&Event::Button { button, down, clicks: 1, x, y, mods: Mods::default(), time: Duration::ZERO });
    }

    fn move_to(a: &mut App, (x, y): (i32, i32), held: Option<MouseButton>) {
        let buttons = Held { left: held == Some(L), middle: held == Some(M), right: held == Some(R) };
        a.input(&Event::Move { x, y, buttons, mods: Mods::default(), time: Duration::ZERO });
    }

    fn press_key(a: &mut App, vk: VIRTUAL_KEY, down: bool) -> Option<Command> {
        a.input(&Event::Key { vk, down, repeat: false, mods: Mods::default() })
    }

    fn roll(a: &mut App, dy: f32, (x, y): (i32, i32), ctrl: bool) {
        a.input(&Event::Wheel { dx: 0.0, dy, x, y, mods: Mods { ctrl, ..Default::default() } });
    }

    /// The picture's pixels that are not white.
    fn ink(a: &App) -> Vec<(i32, i32)> {
        let all = (0..a.view.image_h).flat_map(|y| (0..a.view.image_w).map(move |x| (x, y)));
        all.filter(|&(x, y)| a.editor.doc().get(x, y) != Some(0xFFFF_FFFF)).collect()
    }

    #[test]
    fn a_drag_begun_on_the_canvas_keeps_the_canvas_outside_it() {
        let mut a = shown(100);
        let tool = chrome_at(&a, a.layout.tool(3));
        let (from, to) = (at(&a, 10, 10), at(&a, 30, 10));
        // All in one batch, with the move that came before the press, whose
        // buttons are still empty.
        move_to(&mut a, from, None);
        button(&mut a, L, from, true);
        move_to(&mut a, tool, Some(L));
        assert_eq!((a.hold, a.hover_button), (Some(Hold::Canvas(L)), None));
        a.input(&Event::Leave);
        assert!(a.over_view);
        move_to(&mut a, to, Some(L));
        button(&mut a, L, tool, false);
        assert_eq!(a.hold, None);
        assert_eq!(a.editor.tool(), ToolId::Pencil);
        assert!(ink(&a).contains(&(10, 10)) && ink(&a).contains(&(30, 10)), "{:?}", ink(&a));
        // Released off the view: the view was left, the tool is described.
        assert_eq!((a.over_view, a.cursor, a.hover_button), (false, None, Some(3)));
    }

    #[test]
    fn a_second_button_or_a_lost_release_cancels_a_stroke() {
        let mut a = shown(100);
        let (from, to) = (at(&a, 10, 10), at(&a, 30, 10));
        button(&mut a, L, from, true);
        move_to(&mut a, to, Some(L));
        button(&mut a, R, to, true);
        assert_eq!((a.hold, ink(&a)), (None, vec![]));
        button(&mut a, R, to, false);
        button(&mut a, L, to, false);
        assert_eq!(ink(&a), []);

        button(&mut a, L, from, true);
        move_to(&mut a, to, None);
        assert_eq!((a.hold, ink(&a)), (None, vec![]));
    }

    #[test]
    fn a_lost_focus_ends_a_stroke() {
        let mut a = shown(100);
        let from = at(&a, 10, 10);
        press_key(&mut a, VK_SPACE, true);
        press_key(&mut a, VK_SPACE, false);
        button(&mut a, L, from, true);
        press_key(&mut a, VK_SPACE, true);
        assert!(!ink(&a).is_empty());
        a.input(&Event::Focus(false));
        assert_eq!((a.hold, a.space, ink(&a)), (None, false, vec![]));
    }

    #[test]
    fn a_press_on_a_scroll_bar_arrow_repeats() {
        let mut a = shown(800);
        let area = a.rects.area;
        let bar = a.scroll.bars(&a.view, 1)[0].expect("a horizontal bar");
        let arrow = (area.left + bar.rect.right - 8, area.top + bar.rect.top + 8);
        button(&mut a, L, arrow, true);
        let first = a.view.scroll_x;
        assert!(first > 0 && a.hold == Some(Hold::Scroll));
        a.run_timers(Instant::now() + Duration::from_secs(1));
        assert_eq!(a.view.scroll_x, 2 * first);
        button(&mut a, L, arrow, false);
        assert_eq!((a.hold, a.timers.scroll), (None, None));
        a.run_timers(Instant::now() + Duration::from_secs(2));
        assert_eq!(a.view.scroll_x, 2 * first);
    }

    #[test]
    fn ctrl_and_the_wheel_zoom_about_the_pointer() {
        let mut a = shown(800);
        a.scroll_by(100, 100);
        let spot = at(&a, 40, 30);
        roll(&mut a, 1.0, spot, true);
        assert!(a.view.zoom_pct > 800);
        let view = a.rects.view;
        assert_eq!(a.view.screen_to_image(spot.0 - view.left, spot.1 - view.top), (40, 30));
    }

    #[test]
    fn parts_of_a_notch_add_up_until_the_wheel_turns() {
        let mut a = shown(800);
        a.scroll_by(100, 100);
        let spot = at(&a, 40, 30);
        roll(&mut a, 0.5, spot, true);
        assert_eq!(a.view.zoom_pct, 800);
        roll(&mut a, 0.5, spot, true);
        let zoomed = a.view.zoom_pct;
        assert!(zoomed > 800);
        roll(&mut a, 0.75, spot, true);
        roll(&mut a, -0.5, spot, true);
        roll(&mut a, -0.5, spot, true);
        assert!(a.view.zoom_pct < zoomed, "the rest of the other direction was kept");

        // Three quarters of a pixel.
        let part = 1.0 / 128.0;
        let y = a.view.scroll_y;
        roll(&mut a, -part, spot, false);
        roll(&mut a, part, spot, false);
        assert_eq!(a.view.scroll_y, y);
        roll(&mut a, part, spot, false);
        assert_eq!(a.view.scroll_y, y - 1);
    }

    #[test]
    fn space_and_the_middle_button_pan() {
        let mut a = shown(800);
        let from = at(&a, 20, 20);
        let to = (from.0 - 30, from.1 - 20);
        for (with, space) in [(L, true), (M, false)] {
            let before = (a.view.scroll_x, a.view.scroll_y);
            move_to(&mut a, from, None);
            if space {
                press_key(&mut a, VK_SPACE, true);
                assert_eq!(a.wanted_pointer().0, Shape::Pan);
            }
            button(&mut a, with, from, true);
            move_to(&mut a, to, Some(with));
            assert_eq!(a.wanted_pointer().0, Shape::Pan);
            button(&mut a, with, to, false);
            press_key(&mut a, VK_SPACE, false);
            assert_eq!((a.view.scroll_x, a.view.scroll_y), (before.0 + 30, before.1 + 20));
            assert_eq!((a.hold, ink(&a)), (None, vec![]));
        }
    }

    #[test]
    fn the_pointer_takes_the_shape_of_where_it_is() {
        let mut a = shown(100);
        let on = at(&a, 10, 10);
        move_to(&mut a, on, None);
        assert_eq!(a.wanted_pointer().0, Shape::Tool(Cursor::Pencil));
        let off = chrome_at(&a, a.layout.tool(3));
        move_to(&mut a, off, None);
        assert_eq!(a.wanted_pointer().0, Shape::Tool(Cursor::Arrow));
    }

    #[test]
    fn a_held_slider_follows_the_pointer_anywhere() {
        let mut a = shown(100);
        let bar = chrome_at(&a, a.layout.alpha_bar(0));
        button(&mut a, L, bar, true);
        move_to(&mut a, (0, 5000), Some(L));
        assert_eq!(a.editor.colors().primary.alpha(), 0);
        move_to(&mut a, (5000, 0), Some(L));
        assert_eq!(a.editor.colors().primary.alpha(), 255);
        button(&mut a, L, (0, 0), false);
        assert_eq!(a.hold, None);
    }

    #[test]
    fn a_plus_typed_in_a_text_box_arrives_once() {
        // The picture after a text box takes `events` and is put down.
        let typed = |events: &dyn Fn(&mut App)| {
            let mut a = shown(100);
            let _ = a.editor.select_tool(ToolId::Text);
            let (from, to) = (at(&a, 5, 5), at(&a, 90, 70));
            button(&mut a, L, from, true);
            move_to(&mut a, to, Some(L));
            button(&mut a, L, to, false);
            assert!(a.wanted_text_input().is_some());
            events(&mut a);
            let _ = a.editor.commit_pending();
            assert_eq!((a.wanted_text_input(), a.view.zoom_pct), (None, 100));
            ink(&a)
        };
        let once = typed(&|a| a.typed("+"));
        let keys = typed(&|a| {
            assert_eq!(press_key(a, VK_ADD, true), None);
            a.input(&Event::Text("+".to_string()));
        });
        assert!(!once.is_empty());
        assert_eq!(keys, once);
        assert_eq!(press_key(&mut shown(100), VK_ADD, true), Some(Command::ZoomIn));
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

    /// A data folder of a test's own, which goes when dropped.
    struct Folder(std::path::PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("paintSimple-ui-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    /// Starts `files` in `dir`; with `file`, it is busy reading it until the
    /// test runs the jobs.
    fn start_files(dir: &Folder, file: Option<&str>) {
        let mut args = app().args;
        args.data_dir = Some(dir.0.clone());
        args.file = file.map(|f| dir.0.join(f));
        files::start(&args);
    }

    fn put(a: App) {
        APP.with(|cell| *cell.borrow_mut() = Some(a));
    }

    #[test]
    fn a_busy_program_takes_no_stroke_key_or_text_but_zooms_and_pans() {
        let dir = folder("busy");
        let mut a = shown(100);
        let r = a.editor.select_tool(ToolId::Text);
        a.apply(&r);
        let (from, to) = (at(&a, 10, 10), at(&a, 70, 50));
        button(&mut a, MouseButton::Left, from, true);
        move_to(&mut a, to, Some(MouseButton::Left));
        button(&mut a, MouseButton::Left, to, false);
        assert!(a.editor.has_text_box());
        start_files(&dir, Some("a.png"));
        assert!(files::busy());
        assert_eq!(a.wanted_pointer().0, Shape::Busy);
        assert!(a.chrome_state().message.starts_with("Opening a.png"));
        press_key(&mut a, VK_ESCAPE, true);
        assert!(a.editor.has_text_box(), "Escape reached the editor");
        a.typed("W");
        let _ = a.editor.commit_pending();
        assert!(ink(&a).is_empty(), "text was typed");
        let r = a.editor.select_tool(ToolId::Pencil);
        a.apply(&r);
        button(&mut a, MouseButton::Left, from, true);
        assert_eq!(a.hold, None);
        button(&mut a, MouseButton::Left, from, false);
        assert!(ink(&a).is_empty(), "a stroke began");
        press_key(&mut a, VK_SPACE, true);
        button(&mut a, MouseButton::Left, from, true);
        assert!(matches!(a.hold, Some(Hold::Pan(..))));
        button(&mut a, MouseButton::Left, from, false);
        roll(&mut a, 1.0, from, true);
        assert!(a.view.zoom_pct > 100);
    }

    /// A key with the modifiers `mods`, down then up; the command either
    /// chose.
    fn tap(a: &mut App, vk: VIRTUAL_KEY, mods: Mods) -> Option<Command> {
        let mut send = |down| a.input(&Event::Key { vk, down, repeat: false, mods });
        let (down, up) = (send(true), send(false));
        down.or(up)
    }

    /// A left button event at `at`, and the command it chose.
    fn left(a: &mut App, (x, y): (i32, i32), down: bool) -> Option<Command> {
        let (mods, time) = (Mods::default(), Duration::ZERO);
        a.input(&Event::Button { button: L, down, clicks: 1, x, y, mods, time })
    }

    fn title(a: &App, i: usize) -> (i32, i32) {
        chrome_at(a, a.menus.title_box(i))
    }

    /// The window pixel of item `label` of the open menu at `level`.
    fn item(a: &App, level: usize, label: &str) -> (i32, i32) {
        let (_, popups) = a.menu_places();
        let row = popups[level].iter().find(|r| r.label == label).unwrap_or_else(|| panic!("{label}"));
        chrome_at(a, row.rect)
    }

    // ---- With the tool windows, through the loop's own `input`.

    /// What the loop's flush does of the tool windows, then paints.
    fn settle() {
        toolwin::sync();
        let changed = panel::render_tools(false);
        with_app(|a| {
            changed.into_iter().for_each(|r| a.damage(r));
            a.paint();
        });
    }

    fn send(e: Event) {
        input(&e);
        settle();
    }

    fn press((x, y): (i32, i32), down: bool) {
        let mods = Mods::default();
        send(Event::Button { button: L, down, clicks: 1, x, y, mods, time: Duration::ZERO });
    }

    fn drag_to((x, y): (i32, i32)) {
        let buttons = Held { left: true, ..Default::default() };
        send(Event::Move { x, y, buttons, mods: Mods::default(), time: Duration::ZERO });
    }

    fn type_key(vk: VIRTUAL_KEY) {
        for down in [true, false] {
            send(Event::Key { vk, down, repeat: false, mods: Mods::default() });
        }
    }

    /// Control `id` of the tool window `key`, in window pixels.
    fn control(key: &str, id: u32) -> RECT {
        let tool = panel::tool_rect(key).expect("the tool window is open");
        let r = panel::with_tool_form(key, |f| f.rect(f.index(id).unwrap())).unwrap();
        offset(r, tool.left, tool.top)
    }

    const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false };

    fn pixel(a: &App, (x, y): (i32, i32)) -> u32 {
        a.screen[(y * a.size.0 + x) as usize]
    }

    #[test]
    fn a_press_on_a_tool_window_draws_nothing_and_a_stroke_passes_over_it() {
        // At 800% the picture covers the view, and the thumbnail lies over it.
        let mut a = shown(800);
        a.parts.thumbnail = true;
        put(a);
        settle();
        let r = panel::tool_rect("thumbnail").unwrap();
        let inside = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        press(inside, true);
        drag_to((inside.0 + 9, inside.1 + 9));
        press((inside.0 + 9, inside.1 + 9), false);
        with_app(|a| assert_eq!((ink(a), a.hold), (Vec::new(), None)));

        // From left of the window, across it: the canvas keeps the stroke.
        // The window's frame, in its face colour, over the white picture.
        let border = (r.left + 3, inside.1);
        press((r.left - 20, inside.1), true);
        drag_to(inside);
        with_app(|a| {
            let p = a.pointer(inside, Mods::default(), Duration::ZERO);
            assert_eq!(a.editor.doc().get(p.x, p.y), Some(0xFF00_0000), "the stroke goes on under the window");
            assert_eq!(a.wanted_pointer().0, Shape::Tool(a.editor.cursor()));
        });
        // The damage under the window is painted, and the window over it.
        assert_eq!(
            with_app(|a| pixel(a, border)),
            with_app(|a| {
                a.damage_all();
                a.paint();
                pixel(a, border)
            })
        );
        let face = with_app(|a| a.theme.theme().face);
        assert_eq!(with_app(|a| pixel(a, border)), face);
        press(inside, false);
        // Once the button is up the canvas's pointer and position are gone.
        with_app(|a| {
            assert_eq!((a.over_view, a.cursor, a.wanted_pointer().0), (false, None, Shape::Tool(Cursor::Arrow)))
        });
    }

    /// A text box on the canvas and the Fonts toolbar over it.
    fn typing() {
        let mut a = shown(100);
        let _ = a.editor.select_tool(ToolId::Text);
        let (from, to) = (at(&a, 5, 5), at(&a, 90, 70));
        put(a);
        press(from, true);
        drag_to(to);
        press(to, false);
        assert!(panel::tool("fonts"));
    }

    /// The picture after the text box is put down.
    fn put_down() -> Vec<(i32, i32)> {
        with_app(|a| {
            let _ = a.editor.commit_pending();
            ink(a)
        })
        .unwrap()
    }

    const SIZE_FIELD: u32 = 2;

    fn press_size_field() {
        let r = control("fonts", SIZE_FIELD);
        let at = (r.left + 6, (r.top + r.bottom) / 2);
        press(at, true);
        press(at, false);
    }

    #[test]
    fn typing_in_the_size_box_does_not_reach_the_text_box() {
        typing();
        press_size_field();
        send(Event::Text("7".to_string()));
        assert_eq!(panel::with_tool_form("fonts", |f| f.text(SIZE_FIELD).contains('7')), Some(true));
        assert_eq!(put_down(), Vec::new());

        typing();
        press_size_field();
        type_key(VK_ESCAPE);
        assert!(panel::tool_caret().is_none(), "Esc gives the keyboard back");
        assert!(panel::tool("fonts"), "and leaves the text box open");
        send(Event::Text("x".to_string()));
        assert!(!put_down().is_empty());
    }

    #[test]
    fn the_font_chosen_in_the_toolbar_is_the_editor_s() {
        typing();
        let r = control("fonts", 3);
        let bold = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        press(bold, true);
        press(bold, false);
        press_size_field();
        // The field's text is replaced: it is selected whole.
        send(Event::Key { vk: VIRTUAL_KEY(u16::from(b'A')), down: true, repeat: false, mods: CTRL });
        send(Event::Text("24".to_string()));
        type_key(VK_RETURN);
        let font = with_app(|a| a.editor.font().clone()).unwrap();
        assert_eq!((font.bold, font.size_pt), (true, 24));
        assert!(panel::tool_caret().is_none(), "Enter gives the keyboard back");
    }

    #[test]
    fn the_menus_and_the_program_s_shortcuts_go_on_with_a_field_focused() {
        typing();
        press_size_field();
        let chord = |vk, mods| send(Event::Key { vk, down: true, repeat: false, mods });
        // Ctrl+Z is the field's own: the text box stays.
        chord(VIRTUAL_KEY(u16::from(b'Z')), CTRL);
        assert!(panel::tool("fonts") && panel::tool_caret().is_some());
        // Ctrl+PageDown, which the field has no use for, zooms to 400%.
        chord(VK_NEXT, CTRL);
        assert_eq!(with_app(|a| a.view.zoom_pct), Some(400));
        type_key(VK_F10);
        assert_eq!(with_app(|a| a.menus.active), Some(true));
        type_key(VK_F10);
        type_key(VK_MENU);
        assert_eq!(with_app(|a| a.menus.active), Some(true));
    }

    const ALT: Mods = Mods { alt: true, ctrl: false, shift: false };

    #[test]
    fn an_alt_tap_gives_the_bar_the_focus_and_a_second_takes_it_away() {
        let mut a = shown(100);
        tap(&mut a, VK_MENU, ALT);
        assert!(a.menus.active && a.menus.popups.is_empty());
        tap(&mut a, VK_MENU, ALT);
        assert!(!a.menus.active);
        tap(&mut a, VK_F10, Mods::default());
        assert!(a.menus.active);
        tap(&mut a, VK_F10, Mods::default());
        assert!(!a.menus.active);

        // Nothing may come between Alt's press and its release.
        let spot = at(&a, 10, 10);
        let down = Event::Key { vk: VK_MENU, down: true, repeat: false, mods: ALT };
        let up = Event::Key { vk: VK_MENU, down: false, repeat: false, mods: Mods::default() };
        let between = [
            Event::Key { vk: VK_TAB, down: true, repeat: false, mods: ALT },
            Event::Button { button: R, down: false, clicks: 1, x: 0, y: 0, mods: ALT, time: Duration::ZERO },
            Event::Wheel { dx: 0.0, dy: 1.0, x: spot.0, y: spot.1, mods: ALT },
            Event::Focus(false),
        ];
        for e in between {
            a.input(&down);
            a.input(&e);
            a.input(&up);
            assert!(!a.menus.active, "{e:?}");
        }
        // AltGr on Windows is Ctrl and the right Alt; Shift makes a chord too.
        for mods in [Mods { ctrl: true, ..ALT }, Mods { shift: true, ..ALT }] {
            tap(&mut a, VK_MENU, mods);
            assert!(!a.menus.active, "{mods:?}");
        }
        // A repeat of Alt itself is nothing between.
        a.input(&down);
        a.input(&Event::Key { vk: VK_MENU, down: true, repeat: true, mods: ALT });
        a.input(&up);
        assert!(a.menus.active);
    }

    #[test]
    fn alt_with_a_title_s_letter_opens_its_menu_and_a_letter_runs_an_item() {
        let mut a = shown(100);
        assert_eq!(tap(&mut a, VIRTUAL_KEY(u16::from(b'F')), ALT), None);
        assert_eq!(a.menus.popups.len(), 1);
        assert_eq!(a.chrome_state().message, "Creates new image.");
        // Its characters are not typed, and its keys are not shortcuts.
        assert_eq!(tap(&mut a, VK_F4, Mods::default()), None);
        assert_eq!(tap(&mut a, VIRTUAL_KEY(u16::from(b'N')), Mods::default()), Some(Command::New));
        assert!(!a.menus.active);
    }

    #[test]
    fn a_drag_from_a_title_runs_the_item_under_the_release() {
        let mut a = shown(100);
        let view = title(&a, 2);
        assert_eq!(left(&mut a, view, true), None);
        let zoom = item(&a, 0, "Zoom");
        move_to(&mut a, zoom, Some(L));
        a.run_timers(Instant::now() + SUBMENU_DELAY);
        let large = item(&a, 1, "Large Size");
        move_to(&mut a, large, Some(L));
        assert_eq!(left(&mut a, large, false), Some(Command::ZoomLarge));
        assert!(!a.menus.active && a.timers.menu.is_none());
    }

    #[test]
    fn a_click_off_the_menus_closes_them_and_does_nothing_more() {
        let mut a = shown(100);
        let (file, spot) = (title(&a, 0), at(&a, 10, 10));
        left(&mut a, file, true);
        left(&mut a, file, false);
        assert!(a.menus.active);
        left(&mut a, spot, true);
        assert!(!a.menus.active && a.hold.is_none());
        assert_eq!(a.menu_press, Some(L));
        left(&mut a, spot, false);
        assert_eq!((a.menu_press, ink(&a)), (None, vec![]));
    }

    #[test]
    fn no_menu_opens_during_a_stroke() {
        let mut a = shown(100);
        let spot = at(&a, 10, 10);
        left(&mut a, spot, true);
        tap(&mut a, VK_MENU, ALT);
        tap(&mut a, VK_F10, Mods::default());
        tap(&mut a, VIRTUAL_KEY(u16::from(b'F')), ALT);
        let file = title(&a, 0);
        move_to(&mut a, file, Some(L));
        button(&mut a, R, file, true);
        assert!(!a.menus.active);
    }

    #[test]
    fn the_clipboard_and_colour_file_items_are_greyed() {
        let mut a = shown(100);
        let r = a.editor.select_all();
        a.apply(&r);
        for (title, greyed) in [
            ('E', &["Cut", "Copy", "Paste", "Copy To...", "Paste From..."][..]),
            ('C', &["Get Colors...", "Save Colors..."]),
        ] {
            tap(&mut a, VIRTUAL_KEY(title as u16), ALT);
            let (_, popups) = a.menu_places();
            for label in greyed {
                let row = popups[0].iter().find(|r| r.label == *label).expect(label);
                assert!(!row.enabled, "{label}");
            }
            assert!(popups[0].iter().any(|r| r.enabled));
            a.close_menus();
        }
    }

    #[test]
    fn a_lost_focus_closes_the_menus() {
        let mut a = shown(100);
        tap(&mut a, VIRTUAL_KEY(u16::from(b'F')), ALT);
        a.input(&Event::Focus(false));
        assert!(!a.menus.active && a.menus.popups.is_empty());
    }

    #[test]
    fn a_stroke_held_when_a_file_operation_starts_is_dropped() {
        let dir = folder("held");
        put(shown(100));
        with_app(|a| {
            let from = at(a, 10, 10);
            button(a, MouseButton::Left, from, true);
            assert!(!ink(a).is_empty());
        });
        start_files(&dir, Some("a.png"));
        refresh_status();
        with_app(|a| assert!(a.hold.is_none() && ink(a).is_empty()));
    }

    #[test]
    fn alt_and_f4_ask_to_exit_and_closing_drops_a_held_stroke() {
        let mut a = shown(100);
        let alt = Mods { alt: true, ..Mods::default() };
        assert_eq!(a.key(VK_F4, true, alt), Some(Command::Exit));
        assert_eq!(a.key(VK_F4, true, Mods::default()), Some(Command::Repeat));
        let from = at(&a, 10, 10);
        button(&mut a, MouseButton::Left, from, true);
        put(a);
        close();
        with_app(|a| assert!(a.hold.is_none() && ink(a).is_empty()));
    }

    #[test]
    fn no_borrow_of_the_app_is_held_around_a_system_window() {
        use crate::files::host;
        let dir = folder("borrow");
        // A recovery copy that an earlier run left.
        let image = paint_core::editor::Pixels { width: 1, height: 1, pixels: vec![0] };
        let meta = crate::recovery::Meta { path: None, transparent: false };
        let left = crate::paths::recovery_dir(Some(&dir.0)).unwrap();
        drop(crate::recovery::write(&left, "r1-1", &image, &meta, None));
        start_files(&dir, None);
        let boxes = std::rc::Rc::new(Cell::new(0));
        let count = boxes.clone();
        host::MESSAGE_BOX.set(Some(std::rc::Rc::new(move |_: &str, _: &[&str]| {
            assert!(APP.with(|a| a.try_borrow_mut().is_ok()), "a system window under a borrow of the app");
            count.set(count.get() + 1);
            // Cancel.
            2
        })));
        put(shown(100));
        // Unsaved changes, in the editor `files` sees in tests.
        host::editor_do(|ed, _| {
            let image = paint_core::editor::Pixels { width: 8, height: 8, pixels: vec![0; 64] };
            ed.show_saved(image, "Draw")
        });
        run_command(Command::Exit);
        event(Event::Close);
        run_command(Command::New);
        assert_eq!(boxes.get(), 3);
        files::window_started();
        let end = Instant::now() + Duration::from_secs(10);
        while boxes.get() == 3 {
            assert!(Instant::now() < end, "no offer");
            jobs::run_finished();
            with_app(|a| a.timers.files = Some(Instant::now()));
            run_timers(Instant::now());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn each_rectangle_of_the_layout_line_is_what_it_names() {
        let mut a = shown(800);
        let r = a.editor.select_tool(ToolId::Brush);
        a.apply(&r);
        let line = a.layout_line();
        // The rectangles of `"name":` in the line, a list's or the one.
        let rects = |name: &str| -> Vec<[i32; 4]> {
            let from = line.split_once(&format!("\"{name}\":")).expect(name).1;
            let end = if from.starts_with("[[") { from.find("]]").unwrap() } else { from.find(']').unwrap() };
            let numbers: Vec<i32> =
                from[..end].split(['[', ']', ',']).filter(|n| !n.is_empty()).map(|n| n.parse().unwrap()).collect();
            numbers.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect()
        };
        let hit = |[x, y, w, h]: [i32; 4]| a.chrome_hit((x + w / 2, y + h / 2));
        for (i, r) in rects("tools").into_iter().enumerate() {
            assert_eq!(hit(r), Hit::Tool(i));
        }
        for (i, r) in rects("swatches").into_iter().enumerate() {
            assert_eq!(hit(r), Hit::Swatch(i));
        }
        for (i, r) in rects("alpha").into_iter().enumerate() {
            assert_eq!(hit(r), Hit::Alpha(i));
        }
        assert_eq!((rects("tools").len(), rects("swatches").len()), (16, chrome::SWATCHES));
        let options = rects("options");
        assert!(!options.is_empty());
        for (i, r) in options.into_iter().enumerate() {
            assert_eq!(hit(r), Hit::Option(i));
        }
        assert_eq!(hit(rects("fit")[0]), Hit::Fit);
        assert_eq!(hit(rects("normal")[0]), Hit::NormalSize);
        assert_eq!(hit(rects("colors")[0]), Hit::Colors);
        // At 800%, the middle of the first pixel is 4 past the picture's
        // corner.
        let [x, y, w, h] = rects("canvas")[0];
        assert_eq!((x + 4, y + 4), at(&a, 0, 0));
        assert_eq!((w, h), (100 * 8, 80 * 8));
        // Zoomed in, both scroll bars show.
        assert!(line.contains("\"hscroll\":{\"less\":[") && line.contains("\"vscroll\":{\"less\":["));
    }

    /// A press and release on swatch `i`, the system's `clicks`th in a row.
    fn swatch(a: &mut App, i: usize, mouse: MouseButton, clicks: u8, ctrl: bool) -> Option<(usize, ColorSlot)> {
        let (x, y) = chrome_at(a, a.layout.swatch(i));
        let mods = Mods { ctrl, ..Default::default() };
        for down in [true, false] {
            a.input(&Event::Button { button: mouse, down, clicks, x, y, mods, time: Duration::ZERO });
        }
        a.edit_swatch.take()
    }

    #[test]
    fn a_swatch_s_double_click_asks_for_that_slot() {
        let mut a = shown(100);
        for (mouse, ctrl, slot) in [
            (MouseButton::Left, false, ColorSlot::Primary),
            (MouseButton::Right, false, ColorSlot::Secondary),
            (MouseButton::Left, true, ColorSlot::Ternary),
        ] {
            assert_eq!(swatch(&mut a, 3, mouse, 1, ctrl), None);
            assert_eq!(swatch(&mut a, 3, mouse, 2, ctrl), Some((3, slot)));
            // The third click is a first one again, the fourth a double.
            assert_eq!(swatch(&mut a, 3, mouse, 3, ctrl), None);
            assert_eq!(swatch(&mut a, 3, mouse, 4, ctrl), Some((3, slot)));
        }
    }

    #[test]
    fn two_swatches_or_two_buttons_ask_for_nothing() {
        let mut a = shown(100);
        // The system counts a neighbouring swatch as the same place.
        assert_eq!(swatch(&mut a, 3, MouseButton::Left, 1, false), None);
        assert_eq!(swatch(&mut a, 4, MouseButton::Left, 2, false), None);
        assert_eq!(swatch(&mut a, 3, MouseButton::Left, 3, false), None);
        assert_eq!(swatch(&mut a, 3, MouseButton::Right, 2, false), None);
    }

    #[test]
    fn fullscreen_image_takes_all_input_from_the_editor_and_the_tool_windows() {
        let mut a = shown(800);
        a.parts.thumbnail = true;
        put(a);
        settle();
        let r = panel::tool_rect("thumbnail").unwrap();
        let inside = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let before = with_app(|a| {
            a.damage_all();
            a.paint();
            a.screen.clone()
        })
        .unwrap();
        // A test's `layout` tells of it, beside the tool box's own `tools`.
        let line = testing::add_panels(with_app(|a| a.layout_line()).unwrap());
        assert_eq!(line.matches("\"tools\":").count(), 1);
        assert!(line.contains("\"toolwindows\":[{\"key\":\"thumbnail\""), "{line}");
        view_bitmap();
        settle();
        with_app(|a| {
            assert_ne!(a.screen, before);
            assert_eq!(a.wanted_text_input(), None);
            // Only the desktop colour is where the tool window was.
            assert_eq!(pixel(a, inside), a.theme.theme().background);
        });
        // A stroke's press and drag on the canvas and on the tool window.
        press((300, 200), true);
        drag_to(inside);
        with_app(|a| assert!(a.hold.is_none() && ink(a).is_empty()));
        press(inside, false);
        with_app(|a| assert!(a.bitmap.is_none(), "the click leaves it"));
        settle();
        with_app(|a| assert_eq!(a.screen, before, "the tool window is back"));
        view_bitmap();
        type_key(VK_TAB);
        with_app(|a| assert!(a.bitmap.is_none(), "a key leaves it"));
    }

    #[test]
    fn text_input_is_on_while_the_text_tool_drags_a_box_out() {
        let mut a = shown(100);
        let _ = a.editor.select_tool(ToolId::Text);
        let (from, to) = (at(&a, 5, 5), at(&a, 90, 70));
        assert_eq!(a.wanted_text_input(), None);
        button(&mut a, MouseButton::Left, from, true);
        move_to(&mut a, to, Some(MouseButton::Left));
        assert!(a.wanted_text_input().is_some());
        // Its keys go on as before.
        press_key(&mut a, VK_ESCAPE, true);
        assert!(!a.editor.has_text_box());
        let _ = a.editor.select_tool(ToolId::Pencil);
        button(&mut a, MouseButton::Left, from, false);
        button(&mut a, MouseButton::Left, from, true);
        assert_eq!(a.wanted_text_input(), None, "another tool's drag");
    }
}
