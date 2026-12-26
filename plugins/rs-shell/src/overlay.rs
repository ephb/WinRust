use crate::autostart::{
    autostart, autostart_handled, expected_autostart,
    fallback_allowed, fallback_commands, last_start, launch, mark_autostart_done,
    mark_session_value, may_end_explorer, missing_autostart, record_running, start_night_light,
    startup_folder_ran, startup_run,
};
use crate::overlay_boot::{claim_overlay_singleton, start_topbar_fast};
use crate::restarts::{PAUSE, Restarts};
use crate::schedule;
use crate::shell::{bar_up, dir, find_exe, find_explorer_exe, hotkey_loop, log, watch_stray_windows, wide};
use crate::{NO_WINDOW, quiet};
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetShellWindow};
use winrust_common::reg;

/// `rs-shell --overlay`: runs next to explorer.exe, which stays the real shell (Win+D / Win+E / wallpaper / Run keys are
/// its job). Starts topbar and the rust-explorer desktop on top of it and keeps the bar alive. Started from the user's
/// Run key, so it can live in a folder the user owns (Windows stopped starting our own shell at logon).
/// The rust-explorer plugin's "replace Explorer" switch (HKCU\Software\rs-shell\ReplaceExplorer = 1).
pub(crate) fn replace_on() -> bool {
    winrust_common::reg::get_dword(r"HKCU\Software\rs-shell", "ReplaceExplorer") == Some(1)
}

/// Wallpaper/desktop organisers need Explorer's actual shell, not a second Progman
/// painted over it. NativeDesktop overrides replacement AND suppresses our desktop.
/// Keeping Explorer alive alone would still leave two competing desktop surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DesktopPolicy {
    pub(crate) replace: bool,
    pub(crate) custom_desktop: bool,
}

impl DesktopPolicy {
    pub(crate) fn new(replace: bool, native: bool) -> Self {
        Self { replace: replace && !native, custom_desktop: !native }
    }
}

/// Ends the Explorer that runs as the shell (started without arguments). Folder windows (started with a path) and the COM
/// host (`/factory ... -Embedding`) are other explorer.exe processes and keep running.
fn kill_shell_explorer() -> bool {
    let n = winrust_common::proc::kill_shell_explorers();
    log(&format!("explorer shell stopped: {n}"));
    n > 0
}


/// Store apps (Calculator) need the immersive shell services Explorer hosted: without them activation fails with "Class not
/// registered" or a hidden window (#242). ShellAppRuntime provides them without an Explorer shell.
pub(crate) fn start_app_runtime() {
    if winrust_common::settings::explorer_shell() { return; } // any other shell window (the topbar's, our desktop's) hosts no Store apps
    // System32 of this Windows, as Windows itself reports it: not what an environment variable says
    let runtime = PathBuf::from(winrust_common::launch::system32_dir()).join("ShellAppRuntime.exe");
    if !runtime.exists() || winrust_common::proc::list().iter().any(|(_, n)| n.eq_ignore_ascii_case("ShellAppRuntime.exe")) { return; }
    mark_autostart_done(); // whoever calls this has run the autostart
    log(&format!("ShellAppRuntime spawn -> {}", crate::start(&runtime, &[])));
}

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
fn start_native_explorer() {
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

pub(crate) fn overlay() {
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
    if !claim_overlay_singleton() {
        log("overlay already running: duplicate start skipped");
        return;
    }
    let policy = DesktopPolicy::new(replace_on(), reg::get_dword(r"HKCU\Software\rs-shell", "NativeDesktop") == Some(1));
    let replace = policy.replace;
    log(&format!("overlay start (replace explorer: {replace}, native desktop: {})", !policy.custom_desktop));
    crate::guard::start(crate::guard::OVERLAY); // should this process end without a say, a shell still comes back
    if !policy.custom_desktop && winrust_common::proc::shell_explorers().is_empty() {
        start_native_explorer();
    }
    // Explorer kept as the shell: it must be up before the bar and our desktop (each waits for it too), or it never becomes the
    // shell; and the watch below must not count the waiting bar as one that keeps dying
    if !replace {
        let t = Instant::now();
        let ok = winrust_common::settings::wait_for_explorer(Duration::from_secs(45));
        log(&format!("explorer shell {} after {} s", if ok { "up" } else { "not up" }, t.elapsed().as_secs()));
    }
    if replace { watch_stray_windows(); } // Explorer is ended below: keep its dialogs on screen (#191)
    let wp = thread::spawn(|| winrust_common::wallpaper::bmp(false)); // the BMP the desktop window paints; the system wallpaper stays Explorer's
    start_night_light();
    schedule::apply(); // the Night Light schedule saved in rust-settings (#1831), also at logon
    start_topbar_fast();
    // Win+I / Win+E / Win+D live in reshell: its Run entry may be missing (another account's HKCU), and without it Explorer's own Win+I
    // fails once the shell is gone. A second copy exits at once (one hook per session).
    let hk = find_exe("reshell.exe");
    if hk.exists() { log(&format!("reshell spawn -> {}", crate::start(&hk, &[]))); }
    let _ = wp.join(); // the BMP conversion (only on a fresh install or a new wallpaper) finishes before the desktop paints it
    let desktop = find_explorer_exe().unwrap_or_else(|| dir().join("rust-explorer.exe"));
    let up = || unsafe { !FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr()).is_null() };
    if policy.custom_desktop && desktop.exists() && !up() {
        let ok = winrust_common::launch::executable_args(&desktop, &["--desktop"]);
        log(&format!("desktop spawn (user token) -> {ok}"));
    }
    if replace {
        // Explorer is being replaced: this thread watches, the main one owns Win+D / Win+E
        thread::spawn(move || overlay_watch(policy, desktop, up));
        hotkey_loop();
    } else {
        overlay_watch(policy, desktop, up);
    }
}

