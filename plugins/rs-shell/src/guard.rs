//! The second watchdog. Once the overlay has ended Explorer, rs-shell is the only thing that can bring a shell back,
//! and it can end without having a say: a crash, an antivirus, a forced end. A copy of rs-shell (`--guard`) holds a
//! handle to it and waits. When it ends by itself (exit code 0: it restored the system's shell, or another overlay
//! runs) the guard goes too. When it ends in any other way the guard starts a new overlay, and after too many of
//! those in a short time, or in shell mode, gives the session Windows' own shell back.
//! The guard can be ended alone just as well, so the process it watches looks for it now and then (`tick`) and starts
//! a new one, a few times at most.
use crate::giveback::give_back_shell;
use crate::restarts::{MAX, WINDOW};
use crate::shell::{log, wide};
use crate::{NO_WINDOW, quiet};
use std::{os::windows::process::CommandExt, sync::Mutex, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, WAIT_OBJECT_0},
    System::Threading::{CreateMutexW, GetExitCodeProcess, INFINITE, OpenMutexW, OpenProcess, WaitForSingleObject},
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN},
};

/// Handed from one guard to the overlay it starts, and by that to its own guard: "restarts so far,unix seconds of the first".
const HISTORY: &str = "RS_SHELL_RESTARTS";
/// What a guard watches, as the last word of its command line. The overlay's guard carries the overlay's own
/// `--overlay` on purpose: whoever ends the overlay deliberately looks for rs-shell processes with that word on their
/// command line (the bar's "close", which then starts Explorer itself) and so ends the guard with it. A guard that
/// stayed behind would start the overlay again and undo what was asked for.
pub(crate) const OVERLAY: &str = "--overlay";
pub(crate) const SHELL: &str = "--shell";

/// How often the watched process looks whether its guard is still there, and how many times it starts a new one.
const LOOK: Duration = Duration::from_secs(30);
const NEW_GUARDS: u32 = 3;

