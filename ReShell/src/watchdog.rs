//! Safety net for topbar: if the bar process is gone while the real taskbar is still hidden (crash, kill, bad boot),
//! the user would have no taskbar at all. reshell is already running from its logon task (or the Run key), so it watches: first
//! `topbar.exe --restore` (the taskbar is back at once), then, if the bar crashed, it starts the bar again. A bar the user
//! ended (Task Manager, taskkill, Stop-Process) stays closed: they get the taskbar back and nothing more. A bar that keeps
//! dying is given up after `MAX_RESTARTS` tries in a row, so a bar that crashes on start cannot loop forever; the taskbar
//! then stays. What each try did goes to `%LOCALAPPDATA%\reshell\log.txt`.
//!
//! Where WinRust is the shell there is no taskbar of Explorer's: its own shell brings a bar back, and this watchdog
//! does when that did not happen (`Guard::bare`). With no shell left at all, see shell_guard.rs.
use std::{io, os::windows::process::CommandExt, path::Path, process::{Command, ExitStatus}, thread, time::Duration};
use windows_sys::Win32::{Foundation::{CloseHandle, HANDLE, STILL_ACTIVE}, System::{SystemInformation::GetLocalTime, Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}}, UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, IsWindowVisible}};

const MAX_RESTARTS: u32 = 3;
const STABLE_CHECKS: u32 = 12; // ~60 s of a running bar: it was a one-off crash, the tries start over
const NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Broken = no bar, and a taskbar that exists but is hidden.
fn broken(bar_up: bool, tray_present: bool, tray_visible: bool) -> bool {
    !bar_up && tray_present && !tray_visible
}

/// How the bar's last process ended, from its exit code once its window is gone.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum End {
    /// An exception nobody caught: an NTSTATUS warning or error code (0xC0000005, 0xC0000409 for a panic, ...).
    Crashed(u32),
    /// Ended on purpose: Task Manager and `taskkill /f` give 1, Stop-Process 0xFFFFFFFF (no NTSTATUS), its own exit 0.
    Stopped(u32),
    /// Still running without its window, never seen, or its exit code could not be read: handled like a crash.
    Unknown,
}

fn end_of(code: Option<u32>) -> End {
    match code {
        None => End::Unknown,
        Some(c) if c == STILL_ACTIVE as u32 => End::Unknown,
        Some(c) if c >= 0x8000_0000 && c != u32::MAX => End::Crashed(c),
        Some(c) => End::Stopped(c),
    }
}

/// The bar's process, held open while it runs so that its exit code can still be read once it is gone. An unelevated
/// process may open an elevated one for this (PROCESS_QUERY_LIMITED_INFORMATION).
struct BarProcess {
    pid: u32,
    handle: HANDLE,
}

impl BarProcess {
    fn open(pid: u32) -> Option<Self> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!handle.is_null()).then_some(Self { pid, handle })
    }

    fn exit_code(&self) -> Option<u32> {
        let mut code = 0;
        (unsafe { GetExitCodeProcess(self.handle, &mut code) } != 0).then_some(code)
    }
}

impl Drop for BarProcess {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.handle) };
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// The user ended the bar, or it keeps dying: bring the taskbar back and leave the bar closed.
    Restore,
    /// Bring the taskbar back, then start the bar again.
    Recover,
}

#[derive(Default)]
struct Guard {
    strikes: u32,
    restarts: u32,
    stable: u32,
    bare: u32,
}

const BARE_CHECKS: u32 = 4; // ~20 s: longer than WinRust's own shell takes to bring its bar back

impl Guard {
    /// One look (every 5 s): what to do now. `stopped`: the bar that is gone was ended on purpose.
    fn step(&mut self, bar_up: bool, broke: bool, stopped: bool) -> Act {
        self.stable = if bar_up { self.stable + 1 } else { 0 };
        if self.stable >= STABLE_CHECKS {
            self.restarts = 0;
        }
        self.strikes = if broke { self.strikes + 1 } else { 0 };
        // two checks in a row (~10 s): a bar that is only just starting must not be "restored" under its feet
        if self.strikes == 2 && (stopped || self.restarts >= MAX_RESTARTS) {
            self.strikes = 0;
            return Act::Restore; // uses no try: nothing is started
        }
        if self.strikes == 2 {
            self.strikes = 0;
            if self.restarts >= MAX_RESTARTS {
                return Act::Restore; // given up on the bar, never on the taskbar
            }
            self.restarts += 1;
            return Act::Recover;
        }
        Act::Nothing
    }
}