/// Keeps topbar and the desktop alive. With `replace` it also ends the shell Explorer once both are up, and gives it back
/// (so the user is never left without a shell) if the bar will not stay up.
fn overlay_watch(policy: DesktopPolicy, desktop: PathBuf, up: impl Fn() -> bool) {
    let mut replace = policy.replace;
    let mut native_retry = Instant::now();
    let (mut misses, mut dmiss, mut stable, mut killed) = (0, 0, 0, false);
    let mut runtime_check: Option<Instant> = None;
    let began = Instant::now();
    let (mut bar, mut desk, mut desk_rest) = (Restarts::new(began), Restarts::new(began), began); // desk_rest: no desktop is started before
    // newer builds write no markers: watch for the autostart programs themselves instead of always waiting the full grace
    let (list, expected, untracked) = if replace {
        let list = autostart();
        let (expected, untracked) = expected_autostart(&list);
        (list, expected, untracked)
    } else {
        (Vec::new(), Vec::new(), 0)
    };
    let handled = replace && autostart_handled();
    let markers_at_start = replace && startup_run();
    if replace { log(&format!("autostart to wait for: {} exe(s) {:?}, {} other entr(ies)", expected.len(), expected, untracked)); }
    // what the shell Explorer has started so far, and when it last started something (Startup folder shortcuts and Store
    // apps' startup tasks are its children too, even though we cannot name them in advance)
    let (mut kids, mut last) = (vec![], began);
    let mut seen_procs = std::collections::HashSet::new();
    loop {
        // Poll every second until the handoff so the bar and the desktop only need ~3 s of stable checks before
        // Explorer is ended; after that the slower 3 s watch is enough.
        thread::sleep(if replace && !killed { Duration::from_secs(1) } else { Duration::from_secs(3) });
        schedule::apply(); // turns Night Light on and off at the user's times while the session runs
        if !policy.custom_desktop && native_retry.elapsed() >= Duration::from_secs(15) {
            native_retry = Instant::now();
            if winrust_common::proc::shell_explorers().is_empty() { start_native_explorer(); }
        }
        if replace && !killed {
            // both our surfaces must be on screen before the system's one goes away
            stable = if bar_up() && up() { stable + 1 } else { 0 };
            record_running(&mut seen_procs, &winrust_common::proc::list());
            let missing = missing_autostart(&expected, &seen_procs);
            last = last_start(&mut kids, winrust_common::proc::children(&winrust_common::proc::shell_explorers()), last, Instant::now());
            // Full custom desktop: do not keep Explorer's shell (a second Progman window) alive for 35-90 s of serial
            // autostart waiting while Wallpaper Engine attaches to it and is then torn down (#1232). Once our desktop and
            // bar are up and stable, hand over, launch whatever Run/Startup entries are still missing ourselves, and write
            // the session markers so neither ShellAppRuntime nor a later Explorer pass launches them a second time.
            // Hand over within ~9-12 s instead of waiting 63-69 s for Explorer's serial WaitForInputIdle pass.
            // Never switch before Explorer has at least begun its Startup-folder pass (or before the 12 s cap),
            // and relaunch anything still missing on our own non-blocking threads below.
            // Give Explorer's Run/Startup pass room to do its own job (fewer apps killed mid-start and relaunched by us):
            // hand over early once every tracked app is already running, or at a 22 s cap instead of 12 s. Untracked
            // entries (e.g. one updater) no longer block early handoff.
            // Hand over as soon as the bar and the desktop have been stable for three checks in a row: waiting for
            // Explorer's Run pass gained nothing (on the 12-25 13:24 boot it had started none of the 11 entries 24 s
            // in) and the overlay starts every missing entry itself right after the handover.
            let fast_handoff = policy.custom_desktop && stable >= 3;
            if stable >= 3 && (fast_handoff || may_end_explorer(began.elapsed(), missing.is_empty(), untracked, last.elapsed())) {
                log(&format!("handoff to WinRust desktop (markers: {}, fast: {fast_handoff}, after {} s, not running: {:?})", startup_run(), began.elapsed().as_secs(), missing));
                let ended = kill_shell_explorer();
                killed = true;
                if ended {
                    thread::sleep(Duration::from_millis(600));
                    // Pre-create rs-desktop's WorkerW before any autostart app runs so a live wallpaper app finds
                    // its host window on the first try.
                    let progman = unsafe { FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr()) };
                    if !progman.is_null() {
                        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG};
                        let mut res: usize = 0;
                        unsafe { SendMessageTimeoutW(progman, 0x052C, 0xD, 1, SMTO_ABORTIFHUNG, 1000, &mut res) };
                    }
                    let relaunch = if fast_handoff { !handled } else { fallback_allowed(handled, markers_at_start, last != began) };
                    let include_untracked_startup = fast_handoff && !startup_folder_ran();
                    record_running(&mut seen_procs, &winrust_common::proc::list());
                    let mut missing_cmds = fallback_commands(&list, &seen_procs, relaunch, include_untracked_startup);
                    // The wallpaper takes the longest to appear and is what the user sees first: start Wallpaper
                    // Engine before the other missed entries (stable sort keeps the Run order for the rest).
                    missing_cmds.sort_by_key(|c| {
                        let low = c.to_lowercase();
                        !(low.contains("wallpaper32.exe") || low.contains("wallpaper64.exe"))
                    });
                    if !missing_cmds.is_empty() {
                        // Launch missed entries on a worker thread with 0.8 s spacing: the heavy apps (WeChat, QQ,
                        // AdGuard, WE, Clash, Creative Cloud) fired all at once would initialise in the same few
                        // seconds and spike CPU/disk right when the user first clicks the desktop; spread them out,
                        // bar/desktop stay responsive.
                        thread::spawn(move || {
                            for c in missing_cmds {
                                launch(&c); // logs the program it starts, not its arguments (they can hold a key or a token)
                                thread::sleep(Duration::from_millis(800));
                            }
                        });
                    }
                    mark_autostart_done();
                    mark_session_value("StartupHasBeenRun");
                    mark_session_value("WinRustAutostartDone");
                }
            }
        }
        // The runtime can exit later, leaving Snipping Tool's clipboard formats without image data.
        // Once Explorer has ended, a shell window does not mean the runtime is up: the topbar can own it, and then no Store app opens.
        if replace && runtime_check.is_none_or(|last| last.elapsed() >= Duration::from_secs(30))
            && (unsafe { GetShellWindow().is_null() } || (killed && !winrust_common::settings::explorer_lent()))
        {
            start_app_runtime();
            runtime_check = Some(Instant::now());
        }
        // The user turned "replace Explorer" off while we run: Explorer comes back now, and is no longer ended. This is
        // also the way out of a session whose bar cannot start anything (set the value with Task Manager's "Run").
        if replace && killed && !replace_on() {
            log("overlay: ReplaceExplorer was turned off");
            start_shell_explorer();
            (replace, killed) = (false, false);
        }
        // after we ended Explorer, a shell Explorer is back only because Settings needs it (common/src/settings.rs ends our
        // desktop for that and brings it back when Settings closes): a desktop raised under it leaves Store apps cloaked
        // asked only when the desktop is missing: a process snapshot plus a PEB read per explorer.exe every 3 s was for nothing
        // the marker first: Settings sets it before it ends our desktop, so the gap until Explorer shows up is covered too
        let lent = || winrust_common::settings::explorer_lent() || (replace && killed && !winrust_common::proc::shell_explorers().is_empty());
        // with Explorer ended the desktop is ours alone: one whose exe is gone counts as missing too
        let ours_alone = replace && killed;
        dmiss = if policy.custom_desktop && (desktop.exists() || ours_alone) && !up() && !lent() { dmiss + 1 } else { 0 };
        if Instant::now() >= desk_rest {
            match desktop_step(dmiss, !desktop.exists(), || desk.allow(Instant::now())) {
                DesktopStep::Wait => {}
                DesktopStep::Start => {
                    let ok = winrust_common::launch::executable_args(&desktop, &["--desktop"]);
                    log(&format!("desktop respawn (user token) -> {ok}"));
                    (desk_rest, dmiss) = (Instant::now() + DESKTOP_START, 0); // a start is given time to show its window
                }
                DesktopStep::GiveBack => {
                    if ours_alone {
                        // nothing of ours draws a desktop and Explorer is gone: the user gets Explorer back, and it stays
                        log("overlay: the desktop will not stay up, Explorer is given back");
                        start_shell_explorer();
                        (replace, killed) = (false, false);
                    } else {
                        log("overlay: the desktop keeps dying, left alone for 5 minutes");
                    }
                    (desk_rest, dmiss) = (Instant::now() + PAUSE, 0);
                }
            }
        }
        // After we ended the shell Explorer, a stray one may come back (Settings, an app, or a restart). End it again,
        // unless it is only lent by Settings. Kill promptly (no long cooldown) so a stray never stays visible for more
        // than one 3 s poll tick; the tick itself bounds how often we act.
        if replace && killed && !winrust_common::settings::explorer_lent() {
            let explorers = winrust_common::proc::shell_explorers();
            if !explorers.is_empty() {
                log(&format!("stray shell explorer detected: {}", explorers.len()));
                kill_shell_explorer();
            }
        }
        if bar_up() { misses = 0; continue; }
        misses += 1;
        if misses < 2 { continue; }
        if !bar.allow(Instant::now()) {
            // the bar will not stay up: give the system's taskbar (and, if we ended it, Explorer) back and stop
            restore_and_exit(
                replace,
                restore_taskbar,
                start_shell_explorer,
                || log("overlay: topbar keeps dying, system shell restored"),
                std::process::exit,
            );
        }
        log("topbar respawn via scheduled task"); // a failed start counts as one of the tries
        start_topbar_fast();
        misses = 0;
    }
}

