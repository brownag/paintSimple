//! A private session: a headless sway with folders of its own, the program in
//! it, and the process that removes all of it when the driver ends.
//!
//! The driver holds one end of a pipe to that process (`driver reap`), which
//! waits for the pipe to close. It closes when a session is dropped, on a
//! panic too, and when the driver dies in any way, `kill -9` and Ctrl+C
//! included (the process is in a group of its own). It then ends every process
//! whose `XDG_RUNTIME_DIR` is the session's and removes the session's folder.
//! Killing that process as well would leave the session behind.
//!
//! A session for the Windows program has a Wine prefix in its folder. Only
//! that prefix's server is ended, and only its server folder removed: the user
//! may have Wine programs of their own running.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{SocketAddr, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};
use serde_json::Value;

use crate::input::{self, Button, Input};

/// How long anything may take before a test gives up.
const DEADLINE: Duration = Duration::from_secs(15);
/// How long between two looks.
const POLL: Duration = Duration::from_millis(20);

// ---- The folder and what cleans it up.

/// A new folder `<tmp>/psd-<pid>-<n>`, only the user's.
fn new_dir() -> Result<PathBuf, String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("psd-{}-{n}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
}

/// Refuses any folder but one that process `driver` made with [`new_dir`]: the
/// reaper ends processes and removes files by it.
fn check_dir(dir: &Path, driver: u32) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("refusing {}: {why}", dir.display()));
    let number = dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(&format!("psd-{driver}-")));
    if !number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        return refuse("not the name of a session of the driver that asks");
    }
    if dir.parent() != Some(std::env::temp_dir().as_path()) {
        return refuse("not in the temporary folder");
    }
    // Not following a link: a link is not a folder here.
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return refuse("not there") };
    if !meta.is_dir() {
        return refuse("not a folder");
    }
    if meta.uid() != rustix::process::getuid().as_raw() || meta.mode() & 0o7777 != 0o700 {
        return refuse("not the user's alone");
    }
    Ok(())
}

/// Whether `environ` (as `/proc/<pid>/environ` has it) holds exactly `entry`.
fn has_entry(environ: &[u8], entry: &[u8]) -> bool {
    environ.split(|&b| b == 0).any(|e| e == entry)
}

/// The processes of the session in `dir`: those whose `XDG_RUNTIME_DIR` is its
/// `run` folder, whole.
pub fn processes_of(dir: &Path) -> Vec<u32> {
    let mut entry = b"XDG_RUNTIME_DIR=".to_vec();
    entry.extend_from_slice(dir.join("run").as_os_str().as_bytes());
    let Ok(all) = std::fs::read_dir("/proc") else { return Vec::new() };
    all.filter_map(|p| p.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid > 1 && pid != std::process::id())
        .filter(|pid| std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|e| has_entry(&e, &entry)))
        .collect()
}

