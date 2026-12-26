//! One update run at a time. The lock is a file in `%ProgramFiles%\WinRust` held open without sharing: only
//! administrators can create a name in that folder, and the file's permission list lets nobody else open it. A named
//! mutex in `Global\` could be created first, and kept, by any signed-in user, and every later update then answered
//! "already running" without a word. Also a test target (std, windows-sys and the install paths only).
use std::{
    fs,
    mem::size_of,
    path::Path,
    ptr::null_mut,
};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SHARING_VIOLATION, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use winrust_common::install::home;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

const LOCK_FILE: &str = "update.lock";
/// A protected list: SYSTEM and Administrators, nothing inherited. A reader would hold the lock just by having the
/// file open.
const ADMINS_ONLY: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const windows_sys::Win32::Security::SECURITY_ATTRIBUTES, disposition: u32, flags: u32, template: HANDLE) -> HANDLE;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, revision: u32, descriptor: *mut *mut core::ffi::c_void, len: *mut u32) -> i32;
}

/// Process-wide lock so overlapping manual, scheduled and stage-2 apply runs never race on staging files or plugins.txt.
pub(crate) struct UpdateLock(HANDLE);

impl UpdateLock {
    /// Ok(None): another update run holds the lock. Err: the lock could not be taken for any other reason, which is
    /// reported and never passed off as "already running".
    pub(crate) fn acquire() -> Result<Option<Self>, String> {
        fs::create_dir_all(home()).map_err(|e| format!("{}: {e}", home().display()))?;
        Self::acquire_in(&home(), ADMINS_ONLY)
    }

    fn acquire_in(dir: &Path, sddl: &str) -> Result<Option<Self>, String> {
        use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SetKernelObjectSecurity};
        const GENERIC_READ_WRITE: u32 = 0xC000_0000;
        const WRITE_DAC: u32 = 0x0004_0000;
        const OPEN_ALWAYS: u32 = 4;
        const NORMAL_NO_LINK: u32 = 0x80 | 0x0020_0000; // FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT: a link is opened as itself
        let path = dir.join(LOCK_FILE);
        let name = wide(&path.to_string_lossy());
        unsafe {
            let mut sd: *mut core::ffi::c_void = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), 1, &mut sd, null_mut()) == 0 {
                return Err(format!("{LOCK_FILE}: {}", std::io::Error::last_os_error()));
            }
            let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
            let handle = CreateFileW(name.as_ptr(), GENERIC_READ_WRITE | WRITE_DAC, 0, &sa, OPEN_ALWAYS, NORMAL_NO_LINK, null_mut());
            let failed = std::io::Error::last_os_error();
            let r = if handle == INVALID_HANDLE_VALUE {
                if failed.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) { Ok(None) } else { Err(format!("{}: {failed}", path.display())) }
            } else {
                // a file that was already there keeps the list it had: give it ours again
                SetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, sd);
                Ok(Some(Self(handle)))
            };
            LocalFree(sd);
            r
        }
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }; // the file stays: making it anew each time would be a moment without the list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_run_is_told_the_lock_is_held_and_gets_it_once_the_first_has_ended() {
        let dir = std::env::temp_dir().join(format!("winrust-update-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // the test is not an administrator: a list for everyone, the sharing rule is what is tested
        let everyone = "D:P(A;;FA;;;WD)";
        let first = UpdateLock::acquire_in(&dir, everyone).unwrap();
        assert!(first.is_some());
        assert!(UpdateLock::acquire_in(&dir, everyone).unwrap().is_none(), "held: the second run does not get it");
        assert!(fs::File::open(dir.join(LOCK_FILE)).is_err(), "and a reader cannot open the file meanwhile");
        drop(first);
        assert!(UpdateLock::acquire_in(&dir, everyone).unwrap().is_some());
        assert!(UpdateLock::acquire_in(&dir.join("no-such-folder"), everyone).is_err(), "any other failure is an error, not 'held'");
        fs::remove_dir_all(&dir).unwrap();
    }
}
