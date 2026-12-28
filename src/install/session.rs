//! Who the per-user settings belong to. UAC can be answered with another administrator's password: the installer then runs as
//! that account, and its HKCU, `$PROFILE` and scheduled-task user are the wrong ones. The right account is the one whose
//! explorer.exe (or, with Explorer replaced, topbar / rust-explorer) runs in this session; its SID goes to every child in
//! WINRUST_SID, and `out()` aims `HKCU\...` at `HKU\<sid>` while it is set.
use crate::*;
use std::sync::OnceLock;
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    Security::{GetTokenInformation, LookupAccountNameW, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        RemoteDesktop::{
            ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_INFO_CLASS, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
        },
        Threading::{GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

pub(crate) struct Session {
    pub sid: String,
    /// The elevated token belongs to someone else: only then is WINRUST_SID set, so the usual case keeps using plain HKCU.
    pub other: bool,
}

static SESSION: OnceLock<Result<Session, String>> = OnceLock::new();

/// The SID of a process's user (PROCESS_QUERY_LIMITED_INFORMATION + TOKEN_QUERY are enough, no admin needed).
fn process_sid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut token = std::ptr::null_mut();
        let ok = OpenProcessToken(h, TOKEN_QUERY, &mut token);
        CloseHandle(h);
        if ok == 0 || token.is_null() {
            return None;
        }
        let mut need = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut need);
        let mut buf = vec![0u8; need.max(1) as usize];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), need, &mut need);
        CloseHandle(token);
        if ok == 0 || need < size_of::<TOKEN_USER>() as u32 {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        // The SID bytes follow the TOKEN_USER structure in the same buffer.
        let off = (user.User.Sid as usize).saturating_sub(buf.as_ptr() as usize);
        Some(sid_text(std::slice::from_raw_parts(user.User.Sid as *const u8, (need as usize).saturating_sub(off))))
    }
}

/// "DOMAIN\user" of a session, straight from the terminal-services session table: no process list, no WMI, and it
/// answers in sessions where enumerating processes is restricted or the shell is not a process we know.
fn wts_user(session: u32) -> Option<String> {
    unsafe fn query(session: u32, class: WTS_INFO_CLASS) -> Option<String> {
        let mut buf: *mut u16 = std::ptr::null_mut();
        let mut len = 0u32;
        if unsafe { WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, session, class, &mut buf, &mut len) } == 0 || buf.is_null() {
            return None;
        }
        let units = unsafe { std::slice::from_raw_parts(buf, (len / 2) as usize) };
        let s = String::from_utf16_lossy(&units[..units.iter().position(|&c| c == 0).unwrap_or(units.len())]);
        unsafe { WTSFreeMemory(buf as *mut core::ffi::c_void) };
        Some(s)
    }
    let name = unsafe { query(session, WTSUserName) }?;
    if name.is_empty() {
        return None;
    }
    let domain = unsafe { query(session, WTSDomainName) }.unwrap_or_default();
    Some(if domain.is_empty() { name } else { format!("{domain}\\{name}") })
}

/// The SID of an account name ("DOMAIN\user" or "user").
fn name_sid(account: &str) -> Option<String> {
    let name = wide(account);
    unsafe {
        let mut sid = [0u8; 68]; // SECURITY_MAX_SID_SIZE
        let mut len = sid.len() as u32;
        let mut domain = [0u16; 256];
        let mut dlen = domain.len() as u32;
        let mut kind: SID_NAME_USE = 0;
        let ok = LookupAccountNameW(std::ptr::null(), name.as_ptr(), sid.as_mut_ptr().cast(), &mut len, domain.as_mut_ptr(), &mut dlen, &mut kind);
        (ok != 0).then(|| sid_text(&sid))
    }
}

