//! The mods' widget texts: one file any program of the user can write. A worker reads it (never the bar's own thread:
//! a slow file must not stall the bar), with a size limit and, in an elevated bar, through no link.
use std::sync::{Mutex, atomic::{AtomicBool, Ordering::Relaxed}};
use std::time::SystemTime;

static TEXTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STAMP: Mutex<Option<SystemTime>> = Mutex::new(None); // the change time of what TEXTS was read from
static CHANGED: AtomicBool = AtomicBool::new(false); // the worker put other texts there since `poll` last said so
static BUSY: AtomicBool = AtomicBool::new(false);
const MAX: u64 = 64 << 10;

pub(super) fn texts() -> Vec<String> {
    TEXTS.lock().unwrap().clone()
}

/// Once a second: has the file read again when it changed; true when the texts did since the last call.
pub(super) fn poll() -> bool {
    if let Some(f) = winrust_common::mods::widgets_file() {
        let stamp = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
        if *STAMP.lock().unwrap() != stamp {
            crate::shared::spawn_one(&BUSY, move || {
                let new = parse(&crate::trusted::read_text(&f, MAX).unwrap_or_default());
                let mut t = TEXTS.lock().unwrap();
                if *t != new {
                    *t = new;
                    CHANGED.store(true, Relaxed);
                }
                *STAMP.lock().unwrap() = stamp; // only now: a change while this read ran is seen at the next call
            });
        }
    }
    CHANGED.swap(false, Relaxed)
}

/// At most 6 widgets of at most 40 characters: a mod must not push the tray off the bar.
pub(super) fn parse(s: &str) -> Vec<String> {
    winrust_common::mods::parse_widgets(s)
}
