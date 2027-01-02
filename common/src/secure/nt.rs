//! The NT calls under the link-safe file operations (see `mod.rs`): one path component opened relative to the handle
//! of its parent, never following a link, and what is done to a file through its handle afterwards.

use std::{ffi::c_void, io, path::Path, ptr::null};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, RtlNtStatusToDosError},
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle, SetFileInformationByHandle},
};

// access rights
pub(crate) const LIST: u32 = 0x0001; // FILE_LIST_DIRECTORY / FILE_READ_DATA
pub(crate) const READ: u32 = 0x0001;
pub(crate) const WRITE: u32 = 0x0002; // FILE_WRITE_DATA
pub(crate) const TRAVERSE: u32 = 0x0020;
pub(crate) const READ_ATTRIBUTES: u32 = 0x0080;
pub(crate) const DELETE: u32 = 0x0001_0000;
pub(crate) const READ_CONTROL: u32 = 0x0002_0000;
pub(crate) const WRITE_DAC: u32 = 0x0004_0000;
pub(crate) const WRITE_OWNER: u32 = 0x0008_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
// create dispositions
pub(crate) const OPEN: u32 = 1; // FILE_OPEN: must exist
pub(crate) const CREATE: u32 = 2; // FILE_CREATE: must not exist
pub(crate) const OPEN_IF: u32 = 3; // FILE_OPEN_IF: either
// create options
pub(crate) const DIRECTORY: u32 = 0x0001; // FILE_DIRECTORY_FILE
pub(crate) const NOT_DIRECTORY: u32 = 0x0040; // FILE_NON_DIRECTORY_FILE
const SYNCHRONOUS: u32 = 0x0020; // FILE_SYNCHRONOUS_IO_NONALERT
const BACKUP_INTENT: u32 = 0x4000; // FILE_OPEN_FOR_BACKUP_INTENT: a directory can be opened for deletion
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SHARE_ALL: u32 = 7;
const CASE_INSENSITIVE: u32 = 0x40; // OBJ_CASE_INSENSITIVE
const CREATED: usize = 2; // FILE_CREATED in IO_STATUS_BLOCK.Information

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum: u16,
    buffer: *const u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root: HANDLE,
    name: *const UnicodeString,
    attributes: u32,
    security: *const c_void,
    qos: *const c_void,
}

#[repr(C)]
struct IoStatusBlock {
    status: usize,
    information: usize,
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtCreateFile(handle: *mut HANDLE, access: u32, attributes: *const ObjectAttributes, status: *mut IoStatusBlock, size: *const i64, file_attributes: u32, share: u32, disposition: u32, options: u32, ea: *const c_void, ea_len: u32) -> i32;
    fn NtSetInformationFile(handle: HANDLE, status: *mut IoStatusBlock, info: *const c_void, len: u32, class: i32) -> i32;
}

#[link(name = "advapi32", kind = "raw-dylib")]
unsafe extern "system" {
    /// RtlGenRandom.
    fn SystemFunction036(buffer: *mut u8, len: u32) -> u8;
}

/// A file or directory handle, closed when dropped.
pub(crate) struct Handle(pub(crate) HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a kernel handle is usable from any thread
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

/// The error every operation here returns instead of following a link. Ask [`super::is_link_refusal`].
#[derive(Debug)]
pub(crate) struct LinkRefused(pub(crate) &'static str);

impl std::fmt::Display for LinkRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "refused: {}", self.0)
    }
}

impl std::error::Error for LinkRefused {}

pub(crate) fn refused(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, LinkRefused(what))
}

pub(crate) fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what)
}

/// What a handle says about its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    /// How many names the file has: over 1 means a hard link exists.
    pub links: u32,
    pub size: u64,
    /// Last write, in 100 ns units since 1601 (a FILETIME).
    pub modified: u64,
    /// Creation, in 100 ns units since 1601.
    pub created: u64,
}

