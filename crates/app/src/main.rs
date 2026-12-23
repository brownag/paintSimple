//! paintSimple: a native, Windows 98-style Paint.
//!
//! The program is moving from Win32 to SDL3, for Linux, Windows and macOS.
//! Until it has its window, it only reads its command line.

// Much of what compiles so far has no caller until there is a window.
// Remove this in milestone 4.
#![allow(dead_code)]

mod args;
mod art;
mod chrome;
mod codec;
mod commands;
mod cursor;
mod draw;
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
mod uitext;
mod widgets;
mod window;

fn main() {
    let _ = args::parse();
    eprintln!("paintSimple: this branch has no window yet.");
    std::process::exit(1);
}
