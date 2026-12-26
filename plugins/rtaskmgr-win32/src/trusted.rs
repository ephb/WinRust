//! Files this program obeys while it has administrator rights: the undo list of a Boost profile, the switch of the
//! automatic memory purge, and the priority rules of the elevated instance. They live in `%ProgramData%\WinRust`,
//! and they count only while that folder is an administrators' folder (nobody else can add, swap or rename anything
//! in it) and the file itself is a plain, single-name file that belongs to administrators. Anything else reads as
//! "no file": a file a normal user could have made or changed must not steer an elevated process.
use std::{io, path::{Path, PathBuf}};
use winrust_common::{launch, secure, style};

const FOLDER: &str = "WinRust";

fn root() -> PathBuf {
    PathBuf::from(launch::program_data_dir())
}

/// The bytes of `%ProgramData%\WinRust\name`, at most `max`; None unless folder and file are administrators' own.
/// Owner, link count and content come from one open handle (`secure::read_admin_owned`).
pub fn read(name: &str, max: u64) -> Option<Vec<u8>> {
    if !style::data_dir_trusted() {
        return None;
    }
    secure::read_admin_owned(&root(), &Path::new(FOLDER).join(name), max)
}

/// The folder opened for a privileged write: made an administrators' folder first when it is not one yet, and
/// never reached through a link. Only for an elevated caller; an error means "do not write".
fn folder_for_write() -> io::Result<secure::Dir> {
    if !secure::elevated() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "administrator rights needed"));
    }
    if !style::data_dir_trusted() {
        style::harden_data_dir()?;
    }
    secure::Dir::open_trusted(&root())?.dir(FOLDER, false)
}

/// Replaces `%ProgramData%\WinRust\name` in one step with a new file that belongs to administrators; whatever had
/// the name before (a link, somebody else's file) is replaced, never written through.
pub fn write(name: &str, bytes: &[u8]) -> io::Result<()> {
    folder_for_write()?.write(name, bytes)
}

/// Deletes `%ProgramData%\WinRust\name` (a link under that name goes as the link it is); a missing file is no error.
pub fn remove(name: &str) -> io::Result<()> {
    let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    let dir = match secure::Dir::open_trusted(&root()).and_then(|d| d.dir(FOLDER, false)) {
        Err(e) if gone(&e) => return Ok(()),
        r => r?,
    };
    match dir.remove_file(name) {
        Err(e) if gone(&e) => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_that_is_not_there_reads_as_none_and_removing_it_is_no_error() {
        let name = format!("rtaskmgr-test-{}.txt", std::process::id());
        assert_eq!(super::read(&name, 1024), None);
        assert!(super::remove(&name).is_ok());
    }

    #[test]
    fn nothing_is_written_without_administrator_rights() {
        if winrust_common::secure::elevated() {
            return;
        }
        let name = format!("rtaskmgr-test-{}.txt", std::process::id());
        assert!(super::write(&name, b"x").is_err());
        assert_eq!(super::read(&name, 1024), None);
    }
}
