//! Installing from the app store: the question the user answers before anything is downloaded, and the download.
use super::*;

fn failed(err: &str) -> String {
    tf!("Не удалось установить: {err}", "Install failed: {err}", ja: "インストールに失敗しました: {err}", pt: "Falha na instalação: {err}", zh: "安装失败：{err}", cs: "Instalace selhala: {err}", es: "Error de instalación: {err}", de: "Installation fehlgeschlagen: {err}", fr: "Échec de l’installation : {err}", tr: "Yükleme başarısız: {err}", tw: "安裝失敗：{err}", ko: "설치 실패: {err}", uk: "Не вдалося встановити: {err}")
}

/// What the user agrees to: where the program comes from, at which commit, which file with which checksum, and what
/// it says it needs. A store app is a program: nothing holds it to those permissions.
fn confirm_text(e: &store::IndexEntry, m: &store::Manifest) -> String {
    let host = m.download.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or("");
    let details = format!("github.com/{}\ncommit {}\n{}  ({host})\nSHA-256 {}", e.repo, e.commit, e.file, m.sha256.to_lowercase());
    let asks = if m.permissions.is_empty() { String::new() } else { format!("\n\n• {}", m.permissions.join("\n• ")) };
    tf!("Установить {} {} (автор: {})?\n\n{details}{asks}\n\nЭто программа: она работает с вашими правами, без песочницы, и не проверена WinRust. Ставьте её, только если доверяете автору.", "Install {} {} by {}?\n\n{details}{asks}\n\nThis is a program: it runs with your rights, outside any sandbox, and WinRust has not checked it. Install it only if you trust its author.", ja: "{} {} (作者: {}) をインストールしますか?\n\n{details}{asks}\n\nこれはプログラムです: あなたの権限でサンドボックスなしに動作し、WinRust は確認していません。作者を信頼できる場合のみインストールしてください。", pt: "Instalar {} {} de {}?\n\n{details}{asks}\n\nIsto é um programa: roda com os seus direitos, fora de qualquer sandbox, e a WinRust não o verificou. Instale-o só se confiar no autor.", zh: "安装 {} {}（作者 {}）？\n\n{details}{asks}\n\n这是一个程序：它以你的权限运行，不受沙盒限制，WinRust 也没有检查过它。仅在信任作者时安装。", cs: "Nainstalovat {} {} od {}?\n\n{details}{asks}\n\nToto je program: běží s vašimi právy, mimo sandbox, a WinRust jej nekontroloval. Instalujte jej, jen pokud autorovi důvěřujete.", es: "¿Instalar {} {} de {}?\n\n{details}{asks}\n\nEsto es un programa: se ejecuta con tus permisos, fuera de cualquier entorno aislado, y WinRust no lo ha revisado. Instálalo solo si confías en su autor.", de: "{} {} von {} installieren?\n\n{details}{asks}\n\nDies ist ein Programm: Es läuft mit Ihren Rechten, ohne Sandbox, und WinRust hat es nicht geprüft. Installieren Sie es nur, wenn Sie dem Autor vertrauen.", fr: "Installer {} {} de {} ?\n\n{details}{asks}\n\nCeci est un programme : il s’exécute avec vos droits, hors de tout environnement isolé, et WinRust ne l’a pas vérifié. Installez-le uniquement si vous faites confiance à son auteur.", tr: "{} {} ({}) yüklensin mi?\n\n{details}{asks}\n\nBu bir program: senin izinlerinle, sandbox dışında çalışır ve WinRust tarafından kontrol edilmedi. Yalnızca yazarına güveniyorsan yükle.", tw: "安裝 {} {}（作者 {}）？\n\n{details}{asks}\n\n這是一個程式：它以您的權限執行，不受沙箱限制，WinRust 也未檢查過它。僅在信任作者時安裝。", ko: "{} {} (제작: {})을(를) 설치할까요?\n\n{details}{asks}\n\n이것은 프로그램입니다: 사용자 권한으로 샌드박스 없이 실행되며 WinRust가 검사하지 않았습니다. 제작자를 신뢰할 때만 설치하세요.", uk: "Установити {} {} (автор: {})?\n\n{details}{asks}\n\nЦе програма: вона працює з вашими правами, без пісочниці, і WinRust її не перевіряв. Установлюйте її, лише якщо довіряєте авторові.", e.name, m.version, e.author)
}

/// WM_APPS_CONFIRM: the manifest is here. Nothing is downloaded unless the user says yes (No is the default button).
pub(super) unsafe fn confirm(h: HWND, entry: store::IndexEntry, prepared: Result<store::Prepared, String>) {
    let done = |msg: String| {
        ss(|s| { s.busy = false; s.status = msg; });
        InvalidateRect(h, null(), 0);
    };
    let prepared = match prepared {
        Ok(p) => p,
        Err(err) => return done(failed(&err)),
    };
    let text = confirm_text(&entry, &prepared.manifest);
    if MessageBoxW(h, wide(&text).as_ptr(), wide(&entry.name).as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
        return done(String::new());
    }
    let hw = h as isize;
    std::thread::spawn(move || {
        let res = store::install_prepared(&entry, &prepared);
        unsafe {
            let msg = match res {
                Ok(_) => String::new(),
                Err(err) => failed(&err),
            };
            let ptr = Box::into_raw(Box::new(msg));
            if PostMessageW(hw as HWND, WM_APPS_INSTALL_DONE, 0, ptr as isize) == 0 {
                drop(Box::from_raw(ptr));
            }
        }
    });
}

pub(super) unsafe fn report() {
    let version = winrust_common::install::installed_version().unwrap_or_else(|| "unknown".to_string());
    let body = store::issue_tool_body("Bug", "", &version, winrust_common::windows_build(), None);
    let title = t!("Проблема из магазина приложений WinRust", "Issue from WinRust app store", ja: "WinRust アプリストアからの報告", pt: "Problema da loja de apps da WinRust", zh: "来自 WinRust 应用商店的问题", cs: "Problém z obchodu s aplikacemi WinRust", es: "Problema de la tienda de apps de WinRust", de: "Problem aus dem WinRust App-Store", fr: "Problème depuis la boutique d’applications WinRust", tr: "WinRust uygulama mağazasından sorun", tw: "來自 WinRust 應用程式商店的問題", ko: "WinRust 앱 스토어에서 보낸 문제", uk: "Проблема з магазину застосунків WinRust");
    let url = store::issue_url("HuhDept/WinRust", title, &body);
    let _ = store::open_in_browser(&url);
}
