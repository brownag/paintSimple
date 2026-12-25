//! paintSimple's test driver, for Linux: it starts a headless sway of its own,
//! starts the program in it on Wayland or X11, sends it pointer and keyboard
//! input, takes pictures, talks to it on standard input and output, and stops
//! what it started, however it ends. It never reads the desktop's
//! `WAYLAND_DISPLAY`, `DISPLAY` or `SWAYSOCK`.
//!
//! Needs `sway`, `swaymsg`, `grim` and `Xwayland` installed; `--wine` also
//! `wine`.
//!
//! Commands, from this folder:
//!
//! ```text
//! cargo run --release -- smoke --exe <paintSimple> [--backend wayland|x11] [--scale 1|1.8] [--size 1600x1000]
//! cargo run --release -- tools --exe <paintSimple> [--backend wayland|x11] [--scale 1|1.8] [--only <scenario>]
//! cargo run --release -- tools --wine --exe <paintSimple.exe> [--only <scenario>]
//! cargo run --release -- menus --exe <paintSimple> [--out <folder>] [--backend wayland|x11] [--scale 1|1.8] [--wine]
//! cargo run --release -- dialogs --exe <paintSimple> [--out <folder>] [--backend wayland|x11] [--scale 1|1.8] [--wine]
//! cargo test
//! ```
//!
//! Every command without `--backend` or `--scale` runs both of each, side by
//! side. `menus` opens every menu and runs every command by mouse
//! and by keyboard (`menus.rs`); `--out` keeps its pictures. `dialogs` drives every dialog, message box, tool
//! window and fullscreen mode (`menus/dialogs.rs`). `tools` draws with every tool through the window and through
//! `paint-core` and compares the saved pictures (`tools.rs`). `--wine` runs the
//! Windows program under Wine, on X11 at scale 1, in a Wine prefix of the
//! session's own.

/// The program's own text renderer and fonts, for the direct run.
#[path = "../../../crates/app/src/fonts.rs"]
#[allow(dead_code)]
mod fonts;
mod input;
mod menus;
mod scenarios;
mod session;
#[path = "../../../crates/app/src/text.rs"]
mod text;
mod tools;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use session::{Backend, Session};

const USAGE: &str = "usage: driver smoke|tools|menus|dialogs --exe <paintSimple> [--backend wayland|x11] [--scale S]\n\
                     smoke: [--size WxH]; tools: [--only <scenario>] [--wine]\n\
                     menus, dialogs: [--out <folder>] [--wine]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        // Not for people: the process that cleans up after a session.
        Some("reap") if args.len() == 2 => session::reap(Path::new(&args[1])),
        Some(command @ ("smoke" | "tools" | "menus" | "dialogs")) => sessions(command, &args[1..]),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// What a command's options ask for.
#[derive(Debug)]
struct Options<'a> {
    exe: PathBuf,
    backends: Vec<Backend>,
    scales: Vec<f64>,
    size: (u32, u32),
    only: Option<&'a str>,
    out: Option<PathBuf>,
    wine: bool,
}

fn options<'a>(command: &str, args: &'a [String]) -> Result<Options<'a>, String> {
    let mut exe = None;
    let mut backends = vec![Backend::Wayland, Backend::X11];
    let mut scales = vec![1.0, 1.8];
    let mut size = (1600, 1000);
    let mut only = None;
    let mut out = None;
    let mut wine = false;
    let mut it = args.iter();
    while let Some(option) = it.next() {
        // The one option with no value. Every command but `smoke` takes it:
        // that one's checks are of the Linux program.
        if option == "--wine" && command != "smoke" {
            wine = true;
            continue;
        }
        let value = it.next().ok_or(USAGE)?;
        match option.as_str() {
            "--exe" => exe = Some(std::path::absolute(value).map_err(|e| e.to_string())?),
            "--backend" => {
                backends = vec![match value.as_str() {
                    "wayland" => Backend::Wayland,
                    "x11" => Backend::X11,
                    _ => return Err(USAGE.into()),
                }]
            }
            "--scale" => scales = vec![value.parse().map_err(|_| USAGE)?],
            "--only" if command == "tools" => only = Some(value.as_str()),
            "--out" if command == "menus" || command == "dialogs" => {
                out = Some(std::path::absolute(value).map_err(|e| e.to_string())?)
            }
            "--size" if command == "smoke" => {
                let (w, h) = value.split_once('x').ok_or(USAGE)?;
                size = (w.parse().map_err(|_| USAGE)?, h.parse().map_err(|_| USAGE)?);
            }
            _ => return Err(USAGE.into()),
        }
    }
    let exe: PathBuf = exe.ok_or(USAGE)?;
    if wine {
        // sway enlarges an X11 program's picture, so at any scale but 1 the
        // screen could not be compared.
        if args.iter().any(|a| a == "--backend") && backends != [Backend::X11]
            || args.iter().any(|a| a == "--scale") && scales != [1.0]
        {
            return Err("--wine runs on X11 at scale 1".into());
        }
        (backends, scales) = (vec![Backend::X11], vec![1.0]);
    }
    Ok(Options { exe, backends, scales, size, only, out, wine })
}