/// `driver reap <dir>`: waits for standard input to close, then ends the
/// session's processes and removes its folder.
pub fn reap(dir: &Path) -> Result<(), String> {
    check_dir(dir, std::os::unix::process::parent_id())?;
    // The driver starts nothing before it has read this.
    println!("ready");
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    let prefix = std::fs::metadata(dir.join(PREFIX)).ok();
    if prefix.is_some() {
        let mut command = Command::new("wineserver");
        private_env(&mut command, dir);
        wine_env(&mut command, dir);
        // It fails when no server is left to end.
        let _ = command.arg("-k").stderr(Stdio::null()).status();
    }
    for signal in [Signal::TERM, Signal::KILL] {
        let start = Instant::now();
        let mut told = Vec::new();
        loop {
            let left = processes_of(dir);
            if left.is_empty() || start.elapsed() > Duration::from_secs(3) {
                break;
            }
            for pid in left {
                if !told.contains(&pid)
                    && let Some(p) = Pid::from_raw(pid as i32)
                {
                    let _ = rustix::process::kill_process(p, signal);
                    told.push(pid);
                }
            }
            std::thread::sleep(POLL);
        }
    }
    // Wine keeps its server's socket outside the prefix, in a folder that
    // stays behind.
    if let Some(prefix) = prefix {
        let uid = rustix::process::getuid().as_raw();
        for server in server_dirs(uid, prefix.dev(), prefix.ino()) {
            let _ = std::fs::remove_dir_all(server);
        }
    }
    // Not following links. The folder was checked to be a session's.
    std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

// ---- Wine.

/// The session's Wine prefix, in its folder.
const PREFIX: &str = "wineprefix";

/// What points Wine at the session's prefix and nowhere else.
fn wine_env(command: &mut Command, dir: &Path) {
    command
        .env("WINEPREFIX", dir.join(PREFIX))
        .env("WINEDEBUG", "-all")
        // No installers of Mono or Gecko, and no entries in the desktop's menus.
        .env("WINEDLLOVERRIDES", "mscoree,mshtml,winemenubuilder.exe=d");
}

/// The folder of the server of the prefix that is inode `ino` of device `dev`,
/// in each place Wine may have made it: under `/run/user` where the user has a
/// folder there (whatever `XDG_RUNTIME_DIR` says), else under `/tmp`.
fn server_dirs(uid: u32, dev: u64, ino: u64) -> [PathBuf; 2] {
    [format!("/run/user/{uid}/wine"), format!("/tmp/.wine-{uid}")]
        .map(|wine| PathBuf::from(format!("{wine}/server-{dev:x}-{ino:x}")))
}

/// Makes the session's prefix, on X display `display`.
fn make_prefix(dir: &Path, display: &str) -> Result<(), String> {
    let log = dir.join("wine.log");
    let io = |e: std::io::Error| format!("{}: {e}", log.display());
    let out = std::fs::File::create(&log).map_err(io)?;
    let mut command = Command::new("wineboot");
    private_env(&mut command, dir);
    wine_env(&mut command, dir);
    // Files, not pipes: Wine's services stay and would hold a pipe open.
    let status = command
        .arg("-i")
        .env("DISPLAY", display)
        .stdin(Stdio::null())
        .stdout(out.try_clone().map_err(io)?)
        .stderr(out)
        .status()
        .map_err(|e| format!("cannot start wineboot: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("wineboot: {status}\n{}", tail(&log))) }
}

struct Reaper {
    child: Child,
    /// The session's sway, waited for once the reaper has ended it.
    sway: Option<Child>,
}

impl Reaper {
    fn start(dir: &Path) -> Result<Self, String> {
        // A copy of the driver whose `main` lacks the `reap` case runs the
        // whole driver as its reaper, which starts a session and a reaper of
        // its own, without end.
        if std::env::args().nth(1).as_deref() == Some("reap") {
            return Err("refusing to start a reaper from a reaper".into());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(exe)
            .arg("reap")
            .arg(dir)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start the reaper: {e}"))?;
        let mut ready = String::new();
        if let Some(out) = child.stdout.take() {
            let _ = BufReader::new(out).read_line(&mut ready);
        }
        let reaper = Self { child, sway: None };
        if ready.trim() == "ready" { Ok(reaper) } else { Err("the reaper refused the session".into()) }
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
        if let Some(sway) = &mut self.sway {
            let _ = sway.wait();
        }
    }
}

// ---- The proof that a socket is the session's.

/// Fails unless the process listening at the other end of `socket` is `pid`.
fn check_peer(socket: &UnixStream, pid: u32) -> Result<(), String> {
    let peer = rustix::net::sockopt::socket_peercred(socket).map_err(|e| e.to_string())?;
    let peer = peer.pid.as_raw_nonzero().get();
    if u32::try_from(peer) != Ok(pid) {
        return Err(format!("refusing a socket of process {peer}, not of this session's sway ({pid})"));
    }
    Ok(())
}

/// Connects to `path` and checks that sway, process `pid`, listens there.
fn connect(path: &Path, pid: u32) -> Result<UnixStream, String> {
    let socket = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
    check_peer(&socket, pid)?;
    Ok(socket)
}

/// Checks both sockets of X display `display` (":1"), in the folder all share.
fn check_display(display: &str, pid: u32) -> Result<(), String> {
    let number: u32 = display.strip_prefix(':').and_then(|n| n.parse().ok()).ok_or("sway named no X display")?;
    let path = format!("/tmp/.X11-unix/X{number}");
    drop(connect(Path::new(&path), pid)?);
    // libxcb may try the abstract socket of the same name first.
    let name = SocketAddr::from_abstract_name(path.as_bytes()).map_err(|e| e.to_string())?;
    if let Ok(socket) = UnixStream::connect_addr(&name) {
        check_peer(&socket, pid)?;
    }
    Ok(())
}

// ---- Pictures.

/// A picture of the output: red, green and blue bytes, row by row.
#[derive(PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Image {
    /// The colour at `(x, y)`, which is inside the picture.
    pub fn at(&self, (x, y): (u32, u32)) -> [u8; 3] {
        let i = (y * self.width + x) as usize * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }
}

/// `grim -t ppm`'s output: `P6`, width, height, 255, each ended by one white
/// space, then the pixels.
fn parse_ppm(data: &[u8]) -> Option<Image> {
    let mut fields = data.splitn(4, |b| b.is_ascii_whitespace());
    let mut field = || std::str::from_utf8(fields.next()?).ok();
    if field()? != "P6" {
        return None;
    }
    let (width, height): (u32, u32) = (field()?.parse().ok()?, field()?.parse().ok()?);
    let rest = fields.next()?.strip_prefix(b"255\n")?;
    (rest.len() == width as usize * height as usize * 3).then(|| Image { width, height, rgb: rest.to_vec() })
}

// ---- The program.

/// The program under test, its standard input and output piped to here.
pub struct Program {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    log: PathBuf,
    /// For a Windows program.
    wine: Option<Windows>,
}

/// What finds a Windows program under Wine, where the process started here is
/// not the program but waits for it.
struct Windows {
    /// The session's folder.
    dir: PathBuf,
    /// The program's file name, which is its window's class too.
    name: String,
}

/// Ends the processes of the session in `dir` whose command line has `name`,
/// and waits until they are gone, so that the next run finds no window of
/// theirs.
fn end_named(dir: &Path, name: &str) {
    let name = name.to_ascii_lowercase();
    let start = Instant::now();
    loop {
        let mut left = processes_of(dir);
        left.retain(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|c| String::from_utf8_lossy(&c).to_ascii_lowercase().contains(&name))
        });
        if left.is_empty() || start.elapsed() > Duration::from_secs(3) {
            return;
        }
        for p in left.into_iter().filter_map(|pid| Pid::from_raw(pid as i32)) {
            let _ = rustix::process::kill_process(p, Signal::KILL);
        }
        std::thread::sleep(POLL);
    }
}

impl Program {
    fn spawn(mut command: Command, log: PathBuf) -> Result<Self, String> {
        let file = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(file);
        let mut child = command.spawn().map_err(|e| format!("cannot start the program: {e}"))?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else { return Err("the program has no pipes".into()) };
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, stdin, lines, log, wine: None })
    }

    /// Sends a test verb and waits for the line that answers it.
    pub fn verb(&mut self, line: &str) -> Result<String, String> {
        writeln!(self.stdin, "{line}").map_err(|e| format!("{line}: {e}"))?;
        self.lines.recv_timeout(DEADLINE).map_err(|e| format!("{line}: no answer: {e}"))
    }

    pub fn kill(&mut self) {
        if let Some(windows) = &self.wine {
            end_named(&windows.dir, &windows.name);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// How the program ended, if it has.
    pub fn exited(&mut self) -> Result<Option<ExitStatus>, String> {
        self.child.try_wait().map_err(|e| e.to_string())
    }

    /// What it has written to standard error.
    pub fn log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.log).unwrap_or_default()).into_owned()
    }
}

