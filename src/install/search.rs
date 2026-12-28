//! rust-search: NTFS search service + Alt+Space launcher; disables Windows Search (reversibly) unless the user keeps it.
use crate::*;

/// Where launchers before the change journal kept the originals; turned into the journal's first lines, then deleted.
pub(crate) const STATE: &str = r"HKLM\SOFTWARE\plugin-launcher\rust-search";
pub(crate) const SB_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Search";

pub(crate) const SH_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\SearchHost.exe";

pub(crate) fn prog_dir() -> PathBuf {
    program_files().join("rs-search")
}

/// What this plugin changed in the system (journal.rs). An install by an older launcher is read from STATE: the Windows
/// defaults where it saved nothing.
pub(crate) fn journal() -> Result<Journal, String> {
    let j = Journal::open("rust-search", || {
        if run("reg", &["query", STATE]).is_err() && !prog_dir().join("rs.exe").is_file() {
            return vec![]; // never installed
        }
        let ws = svc_mode(reg_dword(STATE, "WSearchStart"), reg_dword(STATE, "WSearchDelayed")).unwrap_or("delayed-auto");
        let sb = reg_dword(STATE, "SearchboxMode").unwrap_or(2);
        vec![
            Entry::Svc { name: "WSearch".into(), mode: ws.into() },
            Entry::Reg { key: SH_KEY.into(), name: "Debugger".into(), old: None },
            Entry::Reg { key: SB_KEY.into(), name: "SearchboxTaskbarMode".into(), old: Some(("REG_DWORD".into(), sb.to_string())) },
        ]
    })?;
    let _ = run("reg", &["delete", STATE, "/f"]);
    Ok(j)
}

/// Stripped Windows builds (LTSC ISOs run through a debloater) have no WSearch service: nothing to switch off, not an error.
pub(crate) fn has_wsearch() -> bool {
    run("sc.exe", &["query", "WSearch"]).is_ok()
}

/// The switch in the component's settings: Windows' own search stays on next to ours (#1011). No value = off. In HKLM, where only
/// an administrator writes; a preference, so it outlives an uninstall.
const KEEP_KEY: &str = r"HKLM\SOFTWARE\plugin-launcher";
const KEEP: &str = "KeepWindowsSearch";

pub(crate) fn keep_windows_search() -> bool {
    i18n::reg::get_dword(KEEP_KEY, KEEP) == Some(1)
}

/// What the component says instead of its usual text (which promises to switch Windows' search off) while that one is kept.
pub(crate) fn kept_text(plugin: &str) -> Option<&'static str> {
    (plugin == "rust-search" && keep_windows_search()).then(|| t!("Быстрый поиск файлов по NTFS (Alt+Space). Поиск Windows остаётся включённым рядом с ним: так выбрано в настройках компонента.", "Fast NTFS file search (Alt+Space). Windows' own search stays on next to it, as chosen in this component's settings.", ja: "NTFS の高速ファイル検索 (Alt+Space)。このコンポーネントの設定により、Windows 検索も有効のままになります。", pt: "Pesquisa rápida de arquivos em NTFS (Alt+Space). A pesquisa do Windows continua ativa ao lado dela, como escolhido nas configurações deste componente.", zh: "基于 NTFS 的快速文件搜索（Alt+Space）。按照此组件的设置，Windows 自带的搜索同时保持启用。", es: "Búsqueda rápida de archivos en NTFS (Alt+Espacio). La búsqueda de Windows sigue activa junto a ella, según la configuración de este componente.", de: "Schnelle NTFS-Dateisuche (Alt+Space). Die Windows-Suche bleibt daneben eingeschaltet, wie in den Einstellungen dieser Komponente gewählt.", fr: "Recherche rapide de fichiers NTFS (Alt+Espace). La recherche Windows reste active à côté, comme choisi dans les paramètres de ce composant.", tr: "Hızlı NTFS dosya araması (Alt+Space). Bu bileşenin ayarlarında seçildiği gibi Windows araması da açık kalır.", tw: "基於 NTFS 的快速檔案搜尋（Alt+Space）。依照此元件的設定，Windows 內建的搜尋會同時保持啟用。", ko: "빠른 NTFS 파일 검색(Alt+Space). 이 구성 요소의 설정에 따라 Windows 검색도 계속 켜져 있습니다.", uk: "Швидкий пошук файлів по NTFS (Alt+Space). Пошук Windows лишається ввімкненим поруч із ним: так вибрано в налаштуваннях компонента."))
}

