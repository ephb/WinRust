use crate::sys;
use std::{path::Path, sync::Mutex};
use super::Id;

static PROFILE_LOCK: Mutex<()> = Mutex::new(());

// ---------- профили ----------

/// (имя процесса, аргументы для запуска обратно; None — не запускать: помощник или пакетное приложение, оно встанет само)
type ProcSpec = (&'static str, Option<&'static str>);

const GAME_SVCS: &[&str] = &["wuauserv", "BITS", "DoSvc", "UsoSvc", "Spooler", "WSearch", "DiagTrack", "MapsBroker", "WerSvc"];
pub(super) const GAME_PROCS: &[ProcSpec] = &[
    ("onedrive.exe", Some("/background")),
    ("teams.exe", None),
    ("ms-teams.exe", None),
    ("dropbox.exe", Some("/systemstartup")),
    ("googledrivefs.exe", Some("")),
    ("phoneexperiencehost.exe", None),
    ("widgets.exe", None),
    ("adobecollabsync.exe", None),
    ("creative cloud.exe", None),
];
const WORK_SVCS: &[&str] = &["Steam Client Service", "XblAuthManager", "XblGameSave", "XboxNetApiSvc", "EABackgroundService", "EpicOnlineServices"];
pub(super) const WORK_PROCS: &[ProcSpec] = &[
    ("steam.exe", Some("-silent")),
    ("steamwebhelper.exe", None),
    ("epicgameslauncher.exe", Some("-silent")),
    ("epicwebhelper.exe", None),
    ("battle.net.exe", Some("")),
    ("eadesktop.exe", Some("")),
    ("upc.exe", Some("")),
    ("galaxyclient.exe", Some("")),
    ("overwolf.exe", None),
    ("xboxpcapp.exe", None),
    ("gamebar.exe", None),
    ("gamebarftserver.exe", None),
];

/// The undo list, `%ProgramData%\WinRust\profile.txt`: read and written through `crate::trusted` only.
const PROFILE_FILE: &str = "profile.txt";

/// A saved profile: which one, the services it stopped, the commands that start its programs again.
pub(super) type Profile = (Id, Vec<String>, Vec<String>);

/// Файл профиля: первая строка game/work, дальше `svc|<имя>` (остановлено нами) и `run|<команда>` (закрыто нами).
pub fn parse_profile(text: &str) -> Option<Profile> {
    let mut lines = text.lines();
    let id = match lines.next()?.trim() {
        "game" => Id::Game,
        "work" => Id::Work,
        _ => return None,
    };
    let (mut svcs, mut runs) = (vec![], vec![]);
    for l in lines {
        if let Some(s) = l.strip_prefix("svc|") {
            svcs.push(s.to_string());
        } else if let Some(r) = l.strip_prefix("run|") {
            runs.push(r.to_string());
        }
    }
    Some((id, svcs, runs))
}

pub(super) fn profile_text(id: Id, svcs: &[&str], runs: &[String]) -> String {
    let mut text = format!("{}\n", id.key());
    for s in svcs {
        text += &format!("svc|{s}\n");
    }
    for r in runs {
        text += &format!("run|{r}\n");
    }
    text
}

/// A service a profile can have stopped: only those are started again from the file.
fn known_service(name: &str) -> bool {
    GAME_SVCS.iter().chain(WORK_SVCS).any(|s| s.eq_ignore_ascii_case(name))
}

/// The program of a `run|` line, when the line has the shape `profile_on` writes: `"<path>"` and what follows.
fn run_parts(cmd: &str) -> Option<(&str, &str)> {
    cmd.strip_prefix('"')?.split_once('"')
}

/// A command a profile can have saved: `"<absolute path>\<a program of the lists>"` with exactly the arguments the
/// list gives for it. Nothing else is ever started from the file, whoever wrote it.
pub(super) fn known_run(cmd: &str) -> bool {
    let Some((exe, rest)) = run_parts(cmd) else { return false };
    let path = Path::new(exe);
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
    path.is_absolute() && GAME_PROCS.iter().chain(WORK_PROCS).any(|(proc, again)| {
        *proc == name && again.is_some_and(|args| if args.is_empty() { rest.is_empty() } else { rest.strip_prefix(' ') == Some(args) })
    })
}

/// Only what `profile_on` could have written stays (see `known_service`, `known_run`).
pub(super) fn vetted((id, svcs, runs): Profile) -> Profile {
    (id, svcs.into_iter().filter(|s| known_service(s)).collect(), runs.into_iter().filter(|r| known_run(r)).collect())
}

