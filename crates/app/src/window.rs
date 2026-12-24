//! The windows, their input and what is shown in them, through SDL3. This is
//! the only file that calls SDL, and no SDL type leaves it.
//!
//! There is one main window ([`MAIN`]), and popups and dialogs beside it,
//! each named by an [`Id`].
//!
//! Everything here is in pixels. SDL's window sizes and pointer positions
//! are in points, which differ from pixels where the system scales the
//! window (Wayland, macOS); [`to_pixel`] and [`to_point`] convert, and
//! nothing else does.
//!
//! All of it runs on the main thread except [`wake`]. SDL calls the hit test
//! from inside its own calls, so no borrow of this file's state is held
//! across a call into SDL.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use paint_core::Mods;
use sdl3_sys::everything::*;

use crate::art;
use crate::sys::*;

/// What [`open`] makes. Lengths are in pixels.
pub struct Options {
    pub title: String,
    /// `None` takes three quarters of the primary screen.
    pub size: Option<(i32, i32)>,
    /// Ignored on Wayland, and when the window would be on no screen.
    pub position: Option<(i32, i32)>,
    pub min_size: (i32, i32),
    pub maximized: bool,
    pub topmost: bool,
    /// Whether the window takes the focus when shown.
    pub activate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// The mouse buttons held during a move.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub left: bool,
    pub middle: bool,
    pub right: bool,
}

/// A window of the program. A closed window's `Id` is never used again, and
/// every function here does nothing with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id(u32);

/// The main window, which [`open`] makes. SDL numbers its windows from 1.
pub const MAIN: Id = Id(0);

/// What happened. Positions are pixels of the window it happened to; `time`
/// is on [`now`]'s clock.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Resized,
    ScaleChanged,
    /// What is on the screen is stale: present again.
    Exposed,
    Focus(bool),
    /// The pointer left the window.
    Leave,
    Close,
    /// Another thread called [`wake`].
    Wake,
    Move {
        x: i32,
        y: i32,
        buttons: Held,
        mods: Mods,
        time: Duration,
    },
    Button {
        button: MouseButton,
        down: bool,
        clicks: u8,
        x: i32,
        y: i32,
        mods: Mods,
        time: Duration,
    },
    /// In notches: positive `dx` is right, positive `dy` away from the user.
    Wheel {
        dx: f32,
        dy: f32,
        x: i32,
        y: i32,
        mods: Mods,
    },
    Key {
        vk: VIRTUAL_KEY,
        down: bool,
        repeat: bool,
        mods: Mods,
    },
    /// Typed characters, only while [`text_input`] is on. They follow the
    /// `Key` of the same press.
    Text(String),
}

/// What [`placement`] remembers of the window while it is not maximized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placed {
    /// `None` where the system does not tell (Wayland).
    pub position: Option<(i32, i32)>,
    pub size: (i32, i32),
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemPointer {
    Arrow,
    IBeam,
    Cross,
    Move,
    SizeNS,
    SizeWE,
    SizeNWSE,
    SizeNESW,
    WaitArrow,
}

/// A pointer shape for [`set_pointer`].
pub enum Pointer<'a> {
    System(SystemPointer),
    /// `w` x `h` pixels of `0xAARRGGBB`, made once for each `key`.
    Drawn {
        key: u64,
        w: i32,
        h: i32,
        hot: (i32, i32),
        pixels: &'a [u32],
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Shape {
    System(SystemPointer),
    /// The caller's key, and the width in points it was made for.
    Drawn(u64, i32),
}

/// The state of one window.
struct Window {
    id: Id,
    sdl: SDL_WindowID,
    /// `None` for the main window.
    owner: Option<Id>,
    popup: bool,
    /// A dialog is hidden until it has a picture.
    hidden: bool,
    /// Whether it has the keyboard, as of the events taken.
    focus: bool,
    /// What [`text_input_to`] last asked for it: on, with the caret's place.
    text: Option<Option<RECT>>,
    handle: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
    /// The picture shown and its size; null until [`present_to`].
    texture: (*mut SDL_Texture, i32, i32),
    /// The main window's only, as is `normal`: the pointer's shape is the
    /// program's, not a window's.
    cursors: HashMap<Shape, *mut SDL_Cursor>,
    normal: Placed,
}

type HitTest = fn(i32, i32) -> u32;
type Idle = fn(Id, Event);

thread_local! {
    static WINDOWS: RefCell<Vec<Window>> = const { RefCell::new(Vec::new()) };
    /// The modifiers as of the last key event handled.
    static MODS: Cell<Mods> = Cell::new(Mods::default());
    static IDLE: Cell<Option<Idle>> = const { Cell::new(None) };
    /// The dialog a press elsewhere raised, and when to see whether it did.
    static RAISED: Cell<Option<(Id, Instant)>> = const { Cell::new(None) };
}

fn with_window<R>(id: Id, f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    WINDOWS.with(|w| w.borrow_mut().iter_mut().find(|w| w.id == id).map(f))
}

/// [`with_window`] for the main window.
fn with<R>(f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    with_window(MAIN, f)
}

/// The window, or null, which SDL's calls refuse with an error.
fn handle_of(id: Id) -> *mut SDL_Window {
    with_window(id, |w| w.handle).unwrap_or(null_mut())
}

/// The main window, or null.
fn handle() -> *mut SDL_Window {
    handle_of(MAIN)
}

fn error() -> String {
    // SAFETY: SDL_GetError returns a C string that lives until the next SDL
    // call on this thread; it is copied at once.
    unsafe { CStr::from_ptr(SDL_GetError()) }.to_string_lossy().into_owned()
}

fn c_string(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("no NUL is left")
}

/// Starts SDL's video, once; later calls only count.
fn init() -> bool {
    // SAFETY: C strings that live for the calls; SDL copies them.
    unsafe {
        // The click that activates the window also draws, as in Win32.
        SDL_SetHint(SDL_HINT_MOUSE_FOCUS_CLICKTHROUGH, c"1".as_ptr());
        // SDL would otherwise keep the screen from blanking.
        SDL_SetHint(SDL_HINT_VIDEO_ALLOW_SCREENSAVER, c"1".as_ptr());
        // One `Close` for each request: without this, closing the window
        // also sends SDL_EVENT_QUIT, which is left for signals.
        SDL_SetHint(SDL_HINT_QUIT_ON_LAST_WINDOW_CLOSE, c"0".as_ptr());
        // Alt+F4 is a key on every system, for the program to answer.
        SDL_SetHint(SDL_HINT_WINDOWS_CLOSE_ON_ALT_F4, c"0".as_ptr());
        let version = c_string(env!("CARGO_PKG_VERSION"));
        SDL_SetAppMetadata(c"paintSimple".as_ptr(), version.as_ptr(), c"paintSimple".as_ptr());
        let started = SDL_WasInit(SDL_INIT_VIDEO).0 != 0 || SDL_InitSubSystem(SDL_INIT_VIDEO);
        #[cfg(target_os = "linux")]
        if started && CStr::from_ptr(SDL_GetCurrentVideoDriver()) == c"x11" {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                set_x_error_handler(report_x_error);
            });
        }
        started
    }
}

/// Xlib's `XErrorEvent`.
#[cfg(target_os = "linux")]
#[repr(C)]
struct XError {
    kind: c_int,
    display: *mut c_void,
    resource: std::ffi::c_ulong,
    serial: std::ffi::c_ulong,
    code: u8,
    request: u8,
    minor: u8,
}

#[cfg(target_os = "linux")]
type XErrorHandler = unsafe extern "C" fn(*mut c_void, *const XError) -> c_int;

/// Says what went wrong and goes on. Xlib's own handler ends the program, and
/// the picture with it, and an error can come of no fault of ours: the
/// wake-ups go over a connection of their own, which the server may read after
/// the window's end.
#[cfg(target_os = "linux")]
unsafe extern "C" fn report_x_error(_: *mut c_void, error: *const XError) -> c_int {
    use std::io::Write;
    // SAFETY: Xlib passes an error that lives for the call.
    let e = unsafe { &*error };
    // Not `eprintln!`, which panics where nothing can be written.
    let _ = writeln!(std::io::stderr(), "paintSimple: X error {} (request {}.{})", e.code, e.request, e.minor);
    0
}

/// Sets Xlib's error handler, which is one for all connections, and returns the
/// one before; `None` where Xlib cannot be loaded. SDL sets handlers of its own
/// for a while and then puts back the one it found.
#[cfg(target_os = "linux")]
fn set_x_error_handler(handler: XErrorHandler) -> Option<Option<XErrorHandler>> {
    type SetErrorHandler = unsafe extern "C" fn(Option<XErrorHandler>) -> Option<XErrorHandler>;
    // SAFETY: C strings. The function is Xlib's `XSetErrorHandler`, of that
    // type, and the library is never unloaded, so that it and the handler it
    // keeps stay good for the program's life.
    unsafe {
        let x11 = SDL_LoadObject(c"libX11.so.6".as_ptr());
        if x11.is_null() {
            return None;
        }
        let found = SDL_LoadFunction(x11, c"XSetErrorHandler".as_ptr())?;
        let set = std::mem::transmute::<unsafe extern "C" fn(), SetErrorHandler>(found);
        Some(set(Some(handler)))
    }
}

/// The pixel a position in points is in. Wayland sends positions in steps of
/// 1/256 point, so a position may arrive that much short of its pixel.
fn to_pixel(point: f64, factor: f64) -> i32 {
    ((point + 1.0 / 256.0) * factor).floor() as i32
}

/// The length in points nearest to `px` pixels.
fn to_point(px: i32, factor: f64) -> i32 {
    (f64::from(px) / factor).round() as i32
}

/// Pixels per point of `window`.
fn factor(window: *mut SDL_Window) -> f64 {
    let (mut points, mut pixels, mut h) = (0, 0, 0);
    // SAFETY: a live window or null, and locals to write to.
    unsafe {
        SDL_GetWindowSize(window, &mut points, &mut h);
        SDL_GetWindowSizeInPixels(window, &mut pixels, &mut h);
        if points == pixels {
            return 1.0;
        }
        // Not SDL_GetWindowPixelDensity, which is the ratio of the two
        // rounded widths: at a scale of 1.8, 889 points are 1600 pixels and
        // the ratio puts the far edge one pixel short. The display scale is
        // exact.
        f64::from(SDL_GetWindowDisplayScale(window))
    }
}

