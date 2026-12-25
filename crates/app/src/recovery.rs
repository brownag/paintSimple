//! Crash recovery (PLAN.md, jspaint extras: Local autosave). While the
//! picture has unsaved changes, a copy is written in the background to the
//! folder `paths::recovery_dir` gives (`%LOCALAPPDATA%\paintSimple\recovery`
//! on Windows, `$XDG_STATE_HOME/paintSimple/recovery` on Linux,
//! `~/Library/Application Support/paintSimple/recovery` on macOS; or
//! `recovery` in the folder `Args::data_dir` names); it is removed once the
//! picture is saved or its changes are discarded, and when the program exits. At the next start, a copy left by
//! a program that is no longer running is offered back.
//!
//! Each running program has an id, its process id and start time, and up to
//! three files: `<id>.png`, the picture; `<id>.txt`, the file it came from
//! and whether it was transparent; `<id>.lock`, locked for as long as the
//! program runs and removed when let go ([`take_lock`]): on Windows it is
//! held open without sharing and deleted on close, on Unix it is under an
//! advisory lock. Both systems release a process's files however it ends, so
//! a picture whose lock nobody holds belongs to no running program; after a
//! crash on Unix, or a power cut, the lock file is still there, but taking it
//! succeeds. A program offering a picture holds that picture's lock
//! meanwhile, so two programs started together do not both offer it.
//!
//! Writing, checked on the one-second timer: once the history has been
//! still for [`QUIET`], or at the latest [`LONGEST`] after the first
//! change not yet on disk; never while a stroke is open (the UI
//! thread copies the pixels, then a worker encodes and writes them, so a
//! stroke waits for neither).

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use crate::codec::{self, SaveFormat};
use crate::settings::{line_value, write_atomic};
use paint_core::NodeId;
use paint_core::editor::Pixels;

/// How long the history must stay still before a copy is written.
pub const QUIET: Duration = Duration::from_secs(2);
/// The longest unsaved changes go without a copy while the user keeps
/// changing the picture.
pub const LONGEST: Duration = Duration::from_secs(30);

/// Set at exit, under the lock: a write still running then must not put
/// its files in place, or they would outlive the program as an orphan.
static CLOSING: Mutex<bool> = Mutex::new(false);

/// What the copy on disk was taken from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// The picture's file; `None` while untitled.
    pub path: Option<PathBuf>,
    pub transparent: bool,
}

impl Meta {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        // A path that cannot be written as it is would name another file,
        // so the picture is then recovered as untitled.
        if let Some(p) = self.path.as_deref().and_then(line_value) {
            s.push_str(&format!("path={p}\n"));
        }
        s.push_str(&format!("transparent={}\n", u8::from(self.transparent)));
        s
    }

    pub fn parse(text: &str) -> Meta {
        let mut m = Meta::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("path", v)) if !v.is_empty() => m.path = Some(PathBuf::from(v)),
                Some(("transparent", v)) => m.transparent = v.trim() == "1",
                _ => {}
            }
        }
        m
    }
}

/// What the timer should do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// Write a copy of the picture as it is now.
    Write,
    /// The picture has no unsaved changes: remove the copy.
    Remove,
}

/// When to write, apart from how: what is on disk and what has changed.
#[derive(Clone, Debug, Default)]
pub struct Schedule {
    /// The history state the copy on disk shows.
    pub written: Option<NodeId>,
    /// A copy is on disk.
    pub on_disk: bool,
    /// A write is running.
    pub writing: bool,
    /// The history state whose write failed: not tried again until the
    /// picture changes.
    pub failed: Option<NodeId>,
    /// Counts the pictures: a write that ends after the picture was
    /// replaced must not record the old history's state as written.
    pub picture: u64,
    /// The history state last seen, and when it was first seen.
    seen: Option<(NodeId, Instant)>,
    /// When the changes not yet on disk began.
    unwritten_since: Option<Instant>,
}

