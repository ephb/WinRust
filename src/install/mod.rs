//! Install logic, shared by the window and the command line so both do exactly the same thing:
//! process/registry helpers, the embedded payload, and one file per plugin with its install/uninstall pair.
use crate::*;
mod checks;
mod explorer;
mod helper;
mod journal;
mod put;
mod rights;
mod search;
mod session;
mod sid;
mod spotify;
mod taskmgr;
mod tools;
mod topbar;
mod trial;
mod wintools_links;
pub(crate) use {explorer::*, helper::*, journal::*, put::*, rights::*, search::*, session::*, sid::*, spotify::*, taskmgr::*, tools::*, topbar::*, trial::*};

pub(crate) fn out(prog: &str, args: &[&str]) -> Result<String, String> {
    // reg.exe: HKCU means the signed-in user's, not the elevated account's (see session.rs)
    let owned: Vec<String> = if prog == "reg" { i18n::reg::user_args(args) } else { args.iter().map(|a| a.to_string()).collect() };
    let o = Command::new(winrust_common::launch::system_program(prog)).args(&owned).creation_flags(0x0800_0000).output().map_err(|e| format!("{prog}: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(format!("{prog} {}: {}{}", owned.join(" "), String::from_utf8_lossy(&o.stdout).trim(), String::from_utf8_lossy(&o.stderr).trim()))
    }
}

pub(crate) fn run(prog: &str, args: &[&str]) -> Result<(), String> {
    out(prog, args).map(|_| ())
}

// Non-fatal failures of one install: shown as a count in the status line, spelled out in install.log.
pub(crate) static WARN: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) fn soft(what: &str, r: Result<(), String>) {
    if let Err(e) = r {
        WARN.lock().unwrap().push(format!("{what}: {e}"));
    }
}

/// Starts a program that was just installed, with the desktop user's normal token (`launch::program`). There is no
/// such token to borrow when UAC was answered with another administrator's account or the installer runs as SYSTEM:
/// the program is then not started at all, never with the installer's rights, and that is said, not assumed.
pub(crate) fn start_now(exe: &Path) {
    if !winrust_common::launch::program(&exe.to_string_lossy()) {
        let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        soft(&name, Err(t!("не запущен сейчас: запустится при следующем входе в систему", "was not started now: it starts at the next sign-in", ja: "今は起動されませんでした: 次回のサインイン時に起動します", pt: "não foi iniciado agora: inicia no próximo início de sessão", zh: "现在未启动：下次登录时启动", es: "no se inició ahora: se iniciará en el próximo inicio de sesión", de: "wurde jetzt nicht gestartet: Start bei der nächsten Anmeldung", fr: "n’a pas été démarré maintenant : il démarrera à la prochaine ouverture de session", tr: "şimdi başlatılmadı: bir sonraki oturum açmada başlar", tw: "目前未啟動：下次登入時啟動", uk: "не запущено зараз: запуститься під час наступного входу").into()));
    }
}

pub(crate) fn program_data() -> PathBuf {
    PathBuf::from(winrust_common::launch::program_data_dir())
}

/// Start Menu shortcut: search and the bar's Start panel list Start Menu shortcuts only.
pub(crate) fn start_lnk(name: &str) -> PathBuf {
    program_data().join(format!(r"Microsoft\Windows\Start Menu\Programs\{name}.lnk"))
}