/// A test that gives up leaves no window to be taken for the next one's.
impl Drop for Program {
    fn drop(&mut self) {
        if self.wine.is_some() && !matches!(self.child.try_wait(), Ok(Some(_))) {
            self.kill();
        }
    }
}

// ---- The session.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Wayland,
    X11,
}

/// The program's window, as sway has it.
pub struct WindowInfo {
    /// Sway's number for it.
    pub id: u64,
    /// `xdg_shell` or `xwayland`.
    pub shell: String,
    /// x, y, width and height, in points.
    pub rect: (u32, u32, u32, u32),
}

pub struct Session {
    pub backend: Backend,
    /// The program is a Windows one, run under Wine.
    pub wine: bool,
    scale: f64,
    dir: PathBuf,
    wayland: PathBuf,
    ipc: PathBuf,
    display: String,
    /// The output's size in points.
    output: (u32, u32),
    /// The window's rectangle when [`Session::wait_for_window`] last saw it.
    window: (u32, u32, u32, u32),
    input: Input,
    /// Last, so that it outlives the rest.
    _reaper: Reaper,
}

/// An environment with nothing of the desktop's in it.
fn private_env(command: &mut Command, dir: &Path) {
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    command
        .env("LANG", "C.UTF-8")
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("HOME", dir.join("home"))
        // Unset, libdbus would find the desktop's bus by itself, and a file
        // window would open there.
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
}