/// Turns the switch. With the search installed Windows changes at once; else the next install reads it. The choice is stored
/// last: after an error the switch stands where it was and the same click tries again.
pub(crate) fn set_keep_windows_search(keep: bool) -> Result<(), String> {
    WARN.lock().unwrap().clear();
    if prog_dir().join("rs.exe").is_file() {
        init()?; // whose taskbar setting it is
        let j = journal()?;
        // the launcher looks for the SearchHost block only when it starts, and from then on ends SearchHost
        let running = run("taskkill", &["/f", "/im", "rs-launcher.exe"]).is_ok();
        let r = if keep { give_back_windows_search(&j) } else { block_windows_search(&j) };
        if running {
            start_now(&prog_dir().join("rs-launcher.exe"));
        }
        r?;
    }
    run("reg", &["add", KEEP_KEY, "/v", KEEP, "/t", "REG_DWORD", "/d", if keep { "1" } else { "0" }, "/f"])?;
    log(&format!("rust-search: {KEEP}={} {}", keep as u8, WARN.lock().unwrap().join(" | ")));
    Ok(())
}

/// Windows Search off, every old value in the journal first.
fn block_windows_search(j: &Journal) -> Result<(), String> {
    if has_wsearch() {
        j.set_svc("WSearch", "disabled")?;
        let _ = run("sc.exe", &["stop", "WSearch"]);
    } else {
        WARN.lock().unwrap().push(t!("службы Windows Search (WSearch) нет в этой системе: шаг пропущен", "the Windows Search service (WSearch) does not exist on this system: step skipped", ja: "Windows Search サービス (WSearch) がこのシステムに存在しません: 手順をスキップしました", pt: "o serviço Pesquisa do Windows (WSearch) não existe neste sistema: etapa ignorada", zh: "此系统上不存在 Windows Search 服务（WSearch）：已跳过该步骤", es: "el servicio Búsqueda de Windows (WSearch) no existe en este sistema: paso omitido", de: "Der Windows-Suchdienst (WSearch) existiert auf diesem System nicht: Schritt übersprungen", fr: "le service Windows Search (WSearch) n’existe pas sur ce système : étape ignorée", tr: "Bu sistemde Windows Arama hizmeti (WSearch) mevcut değil: adım atlandı", tw: "此系統上不存在 Windows Search 服務（WSearch）：已略過此步驟", uk: "служби Windows Search (WSearch) немає в цій системі: крок пропущено").into());
    }
    // SearchHost.exe (the Start/Win+S search UI) is not a service, so it gets the same IFEO trick as taskmgr: Windows runs `cmd /c exit` instead.
    // The full path: a bare name is looked up by whoever starts SearchHost, in its own folder first.
    j.set_reg(SH_KEY, "Debugger", "REG_SZ", &format!("\"{}\" /c exit", winrust_common::launch::system_program("cmd.exe")))?;
    let _ = run("taskkill", &["/f", "/im", "SearchHost.exe"]);
    // cosmetic, and UCPD may deny it (#299)
    let before = reg_dword(SB_KEY, "SearchboxTaskbarMode");
    if before.is_none() && !i18n::win11() {
        // Windows 10 shows the full search box while there is no value, but a taskbar that comes back after the value
        // was merely deleted again did not always show it. So what "no value" means is written out first: the journal
        // then holds a real value, and the uninstall puts the box back whatever Explorer remembered meanwhile.
        let _ = run("reg", &["add", SB_KEY, "/v", "SearchboxTaskbarMode", "/t", "REG_DWORD", "/d", "2", "/f"]);
    }
    log(&format!("rust-search: SearchboxTaskbarMode was {before:?} before the taskbar search box was hidden"));
    soft("SearchboxTaskbarMode", j.set_reg(SB_KEY, "SearchboxTaskbarMode", "REG_DWORD", "0"));
    Ok(())
}

/// Windows Search as it was before the install (one that was off stays off).
fn give_back_windows_search(j: &Journal) -> Result<(), String> {
    j.give_back()?;
    start_wsearch();
    Ok(())
}

fn start_wsearch() {
    let k = svc_key("WSearch");
    if svc_mode(reg_dword(&k, "Start"), reg_dword(&k, "DelayedAutostart")).is_some_and(|m| m.ends_with("auto")) {
        let _ = run("sc.exe", &["start", "WSearch"]);
    }
}