/// Windows PowerShell for the installer's own few scripts (shortcuts, the restore point). It runs with the installer's
/// rights, so the commands it loads by themselves come only from the modules Windows ships: left to its defaults it
/// also looks in `Documents\WindowsPowerShell\Modules` of the account, where any program of the user's can put one.
pub(crate) fn powershell(script: &str) -> Result<(), String> {
    let modules = format!(r"{}\WindowsPowerShell\v1.0\Modules", winrust_common::launch::system32_dir());
    let o = Command::new(winrust_common::launch::system_program("powershell")).env("PSModulePath", modules).args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(0x0800_0000).output().map_err(|e| format!("powershell: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("powershell: {}{}", String::from_utf8_lossy(&o.stdout).trim(), String::from_utf8_lossy(&o.stderr).trim()))
    }
}

pub(crate) fn shortcut(lnk: &Path, target: &Path, args: &str) -> Result<(), String> {
    // every piece is a quoted PowerShell string of its own: an apostrophe in a path cannot end it
    let q = |s: std::path::Display| checks::ps_quote(&s.to_string());
    powershell(&format!("$s=(New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath={}; $s.Arguments={}; $s.Save()", q(lnk.display()), q(target.display()), checks::ps_quote(args)))
}

/// `%ProgramData%\plugin-launcher`: the install log and the overlay's shortcut. `%ProgramData%` lets every user make
/// folders, and whoever made this one first would own it: the lines the installer appends, and the shortcut it later
/// has opened, would go wherever that user points them. So the folder is made with its owner and permissions in one
/// step, and one that is already there is taken over only when it is an administrators' folder closed to everybody
/// else; any other is replaced (`MachineDir`). Checked before every use, not once: a process can run for hours.
/// None when the folder cannot be made safe; nothing is written then.
pub(crate) fn log_dir() -> Option<PathBuf> {
    static CLEANED: AtomicBool = AtomicBool::new(false);
    let parent = program_data();
    let dir = winrust_common::secure::MachineDir { parent: &parent, name: "plugin-launcher", users_read: true, user_writable: &[] };
    // the first time what is inside is gone through as well (links and files a user owns go); after that the folder's
    // own state is what can still change
    if !(CLEANED.load(Relaxed) && dir.trusted()) {
        CLEANED.store(dir.harden().is_ok(), Relaxed);
    }
    CLEANED.load(Relaxed).then(|| dir.path())
}

pub(crate) fn log(s: &str) {
    let Some(d) = log_dir() else { return };
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // shortcut: unix seconds, no date formatting; upgrade if the log gets read by humans a lot.
    // Through the folder's handle: a link under the log's name is refused, not followed. Started anew above 8 MB.
    let _ = winrust_common::secure::Dir::open_trusted(&d).and_then(|dir| dir.append("install.log", format!("[{t}] {s}\n").as_bytes(), 8 << 20));
}

pub(crate) fn reg_dword(key: &str, name: &str) -> Option<u32> {
    i18n::reg::dword(&out("reg", &["query", key, "/v", name]).ok()?)
}

/// A REG_SZ (or any string-like) value as text.
pub(crate) fn reg_str(key: &str, name: &str) -> Option<String> {
    i18n::reg::value(&out("reg", &["query", key, "/v", name]).ok()?).map(|(_, d)| d.to_string())
}

include!(concat!(env!("OUT_DIR"), "/payload.rs")); // PAYLOAD: the exes listed in payload.txt, embedded by build.rs

/// Update without rebuilding the launcher, for development: in a debug build started from cargo's `target\debug` or
/// `target\release`, an exe in the repository's `payload\` (two levels up) wins over the embedded copy.
///
/// A release build never looks outside itself. A folder layout is no proof of anything: anybody can make a
/// `target\release` with a `payload\` next to it, and a source checkout is writable by every program of its user. An
/// installer started from there would unpack those exes, unchecked, into Program Files, the redirects and the logon
/// tasks. What a release installs is what it was built with.
pub(crate) fn disk_payload() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let exe = env::current_exe().ok()?;
    let d = exe.parent()?;
    (d.ends_with(r"target\debug") || d.ends_with(r"target\release")).then(|| d.join(r"..\..\payload")).filter(|p| p.is_dir())
}

