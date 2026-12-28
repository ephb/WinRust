//! What a key press means in PhotoView: the actions, the keys that lead to them, and which of them follow a held key.
use windows_sys::Win32::{Foundation::LPARAM, UI::Input::KeyboardAndMouse::*};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum KeyAction { Close, Next, Prev, First, Last, Delete, Copy, Reveal, ActualSize, Fit, Rotate(bool), Zoom(bool), FullScreen }

/// Maps a key press in PhotoView to its action, keeping navigation alternatives free from other tools' shortcuts.
pub(crate) fn photo_key_action(table: &winrust_common::shortcuts::Table, vk: u32, mods: u32) -> Option<KeyAction> {
    use winrust_common::shortcuts::{ALL, Action, MOD_CONTROL, MOD_SHIFT, Tool};
    let is = |a: Action| table[a as usize].matches(mods, vk);
    if vk == VK_ESCAPE as u32 && mods == 0 { return Some(KeyAction::Close); }
    if is(Action::PhotoNext) { return Some(KeyAction::Next); }
    if is(Action::PhotoPrev) { return Some(KeyAction::Prev); }
    if is(Action::PhotoFirst) { return Some(KeyAction::First); }
    if is(Action::PhotoLast) { return Some(KeyAction::Last); }
    if is(Action::PhotoDelete) { return Some(KeyAction::Delete); }
    if is(Action::PhotoActualSize) { return Some(KeyAction::ActualSize); }
    if is(Action::PhotoFit) { return Some(KeyAction::Fit); }
    if is(Action::PhotoRotateCw) { return Some(KeyAction::Rotate(true)); }
    if is(Action::PhotoRotateCcw) { return Some(KeyAction::Rotate(false)); }
    let taken = |m: u32, k: u32| ALL.iter().any(|&a| a.tool() == Tool::PhotoView && table[a as usize].matches(m, k));
    // "+" needs Shift on some keyboards; Ctrl as in a browser
    if [0, MOD_SHIFT, MOD_CONTROL, MOD_CONTROL | MOD_SHIFT].contains(&mods) && !taken(mods, vk) {
        match vk as u16 {
            VK_OEM_PLUS | VK_ADD => return Some(KeyAction::Zoom(true)),
            VK_OEM_MINUS | VK_SUBTRACT => return Some(KeyAction::Zoom(false)),
            _ => {}
        }
    }
    if mods == 0 {
        return match vk as u16 {
            VK_F11 if !taken(0, vk) => Some(KeyAction::FullScreen),
            VK_SPACE | VK_NEXT if !taken(0, vk) => Some(KeyAction::Next),
            VK_BACK | VK_PRIOR if !taken(0, vk) => Some(KeyAction::Prev),
            k if k == b'0' as u16 && !taken(0, vk) => Some(KeyAction::Fit),
            _ => None,
        };
    }
    (mods == MOD_CONTROL && vk == b'C' as u32 && !taken(mods, vk)).then_some(KeyAction::Copy)
}

/// Skips Windows key auto-repeat (bit 30 of `lParam`) for full-bitmap rotations and for Delete, keeping repeat for
/// navigation and zoom. A held Delete key would send one picture after another to the Recycle Bin: Windows asks
/// nothing before that by default.
pub(crate) const fn allow_key_event(act: KeyAction, lp: LPARAM) -> bool {
    !((lp & (1 << 30)) != 0 && matches!(act, KeyAction::Rotate(_) | KeyAction::Delete))
}

#[cfg(test)]
mod tests {
    use super::{KeyAction, allow_key_event};

    #[test]
    fn rotate_and_delete_skip_key_auto_repeat_while_other_actions_keep_repeating() {
        const FIRST: isize = 0x0013_0001; // scan code + repeat count 1, previous state up
        const REPEAT: isize = (1 << 30) | 0x0013_0001;

        assert!(allow_key_event(KeyAction::Rotate(true), 0));
        assert!(allow_key_event(KeyAction::Rotate(false), 0));
        assert!(allow_key_event(KeyAction::Rotate(true), FIRST));
        assert!(allow_key_event(KeyAction::Rotate(false), FIRST));
        assert!(!allow_key_event(KeyAction::Rotate(true), 1 << 30));
        assert!(!allow_key_event(KeyAction::Rotate(false), 1 << 30));
        assert!(!allow_key_event(KeyAction::Rotate(true), REPEAT));
        assert!(!allow_key_event(KeyAction::Rotate(false), REPEAT));
        // one press deletes one picture, however long the key is held
        assert!(allow_key_event(KeyAction::Delete, FIRST));
        assert!(!allow_key_event(KeyAction::Delete, REPEAT));

        for act in [
            KeyAction::Close,
            KeyAction::Next,
            KeyAction::Prev,
            KeyAction::First,
            KeyAction::Last,
            KeyAction::Copy,
            KeyAction::Reveal,
            KeyAction::ActualSize,
            KeyAction::Fit,
            KeyAction::Zoom(true),
            KeyAction::Zoom(false),
            KeyAction::FullScreen,
        ] {
            assert!(allow_key_event(act, FIRST), "{act:?} should fire on initial press");
            assert!(allow_key_event(act, REPEAT), "{act:?} should keep working on key auto-repeat");
        }
    }
}

