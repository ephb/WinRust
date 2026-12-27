//! Console, terminal, VS Code, shortcut target, and shared menu label helpers.
use crate::*;

/// Opens a command prompt in `dir`.
pub(crate) fn open_cmd(dir: &Path) {
    // cmd.exe of this Windows, not what COMSPEC or the PATH names
    let Some(comspec) = winrust_common::launch::system_tool("cmd") else { return };
    let d = dir.to_string_lossy();
    // cmd refuses a network folder as its current folder and opens in C:\Windows: `pushd` gives the folder a drive letter
    let _ = match system32().filter(|_| d.starts_with(r"\\") && !d.starts_with(r"\\?\")) {
        Some(sys) => spawn_console(&comspec, &cmd_args(&d), &sys, SW_SHOWNORMAL),
        None => spawn_console(&comspec, "", dir, SW_SHOWNORMAL),
    };
}

/// Starts the console program `exe` with `args` in `dir`, in a console of its own and with that console's input and output.
/// `Command` would hand it ours, and rs-shell starts us with NUL: cmd and PowerShell read its end and close at once (#1890).
pub(crate) fn spawn_console(exe: &Path, args: &str, dir: &Path, show: i32) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{CREATE_NEW_CONSOLE, CreateProcessW, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW};
    let (mut cmd, cwd) = (w(&format!("\"{}\" {args}", exe.display())), w(&dir.to_string_lossy()));
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        si.dwFlags = STARTF_USESHOWWINDOW;
        si.wShowWindow = show as u16;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        if CreateProcessW(ptr::null(), cmd.as_mut_ptr(), ptr::null(), ptr::null(), 0, CREATE_NEW_CONSOLE, ptr::null(), cwd.as_ptr(), &si, &mut pi) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        CloseHandle(pi.hThread);
        Ok(OwnedHandle::from_raw_handle(pi.hProcess as _))
    }
}

/// A folder on disk a console can start in: not the Recycle Bin, a phone or the inside of an archive.
pub(crate) fn console_dir(dir: &Path) -> bool { dir.is_absolute() && dir.is_dir() && zipx::split_zip(dir).is_none() && !sh::is_portable(&dir.to_path_buf()) }

/// cmd's arguments to start in `dir`. Inside quotes only `%` still means something to cmd (file names cannot hold `"`):
/// each one goes outside the quotes as `^%`, so a folder named `%x%` is not expanded; /V:OFF keeps `!` plain.
/// cmd looks for `%name%` before it looks at quotes and carets, so the name it then looks up is `"x"^`: no such
/// variable exists, unless someone made one to have its value run in this console. Then the folder is not put on
/// the command line at all, and cmd opens where Windows starts it.
pub(crate) fn cmd_args(dir: &str) -> String { cmd_args_in(dir, |name| env::var_os(name).is_some()) }

/// The same for the console that runs as administrator. Its variables are not ours (Windows builds them anew for
/// it), so which names are taken cannot be asked here: a folder with a `%` in its name is not put on the command
/// line at all. /D: the commands the user's registry has cmd run at every start are not run with these rights.
fn cmd_admin_args(dir: &str) -> String {
    if dir.contains('%') { "/D /V:OFF".into() } else { format!("/D {}", cmd_args_in(dir, |_| false)) }
}

/// Windows PowerShell's arguments for the console that runs as administrator: the user's profile script, a file any
/// of their programs can write, is not run with these rights.
fn ps_admin_args(dir: &str) -> String { format!("-NoProfile -NoExit -Command \"{}\"", ps_cd(dir)) }

fn cmd_args_in(dir: &str, defined: impl Fn(&str) -> bool) -> String {
    let quoted = dir.replace('%', "\"^%\"");
    if expandable(&quoted, defined) { "/V:OFF".into() } else { format!("/V:OFF /k pushd \"{quoted}\"") }
}

/// Whether cmd would put the value of a variable in place of some `%...%` of `line`: any stretch between two `%`
/// (up to a `:`, where cmd's substring and replace forms begin) that is the name of a variable that is `defined`.
fn expandable(line: &str, defined: impl Fn(&str) -> bool) -> bool {
    let at: Vec<usize> = line.match_indices('%').map(|(i, _)| i).collect();
    at.iter().enumerate().any(|(k, &i)| at[k + 1..].iter().any(|&j| {
        let name = line[i + 1..j].split(':').next().unwrap_or("");
        !name.is_empty() && !name.contains(['=', '\0']) && defined(name)
    }))
}

