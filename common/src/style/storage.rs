//! Shared %ProgramData%\WinRust file paths, link-safe reads and writes there, and atomic writes elsewhere.
//!
//! The folder is the whole machine's: the installer (and any elevated WinRust program before its first write) makes
//! it an administrators' folder that users can read (`harden_data_dir`). The look and bar settings in `SHARED_FILES`
//! are the exception on purpose: every local user may rewrite those files, so that the unelevated settings programs
//! work. That makes their text untrusted input for every reader, elevated ones included: it is read with a size
//! limit, never through a link, and only ever parsed into bounded values (numbers, colours, names of a set length).
//!
//! A user can also keep such a file open, lock it, or give it a second name elsewhere. None of that may cost the other
//! users their settings: an open here never waits for another handle, and a second name is refused only where
//! following it would cross a boundary, in an elevated process whose folder is not the hardened one.
use crate::secure::{Dir, MachineDir};
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

/// Every file under %ProgramData%\WinRust that normal users may rewrite (not create, delete or rename): the shared look
/// and bar settings. Nothing else in that folder is writable without administrator rights. Add a name here only for a
/// setting that unelevated programs must change, and never for a file whose content privileged code acts on.
pub const SHARED_FILES: &[&str] = &[
    "style.txt", "colors.txt", "side.txt", "autohide.txt", "bar-size.txt", "icon-size.txt",
    "bar-opacity.txt", "align-left.txt", "start-left.txt", "floating.txt", "themes.txt",
    "lang.txt", "glass.txt", "dock-apps.txt", "oxid-welcome.txt", "icons.txt",
    "windows-looks.txt", "tray-all.txt", "alttab-monitor.txt", "ui-font.txt", "corners.txt",
    "dock-seen.txt",
];

/// No shared settings file is anywhere near this long; a longer one is not read.
const MAX_SHARED: u64 = 1 << 20;

/// %ProgramData%\WinRust, where shared look and bar settings live.
pub fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(crate::launch::program_data_dir()).join("WinRust"))
}

/// %ProgramData%\WinRust\`name`.
pub fn data_file(name: &str) -> Option<PathBuf> {
    data_dir().map(|d| d.join(name))
}

/// Makes %ProgramData%\WinRust an administrators' folder (see `secure::MachineDir::harden`): owner Administrators,
/// a protected permission list (SYSTEM and Administrators full control, Users read), no links or foreign files inside,
/// and every `SHARED_FILES` entry present and writable by Users. A folder somebody else created is replaced. Needs an
/// elevated caller. The installer calls it on install and update; elevated code that writes there is routed through
/// it by this module.
pub fn harden_data_dir() -> io::Result<()> {
    let parent = PathBuf::from(crate::launch::program_data_dir());
    MachineDir { parent: &parent, name: "WinRust", users_read: true, user_writable: SHARED_FILES }.harden()?;
    HARDENED.store(true, Relaxed);
    Ok(())
}

/// %ProgramData%\WinRust is in the state `harden_data_dir` leaves: a real folder that belongs to administrators and
/// that no normal user can create, delete or rename anything in (see `secure::MachineDir::trusted`). The text of the
/// `SHARED_FILES` in it is still any user's to write.
pub fn data_dir_trusted() -> bool {
    let parent = PathBuf::from(crate::launch::program_data_dir());
    MachineDir { parent: &parent, name: "WinRust", users_read: true, user_writable: SHARED_FILES }.trusted()
}

static HARDENED: AtomicBool = AtomicBool::new(false);

/// Before an elevated or SYSTEM process writes into the shared folder, the folder is made safe; when that fails the
/// write does not happen. A normal process changes nothing here.
fn prepared(dir: &Path) -> io::Result<()> {
    if !HARDENED.load(Relaxed) && crate::secure::elevated() && data_dir().as_deref() == Some(dir) {
        harden_data_dir()?;
    }
    Ok(())
}