/// profile.txt names services and programs that are started with administrator rights behind them, so it counts only
/// as an administrators' file in an administrators' folder, checked on the handle it is read from (`trusted::read`):
/// the owner alone says little, since a file can be hard-linked or moved under this name.
fn read_profile() -> Option<Profile> {
    let text = String::from_utf8(crate::trusted::read(PROFILE_FILE, 64 << 10)?).ok()?;
    parse_profile(&text).map(vetted)
}

/// The undo list: written again while services are already stopped, so the old one must survive a failed write
/// (`trusted::write` replaces the file in one step). `None` removes it.
fn save_profile(text: Option<&str>) -> Result<(), String> {
    match text {
        Some(t) => crate::trusted::write(PROFILE_FILE, t.as_bytes()),
        None => crate::trusted::remove(PROFILE_FILE),
    }
    .map_err(|e| e.to_string())
}

pub(super) fn active_profile() -> Option<Id> {
    read_profile().map(|p| p.0)
}

/// Все процессы: (PID, имя в нижнем регистре, путь к exe).
pub(super) fn processes() -> Vec<(u32, String, Option<String>)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut s) = System::new() else { return vec![] };
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    s.processes().iter().map(|(pid, p)| (pid.as_u32(), p.name().to_string_lossy().to_lowercase(), p.exe().map(|e| e.display().to_string()))).collect()
}

pub(super) fn pick_donors<'a>(procs: impl IntoIterator<Item = (u32, &'a str)>) -> Vec<u32> {
    let mut sihost = vec![];
    let mut explorer = vec![];
    for (pid, name) in procs {
        if name.eq_ignore_ascii_case("sihost.exe") {
            sihost.push(pid);
        } else if name.eq_ignore_ascii_case("explorer.exe") {
            explorer.push(pid);
        }
    }
    sihost.extend(explorer);
    sihost
}

/// Доноры токена без повышения для возврата приложений: сначала sihost.exe, затем explorer.exe.
pub(super) fn donor_pids() -> Vec<u32> {
    let procs = processes();
    pick_donors(procs.iter().map(|(pid, name, _)| (*pid, name.as_str())))
}

pub(super) fn profile_on(id: Id, donors: &[u32]) -> Result<String, String> {
    let _guard = PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if active_profile().is_some() {
        profile_off_inner(donors)?;
    }
    let (svcs, procs) = if id == Id::Game { (GAME_SVCS, GAME_PROCS) } else { (WORK_SVCS, WORK_PROCS) };
    let running: Vec<String> = sys::services().into_iter().filter(|s| s.running).map(|s| s.name).collect();
    let svcs: Vec<&str> = svcs.iter().copied().filter(|s| running.iter().any(|r| r.eq_ignore_ascii_case(s))).collect();
    // (pid, имя, команда для запуска обратно)
    let targets: Vec<(u32, String, Option<String>)> = processes()
        .into_iter()
        .filter_map(|(pid, name, exe)| {
            let (_, again) = procs.iter().find(|p| p.0 == name)?;
            let cmd = again.zip(exe).map(|(args, exe)| if args.is_empty() { format!("\"{exe}\"") } else { format!("\"{exe}\" {args}") });
            Some((pid, name, cmd))
        })
        .collect();
    let add = |runs: &mut Vec<String>, cmd: &String| {
        if !runs.contains(cmd) {
            runs.push(cmd.clone());
        }
    };
    // файл отмены — до изменений: не записался (или нас прервали), значит, ничего не тронуто без следа
    let mut runs: Vec<String> = vec![];
    targets.iter().filter_map(|t| t.2.as_ref()).for_each(|c| add(&mut runs, c));
    save_profile(Some(&profile_text(id, &svcs, &runs)))?;
    let stopped: Vec<&str> = svcs.into_iter().filter(|s| sys::service_ctl(s, false).is_ok()).collect();
    let mut closed = 0;
    runs.clear();
    for (pid, name, cmd) in &targets {
        // the list is a moment old: only a process that still is that program is ended
        if sys::kill_named(*pid, name) {
            closed += 1;
            if let Some(c) = cmd {
                add(&mut runs, c);
            }
        }
    }
    save_profile(Some(&profile_text(id, &stopped, &runs)))?;
    let stopped = stopped.len();
    Ok(tf!("остановлено служб: {stopped}, закрыто процессов: {closed}", "{stopped} services stopped, {closed} processes closed", ja: "{stopped} 個のサービスを停止、{closed} 個のプロセスを終了しました", pt: "{stopped} serviços parados, {closed} processos fechados", zh: "已停止 {stopped} 个服务，关闭 {closed} 个进程", es: "{stopped} servicios detenidos, {closed} procesos cerrados", de: "{stopped} Dienste beendet, {closed} Prozesse geschlossen", fr: "{stopped} services arrêtés, {closed} processus fermés", tr: "{stopped} hizmet durduruldu, {closed} işlem kapatıldı", tw: "已停止 {stopped} 項服務，關閉 {closed} 個處理程序", uk: "зупинено служб: {stopped}, закрито процесів: {closed}"))
}

