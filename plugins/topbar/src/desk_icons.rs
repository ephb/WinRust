//! Desktop icons under a top bar: Explorer's desktop icon list (SysListView32) lays its grid out over the whole
//! monitor unless it is told the work area, so a new file on the Desktop (a download) is put in the first grid slot
//! at the screen's top-left corner — behind the bar when the bar sits on the top edge. Explorer's own taskbar sets
//! the list's work area (LVM_SETWORKAREAS); this does the same for the strip a top bar reserves, so Explorer itself
//! keeps new icons below the bar.
//!
//! Scope: only a fixed bar on the top edge needs this. The list is given the work area while such a bar is in place.
//! When the bar is moved to another edge or auto-hide is switched on, the whole monitor is given back — the area
//! Explorer's desktop icon list lays its grid out in when WinRust never touched it (undoing our top-bar work area);
//! a list we never changed is left alone. Every other layout decision stays Explorer's.
//!
//! The list lays its icons out again when the work area changes. Positions already inside the work area are put back
//! as they were; icons that were inside the bar's strip are left in the slots the list picked inside the work area.

use super::*;
use windows_sys::Win32::System::{
    Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory},
    Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx},
};

const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_SETITEMPOSITION: u32 = 0x100F;
const LVM_GETITEMPOSITION: u32 = 0x1010;
const LVM_SETWORKAREAS: u32 = 0x1041;

thread_local! {
    static LIST: Cell<HWND> = const { Cell::new(null_mut()) }; // Explorer's desktop icon list
    static DONE: Cell<(HWND, [i32; 4])> = const { Cell::new((null_mut(), [i32::MIN; 4])) }; // list and work area it was really given
    static SILENT: Cell<(HWND, u8)> = const { Cell::new((null_mut(), 0)) }; // list and how often in a row it did not answer in time
}

unsafe extern "system" fn find_view(top: HWND, _: LPARAM) -> i32 {
    let def = FindWindowExW(top, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
    if !def.is_null() {
        let lv = FindWindowExW(def, null_mut(), wide("SysListView32").as_ptr(), null());
        if !lv.is_null() {
            LIST.set(lv);
            return 0;
        }
    }
    1
}

/// Explorer's desktop icon list: under Progman usually, on Windows 11 sometimes under a WorkerW window.
unsafe fn desktop_list() -> HWND {
    let cached = LIST.get();
    if !cached.is_null() && IsWindow(cached) != 0 {
        return cached;
    }
    let mut found = null_mut();
    let prog = FindWindowW(wide("Progman").as_ptr(), null());
    if !prog.is_null() {
        let def = FindWindowExW(prog, null_mut(), wide("SHELLDLL_DefView").as_ptr(), null());
        if !def.is_null() {
            found = FindWindowExW(def, null_mut(), wide("SysListView32").as_ptr(), null());
        }
    }
    if found.is_null() {
        LIST.set(null_mut());
        EnumWindows(Some(find_view), 0);
        found = LIST.get();
    }
    LIST.set(found);
    found
}

/// The process owning the list is explorer.exe (WinRust's own desktop draws its icons itself and already knows the
/// work area).
unsafe fn is_explorer(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 {
        return false;
    }
    let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
    if h.is_null() {
        return false;
    }
    let mut buf = [0u16; 520];
    let mut n = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
    CloseHandle(h);
    // Windows' own Explorer by its full path: a program that merely calls itself ...explorer.exe (or imitates the
    // desktop's window classes) is not sent messages and has no memory written to
    ok && is_windows_explorer(&String::from_utf16_lossy(&buf[..n as usize]), &winrust_common::launch::windows_dir())
}

fn is_windows_explorer(image: &str, windows: &str) -> bool {
    !windows.is_empty() && image.eq_ignore_ascii_case(&format!(r"{}\explorer.exe", windows.trim_end_matches('\\')))
}

#[test]
fn only_explorer_of_the_windows_folder_owns_the_desktop_list() {
    assert!(is_windows_explorer(r"C:\WINDOWS\Explorer.EXE", r"C:\Windows"));
    for other in [r"C:\Program Files\topbar\rust-explorer.exe", r"C:\Users\me\explorer.exe", r"C:\Windows\System32\explorer.exe", "explorer.exe", ""] {
        assert!(!is_windows_explorer(other, r"C:\Windows"), "{other}");
    }
    assert!(!is_windows_explorer(r"\explorer.exe", ""));
}

/// A message to the list of another process, never waited for longer than a moment: a window that does not answer
/// must not hold the bar's own thread. None when it did not answer in time.
unsafe fn ask(lv: HWND, msg: u32, wp: usize, lp: isize) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW};
    let mut out = 0usize;
    (SendMessageTimeoutW(lv, msg, wp, lp, SMTO_ABORTIFHUNG, 200, &mut out) != 0).then_some(out as isize)
}

