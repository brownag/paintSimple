//! The File menu's flows and the rest that touches files: New, Open,
//! Save, Save As, the recent files, the file named on the command line,
//! the title bar's document name, the settings kept between runs and crash
//! recovery. Decoding and encoding are `codec`'s, run on workers (`jobs`).
//! Edit > Copy To and Paste From, Colors > Get and Save Colors and files
//! dropped on the window are still to come (milestone 5).
//!
//! While a file is being read or written the program is busy: the status
//! bar says what it is doing, the canvas takes no input and the commands
//! that would change the picture or start another file operation do
//! nothing (`allowed_while_busy`), while scrolling, zooming, the View menu
//! and the tools stay live. A close asked for meanwhile waits for the
//! operation to end. Saving reads the picture when it starts, so nothing
//! may change it until the file is written and marked saved.
//!
//! Flows that may replace the picture first ask "Save changes to <name>?"
//! (Yes, No, Cancel; Paint's wording, its file's name as the title shows
//! it); Yes saves and goes on only once the save succeeded.
//!
//! With `--unattended`, no message box or file window shows, so tests run
//! without waiting on anyone: each message box is logged to `messages.log`
//! in the `--data-dir` folder and answered from a queue, with No (or OK,
//! where there is no No) when it is empty, so a close discards unsaved
//! changes; file windows take their paths from another queue, and are
//! cancelled when it is empty. Lines on standard input then fill the queues
//! and name menu commands (`test_command`).
//!
//! The system's message box and file windows run a loop of their own in
//! which workers' results and a request to close still arrive, so no borrow
//! of this file's state is held around them, and a close asked for while
//! one is up does nothing, as with the Win32 program's modal windows. The
//! editor, the window and the rest of the program are reached through
//! [`host`], which tests replace.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use paint_core::Document;
use paint_core::editor::Pixels;
use paint_core::palette;

use crate::args::Args;
use crate::codec::{self, Decoded, SaveFormat};
use crate::commands::Command;
use crate::dialogs::{Answer, Buttons, Icon};
use crate::filedialog::{self, FileType};
use crate::recovery::{self, Action, Orphan, Schedule};
use crate::settings::{self, Parts, Placement, Settings};
use crate::shared::ThemeId;
use crate::{jobs, panel, paths, ui, window};

/// What these flows use of the window and the editor.
#[cfg(not(test))]
pub(crate) mod host {
    pub(crate) use crate::dialogs::message_box;
    pub(crate) use crate::recovery::shut_down;
    pub(crate) use crate::ui::{
        document_replaced, editor_do, parts, refresh_status, theme, theme_blank, update_title, with_editor,
    };
    pub(crate) use crate::window::{open_file, placement, save_file};
}

/// The window and the editor as tests have them: an editor of their own, and
/// system windows that only a test's own stand-in answers.
#[cfg(test)]
pub(crate) mod host {
    use std::cell::{Cell, RefCell};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use paint_core::{Document, Editor, Response, View};

    use crate::dialogs::{Answer, Buttons, Icon};
    pub(crate) use crate::recovery::remove as shut_down;
    use crate::settings::Parts;
    use crate::shared::ThemeId;
    use crate::window::Placed;

    type MessageBox = Rc<dyn Fn(&str, &[&str]) -> usize>;
    type OpenFile = Rc<dyn Fn() -> Option<PathBuf>>;
    type SaveFile = Rc<dyn Fn(&[(String, String)], &Path) -> Option<(PathBuf, Option<usize>)>>;

    thread_local! {
        static EDITOR: RefCell<(Editor, View)> = RefCell::new((
            Editor::new(Document::new(8, 8, 0xFFFF_FFFF), Box::new(crate::text::FontText::new())),
            View::new(8, 8, 4),
        ));
        pub(crate) static PLACED: Cell<Placed> = Cell::new(Placed::default());
        pub(crate) static MESSAGE_BOX: RefCell<Option<MessageBox>> = const { RefCell::new(None) };
        /// The default button of the last box shown.
        pub(crate) static DEFAULT_BUTTON: Cell<Option<Answer>> = const { Cell::new(None) };
        pub(crate) static OPEN_FILE: RefCell<Option<OpenFile>> = const { RefCell::new(None) };
        pub(crate) static SAVE_FILE: RefCell<Option<SaveFile>> = const { RefCell::new(None) };
    }

    pub(crate) fn with_editor<R>(f: impl FnOnce(&mut Editor, &mut View) -> R) -> Option<R> {
        EDITOR.with_borrow_mut(|(e, v)| Some(f(e, v)))
    }

    pub(crate) fn editor_do(f: impl FnOnce(&mut Editor, &mut View) -> Response) {
        with_editor(f);
    }

    pub(crate) fn document_replaced() {}
    pub(crate) fn update_title() {}
    pub(crate) fn refresh_status() {}

    pub(crate) fn theme() -> ThemeId {
        ThemeId::ClassicLight
    }

    pub(crate) fn theme_blank() -> bool {
        true
    }

    pub(crate) fn parts() -> Parts {
        Parts::default()
    }

    pub(crate) fn placement() -> Placed {
        PLACED.get()
    }

    /// The stand-in is told the labels and names the button pressed by its
    /// place; past them is a box that was closed or could not be shown.
    pub(crate) fn message_box(
        _owner: crate::window::Id,
        _title: &str,
        text: &str,
        buttons: Buttons,
        default: Answer,
        _icon: Icon,
    ) -> Answer {
        let show = MESSAGE_BOX.with_borrow(Clone::clone).expect("a test shows no message box");
        DEFAULT_BUTTON.set(Some(default));
        let (labels, answers): (&[&str], &[Answer]) = match buttons {
            Buttons::Ok => (&["OK"], &[Answer::Ok]),
            Buttons::YesNo | Buttons::YesNoMustChoose => (&["Yes", "No"], &[Answer::Yes, Answer::No]),
            Buttons::YesNoCancel => (&["Yes", "No", "Cancel"], &[Answer::Yes, Answer::No, Answer::Cancel]),
        };
        answers.get(show(text, labels)).copied().unwrap_or(Answer::Cancel)
    }

    pub(crate) fn open_file(_title: &str, _types: &[(String, String)], _folder: Option<&Path>) -> Option<PathBuf> {
        let show = OPEN_FILE.with_borrow(Clone::clone).expect("a test shows no file window");
        show()
    }

    pub(crate) fn save_file(
        _title: &str,
        types: &[(String, String)],
        path: Option<&Path>,
    ) -> Option<(PathBuf, Option<usize>)> {
        let show = SAVE_FILE.with_borrow(Clone::clone).expect("a test shows no file window");
        show(types, path.expect("a place to start"))
    }
}

/// How often [`on_timer`] is to be called: crash recovery and its offers.
pub const TIMER: Duration = Duration::from_secs(1);
const APP: &str = "paintSimple";

