//! Settings kept between runs: `settings.ini` in the folder
//! `paths::settings_dir` gives (`%APPDATA%\paintSimple` on Windows,
//! `$XDG_CONFIG_HOME/paintSimple` on Linux, `~/Library/Application
//! Support/paintSimple` on macOS), or in the folder `Args::data_dir` names:
//! a portable copy's `data`, or a test's.
//!
//! One `key=value` per line, UTF-8, `#` starts a comment; `recent` repeats,
//! newest first. A value that does not parse leaves its setting at the
//! default, and keys this version does not know are written back as they
//! were, so a newer version's settings survive an older one. The file is
//! written whole to a temporary file that is then renamed over it, so a
//! crash while writing leaves the previous file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use paint_core::editor::{DEFAULT_PALETTE, Font};

use crate::shared::ThemeId;

pub const FILE: &str = "settings.ini";

/// The File menu's recent files: Paint 98 lists four.
pub const MAX_RECENT: usize = 4;

/// The main window's last place: its normal (restored) rectangle in
/// screen pixels, and whether it was maximized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
}

/// Which parts of the window View shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    pub tool_box: bool,
    pub color_box: bool,
    /// View > Color Box in Tool Box: the colour box stands at the foot of
    /// the tool box's column, a quarter turn anticlockwise, instead of
    /// across the window's foot. Kept while the colour box is hidden.
    pub color_box_in_tool_box: bool,
    pub status_bar: bool,
    pub text_toolbar: bool,
    pub thumbnail: bool,
    pub fullscreen: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            tool_box: true,
            color_box: true,
            // Chosen for the main screen at the first start
            // (`color_box_in_tool_box_fits`).
            color_box_in_tool_box: false,
            status_bar: true,
            // Shown while a text box is open, as in Paint and jspaint.
            text_toolbar: true,
            thumbnail: false,
            fullscreen: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme: ThemeId,
    /// What View shows; Fullscreen is never kept.
    pub parts: Parts,
    /// Whether the file says where the colour box goes
    /// (`Parts::color_box_in_tool_box`); without it the first start
    /// chooses for the main screen.
    pub color_box_placed: bool,
    pub window: Option<Placement>,
    /// Newest first, at most [`MAX_RECENT`].
    pub recent: Vec<PathBuf>,
    /// The colour box, when it differs from the default palette.
    pub palette: Option<Vec<u32>>,
    /// The text tool's font.
    pub font: Font,
    /// Extras > Low-Latency Drawing.
    pub low_latency: bool,
    /// Extras > Themes > Blank Image in Theme Color.
    pub theme_blank: bool,
    /// Lines this version does not read, kept in order.
    unknown: Vec<(String, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeId::ClassicLight,
            parts: Parts::default(),
            color_box_placed: false,
            window: None,
            recent: Vec::new(),
            palette: None,
            font: Font::default(),
            low_latency: true,
            theme_blank: true,
            unknown: Vec::new(),
        }
    }
}

