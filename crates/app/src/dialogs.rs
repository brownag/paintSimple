//! Dialogs: Windows 98-style dialog windows the program draws itself
//! (see `panel`), modal to the main window, and message boxes.
//!
//! Each dialog function runs its own modal loop and returns what the
//! user chose, `None` on Cancel, for the caller to apply; the threshold
//! dialog applies as its slider moves, and `history` opens the modeless
//! History tool window (`toolwin`). The dialogs'
//! fields, limits and behaviour follow jspaint's (`src/functions.js`:
//! `show_custom_zoom_window`, `image_flip_and_rotate`,
//! `image_stretch_and_skew`, `image_attributes`,
//! `show_convert_to_black_and_white`); their layouts follow Windows 98
//! Paint's. See THIRD-PARTY-NOTICES.md.

use paint_core::Turn;
use paint_core::editor::{Attributes, FlipRotate, MAX_PIXELS, Resampling, StretchSkew};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LR_DEFAULTSIZE, LR_SHARED, LoadImageW, MB_ICONASTERISK,
    MB_ICONEXCLAMATION, MB_ICONHAND, MB_ICONQUESTION, OIC_ERROR, OIC_INFORMATION, OIC_QUES, OIC_WARNING,
};
use windows::core::{PCWSTR, w};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};

use crate::art;
use crate::draw::{self, Align, SLIDER_THUMB_SIZE};
use crate::panel::{self, Action, Art, Control, Event, Form, IDCANCEL, IDOK, Item, Logic, Spec};
use crate::widgets::{Filter, format_number};

pub use crate::files::{Answer, Buttons, Icon};

const IDYES: u32 = 6;
const IDNO: u32 = 7;

fn scale_of(owner: HWND) -> i32 {
    // SAFETY: plain query; 0 for a null owner.
    let dpi = unsafe { GetDpiForWindow(owner) };
    (((if dpi == 0 { 96 } else { dpi }) + 48) / 96).max(1) as i32
}

struct MessageLogic {
    answer: Answer,
    ok_only: bool,
}

impl Logic for MessageLogic {
    fn event(&mut self, _form: &mut Form, id: u32, e: Event) -> Action {
        if e != Event::Click {
            return Action::None;
        }
        self.answer = match id {
            IDOK => Answer::Ok,
            IDYES => Answer::Yes,
            IDNO => Answer::No,
            // Esc in a box with only OK answers OK, as Windows' does.
            IDCANCEL if self.ok_only => Answer::Ok,
            IDCANCEL => Answer::Cancel,
            _ => return Action::None,
        };
        Action::Close
    }
}