/// The Save As types, in the order the dialog lists them; the first
/// extension is the one added to a name typed without one.
const SAVE_TYPES: [(SaveFormat, &str, &str, &str); 11] = [
    (SaveFormat::Png, "PNG", "PNG (*.png)", "*.png"),
    (SaveFormat::Bmp1, "Monochrome Bitmap", "Monochrome Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp4, "16 Color Bitmap", "16 Color Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp8, "256 Color Bitmap", "256 Color Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp24, "24-bit Bitmap", "24-bit Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Bmp32, "32-bit Bitmap", "32-bit Bitmap (*.bmp;*.dib)", "*.bmp;*.dib"),
    (SaveFormat::Jpeg, "JPEG", "JPEG (*.jpg;*.jpeg;*.jpe;*.jfif)", "*.jpg;*.jpeg;*.jpe;*.jfif"),
    (SaveFormat::Gif, "GIF", "GIF (*.gif)", "*.gif"),
    (SaveFormat::Tiff, "TIFF", "TIFF (*.tif;*.tiff)", "*.tif;*.tiff"),
    (SaveFormat::Ico, "Icon", "Icon (*.ico)", "*.ico"),
    (SaveFormat::Cur, "Cursor", "Cursor (*.cur)", "*.cur"),
];

/// Colors > Save Colors' types, MS Paint's first; an extension two types
/// share means the first of them unless the other is chosen.
const PALETTE_TYPES: [(palette::Format, &str, &str); 8] = [
    (palette::Format::Riff, "Palette (*.pal)", "*.pal"),
    (palette::Format::PaintShopPro, "Paint Shop Pro Palette (*.pal;*.psppalette)", "*.pal;*.psppalette"),
    (palette::Format::Gimp, "GIMP Palette (*.gpl)", "*.gpl"),
    (palette::Format::PaintNet, "Paint.NET Palette (*.txt)", "*.txt"),
    (palette::Format::ColorTable, "Adobe Color Table (*.act)", "*.act"),
    (palette::Format::ColorSwatch, "Adobe Color Swatch (*.aco)", "*.aco"),
    (palette::Format::SwatchExchange, "Adobe Swatch Exchange (*.ase)", "*.ase"),
    (palette::Format::Hex, "Hex Color List (*.hex)", "*.hex"),
];

struct State {
    /// The picture's file; `None` while untitled.
    path: Option<PathBuf>,
    /// The format File > Save writes; `None` sends Save to Save As.
    format: Option<SaveFormat>,
    /// The picture came back from crash recovery: it has unsaved changes
    /// whatever its history says.
    recovered: bool,
    /// What the program is busy with, for the status bar.
    busy: Option<String>,
    /// A close was asked for while busy.
    close_pending: bool,
    /// A system message box or file window is up.
    modal: bool,
    /// Ends the program ([`set_closer`]).
    closer: Option<fn()>,
    /// Where settings live; `None` when neither `Args::data_dir` nor the
    /// environment gives a folder.
    settings_dir: Option<PathBuf>,
    recovery_dir: Option<PathBuf>,
    /// As loaded at start-up, with the recent files kept current.
    settings: Settings,
    /// `--pos` placed the window: its place is not kept.
    placed_by_args: bool,
    /// File > New's size: the start-up picture's.
    new_size: (u32, u32),
    /// This program's crash-recovery id, schedule and lock.
    recovery_id: String,
    schedule: Schedule,
    lock: Option<recovery::Lock>,
    /// A copy left by an earlier run, waiting to be offered.
    offer: Option<Orphan>,
    test: Option<Test>,
}

