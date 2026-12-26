//! Short-lived helpers of a bar that runs elevated, for the two things that must never happen with its rights:
//!
//! - `topbar --run-dialog`: the Windows "Run" box. Whatever is typed there starts with the rights of the process that
//!   shows the box.
//! - `topbar --elevate admin|user file|terminal|app <what> [<arguments>]`: "Run as administrator" and "Run as different
//!   user". Asked by an elevated process, Windows starts the program at once; asked by a normal one it shows its
//!   consent prompt first, with the program's real name and publisher.
//!
//! The bar starts the helper with the desktop user's own rights (`launch::executable_args`, which starts nothing when
//! it cannot do that), and the helper refuses to act when it finds itself elevated on a desktop that is not. A bar
//! with normal rights needs no helper and does both itself.

use super::*;
use winrust_common::{launch, secure};

pub(crate) const RUN_DIALOG: &str = "--run-dialog";
pub(crate) const ELEVATE: &str = "--elevate";

/// What the command line asks of a helper: the Run box, or an elevation request (the words after `--elevate`).
#[derive(Debug, PartialEq)]
pub(crate) enum Request<'a> {
    RunDialog,
    Elevate(&'a [String]),
}

pub(crate) fn request(args: &[String]) -> Option<Request<'_>> {
    // the first word only: a path or an argument later in the line is never taken for a mode
    match args.get(1).map(String::as_str) {
        Some(RUN_DIALOG) => Some(Request::RunDialog),
        Some(ELEVATE) => Some(Request::Elevate(&args[2..])),
        _ => None,
    }
}

/// A helper acts with the rights it was started with, so those must be the desktop's: normal rights, or elevated
/// only where the whole desktop is (UAC turned off, the built-in Administrator: tray::trust::desktop_elevated).
pub(crate) fn may_act(elevated: bool, desktop_elevated: bool) -> bool {
    !elevated || desktop_elevated
}

fn here_may_act() -> bool {
    may_act(secure::elevated(), tray::trust::desktop_elevated())
}

/// Starts this program again as a helper, with the desktop user's rights. False: no helper, nothing happens.
pub(crate) fn start(args: &[&str]) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    unsafe { AllowSetForegroundWindow(u32::MAX) }; // ASFW_ANY: the helper's box or prompt has to come to the front
    launch::executable_args(&exe, args)
}

/// `topbar --run-dialog` / `topbar --elevate ...`: true when the command line was a helper's (done or refused), and
/// the caller ends without becoming a bar.
pub(crate) unsafe fn command_line(args: &[String]) -> bool {
    let Some(request) = request(args) else { return false };
    if !here_may_act() {
        return true; // started with rights the desktop does not have: never the way around the consent prompt
    }
    windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
    match request {
        Request::RunDialog => desktops::run_dialog_here(),
        Request::Elevate(words) => fly::Launcher::run_request(words),
    }
    if com {
        windows::Win32::System::Com::CoUninitialize();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_helper_mode_is_the_first_word_only() {
        assert_eq!(request(&line(&["topbar.exe", "--run-dialog"])), Some(Request::RunDialog));
        let l = line(&["topbar.exe", "--elevate", "admin", "file", r"C:\a b\x.lnk"]);
        assert_eq!(request(&l), Some(Request::Elevate(&l[2..])));
        assert_eq!(request(&line(&["topbar.exe", "--elevate"])), Some(Request::Elevate(&[])));
        for other in [&["topbar.exe"][..], &["topbar.exe", "--edit", "--run-dialog"], &["topbar.exe", "--activate", "--elevate"], &[]] {
            assert_eq!(request(&line(other)), None);
        }
    }

    #[test]
    fn a_helper_never_acts_above_the_desktop() {
        assert!(may_act(false, false));
        assert!(!may_act(true, false), "elevated on a normal desktop: the prompt would be skipped");
        assert!(may_act(true, true), "the whole desktop is elevated: nothing lower exists");
    }
}
