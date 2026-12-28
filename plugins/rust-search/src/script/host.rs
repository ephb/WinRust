use super::*;

// ---------------------------------------------------------------- the host: what the sandbox may reach

/// A window as scripts see it.
#[derive(Clone, Debug, Default)]
pub struct Win {
    pub hwnd: i64,
    pub title: String,
    pub app: String,
    pub pid: i64,
}

/// The desktop side of the API. rs-launcher implements it on Win32; tests and `--check` use `NullHost`.
pub trait Host: Send + Sync {
    fn open(&self, target: &str);
    fn say(&self, title: &str, text: &str);
    fn copy(&self, text: &str);
    fn paste(&self) -> String;
    fn now(&self) -> String;
    fn windows(&self) -> Vec<Win>;
    fn active(&self) -> Option<Win>;
    /// focus, close, minimize, maximize, restore, snap (side in `arg`), move (`nums` = x, y, w, h)
    fn win_op(&self, hwnd: i64, op: &str, arg: &str, nums: [i64; 4]) -> bool;
    fn cpu(&self) -> f64;
    fn ram(&self) -> f64;
    fn battery(&self) -> i64;
    /// play_pause, next, previous, volume_up, volume_down, mute
    fn media(&self, op: &str);
    fn keys(&self, combo: &str) -> bool;
    fn type_text(&self, text: &str);
    fn fetch(&self, url: &str) -> Option<String>;
}

/// Does nothing: for `--check` and the store's check before installing.
pub struct NullHost;
impl Host for NullHost {
    fn open(&self, _: &str) {}
    fn say(&self, _: &str, _: &str) {}
    fn copy(&self, _: &str) {}
    fn paste(&self) -> String {
        String::new()
    }
    fn now(&self) -> String {
        "2026-01-01 00:00:00".into()
    }
    fn windows(&self) -> Vec<Win> {
        vec![]
    }
    fn active(&self) -> Option<Win> {
        None
    }
    fn win_op(&self, _: i64, _: &str, _: &str, _: [i64; 4]) -> bool {
        false
    }
    fn cpu(&self) -> f64 {
        0.0
    }
    fn ram(&self) -> f64 {
        0.0
    }
    fn battery(&self) -> i64 {
        -1
    }
    fn media(&self, _: &str) {}
    fn keys(&self, _: &str) -> bool {
        false
    }
    fn type_text(&self, _: &str) {}
    fn fetch(&self, _: &str) -> Option<String> {
        None
    }
}

/// What a mod with no permissions may `open()`: Windows settings pages, shell folders, existing folders and safe
/// documents or media. Never a web page (that takes `net:<host>`), never a program, installer, script, or unknown
/// handler: a script mod must not run code outside the sandbox.
pub fn may_open(t: &str) -> bool {
    may_open_for(t, &Perms::default())
}

/// The host of a web address that may go to the default browser as it is: `https://`, a plain host, and only
/// printable ASCII without blanks, quotes or the characters a command line gives a meaning. The shell puts the
/// address into the browser's command line, where a blank or a quote would start another argument.
pub fn web_host(url: &str) -> Option<String> {
    let url = url.trim();
    let safe = url.len() <= 2048 && url.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'`' | b'<' | b'>' | b'^' | b'|' | b'\\' | b'{' | b'}'));
    url_host(&url.to_ascii_lowercase()).filter(|_| safe)
}

/// What `open()` may open for a mod with these permissions: [`may_open`], and a web page only over `https://` on a
/// host the mod declared in `net:`. Whatever a mod can see (the text typed into the search card is enough) it could
/// otherwise send away in an address, and it could open any page at any time.
pub fn may_open_for(t: &str, perms: &Perms) -> bool {
    let trimmed = t.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let l = trimmed.to_ascii_lowercase();
    if l.starts_with("https://") {
        return web_host(trimmed).is_some_and(|host| perms.net.iter().any(|n| n == &host));
    }
    if l.starts_with("http://") {
        return false; // readable and changeable on the way
    }
    if l.starts_with("ms-settings:") {
        return winrust_common::settings::is_settings_uri(trimmed);
    }
    if let Some(folder) = l.strip_prefix("shell:") {
        // a folder's name only: shell:System\cmd.exe and shell:AppsFolder\... start programs
        return !folder.is_empty() && folder.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ');
    }
    // no UNC (merely looking at it logs on to that server), no stream names, no trailing dot Windows would drop
    let slash = |c: &&u8| matches!(**c, b'\\' | b'/');
    if l.as_bytes().iter().take(2).filter(slash).count() == 2 || l.ends_with('.') || l.get(2..).is_some_and(|r| r.contains(':')) {
        return false;
    }
    const SAFE_EXTS: &[&str] = &[
        "txt", "md", "log", "json", "csv", "tsv", "xml", "yaml", "yml", "toml", "ini", "cfg",
        "pdf", "rtf", "epub",
        "png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "tif", "tiff", "avif", "heic",
        "mp3", "mp4", "wav", "flac", "ogg", "m4a", "aac", "mkv", "webm", "avi", "mov",
        "docx", "xlsx", "pptx", "odt", "ods", "odp",
        "zip", "7z", "tar", "gz",
    ];
    let p = std::path::Path::new(trimmed);
    p.is_absolute() && (p.is_dir() || (p.is_file() && p.extension().is_some_and(|e| SAFE_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))))
}