struct Test {
    /// `None` lets the box appear.
    answers: VecDeque<Option<Answer>>,
    /// `None` stands for Cancel.
    paths: VecDeque<Option<PathBuf>>,
    log: Option<PathBuf>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

// ---- Start and the program's state.

/// Before the window exists: loads the settings and, for a file named on
/// the command line, starts decoding it, so that runs while the window is
/// created. Returns the settings for the caller to apply.
pub fn start(args: &Args) -> Settings {
    let settings_dir = paths::settings_dir(args.data_dir.as_deref());
    let recovery_dir = paths::recovery_dir(args.data_dir.as_deref());
    let settings = settings_dir.as_deref().map(settings::load).unwrap_or_default();
    let test = args.unattended.then(|| Test {
        answers: VecDeque::new(),
        paths: VecDeque::new(),
        log: args.data_dir.as_ref().map(|d| d.join("messages.log")),
    });
    let state = State {
        path: None,
        format: None,
        recovered: false,
        busy: None,
        close_pending: false,
        modal: false,
        closer: None,
        settings_dir,
        recovery_dir,
        settings: settings.clone(),
        placed_by_args: args.pos.is_some(),
        new_size: args.size,
        recovery_id: recovery::new_id(),
        schedule: Schedule::default(),
        lock: None,
        offer: None,
        test,
    };
    STATE.with(|s| *s.borrow_mut() = Some(state));
    if let Some(path) = &args.file {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        // The title names the file from the first frame.
        with(|s| s.path = Some(path.clone()));
        open_path_now(path, true);
    }
    settings
}

/// How [`exit`] ends the program once it may.
pub fn set_closer(closer: fn()) {
    with(|s| s.closer = Some(closer));
}

/// The window exists: a worker looks for a crash-recovery copy left by an
/// earlier run, offered on the first tick after it is found while no file
/// operation runs.
pub fn window_started() {
    let Some((dir, id)) = with(|s| s.recovery_dir.clone().map(|d| (d, s.recovery_id.clone()))).flatten() else {
        return;
    };
    jobs::spawn(move || recovery::scan(&dir, &id), |found| _ = with(|s| s.offer = found));
}

/// Every [`TIMER`]: writes or removes the crash-recovery copy, and makes a
/// waiting offer once the program is free. It can show a message box.
pub fn on_timer() {
    on_timer_at(Instant::now());
}

fn on_timer_at(now: Instant) {
    if busy() || modal() {
        return;
    }
    offer_recovery();
    let Some((unsaved, node, open)) =
        host::with_editor(|ed, _| (ed.is_modified(), ed.history().current(), ed.history().is_open()))
    else {
        return;
    };
    let unsaved = unsaved || with(|s| s.recovered).unwrap_or(false);
    let Some(action) = with(|s| {
        if s.recovery_dir.is_none() {
            return Action::Nothing;
        }
        s.schedule.decide(now, unsaved, node, open)
    }) else {
        return;
    };
    match action {
        Action::Nothing => {}
        Action::Remove => {
            with(|s| {
                if let Some(dir) = &s.recovery_dir {
                    recovery::remove(dir, &s.recovery_id);
                }
                s.schedule.on_disk = false;
                s.schedule.written = None;
            });
        }
        Action::Write => write_recovery(node),
    }
}

fn write_recovery(node: paint_core::NodeId) {
    let Some((image, transparent)) = host::with_editor(|ed, _| (snapshot(ed.doc()), ed.is_transparent())) else {
        return;
    };
    let Some((dir, id, lock, path, picture)) = with(|s| {
        let dir = s.recovery_dir.clone()?;
        s.schedule.writing = true;
        Some((dir, s.recovery_id.clone(), s.lock.take(), s.path.clone(), s.schedule.picture))
    })
    .flatten() else {
        return;
    };
    let meta = recovery::Meta { path, transparent };
    jobs::spawn(
        move || recovery::write(&dir, &id, &image, &meta, lock),
        move |(lock, r): (Option<recovery::Lock>, Result<(), String>)| {
            with(|s| {
                let same = s.schedule.picture == picture;
                s.schedule.writing = false;
                s.lock = lock;
                match r {
                    Ok(()) => {
                        s.schedule.on_disk = true;
                        s.schedule.written = same.then_some(node);
                    }
                    // Tried again after the next change, not every tick.
                    Err(_) => s.schedule.failed = same.then_some(node),
                }
            });
        },
    );
}

/// Offers a copy an earlier run left, unless the program is busy (the
/// timer tries again). Only No removes the copy unread: a box that was
/// closed or could not be shown keeps it for the next start.
fn offer_recovery() {
    let Some(orphan) = with(|s| s.offer.take()).flatten() else { return };
    let text = "paintSimple closed unexpectedly. Recover the picture?";
    match ask(text, Buttons::YesNoMustChoose, Icon::Question) {
        Answer::Yes => {}
        Answer::No => return orphan.remove(),
        _ => return,
    }
    confirm_discard(move || {
        let png = orphan.png();
        set_busy(Some("Recovering the picture...".to_string()));
        jobs::spawn(
            move || decode_document(&png),
            move |r| {
                set_busy(None);
                match r {
                    Ok((doc, _)) => {
                        let transparent = orphan.meta.transparent;
                        install(doc, transparent, orphan.meta.path.clone(), false);
                        with(|s| s.recovered = true);
                        orphan.remove();
                    }
                    // The copy is kept, being the only one: the failure may
                    // pass (too little memory, a file another program holds).
                    // It is offered again at the next start, where No removes
                    // it.
                    Err(e) => error(&format!("The picture could not be recovered.\n\n{e}")),
                }
                after_busy();
            },
        );
    });
}

pub fn busy() -> bool {
    with(|s| s.busy.is_some()).unwrap_or(false)
}

/// What the status bar shows while busy.
pub fn busy_message() -> Option<String> {
    with(|s| s.busy.clone()).flatten()
}

fn set_busy(what: Option<String>) {
    with(|s| s.busy = what);
    host::refresh_status();
}

/// Whether a command may run while a file is read or written: those that
/// neither change the picture nor start another file operation.
pub fn allowed_while_busy(c: Command) -> bool {
    matches!(
        c,
        Command::ToolBox
            | Command::ColorBox
            | Command::ColorBoxInToolBox
            | Command::StatusBar
            | Command::TextToolbar
            | Command::ZoomNormal
            | Command::ZoomLarge
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ZoomToWindow
            | Command::ZoomCustom
            | Command::ShowGrid
            | Command::ShowThumbnail
            | Command::ViewBitmap
            | Command::Fullscreen
            | Command::Theme(_)
            | Command::About
            | Command::Exit
    )
}

/// After a busy operation ends: a close asked for meanwhile goes ahead.
fn after_busy() {
    if !busy() && with(|s| std::mem::take(&mut s.close_pending)) == Some(true) {
        exit();
    }
}

/// Whether the picture has changes File > Save has not written, as the
/// save prompts ask it: steps that changed no pixel do not count.
fn unsaved() -> bool {
    host::with_editor(|ed, _| ed.differs_from_saved()).unwrap_or(false) || with(|s| s.recovered).unwrap_or(false)
}

/// The document's name as the title and the save prompt show it.
fn name() -> String {
    with(|s| s.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
        .flatten()
        .unwrap_or_else(|| "untitled".to_string())
}

/// The window title: the document's name and the program's, as Paint 98
/// shows them ("untitled - Paint").
pub fn title() -> String {
    format!("{} - {APP}", name())
}

fn folder() -> Option<PathBuf> {
    with(|s| s.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf)).flatten()
}

// ---- Message boxes and dialogs.

fn modal() -> bool {
    with(|s| s.modal).unwrap_or(false)
}

/// Runs `show`, which puts up a system window, with [`modal`] true.
fn while_modal<R>(show: impl FnOnce() -> R) -> R {
    let was = with(|s| std::mem::replace(&mut s.modal, true)).unwrap_or(false);
    let r = show();
    with(|s| s.modal = was);
    r
}

/// A message box with its first button the default one.
pub fn ask(text: &str, buttons: Buttons, icon: Icon) -> Answer {
    let first = if buttons == Buttons::Ok { Answer::Ok } else { Answer::Yes };
    ask_with(text, buttons, first, icon)
}

/// A message box over the frontmost window, titled with the program's name;
/// unattended, logged and answered from the queue instead, unless the queue
/// says to show it.
fn ask_with(text: &str, buttons: Buttons, default: Answer, icon: Icon) -> Answer {
    let queued = with(|s| {
        s.test.as_mut().map(|t| {
            t.answers.pop_front().unwrap_or(Some(match buttons {
                Buttons::Ok => Answer::Ok,
                Buttons::YesNo | Buttons::YesNoMustChoose | Buttons::YesNoCancel => Answer::No,
            }))
        })
    })
    .flatten();
    let answer = queued.flatten().unwrap_or_else(|| {
        let owner = panel::open_panels().first().copied().unwrap_or(window::MAIN);
        while_modal(|| host::message_box(owner, APP, text, buttons, default, icon))
    });
    let log = with(|s| s.test.as_ref().and_then(|t| t.log.clone())).flatten();
    if let Some(log) = log
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log)
    {
        let _ = writeln!(f, "{}\t{:?}", text.replace('\n', "\\n"), answer);
    }
    answer
}

fn error(text: &str) {
    // A box that cannot be shown must not lose what went wrong.
    eprintln!("paintSimple: {text}");
    ask(text, Buttons::Ok, Icon::Error);
}

/// Says why a file could not be opened.
pub(crate) fn refuse(f: codec::Failure) {
    error(&f.text);
}

/// Unattended, the next queued path stands for a file window's answer.
fn test_path() -> Option<Option<PathBuf>> {
    with(|s| s.test.as_mut().map(|t| t.paths.pop_front().flatten())).flatten()
}

fn open_dialog(title: &str, types: &[FileType]) -> Option<PathBuf> {
    if let Some(p) = test_path() {
        return p;
    }
    let folder = folder();
    while_modal(|| filedialog::open(title, types, folder.as_deref()))
}

fn save_dialog(title: &str, types: &[FileType], index: usize, name: &str) -> Option<(PathBuf, usize)> {
    if let Some(p) = test_path() {
        // The type follows the typed extension, as `save_target` decides.
        return p.map(|p| (p, index));
    }
    let path = folder().or_else(|| std::env::current_dir().ok()).unwrap_or_default().join(name);
    while_modal(|| filedialog::save(title, types, index, &path))
}

/// File > Open's types: every readable picture, then each format, then
/// any file.
fn image_types() -> Vec<FileType> {
    let types = codec::open_types();
    let all = types.iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>().join(";");
    let mut v = vec![("All Picture Files".to_string(), all)];
    v.extend(types);
    v.push(("All Files (*.*)".to_string(), "*.*".to_string()));
    v
}

fn save_types() -> Vec<FileType> {
    SAVE_TYPES.iter().map(|&(_, _, n, p)| (n.to_string(), p.to_string())).collect()
}

/// The 1-based Save As type of `format`.
fn save_index(format: SaveFormat) -> usize {
    SAVE_TYPES.iter().position(|t| t.0 == format).map_or(1, |i| i + 1)
}

fn format_name(format: SaveFormat) -> &'static str {
    SAVE_TYPES.iter().find(|t| t.0 == format).map_or("PNG", |t| t.1)
}

fn extensions(patterns: &str) -> impl Iterator<Item = &str> {
    patterns.split(';').map(|p| p.trim().trim_start_matches("*."))
}

