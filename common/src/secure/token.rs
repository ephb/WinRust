//! What a token says about its process: elevated or not, the integrity level, the user. Asked of the token itself,
//! never of `IsUserAnAdmin` (which only looks at a group) or of the environment.

use std::sync::OnceLock;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LocalFree},
    Security::{
        Authorization::ConvertSidToStringSidW, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, PSID, SID_AND_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        TokenIntegrityLevel, TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

/// Integrity level of a normal desktop program (`SECURITY_MANDATORY_MEDIUM_RID`).
pub const INTEGRITY_MEDIUM: u32 = 0x2000;
/// Integrity level of a program started "as administrator" (`SECURITY_MANDATORY_HIGH_RID`).
pub const INTEGRITY_HIGH: u32 = 0x3000;

/// `TokenIsElevated` of `tok`; None when Windows would not say.
pub(crate) fn token_elevation(tok: HANDLE) -> Option<bool> {
    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    let ok = unsafe { GetTokenInformation(tok, TokenElevation, (&raw mut elev).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut len) };
    (ok != 0).then_some(elev.TokenIsElevated != 0)
}

/// One SID-carrying class of token information (`TokenUser`, `TokenIntegrityLevel`): both start with a SID_AND_ATTRIBUTES.
fn with_token_sid<R>(tok: HANDLE, class: i32, f: impl FnOnce(PSID) -> Option<R>) -> Option<R> {
    let mut buf = [0u64; 32]; // u64: the structure holds a pointer
    let mut len = 0u32;
    if unsafe { GetTokenInformation(tok, class, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut len) } == 0 {
        return None;
    }
    let sid = unsafe { (*buf.as_ptr().cast::<SID_AND_ATTRIBUTES>()).Sid };
    if sid.is_null() { None } else { f(sid) }
}

/// The integrity level (a `SECURITY_MANDATORY_*_RID`) of `tok`; None when Windows would not say.
pub(crate) fn token_integrity(tok: HANDLE) -> Option<u32> {
    with_token_sid(tok, TokenIntegrityLevel, |sid| unsafe {
        let n = *GetSidSubAuthorityCount(sid);
        (n > 0).then(|| *GetSidSubAuthority(sid, n as u32 - 1))
    })
}

/// `S-1-...` text of a SID.
pub(crate) fn sid_text(sid: PSID) -> Option<String> {
    let mut p: *mut u16 = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut p) } == 0 || p.is_null() {
        return None;
    }
    let n = unsafe { (0..).take_while(|&i| *p.add(i) != 0).count() };
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
    unsafe { LocalFree(p.cast()) };
    Some(s)
}

/// The user of `tok` as `S-1-...` text.
pub(crate) fn token_user_sid(tok: HANDLE) -> Option<String> {
    with_token_sid(tok, TokenUser, sid_text)
}

fn with_own_token<R>(f: impl FnOnce(HANDLE) -> Option<R>) -> Option<R> {
    let mut tok = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) } == 0 {
        return None;
    }
    let r = f(tok);
    unsafe { CloseHandle(tok) };
    r
}

/// The rule behind [`elevated`]: a full administrator token, or High integrity and above (SYSTEM, a "basic user" token
/// made from an admin one). A token that cannot be read counts as elevated: the guarded code path is the safe one.
pub(crate) fn elevated_from(elevation: Option<bool>, integrity: Option<u32>) -> bool {
    match (elevation, integrity) {
        (Some(false), Some(level)) => level >= INTEGRITY_HIGH,
        _ => true,
    }
}

/// True when this process holds more rights than a program started from the desktop: an elevated token (UAC "Yes", UAC
/// turned off, SYSTEM) or High integrity. Read once from the process token. Use it for every security decision
/// ("may I write here by plain path", "must what I start be de-elevated"); never `IsUserAnAdmin`.
pub fn elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(|| {
        let read = with_own_token(|t| Some((token_elevation(t), token_integrity(t))));
        read.is_none_or(|(e, i)| elevated_from(e, i))
    })
}

/// This process's integrity level (`INTEGRITY_MEDIUM`, `INTEGRITY_HIGH`, 0x4000 for SYSTEM); None when it cannot be read.
pub fn integrity_level() -> Option<u32> {
    with_own_token(token_integrity)
}

/// The SID of the account this process runs as, as `S-1-...` text.
pub fn user_sid() -> Option<String> {
    static SID: OnceLock<Option<String>> = OnceLock::new();
    SID.get_or_init(|| with_own_token(token_user_sid)).clone()
}

/// This process runs as LocalSystem (a service, a SYSTEM scheduled task).
pub fn is_system() -> bool {
    user_sid().as_deref() == Some("S-1-5-18")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_readable_plain_token_counts_as_not_elevated() {
        assert!(!elevated_from(Some(false), Some(INTEGRITY_MEDIUM)));
        assert!(!elevated_from(Some(false), Some(0x1000)), "low integrity");
        assert!(elevated_from(Some(true), Some(INTEGRITY_HIGH)));
        assert!(elevated_from(Some(true), Some(INTEGRITY_MEDIUM)));
        assert!(elevated_from(Some(false), Some(INTEGRITY_HIGH)), "a restricted copy of an admin token");
        assert!(elevated_from(Some(false), Some(0x4000)), "SYSTEM");
        assert!(elevated_from(None, Some(INTEGRITY_MEDIUM)), "unreadable: the guarded path");
        assert!(elevated_from(Some(false), None));
        assert!(elevated_from(None, None));
    }

    #[test]
    fn the_own_token_is_read() {
        let level = integrity_level().expect("integrity level");
        assert!(level >= 0x1000, "{level:#x}");
        let sid = user_sid().expect("user sid");
        assert!(sid.starts_with("S-1-"), "{sid}");
        assert_eq!(is_system(), sid == "S-1-5-18");
        // the two answers agree with each other
        if level >= INTEGRITY_HIGH {
            assert!(elevated());
        }
    }
}
