use crate::*;

pub(crate) static CHECKED: std::sync::Mutex<Option<HashMap<String, String>>> = std::sync::Mutex::new(None);

/// The store's catalog with each mod's "checked by a moderator" mark, downloaded at most every 10 minutes (each keystroke
/// asks again). Worker threads only. A missing or wrongly signed verified list leaves every mod unchecked, and an
/// unchecked mod that can start programs is not installed (`needs_check`).
///
/// While the stores are switched off (`store::DOWNLOADS_ENABLED`) nothing is downloaded: the list is what is in the
/// mods folder, so that it can be looked at and removed.
pub(crate) fn store_catalog() -> Option<Vec<(winrust_common::mods::Entry, bool)>> {
    use winrust_common::mods;
    if !winrust_common::store::DOWNLOADS_ENABLED {
        return Some(mods::local(&[]).into_iter().map(|e| (e, false)).collect());
    }
    static CACHE: std::sync::Mutex<Option<(Instant, Vec<mods::Entry>)>> = std::sync::Mutex::new(None);
    let cached = CACHE.lock().unwrap().as_ref().filter(|(at, _)| at.elapsed().as_secs() < 600).map(|(_, l)| l.clone());
    let list = match cached {
        Some(l) => l,
        None => {
            let l = mods::catalog()?;
            let list = mods::fetch(&format!("{}verified.txt", mods::STORE)).zip(mods::fetch(&format!("{}verified.sig", mods::STORE)));
            let signed = list.as_ref().and_then(|(t, s)| signed::verified(t.as_bytes(), s, signed::KEY));
            if let (Some((t, s)), true) = (&list, signed.is_some()) {
                checked::keep(t, s); // what is checked at install must still count when the mod is loaded tomorrow
            }
            let signed = signed.unwrap_or_default();
            *CHECKED.lock().unwrap() = Some(signed.into_iter().map(|(h, f)| (f, h)).collect());
            *CACHE.lock().unwrap() = Some((Instant::now(), l.clone()));
            l
        }
    };
    let checked = CHECKED.lock().unwrap().clone().unwrap_or_default();
    let local = mods::local(&list); // mods put in the folder by hand: listed too, so they do not look uninstalled (#808)
    Some(list.into_iter().map(|e| { let ok = checked.contains_key(&e.file); (e, ok) }).chain(local.into_iter().map(|e| (e, false))).collect())
}

// A mod file downloaded (and, for .rhai scripts, verified) by a worker thread: lParam = Box<ModGot>.
pub(crate) const WM_MODGOT: u32 = WM_APP + 10;

pub(crate) enum ModResult {
    DownloadFailed,
    Tampered,
    /// It can start programs and no moderator signed these bytes.
    Unchecked,
    ScriptErr(String),
    /// `perms`: a script mod's permissions and the global shortcuts it registers.
    Ready { text: String, perms: Option<(script::Perms, Vec<String>)> },
}

/// A mod from the store that can start programs is installed only as the copy a moderator signed: a command mod
/// (`.txt`, every line of it is a command line) and a script mod that asks for `keyboard`.
pub(crate) fn needs_check(file: &str, perms: Option<&script::Perms>) -> bool {
    !file.ends_with(".rhai") || perms.is_some_and(script::Perms::runs_programs)
}

pub(crate) struct ModGot {
    pub file: String,
    pub checked: bool,
    pub result: ModResult,
}

/// Runs on the download worker thread so untrusted scripts are never compiled or evaluated on the UI thread.
fn prepare_mod(file: &str, checked: bool, text: Option<String>) -> ModResult {
    let Some(text) = text else { return ModResult::DownloadFailed };
    if checked && CHECKED.lock().unwrap().as_ref().and_then(|c| c.get(file).cloned()) != Some(signed::sha256_hex(text.as_bytes())) {
        return ModResult::Tampered;
    }
    let perms = if file.ends_with(".rhai") {
        match script::check(&text) {
            Ok(sc) => Some((sc.perms.clone(), sc.hotkeys.iter().map(|h| h.0.clone()).collect())),
            Err(e) => return ModResult::ScriptErr(e),
        }
    } else {
        None
    };
    if !checked && needs_check(file, perms.as_ref().map(|p| &p.0)) {
        return ModResult::Unchecked;
    }
    ModResult::Ready { text, perms }
}