/// The path and format Save As writes, from the dialog's path and its
/// 1-based type: the type, if the name's extension is one of its own; else
/// the format the extension names, as jspaint's dialog switches type when
/// a known extension is typed; else the type, with its first extension
/// added.
pub fn save_target(path: &Path, type_index: usize) -> (PathBuf, SaveFormat) {
    let (format, _, _, patterns) = SAVE_TYPES[type_index.clamp(1, SAVE_TYPES.len()) - 1];
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !ext.is_empty() && extensions(patterns).any(|e| e == ext) {
        return (path.to_path_buf(), format);
    }
    if let Some(f) = codec::format_for_path(path) {
        return (path.to_path_buf(), f);
    }
    let first = extensions(patterns).next().unwrap_or("png");
    let mut p = path.as_os_str().to_owned();
    p.push(".");
    p.push(first);
    (PathBuf::from(p), format)
}

// ---- Asking before the picture is replaced.

/// What to do about unsaved changes before the picture is replaced or the
/// program closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proceed {
    /// Nothing to save, or No: go on.
    Now,
    /// Yes: save, and go on once it succeeded.
    AfterSave,
    /// Cancel: stop.
    Stop,
}

/// Decides from whether there are unsaved changes and, only if there are,
/// the answer to "Save changes to <name>?".
pub fn decide(unsaved: bool, ask: impl FnOnce() -> Answer) -> Proceed {
    if !unsaved {
        return Proceed::Now;
    }
    match ask() {
        Answer::Yes => Proceed::AfterSave,
        Answer::No => Proceed::Now,
        _ => Proceed::Stop,
    }
}

/// Runs `then` once the picture may be replaced: at once when nothing is
/// unsaved or on No, after a successful save on Yes, never on Cancel or
/// when the save fails or its dialog is cancelled.
fn confirm_discard(then: impl FnOnce() + 'static) {
    if busy() || modal() {
        return;
    }
    let text = format!("Save changes to {}?", name());
    match decide(unsaved(), || ask(&text, Buttons::YesNoCancel, Icon::Warning)) {
        Proceed::Now => then(),
        Proceed::AfterSave => {
            save_then(Some(Box::new(then)));
        }
        Proceed::Stop => {}
    }
}

// ---- New and Open.

/// File > New, after asking to save unsaved changes: a blank picture of
/// the size the program started with, white or the theme's colour
/// ([`ui::blank_color`]).
pub fn new_document() {
    confirm_discard(|| {
        let (w, h) = with(|s| s.new_size).unwrap_or((683, 384));
        install(Document::new(w, h, ui::blank_color(host::theme(), host::theme_blank())), false, None, true);
    });
}

/// Whether the picture came from no file: File > New or the start. A
/// picture dropped or pasted in from another program has no file either,
/// which [`Editor::recolor_blank`]'s own test of the pixels tells apart.
/// Never while busy: a first save has no path yet, and the picture it is
/// writing must not change colour.
///
/// [`Editor::recolor_blank`]: paint_core::Editor::recolor_blank
pub(crate) fn has_no_file() -> bool {
    with(|s| s.path.is_none() && !s.recovered && s.busy.is_none()).unwrap_or(false)
}

/// File > Open: asks to save unsaved changes, then for a file.
pub fn open() {
    confirm_discard(|| {
        if let Some(p) = open_dialog("Open", &image_types()) {
            open_path(p);
        }
    });
}

/// File > the recent file at `index`.
pub fn open_recent(index: usize) {
    let Some(path) = with(|s| s.settings.recent.get(index).cloned()).flatten() else { return };
    confirm_discard(move || open_path(path));
}

