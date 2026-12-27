//! The running programs that count as "the autostart entry is already running": those of this user in this session.
//! A service of the same file name in session 0 (a tool that has both a service and a per-user part), or a program of
//! another user who is signed in too, says nothing about whether this user's entry was started.
use std::ptr;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{RemoteDesktop::ProcessIdToSessionId, Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION}},
};

/// The account of a token: the bytes of its TOKEN_USER, with the SID they point into. On the heap: the pointer in
/// them must stay right when this value moves.
struct User(Box<[u64; 16]>);

impl User {
    fn of(token: HANDLE) -> Option<User> {
        let mut u = User(Box::new([0; 16]));
        let mut len = 0;
        (unsafe { GetTokenInformation(token, TokenUser, u.0.as_mut_ptr().cast(), size_of_val(&*u.0) as u32, &mut len) } != 0).then_some(u)
    }

    fn same(&self, other: &User) -> bool {
        let sid = |u: &User| unsafe { (*u.0.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        unsafe { EqualSid(sid(self), sid(other)) != 0 }
    }
}

fn user_of(process: HANDLE) -> Option<User> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 { return None; }
    let u = User::of(token);
    unsafe { CloseHandle(token) };
    u
}

/// Whether a process counts. Its session must be known and be ours. Its user must be ours where Windows tells it;
/// where it does not (a program of this session that runs with more rights than we have), it counts: to start a
/// second copy of the user's own elevated program would be the worse mistake.
pub(crate) fn counts(session: Option<u32>, own_session: u32, same_user: Option<bool>) -> bool {
    session == Some(own_session) && same_user != Some(false)
}

/// `(pid, exe name)` of the running programs of this user in this session.
pub(crate) fn list() -> Vec<(u32, String)> {
    let mut own_session = 0;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut own_session) } == 0 { return winrust_common::proc::list(); }
    let me = user_of(unsafe { GetCurrentProcess() });
    winrust_common::proc::list().into_iter().filter(|&(pid, _)| {
        let mut session = 0;
        let session = (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session);
        if session != Some(own_session) { return false; } // most processes: not opened at all
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        let user = if process.is_null() { None } else { user_of(process) };
        if !process.is_null() { unsafe { CloseHandle(process) }; }
        counts(session, own_session, user.zip(me.as_ref()).map(|(u, me)| u.same(me)))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_users_programs_in_this_session_count() {
        assert!(counts(Some(2), 2, Some(true)));
        assert!(!counts(Some(0), 2, Some(true)), "a service of the same name in session 0");
        assert!(!counts(Some(3), 2, Some(true)), "the same user signed in a second time");
        assert!(!counts(Some(2), 2, Some(false)), "another user's program on this desktop");
        assert!(!counts(None, 2, Some(true)), "a process Windows tells nothing about");
        assert!(counts(Some(2), 2, None), "this session, user not told: taken as running");
    }

    #[test]
    fn this_process_is_among_its_own() {
        let me = std::process::id();
        assert!(list().iter().any(|&(pid, _)| pid == me));
        // and every one listed is in the session of this process
        let mut own = 0;
        unsafe { ProcessIdToSessionId(me, &mut own) };
        assert!(list().iter().all(|&(pid, _)| { let mut s = u32::MAX; unsafe { ProcessIdToSessionId(pid, &mut s) == 0 || s == own } }));
    }
}
