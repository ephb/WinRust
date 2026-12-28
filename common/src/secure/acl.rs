//! Owners and permissions of files, read and set through the open handle (no path is resolved again, and nothing is
//! propagated into a tree behind the caller's back).

use super::{Dir, nt::{self, Handle}, raw::read_all, token::sid_text};
use std::{ffi::c_void, io, path::Path};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        ACCESS_ALLOWED_ACE, ACL, Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, DACL_SECURITY_INFORMATION, GetAce, GetKernelObjectSecurity,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID, SetKernelObjectSecurity,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
};

/// NT SERVICE\TrustedInstaller, the owner of what Windows itself installs.
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// A security descriptor made from SDDL text, freed when dropped.
pub(crate) struct Sd(*mut c_void);

impl Sd {
    pub(crate) fn ptr(&self) -> *const c_void {
        self.0
    }
}

impl Drop for Sd {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// A folder: what is made in it later inherits its entries.
    Dir,
    /// A file only administrators and SYSTEM may change.
    File,
    /// A file every local user may also rewrite (but not delete, rename or re-permission).
    SharedFile,
}

/// The SDDL of a protected (nothing inherited from above) permission list: SYSTEM and Administrators full control;
/// Users read when `users_read`, read and write for a shared file. With `owner` the owner becomes Administrators.
///
/// "Write" for a shared file is its bytes only (`SHARED_WRITE`): not its attributes or extended attributes, which no
/// settings program touches and which Windows asks for before it gives a file a second name (a hard link).
pub(crate) fn sddl(kind: Kind, users_read: bool, owner: bool) -> String {
    let inherit = if kind == Kind::Dir { "OICI" } else { "" };
    let users = match kind {
        Kind::SharedFile => format!("(A;;{SHARED_WRITE:#x};;;BU)"),
        Kind::Dir if users_read => format!("(A;{inherit};0x1200a9;;;BU)"),         // FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
        Kind::File if users_read => "(A;;0x120089;;;BU)".to_string(),              // FILE_GENERIC_READ
        _ => String::new(),
    };
    format!("{}D:P(A;{inherit};FA;;;SY)(A;{inherit};FA;;;BA){users}", if owner { "O:BA" } else { "" })
}

/// FILE_GENERIC_READ with FILE_WRITE_DATA and FILE_APPEND_DATA.
const SHARED_WRITE: u32 = 0x120089 | 0x2 | 0x4;

#[cfg(test)]
pub(crate) fn descriptor(kind: Kind, users_read: bool, owner: bool) -> io::Result<Sd> {
    descriptor_with(kind, users_read, owner, "")
}

/// [`descriptor`] with more entries in SDDL form after the fixed ones (the tests run as a normal user, who needs one).
pub(crate) fn descriptor_with(kind: Kind, users_read: bool, owner: bool, more: &str) -> io::Result<Sd> {
    from_sddl(&(sddl(kind, users_read, owner) + more))
}

fn from_sddl(text: &str) -> io::Result<Sd> {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let mut sd = std::ptr::null_mut();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut sd, std::ptr::null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Sd(sd))
}

