use crate::*;

pub(crate) const TASK: &str = "rs-search";

/// Runs a constant script in Windows PowerShell and returns what it printed. `rs --install` / `--uninstall` run
/// elevated, so PowerShell is started through `launch::powershell_command`: by its full path, with the system
/// variables from Windows, without the variables that make a .NET program load code, and with modules from
/// PowerShell's own folder only (the default module path starts in the user's Documents).
///
/// What the script works on is given in `vars` and read there as `$env:NAME`: it is never made part of the script
/// text, so no value can end a string or a statement of it.
pub(crate) fn ps(script: &'static str, vars: &[(&str, &str)]) -> Result<String, String> {
    let failed = |e: io::Error| winrust_common::tf!("не удалось запустить PowerShell: {e}", "cannot run powershell: {e}", zh: "无法启动 PowerShell：{e}", ja: "PowerShell を起動できません：{e}", pt: "Falha ao iniciar o PowerShell: {e}", cs: "Nelze spustit PowerShell: {e}", de: "PowerShell konnte nicht gestartet werden: {e}", fr: "Impossible de lancer PowerShell : {e}", tr: "PowerShell başlatılamadı: {e}", ko: "PowerShell을 실행할 수 없습니다: {e}", tw: "無法執行 PowerShell：{e}", uk: "не вдалося запустити powershell: {e}", es: "no se puede ejecutar powershell: {e}");
    let mut cmd = winrust_common::launch::powershell_command(script).ok_or_else(|| failed(io::ErrorKind::NotFound.into()))?;
    let o = cmd.envs(vars.iter().copied()).output().map_err(failed)?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).into_owned())
    }
}

pub(crate) fn install_dir() -> std::path::PathBuf {
    PathBuf::from(winrust_common::launch::program_files_dir()).join("rs-search")
}

pub(crate) fn system_cache_dir() -> std::path::PathBuf {
    PathBuf::from(winrust_common::launch::windows_dir()).join(r"System32\config\systemprofile\AppData\Local\rs-search")
}

/// Stops the tasks of an earlier install before `rs.exe` is replaced.
const STOP_SCRIPT: &str = "Get-ScheduledTask -TaskName ($env:WINRUST_RS_TASK + '*') -ErrorAction SilentlyContinue | Stop-ScheduledTask; Start-Sleep 1";

/// Stops and removes every task of ours.
const REMOVE_SCRIPT: &str = "Get-ScheduledTask -TaskName ($env:WINRUST_RS_TASK + '*') -ErrorAction SilentlyContinue | ForEach-Object { Stop-ScheduledTask -InputObject $_; Unregister-ScheduledTask -InputObject $_ -Confirm:$false }; Start-Sleep 1";

/// Registers and starts one boot task per drive. A drive whose task was disabled (Task Scheduler, `Disable-ScheduledTask`)
/// stays disabled and is not started: reinstalling or updating must not bring back a drive the user turned off.
/// Reads `WINRUST_RS_TASK` (the task name), `WINRUST_RS_DRIVES` (letters, comma separated), `WINRUST_RS_EXE` and
/// `WINRUST_RS_SID` ([`task_vars`]); prints `off X` for a drive left disabled.
pub(crate) const TASK_SCRIPT: &str = "$task = $env:WINRUST_RS_TASK; \
     $off = @(Get-ScheduledTask -TaskName ($task + '-*') -ErrorAction SilentlyContinue | Where-Object State -eq 'Disabled' | ForEach-Object TaskName); \
     Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue; \
     $t = New-ScheduledTaskTrigger -AtStartup; \
     $s = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -Priority 4 -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1); \
     foreach ($d in ($env:WINRUST_RS_DRIVES -split ',')) { \
       $n = $task + '-' + $d; \
       $a = New-ScheduledTaskAction -Execute $env:WINRUST_RS_EXE -Argument ('-d ' + $d + ' --serve --allow ' + $env:WINRUST_RS_SID); \
       Register-ScheduledTask -TaskName $n -Action $a -Trigger $t -Settings $s -User SYSTEM -RunLevel Highest -Force | Out-Null; \
       if ($off -contains $n) { Disable-ScheduledTask -TaskName $n | Out-Null; 'off ' + $d } else { Start-ScheduledTask -TaskName $n } \
     }";