impl Info {
    pub fn is_dir(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }
    /// A symbolic link, a junction or any other reparse point.
    pub fn is_link(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
}

pub(crate) fn info(h: &Handle) -> io::Result<Info> {
    let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(h.0, &mut i) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ft = |t: windows_sys::Win32::Foundation::FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    Ok(Info { attributes: i.dwFileAttributes, links: i.nNumberOfLinks, size: (i.nFileSizeHigh as u64) << 32 | i.nFileSizeLow as u64, modified: ft(i.ftLastWriteTime), created: ft(i.ftCreationTime) })
}

/// Opens or creates `name`. With a `parent` the name is one component looked up in that directory and a link is opened
/// as the link itself, never followed; without one `name` is a complete NT path that is followed as written (a trusted
/// root). `security` is the descriptor a newly created file gets, or null for the inherited one. Returns the handle and
/// whether the file was created by this call.
pub(crate) fn open(parent: Option<&Handle>, name: &[u16], access: u32, disposition: u32, options: u32, security: *const c_void) -> io::Result<(Handle, bool)> {
    if parent.is_some() && !component_ok(name) {
        return Err(invalid("not a plain file name"));
    }
    let bytes = u16::try_from(name.len() * 2).map_err(|_| invalid("name too long"))?;
    let text = UnicodeString { length: bytes, maximum: bytes, buffer: name.as_ptr() };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root: parent.map_or(std::ptr::null_mut(), |p| p.0),
        name: &text,
        attributes: CASE_INSENSITIVE,
        security,
        qos: null(),
    };
    let follow = if parent.is_some() { OPEN_REPARSE_POINT } else { 0 };
    let mut handle: HANDLE = std::ptr::null_mut();
    let mut status = IoStatusBlock { status: 0, information: 0 };
    let r = unsafe { NtCreateFile(&mut handle, access | SYNCHRONIZE | READ_ATTRIBUTES, &attributes, &mut status, null(), 0x80, SHARE_ALL, disposition, options | SYNCHRONOUS | BACKUP_INTENT | follow, null(), 0) };
    if r < 0 {
        return Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(r) } as i32));
    }
    Ok((Handle(handle), status.information == CREATED))
}

/// A name that is exactly one path component and means the same to NT and to Win32: no separator, no stream (`:`), no
/// wildcard, not `.` or `..`, no trailing dot or space (Win32 drops those, NT keeps them).
pub(crate) fn component_ok(name: &[u16]) -> bool {
    let bad = |c: &u16| *c < 0x20 || b"\\/:*?\"<>|".iter().any(|&b| b as u16 == *c);
    !name.is_empty() && name.len() <= 255 && !name.iter().any(bad) && !matches!(name.last(), Some(0x20 | 0x2E))
}

pub(crate) fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().collect()
}

/// The NT directory drive letters are looked up in. An elevated or SYSTEM process asks the machine's own table: the
/// usual `\??\` looks at the names of the caller's logon session first, where a drive letter can be redefined without
/// any rights. (A drive mapped or substituted for one session only is then not found, and the operation fails.)
pub(crate) fn device_root() -> &'static str {
    if super::elevated() { GLOBAL_DEVICES } else { SESSION_DEVICES }
}

pub(crate) const GLOBAL_DEVICES: &str = r"\GLOBAL??\";
pub(crate) const SESSION_DEVICES: &str = r"\??\";

/// An absolute path as the NT name of its volume root (`\??\C:\`, `\??\UNC\server\share\`) and the components below it.
/// A relative path, a device path, `.` or `..` and names that are not plain components are refused.
pub(crate) fn split(path: &Path) -> io::Result<(Vec<u16>, Vec<Vec<u16>>)> {
    split_under(path, device_root())
}