/// Waits until `ready` gives something.
pub fn poll<T>(what: &str, mut ready: impl FnMut() -> Result<Option<T>, String>) -> Result<T, String> {
    let start = Instant::now();
    loop {
        if let Some(value) = ready()? {
            return Ok(value);
        }
        if start.elapsed() > DEADLINE {
            return Err(format!("no sign of {what} in {DEADLINE:?}"));
        }
        std::thread::sleep(POLL);
    }
}

/// The first file in `folder` whose name `wanted` takes.
fn find(folder: &Path, wanted: impl Fn(&str) -> bool) -> Option<PathBuf> {
    std::fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .find(|e| e.file_name().to_str().is_some_and(&wanted))
        .map(|e| e.path())
}

/// The last lines of the file at `path`.
fn tail(path: &Path) -> String {
    let text = String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    format!("--- {}:\n{}\n", path.display(), lines[lines.len().saturating_sub(20)..].join("\n"))
}

impl Session {
    /// A headless sway with one output of `size` pixels at `scale`, its
    /// sockets checked, and a pointer and keyboard in it. With `wine`, a Wine
    /// prefix too.
    pub fn start(backend: Backend, scale: f64, size: (u32, u32), wine: bool) -> Result<Self, String> {
        let dir = new_dir()?;
        let mut reaper = Reaper::start(&dir)?;
        let io = |e: std::io::Error| format!("{}: {e}", dir.display());
        for name in ["run", "home", "data"] {
            std::fs::DirBuilder::new().mode(0o700).create(dir.join(name)).map_err(io)?;
        }
        let display_file = dir.join("display");
        let config = format!(
            "output HEADLESS-1 mode {}x{} scale {scale}\n\
             default_border none\n\
             default_floating_border none\n\
             exec printenv DISPLAY > '{}'\n",
            size.0,
            size.1,
            display_file.display()
        );
        std::fs::write(dir.join("sway.cfg"), config).map_err(io)?;
        let log = dir.join("sway.log");
        let out = std::fs::File::create(&log).map_err(io)?;
        let mut command = Command::new("sway");
        private_env(&mut command, &dir);
        let child = command
            .arg("-c")
            .arg(dir.join("sway.cfg"))
            .env("WLR_BACKENDS", "headless")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .stdin(Stdio::null())
            .stdout(out.try_clone().map_err(io)?)
            .stderr(out)
            .spawn()
            .map_err(|e| format!("cannot start sway: {e}"))?;

        let sway = reaper.sway.insert(child);
        let pid = sway.id();
        let run = dir.join("run");
        let started = poll("sway", || {
            if let Ok(Some(status)) = sway.try_wait() {
                return Err(format!("sway ended: {status}"));
            }
            let wayland = find(&run, |n| n.starts_with("wayland-") && !n.ends_with(".lock"));
            let ipc = find(&run, |n| n.starts_with("sway-ipc.") && n.ends_with(".sock"));
            let display = std::fs::read_to_string(&display_file).unwrap_or_default();
            Ok(match (wayland, ipc) {
                (Some(w), Some(i)) if display.ends_with('\n') => Some((w, i, display.trim().to_owned())),
                _ => None,
            })
        });
        let (wayland, ipc, display) = started.map_err(|e| format!("{e}\n{}", tail(&log)))?;
        // Before anything is sent: each socket is this sway's.
        drop(connect(&ipc, pid)?);
        check_display(&display, pid)?;
        let input = Input::new(connect(&wayland, pid)?)?;
        if wine {
            make_prefix(&dir, &display)?;
        }

        let mut session = Self {
            backend,
            wine,
            scale,
            dir,
            wayland,
            ipc,
            display,
            output: (0, 0),
            window: (0, 0, 0, 0),
            input,
            _reaper: reaper,
        };
        let outputs = session.ask("get_outputs")?;
        let (_, _, w, h) = rect(&outputs[0]).ok_or("sway has no output")?;
        session.output = (w, h);
        Ok(session)
    }

