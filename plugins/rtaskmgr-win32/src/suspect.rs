//! Эвристики «подозрительных» процессов. Это подсказки для внимания, а не антивирус:
//! совпадение с правилом не значит, что программа вредоносная (и наоборот).
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
    sync::{mpsc, Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub sev: u8, // 1 — низкая, 2 — средняя, 3 — высокая
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sig {
    Unknown,  // ещё проверяется или проверить нельзя
    Signed,   // действительная цифровая подпись
    Unsigned, // подписи нет
    Invalid,  // подпись есть, но недействительна или не вызывает доверия
}

pub fn label(sev: u8) -> &'static str {
    match sev {
        3 => t!("⚠ Высокая", "⚠ High", ja: "⚠ 高", pt: "⚠ Alta", zh: "⚠ 高", es: "⚠ Alta", de: "⚠ Hoch", fr: "⚠ Élevée", tr: "↑ Yüksek", tw: "⚠ 高", uk: "⚠ Висока"),
        2 => t!("▲ Средняя", "▲ Medium", ja: "▲ 中", pt: "▲ Média", zh: "▲ 中", es: "▲ Media", de: "▲ Mittel", fr: "▲ Moyenne", tr: "→ Orta", tw: "▲ 中", uk: "▲ Середня"),
        1 => t!("● Низкая", "● Low", ja: "● 低", pt: "● Baixa", zh: "● 低", es: "● Baja", de: "● Niedrig", fr: "● Faible", tr: "↓ Düşük", tw: "● 低", uk: "● Низька"),
        _ => "",
    }
}

pub fn sev_word(sev: u8) -> &'static str {
    match sev {
        3 => t!("Высокая", "High", ja: "高", pt: "Alta", zh: "高", es: "Alta", de: "Hoch", fr: "Élevée", tr: "Yüksek", tw: "高", uk: "Висока"),
        2 => t!("Средняя", "Medium", ja: "中", pt: "Média", zh: "中", es: "Media", de: "Mittel", fr: "Moyenne", tr: "Orta", tw: "中", uk: "Середня"),
        _ => t!("Низкая", "Low", ja: "低", pt: "Baixa", zh: "低", es: "Baja", de: "Niedrig", fr: "Faible", tr: "Düşük", tw: "低", uk: "Низька"),
    }
}

/// Системные процессы, под которые любят маскироваться вредоносные программы.
const SYSTEM_NAMES: [&str; 12] = [
    "svchost.exe", "lsass.exe", "csrss.exe", "winlogon.exe", "services.exe", "smss.exe", "wininit.exe", "spoolsv.exe", "taskhostw.exe",
    "dwm.exe", "explorer.exe", "conhost.exe",
];