fn flag(v: &str) -> Option<bool> {
    match v {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

/// `RRGGBB` (opaque) or `AARRGGBB`.
fn color(v: &str) -> Option<u32> {
    let n = u32::from_str_radix(v, 16).ok()?;
    match v.len() {
        6 => Some(0xFF00_0000 | n),
        8 => Some(n),
        _ => None,
    }
}

/// `path` as the value of one `key=value` line, if it can be written there
/// unaltered: it is UTF-8 and holds no line break.
pub fn line_value(path: &Path) -> Option<&str> {
    path.to_str().filter(|s| !s.contains(['\n', '\r']))
}

fn color_text(c: u32) -> String {
    if c >> 24 == 0xFF { format!("{:06X}", c & 0xFF_FFFF) } else { format!("{c:08X}") }
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let mut maximized = false;
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        for whole in text.lines() {
            let line = whole.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let (key, v) = (key.trim(), value.trim());
            // A known key with a bad value is dropped: the default stands,
            // and the next write replaces it.
            let set = |slot: &mut bool| {
                if let Some(b) = flag(v) {
                    *slot = b;
                }
            };
            match key {
                "theme" => s.theme = ThemeId::from_key(v).unwrap_or(s.theme),
                "tool-box" => set(&mut s.parts.tool_box),
                "color-box" => set(&mut s.parts.color_box),
                "color-box-in-tool-box" => {
                    if let Some(b) = flag(v) {
                        s.parts.color_box_in_tool_box = b;
                        s.color_box_placed = true;
                    }
                }
                "status-bar" => set(&mut s.parts.status_bar),
                "text-toolbar" => set(&mut s.parts.text_toolbar),
                "thumbnail" => set(&mut s.parts.thumbnail),
                "window" => {
                    let n: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                    if let [x, y, w, h] = n[..]
                        && w > 0
                        && h > 0
                    {
                        s.window = Some(Placement { x, y, w, h, maximized: false });
                    }
                }
                "maximized" => set(&mut maximized),
                "recent" => {
                    // A file name may end in a space, so only the start of
                    // this value is trimmed.
                    let name = whole.split_once('=').map_or("", |(_, name)| name.trim_start());
                    if !name.is_empty() && s.recent.len() < MAX_RECENT {
                        s.recent.push(PathBuf::from(name));
                    }
                }
                "palette" => {
                    let p: Option<Vec<u32>> = v.split(',').map(|c| color(c.trim())).collect();
                    s.palette = p.filter(|p| !p.is_empty()).or(s.palette.take());
                }
                "font" if !v.is_empty() => s.font.family = v.to_string(),
                "font-size" => {
                    if let Some(n) = v.parse().ok().filter(|n| (1..=4096).contains(n)) {
                        s.font.size_pt = n;
                    }
                }
                "font-bold" => set(&mut s.font.bold),
                "font-italic" => set(&mut s.font.italic),
                "font-underline" => set(&mut s.font.underline),
                "font-vertical" => set(&mut s.font.vertical),
                "font-antialias" => set(&mut s.font.antialias),
                "low-latency-drawing" => set(&mut s.low_latency),
                "blank-in-theme-color" => set(&mut s.theme_blank),
                "font" => {}
                _ => s.unknown.push((key.to_string(), v.to_string())),
            }
        }
        if let Some(p) = &mut s.window {
            p.maximized = maximized;
        }
        s
    }

    pub fn to_text(&self) -> String {
        let b = |v: bool| if v { "1" } else { "0" };
        let mut out = String::from("# paintSimple settings\n");
        let mut put = |k: &str, v: &str| {
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push('\n');
        };
        put("theme", self.theme.key());
        put("tool-box", b(self.parts.tool_box));
        put("color-box", b(self.parts.color_box));
        if self.color_box_placed {
            put("color-box-in-tool-box", b(self.parts.color_box_in_tool_box));
        }
        put("status-bar", b(self.parts.status_bar));
        put("text-toolbar", b(self.parts.text_toolbar));
        put("thumbnail", b(self.parts.thumbnail));
        if let Some(p) = self.window {
            put("window", &format!("{},{},{},{}", p.x, p.y, p.w, p.h));
            put("maximized", b(p.maximized));
        }
        // A name that cannot be written as it is would read back as
        // another file, so it is left out.
        for r in self.recent.iter().filter_map(|r| line_value(r)) {
            put("recent", r);
        }
        if let Some(p) = &self.palette {
            put("palette", &p.iter().map(|&c| color_text(c)).collect::<Vec<_>>().join(","));
        }
        put("font", &self.font.family);
        put("font-size", &self.font.size_pt.to_string());
        put("font-bold", b(self.font.bold));
        put("font-italic", b(self.font.italic));
        put("font-underline", b(self.font.underline));
        put("font-vertical", b(self.font.vertical));
        put("font-antialias", b(self.font.antialias));
        put("low-latency-drawing", b(self.low_latency));
        put("blank-in-theme-color", b(self.theme_blank));
        for (k, v) in &self.unknown {
            put(k, v);
        }
        out
    }

    /// The palette to keep: `None` when it is the default one.
    pub fn palette_to_keep(palette: &[u32]) -> Option<Vec<u32>> {
        (palette != DEFAULT_PALETTE).then(|| palette.to_vec())
    }
}

/// Reads the settings in `dir`; defaults where the file is missing or
/// unreadable.
pub fn load(dir: &Path) -> Settings {
    match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => Settings::parse(&String::from_utf8_lossy(&bytes)),
        Err(_) => Settings::default(),
    }
}

