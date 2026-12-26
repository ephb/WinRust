//! What the permission editor refuses, and the copy it keeps of a key's permissions before it changes them.
use crate::gui::*;
use std::ptr::null_mut;
use windows_sys::Win32::Security::{Authorization::*, *};
use windows_sys::Win32::System::Registry::KEY_ALL_ACCESS;

/// The key as the security functions spell it; None for a root they have no name for.
pub fn object_name(path: &str) -> Option<String> {
    let (root, sub) = path.split_once('\\').unwrap_or((path, ""));
    let root = match root.to_ascii_uppercase().as_str() {
        "HKEY_CLASSES_ROOT" => "CLASSES_ROOT",
        "HKEY_CURRENT_USER" => "CURRENT_USER",
        "HKEY_LOCAL_MACHINE" => "MACHINE",
        "HKEY_USERS" => "USERS",
        // no name of its own: it is this key of the machine
        "HKEY_CURRENT_CONFIG" => r"MACHINE\SYSTEM\CurrentControlSet\Hardware Profiles\Current",
        _ => return None,
    };
    Some(if sub.is_empty() { root.to_string() } else { format!("{root}\\{sub}") })
}

/// SYSTEM, the Administrators group and TrustedInstaller: Windows itself works through these.
pub fn system_account(sid: &str) -> bool {
    const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
    ["S-1-5-18", "S-1-5-32-544", TRUSTED_INSTALLER].iter().any(|s| sid.eq_ignore_ascii_case(s))
}

/// The change takes rights away: the account is removed, or set to less than full control.
pub fn takes_away(mode: ACCESS_MODE, mask: u32) -> bool {
    mode == REVOKE_ACCESS || (mode == SET_ACCESS && mask & KEY_ALL_ACCESS != KEY_ALL_ACCESS)
}

/// A change that is not made: a key of the machine that SYSTEM or the administrators can no longer open can stop a
/// service, a driver or the start of Windows, and there is nobody left to put it right. The user's own keys are theirs.
pub fn refused(path: &str, sid: &str, mode: ACCESS_MODE, mask: u32) -> bool {
    let own = path.split('\\').next().is_some_and(|r| r.eq_ignore_ascii_case("HKEY_CURRENT_USER"));
    !own && system_account(sid) && takes_away(mode, mask)
}

pub fn sid_text(sid: PSID) -> Option<String> {
    let mut s: *mut u16 = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut s) } == 0 || s.is_null() {
        return None;
    }
    let text = unsafe { from_w(std::slice::from_raw_parts(s, (0..).take_while(|&i| *s.add(i) != 0).count())) };
    unsafe { LocalFree(s.cast()) };
    Some(text)
}

/// Owner, group and permission list of the key in SDDL form.
fn descriptor(object: &[u16]) -> Result<String, u32> {
    const WHAT: u32 = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let e = unsafe { GetNamedSecurityInfoW(object.as_ptr(), SE_REGISTRY_KEY, WHAT, null_mut(), null_mut(), null_mut(), null_mut(), &mut sd) };
    if e != 0 {
        return Err(e);
    }
    let mut s: *mut u16 = null_mut();
    let mut len = 0u32;
    let ok = unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, SDDL_REVISION_1, WHAT, &mut s, &mut len) } != 0;
    let code = if ok { 0 } else { unsafe { GetLastError() } };
    unsafe { LocalFree(sd) };
    if !ok || s.is_null() {
        return Err(code.max(1));
    }
    let text = unsafe { from_w(std::slice::from_raw_parts(s, (0..).take_while(|&i| *s.add(i) != 0).count())) };
    unsafe { LocalFree(s.cast()) };
    Ok(text)
}

/// What the copy says: the key, then its descriptor (`Set-Acl` and `regini` take that form back).
pub fn backup_text(path: &str, sddl: &str) -> String {
    format!("{path}\r\n{sddl}\r\n")
}

/// Keeps the key's present permissions in the backup folder. Err: no copy, so the caller changes nothing.
pub fn save_descriptor(path: &str, object: &[u16]) -> Result<(), u32> {
    let sddl = descriptor(object)?;
    let io = |e: std::io::Error| e.raw_os_error().map_or(ERROR_ACCESS_DENIED, |c| c as u32);
    let dir = crate::userdata::backup_dir().map_err(io)?;
    crate::userdata::backup_write_new(&dir, &crate::userdata::backup_name("acl.txt"), backup_text(path, &sddl).as_bytes()).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::KEY_READ;

    #[test]
    fn every_root_has_its_security_name_and_an_unknown_one_none() {
        assert_eq!(object_name(r"HKEY_LOCAL_MACHINE\SOFTWARE\x").as_deref(), Some(r"MACHINE\SOFTWARE\x"));
        assert_eq!(object_name("HKEY_CURRENT_USER").as_deref(), Some("CURRENT_USER"));
        assert_eq!(object_name(r"HKEY_CLASSES_ROOT\.txt").as_deref(), Some(r"CLASSES_ROOT\.txt"));
        assert_eq!(object_name(r"HKEY_USERS\S-1-5-18").as_deref(), Some(r"USERS\S-1-5-18"));
        assert_eq!(object_name(r"HKEY_CURRENT_CONFIG\System").as_deref(), Some(r"MACHINE\SYSTEM\CurrentControlSet\Hardware Profiles\Current\System"));
        assert_eq!(object_name(r"HKEY_PERFORMANCE_DATA\x"), None);
        assert_eq!(object_name(""), None);
    }

    #[test]
    fn the_accounts_windows_runs_on_keep_their_rights_on_machine_keys() {
        let (system, admins, users) = ("S-1-5-18", "S-1-5-32-544", "S-1-5-32-545");
        let hklm = r"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\x";
        assert!(refused(hklm, system, REVOKE_ACCESS, 0));
        assert!(refused(hklm, admins, SET_ACCESS, KEY_READ));
        assert!(refused(r"HKEY_CLASSES_ROOT\x", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464", REVOKE_ACCESS, 0));
        assert!(refused(r"HKEY_USERS\.DEFAULT", system, REVOKE_ACCESS, 0));
        assert!(!refused(hklm, admins, SET_ACCESS, KEY_ALL_ACCESS), "full control is not less");
        assert!(!refused(hklm, users, REVOKE_ACCESS, 0));
        assert!(!refused(r"HKEY_CURRENT_USER\Software\x", system, REVOKE_ACCESS, 0), "the user's own key");
        assert!(!refused(hklm, "S-1-5-21-1-2-3-544", REVOKE_ACCESS, 0), "a user whose number ends alike");
    }

    #[test]
    fn the_copy_names_the_key_and_its_descriptor() {
        assert_eq!(backup_text(r"HKEY_CURRENT_USER\x", "O:BAD:(A;;KA;;;SY)"), "HKEY_CURRENT_USER\\x\r\nO:BAD:(A;;KA;;;SY)\r\n");
        // reading a descriptor changes nothing: the user's own root key always has one
        let sddl = descriptor(&w("CURRENT_USER")).unwrap();
        assert!(sddl.contains("D:"), "{sddl}");
    }
}