fn launch_app(donors: &[u32], cmd: &str) -> bool {
    if sys::run_unelevated(donors, cmd) {
        return true;
    }
    // без донора: программа запускается с обычными правами, но без аргументов
    run_parts(cmd).is_some_and(|(exe, _)| winrust_common::launch::program(exe))
}

/// A service that will not start on any later try either (disabled, removed, being removed): its row is dropped, or
/// the profile could never be switched off and the task manager never uninstalled.
fn gone_for_good(code: u32) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_SERVICE_DISABLED, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE};
    [ERROR_SERVICE_DISABLED, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE].contains(&code)
}

/// Switches the saved profile off. `save` keeps what could not be started (`Some(text)`) or removes the list (`None`).
pub(super) fn profile_off_with(
    saved: Option<Profile>,
    mut save: impl FnMut(Option<&str>) -> Result<(), String>,
    mut start_svc: impl FnMut(&str) -> Result<(), u32>,
    mut start_app: impl FnMut(&str) -> bool,
) -> Result<String, String> {
    use windows_sys::Win32::Foundation::ERROR_SERVICE_ALREADY_RUNNING;
    let Some((id, svcs, runs)) = saved else {
        return Ok(t!("профиль не был включён", "no profile was on", ja: "オンのプロファイルはありませんでした", pt: "nenhum perfil estava ligado", zh: "当时没有启用任何配置", es: "no había ningún perfil activo", de: "kein Profil war aktiv", fr: "aucun profil n’était activé", tr: "açık profil yoktu", tw: "目前未啟用任何設定檔", uk: "жоден профіль не був увімкнений").into());
    };
    let mut started = 0usize;
    let mut failed_svcs: Vec<&str> = vec![];
    for s in &svcs {
        match start_svc(s) {
            Ok(()) => started += 1,
            Err(code) if code == ERROR_SERVICE_ALREADY_RUNNING || gone_for_good(code) => {}
            Err(_) => failed_svcs.push(s.as_str()),
        }
    }
    let mut launched = 0usize;
    let mut failed_runs: Vec<String> = vec![];
    for r in &runs {
        if start_app(r) {
            launched += 1;
        } else {
            failed_runs.push(r.clone());
        }
    }
    if !failed_svcs.is_empty() || !failed_runs.is_empty() {
        save(Some(&profile_text(id, &failed_svcs, &failed_runs)))?;
        let (fs, fa) = (failed_svcs.len(), failed_runs.len());
        return Err(tf!("не удалось запустить служб: {fs}, программ: {fa} (оставлены для повтора)", "failed to start {fs} services and {fa} programs (kept to retry)", ja: "{fs} 個のサービスと {fa} 個のプログラムを再起動できませんでした (再試行のため保持)", pt: "falha ao iniciar {fs} serviços e {fa} programas (mantidos para tentar de novo)", zh: "{fs} 个服务和 {fa} 个程序未能重新启动（已保留以便重试）", es: "no se pudieron iniciar {fs} servicios y {fa} programas (se conservan para reintentar)", de: "{fs} Dienste und {fa} Programme konnten nicht gestartet werden (für erneuten Versuch behalten)", fr: "impossible de démarrer {fs} services et {fa} programmes (conservés pour réessayer)", tr: "{fs} hizmet ve {fa} program başlatılamadı (yeniden denemek için saklandı)", tw: "{fs} 項服務與 {fa} 個程式無法重新啟動（已保留以便重試）", uk: "не вдалося запустити служб: {fs}, програм: {fa} (залишено для повтору)"));
    }
    save(None)?;
    Ok(tf!("запущено служб: {started}, программ: {launched}", "{started} services and {launched} programs started again", ja: "{started} 個のサービスと {launched} 個のプログラムを再び起動しました", pt: "{started} serviços e {launched} programas iniciados de novo", zh: "已重新启动 {started} 个服务和 {launched} 个程序", es: "{started} servicios y {launched} programas iniciados de nuevo", de: "{started} Dienste und {launched} Programme wieder gestartet", fr: "{started} services et {launched} programmes redémarrés", tr: "{started} hizmet ve {launched} program yeniden başlatıldı", tw: "已重新啟動 {started} 項服務與 {launched} 個程式", uk: "запущено служб: {started}, програм: {launched}"))
}