/// Store: shows what the downloaded mod is and does and saves it when the user agrees. A mod marked as checked must be
/// byte for byte the copy the moderator signed; scripts must compile. Startup programs and the script's top level run at once.
pub(crate) unsafe fn mod_got(h: HWND, got: ModGot) {
    use winrust_common::{mods::{self, Mod}, t, tf};
    let ModGot { file, checked, result } = got;
    store_win::refresh(); // the download is over: the store's button stops saying "Downloading"
    let (text, perms) = match result {
        ModResult::DownloadFailed => return note(&tf!("Не удалось скачать мод {file}. Проверьте подключение к интернету.", "Could not download the mod {file}. Check the internet connection.", ja: "MOD {file} をダウンロードできませんでした。インターネット接続を確認してください。", pt: "Não foi possível baixar o mod {file}. Verifique a conexão com a internet.", zh: "无法下载模组 {file}。请检查网络连接。", es: "No se pudo descargar el mod {file}. Revisa la conexión a internet.", de: "Der Mod {file} konnte nicht heruntergeladen werden. Prüfen Sie die Internetverbindung.", fr: "Impossible de télécharger le mod {file}. Vérifiez votre connexion Internet.", tr: "{file} modu indirilemedi. İnternet bağlantını kontrol et.", tw: "無法下載模組 {file}。請檢查網路連線。", uk: "Не вдалося завантажити мод {file}. Перевірте підключення до інтернету."), MB_ICONERROR),
        ModResult::Tampered => return note(&tf!("Мод {file} изменён после проверки модератором и не будет установлен.", "The mod {file} changed after the moderator checked it and will not be installed.", ja: "MOD {file} はモデレーターの確認後に変更されているため、インストールしません。", pt: "O mod {file} mudou depois da verificação do moderador e não será instalado.", zh: "模组 {file} 在审核后被修改过，不会安装。", es: "El mod {file} cambió después de que el moderador lo revisara y no se instalará.", de: "Der Mod {file} wurde nach der Prüfung durch den Moderator geändert und wird nicht installiert.", fr: "Le mod {file} a été modifié après sa vérification par un modérateur et ne sera pas installé.", tr: "{file} modu, moderatörün incelemesinden sonra değişmiş; yüklenmeyecek.", tw: "模組 {file} 在審核人員檢查後已遭修改，因此不會安裝。", uk: "Мод {file} змінено після перевірки модератором, тому його не буде встановлено."), MB_ICONERROR),
        ModResult::ScriptErr(e) => return note(&tf!("Мод {file} содержит ошибку:\n{e}", "The mod {file} has an error:\n{e}", ja: "MOD {file} にエラーがあります:\n{e}", pt: "O mod {file} tem um erro:\n{e}", zh: "模组 {file} 有错误：\n{e}", es: "El mod {file} tiene un error:\n{e}", de: "Der Mod {file} enthält einen Fehler:\n{e}", fr: "Le mod {file} contient une erreur :\n{e}", tr: "{file} modunda hata var:\n{e}", tw: "模組 {file} 發生錯誤：\n{e}", uk: "Мод {file} містить помилку:\n{e}"), MB_ICONERROR),
        ModResult::Unchecked => return note(&unchecked_text(&file), MB_ICONERROR),
        ModResult::Ready { text, perms } => (text, perms),
    };
    let mark = if checked {
        t!("✓ Проверено модератором WinRust", "✓ Checked by a WinRust moderator", ja: "✓ WinRust モデレーターが確認済み", pt: "✓ Verificado por um moderador da WinRust", zh: "✓ 已由 WinRust 审核员审核", es: "✓ Revisado por un moderador de WinRust", de: "✓ Von einem WinRust-Moderator geprüft", fr: "✓ Vérifié par un modérateur WinRust", tr: "✓ WinRust moderatörü tarafından kontrol edildi", tw: "✓ 已由 WinRust 審核人員檢查", uk: "✓ Перевірено модератором WinRust")
    } else {
        t!("⚠ Не проверено модератором: ставьте, только если доверяете автору", "⚠ Not checked by a moderator: install only if you trust the author", ja: "⚠ モデレーター未確認: 作者を信頼できる場合のみインストールしてください", pt: "⚠ Não verificado por um moderador: instale só se confiar no autor", zh: "⚠ 未经审核：仅在信任作者时安装", es: "⚠ Sin revisar por un moderador: instálalo solo si confías en el autor", de: "⚠ Nicht von einem Moderator geprüft: Installieren Sie ihn nur, wenn Sie dem Autor vertrauen", fr: "⚠ Non vérifié par un modérateur : installez-le uniquement si vous faites confiance à son auteur", tr: "⚠ Moderatör kontrolünden geçmedi: yalnızca yazara güveniyorsan yükle", tw: "⚠ 未經審核人員檢查：僅在信任作者時安裝", uk: "⚠ Не перевірено модератором: установлюйте, лише якщо довіряєте автору")
    };
    let body = if let Some((perms, keys)) = perms {
        let outside = perms.runs_programs();
        let perms = perms.describe_with(&keys);
        let head = |k| script::header(&text, k).unwrap_or("").to_string();
        let can = if perms.is_empty() {
            t!("Разрешений не просит: только свои команды, таймеры и виджеты на панели.", "Asks for no permissions: only its own commands, timers and bar widgets.", ja: "権限は不要です: 自分のコマンド、タイマー、バーのウィジェットのみ。", pt: "Não pede permissões: só os próprios comandos, temporizadores e widgets da barra.", zh: "不需要任何权限：只有自己的命令、定时器和任务栏小组件。", es: "No pide permisos: solo sus propios comandos, temporizadores y widgets de la barra.", de: "Verlangt keine Berechtigungen: nur eigene Befehle, Timer und Leisten-Widgets.", fr: "Ne demande aucune autorisation : uniquement ses propres commandes, minuteries et widgets de la barre.", tr: "İzin istemiyor: yalnızca kendi komutları, zamanlayıcıları ve çubuk widget'ları.", tw: "不需要任何權限：僅使用自身的命令、計時器與工作列小工具。", uk: "Дозволів не запитує: лише власні команди, таймери та віджети на панелі.").to_string()
        } else {
            tf!("Просит разрешения:\n• {}", "Asks for:\n• {}", ja: "必要な権限:\n• {}", pt: "Pede permissão para:\n• {}", zh: "需要的权限：\n• {}", es: "Pide:\n• {}", de: "Verlangt:\n• {}", fr: "Demande les autorisations suivantes :\n• {}", tr: "İstenen izinler:\n · {}", tw: "要求權限：\n• {}", uk: "Запитує дозволи:\n• {}", perms.join("\n• "))
        };
        // the last line must be true of this mod: one that types and presses keys is not held by the sandbox
        let closing = if outside {
            t!("Этот мод песочница не удерживает: с разрешением «клавиатура» он может сделать всё, что можете вы, в том числе запускать программы. Ставьте его, только если доверяете ему как программе.", "The sandbox does not hold this mod: with the keyboard permission it can do whatever you can do, including starting programs. Install it only if you trust it like a program.", ja: "この MOD はサンドボックスでは抑えられません: キーボード権限があれば、プログラムの起動を含め、あなたにできることは何でもできます。プログラムと同じように信頼できる場合のみインストールしてください。", pt: "A sandbox não segura este mod: com a permissão de teclado ele pode fazer tudo o que você pode, inclusive iniciar programas. Instale-o só se confiar nele como em um programa.", zh: "沙盒管不住这个模组：有了键盘权限，它能做你能做的一切，包括启动程序。仅在像信任程序一样信任它时才安装。", es: "El entorno aislado no contiene a este mod: con el permiso de teclado puede hacer todo lo que tú puedes, incluido abrir programas. Instálalo solo si confías en él como en un programa.", de: "Die Sandbox hält diesen Mod nicht auf: Mit der Tastatur-Berechtigung kann er alles tun, was Sie tun können, auch Programme starten. Installieren Sie ihn nur, wenn Sie ihm wie einem Programm vertrauen.", fr: "L’environnement isolé ne retient pas ce mod : avec l’autorisation clavier, il peut faire tout ce que vous pouvez faire, y compris lancer des programmes. Installez-le uniquement si vous lui faites confiance comme à un programme.", tr: "Sandbox bu modu tutamaz: klavye izniyle, program başlatmak dahil senin yapabildiğin her şeyi yapabilir. Yalnızca ona bir program kadar güveniyorsan yükle.", tw: "沙箱管不住這個模組：有了鍵盤權限，它能做您能做的一切，包括啟動程式。僅在像信任程式一樣信任它時才安裝。", uk: "Пісочниця не стримує цей мод: з дозволом «клавіатура» він може зробити все, що можете ви, зокрема запускати програми. Установлюйте його, лише якщо довіряєте йому як програмі.")
        } else {
            t!("Скрипт-мод работает в песочнице WinRust: не запускает программы и не трогает ваши файлы.", "Script mods run in the WinRust sandbox: they cannot start programs or touch your files.", ja: "スクリプト MOD は WinRust のサンドボックスで動作し、プログラムの起動やファイルへのアクセスはできません。", pt: "Mods de script rodam na sandbox da WinRust: não iniciam programas nem mexem nos seus arquivos.", zh: "脚本模组在 WinRust 沙盒中运行：不能启动程序，也碰不到你的文件。", es: "Los mods de script se ejecutan en el entorno aislado de WinRust: no pueden abrir programas ni tocar tus archivos.", de: "Skript-Mods laufen in der WinRust-Sandbox: Sie können keine Programme starten und Ihre Dateien nicht anfassen.", fr: "Les mods scriptés s’exécutent dans l’environnement isolé de WinRust : ils ne peuvent ni lancer de programmes ni accéder à vos fichiers.", tr: "Betik modları WinRust sandbox'ında çalışır: program başlatamaz veya dosyalarına dokunamaz.", tw: "指令碼模組在 WinRust 沙箱中執行：無法啟動程式，也無法存取您的檔案。", uk: "Скрипт-мод працює в пісочниці WinRust: не запускає програми і не чіпає ваші файли.")
        };
        tf!("{}\nАвтор: {}\n{}\n\n{can}\n\n{closing}", "{}\nAuthor: {}\n{}\n\n{can}\n\n{closing}", ja: "{}\n作者: {}\n{}\n\n{can}\n\n{closing}", pt: "{}\nAutor: {}\n{}\n\n{can}\n\n{closing}", zh: "{}\n作者：{}\n{}\n\n{can}\n\n{closing}", es: "{}\nAutor: {}\n{}\n\n{can}\n\n{closing}", de: "{}\nAutor: {}\n{}\n\n{can}\n\n{closing}", fr: "{}\nAuteur : {}\n{}\n\n{can}\n\n{closing}", tr: "{}\nYazar: {}\n{}\n\n{can}\n\n{closing}", tw: "{}\n作者：{}\n{}\n\n{can}\n\n{closing}", uk: "{}\nАвтор: {}\n{}\n\n{can}\n\n{closing}", head("name"), head("author"), head("description"))
    } else {
        let what: Vec<String> = mods::parse(&text).iter().map(|m| match m {
            Mod::Hotkey { cmd, .. } => format!("{}  {cmd}", t!("клавиши:", "hotkey:", ja: "ホットキー:", pt: "atalho:", zh: "快捷键：", es: "atajo:", de: "Hotkey:", fr: "raccourci clavier :", tr: "kısayol:", tw: "快速鍵：", uk: "клавіші:")),
            Mod::Command { name, cmd } => format!("{} {name}  →  {cmd}", t!("команда:", "command:", ja: "コマンド:", pt: "comando:", zh: "命令：", es: "comando:", de: "Befehl:", fr: "commande :", tr: "komut:", tw: "命令：", uk: "команда:")),
            Mod::Startup { name, cmd } => format!("{} {name}  →  {cmd}", t!("при входе:", "at logon:", ja: "ログオン時:", pt: "ao entrar:", zh: "登录时：", es: "al iniciar sesión:", de: "bei der Anmeldung:", fr: "à l’ouverture de session :", tr: "oturum açınca:", tw: "登入時：", uk: "під час входу:")),
        }).collect();
        tf!("Он запускает с вашими обычными правами:\n{}", "It runs, with your normal rights:\n{}", ja: "通常の権限で次を実行します:\n{}", pt: "Ele executa, com seus direitos normais:\n{}", zh: "它会以你的普通权限运行：\n{}", es: "Ejecuta, con tus permisos normales:\n{}", de: "Er führt mit Ihren normalen Rechten aus:\n{}", fr: "Il s’exécute avec vos droits habituels :\n{}", tr: "Normal kullanıcı izninle çalışır:\n{}", tw: "它將以您的一般權限執行：\n{}", uk: "Він запускає з вашими звичайними правами:\n{}", what.join("\n"))
    };
    let ask = tf!("Установить мод {file}?\n\n{mark}\n\n{body}", "Install the mod {file}?\n\n{mark}\n\n{body}", ja: "MOD {file} をインストールしますか?\n\n{mark}\n\n{body}", pt: "Instalar o mod {file}?\n\n{mark}\n\n{body}", zh: "安装模组 {file}？\n\n{mark}\n\n{body}", es: "¿Instalar el mod {file}?\n\n{mark}\n\n{body}", de: "Mod {file} installieren?\n\n{mark}\n\n{body}", fr: "Installer le mod {file} ?\n\n{mark}\n\n{body}", tr: "{file} modu yüklensin mi?\n\n{mark}\n\n{body}", tw: "安裝模組 {file}？\n\n{mark}\n\n{body}", uk: "Установити мод {file}?\n\n{mark}\n\n{body}");
    if ask_box(h, &ask, MB_YESNO | if checked { MB_ICONQUESTION } else { MB_ICONWARNING }) != IDYES {
        return;
    }
    match mods::install(&file, &text) {
        Ok(new) => {
            load_mods(h);
            run_startups(&new);
        }
        Err(e) => note(&e, MB_ICONERROR),
    }
    store_win::refresh();
}

