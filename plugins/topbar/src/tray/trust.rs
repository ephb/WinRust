//! What a message from another program may make the bar do. Tray icons, appbar queries, thumbnail toolbars and shell
//! notices come from any process of the session, and each names windows, processes, handles and addresses of its own
//! choosing; nothing says who sent it. The bar acts on those names with its own rights, so a bar that runs elevated
//! must not be the way past the integrity levels: it never posts to a window of, or maps memory shared by, a process
//! above the desktop's normal level, and never to itself. A bar with normal rights is held to that by Windows.

use super::*;
use winrust_common::secure::{self, INTEGRITY_MEDIUM, elevated};

/// An icon's callback is a message the application made up (WM_USER and above, WM_APP, registered ones). Windows' own
/// messages (WM_CLOSE, WM_SYSCOMMAND, WM_COMMAND, the keys) are never one, whatever the sender wrote.
pub(crate) fn callback_ok(cb: u32) -> bool {
    cb >= WM_USER
}

/// Whether the bar may act on the process `pid` at a sender's word. `me`: the bar's own process, which is never a
/// target. `ceiling`: the highest level an elevated bar acts on (None: the bar has normal rights). `integrity`: the
/// level of `pid`, asked for only when there is a ceiling; unknown counts as too high.
pub(crate) fn peer_ok(ceiling: Option<u32>, me: u32, pid: u32, integrity: Option<u32>) -> bool {
    pid != 0 && pid != me && ceiling.is_none_or(|top| integrity.is_some_and(|level| level <= top))
}

/// The level up to which an elevated bar acts on other processes: the desktop's normal one. That is Medium, unless
/// the whole desktop is elevated (`desktop_elevated`), where it is the bar's own level `own`. None: no ceiling of
/// the bar's own, it has normal rights.
pub(crate) fn ceiling(bar_elevated: bool, desktop_elevated: bool, own: Option<u32>) -> Option<u32> {
    bar_elevated.then(|| if desktop_elevated { own.unwrap_or(INTEGRITY_MEDIUM) } else { INTEGRITY_MEDIUM })
}

/// What kind of token a process has (TokenElevationType): 1 = the only one its user has, 2 = the elevated half of a
/// split one (a normal half exists beside it: UAC), 3 = the normal half.
fn elevation_type() -> Option<u32> {
    use windows_sys::Win32::{Security::{GetTokenInformation, TOKEN_QUERY, TokenElevationType}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    unsafe {
        let (mut token, mut kind, mut len) = (null_mut(), 0u32, 0u32);
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let ok = GetTokenInformation(token, TokenElevationType, (&raw mut kind).cast(), size_of::<u32>() as u32, &mut len) != 0;
        CloseHandle(token);
        ok.then_some(kind)
    }
}

/// The whole desktop is elevated, not just this process. Said by the process's own token, which nobody else can
/// change: the signed-in user's, elevated, and not the elevated half of a split token (`kind` 1), so that user has no
/// normal rights to fall back to (UAC is turned off, or the built-in Administrator is signed in).
pub(crate) fn whole_desktop(bar_elevated: bool, system: bool, kind: Option<u32>, user: Option<&str>, signed_in: Option<&str>) -> bool {
    bar_elevated && !system && kind == Some(1) && user.is_some() && user == signed_in
}

/// [`whole_desktop`] for this process. Read once.
pub(crate) fn desktop_elevated() -> bool {
    static IS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IS.get_or_init(|| whole_desktop(elevated(), secure::is_system(), elevation_type(), secure::user_sid().as_deref(), winrust_common::launch::session_user_sid().as_deref()))
}

/// The integrity level of the process `pid`; None when it is gone or will not say.
pub(crate) fn process_integrity(pid: u32) -> Option<u32> {
    use windows_sys::Win32::{
        Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, SID_AND_ATTRIBUTES, TOKEN_QUERY, TokenIntegrityLevel},
        System::Threading::{OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let (mut token, mut level) = (null_mut(), None);
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) != 0 {
            let (mut buf, mut len) = ([0u64; 32], 0u32); // u64: the structure starts with a pointer
            if GetTokenInformation(token, TokenIntegrityLevel, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut len) != 0 {
                let sid = (*buf.as_ptr().cast::<SID_AND_ATTRIBUTES>()).Sid;
                let n = if sid.is_null() { 0 } else { *GetSidSubAuthorityCount(sid) };
                if n > 0 {
                    level = Some(*GetSidSubAuthority(sid, n as u32 - 1));
                }
            }
            CloseHandle(token);
        }
        CloseHandle(process);
        level
    }
}

