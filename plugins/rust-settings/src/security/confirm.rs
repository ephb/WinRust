//! The question the elevated helper (`rust-settings.exe --sec ...`) asks before it lowers a protection. Any program
//! of the user can start the helper, and the UAC prompt names the program, not the change: so the change is named
//! here, in a window only the user can answer (it belongs to the elevated process), with "Cancel" as the default.
//!
//! A small fixed box: one question, one line of explanation, the action and Cancel. A long path is shortened in
//! the middle, and "Show the full path" opens it whole.
use super::*;
use std::ptr::{null, null_mut};

/// Longest path shown in the box itself.
const SHOWN: usize = 56;
const ACTION: i32 = 100; // clear of the box's own button ids (IDCANCEL = 2)

#[derive(Debug, PartialEq)]
pub(super) struct Question {
    heading: String,
    action: &'static str,
    /// What the change is about when that can be long: the path of an exclusion.
    value: Option<String>,
}

/// What to ask before `op` is applied; None for a change that lowers nothing (switching a protection on, taking an
/// exclusion away).
pub(super) fn question(op: &SecOp) -> Option<Question> {
    let off = |name: &str| Question {
        heading: tf!("Выключить «{}»?", "Turn off \"{}\"?", ja: "「{}」をオフにしますか?", pt: "Desativar \"{}\"?", zh: "关闭“{}”？", es: "¿Desactivar «{}»?", de: "„{}“ ausschalten?", fr: "Désactiver « {} » ?", tr: "\"{}\" kapatılsın mı?", tw: "要關閉「{}」嗎？", ko: "\"{}\"을(를) 끄시겠습니까?", uk: "Вимкнути «{}»?", name),
        action: t!("Выключить", "Turn off", ja: "オフにする", pt: "Desativar", zh: "关闭", es: "Desactivar", de: "Ausschalten", fr: "Désactiver", tr: "Kapat", tw: "關閉", ko: "끄기", uk: "Вимкнути"),
        value: None,
    };
    match op {
        SecOp::Firewall { profile, on: false } => Some(off(&format!("{}: {}", labels::firewall(), match profile { 1 => labels::domain(), 2 => labels::private(), _ => labels::public() }))),
        SecOp::SmartScreen(false) => Some(off(labels::smartscreen())),
        SecOp::MemoryIntegrity(false) => Some(off(labels::memory())),
        // these Defender values are "Disable...": true switches the protection off
        SecOp::MpBool { prop, value: true } => Some(off(match *prop {
            "DisableRealtimeMonitoring" => labels::realtime(),
            "DisableBehaviorMonitoring" => labels::behavior(),
            "DisableIOAVProtection" => labels::downloads(),
            "DisableScriptScanning" => labels::scripts(),
            other => other,
        })),
        SecOp::MpU8 { prop, value } => {
            // 1 is "on" for the two blockers (0 off, 2 only notes what it would have blocked); the cloud is off at
            // 0, and samples are never sent at 2
            let (name, lowers) = match *prop {
                "PUAProtection" => (labels::unwanted(), *value != 1),
                "EnableControlledFolderAccess" => (labels::folder_access(), *value != 1),
                "MAPSReporting" => (labels::cloud(), *value == 0),
                "SubmitSamplesConsent" => (labels::samples(), *value == 2),
                other => (other, true),
            };
            lowers.then(|| off(name))
        }
        SecOp::AddExclusion(path) => Some(Question {
            heading: t!("Исключить из проверки на вирусы?", "Exclude from virus scanning?", ja: "ウイルス スキャンから除外しますか?", pt: "Excluir da verificação de vírus?", zh: "从病毒扫描中排除？", es: "¿Excluir del análisis de virus?", de: "Von der Virenprüfung ausschließen?", fr: "Exclure de l’analyse antivirus ?", tr: "Virüs taramasının dışında tutulsun mu?", tw: "要從病毒掃描中排除嗎？", ko: "바이러스 검사에서 제외하시겠습니까?", uk: "Виключити з перевірки на віруси?").into(),
            action: t!("Исключить", "Exclude", ja: "除外する", pt: "Excluir", zh: "排除", es: "Excluir", de: "Ausschließen", fr: "Exclure", tr: "Dışla", tw: "排除", ko: "제외", uk: "Виключити"),
            value: Some(path.clone()),
        }),
        _ => None,
    }
}