/// Makes the window, hidden until [`show`].
pub fn open(o: &Options) -> Result<(), String> {
    if !init() {
        return Err(error());
    }
    // SAFETY: the display calls write to locals or return a pointer SDL owns,
    // read at once; the window and renderer are checked before use, and the
    // title is a C string that lives for the call.
    unsafe {
        let display = SDL_GetPrimaryDisplay();
        // The window's own scale is known only once it exists.
        let guess = SDL_GetCurrentDisplayMode(display).as_ref().map_or(1.0, |m| f64::from(m.pixel_density));
        let size = o.size.map_or_else(
            || {
                let mut r = SDL_Rect::default();
                if SDL_GetDisplayUsableBounds(display, &mut r) { (r.w * 3 / 4, r.h * 3 / 4) } else { (800, 600) }
            },
            |(w, h)| (to_point(w, guess), to_point(h, guess)),
        );
        let mut flags =
            SDL_WINDOW_BORDERLESS | SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_HIDDEN;
        if o.maximized {
            flags |= SDL_WINDOW_MAXIMIZED;
        }
        if o.topmost {
            flags |= SDL_WINDOW_ALWAYS_ON_TOP;
        }
        let activate = if o.activate { c"1" } else { c"0" };
        SDL_SetHint(SDL_HINT_WINDOW_ACTIVATE_WHEN_SHOWN, activate.as_ptr());
        let title = c_string(&o.title);
        let window = SDL_CreateWindow(title.as_ptr(), size.0, size.1, flags);
        if window.is_null() {
            return Err(error());
        }
        if let Some((x, y)) = o.position {
            let at = SDL_Rect { x: to_point(x, guess), y: to_point(y, guess), w: size.0, h: size.1 };
            if on_a_display(&at) {
                SDL_SetWindowPosition(window, at.x, at.y);
            }
        }
        // Rounded up: a point short would let the window be too small.
        let up = |px: i32| (f64::from(px) / guess).ceil() as i32;
        SDL_SetWindowMinimumSize(window, up(o.min_size.0), up(o.min_size.1));
        let renderer = SDL_CreateRenderer(window, null());
        if renderer.is_null() {
            let e = error();
            destroy_window(window);
            return Err(e);
        }
        SDL_SetRenderVSync(renderer, 0);
        let px = |points: i32| (f64::from(points) * guess).round() as i32;
        let asked = o.size.unwrap_or_else(|| (px(size.0), px(size.1)));
        let normal = Placed { position: o.position, size: asked, maximized: o.maximized };
        WINDOWS.with(|w| {
            w.borrow_mut().push(Window {
                id: MAIN,
                sdl: SDL_GetWindowID(window),
                owner: None,
                popup: false,
                hidden: false,
                focus: false,
                text: None,
                handle: window,
                renderer,
                texture: (null_mut(), 0, 0),
                cursors: HashMap::new(),
                normal,
            });
        });
    }
    set_icon();
    Ok(())
}

/// Whether any part of `r` (points) lies on a screen.
fn on_a_display(r: &SDL_Rect) -> bool {
    let mut n = 0;
    // SAFETY: the list holds `n` IDs and is freed here; the rectangles are
    // locals.
    unsafe {
        let list = SDL_GetDisplays(&mut n);
        if list.is_null() {
            return false;
        }
        let found = (0..n as usize).any(|i| {
            let mut d = SDL_Rect::default();
            SDL_GetDisplayBounds(*list.add(i), &mut d) && SDL_HasRectIntersection(r, &d)
        });
        SDL_free(list.cast());
        found
    }
}

pub fn show() {
    // SAFETY: a live window or null.
    unsafe { SDL_ShowWindow(handle()) };
}

pub fn close() {
    if handle().is_null() {
        return;
    }
    destroy(MAIN);
    // A wake-up reads the video system too.
    let _held = hold_wake_ups();
    // SAFETY: every window made through SDL is destroyed.
    unsafe { SDL_QuitSubSystem(SDL_INIT_VIDEO) };
}

/// Destroys a window, after those it owns: SDL would destroy its children
/// itself and leave their handles in the list.
fn destroy(id: Id) {
    let owned: Vec<Id> = WINDOWS.with(|w| w.borrow().iter().filter(|w| w.owner == Some(id)).map(|w| w.id).collect());
    // The newest first, as Wayland wants popups to go.
    for child in owned.into_iter().rev() {
        destroy(child);
    }
    let taken = WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        let at = w.iter().position(|w| w.id == id)?;
        Some(w.remove(at))
    });
    let Some(w) = taken else { return };
    // SAFETY: everything here was made for this window and is destroyed
    // once, the window last.
    unsafe {
        for &c in w.cursors.values() {
            SDL_DestroyCursor(c);
        }
        if !w.texture.0.is_null() {
            SDL_DestroyTexture(w.texture.0);
        }
        SDL_DestroyRenderer(w.renderer);
        destroy_window(w.handle);
    }
    // What the dialog had lent to the windows under it goes back.
    if let (false, Some(owner)) = (w.popup, w.owner) {
        lend_text(owner);
    }
}

/// Closes a window and those it owns; [`MAIN`] is [`close`].
///
/// A press held in a window that closes is not handed to its owner. On Wayland
/// the owner sees nothing of it; on X11 it may get the release, without a
/// press, with the pointer's next move. A press held in the owner is not
/// affected.
pub fn close_window(id: Id) {
    if id == MAIN {
        close();
    } else {
        destroy(id);
    }
}

/// The client size in pixels; (0, 0) for a closed window.
pub fn size_of(id: Id) -> (i32, i32) {
    let (mut w, mut h) = (0, 0);
    // SAFETY: a live window or null, and locals to write to.
    unsafe { SDL_GetWindowSizeInPixels(handle_of(id), &mut w, &mut h) };
    (w, h)
}

/// The main window's client size in pixels.
pub fn size() -> (i32, i32) {
    size_of(MAIN)
}

/// The points that cover `px` pixels: rounded up, so that no pixel asked for
/// is cut off. The margin is for the scale's `f32`, a shade off the exact one.
fn points_over(px: i32, factor: f64) -> i32 {
    ((f64::from(px) / factor - 1e-3).ceil() as i32).max(1)
}

/// A popup's place and size in whole points for `r` in its owner's pixels.
fn popup_points(r: RECT, f: f64) -> SDL_Rect {
    SDL_Rect {
        x: to_point(r.left, f),
        y: to_point(r.top, f),
        w: points_over(r.right - r.left, f),
        h: points_over(r.bottom - r.top, f),
    }
}

/// Gives a new window its renderer and enters it in the list. On failure the
/// window is destroyed.
fn adopt(window: *mut SDL_Window, owner: Id, popup: bool) -> Result<Id, String> {
    if window.is_null() {
        return Err(error());
    }
    // SAFETY: a live window of ours, destroyed here only if it gets no
    // renderer.
    unsafe {
        let renderer = SDL_CreateRenderer(window, null());
        if renderer.is_null() {
            let e = error();
            destroy_window(window);
            return Err(e);
        }
        SDL_SetRenderVSync(renderer, 0);
        let sdl = SDL_GetWindowID(window);
        let id = Id(sdl.0);
        WINDOWS.with(|w| {
            w.borrow_mut().push(Window {
                id,
                sdl,
                owner: Some(owner),
                popup,
                hidden: !popup,
                focus: false,
                text: None,
                handle: window,
                renderer,
                texture: (null_mut(), 0, 0),
                cursors: HashMap::new(),
                normal: Placed::default(),
            });
        });
        Ok(id)
    }
}

/// Opens a popup, for menus and lists, at `r` in `owner`'s pixels. It never
/// takes the keyboard. The system keeps it on the screen and its size is whole
/// points, so ask [`rect_of`] for what to draw.
pub fn open_popup(owner: Id, r: RECT) -> Result<Id, String> {
    let parent = handle_of(owner);
    if parent.is_null() {
        return Err("the popup's owner is closed".to_string());
    }
    let at = popup_points(r, factor(parent));
    // Never made focusable, later either: SDL 3.4 crashes on it.
    let flags = SDL_WINDOW_NOT_FOCUSABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_BORDERLESS;
    // SAFETY: a live parent; the driver's name is a static C string.
    let window = unsafe {
        // SDL's `dummy` driver, which the tests run on, has no popups: there
        // an ordinary borderless window stands in. The real popup is checked
        // by hand in a private sway.
        if cfg!(test) && CStr::from_ptr(SDL_GetCurrentVideoDriver()) == c"dummy" {
            let window = SDL_CreateWindow(c"popup".as_ptr(), at.w, at.h, flags);
            SDL_SetWindowPosition(window, at.x, at.y);
            window
        } else {
            SDL_CreatePopupWindow(parent, at.x, at.y, at.w, at.h, flags | SDL_WINDOW_POPUP_MENU)
        }
    };
    adopt(window, owner, true)
}

