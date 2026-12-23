//! Where the settings and crash recovery live on each system
//! (research/portability.md, Paths). The folder `Args::data_dir` names, a
//! portable copy's `data` or a test's, wins everywhere. Nothing here creates
//! a folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const APP: &str = "paintSimple";

#[derive(Clone, Copy, Debug)]
enum Os {
    Windows,
    Mac,
    /// Linux and every other Unix: the XDG base directories.
    Unix,
}

const OS: Os = if cfg!(windows) {
    Os::Windows
} else if cfg!(target_os = "macos") {
    Os::Mac
} else {
    Os::Unix
};

/// The folder of `settings.ini`; `None` when the environment names none.
pub fn settings_dir(data_dir: Option<&Path>) -> Option<PathBuf> {
    settings_in(OS, data_dir, |name| std::env::var_os(name))
}

/// The folder of the crash-recovery copies; `None` when the environment
/// names none.
pub fn recovery_dir(data_dir: Option<&Path>) -> Option<PathBuf> {
    recovery_in(OS, data_dir, |name| std::env::var_os(name))
}

fn settings_in(os: Os, data_dir: Option<&Path>, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(dir) = data_dir {
        return Some(dir.to_path_buf());
    }
    match os {
        Os::Windows => folder(&var, "APPDATA").map(|d| d.join(APP)),
        Os::Mac => application_support(&var),
        Os::Unix => xdg(&var, "XDG_CONFIG_HOME", ".config"),
    }
}

fn recovery_in(os: Os, data_dir: Option<&Path>, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let base = match (data_dir, os) {
        (Some(dir), _) => Some(dir.to_path_buf()),
        (None, Os::Windows) => folder(&var, "LOCALAPPDATA").map(|d| d.join(APP)),
        (None, Os::Mac) => application_support(&var),
        (None, Os::Unix) => xdg(&var, "XDG_STATE_HOME", ".local/state"),
    };
    base.map(|d| d.join("recovery"))
}

/// The folder the variable `name` holds; an empty value counts as unset.
fn folder(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    var(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// [`folder`], ignoring a relative path, which would move with the working
/// folder. `has_root` rather than `is_absolute`, so that the Unix rules can
/// be tested on Windows too.
fn rooted(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    folder(var, name).filter(|p| p.has_root())
}

fn application_support(var: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    rooted(var, "HOME").map(|h| h.join("Library/Application Support").join(APP))
}

/// The program's folder under the XDG base directory `name`, which defaults
/// to `default` in the home folder.
fn xdg(var: &impl Fn(&str) -> Option<OsString>, name: &str, default: &str) -> Option<PathBuf> {
    rooted(var, name).or_else(|| rooted(var, "HOME").map(|h| h.join(default))).map(|d| d.join(APP))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings and recovery folders where only `vars` are set.
    fn dirs(os: Os, data_dir: Option<&str>, vars: &[(&str, &str)]) -> (Option<PathBuf>, Option<PathBuf>) {
        let var = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v));
        let data_dir = data_dir.map(Path::new);
        (settings_in(os, data_dir, var), recovery_in(os, data_dir, var))
    }

    fn both(settings: &str, recovery: &str) -> (Option<PathBuf>, Option<PathBuf>) {
        (Some(PathBuf::from(settings)), Some(PathBuf::from(recovery)))
    }

    #[test]
    fn a_data_folder_wins_on_every_system() {
        for os in [Os::Windows, Os::Mac, Os::Unix] {
            let vars = [("APPDATA", "/a"), ("LOCALAPPDATA", "/l"), ("HOME", "/h"), ("XDG_CONFIG_HOME", "/c")];
            assert_eq!(dirs(os, Some("data"), &vars), both("data", "data/recovery"), "{os:?}");
        }
    }

    #[test]
    fn windows_folders() {
        let vars = [("APPDATA", "/roaming"), ("LOCALAPPDATA", "/local"), ("HOME", "/h")];
        assert_eq!(dirs(Os::Windows, None, &vars), both("/roaming/paintSimple", "/local/paintSimple/recovery"));
    }

    #[test]
    fn mac_folders() {
        let vars = [("HOME", "/Users/u"), ("XDG_CONFIG_HOME", "/c"), ("XDG_STATE_HOME", "/s")];
        let dir = "/Users/u/Library/Application Support/paintSimple";
        assert_eq!(dirs(Os::Mac, None, &vars), both(dir, &format!("{dir}/recovery")));
    }

    #[test]
    fn unix_folders() {
        let defaults = both("/home/u/.config/paintSimple", "/home/u/.local/state/paintSimple/recovery");
        assert_eq!(dirs(Os::Unix, None, &[("HOME", "/home/u")]), defaults);
        let vars = [("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/c"), ("XDG_STATE_HOME", "/s")];
        assert_eq!(dirs(Os::Unix, None, &vars), both("/c/paintSimple", "/s/paintSimple/recovery"));
        for ignored in ["", "relative/folder"] {
            let vars = [("HOME", "/home/u"), ("XDG_CONFIG_HOME", ignored), ("XDG_STATE_HOME", ignored)];
            assert_eq!(dirs(Os::Unix, None, &vars), defaults, "{ignored:?}");
        }
    }

    #[test]
    fn no_usable_variable_gives_no_folder() {
        for os in [Os::Windows, Os::Mac, Os::Unix] {
            assert_eq!(dirs(os, None, &[]), (None, None), "{os:?}");
            let empty = [("APPDATA", ""), ("LOCALAPPDATA", ""), ("HOME", "")];
            assert_eq!(dirs(os, None, &empty), (None, None), "{os:?}");
        }
        assert_eq!(dirs(Os::Unix, None, &[("HOME", "relative")]), (None, None));
    }
}
