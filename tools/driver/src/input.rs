//! A virtual pointer and a virtual keyboard in the session's sway.

use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_keyboard::{KeyState, KeymapFormat};
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

/// The system's own US layout, so that keys keep their evdev codes and the
/// program sees an ordinary keyboard.
const KEYMAP: &str = "xkb_keymap {\n\
    xkb_keycodes { include \"evdev+aliases(qwerty)\" };\n\
    xkb_types { include \"complete\" };\n\
    xkb_compat { include \"complete\" };\n\
    xkb_symbols { include \"pc+us+inet(evdev)\" };\n\
};\n\0";

// Modifier masks, as xkb numbers them.
pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;

/// The key that holds each mask down, as an evdev code.
const MODIFIERS: [(u32, u32); 3] = [(SHIFT, 42), (CTRL, 29), (ALT, 56)];

pub const KEY_A: u32 = 30;

/// Evdev's button codes.
#[derive(Clone, Copy, Debug)]
pub enum Button {
    Left = 0x110,
    Right = 0x111,
    Middle = 0x112,
}

/// The evdev code that types `c` on a US keyboard, and whether with Shift.
pub fn key_for(c: char) -> Option<(u32, bool)> {
    const ROWS: [(u32, &str, &str); 4] = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    match c {
        ' ' => Some((57, false)),
        '\n' => Some((28, false)),
        '\t' => Some((15, false)),
        _ => ROWS.iter().find_map(|&(first, plain, shifted)| {
            let at = |row: &str| row.chars().position(|k| k == c).map(|i| first + i as u32);
            at(plain).map(|k| (k, false)).or_else(|| at(shifted).map(|k| (k, true)))
        }),
    }
}

/// `scale` as a fraction in lowest terms: Wayland's scales are 120ths.
pub fn fraction(scale: f64) -> (u32, u32) {
    let (n, d) = ((scale * 120.0).round() as u32, 120);
    let (mut a, mut b) = (n, d);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    (n / a, d / a)
}

/// The four numbers of `motion_absolute` (x, y and their extents) that put the
/// pointer on pixel `px` of a window at `origin` (points), whose program has
/// `n / d` pixels per point, on an output of `output` points. sway maps
/// `x / x_extent` onto the output, so `n` parts of each point make it exact.
pub fn pointer_units(
    px: (u32, u32),
    origin: (u32, u32),
    (n, d): (u32, u32),
    output: (u32, u32),
) -> (u32, u32, u32, u32) {
    (origin.0 * n + px.0 * d, origin.1 * n + px.1 * d, output.0 * n, output.1 * n)
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ignore ZwlrVirtualPointerV1);
delegate_noop!(State: ignore ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ignore ZwpVirtualKeyboardV1);

/// One of each for a session: sway does not group virtual keyboards, and each
/// change of the one typing sends the program its keymap again. Every method
/// returns once sway has the input, not once the program has handled it.
pub struct Input {
    queue: EventQueue<State>,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    start: Instant,
    mods: u32,
}

