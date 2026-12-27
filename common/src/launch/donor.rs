//! Which process an elevated caller may borrow the session user's token from (see `session.rs`).
//!
//! A process is only a donor when it is the real thing: the image is Windows' own sihost.exe or explorer.exe (any
//! program can call itself that), its token is a plain Medium-integrity one, and the token's user is the user signed in
//! to this session. Otherwise whoever starts a process with that name would choose the identity of everything an
//! elevated WinRust program opens.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

/// Processes in this session whose token a program started from the desktop gets: sihost.exe first, Explorer after it.
pub(super) fn session_donors() -> Vec<u32> {
    use windows_sys::Win32::System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        RemoteDesktop::ProcessIdToSessionId,
    };
    unsafe {
        let mut mine = 0u32;
        ProcessIdToSessionId(std::process::id(), &mut mine);
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return vec![];
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut donors: Vec<(u8, u32)> = vec![];
        let mut more = Process32FirstW(snap, &mut pe) != 0;
        while more {
            let name = String::from_utf16_lossy(&pe.szExeFile[..pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)]).to_lowercase();
            let rank = match name.as_str() {
                "sihost.exe" => Some(0),
                "explorer.exe" => Some(1),
                _ => None,
            };
            let mut s = u32::MAX;
            if let Some(r) = rank
                && ProcessIdToSessionId(pe.th32ProcessID, &mut s) != 0
                && s == mine
            {
                donors.push((r, pe.th32ProcessID));
            }
            more = Process32NextW(snap, &mut pe) != 0;
        }
        CloseHandle(snap);
        donors.sort();
        donors.into_iter().map(|(_, pid)| pid).collect()
    }
}

/// The rule for a donor's token: not elevated, exactly Medium integrity, and the user signed in to the session
/// (`session_user`; when Windows would not name one, the caller's own user `me`). Anything unreadable is refused.
pub(super) fn donor_token_ok(elevation: Option<bool>, integrity: Option<u32>, user: Option<&str>, session_user: Option<&str>, me: Option<&str>) -> bool {
    use crate::secure::{INTEGRITY_HIGH, INTEGRITY_MEDIUM};
    elevation == Some(false)
        && integrity.is_some_and(|level| (INTEGRITY_MEDIUM..INTEGRITY_HIGH).contains(&level))
        && user.is_some()
        && user == session_user.or(me)
}

/// The rule for a donor's image: Windows' own `System32\sihost.exe` or `explorer.exe` in the Windows folder.
pub(super) fn donor_image_ok(path: &str, system32: &str, windows: &str) -> bool {
    let is = |dir: &str, exe: &str| path.eq_ignore_ascii_case(&format!(r"{}\{exe}", dir.trim_end_matches('\\')));
    is(system32, "sihost.exe") || is(windows, "explorer.exe")
}

/// The full image path of an open process.
pub(super) fn image_path(process: HANDLE) -> Option<String> {
    let (mut buf, mut len) = ([0u16; 1024], 1024u32);
    (unsafe { windows_sys::Win32::System::Threading::QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) } != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

/// The open process is Windows' own sihost.exe or explorer.exe.
pub(super) fn real_shell_host(process: HANDLE) -> bool {
    image_path(process).is_some_and(|p| donor_image_ok(&p, &super::system32_dir(), &super::windows_dir()))
}

/// The SID of the user signed in to this process's session, as `S-1-...` text; None for a session without one
/// (services) or when Windows would not say. Read once.
pub fn session_user_sid() -> Option<String> {
    use windows_sys::Win32::{
        Security::LookupAccountNameW,
        System::RemoteDesktop::{ProcessIdToSessionId, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName},
    };
    static SID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SID.get_or_init(|| unsafe {
        let mut session = 0u32;
        if ProcessIdToSessionId(std::process::id(), &mut session) == 0 {
            return None;
        }
        let text = |class| {
            let (mut p, mut bytes): (*mut u16, u32) = (std::ptr::null_mut(), 0);
            if WTSQuerySessionInformationW(std::ptr::null_mut(), session, class, &mut p, &mut bytes) == 0 || p.is_null() {
                return None;
            }
            let n = (0..bytes as usize / 2).take_while(|&i| *p.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            WTSFreeMemory(p.cast());
            Some(s).filter(|s| !s.is_empty())
        };
        let user = text(WTSUserName)?;
        let account: Vec<u16> = match text(WTSDomainName) {
            Some(domain) => format!(r"{domain}\{user}"),
            None => user,
        }
        .encode_utf16()
        .chain([0])
        .collect();
        let (mut sid, mut sid_len) = ([0u64; 16], 128u32);
        let (mut domain, mut domain_len, mut kind) = ([0u16; 512], 512u32, 0i32);
        (LookupAccountNameW(std::ptr::null(), account.as_ptr(), sid.as_mut_ptr().cast(), &mut sid_len, domain.as_mut_ptr(), &mut domain_len, &mut kind) != 0)
            .then(|| crate::secure::sid_text(sid.as_mut_ptr().cast()))
            .flatten()
    })
    .clone()
}

/// A donor, checked: the open process (with the right to start a child under it when `can_parent`) and its token.
pub(super) struct Donor {
    pub(super) process: HANDLE,
    pub(super) token: HANDLE,
    pub(super) can_parent: bool,
}

impl Drop for Donor {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.token);
            CloseHandle(self.process);
        }
    }
}