/// A message box over `owner`, titled `title`, with the system's icon and
/// sound for `icon`.
pub fn message_box(owner: HWND, title: &str, text: &str, buttons: Buttons, icon: Icon) -> Answer {
    let s = scale_of(owner);
    // The icons MessageBoxW shows are user32.dll's icon resources 101 to
    // 104. Loaded from there they come unshared at the scaled size; the
    // documented OIC_* path gives only a shared icon cached at one size,
    // so it is the fallback.
    let (resource, oic, sound) = match icon {
        Icon::Info => (104, OIC_INFORMATION, MB_ICONASTERISK),
        Icon::Warning => (101, OIC_WARNING, MB_ICONEXCLAMATION),
        Icon::Error => (103, OIC_ERROR, MB_ICONHAND),
        Icon::Question => (102, OIC_QUES, MB_ICONQUESTION),
    };
    let size = 32 * s;
    let id = |n: u32| PCWSTR(n as usize as *const u16);
    // SAFETY: user32.dll is loaded in every GUI process; icons by
    // resource ordinal; the sound only plays.
    let (hicon, shared) = unsafe {
        let _ = MessageBeep(sound);
        let own = GetModuleHandleW(w!("user32.dll"))
            .ok()
            .and_then(|m| LoadImageW(Some(m.into()), id(resource), IMAGE_ICON, size, size, LR_DEFAULTCOLOR).ok());
        match own {
            Some(h) => (Some(HICON(h.0)), false),
            None => {
                (LoadImageW(None, id(oic), IMAGE_ICON, 0, 0, LR_SHARED | LR_DEFAULTSIZE).ok().map(|h| HICON(h.0)), true)
            }
        }
    };
    let labels: &[(u32, &str)] = match buttons {
        Buttons::Ok => &[(IDOK, "OK")],
        Buttons::YesNo => &[(IDYES, "&Yes"), (IDNO, "&No")],
        Buttons::YesNoCancel => &[(IDYES, "&Yes"), (IDNO, "&No"), (IDCANCEL, "Cancel")],
    };
    // The text's size at 100%, measured at the dialog's own scale.
    let font = draw::fonts(96 * s as u32).normal;
    let (tw, th) = draw::measure_wrapped(font, text, 360 * s);
    let (tw, th) = ((tw + s - 1) / s + 2, (th + s - 1) / s);
    let margin = 12;
    let text_x = margin + 32 + 14;
    let body = th.max(32);
    let n = labels.len() as i32;
    let row = n * 75 + (n - 1) * 6;
    let w = (text_x + tw + margin).max(row + 2 * margin).max(160);
    let by = margin + body + 14;
    let h = by + 23 + margin;
    let mut controls = Vec::new();
    if let Some(i) = hicon {
        controls.push(Control::icon(i, (margin, margin), 32));
    }
    controls.push(Control::wrapped(0, text, (text_x, margin + (body - th) / 2, tw, th)));
    let x0 = (w - row) / 2;
    for (k, &(id, label)) in labels.iter().enumerate() {
        let r = (x0 + k as i32 * 81, by, 75, 23);
        controls.push(if k == 0 { Control::default_button(id, label, r) } else { Control::button(id, label, r) });
    }
    let mut spec = Spec::dialog(title, w, h);
    spec.can_close = buttons != Buttons::YesNo;
    let logic = MessageLogic { answer: Answer::Cancel, ok_only: buttons == Buttons::Ok };
    let first = labels[0].0;
    let done = panel::modal(owner, spec, controls, Some(first), logic);
    if let Some(i) = hicon.filter(|_| !shared) {
        // SAFETY: loaded above, not shared, no longer drawn.
        let _ = unsafe { DestroyIcon(i) };
    }
    done.answer
}

/// jspaint's answer to a field that holds no number, used for any value
/// a dialog refuses: a message, then the field again.
fn alert_later(hwnd: HWND, text: impl Into<String>, field: u32) -> Action {
    let text = text.into();
    Action::Later(Box::new(move || {
        message_box(hwnd, "paintSimple", &text, Buttons::Ok, Icon::Warning);
        // Back to the field, selected, to type it again.
        panel::with_form(hwnd, |form| form.focus_on(field));
    }))
}

/// The message for a result larger than the editor holds.
fn too_large() -> String {
    format!("The picture would be too large: paintSimple holds up to {} pixels.", group_digits(MAX_PIXELS))
}

/// `n` with its thousands separated by commas.
fn group_digits(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

// ---- View > Zoom > Custom.

const ZOOMS: [(u32, u32); 5] = [(10, 100), (11, 200), (12, 400), (13, 600), (14, 800)];
const ZOOM_CUSTOM: u32 = 15;
const ZOOM_FIELD: u32 = 16;

struct ZoomLogic {
    result: Option<u32>,
}

impl Logic for ZoomLogic {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Close,
            (ZOOM_CUSTOM, Event::Click) => {
                form.focus_on(ZOOM_FIELD);
                Action::None
            }
            (ZOOM_FIELD, Event::Changed) => {
                form.set_checked(ZOOM_CUSTOM, true);
                Action::None
            }
            (IDOK, Event::Click) => {
                if let Some(&(_, z)) = ZOOMS.iter().find(|(r, _)| form.checked(*r)) {
                    self.result = Some(z);
                    return Action::Close;
                }
                match form.number(ZOOM_FIELD).map(f64::round) {
                    Some(z) if (3.0..=8000.0).contains(&z) => {
                        self.result = Some(z as u32);
                        Action::Close
                    }
                    Some(_) => alert_later(form.hwnd, "Please enter a zoom from 3% to 8000%.", ZOOM_FIELD),
                    None => alert_later(form.hwnd, "Please enter a number.", ZOOM_FIELD),
                }
            }
            _ => Action::None,
        }
    }
}

