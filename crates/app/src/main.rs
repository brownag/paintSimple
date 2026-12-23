//! paintSimple: a native, Windows 98-style Paint.
//!
//! The program is moving from Win32 to SDL3, for Linux, Windows and macOS.
//! It opens its window; drawing in it, menus and files are still to come.
#![windows_subsystem = "windows"]
// Much of what compiles so far has no caller yet.
// Remove this in milestone 4.
#![allow(dead_code)]

mod args;
mod art;
mod chrome;
mod codec;
mod commands;
mod cursor;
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
mod scrollbar;
mod settings;
mod shared;
mod sys;
mod text;
mod timing;
mod ui;
mod uitext;
mod widgets;
mod window;

use paint_core::{Document, Editor};

fn main() {
    timing::mark("main");
    let args = args::parse();
    let settings = paths::settings_dir(args.data_dir.as_deref()).map(|d| settings::load(&d)).unwrap_or_default();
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