    /// The session's folder; `data` in it is the program's `--data-dir`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// The output's size in points.
    pub fn output_size(&self) -> (u32, u32) {
        self.output
    }

    pub fn logs(&self) -> String {
        let wine = if self.wine { tail(&self.dir.join("wine.log")) } else { String::new() };
        tail(&self.dir.join("sway.log")) + &wine + &tail(&self.dir.join("app.log"))
    }

    /// Empties the program's data folder and writes `settings` there.
    pub fn fresh_data(&self, settings: &str) -> Result<(), String> {
        let data = self.dir.join("data");
        let io = |e: std::io::Error| format!("{}: {e}", data.display());
        std::fs::remove_dir_all(&data).map_err(io)?;
        std::fs::DirBuilder::new().mode(0o700).create(&data).map_err(io)?;
        // `settings.rs`'s file name.
        std::fs::write(data.join("settings.ini"), settings).map_err(io)
    }

    /// Starts `exe` in the session, unattended and with the session's data
    /// folder, then `args`, with `env` added.
    pub fn spawn_app(&self, exe: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Program, String> {
        let mut command = Command::new(if self.wine { Path::new("wine") } else { exe });
        private_env(&mut command, &self.dir);
        if self.wine {
            wine_env(&mut command, &self.dir);
            // No `SDL_VIDEODRIVER`: to the program this is Windows. From a
            // folder on Wine's `Z:`, the paths it is given are Linux's.
            command.arg(exe).env("DISPLAY", &self.display).current_dir(&self.dir);
        } else {
            match self.backend {
                Backend::Wayland => command.env("SDL_VIDEODRIVER", "wayland").env("WAYLAND_DISPLAY", &self.wayland),
                Backend::X11 => command.env("SDL_VIDEODRIVER", "x11").env("DISPLAY", &self.display),
            };
        }
        command.envs(env.iter().copied()).arg("--unattended").arg("--data-dir").arg(self.dir.join("data")).args(args);
        let mut program = Program::spawn(command, self.dir.join("app.log"))?;
        if self.wine {
            program.wine =
                exe.file_name().map(|n| Windows { dir: self.dir.clone(), name: n.to_string_lossy().into_owned() });
        }
        Ok(program)
    }

    /// What `swaymsg -t <what>` answers.
    fn ask(&self, what: &str) -> Result<Value, String> {
        self.swaymsg(&["-t", what])
    }

    /// What `swaymsg -r <args>` answers.
    fn swaymsg(&self, args: &[&str]) -> Result<Value, String> {
        let mut command = Command::new("swaymsg");
        private_env(&mut command, &self.dir);
        let out = command.env("SWAYSOCK", &self.ipc).arg("-r").args(args).output().map_err(|e| e.to_string())?;
        serde_json::from_slice(&out.stdout).map_err(|e| format!("swaymsg {}: {e}", args.join(" ")))
    }

    /// Waits for sway to show the window of `app`.
    pub fn wait_for_window(&mut self, app: &Program) -> Result<WindowInfo, String> {
        let wanted = wanted_of(app);
        let window = poll("the program's window", || Ok(find_window(&self.ask("get_tree")?, &wanted)))?;
        self.window = window.rect;
        if self.wine {
            // The program has heard of its new size once it has painted it.
            self.settled()?;
            // Wine can be left believing that its window is at its smallest
            // while sway has it over the whole output, and input then goes to
            // parts that are not where the program says. Two changes of its
            // size tell it again.
            for change in ["floating enable, resize set 800 600", "floating disable"] {
                self.swaymsg(&[&format!("[con_id={}] {change}", window.id)])?;
                self.settled()?;
            }
        }
        Ok(window)
    }

    /// Every window of `app` that sway shows.
    pub fn windows_of(&self, app: &Program) -> Result<Vec<WindowInfo>, String> {
        let mut all = Vec::new();
        find_windows(&self.ask("get_tree")?, &wanted_of(app), &mut all);
        Ok(all)
    }

    /// Tells sway to do `command`.
    pub fn sway(&self, command: &str) -> Result<(), String> {
        let reply = self.swaymsg(&[command])?;
        match reply[0]["success"].as_bool() {
            Some(true) => Ok(()),
            _ => Err(format!("sway: {command}: {reply}")),
        }
    }

    /// The window that sway numbers `id`, which pointer positions are in from
    /// now on.
    pub fn window(&mut self, id: u64) -> Result<WindowInfo, String> {
        let wanted = |node: &Value| node["id"].as_u64() == Some(id);
        let window = poll("a window", || Ok(find_window(&self.ask("get_tree")?, &wanted)))?;
        self.window = window.rect;
        Ok(window)
    }

    /// Waits until sway has no window `id`: under Wine, where a window is
    /// found by its class, the next program's must not be taken for this one.
    pub fn gone(&self, id: u64) -> Result<(), String> {
        let wanted = |node: &Value| node["id"].as_u64() == Some(id);
        poll("a window to go", || Ok(find_window(&self.ask("get_tree")?, &wanted).is_none().then_some(())))
    }

    /// A window other than `id`, once sway shows one.
    pub fn other_window(&self, id: u64) -> Result<u64, String> {
        let wanted = |node: &Value| node["id"].as_u64() != Some(id);
        poll("a second window", || Ok(find_window(&self.ask("get_tree")?, &wanted).map(|w| w.id)))
    }

    /// Pixels per point of the program: sway enlarges an X11 program's picture
    /// itself, so to it a point is a pixel.
    fn per_point(&self) -> (u32, u32) {
        match self.backend {
            Backend::Wayland => input::fraction(self.scale),
            Backend::X11 => (1, 1),
        }
    }

    /// The window's size in the program's pixels.
    pub fn window_pixels(&self) -> (u32, u32) {
        self.pixels((self.window.2, self.window.3))
    }

    /// A size in points in the program's pixels.
    pub fn pixels(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let (n, d) = self.per_point();
        let px = |points: u32| (points * n + d / 2) / d;
        (px(width), px(height))
    }

    /// Where a pixel of the window is in a picture of the output.
    pub fn in_grab(&self, (x, y): (u32, u32)) -> (u32, u32) {
        let (n, d) = self.per_point();
        let at =
            |origin: u32, p: u32| ((f64::from(origin) + f64::from(p * d) / f64::from(n)) * self.scale + 1e-6) as u32;
        (at(self.window.0, x), at(self.window.1, y))
    }

    pub fn grab(&self) -> Result<Image, String> {
        let mut command = Command::new("grim");
        private_env(&mut command, &self.dir);
        let out = command
            .env("WAYLAND_DISPLAY", &self.wayland)
            .args(["-t", "ppm", "-"])
            .output()
            .map_err(|e| e.to_string())?;
        parse_ppm(&out.stdout).ok_or_else(|| format!("grim: {}", String::from_utf8_lossy(&out.stderr)))
    }

    /// A picture that two grabs in a row agree on.
    pub fn settled(&self) -> Result<Image, String> {
        let mut last = self.grab()?;
        poll("a picture that stays", || {
            std::thread::sleep(Duration::from_millis(80));
            let next = self.grab()?;
            let same = next == last;
            last = next;
            Ok(same.then_some(()))
        })?;
        Ok(last)
    }

    /// Moves the pointer to a pixel of the window.
    pub fn move_to(&mut self, px: (u32, u32)) -> Result<(), String> {
        let units = input::pointer_units(px, (self.window.0, self.window.1), self.per_point(), self.output);
        self.input.motion(units)
    }

    pub fn button(&mut self, button: Button, down: bool) -> Result<(), String> {
        self.input.button(button, down)
    }

    /// A left click on a pixel of the window.
    pub fn click(&mut self, px: (u32, u32)) -> Result<(), String> {
        self.move_to(px)?;
        self.button(Button::Left, true)?;
        self.button(Button::Left, false)
    }

    pub fn wheel(&mut self, x: i32, y: i32) -> Result<(), String> {
        self.input.wheel(x, y)
    }

    pub fn set_mods(&mut self, mask: u32) -> Result<(), String> {
        self.input.set_mods(mask)
    }

    pub fn key(&mut self, code: u32, down: bool) -> Result<(), String> {
        self.input.key(code, down)
    }

    pub fn tap(&mut self, code: u32) -> Result<(), String> {
        self.input.tap(code)
    }

    pub fn text(&mut self, text: &str) -> Result<(), String> {
        self.input.text(text)
    }
}

/// Which nodes of sway's tree are windows of `app`. Under Wine the window's
/// process is not the one started here.
fn wanted_of(app: &Program) -> impl Fn(&Value) -> bool {
    let pid = u64::from(app.child.id());
    move |node| match &app.wine {
        Some(windows) => {
            node["window_properties"]["class"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(&windows.name))
        }
        None => node["pid"].as_u64() == Some(pid),
    }
}

/// x, y, width and height of a node of sway's tree.
fn rect(node: &Value) -> Option<(u32, u32, u32, u32)> {
    let r = &node["rect"];
    let n = |key: &str| r[key].as_u64().and_then(|v| u32::try_from(v).ok());
    Some((n("x")?, n("y")?, n("width")?, n("height")?))
}

/// The first window that `wanted` takes in the tree under `node`.
fn find_window(node: &Value, wanted: &dyn Fn(&Value) -> bool) -> Option<WindowInfo> {
    let mut all = Vec::new();
    find_windows(node, wanted, &mut all);
    all.into_iter().next()
}

/// Every window that `wanted` takes in the tree under `node`.
fn find_windows(node: &Value, wanted: &dyn Fn(&Value) -> bool, all: &mut Vec<WindowInfo>) {
    if wanted(node)
        && let Some(shell) = node["shell"].as_str()
        && let (Some(id), Some(rect)) = (node["id"].as_u64(), rect(node))
    {
        all.push(WindowInfo { id, shell: shell.to_owned(), rect });
        return;
    }
    for child in ["nodes", "floating_nodes"].iter().flat_map(|key| node[*key].as_array().into_iter().flatten()) {
        find_windows(child, wanted, all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_reaper_takes_only_a_session_folder() {
        let me = std::process::id();
        let good = new_dir().unwrap();
        check_dir(&good, me).unwrap();
        // Another driver's.
        assert!(check_dir(&good, me + 1).is_err());
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check_dir(&good, me).is_err(), "open to others");
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o700)).unwrap();

        let link = std::env::temp_dir().join(format!("psd-{me}-999999"));
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(check_dir(&link, me).is_err(), "a link");
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "").unwrap();
        assert!(check_dir(&link, me).is_err(), "a file");
        std::fs::remove_file(&link).unwrap();
        assert!(check_dir(&link, me).is_err(), "not there");