/// The SID of whoever runs this session's shell: explorer.exe, or topbar / rust-explorer / rs-shell when Explorer is
/// replaced. A plain Win32 probe: the earlier one asked PowerShell, and on a machine where that child cannot see the
/// process list (WMI is not always reachable from an elevated installer) it answered "no shell" although the shell was
/// right there.
fn shell_sid(session: u32) -> Option<String> {
    const NAMES: [&str; 4] = ["explorer.exe", "topbar.exe", "rust-explorer.exe", "rs-shell.exe"];
    let mut best: Option<(usize, bool, String)> = None; // (rank of the name, same session, SID)
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e) != 0;
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if let Some(rank) = NAMES.iter().position(|n| n.eq_ignore_ascii_case(&name)) {
                let mut s = 0u32;
                let same = ProcessIdToSessionId(e.th32ProcessID, &mut s) != 0 && s == session;
                if let Some(sid) = process_sid(e.th32ProcessID) {
                    if better_shell_candidate(rank, same, best.as_ref().map(|(r, bs, _)| (*r, *bs))) {
                        best = Some((rank, same, sid));
                    }
                }
            }
            more = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    best.map(|(_, _, sid)| sid)
}

/// What an install answers when nobody can be named as the signed-in user: nothing is changed then.
pub(crate) fn no_user() -> String {
    t!("не удалось определить пользователя сеанса", "could not determine the signed-in user", ja: "サインイン中のユーザーを特定できませんでした", pt: "não foi possível identificar o usuário conectado", zh: "无法确定登录用户", es: "no se pudo determinar el usuario que inició sesión", de: "Der angemeldete Benutzer konnte nicht ermittelt werden", fr: "impossible de déterminer l’utilisateur connecté", tr: "Oturum açmış kullanıcı belirlenemedi", tw: "無法判斷已登入的使用者", uk: "не вдалося визначити користувача сеансу").to_string()
}

fn detect() -> Result<Session, String> {
    unsafe {
        let mut session = 0u32;
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
        // The session table first: it is a query about the session, not an enumeration, so it answers even where
        // walking the process list does not (a restricted token, an unreachable WMI, an unknown shell executable).
        let sid = wts_user(session).and_then(|a| name_sid(&a)).or_else(|| shell_sid(session));
        let token = process_sid(GetCurrentProcessId()).ok_or_else(|| t!("не удалось прочитать SID учётной записи установщика", "could not read the installer's own account SID", ja: "インストーラーのアカウント SID を読み取れませんでした", pt: "não foi possível ler o SID da conta do instalador", zh: "无法读取安装程序自身账户的 SID", es: "no se pudo leer el SID de la cuenta del propio instalador", de: "Die SID des Installationskontos konnte nicht gelesen werden", fr: "impossible de lire le SID du compte de l’installeur", tr: "Yükleyicinin kendi hesap SID’sini okuyamadı", tw: "無法讀取安裝程式自身帳戶的 SID", uk: "не вдалося прочитати SID облікового запису інсталятора").to_string())?;
        // Neither way worked: change nothing, since the elevated account may be another admin's (init_soft lets uninstall go on).
        let sid = sid.ok_or_else(no_user)?;
        if matches!(sid.as_str(), "S-1-5-18" | "S-1-5-19" | "S-1-5-20") {
            return Err(t!("оболочка сеанса запущена не от обычного пользователя (SYSTEM или служба)", "the session shell does not run as a normal user (SYSTEM or a service)", ja: "セッションのシェルが通常のユーザーとして実行されていません (SYSTEM またはサービス)", pt: "o shell da sessão não roda como um usuário comum (SYSTEM ou um serviço)", zh: "会话外壳未以普通用户身份运行（SYSTEM 或服务）", es: "el shell de la sesión no se ejecuta como un usuario normal (SYSTEM o un servicio)", de: "Die Sitzungs-Shell läuft nicht als normaler Benutzer (SYSTEM oder ein Dienst)", fr: "l’interpréteur de commandes de la session ne s’exécute pas sous un compte utilisateur normal (SYSTEM ou service)", tr: "Oturum kabuğu normal kullanıcı olarak çalışmıyor (SYSTEM veya bir hizmet)", tw: "工作階段殼層並非以一般使用者身分執行（而是 SYSTEM 或服務）", uk: "оболонка сеансу запущена не від звичайного користувача (SYSTEM або служба)").into());
        }
        let other = sid != token;
        // Another account's hive, tasks and profile are aimed at only when Windows itself names that account as the one
        // signed in here (`reg::target_user_sid` holds every registry write to the same rule). The owner of a process
        // that merely carries a shell's name is not enough.
        if other && winrust_common::launch::session_user_sid().as_deref() != Some(sid.as_str()) {
            return Err(no_user());
        }
        Ok(Session { other, sid })
    }
}