#[cfg(test)]
#[test]
fn a_folder_name_cannot_borrow_a_variable_made_for_it() {
    let none = |_: &str| false;
    assert_eq!(cmd_args_in(r"C:\a b", none), "/V:OFF /k pushd \"C:\\a b\"");
    assert_eq!(cmd_args_in(r"C:\a%x%b", none), "/V:OFF /k pushd \"C:\\a\"^%\"x\"^%\"b\"");
    // the name cmd really looks up for that folder, and its substring form
    assert_eq!(cmd_args_in(r"C:\a%x%b", |n| n == "\"x\"^"), "/V:OFF");
    assert_eq!(cmd_args_in(r"C:\a%x:~0,1%b", |n| n == "\"x"), "/V:OFF");
    // across more than one pair
    assert_eq!(cmd_args_in(r"C:\%a%b%c", |n| n == "\"a\"^%\"b\"^"), "/V:OFF");
    assert_eq!(cmd_args_in(r"C:\%a%b%c", |n| n == "a"), "/V:OFF /k pushd \"C:\\\"^%\"a\"^%\"b\"^%\"c\"");
    // as administrator: nothing of the user's runs at the start, and no name with a % is handed to cmd
    assert_eq!(cmd_admin_args(r"C:\a b"), "/D /V:OFF /k pushd \"C:\\a b\"");
    assert_eq!(cmd_admin_args(r"C:\a%x%b"), "/D /V:OFF");
    assert_eq!(cmd_admin_args(r"C:\100%"), "/D /V:OFF");
    assert_eq!(ps_admin_args(r"C:\it's"), "-NoProfile -NoExit -Command \"Set-Location -LiteralPath 'C:\\it''s'\"");
}

/// PowerShell's command to go to `dir`: a single-quoted literal path, PowerShell's four single-quote characters doubled.
pub(crate) fn ps_cd(dir: &str) -> String {
    let q: String = dir.chars().flat_map(|c| if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { vec![c, c] } else { vec![c] }).collect();
    format!("Set-Location -LiteralPath '{q}'")
}

const POWERSHELL: &str = r"WindowsPowerShell\v1.0\powershell.exe";

pub(crate) fn system32() -> Option<PathBuf> {
    let mut sys = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(sys.as_mut_ptr(), 260) } as usize;
    (n > 0 && n < sys.len()).then(|| PathBuf::from(String::from_utf16_lossy(&sys[..n])))
}

/// Windows PowerShell in `dir`.
pub(crate) fn open_ps(h: HWND, dir: &Path) {
    let Some(sys) = system32() else { return };
    if let Err(e) = spawn_console(&sys.join(POWERSHELL), "", dir, SW_SHOWNORMAL) { warn(h, &e.to_string()); }
}

/// cmd or Windows PowerShell as administrator in `dir` (UAC asks), by full path from System32. An elevated System32
/// program starts in System32 whatever folder is asked for, so the folder goes in its arguments.
pub(crate) fn open_admin(h: HWND, dir: &Path, ps: bool) {
    let Some(sys) = system32() else { return };
    let d = dir.to_string_lossy();
    let (exe, args) = if ps { (sys.join(POWERSHELL), ps_admin_args(&d)) } else { (sys.join("cmd.exe"), cmd_admin_args(&d)) };
    let (f, a, v, cwd) = (w(&exe.to_string_lossy()), w(&args), w("runas"), w(&d));
    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.hwnd = h;
    sei.lpVerb = v.as_ptr(); sei.lpFile = f.as_ptr(); sei.lpParameters = a.as_ptr(); sei.lpDirectory = cwd.as_ptr(); sei.nShow = SW_SHOWNORMAL;
    unsafe { ShellExecuteExW(&mut sei) }; // "No" in the prompt: nothing opens, nothing to report
}

pub(crate) fn cmd_admin_label() -> &'static str { t!("Открыть cmd от имени администратора", "Open cmd as administrator", ja: "管理者としてコマンド プロンプトを開く", pt: "Abrir cmd como administrador", zh: "以管理员身份打开命令提示符", es: "Abrir cmd como administrador", de: "cmd als Administrator öffnen", fr: "Ouvrir l’invite de commandes en tant qu’administrateur", tr: "cmd'yi yönetici olarak aç", tw: "以系統管理員身分開啟命令提示字元", uk: "Відкрити cmd від імені адміністратора") }

pub(crate) fn ps_label() -> &'static str { t!("Открыть PowerShell здесь", "Open PowerShell here", ja: "ここで PowerShell を開く", pt: "Abrir PowerShell aqui", zh: "在此处打开 PowerShell", cs: "Otevřít PowerShell zde", es: "Abrir PowerShell aquí", de: "PowerShell hier öffnen", fr: "Ouvrir PowerShell ici", tr: "PowerShell'i burada aç", tw: "在此處開啟 PowerShell", ko: "여기에서 PowerShell 열기", uk: "Відкрити PowerShell тут") }

