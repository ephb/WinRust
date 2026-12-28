//! The clipboard: the card's own copy and paste, and what a mod with the `clipboard` permission gets of it.
use crate::*;

/// The most clipboard text handed to mods, in UTF-16 units: what a script string may hold at most.
const CLIP_MAX: usize = 1 << 19;

/// The formats a program adds to a copy to say "keep this out of clipboard histories and monitors": password managers
/// mark what they copy this way. The same three the bar's clipboard history honours.
const PRIVATE_MARKS: [&str; 2] = ["ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"];
const HISTORY_MARK: &str = "CanIncludeInClipboardHistory";

/// `CanIncludeInClipboardHistory` carries a DWORD: 0 forbids keeping the copy, anything else (or no value) allows it.
pub(crate) fn history_allowed(dword: Option<&[u8]>) -> bool {
    dword.and_then(|b| b.first_chunk::<4>()).is_none_or(|b| u32::from_le_bytes(*b) != 0)
}

/// Whether the copy now on the clipboard is marked as private. Asked with the clipboard open, so that the marks are
/// those of the very text that is read next.
unsafe fn marked_private() -> bool {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let format = |name: &str| RegisterClipboardFormatW(wide(name).as_ptr());
    if PRIVATE_MARKS.iter().any(|m| IsClipboardFormatAvailable(format(m)) != 0) {
        return true;
    }
    let history = format(HISTORY_MARK);
    if IsClipboardFormatAvailable(history) == 0 {
        return false;
    }
    let g = GetClipboardData(history);
    if g.is_null() {
        return false;
    }
    let p = GlobalLock(g as _) as *const u8;
    if p.is_null() {
        return false;
    }
    let allowed = history_allowed(Some(std::slice::from_raw_parts(p, GlobalSize(g as _).min(4))));
    GlobalUnlock(g as _);
    !allowed
}

/// The clipboard's text for the card's own Ctrl+V: the user pastes what the user copied.
pub(crate) unsafe fn get_clip() -> String {
    read_clip(false).unwrap_or_default()
}

/// The clipboard's text for a mod (`on clipboard`, `paste()`). None for a copy marked as private: a mod neither
/// hears of it nor reads it, whatever it would do with the text (the history mod writes what it gets to disk).
pub(crate) unsafe fn mod_clip() -> Option<String> {
    read_clip(true)
}

/// None: `for_mod` and the copy is marked as private.
unsafe fn read_clip(for_mod: bool) -> Option<String> {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    if OpenClipboard(null_mut()) == 0 {
        return Some(String::new());
    }
    if for_mod && marked_private() {
        CloseClipboard();
        return None;
    }
    let g = GetClipboardData(13); // CF_UNICODETEXT
    let mut s = String::new();
    if !g.is_null() {
        let p = GlobalLock(g as _) as *const u16;
        if !p.is_null() {
            // never past the block (any program can put text without its closing zero there), nor more than a mod can hold
            let max = (GlobalSize(g as _) / 2).min(CLIP_MAX);
            let n = (0..max).take_while(|&i| *p.add(i) != 0).count();
            s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            GlobalUnlock(g as _);
        }
    }
    CloseClipboard();
    Some(s)
}

pub(crate) unsafe fn set_clip(text: &str) {
    let _ = try_copy(GetActiveWindow(), text);
}
pub(crate) unsafe fn try_copy(h: HWND, text: &str) -> bool {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let w = wide(text);
    if OpenClipboard(h) == 0 {
        return false;
    }
    EmptyClipboard();
    let mut ok = false;
    let g = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
    if !g.is_null() {
        let data = GlobalLock(g);
        if !data.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), data as *mut u16, w.len());
            GlobalUnlock(g);
            ok = !SetClipboardData(13, g as _).is_null();
        }
        if !ok {
            GlobalFree(g);
        }
    }
    CloseClipboard();
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_private_when_its_history_mark_says_zero() {
        assert!(history_allowed(None) && history_allowed(Some(&[])) && history_allowed(Some(&[0, 0])), "no value forbids nothing");
        assert!(!history_allowed(Some(&[0, 0, 0, 0])) && !history_allowed(Some(&[0, 0, 0, 0, 9])));
        assert!(history_allowed(Some(&[1, 0, 0, 0])) && history_allowed(Some(&[0, 0, 0, 1])));
    }
}