impl Schedule {
    /// The picture was replaced: its history's states are not the old
    /// history's, though their ids may be equal.
    pub fn picture_replaced(&mut self) {
        self.picture += 1;
        self.written = None;
        self.failed = None;
        self.seen = None;
        self.unwritten_since = None;
    }

    /// The timer fired at `now`; `unsaved`: the picture has unsaved
    /// changes; `node`: the history's current state; `stroke_open`: an
    /// operation is being drawn.
    pub fn decide(&mut self, now: Instant, unsaved: bool, node: NodeId, stroke_open: bool) -> Action {
        if self.writing {
            return Action::Nothing;
        }
        if !unsaved {
            self.seen = None;
            self.unwritten_since = None;
            return if self.on_disk { Action::Remove } else { Action::Nothing };
        }
        if (self.on_disk && self.written == Some(node) || self.failed == Some(node)) && !stroke_open {
            self.unwritten_since = None;
            return Action::Nothing;
        }
        let since = *self.unwritten_since.get_or_insert(now);
        let still_since = match self.seen {
            Some((n, t)) if n == node => t,
            _ => {
                self.seen = Some((node, now));
                now
            }
        };
        if stroke_open {
            return Action::Nothing;
        }
        if now.duration_since(still_since) >= QUIET || now.duration_since(since) >= LONGEST {
            Action::Write
        } else {
            Action::Nothing
        }
    }
}

/// This program's id: process id and start time, unique on one machine.
pub fn new_id() -> String {
    let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("r{}-{}", std::process::id(), ms)
}

fn file(dir: &Path, id: &str, ext: &str) -> PathBuf {
    dir.join(format!("{id}.{ext}"))
}

/// A program's lock, held until it is dropped, which removes its file.
#[cfg(windows)]
pub type Lock = File;

/// Opens or creates `<id>.lock` without sharing, deleted when closed; fails
/// at once while another handle holds it.
#[cfg(windows)]
pub fn take_lock(dir: &Path, id: &str) -> std::io::Result<Lock> {
    use std::os::windows::fs::OpenOptionsExt;
    // GENERIC_READ | GENERIC_WRITE | DELETE, share mode 0 (none) and
    // FILE_FLAG_DELETE_ON_CLOSE.
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .access_mode(0x8000_0000 | 0x4000_0000 | 0x0001_0000)
        .share_mode(0)
        .custom_flags(0x0400_0000)
        .open(file(dir, id, "lock"))
}

/// A program's lock, held until it is dropped, which removes its file.
#[cfg(unix)]
#[derive(Debug)]
pub struct Lock {
    /// Closing it releases the lock, after `drop` has removed the file.
    _file: File,
    path: PathBuf,
}

#[cfg(unix)]
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Opens or creates `<id>.lock` and locks it; fails at once while another
/// holds it.
///
/// A holder removes the file before letting the lock go, so the file locked
/// here may no longer be the one the path names: then start over. Once it
/// is, only this holder can remove it, so no second one can lock what the
/// path names. A person or another program deleting a held lock file would
/// let a second holder in: Unix cannot forbid that.
#[cfg(unix)]
pub fn take_lock(dir: &Path, id: &str) -> std::io::Result<Lock> {
    use std::os::unix::fs::MetadataExt;
    let path = file(dir, id, "lock");
    loop {
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
        f.try_lock()?;
        let held = f.metadata()?;
        match std::fs::metadata(&path) {
            Ok(m) if (m.dev(), m.ino()) == (held.dev(), held.ino()) => return Ok(Lock { _file: f, path }),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
}

/// Writes a copy of `image` and `meta` for program `id`, the PNG through a
/// temporary file renamed into place; creates `lock` (the program's lock)
/// first if it is `None`. Runs on a worker.
///
/// The lock comes back whether the write succeeded or not: a failed write
/// leaves the earlier copy on disk, and were the lock let go with it, the
/// next paintSimple started would offer this running program's copy as a
/// crashed one's. A file an antivirus or a sync program holds open is
/// enough to fail the rename.
pub fn write(
    dir: &Path,
    id: &str,
    image: &Pixels,
    meta: &Meta,
    lock: Option<Lock>,
) -> (Option<Lock>, Result<(), String>) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        return (lock, Err(e.to_string()));
    }
    let lock = match lock {
        Some(l) => l,
        None => match take_lock(dir, id) {
            Ok(l) => l,
            Err(e) => return (None, Err(e.to_string())),
        },
    };
    let r = write_copy(dir, id, image, meta);
    (Some(lock), r)
}

