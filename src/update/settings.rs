use super::*;

pub(crate) fn probe_latest() -> Result<Option<String>, String> {
    if !UPDATES_ENABLED {
        return Err(updates_disabled()); // and no state is saved: nothing was checked
    }
    let r = probe();
    match &r {
        Ok(Some(v)) => save_state(Some(v), &format!("Update available: {v}")),
        Ok(None) => save_state(None, "Up to date"),
        Err(e) => save_state(None, e),
    }
    r
}

/// The installed WinRust version being tracked (so a standalone `WinRust Updater.exe` still detects updates
/// for an older `v0.8.6` `WinRust.exe` and stays intact even after updating to `v0.8.7`).
pub(crate) fn tracked_version() -> String {
    i18n::install::installed_version().unwrap_or_else(|| current().to_string())
}

pub(super) fn is_standalone_updater() -> bool {
    let me = env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let upd = i18n::install::updater_exe().canonicalize().ok();
    me.is_some() && me == upd
}

pub(super) fn probe() -> Result<Option<String>, String> {
    if !UPDATES_ENABLED {
        return Err(updates_disabled()); // before anything else: no folder is made and nothing is asked of the network
    }
    if !i18n::install::RELEASES_FIT_CPU {
        return Err(i18n::install::no_release_for_cpu());
    }
    // Under Program Files like every other download, never in a temp folder: this runs elevated in the user's own
    // session (their %TEMP%) and as SYSTEM (C:\Windows\Temp, where every user may create files), and a folder
    // that somebody else can write could be turned into a link between making it and curl opening its file.
    let fresh_home = !home().exists();
    fs::create_dir_all(home()).map_err(|e| format!("{}: {e}", home().display()))?;
    let work = home().join(format!("{CHECK_DIR}{}", i18n::secure::random_hex()));
    fs::create_dir(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let base_ver = tracked_version();
    let r = available_version(BASE, &work, KEY, &base_ver, Some(now_secs()), &CurlTransport);
    let _ = fs::remove_dir_all(&work);
    if fresh_home {
        let _ = fs::remove_dir(home()); // a check from an installer that has installed nothing leaves nothing (fails when not empty)
    }
    r
}

pub(crate) fn manual_check(confirm: impl FnOnce(&str) -> bool) -> Result<String, String> {
    let result = probe();
    let available = matches!(result, Ok(Some(_)));
    let applied = engine::manual_update(result, confirm, |v| autoupdate(Some(v)))?;
    Ok(applied.unwrap_or_else(|| if available {
        t!("Обновление отменено", "Update canceled", tw: "已取消更新", uk: "Оновлення скасовано", es: "Actualización cancelada").into()
    } else { String::new() }))
}

pub(super) fn check(work: &Path, approved: Option<&str>) -> Result<String, String> {
    if !i18n::install::RELEASES_FIT_CPU {
        return Ok(i18n::install::no_release_for_cpu()); // not an error: the scheduled run still applies this build's own payload
    }
    let running = env::current_exe().ok().and_then(|p| p.canonicalize().ok()).zip(self_exe().canonicalize().ok());
    let running_own = if running.is_some_and(|(running, own)| running == own) {
        ver(current())
    } else if is_standalone_updater() {
        ver(&tracked_version())
    } else {
        None
    };
    let cfg = ReleaseConfig { base: BASE, approved, work, home: &home(), running_own: running_own.as_deref(), key: KEY, now: Some(now_secs()) };
    check_release(&cfg, &CurlTransport, &targets, &put)
}

/// After install / uninstall: the task and the installer copy exist exactly while at least one plugin is installed. An
/// antivirus can take the search's exe; its uninstall still needs the journal in home() to give Windows Search back.
pub(crate) fn updater_sync() {
    if PLUGINS.iter().any(|p| (p.installed)()) || leftovers("rust-search") {
        soft(t!("автообновление не включено", "automatic updates were not enabled", ja: "自動更新は有効になりませんでした", pt: "as atualizações automáticas não foram ativadas", zh: "未启用自动更新", es: "no se activaron las actualizaciones automáticas", de: "automatische Updates wurden nicht aktiviert", fr: "les mises à jour automatiques n’étaient pas activées", tr: "otomatik güncellemeler etkinleştirilmedi", tw: "未啟用自動更新", uk: "автооновлення не ввімкнено"), enable());
    } else {
        remove_watch_task(); // stopping fails when the watcher is not running; what matters is that home() goes below
        remove_start_lnk(UPDATER_LNK);
        let _ = fs::remove_file(i18n::install::updater_exe());
        notify_ui::unregister_toast();
        let _ = run("reg", &["delete", ARP, "/f"]);
        // removed from "Installed apps" this very copy runs from there: its own exe has to stay
        let own = env::current_exe().and_then(|p| p.canonicalize()).ok().zip(home().canonicalize().ok()).is_some_and(|(me, h)| me.starts_with(h));
        let r = swap::remove_dir(&home(), if own { 1 } else { 50 });
        if own && ONE_COMMAND.load(Relaxed) {
            // once this process has ended, which a command does at once. Not from the window: it stays open, and
            // what is installed from it afterwards needs this very exe again
            remove_own_later(&self_exe(), &home());
        }
        if !own {
            soft("WinRust", r);
        }
    }
}

/// Switches between silent auto-install (default) and notify-only (popup with Not now / Update now).
pub(crate) fn set_notify_only(on: bool) -> Result<String, String> {
    if !UPDATES_ENABLED {
        return Err(updates_disabled());
    }
    run("reg", &["add", ARP, "/v", "AutoUpdateNotifyOnly", "/t", "REG_DWORD", "/d", if on { "1" } else { "0" }, "/f"])?;
    let msg = if on {
        t!("уведомления перед установкой включены", "notify before installing enabled", ja: "インストール前の通知を有効にしました", pt: "notificação antes de instalar ativada", zh: "已启用安装前通知", es: "aviso antes de instalar activado", de: "Benachrichtigung vor der Installation aktiviert", fr: "notification avant installation activée", tr: "yüklemeden önce bildirim etkin", tw: "已啟用安裝前通知", ko: "설치 전 알림 사용", uk: "сповіщення перед встановленням увімкнено").to_string()
    } else {
        t!("тихая автоустановка включена", "silent auto-install enabled", ja: "サイレント自動インストールを有効にしました", pt: "instalação automática silenciosa ativada", zh: "已启用静默自动安装", es: "instalación automática silenciosa activada", de: "stille automatische Installation aktiviert", fr: "installation automatique silencieuse activée", tr: "sessiz otomatik yükleme etkin", tw: "已啟用靜默自動安裝", ko: "자동 무음 설치 사용", uk: "тихе автовстановлення увімкнено").to_string()
    };
    log(&format!("autoupdate: {msg}"));
    Ok(msg)
}

/// Turns automatic updates on or off: persists `AutoUpdate` in HKLM and enables or disables the scheduled task.
pub(crate) fn set_autoupdate(on: bool) -> Result<String, String> {
    if !UPDATES_ENABLED {
        remove_watch_task(); // whatever was asked: this build has no update task
        if on {
            return Err(updates_disabled());
        }
        // "off" goes on and records the choice, for a later build that can update itself
    }
    run("reg", &["add", ARP, "/v", "AutoUpdate", "/t", "REG_DWORD", "/d", if on { "1" } else { "0" }, "/f"])?;
    if on {
        enable()?;
        let msg = t!("автообновление включено", "automatic updates enabled", ja: "自動更新を有効にしました", pt: "atualizações automáticas ativadas", zh: "已启用自动更新", es: "actualizaciones automáticas activadas", tw: "已啟用自動更新", uk: "автооновлення ввімкнено").to_string();
        log(&format!("autoupdate: {msg}"));
        Ok(msg)
    } else {
        if let Err(e) = crate::task::set_enabled(TASK, false) {
            log(&format!("autoupdate: disable task: {e}"));
            return Err(tf!("Проверка отключена, но задача не отключена: {e}", "Checks disabled, but could not disable the task: {e}", tw: "已關閉自動更新，但無法停用排程工作：{e}", uk: "Перевірку вимкнено, але завдання не вимкнено: {e}", es: "Comprobaciones desactivadas, pero no se pudo desactivar la tarea: {e}"));
        }
        let msg = t!("автообновление отключено", "automatic updates disabled", ja: "自動更新を無効にしました", pt: "atualizações automáticas desativadas", zh: "已禁用自动更新", es: "actualizaciones automáticas desactivadas", tw: "已停用自動更新", uk: "автооновлення вимкнено").to_string();
        log(&format!("autoupdate: {msg}"));
        Ok(msg)
    }
}

/// Keeps `WinRust Updater.exe` and its Start Menu shortcut mutually exclusive with `rust-settings`:
/// - When `rust-settings` IS installed: removes `WinRust Updater.exe` (or moves it aside to `.old` if running)
///   and deletes the `WinRust Updater` Start Menu shortcut so Settings handles all updates.
/// - When `rust-settings` is NOT installed (and at least one plugin is installed): creates or swap-updates
///   `WinRust Updater.exe` from `source_exe` when missing or different, and ensures the `WinRust Updater`
///   Start Menu shortcut exists.
pub(crate) fn sync_updater_presence(source_exe: &Path) {
    let upd_exe = i18n::install::updater_exe();
    let lnk = start_lnk(UPDATER_LNK);
    // A build that does not update itself has no use for the updater window: what an older install put there goes,
    // together with the `winrust-update:` address that started it.
    if i18n::install::settings_installed() || !UPDATES_ENABLED {
        remove_start_lnk(UPDATER_LNK);
        // the copy that was moved aside while it ran goes as soon as it can: no later update run sweeps it up here
        let old = PathBuf::from(format!("{}.old", upd_exe.display()));
        let _ = fs::remove_file(&old);
        if upd_exe.is_file() && fs::remove_file(&upd_exe).is_err() {
            let _ = fs::rename(&upd_exe, &old);
        }
        notify_ui::refresh_toast_if_registered();
        return;
    }
    if !PLUGINS.iter().any(|p| (p.installed)()) {
        return;
    }
    let plan = swap::plan_updater_sync(source_exe, &upd_exe, &lnk);
    match plan.binary {
        swap::BinarySync::Keep => {}
        swap::BinarySync::Copy => soft("WinRust Updater.exe", put(source_exe, &upd_exe)),
        swap::BinarySync::Swap => soft("WinRust Updater.exe", swap::swap_all(source_exe, std::slice::from_ref(&upd_exe))),
    }
    if plan.write_shortcut {
        let target = if upd_exe.is_file() { upd_exe } else { self_exe() };
        soft(UPDATER_LNK, shortcut(&lnk, &target, "--updater"));
    }
    notify_ui::refresh_toast_if_registered();
}

/// Ends and removes the WinRust-update task. Missing is fine: both results are ignored.
pub(super) fn remove_watch_task() {
    let _ = crate::task::stop(TASK);
    let _ = crate::task::delete(TASK);
}

pub(super) fn register_watch_task() -> Result<(), String> {
    if !UPDATES_ENABLED {
        remove_watch_task(); // never registered in this build, and one from an older install does not stay
        return Ok(());
    }
    let upd_exe = i18n::install::updater_exe();
    // On v0.8.8+ `WinRust.exe` itself carries `autoupdate watch`, so removing `WinRust Updater.exe` when
    // `rust-settings` is installed never breaks the scheduled task. Fall back to `WinRust Updater.exe` only
    // when `WinRust.exe` is missing or an older pre-updater release.
    let self_outdated = fs::read_to_string(version_file()).ok().is_some_and(|s| marker_outdated(&s, current()));
    let watch_exe = if !i18n::install::settings_installed() && upd_exe.is_file() && (!self_exe().is_file() || self_outdated) {
        upd_exe
    } else {
        self_exe()
    };
    // SYSTEM: writes Program Files without asking. The minute differs from PC to PC, so they do not all ask GitHub at once.
    crate::task::Task { name: TASK, exe: &watch_exe, args: "autoupdate watch", user: None, highest: true, when: crate::task::When::Hourly(now_secs() / 60 % 60) }.register()
}

pub(super) fn enable() -> Result<(), String> {
    if !UPDATES_ENABLED {
        // First, before anything below can fail and return: the task of an older install runs that install's updater
        // as SYSTEM every hour, and it would put that project's releases back over this build.
        remove_watch_task();
    }
    let me = env::current_exe().map_err(|e| e.to_string())?;
    fs::create_dir_all(home()).map_err(|e| e.to_string())?;
    let same = me.canonicalize().ok().zip(self_exe().canonicalize().ok()).is_some_and(|(a, b)| a == b);
    // a long-ago downloaded installer must not replace a newer updater: version.txt would go on calling it current.
    // Only while there is an updater to keep: a build that does not update itself always installs itself, so that
    // the copy in Program Files (which "Installed apps" runs to uninstall) is never a newer one from somewhere else.
    let newer = fs::read_to_string(version_file()).ok().filter(|s| UPDATES_ENABLED && self_exe().is_file() && marker_outdated(current(), s));
    if !same && newer.is_none() {
        // not `me` by path: the folder this installer was started from is the user's (see own_image.rs). Compared
        // first, through the same kind of handle: this runs after every install and the copy is the whole installer.
        if !own_image::same_as(&self_exe())? {
            let own = own_image::stage(&home())?;
            place_own(own.path(), &self_exe(), &put)?;
        }
        // installed by hand over an older release (or fresh install with no marker yet): keep version.txt current (#836)
        let marker = version_file();
        let existing = fs::read_to_string(&marker).ok();
        if existing.as_deref().is_none_or(|s| s.trim().is_empty() || marker_outdated(s, current()) || (!UPDATES_ENABLED && s.trim() != current())) {
            soft("version.txt", fs::write(&marker, current()).map_err(|e| e.to_string()));
        }
    }
    let exe = self_exe().display().to_string();
    let uninstall = format!("\"{exe}\" rollback --yes");
    let vals = [("DisplayName", "REG_SZ", "WinRust"), ("DisplayVersion", "REG_SZ", env!("CARGO_PKG_VERSION")), ("Publisher", "REG_SZ", "WinRust (self-built fork)"), ("DisplayIcon", "REG_SZ", &exe), ("UninstallString", "REG_SZ", &uninstall), ("NoModify", "REG_DWORD", "1"), ("NoRepair", "REG_DWORD", "1")];
    for (name, kind, data) in vals {
        soft(t!("нет записи в «Установленных приложениях»", "no entry in Installed apps", ja: "インストール済みアプリに登録されませんでした", pt: "sem entrada em Aplicativos instalados", zh: "未添加到“已安装的应用”", es: "no hay entrada en Aplicaciones instaladas", de: "kein Eintrag unter „Installierte Apps“", fr: "aucune entrée dans les applications installées", tr: "Yüklü uygulamalar listesinde kayıt yok", tw: "「已安裝的應用程式」中沒有項目", uk: "немає запису в «Установлених програмах»"), run("reg", &["add", ARP, "/v", name, "/t", kind, "/d", data, "/f"]));
    }
    if let Some(v) = &newer {
        sync_arp_version(v); // the loop above wrote this older copy's version
    }
    // The installed copy is now this program (placed above, or it runs from there) or a newer one that was kept:
    // either way it is the source for `WinRust Updater.exe`, and it lies in a folder only administrators can write.
    sync_updater_presence(&self_exe());
    if !UPDATES_ENABLED {
        remove_watch_task();
        return Ok(());
    }
    if !autoupdate_enabled() {
        return crate::task::set_enabled(TASK, false);
    }
    register_watch_task()
}