// ---------------------------------------------------------------- permissions

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Perms {
    pub clipboard: bool,
    pub windows: bool,
    pub system: bool,
    pub keyboard: bool,
    pub search: bool,   // `search` blocks: they get the text typed into the search card
    pub messages: bool, // `say`: message boxes over other windows
    pub hotkeys: bool,  // `hotkey` blocks: key combinations taken from every program
    pub net: Vec<String>, // hosts `fetch` may reach and `open` may show
}

/// Most `expand` triggers one mod may register, and the shortest one: a mod that listed every pair of letters would
/// learn, pair by pair, what is typed.
pub const MAX_EXPAND: usize = 64;
pub const MIN_TRIGGER: usize = 3;

/// A script mod's global shortcut holds Win or at least two of Ctrl, Alt and Shift: Ctrl+C, Ctrl+V or Alt+F4 are not a
/// mod's to take from every program (`mods`: RegisterHotKey modifier bits).
pub fn hotkey_allowed(mods: u32) -> bool {
    mods & 8 != 0 || (mods & 7).count_ones() >= 2
}

/// `// permissions: clipboard, windows, net:api.example.com other.org` from the head comment.
pub fn perms_of(src: &str) -> Perms {
    let mut p = Perms::default();
    let Some(line) = header(src, "permissions") else { return p };
    let mut net = false;
    for w in line.split([',', ' ']).map(str::trim).filter(|w| !w.is_empty()) {
        let w = w.to_ascii_lowercase();
        match w.split_once(':') {
            Some(("net", h)) => {
                net = true;
                if !h.is_empty() {
                    p.net.push(h.to_string());
                }
            }
            _ if w == "clipboard" => p.clipboard = true,
            _ if w == "windows" => p.windows = true,
            _ if w == "system" => p.system = true,
            _ if w == "keyboard" => p.keyboard = true,
            _ if w == "search" => p.search = true,
            _ if w == "messages" => p.messages = true,
            _ if w == "hotkeys" => p.hotkeys = true,
            _ if net && w.contains('.') => p.net.push(w), // further hosts after net:
            _ => net = false,
        }
    }
    p
}

impl Perms {
    /// The mod can do what a program can: `keyboard` presses keys and types into whatever window is in front, which
    /// is enough to start anything. Only a mod in the signed list of checked mods is loaded with it.
    pub fn runs_programs(&self) -> bool {
        self.keyboard
    }

    /// One line per permission, in words, for the store's install dialog.
    pub fn describe(&self) -> Vec<String> {
        self.describe_with(&[])
    }