/// The recent files for the File menu, newest first, as full paths.
pub fn recent_files() -> Vec<String> {
    with(|s| s.settings.recent.iter().map(|p| p.to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

/// Reads `path` and makes it the picture; the caller has asked about
/// unsaved changes.
fn open_path(path: PathBuf) {
    if busy() {
        return;
    }
    open_path_now(path, false);
}

fn open_path_now(path: PathBuf, from_command_line: bool) {
    set_busy(Some(format!("Opening {}...", display(&path))));
    let p = path.clone();
    jobs::spawn(
        move || decode_document(&p),
        move |r| {
            set_busy(None);
            match r {
                Ok((doc, transparent)) => install(doc, transparent, Some(path), true),
                Err(e) => {
                    // The title named the file from the start: untitled
                    // again.
                    if from_command_line {
                        with(|s| s.path = None);
                        host::update_title();
                    }
                    if !path.exists() {
                        forget_recent(&path);
                    }
                    refuse(e);
                }
            }
            after_busy();
        },
    );
}

fn display(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// A decoded file as a document, built on the worker so the UI thread only
/// swaps it in.
fn decode_document(path: &Path) -> Result<(Document, bool), codec::Failure> {
    let d = codec::decode_file(path)?;
    Ok(to_document(d)?)
}

fn to_document(d: Decoded) -> Result<(Document, bool), String> {
    let Pixels { width, height, pixels } = d.image;
    if width == 0 || height == 0 || pixels.len() != width as usize * height as usize {
        return Err("The picture has no pixels.".to_string());
    }
    let mut doc = Document::new(width, height, 0);
    doc.replace(width, height, pixels);
    Ok((doc, d.translucent))
}

/// Makes `doc` the picture: 100%, unscrolled, the title naming `path`;
/// `remember` adds the file to the recent ones.
fn install(doc: Document, transparent: bool, path: Option<PathBuf>, remember: bool) {
    host::editor_do(|ed, _| ed.replace_document(doc, transparent));
    let format = path.as_deref().and_then(codec::format_for_path);
    with(|s| {
        s.path = path.clone();
        s.format = format;
        s.recovered = false;
        s.schedule.picture_replaced();
    });
    host::document_replaced();
    if remember && let Some(p) = path {
        remember_recent(&p);
    }
}

// ---- Save.

/// File > Save: saves to the picture's file, or asks for one; returns
/// whether a save started (the picture is marked saved once it is
/// written).
pub fn save() -> bool {
    save_then(None)
}

/// File > Save As; returns whether a save started.
pub fn save_as() -> bool {
    save_as_then(None)
}

type Then = Option<Box<dyn FnOnce()>>;

fn save_then(then: Then) -> bool {
    if busy() {
        return false;
    }
    host::editor_do(|ed, _| ed.commit_pending());
    match with(|s| s.path.clone().zip(s.format)).flatten() {
        Some((path, format)) => {
            start_save(path, format, then);
            true
        }
        None => save_as_then(then),
    }
}

fn save_as_then(then: Then) -> bool {
    if busy() {
        return false;
    }
    host::editor_do(|ed, _| ed.commit_pending());
    let format = with(|s| s.format).flatten().unwrap_or(SaveFormat::Png);
    let stem = with(|s| s.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()))
        .flatten()
        .unwrap_or_else(|| "untitled".to_string());
    let Some((path, index)) = save_dialog("Save As", &save_types(), save_index(format), &stem) else {
        return false;
    };
    let (target, format) = save_target(&path, index);
    // The system asked about replacing the name as typed, not one with an
    // extension added to it.
    if target != path && target.exists() {
        let text = format!("{} already exists. Do you want to replace it?", display(&target));
        if ask_with(&text, Buttons::YesNo, Answer::No, Icon::Warning) != Answer::Yes {
            return false;
        }
    }
    start_save(target, format, then);
    true
}

fn snapshot(doc: &Document) -> Pixels {
    Pixels { width: doc.width(), height: doc.height(), pixels: doc.pixels().to_vec() }
}

/// Writes the picture to `path` as `format` on a worker, then reads the
/// file back where the format may have changed the pixels, so the picture
/// shows what was saved (jspaint's `update_from_saved_file`); then `then`.
///
/// Input is held back while busy. Should the picture have changed all the
/// same, the file holds the older one: the picture stays unsaved and `then`,
/// which would replace or close it, does not run.
fn start_save(path: PathBuf, format: SaveFormat, then: Then) {
    let Some((image, node)) = host::with_editor(|ed, _| (snapshot(ed.doc()), ed.history().current())) else {
        return;
    };
    set_busy(Some(format!("Saving {}...", display(&path))));
    let p = path.clone();
    jobs::spawn(
        move || -> Result<Option<Result<Pixels, String>>, String> {
            codec::encode_file(&p, format, &image)?;
            // PNG keeps every pixel as it is.
            Ok((format != SaveFormat::Png).then(|| codec::decode_file(&p).map(|d| d.image).map_err(|f| f.text)))
        },
        move |r| {
            set_busy(None);
            match r {
                Err(e) => error(&e),
                Ok(back) => {
                    let changed = host::with_editor(|ed, _| ed.history().is_open() || ed.history().current() != node)
                        .unwrap_or(true);
                    with(|s| {
                        s.path = Some(path.clone());
                        s.format = Some(format);
                    });
                    if !changed {
                        match back {
                            Some(Ok(image)) => {
                                let step = format!("Save As {}", format_name(format));
                                host::editor_do(|ed, _| ed.show_saved(image, &step));
                            }
                            Some(Err(e)) => {
                                error(&format!("The picture was saved, but paintSimple cannot read it back.\n\n{e}"))
                            }
                            None => {}
                        }
                        host::with_editor(|ed, _| ed.mark_saved());
                        with(|s| s.recovered = false);
                    }
                    host::update_title();
                    remember_recent(&path);
                    if !changed && let Some(then) = then {
                        then();
                    }
                }
            }
            after_busy();
        },
    );
}

// ---- Exit.

/// File > Exit and the close box: asks to save unsaved changes, then
/// saves the settings, removes the crash-recovery copy and calls the closer.
/// Returns false when the window stays: Cancel, a system window up, or busy
/// (the close then waits for the file operation), or a Yes whose save has
/// not finished (the window closes when it succeeds).
pub fn exit() -> bool {
    if modal() {
        return false;
    }
    if busy() {
        with(|s| s.close_pending = true);
        return false;
    }
    let text = format!("Save changes to {}?", name());
    match decide(unsaved(), || ask(&text, Buttons::YesNoCancel, Icon::Warning)) {
        Proceed::Now => {
            close_now();
            true
        }
        Proceed::AfterSave => {
            save_then(Some(Box::new(close_now)));
            false
        }
        Proceed::Stop => false,
    }
}

fn close_now() {
    save_settings();
    with(|s| {
        if let Some(dir) = &s.recovery_dir {
            host::shut_down(dir, &s.recovery_id);
        }
        s.lock = None;
    });
    if let Some(closer) = with(|s| s.closer).flatten() {
        closer();
    }
}

// ---- Settings.

/// The settings as the program stands: the file's (for keys this version
/// does not know, and the recent files other instances added), overlaid
/// with the theme, View, the window's place, the palette and the font.
fn current_settings() -> Option<(PathBuf, Settings)> {
    let (dir, placed_by_args) = with(|s| Some((s.settings_dir.clone()?, s.placed_by_args))).flatten()?;
    let mut s = settings::load(&dir);
    s.theme = host::theme();
    s.theme_blank = host::theme_blank();
    let parts = host::parts();
    s.parts = Parts { fullscreen: false, ..parts };
    // From here on the file says where the colour box goes.
    s.color_box_placed = true;
    if !placed_by_args
        && !parts.fullscreen
        && let Some(p) = window_placement(s.window)
    {
        s.window = Some(p);
    }
    if let Some((palette, font)) =
        host::with_editor(|ed, _| (Settings::palette_to_keep(&ed.palette_colors()), ed.font().clone()))
    {
        s.palette = palette;
        s.font = font;
    }
    Some((dir, s))
}

fn save_settings() {
    if let Some((dir, s)) = current_settings() {
        let _ = settings::save(&dir, &s);
    }
}

/// The window's unmaximized rectangle and whether it is maximized. Where
/// the system does not tell the position (Wayland), `old`'s is kept.
fn window_placement(old: Option<Placement>) -> Option<Placement> {
    let p = host::placement();
    let (w, h) = p.size;
    let (x, y) = p.position.or(old.map(|o| (o.x, o.y))).unwrap_or((0, 0));
    (w > 0 && h > 0).then_some(Placement { x, y, w, h, maximized: p.maximized })
}

/// Puts `path` first among the recent files, in the settings file too
/// (written on a worker).
fn remember_recent(path: &Path) {
    update_recent(|l| settings::add_recent(l, path));
}

fn forget_recent(path: &Path) {
    update_recent(|l| settings::remove_recent(l, path));
}

fn update_recent(change: impl FnOnce(&mut Vec<PathBuf>)) {
    let Some((dir, mut s)) = current_settings() else {
        // No settings folder: the list lives for this run only.
        with(|st| change(&mut st.settings.recent));
        return;
    };
    change(&mut s.recent);
    with(|st| st.settings.recent = s.recent.clone());
    jobs::spawn(
        move || {
            let _ = settings::save(&dir, &s);
        },
        |_| {},
    );
}

// ---- Colour files' types.

fn palette_types() -> Vec<FileType> {
    PALETTE_TYPES.iter().map(|&(_, n, p)| (n.to_string(), p.to_string())).collect()
}

/// Colors > Get Colors' types: every palette file, then each format, then
/// any file.
#[cfg_attr(not(test), expect(dead_code, reason = "milestone 5's Get Colors"))]
fn palette_open_types() -> Vec<FileType> {
    let types = palette_types();
    let mut all: Vec<&str> = types.iter().flat_map(|(_, p)| p.split(';')).collect();
    all.sort_unstable();
    all.dedup();
    let mut v = vec![("All Palette Files".to_string(), all.join(";"))];
    v.extend(types);
    v.push(("All Files (*.*)".to_string(), "*.*".to_string()));
    v
}

/// The format Save Colors writes, from the dialog's path and its 1-based
/// type: the type, if the name's extension is one of its own; else the
/// format the extension names; else the type.
#[cfg_attr(not(test), expect(dead_code, reason = "milestone 5's Save Colors"))]
fn palette_format(path: &Path, type_index: usize) -> palette::Format {
    let chosen = PALETTE_TYPES[type_index.clamp(1, PALETTE_TYPES.len()) - 1];
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    std::iter::once(&chosen).chain(&PALETTE_TYPES).find(|t| extensions(t.2).any(|e| e == ext)).unwrap_or(&chosen).0
}

// ---- Test commands.

/// A line `verb argument` from standard input, with `--unattended`. Verbs:
/// `answer yes|no|cancel|ok` queues a message box's answer, `answer show`
/// lets the box appear; `file <path>`
/// queues a file window's (`file` alone queues a Cancel); `command <name>`
/// names a menu command (new, open, save, save-as, exit, cut, copy, paste,
/// copy-to, paste-from, get-colors, save-colors, select-all, the dialogs
/// flip-rotate, stretch-skew, attributes, custom-zoom, edit-colors and
/// about, the tool windows history, text-toolbar and show-thumbnail, and
/// theme-<key> with a theme's settings key). `None`: the line was not
/// taken; `Some(Some(c))`: the caller is to run `c`.
pub fn test_command(line: &str) -> Option<Option<Command>> {
    if with(|s| s.test.is_some()) != Some(true) {
        return None;
    }
    let line = line.trim_end_matches(['\r', '\n']);
    let (verb, arg) = line.split_once(' ').unwrap_or((line, ""));
    match verb {
        "answer" => {
            let a = match arg {
                "yes" => Some(Answer::Yes),
                "no" => Some(Answer::No),
                "ok" => Some(Answer::Ok),
                "show" => None,
                _ => Some(Answer::Cancel),
            };
            with(|s| s.test.as_mut().map(|t| t.answers.push_back(a)));
        }
        "file" => {
            let p = (!arg.is_empty()).then(|| PathBuf::from(arg));
            with(|s| s.test.as_mut().map(|t| t.paths.push_back(p)));
        }
        "command" => {
            let c = match arg {
                "new" => Command::New,
                "open" => Command::Open,
                "save" => Command::Save,
                "save-as" => Command::SaveAs,
                "exit" => Command::Exit,
                "cut" => Command::Cut,
                "copy" => Command::Copy,
                "paste" => Command::Paste,
                "copy-to" => Command::CopyTo,
                "paste-from" => Command::PasteFrom,
                "get-colors" => Command::GetColors,
                "save-colors" => Command::SaveColors,
                "select-all" => Command::SelectAll,
                "flip-rotate" => Command::FlipRotate,
                "stretch-skew" => Command::StretchSkew,
                "attributes" => Command::Attributes,
                "custom-zoom" => Command::ZoomCustom,
                "edit-colors" => Command::EditColors,
                "blend-transparency" => Command::BlendTransparency,
                "about" => Command::About,
                "history" => Command::History,
                "text-toolbar" => Command::TextToolbar,
                "show-thumbnail" => Command::ShowThumbnail,
                _ => Command::Theme(ThemeId::from_key(arg.strip_prefix("theme-")?)?),
            };
            return Some(Some(c));
        }
        _ => return None,
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    const WHITE: u32 = 0xFFFF_FFFF;
    const RED: u32 = 0xFFFF_0000;
    const BLUE: u32 = 0xFF00_00FF;

    thread_local! {
        static CLOSED: Cell<u32> = const { Cell::new(0) };
    }

    /// A program of its own: a data folder that goes when dropped.
    struct Program(PathBuf);

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder_for(name: &str) -> Program {
        let dir = std::env::temp_dir().join(format!("paintSimple-files-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Program(dir)
    }

    fn args(dir: &Path, unattended: bool) -> Args {
        Args {
            pos: None,
            noactivate: false,
            topmost: false,
            zoom_pct: 100,
            size: (8, 8),
            exit_after_first_frame: false,
            timing_log: None,
            file: None,
            data_dir: Some(dir.to_path_buf()),
            unattended,
        }
    }

    fn begin(args: &Args) {
        start(args);
        set_closer(|| CLOSED.set(CLOSED.get() + 1));
    }

    fn program(name: &str) -> Program {
        let p = folder_for(name);
        begin(&args(&p.0, true));
        p
    }

    fn run(line: &str) {
        assert_eq!(test_command(line), Some(None), "{line}");
    }

    fn file(path: &Path) {
        run(&format!("file {}", path.display()));
    }

    fn until(what: &str, ready: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            jobs::run_finished();
            if ready() {
                return;
            }
            assert!(Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn idle() {
        until("the job", || !busy());
    }

    /// A change to the picture: one undo step.
    fn draw(color: u32) {
        host::editor_do(|ed, _| ed.show_saved(Pixels { width: 8, height: 8, pixels: vec![color; 64] }, "Draw"));
    }

    fn pixel() -> u32 {
        host::with_editor(|ed, _| ed.doc().pixels()[0]).unwrap()
    }

    fn picture(path: &Path, color: u32) {
        let image = Pixels { width: 8, height: 8, pixels: vec![color; 64] };
        codec::encode_file(path, SaveFormat::Png, &image).unwrap();
    }

    fn color_of(path: &Path) -> u32 {
        codec::decode_file(path).unwrap().image.pixels[0]
    }

    fn log(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("messages.log")).unwrap_or_default()
    }

    #[test]
    fn opening_asks_about_unsaved_changes() {
        let p = program("open");
        let (a, saved) = (p.0.join("a.png"), p.0.join("mine.png"));
        picture(&a, BLUE);
        draw(RED);
        // Cancel: nothing happens, and no file window is asked for.
        run("answer cancel");
        file(&a);
        open();
        assert!(!busy());
        assert_eq!((pixel(), title()), (RED, "untitled - paintSimple".into()));
        // Yes, then Cancel in Save As: nothing happens.
        run("answer yes");
        with(|s| s.test.as_mut().unwrap().paths.clear());
        run("file");
        open();
        assert!(!busy() && unsaved() && pixel() == RED);
        // Yes: saved first, then the other picture is opened.
        run("answer yes");
        file(&saved);
        file(&a);
        open();
        until("saved and opened", || !busy() && pixel() == BLUE);
        assert_eq!((color_of(&saved), title()), (RED, "a.png - paintSimple".into()));
        assert!(!unsaved());
        assert_eq!(recent_files()[0], a.to_string_lossy());
        // No: the changes go.
        draw(RED);
        run("answer no");
        file(&saved);
        open();
        idle();
        assert_eq!(title(), "mine.png - paintSimple");
        assert_eq!(color_of(&a), BLUE);
    }

    #[test]
    fn a_file_that_cannot_be_opened_changes_nothing() {
        let p = program("bad-open");
        let bad = p.0.join("bad.png");
        std::fs::write(&bad, "not a picture").unwrap();
        draw(RED);
        run("answer no");
        file(&bad);
        open();
        idle();
        assert_eq!((pixel(), title()), (RED, "untitled - paintSimple".into()));
        assert!(unsaved() && recent_files().is_empty());
        assert_eq!(log(&p.0).lines().count(), 2, "{}", log(&p.0));
    }

    #[test]
    fn the_command_line_file_that_cannot_be_opened_leaves_it_untitled() {
        let p = folder_for("command-line");
        let mut a = args(&p.0, true);
        a.file = Some(p.0.join("gone.png"));
        begin(&a);
        assert_eq!(title(), "gone.png - paintSimple");
        idle();
        assert_eq!(title(), "untitled - paintSimple");
    }

    #[test]
    fn a_failed_save_keeps_the_picture_unsaved() {
        let p = program("bad-save");
        draw(RED);
        file(&p.0.join("no such folder").join("a.png"));
        assert!(save());
        idle();
        assert!(unsaved());
        assert_eq!(title(), "untitled - paintSimple");
        // The close that wanted the save stays open.
        run("answer yes");
        file(&p.0.join("no such folder").join("a.png"));
        assert!(!exit());
        idle();
        assert_eq!(CLOSED.get(), 0);
        assert!(unsaved());
    }

    #[test]
    fn closing_asks_about_unsaved_changes() {
        let p = program("close");
        let a = p.0.join("a.png");
        draw(RED);
        run("answer cancel");
        assert!(!exit());
        assert_eq!(CLOSED.get(), 0);
        run("answer yes");
        file(&a);
        assert!(!exit());
        assert_eq!(CLOSED.get(), 0, "not before the save ends");
        idle();
        assert_eq!((CLOSED.get(), color_of(&a)), (1, RED));
        draw(BLUE);
        run("answer no");
        assert!(exit());
        assert_eq!((CLOSED.get(), color_of(&a)), (2, RED));
    }

    #[test]
    fn a_close_during_a_save_waits_for_it() {
        let p = program("close-busy");
        let a = p.0.join("a.png");
        draw(RED);
        file(&a);
        assert!(save());
        assert!(!exit() && CLOSED.get() == 0);
        idle();
        assert_eq!((CLOSED.get(), color_of(&a)), (1, RED));
    }

    #[test]
    fn a_second_request_while_busy_does_nothing() {
        let p = program("twice");
        let (a, b) = (p.0.join("a.png"), p.0.join("b.png"));
        picture(&a, RED);
        picture(&b, BLUE);
        file(&a);
        open();
        file(&b);
        open();
        new_document();
        assert!(!save());
        idle();
        assert_eq!(pixel(), RED);
        assert_eq!(with(|s| s.test.as_ref().unwrap().paths.len()), Some(1));
    }

    #[test]
    fn a_picture_changed_during_a_save_stays_unsaved() {
        let p = program("changed");
        let a = p.0.join("a.png");
        draw(RED);
        run("answer yes");
        file(&a);
        assert!(!exit());
        // What `ui` holds back while busy.
        draw(BLUE);
        idle();
        assert_eq!((color_of(&a), pixel(), CLOSED.get()), (RED, BLUE, 0));
        assert!(unsaved());
        assert_eq!(title(), "a.png - paintSimple");
    }

    #[test]
    fn a_blank_being_saved_is_not_recolored() {
        let p = program("blank");
        assert!(has_no_file());
        file(&p.0.join("a.png"));
        assert!(save());
        assert!(!has_no_file());
        idle();
    }

    #[test]
    fn an_added_extension_does_not_replace_a_file_unasked() {
        let p = program("replace");
        let a = p.0.join("a.png");
        picture(&a, BLUE);
        draw(RED);
        file(&p.0.join("a"));
        run("answer no");
        assert!(!save());
        assert!(!busy() && unsaved() && color_of(&a) == BLUE);
        file(&p.0.join("a"));
        run("answer yes");
        assert!(save());
        idle();
        assert_eq!(color_of(&a), RED);
        // Typed in full, the system's window has asked: no second question.
        draw(BLUE);
        file(&a);
        assert!(save_as());
        idle();
        assert_eq!(log(&p.0).lines().count(), 2, "{}", log(&p.0));
    }

    #[test]
    fn no_borrow_is_held_around_a_system_window() {
        let p = folder_for("borrow");
        let a = p.0.join("a.png");
        begin(&args(&p.0, false));
        // Each stand-in does what may happen under the real window.
        let inside = || {
            let _ = (title(), busy(), has_no_file());
            host::with_editor(|_, _| ());
            assert!(!exit(), "a close while a system window is up is ignored");
            new_document();
            on_timer();
        };
        let boxes = Rc::new(Cell::new(0));
        let count = boxes.clone();
        // Yes to "Save changes?".
        host::MESSAGE_BOX.set(Some(Rc::new(move |_: &str, _: &[&str]| {
            // Counted first, so a close that gets through fails here instead
            // of putting up boxes without end.
            count.set(count.get() + 1);
            assert_eq!(count.get(), 1, "a second box over the first");
            inside();
            0
        })));
        let to = a.clone();
        host::SAVE_FILE.set(Some(Rc::new(move |types: &[(String, String)], _: &Path| {
            inside();
            // The current format is listed first.
            assert_eq!(types[0].0, "PNG (*.png)");
            Some((to.clone(), None))
        })));
        draw(RED);
        assert!(!exit());
        idle();
        assert_eq!((boxes.get(), CLOSED.get(), color_of(&a)), (1, 1, RED));
        let from = a.clone();
        host::OPEN_FILE.set(Some(Rc::new(move || {
            inside();
            Some(from.clone())
        })));
        open();
        idle();
        assert_eq!(title(), "a.png - paintSimple");
    }

    #[test]
    fn a_box_that_is_closed_or_cannot_show_answers_cancel() {
        let p = folder_for("boxes");
        begin(&args(&p.0, false));
        host::MESSAGE_BOX.set(Some(Rc::new(|_: &str, _: &[&str]| 2)));
        assert_eq!(ask("?", Buttons::YesNo, Icon::Question), Answer::Cancel);
        assert_eq!(ask("?", Buttons::YesNoCancel, Icon::Question), Answer::Cancel);
    }

    #[test]
    fn the_chosen_type_is_reported_by_its_place_in_the_list() {
        let p = folder_for("types");
        begin(&args(&p.0, false));
        let types = save_types();
        let jpeg = save_index(SaveFormat::Jpeg);
        for (picked, expected) in [(Some(0), jpeg), (Some(1), 1), (Some(jpeg), jpeg + 1), (None, jpeg)] {
            host::SAVE_FILE
                .set(Some(Rc::new(move |_: &[(String, String)], path: &Path| Some((path.to_path_buf(), picked)))));
            assert_eq!(save_dialog("Save As", &types, jpeg, "a").unwrap().1, expected, "{picked:?}");
        }
    }

    #[test]
    fn closing_writes_the_settings_and_keeps_what_others_added() {
        let p = folder_for("settings");
        // As the Win32 program wrote them.
        let old = "# paintSimple settings\r\nwindow=10,20,800,600\r\nmaximized=0\r\n\
                   recent=C:\\old.png\r\nfrom-the-future=1\r\n";
        std::fs::write(p.0.join(settings::FILE), old).unwrap();
        begin(&args(&p.0, true));
        let mut other = settings::load(&p.0);
        settings::add_recent(&mut other.recent, Path::new("/other.png"));
        settings::save(&p.0, &other).unwrap();
        // Wayland: a size and no position.
        host::PLACED.set(crate::window::Placed { position: None, size: (640, 480), maximized: true });
        assert!(exit());
        let now = settings::load(&p.0);
        assert_eq!(now.recent, [PathBuf::from("/other.png"), PathBuf::from(r"C:\old.png")]);
        assert_eq!(now.window, Some(Placement { x: 10, y: 20, w: 640, h: 480, maximized: true }));
        assert!(now.to_text().contains("from-the-future=1"));
    }

    /// The files of program `id`'s copy that are there.
    fn copy_of(dir: &Path, id: &str) -> bool {
        dir.join("recovery").join(format!("{id}.png")).exists()
    }

    fn own_id() -> String {
        with(|s| s.recovery_id.clone()).unwrap()
    }

    /// Lets the timer see the change and then sit through the quiet time.
    fn write_copy(dir: &Path) {
        let now = Instant::now();
        on_timer_at(now);
        on_timer_at(now + recovery::QUIET);
        let id = own_id();
        until("the copy", || copy_of(dir, &id) && with(|s| !s.schedule.writing) == Some(true));
    }

    #[test]
    fn a_recovery_copy_is_written_and_removed() {
        let p = program("copy");
        draw(RED);
        write_copy(&p.0);
        let id = own_id();
        // Saved: removed.
        file(&p.0.join("a.png"));
        assert!(save());
        idle();
        on_timer();
        assert!(!copy_of(&p.0, &id));
        // A clean close removes it too.
        draw(BLUE);
        write_copy(&p.0);
        run("answer no");
        assert!(exit());
        assert!(!copy_of(&p.0, &id));
    }

    /// A copy left by a program that is gone, holding `png`, and the offer
    /// of it waiting.
    fn orphan(dir: &Path, png: Option<&str>) {
        let recovery = dir.join("recovery");
        let image = Pixels { width: 8, height: 8, pixels: vec![BLUE; 64] };
        let (lock, r) = recovery::write(&recovery, "r1-1", &image, &recovery::Meta::default(), None);
        r.unwrap();
        drop(lock);
        if let Some(bytes) = png {
            std::fs::write(recovery.join("r1-1.png"), bytes).unwrap();
        }
        window_started();
        until("the scan", || with(|s| s.offer.is_some()) == Some(true));
    }

    #[test]
    fn a_recovery_copy_is_offered() {
        let p = program("offer");
        orphan(&p.0, None);
        run("answer yes");
        on_timer();
        idle();
        assert_eq!((pixel(), title()), (BLUE, "untitled - paintSimple".into()));
        assert!(unsaved() && !has_no_file() && !copy_of(&p.0, "r1-1"));
    }

    #[test]
    fn a_refused_recovery_copy_is_removed() {
        let p = program("refuse");
        orphan(&p.0, None);
        run("answer no");
        on_timer();
        assert!(!busy() && pixel() == WHITE && !copy_of(&p.0, "r1-1"));
    }

    #[test]
    fn a_recovery_copy_not_taken_is_kept() {
        // Cancel at the save question, then a copy that cannot be decoded.
        let p = program("keep");
        orphan(&p.0, None);
        draw(RED);
        run("answer yes");
        run("answer cancel");
        on_timer();
        assert!(!busy() && pixel() == RED && copy_of(&p.0, "r1-1"));
        orphan(&p.0, Some("not a picture"));
        run("answer yes");
        run("answer no");
        on_timer();
        idle();
        assert!(pixel() == RED && copy_of(&p.0, "r1-1"));
        // A box that is closed, or cannot be shown, is not a No.
        with(|s| s.test = None);
        host::MESSAGE_BOX.set(Some(Rc::new(|_: &str, _: &[&str]| 2)));
        orphan(&p.0, None);
        on_timer_at(Instant::now());
        assert!(!busy() && copy_of(&p.0, "r1-1"));
    }

    #[test]
    fn test_lines_fill_the_queues_and_name_commands() {
        let _p = program("lines");
        assert_eq!(test_command("command save-as\n"), Some(Some(Command::SaveAs)));
        assert_eq!(test_command("command theme-nothing"), None);
        assert_eq!(test_command("drop /a.png"), None);
        run("answer ok");
        assert_eq!(ask("?", Buttons::Ok, Icon::Info), Answer::Ok);
        with(|s| s.test = None);
        assert_eq!(test_command("command save"), None);
    }

    #[test]
    fn the_save_prompt_decides() {
        let never = || -> Answer { panic!("no unsaved changes: nothing to ask") };
        assert_eq!(decide(false, never), Proceed::Now);
        assert_eq!(decide(true, || Answer::Yes), Proceed::AfterSave);
        assert_eq!(decide(true, || Answer::No), Proceed::Now);
        assert_eq!(decide(true, || Answer::Cancel), Proceed::Stop);
    }

    #[test]
    fn save_colors_formats() {
        use palette::Format::{Gimp, PaintShopPro, Riff, SwatchExchange};
        let f = |p: &str, i| palette_format(Path::new(p), i);
        // ".pal" is whichever of its two types is chosen, MS Paint's
        // under any other.
        assert_eq!((f("a.pal", 1), f("a.PAL", 2), f("a.pal", 3)), (Riff, PaintShopPro, Riff));
        // A known extension wins over the type; otherwise the type holds.
        assert_eq!((f("a.ase", 1), f("a", 3), f("a.v2", 3)), (SwatchExchange, Gimp, Gimp));
        let open = palette_open_types();
        assert_eq!(open[0].1, "*.aco;*.act;*.ase;*.gpl;*.hex;*.pal;*.psppalette;*.txt");
        assert_eq!(open.len(), PALETTE_TYPES.len() + 2);
    }

    #[test]
    fn save_as_target() {
        let png = save_index(SaveFormat::Png);
        let bmp8 = save_index(SaveFormat::Bmp8);
        let t = |p: &str, i| {
            let (path, f) = save_target(Path::new(p), i);
            (path.to_string_lossy().into_owned(), f)
        };
        // The type's own extension, in any case.
        assert_eq!(t(r"C:\a.PNG", png), (r"C:\a.PNG".into(), SaveFormat::Png));
        // A BMP type keeps its depth for any of its extensions.
        assert_eq!(t(r"C:\a.dib", bmp8), (r"C:\a.dib".into(), SaveFormat::Bmp8));
        // Another known extension picks its format.
        assert_eq!(t(r"C:\a.jpg", png), (r"C:\a.jpg".into(), SaveFormat::Jpeg));
        // None, or an unknown one: the type's first extension is added.
        assert_eq!(t(r"C:\a", bmp8), (r"C:\a.bmp".into(), SaveFormat::Bmp8));
        assert_eq!(t(r"C:\a.v2", png), (r"C:\a.v2.png".into(), SaveFormat::Png));
    }

    #[test]
    fn save_types_cover_every_format_once() {
        let mut seen = std::collections::HashSet::new();
        for t in SAVE_TYPES {
            assert!(seen.insert(format!("{:?}", t.0)), "{:?} twice", t.0);
            assert!(t.2.starts_with(t.1), "{} names {}", t.2, t.1);
            assert!(t.2.ends_with(&format!("({})", t.3)), "{} lists {}", t.2, t.3);
        }
        assert_eq!(save_index(SaveFormat::Cur), SAVE_TYPES.len());
    }

    #[test]
    fn open_types_list_all_pictures_first_and_any_file_last() {
        let v = image_types();
        assert_eq!(v[0].0, "All Picture Files");
        assert!(v[0].1.contains("*.png") && v[0].1.contains("*.bmp"));
        assert_eq!(v.last().unwrap().1, "*.*");
    }

    /// Replacing a file that only the added extension names starts on No.
    #[test]
    fn the_replace_question_starts_on_no() {
        let p = folder_for("replace-default");
        begin(&args(&p.0, false));
        std::fs::write(p.0.join("a.png"), b"kept").unwrap();
        let typed = p.0.join("a");
        host::SAVE_FILE.set(Some(Rc::new(move |_: &[(String, String)], _: &Path| Some((typed.clone(), Some(0))))));
        host::MESSAGE_BOX.set(Some(Rc::new(|_: &str, _: &[&str]| 1)));
        assert!(!save_as_then(None));
        assert_eq!(host::DEFAULT_BUTTON.get(), Some(Answer::No));
        assert_eq!(std::fs::read(p.0.join("a.png")).unwrap(), b"kept");
    }

    #[test]
    fn answer_show_lets_the_box_appear() {
        let p = program("show");
        host::MESSAGE_BOX.set(Some(Rc::new(|_: &str, _: &[&str]| 0)));
        run("answer show");
        assert_eq!(ask("shown?", Buttons::YesNo, Icon::Question), Answer::Yes);
        assert_eq!(ask("queued?", Buttons::YesNo, Icon::Question), Answer::No);
        assert_eq!(std::fs::read_to_string(p.0.join("messages.log")).unwrap(), "shown?\tYes\nqueued?\tNo\n");
    }
}
