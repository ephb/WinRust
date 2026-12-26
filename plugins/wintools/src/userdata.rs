//! The small files the tools keep between starts in `%LOCALAPPDATA%\WinRust`, and the folder for copies made before a
//! registry change.
//!
//! A tool that runs as administrator shares that profile folder with every unelevated program of the same user, so
//! there it reads and writes only through `winrust_common::secure`: a planted junction or link is refused, never
//! followed. Copies of registry keys an administrator made go to a folder only administrators can open.
use std::{io, path::{Path, PathBuf}};
use winrust_common::{launch, secure};

/// `%LOCALAPPDATA%\WinRust\<name>` of the account this process runs as (not what the environment of an elevated
/// process says).
pub fn file(name: &str) -> Option<PathBuf> {
    launch::local_app_data_dir().map(|d| d.join("WinRust").join(name))
}

/// The text of a kept file of at most `max` bytes; None when it is missing, longer, not a plain file or not UTF-8.
pub fn read(path: &Path, max: u64) -> Option<String> {
    let bytes = if secure::elevated() {
        secure::read(path, max).ok()?
    } else {
        use std::io::Read;
        let f = std::fs::File::open(path).ok()?;
        let m = f.metadata().ok()?;
        if !m.is_file() || m.len() > max {
            return None;
        }
        let mut v = Vec::new();
        f.take(max + 1).read_to_end(&mut v).ok()?;
        if v.len() as u64 > max {
            return None;
        }
        v
    };
    String::from_utf8(bytes).ok()
}

/// Replaces a kept file in one step, making the folder.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    secure::user_write_atomic(path, bytes)
}

/// Adds to a kept log; one longer than `restart_above` starts anew.
pub fn append(path: &Path, bytes: &[u8], restart_above: u64) -> io::Result<()> {
    secure::user_append(path, bytes, restart_above)
}

pub fn remove(path: &Path) -> io::Result<()> {
    secure::user_remove_file(path)
}

/// The name of the administrators' backup folder in `%ProgramData%`.
const ADMIN_BACKUPS: &str = "WinRust-regedit-backups";

/// Where a copy goes before a registry change, made ready to write to. An elevated editor reads keys other users
/// cannot, and `reg.exe` follows whatever sits in a folder the user can change, so its copies go to a folder in
/// `%ProgramData%` that only administrators and SYSTEM can open. Err: no safe folder, so no copy and no change.
pub fn backup_dir() -> io::Result<PathBuf> {
    if secure::elevated() {
        let parent = PathBuf::from(launch::program_data_dir());
        let dir = secure::MachineDir { parent: &parent, name: ADMIN_BACKUPS, users_read: false, user_writable: &[] };
        dir.harden()?;
        return Ok(dir.path());
    }
    let dir = file("regedit-backups").ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no LOCALAPPDATA"))?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A new file in the backup folder; never over an existing one.
pub fn backup_write_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if secure::elevated() {
        return secure::Dir::open_trusted(dir)?.write_new(name, bytes);
    }
    use std::io::Write;
    std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(name))?.write_all(bytes)
}

/// A name for a backup made now: the time in milliseconds, and random digits so that it cannot be guessed or met twice.
pub fn backup_name(ext: &str) -> String {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{stamp}-{}.{ext}", &secure::random_hex()[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_file_is_read_only_when_small_plain_text() {
        let dir = std::env::temp_dir().join(format!("wintools-userdata-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("sub").join("kept.txt");
        assert_eq!(read(&f, 16), None);
        write(&f, b"42").unwrap();
        assert_eq!(read(&f, 16).as_deref(), Some("42"));
        write(&f, b"0123456789abcdefg").unwrap();
        assert_eq!(read(&f, 16), None, "longer than asked for");
        assert_eq!(read(&dir, 16), None, "a folder");
        write(&f, &[0xff, 0xfe]).unwrap();
        assert_eq!(read(&f, 16), None, "not UTF-8");
        append(&f, b"a", 1).unwrap();
        assert_eq!(read(&f, 16).as_deref(), Some("a"), "a long log starts anew");
        append(&f, b"b", 1).unwrap();
        assert_eq!(read(&f, 16).as_deref(), Some("ab"));
        remove(&f).unwrap();
        assert!(!f.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_names_differ_and_keep_the_ending() {
        let (a, b) = (backup_name("reg"), backup_name("reg"));
        assert!(a.ends_with(".reg") && a != b, "{a} {b}");
        assert!(!a.contains(['\\', '/', ':']));
    }
}
