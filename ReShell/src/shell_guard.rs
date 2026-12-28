//! The last net: no shell at all. WinRust's own shell (rs-shell with the rust-explorer desktop) looks after its parts,
//! and Windows is told not to bring Explorer back (`AutoRestartShell` = 0). When all of them end at once, nothing
//! of that is left to start anything: the screen stays black with a mouse pointer. This watchdog is still there. When
//! this user has no shell process in this session for a while (no rs-shell, no rust-explorer, no explorer.exe), it
//! starts the real Windows Explorer, by its full path and with the user's own rights, and the bar if that is gone too.
//! Where rs-shell is this user's registered shell (Winlogon's `Shell` value), an Explorer started so would only open a
//! folder window: there the first try starts rs-shell, which brings its desktop and the bar, and Explorer is the next.
//! Not in a loop: each further try waits longer, and after `WAITS.len()` tries in a row it is left alone until a shell
//! has been running again for a while.
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
};

/// Looks (one every 5 s) without a shell before each try: 10 s, then a minute, then five.
const WAITS: [u32; 3] = [2, 12, 60];
/// Looks with a shell (~1 min) after which the tries start over.
const STABLE: u32 = 12;
const SHELLS: [&str; 3] = ["rs-shell.exe", "rust-explorer.exe", "explorer.exe"];

/// A program that is a shell for this purpose, by its file name.
fn is_shell(name: &str) -> bool {
    SHELLS.iter().any(|shell| name.eq_ignore_ascii_case(shell))
}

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

    /// After a `step` that said yes: this is the first try since a shell last stayed.
    pub(crate) fn first_try(&self) -> bool {
        self.tries == 1
    }
}

/// Whether a Winlogon `Shell` value starts rs-shell: the program it names (quoted or not, arguments or not) is a
/// file called `rs-shell.exe`.
pub(crate) fn names_rs_shell(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    let program = match value.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or(""),
        // unquoted, as `rs-shell --enable` writes it: up to the first `.exe` that ends a word
        None => value.match_indices(".exe").map(|(at, _)| at + 4).find(|&end| value[end..].starts_with([' ', '\t']) || end == value.len()).map_or(value.as_str(), |end| &value[..end]),
    };
    program.rsplit(['\\', '/']).next() == Some("rs-shell.exe")
}

/// rs-shell.exe when it is the shell Windows starts for this user (the user's own `Shell` value, else the machine's):
/// the installed copy under Program Files, else the one next to this program. Never the path the value itself holds.
pub(crate) fn registered_rs_shell() -> Option<std::path::PathBuf> {
    const WINLOGON: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let value = |root: &str| winrust_common::reg::get_text(&format!(r"{root}\{WINLOGON}"), "Shell").filter(|v| !v.trim().is_empty());
    if !names_rs_shell(&value("HKCU").or_else(|| value("HKLM"))?) {
        return None;
    }
    let installed = std::path::PathBuf::from(winrust_common::launch::program_files_dir()).join(r"rust-explorer\rs-shell.exe");
    let beside = std::env::current_exe().ok().map(|exe| exe.with_file_name("rs-shell.exe"));
    [Some(installed), beside].into_iter().flatten().find(|exe| exe.is_absolute() && exe.is_file())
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
        // Windows 10 keeps a shell window of its own (ShellAppRuntime) when every real shell is gone: only a shell
        // program's window answers the question without a look at the processes
        let (window, mut owner) = (GetShellWindow(), 0u32);
        if !window.is_null() && GetWindowThreadProcessId(window, &mut owner) != 0 && winrust_common::proc::exe_name(owner).is_some_and(|name| is_shell(&name)) {
            return true;
        }
        let (mut here, me) = (0u32, user_of(GetCurrentProcess()));
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut here) == 0 {
            return true; // this session is not known: nothing can be said, nothing is started
        }
        winrust_common::proc::list().into_iter().filter(|(_, name)| is_shell(name)).any(|(pid, _)| {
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
    fn only_the_first_try_is_for_the_registered_shell() {
        let mut g = ShellGuard::default();
        let firsts: Vec<bool> = (0..2000).filter_map(|_| g.step(false).then(|| g.first_try())).collect();
        assert_eq!(firsts, [true, false, false]);
        (0..STABLE).for_each(|_| { g.step(true); });
        assert!(!g.step(false) && g.step(false) && g.first_try(), "again after a shell that stayed");
    }

    #[test]
    fn the_shell_value_names_rs_shell_by_its_program() {
        for yes in [r"C:\Program Files\rust-explorer\rs-shell.exe", r#""C:\Program Files\rust-explorer\rs-shell.exe""#, r#""C:\Program Files\rust-explorer\RS-Shell.exe" --x"#, "rs-shell.exe", r" D:/tools/rs-shell.exe  ", r"C:\t\rs-shell.exe --flag explorer.exe"] {
            assert!(names_rs_shell(yes), "{yes}");
        }
        for no in ["", "explorer.exe", r"C:\Windows\explorer.exe", r"C:\rs-shell\explorer.exe", r#""C:\Windows\explorer.exe" C:\rs-shell.exe"#, r"C:\t\not-rs-shell.exe", r"C:\t\rs-shell.exe.bak", "rs-shell", r"cmd.exe /c C:\t\rs-shell.exe"] {
            assert!(!names_rs_shell(no), "{no}");
        }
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