impl Guard {
    /// The bar is gone and there is no taskbar of Explorer's to bring back (WinRust is the shell): true when the bar
    /// is to be started again. Only a bar that is known to have crashed, after `BARE_CHECKS` looks in a row (the
    /// shell's own guard comes first), and within the same tries as `step`.
    fn bare(&mut self, bar_up: bool, tray_present: bool, crashed: bool) -> bool {
        self.bare = if bar_up || tray_present { 0 } else { self.bare + 1 };
        let start = self.bare == BARE_CHECKS && crashed && self.restarts < MAX_RESTARTS;
        if start {
            self.restarts += 1;
        }
        start
    }
}

pub fn run() {
    let mut g = Guard::default();
    let mut shell = crate::shell_guard::ShellGuard::default();
    let mut seen: Option<BarProcess> = None;
    loop {
        thread::sleep(Duration::from_secs(5));
        let (bar, tray) = unsafe { (FindWindowW(wide("topbar").as_ptr(), std::ptr::null()), FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null())) };
        if !bar.is_null() {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(bar, &mut pid) };
            if seen.as_ref().map(|p| p.pid) != Some(pid) {
                seen = BarProcess::open(pid);
            }
        }
        let broke = broken(!bar.is_null(), !tray.is_null(), !tray.is_null() && unsafe { IsWindowVisible(tray) } != 0);
        let end = if broke { end_of(seen.as_ref().and_then(BarProcess::exit_code)) } else { End::Unknown };
        let act = g.step(!bar.is_null(), broke, matches!(end, End::Stopped(_)));
        if act != Act::Nothing {
            // a bar started now is a new process. If --restore fails after a Stop, the next looks have no exit code, so the bar
            // is handled like a crashed one and comes back: better than no taskbar at all
            seen = None;
            if let Ok(exe) = std::env::current_exe() {
                log(&recover(&exe.with_file_name("topbar.exe"), end, act == Act::Recover));
            }
        }
        // the bar crashed where there is no taskbar of Explorer's at all, and nobody brought it back
        if g.bare(!bar.is_null(), !tray.is_null(), matches!(end_of(seen.as_ref().and_then(BarProcess::exit_code)), End::Crashed(_))) {
            seen = None;
            if let Ok(exe) = std::env::current_exe() {
                log(&format!("topbar crashed, no taskbar to bring back: {}", start_bar(&exe.with_file_name("topbar.exe"))));
            }
        }
        // no shell at all (see shell_guard.rs): Explorer as the way out, and a bar when there is none. Where rs-shell
        // is the user's registered shell it is tried first, once, with the user's own rights like Explorer
        if shell.step(crate::shell_guard::shell_running()) {
            let ours = shell.first_try().then(crate::shell_guard::registered_rs_shell).flatten();
            // `--again`: the session's autostart programs are not started a second time. An rs-shell from before that
            // word ends at once, and the next try is Explorer
            let explorer = match ours.filter(|exe| winrust_common::launch::executable_args(exe, &["--again"])) {
                Some(exe) => format!("not started, {} started instead", exe.display()),
                None => winrust_common::proc::start_shell_explorer().map_or_else(|e| e.to_string(), |()| "started".into()),
            };
            let bar = match (bar.is_null(), std::env::current_exe()) {
                (true, Ok(exe)) => start_bar(&exe.with_file_name("topbar.exe")),
                _ => "bar is running".into(),
            };
            log(&format!("no shell of this user in this session: explorer.exe {explorer}, {bar}"));
        }
    }
}

/// One try: the taskbar back, then, with `restart`, the bar. The bar's own logon task (`topbar`, made by the installer) starts
/// it elevated, as at sign-in, and the user may run their own task without elevation. Without that task (a Run-key install,
/// user mode) the exe itself, with this process's normal rights. Returns what happened, for the log.
fn recover(topbar: &Path, end: End, restart: bool) -> String {
    let restore = Command::new(topbar).arg("--restore").creation_flags(NO_WINDOW).status();
    let how = match end {
        End::Crashed(c) => format!("crashed, exit code {c:#X}"),
        End::Stopped(c) => format!("ended, exit code {c:#X}"),
        End::Unknown => "exit code unknown".into(),
    };
    let done = format!("topbar gone ({how}), taskbar hidden: --restore {}", shown(&restore));
    if !restart {
        return format!("{done}, bar left closed");
    }
    format!("{done}, {}", start_bar(topbar))
}

/// Starts the bar: by its logon task, else from the exe (see `recover`). Returns what happened, for the log.
pub(crate) fn start_bar(topbar: &Path) -> String {
    match Command::new(crate::tool("schtasks")).args(["/run", "/tn", "topbar"]).creation_flags(NO_WINDOW).status() {
        Ok(s) if s.success() => "bar started by its task".to_string(),
        task => {
            let exe = Command::new(topbar).creation_flags(NO_WINDOW).spawn(); // detached: the bar outlives this call
            format!("task: {}, bar started from the exe: {}", shown(&task), exe.map_or_else(|e| e.to_string(), |_| "yes".into()))
        }
    }
}