/// Unpacks the `need`ed bundled plugins, runs `f` on them, deletes them. The folder is under Program Files (admin-only writable),
/// not %TEMP%: a user-level process must not be able to swap an exe that is about to be installed as a SYSTEM task.
pub(crate) fn with_payload<T>(need: &[&str], f: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let d = program_files().join(format!("plugin-launcher-tmp-{}", std::process::id()));
    fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let disk = disk_payload();
    let unpack = |n: &&str| -> Result<(), String> {
        let bytes = PAYLOAD.iter().find(|(m, _)| m == n).ok_or(tf!("нет {n} в сборке", "{n} is missing from the build", ja: "{n} がビルドに含まれていません", pt: "{n} não está na compilação", zh: "构建中缺少 {n}", es: "falta {n} en la compilación", de: "{n} fehlt im Build", fr: "{n} est absent de la compilation", tr: "Derlemede {n} eksik", tw: "組建中缺少 {n}", uk: "{n} відсутній у збірці"))?.1;
        match disk.as_ref().map(|p| p.join(n)).filter(|p| p.is_file()) {
            Some(src) => {
                log(&tf!("{n}: из {}", "{n}: from {}", ja: "{n}: {} から", pt: "{n}: de {}", zh: "{n}：来自 {}", es: "{n}: desde {}", de: "{n}: aus {}", fr: "{n} : depuis {}", tr: "{n}: buradan {}", tw: "{n}：來自 {}", uk: "{n}: з {}", src.display()));
                fs::copy(src, d.join(n)).map(|_| ())
            }
            None => fs::write(d.join(n), bytes),
        }
        .map_err(|e| tf!("распаковка {n}: {e}", "unpacking {n}: {e}", ja: "{n} を展開中: {e}", pt: "descompactando {n}: {e}", zh: "正在解压 {n}：{e}", es: "desempaquetando {n}: {e}", de: "{n} wird entpackt: {e}", fr: "décompression de {n} : {e}", tr: "çıkarılıyor {n}: {e}", tw: "正在解壓縮 {n}：{e}", uk: "розпакування {n}: {e}"))
    };
    let r = need.iter().try_for_each(unpack).and_then(|_| f(&d));
    let _ = fs::remove_dir_all(&d);
    r
}

pub(crate) fn program_files() -> PathBuf {
    PathBuf::from(winrust_common::launch::program_files_dir())
}

// shortcut: Windows makes at most one restore point per 24 h and it needs System Protection on; failures are ignored.
pub(crate) fn checkpoint() -> Result<(), String> {
    // a stuck System Restore must not hold the whole install (#331); powershell is left to finish on its own
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(powershell("Checkpoint-Computer -Description 'Plugin Launcher' -RestorePointType MODIFY_SETTINGS")));
    rx.recv_timeout(std::time::Duration::from_secs(120)).unwrap_or_else(|_| Err("Checkpoint-Computer: > 120 s".into()))
}