/// The variables [`TASK_SCRIPT`] reads. The drive letters and the SID also become the task's command line, where
/// nothing quotes them: anything but letters and a real user SID is refused here.
pub(crate) fn task_vars(drives: &[char], exe: &str, sid: &str) -> Result<Vec<(&'static str, String)>, String> {
    if drives.is_empty() || !drives.iter().all(char::is_ascii_alphabetic) {
        return Err(format!("invalid drive letters: {drives:?}"));
    }
    if !winrust_common::reg::valid_sid(sid) {
        return Err(format!("invalid SID: {sid}"));
    }
    let list = drives.iter().map(|d| d.to_ascii_uppercase().to_string()).collect::<Vec<_>>().join(",");
    Ok(vec![("WINRUST_RS_TASK", TASK.to_string()), ("WINRUST_RS_DRIVES", list), ("WINRUST_RS_EXE", exe.to_string()), ("WINRUST_RS_SID", sid.to_string())])
}

/// Runs `rs --serve` for every fixed NTFS drive at boot, as SYSTEM, from Program Files (admin-only writable:
/// a SYSTEM task must never run a binary from a user-writable folder). The installing user gets the pipes.
pub(crate) fn install() -> Result<(), String> {
    // the installer passes the signed-in user's SID when UAC was answered with another administrator; the value counts
    // only when it names the user signed in to this session (`reg::target_user_sid`): the pipes are opened to that SID.
    // Without it, the account this (elevated) process runs as, read from its own token: no program is started to ask.
    let sid = winrust_common::reg::target_user_sid().or_else(winrust_common::secure::user_sid).unwrap_or_default();
    if !winrust_common::reg::valid_sid(&sid) {
        let who = &sid;
        return Err(winrust_common::tf!("не удалось определить ваш SID по данным: {who}", "cannot determine your SID from: {who}", zh: "无法从以下信息确定用户 SID：{who}", ja: "SID を特定できません：{who}", pt: "Não foi possível identificar seu SID em: {who}", cs: "Nelze určit SID uživatele z: {who}", de: "Benutzer-SID konnte nicht ermittelt werden: {who}", fr: "Impossible de déterminer votre SID à partir de : {who}", tr: "SID belirlenemedi: {who}", ko: "사용자 SID를 확인할 수 없습니다: {who}", tw: "無法從以下內容判斷你的 SID：{who}", uk: "не вдалося визначити ваш SID із: {who}", es: "no se puede determinar tu SID a partir de: {who}"));
    }
    let drives = fixed_ntfs_drives();
    if drives.is_empty() {
        return Err(winrust_common::t!("не найдены локальные диски NTFS", "no fixed NTFS drives found", zh: "未找到使用 NTFS 的固定磁盘", ja: "NTFS の固定ドライブが見つかりません", pt: "Nenhuma unidade fixa NTFS encontrada", cs: "Nenalezen žádný pevný disk NTFS", de: "Keine lokalen NTFS-Laufwerke gefunden", fr: "Aucun lecteur fixe NTFS trouvé", tr: "Sabit NTFS sürücüsü bulunamadı", ko: "NTFS 고정 드라이브를 찾을 수 없습니다", tw: "找不到使用 NTFS 的固定式磁碟機", uk: "не знайдено фіксованих дисків NTFS", es: "no se encontraron unidades NTFS fijas").into());
    }
    let _ = ps(STOP_SCRIPT, &[("WINRUST_RS_TASK", TASK)]);
    let dir = install_dir();
    let dst = dir.join("rs.exe");
    let me = env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| winrust_common::tf!("{}: {e} (запустите от имени администратора)", "{}: {e} (run as admin)", zh: "{}：{e}（请以管理员身份运行）", ja: "{}: {e}（管理者として実行してください）", pt: "{}: {e} (execute como administrador)", cs: "{}: {e} (spusťte jako správce)", de: "{}: {e} (als Administrator ausführen)", fr: "{} : {e} (exécutez en tant qu’administrateur)", tr: "{}: {e} (yönetici olarak çalıştırın)", ko: "{}: {e} (관리자 권한으로 실행하세요)", tw: "{}：{e}（請以系統管理員身分執行）", uk: "{}: {e} (запустіть від імені адміністратора)", es: "{}: {e} (ejecuta como administrador)", dir.display()))?;
    if me.canonicalize().ok() != dst.canonicalize().ok() {
        std::fs::copy(&me, &dst).map_err(|e| winrust_common::tf!("ошибка копирования в {}: {e}", "copy to {}: {e}", zh: "复制到 {} 失败：{e}", ja: "{} へコピーできません：{e}", pt: "Erro ao copiar para {}: {e}", cs: "Chyba při kopírování do {}: {e}", de: "Fehler beim Kopieren nach {}: {e}", fr: "Échec de la copie vers {} : {e}", tr: "{} konumuna kopyalanamadı: {e}", ko: "{}에 복사하지 못했습니다: {e}", tw: "無法複製到 {}：{e}", uk: "копіювання до {}: {e}", es: "copiar a {}: {e}", dst.display()))?;
    }
    let vars = task_vars(&drives, &dst.display().to_string(), &sid)?;
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let off: Vec<String> = ps(TASK_SCRIPT, &vars)?.lines().filter_map(|l| l.trim().strip_prefix("off ")).map(|d| format!("{d}:")).collect();
    let names: Vec<String> = drives.iter().map(|d| format!("{d}:")).filter(|d| !off.contains(d)).collect();
    println!("{}", winrust_common::tf!("установлено в {} для {} и запущено. Автозапуск при загрузке. Поиск: rs <запрос>", "installed to {} for {} and started; runs at every boot. Query with: rs <term>", zh: "已安装到 {}，为 {} 启动服务并设为开机启动。查询命令：rs <关键词>", ja: "{} にインストールし、{} 用に開始しました。起動時に自動実行します。検索: rs <検索語>", pt: "Instalado em {} para {} e iniciado. Inicia com o sistema. Pesquisa: rs <termo>", cs: "Nainstalováno do {} pro {} a spuštěno. Spouští se se systémem. Hledání: rs <výraz>", de: "Unter {} für {} installiert und gestartet. Startet bei jedem Systemstart. Suche: rs <Suchbegriff>", fr: "Installation dans {} pour {} effectuée. Démarrage automatique activé. Recherche : rs <terme>", tr: "{} konumuna {} için kuruldu ve başlatıldı. Her açılışta çalışır. Arama: rs <terim>", ko: "{}에 설치하고 {}용 서비스를 시작했습니다. 부팅 시 자동 실행됩니다. 검색: rs <검색어>", tw: "已安裝至 {}，並啟動 {} 的搜尋服務。服務會在每次開機時啟動。查詢方式：rs <關鍵字>", uk: "встановлено до {} для {} і запущено; запускається під час кожного завантаження. Запит: rs <term>", es: "instalado en {} para {} e iniciado; se ejecuta en cada arranque. Consulta con: rs <term>", dst.display(), names.join(" ")));
    if !off.is_empty() {
        println!("{}", winrust_common::tf!("оставлены отключёнными: {}", "kept disabled: {}", zh: "保持禁用：{}", ja: "無効のまま：{}", pt: "Permanecem desativados: {}", cs: "Zůstává vypnuto: {}", de: "Weiterhin deaktiviert: {}", fr: "Désactivation maintenue : {}", tr: "Devre dışı tutuldu: {}", ko: "비활성 상태 유지: {}", tw: "維持停用：{}", uk: "залишено вимкненим: {}", es: "se mantiene desactivado: {}", off.join(" ")));
    }
    Ok(())
}