/// Opens the process `pid` and its token with `token_access` when it is Windows' own shell host; `wanted` then judges
/// the token (elevation, integrity, user SID). The checks are made on the handles that are returned, so a process id
/// that was reused meanwhile cannot slip through.
pub(super) fn open_donor(pid: u32, token_access: u32, wanted: impl FnOnce(Option<bool>, Option<u32>, Option<&str>) -> bool) -> Option<Donor> {
    use windows_sys::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_CREATE_PROCESS, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut can_parent = true;
        let mut process = OpenProcess(PROCESS_CREATE_PROCESS | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            can_parent = false;
            process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        }
        if process.is_null() {
            return None;
        }
        let mut token = std::ptr::null_mut();
        if !real_shell_host(process) || OpenProcessToken(process, token_access, &mut token) == 0 {
            CloseHandle(process);
            return None;
        }
        let donor = Donor { process, token, can_parent };
        let user = crate::secure::token_user_sid(token);
        wanted(crate::secure::token_elevation(token), crate::secure::token_integrity(token), user.as_deref()).then_some(donor)
    }
}

pub(super) fn plain_user_token(elevation: Option<bool>, integrity: Option<u32>, user: Option<&str>) -> bool {
    donor_token_ok(elevation, integrity, user, session_user_sid().as_deref(), crate::secure::user_sid().as_deref())
}

/// True when this session has a non-elevated token to borrow (the real sihost.exe or Explorer, running as the
/// signed-in user at Medium integrity). With UAC turned off every process of an administrator is elevated, these
/// included, so there is none to borrow.
pub fn has_session_user_token() -> bool {
    use windows_sys::Win32::Security::TOKEN_QUERY;
    session_donors().into_iter().any(|pid| open_donor(pid, TOKEN_QUERY, plain_user_token).is_some())
}

/// The session's own shell host runs elevated as the very account this process runs as: UAC is turned off, or the
/// built-in Administrator is signed in. There is nothing lower to drop to then, and nothing gained by the desktop
/// user either: what this process starts with its own token has the rights everything on that desktop already has.
pub(super) fn shell_is_elevated_as_me() -> bool {
    use windows_sys::Win32::Security::TOKEN_QUERY;
    let me = crate::secure::user_sid();
    me.is_some() && session_donors().into_iter().any(|pid| open_donor(pid, TOKEN_QUERY, |elevation, _, user| elevation == Some(true) && user == me.as_deref()).is_some())
}

#[cfg(test)]
mod tests {
    use super::{donor_image_ok, donor_token_ok};

    #[test]
    fn only_the_signed_in_users_plain_token_is_borrowed() {
        let (me, other) = (Some("S-1-5-21-1-2-3-1001"), Some("S-1-5-21-1-2-3-1002"));
        assert!(donor_token_ok(Some(false), Some(0x2000), me, me, me));
        assert!(donor_token_ok(Some(false), Some(0x2100), me, me, other), "Medium Plus; the caller is another administrator");
        assert!(donor_token_ok(Some(false), Some(0x2000), me, None, me), "no session user known: the caller's own");
        assert!(!donor_token_ok(Some(true), Some(0x3000), me, me, me), "elevated: UAC is off");
        assert!(!donor_token_ok(None, Some(0x2000), me, me, me), "elevation unknown");
        assert!(!donor_token_ok(Some(false), Some(0x1000), me, me, me), "a low-integrity copy");
        assert!(!donor_token_ok(Some(false), Some(0x3000), me, me, me), "a High-integrity restricted token");
        assert!(!donor_token_ok(Some(false), None, me, me, me));
        assert!(!donor_token_ok(Some(false), Some(0x2000), other, me, other), "started under another account");
        assert!(!donor_token_ok(Some(false), Some(0x2000), other, None, me));
        assert!(!donor_token_ok(Some(false), Some(0x2000), None, None, None), "user unknown");
    }

    #[test]
    fn only_windows_own_shell_hosts_are_donors() {
        let ok = |p: &str| donor_image_ok(p, r"C:\Windows\System32", r"C:\Windows");
        assert!(ok(r"C:\Windows\System32\sihost.exe"));
        assert!(ok(r"c:\windows\SYSTEM32\SIHOST.EXE"));
        assert!(ok(r"C:\Windows\explorer.exe"));
        assert!(donor_image_ok(r"D:\Win\explorer.exe", r"D:\Win\System32\", r"D:\Win\"));
        for fake in [r"C:\Users\me\AppData\Local\Temp\sihost.exe", r"C:\Windows\sihost.exe", r"C:\Windows\System32\explorer.exe", r"C:\Windows\SysWOW64\explorer.exe", "sihost.exe", "", r"C:\Windows\System32\sihost.exe.exe"] {
            assert!(!ok(fake), "{fake}");
        }
    }
}
