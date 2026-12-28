//! Borrowing the session user's token for starting programs (see mod.rs).
//!
//! A program started from the desktop runs with the token of sihost.exe (or Explorer when it is missing), which is
//! never elevated: an elevated bar or installer must not hand admin rights to the apps it opens. With UAC turned off
//! every process of an administrator is elevated, so then there is no such token to borrow.
//! Which process counts as a donor is `donor.rs`.

use std::path::Path;
use super::donor::{open_donor, plain_user_token, session_donors};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

#[link(name = "userenv")]
unsafe extern "system" {
    fn CreateEnvironmentBlock(env: *mut *mut core::ffi::c_void, token: windows_sys::Win32::Foundation::HANDLE, inherit: i32) -> i32;
    fn DestroyEnvironmentBlock(env: *mut core::ffi::c_void) -> i32;
    fn GetUserProfileDirectoryW(token: windows_sys::Win32::Foundation::HANDLE, dir: *mut u16, len: *mut u32) -> i32;
}

/// Encodes a non-empty working directory as NUL-terminated UTF-16, or `None` so callers pass `NULL` (never `""`).
pub(super) fn cwd_wide(cwd: Option<&Path>) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let dir = cwd.filter(|p| !p.as_os_str().is_empty())?;
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide[0] == 0 {
        return None;
    }
    wide.push(0);
    Some(wide)
}

/// Profile folder of the user identified by `tok` as NUL-terminated UTF-16, or `None` if unavailable.
pub(super) fn token_profile_dir(tok: windows_sys::Win32::Foundation::HANDLE) -> Option<Vec<u16>> {
    if tok.is_null() {
        return None;
    }
    let mut len = 0u32;
    unsafe {
        GetUserProfileDirectoryW(tok, std::ptr::null_mut(), &mut len);
        if len <= 1 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        if GetUserProfileDirectoryW(tok, buf.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if end == 0 {
            return None;
        }
        buf.truncate(end);
        buf.push(0);
        Some(buf)
    }
}

fn enable_privilege(name: &str) {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LUID},
        Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut tok = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok) == 0 {
            return;
        }
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let name_w: Vec<u16> = name.encode_utf16().chain([0]).collect();
        if LookupPrivilegeValueW(std::ptr::null(), name_w.as_ptr(), &mut luid) != 0 {
            let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(tok, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
        }
        CloseHandle(tok);
    }
}