/// The guard of this process: what it watches, when it is looked for next, how many more may be started.
static KEPT: Mutex<Option<(&'static str, Instant, u32)>> = Mutex::new(None);

/// What a guard holds for as long as it watches the rs-shell `pid`: how that process sees that it is watched.
fn watching(pid: u32) -> String { format!("Local\\WinRustRsShellGuard-{pid}") }

fn named(name: &str) -> bool {
    let h = unsafe { OpenMutexW(0x0010_0000 /* SYNCHRONIZE */, 0, wide(name).as_ptr()) };
    if h.is_null() { return false; }
    unsafe { CloseHandle(h) };
    true
}

fn spawn(mode: &str) {
    let Ok(exe) = std::env::current_exe() else { return log("guard: no path of our own, not started") };
    log(&format!("guard spawn -> {}", crate::start(&exe, &["--guard", &std::process::id().to_string(), mode])));
}

/// Starts the guard of this process. `mode`: what it watches, `OVERLAY` or `SHELL`.
pub(crate) fn start(mode: &'static str) {
    spawn(mode);
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some((mode, Instant::now() + LOOK, NEW_GUARDS));
}

/// Whether a new guard is started now: it is time to look, none is there, and some may still be started.
pub(crate) fn new_guard_due(now: Instant, next: Instant, left: u32, there: impl FnOnce() -> bool) -> bool {
    now >= next && left > 0 && !there()
}

/// Called every few seconds by the process that started a guard: one that was ended alone is replaced. Not for ever:
/// whatever keeps ending it would otherwise have us start processes without end.
pub(crate) fn tick() {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let Some((mode, next, left)) = kept.as_mut() else { return };
    let now = Instant::now();
    if now < *next { return; }
    if new_guard_due(now, *next, *left, || named(&watching(std::process::id()))) {
        *left -= 1;
        log("guard: gone, a new one is started");
        spawn(mode);
    }
    *next = now + LOOK;
}

/// The restart history after one more unexpected end at `now`: (restarts in this window, its start), and whether
/// another restart is still allowed. A window that ran out starts anew, so rare crashes never add up.
pub(crate) fn next_restart(history: Option<(u32, u64)>, now: u64) -> ((u32, u64), bool) {
    let (n, since) = history.filter(|&(_, since)| now >= since && now - since <= WINDOW.as_secs()).unwrap_or((0, now));
    ((n + 1, since), n < MAX)
}

pub(crate) fn parse_history(s: &str) -> Option<(u32, u64)> {
    let (n, since) = s.split_once(',')?;
    Some((n.trim().parse().ok()?, since.trim().parse().ok()?))
}

fn unix_now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

fn overlay_runs() -> bool { named(crate::overlay_boot::SINGLETON) }

/// `rs-shell --guard <pid> <mode>`: waits for that rs-shell to end. Returns the exit code.
pub(crate) fn run(pid: &str, mode: &str) -> i32 {
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
    let Ok(pid) = pid.parse::<u32>() else { return 2 };
    // held until this process ends: the rs-shell we watch sees by it that it is watched (`tick`)
    let _held = unsafe { CreateMutexW(std::ptr::null(), 0, wide(&watching(pid)).as_ptr()) };
    let h = unsafe { OpenProcess(0x0010_1000 /* SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION */, 0, pid) };
    let mut code = 0u32;
    if h.is_null() {
        let error = unsafe { GetLastError() };
        // no such process: it ended before we could look, and nobody knows how. Anything else: it cannot be watched.
        if error != ERROR_INVALID_PARAMETER {
            log(&format!("guard: cannot watch rs-shell {pid} (error {error})"));
            return 1;
        }
        code = u32::MAX;
    } else {
        let ended = unsafe { WaitForSingleObject(h, INFINITE) } == WAIT_OBJECT_0;
        let known = unsafe { GetExitCodeProcess(h, &mut code) } != 0;
        unsafe { CloseHandle(h) };
        if !ended || (known && code == 0) { return 0; } // it ended by itself, with the shell seen to
    }
    // not at once: a sign-out, an update or the bar's "close" ends us next, and then nothing is to be started
    std::thread::sleep(Duration::from_secs(3));
    if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 { return 0; }
    log(&format!("guard: rs-shell {pid} ended unexpectedly (exit code {code:#x})"));
    if overlay_runs() { return 0; } // another one took over meanwhile
    let (history, again) = next_restart(std::env::var(HISTORY).ok().as_deref().and_then(parse_history), unix_now());
    if mode == OVERLAY && again {
        if let Ok(exe) = std::env::current_exe() {
            let r = quiet(exe).arg("--overlay").env(HISTORY, format!("{},{}", history.0, history.1)).creation_flags(NO_WINDOW).spawn();
            log(&format!("guard: overlay restart {} -> {:?}", history.0, r.as_ref().map(|c| c.id())));
            if r.is_ok() { return 0; } // the new overlay starts a guard of its own
        }
    }
    // shell mode (nothing else would draw a desktop or a bar again), or the overlay keeps ending
    if winrust_common::proc::shell_explorers().is_empty() {
        give_back_shell("guard: rs-shell is gone");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_restarts_in_two_minutes_then_the_system_shell() {
        let mut h = None;
        for (at, allowed) in [(1000, true), (1010, true), (1020, true), (1030, false), (1040, false)] {
            let (next, again) = next_restart(h, at);
            assert_eq!(again, allowed, "at {at}");
            assert_eq!(next.1, 1000);
            h = Some(next);
        }
        // a new window: counted from the start
        assert_eq!(next_restart(h, 1000 + WINDOW.as_secs() + 1), ((1, 1000 + WINDOW.as_secs() + 1), true));
        // a clock set back does not keep an old count alive
        assert_eq!(next_restart(Some((9, 5000)), 100), ((1, 100), true));
    }

    #[test]
    fn a_guard_that_was_ended_alone_is_replaced_a_few_times() {
        let t = Instant::now();
        let later = t + LOOK;
        assert!(!new_guard_due(t, later, NEW_GUARDS, || panic!("not looked for before it is time")));
        assert!(!new_guard_due(later, later, NEW_GUARDS, || true), "it is there");
        assert!(new_guard_due(later, later, 1, || false));
        assert!(!new_guard_due(later, later, 0, || panic!("none may be started any more")));
        // each watched process has a name of its own
        assert_ne!(watching(1), watching(11));
        assert!(!named(&watching(u32::MAX)), "nothing watches a process that cannot be");
    }

    #[test]
    fn the_history_survives_the_environment() {
        assert_eq!(parse_history("2,1700000000"), Some((2, 1_700_000_000)));
        for bad in ["", "2", "x,1", "1,x", "-1,5"] { assert_eq!(parse_history(bad), None, "{bad}"); }
    }
}
