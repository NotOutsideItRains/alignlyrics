//! What the server and the helper say in their windows, also kept in a file of limited size.
//!
//! Passwords, keys, cookies and the codes in links are never written; `clean` is a last guard.
use crate::pipeline::Progress;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// The file is set aside at this size, and only one old one is kept.
const MOST: u64 = 5 << 20;

struct Kept {
    path: PathBuf,
    size: u64,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// Keeps what is said from now on in `path` too.
pub fn keep_in(path: &Path) {
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let size = path.metadata().map_or(0, |m| m.len());
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Kept { path: path.into(), size });
}

/// One line, with no secrets and nothing that could pass for another line.
fn clean(text: &str) -> String {
    let mut line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(2000).collect();
    for mark in ["pass=", "key=", "token=", "sid=", "al_session=", "al_pc=", "cookie=", "/join/", "/credits/"] {
        let mut from = 0;
        while let Some(at) = line[from..].find(mark).map(|at| from + at + mark.len()) {
            let end = line[at..].find(|c: char| !(c.is_ascii_alphanumeric() || "-_.%+=".contains(c))).map_or(line.len(), |n| at + n);
            line.replace_range(at..end, "***");
            from = at + 3;
        }
    }
    line
}

pub fn line(text: &str) {
    let line = format!("{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), clean(text));
    // A closed window must not stop the work.
    let _ = writeln!(std::io::stdout(), "{line}");
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(kept) = kept.as_mut() else { return };
    if kept.size >= MOST {
        let mut old = kept.path.clone().into_os_string();
        old.push(".1");
        let _ = std::fs::rename(&kept.path, old);
        kept.size = 0;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&kept.path) {
        if writeln!(file, "{line}").is_ok() {
            kept.size += line.len() as u64 + 1;
        }
    }
}

#[macro_export]
macro_rules! say {
    ($($what:tt)*) => { $crate::log::line(&format!($($what)*)) };
}

/// Follows one job through its steps, saying how long each took.
pub(crate) struct Steps {
    what: String,
    started: Instant,
    /// The step it is on, and since when.
    on: Mutex<(&'static str, Instant)>,
}

impl Steps {
    pub fn new(what: String) -> Self {
        Steps { what, started: Instant::now(), on: Mutex::new(("", Instant::now())) }
    }

    pub fn what(&self) -> &str {
        &self.what
    }

    /// Says so when the job has moved on to another step.
    pub fn at(&self, stage: &'static str) {
        let mut on = self.on.lock().unwrap_or_else(|e| e.into_inner());
        if stage != on.0 {
            self.close(*on);
            say!("{}: {stage}", self.what);
            *on = (stage, Instant::now());
        }
    }

    fn close(&self, (stage, since): (&str, Instant)) {
        if !stage.is_empty() {
            say!("{}: {stage} took {:.1} s", self.what, since.elapsed().as_secs_f64());
        }
    }

    pub fn end(&self, how: &str) {
        let mut on = self.on.lock().unwrap_or_else(|e| e.into_inner());
        self.close(*on);
        on.0 = "";
        say!("{}: {how}, {:.1} s in all", self.what, self.started.elapsed().as_secs_f64());
    }

    /// The same from what the pipeline reports.
    pub fn follow(&self, progress: &Progress) {
        match progress {
            Progress::Separating(..) => self.at("separating the vocals"),
            Progress::FindingLines(..) => self.at("finding the lines"),
            Progress::Aligning(..) => self.at("timing the words"),
            Progress::Note(note) => say!("{}: {note}", self.what),
        }
    }
}

/// `%20` and the like back as they were, for reading.
pub(crate) fn readable(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| path.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_secrets_out() {
        assert_eq!(clean("GET /join/abc123 ?pass=s3cret&x=1\nfake"), "GET /join/*** ?pass=***&x=1 fake");
        assert_eq!(readable("/api/files/A%20-%20B.mp3"), "/api/files/A - B.mp3");
    }
}
