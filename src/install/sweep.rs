//! What is left on the disk when the last component is gone: taken along, or kept and named.
use crate::*;
use winrust_common::secure::Dir;

/// After a full rollback that removed everything. The settings the programs shared (`%ProgramData%\WinRust`) go: no
/// program is left to read them. debloat's undo folder goes when it is empty. What is kept is what somebody may
/// still need, and its places are returned for the final message: the install log, purge's log and backups of the
/// tasks it removed, and undo files that could not be played back.
pub(crate) fn sweep_after_rollback() -> Vec<String> {
    let mut kept = Vec::new();
    let data = program_data();
    // through the handle of %ProgramData%: a link under one of these names is removed as the link it is
    let Ok(top) = Dir::open_trusted(&data) else { return kept };
    match top.remove_tree("WinRust") {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => soft(&data.join("WinRust").display().to_string(), Err(e.to_string())),
        _ => {}
    }
    if db_undo_files().is_empty() {
        let _ = top.remove_empty_dir_if(DB_UNDO_DIR, |_| true);
    } else {
        kept.push(data.join(DB_UNDO_DIR).display().to_string());
    }
    if top.info("winrust-purge").is_ok_and(|i| i.is_dir() && !i.is_link()) {
        kept.push(data.join("winrust-purge").display().to_string());
    }
    if let Some(log) = log_dir().map(|d| d.join("install.log")).filter(|f| f.is_file()) {
        kept.push(log.display().to_string());
    }
    kept
}

/// The installed copy of the installer removes itself: `rollback` from "Installed apps" runs from
/// `Program Files\WinRust\WinRust.exe`, and a running exe cannot delete its own file, so the exe and its folder
/// stayed behind for good. A command of Windows' own does it once this process has ended: it tries for half a minute,
/// deletes that one file and then the folder, which goes only when nothing else is in it. Started with a clean
/// environment from System32; the two paths are the installer's own under Program Files, as Windows names it.
pub(crate) fn remove_own_later(exe: &Path, dir: &Path) {
    let Some(line) = super::checks::remove_later_line(&exe.to_string_lossy(), &dir.to_string_lossy()) else { return };
    let Some(mut cmd) = winrust_common::launch::clean_command("cmd") else { return };
    if let Err(e) = cmd.raw_arg(line).spawn() {
        log(&format!("{}: stays, the clean-up could not be started: {e}", exe.display()));
    }
}
