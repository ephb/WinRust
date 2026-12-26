//! [`Dir`]: an open directory whose files are reached by name through its handle, never through a link.

use super::nt::{self, Handle, Info, invalid, refused, wide};
use std::{ffi::OsStr, io, path::Path, ptr::null};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_NO_MORE_FILES},
    Storage::FileSystem::{FILE_END, GetFileInformationByHandleEx, ReadFile, SetFilePointerEx, WriteFile},
};

/// How deep [`Dir::remove_tree`] and the shared-folder repair go before they give up.
pub(crate) const MAX_DEPTH: usize = 64;
const DIR_ACCESS: u32 = nt::LIST | nt::TRAVERSE;

/// One name in a directory, as the directory lists it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: std::ffi::OsString,
    /// `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    pub size: u64,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.attributes & 0x10 != 0
    }
    /// A symbolic link, a junction or any other reparse point.
    pub fn is_link(&self) -> bool {
        self.attributes & 0x400 != 0
    }
}

/// An open directory. Every operation takes one plain file name (no `\`, `/`, `:` or `..`) and works on exactly that
/// entry of this directory: a symbolic link, junction or other reparse point under that name is refused (or, for the
/// removing calls, removed as the link it is), and an existing file with a second hard link is refused for writing.
/// Nothing is looked up by path again after the directory was opened, so swapping a folder for a link meanwhile
/// changes nothing. Use it from elevated or SYSTEM code for anything inside a tree a normal user can write to.
pub struct Dir {
    pub(crate) h: Handle,
}

