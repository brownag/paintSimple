//! paintSimple: a native, Windows 98-style Paint.
//!
//! The program is moving from Win32 to SDL3, for Linux, Windows and macOS.
//! It opens its window, draws and keeps files, with its menus, dialogs, tool
//! windows and fullscreen; the clipboard, dropped files and input methods are
//! still to come.
#![windows_subsystem = "windows"]

mod args;
mod art;
mod chrome;
mod codec;
mod colorpick;
mod commands;
mod cursor;
mod dialogs;
mod draw;
mod filedialog;
mod files;
mod fonts;
mod frame;
mod jobs;
mod menu;
mod panel;
mod paths;
mod recovery;
mod screen;
mod scrollbar;
mod settings;
mod shared;
mod sys;
mod testing;
mod text;
mod timing;
mod toolwin;
mod ui;
mod uitext;
mod widgets;
mod window;

use paint_core::{Document, Editor};

fn main() {
    timing::mark("main");
    let args = args::parse();
    // Also starts decoding a file named on the command line, which then
    // runs while the window is created.
    let settings = files::start(&args);
    let (w, h) = args.size;
    let blank = ui::blank_color(settings.theme, settings.theme_blank);
    let mut editor = Editor::new(Document::new(w, h, blank), Box::new(text::FontText::new()));
    let _ = editor.set_blank(settings.theme_blank.then_some(blank));
    editor.history_mut().set_budget(history_budget());
    if let Some(p) = settings.palette.clone() {
        let _ = editor.set_palette(p);
    }
    let _ = editor.set_font(settings.font.clone());
    if let Err(e) = ui::run(args, settings, editor) {
        eprintln!("paintSimple: no window can be opened: {e}");
        std::process::exit(1);
    }
}

/// The undo history's cap in bytes: a quarter of the physical memory, or
/// 1 GiB if the system does not say. Past it the oldest steps go first.
fn history_budget() -> usize {
    match window::memory_mb() {
        0 => 1 << 30,
        mb => usize::try_from(mb.saturating_mul(1 << 20) / 4).unwrap_or(usize::MAX),
    }
}