/// Where a popup really is and how large, in its owner's pixels. Another
/// window's place is not told: its rectangle starts at (0, 0).
pub fn rect_of(id: Id) -> RECT {
    let (w, h) = size_of(id);
    let (mut x, mut y) = (0, 0);
    if let Some((window, Some(owner), true)) = with_window(id, |w| (w.handle, w.owner, w.popup)) {
        // SAFETY: a live window, and locals to write to.
        unsafe { SDL_GetWindowPosition(window, &mut x, &mut y) };
        let f = factor(handle_of(owner));
        (x, y) = ((f64::from(x) * f).round() as i32, (f64::from(y) * f).round() as i32);
    }
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Opens a dialog over `owner`: borderless, `w` x `h` pixels (or a pixel or so
/// more, see [`size_of`]), moved and hit as `hit` answers. It shows with its
/// first [`present_to`]. Where it is cannot be chosen or relied on.
pub fn open_dialog(owner: Id, title: &str, w: i32, h: i32, hit: fn(i32, i32) -> u32) -> Result<Id, String> {
    let parent = handle_of(owner);
    if parent.is_null() {
        return Err("the dialog's owner is closed".to_string());
    }
    let f = factor(parent);
    let title = c_string(title);
    let flags = SDL_WINDOW_BORDERLESS | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_HIDDEN;
    // SAFETY: a C string that lives for the call; the window is checked by
    // `adopt`, and the calls after it get live windows.
    let id =
        unsafe { adopt(SDL_CreateWindow(title.as_ptr(), points_over(w, f), points_over(h, f), flags), owner, false) }?;
    let window = handle_of(id);
    // Neither is fatal. The `dummy` driver has no parents, and not every
    // system knows modal windows: [`wait_nested`] keeps the input from the
    // other windows in any case. Under sway 1.9, Wayland and X11 alike, the
    // main window still takes presses and the focus; SDL reports success.
    // SAFETY: two live windows.
    unsafe {
        SDL_SetWindowParent(window, parent);
        SDL_SetWindowModal(window, true);
    }
    set_window_hit_test(window, hit);
    // No text is asked for yet, under it neither.
    lend_text(id);
    Ok(id)
}

/// Gives a dialog a new size in pixels, as [`open_dialog`] does.
pub fn resize_dialog(id: Id, w: i32, h: i32) {
    let window = handle_of(id);
    let f = factor(window);
    // SAFETY: a live window or null.
    unsafe { SDL_SetWindowSize(window, points_over(w, f), points_over(h, f)) };
}

/// Brings a window to the front and asks for the keyboard. Not for popups.
/// The system may refuse: sway does, by default, see [`wait_nested`].
pub fn raise(id: Id) {
    // SAFETY: a live window or null.
    unsafe { SDL_RaiseWindow(handle_of(id)) };
}

pub fn set_fullscreen(on: bool) {
    // SAFETY: a live window or null. The wait lets the flag that
    // [`is_fullscreen`] reads catch up.
    unsafe {
        SDL_SetWindowFullscreen(handle(), on);
        SDL_SyncWindow(handle());
    }
}

pub fn is_fullscreen() -> bool {
    // SAFETY: a live window or null.
    unsafe { SDL_GetWindowFlags(handle()) & SDL_WINDOW_FULLSCREEN != 0 }
}

/// What [`room`] says where the system does not tell.
const ANY_ROOM: RECT = RECT { left: -(1 << 24), top: -(1 << 24), right: 1 << 24, bottom: 1 << 24 };

/// `usable` (screen points) as pixels from the corner of a window at `at`.
fn room_of(usable: SDL_Rect, at: (i32, i32), f: f64) -> RECT {
    let px = |points: i32| (f64::from(points) * f).round() as i32;
    RECT {
        left: px(usable.x - at.0),
        top: px(usable.y - at.1),
        right: px(usable.x + usable.w - at.0),
        bottom: px(usable.y + usable.h - at.1),
    }
}

/// The usable part of the main window's screen, in the main window's pixels;
/// very large where the system does not tell (Wayland).
pub fn room() -> RECT {
    let window = handle();
    if window.is_null() {
        return ANY_ROOM;
    }
    let mut usable = SDL_Rect::default();
    let (mut x, mut y) = (0, 0);
    // SAFETY: a live window, locals to write to, and a static C string.
    let told = unsafe {
        SDL_GetWindowPosition(window, &mut x, &mut y);
        CStr::from_ptr(SDL_GetCurrentVideoDriver()) != c"wayland"
            && SDL_GetDisplayUsableBounds(SDL_GetDisplayForWindow(window), &mut usable)
    };
    if told { room_of(usable, (x, y), factor(window)) } else { ANY_ROOM }
}

/// The system's scale for the window: 1.0 is 96 dots per inch.
pub fn scale() -> f32 {
    // SAFETY: a live window or null.
    let s = unsafe { SDL_GetWindowDisplayScale(handle()) };
    if s > 0.0 { s } else { 1.0 }
}

pub fn set_title(title: &str) {
    let title = c_string(title);
    // SAFETY: a live window or null; SDL copies the title.
    unsafe { SDL_SetWindowTitle(handle(), title.as_ptr()) };
}

/// A surface over `px`, which must outlive it. Null on failure.
fn surface(w: i32, h: i32, px: &[u32]) -> *mut SDL_Surface {
    if w <= 0 || h <= 0 || px.len() < w as usize * h as usize {
        return null_mut();
    }
    // SAFETY: `px` holds `h` rows of `w` pixels, checked above; SDL only
    // reads them.
    unsafe { SDL_CreateSurfaceFrom(w, h, SDL_PIXELFORMAT_ARGB8888, px.as_ptr().cast_mut().cast(), w * 4) }
}

/// The program's own icon, from [`art`].
pub fn set_icon() {
    let pixels = |s: &art::Sprite| (0..s.h).flat_map(|y| (0..s.w).map(move |x| s.at(x, y))).collect::<Vec<_>>();
    let (small, large) = (pixels(&art::ICON_16), pixels(&art::ICON_32));
    let base = surface(art::ICON_16.w, art::ICON_16.h, &small);
    let other = surface(art::ICON_32.w, art::ICON_32.h, &large);
    // SAFETY: the surfaces are ours until destroyed here, while the pixels
    // under them live; SDL copies what it keeps, and refuses null.
    unsafe {
        SDL_AddSurfaceAlternateImage(base, other);
        SDL_SetWindowIcon(handle(), base);
        SDL_DestroySurface(other);
        SDL_DestroySurface(base);
    }
}

pub fn minimize() {
    // SAFETY: a live window or null.
    unsafe { SDL_MinimizeWindow(handle()) };
}

pub fn is_maximized() -> bool {
    // SAFETY: a live window or null.
    unsafe { SDL_GetWindowFlags(handle()) & SDL_WINDOW_MAXIMIZED != 0 }
}

pub fn toggle_maximize() {
    let maximized = is_maximized();
    // SAFETY: a live window or null.
    unsafe {
        if maximized {
            SDL_RestoreWindow(handle());
        } else {
            SDL_MaximizeWindow(handle());
        }
    }
}

/// Keeps the window's rectangle while it has its own, since SDL does not
/// tell it for a maximized window.
fn remember_placement() {
    let window = handle();
    if window.is_null() {
        return;
    }
    // SAFETY: a live window; the driver's name is a static C string.
    let (flags, wayland) =
        unsafe { (SDL_GetWindowFlags(window), CStr::from_ptr(SDL_GetCurrentVideoDriver()) == c"wayland") };
    if flags & (SDL_WINDOW_MAXIMIZED | SDL_WINDOW_MINIMIZED | SDL_WINDOW_FULLSCREEN) != 0 {
        return;
    }
    let f = factor(window);
    let position = (!wayland).then(|| {
        let (mut x, mut y) = (0, 0);
        // SAFETY: a live window, and locals to write to.
        unsafe { SDL_GetWindowPosition(window, &mut x, &mut y) };
        ((f64::from(x) * f).round() as i32, (f64::from(y) * f).round() as i32)
    });
    let size = size();
    with(|w| w.normal = Placed { position, size, maximized: false });
}

/// The unmaximized rectangle, and whether the window is maximized.
pub fn placement() -> Placed {
    remember_placement();
    let maximized = is_maximized();
    with(|w| Placed { maximized, ..w.normal }).unwrap_or_default()
}

/// The primary screen's height in pixels; 0 if unknown.
pub fn screen_height() -> i32 {
    if !init() {
        return 0;
    }
    // SAFETY: the mode is SDL's own and read at once.
    let mode = unsafe { SDL_GetCurrentDisplayMode(SDL_GetPrimaryDisplay()).as_ref() };
    mode.map_or(0, |m| (m.h as f32 * m.pixel_density).round() as i32)
}

/// The computer's memory in megabytes.
pub fn memory_mb() -> u64 {
    // SAFETY: no arguments.
    u64::try_from(unsafe { SDL_GetSystemRAM() }).unwrap_or(0)
}

pub fn double_click_ms() -> u64 {
    // SAFETY: a static name; the value is read before any other SDL call.
    let hint = unsafe {
        let p = SDL_GetHint(SDL_HINT_MOUSE_DOUBLE_CLICK_TIME);
        (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
    };
    hint.and_then(|s| s.parse().ok()).unwrap_or(500)
}

/// The clock of the events' `time`.
pub fn now() -> Duration {
    // SAFETY: no arguments.
    Duration::from_nanos(unsafe { SDL_GetTicksNS() })
}

/// Held while another thread's wake-up is sent, and while what it is sent to
/// goes.
static WAKE: Mutex<()> = Mutex::new(());

/// Waits until no wake-up is being sent, and lets none start while held.
fn hold_wake_ups() -> MutexGuard<'static, ()> {
    // There is nothing behind the lock that a panic could leave half done.
    WAKE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// SDL sends a wake-up to the newest window, which it reads before it sends:
/// destroyed in between, that is a use after free, and on X11 a `BadWindow`
/// error too. A wake-up that starts later cannot name the window, since SDL
/// names one only while the main thread waits.
///
/// # Safety
///
/// `window` is live, and is not used again.
unsafe fn destroy_window(window: *mut SDL_Window) {
    let _held = hold_wake_ups();
    // SAFETY: the caller's.
    unsafe { SDL_DestroyWindow(window) };
}

/// Makes [`wait`] return [`Event::Wake`]. Any thread may call this.
pub fn wake() {
    let _held = hold_wake_ups();
    let mut e = SDL_Event { user: SDL_UserEvent { r#type: SDL_EVENT_USER.0, ..Default::default() } };
    // SAFETY: SDL copies the event, and takes it from any thread.
    unsafe { SDL_PushEvent(&mut e) };
}

fn mods_of(m: SDL_Keymod) -> Mods {
    Mods { shift: m.0 & SDL_KMOD_SHIFT.0 != 0, ctrl: m.0 & SDL_KMOD_CTRL.0 != 0, alt: m.0 & SDL_KMOD_ALT.0 != 0 }
}

/// The virtual-key code of an SDL key code, which follows the keyboard's
/// layout and ignores Shift. `None` for a key no part of the program names.
fn virtual_key(key: SDL_Keycode, num_lock: bool) -> Option<VIRTUAL_KEY> {
    Some(match key {
        SDLK_BACKSPACE => VK_BACK,
        SDLK_TAB => VK_TAB,
        SDLK_RETURN | SDLK_KP_ENTER => VK_RETURN,
        SDLK_ESCAPE => VK_ESCAPE,
        SDLK_SPACE => VK_SPACE,
        SDLK_PAGEUP => VK_PRIOR,
        SDLK_PAGEDOWN => VK_NEXT,
        SDLK_END => VK_END,
        SDLK_HOME => VK_HOME,
        SDLK_LEFT => VK_LEFT,
        SDLK_UP => VK_UP,
        SDLK_RIGHT => VK_RIGHT,
        SDLK_DOWN => VK_DOWN,
        SDLK_INSERT => VK_INSERT,
        SDLK_DELETE => VK_DELETE,
        SDLK_F4 => VK_F4,
        SDLK_F10 => VK_F10,
        SDLK_F11 => VK_F11,
        SDLK_LALT | SDLK_RALT => VK_MENU,
        // `+` has a key of its own on some layouts and shares `=`'s on others.
        SDLK_PLUS | SDLK_EQUALS => VK_OEM_PLUS,
        SDLK_MINUS => VK_OEM_MINUS,
        SDLK_COMMA => VK_OEM_COMMA,
        SDLK_PERIOD => VK_OEM_PERIOD,
        SDLK_LEFTBRACKET => VK_OEM_4,
        SDLK_RIGHTBRACKET => VK_OEM_6,
        SDLK_KP_PLUS => VK_ADD,
        SDLK_KP_MINUS => VK_SUBTRACT,
        // The keypad without Num Lock, as Windows reads it.
        SDLK_KP_0 if !num_lock => VK_INSERT,
        SDLK_KP_PERIOD if !num_lock => VK_DELETE,
        SDLK_KP_1 if !num_lock => VK_END,
        SDLK_KP_2 if !num_lock => VK_DOWN,
        SDLK_KP_3 if !num_lock => VK_NEXT,
        SDLK_KP_4 if !num_lock => VK_LEFT,
        SDLK_KP_6 if !num_lock => VK_RIGHT,
        SDLK_KP_7 if !num_lock => VK_HOME,
        SDLK_KP_8 if !num_lock => VK_UP,
        SDLK_KP_9 if !num_lock => VK_PRIOR,
        // Letters and digits: the code is the character, in lower case.
        SDL_Keycode(k) => {
            let c = u8::try_from(k).ok().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())?;
            VIRTUAL_KEY(u16::from(c.to_ascii_uppercase()))
        }
    })
}

/// Adds what `e` says to `out`, under the window it happened to. What names a
/// window that is closed is dropped.
fn convert(e: &SDL_Event, out: &mut Vec<(Id, Event)>) {
    let mods = MODS.get();
    let find = |sdl: SDL_WindowID| WINDOWS.with(|w| w.borrow().iter().find(|w| w.sdl == sdl).map(|w| (w.id, w.handle)));
    // SAFETY: every member of the union starts with the type.
    let kind = SDL_EventType(unsafe { e.r#type });
    let time = Duration::from_nanos;
    match kind {
        SDL_EVENT_QUIT => out.push((MAIN, Event::Close)),
        SDL_EVENT_USER => out.push((MAIN, Event::Wake)),
        SDL_EVENT_RENDER_TARGETS_RESET | SDL_EVENT_RENDER_DEVICE_RESET => {
            // SAFETY: the type says which member the event is.
            let Some((id, _)) = find(unsafe { e.render.windowID }) else { return };
            // The next `present` makes the texture again and fills it.
            let taken = with_window(id, |w| std::mem::replace(&mut w.texture, (null_mut(), 0, 0)).0);
            if let Some(t) = taken.filter(|t| !t.is_null()) {
                // SAFETY: our texture, no longer referred to.
                unsafe { SDL_DestroyTexture(t) };
            }
            out.push((id, Event::Exposed));
        }
        SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
        | SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
        | SDL_EVENT_WINDOW_EXPOSED
        | SDL_EVENT_WINDOW_FOCUS_GAINED
        | SDL_EVENT_WINDOW_FOCUS_LOST
        | SDL_EVENT_WINDOW_MOUSE_LEAVE
        | SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
            // SAFETY: the type says which member the event is.
            let Some((id, _)) = find(unsafe { e.window.windowID }) else { return };
            if matches!(kind, SDL_EVENT_WINDOW_FOCUS_GAINED | SDL_EVENT_WINDOW_FOCUS_LOST) {
                with_window(id, |w| w.focus = kind == SDL_EVENT_WINDOW_FOCUS_GAINED);
            }
            let what = match kind {
                SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED => Event::Resized,
                SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED => Event::ScaleChanged,
                SDL_EVENT_WINDOW_EXPOSED => Event::Exposed,
                SDL_EVENT_WINDOW_FOCUS_GAINED => Event::Focus(true),
                SDL_EVENT_WINDOW_FOCUS_LOST => Event::Focus(false),
                SDL_EVENT_WINDOW_MOUSE_LEAVE => Event::Leave,
                _ => Event::Close,
            };
            out.push((id, what));
        }
        SDL_EVENT_MOUSE_MOTION => {
            // SAFETY: the type says which member the event is.
            let m = unsafe { e.motion };
            let Some((id, window)) = find(m.windowID) else { return };
            let f = factor(window);
            let held = |mask: SDL_MouseButtonFlags| m.state.0 & mask.0 != 0;
            let what = Event::Move {
                x: to_pixel(m.x.into(), f),
                y: to_pixel(m.y.into(), f),
                buttons: Held {
                    left: held(SDL_BUTTON_LMASK),
                    middle: held(SDL_BUTTON_MMASK),
                    right: held(SDL_BUTTON_RMASK),
                },
                mods,
                time: time(m.timestamp),
            };
            out.push((id, what));
        }
        SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
            // SAFETY: the type says which member the event is.
            let b = unsafe { e.button };
            let button = match i32::from(b.button) {
                SDL_BUTTON_LEFT => MouseButton::Left,
                SDL_BUTTON_MIDDLE => MouseButton::Middle,
                SDL_BUTTON_RIGHT => MouseButton::Right,
                _ => return,
            };
            let Some((id, window)) = find(b.windowID) else { return };
            let f = factor(window);
            let what = Event::Button {
                button,
                down: b.down,
                clicks: b.clicks,
                x: to_pixel(b.x.into(), f),
                y: to_pixel(b.y.into(), f),
                mods,
                time: time(b.timestamp),
            };
            out.push((id, what));
        }
        SDL_EVENT_MOUSE_WHEEL => {
            // SAFETY: the type says which member the event is.
            let w = unsafe { e.wheel };
            let Some((id, window)) = find(w.windowID) else { return };
            let f = factor(window);
            // `direction` is left alone: the values already scroll the way
            // the user has set the system to.
            let what = Event::Wheel {
                dx: w.x,
                dy: w.y,
                x: to_pixel(w.mouse_x.into(), f),
                y: to_pixel(w.mouse_y.into(), f),
                mods,
            };
            out.push((id, what));
        }
        SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
            // SAFETY: the type says which member the event is.
            let k = unsafe { e.key };
            let Some((id, _)) = find(k.windowID) else { return };
            // Every key, Shift and its like included, moves the modifiers on.
            let mods = mods_of(k.r#mod);
            MODS.set(mods);
            if let Some(vk) = virtual_key(k.key, k.r#mod.0 & SDL_KMOD_NUM.0 != 0) {
                out.push((id, Event::Key { vk, down: k.down, repeat: k.repeat, mods }));
            }
        }
        SDL_EVENT_TEXT_INPUT => {
            // SAFETY: the type says which member the event is.
            let t = unsafe { e.text };
            let Some((id, _)) = find(t.windowID) else { return };
            if t.text.is_null() {
                return;
            }
            // SAFETY: SDL's C string, alive until the next event is taken.
            out.push((id, Event::Text(unsafe { CStr::from_ptr(t.text) }.to_string_lossy().into_owned())));
        }
        _ => {}
    }
}

/// Blocks until something happens or `until` comes, then takes everything
/// queued, each with the window it happened to ([`MAIN`] for what has none).
/// Empty only when `until` has come.
pub fn wait(until: Option<Instant>) -> Vec<(Id, Event)> {
    let mut out = Vec::new();
    loop {
        let ms = until.map_or(-1, |t| {
            // Rounded up, or the last fraction of a millisecond would spin.
            let left = t.saturating_duration_since(Instant::now());
            left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
        });
        let mut e = SDL_Event::default();
        // SAFETY: `e` is a local for SDL to fill, and is read only when it did.
        unsafe {
            if SDL_WaitEventTimeout(&mut e, ms) {
                convert(&e, &mut out);
                while SDL_PollEvent(&mut e) {
                    convert(&e, &mut out);
                }
            }
        }
        // Modifiers can also change without a key event (on gaining the
        // focus, say), so they are read again once the queue is empty.
        // SAFETY: no arguments.
        let mods = mods_of(unsafe { SDL_GetModState() });
        MODS.set(mods);
        remember_placement();
        if !out.is_empty() || until.is_some_and(|t| Instant::now() >= t) {
            return out;
        }
    }
}

/// SDL's answer for an `HT*` value: the caption drags the window, the
/// borders resize it, and all else is the program's.
fn hit_result(ht: u32) -> SDL_HitTestResult {
    match ht {
        HTCAPTION => SDL_HITTEST_DRAGGABLE,
        HTLEFT => SDL_HITTEST_RESIZE_LEFT,
        HTRIGHT => SDL_HITTEST_RESIZE_RIGHT,
        HTTOP => SDL_HITTEST_RESIZE_TOP,
        HTTOPLEFT => SDL_HITTEST_RESIZE_TOPLEFT,
        HTTOPRIGHT => SDL_HITTEST_RESIZE_TOPRIGHT,
        HTBOTTOM => SDL_HITTEST_RESIZE_BOTTOM,
        HTBOTTOMLEFT => SDL_HITTEST_RESIZE_BOTTOMLEFT,
        HTBOTTOMRIGHT => SDL_HITTEST_RESIZE_BOTTOMRIGHT,
        _ => SDL_HITTEST_NORMAL,
    }
}

unsafe extern "C" fn hit_test(window: *mut SDL_Window, at: *const SDL_Point, data: *mut c_void) -> SDL_HitTestResult {
    // SAFETY: SDL passes a point that lives for the call.
    let at = unsafe { *at };
    let f = factor(window);
    // SAFETY: `data` is the `HitTest` that `set_window_hit_test` gave, the
    // only one to set this callback.
    let hit = unsafe { std::mem::transmute::<*mut c_void, HitTest>(data) };
    hit_result(hit(to_pixel(at.x.into(), f), to_pixel(at.y.into(), f)))
}

fn set_window_hit_test(window: *mut SDL_Window, f: HitTest) {
    // SAFETY: a live window or null; the data is a function, which lives for
    // the whole program.
    unsafe { SDL_SetWindowHitTest(window, Some(hit_test), f as *mut c_void) };
}

/// `f` takes client pixels and answers `HT*`. It is called from inside SDL,
/// possibly during any function of this file, so it must not hold anything
/// its caller may have borrowed.
pub fn set_hit_test(f: fn(i32, i32) -> u32) {
    set_window_hit_test(handle(), f);
}

/// Turns typing into [`Event::Text`] on or off; `caret` is where an input
/// method puts its window.
pub fn text_input(on: bool, caret: Option<RECT>) {
    text_input_to(MAIN, on, caret);
}

/// [`text_input`] for a given window. What a dialog asks holds for the windows
/// under it too, until it closes: the keyboard may be with one of them.
pub fn text_input_to(id: Id, on: bool, caret: Option<RECT>) {
    with_window(id, |w| w.text = on.then_some(caret));
    // Under a dialog it is kept for when the dialog closes.
    let covered = WINDOWS.with(|w| w.borrow().iter().any(|w| !w.popup && w.owner == Some(id)));
    if !covered {
        lend_text(id);
    }
}

/// Gives `from`, and if it is a dialog every window under it, the text input
/// asked for `from`.
fn lend_text(from: Id) {
    let Some(text) = with_window(from, |w| w.text) else { return };
    let mut next = Some(from);
    while let Some(id) = next {
        start_text(handle_of(id), text);
        next = with_window(id, |w| w.owner.filter(|_| !w.popup)).flatten();
    }
}

fn start_text(window: *mut SDL_Window, text: Option<Option<RECT>>) {
    let f = factor(window);
    let area = text.flatten().map(|r| SDL_Rect {
        x: to_point(r.left, f),
        y: to_point(r.top, f),
        w: to_point(r.right - r.left, f),
        h: to_point(r.bottom - r.top, f),
    });
    // SAFETY: a live window or null; the rectangle lives for the call.
    unsafe {
        if text.is_some() {
            SDL_SetTextInputArea(window, area.as_ref().map_or(null(), std::ptr::from_ref), 0);
            SDL_StartTextInput(window);
        } else {
            SDL_StopTextInput(window);
        }
    }
}

/// The part of `r` inside `w` x `h`, if any.
fn clip(r: RECT, w: i32, h: i32) -> Option<SDL_Rect> {
    let (x, y) = (r.left.max(0), r.top.max(0));
    let (cw, ch) = (r.right.min(w) - x, r.bottom.min(h) - y);
    (cw > 0 && ch > 0).then_some(SDL_Rect { x, y, w: cw, h: ch })
}

/// Shows `px`, `w` x `h` pixels of `0xFFRRGGBB`, in the main window. Only the
/// `dirty` rectangles are copied from it, unless the size changed; with none,
/// what was shown before is shown again.
pub fn present(px: &[u32], w: i32, h: i32, dirty: &[RECT]) {
    present_to(MAIN, px, w, h, dirty);
}

/// [`present`] for a given window. A dialog is shown by its first.
pub fn present_to(id: Id, px: &[u32], w: i32, h: i32, dirty: &[RECT]) {
    if w <= 0 || h <= 0 || px.len() < w as usize * h as usize {
        return;
    }
    let Some((window, renderer, (mut texture, tw, th), hidden)) =
        with_window(id, |s| (s.handle, s.renderer, s.texture, std::mem::take(&mut s.hidden)))
    else {
        return;
    };
    // SAFETY: our window, renderer and texture. Every upload reads inside
    // `px`: the rectangles are clipped to `w` x `h`, which `px` holds.
    unsafe {
        let new = texture.is_null() || (tw, th) != (w, h);
        if new {
            if !texture.is_null() {
                SDL_DestroyTexture(texture);
            }
            texture = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_XRGB8888, SDL_TEXTUREACCESS_STREAMING, w, h);
            with_window(id, |s| s.texture = (texture, w, h));
            if texture.is_null() {
                eprintln!("paintSimple: no picture can be shown: {}", error());
                return;
            }
            SDL_SetTextureScaleMode(texture, SDL_SCALEMODE_NEAREST);
            SDL_UpdateTexture(texture, null(), px.as_ptr().cast(), w * 4);
        } else {
            for r in dirty.iter().filter_map(|&r| clip(r, w, h)) {
                let from = px.as_ptr().add(r.y as usize * w as usize + r.x as usize);
                SDL_UpdateTexture(texture, &r, from.cast(), w * 4);
            }
        }
        // Before rendering: a hidden window has nothing to render to.
        if hidden {
            SDL_ShowWindow(window);
        }
        render(renderer, texture, w, h);
    }
}

/// # Safety
///
/// The renderer and its texture, `w` x `h`, are live.
unsafe fn render(renderer: *mut SDL_Renderer, texture: *mut SDL_Texture, w: i32, h: i32) {
    // Not stretched: during a resize the window and the picture differ.
    let to = SDL_FRect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    // SAFETY: the caller's; the rectangle lives for the call.
    unsafe {
        SDL_RenderClear(renderer);
        SDL_RenderTexture(renderer, texture, null(), &to);
        SDL_RenderPresent(renderer);
    }
}

/// Shows a window's picture again, if it has one.
fn show_again(id: Id) {
    if let Some((renderer, (texture, w, h))) = with_window(id, |s| (s.renderer, s.texture))
        && !texture.is_null()
    {
        // SAFETY: the window's own, which live as long as it is in the list.
        unsafe { render(renderer, texture, w, h) };
    }
}

fn system_cursor(p: SystemPointer) -> SDL_SystemCursor {
    match p {
        SystemPointer::Arrow => SDL_SYSTEM_CURSOR_DEFAULT,
        SystemPointer::IBeam => SDL_SYSTEM_CURSOR_TEXT,
        SystemPointer::Cross => SDL_SYSTEM_CURSOR_CROSSHAIR,
        SystemPointer::Move => SDL_SYSTEM_CURSOR_MOVE,
        SystemPointer::SizeNS => SDL_SYSTEM_CURSOR_NS_RESIZE,
        SystemPointer::SizeWE => SDL_SYSTEM_CURSOR_EW_RESIZE,
        SystemPointer::SizeNWSE => SDL_SYSTEM_CURSOR_NWSE_RESIZE,
        SystemPointer::SizeNESW => SDL_SYSTEM_CURSOR_NESW_RESIZE,
        SystemPointer::WaitArrow => SDL_SYSTEM_CURSOR_PROGRESS,
    }
}

/// A cursor shown pixel for pixel. SDL sizes a cursor in points and takes a
/// sharper picture as an alternate, so where a point is more than a pixel
/// the base is a smaller copy and the pixels are the alternate.
fn drawn_cursor(w: i32, h: i32, hot: (i32, i32), pixels: &[u32], f: f64) -> *mut SDL_Cursor {
    let full = surface(w, h, pixels);
    if full.is_null() {
        return null_mut();
    }
    let (sw, sh) = (to_point(w, f).max(1), to_point(h, f).max(1));
    let small: Vec<u32> =
        (0..sh).flat_map(|y| (0..sw).map(move |x| pixels[((y * h / sh) * w + x * w / sw) as usize])).collect();
    let base = if (sw, sh) == (w, h) { null_mut() } else { surface(sw, sh, &small) };
    // SAFETY: the surfaces are ours until destroyed here, while the pixels
    // under them live; SDL copies the pictures into the cursor.
    unsafe {
        let cursor = if base.is_null() {
            SDL_CreateColorCursor(full, hot.0, hot.1)
        } else {
            SDL_AddSurfaceAlternateImage(base, full);
            SDL_CreateColorCursor(base, to_point(hot.0, f).min(sw - 1), to_point(hot.1, f).min(sh - 1))
        };
        SDL_DestroySurface(base);
        SDL_DestroySurface(full);
        cursor
    }
}

pub fn set_pointer(p: Pointer<'_>) {
    let window = handle();
    let f = factor(window);
    let shape = match p {
        Pointer::System(s) => Shape::System(s),
        Pointer::Drawn { key, w, .. } => Shape::Drawn(key, to_point(w, f)),
    };
    let cursor = with(|s| s.cursors.get(&shape).copied()).flatten().unwrap_or_else(|| {
        let made = match p {
            // SAFETY: an ID of SDL's own.
            Pointer::System(s) => unsafe { SDL_CreateSystemCursor(system_cursor(s)) },
            Pointer::Drawn { w, h, hot, pixels, .. } => drawn_cursor(w, h, hot, pixels, f),
        };
        if !made.is_null() {
            with(|s| s.cursors.insert(shape, made));
        }
        made
    });
    if !cursor.is_null() {
        // SAFETY: a cursor of ours, alive until `close`.
        unsafe { SDL_SetCursor(cursor) };
    }
}

/// `f` gets what a nested wait ([`wait_nested`]) does not keep, input apart.
pub fn set_idle(f: Idle) {
    IDLE.set(Some(f));
}

/// Asks with the system's plain box and returns the button's place in
/// `buttons`; `cancel` if the box is closed or cannot be shown. `default` is
/// Enter's button and `cancel` Escape's.
// ponytail: SDL's box blocks (zenity on Wayland, a loop of its own on X11):
// the window is not repainted while it is up, and GNOME may call the program
// unresponsive. Milestone 4 replaces it with the program's own box.
pub fn message_box(text: &str, buttons: &[&str], default: usize, cancel: usize) -> usize {
    let text = c_string(text);
    let labels: Vec<CString> = buttons.iter().map(|b| c_string(b)).collect();
    let data: Vec<SDL_MessageBoxButtonData> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let mut flags = SDL_MessageBoxButtonFlags(0);
            if i == default {
                flags |= SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT;
            }
            if i == cancel {
                flags |= SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT;
            }
            SDL_MessageBoxButtonData { flags, buttonID: i as c_int, text: label.as_ptr() }
        })
        .collect();
    let b = SDL_MessageBoxData {
        flags: SDL_MESSAGEBOX_BUTTONS_LEFT_TO_RIGHT,
        window: handle(),
        title: c"paintSimple".as_ptr(),
        message: text.as_ptr(),
        numbuttons: data.len() as c_int,
        buttons: data.as_ptr(),
        colorScheme: null(),
    };
    let mut pressed = -1;
    // SAFETY: every pointer in `b` is to a local that lives for the call.
    if !unsafe { SDL_ShowMessageBox(&b, &mut pressed) } {
        eprintln!("paintSimple: no message box can be shown: {}", error());
        return cancel;
    }
    usize::try_from(pressed).ok().filter(|&i| i < buttons.len()).unwrap_or(cancel)
}

/// A file window's `"*.png;*.jpg"` as SDL takes it: `"png;jpg"`, or `"*"`.
fn sdl_pattern(pattern: &str) -> String {
    let parts: Vec<&str> = pattern.split(';').map(|p| p.trim().trim_start_matches("*.")).collect();
    if parts.contains(&"*") { "*".to_string() } else { parts.join(";") }
}

/// A file window's answer: the file and the type picked, `None` for Cancel,
/// or why there was no window.
type Answer = Result<Option<(PathBuf, Option<usize>)>, String>;

static ANSWER: Mutex<Option<Answer>> = Mutex::new(None);

/// SDL may call this on a thread of its own.
unsafe extern "C" fn answered(_: *mut c_void, files: *const *const c_char, filter: c_int) {
    let answer = if files.is_null() {
        // The error is this thread's, so it is read here.
        Err(error())
    } else {
        // SAFETY: a list of C strings ending in null, alive for the call.
        let first = unsafe { (!(*files).is_null()).then(|| CStr::from_ptr(*files)) };
        Ok(first.map(|f| (path_of(f), usize::try_from(filter).ok())))
    };
    *ANSWER.lock().expect("no panic holds this lock") = Some(answer);
    wake();
}

#[cfg(unix)]
fn path_of(s: &CStr) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(s.to_bytes()).into()
}