pub(crate) fn ps_admin_label() -> &'static str { t!("Открыть PowerShell от имени администратора", "Open PowerShell as administrator", ja: "管理者として PowerShell を開く", pt: "Abrir PowerShell como administrador", zh: "以管理员身份打开 PowerShell", es: "Abrir PowerShell como administrador", de: "PowerShell als Administrator öffnen", fr: "Ouvrir PowerShell en tant qu’administrateur", tr: "PowerShell'i yönetici olarak aç", tw: "以系統管理員身分開啟 PowerShell", uk: "Відкрити PowerShell від імені адміністратора") }

pub(crate) fn wt() -> Option<PathBuf> {
    Some(winrust_common::launch::local_app_data_dir()?.join(r"Microsoft\WindowsApps\wt.exe")).filter(|p| p.symlink_metadata().is_ok()) // an app alias: is_file() is false for it
}

/// Visual Studio Code, installed for this user or for everybody.
pub(crate) fn code() -> Option<PathBuf> {
    [("LOCALAPPDATA", r"Programs\Microsoft VS Code\Code.exe"), ("ProgramFiles", r"Microsoft VS Code\Code.exe")]
        .into_iter()
        .find_map(|(v, sub)| Some(winrust_common::launch::known_dir(v)?.join(sub)).filter(|p| p.is_file()))
}

pub(crate) fn term_label() -> &'static str { t!("Открыть в Терминале", "Open in Terminal", ja: "ターミナルで開く", pt: "Abrir no Terminal", zh: "在终端中打开", es: "Abrir en Terminal", de: "In Terminal öffnen", fr: "Ouvrir dans le terminal", tr: "Terminal'de aç", tw: "在終端機中開啟", uk: "Відкрити в Терміналі") }

pub(crate) fn code_label() -> &'static str { t!("Открыть в VS Code", "Open in VS Code", ja: "VS Code で開く", pt: "Abrir no VS Code", zh: "在 VS Code 中打开", es: "Abrir en VS Code", de: "In VS Code öffnen", fr: "Ouvrir dans VS Code", tr: "VS Code'da aç", tw: "在 VS Code 中開啟", uk: "Відкрити у VS Code") }

fn term_command(exe: &Path, dir: &Path) -> std::process::Command {
    // A semicolon in a literal -d path would start a second Terminal command.
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-d", "."]).current_dir(dir);
    cmd
}

fn code_command(exe: &Path, paths: &[PathBuf]) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(paths);
    cmd
}

pub(crate) fn open_term(h: HWND, dir: &Path) {
    if let Some(exe) = wt() {
        if let Err(e) = term_command(&exe, dir).spawn() { warn(h, &e.to_string()); }
    }
}

pub(crate) fn open_code(h: HWND, paths: &[PathBuf]) {
    if let Some(exe) = code() {
        if let Err(e) = code_command(&exe, paths).spawn() { warn(h, &e.to_string()); }
    }
}

/// Where a shortcut points, when that still exists ("Open file location" on a .lnk). `ask`: the user chose it. To
/// build the menu, a target on a server or a mapped drive is not asked whether it is there: a shortcut somebody sent
/// would have that server called, and the user's sign-in offered to it, by a right click alone.
pub(crate) fn link_target(lnk: &Path, ask: bool) -> Option<PathBuf> {
    link_path(lnk).filter(|t| t.is_absolute() && if ask || !far(&t.to_string_lossy(), finding::remote(t)) { t.exists() } else { true })
}

/// A path Windows would leave this computer for: a server by any spelling, a device path, a mapped drive.
fn far(path: &str, mapped: bool) -> bool { mapped || path.starts_with(r"\\") || path.starts_with("//") }

/// The file or folder a shortcut names, there or not.
pub(crate) fn link_path(lnk: &Path) -> Option<PathBuf> {
    use windows::{core::{Interface, PCWSTR}, Win32::{System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ}, UI::Shell::{IShellLinkW, ShellLink}}};
    if !lnk.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) { return None; }
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(PCWSTR(w(&lnk.to_string_lossy()).as_ptr()), STGM_READ).ok()?;
        let mut b = [0u16; 1024];
        l.GetPath(&mut b, ptr::null_mut(), 0).ok()?; // no resolve: a dead link must not make the menu wait
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        (n > 0).then(|| PathBuf::from(String::from_utf16_lossy(&b[..n])))
    }
}

