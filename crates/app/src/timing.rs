//! Start-up milestones in milliseconds since the process's first mark,
//! appended as one line to the `--timing-log` file when the program
//! exits.

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static MARKS: Mutex<Vec<(&'static str, f64)>> = Mutex::new(Vec::new());
static START: OnceLock<Instant> = OnceLock::new();

/// Milliseconds since the first call, which the first mark makes.
pub fn elapsed_ms() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

pub fn mark(name: &'static str) {
    let t = elapsed_ms();
    MARKS.lock().unwrap().push((name, t));
}

/// Appends every mark to `log` as one line of `name=ms` pairs.
pub fn write_log(log: &Path, presenter: &str) {
    let marks = MARKS.lock().unwrap();
    let line = marks.iter().map(|(n, t)| format!("{n}={t:.2}")).collect::<Vec<_>>().join(" ");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "presenter={presenter} {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_write_appends_one_line_of_marks_in_order() {
        mark("main");
        mark("shown");
        let log = std::env::temp_dir().join(format!("paintsimple-timing-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&log);
        write_log(&log, "p");
        write_log(&log, "p");
        let text = std::fs::read_to_string(&log).unwrap();
        std::fs::remove_file(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let pairs: Vec<(&str, &str)> = lines[0].split(' ').map(|p| p.split_once('=').unwrap()).collect();
        assert_eq!(pairs[0], ("presenter", "p"));
        assert_eq!((pairs[1].0, pairs[2].0), ("main", "shown"));
        assert!(pairs[1].1.parse::<f64>().unwrap() <= pairs[2].1.parse::<f64>().unwrap());
    }
}