/// SDL gives UTF-8 on Windows.
#[cfg(not(unix))]
fn path_of(s: &CStr) -> PathBuf {
    s.to_string_lossy().into_owned().into()
}

/// Whether `id` is `own` or a popup of it, or of such a popup.
fn belongs(mut id: Id, own: Id) -> bool {
    while id != own {
        match with_window(id, |w| (w.popup, w.owner)) {
            Some((true, Some(owner))) => id = owner,
            _ => return false,
        }
    }
    true
}

/// Whether any window of the program has the keyboard.
fn program_focused() -> bool {
    WINDOWS.with(|w| w.borrow().iter().any(|w| w.focus))
}

/// How long a raised dialog has to get the keyboard.
const RAISE_WAIT: Duration = Duration::from_millis(100);

/// Raises `own` after a press elsewhere, and remembers to look.
fn raise_for_press(own: Id) {
    if RAISED.get().is_none_or(|(id, _)| id != own) {
        raise(own);
        RAISED.set(Some((own, Instant::now() + RAISE_WAIT)));
    }
}

/// A raise that was refused (sway) may leave `own` under a floating main
/// window, where the program looks frozen. A window shown anew is on top and
/// has the keyboard, at the price of its place.
fn show_anew_if_not_raised(own: Id) {
    if !RAISED.get().is_some_and(|(id, at)| id == own && Instant::now() >= at) {
        return;
    }
    RAISED.set(None);
    let Some((window, false)) = with_window(own, |w| (w.handle, w.focus || w.hidden)) else { return };
    // SAFETY: a live window. Its parent, modality, hit test and text input
    // stay with it.
    unsafe {
        SDL_HideWindow(window);
        SDL_ShowWindow(window);
    }
    show_again(own);
}