// Shared by the window and the command line, so both do exactly the same thing.
pub(crate) fn install_plugin(i: usize) -> Result<String, String> {
    let p = &PLUGINS[i];
    let (inst, uninst) = p.actions.ok_or(t!("установка недоступна", "installation is not available", ja: "インストールは利用できません", pt: "a instalação não está disponível", zh: "安装不可用", es: "la instalación no está disponible", de: "Installation nicht verfügbar", fr: "l’installation n’est pas disponible", tr: "yükleme maalesef mevcut değil", tw: "安裝功能無法使用", uk: "установлення недоступне"))?;
    init().inspect_err(|e| log(&tf!("{}: ОШИБКА {e}", "{}: ERROR {e}", ja: "{}: エラー {e}", pt: "{}: ERRO {e}", zh: "{}：错误 {e}", es: "{}: ERROR {e}", de: "{}: FEHLER {e}", fr: "{} : ERREUR {e}", tr: "{}: HATA {e}", tw: "{}：錯誤 {e}", uk: "{}: ПОМИЛКА {e}", p.name)))?; // before anything is written: no user, no install
    let was = (p.installed)(); // already installed = an update: a failure must not remove the working copy
    drop_update_task(); // an older install's hourly SYSTEM updater must not replace files while this one works, or outlive a failure
    WARN.lock().unwrap().clear();
    // the folder the programs share their settings in: an administrators' folder before any of them reads from it
    soft(r"%ProgramData%\WinRust", winrust_common::style::harden_data_dir().map_err(|e| e.to_string()));
    // one per run is enough: Windows keeps at most one a day, and each try starts PowerShell
    static POINT: AtomicBool = AtomicBool::new(false);
    if !POINT.swap(true, Relaxed) {
        soft(t!("точка восстановления не создана", "restore point was not created", ja: "復元ポイントを作成できませんでした", pt: "o ponto de restauração não foi criado", zh: "未创建还原点", es: "no se creó el punto de restauración", de: "Wiederherstellungspunkt wurde nicht erstellt", fr: "le point de restauration n’a pas été créé", tr: "geri yükleme noktası oluşturulmadı", tw: "未建立還原點", uk: "точку відновлення не створено"), checkpoint());
    }
    let done = inst();
    // whether it worked or not: an older install's no-prompt administrator tasks do not outlive this run
    drop_standing_rights();
    if let Err(e) = done {
        log(&tf!("{}: ОШИБКА {e}", "{}: ERROR {e}", ja: "{}: エラー {e}", pt: "{}: ERRO {e}", zh: "{}：错误 {e}", es: "{}: ERROR {e}", de: "{}: FEHLER {e}", fr: "{} : ERREUR {e}", tr: "{}: HATA {e}", tw: "{}：錯誤 {e}", uk: "{}: ПОМИЛКА {e}", p.name));
        if was {
            return Err(e);
        }
        let rollback = match uninst() {
            Ok(()) => t!("автоматический откат завершён", "automatic rollback completed", ja: "自動ロールバックが完了しました", pt: "reversão automática concluída", zh: "自动回滚已完成", es: "reversión automática completada", de: "automatisches Zurücksetzen abgeschlossen", fr: "la restauration automatique est terminée", tr: "otomatik geri yüklersin diye halletik", tw: "自動復原已完成", uk: "автоматичний відкат завершено").to_string(),
            Err(u) => tf!("ошибка автоматического отката: {u}", "automatic rollback failed: {u}", ja: "自動ロールバックに失敗しました: {u}", pt: "a reversão automática falhou: {u}", zh: "自动回滚失败：{u}", es: "falló la reversión automática: {u}", de: "automatisches Zurücksetzen fehlgeschlagen: {u}", fr: "échec de la restauration automatique : {u}", tr: "otomatik yüklersin diye yapacaktık hata aldık: {u}", tw: "自動復原失敗：{u}", uk: "помилка автоматичного відкату: {u}"),
        };
        log(&format!("{}: {rollback}", p.name));
        return Err(format!("{e} ({rollback})"));
    }
    updater_settle(); // first install: the entry in "Installed apps" and the installer's own copy appear (a failure is a warning)
    let w = WARN.lock().unwrap().clone();
    log(&format!("{}: {} {}", p.name, if was { t!("обновлён", "updated", ja: "更新済み", pt: "atualizado", zh: "已更新", es: "actualizado", de: "aktualisiert", fr: "mis à jour", tr: "güncellendi", tw: "已更新", uk: "оновлено") } else { t!("установлен", "installed", ja: "インストール済み", pt: "instalado", zh: "已安装", es: "instalado", de: "installiert", fr: "installé", tr: "yüklendi", tw: "已安裝", uk: "установлено") }, w.join(" | ")));
    let note = if w.is_empty() { String::new() } else { tf!(" Предупреждений: {} (см. %ProgramData%\\plugin-launcher\\install.log).", " Warnings: {} (see %ProgramData%\\plugin-launcher\\install.log).", ja: " 警告: {} 件 (%ProgramData%\\plugin-launcher\\install.log を参照)。", pt: " Avisos: {} (veja %ProgramData%\\plugin-launcher\\install.log).", zh: " 警告：{}（见 %ProgramData%\\plugin-launcher\\install.log）。", es: " Advertencias: {} (consulta %ProgramData%\\plugin-launcher\\install.log).", de: " Warnungen: {} (siehe %ProgramData%\\plugin-launcher\\install.log).", fr: " Avertissements : {} (voir %ProgramData%\\plugin-launcher\\install.log).", tr: " Uyarılar: {} (bkz. %ProgramData%\\plugin-launcher\\install.log).", tw: " 警告：{}（請參閱 %ProgramData%\\plugin-launcher\\install.log）。", uk: " Попереджень: {} (див. %ProgramData%\\plugin-launcher\\install.log).", w.len()) };
    Ok(format!("{} {}.{note}", p.name, if was { t!("обновлён", "updated", ja: "更新済み", pt: "atualizado", zh: "已更新", es: "actualizado", de: "aktualisiert", fr: "mis à jour", tr: "güncellendi", tw: "已更新", uk: "оновлено") } else { t!("установлен", "installed", ja: "インストール済み", pt: "instalado", zh: "已安装", es: "instalado", de: "installiert", fr: "installé", tr: "yüklendi", tw: "已安裝", uk: "установлено") }))
}