/// View > Zoom > Custom: a zoom in percent.
pub fn custom_zoom(owner: HWND, current: u32) -> Option<u32> {
    let preset = ZOOMS.iter().find(|(_, z)| *z == current).map(|(id, _)| *id);
    let radio = |id: u32, text: &str, x: i32, y: i32| Control::radio(id, text, (x, y, 60, 16), 1, preset == Some(id));
    let controls = vec![
        Control::label("Current zoom:", (12, 10, 80, 16)),
        Control::label(&format!("{current}%"), (92, 10, 70, 16)),
        Control::group("Zoom to", (8, 32, 162, 92)),
        radio(10, "&100%", 20, 50),
        radio(11, "&200%", 20, 72),
        radio(12, "&400%", 20, 94),
        radio(13, "&600%", 92, 50),
        radio(14, "&800%", 92, 72),
        Control::radio(ZOOM_CUSTOM, "", (92, 94, 16, 16), 1, preset.is_none()),
        Control::edit(ZOOM_FIELD, (110, 92, 38, 20), &current.to_string(), Filter::Digits, 4),
        Control::label("%", (151, 94, 14, 16)),
        Control::default_button(IDOK, "OK", (180, 38, 75, 23)),
        Control::button(IDCANCEL, "Cancel", (180, 68, 75, 23)),
    ];
    let focus = preset.unwrap_or(ZOOM_FIELD);
    let spec = Spec::dialog("Custom Zoom", 263, 132);
    panel::modal(owner, spec, controls, Some(focus), ZoomLogic { result: None }).result
}

// ---- Image > Flip/Rotate.

const FLIP_H: u32 = 10;
const FLIP_V: u32 = 11;
const ROTATE: u32 = 12;
const ANGLES: [(u32, Turn); 3] = [(20, Turn::Cw90), (21, Turn::Half), (22, Turn::Ccw90)];
const ANGLE_ANY: u32 = 23;
const ANGLE_FIELD: u32 = 24;
const ANGLE_UNIT: u32 = 25;
const SUB_OPTIONS: [u32; 6] = [20, 21, 22, ANGLE_ANY, ANGLE_FIELD, ANGLE_UNIT];

struct FlipLogic {
    result: Option<FlipRotate>,
}

impl FlipLogic {
    fn sync(form: &mut Form) {
        let on = form.checked(ROTATE);
        for id in SUB_OPTIONS {
            form.set_enabled(id, on);
        }
    }
}

impl Logic for FlipLogic {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Close,
            (FLIP_H | FLIP_V | ROTATE, Event::Click) => {
                Self::sync(form);
                Action::None
            }
            // A click on an angle, greyed or not, chooses Rotate by angle
            // and that angle, as jspaint does.
            (20..=25, Event::Click) => {
                form.set_checked(ROTATE, true);
                Self::sync(form);
                let radio = if id >= ANGLE_ANY { ANGLE_ANY } else { id };
                form.set_checked(radio, true);
                if radio == ANGLE_ANY {
                    form.focus_on(ANGLE_FIELD);
                } else {
                    form.focus_on(radio);
                }
                Action::None
            }
            (ANGLE_FIELD, Event::Changed) => {
                form.set_checked(ROTATE, true);
                form.set_checked(ANGLE_ANY, true);
                Self::sync(form);
                Action::None
            }
            (IDOK, Event::Click) => {
                let op = if form.checked(FLIP_H) {
                    FlipRotate::FlipHorizontal
                } else if form.checked(FLIP_V) {
                    FlipRotate::FlipVertical
                } else if let Some(&(_, t)) = ANGLES.iter().find(|(r, _)| form.checked(*r)) {
                    FlipRotate::Rotate(t)
                } else {
                    let Some(deg) = form.number(ANGLE_FIELD) else {
                        return alert_later(form.hwnd, "Please enter a number.", ANGLE_FIELD);
                    };
                    rotation(deg)
                };
                // Turning by an angle grows the picture to hold it. A whole
                // turn has no size either, as it changes nothing: OK
                // closes the dialog and the picture stays as it is.
                let whole_turn = matches!(op, FlipRotate::RotateDegrees(d) if d.rem_euclid(360.0) == 0.0);
                if !whole_turn && crate::ui::with_editor(|ed, _| ed.flip_rotate_size(op)) == Some(None) {
                    let field = if matches!(op, FlipRotate::RotateDegrees(_)) { ANGLE_FIELD } else { ROTATE };
                    return alert_later(form.hwnd, too_large(), field);
                }
                self.result = Some(op);
                Action::Close
            }
            _ => Action::None,
        }
    }
}

