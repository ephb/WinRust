//! The rule for a tray icon update (NIF_ICON), kept free of Windows types so it can be tested on any host.
//!
//! Apps blink their tray icon by alternating a real hIcon with hIcon = 0. The empty frame is the
//! "off" half of that blink, not a no-op: dropping it leaves the icon permanently visible (#622).

/// What a NIF_ICON frame does to the icon we store for one tray item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconFrame {
    /// Leave the stored icon as it is.
    Keep,
    /// Drop the stored icon: the sender asked for an empty frame.
    Clear,
    /// Replace the stored icon with the freshly copied one.
    Show,
}

/// `stored`: an icon is currently shown for this item. `raw_null`: the frame carries hIcon = 0.
/// `copied`: CopyIcon returned a usable handle for a non-null hIcon.
pub fn icon_frame(stored: bool, raw_null: bool, copied: bool) -> IconFrame {
    if raw_null {
        if stored { IconFrame::Clear } else { IconFrame::Keep }
    } else if copied {
        IconFrame::Show
    } else {
        IconFrame::Keep
    }
}

/// Balloons (NIF_INFO) one program may have shown: `BALLOONS` within `BALLOON_SPAN_MS`. Any program with a tray icon
/// can ask for them as fast as it sends messages; each one is a pop-up over the user's work.
pub const BALLOONS: u32 = 4;
pub const BALLOON_SPAN_MS: u64 = 10_000;

/// Whether one more balloon is taken at `now_ms`. `state`: when the running span began and how many it has seen.
pub fn balloon_allowed(state: &mut (u64, u32), now_ms: u64) -> bool {
    if now_ms.saturating_sub(state.0) >= BALLOON_SPAN_MS || now_ms < state.0 {
        *state = (now_ms, 0);
    }
    state.1 = state.1.saturating_add(1);
    state.1 <= BALLOONS
}

#[cfg(test)]
mod balloon_tests {
    use super::*;

    #[test]
    fn a_program_gets_a_few_balloons_and_then_waits() {
        let mut s = (0u64, 0u32);
        let taken = (0..100).filter(|i| balloon_allowed(&mut s, 50_000 + i * 10)).count();
        assert_eq!(taken as u32, BALLOONS);
        assert!(!balloon_allowed(&mut s, 50_000 + BALLOON_SPAN_MS - 1));
        assert!(balloon_allowed(&mut s, 50_000 + BALLOON_SPAN_MS), "a new span");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_frame_clears_a_shown_icon() {
        // WeChat sends hIcon = 0 between two real icons; that frame must hide the icon.
        assert_eq!(icon_frame(true, true, false), IconFrame::Clear);
    }

    #[test]
    fn off_frame_without_an_icon_changes_nothing() {
        assert_eq!(icon_frame(false, true, false), IconFrame::Keep);
    }

    #[test]
    fn on_frame_replaces_the_icon() {
        assert_eq!(icon_frame(true, false, true), IconFrame::Show);
        assert_eq!(icon_frame(false, false, true), IconFrame::Show);
    }

    #[test]
    fn a_failed_copy_keeps_the_icon() {
        assert_eq!(icon_frame(true, false, false), IconFrame::Keep);
    }
}