fn unchecked_text(file: &str) -> String {
    winrust_common::tf!("Мод {file} может запускать программы и не проверен модератором: он не будет установлен.", "The mod {file} can start programs and is not checked by a moderator: it will not be installed.", ja: "MOD {file} はプログラムを起動でき、モデレーターの確認を受けていないため、インストールしません。", pt: "O mod {file} pode iniciar programas e não foi verificado por um moderador: não será instalado.", zh: "模组 {file} 可以启动程序且未经审核，不会安装。", es: "El mod {file} puede abrir programas y no lo ha revisado un moderador: no se instalará.", de: "Der Mod {file} kann Programme starten und wurde nicht von einem Moderator geprüft: Er wird nicht installiert.", fr: "Le mod {file} peut lancer des programmes et n’a pas été vérifié par un modérateur : il ne sera pas installé.", tr: "{file} modu program başlatabilir ve moderatör kontrolünden geçmedi: yüklenmeyecek.", tw: "模組 {file} 可以啟動程式且未經審核人員檢查，因此不會安裝。", uk: "Мод {file} може запускати програми й не перевірений модератором: його не буде встановлено.")
}

/// The `startup` lines: at the card's own start (logon) and when their mod is installed.
pub(crate) unsafe fn run_startups(mods: &[winrust_common::mods::Mod]) {
    for m in mods {
        if let winrust_common::mods::Mod::Startup { cmd, .. } = m {
            run_mod_cmd(cmd);
        }
    }
}

