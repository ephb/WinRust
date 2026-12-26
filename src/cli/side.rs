//! The entry points that are neither the window nor the command line: the self-updater's toast link, its hourly
//! popup and its window. They are started by Windows (a toast, the scheduled task) or a Start menu shortcut.
use crate::*;

/// Handles `--apply-uri`, `--notify` and `--updater`; true when `args` was one of them and the program is done.
/// While updates are switched off in this build (`install::UPDATES_ENABLED`) none of them looks for, downloads or
/// applies anything: the window says so, the two silent ones do nothing.
pub(crate) fn side_entry(args: &[String]) -> bool {
    let first = args.first().map(String::as_str);
    if !matches!(first, Some("--apply-uri" | "--notify" | "--updater")) {
        return false;
    }
    if !i18n::install::UPDATES_ENABLED {
        if first == Some("--updater") {
            unsafe { MessageBoxW(null_mut(), wide(&i18n::install::updates_disabled()).as_ptr(), wide("WinRust").as_ptr(), MB_OK | MB_ICONINFORMATION) };
        }
        return true;
    }
    match first {
        Some("--apply-uri") => {
            let raw = args.get(1).map(String::as_str).unwrap_or("");
            if let Some(ver) = notify_ui::parse_apply_uri(raw) {
                notify_ui::launch_update(&ver);
            }
        }
        Some("--notify") => {
            let ver = args.get(1).map(String::as_str).unwrap_or("latest");
            let force = cfg!(debug_assertions) && args.iter().any(|a| a == "--force");
            if !notify_ui::show(ver, force) { std::process::exit(NOTIFY_SUPPRESSED as i32); }
        }
        _ => {
            let demo = cfg!(debug_assertions) && args.iter().any(|a| a == "--demo-update");
            let apply = args.iter().position(|a| a == "--apply").and_then(|i| args.get(i + 1)).cloned();
            updater_ui::run(demo, apply);
        }
    }
    true
}