/// One step of a loop of its own, under a dialog (`own`) or a system window
/// (`None`). Waits as [`wait`] does, `until` included, then returns what
/// happened to `own` and its popups, which may be nothing.
///
/// Under a dialog the program's other windows may still get the keyboard (under
/// sway it follows the pointer), so their keys and text are returned as
/// `own`'s, and `own` gets [`Event::Focus`] only as the program as a whole
/// loses the keyboard or gets it back. A press on another window raises `own`;
/// if it has not the keyboard soon after, it is hidden and shown again. That
/// press is also returned as `own`'s, at (-1, -1), outside its client area, so
/// that `own` can close what an outside press closes, such as an open list.
///
/// Of the rest: input is dropped; another window's picture is shown again here;
/// and all else, [`Event::Wake`] included, goes to [`set_idle`]'s function. A
/// request to close another window is ignored: under a dialog it is dropped
/// here, under a system window the function gets it and ignores it.
pub fn wait_nested(own: Option<Id>, until: Option<Instant>) -> Vec<(Id, Event)> {
    let look = RAISED.get().filter(|&(id, _)| own == Some(id)).map(|(_, at)| at);
    let focused = program_focused();
    let mut mine = Vec::new();
    for (id, e) in wait([until, look].into_iter().flatten().min()) {
        if let Some(own) = own {
            if matches!(e, Event::Focus(true)) && id == own {
                // The raise worked.
                RAISED.set(None);
            }
            if belongs(id, own) {
                if !matches!(e, Event::Focus(_)) {
                    mine.push((id, e));
                }
                continue;
            }
            if matches!(e, Event::Key { .. } | Event::Text(_)) {
                mine.push((own, e));
                continue;
            }
        }
        match e {
            Event::Button { button, down: true, clicks, mods, time, .. } => {
                if let Some(own) = own {
                    raise_for_press(own);
                    // Where it was in the other window means nothing to `own`.
                    mine.push((own, Event::Button { button, down: true, clicks, x: -1, y: -1, mods, time }));
                }
            }
            Event::Move { .. } | Event::Button { .. } | Event::Wheel { .. } | Event::Key { .. } | Event::Text(_) => {}
            Event::Close if own.is_some() => {}
            Event::Exposed if id != MAIN => show_again(id),
            e => {
                if let Some(idle) = IDLE.get() {
                    idle(id, e);
                }
            }
        }
    }
    if let Some(own) = own {
        let now = program_focused();
        if now != focused {
            mine.push((own, Event::Focus(now)));
        }
        show_anew_if_not_raised(own);
    }
    mine
}

