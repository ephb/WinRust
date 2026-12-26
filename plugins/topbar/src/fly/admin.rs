//! Start and taskbar pins use the shell item's own elevation verb. AppContainer apps may have no such verb.
use super::*;
use super::start_pins_ui::visible_pin_count;
use windows::{
    Win32::UI::{
        Shell::{BHID_SFUIObject, CMINVOKECOMMANDINFO, CMF_NORMAL, GCS_VERBA, IContextMenu, IShellItem, SHCreateItemFromParsingName},
        WindowsAndMessaging::HMENU as Menu,
    },
    core::{PCSTR, PSTR},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LaunchVerb {
    Admin,
    DifferentUser,
}

impl LaunchVerb {
    fn verb(self) -> PCWSTR {
        match self {
            Self::Admin => windows::core::w!("runas"),
            Self::DifferentUser => windows::core::w!("runasuser"),
        }
    }

    /// The verb as a word of the helper's command line (`topbar --elevate admin|user ...`).
    fn word(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::DifferentUser => "user",
        }
    }

    fn of_word(word: &str) -> Option<Self> {
        [Self::Admin, Self::DifferentUser].into_iter().find(|v| v.word() == word)
    }
}

pub(crate) fn diff_user_label() -> &'static str {
    t!(
        "Запуск от имени другого пользователя",
        "Run as different user",
        ja: "別のユーザーとして実行",
        pt: "Executar como outro usuário",
        zh: "以其他用户身份运行",
        cs: "Spustit jako jiný uživatel",
        es: "Ejecutar como otro usuario",
        de: "Als anderer Benutzer ausführen",
        fr: "Exécuter en tant qu’autre utilisateur",
        tr: "Farklı kullanıcı olarak çalıştır",
        tw: "以其他使用者身分執行",
        ko: "다른 사용자로 실행",
        uk: "Запуск від імені іншого користувача"
    )
}

pub(crate) enum Launcher {
    File(Vec<u16>),
    Terminal(&'static str, String),
    /// The app's menu, the place of its elevation command in it, and the `shell:AppsFolder\...` address both came from.
    Packaged(IContextMenu, usize, String),
}

const TERMINALS: [&str; 2] = ["Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe", "Microsoft.WindowsTerminal_8wekyb3d8bbwe"];
const APPS_FOLDER: &str = r"shell:AppsFolder\";

// A pin made from a running Terminal can have only the private WindowsTerminal.exe
// target. Its shortcut has no working runas verb. Resolve the matching package's
// wt.exe on invocation, never the default wt on PATH (which can be another edition).
fn terminal(id: &str, target: &str) -> Option<&'static str> {
    const FAMILIES: [&str; 2] = TERMINALS;
    if let Some((family, app)) = id.split_once('!') {
        return FAMILIES.into_iter().find(|f| app.eq_ignore_ascii_case("App") && family.eq_ignore_ascii_case(f));
    }
    if !target.ends_with(r"\windowsterminal.exe") { return None; } // Pin.target is lower case
    let (family, rest) = msix_family(target)?;
    FAMILIES.into_iter().find(|f| rest == "windowsterminal.exe" && family.eq_ignore_ascii_case(f))
}

impl Launcher {
    pub(crate) fn terminal_pin(pin: &Pin) -> Option<Self> {
        terminal(&pin.aumid, &pin.target).map(|family| Self::Terminal(family, pin.args.clone()))
    }

