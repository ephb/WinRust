//! Nothing of WinRust holds more rights than the person at the desk gave it for one action.
//!
//! Older installs registered two tasks with the highest run level: `topbar` at sign-in and `rtaskmgr` on demand. For an
//! administrator's account that is a program with full rights and no UAC prompt, started by Windows at every sign-in
//! or by any program of the user's that runs the task, and reading its settings from files that same user can write.
//! They also registered `WinRust-update`, which ran as SYSTEM every hour and replaced the installed programs with what
//! it downloaded. This build makes none of the three, and takes them away wherever an older install left them: after
//! every install, update, uninstall and rollback, of whichever component.
use crate::*;

/// The self-updater's task (`src/update`, where the name is private to the module).
const UPDATE_TASK: &str = "WinRust-update";

/// Takes the no-prompt administrator rights of an older install away: the `rtaskmgr` task goes, and a `topbar` task
/// with the highest run level is registered again with the least. A bar that is running with the old rights is ended
/// and started anew without them, whichever way its start at sign-in could be kept.
pub(crate) fn drop_standing_rights() {
    drop_update_task();
    let _ = crate::task::delete("rtaskmgr");
    if crate::task::runs_highest("topbar") != Some(true) {
        return;
    }
    let exe = bar_dir().join("topbar.exe");
    let running = !i18n::proc::pids("topbar.exe").is_empty();
    let as_task = exe.is_file() && user_task("topbar", &exe, "", crate::task::When::Logon).is_ok() && crate::task::runs_highest("topbar") == Some(false);
    if as_task {
        log("topbar: the logon task no longer asks for the highest run level");
    } else {
        // it cannot be made a normal task (or its exe is gone): then there is none, and the bar starts from the Run key
        soft("topbar", crate::task::delete("topbar"));
        if exe.is_file() {
            soft("topbar", run("reg", &["add", RUN_KEY, "/v", "topbar", "/t", "REG_SZ", "/d", &format!("\"{}\"", exe.display()), "/f"]));
        }
    }
    if !running {
        return;
    }
    let _ = crate::task::stop("topbar");
    let _ = run("taskkill", &["/f", "/im", "topbar.exe"]);
    if !exe.is_file() {
        return;
    }
    if let Helper::Failed(e) | Helper::Broken(e) = helper(&exe, &["--restore"]) {
        soft("topbar --restore", Err(e)); // the killed bar may have left the taskbar hidden
    }
    // with the desktop user's token, or not at all (`launch::program`): it then starts at the next sign-in
    if !(as_task && crate::task::run("topbar").is_ok()) {
        let _ = winrust_common::launch::program(&exe.to_string_lossy());
    }
}

/// The SYSTEM task of the self-updater is not part of this build (`install::UPDATES_ENABLED`): one that an older
/// install left is ended and deleted. Called before anything else an install, an uninstall or a rollback does, and
/// again when it is done, also when it failed: the task would go on replacing the installed programs every hour with
/// what the copy of the installer it points at downloads.
pub(crate) fn drop_update_task() {
    if i18n::install::UPDATES_ENABLED {
        return;
    }
    let _ = crate::task::stop(UPDATE_TASK);
    match crate::task::delete(UPDATE_TASK) {
        Ok(()) => log("the hourly update task of an older install was removed"),
        // no such task is the usual answer; one that is still there is reported
        Err(e) if crate::task::runs_highest(UPDATE_TASK).is_some() => soft(UPDATE_TASK, Err(e)),
        Err(_) => {}
    }
}

/// `updater_sync` (the installer's own copy under Program Files and the entry in "Installed apps", which exist while
/// a component is installed), without the update task while updates are switched off in this build
/// (`install::UPDATES_ENABLED`). `updater_sync` registers the task unless automatic updates are turned off in the
/// registry, so that switch is set first; a task that is there afterwards all the same is ended and deleted.
pub(crate) fn updater_settle() {
    if !i18n::install::UPDATES_ENABLED {
        let _ = run("reg", &["add", i18n::install::ARP_KEY, "/v", "AutoUpdate", "/t", "REG_DWORD", "/d", "0", "/f"]);
    }
    updater_sync();
    if !i18n::install::UPDATES_ENABLED {
        drop_update_task();
        // the stand-alone updater window and its Start menu entry have nothing to offer either (both under admin-only folders)
        let _ = fs::remove_file(start_lnk("WinRust Updater"));
        let _ = fs::remove_file(i18n::install::updater_exe());
    }
}