fn warning() -> &'static str {
    t!("Это снижает защиту компьютера. Продолжайте, только если сами запросили это в Параметрах.", "This lowers the protection of this PC. Continue only if you asked for it in Settings.", ja: "この PC の保護が弱まります。設定で自分が操作した場合のみ続行してください。", pt: "Isso reduz a proteção deste PC. Continue apenas se você pediu isso nas Configurações.", zh: "这会降低此电脑的保护。仅当你在设置中请求了此操作时才继续。", es: "Esto reduce la protección de este equipo. Continúe solo si lo pidió usted en Configuración.", de: "Das verringert den Schutz dieses PCs. Nur fortfahren, wenn Sie das selbst in den Einstellungen verlangt haben.", fr: "Cela réduit la protection de ce PC. Ne continuez que si vous l’avez demandé dans les Paramètres.", tr: "Bu, bilgisayarın korumasını azaltır. Yalnızca bunu Ayarlar'da siz istediyseniz devam edin.", tw: "這會降低此電腦的保護。僅在您於設定中要求此操作時才繼續。", ko: "이 PC의 보호 수준이 낮아집니다. 설정에서 직접 요청한 경우에만 계속하세요.", uk: "Це знижує захист комп’ютера. Продовжуйте, лише якщо самі запросили це в Параметрах.")
}

/// `text` in at most `max` characters: its start and its end with "…" between, since a path is told apart by both.
pub(super) fn shortened(text: &str, max: usize) -> String {
    let (chars, max): (Vec<char>, usize) = (text.chars().collect(), max.max(3));
    if chars.len() <= max {
        return text.to_string();
    }
    let head = (max - 1) * 2 / 5;
    let tail = max - 1 - head;
    chars[..head].iter().chain(['…'].iter()).chain(&chars[chars.len() - tail..]).collect()
}

/// Brings the box in front of whatever asked for it: it must not wait unseen behind the window of the caller.
unsafe extern "system" fn created(hwnd: HWND, msg: u32, _: WPARAM, _: LPARAM, _: isize) -> i32 {
    use windows_sys::Win32::UI::Controls::TDN_CREATED;
    if msg == TDN_CREATED as u32 {
        unsafe {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            SetForegroundWindow(hwnd);
        }
    }
    0
}

/// The task dialog of Windows. It lives in version 6 of the common controls, which this exe does not ask for in a
/// manifest: the version is switched on around the call with the manifest Windows keeps in shell32.dll for that.
/// None when it cannot be shown.
fn task_dialog(q: &Question) -> Option<bool> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            ApplicationInstallationAndServicing::{ACTCTXW, ActivateActCtx, CreateActCtxW, DeactivateActCtx, ReleaseActCtx},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
        },
        UI::Controls::{TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION},
    };
    const ACTCTX_FLAG_RESOURCE_NAME_VALID: u32 = 8; // winbase.h
    type Dialog = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut i32) -> i32;
    let short = q.value.as_deref().map(|v| shortened(v, SHOWN));
    let content = wide(&match &short {
        Some(s) => format!("{s}\n\n{}", warning()),
        None => warning().to_string(),
    });
    // the whole value only behind the expander, and only when the line above does not show all of it
    let full = q.value.as_ref().filter(|v| short.as_ref() != Some(v)).map(|v| wide(v));
    let more = wide(t!("Показать полный путь", "Show the full path", ja: "完全なパスを表示", pt: "Mostrar o caminho completo", zh: "显示完整路径", es: "Mostrar la ruta completa", de: "Vollständigen Pfad anzeigen", fr: "Afficher le chemin complet", tr: "Tam yolu göster", tw: "顯示完整路徑", ko: "전체 경로 표시", uk: "Показати повний шлях"));
    let (title, heading, action) = (wide("WinRust"), wide(&q.heading), wide(q.action));
    let button = TASKDIALOG_BUTTON { nButtonID: ACTION, pszButtonText: action.as_ptr() };
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: title.as_ptr(),
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: TD_WARNING_ICON },
        pszMainInstruction: heading.as_ptr(),
        pszContent: content.as_ptr(),
        cButtons: 1,
        pButtons: &button,
        nDefaultButton: IDCANCEL,
        pszExpandedInformation: full.as_ref().map_or(null(), |f| f.as_ptr()),
        pszCollapsedControlText: if full.is_some() { more.as_ptr() } else { null() },
        pfCallback: Some(created),
        cxWidth: 230, // dialog units: the same box for every question
        ..Default::default()
    };
    unsafe {
        let source = wide(&format!(r"{}\shell32.dll", winrust_common::launch::system32_dir()));
        let mut ctx: ACTCTXW = std::mem::zeroed();
        (ctx.cbSize, ctx.dwFlags, ctx.lpSource, ctx.lpResourceName) = (size_of::<ACTCTXW>() as u32, ACTCTX_FLAG_RESOURCE_NAME_VALID, source.as_ptr(), 124 as *const u16);
        let context = CreateActCtxW(&ctx);
        if context == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut cookie = 0;
        if ActivateActCtx(context, &mut cookie) == 0 {
            ReleaseActCtx(context);
            return None;
        }
        // by name while the context is active: Windows then hands out version 6 from its side-by-side store
        let lib = LoadLibraryW(wide("comctl32.dll").as_ptr());
        let dialog = if lib.is_null() { None } else { GetProcAddress(lib, c"TaskDialogIndirect".as_ptr().cast()) };
        let mut pressed = 0;
        let shown = dialog.map(|f| std::mem::transmute::<_, Dialog>(f)(&config, &mut pressed, null_mut(), null_mut()));
        DeactivateActCtx(0, cookie);
        ReleaseActCtx(context);
        shown.filter(|hr| *hr >= 0).map(|_| pressed == ACTION)
    }
}