/// A typed angle: one, two or three quarter turns are the exact turn; a
/// whole number of whole turns stays an angle, which changes nothing.
fn rotation(deg: f64) -> FlipRotate {
    let r = deg.rem_euclid(360.0);
    match r {
        90.0 => FlipRotate::Rotate(Turn::Cw90),
        180.0 => FlipRotate::Rotate(Turn::Half),
        270.0 => FlipRotate::Rotate(Turn::Ccw90),
        _ => FlipRotate::RotateDegrees(deg),
    }
}

/// Image > Flip/Rotate.
pub fn flip_rotate(owner: HWND) -> Option<FlipRotate> {
    let sub =
        |id: u32, text: &str, y: i32, on: bool| Control::radio(id, text, (40, y, 80, 16), 2, on).disabled().waking();
    let controls = vec![
        Control::group("Flip or rotate", (8, 6, 192, 156)),
        Control::radio(FLIP_H, "&Flip horizontal", (18, 24, 170, 16), 1, true),
        Control::radio(FLIP_V, "Flip &vertical", (18, 44, 170, 16), 1, false),
        Control::radio(ROTATE, "&Rotate by angle", (18, 64, 170, 16), 1, false),
        sub(20, "&90\u{B0}", 84, true),
        sub(21, "&180\u{B0}", 102, false),
        sub(22, "&270\u{B0}", 120, false),
        Control::radio(ANGLE_ANY, "", (40, 138, 16, 16), 2, false).disabled().waking(),
        Control::edit(ANGLE_FIELD, (58, 136, 44, 20), "", Filter::Number, 8).disabled().waking(),
        Control::label_id(ANGLE_UNIT, "Degrees", (106, 138, 70, 16), Align::Left).disabled(),
        Control::default_button(IDOK, "OK", (210, 12, 75, 23)),
        Control::button(IDCANCEL, "Cancel", (210, 42, 75, 23)),
    ];
    let spec = Spec::dialog("Flip and Rotate", 293, 170);
    panel::modal(owner, spec, controls, Some(FLIP_H), FlipLogic { result: None }).result
}

// ---- Image > Stretch/Skew.

const STRETCH_X: u32 = 10;
const STRETCH_Y: u32 = 11;
const SKEW_X: u32 = 12;
const SKEW_Y: u32 = 13;
const METHOD: u32 = 14;

struct StretchLogic {
    result: Option<StretchSkew>,
}

impl Logic for StretchLogic {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Close,
            // Enter in the list goes on to OK.
            (METHOD, Event::Commit) => Action::Pass,
            (IDOK, Event::Click) => {
                let hwnd = form.hwnd;
                let mut v = [0i64; 4];
                for (k, (field, lo, hi, range)) in [
                    (STRETCH_X, 1, 5000, "Please enter a stretch from 1% to 5000%."),
                    (STRETCH_Y, 1, 5000, "Please enter a stretch from 1% to 5000%."),
                    (SKEW_X, -90, 90, "Please enter a skew from -90 to 90 degrees."),
                    (SKEW_Y, -90, 90, "Please enter a skew from -90 to 90 degrees."),
                ]
                .into_iter()
                .enumerate()
                {
                    let Some(n) = form.number(field) else {
                        return alert_later(hwnd, "Please enter a number.", field);
                    };
                    let n = n.round() as i64;
                    if !(lo..=hi).contains(&n) {
                        return alert_later(hwnd, range, field);
                    }
                    v[k] = n;
                }
                let op = StretchSkew {
                    stretch_x: v[0] as u32,
                    stretch_y: v[1] as u32,
                    skew_x: v[2] as i32,
                    skew_y: v[3] as i32,
                    method: method_named(&form.text(METHOD)),
                };
                // A skew near 90 degrees, or a large stretch, can make a
                // picture larger than the editor holds.
                if crate::ui::with_editor(|ed, _| ed.stretch_skew_size(op)) == Some(None) {
                    let field = match (op.skew_x.abs(), op.skew_y.abs()) {
                        (0, 0) => STRETCH_X,
                        (x, y) if x >= y => SKEW_X,
                        _ => SKEW_Y,
                    };
                    return alert_later(hwnd, too_large(), field);
                }
                self.result = Some(op);
                Action::Close
            }
            _ => Action::None,
        }
    }
}