/// Starts cmdline with the token of the session's own shell host (sihost.exe, or Explorer when it is missing): the
/// token a program started from the desktop gets. Only the token of a checked donor is borrowed (see the module
/// text; with UAC turned off there is none). Needs an elevated caller. Prefers the local CreateProcessAsUserW call over
/// CreateProcessWithTokenW (which makes a Secondary Logon service RPC that adds hundreds of milliseconds on a loaded
/// machine), and passes the target user's own environment block. False when nothing was started.
pub(super) fn as_session_user(cmdline: &str, cwd: Option<&Path>) -> bool {
    use windows_sys::Win32::{
        Security::{DuplicateTokenEx, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary},
        System::Threading::{CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, CreateProcessWithTokenW, PROCESS_INFORMATION, STARTUPINFOW},
    };
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    static PRIVS: std::sync::Once = std::sync::Once::new();
    PRIVS.call_once(|| {
        enable_privilege("SeAssignPrimaryTokenPrivilege");
        enable_privilege("SeIncreaseQuotaPrivilege");
        enable_privilege("SeImpersonatePrivilege");
    });
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let leave = super::job::closed();
    let explicit_dir = cwd_wide(cwd);
    unsafe {
        for pid in session_donors() {
            let Some(donor) = open_donor(pid, TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY, plain_user_token) else { continue };
            if leave && donor.can_parent && super::job::start_under(donor.process, cmdline, true, cwd) {
                return true;
            }
            let mut prim: HANDLE = std::ptr::null_mut();
            if DuplicateTokenEx(donor.token, MAXIMUM_ALLOWED, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut prim) == 0 {
                continue;
            }
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = size_of::<STARTUPINFOW>() as u32;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let mut env: *mut core::ffi::c_void = std::ptr::null_mut();
            let has_env = CreateEnvironmentBlock(&mut env, prim, 0) != 0;
            let env_ptr = if has_env { env } else { std::ptr::null_mut() };
            let profile_dir = explicit_dir.is_none().then(|| token_profile_dir(prim)).flatten();
            let dir_ptr = explicit_dir.as_ref().or(profile_dir.as_ref()).map_or(std::ptr::null(), |d| d.as_ptr());
            let mut cmd = wide(cmdline);
            let mut ok = CreateProcessAsUserW(prim, std::ptr::null(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, CREATE_UNICODE_ENVIRONMENT, env_ptr, dir_ptr, &si, &mut pi) != 0;
            if !ok && with_token_takes(cmdline) {
                cmd = wide(cmdline);
                ok = CreateProcessWithTokenW(prim, 0, std::ptr::null(), cmd.as_mut_ptr(), CREATE_UNICODE_ENVIRONMENT, env_ptr, dir_ptr, &si, &mut pi) != 0;
            }
            if has_env {
                DestroyEnvironmentBlock(env);
            }
            CloseHandle(prim);
            if ok {
                CloseHandle(pi.hProcess);
                CloseHandle(pi.hThread);
                return true;
            }
            // Neither call took it: an administrator's token lacks the privilege the first one needs, and the second
            // one refuses a long command line. As a child of the donor the program gets the same token with no limit.
            if !leave && donor.can_parent && super::job::start_under(donor.process, cmdline, true, cwd) {
                return true;
            }
        }
        false
    }
}

/// CreateProcessWithTokenW takes a command line of at most 1024 characters with its closing NUL (a documented limit
/// of the Secondary Logon service); a longer one fails there whatever it says.
const WITH_TOKEN_MAX: usize = 1024;

pub(super) fn with_token_takes(cmdline: &str) -> bool {
    cmdline.encode_utf16().count() < WITH_TOKEN_MAX
}

/// The profile folder of the account this process runs as, as Windows records it for the account (not as the
/// environment says).
pub fn profile_dir() -> Option<std::path::PathBuf> {
    use windows_sys::Win32::{Security::TOKEN_QUERY, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| unsafe {
        let mut tok = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return None;
        }
        let dir = token_profile_dir(tok);
        CloseHandle(tok);
        dir.map(|w| std::path::PathBuf::from(String::from_utf16_lossy(&w[..w.len() - 1])))
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::{cwd_wide, token_profile_dir, with_token_takes};
    use std::path::Path;
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::TOKEN_QUERY,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    #[test]
    fn cwd_wide_returns_none_for_missing_or_empty_path() {
        assert_eq!(cwd_wide(None), None);
        assert_eq!(cwd_wide(Some(Path::new(""))), None);
        let w = cwd_wide(Some(Path::new(r"C:\Windows"))).expect("non-empty cwd");
        assert_eq!(w.last(), Some(&0));
        assert_eq!(String::from_utf16_lossy(&w[..w.len() - 1]), r"C:\Windows");
    }

    #[test]
    fn token_profile_dir_resolves_current_process_token_and_rejects_null() {
        assert_eq!(token_profile_dir(std::ptr::null_mut()), None);
        unsafe {
            let mut tok = std::ptr::null_mut();
            assert_ne!(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok), 0);
            let dir = token_profile_dir(tok).expect("current token has a profile directory");
            CloseHandle(tok);
            assert_eq!(dir.last(), Some(&0));
            let path = String::from_utf16_lossy(&dir[..dir.len() - 1]);
            assert!(!path.is_empty());
            assert!(Path::new(&path).is_dir(), "profile directory does not exist: {path}");
        }
    }

    #[test]
    fn a_long_command_line_is_not_given_to_the_call_that_cannot_take_it() {
        assert!(with_token_takes(r#""C:\Program Files\topbar\topbar.exe" --restore"#));
        assert!(with_token_takes(&"x".repeat(1023)));
        assert!(!with_token_takes(&"x".repeat(1024)));
        // counted as Windows counts: UTF-16 units, not bytes
        assert!(with_token_takes(&"\u{44F}".repeat(1023)));
        assert!(!with_token_takes(&"\u{1F600}".repeat(512)));
    }

    #[test]
    fn the_session_user_and_profile_are_found() {
        let profile = super::profile_dir().expect("profile folder");
        assert!(profile.is_absolute() && profile.is_dir(), "{}", profile.display());
        if let Some(sid) = super::super::session_user_sid() {
            assert!(sid.starts_with("S-1-"), "{sid}");
        }
    }
}