    /// [`describe`](Self::describe), the shortcuts line naming the combinations the mod takes.
    pub fn describe_with(&self, hotkeys: &[String]) -> Vec<String> {
        let mut v = vec![];
        if self.clipboard {
            // true of what a mod gets: every text that is copied, a password too, unless its program marked the copy as private
            v.push(t!("буфер обмена: читать и менять (в том числе скопированные пароли, если программа не пометила их как личные)", "clipboard: read and change (also passwords you copy, unless their program marks them as private)", ja: "クリップボード: 読み取りと変更 (コピーしたパスワードも含みます。コピー元のアプリが非公開と指定した場合を除く)", pt: "área de transferência: ler e alterar (inclusive senhas copiadas, a menos que o programa as marque como privadas)", zh: "剪贴板：读取和修改（包括你复制的密码，除非来源程序将其标记为私密）", es: "portapapeles: leer y cambiar (también las contraseñas que copies, salvo que su programa las marque como privadas)", de: "Zwischenablage: lesen und ändern (auch kopierte Passwörter, sofern ihr Programm sie nicht als privat kennzeichnet)", fr: "presse-papiers : lire et modifier (y compris les mots de passe copiés, sauf si leur programme les marque comme privés)", tr: "pano: oku ve değiştir (kopyaladığın parolalar dahil; programları bunları özel olarak işaretlemediyse)", tw: "剪貼簿：讀取與修改（包括您複製的密碼，除非來源程式將其標記為私密）", uk: "буфер обміну: читати та змінювати (зокрема скопійовані паролі, якщо програма не позначила їх як приватні)").to_string());
        }
        if self.windows {
            v.push(t!("окна: видеть, переключать, двигать и закрывать", "windows: see, switch, move and close", ja: "ウィンドウ: 表示、切り替え、移動、閉じる", pt: "janelas: ver, alternar, mover e fechar", zh: "窗口：查看、切换、移动和关闭", es: "ventanas: ver, cambiar, mover y cerrar", de: "Fenster: ansehen, wechseln, verschieben und schließen", fr: "fenêtres : afficher, basculer, déplacer et fermer", tr: "pencereler: gör, değiştir, taşı ve kapat", tw: "視窗：檢視、切換、移動與關閉", uk: "вікна: бачити, перемикати, переміщувати й закривати").to_string());
        }
        if self.system {
            v.push(t!("система: процессор, память, батарея, громкость и музыка", "system: CPU, memory, battery, volume and media", ja: "システム: CPU、メモリ、バッテリー、音量、メディア", pt: "sistema: CPU, memória, bateria, volume e mídia", zh: "系统：CPU、内存、电池、音量和媒体", es: "sistema: CPU, memoria, batería, volumen y multimedia", de: "System: CPU, Arbeitsspeicher, Akku, Lautstärke und Medien", fr: "système : processeur, mémoire, batterie, volume et médias", tr: "sistem: CPU, bellek, pil, ses ve medya", tw: "系統：CPU、記憶體、電池、音量與媒體", uk: "система: процесор, пам'ять, батарея, гучність і медіа").to_string());
        }
        if self.keyboard {
            v.push(t!("клавиатура: нажимать любые клавиши и печатать текст в любом окне от вашего имени. Так можно сделать всё, что можно сделать с клавиатуры, в том числе запускать программы", "keyboard: press any keys and type text into any window as if you did. That can do whatever you can do from the keyboard, including starting programs", ja: "キーボード: あなたの代わりに任意のキーを押し、任意のウィンドウに文字を入力します。プログラムの起動を含め、キーボードでできることは何でもできます", pt: "teclado: pressionar quaisquer teclas e digitar texto em qualquer janela como se fosse você. Isso permite fazer tudo o que você faz pelo teclado, inclusive iniciar programas", zh: "键盘：以你的名义按任意键并在任意窗口输入文字。这可以做到你用键盘能做的一切，包括启动程序", es: "teclado: pulsar cualquier tecla y escribir texto en cualquier ventana como si fueras tú. Eso permite hacer todo lo que haces con el teclado, incluido abrir programas", de: "Tastatur: beliebige Tasten drücken und Text in jedes Fenster eingeben, als wären Sie es. Damit geht alles, was Sie über die Tastatur tun können, auch Programme starten", fr: "clavier : appuyer sur n’importe quelles touches et saisir du texte dans n’importe quelle fenêtre comme si c’était vous. Cela permet tout ce que vous faites au clavier, y compris lancer des programmes", tr: "klavye: senin adına herhangi bir tuşa bas ve herhangi bir pencereye yazı yaz. Bu, program başlatmak dahil klavyeyle yapabildiğin her şeyi yapabilir", tw: "鍵盤：以您的名義按下任意按鍵並在任意視窗輸入文字。這能做到您用鍵盤能做的一切，包括啟動程式", uk: "клавіатура: натискати будь-які клавіші та вводити текст у будь-якому вікні від вашого імені. Так можна зробити все, що можна зробити з клавіатури, зокрема запускати програми").to_string());
        }
        if self.search {
            v.push(t!("поиск: видеть всё, что вы вводите в окне поиска", "search: see everything you type into the search card", ja: "検索: 検索カードに入力した内容をすべて見る", pt: "pesquisa: ver tudo o que você digita no cartão de pesquisa", zh: "搜索：看到你在搜索卡片中输入的所有内容", es: "búsqueda: ver todo lo que escribes en la tarjeta de búsqueda", de: "Suche: alles sehen, was Sie in die Suchkarte eingeben", fr: "recherche : voir tout ce que vous saisissez dans la carte de recherche", tr: "arama: arama kartına yazdığın her şeyi gör", tw: "搜尋：看到您在搜尋卡片中輸入的所有內容", uk: "пошук: бачити все, що ви вводите у вікні пошуку").to_string());
        }
        if self.messages {
            v.push(t!("сообщения: показывать окна сообщений поверх других окон", "messages: show message boxes on top of other windows", ja: "メッセージ: 他のウィンドウの上にメッセージボックスを表示", pt: "mensagens: mostrar caixas de mensagem sobre as outras janelas", zh: "消息：在其他窗口之上显示消息框", es: "mensajes: mostrar cuadros de mensaje encima de otras ventanas", de: "Meldungen: Meldungsfenster über anderen Fenstern anzeigen", fr: "messages : afficher des boîtes de message au-dessus des autres fenêtres", tr: "mesajlar: diğer pencerelerin üstünde mesaj kutuları göster", tw: "訊息：在其他視窗之上顯示訊息方塊", uk: "повідомлення: показувати вікна повідомлень поверх інших вікон").to_string());
        }
        if self.hotkeys {
            let keys = if hotkeys.is_empty() { String::new() } else { format!(" ({})", hotkeys.join(", ")) };
            v.push(t!("горячие клавиши: занимать сочетания клавиш во всех программах", "shortcuts: take key combinations in every program", ja: "ホットキー: すべてのプログラムでキーの組み合わせを占有", pt: "atalhos: ocupar combinações de teclas em todos os programas", zh: "快捷键：在所有程序中占用组合键", es: "atajos: ocupar combinaciones de teclas en todos los programas", de: "Hotkeys: Tastenkombinationen in allen Programmen belegen", fr: "raccourcis : réserver des combinaisons de touches dans tous les programmes", tr: "kısayollar: tüm programlarda tuş birleşimlerini üstlen", tw: "快速鍵：在所有程式中佔用按鍵組合", uk: "гарячі клавіші: займати сполучення клавіш у всіх програмах").to_string() + keys.as_str());
        }
        if !self.net.is_empty() {
            v.push(tf!("сеть: читать и открывать в браузере только {}", "network: read from and open in the browser only {}", ja: "ネットワーク: {} のみ読み取り、ブラウザーで開く", pt: "rede: ler e abrir no navegador apenas {}", zh: "网络：仅读取并在浏览器中打开 {}", es: "red: leer y abrir en el navegador solo {}", de: "Netzwerk: nur {} lesen und im Browser öffnen", fr: "réseau : lire et ouvrir dans le navigateur uniquement {}", tr: "ağ: yalnızca {} adresini oku ve tarayıcıda aç", tw: "網路：僅讀取並在瀏覽器中開啟 {}", uk: "мережа: читати й відкривати в браузері лише {}", self.net.join(", ")));
        }
        v
    }
}