fn write_copy(dir: &Path, id: &str, image: &Pixels, meta: &Meta) -> Result<(), String> {
    let tmp = file(dir, id, "png.tmp");
    codec::encode_file(&tmp, SaveFormat::Png, image)?;
    let closing = CLOSING.lock().unwrap_or_else(|e| e.into_inner());
    if *closing {
        let _ = std::fs::remove_file(&tmp);
        return Ok(());
    }
    std::fs::rename(&tmp, file(dir, id, "png")).map_err(|e| e.to_string())?;
    write_atomic(&file(dir, id, "txt"), meta.to_text().as_bytes()).map_err(|e| e.to_string())
}

/// Removes program `id`'s copy, leaving its lock.
pub fn remove(dir: &Path, id: &str) {
    let _held = CLOSING.lock().unwrap_or_else(|e| e.into_inner());
    for ext in ["png", "txt", "png.tmp"] {
        let _ = std::fs::remove_file(file(dir, id, ext));
    }
}

/// At exit: removes this program's copy and stops any write still running
/// from putting one back.
#[cfg_attr(test, expect(dead_code, reason = "tests stand in for it, in files::host"))]
pub fn shut_down(dir: &Path, id: &str) {
    *CLOSING.lock().unwrap_or_else(|e| e.into_inner()) = true;
    for ext in ["png", "txt", "png.tmp"] {
        let _ = std::fs::remove_file(file(dir, id, ext));
    }
}

/// A copy left by a program that is no longer running, its lock held
/// while it is offered.
#[derive(Debug)]
pub struct Orphan {
    pub dir: PathBuf,
    pub id: String,
    pub meta: Meta,
    lock: Lock,
}

impl Orphan {
    pub fn png(&self) -> PathBuf {
        file(&self.dir, &self.id, "png")
    }

    /// Removes the copy and its lock.
    pub fn remove(self) {
        for ext in ["png", "txt", "png.tmp"] {
            let _ = std::fs::remove_file(file(&self.dir, &self.id, ext));
        }
        drop(self.lock);
    }
}