impl Dir {
    /// Opens a directory that is trusted as written: one only administrators can change, such as `%ProgramData%`
    /// itself or `%ProgramFiles%`. The path is followed as Windows resolves it; everything below is then link-checked.
    pub fn open_trusted(path: &Path) -> io::Result<Dir> {
        let (mut name, parts) = nt::split(path)?;
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                name.push(b'\\' as u16);
            }
            name.extend(p);
        }
        Ok(Dir { h: open_dir(None, &name, nt::OPEN)? })
    }

    /// Opens (with `create`: makes) the directory at an absolute path that is not trusted, such as one under the
    /// user's profile or `%TEMP%`: every folder from the drive's root down is opened through its parent's handle and
    /// refused when it is a link.
    pub fn open_nolinks(path: &Path, create: bool) -> io::Result<Dir> {
        let (root, parts) = nt::split(path)?;
        parts.iter().try_fold(Dir { h: open_dir(None, &root, nt::OPEN)? }, |d, p| d.dir_wide(p, create))
    }

    fn dir_wide(&self, name: &[u16], create: bool) -> io::Result<Dir> {
        let h = open_dir(Some(&self.h), name, if create { nt::OPEN_IF } else { nt::OPEN })?;
        // a junction is a directory too: the handle is the junction itself, and nothing below it is ours
        if nt::info(&h)?.is_link() {
            return Err(refused("a folder in the path is a link"));
        }
        Ok(Dir { h })
    }

    /// The subdirectory `name` (with `create`: made when missing). A junction or symbolic link is refused.
    pub fn dir(&self, name: impl AsRef<OsStr>, create: bool) -> io::Result<Dir> {
        self.dir_wide(&wide(name.as_ref()), create)
    }

    /// [`Dir::dir`] over several components of a relative path.
    pub fn descend(&self, rel: &Path, create: bool) -> io::Result<Dir> {
        let mut parts = rel.components().map(|c| match c {
            std::path::Component::Normal(n) => Ok(wide(n)),
            _ => Err(invalid("not a plain relative path")),
        });
        let first = self.dir_wide(&parts.next().ok_or_else(|| invalid("empty path"))??, create)?;
        parts.try_fold(first, |d, p| d.dir_wide(&p?, create))
    }

    /// Opens the file `name` itself and checks it by handle: not a link, not a directory, and when it existed before,
    /// with no second name. Returns the handle, what it says, and whether this call created the file.
    pub(crate) fn file(&self, name: &[u16], access: u32, disposition: u32, security: *const std::ffi::c_void) -> io::Result<(Handle, Info, bool)> {
        let (h, created) = nt::open(Some(&self.h), name, access, disposition, nt::NOT_DIRECTORY, security)?;
        let info = nt::info(&h)?;
        if info.is_link() {
            return Err(refused("the file is a link"));
        }
        if info.is_dir() {
            return Err(invalid("a folder, not a file"));
        }
        if !created && info.links > 1 {
            return Err(refused("the file has a hard link"));
        }
        Ok((h, info, created))
    }

    /// What the entry `name` is (a link is described as itself); `NotFound` when there is none.
    pub fn info(&self, name: impl AsRef<OsStr>) -> io::Result<Info> {
        nt::info(&nt::open(Some(&self.h), &wide(name.as_ref()), 0, nt::OPEN, 0, null())?.0)
    }

    /// The whole file `name`, refused when it is a link or longer than `max` bytes (a file another user may write is
    /// not to be trusted for its size either).
    pub fn read(&self, name: impl AsRef<OsStr>, max: u64) -> io::Result<Vec<u8>> {
        let (h, info, _) = self.file(&wide(name.as_ref()), nt::READ, nt::OPEN, null())?;
        read_all(&h, info.size, max)
    }

    /// Creates the file `name` with `bytes`; fails with `AlreadyExists` when anything (a link included) has that name.
    pub fn write_new(&self, name: impl AsRef<OsStr>, bytes: &[u8]) -> io::Result<()> {
        self.write_new_with(&wide(name.as_ref()), bytes, null())
    }

    pub(crate) fn write_new_with(&self, name: &[u16], bytes: &[u8], security: *const std::ffi::c_void) -> io::Result<()> {
        let (h, ..) = self.file(name, nt::WRITE | nt::DELETE, nt::CREATE, security)?;
        write_all(&h, bytes).inspect_err(|_| { let _ = nt::delete(&h); })
    }

    /// Replaces the file `name` with `bytes` in one step: written to a new file with a random name in this directory,
    /// which is then renamed over `name` through its handle. A reader sees the old or the new text, never half; a link
    /// under `name` is replaced, not followed. The new file has this directory's inherited permissions.
    pub fn write(&self, name: impl AsRef<OsStr>, bytes: &[u8]) -> io::Result<()> {
        self.write_wide(&wide(name.as_ref()), bytes)
    }

    fn write_wide(&self, name: &[u16], bytes: &[u8]) -> io::Result<()> {
        if !nt::component_ok(name) {
            return Err(invalid("not a plain file name"));
        }
        let tmp: Vec<u16> = format!(".{}.tmp", nt::random_hex::<12>()).encode_utf16().collect();
        let (h, ..) = self.file(&tmp, nt::WRITE | nt::DELETE, nt::CREATE, null())?;
        write_all(&h, bytes).and_then(|()| nt::rename(&h, name, true)).inspect_err(|_| { let _ = nt::delete(&h); })
    }

    /// Writes `bytes` into the file `name`, keeping the file itself and with it its owner and permissions (a shared
    /// settings file that normal users were granted write access to). The existing file is checked by handle (no
    /// link, one name) and overwritten in place; a missing one is created as [`Dir::write`] does.
    pub fn write_in_place(&self, name: impl AsRef<OsStr>, bytes: &[u8]) -> io::Result<()> {
        let name = wide(name.as_ref());
        match self.file(&name, nt::WRITE, nt::OPEN, null()) {
            Ok((h, ..)) => write_all(&h, bytes).and_then(|()| nt::set_len(&h, bytes.len() as u64)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.write_wide(&name, bytes),
            Err(e) => Err(e),
        }
    }

    /// Adds `bytes` to the end of the file `name`, creating it when missing; a file already longer than
    /// `restart_above` bytes is emptied first (a log that must not grow for ever).
    pub fn append(&self, name: impl AsRef<OsStr>, bytes: &[u8], restart_above: u64) -> io::Result<()> {
        let (h, info, _) = self.file(&wide(name.as_ref()), nt::WRITE, nt::OPEN_IF, null())?;
        if info.size > restart_above {
            nt::set_len(&h, 0)?;
        } else if unsafe { SetFilePointerEx(h.0, 0, std::ptr::null_mut(), FILE_END) } == 0 {
            return Err(io::Error::last_os_error());
        }
        write_all(&h, bytes)
    }

    /// Deletes the file `name`. A symbolic link under that name is deleted itself; its target is never touched.
    pub fn remove_file(&self, name: impl AsRef<OsStr>) -> io::Result<()> {
        nt::delete(&nt::open(Some(&self.h), &wide(name.as_ref()), nt::DELETE, nt::OPEN, nt::NOT_DIRECTORY, null())?.0)
    }

    /// Deletes the file `name` when `wanted` says so of what its handle reports; the check and the deletion are done on
    /// the same open file. A link or a folder is left alone. Returns what was deleted.
    pub fn remove_file_if(&self, name: impl AsRef<OsStr>, wanted: impl FnOnce(&Info) -> bool) -> io::Result<Option<Info>> {
        let (h, _) = nt::open(Some(&self.h), &wide(name.as_ref()), nt::DELETE, nt::OPEN, nt::NOT_DIRECTORY, null())?;
        let info = nt::info(&h)?;
        if info.is_link() || info.is_dir() || !wanted(&info) {
            return Ok(None);
        }
        nt::delete(&h).map(|()| Some(info))
    }

    /// Deletes the subdirectory `name` when it is a real, empty directory and `wanted` agrees.
    pub fn remove_empty_dir_if(&self, name: impl AsRef<OsStr>, wanted: impl FnOnce(&Info) -> bool) -> io::Result<bool> {
        let (h, _) = nt::open(Some(&self.h), &wide(name.as_ref()), nt::DELETE, nt::OPEN, nt::DIRECTORY, null())?;
        let info = nt::info(&h)?;
        if info.is_link() || !wanted(&info) {
            return Ok(false);
        }
        nt::delete(&h).map(|()| true)
    }

    /// Deletes the entry `name` with everything below it. It never crosses a link: a junction or symbolic link, at
    /// `name` or anywhere below, is removed as the link it is and what it points to stays untouched.
    pub fn remove_tree(&self, name: impl AsRef<OsStr>) -> io::Result<()> {
        self.remove_tree_at(&wide(name.as_ref()), 0)
    }

    pub(crate) fn remove_tree_at(&self, name: &[u16], depth: usize) -> io::Result<()> {
        let (h, _) = nt::open(Some(&self.h), name, nt::DELETE, nt::OPEN, 0, null())?;
        let info = nt::info(&h)?;
        if !info.is_dir() || info.is_link() {
            return nt::delete(&h); // a file, or a link as the link it is
        }
        drop(h);
        // listing needs its own handle; what that handle opened is checked again, whatever the first one saw
        let (h, _) = nt::open(Some(&self.h), name, nt::DELETE | DIR_ACCESS, nt::OPEN, nt::DIRECTORY, null())?;
        let sub = Dir { h };
        if !nt::info(&sub.h)?.is_link() {
            sub.clear(depth + 1)?;
        }
        nt::delete(&sub.h)
    }

    /// Empties this directory (see [`Dir::remove_tree`]); the directory itself stays.
    pub(crate) fn clear(&self, depth: usize) -> io::Result<()> {
        if depth > MAX_DEPTH {
            return Err(invalid("folders nested too deep"));
        }
        self.entries()?.iter().try_for_each(|e| self.remove_tree_at(&wide(&e.name), depth))
    }

    /// The names in this directory (without `.` and `..`), read through the handle.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        use std::os::windows::ffi::OsStringExt;
        let mut out = vec![];
        let mut buf = vec![0u64; 8192]; // u64: FILE_FULL_DIR_INFO is 8-byte aligned
        let mut class = 15; // FileFullDirectoryRestartInfo, then FileFullDirectoryInfo for the rest
        loop {
            if unsafe { GetFileInformationByHandleEx(self.h.0, class, buf.as_mut_ptr().cast(), size_of_val(&buf[..]) as u32) } == 0 {
                let e = io::Error::last_os_error();
                return if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) { Ok(out) } else { Err(e) };
            }
            class = 14;
            let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), size_of_val(&buf[..])) };
            let u32_at = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            let mut at = 0usize;
            loop {
                // next entry offset 0, end of file 40, attributes 56, name length in bytes 60, name 68
                let (Some(next), Some(attributes), Some(len)) = (u32_at(at), u32_at(at + 56), u32_at(at + 60)) else { return Err(invalid("directory listing")) };
                let size = bytes.get(at + 40..at + 48).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
                let Some(raw) = bytes.get(at + 68..at + 68 + len as usize) else { return Err(invalid("directory listing")) };
                let name: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if name != [b'.' as u16] && name != [b'.' as u16; 2] {
                    out.push(Entry { name: std::ffi::OsString::from_wide(&name), attributes, size });
                }
                if next == 0 { break; }
                at += next as usize;
            }
        }
    }
}

