//! topbar: starting our other programs and media keys.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

/// The junk remover (purge, installed on request): lists what it would delete and asks for YES in its own elevated console.
pub(crate) fn purge_installed() -> bool {
    crate::trusted::installed(r"purge\purge.exe").is_some()
}

/// Both tools are asked for with "runas" (they need admin rights and ask for them), and only from the real Program
/// Files folder: never from where %ProgramFiles% of the bar's environment points.
pub(super) unsafe fn open_purge() {
    if let Some(exe) = crate::trusted::installed(r"purge\purge.exe") {
        ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), wide("--ask").as_ptr(), null(), SW_SHOWNORMAL);
    }
}

pub(super) unsafe fn open_cleaner() {
    if let Some(exe) = crate::trusted::installed(r"rtaskmgr\rs-du.exe") {
        ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), wide("C: --clean --ask").as_ptr(), null(), SW_SHOWNORMAL);
    }
}

pub(super) unsafe extern "system" fn find_launcher(h: HWND, lp: LPARAM) -> i32 {
    let mut cls = [0u16; 32];
    let n = GetClassNameW(h, cls.as_mut_ptr(), 32).max(0) as usize;
    // the window class is a name any program can give its window: the launcher is the one whose program is ours
    if String::from_utf16_lossy(&cls[..n]) == "rs_launcher" && is_our_launcher(&exe_of(h), &launcher_places()) {
        *(lp as *mut HWND) = h;
        return 0;
    }
    1
}

/// Where rs-launcher.exe is installed: Program Files, next to the bar itself, or the per-user install's folder.
fn launcher_places() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from(winrust_common::launch::program_files_dir()).join(r"rs-search\rs-launcher.exe")];
    v.extend(std::env::current_exe().ok().map(|p| p.with_file_name("rs-launcher.exe")));
    v.push(crate::trusted::local_appdata().join(r"plugin-launcher\bin\rs-launcher.exe"));
    v
}

/// The window's program is one of the installed launchers: Win+R, Win+S and the search key hand the keyboard to it,
/// so a window that only has the launcher's class name must not get it.
fn is_our_launcher(image: &str, places: &[PathBuf]) -> bool {
    !image.is_empty() && places.iter().any(|p| p.is_absolute() && image.eq_ignore_ascii_case(&p.to_string_lossy()))
}

#[test]
fn only_an_installed_launcher_is_handed_the_keyboard() {
    let places = [PathBuf::from(r"C:\Program Files\rs-search\rs-launcher.exe"), PathBuf::from(r"C:\Users\me\AppData\Local\plugin-launcher\bin\rs-launcher.exe")];
    assert!(is_our_launcher(r"c:\program files\rs-search\RS-LAUNCHER.exe", &places));
    assert!(is_our_launcher(r"C:\Users\me\AppData\Local\plugin-launcher\bin\rs-launcher.exe", &places));
    for other in [r"C:\Users\me\Downloads\rs-launcher.exe", r"C:\Program Files\rs-search\rs-launcher.exe.evil.exe", "rs-launcher.exe", ""] {
        assert!(!is_our_launcher(other, &places), "{other}");
    }
    assert!(!is_our_launcher("rs-launcher.exe", &[PathBuf::from("rs-launcher.exe")]));
}

/// Asks the running rs-launcher to show itself by sending the message its Alt+Space hotkey produces.
/// Faking the key presses did not reliably reach it from this (elevated) process. false = it is not running.
pub(super) unsafe fn open_launcher() -> bool {
    let mut h: HWND = null_mut();
    EnumWindows(Some(find_launcher), &mut h as *mut _ as LPARAM);
    if h.is_null() {
        return false;
    }
    AllowSetForegroundWindow(u32::MAX); // else no focus, so no click-outside close (#292)
    PostMessageW(h, WM_HOTKEY, 1, (MOD_ALT | MOD_NOREPEAT) as isize | ((VK_SPACE as isize) << 16));
    true
}

/// Opens Windows Terminal when its app execution alias exists, falling back to PowerShell.
pub(crate) unsafe fn open_terminal() {
    let wt = Some(crate::trusted::local_appdata().join(r"Microsoft\WindowsApps\wt.exe"))
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir())); // an app alias: is_file() cannot follow it
    let target = match wt {
        Some(p) => p.to_string_lossy().into_owned(),
        None => winrust_common::launch::system_program("powershell.exe"),
    };
    open(&wide(&target));
}

/// rs-launcher's card modes: the WM_HOTKEY ids of its own hotkeys.
pub(crate) const LAUNCHER_SEARCH: usize = 1;
pub(crate) const LAUNCHER_RUN: usize = 2;
pub(crate) const LAUNCHER_STORE: usize = 3;

/// Opens rs-launcher's card (`launcher_hwnd`) in a mode. The card must take the keyboard, or the typing goes to the window
/// below: its process may come to the front.
pub(crate) unsafe fn show_launcher(h: HWND, mode: usize) {
    crate::run::allow_fg(h);
    PostMessageW(h, WM_HOTKEY, mode, 0);
}