pub(crate) fn uninstall_plugin(i: usize) -> Result<String, String> {
    let p = &PLUGINS[i];
    let (_, uninst) = p.actions.ok_or(t!("удаление недоступно", "uninstall is not available", ja: "アンインストールは利用できません", pt: "a desinstalação não está disponível", zh: "卸载不可用", es: "la desinstalación no está disponible", de: "Deinstallation nicht verfügbar", fr: "la désinstallation n’est pas disponible", tr: "gerikaldırma'n mümkün değil", tw: "解除安裝功能無法使用", uk: "видалення недоступне"))?;
    WARN.lock().unwrap().clear();
    init_soft();
    drop_update_task();
    let done = uninst().inspect_err(|e| log(&tf!("{}: ОШИБКА удаления {e}", "{}: uninstall ERROR {e}", ja: "{}: アンインストール エラー {e}", pt: "{}: ERRO ao desinstalar {e}", zh: "{}：卸载错误 {e}", es: "{}: ERROR al desinstalar {e}", de: "{}: FEHLER bei der Deinstallation {e}", fr: "{} : ERREUR de désinstallation {e}", tr: "{}: kaldırma HATASI {e}", tw: "{}：解除安裝錯誤 {e}", uk: "{}: ПОМИЛКА видалення {e}", p.name)));
    drop_standing_rights();
    done?;
    updater_settle();
    let w = WARN.lock().unwrap().clone();
    log(&format!("{}: {} {}", p.name, t!("удалён", "removed", ja: "削除済み", pt: "removido", zh: "已移除", es: "quitado", de: "entfernt", fr: "supprimé", tr: "kaldırıldı", tw: "已移除", uk: "видалено"), w.join(" | ")));
    let note = if w.is_empty() { String::new() } else { tf!(" Предупреждений: {} (см. %ProgramData%\\plugin-launcher\\install.log).", " Warnings: {} (see %ProgramData%\\plugin-launcher\\install.log).", ja: " 警告: {} 件 (%ProgramData%\\plugin-launcher\\install.log を参照)。", pt: " Avisos: {} (veja %ProgramData%\\plugin-launcher\\install.log).", zh: " 警告：{}（见 %ProgramData%\\plugin-launcher\\install.log）。", es: " Advertencias: {} (consulta %ProgramData%\\plugin-launcher\\install.log).", de: " Warnungen: {} (siehe %ProgramData%\\plugin-launcher\\install.log).", fr: " Avertissements : {} (voir %ProgramData%\\plugin-launcher\\install.log).", tr: " Uyarılar: {} (bkz. %ProgramData%\\plugin-launcher\\install.log).", tw: " 警告：{}（請參閱 %ProgramData%\\plugin-launcher\\install.log）。", uk: " Попереджень: {} (див. %ProgramData%\\plugin-launcher\\install.log).", w.len()) };
    Ok(tf!("{} удалён.{note}", "{} removed.{note}", ja: "{} を削除しました。{note}", pt: "{} removido.{note}", zh: "{} 已移除。{note}", es: "{} quitado.{note}", de: "{} entfernt.{note}", fr: "{} supprimé.{note}", tr: "{} kaldırıldı.{note}", tw: "{} 已移除。{note}", uk: "{} видалено.{note}", p.name))
}