    /// Returns a Win32 launcher suitable for the `runasuser` verb (excluding MSIX packages, aliases,
    /// `ApplicationFrameHost.exe`, and extensions where Windows does not expose `runasuser`).
    pub(crate) fn for_exe(path: &str) -> Option<Self> {
        if path.is_empty() { return None; }
        let lower = path.replace('/', "\\").to_lowercase();
        if lower.contains(r"\windowsapps\")
            || lower.ends_with(r"\applicationframehost.exe")
            || lower == "applicationframehost.exe"
        {
            return None;
        }
        let ext = std::path::Path::new(&lower).extension().and_then(|e| e.to_str())?;
        matches!(ext, "exe" | "bat" | "cmd" | "msc").then(|| Self::File(wide(path)))
    }

    pub(crate) fn for_different_user(&self) -> Option<Self> {
        match self {
            Self::File(path) => Some(Self::File(path.clone())),
            Self::Terminal(..) | Self::Packaged(..) => None,
        }
    }

    // Keep the shortcut (including its arguments and working directory), never a running window's host exe.
    pub(crate) fn for_pin(launch: &str, program: bool, package: &str) -> Option<Self> {
        if launch.is_empty() { return None; }
        if package.contains('!') {
            let path = format!(r"shell:AppsFolder\{package}");
            return Self::for_app(wide(&path), &path);
        }
        program.then(|| Self::File(wide(launch)))
    }

    pub(super) fn for_app(path: Vec<u16>, text: &str) -> Option<Self> {
        if text.is_empty() || text.starts_with(GROUP) { return None; }
        if !text.starts_with("shell:") { return Some(Self::File(path)); }
        let id = text.strip_prefix(APPS_FOLDER)?;
        if let Some(family) = terminal(id, "") { return Some(Self::Terminal(family, String::new())); }
        // Ask only on demand. Never resolve a package's private executable or elevate a command interpreter.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
            let menu: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject).ok()?;
            let popup = CreatePopupMenu();
            if popup.is_null() { return None; }
            let result = menu.QueryContextMenu(Menu(popup), 0, 1, 0x7fff, CMF_NORMAL);
            let command = if result.is_ok() {
                (0..(result.0 as usize & 0xffff)).find(|&offset| {
                    let mut verb = [0u8; 64];
                    menu.GetCommandString(offset, GCS_VERBA, None, PSTR(verb.as_mut_ptr()), verb.len() as u32).is_ok()
                        && verb[..6].eq_ignore_ascii_case(b"runas\0")
                })
            } else { None };
            DestroyMenu(popup);
            command.map(|offset| Self::Packaged(menu, offset, text.to_string()))
        }
    }

    pub(crate) fn launch(self) {
        self.launch_with(LaunchVerb::Admin);
    }

    pub(crate) fn launch_as_user(self) {
        self.launch_with(LaunchVerb::DifferentUser);
    }

    /// The launcher as words of the helper's command line: what it is, then what to start.
    fn request(&self) -> Vec<String> {
        match self {
            Self::File(path) => vec!["file".into(), String::from_utf16_lossy(path.strip_suffix(&[0]).unwrap_or(path))],
            Self::Terminal(family, args) => vec!["terminal".into(), family.to_string(), args.clone()],
            Self::Packaged(_, _, address) => vec!["app".into(), address.clone()],
        }
    }

    /// The launcher and verb the words after `topbar --elevate` name. They come from a command line anyone can write,
    /// and the helper has no more rights than whoever wrote it: only the shape is checked (a full path, one of the two
    /// Terminal packages, an app of the Apps folder). Asks the shell for a packaged app's menu, so COM must be up.
    fn of_request(words: &[String]) -> Option<(Self, LaunchVerb)> {
        let (verb, kind, what) = (LaunchVerb::of_word(words.first()?)?, words.get(1)?.as_str(), words.get(2)?);
        let launcher = match kind {
            "file" if std::path::Path::new(what).is_absolute() => Self::File(wide(what)),
            "terminal" => Self::Terminal(TERMINALS.into_iter().find(|f| *f == what.as_str())?, words.get(3).cloned().unwrap_or_default()),
            "app" if what.starts_with(APPS_FOLDER) => Self::for_app(wide(what), what).filter(|l| matches!(l, Self::Packaged(..) | Self::Terminal(..)))?,
            _ => return None,
        };
        Some((launcher, verb))
    }

    /// `topbar --elevate ...`, in the helper (run/helper.rs): the request is carried out with the helper's own rights.
    pub(crate) unsafe fn run_request(words: &[String]) {
        if let Some((launcher, verb)) = Self::of_request(words) {
            launcher.launch_here(verb);
        }
    }

    /// Windows asks for consent only when a program with normal rights asks for elevation: from an elevated bar the
    /// same call would start the program as administrator at once, with nobody shown its real name and publisher.
    /// So an elevated bar never makes the call. It hands the request to a helper that has the desktop user's rights
    /// (run/helper.rs), and when there is none, nothing is started.
    fn launch_with(self, verb: LaunchVerb) {
        close();
        if winrust_common::secure::elevated() {
            let request = self.request();
            let words: Vec<&str> = [crate::run::helper::ELEVATE, verb.word()].into_iter().chain(request.iter().map(String::as_str)).collect();
            crate::run::helper::start(&words);
            return;
        }
        unsafe { self.launch_here(verb) }
    }

    unsafe fn launch_here(self, verb: LaunchVerb) {
        match self {
            Self::Terminal(family, args) => {
                if let Some(dir) = package_dir(family) {
                    let path = wide(&dir.join("wt.exe").to_string_lossy());
                    let args = wide(if args.is_empty() { "-w new" } else { &args });
                    ShellExecuteW(null_mut(), verb.verb().as_ptr(), path.as_ptr(), args.as_ptr(), null(), SW_SHOWNORMAL);
                }
            }
            Self::File(path) => {
                ShellExecuteW(null_mut(), verb.verb().as_ptr(), path.as_ptr(), null(), null(), SW_SHOWNORMAL);
            }
            Self::Packaged(menu, offset, _) if verb == LaunchVerb::Admin => {
                // Numeric command offsets belong to the same IContextMenu that supplied the verb.
                let info = CMINVOKECOMMANDINFO {
                    cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                    lpVerb: PCSTR(offset as *const u8),
                    nShow: SW_SHOWNORMAL,
                    ..Default::default()
                };
                let _ = menu.InvokeCommand(&info);
            }
            Self::Packaged(..) => {}
        }
    }
}