/// The resampling method the Method list names `name`.
fn method_named(name: &str) -> Resampling {
    Resampling::ALL.into_iter().find(|m| m.name() == name).unwrap_or_default()
}

/// Image > Stretch/Skew. The method is Nearest Neighbor each time it
/// opens, as the percentages are 100; in black-and-white mode it is the
/// only one, since the others make greys.
pub fn stretch_skew(owner: HWND) -> Option<StretchSkew> {
    let row = |pic: &'static art::Sprite, id: u32, label: &str, value: &str, unit: &str, y: i32, f: Filter| {
        [
            Control::image(Art::Sprite(pic, (0, 0, 32, 32)), (20, y)),
            Control::label(label, (66, y + 8, 62, 16)),
            Control::edit(id, (130, y + 6, 44, 20), value, f, 5),
            Control::label(unit, (180, y + 8, 60, 16)),
        ]
    };
    let mut controls = vec![Control::group("Stretch", (8, 6, 254, 96))];
    controls.extend(row(&art::STRETCH_X, STRETCH_X, "&Horizontal:", "100", "%", 24, Filter::Digits));
    controls.extend(row(&art::STRETCH_Y, STRETCH_Y, "&Vertical:", "100", "%", 62, Filter::Digits));
    controls.push(Control::group("Skew", (8, 110, 254, 96)));
    controls.extend(row(&art::SKEW_X, SKEW_X, "H&orizontal:", "0", "Degrees", 128, Filter::Signed));
    controls.extend(row(&art::SKEW_Y, SKEW_Y, "V&ertical:", "0", "Degrees", 166, Filter::Signed));
    controls.push(Control::group("Resampling", (8, 214, 254, 54)));
    let methods = Resampling::ALL.map(|m| m.name().to_string()).to_vec();
    let rows = methods.len() as i32;
    let method =
        Control::combo(METHOD, (74, 234, 178, 21), methods, Resampling::default().name(), false, Filter::Any, rows);
    let monochrome = crate::ui::with_editor(|ed, _| ed.is_monochrome()).unwrap_or(false);
    controls.push(Control::label("&Method:", (20, 237, 50, 16)));
    controls.push(if monochrome { method.disabled() } else { method });
    controls.push(Control::default_button(IDOK, "OK", (272, 12, 75, 23)));
    controls.push(Control::button(IDCANCEL, "Cancel", (272, 42, 75, 23)));
    let spec = Spec::dialog("Stretch and Skew", 355, 276);
    panel::modal(owner, spec, controls, Some(STRETCH_X), StretchLogic { result: None }).result
}

// ---- Image > Attributes.

/// Pixels per inch for Inches and Cm: the image's own resolution, which
/// the text tool's point sizes use too.
const PPI: f64 = 96.0;
const UNITS: [(u32, f64); 3] = [(20, PPI), (21, PPI / 2.54), (22, 1.0)];
const WIDTH: u32 = 10;
const HEIGHT: u32 = 11;
const MONO: u32 = 30;
const COLORS: u32 = 31;
const TRANSPARENT: u32 = 40;
const OPAQUE: u32 = 41;
const DEFAULT: u32 = 50;
/// The largest side Attributes accepts.
const MAX_SIDE: f64 = 65535.0;

thread_local! {
    /// The unit last chosen, for the rest of the session (jspaint keeps
    /// it the same way).
    static UNIT: std::cell::Cell<u32> = const { std::cell::Cell::new(22) };
}

struct AttributesLogic {
    /// The size in pixels the fields stand for.
    px: (f64, f64),
    unit: u32,
    result: Option<Attributes>,
}

impl AttributesLogic {
    fn per_unit(unit: u32) -> f64 {
        UNITS.iter().find(|(id, _)| *id == unit).map_or(1.0, |u| u.1)
    }

    fn show(&self, form: &mut Form) {
        let k = Self::per_unit(self.unit);
        form.set_text(WIDTH, &format_number(self.px.0 / k));
        form.set_text(HEIGHT, &format_number(self.px.1 / k));
    }
}