/// The bar may act on the process `pid` (see [`peer_ok`]).
pub(crate) fn process_ok(pid: u32) -> bool {
    let top = ceiling(elevated(), desktop_elevated(), secure::integrity_level());
    // the unit tests stand in for the other program with windows and blocks of their own process
    let me = if cfg!(test) { 0 } else { std::process::id() };
    peer_ok(top, me, pid, top.and_then(|_| process_integrity(pid)))
}

/// The bar may post to the window `h` on behalf of whoever named it.
pub(crate) unsafe fn window_ok(h: HWND) -> bool {
    !h.is_null() && process_ok(window_pid(h))
}

/// `len` bytes at `at` lie on this thread's stack, in a frame that called the one at `frame` (`top`: where the stack
/// begins). What Windows itself hands a window procedure by address lives there; an address from another program
/// that lies anywhere else (the heap, statics, code, another thread) is not followed.
pub(crate) fn in_callers_stack(at: usize, len: usize, frame: usize, top: usize) -> bool {
    at.is_multiple_of(align_of::<usize>()) && at > frame && at.checked_add(len).is_some_and(|end| end <= top)
}

/// [`in_callers_stack`] for the running thread; `frame`: the address of a local of the caller.
pub(crate) fn on_my_stack(at: usize, len: usize, frame: usize) -> bool {
    let (mut low, mut top) = (0usize, 0usize);
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut top) };
    low < frame && frame < top && in_callers_stack(at, len, frame, top)
}

/// How many windows can ask for attention at once: every repaint walks the list.
const FLASH_MAX: usize = 256;

/// One more window that asks for attention, if the list takes it: no window twice, no more than `max`.
pub(crate) fn flash_note<T: PartialEq>(list: &mut Vec<T>, w: T, max: usize) {
    if list.len() < max && !list.contains(&w) {
        list.push(w);
    }
}

/// HSHELL_FLASH: the window `w` wants attention. The notice can come from any program with any number in it, so only
/// a live window is noted, and those that are gone leave the list.
pub(crate) unsafe fn flash_add(w: HWND) {
    if IsWindow(w) != 0 {
        FLASH.with_borrow_mut(|f| {
            f.retain(|&x| IsWindow(x) != 0);
            flash_note(f, w, FLASH_MAX);
        });
    }
}

type Lock = unsafe extern "system" fn(HANDLE, u32) -> *mut core::ffi::c_void;
type Unlock = unsafe extern "system" fn(*mut core::ffi::c_void) -> i32;

