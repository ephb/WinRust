//! Ending a tool before its exe is replaced or removed, for the one tool whose windows can hold work: wintools
//! (Notepad with unsaved text, a half-typed registry value). Its windows are asked to close, the way their user would;
//! a process is ended outright only when it has no window to ask.
use super::*;

/// The visible top-level windows of these processes.
fn windows_of(pids: &[u32]) -> Vec<(isize, u32)> {
    unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            if IsWindowVisible(h) != 0 {
                (*(lp as *mut Vec<(isize, u32)>)).push((h as isize, pid));
            }
        }
        1
    }
    let mut v: Vec<(isize, u32)> = vec![];
    unsafe { EnumWindows(Some(collect), &mut v as *mut _ as LPARAM) };
    v.retain(|(_, pid)| pids.contains(pid));
    v
}

/// Asks every window of the programs started from `exe` to close and waits up to 3 s for them to go. One that stays
/// (it is asking whether to save) is left running: the copy or the removal that follows then fails with "in use" and
/// the installed tool stays as it was, which is the right answer to somebody's unsaved text.
pub(super) fn ask_to_close(exe: &Path) {
    let want = exe.to_string_lossy().to_lowercase();
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
    let running = || -> Vec<u32> { i18n::proc::pids(&name).into_iter().filter(|&p| i18n::proc::exe_path(p).is_some_and(|e| e.to_lowercase() == want)).collect() };
    let pids = running();
    if pids.is_empty() {
        return;
    }
    let windows = windows_of(&pids);
    for &(w, _) in &windows {
        unsafe { PostMessageW(w as HWND, WM_CLOSE, 0, 0) };
    }
    for &pid in pids.iter().filter(|pid| !windows.iter().any(|(_, p)| p == *pid)) {
        // by the open handle: the id may belong to another program by now
        i18n::proc::kill_if(pid, |path, _| path == want);
    }
    for _ in 0..15 {
        thread::sleep(std::time::Duration::from_millis(200));
        if running().is_empty() {
            break;
        }
    }
}