/// Runs `command` in a session of each backend and scale, side by side.
fn sessions(command: &str, args: &[String]) -> Result<(), String> {
    let Options { exe, backends, scales, size, only, out, wine } = options(command, args)?;
    if let Some(out) = &out {
        std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    let started = Instant::now();
    let failed = std::thread::scope(|scope| {
        let runs: Vec<_> = backends
            .iter()
            .flat_map(|&b| scales.iter().map(move |&s| (b, s)))
            .map(|(backend, scale)| {
                let (exe, out) = (&exe, out.as_deref());
                scope.spawn(move || {
                    if command == "menus" || command == "dialogs" {
                        let run = if command == "menus" { menus::run } else { menus::dialogs::run };
                        let (failed, report) = run(exe, backend, scale, wine, out);
                        print!("{report}");
                        return failed;
                    }
                    if command == "tools" {
                        let (failed, report) = tools::run(exe, backend, scale, wine, only);
                        print!("{report}");
                        return failed;
                    }
                    let t = Instant::now();
                    let result = smoke_one(exe, backend, scale, size);
                    let secs = t.elapsed().as_secs_f32();
                    match &result {
                        Ok(()) => println!("{backend:?} at {scale}: passed in {secs:.1} s"),
                        Err(e) => println!("{backend:?} at {scale}: FAILED in {secs:.1} s: {e}"),
                    }
                    result.is_err()
                })
            })
            .collect();
        runs.into_iter().any(|run| run.join().unwrap_or(true))
    });
    println!("{command}: {:.1} s", started.elapsed().as_secs_f32());
    if failed { Err(format!("{command} failed")) } else { Ok(()) }
}

fn smoke_one(exe: &Path, backend: Backend, scale: f64, size: (u32, u32)) -> Result<(), String> {
    let mut session = Session::start(backend, scale, size, false)?;
    let dir = session.dir().to_owned();
    let result = checks(&mut session, exe, size).map_err(|e| format!("{e}\n{}", session.logs()));
    drop(session);
    let left = session::processes_of(&dir);
    if !left.is_empty() || dir.exists() {
        return Err(format!("left behind: processes {left:?}, folder {}: {:?}", dir.display(), result.err()));
    }
    result
}

/// The centre of the caption button `from_right` points (at 100%) left of the
/// frame's right border, in window pixels. The numbers are `frame.rs`'s, until
/// the `layout` verb tells where the buttons are.
fn caption_button(width: u32, ui_scale: u32, border: u32, from_right: u32) -> (u32, u32) {
    (width - (border + from_right) * ui_scale, (border + 9) * ui_scale)
}

fn checks(s: &mut Session, exe: &Path, size: (u32, u32)) -> Result<(), String> {
    let wayland = s.backend == Backend::Wayland;
    let env: &[(&str, &str)] = if wayland { &[("WAYLAND_DEBUG", "1")] } else { &[] };
    let mut app = s.spawn_app(exe, &[], env)?;

    // 1. The window, on the protocol asked for, filling the output.
    let window = s.wait_for_window(&app)?;
    let shell = if wayland { "xdg_shell" } else { "xwayland" };
    if window.shell != shell {
        return Err(format!("the window's shell is {}, not {shell}", window.shell));
    }
    let output = s.output_size();
    if window.rect != (0, 0, output.0, output.1) {
        return Err(format!("the window is at {:?} of an output of {output:?}", window.rect));
    }

    // 2. A picture of the right size, the window painted to its far corner.
    // X11's program has a scale of 1: sway enlarges its picture.
    let (w, h) = s.window_pixels();
    let ui = if wayland { s.scale().round().max(1.0) as u32 } else { 1 };
    let image = s.settled()?;
    if (image.width, image.height) != size {
        return Err(format!("the picture is {}x{}, not {size:?}", image.width, image.height));
    }
    let corner = s.in_grab((w - 3 * ui, h - 3 * ui));
    if image.at(corner) == [0, 0, 0] {
        return Err(format!("nothing is painted at {corner:?}"));
    }

    // 3. Input arrives, and at the pixel it was sent to. Only Wayland tells.
    if wayland {
        let sent = [(10, 10), (701, 333), (w - 1, h - 1)];
        for at in sent {
            s.move_to(at)?;
        }
        s.wheel(0, 1)?;
        s.set_mods(input::CTRL)?;
        s.tap(input::KEY_A)?;
        s.set_mods(0)?;
        let scale = s.scale();
        session::poll("the input in the program's log", || {
            let log = app.log();
            let pixels = motions(&log, scale);
            let key = log
                .lines()
                .any(|l| l.contains("wl_keyboard") && l.contains(".key(") && l.ends_with(&format!("{}, 1)", 30)));
            let ctrl = log.lines().any(|l| l.contains("wl_keyboard") && l.contains(".modifiers(") && ctrl_held(l));
            let wheel = log.lines().any(|l| l.contains("wl_pointer") && l.contains(".axis("));
            Ok((pixels.ends_with(&sent) && key && ctrl && wheel).then_some(()))
        })?;
    }

    // 4. Maximise: sway ignores the request of a Wayland window. X11 calls a
    // tiled window maximised, so it has no border, and the click restores it.
    let border = if wayland { 4 } else { 0 };
    let edge = s.in_grab((1, h / 2));
    let before = s.settled()?.at(edge);
    s.click(caption_button(w, ui, border, 28))?;
    if !wayland {
        // The program redraws its frame at the next event after the restore,
        // which it may hear of late: move until the border shows.
        let mut step = 0;
        session::poll("the border of a restored window", || {
            step ^= 1;
            s.move_to((w / 2 + step, h / 2))?;
            Ok((s.grab()?.at(edge) != before).then_some(()))
        })?;
    }
    s.settled()?;
    if let Some(status) = app.exited()? {
        return Err(format!("the maximise button ended the program: {status}"));
    }
    let rect = s.wait_for_window(&app)?.rect;
    if rect != window.rect {
        return Err(format!("the maximise button moved the window to {rect:?}"));
    }

    // 5. Close.
    s.click(caption_button(w, ui, 4, 10))?;
    let status = session::poll("the program to end", || app.exited())?;
    if !status.success() {
        return Err(format!("the program ended with {status}"));
    }
    Ok(())
}

/// The window pixels of the pointer positions in a `WAYLAND_DEBUG` log, by the
/// rule of `window.rs`: `floor((point + 1/256) * scale)`.
fn motions(log: &str, scale: f64) -> Vec<(u32, u32)> {
    log.lines()
        .filter(|l| l.contains("wl_pointer") && (l.contains(".motion(") || l.contains(".enter(")))
        .filter_map(|l| {
            let mut args = l.trim_end_matches(')').rsplit(", ");
            let mut pixel = || {
                let point: f64 = args.next()?.parse().ok()?;
                Some(((point + 1.0 / 256.0) * scale).floor() as u32)
            };
            let y = pixel()?;
            Some((pixel()?, y))
        })
        .collect()
}

/// Whether a `wl_keyboard.modifiers` line says that Ctrl is down.
fn ctrl_held(line: &str) -> bool {
    line.split(", ").nth(1).and_then(|m| m.parse::<u32>().ok()).is_some_and(|m| m & input::CTRL != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_is_x11_at_scale_1() {
        let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        for line in ["--wine --exe a", "--exe a --scale 1 --wine --backend x11"] {
            let line = args(line);
            let o = options("tools", &line).unwrap();
            assert!(o.wine);
            assert_eq!((o.backends, o.scales), (vec![Backend::X11], vec![1.0]));
        }
        for line in ["--wine --exe a --backend wayland", "--scale 1.8 --wine --exe a"] {
            assert_eq!(options("tools", &args(line)).unwrap_err(), "--wine runs on X11 at scale 1");
        }
        assert!(options("smoke", &args("--wine --exe a")).is_err());
        let line = args("--exe a");
        let o = options("tools", &line).unwrap();
        assert!(!o.wine);
        assert_eq!((o.backends.len(), o.scales.len()), (2, 2));
    }

    #[test]
    fn menus_keeps_pictures_and_takes_wine() {
        let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let line = args("--exe a --out b --wine");
        let o = options("menus", &line).unwrap();
        assert!(o.wine && o.out.unwrap().ends_with("b"));
        assert!(options("menus", &args("--exe a --only x")).is_err());
        assert!(options("menus", &args("--exe a --size 1x1")).is_err());
        assert!(options("tools", &args("--exe a --out b")).is_err());
        let line = args("--exe a --out b --wine");
        assert!(options("dialogs", &line).unwrap().out.is_some());
    }

    #[test]
    fn a_wayland_log_gives_the_pixels_back() {
        let log = "[  1.0]  -> wl_pointer@3.enter(7, wl_surface@9, 5.55468750, 5.55468750)\n\
                   [  2.0] wl_pointer#3.motion(12, 389.44140625, 185.00000000)\n\
                   [  3.0] wl_pointer@3.button(8, 13, 272, 1)\n";
        assert_eq!(motions(log, 1.8), [(10, 10), (701, 333)]);
        assert!(ctrl_held("wl_keyboard@3.modifiers(9, 4, 0, 0, 0)"));
        assert!(!ctrl_held("wl_keyboard@3.modifiers(4, 0, 0, 0, 0)"));
    }
}