impl Input {
    /// Over `socket`, which the caller has checked to be the session's.
    pub fn new(socket: UnixStream) -> Result<Self, String> {
        let text = |e: &dyn std::fmt::Display| format!("virtual input: {e}");
        let connection = Connection::from_socket(socket).map_err(|e| text(&e))?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(|e| text(&e))?;
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).map_err(|e| text(&e))?;
        let pointers: ZwlrVirtualPointerManagerV1 = globals.bind(&handle, 1..=1, ()).map_err(|e| text(&e))?;
        let keyboards: ZwpVirtualKeyboardManagerV1 = globals.bind(&handle, 1..=1, ()).map_err(|e| text(&e))?;
        let pointer = pointers.create_virtual_pointer(Some(&seat), &handle, ());
        let keyboard = keyboards.create_virtual_keyboard(&seat, &handle, ());
        let memory = rustix::fs::memfd_create("keymap", rustix::fs::MemfdFlags::CLOEXEC).map_err(|e| text(&e))?;
        let mut memory = std::fs::File::from(memory);
        memory.write_all(KEYMAP.as_bytes()).map_err(|e| text(&e))?;
        keyboard.keymap(KeymapFormat::XkbV1 as u32, memory.as_fd(), KEYMAP.len() as u32);
        queue.roundtrip(&mut State).map_err(|e| text(&e))?;
        Ok(Self { queue, pointer, keyboard, start: Instant::now(), mods: 0 })
    }

    fn time(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn sync(&mut self) -> Result<(), String> {
        self.queue.roundtrip(&mut State).map(drop).map_err(|e| format!("virtual input: {e}"))
    }

    pub fn motion(&mut self, (x, y, width, height): (u32, u32, u32, u32)) -> Result<(), String> {
        self.pointer.motion_absolute(self.time(), x, y, width, height);
        self.pointer.frame();
        self.sync()
    }

    pub fn button(&mut self, button: Button, down: bool) -> Result<(), String> {
        let state = if down { ButtonState::Pressed } else { ButtonState::Released };
        self.pointer.button(self.time(), button as u32, state);
        self.pointer.frame();
        self.sync()
    }

    /// Wheel notches; positive is right and down.
    pub fn wheel(&mut self, x: i32, y: i32) -> Result<(), String> {
        for (axis, notches) in [(Axis::HorizontalScroll, x), (Axis::VerticalScroll, y)] {
            if notches != 0 {
                self.pointer.axis_source(AxisSource::Wheel);
                self.pointer.axis_discrete(self.time(), axis, f64::from(notches) * 15.0, notches);
                self.pointer.frame();
            }
        }
        self.sync()
    }

    /// Presses or releases the key with evdev code `code`.
    pub fn key(&mut self, code: u32, down: bool) -> Result<(), String> {
        let state = if down { KeyState::Pressed } else { KeyState::Released };
        self.keyboard.key(self.time(), code, state.into());
        self.sync()?;
        // SDL on X11 takes a release and a press of one key less than 2 ms
        // apart for the server's auto-repeat, and drops the release. No hand
        // is that fast.
        if !down {
            std::thread::sleep(Duration::from_millis(3));
        }
        Ok(())
    }

    /// Presses and releases modifier keys until `mask` is what is held.
    pub fn set_mods(&mut self, mask: u32) -> Result<(), String> {
        for (bit, code) in MODIFIERS {
            if (self.mods ^ mask) & bit != 0 {
                self.mods ^= bit;
                self.key(code, mask & bit != 0)?;
                // A virtual keyboard's modifiers are what it says they are.
                self.keyboard.modifiers(self.mods, 0, 0, 0);
                self.sync()?;
            }
        }
        Ok(())
    }

    pub fn tap(&mut self, code: u32) -> Result<(), String> {
        self.key(code, true)?;
        self.key(code, false)
    }

    /// Types printable US ASCII, new lines and tabs.
    pub fn text(&mut self, text: &str) -> Result<(), String> {
        let held = self.mods;
        for c in text.chars() {
            let (code, shift) = key_for(c).ok_or_else(|| format!("no key types {c:?}"))?;
            self.set_mods(if shift { held | SHIFT } else { held & !SHIFT })?;
            self.tap(code)?;
        }
        self.set_mods(held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_lands_on_the_pixel() {
        assert_eq!(fraction(1.0), (1, 1));
        assert_eq!(fraction(1.8), (9, 5));
        // An output of 1600x1000 at 1.8 is 888x555 points.
        let cases = [
            // Wayland at 1 and 1.8, X11 (always 1 pixel a point) at 1.8.
            (1.0, (0, 0), (1600, 1000), (1599, 999)),
            (1.8, (0, 0), (888, 555), (0, 0)),
            (1.8, (0, 0), (888, 555), (701, 333)),
            (1.8, (0, 0), (888, 555), (1597, 998)),
            (1.8, (111, 69), (888, 555), (1198, 748)),
            (1.0, (0, 0), (888, 555), (887, 554)),
        ];
        for (scale, origin, output, px) in cases {
            let (x, y, width, height) = pointer_units(px, origin, fraction(scale), output);
            // What sway makes of it, in points.
            let at = |v, extent, out| f64::from(v) / f64::from(extent) * f64::from(out);
            let want = |o: u32, p: u32| f64::from(o) + f64::from(p) / scale;
            assert!((at(x, width, output.0) - want(origin.0, px.0)).abs() < 1e-9, "x of {px:?} at {scale}");
            assert!((at(y, height, output.1) - want(origin.1, px.1)).abs() < 1e-9, "y of {px:?} at {scale}");
        }
        assert_eq!(pointer_units((1597, 998), (0, 0), (9, 5), (888, 555)), (7985, 4990, 7992, 4995));
    }

    #[test]
    fn characters_are_typed_by_their_us_keys() {
        assert_eq!(key_for('a'), Some((KEY_A, false)));
        assert_eq!(key_for('A'), Some((KEY_A, true)));
        assert_eq!(key_for('0'), Some((11, false)));
        assert_eq!(key_for('+'), Some((13, true)));
        assert_eq!(key_for('`'), Some((41, false)));
        assert_eq!(key_for('z'), Some((44, false)));
        assert_eq!(key_for('?'), Some((53, true)));
        assert_eq!(key_for('é'), None);
        assert!((' '..='~').all(|c| key_for(c).is_some()));
    }
}