/// Something of the plugin is still there although its main exe is gone (an antivirus took it): it must stay removable.
pub(crate) fn leftovers(name: &str) -> bool {
    let dir = match name {
        // its uninstall replays the journal; a folder alone proves nothing
        "rust-search" => return program_files().join(r"WinRust\journal\rust-search.txt").is_file(),
        // Task Manager is Windows' own again, but what the Speed page switched on could not be undone yet
        "rtaskmgr-win32" => return tm_dir().join("rtaskmgr-win32.exe").is_file(),
        "view-bar-spotify" => return vbs_leftovers(),
        "topbar" => bar_dir(),
        "wiztree" => wz_dir(),
        "photoview" => pv_dir(),
        "rust-settings" => st_dir(),
        "rust-shortcuts" => ks_dir(),
        "rust-explorer-app" => files_dir(),
        "wintools" => wt_dir(), // Notepad and the rest are still redirected to the exe that is gone
        "purge" => pu_dir(),
        _ => return false,
    };
    dir.is_dir()
}

pub(crate) fn rollback() -> Result<String, String> {
    WARN.lock().unwrap().clear();
    init_soft();
    drop_update_task();
    // reverse install order: rust-explorer (which switched Explorer off) goes before topbar, else the session is left with no panel and no shell
    let errs: Vec<String> = PLUGINS.iter().rev().filter(|p| (p.installed)() || leftovers(p.name)).filter_map(|p| p.actions.and_then(|a| a.1().err().map(|e| format!("{}: {e}", p.name)))).collect();
    drop_standing_rights();
    updater_settle(); // nothing left: the installer copy and the entry in "Installed apps" go too
    let warnings = WARN.lock().unwrap().join(" | ");
    let note = if warnings.is_empty() { "" } else {
        log(&format!("rollback: {warnings}"));
        t!(" Есть предупреждения (см. %ProgramData%\\plugin-launcher\\install.log).", " See warnings in %ProgramData%\\plugin-launcher\\install.log.", ja: " 警告は %ProgramData%\\plugin-launcher\\install.log を参照してください。", pt: " Veja os avisos em %ProgramData%\\plugin-launcher\\install.log.", zh: " 警告请见 %ProgramData%\\plugin-launcher\\install.log。", es: " Consulta las advertencias en %ProgramData%\\plugin-launcher\\install.log.", de: " Warnungen siehe %ProgramData%\\plugin-launcher\\install.log.", fr: " Voir les avertissements dans %ProgramData%\\plugin-launcher\\install.log.", tr: " %ProgramData%\\plugin-launcher\\install.log dosyasındaki uyarıları inceleyin.", tw: " 請參閱 %ProgramData%\\plugin-launcher\\install.log 中的警告。", uk: " Див. попередження у %ProgramData%\\plugin-launcher\\install.log.")
    };
    if errs.is_empty() {
        Ok(tf!("Все плагины удалены.{note}", "All plugins removed.{note}", ja: "すべてのプラグインを削除しました。{note}", pt: "Todos os plugins foram removidos.{note}", zh: "所有插件已移除。{note}", es: "Se quitaron todos los plugins.{note}", de: "Alle Plugins entfernt.{note}", fr: "Tous les composants ont été supprimés.{note}", tr: "Bütün pluginler yok edildi 💥.{note}", tw: "所有外掛程式已移除。{note}", uk: "Усі плагіни видалено.{note}"))
    } else {
        Err(format!("{}{note}", errs.join("; ")))
    }
}