/// A mod's command: a script mod's closure (on a worker thread, so a slow script never freezes the card), else a command line.
pub(crate) unsafe fn run_mod_cmd(cmd: &str) {
    let Some(rest) = cmd.strip_prefix(quick::SCRIPT) else {
        let (file, args) = command_parts(cmd);
        start_cmd(file, args, false, None);
        return;
    };
    let Some((si, which)) = rest.split_once(':') else { return };
    let Some(sc) = si.parse::<usize>().ok().and_then(|i| st(|s| s.scripts.get(i).and_then(|x| x.2.clone()))) else { return };
    let (hot, idx) = (which.starts_with('h'), which[1..].parse::<usize>().unwrap_or(usize::MAX));
    std::thread::spawn(move || {
        let f = if hot { sc.hotkeys.get(idx).map(|x| &x.1) } else { sc.commands.get(idx).map(|x| &x.1) };
        if let Some(Err(e)) = f.map(|f| sc.call(f, ())) {
            note(&winrust_common::tf!("Ошибка в моде: {e}", "Mod error: {e}", ja: "MOD のエラー: {e}", pt: "Erro no mod: {e}", zh: "模组错误：{e}", es: "Error del mod: {e}", de: "Mod-Fehler: {e}", fr: "Erreur du mod : {e}", tr: "Mod hatası: {e}", tw: "模組錯誤：{e}", uk: "Помилка в моді: {e}"), MB_ICONERROR);
        }
    });
}