        // The right name in another place, and other folders.
        let inside = good.join(format!("psd-{me}-1"));
        std::fs::DirBuilder::new().mode(0o700).create(&inside).unwrap();
        assert!(check_dir(&inside, me).is_err(), "not in the temporary folder");
        for other in ["/", "/run/user/1000", "relative", &format!("/tmp/psd-{me}-"), &format!("/tmp/psd-{me}-1/..")] {
            assert!(check_dir(Path::new(other), me).is_err(), "{other}");
        }
        std::fs::remove_dir_all(&good).unwrap();
    }

    #[test]
    fn only_the_whole_variable_marks_a_process() {
        let entry = b"XDG_RUNTIME_DIR=/tmp/psd-1-0/run";
        assert!(has_entry(b"A=1\0XDG_RUNTIME_DIR=/tmp/psd-1-0/run\0B=2\0", entry));
        for other in [
            "XDG_RUNTIME_DIR=/tmp/psd-1-0/run2",
            "XDG_RUNTIME_DIR=/tmp/psd-1-0/run/x",
            "XDG_RUNTIME_DIR=/run/user/1000",
            "OLD_XDG_RUNTIME_DIR=/tmp/psd-1-0/run",
            "A=XDG_RUNTIME_DIR=/tmp/psd-1-0/run",
        ] {
            assert!(!has_entry(other.as_bytes(), entry), "{other}");
        }
    }

    #[test]
    fn another_process_socket_is_refused() {
        let dir = new_dir().unwrap();
        let path = dir.join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        connect(&path, std::process::id()).unwrap();
        let refused = connect(&path, std::process::id() + 1).unwrap_err();
        assert!(refused.starts_with("refusing"), "{refused}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_window_is_found_in_the_tree() {
        let tree = serde_json::json!({"nodes": [{"floating_nodes": [
            {"id": 5, "shell": "xwayland", "pid": 7, "window_properties": {"class": "PaintSimple.exe"},
             "rect": {"x": 1, "y": 2, "width": 3, "height": 4}}
        ]}]});
        let by_class = |n: &Value| {
            n["window_properties"]["class"].as_str().is_some_and(|c| c.eq_ignore_ascii_case("paintsimple.exe"))
        };
        assert_eq!(find_window(&tree, &by_class).map(|w| w.rect), Some((1, 2, 3, 4)));
        assert!(find_window(&tree, &|n| n["pid"].as_u64() == Some(8)).is_none());
        // The main window and a dialog of one program are both listed.
        let two = serde_json::json!({"nodes": [
            {"id": 5, "shell": "xdg_shell", "pid": 7, "rect": {"x": 0, "y": 0, "width": 9, "height": 9}},
            {"floating_nodes": [
                {"id": 6, "shell": "xdg_shell", "pid": 7, "rect": {"x": 1, "y": 1, "width": 3, "height": 3}}
            ]}
        ]});
        let mut all = Vec::new();
        find_windows(&two, &|n| n["pid"].as_u64() == Some(7), &mut all);
        assert_eq!(all.iter().map(|w| w.id).collect::<Vec<_>>(), [5, 6]);
    }

    #[test]
    fn a_wine_server_folder_is_named_by_its_prefix() {
        let [run, tmp] = server_dirs(1000, 0x10305, 0xd0_8813);
        assert_eq!(run, Path::new("/run/user/1000/wine/server-10305-d08813"));
        assert_eq!(tmp, Path::new("/tmp/.wine-1000/server-10305-d08813"));
    }

    #[test]
    fn a_ppm_is_read() {
        let image = parse_ppm(b"P6\n2 1\n255\n\x01\x02\x03\x04\x05\x06").unwrap();
        assert_eq!((image.width, image.height, image.at((1, 0))), (2, 1, [4, 5, 6]));
        assert!(parse_ppm(b"P6\n2 1\n255\n\x01").is_none());
        assert!(parse_ppm(b"").is_none());
    }

    #[test]
    fn a_verb_is_answered_by_a_line() {
        let dir = new_dir().unwrap();
        let mut program = Program::spawn(Command::new("cat"), dir.join("log")).unwrap();
        assert_eq!(program.verb("state"), Ok("state".into()));
        assert_eq!(program.verb("answer yes"), Ok("answer yes".into()));
        program.child.kill().unwrap();
        program.child.wait().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