pub(crate) fn install() -> Result<(), String> {
    let j = journal()?; // before anything changes: a failed install is rolled back from it
    let keep = keep_windows_search();
    if keep {
        give_back_windows_search(&j)?; // an update; before the launcher starts, which ends SearchHost while the block is there
    }
    with_payload(&["rs.exe", "rs-launcher.exe"], |src| {
        run(&src.join("rs.exe").to_string_lossy(), &["--install"])?; // copies itself to Program Files, registers boot tasks
        let dst = prog_dir().join("rs-launcher.exe"); // must live somewhere stable: --autostart registers its own path
        let _ = run("taskkill", &["/f", "/im", "rs-launcher.exe"]);
        put(&src.join("rs-launcher.exe"), &dst)?;
        if logon_task("rs-launcher", &dst) {
            let _ = run("reg", &["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "rs-launcher", "/f"]);
        } else {
            run(&dst.to_string_lossy(), &["--autostart"])?; // fallback: Run key
        }
        // Before the launcher starts: it looks for the SearchHost block only then. Started first, a first install left it
        // without its guard, and Windows' search ran on until the next sign-in.
        let blocked = if keep { Ok(()) } else { block_windows_search(&j) };
        // with the desktop user's normal token (launch::program): started from here it would inherit admin rights, and
        // every file opened from search would run elevated too. Also after a failed block: an update keeps its launcher.
        start_now(&dst);
        blocked
    })
}

/// What blocking Windows Search changed, put back without the journal's help: for the lines of a damaged journal that
/// can no longer be read. `restored` is what the journal did put back; those values hold the user's own originals and
/// are left alone. Only what is still ours is touched: the SearchHost block this plugin writes, and a WSearch service
/// that is still switched off (Windows' own start type for it is delayed automatic).
fn windows_search_defaults(restored: &[Entry]) -> Result<(), String> {
    let mut errs = Vec::new();
    let block_restored = restored.iter().any(|e| matches!(e, Entry::Reg { key, name, .. } if key.eq_ignore_ascii_case(SH_KEY) && name.eq_ignore_ascii_case("Debugger")));
    if !block_restored && i18n::reg::get_text(SH_KEY, "Debugger").is_some_and(|d| super::checks::searchhost_block(&d)) {
        if let Err(e) = run("reg", &["delete", SH_KEY, "/v", "Debugger", "/f"]) {
            errs.push(e);
        }
    }
    let service_restored = restored.iter().any(|e| matches!(e, Entry::Svc { name, .. } if name.eq_ignore_ascii_case("WSearch")));
    let k = svc_key("WSearch");
    if !service_restored && has_wsearch() && svc_mode(reg_dword(&k, "Start"), reg_dword(&k, "DelayedAutostart")) == Some("disabled") {
        if let Err(e) = run("sc.exe", &["config", "WSearch", "start=", "delayed-auto"]) {
            errs.push(e);
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs.join("; ")) }
}

/// What the text search remembered about the user's files (the registry backups next to it stay). The file is in the
/// desktop user's profile, where every folder on the way is theirs to swap for a link: deleted through `secure`,
/// which refuses to cross one, and never by a path taken from the environment.
fn forget_content() {
    let mut dirs: Vec<PathBuf> = user_profile().map(|p| p.join(r"AppData\Local")).into_iter().collect();
    if let Some(own) = winrust_common::launch::local_app_data_dir().filter(|d| !dirs.contains(d)) {
        dirs.push(own);
    }
    for d in dirs {
        let file = d.join(r"rs-search\content.bin");
        match winrust_common::secure::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => soft(&file.display().to_string(), Err(e.to_string())),
            _ => {}
        }
    }
}

pub(crate) fn uninstall() -> Result<(), String> {
    // Restore Windows Search before removing the launcher. An entry that cannot be put back leaves the plugin available
    // for a retry. A damaged journal does not stop the uninstall: what it still says is restored, Windows' defaults
    // stand in for the rest, and SearchHost is never left blocked with nothing left to unblock it.
    let j = journal().unwrap_or_else(|e| {
        soft("journal", Err(e));
        Journal::for_undo("rust-search")
    });
    let (restored, unread) = j.undo_readable()?;
    if !unread.is_empty() {
        windows_search_defaults(&restored)?;
        soft("journal", Err(format!("{}: lines {unread:?} could not be read, Windows' own settings were put in their place", j.path().display())));
        j.discard();
    }
    let _ = run("taskkill", &["/f", "/im", "rs-launcher.exe"]);
    let _ = run("reg", &["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "rs-launcher", "/f"]);
    let _ = crate::task::delete("rs-launcher");
    start_wsearch();
    // run the unpacked copy: an exe cannot delete itself, so the installed one would leave its folder behind
    let files = with_payload(&["rs.exe"], |src| run(&src.join("rs.exe").to_string_lossy(), &["--uninstall"]));
    let _ = fs::remove_dir_all(prog_dir());
    forget_content();
    files
}