fn profile_off_inner(donors: &[u32]) -> Result<String, String> {
    // a program that was uninstalled meanwhile can never be started again: its row goes, like a removed service's
    let still_there = |cmd: &String| run_parts(cmd).is_some_and(|(exe, _)| Path::new(exe).is_file());
    let saved = read_profile().map(|(id, svcs, runs)| (id, svcs, runs.into_iter().filter(still_there).collect()));
    profile_off_with(saved, save_profile, |s| sys::service_ctl(s, true), |r| launch_app(donors, r))
}

pub(super) fn profile_off(donors: &[u32]) -> Result<String, String> {
    let _guard = PROFILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    profile_off_inner(donors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    /// The list as a plain file: what `trusted` is for `%ProgramData%\WinRust\profile.txt`.
    fn read(f: &Path) -> Option<Profile> {
        fs::read_to_string(f).ok().and_then(|t| parse_profile(&t))
    }

    fn save(f: &Path) -> impl FnMut(Option<&str>) -> Result<(), String> + '_ {
        move |text| match text { Some(t) => fs::write(f, t), None => fs::remove_file(f) }.map_err(|e| e.to_string())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rtaskmgr-boost-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn profile_off_with_deletes_file_when_all_restore() {
        let dir = temp_dir("all-ok");
        let f = dir.join("profile.txt");
        let runs = vec![
            r#""C:\Users\a\OneDrive.exe" /background"#.to_string(),
            r#""C:\Users\a\Dropbox.exe" /systemstartup"#.to_string(),
        ];
        fs::write(&f, profile_text(Id::Game, &["wuauserv", "BITS"], &runs)).unwrap();
        let (mut svcs_seen, mut apps_seen) = (vec![], vec![]);
        let res = profile_off_with(
            read(&f),
            save(&f),
            |s| { svcs_seen.push(s.to_string()); Ok(()) },
            |r| { apps_seen.push(r.to_string()); true },
        );
        assert!(res.is_ok(), "unexpected err: {res:?}");
        assert_eq!(svcs_seen, ["wuauserv", "BITS"]);
        assert_eq!(apps_seen, runs);
        assert!(!f.exists(), "profile file must be deleted after clean restore");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_off_with_keeps_only_failed_items_and_deletes_on_retry() {
        let dir = temp_dir("partial");
        let f = dir.join("profile.txt");
        let runs = vec![
            r#""C:\Steam\steam.exe" -silent"#.to_string(),
            r#""C:\Epic\EpicGamesLauncher.exe" -silent"#.to_string(),
        ];
        fs::write(&f, profile_text(Id::Work, &["Steam Client Service", "XblAuthManager"], &runs)).unwrap();

        let err = profile_off_with(
            read(&f),
            save(&f),
            |s| if s == "XblAuthManager" { Err(1061) } else { Ok(()) },
            |r| !r.contains("EpicGamesLauncher"),
        )
        .unwrap_err();
        assert!(err.contains("1"), "error should describe remaining items: {err}");
        assert!(f.exists(), "profile file must stay when restores fail");
        let saved = fs::read_to_string(&f).unwrap();
        assert_eq!(
            parse_profile(&saved),
            Some((Id::Work, vec!["XblAuthManager".into()], vec![runs[1].clone()])),
            "only failed service and app must remain under the original profile Id",
        );

        let (mut retry_svcs, mut retry_apps) = (vec![], vec![]);
        let ok = profile_off_with(
            read(&f),
            save(&f),
            |s| { retry_svcs.push(s.to_string()); Ok(()) },
            |r| { retry_apps.push(r.to_string()); true },
        );
        assert!(ok.is_ok(), "retry should succeed: {ok:?}");
        assert_eq!(retry_svcs, ["XblAuthManager"]);
        assert_eq!(retry_apps, [runs[1].clone()]);
        assert!(!f.exists(), "profile file must be removed once retry succeeds");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_off_with_treats_already_running_service_as_restored() {
        use windows_sys::Win32::Foundation::ERROR_SERVICE_ALREADY_RUNNING;
        let dir = temp_dir("already-running");
        let f = dir.join("profile.txt");
        fs::write(&f, profile_text(Id::Game, &["wuauserv", "BITS"], &[])).unwrap();
        let res = profile_off_with(
            read(&f),
            save(&f),
            |s| if s == "wuauserv" { Err(ERROR_SERVICE_ALREADY_RUNNING) } else { Ok(()) },
            |_| true,
        );
        assert!(res.is_ok(), "already running service should not block profile removal: {res:?}");
        assert!(!f.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_off_with_ignores_untrusted_file() {
        let dir = temp_dir("untrusted");
        let f = dir.join("profile.txt");
        fs::write(&f, profile_text(Id::Game, &["wuauserv"], &[])).unwrap();
        let (mut svc_called, mut app_called) = (false, false);
        // a file that is not an administrator's reads as no profile at all (`trusted::read` gives None)
        let res = profile_off_with(
            None,
            save(&f),
            |_| { svc_called = true; Ok(()) },
            |_| { app_called = true; true },
        );
        assert!(res.is_ok());
        assert!(!svc_called && !app_called);
        assert!(f.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_service_that_can_never_start_again_does_not_keep_the_profile() {
        let dir = temp_dir("gone");
        let f = dir.join("profile.txt");
        fs::write(&f, profile_text(Id::Game, &["WSearch", "DiagTrack", "Spooler", "BITS"], &[])).unwrap();
        // disabled, removed, marked for deletion; and one that starts
        let res = profile_off_with(read(&f), save(&f), |s| match s { "WSearch" => Err(1058), "DiagTrack" => Err(1060), "Spooler" => Err(1072), _ => Ok(()) }, |_| true);
        assert!(res.is_ok(), "{res:?}");
        assert!(!f.exists(), "nothing is left to retry");
        // any other failure still keeps its row
        fs::write(&f, profile_text(Id::Game, &["WSearch", "BITS"], &[])).unwrap();
        assert!(profile_off_with(read(&f), save(&f), |s| if s == "BITS" { Err(5) } else { Err(1058) }, |_| true).is_err());
        assert_eq!(read(&f), Some((Id::Game, vec!["BITS".into()], vec![])));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_what_a_profile_can_have_saved_is_started_from_the_file() {
        for ok in [r#""C:\Users\a\AppData\Local\Microsoft\OneDrive\OneDrive.exe" /background"#, r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#, r#""D:\Games\Battle.net\Battle.net.exe""#] {
            assert!(known_run(ok), "{ok}");
        }
        for bad in [
            r#""C:\Users\Public\x.exe""#,                       // not a program of the lists
            r#""C:\Users\a\OneDrive.exe" /background & calc"#,   // other arguments
            r#""C:\Users\a\OneDrive.exe""#,                      // the arguments are missing
            r#""C:\Steam\steam.exe" -silent -x"#,
            r#""D:\Games\Battle.net.exe" --exec=x"#,              // none are expected
            r#""steam.exe" -silent"#,                              // no path: would be searched for
            r#""..\steam.exe" -silent"#,
            r"C:\Steam\steam.exe -silent",                        // not quoted
            r#""C:\Program Files\Microsoft\Teams\teams.exe""#,   // closed, but never started again by us
            r#"cmd /c "C:\Steam\steam.exe" -silent"#,
            "",
        ] {
            assert!(!known_run(bad), "{bad}");
        }
        let forged = "game\nsvc|wuauserv\nsvc|TrustedInstaller\nsvc|bits\nrun|\"C:\\Users\\Public\\x.exe\"\nrun|\"C:\\a\\Dropbox.exe\" /systemstartup\n";
        assert_eq!(parse_profile(forged).map(vetted), Some((Id::Game, vec!["wuauserv".into(), "bits".into()], vec!["\"C:\\a\\Dropbox.exe\" /systemstartup".into()])));
    }

    #[test]
    fn pick_donors_prefers_sihost_over_explorer() {
        let procs = [
            (10, "svchost.exe"),
            (20, "Explorer.EXE"),
            (30, "SIHOST.exe"),
            (40, "notepad.exe"),
            (50, "sihost.exe"),
            (60, "explorer.exe"),
        ];
        assert_eq!(pick_donors(procs), vec![30, 50, 20, 60]);
    }
}