impl Logic for AttributesLogic {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        let k = Self::per_unit(self.unit);
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Close,
            (WIDTH, Event::Changed) => {
                self.px.0 = form.number(WIDTH).unwrap_or(f64::NAN) * k;
                Action::None
            }
            (HEIGHT, Event::Changed) => {
                self.px.1 = form.number(HEIGHT).unwrap_or(f64::NAN) * k;
                Action::None
            }
            (20..=22, Event::Click) => {
                self.unit = id;
                self.show(form);
                Action::None
            }
            (DEFAULT, Event::Click) => {
                let (w, h) = crate::args::DEFAULT_SIZE;
                self.px = (f64::from(w), f64::from(h));
                self.show(form);
                Action::None
            }
            (IDOK, Event::Click) => {
                let hwnd = form.hwnd;
                for (v, field) in [(self.px.0, WIDTH), (self.px.1, HEIGHT)] {
                    if v.is_nan() {
                        return alert_later(hwnd, "Please enter a number.", field);
                    }
                    if !(1.0..=MAX_SIDE).contains(&v.trunc()) {
                        return alert_later(hwnd, "Please enter a size from 1 to 65535 pixels.", field);
                    }
                }
                if self.px.0.trunc() * self.px.1.trunc() > MAX_PIXELS as f64 {
                    return alert_later(hwnd, too_large(), WIDTH);
                }
                UNIT.set(self.unit);
                self.result = Some(Attributes {
                    width: self.px.0.trunc() as u32,
                    height: self.px.1.trunc() as u32,
                    monochrome: form.checked(MONO),
                    transparent: form.checked(TRANSPARENT),
                });
                Action::Close
            }
            _ => Action::None,
        }
    }
}

/// Image > Attributes, starting from `current`.
pub fn attributes(owner: HWND, current: Attributes) -> Option<Attributes> {
    let unit = UNIT.get();
    let unit_radio = |id: u32, text: &str, x: i32, w: i32| Control::radio(id, text, (x, 112, w, 16), 1, unit == id);
    let info = |label: &str, value: &str, y: i32| {
        [Control::label(label, (12, y, 96, 16)), Control::label(value, (110, y, 120, 16))]
    };
    let mut controls = Vec::new();
    controls.extend(info("File last saved:", "Not Available", 8));
    controls.extend(info("Size on disk:", "Not Available", 26));
    controls.extend(info("Resolution:", "96 x 96 dots per inch", 44));
    controls.extend([
        Control::label("&Width:", (12, 68, 40, 16)),
        Control::edit(WIDTH, (54, 66, 52, 20), "", Filter::Decimal, 9),
        Control::label("&Height:", (118, 68, 42, 16)),
        Control::edit(HEIGHT, (162, 66, 52, 20), "", Filter::Decimal, 9),
        Control::group("Units", (8, 94, 216, 44)),
        unit_radio(20, "&Inches", 20, 62),
        unit_radio(21, "C&m", 90, 46),
        unit_radio(22, "&Pixels", 146, 62),
        Control::group("Colors", (8, 144, 216, 44)),
        Control::radio(MONO, "&Black and white", (20, 162, 112, 16), 2, current.monochrome),
        Control::radio(COLORS, "Co&lors", (146, 162, 62, 16), 2, !current.monochrome),
        Control::group("Transparency", (8, 194, 216, 44)),
        Control::radio(TRANSPARENT, "Transparent", (20, 212, 112, 16), 3, current.transparent),
        Control::radio(OPAQUE, "Opaque", (146, 212, 62, 16), 3, !current.transparent),
        Control::default_button(IDOK, "OK", (234, 12, 75, 23)),
        Control::button(IDCANCEL, "Cancel", (234, 42, 75, 23)),
        Control::button(DEFAULT, "&Default", (234, 72, 75, 23)),
    ]);
    let spec = Spec::dialog("Attributes", 317, 246);
    let px = (f64::from(current.width), f64::from(current.height));
    let logic = AttributesLogic { px, unit, result: None };
    // The fields are filled in through the logic, in the chosen unit.
    let k = AttributesLogic::per_unit(unit);
    for c in &mut controls {
        let v = match c.id {
            WIDTH => px.0 / k,
            HEIGHT => px.1 / k,
            _ => continue,
        };
        if let panel::Kind::Edit { field, .. } = &mut c.kind {
            field.set_text(&format_number(v));
        }
    }
    panel::modal(owner, spec, controls, Some(WIDTH), logic).result
}

// ---- Image > Attributes > Black and white: the threshold.

const SLIDER: u32 = 10;
/// The slider control's width; its thumb's centre travels between the
/// ends less half a thumb.
const SLIDER_W: i32 = 220;

