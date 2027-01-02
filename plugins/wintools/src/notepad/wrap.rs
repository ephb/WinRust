//! View > Word wrap: long lines fold at the window's edge, or run on behind a scroll bar. Kept for the next start.
use super::state::*;
use crate::{gui::*, richedit::*};
use std::{cell::Cell, path::PathBuf};

thread_local! {
    static ON: Cell<bool> = const { Cell::new(true) };
}

fn file() -> Option<PathBuf> {
    crate::userdata::file("notepad-wrap.txt")
}

pub(super) fn on() -> bool {
    ON.get()
}

/// Before the first tab. Anything but a kept "0" is on.
pub(super) fn load() {
    ON.set(file().and_then(|p| crate::userdata::read(&p, 16)).is_none_or(|s| s.trim() != "0"));
}

/// The edit wraps at the target device's width: 0 = its window, 1 = never.
pub(super) fn apply(e: HWND) {
    send(e, EM_SETTARGETDEVICE, 0, isize::from(!on()));
}

pub(super) fn toggle() {
    ON.set(!on());
    for d in DOCS.with_borrow(Clone::clone) {
        apply(d.edit as HWND);
    }
    send(edit(), EM_SCROLLCARET, 0, 0);
    let Some(p) = file() else { return };
    let _ = crate::userdata::write(&p, if on() { b"1" } else { b"0" }); // not kept, it still holds for this window
}