/// First thing in `main` of this elevated program, while it is the only thread. DLLs it loads by name come from
/// System32 only, not from the folder it was started in (a Downloads folder). Its environment is put right: an
/// elevated process gets it from whatever started it and from `HKCU\Environment`, so the variables that make a
/// runtime load code go, and the ones that name system folders are set from Windows (`launch::clean_own_env`); what
/// the installer starts with its own rights is cleaned once more (`elevated_command`). And WINRUST_SID as it was
/// handed over is dropped: `init` sets the variable again from what the session says.
pub(crate) fn secure_start() {
    winrust_common::secure::system_dlls_only();
    winrust_common::launch::clean_own_env();
    unsafe { env::remove_var(i18n::reg::SID_ENV) };
}

/// Settles the target user once and, when it is not the elevated account, tells the children. An Err means: change nothing.
pub(crate) fn init() -> Result<&'static Session, String> {
    let s = SESSION.get_or_init(detect).as_ref().map_err(Clone::clone)?;
    if s.other {
        log(&format!("elevated as another account: per-user settings go to {}", s.sid));
        unsafe { env::set_var(i18n::reg::SID_ENV, &s.sid) };
    }
    Ok(s)
}

/// Uninstall must work even when the user cannot be told (a broken session is when it is needed most): then the elevated
/// account's own HKCU is used and the failure becomes a warning.
pub(crate) fn init_soft() {
    if let Err(e) = init() {
        soft(t!("пользователь сеанса не определён, настройки пользователя убираются у текущей учётной записи", "signed-in user unknown, per-user settings are removed from the current account", ja: "サインイン中のユーザーが不明なため、ユーザーごとの設定は現在のアカウントから削除されます", pt: "usuário conectado desconhecido; as configurações por usuário são removidas da conta atual", zh: "登录用户未知，将从当前账户移除用户设置", es: "usuario de la sesión desconocido; la configuración por usuario se quita de la cuenta actual", de: "Angemeldeter Benutzer unbekannt, die benutzerbezogenen Einstellungen werden aus dem aktuellen Konto entfernt", fr: "utilisateur connecté inconnu : les paramètres propres à l’utilisateur sont supprimés du compte actuel", tr: "Oturum açmış kullanıcı bilinmiyor; kullanıcıya özel ayarlar mevcut hesaptan kaldırılıyor", tw: "未知的登入使用者，將從目前帳戶移除個別使用者設定", uk: "користувача сеансу не визначено, налаштування користувача прибираються з поточного облікового запису"), Err(e));
    }
}

/// The SID scheduled tasks are registered for: the desktop user's (the checked WINRUST_SID), else this process's own.
pub(crate) fn task_sid() -> String {
    i18n::reg::target_user_sid().or_else(|| process_sid(std::process::id())).unwrap_or_default()
}

/// Logon task (Limited) for the signed-in user: unlike a HKCU Run value it cannot land in an MSIX package's private registry copy.
pub(crate) fn logon_task(name: &str, exe: &Path) -> bool {
    user_task(name, exe, "", crate::task::When::Logon).is_ok()
}

/// A task for the desktop user (their interactive token), always with normal rights: nothing of WinRust is started
/// with administrator rights unless the user answers a UAC prompt for it.
pub(crate) fn user_task(name: &str, exe: &Path, args: &str, when: crate::task::When) -> Result<(), String> {
    let sid = task_sid();
    crate::task::Task { name, exe, args, user: Some(&sid), highest: false, when }.register()
}

/// The profile folder of the desktop user, for the few files the installer keeps there: the signed-in user's when the
/// session names one (also before `init` ran), else this process's own account's. From HKLM, where only an
/// administrator writes, and only as a finished absolute path (`checks::profile_root`). None for SYSTEM and the
/// service accounts. Whatever is done below it goes through `winrust_common::secure`: every folder there is the user's
/// to replace with a link.
pub(crate) fn user_profile() -> Option<PathBuf> {
    let sid = SESSION.get_or_init(detect).as_ref().ok().map(|s| s.sid.clone()).or_else(|| process_sid(std::process::id())).filter(|s| i18n::reg::valid_sid(s))?;
    let key = format!(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid}");
    super::checks::profile_root(&i18n::reg::get_text(&key, "ProfileImagePath")?)
}