/// Writes the settings to `dir`, creating it, through a temporary file
/// renamed over the old one.
pub fn save(dir: &Path, s: &Settings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    write_atomic(&dir.join(FILE), s.to_text().as_bytes())
}

/// Writes `bytes` to `path` so that a reader sees the old file or the new
/// one, never part of either: a temporary file beside it, flushed to disk,
/// renamed over it (`rename` on Unix, `MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING` on Windows: atomic on one volume of the usual
/// file systems). The temporary name is unique to the process and
/// the call, so two writers of one file never share it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{}.tmp", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Windows and macOS name files without regard to case, as they are usually
/// set up; other systems tell `a.png` from `A.png`.
const FOLD_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// Puts `path` first in `list`, removing an earlier entry for the same file
/// ([`same_path`]), and keeps at most [`MAX_RECENT`].
pub fn add_recent(list: &mut Vec<PathBuf>, path: &Path) {
    add_recent_folding(list, path, FOLD_CASE);
}

fn add_recent_folding(list: &mut Vec<PathBuf>, path: &Path, fold: bool) {
    remove_recent_folding(list, path, fold);
    list.insert(0, path.to_path_buf());
    list.truncate(MAX_RECENT);
}

/// Drops `path` from `list`.
pub fn remove_recent(list: &mut Vec<PathBuf>, path: &Path) {
    remove_recent_folding(list, path, FOLD_CASE);
}

fn remove_recent_folding(list: &mut Vec<PathBuf>, path: &Path, fold: bool) {
    list.retain(|p| !same_path_folding(p, path, fold));
}

/// Whether two paths are written alike, without regard to case on Windows
/// and macOS.
pub fn same_path(a: &Path, b: &Path) -> bool {
    same_path_folding(a, b, FOLD_CASE)
}

