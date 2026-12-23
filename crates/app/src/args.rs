//! Command-line options: a file to open, and options for tests and the
//! measurement harness: window placement without activation, a fixed
//! presenter, a timing log, a settings folder of their own and unattended
//! message boxes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presenter {
    /// GDI until the GPU swap chain is ready, then the swap chain.
    Auto,
    /// GDI only; no GPU device is created.
    Gdi,
    /// The swap chain only; nothing is drawn before it is ready.
    Flip,
}

#[derive(Clone, Debug)]
pub struct Args {
    pub presenter: Presenter,
    /// Flip presenter, for measurements: `--tearing` tears every frame the
    /// system allows, view moves included; `--no-tearing` none. Without
    /// either, Extras > Low-Latency Drawing decides (see `flip`).
    pub tearing: Option<bool>,
    /// Flip presenter, frames not torn: the sync interval passed to
    /// `Present`. 0 (the default) hands DWM the newest frame at once,
    /// replacing one still queued, which shortened click-to-frame in
    /// research/measurements.md; 1 waits for vblank and rules out tearing.
    /// Frames are drawn only on change and paced by the frame-latency
    /// waitable object, so 0 never spins.
    pub interval: u32,
    /// Outer window rectangle in physical pixels: x, y, width, height.
    pub pos: Option<(i32, i32, i32, i32)>,
    pub noactivate: bool,
    /// Keep DWM's window transitions, which are off by default: the open
    /// animation shows a new window's content in its own colours only once
    /// it ends. For comparisons with programs that keep them.
    pub transitions: bool,
    pub topmost: bool,
    /// Starting zoom in percent.
    pub zoom_pct: u32,
    pub size: (u32, u32),
    pub exit_after_first_frame: bool,
    pub timing_log: Option<PathBuf>,
    /// The picture to open: the first argument that is not an option.
    pub file: Option<PathBuf>,
    /// Settings, and crash recovery in its `recovery` folder, live here
    /// instead of `%APPDATA%\paintSimple` and `%LOCALAPPDATA%\paintSimple`.
    /// Without `--data-dir`, a `data` folder beside the executable is taken
    /// ([`portable_dir`]).
    pub data_dir: Option<PathBuf>,
    /// No message box or file dialog shows: `files` answers them from
    /// queues that `WM_COPYDATA` commands fill (see `files::test_command`).
    pub unattended: bool,
}

/// jspaint's default canvas size: a new picture's, and Image > Attributes'
/// Default.
pub const DEFAULT_SIZE: (u32, u32) = (683, 384);

pub fn parse() -> Args {
    let mut a = Args {
        presenter: Presenter::Auto,
        tearing: None,
        interval: 0,
        pos: None,
        noactivate: false,
        transitions: false,
        topmost: false,
        zoom_pct: 100,
        size: DEFAULT_SIZE,
        exit_after_first_frame: false,
        timing_log: None,
        file: None,
        data_dir: None,
        unattended: false,
    };
    // Paths keep what Windows passed, which need not be valid Unicode;
    // the rest is read as text.
    let text = |s: Option<OsString>| s.map(|s| s.to_string_lossy().into_owned());
    let mut it = std::env::args_os().skip(1);
    while let Some(raw) = it.next() {
        match raw.to_string_lossy().as_ref() {
            "--presenter" => {
                a.presenter = match text(it.next()).as_deref() {
                    Some("gdi") => Presenter::Gdi,
                    Some("flip") => Presenter::Flip,
                    _ => Presenter::Auto,
                }
            }
            "--tearing" => a.tearing = Some(true),
            "--no-tearing" => a.tearing = Some(false),
            "--interval" => a.interval = text(it.next()).and_then(|s| s.parse().ok()).unwrap_or(0).min(1),
            "--noactivate" => a.noactivate = true,
            "--transitions" => a.transitions = true,
            "--topmost" => a.topmost = true,
            "--exit-after-first-frame" => a.exit_after_first_frame = true,
            "--pos" => {
                let v: Vec<i32> =
                    text(it.next()).unwrap_or_default().split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if let [x, y, w, h] = v[..] {
                    a.pos = Some((x, y, w, h));
                }
            }
            "--zoom" => a.zoom_pct = text(it.next()).and_then(|s| s.parse().ok()).unwrap_or(100),
            "--size" => {
                let s = text(it.next()).unwrap_or_default();
                if let Some((w, h)) = s.split_once(['x', 'X'])
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                    && w > 0
                    && h > 0
                {
                    a.size = (w, h);
                }
            }
            "--timing-log" => a.timing_log = it.next().map(PathBuf::from),
            "--data-dir" => a.data_dir = it.next().map(PathBuf::from),
            "--unattended" => a.unattended = true,
            s if !s.starts_with("--") && a.file.is_none() => a.file = Some(PathBuf::from(&raw)),
            _ => {}
        }
    }
    if a.data_dir.is_none() {
        a.data_dir = std::env::current_exe().ok().and_then(|exe| portable_dir(&exe));
    }
    a
}

/// The `data` folder beside the executable `exe`, if there is one: the
/// portable download has it, so a copy on a USB stick takes its settings
/// along. Never created here: without it the program uses the profile.
fn portable_dir(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?.join("data");
    dir.is_dir().then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_folder_beside_the_executable_makes_it_portable() {
        let dir = std::env::temp_dir().join(format!("paintSimple-portable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("paintSimple.exe");
        let none = portable_dir(&exe);
        std::fs::write(dir.join("data"), "a file, not a folder").unwrap();
        let file = portable_dir(&exe);
        std::fs::remove_file(dir.join("data")).unwrap();
        std::fs::create_dir(dir.join("data")).unwrap();
        let folder = portable_dir(&exe);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((none, file, folder), (None, None, Some(dir.join("data"))));
    }
}