/// Right-click menu of the Start button (Win+X): opens at screen x `cx`.
pub(super) unsafe fn start_menu(cx: i32) {
    let (mut items, mut targets, mut letters) = (Vec::new(), Vec::new(), Vec::new());
    let hibernate = winrust_common::power::can_hibernate();
    let update = crate::mac() && crate::mac::update_waits(); // a Windows update waits for the restart (the macOS style)
    for ((i, (ru, en, ja, pt, zh, to)), k) in WINX_TOOLS.iter().chain(WINX_POWER.iter()).enumerate().zip(WINX_KEYS) {
        if *to == "!hibernate" && !hibernate {
            continue; // switched off in Windows: the item would do nothing (#458)
        }
        let it = match *to {
            "!restart" if update => fly::MItem::new(t!("Обновить и перезагрузить", "Update and restart", tw: "更新並重新啟動", zh: "更新并重启", es: "Actualizar y reiniciar", uk: "Оновити та перезавантажити", fr: "Mettre à jour et redémarrer", de: "Aktualisieren und neu starten", tr: "Güncelle ve yeniden başlat")),
            "!shutdown" if update => fly::MItem::new(t!("Обновить и выключить", "Update and shut down", tw: "更新並關機", zh: "更新并关机", es: "Actualizar y apagar", uk: "Оновити та завершити роботу", fr: "Mettre à jour et arrêter", de: "Aktualisieren und herunterfahren", tr: "Güncelle ve kapat")),
            _ => fly::MItem::new(winrust_common::tables::extra(en, t!(*ru, *en, ja: *ja, pt: *pt, zh: *zh))),
        };
        items.push(if i == WINX_TOOLS.len() { it.sep() } else { it });
        targets.push(*to);
        letters.push(k);
    }
    let head = (null_mut(), "\u{E700}", t!("Пуск", "Start", ja: "開始", pt: "Iniciar", zh: "启动", es: "Iniciar", fr: "Démarrer", tr: "Başlat", tw: "開始", uk: "Пуск").to_string(), String::new());
    fly::menu(cx, Some(head), items, move |i| {
        let Some(&to) = targets.get(i) else { return };
        let quiet = |tool: &str, args: &[&str]| { crate::trusted::run_hidden(tool, args); };
        match to {
            "!term" => open_terminal(),
            "!run" => run_box(),
            "!desktop" => winrust_common::desktop::toggle(),
            "!taskview" => keys(&[VK_LWIN, VK_TAB]), // virtual desktops (#83)
            "!lock" => if ask_power(0) { quiet("rundll32", &["user32.dll,LockWorkStation"]) },
            "!sleep" => if ask_power(1) { fly::sleep_now() },
            "!hibernate" => if ask_power(4) { quiet("shutdown", &["/h"]) },
            "!restart" => if ask_power(2) && !(update && crate::mac::power_with_update(true)) { quiet("shutdown", winrust_common::power::Action::Restart.shutdown_args().unwrap_or(&["/r", "/t", "0"])) },
            "!shutdown" => if ask_power(3) && !(update && crate::mac::power_with_update(false)) { quiet("shutdown", winrust_common::power::Action::ShutDown.shutdown_args().unwrap_or(&["/s", "/t", "0"])) },
            _ => open(&wide(to)),
        }
    });
    fly::menu_keys(letters);
}

pub(super) unsafe fn open_file_manager(exe: &std::path::Path, new_window: bool) {
    AllowSetForegroundWindow(u32::MAX);
    i18n::files::Target::Default.launch(exe, new_window);
}

/// Extracts the `APPCOMMAND_*` code from a `WM_APPCOMMAND` / `HSHELL_APPCOMMAND` `lParam`.
pub(super) fn appcommand_of(lp: LPARAM) -> u32 {
    (((lp as usize >> 16) & 0xFFFF) & !(FAPPCOMMAND_MASK as usize)) as u32
}

/// Dispatches shell-level media and launch `APPCOMMAND_*` keys when Explorer is not running (#572).
pub(super) unsafe fn handle_appcommand(hwnd: HWND, cmd: u32) -> bool {
    match cmd {
        APPCOMMAND_VOLUME_UP => { crate::popups::request_vol_osd(); PostMessageW(hwnd, VOLKEY, 0, 0); true }
        APPCOMMAND_VOLUME_DOWN => { crate::popups::request_vol_osd(); PostMessageW(hwnd, VOLKEY, 1, 0); true }
        APPCOMMAND_VOLUME_MUTE => { crate::popups::request_vol_osd(); PostMessageW(hwnd, VOLKEY, 2, 0); true }
        APPCOMMAND_MEDIA_PREVIOUSTRACK => { quick::media(0); true }
        APPCOMMAND_MEDIA_PLAY_PAUSE => { quick::media(1); true }
        APPCOMMAND_MEDIA_NEXTTRACK => { quick::media(2); true }
        APPCOMMAND_MEDIA_STOP => { quick::media(3); true }
        APPCOMMAND_MEDIA_PLAY => { quick::media(4); true }
        APPCOMMAND_MEDIA_PAUSE => { quick::media(5); true }
        APPCOMMAND_LAUNCH_APP2 => { open(&wide(&crate::trusted::system32("calc.exe").to_string_lossy())); true }
        APPCOMMAND_LAUNCH_APP1 => { open(&wide(winrust_common::THIS_PC)); true }
        APPCOMMAND_LAUNCH_MAIL => { open(&wide("mailto:")); true }
        APPCOMMAND_BROWSER_SEARCH => open_launcher(),
        _ => false,
    }
}