/// Waits in a loop of its own for `answer`.
fn wait_for<T>(mut answer: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(a) = answer() {
            return a;
        }
        // Not without a deadline: the portal answers over D-Bus, which SDL
        // reads only when it pumps, and an idle wait pumps for it only every
        // three seconds.
        wait_nested(None, Some(Instant::now() + Duration::from_millis(50)));
    }
}

/// Where a file window starts, as SDL takes it. A folder ends in a
/// separator, or SDL reads its last part as a file's name and opens the
/// folder above it.
fn start_at(path: &Path) -> CString {
    let path = if path.is_dir() { path.join("") } else { path.to_path_buf() };
    c_string(&path.to_string_lossy())
}

fn file_window(
    kind: SDL_FileDialogType,
    title: &str,
    types: &[(String, String)],
    location: Option<&Path>,
) -> Option<(PathBuf, Option<usize>)> {
    let title = c_string(title);
    let location = location.map(start_at);
    let strings: Vec<(CString, CString)> =
        types.iter().map(|(name, pattern)| (c_string(name), c_string(&sdl_pattern(pattern)))).collect();
    let filters: Vec<SDL_DialogFileFilter> =
        strings.iter().map(|(n, p)| SDL_DialogFileFilter { name: n.as_ptr(), pattern: p.as_ptr() }).collect();
    *ANSWER.lock().expect("no panic holds this lock") = None;
    // SAFETY: the strings and filters live until the answer has come, which
    // this function waits for; the properties are SDL's to read in the call.
    unsafe {
        let props = SDL_CreateProperties();
        SDL_SetPointerProperty(props, SDL_PROP_FILE_DIALOG_WINDOW_POINTER, handle().cast());
        SDL_SetPointerProperty(props, SDL_PROP_FILE_DIALOG_FILTERS_POINTER, filters.as_ptr().cast_mut().cast());
        SDL_SetNumberProperty(props, SDL_PROP_FILE_DIALOG_NFILTERS_NUMBER, filters.len() as i64);
        SDL_SetStringProperty(props, SDL_PROP_FILE_DIALOG_TITLE_STRING, title.as_ptr());
        if let Some(l) = &location {
            SDL_SetStringProperty(props, SDL_PROP_FILE_DIALOG_LOCATION_STRING, l.as_ptr());
        }
        SDL_ShowFileDialogWithProperties(kind, Some(answered), null_mut(), props);
        SDL_DestroyProperties(props);
    }
    wait_for(|| ANSWER.lock().expect("no panic holds this lock").take()).unwrap_or_else(|e| {
        eprintln!("paintSimple: no file window can be shown: {e}");
        None
    })
}

/// The system's Open window; `types` are names and `"*.a;*.b"` patterns.
pub fn open_file(title: &str, types: &[(String, String)], folder: Option<&Path>) -> Option<PathBuf> {
    file_window(SDL_FILEDIALOG_OPENFILE, title, types, folder).map(|(p, _)| p)
}