pub(crate) fn split_under(path: &Path, devices: &str) -> io::Result<(Vec<u16>, Vec<Vec<u16>>)> {
    let w = wide(path.as_os_str());
    let sep = |c: u16| c == b'\\' as u16 || c == b'/' as u16;
    let is = |i: usize, ch: u8| w.get(i).is_some_and(|&c| c == ch as u16);
    // \\?\C:\x and \\?\UNC\server\share\x are the same places as C:\x and \\server\share\x
    let (mut rest, mut unc) = (&w[..], false);
    if w.len() >= 4 && sep(w[0]) && sep(w[1]) && is(2, b'?') && sep(w[3]) {
        rest = &w[4..];
        if rest.len() >= 4 && String::from_utf16_lossy(&rest[..3]).eq_ignore_ascii_case("UNC") && sep(rest[3]) {
            (rest, unc) = (&rest[4..], true);
        }
    } else if w.len() >= 2 && sep(w[0]) && sep(w[1]) {
        (rest, unc) = (&w[2..], true);
    }
    let mut parts = rest.split(|&c| sep(c)).filter(|p| !p.is_empty());
    let mut root: Vec<u16> = devices.encode_utf16().collect();
    if unc {
        let (server, share) = (parts.next().ok_or_else(|| invalid("no server"))?, parts.next().ok_or_else(|| invalid("no share"))?);
        if !component_ok(server) || !component_ok(share) {
            return Err(invalid("not a share"));
        }
        root.extend("UNC\\".encode_utf16());
        root.extend(server);
        root.push(b'\\' as u16);
        root.extend(share);
    } else {
        let drive = parts.next().ok_or_else(|| invalid("not an absolute path"))?;
        let letter = drive.len() == 2 && drive[1] == b':' as u16 && u8::try_from(drive[0]).is_ok_and(|c| c.is_ascii_alphabetic());
        if !letter || !rest.get(2).is_some_and(|&c| sep(c)) {
            return Err(invalid("not an absolute path"));
        }
        root.extend(drive);
    }
    root.push(b'\\' as u16);
    let parts: Vec<Vec<u16>> = parts.map(<[u16]>::to_vec).collect();
    if parts.iter().any(|p| !component_ok(p)) {
        return Err(invalid("not a plain path"));
    }
    Ok((root, parts))
}

/// Marks the open file for deletion: it goes when the handle closes. A link opened as itself is removed, not its target.
pub(crate) fn delete(h: &Handle) -> io::Result<()> {
    // FILE_DISPOSITION_INFO_EX: DELETE | POSIX_SEMANTICS | IGNORE_READONLY_ATTRIBUTE (Windows 10 1809 and later)
    let flags: u32 = 0x1 | 0x2 | 0x10;
    if unsafe { SetFileInformationByHandle(h.0, 21, (&raw const flags).cast(), 4) } != 0 {
        return Ok(());
    }
    let plain: u8 = 1; // FILE_DISPOSITION_INFO
    if unsafe { SetFileInformationByHandle(h.0, 4, (&raw const plain).cast(), 1) } != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Renames the open file to `name` in the directory it is in. The handle needs DELETE. Done with the NT call: given
/// a bare name and no root directory it renames in place, where Win32's SetFileInformationByHandle would resolve the
/// name against the current directory of the process and move the file there.
pub(crate) fn rename(h: &Handle, name: &[u16], replace: bool) -> io::Result<()> {
    if !component_ok(name) {
        return Err(invalid("not a plain file name"));
    }
    // FILE_RENAME_INFORMATION: flags (or the old BOOLEAN) first, then the root directory handle (none), the name length
    // in bytes, the name
    let (len_at, name_at) = (2 * size_of::<usize>(), 2 * size_of::<usize>() + 4);
    let mut buf = vec![0u64; (name_at + name.len() * 2).div_ceil(8) + 1];
    let p = buf.as_mut_ptr().cast::<u8>();
    let call = |class: i32, flags: u32| unsafe {
        p.cast::<u32>().write(flags);
        p.add(len_at).cast::<u32>().write(name.len() as u32 * 2);
        std::ptr::copy_nonoverlapping(name.as_ptr(), p.add(name_at).cast::<u16>(), name.len());
        let mut status = IoStatusBlock { status: 0, information: 0 };
        NtSetInformationFile(h.0, &mut status, p.cast(), (name_at + name.len() * 2 + 4) as u32, class)
    };
    // FileRenameInformationEx (65) with POSIX semantics replaces a file a reader still has open; a system or file
    // system without it takes FileRenameInformation (10)
    let mut r = call(65, if replace { 0x1 | 0x2 } else { 0 });
    if r < 0 {
        r = call(10, replace as u32);
    }
    if r < 0 { Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(r) } as i32)) } else { Ok(()) }
}