pub(crate) fn uninstall() -> Result<(), String> {
    ps(REMOVE_SCRIPT, &[("WINRUST_RS_TASK", TASK)])?;
    let _ = std::fs::remove_dir_all(install_dir());
    // the service's saved indexes live in SYSTEM's profile
    let _ = std::fs::remove_dir_all(system_cache_dir());
    println!("{}", winrust_common::t!("удалено", "uninstalled", zh: "已卸载", ja: "アンインストールしました", pt: "Desinstalado", cs: "Odinstalováno", de: "Deinstalliert", fr: "Désinstallation terminée", tr: "Kaldırıldı", ko: "제거됨", tw: "已解除安裝", uk: "видалено", es: "desinstalado"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_constant_and_take_their_data_from_variables() {
        let exe = r"C:\Program Files\O'Brien’s\rs.exe";
        let vars = task_vars(&['C', 'w'], exe, "S-1-5-21-1-2-3-1001").unwrap();
        assert_eq!(vars, [("WINRUST_RS_TASK", TASK.to_string()), ("WINRUST_RS_DRIVES", "C,W".to_string()), ("WINRUST_RS_EXE", exe.to_string()), ("WINRUST_RS_SID", "S-1-5-21-1-2-3-1001".to_string())]);
        // every variable that is passed is read, and nothing else is read from the environment
        for script in [TASK_SCRIPT, STOP_SCRIPT, REMOVE_SCRIPT] {
            for (i, _) in script.match_indices("$env:") {
                let name: String = script[i + 5..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                assert!(vars.iter().any(|v| v.0 == name), "{name} is not passed");
            }
        }
        for (name, _) in &vars {
            assert!(TASK_SCRIPT.contains(&format!("$env:{name}")), "{name} is not read");
        }
        assert!(TASK_SCRIPT.contains("-Execute $env:WINRUST_RS_EXE -Argument ('-d ' + $d + ' --serve --allow ' + $env:WINRUST_RS_SID)"));
    }

    #[test]
    fn drive_letters_and_sid_are_checked_before_they_reach_a_command_line() {
        let exe = r"C:\Program Files\rs-search\rs.exe";
        assert!(task_vars(&['C', '\''], exe, "S-1-5-21-1-2-3-1001").unwrap_err().contains("invalid drive letters"));
        assert!(task_vars(&['C', ','], exe, "S-1-5-21-1-2-3-1001").is_err());
        assert!(task_vars(&[], exe, "S-1-5-21-1-2-3-1001").is_err());
        assert!(task_vars(&['C'], exe, "S-1-5-21-1\"; calc").unwrap_err().contains("invalid SID"));
        assert!(task_vars(&['C'], exe, "S-1-5-18").is_err(), "the pipes are opened to a user, not to SYSTEM");
    }

    #[test]
    fn powershell_gets_values_as_data() {
        // every character PowerShell reads as a quote, and what would end a statement
        let nasty = "a'b\u{2018}c\u{2019}d\"; exit 7; $(exit 7) #";
        let out = ps("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $env:WINRUST_RS_EXE; $env:PSModulePath", &[("WINRUST_RS_EXE", nasty)]).unwrap();
        let mut lines = out.lines();
        assert_eq!(lines.next(), Some(nasty));
        assert!(lines.next().unwrap().eq_ignore_ascii_case(&winrust_common::launch::powershell_modules()), "modules only from PowerShell's own folder");
    }

    #[test]
    fn install_paths_ignore_bogus_environment() {
        let root = std::env::temp_dir().join(format!("rs-install-paths-{}", std::process::id()));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "install::tests::install_paths_ignore_bogus_environment_child"])
            .env("RS_TEST_BOGUS_PF", root.join("ProgramFiles"))
            .env("RS_TEST_BOGUS_WIN", root.join("Windows"))
            .status()
            .unwrap();
        assert!(status.success(), "child test failed");
    }

    #[test]
    #[ignore = "run by install_paths_ignore_bogus_environment with bogus environment variables"]
    fn install_paths_ignore_bogus_environment_child() {
        let bogus_pf = PathBuf::from(std::env::var_os("RS_TEST_BOGUS_PF").expect("bogus ProgramFiles"));
        let bogus_win = PathBuf::from(std::env::var_os("RS_TEST_BOGUS_WIN").expect("bogus Windows"));
        unsafe {
            std::env::set_var("ProgramFiles", &bogus_pf);
            std::env::set_var("SystemRoot", &bogus_win);
            std::env::set_var("windir", &bogus_win);
            std::env::remove_var("RS_TEST_BOGUS_PF");
            std::env::remove_var("RS_TEST_BOGUS_WIN");
        }
        assert_eq!(std::env::var_os("ProgramFiles").as_deref(), Some(bogus_pf.as_os_str()));
        assert_eq!(std::env::var_os("SystemRoot").as_deref(), Some(bogus_win.as_os_str()));
        assert_eq!(install_dir(), PathBuf::from(winrust_common::launch::program_files_dir()).join("rs-search"));
        assert!(!install_dir().starts_with(&bogus_pf));
        assert_eq!(system_cache_dir(), PathBuf::from(winrust_common::launch::windows_dir()).join(r"System32\config\systemprofile\AppData\Local\rs-search"));
        assert!(!system_cache_dir().starts_with(&bogus_win));
    }
}