/// Restores the taskbar (and Explorer when replaced) and exits the process so `hotkey_loop()` does not stay alive (#2725).
fn restore_and_exit<R>(replace: bool, restore_bar: impl FnOnce(), restore_shell: impl FnOnce(), on_done: impl FnOnce(), exit: impl FnOnce(i32) -> R) -> R {
    restore_bar(); if replace { restore_shell(); } on_done(); exit(0)
}

#[cfg(test)]
mod tests {
    use super::{DesktopStep, desktop_step, is_our_desktop, restore_and_exit};
    use std::cell::RefCell;

    #[test]
    fn restore_and_exit_stops_process_after_restoring_shell_when_replacing() {
        let steps = RefCell::new(Vec::new());
        let code = restore_and_exit(
            true,
            || steps.borrow_mut().push("topbar"),
            || steps.borrow_mut().push("explorer"),
            || steps.borrow_mut().push("log"),
            |c| { steps.borrow_mut().push("exit"); c },
        );
        assert_eq!(code, 0);
        assert_eq!(*steps.borrow(), vec!["topbar", "explorer", "log", "exit"]);
    }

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

    #[test]
    fn restore_and_exit_skips_explorer_when_not_replacing() {
        let steps = RefCell::new(Vec::new());
        let code = restore_and_exit(
            false,
            || steps.borrow_mut().push("topbar"),
            || steps.borrow_mut().push("explorer"),
            || steps.borrow_mut().push("log"),
            |c| { steps.borrow_mut().push("exit"); c },
        );
        assert_eq!(code, 0);
        assert_eq!(*steps.borrow(), vec!["topbar", "log", "exit"]);
    }
}