/// `dir` opened for work on the files in it: its parent as Windows resolves it (%ProgramData% for the shared folder),
/// `dir` itself and everything below never through a link.
pub(crate) fn open_dir(dir: &Path, create: bool) -> io::Result<Dir> {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else { return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder path")) };
    if create && !crate::secure::elevated() && !parent.exists() {
        let _ = std::fs::create_dir_all(parent); // a normal process in a folder of its own choosing
    }
    Dir::open_trusted(parent)?.dir(name, create)
}

/// The bytes of `dir\name`, at most `MAX_SHARED`, never read through a link. A second hard link is refused only where
/// it could lead an administrator's process to somebody else's file: a normal process opens nothing it could not open
/// by itself, and in the hardened shared folder no user can make a name, so a second name there is one a user gave a
/// shared file elsewhere.
fn read_bytes_in(dir: &Path, name: &str) -> io::Result<Vec<u8>> {
    let open = open_dir(dir, false)?;
    match open.read(name, MAX_SHARED) {
        Err(e) if crate::secure::is_link_refusal(&e) && (!crate::secure::elevated() || (data_dir().as_deref() == Some(dir) && data_dir_trusted())) => open.read_linked(name, MAX_SHARED),
        r => r,
    }
}

/// The text of `dir\name`: None when it is missing, empty (a shared file that was only ever pre-created), not UTF-8,
/// oversized, a link, or in use by somebody who does not let go of it.
pub(super) fn read_file_in(dir: Option<&Path>, name: &str) -> Option<String> {
    String::from_utf8(read_bytes_in(dir?, name).ok()?).ok().filter(|s| !s.is_empty())
}

/// The text of `dir\name` for a caller that writes the file back: "" when there is no file (or no folder), an error
/// for one that could not be read (see `read_or_missing`). Same limit and link rules as `read_file_in`.
pub(super) fn read_file_or_missing_in(dir: &Path, name: &str) -> io::Result<String> {
    match read_bytes_in(dir, name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        r => String::from_utf8(r?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
    }
}

pub(crate) fn read_file(name: &str) -> Option<String> {
    read_file_in(data_dir().as_deref(), name)
}

/// The shared file `name` exists and holds something (see `read_file_in`).
pub(crate) fn has_file(name: &str) -> bool {
    data_dir().and_then(|d| open_dir(&d, false).ok()?.info(name).ok()).is_some_and(|i| !i.is_dir() && !i.is_link() && i.size > 0)
}

/// The file's text, "" when there is no file. Any other error is returned: a caller that writes the file back must not
/// take a file it could not read (saved as UTF-16, locked) for an empty one.
pub fn read_or_missing(path: &Path) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        r => r,
    }
}

pub(super) fn split_atomic_target(path: &Path) -> io::Result<(&Path, &std::ffi::OsStr)> {
    let raw = path.as_os_str().as_encoded_bytes();
    let bad_tail = raw.last().is_some_and(|&b| std::path::is_separator(b as char))
        || raw == b"."
        || raw.ends_with(b"/.")
        || (cfg!(windows) && raw.ends_with(b"\\."));
    let Some(name) = (!bad_tail).then(|| path.file_name()).flatten() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"));
    };
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    Ok((dir, name))
}

pub(super) fn write_tmp(dir: &Path, name: &std::ffi::OsStr, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::io::Write;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    // not a name anybody can plant a link under in advance; and should one be there, it is not followed to make its target
    tmp_name.push(format!(".{}.{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Relaxed), crate::secure::random_hex()));
    let tmp = dir.join(tmp_name);
    let mut f = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create_new(true).custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT).open(&tmp)?
    };
    if let Err(e) = f.write_all(bytes) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(tmp)
}

pub(super) fn rename_or_cleanup(tmp: &Path, target: &Path) -> io::Result<()> {
    let res = std::fs::rename(tmp, target);
    if res.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    res
}

/// Writes `bytes` to `path` via a unique sibling temp file and replaces it atomically with `rename`. For the files of
/// the user's own profile: from an elevated process the write is link-safe instead (`secure::write`: no folder on the
/// way may be a link), since that profile is writable by the unelevated user.
pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (dir, name) = split_atomic_target(path)?;
    if crate::secure::elevated() {
        return crate::secure::write(&absolute(path)?, bytes);
    }
    if path.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = write_tmp(dir, name, bytes)?;
    rename_or_cleanup(&tmp, path)
}

/// `path` made absolute against the current folder, without resolving any link.
fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() { Ok(path.to_path_buf()) } else { std::path::absolute(path) }
}

/// Writes `text` to `dir/name` via a unique sibling temp file and replaces it atomically with `rename`; link-safe from
/// an elevated process, like `write_atomic_bytes`.
pub(crate) fn write_atomic(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    if crate::secure::elevated() {
        return crate::secure::write(&absolute(&dir.join(name))?, text.as_bytes());
    }
    std::fs::create_dir_all(dir)?;
    let tmp = write_tmp(dir, std::ffi::OsStr::new(name), text.as_bytes())?;
    rename_or_cleanup(&tmp, &dir.join(name))
}

/// Writes a file of the shared folder: `dir\name` opened through the folder's handle, never through a link or a
/// second hard link. A file that exists is overwritten in place, which keeps its owner and the write access users
/// were given on it (and is all a normal user may do in the hardened folder); a missing one is created in one step.
/// There is no fallback to a plain write by path.
pub(super) fn write_file_in(dir: Option<&Path>, name: &str, text: &str) -> io::Result<()> {
    let dir = dir.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ProgramData"))?;
    prepared(dir)?;
    let open = open_dir(dir, true)?;
    if shared_for_users(dir, name) && open.info(name).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        // an elevated process must not create a shared file with the folder's own permissions (administrators only):
        // the repair makes it, writable by users, and the text then goes into that file
        harden_data_dir()?;
    }
    // a second name on the file stops an elevated writer only (until the repair has replaced the file)
    open.write_in_place_linked(name, text.as_bytes())
}