fn chord(ctrl: bool, shift: bool, other: bool) -> bool { ctrl && shift && !other }

#[derive(Debug, PartialEq)]
enum StartRow { Pin(usize), App(usize) }

/// What the selection `sel` stands for when `pins` pins come before the list. `covered`: a group card or the power menu
/// lies over the page, so nothing on it is highlighted.
fn start_row(sel: usize, pins: usize, covered: bool) -> Option<StartRow> {
    if covered { return None; }
    Some(sel.checked_sub(pins).map_or(StartRow::Pin(sel), StartRow::App))
}

// Intercept before TranslateMessage so a cancelled prompt cannot also trigger ordinary Enter.
pub(crate) fn start_admin_key(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || msg.wParam != VK_RETURN as usize
        || !is_open(Kind::Start) || msg.hwnd != FH.get() { return false; }
    let held = |key: u16| unsafe { GetKeyState(key as i32) < 0 };
    if !chord(held(VK_CONTROL), held(VK_SHIFT), [VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(held)) { return false; }
    if msg.lParam & (1 << 30) != 0 { return true; }
    // outside the macOS layout plain Enter starts the keyboard selection, which counts the pins first, whatever is hovered
    let pins = if crate::mac() { 0 } else if style() == i18n::style::Style::Win7 { win7_rows().0 } else { visible_pin_count(QUERY.with_borrow(|q| q.is_empty())) };
    let covered = !crate::mac() && (OPEN_PIN_GROUP.get().is_some() || POWER_MENU.get() || asks_power());
    let target = if crate::mac() { enter_target(FH.get()) } else { Act::App(SEL.get()) };
    let index = match target {
        Act::Fav(ai) => Some(ai),
        Act::App(i) => match start_row(i, pins, covered) {
            Some(StartRow::Pin(i)) => {
                let pin = lock_pins().items.get(i).cloned();
                if let Some(crate::start_pins::StartItem::App(path)) = pin {
                    // the same check as the pin's right click menu: the pin list is a file the user can write
                    if let Some(admin) = menus::safe_admin_target(&path).and_then(|(w, s)| Launcher::for_app(w, &s)) {
                        admin.launch();
                    }
                }
                return true;
            }
            Some(StartRow::App(i)) => filtered().get(i).copied(),
            None => None,
        },
        _ => None,
    };
    let Some(app) = index.and_then(|i| APPS.lock().unwrap().get(i).cloned()) else { return true };
    if let Some(admin) = Launcher::for_app(app.path, &app.path_str) {
        admin.launch();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_pins_preserve_the_edition_and_reject_unrelated_exes() {
        let preview = "Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe";
        let path = r"c:\program files\windowsapps\microsoft.windowsterminalpreview_1.26.3133.0_x64__8wekyb3d8bbwe\windowsterminal.exe";
        assert_eq!(terminal("", path), Some(preview));
        assert_eq!(terminal(&format!("{preview}!app"), ""), Some(preview));
        assert_eq!(terminal("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", ""), Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe"));
        assert_eq!(terminal("other!App", path), None);
        assert_eq!(terminal("", r"c:\bin\windowsterminal.exe"), None);
        assert_eq!(terminal("", &path.replace("8wekyb3d8bbwe", "other")), None);
    }

    #[test]
    fn a_request_to_the_helper_names_the_same_launcher_and_nothing_else_passes() {
        let words = |l: &Launcher, v: LaunchVerb| -> Vec<String> { std::iter::once(v.word().to_string()).chain(l.request()).collect() };
        let link = r"C:\Users\me\Pins\Browser profile.lnk";
        let sent = words(&Launcher::File(wide(link)), LaunchVerb::Admin);
        assert_eq!(sent, ["admin", "file", link]);
        assert!(matches!(Launcher::of_request(&sent), Some((Launcher::File(p), LaunchVerb::Admin)) if p == wide(link)));
        let sent = words(&Launcher::File(wide(link)), LaunchVerb::DifferentUser);
        assert!(matches!(Launcher::of_request(&sent), Some((Launcher::File(_), LaunchVerb::DifferentUser))));
        for (family, args) in [(TERMINALS[0], ""), (TERMINALS[1], "-p Ubuntu")] {
            let sent = words(&Launcher::Terminal(family, args.into()), LaunchVerb::Admin);
            assert!(matches!(Launcher::of_request(&sent), Some((Launcher::Terminal(f, a), LaunchVerb::Admin)) if f == family && a == args));
        }
        let bad: [&[&str]; 9] = [
            &[], &["admin"], &["admin", "file"], &["root", "file", link], &["admin", "exe", link],
            &["admin", "file", "cmd.exe"], &["admin", "file", r"..\x.exe"], &["admin", "terminal", "Some.Other_app"],
            &["admin", "app", r"C:\Windows\System32\cmd.exe"],
        ];
        for b in bad {
            let b: Vec<String> = b.iter().map(|w| w.to_string()).collect();
            assert!(Launcher::of_request(&b).is_none(), "{b:?}");
        }
    }

    #[test]
    fn only_ctrl_shift_enter_requests_elevation() {
        for mask in 0..8 {
            assert_eq!(chord(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0), mask == 3);
        }
    }

    #[test]
    fn elevated_enter_finds_the_selected_pin_or_app() {
        let rows = [(0, 3), (2, 3), (3, 3), (0, 0)].map(|(sel, pins)| start_row(sel, pins, false));
        assert_eq!(rows, [StartRow::Pin(0), StartRow::Pin(2), StartRow::App(0), StartRow::App(0)].map(Some));
        // the highlight is on the card or menu that covers the page
        assert_eq!([start_row(1, 3, true), start_row(3, 3, true)], [None, None]);
    }

    #[test]
    fn groups_and_shell_locations_are_not_programs() {
        for s in ["", GROUP, "shell:Downloads"] {
            assert!(Launcher::for_app(wide(s), s).is_none());
        }
        let p = r"C:\Tools\example.lnk";
        assert!(matches!(Launcher::for_app(wide(p), p), Some(Launcher::File(_))));
    }

    #[test]
    fn pinned_shortcuts_keep_their_identity_and_non_programs_are_skipped() {
        let link = r"C:\Pins\Browser profile.lnk";
        let Some(Launcher::File(path)) = Launcher::for_pin(link, true, "") else { panic!() };
        assert_eq!(path, wide(link));
        assert!(Launcher::for_pin(link, false, "").is_none());
        assert!(Launcher::for_pin("", true, "").is_none());
        let manager = r"C:\WinRust\rust-explorer.exe";
        assert!(matches!(Launcher::for_pin(manager, true, ""), Some(Launcher::File(p)) if p == wide(manager)));
    }

    #[test]
    fn for_exe_and_diff_user_filter_store_and_host_apps() {
        let exe = r"C:\Tools\cmd.exe";
        let file = Launcher::for_exe(exe).unwrap();
        assert!(matches!(file.for_different_user(), Some(Launcher::File(p)) if p == wide(exe)));
        assert!(Launcher::for_exe(r"C:\Scripts\run.cmd").is_some());
        assert!(Launcher::for_exe(r"C:\Scripts\run.bat").is_some());
        assert!(Launcher::for_exe(r"C:\Windows\System32\services.msc").is_some());
        assert!(Launcher::for_exe(r"C:\Windows\System32\more.com").is_none());
        assert!(Launcher::for_exe(r"C:\Windows\System32\app.cpl").is_none());
        assert!(Launcher::for_exe(r"C:\Windows\System32\mystify.scr").is_none());
        let term = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.26.3133.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe";
        assert!(Launcher::for_exe(term).is_none());
        assert!(Launcher::for_exe(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\python.exe").is_none());
        assert!(Launcher::for_exe(r"C:\Program Files\WindowsApps\Some.StoreApp_1.0_x64__abc\app.exe").is_none());
        assert!(Launcher::for_exe(r"C:\Windows\System32\ApplicationFrameHost.exe").is_none());
        assert!(Launcher::for_exe("C:/Windows/System32/ApplicationFrameHost.exe").is_none());
        assert!(Launcher::for_exe(r"C:\Docs\notes.txt").is_none());
        assert!(Launcher::for_exe("").is_none());
        assert!(!diff_user_label().is_empty());
        assert_ne!(diff_user_label(), crate::fly::admin_label());
    }

    #[test]
    #[ignore = "inspect the local shell's verbs without launching anything"]
    fn inspect_apps_folder() {
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut supported = 0;
            let mut packages = 0;
            for (_, id) in apps_folder() {
                if !id.contains('!') { continue; }
                packages += 1;
                let text = format!(r"shell:AppsFolder\{id}");
                let can = Launcher::for_app(wide(&text), &text).is_some();
                assert_eq!(Launcher::for_pin("pin.lnk", false, &id.to_lowercase()).is_some(), can);
                if can { supported += 1; }
                if id.contains("WindowsTerminal") || id.contains("WindowsCalculator") {
                    eprintln!("{id} runas={can}");
                }
            }
            eprintln!("{supported}/{packages} packaged entries offer runas");
            assert!(packages > 0);
            if init.is_ok() { windows::Win32::System::Com::CoUninitialize(); }
        }
    }
}
