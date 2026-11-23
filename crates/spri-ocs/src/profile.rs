//! Optional per-phase timing of a plugin command, for large-drawing diagnosis.
//!
//! Off unless `SPRI_PROFILE_FILE` names a file; each command then appends one line
//! `command | phase ms | …` to it. Out of process the plugin's stderr is not shown, so the
//! timings go to a file.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Instant;

thread_local! {
    /// Time spent in named host calls during the current command (`timed`).
    static ACCUMULATED: RefCell<BTreeMap<&'static str, (u32, u128)>> =
        const { RefCell::new(BTreeMap::new()) };
}

fn enabled() -> bool {
    std::env::var_os("SPRI_PROFILE_FILE").is_some()
}

/// Run `body`, adding its duration to the named bucket of the running command's profile.
pub(crate) fn timed<R>(name: &'static str, body: impl FnOnce() -> R) -> R {
    if !enabled() {
        return body();
    }
    let started = Instant::now();
    let result = body();
    let micros = started.elapsed().as_micros();
    ACCUMULATED.with(|cell| {
        let mut map = cell.borrow_mut();
        let entry = map.entry(name).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += micros;
    });
    result
}

pub(crate) struct Profile {
    path: Option<std::path::PathBuf>,
    command: String,
    last: Instant,
    phases: Vec<(&'static str, u128)>,
}

impl Profile {
    pub(crate) fn start(command: &str) -> Self {
        Self {
            path: std::env::var_os("SPRI_PROFILE_FILE").map(std::path::PathBuf::from),
            command: command.split_whitespace().next().unwrap_or("").to_string(),
            last: Instant::now(),
            phases: Vec::new(),
        }
    }

    pub(crate) fn mark(&mut self, phase: &'static str) {
        if self.path.is_none() {
            return;
        }
        let now = Instant::now();
        self.phases
            .push((phase, now.duration_since(self.last).as_millis()));
        self.last = now;
    }

    pub(crate) fn finish(self) {
        let Some(path) = self.path else {
            return;
        };
        let mut parts: Vec<String> = self
            .phases
            .iter()
            .map(|(phase, ms)| format!("{phase} {ms}"))
            .collect();
        ACCUMULATED.with(|cell| {
            for (name, (count, micros)) in std::mem::take(&mut *cell.borrow_mut()) {
                parts.push(format!("{name} {}x {}ms", count, micros / 1000));
            }
        });
        let line = parts.join(" | ");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            use std::io::Write as _;
            let _ = writeln!(file, "{} | {line}", self.command);
        }
    }
}