/// Sets the end of the file (`FileEndOfFileInfo`).
pub(crate) fn set_len(h: &Handle, len: u64) -> io::Result<()> {
    let end = len as i64;
    if unsafe { SetFileInformationByHandle(h.0, 6, (&raw const end).cast(), 8) } != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Hex text of `N` random bytes, for a temporary name nobody can plant in advance.
pub(crate) fn random_hex<const N: usize>() -> String {
    let mut b = [0u8; N];
    if unsafe { SystemFunction036(b.as_mut_ptr(), N as u32) } == 0 {
        // never seen to fail; a clock and the process id still give a name that CREATE refuses to reuse
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()) ^ (std::process::id() as u128) << 64;
        b.iter_mut().zip(t.to_le_bytes().iter().cycle()).for_each(|(o, s)| *o = *s);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn a_component_is_one_plain_name() {
        for ok in ["a", "style.txt", ".style.txt.1f.tmp", "My Folder", "ünï"] {
            assert!(component_ok(&w(ok)), "{ok}");
        }
        for bad in ["", ".", "..", r"a\b", "a/b", "a:b", "file.txt:stream", "a*", "a?", "a.", "a ", "a\0b", "a\nb", "\"a\"", "a|b", "<a>"] {
            assert!(!component_ok(&w(bad)), "{bad:?}");
        }
        assert!(!component_ok(&w(&"x".repeat(256))));
    }

    #[test]
    fn a_path_is_split_at_its_volume_root() {
        let s = |p: &str| split_under(Path::new(p), SESSION_DEVICES).map(|(r, c)| (String::from_utf16_lossy(&r), c.iter().map(|x| String::from_utf16_lossy(x)).collect::<Vec<_>>()));
        assert_eq!(s(r"C:\ProgramData\WinRust\lang.txt").unwrap(), (r"\??\C:\".into(), vec!["ProgramData".to_string(), "WinRust".into(), "lang.txt".into()]));
        assert_eq!(s(r"c:/Users//me\").unwrap(), (r"\??\c:\".into(), vec!["Users".to_string(), "me".into()]));
        assert_eq!(s(r"D:\").unwrap(), (r"\??\D:\".into(), vec![]));
        assert_eq!(s(r"\\?\C:\a").unwrap(), (r"\??\C:\".into(), vec!["a".to_string()]));
        assert_eq!(s(r"\\srv\share\a\b").unwrap(), (r"\??\UNC\srv\share\".into(), vec!["a".to_string(), "b".into()]));
        assert_eq!(s(r"\\?\UNC\srv\share\a").unwrap(), (r"\??\UNC\srv\share\".into(), vec!["a".to_string()]));
        assert_eq!(String::from_utf16_lossy(&split_under(Path::new(r"C:\a"), GLOBAL_DEVICES).unwrap().0), r"\GLOBAL??\C:\");
        for bad in ["", "a", r"a\b", r"\a", "C:", "C:a", r"C:\a\..\b", r"C:\a\.\b", r"C:\a:b", r"\\srv", r"\\.\pipe\x", r"\\?\GLOBALROOT\Device\x", r"CC:\a", r"C:\a\b.txt:s"] {
            assert!(s(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_machines_own_drive_table_opens_a_local_folder() {
        // what an elevated process uses; any process may look a drive up there
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let (mut name, parts) = split_under(&dir, GLOBAL_DEVICES).unwrap();
        name.extend(parts.join(&(b'\\' as u16)));
        let (h, created) = open(None, &name, LIST | TRAVERSE, OPEN, DIRECTORY, null()).unwrap();
        assert!(!created && info(&h).unwrap().is_dir());
    }

    #[test]
    fn random_names_differ() {
        let (a, b) = (random_hex::<8>(), random_hex::<8>());
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
    }
}