struct ThresholdLogic {
    /// 0 to 1 in hundredths, as jspaint's range input steps.
    value: f64,
    keep: bool,
}

impl ThresholdLogic {
    fn set(&mut self, v: f64) -> Action {
        let v = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        if v == self.value {
            return Action::None;
        }
        self.value = v;
        // The picture follows the slider, one undo step amended in place.
        Action::Later(Box::new(move || crate::ui::editor_do(|ed, _| ed.make_monochrome(v))))
    }

    /// The value under `x` pixels from the slider's left edge.
    fn value_at(x: i32, s: i32) -> f64 {
        let half = SLIDER_THUMB_SIZE.0 / 2;
        f64::from(x / s - half) / f64::from(SLIDER_W - 2 * half - 1)
    }
}

impl Logic for ThresholdLogic {
    fn event(&mut self, form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDCANCEL, Event::Click) => Action::Close,
            (IDOK, Event::Click) => {
                self.keep = true;
                Action::Close
            }
            (SLIDER, Event::Mouse(_, x, _)) => self.set(Self::value_at(x, form.s)),
            (SLIDER, Event::Key(vk)) => {
                let v = self.value;
                let to = match VIRTUAL_KEY(vk) {
                    VK_LEFT | VK_DOWN => v - 0.01,
                    VK_RIGHT | VK_UP => v + 0.01,
                    VK_PRIOR => v + 0.1,
                    VK_NEXT => v - 0.1,
                    VK_HOME => 0.0,
                    VK_END => 1.0,
                    _ => return Action::Pass,
                };
                self.set(to)
            }
            _ => Action::None,
        }
    }

    fn paint(&mut self, p: &mut draw::Painter, form: &Form, id: u32, r: RECT) {
        if id != SLIDER {
            return;
        }
        let s = p.s;
        let half = SLIDER_THUMB_SIZE.0 / 2;
        let travel = SLIDER_W - 2 * half - 1;
        let x = r.left + (self.value * f64::from(travel)).round() as i32 * s;
        p.slider(r.left + half * s, r.right - half * s, x, r.top + 2 * s);
        if form.focus.is_some_and(|f| form.controls[f].id == SLIDER) {
            p.focus_rect(r, p.t.text);
        }
    }
}

/// Image > Attributes turning a picture of more than two colours black
/// and white: the threshold between them, shown on the picture as the
/// slider moves. OK keeps the conversion; Cancel takes it back.
pub fn black_and_white(owner: HWND) {
    crate::ui::editor_do(|ed, _| ed.make_monochrome(0.5));
    let controls = vec![
        Control::group("Threshold:", (8, 6, 236, 50)),
        Control::custom(SLIDER, (16, 24, SLIDER_W, 26), true),
        Control::default_button(IDOK, "OK", (90, 64, 75, 23)),
        Control::button(IDCANCEL, "Cancel", (169, 64, 75, 23)),
    ];
    let spec = Spec::dialog("Convert to Black and White", 252, 95);
    let done = panel::modal(owner, spec, controls, Some(IDOK), ThresholdLogic { value: 0.5, keep: false });
    let keep = done.keep;
    crate::ui::editor_do(|ed, _| ed.end_make_monochrome(keep));
}

// ---- Colors > Edit Colors.

/// Colors > Edit Colors, starting from `initial`: the chosen colour.
pub fn edit_colors(owner: HWND, initial: u32) -> Option<u32> {
    crate::colorpick::run(owner, initial)
}

// ---- Help > About.

struct AboutLogic;

impl Logic for AboutLogic {
    fn event(&mut self, _form: &mut Form, id: u32, e: Event) -> Action {
        match (id, e) {
            (IDOK | IDCANCEL, Event::Click) => Action::Close,
            _ => Action::None,
        }
    }
}

/// The notices of the work the program builds on, then the licence texts
/// of the crates linked into it: those licences require them to go with
/// every copy of the program.
const NOTICES: &str =
    concat!(include_str!("../../../THIRD-PARTY-NOTICES.md"), "\n", include_str!("../../../THIRD-PARTY-LICENSES.txt"));