/// An elevated process is about to touch one of the `SHARED_FILES` of the real shared folder: the file has to stay
/// (and stay writable by users) for the unelevated settings programs.
fn shared_for_users(dir: &Path, name: &str) -> bool {
    crate::secure::elevated() && data_dir().as_deref() == Some(dir) && SHARED_FILES.iter().any(|f| f.eq_ignore_ascii_case(name))
}

pub(crate) fn write_file(name: &str, text: &str) -> io::Result<()> {
    write_file_in(data_dir().as_deref(), name, text)
}

/// Writes a file of the shared folder that only privileged code writes (`update-state.txt`): replaced in one step,
/// link-safe, the folder hardened first when the caller is elevated.
pub(crate) fn write_private_file(name: &str, bytes: &[u8]) -> io::Result<()> {
    let dir = data_dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ProgramData"))?;
    prepared(&dir)?;
    open_dir(&dir, true)?.write(name, bytes)
}

/// Back to "no value": `dir\name` is deleted, or emptied where the folder does not let this user delete (an empty
/// shared file reads as a missing one). Link-safe like `write_file_in`.
pub(super) fn clear_file_in(dir: Option<&Path>, name: &str) -> io::Result<()> {
    let Some(dir) = dir else { return Ok(()) };
    prepared(dir)?;
    let shared = shared_for_users(dir, name);
    let dir = match open_dir(dir, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        r => r?,
    };
    if shared {
        // an administrator could delete it, but no normal user could make it again in the hardened folder: the
        // setting would be out of reach of the unelevated settings programs. It is emptied, as they do it.
        return match dir.info(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(_) => dir.write_in_place_linked(name, b""),
        };
    }
    match dir.remove_file(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && !crate::secure::is_link_refusal(&e) => dir.write_in_place_linked(name, b""),
        r => r,
    }
}

pub(super) fn is_writable_in(dir: Option<&Path>, name: &str) -> bool {
    let Some(dir) = dir else { return false };
    // asked the way `write_file_in` writes: for the file's bytes alone, which is all a user has on a shared file
    !dir.join(name).exists() || open_dir(dir, false).is_ok_and(|d| d.can_write(name))
}

/// True when `name` under %ProgramData%\WinRust does not exist yet or can be opened for writing.
pub fn is_writable(name: &str) -> bool {
    is_writable_in(data_dir().as_deref(), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_name_on_a_settings_file_costs_nobody_the_setting() {
        if crate::secure::elevated() {
            return; // an elevated process outside the hardened folder refuses the file, as it must
        }
        let dir = std::env::temp_dir().join(format!("winrust-style-linked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        std::fs::write(dir.join("style.txt"), "glass").unwrap();
        std::fs::hard_link(dir.join("style.txt"), dir.join("elsewhere").join("alias.txt")).unwrap();
        assert_eq!(read_file_in(Some(&dir), "style.txt").as_deref(), Some("glass"));
        write_file_in(Some(&dir), "style.txt", "terminal").unwrap();
        assert_eq!(read_file_in(Some(&dir), "style.txt").as_deref(), Some("terminal"));
        clear_file_in(Some(&dir), "style.txt").unwrap();
        assert_eq!(read_file_in(Some(&dir), "style.txt"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_is_written_back_is_read_with_the_limit_and_told_from_a_missing_one() {
        let dir = std::env::temp_dir().join(format!("winrust-style-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_file_or_missing_in(&dir, "glass.txt").unwrap(), "");
        assert_eq!(read_file_or_missing_in(&dir.join("no such folder"), "glass.txt").unwrap(), "");
        std::fs::write(dir.join("glass.txt"), "font=3\n").unwrap();
        assert_eq!(read_file_or_missing_in(&dir, "glass.txt").unwrap(), "font=3\n");
        std::fs::write(dir.join("glass.txt"), [0xff, 0xfe, b'f', 0]).unwrap();
        assert!(read_file_or_missing_in(&dir, "glass.txt").is_err(), "not UTF-8: not taken for an empty file");
        std::fs::write(dir.join("glass.txt"), vec![b' '; MAX_SHARED as usize + 1]).unwrap();
        assert!(read_file_or_missing_in(&dir, "glass.txt").is_err(), "longer than a settings file may be");
        assert!(is_writable_in(Some(&dir), "glass.txt") && is_writable_in(Some(&dir), "new.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