fn shown(r: &io::Result<ExitStatus>) -> String {
    r.as_ref().map_or_else(|e| e.to_string(), |s| s.to_string())
}

fn log(line: &str) {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    // link-safe when reshell runs elevated, and started anew past 1 MiB instead of growing for ever
    let text = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} {line}\n", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    let _ = winrust_common::secure::user_append(&crate::data_dir().join("log.txt"), text.as_bytes(), 1 << 20);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bar_gone_and_taskbar_hidden_is_broken() {
        assert!(broken(false, true, false));
        assert!(!broken(true, true, false)); // bar running: taskbar is meant to be hidden
        assert!(!broken(false, true, true)); // taskbar already back
        assert!(!broken(false, false, false)); // explorer restarting
    }

    #[test]
    fn recovers_after_two_broken_checks() {
        let mut g = Guard::default();
        assert_eq!(g.step(false, true, false), Act::Nothing);
        assert_eq!(g.step(false, true, false), Act::Recover);
    }

    #[test]
    fn a_bar_that_keeps_crashing_is_given_up() {
        let mut g = Guard::default();
        let mut recovered = 0;
        for _ in 0..40 {
            // the bar starts, dies at once: broken again
            if g.step(false, true, false) == Act::Recover {
                recovered += 1;
            }
        }
        assert_eq!(recovered, MAX_RESTARTS);
        g.step(false, true, false);
        assert_eq!(g.step(false, true, false), Act::Restore, "the taskbar still comes back");
    }

    #[test]
    fn exhausted_restarts_still_restores_the_taskbar() {
        let mut g = Guard::default();
        for _ in 0..MAX_RESTARTS {
            assert_eq!(g.step(false, true, false), Act::Nothing);
            assert_eq!(g.step(false, true, false), Act::Recover);
        }
        assert_eq!(g.restarts, MAX_RESTARTS);
        assert_eq!(g.step(false, true, false), Act::Nothing);
        assert_eq!(g.step(false, true, false), Act::Restore);
        assert_eq!(g.restarts, MAX_RESTARTS);
    }

    #[test]
    fn a_crash_is_told_from_an_end_by_hand() {
        assert_eq!(end_of(Some(0xC000_0409)), End::Crashed(0xC000_0409)); // a panic under panic = "abort"
        assert_eq!(end_of(Some(0xC000_0005)), End::Crashed(0xC000_0005)); // access violation
        assert_eq!(end_of(Some(0xE06D_7363)), End::Crashed(0xE06D_7363)); // a C++ exception nobody caught
        assert_eq!(end_of(Some(1)), End::Stopped(1)); // Task Manager, taskkill /f
        assert_eq!(end_of(Some(u32::MAX)), End::Stopped(u32::MAX)); // Stop-Process
        assert_eq!(end_of(Some(0)), End::Stopped(0));
        assert_eq!(end_of(Some(259)), End::Unknown); // STILL_ACTIVE: the window is gone, the process not yet
        assert_eq!(end_of(None), End::Unknown); // never seen, or its exit code could not be read
    }

    #[test]
    fn a_bar_ended_on_purpose_only_gets_the_taskbar_back() {
        let mut g = Guard::default();
        assert_eq!(g.step(false, true, true), Act::Nothing);
        assert_eq!(g.step(false, true, true), Act::Restore);
        assert_eq!(g.restarts, 0); // no try used up: a crash right after is still brought back
        assert_eq!(g.step(false, true, false), Act::Nothing);
        assert_eq!(g.step(false, true, false), Act::Recover);
    }

    #[test]
    fn a_crashed_bar_comes_back_where_there_is_no_taskbar_at_all() {
        let mut g = Guard::default();
        for _ in 1..BARE_CHECKS {
            assert!(!g.bare(false, false, true));
        }
        assert!(g.bare(false, false, true));
        assert!(!g.bare(false, false, true), "once, not at every look");
        // not a bar that was closed or never seen, not while Explorer's taskbar is there, not past the tries
        let mut g = Guard::default();
        assert!((0..20).all(|_| !g.bare(false, false, false)));
        let mut g = Guard::default();
        assert!((0..20).all(|i| !g.bare(false, i % 3 == 0, true)));
        let mut g = Guard { restarts: MAX_RESTARTS, ..Guard::default() };
        assert!((0..20).all(|_| !g.bare(false, false, true)));
    }

    #[test]
    fn a_stable_bar_gives_the_tries_back() {
        let mut g = Guard::default();
        for _ in 0..4 {
            g.step(false, true, false);
        }
        assert_eq!(g.restarts, 2);
        for _ in 0..STABLE_CHECKS {
            g.step(true, false, false);
        }
        assert_eq!(g.restarts, 0);
    }
}