/// Looks in `dir` for copies left by programs no longer running, other than
/// `own_id`: the newest is returned with its lock held. Leftovers without a
/// picture are removed. Runs on a worker.
pub fn scan(dir: &Path, own_id: &str) -> Option<Orphan> {
    let mut ids: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.split('.').next()?.to_string();
            (id.starts_with('r') && id != own_id).then_some(id)
        })
        .collect();
    ids.sort();
    ids.dedup();
    let mut found: Vec<(SystemTime, Orphan)> = Vec::new();
    for id in ids {
        let Ok(lock) = take_lock(dir, &id) else { continue };
        let png = file(dir, &id, "png");
        match std::fs::metadata(&png).and_then(|m| m.modified()) {
            Ok(time) => {
                let meta = std::fs::read(file(dir, &id, "txt"))
                    .map(|b| Meta::parse(&String::from_utf8_lossy(&b)))
                    .unwrap_or_default();
                found.push((time, Orphan { dir: dir.to_path_buf(), id, meta, lock }));
            }
            Err(_) => Orphan { dir: dir.to_path_buf(), id, meta: Meta::default(), lock }.remove(),
        }
    }
    // The newest is offered; the others' locks are let go, untouched, for
    // a later start.
    found.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    found.into_iter().next().map(|(_, o)| o)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The history state after `n` steps; NodeId has no public
    /// constructor.
    fn node(n: u64) -> NodeId {
        let mut doc = paint_core::Document::new(1, 1, 0);
        let mut h: paint_core::History<()> = paint_core::History::new(&doc, "New", ());
        for i in 0..n {
            h.begin(&mut doc);
            doc.put(0, 0, i as u32 + 1);
            h.commit(&mut doc, "x", ());
        }
        h.current()
    }

    #[test]
    fn meta_round_trip() {
        let m = Meta { path: Some(PathBuf::from(r"C:\Pictures\a=b.png")), transparent: true };
        assert_eq!(Meta::parse(&m.to_text()), m);
        assert_eq!(Meta::parse(""), Meta::default());
    }

    #[test]
    fn a_path_that_cannot_be_written_as_it_is_is_left_out() {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut paths = vec![PathBuf::from("/p/a\nb.png"), PathBuf::from("/p/a.png\r")];
        #[cfg(unix)]
        paths.push(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(
            b"/p/\xff.png".to_vec(),
        )));
        for p in paths {
            let m = Meta { path: Some(p), transparent: true };
            assert_eq!(Meta::parse(&m.to_text()), Meta { path: None, transparent: true });
        }
    }

    #[test]
    fn schedule_waits_for_quiet_then_writes_once() {
        let t0 = Instant::now();
        let a = node(1);
        let mut s = Schedule::default();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        assert_eq!(s.decide(at(0), true, a, false), Action::Nothing);
        assert_eq!(s.decide(at(1), true, a, false), Action::Nothing);
        assert_eq!(s.decide(at(2), true, a, false), Action::Write);
        s.writing = true;
        assert_eq!(s.decide(at(3), true, a, false), Action::Nothing);
        s.writing = false;
        s.on_disk = true;
        s.written = Some(a);
        assert_eq!(s.decide(at(4), true, a, false), Action::Nothing);
        // Saved: the copy goes.
        assert_eq!(s.decide(at(5), false, a, false), Action::Remove);
    }

    #[test]
    fn a_failed_write_waits_for_the_next_change() {
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let (a, b) = (node(1), node(2));
        let mut s = Schedule::default();
        s.decide(at(0), true, a, false);
        assert_eq!(s.decide(at(2), true, a, false), Action::Write);
        s.failed = Some(a);
        assert_eq!(s.decide(at(3), true, a, false), Action::Nothing);
        assert_eq!(s.decide(at(40), true, a, false), Action::Nothing);
        s.decide(at(41), true, b, false);
        assert_eq!(s.decide(at(43), true, b, false), Action::Write);
    }

    #[test]
    fn schedule_never_writes_during_a_stroke_and_bounds_the_wait() {
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let mut s = Schedule::default();
        // A new state every second: never quiet, so the longest wait
        // decides; an open stroke holds the write back.
        let ids: Vec<NodeId> = (1..=40).map(node).collect();
        let mut first_write = None;
        for (i, &n) in ids.iter().enumerate() {
            let stroke = i == 30;
            let act = s.decide(at(i as u64), true, n, stroke);
            if stroke {
                assert_eq!(act, Action::Nothing);
            }
            if act == Action::Write && first_write.is_none() {
                first_write = Some(i);
            }
        }
        assert_eq!(first_write, Some(31));
    }

    #[test]
    fn nothing_unsaved_nothing_written() {
        let mut s = Schedule::default();
        assert_eq!(s.decide(Instant::now(), false, node(0), false), Action::Nothing);
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("paintSimple-recovery-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The lock: held, it keeps another taker out; let go (as when a
    /// process ends), its file is gone and the copy is an orphan.
    #[test]
    fn locks_and_orphans() {
        let dir = scratch("orphans");
        let live = take_lock(&dir, "r1-1").unwrap();
        std::fs::write(file(&dir, "r1-1", "png"), b"live").unwrap();
        std::fs::write(file(&dir, "r2-2", "png"), b"dead").unwrap();
        std::fs::write(file(&dir, "r2-2", "txt"), Meta { path: None, transparent: true }.to_text()).unwrap();
        // A power cut: the lock file stays, unheld.
        std::fs::write(file(&dir, "r3-3", "lock"), b"").unwrap();
        std::fs::write(file(&dir, "r3-3", "png"), b"older").unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        File::options().write(true).open(file(&dir, "r3-3", "png")).unwrap().set_modified(old).unwrap();
        // Leftovers without a picture.
        std::fs::write(file(&dir, "r4-4", "txt"), b"").unwrap();

        assert!(take_lock(&dir, "r1-1").is_err(), "a held lock keeps others out");
        let o = scan(&dir, "r9-9").expect("an orphan");
        assert_eq!(o.id, "r2-2", "the newest orphan");
        assert!(o.meta.transparent);
        // While offered, its lock is held: a second scan skips it.
        assert_eq!(scan(&dir, "r9-9").map(|o| o.id), Some("r3-3".to_string()));
        assert!(!file(&dir, "r4-4", "txt").exists(), "leftovers are removed");
        o.remove();
        assert!(!file(&dir, "r2-2", "png").exists());
        assert!(!file(&dir, "r2-2", "lock").exists());
        // The live program's copy is never offered.
        let o = scan(&dir, "r9-9").expect("the power-cut orphan");
        assert_eq!(o.id, "r3-3");
        o.remove();
        assert_eq!(scan(&dir, "r9-9").map(|o| o.id), None);
        drop(live);
        assert!(!file(&dir, "r1-1", "lock").exists(), "a lock is deleted when let go");
        assert_eq!(scan(&dir, "r9-9").map(|o| o.id), Some("r1-1".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A write that fails keeps the program's lock, so its earlier copy
    /// is not taken for a crashed program's.
    #[test]
    fn a_failed_write_keeps_the_lock() {
        let dir = scratch("failed");
        let bad = Pixels { width: 0, height: 0, pixels: Vec::new() };
        std::fs::write(file(&dir, "r6-6", "png"), b"earlier").unwrap();
        let (lock, r) = write(&dir, "r6-6", &bad, &Meta::default(), None);
        assert!(r.is_err());
        assert!(lock.is_some(), "a lock taken for a failed write is handed back");
        let (lock, r) = write(&dir, "r6-6", &bad, &Meta::default(), lock);
        assert!(r.is_err());
        assert!(lock.is_some(), "a failed write hands the lock back");
        assert_eq!(scan(&dir, "r9-9").map(|o| o.id), None, "the running program's copy is no orphan");
        drop(lock);
        assert_eq!(scan(&dir, "r9-9").map(|o| o.id), Some("r6-6".to_string()), "once let go, it is");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Takers racing on one lock, its file removed each time it is let go:
    /// never two holders, and a refusal does not wait.
    #[test]
    fn one_lock_holder_at_a_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = scratch("race");
        let (holders, taken) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..2000 {
                        match take_lock(&dir, "r7-7") {
                            Ok(lock) => {
                                assert_eq!(holders.fetch_add(1, Ordering::SeqCst), 0, "two hold the lock");
                                std::thread::yield_now();
                                holders.fetch_sub(1, Ordering::SeqCst);
                                taken.fetch_add(1, Ordering::SeqCst);
                                drop(lock);
                            }
                            Err(e) => {
                                #[cfg(unix)]
                                assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock, "{e}");
                                let _ = e;
                            }
                        }
                    }
                });
            }
        });
        assert!(taken.load(Ordering::SeqCst) > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn remove_takes_the_copy() {
        let dir = scratch("closing");
        std::fs::write(file(&dir, "r5-5", "png"), b"x").unwrap();
        remove(&dir, "r5-5");
        assert!(!file(&dir, "r5-5", "png").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