/// What Enter does on an instant row (quick.rs).
pub(crate) unsafe fn quick_act(h: HWND, act: &str) {
    if let Some((add, checked, file)) = quick::store_act(act) {
        let file = file.to_string();
        if add {
            if let Err(off) = winrust_common::store::check() {
                store_win::refresh();
                return note(&off, MB_ICONINFORMATION);
            }
            let hw = h as isize;
            std::thread::spawn(move || {
                let text = winrust_common::mods::fetch(&format!("{}{file}", winrust_common::mods::STORE));
                let result = prepare_mod(&file, checked, text);
                let ptr = Box::into_raw(Box::new(ModGot { file, checked, result }));
                if unsafe { PostMessageW(hw as HWND, WM_MODGOT, 0, ptr as isize) } == 0 {
                    unsafe { drop(Box::from_raw(ptr)) };
                }
            });
        } else {
            let ask = winrust_common::tf!("Удалить мод {file}?", "Remove the mod {file}?", ja: "MOD {file} を削除しますか?", pt: "Remover o mod {file}?", zh: "移除模组 {file}？", es: "¿Quitar el mod {file}?", de: "Mod {file} entfernen?", fr: "Supprimer le mod {file} ?", tr: "{file} modu kaldırılsın mı?", tw: "移除模組 {file}？", uk: "Видалити мод {file}?");
            if ask_box(h, &ask, MB_YESNO | MB_ICONQUESTION) == IDYES {
                if let Err(e) = winrust_common::mods::remove(&file) {
                    note(&e, MB_ICONERROR);
                }
                load_mods(h);
                store_win::refresh();
            }
        }
        return;
    }
    if let Some(text) = act.strip_prefix("copy:") {
        let equation = if GetKeyState(VK_SHIFT as i32) < 0 {
            let q = st(|s| String::from_utf16_lossy(&s.text));
            quick::expression(&q).filter(|_| quick::calc(&q).is_some()).map(|(e, _)| format!("{e}={text}"))
        } else { None };
        set_clip(equation.as_deref().unwrap_or(text));
    } else if let Some(url) = act.strip_prefix("sopen:") {
        // a mod's search row: mods_rt::search_rows let it through for that mod's `net:` hosts; here once more, that
        // it is a plain https address or something any mod may open
        if script::web_host(url).is_some() || script::may_open(url) {
            ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL);
        }
    } else if let Some(cmd) = act.strip_prefix("run:") {
        run_mod_cmd(cmd);
    } else if let Some(pid) = act.strip_prefix("kill:").and_then(|p| p.parse().ok()) {
        winrust_common::proc::kill(pid);
    } else if act == "store" {
        store_win::open(h);
    } else if act == "issue" {
        issue_win::open(h);
    } else if act == "apps" {
        apps_win::open(h);
    } else if act == "mods" {
        if let Some(d) = winrust_common::mods::dir() {
            let _ = winrust_common::secure::user_create_dir_all(&d);
            open_path(d.to_string_lossy().into_owned());
        }
    }
}

