//! The log of what was removed: `%ProgramData%\winrust-purge\removed.txt`, and the deleted tasks as XML next to it.
//!
//! purge runs with administrator rights, and `%ProgramData%` lets any user create a folder of that name first, as a
//! link to somewhere else if they like. So the folder is made, or repaired, by `secure::MachineDir`: a real directory
//! owned by Administrators that only administrators and SYSTEM can change (users may read the log). The files are then
//! written through the open folder, never by path.
use std::io;
use winrust_common::secure::{Dir, MachineDir};

pub(crate) const FOLDER: &str = "winrust-purge";
pub(crate) const FILE: &str = "removed.txt";

/// The log folder, made safe; an error when it cannot be (no administrator rights, or it would not stay ours).
pub(crate) fn open() -> io::Result<Dir> {
    // from the machine's registry and the real Windows folder, not from the environment of whoever started this
    let parent = std::path::PathBuf::from(winrust_common::launch::program_data_dir());
    let folder = MachineDir { parent: &parent, name: FOLDER, users_read: true, user_writable: &[] };
    folder.harden()?;
    if !folder.trusted() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the log folder is not the administrators' own"));
    }
    Dir::open_trusted(&parent)?.dir(FOLDER, false)
}

/// The file a task's XML is kept in: its path as one plain file name.
pub(crate) fn task_file(task: &str) -> String {
    let name: String = task.trim_start_matches('\\').chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '.') { c } else { '_' }).take(180).collect();
    format!("task-{}.xml", name.trim_end_matches([' ', '.']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_becomes_one_plain_file_name() {
        assert_eq!(task_file(r"\Microsoft\Windows\Application Experience\ProgramDataUpdater"), "task-Microsoft_Windows_Application Experience_ProgramDataUpdater.xml");
        for task in winrust_common::tweaks::TELEMETRY_TASKS.iter().copied().chain([r"\a\..\..\b", "\\x:y*?\"<>|", r"\trailing. ", ""]) {
            let name = task_file(task);
            assert!(name.starts_with("task-") && name.ends_with(".xml") && name.len() <= 190, "{name}");
            assert!(!name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']), "{name}");
        }
        // two tasks never share a file
        let names: std::collections::HashSet<_> = winrust_common::tweaks::TELEMETRY_TASKS.iter().map(|t| task_file(t)).collect();
        assert_eq!(names.len(), winrust_common::tweaks::TELEMETRY_TASKS.len());
    }

    #[test]
    fn the_folder_cannot_be_made_safe_without_administrator_rights() {
        if !winrust_common::secure::elevated() {
            assert!(open().is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied));
        }
    }
}