/// Asks, and returns true only for the action button. Where the task dialog cannot be shown, a plain message box
/// asks the same with the whole value in it, "No" being the default.
pub(super) fn ask(q: &Question) -> bool {
    if let Some(answer) = task_dialog(q) {
        return answer;
    }
    let text = match &q.value {
        Some(v) => format!("{}\n\n{v}\n\n{}", q.heading, warning()),
        None => format!("{}\n\n{}", q.heading, warning()),
    };
    let flags = MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST;
    unsafe { MessageBoxW(null_mut(), wide(&text).as_ptr(), wide("WinRust").as_ptr(), flags) == IDYES }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_lowers_protection_is_asked_about() {
        let asked = |op: SecOp| question(&op).map(|q| q.heading);
        assert_eq!(asked(SecOp::Firewall { profile: 2, on: false }).as_deref(), Some("Выключить «Брандмауэр и защита сети: Частная сеть»?"));
        assert_eq!(asked(SecOp::SmartScreen(false)).as_deref(), Some("Выключить «SmartScreen (приложения и файлы)»?"));
        assert_eq!(asked(SecOp::MemoryIntegrity(false)).as_deref(), Some("Выключить «Целостность памяти»?"));
        assert_eq!(asked(SecOp::MpBool { prop: "DisableRealtimeMonitoring", value: true }).as_deref(), Some("Выключить «Защита в реальном времени»?"));
        for (prop, value) in [("PUAProtection", 0), ("PUAProtection", 2), ("EnableControlledFolderAccess", 0), ("EnableControlledFolderAccess", 2), ("MAPSReporting", 0), ("SubmitSamplesConsent", 2)] {
            assert!(question(&SecOp::MpU8 { prop, value }).is_some(), "{prop} {value}");
        }
        let exclusion = question(&SecOp::AddExclusion(r"D:\Games\Some Game".into())).unwrap();
        assert_eq!((exclusion.heading.as_str(), exclusion.action, exclusion.value.as_deref()), ("Исключить из проверки на вирусы?", "Исключить", Some(r"D:\Games\Some Game")));
        // raising protection, and taking an exclusion away, goes ahead unasked
        for op in [
            SecOp::Firewall { profile: 1, on: true }, SecOp::SmartScreen(true), SecOp::MemoryIntegrity(true),
            SecOp::MpBool { prop: "DisableRealtimeMonitoring", value: false }, SecOp::MpBool { prop: "DisableScriptScanning", value: false },
            SecOp::MpU8 { prop: "PUAProtection", value: 1 }, SecOp::MpU8 { prop: "EnableControlledFolderAccess", value: 1 },
            SecOp::MpU8 { prop: "MAPSReporting", value: 2 }, SecOp::MpU8 { prop: "SubmitSamplesConsent", value: 1 }, SecOp::MpU8 { prop: "SubmitSamplesConsent", value: 3 },
            SecOp::RemoveExclusion(r"C:\Temp".into()),
        ] {
            assert_eq!(question(&op), None, "{op:?}");
        }
    }

    #[test]
    fn a_long_path_keeps_its_start_and_its_end() {
        assert_eq!(shortened(r"D:\Games\Some Game", 56), r"D:\Games\Some Game");
        let long = format!(r"C:\Users\me\{}\target\release", "deep\\".repeat(40));
        let short = shortened(&long, 56);
        assert_eq!(short.chars().count(), 56);
        assert!(short.starts_with(r"C:\Users\me\deep") && short.ends_with(r"\target\release") && short.contains('…'), "{short}");
        assert_eq!(shortened("папка-".repeat(20).as_str(), 10).chars().count(), 10); // by characters, not bytes
        assert_eq!(shortened("abcdef", 0), "…ef"); // never panics on a tiny limit
    }
}
