//! The undo files: `%ProgramData%\winrust-debloat\undo*.txt`.
//!
//! They are replayed with administrator rights, and `%ProgramData%` lets any user create a folder of that name first.
//! So the folder is made, or repaired, by `secure::MachineDir` before every use: a real directory owned by
//! Administrators that only administrators and SYSTEM can change. A folder somebody else made is replaced with what
//! was in it, a file in it that is not an administrator's is removed, and when that cannot be done nothing is read
//! or written. Everything then goes through the open folder: no path is looked up a second time.
use crate::catalog::Group;
use std::{io, path::{Path, PathBuf}};
use winrust_common::{launch, secure::{self, Dir, MachineDir}};

/// `%ProgramData%` from the machine's registry and the real Windows folder, never from the environment of whoever
/// started this process (`launch::program_data_dir`).
fn program_data() -> PathBuf {
    PathBuf::from(launch::program_data_dir())
}

const FOLDER: &str = "winrust-debloat";
/// No undo file comes near this; a longer one is not debloat's.
const MAX_BYTES: u64 = 1 << 20;

fn machine_dir(parent: &Path) -> MachineDir<'_> {
    // users may read: the task manager shows a group as applied while its file exists
    MachineDir { parent, name: FOLDER, users_read: true, user_writable: &[] }
}

/// Where the undo file of `g` is, for messages. Never opened by this path.
pub(crate) fn path(g: Group) -> PathBuf {
    program_data().join(FOLDER).join(g.file())
}

/// The undo folder, made safe (see the module text). With `create` false a missing folder stays missing (`NotFound`).
/// `PermissionDenied` without administrator rights.
pub(crate) fn open(create: bool) -> io::Result<Dir> {
    let parent = program_data();
    let top = Dir::open_trusted(&parent)?;
    if !create {
        top.info(FOLDER)?;
    }
    let folder = machine_dir(&parent);
    folder.harden()?;
    if !folder.trusted() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the undo folder is not the administrators' own"));
    }
    top.dir(FOLDER, false)
}

/// The group was applied: its undo file is there, in a folder and from a hand that can be trusted. Needs no rights.
pub(crate) fn applied(g: Group) -> bool {
    let parent = program_data();
    machine_dir(&parent).trusted() && secure::admin_owned(&parent, &Path::new(FOLDER).join(g.file()))
}