/// The most clipboard text handed to mods, in UTF-16 units: what a script string may hold at most.
const CLIP_MAX: usize = 1 << 19;

pub(crate) unsafe fn get_clip() -> String {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    if OpenClipboard(null_mut()) == 0 {
        return String::new();
    }
    let g = GetClipboardData(13); // CF_UNICODETEXT
    let mut s = String::new();
    if !g.is_null() {
        let p = GlobalLock(g as _) as *const u16;
        if !p.is_null() {
            // never past the block (any program can put text without its closing zero there), nor more than a mod can hold
            let max = (GlobalSize(g as _) / 2).min(CLIP_MAX);
            let n = (0..max).take_while(|&i| *p.add(i) != 0).count();
            s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            GlobalUnlock(g as _);
        }
    }
    CloseClipboard();
    s
}

pub(crate) unsafe fn set_clip(text: &str) {
    let _ = try_copy(GetActiveWindow(), text);
}
pub(crate) unsafe fn try_copy(h: HWND, text: &str) -> bool {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let w = wide(text);
    if OpenClipboard(h) == 0 {
        return false;
    }
    EmptyClipboard();
    let mut ok = false;
    let g = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
    if !g.is_null() {
        let data = GlobalLock(g);
        if !data.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), data as *mut u16, w.len());
            GlobalUnlock(g);
            ok = !SetClipboardData(13, g as _).is_null();
        }
        if !ok {
            GlobalFree(g);
        }
    }
    CloseClipboard();
    ok
}

