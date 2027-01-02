//! Giving the session Windows' own shell back, and when the watch does so for a desktop of ours that will not stay up.
use crate::shell::{find_exe, log, wide};
use crate::{NO_WINDOW, quiet};
use std::{os::windows::process::CommandExt, path::Path, thread, time::{Duration, Instant}};
use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

/// Whether `image` (a lower-case path) is the program whose desktop window we found: rust-explorer.exe and nothing else.
pub(crate) fn is_our_desktop(image: &str) -> bool {
    Path::new(image).file_name().is_some_and(|n| n == "rust-explorer.exe")
}

/// Ends our desktop (the `rs-desktop` window's process), if it is up.
fn end_our_desktop() {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let h = unsafe { FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr()) };
    if h.is_null() { return; }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    if pid != 0 { log(&format!("our desktop ended -> {}", winrust_common::proc::kill_if(pid, |image, _| is_our_desktop(image)))); }
}

/// Gives the user Explorer back (with a normal, not elevated, token: the shell must never run elevated). Our desktop
/// goes first: an Explorer started while a Progman window of ours is up stays a plain folder host, without a taskbar.
pub(crate) fn start_shell_explorer() {
    end_our_desktop();
    let r = winrust_common::proc::start_shell_explorer();
    log(&format!("explorer shell started -> {:?}", r.map(|_| ())));
}

/// `topbar --restore`: the system's taskbar is shown again. Waited for, but not for ever: Explorer must still come.
pub(crate) fn restore_taskbar() {
    let topbar = find_exe("topbar.exe");
    if winrust_common::secure::elevated() {
        log(&format!("taskbar restore (user token) -> {}", winrust_common::launch::executable_args(&topbar, &["--restore"])));
        return;
    }
    match quiet(&topbar).arg("--restore").creation_flags(NO_WINDOW).spawn() {
        Ok(mut child) => {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until && matches!(child.try_wait(), Ok(None)) { thread::sleep(Duration::from_millis(50)); }
        }
        Err(e) => log(&format!("taskbar restore: {e}")),
    }
}

/// The session gets Windows' own shell back, whatever state ours is in: the taskbar, then Explorer.
pub(crate) fn give_back_shell(why: &str) {
    log(&format!("{why}: system shell restored"));
    restore_taskbar();
    start_shell_explorer();
}

/// Use the same desktop-session launcher as other WinRust programs: inheriting
/// an elevated overlay's token can break packaged shell experiences.
pub(crate) fn start_native_explorer() {
    // explorer.exe of this Windows, wherever it is installed
    let started = winrust_common::launch::system_tool("explorer").is_some_and(|explorer| winrust_common::launch::program(&explorer.to_string_lossy()));
    log(&format!("native explorer start requested: {started}"));
}

/// How long a desktop that was just started is not counted as missing: three starts then take about a minute, not
/// twenty seconds, before the desktop counts as one that will not stay up.
pub(crate) const DESKTOP_START: Duration = Duration::from_secs(12);

/// What the watch does about a desktop of ours that is not up, once Explorer has been ended for it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DesktopStep { Wait, Start, GiveBack }

/// `missing`: the desktop's exe is gone; `allowed`: it may be started once more (it does not keep dying). Without our
/// desktop nothing draws one, so when it cannot be had the user gets Explorer back instead of an empty screen.
pub(crate) fn desktop_step(misses: u32, missing: bool, allowed: impl FnOnce() -> bool) -> DesktopStep {
    if misses < 2 { DesktopStep::Wait } else if missing || !allowed() { DesktopStep::GiveBack } else { DesktopStep::Start }
}

#[cfg(test)]
mod tests {
    use super::{DesktopStep, desktop_step, is_our_desktop};

    #[test]
    fn a_desktop_that_cannot_be_had_gives_explorer_back() {
        assert_eq!(desktop_step(0, false, || panic!("not asked yet")), DesktopStep::Wait);
        assert_eq!(desktop_step(1, true, || panic!("not asked yet")), DesktopStep::Wait);
        assert_eq!(desktop_step(2, false, || true), DesktopStep::Start);
        assert_eq!(desktop_step(2, false, || false), DesktopStep::GiveBack, "it keeps dying");
        assert_eq!(desktop_step(2, true, || panic!("a missing exe is not counted as a start")), DesktopStep::GiveBack);
    }

    #[test]
    fn only_rust_explorer_is_ended_as_our_desktop() {
        assert!(is_our_desktop(r"c:\program files\rust-explorer\rust-explorer.exe"));
        assert!(!is_our_desktop(r"c:\windows\explorer.exe"));
        assert!(!is_our_desktop(r"c:\x\not-rust-explorer.exe"));
    }
}