/// The text of an undo file; `NotFound` when there is none.
pub(crate) fn read(dir: &Dir, name: &str) -> io::Result<String> {
    String::from_utf8(dir.read(name, MAX_BYTES)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// An undo file being written. Each entry is on disk before the change it undoes is made.
pub(crate) struct Log {
    dir: Dir,
    name: &'static str,
    /// What the file holds: `cut` writes it back shortened.
    text: Vec<u8>,
}

impl Log {
    /// Continues the file `name` of `dir`, or starts it.
    pub(crate) fn open(dir: Dir, name: &'static str) -> io::Result<Log> {
        let text = match dir.read(name, MAX_BYTES) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e),
        };
        Ok(Log { dir, name, text })
    }

    pub(crate) fn line(&mut self, s: &str) -> Result<(), String> {
        if s.contains(['\n', '\r', '\0']) {
            return Err(format!("{}: not one line", self.name));
        }
        let record = format!("{s}\n");
        self.dir.append(self.name, record.as_bytes(), u64::MAX).map_err(|e| e.to_string())?;
        self.text.extend_from_slice(record.as_bytes());
        Ok(())
    }

    pub(crate) fn len(&self) -> u64 {
        self.text.len() as u64
    }

    /// Takes back the lines after `len`: what they undo did not happen. An empty undo file is removed at the end, so the
    /// group does not show as applied.
    pub(crate) fn cut(&mut self, len: u64) {
        self.text.truncate(len as usize);
        let _ = self.dir.write(self.name, &self.text);
    }

    /// Logs an undo entry before `op` runs, and rolls it back if `op` returns `false`.
    pub(crate) fn record(&mut self, entry: &str, op: impl FnOnce() -> bool) -> Result<bool, String> {
        let before = self.len();
        self.line(entry)?;
        let ok = op();
        if !ok { self.cut(before); }
        Ok(ok)
    }

    /// Nothing was changed (all skipped, or an error before the first change): no undo file, so the group does not
    /// show as applied.
    pub(crate) fn close(self) {
        if self.text.is_empty() {
            let _ = self.dir.remove_file(self.name);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{env, fs, sync::atomic::{AtomicU64, Ordering}};

    /// A folder of its own in %TEMP% and a log in it.
    pub(crate) fn temp_log() -> (Log, PathBuf) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = env::temp_dir().join(format!("winrust-debloat-log-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let log = Log::open(Dir::open_trusted(&folder).unwrap(), "undo.txt").unwrap();
        (log, folder.join("undo.txt"))
    }

    pub(crate) fn remove(path: &Path) {
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn record_truncates_failed_entry_leaving_no_phantom_undo() {
        let (mut log, path) = temp_log();
        assert_eq!(log.len(), 0);
        let ok = log.record(r"reg|HKLM\Example|Value|-", || {
            assert_eq!(fs::read_to_string(&path).unwrap(), "reg|HKLM\\Example|Value|-\n");
            false
        }).unwrap();
        assert!(!ok);
        assert_eq!(log.len(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        log.close();
        assert!(!path.exists(), "an empty undo file is removed");
        remove(&path);
    }

    #[test]
    fn record_keeps_only_succeeded_entries() {
        let (mut log, path) = temp_log();
        assert!(log.record(r"reg|HKLM\Example|First|-", || true).unwrap());
        let after_first = log.len();
        assert!(!log.record(r"task|\Vendor\Update", || false).unwrap());
        assert_eq!(log.len(), after_first);
        assert_eq!(fs::read_to_string(&path).unwrap(), "reg|HKLM\\Example|First|-\n");

        assert!(log.record("svc|DiagTrack|auto", || true).unwrap());
        log.close();
        assert_eq!(fs::read_to_string(&path).unwrap(), "reg|HKLM\\Example|First|-\nsvc|DiagTrack|auto\n");
        remove(&path);
    }

    #[test]
    fn a_log_continues_the_file_and_takes_one_line_at_a_time() {
        let (mut log, path) = temp_log();
        log.line("svc|DiagTrack|auto").unwrap();
        drop(log);
        let folder = Dir::open_trusted(path.parent().unwrap()).unwrap();
        assert_eq!(read(&folder, "undo.txt").unwrap(), "svc|DiagTrack|auto\n");
        let mut log = Log::open(folder, "undo.txt").unwrap();
        assert!(log.line("hosts|block\nsvc|WinDefend|disabled").is_err());
        assert!(!log.record("svc|Fax|demand", || false).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "svc|DiagTrack|auto\n", "a cut keeps what was there before");
        log.close();
        assert!(path.exists());
        remove(&path);
    }

    #[test]
    fn an_undo_file_that_is_a_link_is_not_read_or_continued() {
        let (log, path) = temp_log();
        drop(log);
        let other = path.with_file_name("elsewhere.txt");
        fs::write(&other, "svc|DiagTrack|auto\n").unwrap();
        fs::hard_link(&other, &path).unwrap();
        let folder = Dir::open_trusted(path.parent().unwrap()).unwrap();
        assert!(read(&folder, "undo.txt").is_err_and(|e| secure::is_link_refusal(&e)));
        assert!(Log::open(folder, "undo.txt").is_err());
        assert_eq!(fs::read_to_string(&other).unwrap(), "svc|DiagTrack|auto\n");
        remove(&path);
    }

    #[test]
    fn status_needs_a_folder_only_administrators_can_change() {
        // whatever is on this machine: without the folder, or with one a user could have made, nothing counts as applied
        let parent = program_data();
        if !machine_dir(&parent).trusted() {
            for g in [Group::Base, Group::Defender, Group::Vbs] {
                assert!(!applied(g));
            }
        }
        assert!(path(Group::Dns).ends_with(r"winrust-debloat\undo-dns.txt"));
        assert!(path(Group::Base).starts_with(&parent));
    }
}