// Mod hotkeys: ids from MOD_KEY0 up, re-registered on every open so an edited mod file takes effect without a restart.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_mod_verifies_scripts_and_tampering_off_ui_thread() {
        assert!(matches!(prepare_mod("a.rhai", false, None), ModResult::DownloadFailed));
        // A tampered checked mod is rejected before running script::check
        assert!(matches!(prepare_mod("test-tamper-2849.rhai", true, Some("sleep(1e300)".into())), ModResult::Tampered));
        // Unchecked .rhai errors are surfaced without panicking
        assert!(matches!(prepare_mod("a.rhai", false, Some("sleep(1e300)".into())), ModResult::ScriptErr(_)));
        // Valid .rhai returns parsed permissions
        match prepare_mod("a.rhai", false, Some("// permissions: clipboard, hotkeys\ncommand \"x\" { 1 }\nhotkey \"Win+Shift+D\" { 1 }".into())) {
            ModResult::Ready { perms: Some((p, keys)), .. } => assert!(p.clipboard && keys == ["Win+Shift+D"]),
            _ => panic!("expected Ready with clipboard permission"),
        }
    }

    #[test]
    fn what_can_start_programs_is_installed_only_as_the_signed_copy() {
        let kb = "// permissions: keyboard\nexpand \";date\" { today() }";
        let txt = "startup Tool = tool.exe";
        // not marked as checked (which also is what a missing or wrongly signed list leaves): refused
        assert!(matches!(prepare_mod("kb.rhai", false, Some(kb.into())), ModResult::Unchecked));
        assert!(matches!(prepare_mod("tool.txt", false, Some(txt.into())), ModResult::Unchecked));
        // marked as checked: the bytes must be the signed ones
        *CHECKED.lock().unwrap() = Some([("kb-2849.rhai".to_string(), signed::sha256_hex(kb.as_bytes())), ("tool-2849.txt".to_string(), signed::sha256_hex(txt.as_bytes()))].into());
        assert!(matches!(prepare_mod("kb-2849.rhai", true, Some(kb.into())), ModResult::Ready { perms: Some(_), .. }));
        assert!(matches!(prepare_mod("tool-2849.txt", true, Some(txt.into())), ModResult::Ready { perms: None, .. }));
        assert!(matches!(prepare_mod("kb-2849.rhai", true, Some(format!("{kb}\n"))), ModResult::Tampered));
        assert!(matches!(prepare_mod("tool-2849.txt", true, Some("startup Tool = other.exe".into())), ModResult::Tampered));
        *CHECKED.lock().unwrap() = None;
        assert!(needs_check("a.txt", None) && !needs_check("a.rhai", Some(&script::Perms { clipboard: true, windows: true, system: true, ..Default::default() })));
    }

    #[test]
    fn the_store_lists_only_the_mods_folder_while_it_is_off() {
        assert!(winrust_common::store::check().is_err(), "flip this test together with DOWNLOADS_ENABLED");
        assert!(store_catalog().is_some_and(|l| l.iter().all(|(_, checked)| !checked)));
    }
}
