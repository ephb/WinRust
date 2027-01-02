//! Startup guards for `overlay()`: one watchdog per session, and the elevated topbar started through its task.

use crate::shell::{bar_up, find_exe, log, wide};
use crate::{NO_WINDOW, quiet};

pub(crate) const SINGLETON: &str = "Local\\WinRustRsShellOverlay";
use std::os::windows::process::CommandExt;

/// One overlay per session: started fast from the user's Run key at logon, while the "rs-overlay" scheduled task
/// (LogonTrigger can lag by 30-60 s) and manual restarts would otherwise run a second watchdog over the same desktop.
pub(crate) fn claim_overlay_singleton() -> bool {
    use std::sync::OnceLock;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
    };
    static HELD: OnceLock<isize> = OnceLock::new();
    if HELD.get().is_some() { return true; }
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 1, wide(SINGLETON).as_ptr());
        // No mutex (the name is taken by something we may not open, or by another kind of object): whether an overlay
        // runs cannot be told, and two of them would fight over the desktop and each end the Explorer the other
        // gave back. Not started then; Explorer, which the overlay only replaces once it is up, stays the shell.
        if h.is_null() {
            log(&format!("overlay singleton: no mutex (error {})", GetLastError()));
            return false;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return false;
        }
        let _ = HELD.set(h as isize); // keep the mutex handle open for the life of this process
        true
    }
}

/// Starts topbar via its registered scheduled task (a task with the user's normal rights), else from its folder.
pub(crate) fn start_topbar_fast() {
    if bar_up() { return; }
    // schtasks.exe of this Windows, by full path
    let task_ok = winrust_common::launch::system_tool("schtasks").is_some_and(|schtasks| quiet(schtasks).args(["/Run", "/TN", "topbar"]).creation_flags(NO_WINDOW).status().map(|s| s.success()).unwrap_or(false));
    log(&format!("topbar scheduled task run -> {task_ok}"));
    if !task_ok && !bar_up() {
        log(&format!("topbar spawn -> {}", crate::start(&find_exe("topbar.exe"), &[])));
    }
}
