//! What privileged code needs to stay safe next to files a normal user controls.
//!
//! An elevated or SYSTEM process that writes `folder\name` by path can be pointed elsewhere: whoever may write to
//! `folder` can swap it, or `name`, for a junction, a symbolic link or a hard link, and the privileged write, truncation
//! or deletion lands on a file of their choice. Checking the path first does not help, since the swap can happen
//! after the check. The operations here open each path component through the handle of its parent with "do not follow
//! a link", look at what the handle really is, and then read, write, rename and delete through handles only.
//!
//! - [`elevated`], [`integrity_level`], [`is_system`], [`user_sid`]: what the process token says.
//! - [`Dir`]: an open directory; the building block.
//! - [`read`], [`write`], [`write_new`], [`append`], [`remove_file`], [`remove_dir_all`], [`create_dir_all`]: the same
//!   for a whole path, every folder from the drive's root down checked. For privileged code in a user-writable tree.
//! - [`user_write`], [`user_write_atomic`], [`user_append`], [`user_remove_file`], [`user_create_dir_all`]: for code
//!   shared by elevated and normal programs that touches the user's own profile: link-safe when the process is
//!   elevated, the plain call otherwise (a normal process crosses no boundary, and may live in a redirected profile).
//! - [`MachineDir`]: a folder under `%ProgramData%` with an owner and permissions of our choosing.
//! - [`read_admin_owned`], [`admin_owned`]: a file that privileged code obeys must be an administrator's.
//! - [`system_dlls_only`]: no DLL from the program's own folder.

mod acl;
mod dir;
mod raw;
mod nt;
mod ntpath;
mod shared;
mod token;

pub use acl::{admin_owned, read_admin_owned};
pub use dir::Dir;
pub use raw::Entry;
pub use nt::Info;
pub use shared::MachineDir;
pub use token::{INTEGRITY_HIGH, INTEGRITY_MEDIUM, elevated, integrity_level, is_system, user_sid};
pub(crate) use token::{sid_text, token_elevation, token_integrity, token_user_sid};

use std::{io, path::Path};

/// True for the error the operations of this module return when they met a link (a reparse point or a second hard
/// link) where a plain file or folder had to be: nothing was written, and retrying by plain path would be the bug.
pub fn is_link_refusal(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<nt::LinkRefused>())
}

/// From here on a DLL this process loads by bare name (`LoadLibrary("x.dll")`, a delay-loaded import, what a
/// graphics or shell library pulls in later) is searched in System32 only, not in the program's own folder or the
/// current one first. Call it at the very start of `main` of a program that may run elevated or from a folder a user
/// can write to. It does not cover the DLLs in the exe's own import table, which Windows loads before `main`. False
/// when Windows refused.
pub fn system_dlls_only() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) != 0 }
}

/// 24 random hex digits: part of a temporary file name nobody can guess in advance.
pub fn random_hex() -> String {
    nt::random_hex::<12>()
}

/// The directory of `path` (made when `create`) and the file name in it.
fn parent_of(path: &Path, create: bool) -> io::Result<(Dir, &std::ffi::OsStr)> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(nt::invalid("path has no file name")) };
    Ok((Dir::open_nolinks(dir, create)?, name))
}

/// Makes the directory `path` and its missing parents; fails when a folder on the way is a link.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    Dir::open_nolinks(path, true).map(drop)
}

/// The whole file at `path`, at most `max` bytes; refused when the file or a folder on the way is a link.
pub fn read(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let (dir, name) = parent_of(path, false)?;
    dir.read(name, max)
}

/// Replaces the file at `path` with `bytes` in one step (see [`Dir::write`]), making missing folders. No folder on the
/// way may be a link; a link in the file's own place is replaced, not followed.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (dir, name) = parent_of(path, true)?;
    dir.write(name, bytes)
}

/// Creates the file at `path`; `AlreadyExists` when anything has that name.
pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (dir, name) = parent_of(path, true)?;
    dir.write_new(name, bytes)
}

/// Adds `bytes` to the file at `path` (see [`Dir::append`]), making missing folders.
pub fn append(path: &Path, bytes: &[u8], restart_above: u64) -> io::Result<()> {
    let (dir, name) = parent_of(path, true)?;
    dir.append(name, bytes, restart_above)
}

/// Deletes the file at `path`; a link there is deleted itself. No folder on the way may be a link.
pub fn remove_file(path: &Path) -> io::Result<()> {
    let (dir, name) = parent_of(path, false)?;
    dir.remove_file(name)
}

/// Deletes `path` with everything below it, never crossing a link (see [`Dir::remove_tree`]).
pub fn remove_dir_all(path: &Path) -> io::Result<()> {
    let (dir, name) = parent_of(path, false)?;
    dir.remove_tree(name)
}

/// `std::fs::create_dir_all` for a folder in the user's profile; link-safe when this process is elevated.
pub fn user_create_dir_all(path: &Path) -> io::Result<()> {
    if elevated() { create_dir_all(path) } else { std::fs::create_dir_all(path) }
}

/// `std::fs::write` for a file in the user's profile, making missing folders; link-safe (and in one step) when this
/// process is elevated.
pub fn user_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if elevated() {
        return write(path, bytes);
    }
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, bytes)
}

/// Replaces a file in the user's profile in one step, making missing folders; link-safe when this process is elevated.
/// This is `style::write_atomic_bytes`, under the name that says what it guards.
pub fn user_write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::style::write_atomic_bytes(path, bytes)
}

/// Adds to a log in the user's profile, starting it anew once it is longer than `restart_above`; link-safe when this
/// process is elevated.
pub fn user_append(path: &Path, bytes: &[u8], restart_above: u64) -> io::Result<()> {
    use std::io::Write;
    if elevated() {
        return append(path, bytes, restart_above);
    }
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let anew = path.metadata().is_ok_and(|m| m.len() > restart_above);
    std::fs::OpenOptions::new().create(true).write(true).append(!anew).truncate(anew).open(path)?.write_all(bytes)
}

/// `std::fs::remove_file` for a file in the user's profile; link-safe when this process is elevated.
pub fn user_remove_file(path: &Path) -> io::Result<()> {
    if elevated() { remove_file(path) } else { std::fs::remove_file(path) }
}

#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod tests;