/// [`same_path`] with the system's rule as a parameter, so tests cover both.
fn same_path_folding(a: &Path, b: &Path, fold: bool) -> bool {
    let lower = |p: &Path| p.as_os_str().to_string_lossy().to_lowercase();
    if fold { lower(a) == lower(b) } else { a.as_os_str() == b.as_os_str() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let d = std::env::temp_dir().join(format!("paintSimple-settings-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn round_trip() {
        let s = Settings {
            theme: ThemeId::Occult,
            parts: Parts { tool_box: false, text_toolbar: true, color_box_in_tool_box: true, ..Parts::default() },
            color_box_placed: true,
            window: Some(Placement { x: -1900, y: 20, w: 900, h: 640, maximized: true }),
            recent: vec![PathBuf::from(r"C:\Pictures\a b.png"), PathBuf::from(r"D:\x=y\é.bmp")],
            palette: Some(vec![0xFF00_0000, 0x80FF_FFFF, 0xFF12_3456]),
            font: Font { family: "Comic Sans MS".into(), size_pt: 36, bold: true, vertical: true, ..Font::default() },
            low_latency: false,
            theme_blank: false,
            unknown: vec![],
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    /// Without the key, the first start chooses where the colour box goes;
    /// with it, the file decides.
    #[test]
    fn the_colour_box_place_is_kept_only_once_written() {
        let s = Settings::parse("color-box=1\n");
        assert!(!s.color_box_placed);
        assert!(!s.to_text().contains("color-box-in-tool-box"));
        for v in [false, true] {
            let s = Settings::parse(&format!("color-box-in-tool-box={}\n", u8::from(v)));
            assert!(s.color_box_placed);
            assert_eq!(s.parts.color_box_in_tool_box, v);
            assert!(s.to_text().contains(&format!("\ncolor-box-in-tool-box={}\n", u8::from(v))));
        }
        assert!(!Settings::parse("color-box-in-tool-box=sideways\n").color_box_placed);
    }

    #[test]
    fn empty_and_missing_give_defaults() {
        assert_eq!(Settings::parse(""), Settings::default());
        assert_eq!(load(Path::new(r"C:\nonexistent\paintSimple\nowhere")), Settings::default());
    }

    #[test]
    fn bad_values_leave_defaults() {
        let s = Settings::parse(
            "theme=plaid\ntool-box=maybe\nwindow=1,2,3\npalette=00000G,FFFFFF\nfont-size=0\nfont-size=99999\n\
             low-latency-drawing=off\n",
        );
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn unknown_keys_survive() {
        let text = "\u{FEFF}# comment\r\nfuture-thing = 42\r\ntheme=classic-dark\r\nno equals sign\r\n";
        let s = Settings::parse(text);
        assert_eq!(s.theme, ThemeId::ClassicDark);
        let again = Settings::parse(&s.to_text());
        assert_eq!(again, s);
        assert!(s.to_text().contains("\nfuture-thing=42\n"));
    }

    #[test]
    fn maximized_without_window_is_ignored_and_recent_is_capped() {
        let mut text = String::from("maximized=1\n");
        for i in 0..6 {
            text.push_str(&format!("recent=C:\\{i}.png\n"));
        }
        let s = Settings::parse(&text);
        assert_eq!(s.window, None);
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], PathBuf::from(r"C:\0.png"));
    }

    #[test]
    fn save_then_load_and_no_temporary_left() {
        let dir = scratch();
        let s = Settings { theme: ThemeId::ClassicDark, ..Settings::default() };
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir), s);
        // Overwriting goes through the rename too.
        let s2 = Settings { theme: ThemeId::Occult, ..Settings::default() };
        save(&dir, &s2).unwrap();
        assert_eq!(load(&dir), s2);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from(FILE)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recent_list() {
        let mut l = Vec::new();
        for p in [r"C:\a.png", r"C:\b.png", r"C:\c.png", r"C:\d.png", r"C:\e.png"] {
            add_recent_folding(&mut l, Path::new(p), true);
        }
        let names = |l: &[PathBuf]| l.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(&l), [r"C:\e.png", r"C:\d.png", r"C:\c.png", r"C:\b.png"]);
        // Opening one again moves it first, whatever its case (the Windows
        // and macOS rule).
        add_recent_folding(&mut l, Path::new(r"c:\C.PNG"), true);
        assert_eq!(names(&l), [r"c:\C.PNG", r"C:\e.png", r"C:\d.png", r"C:\b.png"]);
        remove_recent_folding(&mut l, Path::new(r"C:\E.png"), true);
        assert_eq!(names(&l), [r"c:\C.PNG", r"C:\d.png", r"C:\b.png"]);
    }

    #[test]
    fn case_matters_only_where_the_system_says_so() {
        let (a, b) = (Path::new("/p/a.png"), Path::new("/p/A.PNG"));
        assert!(same_path_folding(a, b, true));
        assert!(!same_path_folding(a, b, false));
        assert!(same_path_folding(a, a, false));
        assert_eq!(same_path(a, b), cfg!(any(windows, target_os = "macos")));
    }

    #[test]
    fn a_recent_file_that_cannot_be_written_as_it_is_is_left_out() {
        let kept = PathBuf::from("/p/kept.png");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut recent = vec![PathBuf::from("/p/a\nb.png"), PathBuf::from("/p/c\r"), kept.clone()];
        #[cfg(unix)]
        recent.push(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(
            b"/p/\xff.png".to_vec(),
        )));
        let s = Settings { recent, ..Settings::default() };
        assert_eq!(Settings::parse(&s.to_text()).recent, [kept]);
    }

    #[test]
    fn a_recent_file_keeps_the_space_that_ends_its_name() {
        let s = Settings { recent: vec![PathBuf::from("/p/a.png ")], ..Settings::default() };
        assert_eq!(Settings::parse(&s.to_text()), s);
        // Every other value is still trimmed.
        assert_eq!(Settings::parse("font = Arial \r\n").font.family, "Arial");
    }

    #[test]
    fn default_palette_is_not_kept() {
        assert_eq!(Settings::palette_to_keep(&DEFAULT_PALETTE), None);
        let mut p = DEFAULT_PALETTE.to_vec();
        p[3] = 0xFF12_3456;
        assert_eq!(Settings::palette_to_keep(&p), Some(p));
    }
}