pub(super) fn need(ok: bool, perm: &str) -> Res<()> {
    if ok {
        Ok(())
    } else {
        Err(tf!("нужно разрешение «{perm}»: добавьте в шапку мода строку // permissions: {perm}", "the permission \"{perm}\" is needed: add // permissions: {perm} to the mod's head comment", ja: "権限「{perm}」が必要です: MOD の先頭コメントに // permissions: {perm} を追加してください", pt: "é preciso a permissão \"{perm}\": adicione // permissions: {perm} ao comentário inicial do mod", zh: "需要权限“{perm}”：在模组开头注释里加上 // permissions: {perm}", es: "hace falta el permiso \"{perm}\": añade // permissions: {perm} al comentario inicial del mod", de: "Die Berechtigung „{perm}“ ist erforderlich: Fügen Sie // permissions: {perm} zum Kopfkommentar des Mods hinzu", fr: "l’autorisation « {perm} » est requise : ajoutez // permissions : {perm} au commentaire d’en-tête du mod", tr: "\"{perm}\" izni gerekiyor: modun başındaki yoruma // permissions: {perm} ekle", tw: "需要「{perm}」權限：請在模組開頭註解加入 // permissions: {perm}", uk: "потрібен дозвіл «{perm}»: додайте в заголовок мода рядок // permissions: {perm}").into())
    }
}

fn host_of(rest: &str) -> Option<String> {
    let host = rest.split(['/', '?', '#']).next()?;
    // no user@, \ or %xx: nothing curl could read differently than this does
    let (host, port) = host.split_once(':').unwrap_or((host, ""));
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) && port.chars().all(|c| c.is_ascii_digit())).then(|| host.to_ascii_lowercase())
}

/// The host of an https URL, lower case.
pub(super) fn url_host(url: &str) -> Option<String> {
    host_of(url.strip_prefix("https://")?)
}