/// Папки, откуда легитимные программы обычно не работают постоянно.
static RISKY_DIRS: std::sync::LazyLock<[(&'static str, &'static str); 4]> = std::sync::LazyLock::new(|| [
    (r"\temp\", t!("временной папки", "a temporary folder", ja: "一時フォルダー", pt: "uma pasta temporária", zh: "临时文件夹", es: "una carpeta temporal", de: "einem temporären Ordner", fr: "un dossier temporaire", tr: "geçici klasör", tw: "暫存資料夾", uk: "тимчасової теки")),
    (r"\downloads\", t!("папки «Загрузки»", "the Downloads folder", ja: "ダウンロード フォルダー", pt: "a pasta Downloads", zh: "下载文件夹", es: "la carpeta Descargas", de: "dem Ordner „Downloads“", fr: "le dossier Téléchargements", tr: "İndirilenler klasörü", tw: "下載資料夾", uk: "теки «Завантаження»")),
    (r"\$recycle.bin\", t!("корзины", "the Recycle Bin", ja: "ごみ箱", pt: "a Lixeira", zh: "回收站", es: "la Papelera de reciclaje", de: "dem Papierkorb", fr: "la Corbeille", tr: "Geri Dönüşüm Kutusu", tw: "資源回收筒", uk: "Кошика")),
    (r"\users\public\", t!("общей папки Public", "the shared Public folder", ja: "共有の「パブリック」フォルダー", pt: "a pasta Público compartilhada", zh: "共享的公用文件夹", es: "la carpeta pública compartida", de: "dem gemeinsamen Ordner „Public“", fr: "le dossier public partagé", tr: "paylaşılan Ortak klasörü", tw: "共用的公用資料夾", uk: "спільної теки Public")),
]);

pub struct Facts<'a> {
    pub name: &'a str,
    pub exe: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub exists: bool,
    pub sig: Sig,
    pub windir: &'a str,
}

fn short(p: &str) -> String {
    let n = p.chars().count();
    if n <= 70 { p.to_string() } else { format!("…{}", p.chars().skip(n - 68).collect::<String>()) }
}

/// The files of a Store app are signed together, as a package, and many of them carry no signature of their own. Only Windows
/// can write to this folder; `AppData\Local\Microsoft\WindowsApps` is not it. Both paths in lower case.
fn in_store_package(exe: &str, windir: &str) -> bool {
    windir.get(..2).and_then(|drive| exe.strip_prefix(drive)).is_some_and(|e| e.starts_with(r"\program files\windowsapps\"))
}

/// The folders below the Windows folder whose programs are taken for Windows' own (lower case).
const OWN_DIRS: [&str; 12] = [
    "system32", "syswow64", "sysarm32", "winsxs", "systemapps", "immersivecontrolpanel", "microsoft.net", "servicing", "shellexperiences", "shellcomponents",
    "printdialog", "uus",
];

/// Folders below those that a normal user can put a file into on a default Windows (lower case, as components).
const WRITABLE: [&[&str]; 9] = [
    &["tasks"], &["tasks_migrated"], &["fxstmp"], &["com", "dmp"], &["spool", "printers"], &["spool", "servers"], &["spool", "drivers", "color"],
    &["microsoft", "crypto", "rsa", "machinekeys"], &["logfiles", "wmi"],
];

/// `exe` is a program of Windows itself: directly in the Windows folder `windir`, or below one of its `OWN_DIRS`
/// and not in a folder there that users can write to. Compared by whole components, whatever the case or the
/// direction of the slashes: `C:\Windows.old`, `C:\Windows2` and `C:\Windows\Temp` are not it, nor is a path with `..`.
/// Such a file is signed through a catalogue and is not checked; anything else under the Windows folder is treated
/// like a file anywhere else.
pub fn windows_own(exe: &str, windir: &str) -> bool {
    let sep = |c: char| c == '\\' || c == '/';
    let mut parts = exe.split(sep).filter(|p| !p.is_empty());
    if !windir.split(sep).filter(|p| !p.is_empty()).all(|w| parts.next().is_some_and(|p| p.eq_ignore_ascii_case(w))) {
        return false;
    }
    let mut rest = [""; 6];
    let mut n = 0;
    for p in parts {
        if p == ".." || p == "." {
            return false;
        }
        if n < rest.len() {
            rest[n] = p;
        }
        n += 1;
    }
    match n {
        0 => false,
        1 => true,
        _ => OWN_DIRS.iter().any(|d| rest[0].eq_ignore_ascii_case(d))
            && !WRITABLE.iter().any(|w| w.len() + 2 <= n && w.iter().zip(&rest[1..]).all(|(a, b)| b.eq_ignore_ascii_case(a))),
    }
}

pub fn assess(f: &Facts) -> Vec<Reason> {
    let mut out = vec![];
    let mut add = |sev: u8, text: String| out.push(Reason { sev, text });
    let name = f.name.to_lowercase();
    let parent = f.parent.map(str::to_lowercase);

    if let Some(exe) = f.exe {
        let e = exe.to_lowercase().replace('/', "\\");
        let mut windir_prefix = f.windir.to_lowercase().replace('/', "\\");
        if !windir_prefix.ends_with('\\') {
            windir_prefix.push('\\');
        }
        let in_windows = windows_own(exe, f.windir);
        if SYSTEM_NAMES.contains(&name.as_str()) && !in_windows {
            add(3, tf!("Имя совпадает с системным процессом «{}», но файл лежит не в папке Windows: {}", "The name matches the system process '{}' but the file is not in the Windows folder: {}", ja: "名前がシステム プロセス '{}' と一致しますが、ファイルが Windows フォルダーにありません: {}", pt: "O nome coincide com o do processo do sistema '{}', mas o arquivo não está na pasta do Windows: {}", zh: "名称与系统进程「{}」相同，但文件不在 Windows 文件夹中：{}", es: "El nombre coincide con el proceso del sistema «{}», pero el archivo no está en la carpeta de Windows: {}", de: "Der Name entspricht dem Systemprozess „{}“, aber die Datei liegt nicht im Windows-Ordner: {}", fr: "Le nom correspond au processus système '{}', mais le fichier ne se trouve pas dans le dossier Windows : {}", tr: "Adı '{}' sistem işlemiyle aynı ama dosya Windows klasöründe değil: {}", tw: "名稱與系統處理程序「{}」相同，但檔案不在 Windows 資料夾中：{}", uk: "Ім'я збігається із системним процесом «{}», але файл лежить не в теці Windows: {}", f.name, short(exe)));
        }
        if !f.exists {
            add(3, t!("Файла процесса нет на диске — его удалили после запуска (так ведёт себя вредоносный код, а иногда и установщики)", "The process file is gone from disk - it was deleted after launch (malware does this, and sometimes installers)", ja: "プロセスのファイルがディスクから消えています - 起動後に削除されました (マルウェアが行う手口で、インストーラーでも起こることがあります)", pt: "O arquivo do processo sumiu do disco - foi excluído após a execução (malware faz isso, e às vezes instaladores também)", zh: "该进程文件已从磁盘上消失——它在启动后被删除了（恶意软件常这样做，安装程序有时也会）", es: "El archivo del proceso ya no está en el disco: se eliminó después de iniciarse (lo hace el malware y, a veces, los instaladores)", de: "Die Prozessdatei ist nicht mehr auf dem Datenträger - sie wurde nach dem Start gelöscht (Schadsoftware tut das, manchmal auch Installationsprogramme)", fr: "Le fichier du processus a disparu du disque : il a été supprimé après le lancement (c’est le cas de certains logiciels malveillants et parfois des installeurs)", tr: "İşlem dosyası diskten kaybolmuş; açıldıktan sonra silinmiş (zararlı yazılımlar ve bazen kurucular bunu yapar)", tw: "該處理程序檔案已從磁碟消失——它在啟動後遭到刪除（惡意軟體常這樣做，安裝程式有時也會）", uk: "Файла процесу немає на диску — його видалили після запуску (так поводиться шкідливий код, а інколи й інсталятори)").into());
        }
        let risky = RISKY_DIRS.iter().find(|(d, _)| e.contains(d));
        if let Some((_, what)) = risky {
            add(2, tf!("Запущен из {what}: {} — постоянные программы обычно стоят в Program Files или AppData\\Local\\Programs", "Started from {what}: {} - permanent programs usually live in Program Files or AppData\\Local\\Programs", ja: "{what}から起動されました: {} - 常駐するプログラムは通常 Program Files または AppData\\Local\\Programs にあります", pt: "Iniciado de {what}: {} - programas permanentes costumam ficar em Program Files ou AppData\\Local\\Programs", zh: "从{what}启动：{}——常驻程序通常位于 Program Files 或 AppData\\Local\\Programs", es: "Iniciado desde {what}: {}; los programas permanentes suelen estar en Program Files o AppData\\Local\\Programs", de: "Gestartet aus {what}: {} - dauerhaft installierte Programme liegen meist in Program Files oder AppData\\Local\\Programs", fr: "Lancé depuis {what} : {} — les programmes installés se trouvent généralement dans Program Files ou AppData\\Local\\Programs", tr: "{what} konumundan başladı: {} - kalıcı programlar genellikle Program Files veya AppData\\Local\\Programs altında bulunur", tw: "從{what}啟動：{}——常駐程式通常位於 Program Files 或 AppData\\Local\\Programs", uk: "Запущено з {what}: {} — постійні програми зазвичай містяться в Program Files або AppData\\Local\\Programs", short(exe)));
        }
        if !in_windows {
            match f.sig {
                Sig::Invalid => add(2, t!("Цифровая подпись файла недействительна или не вызывает доверия", "The file's digital signature is invalid or not trusted", ja: "ファイルのデジタル署名が無効、または信頼されていません", pt: "A assinatura digital do arquivo é inválida ou não é confiável", zh: "该文件的数字签名无效或不受信任", es: "La firma digital del archivo no es válida o no es de confianza", de: "Die digitale Signatur der Datei ist ungültig oder nicht vertrauenswürdig", fr: "La signature numérique du fichier est invalide ou non approuvée", tr: "Dosyanın dijital imzası geçersiz veya güvenilir değil", tw: "檔案的數位簽章無效或不受信任", uk: "Цифровий підпис файлу недійсний або не викликає довіри").into()),
                Sig::Unsigned if in_store_package(&e, &windir_prefix) => {}
                Sig::Unsigned if risky.is_some() => add(2, t!("Файл не подписан, а запущен из временной или пользовательской папки", "The file is unsigned and runs from a temporary or user folder", ja: "ファイルは署名されておらず、一時フォルダーまたはユーザー フォルダーから実行されています", pt: "O arquivo não é assinado e é executado de uma pasta temporária ou de usuário", zh: "该文件未签名，且从临时文件夹或用户文件夹运行", es: "El archivo no está firmado y se ejecuta desde una carpeta temporal o de usuario", de: "Die Datei ist nicht signiert und wird aus einem temporären oder Benutzerordner ausgeführt", fr: "Le fichier n’est pas signé et s’exécute depuis un dossier temporaire ou utilisateur", tr: "Dosya imzasız ve geçici ya da kullanıcı klasöründen çalışıyor", tw: "檔案未經簽署，且從暫存資料夾或使用者資料夾執行", uk: "Файл не підписаний і запущений із тимчасової або користувацької теки").into()),
                Sig::Unsigned => add(1, t!("Файл не имеет цифровой подписи (издатель не подтверждён) — для самописных и портативных программ это нормально", "The file has no digital signature (publisher not verified) - normal for home-made and portable programs", ja: "ファイルにデジタル署名がありません (発行元が未確認) - 自作やポータブル プログラムでは普通のことです", pt: "O arquivo não tem assinatura digital (editor não verificado) - normal para programas caseiros e portáteis", zh: "该文件没有数字签名（发布者未验证）——自制和便携程序属于正常情况", es: "El archivo no tiene firma digital (editor sin verificar); es normal en programas caseros y portables", de: "Die Datei hat keine digitale Signatur (Herausgeber nicht überprüft) - normal für selbstgeschriebene und portable Programme", fr: "Le fichier ne possède pas de signature numérique (éditeur non vérifié) — situation normale pour les programmes faits maison et portables", tr: "Dosyanın dijital imzası yok (yayıncı doğrulanmamış); kişisel ve taşınabilir programlarda normal olabilir", tw: "檔案沒有數位簽章（未驗證發行者）——自製或可攜式程式屬於正常情況", uk: "Файл не має цифрового підпису (видавця не підтверджено) — для самописних і портативних програм це нормально").into()),
                _ => {}
            }
        }
    }
    match (name.as_str(), parent.as_deref()) {
        ("svchost.exe", Some(p)) if p != "services.exe" => add(3, tf!("svchost.exe запущен не службой services.exe, а процессом «{}»", "svchost.exe was started not by services.exe but by the process '{}'", ja: "svchost.exe は services.exe ではなくプロセス '{}' によって起動されました", pt: "O svchost.exe foi iniciado não pelo services.exe, mas pelo processo '{}'", zh: "svchost.exe 不是由 services.exe 启动的，而是由进程「{}」启动", es: "svchost.exe no lo inició services.exe sino el proceso «{}»", de: "svchost.exe wurde nicht von services.exe, sondern vom Prozess „{}“ gestartet", fr: "svchost.exe a été démarré par le processus '{}' au lieu de services.exe", tr: "svchost.exe, services.exe yerine '{}' işlemi tarafından başlatılmış", tw: "svchost.exe 並非由 services.exe 啟動，而是由處理程序「{}」啟動", uk: "svchost.exe запущено не службою services.exe, а процесом «{}»", f.parent.unwrap_or(""))),
        ("lsass.exe", Some(p)) if p != "wininit.exe" => add(3, tf!("lsass.exe запущен не wininit.exe, а процессом «{}»", "lsass.exe was started not by wininit.exe but by the process '{}'", ja: "lsass.exe は wininit.exe ではなくプロセス '{}' によって起動されました", pt: "O lsass.exe foi iniciado não pelo wininit.exe, mas pelo processo '{}'", zh: "lsass.exe 不是由 wininit.exe 启动的，而是由进程「{}」启动", es: "lsass.exe no lo inició wininit.exe sino el proceso «{}»", de: "lsass.exe wurde nicht von wininit.exe, sondern vom Prozess „{}“ gestartet", fr: "lsass.exe a été démarré par le processus '{}' au lieu de wininit.exe", tr: "lsass.exe, wininit.exe yerine '{}' işlemi tarafından başlatılmış", tw: "lsass.exe 並非由 wininit.exe 啟動，而是由處理程序「{}」啟動", uk: "lsass.exe запущено не wininit.exe, а процесом «{}»", f.parent.unwrap_or(""))),
        _ => {}
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.sev));
    out
}

/// Файл действительно отсутствует? Только ошибка «не найден»: отказ в доступе, занятость и прочие сбои — не повод считать файл удалённым.
pub fn file_missing(path: &str) -> bool {
    !path.is_empty() && matches!(std::fs::metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Проверка цифровой подписи файла (WinVerifyTrust, без обращения к сети).
pub fn verify(path: &str) -> Sig {
    use windows_sys::Win32::Security::WinTrust::*;
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut file = WINTRUST_FILE_INFO { cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: wide.as_ptr(), hFile: null_mut(), pgKnownSubject: null_mut() };
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let no_ui = -1isize as *mut core::ffi::c_void; // INVALID_HANDLE_VALUE: без окон
        let rc = WinVerifyTrust(no_ui, &mut action, &mut data as *mut _ as *mut core::ffi::c_void);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(no_ui, &mut action, &mut data as *mut _ as *mut core::ffi::c_void);
        let _ = null::<u8>();
        verdict(rc as u32)
    }
}

fn verdict(rc: u32) -> Sig {
    match rc {
        0 => Sig::Signed,
        0x800B0100 => Sig::Unsigned,         // TRUST_E_NOSIGNATURE
        0x800B0003 | 0x800B0001 => Sig::Unknown, // формат файла не поддерживает подпись / нет провайдера
        0x80092003 => Sig::Unknown,          // CRYPT_E_FILE_ERROR: the file could not be read (no access, in use, gone)
        _ if rc >> 16 == 0x8007 => Sig::Unknown, // a Win32 error of the same kind: nothing is known about the signature
        _ => Sig::Invalid,
    }
}

/// What a file is, however it is named: the volume, the file's number on it, its size and when it was last written.
/// A file put in another one's place differs in at least one of them.
type FileId = (u32, u64, u64, u64);

fn file_id(path: &str) -> Option<FileId> {
    use std::os::windows::io::AsRawHandle;
    use winapi::um::fileapi::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let file = std::fs::File::open(path).ok()?;
    let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut i) } == 0 {
        return None;
    }
    let wide = |high: u32, low: u32| (high as u64) << 32 | low as u64;
    Some((i.dwVolumeSerialNumber, wide(i.nFileIndexHigh, i.nFileIndexLow), wide(i.nFileSizeHigh, i.nFileSizeLow), wide(i.ftLastWriteTime.dwHighDateTime, i.ftLastWriteTime.dwLowDateTime)))
}

/// A process as the list knows it: its number and when it started (a number is used again by a later process).
pub type ProcKey = (u32, u64);

/// The results kept by file are dropped when there are this many: nothing here may grow for as long as the program runs.
const MAX_FILES: usize = 4096;

/// The signature of a file as `known` has it for the file's identity, or checked now with `check` and kept. A result
/// is kept only when it is a definite one and the file was the same before and after the check: a file that could
/// not be read is asked about again by the next process, and one replaced meanwhile is not filed under the old one.
fn signature(path: &str, known: &mut HashMap<FileId, Sig>, id: impl Fn(&str) -> Option<FileId>, check: impl FnOnce(&str) -> Sig) -> Sig {
    let before = id(path);
    if let Some(sig) = before.and_then(|b| known.get(&b)) {
        return *sig;
    }
    let sig = check(path);
    if let Some(b) = before.filter(|b| sig != Sig::Unknown && id(path) == Some(*b)) {
        if known.len() >= MAX_FILES {
            known.clear();
        }
        known.insert(b, sig);
    }
    sig
}

/// Signature checks, done on a background thread so that the window does not wait for them.
///
/// The result is kept per process (number and start time), so every newly started process is looked at again, and
/// by the file's identity, not its path, so the same file is verified once and a file put in its place is verified
/// anew. Processes that ended are forgotten (`retain`).
pub struct SigCache {
    procs: Arc<Mutex<HashMap<ProcKey, Sig>>>,
    tx: mpsc::Sender<(ProcKey, String)>,
}

impl SigCache {
    pub fn new() -> Self {
        let procs: Arc<Mutex<HashMap<ProcKey, Sig>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<(ProcKey, String)>();
        let m = procs.clone();
        std::thread::spawn(move || {
            let mut files = HashMap::new();
            for (key, path) in rx {
                let sig = signature(&path, &mut files, file_id, verify);
                if let Ok(mut g) = m.lock() {
                    // only for a process that is still listed: `retain` may have dropped it meanwhile
                    if let Some(slot) = g.get_mut(&key) {
                        *slot = sig;
                    }
                }
            }
        });
        Self { procs, tx }
    }

    /// The known result at once; for a process not seen before the check is queued and the answer is Unknown.
    pub fn get(&self, proc: ProcKey, path: &str) -> Sig {
        let Ok(mut g) = self.procs.lock() else { return Sig::Unknown };
        if let Some(s) = g.get(&proc) {
            return *s;
        }
        g.insert(proc, Sig::Unknown);
        let _ = self.tx.send((proc, path.to_string()));
        Sig::Unknown
    }

    /// Forgets the processes `keep` does not name.
    pub fn retain(&self, keep: impl Fn(&ProcKey) -> bool) {
        if let Ok(mut g) = self.procs.lock() {
            g.retain(|k, _| keep(k));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(name: &'a str, exe: &'a str, parent: Option<&'a str>, exists: bool, sig: Sig) -> Facts<'a> {
        Facts { name, exe: Some(exe), parent, exists, sig, windir: r"C:\Windows" }
    }
    fn sev(r: &[Reason]) -> u8 {
        r.iter().map(|x| x.sev).max().unwrap_or(0)
    }

    #[test]
    fn normal_programs_are_not_flagged() {
        let r = assess(&facts("chrome.exe", r"C:\Program Files\Google\Chrome\Application\chrome.exe", Some("explorer.exe"), true, Sig::Signed));
        assert!(r.is_empty());
        let r = assess(&facts("svchost.exe", r"C:\Windows\System32\svchost.exe", Some("services.exe"), true, Sig::Unknown));
        assert!(r.is_empty());
    }

    #[test]
    fn fake_system_process_is_high() {
        let r = assess(&facts("svchost.exe", r"C:\Users\me\AppData\Local\Temp\svchost.exe", Some("services.exe"), true, Sig::Unsigned));
        assert_eq!(sev(&r), 3);
        assert!(r.iter().any(|x| x.text.contains("совпадает с системным")));
        assert!(r.iter().any(|x| x.text.contains("временной папки")));
    }

    #[test]
    fn wrong_parent_and_deleted_file_are_high() {
        assert_eq!(sev(&assess(&facts("svchost.exe", r"C:\Windows\System32\svchost.exe", Some("cmd.exe"), true, Sig::Unknown))), 3);
        assert_eq!(sev(&assess(&facts("lsass.exe", r"C:\Windows\System32\lsass.exe", Some("services.exe"), true, Sig::Unknown))), 3);
        assert_eq!(sev(&assess(&facts("a.exe", r"C:\Tools\a.exe", None, false, Sig::Signed))), 3);
    }

    #[test]
    fn downloads_and_signature_levels() {
        assert_eq!(sev(&assess(&facts("x.exe", r"C:\Users\me\Downloads\x.exe", None, true, Sig::Signed))), 2);
        assert_eq!(sev(&assess(&facts("x.exe", r"C:\Users\me\Downloads\x.exe", None, true, Sig::Unsigned))), 2);
        assert_eq!(sev(&assess(&facts("tool.exe", r"C:\Tools\tool.exe", None, true, Sig::Unsigned))), 1);
        assert_eq!(sev(&assess(&facts("tool.exe", r"C:\Tools\tool.exe", None, true, Sig::Invalid))), 2);
        // системные файлы из Windows подпись не проверяем (каталожные подписи) — не флагуем
        assert!(assess(&facts("notepad.exe", r"C:\Windows\notepad.exe", None, true, Sig::Unsigned)).is_empty());
    }

    #[test]
    fn store_apps_are_signed_as_a_package() {
        let dir = r"C:\Program Files\WindowsApps\Microsoft.WidgetsPlatformRuntime_1.6.19.0_x64__8wekyb3d8bbwe\WidgetService\WidgetService.exe";
        assert!(assess(&facts("WidgetService.exe", dir, None, true, Sig::Unsigned)).is_empty());
        assert_eq!(sev(&assess(&facts("WidgetService.exe", dir, None, true, Sig::Invalid))), 2, "a broken signature still counts");
        // folders of that name where anybody can put a file
        for exe in [r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\x.exe", r"D:\Program Files\WindowsApps\x.exe", r"C:\Program Files\WindowsAppsX\x.exe"] {
            assert_eq!(sev(&assess(&facts("x.exe", exe, None, true, Sig::Unsigned))), 1, "{exe}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_no_bad_signature() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = std::env::temp_dir().join(format!("rtaskmgr-sig-{}.exe", std::process::id()));
        std::fs::copy(std::env::current_exe().unwrap(), &f).unwrap();
        let path = f.display().to_string();
        assert_eq!(verify(&path), Sig::Unsigned);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&f).unwrap();
        assert_eq!(verify(&path), Sig::Unknown, "in use by another program");
        drop(held);
        std::fs::remove_file(&f).unwrap();
        assert_eq!(verify(&path), Sig::Unknown, "gone");
        assert_eq!(verdict(0x80070005), Sig::Unknown);
        // changed after signing, not trusted, expired
        assert_eq!([0x80096010, 0x800B0109, 0x800B0101].map(verdict), [Sig::Invalid; 3]);
    }

    #[test]
    fn missing_means_not_found_only() {
        assert!(file_missing(r"C:\no\such\file.exe"));
        assert!(!file_missing(r"C:\Windows\System32\cmd.exe"));
        assert!(!file_missing(r"C:\Windows\System32\..\System32\cmd.exe")); // путь с «..» (как у Git bash)
        assert!(!file_missing("")); // пустой путь — «неизвестно», а не «удалён»
    }

    #[test]
    fn real_signature_check_runs() {
        // cmd.exe лежит в каталоге Windows (подпись каталожная) — главное, что вызов не падает и даёт определённый ответ
        let s = verify(r"C:\Windows\System32\cmd.exe");
        assert!(matches!(s, Sig::Signed | Sig::Unsigned | Sig::Invalid | Sig::Unknown));
        // несуществующий файл не должен считаться подписанным
        assert_ne!(verify(r"C:\no\such\file.exe"), Sig::Signed);
    }

    #[test]
    fn windows_own_is_a_narrow_rule() {
        let w = r"C:\Windows";
        for own in [r"C:\Windows\explorer.exe", r"c:\windows\SYSTEM32\svchost.exe", r"C:/Windows/System32/wbem/WmiPrvSE.exe", r"C:\Windows\SysWOW64\cmd.exe", r"C:\Windows\WinSxS\amd64_x\TiWorker.exe", r"C:\Windows\SystemApps\Microsoft.Windows.Search_cw5n1h2txyewy\SearchApp.exe", r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe", r"C:\Windows\System32\spool\drivers\x64\3\a.exe", r"C:\Windows\System32\Tasksmgr\a.exe"] {
            assert!(windows_own(own, w) && windows_own(own, r"C:\Windows\"), "{own}");
        }
        // a sibling folder, the folder itself, folders users can write to, and anything not written out plainly
        for other in [
            r"C:\Windows.old\System32\svchost.exe", r"C:\Windows2\explorer.exe", r"C:\Windows", r"C:\Windows\", r"D:\Windows\System32\svchost.exe",
            r"C:\Windows\Temp\a.exe", r"C:\Windows\Tasks\a.exe", r"C:\Windows\tracing\a.exe", r"C:\Windows\debug\WIA\a.exe", r"C:\Windows\NewFolder\a.exe",
            r"C:\Windows\System32\spool\drivers\color\dwm.exe", r"C:\Windows\System32\Tasks\a.exe", r"C:\Windows\System32\Tasks\Microsoft\Windows\SyncCenter\a.exe", r"C:\Windows\SysWOW64\com\dmp\a.exe",
            r"C:\Windows\System32\Microsoft\Crypto\RSA\MachineKeys\a.exe", r"C:\Windows\System32\FxsTmp\a.exe", r"C:\Windows\System32\..\Temp\a.exe", r"C:\Windows\Temp\..\System32\cmd.exe", "",
        ] {
            assert!(!windows_own(other, w), "{other}");
        }
        // a system name there is flagged, and the signature counts like anywhere else
        assert_eq!(sev(&assess(&facts("dwm.exe", r"C:\Windows\System32\spool\drivers\color\dwm.exe", None, true, Sig::Signed))), 3);
        assert_eq!(sev(&assess(&facts("conhost.exe", r"C:\Windows\Tasks\conhost.exe", None, true, Sig::Unsigned))), 3);
        assert_eq!(sev(&assess(&facts("tool.exe", r"C:\Windows\Tasks\tool.exe", None, true, Sig::Unsigned))), 1);
        assert_eq!(sev(&assess(&facts("tool.exe", r"C:\Windows\tracing\tool.exe", None, true, Sig::Invalid))), 2);
    }

    #[test]
    fn a_signature_is_kept_by_what_the_file_is() {
        use std::cell::{Cell, RefCell};
        let ids: RefCell<HashMap<&str, FileId>> = RefCell::new(HashMap::from([("a.exe", (1, 10, 100, 1000)), ("copy.exe", (1, 10, 100, 1000))]));
        let id = |path: &str| ids.borrow().get(path).copied();
        let checks = Cell::new(0);
        let check = |sig: Sig| { let checks = &checks; move |_: &str| { checks.set(checks.get() + 1); sig } };
        let mut known = HashMap::new();
        assert_eq!(signature("a.exe", &mut known, id, check(Sig::Signed)), Sig::Signed);
        assert_eq!(signature("a.exe", &mut known, id, check(Sig::Invalid)), Sig::Signed, "the same file is not checked twice");
        assert_eq!(signature("copy.exe", &mut known, id, check(Sig::Invalid)), Sig::Signed, "another name of the same file");
        assert_eq!(checks.get(), 1);
        // another file under the old name: checked anew
        ids.borrow_mut().insert("a.exe", (1, 11, 90, 2000));
        assert_eq!(signature("a.exe", &mut known, id, check(Sig::Unsigned)), Sig::Unsigned);
        assert_eq!(checks.get(), 2);
        // nothing definite is not kept, nor is a file that cannot be identified
        ids.borrow_mut().insert("busy.exe", (1, 12, 5, 5));
        assert_eq!(signature("busy.exe", &mut known, id, check(Sig::Unknown)), Sig::Unknown);
        assert_eq!(signature("busy.exe", &mut known, id, check(Sig::Signed)), Sig::Signed);
        assert_eq!(signature("gone.exe", &mut known, id, check(Sig::Unsigned)), Sig::Unsigned);
        assert_eq!(signature("gone.exe", &mut known, id, check(Sig::Unsigned)), Sig::Unsigned);
        assert_eq!(checks.get(), 6);
        // replaced while it was being checked: the answer is given, not kept
        ids.borrow_mut().insert("swap.exe", (1, 13, 5, 5));
        let swapped = signature("swap.exe", &mut known, id, |_| { ids.borrow_mut().insert("swap.exe", (1, 14, 5, 5)); Sig::Signed });
        assert_eq!(swapped, Sig::Signed);
        assert!(!known.contains_key(&(1, 13, 5, 5)) && !known.contains_key(&(1, 14, 5, 5)));
        // and the list does not grow without end
        for n in 0..(MAX_FILES as u64 + 10) {
            signature("a.exe", &mut known, |_| Some((2, n, 0, 0)), |_| Sig::Signed);
        }
        assert!(known.len() <= MAX_FILES);
    }

    #[test]
    fn every_new_process_is_looked_at_and_ended_ones_are_forgotten() {
        let exe = std::env::current_exe().unwrap().display().to_string();
        assert!(file_id(&exe).is_some() && file_id(r"C:\no\such\file.exe").is_none());
        let cache = SigCache::new();
        assert_eq!(cache.get((1, 5), &exe), Sig::Unknown);
        assert_eq!(cache.get((1, 9), &exe), Sig::Unknown, "the same number, started later: another process");
        assert_eq!(cache.procs.lock().unwrap().len(), 2);
        cache.retain(|k| *k == (1, 9));
        assert_eq!(cache.procs.lock().unwrap().keys().copied().collect::<Vec<_>>(), [(1, 9)]);
        // the check arrives for the process that is still there
        let done = (0..200).any(|_| { std::thread::sleep(std::time::Duration::from_millis(25)); cache.get((1, 9), &exe) != Sig::Unknown });
        assert!(done, "the test binary is unsigned: a definite answer");
        assert_eq!(cache.procs.lock().unwrap().len(), 1);
    }

    #[test]
    fn windows_prefix_requires_separator() {
        let r = assess(&facts("svchost.exe", r"C:\Windows.old\svchost.exe", Some("services.exe"), true, Sig::Unsigned));
        assert_eq!(sev(&r), 3);
        let r2 = assess(&facts("lsass.exe", r"C:\Windows2\lsass.exe", Some("wininit.exe"), true, Sig::Unsigned));
        assert_eq!(sev(&r2), 3);
        let trailing = Facts { name: "svchost.exe", exe: Some(r"C:\Windows\System32\svchost.exe"), parent: Some("services.exe"), exists: true, sig: Sig::Unknown, windir: r"C:\Windows\" };
        assert!(assess(&trailing).is_empty());
    }
}