/// Opens a folder window on `target`'s folder with it selected (the file manager's own `/select` command line).
pub(crate) fn show_in_folder(target: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new(env::current_exe().unwrap_or_default()).raw_arg(format!("/select,\"{}\"", target.display())).spawn();
}

/// "Copy as path" as Explorer writes it: quoted, one per line.
pub(crate) fn path_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join("\r\n")
}

pub(crate) fn open_label() -> &'static str { t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기", uk: "Відкрити") }

pub(crate) fn copy_path_label() -> &'static str { t!("Копировать как путь", "Copy as path", pt: "Copiar como caminho", zh: "复制文件地址", es: "Copiar como ruta", de: "Als Pfad kopieren", fr: "Copier en tant que chemin d’accès", tw: "複製為路徑", uk: "Копіювати як шлях") }

pub(crate) fn properties_label() -> &'static str { t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性", es: "Propiedades", de: "Eigenschaften", fr: "Propriétés", tr: "Özellikler", tw: "內容", uk: "Властивості") }

pub(crate) fn more_label() -> &'static str { t!("Дополнительные параметры", "Show more options", pt: "Mostrar mais opções", zh: "显示更多选项", es: "Mostrar más opciones", de: "Weitere Optionen anzeigen", fr: "Afficher plus d’options", tw: "顯示其他選項", uk: "Додаткові параметри") }

pub(crate) fn cmd_label() -> &'static str { t!("Открыть командную строку здесь", "Open cmd here", ja: "ここでコマンド プロンプトを開く", pt: "Abrir cmd aqui", zh: "在此处打开命令提示符", es: "Abrir cmd aquí", de: "Eingabeaufforderung hier öffnen", fr: "Ouvrir l’invite de commandes ici", tr: "cmd'yi burada aç", tw: "在此處開啟命令提示字元", uk: "Відкрити командний рядок тут") }

pub(crate) fn open_tab_label() -> &'static str { t!("Открыть в новой вкладке", "Open in new tab", ja: "新しいタブで開く", pt: "Abrir em nova guia", zh: "在新标签页中打开", es: "Abrir en nueva pestaña", de: "In neuem Tab öffnen", fr: "Ouvrir dans un nouvel onglet", tr: "Yeni sekmede aç", tw: "在新分頁中開啟", ko: "새 탭에서 열기", uk: "Відкрити в новій вкладці") }

pub(crate) const MENU_CALC_SIZE: u32 = 0x901B;

pub(crate) fn calc_size_label() -> &'static str { t!("Вычислить размер", "Calculate size", ja: "サイズを計算", pt: "Calcular tamanho", zh: "计算大小", es: "Calcular tamaño", de: "Größe berechnen", fr: "Calculer la taille", tr: "Boyutu hesapla", tw: "計算大小", ko: "크기 계산", uk: "Обчислити розмір") }

pub(crate) fn calc_all_sizes_label() -> &'static str { t!("Вычислить размеры папок", "Calculate folder sizes", ja: "フォルダーのサイズを計算", pt: "Calcular tamanhos das pastas", zh: "计算文件夹大小", es: "Calcular tamaños de carpetas", de: "Ordnergrößen berechnen", fr: "Calculer la taille des dossiers", tr: "Klasör boyutlarını hesapla", tw: "計算資料夾大小", ko: "폴더 크기 계산", uk: "Обчислити розміри тек") }


#[cfg(test)]
mod launch_tests {
    use super::*;
    #[test]
    fn scripts_and_programs_get_their_verbs() {
        assert_eq!(super::super::script_verbs(Path::new(r"C:\a\x.BAT")), (true, true));
        assert_eq!(super::super::script_verbs(Path::new("x.ps1")), (false, true));
        assert_eq!(super::super::script_verbs(Path::new("x.exe")), (true, false));
        assert_eq!(super::super::script_verbs(Path::new("x.txt")), (false, false));
    }
    #[test]
    fn editor_gets_all_files_as_separate_arguments() {
        let paths = [PathBuf::from(r"C:\my project\a b.rs"), PathBuf::from(r"D:\ä & b\test;2.rs")];
        let cmd = code_command(Path::new("Code.exe"), &paths);
        assert!(cmd.get_args().eq(paths.iter().map(|p| p.as_os_str())));
    }
    #[test]
    fn terminal_keeps_special_characters_out_of_its_command_line() {
        let dir = Path::new(r"C:\my project\ä; new-tab & b");
        let cmd = term_command(Path::new("wt.exe"), dir);
        assert_eq!(cmd.get_current_dir(), Some(dir));
        assert!(cmd.get_args().eq(["-d", "."]));
    }
}