/// A directory handle for listing and for opening what is in it; where listing is denied, for the latter alone.
fn open_dir(parent: Option<&Handle>, name: &[u16], disposition: u32) -> io::Result<Handle> {
    match nt::open(parent, name, DIR_ACCESS, disposition, nt::DIRECTORY, null()) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && !super::is_link_refusal(&e) => nt::open(parent, name, nt::TRAVERSE, disposition, nt::DIRECTORY, null()),
        r => r,
    }
    .map(|(h, _)| h)
}

/// The `size` bytes of the open file, refused when that is more than `max`.
pub(crate) fn read_all(h: &Handle, size: u64, max: u64) -> io::Result<Vec<u8>> {
    if size > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    let mut out = vec![0u8; size as usize];
    let mut at = 0;
    while at < out.len() {
        let mut got = 0u32;
        if unsafe { ReadFile(h.0, out[at..].as_mut_ptr(), (out.len() - at).min(1 << 30) as u32, &mut got, std::ptr::null_mut()) } == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) { break; }
            return Err(e);
        }
        if got == 0 { break; }
        at += got as usize;
    }
    out.truncate(at);
    Ok(out)
}

pub(crate) fn write_all(h: &Handle, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let mut done = 0u32;
        if unsafe { WriteFile(h.0, bytes.as_ptr(), bytes.len().min(1 << 30) as u32, &mut done, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if done == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[done as usize..];
    }
    Ok(())
}