/// The work area the desktop icon list should have: the one the bar reserves while a fixed bar stands on the top
/// edge, the whole monitor otherwise (undoing our top-bar work area after the bar went to another edge or auto-hide
/// was switched on).
fn list_area(work: RECT, full: RECT, top_bar: bool) -> Option<RECT> {
    // Explorer's grid uses primary-screen coordinates; ignore secondary and uninitialized areas.
    (full.left <= work.left && work.left < work.right && work.right <= full.right
        && full.top <= work.top && work.top < work.bottom && work.bottom <= full.bottom)
        .then_some(if top_bar { work } else { full })
}

/// `--restore` after a bar that was ended by force: a fixed bar on the top edge gave the list its work area, and this
/// process has no memory of it. The list then gets the whole screen back, as a bar that closes itself gives it (call
/// it once the work area is the monitor again).
pub(super) unsafe fn give_back() {
    let lv = desktop_list();
    if !lv.is_null() && at_top() && !i18n::style::autohide() {
        DONE.set((lv, [i32::MIN; 4])); // as if this process had changed the list: `apply` then tells it
        apply(RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) });
    }
}

/// Tells Explorer's desktop icon list the work area for the bar's current placement (see `list_area`). Icons that
/// were already inside the work area keep their places; ones that were inside the strip are left in the slots the
/// list picked inside the work area. Cached only after the list was really given the work area, so an empty list,
/// a process that could not be opened or an allocation that failed is tried again on the next tick.
pub(super) unsafe fn apply(work: RECT) {
    let (cx, cy) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    let full = RECT { left: 0, top: 0, right: cx, bottom: cy };
    let Some(want) = list_area(work, full, at_top() && !i18n::style::autohide()) else { return };
    let lv = desktop_list();
    if lv.is_null() {
        return;
    }
    let key = [want.left, want.top, want.right, want.bottom];
    let done = DONE.get();
    if done == (lv, key) {
        return;
    }
    // bar not on the top edge and this list was never changed by us: leave Explorer's own layout as it is
    let whole_screen = key == [full.left, full.top, full.right, full.bottom];
    if whole_screen && done.0 != lv {
        DONE.set((lv, key));
        return;
    }
    if !is_explorer(lv) {
        DONE.set((lv, key));
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(lv, &mut pid);
    let h = OpenProcess(0x0008 | 0x0010 | 0x0020, 0, pid); // VM_OPERATION | VM_READ | VM_WRITE
    if h.is_null() {
        return; // not cached: the next tick tries again
    }
    let mem = VirtualAllocEx(h, null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if mem.is_null() {
        CloseHandle(h);
        return; // not cached: the next tick tries again
    }
    // Every message with a time limit (`ask`); the first one left unanswered ends this try.
    let answered = (|| {
        let count = ask(lv, LVM_GETITEMCOUNT, 0, 0)? as i32;
        let mut before: Vec<(i32, i32)> = Vec::new();
        if count > 0 && count <= 4096 {
            before.reserve(count as usize);
            for i in 0..count {
                let mut pt: POINT = zeroed();
                let ok = ask(lv, LVM_GETITEMPOSITION, i as usize, mem as isize)? != 0 && ReadProcessMemory(h, mem, &mut pt as *mut _ as *mut _, size_of::<POINT>(), null_mut()) != 0;
                before.push(if ok { (pt.x, pt.y) } else { (i32::MIN, i32::MIN) });
            }
        }
        let rc_buf = mem.cast::<u8>().add(256);
        WriteProcessMemory(h, rc_buf as *mut core::ffi::c_void, &want as *const RECT as *const _, size_of::<RECT>(), null_mut());
        // an empty list gets the work area too: the first icon created later then lands inside it
        ask(lv, LVM_SETWORKAREAS, 1, rc_buf as isize)?;
        // the list has re-laid its icons: put the ones that were already inside the work area back where they were
        for (i, &(x, y)) in before.iter().enumerate() {
            if x == i32::MIN || x < want.left || y < want.top || x >= want.right || y >= want.bottom {
                continue;
            }
            let lp = ((x as u32 & 0xffff) | ((y as u32 & 0xffff) << 16)) as isize;
            ask(lv, LVM_SETITEMPOSITION, i, lp)?;
        }
        Some(())
    })();
    // memory the list may still be reading from (it did not answer in time) is left to it rather than freed under it
    if answered.is_some() {
        VirtualFreeEx(h, mem, 0, MEM_RELEASE);
    }
    CloseHandle(h);
    // An Explorer that is busy for a moment (it is still starting at sign-in) gets a few more tries, one per tick; a
    // list that keeps silent is then given up, so the bar is never stalled on it again and again.
    let (last, count) = SILENT.get();
    let silent = if answered.is_some() { 0 } else if last == lv { count.saturating_add(1) } else { 1 };
    SILENT.set((lv, silent));
    if tried_enough(answered.is_some(), silent) {
        DONE.set((lv, key)); // after the list was given the work area, or stopped answering for good
    }
}

/// How often in a row a list may leave a message unanswered before it is left alone.
const MAX_SILENT: u8 = 3;

/// Whether the list is done with: it took the work area, or it did not answer `MAX_SILENT` times in a row.
fn tried_enough(answered: bool, silent: u8) -> bool {
    answered || silent >= MAX_SILENT
}

#[test]
fn a_silent_list_is_tried_a_few_times_and_then_left_alone() {
    assert!(tried_enough(true, 0));
    assert!(!tried_enough(false, 1) && !tried_enough(false, MAX_SILENT - 1));
    assert!(tried_enough(false, MAX_SILENT) && tried_enough(false, u8::MAX));
}

/// Called once a second: re-applies the work area when Explorer's desktop icon list was created again (an Explorer
/// restart), since the list exists only after the shell came up.
pub(super) unsafe fn ensure() {
    let (left, top, right, bottom) = BAR_WORK.get();
    apply(RECT { left, top, right, bottom });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(r: RECT) -> (i32, i32, i32, i32) {
        (r.left, r.top, r.right, r.bottom)
    }

    #[test]
    fn a_top_bar_gets_its_work_area_and_anything_else_gets_the_whole_monitor_back() {
        let full = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let top = RECT { left: 0, top: 60, right: 1920, bottom: 1080 };
        let bottom = RECT { left: 0, top: 0, right: 1920, bottom: 1020 };
        let left = RECT { left: 60, top: 0, right: 1920, bottom: 1080 };
        for (x, y) in [(-1920, 0), (1920, 0), (0, -1080), (0, 1080)] {
            let other = RECT { left: x, top: y, right: x + 1920, bottom: y + 1080 };
            assert!(list_area(other, full, true).is_none());
        }
        assert_eq!(t(list_area(top, full, true).unwrap()), t(top)); // fixed top bar: the reserved strip
        assert_eq!(t(list_area(bottom, full, false).unwrap()), t(full)); // bar on another edge: undo the top-bar area
        assert_eq!(t(list_area(left, full, false).unwrap()), t(full)); // side bar: same
        assert_eq!(t(list_area(full, full, false).unwrap()), t(full)); // auto-hide switched on: same
    }
}
