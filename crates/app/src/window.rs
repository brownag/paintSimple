//! The window, its input and what is shown in it, through SDL3. This is the
//! only file that calls SDL, and no SDL type leaves it.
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
use std::sync::Mutex;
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

/// What happened. Positions are client pixels; `time` is on [`now`]'s clock.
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

/// The state of one window. Milestone 4 keeps one of these for each window
/// ID, for its popups and dialogs.
struct Window {
    id: SDL_WindowID,
    handle: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
    /// The picture shown and its size; null until [`present`].
    texture: (*mut SDL_Texture, i32, i32),
    cursors: HashMap<Shape, *mut SDL_Cursor>,
    /// The modifiers as of the last key event handled.
    mods: Mods,
    normal: Placed,
}

type HitTest = fn(i32, i32) -> u32;

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    // Apart from `WINDOW`, so that SDL can call back while it is borrowed.
    static HIT: Cell<Option<HitTest>> = const { Cell::new(None) };
    static IDLE: Cell<Option<fn(Event)>> = const { Cell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    WINDOW.with(|w| w.borrow_mut().as_mut().map(f))
}

/// The window, or null, which SDL's calls refuse with an error.
fn handle() -> *mut SDL_Window {
    with(|w| w.handle).unwrap_or(null_mut())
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
        SDL_WasInit(SDL_INIT_VIDEO).0 != 0 || SDL_InitSubSystem(SDL_INIT_VIDEO)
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
            SDL_DestroyWindow(window);
            return Err(e);
        }
        SDL_SetRenderVSync(renderer, 0);
        let px = |points: i32| (f64::from(points) * guess).round() as i32;
        let asked = o.size.unwrap_or_else(|| (px(size.0), px(size.1)));
        let normal = Placed { position: o.position, size: asked, maximized: o.maximized };
        WINDOW.with(|w| {
            *w.borrow_mut() = Some(Window {
                id: SDL_GetWindowID(window),
                handle: window,
                renderer,
                texture: (null_mut(), 0, 0),
                cursors: HashMap::new(),
                mods: Mods::default(),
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
    let Some(w) = WINDOW.with(|w| w.borrow_mut().take()) else { return };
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
        SDL_DestroyWindow(w.handle);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
    }
}

/// The client size in pixels.
pub fn size() -> (i32, i32) {
    let (mut w, mut h) = (0, 0);
    // SAFETY: a live window or null, and locals to write to.
    unsafe { SDL_GetWindowSizeInPixels(handle(), &mut w, &mut h) };
    (w, h)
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

/// Makes [`wait`] return [`Event::Wake`]. Any thread may call this.
pub fn wake() {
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

/// Adds what `e` says to `out`.
fn convert(e: &SDL_Event, out: &mut Vec<Event>) {
    let Some((window, id, mods)) = with(|w| (w.handle, w.id, w.mods)) else { return };
    // SAFETY: every member of the union starts with the type.
    let kind = SDL_EventType(unsafe { e.r#type });
    let time = Duration::from_nanos;
    match kind {
        SDL_EVENT_QUIT => out.push(Event::Close),
        SDL_EVENT_USER => out.push(Event::Wake),
        SDL_EVENT_RENDER_TARGETS_RESET | SDL_EVENT_RENDER_DEVICE_RESET => {
            // The next `present` makes the texture again and fills it.
            if let Some(t) = with(|w| std::mem::replace(&mut w.texture, (null_mut(), 0, 0)).0).filter(|t| !t.is_null())
            {
                // SAFETY: our texture, no longer referred to.
                unsafe { SDL_DestroyTexture(t) };
            }
            out.push(Event::Exposed);
        }
        SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
        | SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
        | SDL_EVENT_WINDOW_EXPOSED
        | SDL_EVENT_WINDOW_FOCUS_GAINED
        | SDL_EVENT_WINDOW_FOCUS_LOST
        | SDL_EVENT_WINDOW_MOUSE_LEAVE
        | SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
            // SAFETY: the type says which member the event is.
            if unsafe { e.window.windowID } != id {
                return;
            }
            out.push(match kind {
                SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED => Event::Resized,
                SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED => Event::ScaleChanged,
                SDL_EVENT_WINDOW_EXPOSED => Event::Exposed,
                SDL_EVENT_WINDOW_FOCUS_GAINED => Event::Focus(true),
                SDL_EVENT_WINDOW_FOCUS_LOST => Event::Focus(false),
                SDL_EVENT_WINDOW_MOUSE_LEAVE => Event::Leave,
                _ => Event::Close,
            });
        }
        SDL_EVENT_MOUSE_MOTION => {
            // SAFETY: the type says which member the event is.
            let m = unsafe { e.motion };
            if m.windowID != id {
                return;
            }
            let f = factor(window);
            let held = |mask: SDL_MouseButtonFlags| m.state.0 & mask.0 != 0;
            out.push(Event::Move {
                x: to_pixel(m.x.into(), f),
                y: to_pixel(m.y.into(), f),
                buttons: Held {
                    left: held(SDL_BUTTON_LMASK),
                    middle: held(SDL_BUTTON_MMASK),
                    right: held(SDL_BUTTON_RMASK),
                },
                mods,
                time: time(m.timestamp),
            });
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
            if b.windowID != id {
                return;
            }
            let f = factor(window);
            out.push(Event::Button {
                button,
                down: b.down,
                clicks: b.clicks,
                x: to_pixel(b.x.into(), f),
                y: to_pixel(b.y.into(), f),
                mods,
                time: time(b.timestamp),
            });
        }
        SDL_EVENT_MOUSE_WHEEL => {
            // SAFETY: the type says which member the event is.
            let w = unsafe { e.wheel };
            if w.windowID != id {
                return;
            }
            let f = factor(window);
            // `direction` is left alone: the values already scroll the way
            // the user has set the system to.
            out.push(Event::Wheel {
                dx: w.x,
                dy: w.y,
                x: to_pixel(w.mouse_x.into(), f),
                y: to_pixel(w.mouse_y.into(), f),
                mods,
            });
        }
        SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
            // SAFETY: the type says which member the event is.
            let k = unsafe { e.key };
            if k.windowID != id {
                return;
            }
            // Every key, Shift and its like included, moves the modifiers on.
            let mods = mods_of(k.r#mod);
            with(|w| w.mods = mods);
            if let Some(vk) = virtual_key(k.key, k.r#mod.0 & SDL_KMOD_NUM.0 != 0) {
                out.push(Event::Key { vk, down: k.down, repeat: k.repeat, mods });
            }
        }
        SDL_EVENT_TEXT_INPUT => {
            // SAFETY: the type says which member the event is.
            let t = unsafe { e.text };
            if t.windowID != id || t.text.is_null() {
                return;
            }
            // SAFETY: SDL's C string, alive until the next event is taken.
            out.push(Event::Text(unsafe { CStr::from_ptr(t.text) }.to_string_lossy().into_owned()));
        }
        _ => {}
    }
}

/// Blocks until something happens or `until` comes, then takes everything
/// queued. Empty only when `until` has come.
pub fn wait(until: Option<Instant>) -> Vec<Event> {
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
        with(|w| w.mods = mods);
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

unsafe extern "C" fn hit_test(window: *mut SDL_Window, at: *const SDL_Point, _: *mut c_void) -> SDL_HitTestResult {
    // SAFETY: SDL passes a point that lives for the call.
    let at = unsafe { *at };
    let f = factor(window);
    HIT.get().map_or(SDL_HITTEST_NORMAL, |hit| hit_result(hit(to_pixel(at.x.into(), f), to_pixel(at.y.into(), f))))
}

/// `f` takes client pixels and answers `HT*`. It is called from inside SDL,
/// possibly during any function of this file, so it must not hold anything
/// its caller may have borrowed.
pub fn set_hit_test(f: fn(i32, i32) -> u32) {
    HIT.set(Some(f));
    // SAFETY: a live window or null; the callback takes no data.
    unsafe { SDL_SetWindowHitTest(handle(), Some(hit_test), null_mut()) };
}

/// Turns typing into [`Event::Text`] on or off; `caret` is where an input
/// method puts its window.
pub fn text_input(on: bool, caret: Option<RECT>) {
    let window = handle();
    let f = factor(window);
    let area = caret.map(|r| SDL_Rect {
        x: to_point(r.left, f),
        y: to_point(r.top, f),
        w: to_point(r.right - r.left, f),
        h: to_point(r.bottom - r.top, f),
    });
    // SAFETY: a live window or null; the rectangle lives for the call.
    unsafe {
        if on {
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

/// Shows `px`, `w` x `h` pixels of `0xFFRRGGBB`. Only the `dirty` rectangles
/// are copied from it, unless the size changed; with none, what was shown
/// before is shown again.
pub fn present(px: &[u32], w: i32, h: i32, dirty: &[RECT]) {
    if w <= 0 || h <= 0 || px.len() < w as usize * h as usize {
        return;
    }
    let Some((renderer, (mut texture, tw, th))) = with(|s| (s.renderer, s.texture)) else { return };
    // SAFETY: our renderer and texture. Every upload reads inside `px`: the
    // rectangles are clipped to `w` x `h`, which `px` holds.
    unsafe {
        let new = texture.is_null() || (tw, th) != (w, h);
        if new {
            if !texture.is_null() {
                SDL_DestroyTexture(texture);
            }
            texture = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_XRGB8888, SDL_TEXTUREACCESS_STREAMING, w, h);
            with(|s| s.texture = (texture, w, h));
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
        // Not stretched: during a resize the window and the picture differ.
        let to = SDL_FRect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        SDL_RenderClear(renderer);
        SDL_RenderTexture(renderer, texture, null(), &to);
        SDL_RenderPresent(renderer);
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

/// `f` gets what happens while a file window is up, input apart.
pub fn set_idle(f: fn(Event)) {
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

/// Waits in a loop of its own for `answer`. Input is dropped; all else goes
/// to [`set_idle`]'s function, `Close` included, so that a request to close
/// is not lost.
fn wait_for<T>(mut answer: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(a) = answer() {
            return a;
        }
        // Not `wait(None)`: the portal answers over D-Bus, which SDL reads
        // only when it pumps, and an idle wait pumps for it only every three
        // seconds.
        for e in wait(Some(Instant::now() + Duration::from_millis(50))) {
            let input = matches!(
                e,
                Event::Move { .. } | Event::Button { .. } | Event::Wheel { .. } | Event::Key { .. } | Event::Text(_)
            );
            if !input && let Some(idle) = IDLE.get() {
                idle(e);
            }
        }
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
        static IDLED: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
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

        let id = with(|w| w.id).unwrap();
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
                Event::Key { vk: VK_ADD, down: true, repeat: false, mods },
                Event::Text("+".to_string()),
                Event::Move { x: 10, y: 20, buttons: held, mods, time: t(7) },
                Event::Button { button: MouseButton::Middle, down: true, clicks: 2, x: 1, y: 2, mods, time: t(8) },
                Event::Wheel { dx: 0.0, dy: -1.0, x: 3, y: 4, mods },
                Event::Focus(false),
                Event::Close,
            ]
        );

        let waker = std::thread::spawn(wake);
        assert_eq!(wait(None), [Event::Wake]);
        waker.join().unwrap();
        let until = Instant::now() + Duration::from_millis(30);
        assert_eq!(wait(Some(until)), []);
        assert!(Instant::now() >= until);

        // While a file window is up, input is dropped and Close is not.
        set_idle(|e| IDLED.with(|i| i.borrow_mut().push(e)));
        push(SDL_Event { key });
        push(SDL_Event {
            window: SDL_WindowEvent { r#type: SDL_EVENT_WINDOW_CLOSE_REQUESTED, windowID: id, ..Default::default() },
        });
        let mut asked = 0;
        wait_for(|| {
            asked += 1;
            (asked > 1).then_some(())
        });
        assert_eq!(IDLED.with(|i| i.take()), [Event::Close]);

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

        close();
        assert_eq!(size(), (0, 0));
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

    /// Shows a pattern for eight seconds and prints what happens. Run it only
    /// in a sway of one's own.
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
            size: None,
            position: None,
            min_size: (100, 100),
            maximized: false,
            topmost: false,
            activate: true,
        })
        .unwrap();
        show();
        let end = Instant::now() + Duration::from_secs(8);
        let mut buf = Vec::new();
        while Instant::now() < end {
            let (w, h) = size();
            if buf.len() != (w * h) as usize {
                println!("size {w} {h} scale {} factor {}", scale(), factor(handle()));
                buf = (0..h).flat_map(|y| (0..w).map(move |x| pattern(x, y, w, h))).collect();
            }
            present(&buf, w, h, &[]);
            for e in wait(Some(end)) {
                match e {
                    Event::Move { x, y, .. } => println!("move {x} {y}"),
                    Event::Button { x, y, down: true, .. } => {
                        println!("press {x} {y}");
                        set_pointer(Pointer::Drawn { key: 1, w: 32, h: 32, hot: (0, 0), pixels: &[0xFF00_FF00; 1024] });
                    }
                    Event::Wheel { dx, dy, .. } => println!("wheel {dx} {dy}"),
                    Event::Key { vk, down: true, mods, .. } => println!("key {:#x} {mods:?}", vk.0),
                    Event::Wake => {}
                    other => println!("{other:?}"),
                }
            }
        }
        close();
    }
}