/// Maps the block shell32 shared out of the process `pid` under the handle `h` (SHLockShared) and gives `f` its start
/// and how many bytes of it are mapped, the block's own claims aside. SHLockShared opens `pid` and copies the handle
/// with the bar's rights, so both come from the sender only as far as [`process_ok`] goes. `write`: the block must be
/// writable. None: not mapped, `f` did not run.
pub(crate) unsafe fn with_shared<R>(h: usize, pid: u32, write: bool, f: impl FnOnce(*mut u8, usize) -> R) -> Option<R> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery};
    if h == 0 || !process_ok(pid) {
        return None;
    }
    let lib = LoadLibraryW(wide(&format!(r"{}\shlwapi.dll", winrust_common::launch::system32_dir())).as_ptr());
    if lib.is_null() {
        return None;
    }
    let (lock, unlock) = (GetProcAddress(lib, c"SHLockShared".as_ptr().cast())?, GetProcAddress(lib, c"SHUnlockShared".as_ptr().cast())?);
    let (lock, unlock): (Lock, Unlock) = (std::mem::transmute(lock), std::mem::transmute(unlock));
    let p = lock(h as HANDLE, pid);
    if p.is_null() {
        return None;
    }
    let mut mbi: MEMORY_BASIC_INFORMATION = zeroed();
    let known = VirtualQuery(p, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) != 0 && mbi.State == MEM_COMMIT;
    let usable = known && if write { mbi.Protect == PAGE_READWRITE } else { matches!(mbi.Protect, PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY) };
    let avail = if usable { (mbi.BaseAddress as usize + mbi.RegionSize).saturating_sub(p as usize) } else { 0 };
    let out = (avail > 0).then(|| f(p.cast(), avail));
    unlock(p);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use winrust_common::secure::INTEGRITY_HIGH;

    #[test]
    fn an_elevated_bar_acts_only_on_normal_processes_and_never_on_itself() {
        const LOW: u32 = 0x1000;
        let (normal, uac) = (ceiling(false, false, Some(INTEGRITY_MEDIUM)), ceiling(true, false, Some(INTEGRITY_HIGH)));
        assert_eq!((normal, uac), (None, Some(INTEGRITY_MEDIUM)));
        for top in [normal, uac] {
            assert!(!peer_ok(top, 10, 10, Some(INTEGRITY_MEDIUM)), "the bar's own process");
            assert!(!peer_ok(top, 10, 0, Some(INTEGRITY_MEDIUM)), "a window that is gone");
            assert!(peer_ok(top, 10, 11, Some(INTEGRITY_MEDIUM)));
            assert!(peer_ok(top, 10, 11, Some(LOW)));
        }
        assert!(!peer_ok(uac, 10, 11, Some(INTEGRITY_HIGH)));
        assert!(!peer_ok(uac, 10, 11, Some(INTEGRITY_MEDIUM + 0x100)));
        assert!(!peer_ok(uac, 10, 11, Some(0x4000)), "a service");
        assert!(!peer_ok(uac, 10, 11, None), "a process that cannot be asked counts as too high");
        assert!(peer_ok(normal, 10, 11, None), "Windows holds a normal bar to the levels itself");
        // UAC turned off: every program of the desktop is at the bar's level, services are still above it
        let all = ceiling(true, true, Some(INTEGRITY_HIGH));
        assert!(peer_ok(all, 10, 11, Some(INTEGRITY_HIGH)) && !peer_ok(all, 10, 11, Some(0x4000)) && !peer_ok(all, 10, 10, Some(INTEGRITY_HIGH)));
        assert_eq!(ceiling(true, true, None), Some(INTEGRITY_MEDIUM), "its own level unknown: the careful one");
    }

    #[test]
    fn the_desktop_is_elevated_only_by_the_word_of_the_bars_own_token() {
        let me = Some("S-1-5-21-1-2-3-1001");
        assert!(whole_desktop(true, false, Some(1), me, me), "no split token: UAC is off");
        assert!(!whole_desktop(true, false, Some(2), me, me), "the elevated half of a split token: a normal desktop exists");
        assert!(!whole_desktop(false, false, Some(1), me, me) && !whole_desktop(false, false, Some(3), me, me));
        assert!(!whole_desktop(true, true, Some(1), me, me), "a service account is not the desktop");
        assert!(!whole_desktop(true, false, Some(1), me, Some("S-1-5-21-1-2-3-1002")), "another account's desktop");
        assert!(!whole_desktop(true, false, None, me, me) && !whole_desktop(true, false, Some(1), None, None));
        assert!(elevated() || !desktop_elevated());
    }

    #[test]
    fn a_callback_is_an_application_message() {
        for m in [0, WM_CLOSE, WM_COMMAND, WM_SYSCOMMAND, WM_KEYDOWN, WM_CHAR, WM_USER - 1] {
            assert!(!callback_ok(m), "{m:#x}");
        }
        for m in [WM_USER, WM_USER + 1, WM_APP, WM_APP + 30, 0xC123] {
            assert!(callback_ok(m), "{m:#x}");
        }
    }

    #[test]
    fn the_attention_list_takes_a_window_once_and_stays_short() {
        let mut list = vec![];
        for w in [1, 2, 2, 3, 4, 1] {
            flash_note(&mut list, w, 3);
        }
        assert_eq!(list, [1, 2, 3]);
    }

    #[test]
    fn only_an_address_in_a_calling_frame_is_followed() {
        let (frame, top) = (0x7000_1000usize, 0x7000_8000usize);
        assert!(in_callers_stack(frame + 0x40, 24, frame, top));
        assert!(in_callers_stack(top - 24, 24, frame, top));
        assert!(!in_callers_stack(top - 16, 24, frame, top), "runs past the stack's start");
        assert!(!in_callers_stack(frame, 24, frame, top), "this frame or one it called");
        assert!(!in_callers_stack(frame - 0x800, 24, frame, top));
        assert!(!in_callers_stack(0x1_4000_2000, 24, frame, top), "a static or the heap");
        assert!(!in_callers_stack(frame + 0x41, 24, frame, top), "no structure sits at an odd address");
        assert!(!in_callers_stack(usize::MAX - 7, 24, frame, top));
    }

    #[test]
    fn the_running_thread_knows_its_own_stack() {
        let here = 0usize;
        let frame = &raw const here as usize;
        assert!(!on_my_stack(frame, 8, frame));
        let heap = Box::new(0u64);
        assert!(!on_my_stack(&raw const *heap as usize, 8, frame));
        #[inline(never)]
        fn deeper(outer: usize) -> bool {
            let inner = 0usize;
            on_my_stack(outer, 8, std::hint::black_box(&raw const inner) as usize)
        }
        assert!(deeper(frame), "a local of the caller");
    }

    #[test]
    fn this_process_has_an_integrity_level_and_no_process_zero() {
        assert_eq!(process_integrity(std::process::id()), winrust_common::secure::integrity_level());
        assert!(process_integrity(0).is_none());
    }
}
