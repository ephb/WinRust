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
    demote_update_apps_task();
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
        start_now(&exe);
    }
}

/// The weekly `winget upgrade` task that debloat's "updaters" group registers (`plugins/debloat`, `WINGET_TASK`).
const UPDATE_APPS_TASK: &str = r"\WinRust\Update apps";

/// An older debloat registered its weekly task with the highest run level: any program of the user's could start it
/// and have what it runs elevated with no UAC prompt. debloat itself corrects that only when a group is applied
/// again, and an update merely replaces its exe. So the installer does it: the task keeps its definition and loses
/// those rights; one that cannot be registered again is removed, which is said.
fn demote_update_apps_task() {
    if crate::task::runs_highest(UPDATE_APPS_TASK) != Some(true) {
        return;
    }
    if crate::task::demote(UPDATE_APPS_TASK).is_ok() && crate::task::runs_highest(UPDATE_APPS_TASK) == Some(false) {
        log("Update apps: the weekly task no longer asks for the highest run level");
        return;
    }
    let _ = crate::task::stop(UPDATE_APPS_TASK);
    soft(UPDATE_APPS_TASK, crate::task::delete(UPDATE_APPS_TASK).and_then(|_| Err(t!("еженедельная задача обновления приложений удалена: она работала с правами администратора. Чтобы вернуть её, включите группу «updaters» заново", "the weekly app update task was removed: it ran with administrator rights. Apply the updaters group again to get it back", ja: "アプリを毎週更新するタスクを削除しました: 管理者権限で実行されていました。元に戻すには updaters グループをもう一度適用してください", pt: "a tarefa semanal de atualização de apps foi removida: ela rodava com direitos de administrador. Aplique o grupo updaters de novo para tê-la de volta", zh: "每周更新应用的任务已删除：它以管理员权限运行。重新应用 updaters 组即可恢复", es: "se eliminó la tarea semanal de actualización de apps: se ejecutaba con derechos de administrador. Vuelve a aplicar el grupo updaters para recuperarla", de: "Die wöchentliche Aufgabe zum Aktualisieren der Apps wurde entfernt: Sie lief mit Administratorrechten. Die Gruppe updaters erneut anwenden, um sie zurückzubekommen", fr: "la tâche hebdomadaire de mise à jour des applications a été supprimée : elle s’exécutait avec des droits d’administrateur. Appliquez de nouveau le groupe updaters pour la retrouver", tr: "haftalık uygulama güncelleme görevi kaldırıldı: yönetici haklarıyla çalışıyordu. Geri almak için updaters grubunu yeniden uygulayın", tw: "每週更新應用程式的工作已移除：它以系統管理員權限執行。重新套用 updaters 群組即可還原", uk: "щотижневе завдання оновлення програм видалено: воно працювало з правами адміністратора. Щоб повернути його, увімкніть групу updaters знову").to_string())));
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
    match crate::task::remove(UPDATE_TASK) {
        Ok(true) => log("the hourly update task of an older install was removed"),
        Ok(false) => {} // no such task: the usual answer
        // still there, or Task Scheduler could not be asked: either way nobody knows the task is gone
        // (said once: this runs before and after every install)
        Err(e) if !WARN.lock().unwrap().iter().any(|w| w.starts_with(UPDATE_TASK)) => soft(UPDATE_TASK, Err(e)),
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
        remove_start_lnk("WinRust Updater");
        let _ = fs::remove_file(i18n::install::updater_exe());
    }
}