/// `text` broken into lines `max_w` pixels wide in `font`, without the
/// Markdown's headings marks and code fences.
fn wrap_notices(font: windows::Win32::Graphics::Gdi::HFONT, text: &str, max_w: i32) -> Vec<Item> {
    let mut out = Vec::new();
    for para in text.lines() {
        let para = para.trim_end();
        if para.starts_with("```") {
            continue;
        }
        let bold = para.starts_with('#');
        let para = para.trim_start_matches('#').trim_start();
        let mut line = String::new();
        for word in para.split(' ') {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && draw::measure(font, &candidate, false).0 > max_w {
                out.push(Item { text: std::mem::take(&mut line), bold, ..Default::default() });
                line = word.to_string();
            } else {
                line = candidate;
            }
        }
        out.push(Item { text: line, bold, ..Default::default() });
    }
    out
}

/// Help > About paintSimple: the version, the licence, and the notices
/// of the work it builds on.
pub fn about(owner: HWND) {
    let s = scale_of(owner);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    let controls = vec![
        Control::image(Art::Sprite(&art::ICON_32, (0, 0, 32, 32)), (14, 12)),
        Control::label("paintSimple", (60, 10, 290, 16)),
        Control::label(&version, (60, 28, 290, 16)),
        Control::label("A Windows 98-style Paint for Windows 11. MIT License.", (60, 46, 290, 16)),
        Control::separator((60, 68, 292, 2)),
        Control::wrapped(
            0,
            "It follows jspaint by Isaiah Odhner, with radio buttons and check marks from 98.css by Jordan \
             Scales and dark colours by tpenguinltg. Licences:",
            (60, 76, 292, 40),
        ),
        Control::list(1, (60, 118, 292, 150), false),
        Control::default_button(IDOK, "OK", (277, 278, 75, 23)),
    ];
    let spec = Spec::dialog("About paintSimple", 360, 309);
    // Wrapped at the dialog's scale, to the list's width less its scroll
    // bar and margins.
    let font = draw::fonts(96 * s as u32).normal;
    let lines = wrap_notices(font, NOTICES, (292 - 4 - 16 - 6) * s);
    let mut controls = controls;
    if let Some(c) = controls.iter_mut().find(|c| c.id == 1)
        && let panel::Kind::List { items, .. } = &mut c.kind
    {
        *items = lines;
    }
    panel::modal(owner, spec, controls, Some(IDOK), AboutLogic);
}

/// Edit > History: the document history window (modeless).
pub fn history(owner: HWND) {
    crate::toolwin::show_history(owner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_quarter_turns_are_exact() {
        assert_eq!(rotation(90.0), FlipRotate::Rotate(Turn::Cw90));
        assert_eq!(rotation(-90.0), FlipRotate::Rotate(Turn::Ccw90));
        assert_eq!(rotation(540.0), FlipRotate::Rotate(Turn::Half));
        assert_eq!(rotation(45.0), FlipRotate::RotateDegrees(45.0));
        assert_eq!(rotation(0.0), FlipRotate::RotateDegrees(0.0));
    }

    #[test]
    fn digits_group_by_thousands() {
        assert_eq!(group_digits(67_108_864), "67,108,864");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(-1234), "-1,234");
    }

    #[test]
    fn slider_ends_are_its_values() {
        let half = SLIDER_THUMB_SIZE.0 / 2;
        assert_eq!(ThresholdLogic::value_at(half, 1), 0.0);
        assert_eq!(ThresholdLogic::value_at((SLIDER_W - half - 1) * 2, 2), 1.0);
    }

    #[test]
    fn units_convert_both_ways() {
        let cm = AttributesLogic::per_unit(21);
        assert!((683.0 / cm - 18.07).abs() < 0.01);
        assert_eq!(format_number(683.0 / AttributesLogic::per_unit(20)), "7.11");
        assert_eq!(AttributesLogic::per_unit(22), 1.0);
    }

    #[test]
    fn notices_wrap_and_lose_their_markdown() {
        let font = draw::fonts(96).normal;
        let lines = wrap_notices(font, NOTICES, 266);
        assert!(lines.iter().all(|l| !l.text.starts_with('#') && !l.text.starts_with("```")));
        assert!(lines.iter().all(|l| draw::measure(font, &l.text, false).0 <= 266 || !l.text.contains(' ')));
        assert!(lines.iter().any(|l| l.text.contains("Isaiah Odhner")));
        assert!(lines.iter().any(|l| l.text.contains("Pascal Seitz")), "the crates' licences too");
        assert!(lines.iter().any(|l| l.bold && l.text == "jspaint"));
    }
}
