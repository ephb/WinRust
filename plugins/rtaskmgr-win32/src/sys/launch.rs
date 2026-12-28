use std::ptr::null_mut;
use winapi::um::{errhandlingapi::GetLastError, handleapi::CloseHandle, winnt::HANDLE};
use super::wide;

// ---------- администратор ----------
/// By the token of this process (`secure::elevated`: elevated, or High integrity and above), not by group membership.
pub fn is_admin() -> bool {
    winrust_common::secure::elevated()
}

/// Marks the instance started by "Restart as administrator": it waits for the one that asked to leave.
pub const HANDOVER: &str = "--handover";

/// Our own exe as a path the shell can be handed: absolute, an existing file, and without a quote that could end the
/// path early. It comes from Windows (the module this process runs from), not from the command line or environment.
fn own_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    (exe.is_absolute() && exe.is_file() && !exe.to_string_lossy().contains('"')).then_some(exe)
}

/// Запускает себя заново с запросом UAC и аргументами `args`. true — пользователь согласился.
/// Elevation always goes through this prompt: there is no task or other way around it.
pub fn relaunch_as_admin(args: &str) -> bool {
    let Some(exe) = own_exe() else { return false };
    let (verb, path, params) = (wide("runas"), wide(&exe.to_string_lossy()), wide(args));
    unsafe { winapi::um::shellapi::ShellExecuteW(null_mut(), verb.as_ptr(), path.as_ptr(), params.as_ptr(), std::ptr::null(), 1) as usize > 32 }
}

// ---------- системный диспетчер задач ----------

/// Запуск через IFEO: Windows передаёт первым аргументом путь к taskmgr.exe, дальше — его собственные аргументы
/// (например `/0 /startup` из «Параметров»). Возвращает эти аргументы; None — нас запустили напрямую.
pub fn taskmgr_args(args: &[String]) -> Option<String> {
    let first = args.first()?;
    first.to_lowercase().trim_matches('"').ends_with("taskmgr.exe").then(|| args[1..].join(" "))
}

/// Создаёт процесс под отладкой и сразу отпускает: такой запуск проходит мимо IFEO "Debugger".
/// Возвращает (дескриптор процесса, код ошибки CreateProcess).
pub(super) fn spawn_past_ifeo(exe: &str, cmdline: &str) -> Result<HANDLE, u32> {
    use winapi::um::{debugapi::DebugActiveProcessStop, processthreadsapi::*, winbase::{DEBUG_ONLY_THIS_PROCESS, DebugSetProcessKillOnExit}};
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut cmd = wide(cmdline);
        let ok = CreateProcessW(wide(exe).as_ptr(), cmd.as_mut_ptr(), null_mut(), null_mut(), 0, DEBUG_ONLY_THIS_PROCESS, null_mut(), null_mut(), &mut si, &mut pi);
        if ok == 0 {
            return Err(GetLastError());
        }
        DebugSetProcessKillOnExit(0); // our exit must not take it down
        DebugActiveProcessStop(pi.dwProcessId);
        CloseHandle(pi.hThread);
        Ok(pi.hProcess)
    }
}

/// Открывает настоящий диспетчер задач Windows (обходя наш собственный IFEO-перехват, иначе снова запустились бы мы).
/// Без прав администратора Taskmgr.exe не стартует (ERROR_ELEVATION_REQUIRED): тогда просим UAC для себя
/// с `--real-taskmgr` и делаем это уже оттуда; `elevate` = false не даёт этому зациклиться.
pub fn start_real_taskmgr(args: &str, elevate: bool) -> bool {
    // the Windows folder as Windows reports it: an elevated process must not take it from %SystemRoot%
    let exe = format!(r"{}\Taskmgr.exe", winrust_common::launch::system32_dir());
    match spawn_past_ifeo(&exe, &format!("\"{exe}\" {args}")) {
        Ok(h) => {
            unsafe { CloseHandle(h) };
            true
        }
        Err(740) if elevate => relaunch_as_admin(&format!("--real-taskmgr {args}")),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exe_asked_to_elevate_is_this_one() {
        let exe = own_exe().expect("the test binary");
        assert!(exe.is_absolute() && exe.is_file());
        assert_eq!(exe, std::env::current_exe().unwrap());
    }
}