/// Puts the permission list of `sd` (and with `owner` its owner) on the open file. The handle needs WRITE_DAC, and
/// WRITE_OWNER for the owner.
pub(crate) fn apply(h: &Handle, sd: &Sd, owner: bool) -> io::Result<()> {
    let what = DACL_SECURITY_INFORMATION | if owner { OWNER_SECURITY_INFORMATION } else { 0 };
    if unsafe { SetKernelObjectSecurity(h.0, what, sd.0) } != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Runs `f` on the owner SID of the open file (the handle needs READ_CONTROL).
fn with_owner<R>(h: &Handle, f: impl FnOnce(PSID) -> R) -> io::Result<R> {
    let mut buf = [0u64; 64];
    let mut need = 0u32;
    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted = 0;
    let ok = unsafe {
        GetKernelObjectSecurity(h.0, OWNER_SECURITY_INFORMATION, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut need) != 0
            && GetSecurityDescriptorOwner(buf.as_mut_ptr().cast(), &mut owner, &mut defaulted) != 0
    };
    if !ok {
        return Err(io::Error::last_os_error());
    }
    if owner.is_null() { Err(io::Error::other("no owner")) } else { Ok(f(owner)) }
}

/// Administrators, SYSTEM or TrustedInstaller.
fn sid_trusted(sid: PSID) -> bool {
    let well_known = unsafe { IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0 || IsWellKnownSid(sid, WinLocalSystemSid) != 0 };
    well_known || sid_text(sid).as_deref() == Some(TRUSTED_INSTALLER)
}

/// The open file belongs to Administrators, SYSTEM or TrustedInstaller: no normal user made it or can re-permission it.
pub(crate) fn owner_trusted(h: &Handle) -> io::Result<bool> {
    with_owner(h, sid_trusted)
}

/// Every right that changes a folder or what is in it: add a file or a folder, write extended attributes, delete a
/// child, write attributes (enough to turn an empty folder into a link), DELETE, WRITE_DAC, WRITE_OWNER, and the
/// generic rights that stand for them (GENERIC_WRITE, GENERIC_ALL, MAXIMUM_ALLOWED).
const CHANGING: u32 = 0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000 | 0x4000_0000 | 0x1000_0000 | 0x0200_0000;

/// The permission list of the descriptor `sd` lets nobody but Administrators, SYSTEM and TrustedInstaller change the
/// folder: it is protected (takes nothing from the folder above), and no entry gives anybody else one of the
/// `CHANGING` rights, for the folder itself or for what is made in it later. A missing list (which allows
/// everything) or an entry of a kind this does not know counts as open.
fn dacl_closed(sd: *const c_void) -> bool {
    const PROTECTED: u16 = 0x1000; // SE_DACL_PROTECTED
    let (mut control, mut revision, mut present, mut defaulted) = (0u16, 0u32, 0, 0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    unsafe {
        if GetSecurityDescriptorControl(sd.cast_mut(), &mut control, &mut revision) == 0 || control & PROTECTED == 0 {
            return false;
        }
        if GetSecurityDescriptorDacl(sd.cast_mut(), &mut present, &mut dacl, &mut defaulted) == 0 || present == 0 || dacl.is_null() {
            return false;
        }
        (0..(*dacl).AceCount as u32).all(|i| {
            let mut ace: *mut c_void = std::ptr::null_mut();
            if GetAce(dacl, i, &mut ace) == 0 || ace.is_null() {
                return false;
            }
            let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
            match (*allowed).Header.AceType {
                // ACCESS_ALLOWED_ACE_TYPE
                0 => (*allowed).Mask & CHANGING == 0 || sid_trusted((&raw mut (*allowed).SidStart).cast()),
                // ACCESS_DENIED_ACE_TYPE only takes rights away
                1 => true,
                _ => false,
            }
        })
    }
}

/// [`dacl_closed`] for the open file (the handle needs READ_CONTROL). An unreadable or oversized list counts as open.
pub(crate) fn closed_to_users(h: &Handle) -> bool {
    let mut buf = [0u64; 512];
    let mut need = 0u32;
    unsafe { GetKernelObjectSecurity(h.0, DACL_SECURITY_INFORMATION, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut need) != 0 && dacl_closed(buf.as_ptr().cast()) }
}

/// The file `rel` below the trusted folder `root` (see [`Dir::open_trusted`]), opened without following a link.
fn open_checked(root: &Path, rel: &Path) -> io::Result<(Handle, nt::Info)> {
    let name = rel.file_name().ok_or_else(|| nt::invalid("no file name"))?;
    let top = Dir::open_trusted(root)?;
    let dir = match rel.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(p) => top.descend(p, false)?,
        None => top,
    };
    let (h, info, _) = dir.file(&nt::wide(name), nt::READ | nt::READ_CONTROL, nt::OPEN, std::ptr::null())?;
    Ok((h, info))
}

/// The text of a switch or settings file that privileged code acts on: `rel` below the trusted folder `root`, read
/// only when it is a plain file (no link, one name), at most `max` bytes long and owned by Administrators or SYSTEM.
/// The owner is checked on the handle the bytes are read from. None otherwise: a file any user could have made must
/// not steer an elevated process.
pub fn read_admin_owned(root: &Path, rel: &Path, max: u64) -> Option<Vec<u8>> {
    let (h, info) = open_checked(root, rel).ok()?;
    if !owner_trusted(&h).unwrap_or(false) {
        return None;
    }
    read_all(&h, info.size, max).ok()
}

/// [`read_admin_owned`] for a file whose presence alone is the switch.
pub fn admin_owned(root: &Path, rel: &Path) -> bool {
    open_checked(root, rel).is_ok_and(|(h, _)| owner_trusted(&h).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_grant_what_they_say() {
        assert_eq!(sddl(Kind::Dir, true, true), "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)");
        assert_eq!(sddl(Kind::Dir, false, false), "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        assert_eq!(sddl(Kind::File, true, false), "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x120089;;;BU)");
        assert_eq!(sddl(Kind::File, false, true), "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)");
        // a shared file is writable by users whether or not the folder lets them read the rest
        assert_eq!(sddl(Kind::SharedFile, false, false), "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x12008f;;;BU)");
        // ... and neither the attributes (0x100) nor the extended attributes (0x10) of a shared file are the users' to write
        assert_eq!(SHARED_WRITE & 0x110, 0);
        // none of the user entries carries delete (0x10000), WRITE_DAC (0x40000) or WRITE_OWNER (0x80000)
        for mask in [SHARED_WRITE, 0x1200a9, 0x120089] {
            assert_eq!(mask & 0x000D_0000, 0);
        }
        for kind in [Kind::Dir, Kind::File, Kind::SharedFile] {
            assert!(descriptor(kind, true, true).is_ok(), "{kind:?}");
            assert!(descriptor(kind, false, false).is_ok(), "{kind:?}");
        }
    }

    #[test]
    fn a_folder_counts_as_closed_only_when_no_user_can_change_it() {
        let closed = |text: &str| dacl_closed(from_sddl(text).unwrap().ptr());
        // what hardening leaves, with and without read access for users
        assert!(closed(&sddl(Kind::Dir, true, true)));
        assert!(closed(&sddl(Kind::Dir, false, false)));
        assert!(closed(&format!("D:P(A;OICI;FA;;;SY)(A;OICI;0x1200a9;;;BU)(A;;FA;;;{TRUSTED_INSTALLER})")));
        assert!(closed("D:P(D;;FA;;;WD)(A;OICI;FA;;;BA)"), "an entry that only takes away");
        // the same entries, but more may come from the folder above
        assert!(!closed("D:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), "not protected");
        assert!(!closed("D:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)"));
        // what %ProgramData% hands down: users may create files and folders (and write attributes)
        assert!(!closed("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)(A;CI;0x116;;;BU)"));
        assert!(!closed("D:P(A;OICI;FA;;;BA)(A;OICIIO;GA;;;CO)"), "whoever creates something in it");
        for right in ["0x2", "0x4", "0x10", "0x40", "0x100", "SD", "WD", "WO", "GW", "GA", "FA", "0x2000000"] {
            assert!(!closed(&format!("D:P(A;OICI;FA;;;BA)(A;;{right};;;BU)")), "{right}");
            assert!(!closed(&format!("D:P(A;OICI;FA;;;BA)(A;OICIIO;{right};;;AU)")), "{right}, for what is made later");
        }
        assert!(!closed("D:P(A;OICI;FA;;;BA)(A;;FA;;;WD)"), "everyone");
        assert!(!closed("O:BA"), "no list at all");
        assert!(!closed("D:P(A;OICI;FA;;;BA)(XA;;FA;;;BU;(TRUE))"), "a kind of entry that is not understood");
    }
}