/// The system's Save window, starting at `path` (a folder, or a folder and a
/// name). Also returns the type picked, where the system tells.
pub fn save_file(title: &str, types: &[(String, String)], path: Option<&Path>) -> Option<(PathBuf, Option<usize>)> {
    file_window(SDL_FILEDIALOG_SAVEFILE, title, types, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [f32; 5] = [1.0, 1.25, 1.8, 2.0, 3.0];

    #[test]
    fn every_pixel_survives_the_points() {
        for scale in SCALES {
            // SDL has the scale as an f32; the compositor's is exact.
            let (f, exact) = (f64::from(scale), (f64::from(scale) * 100.0).round() / 100.0);
            for px in 0..4000 {
                // A position, as Wayland sends it: the nearest 1/256 point,
                // or the one below.
                let point = f64::from(px) / exact * 256.0;
                for sent in [point.round(), point.floor()] {
                    assert_eq!(to_pixel(sent / 256.0, f), px, "scale {scale}");
                }
                // A length going out: within half a point.
                let back = f64::from(to_point(px, f)) * f;
                assert!((back - f64::from(px)).abs() <= f / 2.0 + 1e-3, "{px} at scale {scale}");
            }
        }
    }

    #[test]
    fn keys() {
        let vk = |k| virtual_key(k, true);
        assert_eq!(vk(SDLK_A), Some(VIRTUAL_KEY(u16::from(b'A'))));
        assert_eq!(vk(SDLK_Z), Some(VIRTUAL_KEY(u16::from(b'Z'))));
        assert_eq!(vk(SDLK_0), Some(VIRTUAL_KEY(u16::from(b'0'))));
        assert_eq!(vk(SDLK_EQUALS), Some(VK_OEM_PLUS));
        assert_eq!(vk(SDLK_PLUS), Some(VK_OEM_PLUS));
        assert_eq!(vk(SDLK_KP_PLUS), Some(VK_ADD));
        assert_eq!(vk(SDLK_KP_ENTER), Some(VK_RETURN));
        assert_eq!(vk(SDLK_F11), Some(VK_F11));
        assert_eq!(vk(SDLK_KP_4), None);
        assert_eq!(virtual_key(SDLK_KP_4, false), Some(VK_LEFT));
        assert_eq!(vk(SDLK_LSHIFT), None);
        assert_eq!((vk(SDLK_LALT), vk(SDLK_RALT)), (Some(VK_MENU), Some(VK_MENU)));
        // `commands::accelerator` knows the codes by number.
        let ctrl = crate::commands::KeyMods { ctrl: true, shift: false, alt: false };
        let keys = [
            SDLK_PAGEUP,
            SDLK_PAGEDOWN,
            SDLK_INSERT,
            SDLK_COMMA,
            SDLK_PERIOD,
            SDLK_LEFTBRACKET,
            SDLK_RIGHTBRACKET,
            SDLK_EQUALS,
            SDLK_MINUS,
            SDLK_KP_PLUS,
            SDLK_KP_MINUS,
        ];
        for k in keys {
            assert!(crate::commands::accelerator(vk(k).unwrap().0, ctrl).is_some(), "{}", k.0);
        }
    }

    #[test]
    fn patterns_hits_and_clips() {
        assert_eq!(sdl_pattern("*.png;*.jpg"), "png;jpg");
        assert_eq!(sdl_pattern("*.tar.gz"), "tar.gz");
        assert_eq!(sdl_pattern("*.*"), "*");
        assert!(hit_result(HTCAPTION) == SDL_HITTEST_DRAGGABLE);
        assert!(hit_result(HTBOTTOMRIGHT) == SDL_HITTEST_RESIZE_BOTTOMRIGHT);
        for ht in [HTCLIENT, HTCLOSE, HTMAXBUTTON, HTSYSMENU, HTNOWHERE] {
            assert!(hit_result(ht) == SDL_HITTEST_NORMAL, "{ht}");
        }
        let folder = std::env::temp_dir();
        let start = |p: &Path| start_at(p).into_string().unwrap();
        assert!(start(&folder).ends_with(std::path::MAIN_SEPARATOR));
        assert!(start(&folder.join("no such file.png")).ends_with("no such file.png"));
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let c = clip(r(-5, 2, 20, 8), 10, 6).unwrap();
        assert_eq!((c.x, c.y, c.w, c.h), (0, 2, 10, 4));
        assert!(clip(r(10, 0, 12, 4), 10, 6).is_none());
    }

    fn push(mut e: SDL_Event) {
        // SAFETY: SDL copies the event.
        assert!(unsafe { SDL_PushEvent(&mut e) }, "{}", error());
    }

    /// The pixels the renderer holds.
    fn shown() -> Vec<u32> {
        let renderer = with(|w| w.renderer).unwrap();
        // SAFETY: our renderer; both surfaces are read and destroyed here,
        // and each row read lies inside the converted surface.
        unsafe {
            let read = SDL_RenderReadPixels(renderer, null());
            let s = SDL_ConvertSurface(read, SDL_PIXELFORMAT_XRGB8888);
            let (w, h, pitch) = ((*s).w as usize, (*s).h as usize, (*s).pitch as usize);
            let px = (0..h)
                .flat_map(|y| std::slice::from_raw_parts((*s).pixels.cast::<u8>().add(y * pitch).cast::<u32>(), w))
                .map(|p| p & 0x00FF_FFFF)
                .collect();
            SDL_DestroySurface(s);
            SDL_DestroySurface(read);
            px
        }
    }

    thread_local! {
        static IDLED: RefCell<Vec<(Id, Event)>> = const { RefCell::new(Vec::new()) };
    }

    #[test]
    fn popups_and_rooms() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let t = |s: SDL_Rect| (s.x, s.y, s.w, s.h);
        for scale in SCALES {
            let f = f64::from(scale);
            for px in 1..2000 {
                // SDL's pixel size of that many points, at the exact scale.
                let exact = (f * 100.0).round() / 100.0;
                let got = (f64::from(points_over(px, f)) * exact).round() as i32;
                assert!(got >= px && got <= px + 2, "{px} at {scale}: {got}");
            }
        }
        let at = r(9, 18, 109, 68);
        assert_eq!(t(popup_points(at, 1.0)), (9, 18, 100, 50));
        assert_eq!(t(popup_points(at, 1.25)), (7, 14, 80, 40));
        assert_eq!(t(popup_points(at, f64::from(1.8_f32))), (5, 10, 56, 28));
        assert_eq!(points_over(9, f64::from(1.8_f32)), 5);
        let usable = SDL_Rect { x: 0, y: 30, w: 1000, h: 700 };
        assert_eq!(room_of(usable, (100, 50), 1.0), r(-100, -20, 900, 680));
        assert_eq!(room_of(usable, (100, 50), 1.25), r(-125, -25, 1125, 850));
        assert_eq!(room_of(usable, (100, 50), f64::from(1.8_f32)), r(-180, -36, 1620, 1224));
    }

    /// Popups and dialogs beside the open main window.
    fn more_windows() {
        let key = |id: Id| SDL_KeyboardEvent {
            r#type: SDL_EVENT_KEY_DOWN,
            windowID: SDL_WindowID(id.0),
            key: SDLK_A,
            down: true,
            ..Default::default()
        };
        let press = |sdl: SDL_WindowID| SDL_MouseButtonEvent {
            r#type: SDL_EVENT_MOUSE_BUTTON_DOWN,
            windowID: sdl,
            button: SDL_BUTTON_LEFT as u8,
            down: true,
            clicks: 1,
            ..Default::default()
        };
        let close_of = |sdl: SDL_WindowID| SDL_WindowEvent {
            r#type: SDL_EVENT_WINDOW_CLOSE_REQUESTED,
            windowID: sdl,
            ..Default::default()
        };
        let main = with(|w| w.sdl).unwrap();
        let drain = || while !wait(Some(Instant::now())).is_empty() {};

        let dialog = open_dialog(MAIN, "dialog", 40, 30, |_, _| HTCAPTION).unwrap();
        let popup = open_popup(dialog, RECT { left: 5, top: 6, right: 25, bottom: 16 }).unwrap();
        assert_ne!(dialog, popup);
        assert_eq!(size_of(dialog), (40, 30));
        assert_eq!(rect_of(popup), RECT { left: 5, top: 6, right: 25, bottom: 16 });
        // SAFETY: live windows.
        let hidden = |id| unsafe { SDL_GetWindowFlags(handle_of(id)) & SDL_WINDOW_HIDDEN != 0 };
        assert!(hidden(dialog));
        for (id, w, h) in [(dialog, 40, 30), (popup, 20, 10)] {
            let px = vec![0xFF12_3456; (w * h) as usize];
            present_to(id, &px, w, h, &[]);
            assert!(!hidden(id));
            assert_eq!(with_window(id, |s| (s.texture.1, s.texture.2)), Some((w, h)));
        }
        resize_dialog(dialog, 50, 35);
        assert_eq!(size_of(dialog), (50, 35));
        raise(dialog);
        text_input_to(dialog, true, None);
        text_input_to(dialog, false, None);
        drain();

        push(SDL_Event { key: key(dialog) });
        push(SDL_Event { button: press(SDL_WindowID(popup.0)) });
        let got = wait(None);
        assert_eq!(got.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [dialog, popup]);

        // Under the dialog: its own and its popup's come back, a press on the
        // main window as a press outside the dialog, the main window's other
        // input and request to close are dropped, the rest is idle's.
        IDLED.with(|i| i.take());
        push(SDL_Event { key: key(dialog) });
        push(SDL_Event { window: close_of(SDL_WindowID(popup.0)) });
        push(SDL_Event { button: press(main) });
        push(SDL_Event { window: close_of(main) });
        push(SDL_Event {
            window: SDL_WindowEvent { r#type: SDL_EVENT_WINDOW_MOUSE_LEAVE, windowID: main, ..Default::default() },
        });
        let got = wait_nested(Some(dialog), None);
        assert_eq!(got.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [dialog, popup, dialog]);
        assert_eq!(got[1].1, Event::Close);
        let outside = |e: &Event| matches!(e, Event::Button { down: true, x: -1, y: -1, .. });
        assert!(outside(&got[2].1), "{:?}", got[2].1);
        assert_eq!(IDLED.with(|i| i.take()), [(MAIN, Event::Leave)]);
        // A message box over the dialog: the dialog is now another window.
        let inner = open_dialog(dialog, "box", 20, 20, |_, _| HTCLIENT).unwrap();
        drain();
        push(SDL_Event { button: press(SDL_WindowID(dialog.0)) });
        push(SDL_Event { window: close_of(SDL_WindowID(dialog.0)) });
        let got = wait_nested(Some(inner), Some(Instant::now()));
        assert!(matches!(&got[..], [(id, e)] if *id == inner && outside(e)), "{got:?}");
        let until = Instant::now() + Duration::from_millis(30);
        while Instant::now() < until {
            assert_eq!(wait_nested(Some(inner), Some(until)), []);
        }

        keys_and_focus_under_a_dialog(dialog, inner);
        let dialog = open_dialog(MAIN, "again", 40, 30, |_, _| HTCLIENT).unwrap();
        let popup = open_popup(dialog, RECT { left: 5, top: 6, right: 25, bottom: 16 }).unwrap();
        let inner = open_dialog(dialog, "box", 20, 20, |_, _| HTCLIENT).unwrap();
        drain();

        // Closing takes what a window owns along, and drops what is queued.
        push(SDL_Event { key: key(popup) });
        push(SDL_Event { key: key(inner) });
        close_window(dialog);
        assert_eq!(wait(Some(Instant::now())).iter().filter(|(_, e)| matches!(e, Event::Key { .. })).count(), 0);
        for id in [dialog, popup, inner] {
            assert_eq!(size_of(id), (0, 0));
            present_to(id, &[0; 4], 2, 2, &[]);
            raise(id);
            close_window(id);
        }
        assert!(open_popup(dialog, RECT { left: 0, top: 0, right: 4, bottom: 4 }).is_err());
        assert!(open_dialog(popup, "none", 4, 4, |_, _| HTCLIENT).is_err());
        assert_eq!(WINDOWS.with(|w| w.borrow().len()), 1);
        assert_eq!(size(), (64, 48));
        // One left open goes with the main window.
        open_popup(MAIN, RECT { left: 0, top: 0, right: 4, bottom: 4 }).unwrap();
        drain();
    }

    /// One test, since SDL wants one thread.
    #[test]
    fn a_window() {
        // Over any SDL_VIDEO_DRIVER in the environment: this test must not
        // open a window on a desktop.
        // SAFETY: static strings.
        unsafe { SDL_SetHintWithPriority(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr(), SDL_HINT_OVERRIDE) };
        open(&Options {
            title: "test".to_string(),
            size: Some((64, 48)),
            position: Some((0, 0)),
            min_size: (16, 16),
            maximized: false,
            topmost: false,
            activate: false,
        })
        .unwrap();
        show();
        assert_eq!(size(), (64, 48));
        assert_eq!(scale(), 1.0);
        assert!(screen_height() > 0 && memory_mb() > 0);
        assert_eq!(double_click_ms(), 500);
        assert_eq!(placement().size, (64, 48));

        let mut px: Vec<u32> = (0..64 * 48).map(|i| 0xFF00_0000 | i).collect();
        let want = |px: &[u32]| px.iter().map(|p| p & 0x00FF_FFFF).collect::<Vec<_>>();
        present(&px, 64, 48, &[]);
        assert_eq!(shown(), want(&px));
        // Only what is named dirty is copied.
        let before = want(&px);
        px.fill(0xFFFF_FFFF);
        present(&px, 64, 48, &[RECT { left: 1, top: 2, right: 3, bottom: 4 }]);
        let after = shown();
        let changed: Vec<usize> = (0..after.len()).filter(|&i| after[i] != before[i]).collect();
        assert_eq!(changed, [2 * 64 + 1, 2 * 64 + 2, 3 * 64 + 1, 3 * 64 + 2]);

        set_pointer(Pointer::System(SystemPointer::Cross));
        set_pointer(Pointer::Drawn { key: 1, w: 8, h: 8, hot: (3, 3), pixels: &[0xFF00_0000; 64] });
        set_title("a\0b");
        set_hit_test(|_, _| HTCLIENT);
        text_input(true, Some(RECT { left: 1, top: 1, right: 2, bottom: 9 }));
        text_input(false, None);

        // Whatever opening the window queued.
        while !wait(Some(Instant::now())).is_empty() {}

        let id = with(|w| w.sdl).unwrap();
        let key = SDL_KeyboardEvent {
            r#type: SDL_EVENT_KEY_DOWN,
            windowID: id,
            key: SDLK_KP_PLUS,
            r#mod: SDL_KMOD_LSHIFT,
            down: true,
            timestamp: 5,
            ..Default::default()
        };
        push(SDL_Event { key });
        push(SDL_Event {
            text: SDL_TextInputEvent {
                r#type: SDL_EVENT_TEXT_INPUT,
                windowID: id,
                text: c"+".as_ptr(),
                ..Default::default()
            },
        });
        let motion = SDL_MouseMotionEvent {
            r#type: SDL_EVENT_MOUSE_MOTION,
            windowID: id,
            state: SDL_BUTTON_RMASK,
            x: 10.5,
            y: 20.0,
            timestamp: 7,
            ..Default::default()
        };
        push(SDL_Event { motion });
        push(SDL_Event {
            button: SDL_MouseButtonEvent {
                r#type: SDL_EVENT_MOUSE_BUTTON_DOWN,
                windowID: id,
                button: SDL_BUTTON_MIDDLE as u8,
                down: true,
                clicks: 2,
                x: 1.0,
                y: 2.0,
                timestamp: 8,
                ..Default::default()
            },
        });
        push(SDL_Event {
            wheel: SDL_MouseWheelEvent {
                r#type: SDL_EVENT_MOUSE_WHEEL,
                windowID: id,
                y: -1.0,
                mouse_x: 3.0,
                mouse_y: 4.0,
                ..Default::default()
            },
        });
        for r#type in [SDL_EVENT_WINDOW_FOCUS_LOST, SDL_EVENT_WINDOW_CLOSE_REQUESTED] {
            push(SDL_Event { window: SDL_WindowEvent { r#type, windowID: id, ..Default::default() } });
        }
        // Another window's events are not this one's.
        push(SDL_Event { motion: SDL_MouseMotionEvent { windowID: SDL_WindowID(id.0 + 1), ..motion } });
        let mods = Mods { shift: true, ..Default::default() };
        let held = Held { right: true, ..Default::default() };
        let t = Duration::from_nanos;
        assert_eq!(
            wait(None),
            [
                (MAIN, Event::Key { vk: VK_ADD, down: true, repeat: false, mods }),
                (MAIN, Event::Text("+".to_string())),
                (MAIN, Event::Move { x: 10, y: 20, buttons: held, mods, time: t(7) }),
                (
                    MAIN,
                    Event::Button { button: MouseButton::Middle, down: true, clicks: 2, x: 1, y: 2, mods, time: t(8) }
                ),
                (MAIN, Event::Wheel { dx: 0.0, dy: -1.0, x: 3, y: 4, mods }),
                (MAIN, Event::Focus(false)),
                (MAIN, Event::Close),
            ]
        );

        let waker = std::thread::spawn(wake);
        assert_eq!(wait(None), [(MAIN, Event::Wake)]);
        waker.join().unwrap();
        let until = Instant::now() + Duration::from_millis(30);
        assert_eq!(wait(Some(until)), []);
        assert!(Instant::now() >= until);

        // While a file window is up, input is dropped and Close is not.
        set_idle(|id, e| IDLED.with(|i| i.borrow_mut().push((id, e))));
        push(SDL_Event { key });
        push(SDL_Event {
            window: SDL_WindowEvent { r#type: SDL_EVENT_WINDOW_CLOSE_REQUESTED, windowID: id, ..Default::default() },
        });
        let mut asked = 0;
        wait_for(|| {
            asked += 1;
            (asked > 1).then_some(())
        });
        assert_eq!(IDLED.with(|i| i.take()), [(MAIN, Event::Close)]);

        // An answer that wakes nothing, as the portal's waits unread, is
        // still seen soon.
        let ready = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let set = ready.clone();
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            set.store(true, std::sync::atomic::Ordering::Release);
        });
        let asked_at = Instant::now();
        wait_for(|| ready.load(std::sync::atomic::Ordering::Acquire).then_some(()));
        assert!(asked_at.elapsed() < Duration::from_millis(500), "{:?}", asked_at.elapsed());
        later.join().unwrap();

        more_windows();

        close();
        assert_eq!(size(), (0, 0));
        assert!(WINDOWS.with(|w| w.borrow().is_empty()));
    }

    fn keys_and_focus_under_a_dialog(dialog: Id, inner: Id) {
        close_window(inner);
        let main = with(|w| w.sdl).unwrap();
        let drain = || while !wait(Some(Instant::now())).is_empty() {};
        let window = |r#type, id| SDL_Event { window: SDL_WindowEvent { r#type, windowID: id, ..Default::default() } };
        let gained = |sdl| push(window(SDL_EVENT_WINDOW_FOCUS_GAINED, sdl));
        let lost = |sdl| push(window(SDL_EVENT_WINDOW_FOCUS_LOST, sdl));
        let step = || wait_nested(Some(dialog), Some(Instant::now()));
        let of_dialog = SDL_WindowID(dialog.0);

        // Typing at the main window is the dialog's.
        drain();
        push(SDL_Event {
            key: SDL_KeyboardEvent {
                r#type: SDL_EVENT_KEY_DOWN,
                windowID: main,
                key: SDLK_A,
                down: true,
                ..Default::default()
            },
        });
        push(SDL_Event {
            text: SDL_TextInputEvent {
                r#type: SDL_EVENT_TEXT_INPUT,
                windowID: main,
                text: c"a".as_ptr(),
                ..Default::default()
            },
        });
        let got = step();
        assert!(matches!(got[..], [(a, Event::Key { .. }), (b, Event::Text(_))] if a == dialog && b == dialog));

        // The keyboard moving between the program's windows is not told.
        lost(main);
        gained(of_dialog);
        drain();
        lost(of_dialog);
        gained(main);
        assert_eq!(step(), []);
        lost(main);
        assert_eq!(step(), [(dialog, Event::Focus(false))]);
        gained(main);
        assert_eq!(step(), [(dialog, Event::Focus(true))]);

        // A press elsewhere, and no keyboard after it: shown anew.
        push(SDL_Event {
            button: SDL_MouseButtonEvent {
                r#type: SDL_EVENT_MOUSE_BUTTON_DOWN,
                windowID: main,
                button: SDL_BUTTON_LEFT as u8,
                down: true,
                ..Default::default()
            },
        });
        step();
        assert!(RAISED.get().is_some());
        let end = Instant::now() + Duration::from_secs(2);
        while RAISED.get().is_some() {
            assert!(Instant::now() < end);
            wait_nested(Some(dialog), Some(end));
        }
        // SAFETY: a live window.
        assert!(unsafe { SDL_GetWindowFlags(handle_of(dialog)) } & SDL_WINDOW_HIDDEN == 0);
        drain();

        // What a dialog asks of text input holds under it, and the main
        // window gets its own back.
        // SAFETY: a live window or null.
        let typing = |id| unsafe { SDL_TextInputActive(handle_of(id)) };
        text_input_to(dialog, true, None);
        assert!(typing(dialog) && typing(MAIN));
        text_input(false, None);
        assert!(typing(MAIN));
        let over = open_dialog(dialog, "over", 8, 8, |_, _| HTCLIENT).unwrap();
        assert!(!typing(dialog) && !typing(MAIN));
        close_window(over);
        assert!(typing(dialog) && typing(MAIN));
        text_input(true, None);
        text_input_to(dialog, false, None);
        assert!(!typing(MAIN));
        close_window(dialog);
        assert!(typing(MAIN));
        text_input(false, None);
        assert!(!typing(MAIN));
    }

    /// The pattern of [`shows_in_a_private_sway`], which the script that runs
    /// it computes too.
    fn pattern(x: i32, y: i32, w: i32, h: i32) -> u32 {
        match () {
            _ if x == 0 || y == 0 || x == w - 1 || y == h - 1 => 0xFFFF_0000,
            _ if x < 64 && y < 64 => {
                if (x + y) % 2 == 0 {
                    0xFF00_0080
                } else {
                    0xFFFF_FFFF
                }
            }
            _ => 0xFFC0_C0C0,
        }
    }

    /// Wakes the loop from another thread again and again while popups open and
    /// close, which on X11 ended the program. Run it only in a sway of one's
    /// own. It is short because sway 1.9 segfaults sooner or later under so
    /// many windows, wake-ups or none, and the X server goes with it: a broken
    /// X connection is that.
    #[test]
    #[ignore = "opens a window: run it in a private sway"]
    fn wakes_while_popups_close() {
        assert!(std::env::var_os("PAINTSIMPLE_PRIVATE_SWAY").is_some(), "not in a private sway");
        // SAFETY: as in `shows_in_a_private_sway`.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "disabled:") };
        open(&Options {
            title: "window test".to_string(),
            size: Some((600, 400)),
            position: None,
            min_size: (100, 100),
            maximized: false,
            topmost: false,
            activate: true,
        })
        .unwrap();
        show();
        draw(MAIN);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        // Pauses of uneven length up to a millisecond, so that the main thread
        // gets to wait, and a wake-up to fall at any point of its turn. The
        // other threads make the processor take the waker off in the middle.
        let waker = std::thread::spawn(move || {
            let mut n = 0u64;
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                wake();
                n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let pause = Duration::from_micros((n >> 40) % 1000);
                let from = Instant::now();
                while from.elapsed() < pause {}
            }
        });
        let busy: Vec<_> = (0..2 * std::thread::available_parallelism().map_or(8, usize::from))
            .map(|_| {
                let stopped = stop.clone();
                std::thread::spawn(move || while !stopped.load(std::sync::atomic::Ordering::Relaxed) {})
            })
            .collect();
        let end = Instant::now() + Duration::from_secs(2);
        let mut popups = 0;
        while Instant::now() < end {
            // Mostly bare popups, which come and go fast enough to meet a
            // wake-up; now and then one as the menus have it.
            let real = (popups % 100 == 0)
                .then(|| open_popup(MAIN, RECT { left: 20, top: 20, right: 120, bottom: 120 }).unwrap());
            // SAFETY: a live parent; the window is destroyed once, below.
            let bare = unsafe {
                SDL_CreatePopupWindow(handle(), 20, 20, 100, 100, SDL_WINDOW_POPUP_MENU | SDL_WINDOW_NOT_FOCUSABLE)
            };
            assert!(!bare.is_null(), "{}", error());
            if let Some(popup) = real {
                draw(popup);
            }
            for i in 0..popups % 4 + 1 {
                wait(Some(Instant::now() + Duration::from_micros(300 * (popups + i) % 2000)));
            }
            // SAFETY: made above.
            unsafe { destroy_window(bare) };
            if let Some(popup) = real {
                close_window(popup);
            }
            popups += 1;
            if popups % 100 == 0 {
                println!("{popups} popups");
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        waker.join().unwrap();
        busy.into_iter().for_each(|t| t.join().unwrap());
        println!("done: {popups} popups");
        // SDL's own handlers of the meantime are gone again.
        #[cfg(target_os = "linux")]
        // SAFETY: a static C string.
        if unsafe { CStr::from_ptr(SDL_GetCurrentVideoDriver()) } == c"x11" {
            let ours = set_x_error_handler(report_x_error).flatten().map(|f| f as *const () as usize);
            assert_eq!(ours, Some(report_x_error as *const () as usize));
        }
        close();
    }

    /// Draws [`pattern`] over the whole of a window.
    fn draw(id: Id) {
        let (w, h) = size_of(id);
        let px: Vec<u32> = (0..h).flat_map(|y| (0..w).map(move |x| pattern(x, y, w, h))).collect();
        present_to(id, &px, w, h, &[]);
    }

    /// Shows a pattern for thirty seconds and prints what happens. A right
    /// press opens a popup past the right edge, a left press in it closes it
    /// while the button is down; a middle press opens a dialog, which its top
    /// drags and any later press in the main window raises; F toggles fullscreen.
    /// With `PAINTSIMPLE_NESTED` set, the dialog is waited under as a real one
    /// is. Run it only in a sway of one's own.
    #[test]
    #[ignore = "opens a window: run it in a private sway"]
    fn shows_in_a_private_sway() {
        assert!(std::env::var_os("PAINTSIMPLE_PRIVATE_SWAY").is_some(), "not in a private sway");
        // SAFETY: the script runs this test alone, before SDL starts. An
        // address that cannot be reached keeps any portal from putting a
        // window on the user's desktop; with none set, libdbus finds the
        // user's bus by itself.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "disabled:") };
        open(&Options {
            title: "window test".to_string(),
            size: Some((600, 400)),
            position: None,
            min_size: (100, 100),
            maximized: false,
            topmost: false,
            activate: true,
        })
        .unwrap();
        show();
        let end = Instant::now() + Duration::from_secs(30);
        let (mut popup, mut dialog) = (None, None);
        let mut last = (0, 0);
        while Instant::now() < end {
            let (w, h) = size();
            if last != (w, h) {
                println!("size {w} {h} scale {} factor {} room {:?}", scale(), factor(handle()), room());
                last = (w, h);
            }
            draw(MAIN);
            let events = match dialog {
                Some(d) if std::env::var_os("PAINTSIMPLE_NESTED").is_some() => wait_nested(Some(d), Some(end)),
                _ => wait(Some(end)),
            };
            for (id, e) in events {
                let name = match Some(id) {
                    _ if id == MAIN => "main",
                    i if i == popup => "popup",
                    i if i == dialog => "dialog",
                    _ => "closed",
                };
                match e {
                    Event::Move { x, y, .. } => println!("{name} move {x} {y}"),
                    Event::Button { button, down, x, y, .. } => {
                        println!("{name} button {button:?} {down} {x} {y}");
                        match (name, button, down) {
                            ("main", MouseButton::Right, true) if popup.is_none() => {
                                let (w, _) = size();
                                let r = RECT { left: w - 101, top: 41, right: w + 100, bottom: 192 };
                                let from = Instant::now();
                                let p = open_popup(MAIN, r).unwrap();
                                let opened = from.elapsed();
                                draw(p);
                                println!(
                                    "popup asked {r:?} got {:?} size {:?} opened {opened:?} presented {:?}",
                                    rect_of(p),
                                    size_of(p),
                                    from.elapsed()
                                );
                                popup = Some(p);
                            }
                            ("popup", MouseButton::Left, true) => {
                                close_window(id);
                                popup = None;
                                println!("popup closed");
                            }
                            ("main", MouseButton::Middle, true) if dialog.is_none() => {
                                let d =
                                    open_dialog(MAIN, "dialog", 301, 201, |_, y| if y < 40 { HTCAPTION } else { 1 })
                                        .unwrap();
                                draw(d);
                                // SAFETY: a live window.
                                let flags = unsafe { SDL_GetWindowFlags(handle_of(d)) };
                                println!("dialog size {:?} modal {}", size_of(d), flags & SDL_WINDOW_MODAL != 0);
                                text_input_to(d, true, None);
                                dialog = Some(d);
                            }
                            // As `wait_nested` does; sway lets the press
                            // through to the main window, modal or not.
                            ("main", _, true) => {
                                if let Some(d) = dialog {
                                    raise(d);
                                }
                            }
                            _ => {}
                        }
                    }
                    Event::Key { vk, down: true, .. } if vk.0 == u16::from(b'F') => {
                        set_fullscreen(!is_fullscreen());
                        println!("fullscreen {} size {:?}", is_fullscreen(), size());
                    }
                    Event::Exposed if id != MAIN => {
                        draw(id);
                        // SAFETY: a live window or null.
                        unsafe {
                            println!(
                                "{name} exposed: modal {} parent {} typing {}",
                                SDL_GetWindowFlags(handle_of(id)) & SDL_WINDOW_MODAL != 0,
                                !SDL_GetWindowParent(handle_of(id)).is_null(),
                                SDL_TextInputActive(handle_of(id))
                            );
                        }
                    }
                    Event::Wake => {}
                    other => println!("{name} {other:?}"),
                }
            }
        }
        close();
    }
}
