//! The last net: no shell at all. WinRust's own shell (rs-shell with the rust-explorer desktop) looks after its parts,
//! and Windows is told not to bring Explorer back (`AutoRestartShell` = 0). When all of them end at once, nothing
//! of that is left to start anything: the screen stays black with a mouse pointer. This watchdog is still there. When
//! this user has no shell process in this session for a while (no rs-shell, no rust-explorer, no explorer.exe), it
//! starts the real Windows Explorer, by its full path and with the user's own rights, and the bar if that is gone too.
//! Not in a loop: each further try waits longer, and after `WAITS.len()` tries in a row it is left alone until a shell
//! has been running again for a while.
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    UI::WindowsAndMessaging::GetShellWindow,
};

/// Looks (one every 5 s) without a shell before each try: 10 s, then a minute, then five.
const WAITS: [u32; 3] = [2, 12, 60];
/// Looks with a shell (~1 min) after which the tries start over.
const STABLE: u32 = 12;
const SHELLS: [&str; 3] = ["rs-shell.exe", "rust-explorer.exe", "explorer.exe"];

#[derive(Default)]
pub(crate) struct ShellGuard {
    empty: u32,
    tries: usize,
    stable: u32,
}

impl ShellGuard {
    /// One look: true when Explorer is to be started now.
    pub(crate) fn step(&mut self, shell_running: bool) -> bool {
        if shell_running {
            self.empty = 0;
            self.stable += 1;
            if self.stable >= STABLE {
                self.tries = 0;
            }
            return false;
        }
        self.stable = 0;
        self.empty += 1;
        let due = WAITS.get(self.tries).is_some_and(|&wait| self.empty >= wait);
        if due {
            self.empty = 0;
            self.tries += 1;
        }
        due
    }
}

/// The user a process runs as, as the bytes of its TOKEN_USER (the SID follows the header). None when it will not say.
unsafe fn user_of(process: HANDLE) -> Option<Vec<u64>> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut buf = vec![0u64; 16]; // 128 bytes, aligned for the pointer inside: a SID is 68 at most
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) != 0;
        CloseHandle(token);
        ok.then_some(buf)
    }
}

unsafe fn same_user(a: &[u64], b: &[u64]) -> bool {
    unsafe { EqualSid((*a.as_ptr().cast::<TOKEN_USER>()).User.Sid, (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid) != 0 }
}

/// Whether a shell of this user runs in this session. The shell's own window says so at once; without one the
/// processes are looked through. Only this session's count, and not one that runs as somebody else; a process that
/// will not say whose it is counts as a shell, so that nothing is started on a guess.
pub(crate) fn shell_running() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }
    unsafe {
        if !GetShellWindow().is_null() {
            return true;
        }
        let (mut here, me) = (0u32, user_of(GetCurrentProcess()));
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut here) == 0 {
            return true; // this session is not known: nothing can be said, nothing is started
        }
        winrust_common::proc::list().into_iter().filter(|(_, name)| SHELLS.iter().any(|s| name.eq_ignore_ascii_case(s))).any(|(pid, _)| {
            let mut session = 0u32;
            if ProcessIdToSessionId(pid, &mut session) == 0 || session != here {
                return false;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return true;
            }
            let theirs = user_of(process);
            CloseHandle(process);
            match (&me, &theirs) {
                (Some(me), Some(theirs)) => same_user(me, theirs),
                _ => true,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_is_started_after_a_while_without_a_shell_and_not_in_a_loop() {
        let mut g = ShellGuard::default();
        assert!(!g.step(true) && !g.step(false), "one look without a shell is a shell that restarts");
        assert!(g.step(false), "two looks: about ten seconds");
        // it did not help: the next tries wait longer, and after the last one nothing is started any more
        let later: Vec<u32> = (1..=2000).filter(|_| g.step(false)).collect();
        assert_eq!(later, [WAITS[1], WAITS[1] + WAITS[2]]);
    }

    #[test]
    fn a_shell_that_stays_gives_the_tries_back() {
        let mut g = ShellGuard::default();
        for _ in 0..2000 {
            g.step(false);
        }
        assert_eq!(g.tries, WAITS.len());
        for _ in 0..STABLE - 1 {
            assert!(!g.step(true));
        }
        assert_eq!(g.tries, WAITS.len(), "a shell that just came is not yet one that stays");
        g.step(true);
        assert!(!g.step(false) && g.step(false));
    }

    #[test]
    fn a_shell_that_comes_back_in_between_starts_the_wait_anew() {
        let mut g = ShellGuard::default();
        assert!(!g.step(false) && !g.step(true) && !g.step(false));
        assert!(g.step(false));
    }

    #[test]
    fn this_process_and_itself_are_the_same_user() {
        unsafe {
            let me = user_of(GetCurrentProcess()).expect("own token");
            assert!(same_user(&me, &user_of(GetCurrentProcess()).unwrap()));
        }
    }
}
