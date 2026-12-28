//! The folders of the system and of the account, asked of Windows and never of the environment: the environment of
//! an elevated process is whatever started it, or what `HKCU\Environment` says.
use std::path::{Path, PathBuf};

/// The Windows folder as Windows itself reports it: the environment of an elevated process comes from whoever
/// started it, so %SystemRoot% / %ProgramFiles% cannot be trusted to name the system folders. The machine's own
/// folder is asked for: on a multi-user Remote Desktop host `GetWindowsDirectoryW` may name a private one of the user.
pub fn windows_dir() -> String {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let mut buf = [0u16; 260];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() { return r"C:\Windows".into(); }
        String::from_utf16_lossy(&buf[..n])
    }).clone()
}

pub fn system32_dir() -> String {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let mut buf = [0u16; 260];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() { return format!(r"{}\System32", windows_dir()); }
        String::from_utf16_lossy(&buf[..n])
    }).clone()
}

pub fn syswow64_dir() -> Option<String> {
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let mut buf = [0u16; 260];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemWow64DirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
    }).clone()
}

fn known_folder_opt(id: &windows_sys::core::GUID) -> Option<String> {
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::SHGetKnownFolderPath};
    let mut p: *mut u16 = std::ptr::null_mut();
    if unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) } != 0 || p.is_null() {
        return None;
    }
    let n = unsafe { (0..).take_while(|&i| *p.add(i) != 0).count() };
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) });
    unsafe { CoTaskMemFree(p as *mut _) };
    Some(s)
}

fn known_folder(id: &windows_sys::core::GUID, fallback: &str) -> String {
    known_folder_opt(id).unwrap_or_else(|| fallback.into())
}

pub fn program_files_dir() -> String {
    use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles;
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| known_folder(&FOLDERID_ProgramFiles, r"C:\Program Files")).clone()
}

pub fn program_files_x86_dir() -> Option<String> {
    use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFilesX86;
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| known_folder_opt(&FOLDERID_ProgramFilesX86)).clone()
}

/// The drive Windows is on (`C:`), taken from the Windows folder as Windows reports it and never from `%SystemDrive%`.
/// None when that folder is not a plain path on a drive.
pub fn system_drive() -> Option<String> {
    drive_of(&windows_dir()).map(str::to_string)
}

pub(super) fn drive_of(windows: &str) -> Option<&str> {
    windows.get(..2).filter(|d| d.as_bytes()[0].is_ascii_alphabetic() && d.ends_with(':'))
}

/// `%ProgramData%` from what the machine's registry says of it (`literal`, not expanded) and the Windows folder.
/// Windows keeps it as `%SystemDrive%\ProgramData`, and the known-folder call expands that with the environment of
/// the process that asks: an elevated process started with another `SystemDrive` would be sent to a folder of the
/// starter's choosing. None for anything that is not then a plain folder on a drive.
pub(super) fn data_root(literal: Option<&str>, windows: &str) -> Option<PathBuf> {
    const VAR: &str = "%SystemDrive%";
    let drive = drive_of(windows)?;
    let literal = literal.unwrap_or(r"%SystemDrive%\ProgramData");
    let literal = literal.strip_suffix('\\').unwrap_or(literal);
    let path = match literal.get(..VAR.len()) {
        Some(head) if head.eq_ignore_ascii_case(VAR) => format!("{drive}{}", &literal[VAR.len()..]),
        _ => literal.to_string(),
    };
    let (root, rest) = path.split_at_checked(3)?;
    let plain = drive_of(root).is_some() && root.ends_with('\\')
        && rest.split('\\').all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(|c: char| c.is_control() || "%/:*?\"<>|".contains(c)));
    plain.then(|| PathBuf::from(path))
}

/// `%ProgramData%` of this machine, whatever the environment of this process says: the value the machine's registry
/// holds for it (`HKLM\...\ProfileList`, written by administrators only), with `%SystemDrive%` replaced by the drive
/// of the real Windows folder (see `data_root`). The known-folder call is not used: it follows the caller's
/// `SystemDrive` variable. When the registry names no plain folder, the standard place on the Windows drive.
pub fn program_data_dir() -> String {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let windows = windows_dir();
        let literal = crate::reg::get_text(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList", "ProgramData");
        data_root(literal.as_deref(), &windows)
            .or_else(|| data_root(None, &windows))
            .map_or_else(|| r"C:\ProgramData".to_string(), |p| p.display().to_string())
    }).clone()
}

/// `p` lies inside `base` (or is it): compared by components, whatever the case, and never across a `..`.
pub(super) fn within(p: &Path, base: &Path) -> bool {
    use std::path::Component;
    let plain = |x: &Path| x.is_absolute() && !x.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir));
    let parts = |x: &Path| x.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    let (p_parts, base_parts) = (parts(p), parts(base));
    plain(p) && plain(base) && p_parts.len() >= base_parts.len() && p_parts[..base_parts.len()] == base_parts[..]
}

/// A folder of the user's profile. A normal process takes it as its environment says (its own business, and how a
/// redirected or test profile is found; None when the variable is not set, as before). An elevated one must not: its environment is whatever started it or what
/// `HKCU\Environment` says, and the shell-folder registry values are the user's to change too. It takes the folder
/// Windows reports only when that lies inside the account's profile folder, and the standard place otherwise.
fn user_dir(env: &str, id: &windows_sys::core::GUID, standard: &str) -> Option<PathBuf> {
    if !crate::secure::elevated() {
        return std::env::var_os(env).filter(|v| !v.is_empty()).map(PathBuf::from);
    }
    let profile = super::profile_dir()?;
    Some(known_folder_opt(id).map(PathBuf::from).filter(|p| within(p, &profile)).unwrap_or_else(|| profile.join(standard)))
}

/// `%APPDATA%` (the roaming application data folder) of the account this process runs as; see `user_dir` for why
/// an elevated process does not ask the environment. Use it instead of `std::env::var("APPDATA")`.
pub fn roaming_app_data_dir() -> Option<PathBuf> {
    user_dir("APPDATA", &windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData, r"AppData\Roaming")
}

/// `%LOCALAPPDATA%` of the account this process runs as. Use it instead of `std::env::var("LOCALAPPDATA")`.
pub fn local_app_data_dir() -> Option<PathBuf> {
    user_dir("LOCALAPPDATA", &windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData, r"AppData\Local")
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_data_is_what_the_registry_says_on_the_drive_windows_is_on() {
        let on = |literal| data_root(literal, r"D:\Windows").map(|p| p.display().to_string());
        assert_eq!(on(None).as_deref(), Some(r"D:\ProgramData"));
        assert_eq!(on(Some(r"%SystemDrive%\ProgramData")).as_deref(), Some(r"D:\ProgramData"));
        assert_eq!(on(Some(r"%systemdrive%\ProgramData\")).as_deref(), Some(r"D:\ProgramData"));
        assert_eq!(on(Some(r"E:\Data\ProgramData")).as_deref(), Some(r"E:\Data\ProgramData"), "moved by an administrator");
        for odd in [r"%ProgramData%", r"%SystemDrive%\%USERNAME%", r"%SystemDrive%", r"ProgramData", r"\ProgramData", r"\\server\share\ProgramData", r"C:\", r"C:\a\..\b", r"C:\a\\b", r"C:/ProgramData", r"C:\a:b", ""] {
            assert_eq!(on(Some(odd)), None, "{odd:?}");
        }
        assert_eq!(data_root(None, r"\\?\C:\Windows"), None);
        assert_eq!(data_root(None, ""), None);
        assert_eq!(drive_of(r"c:\Windows"), Some("c:"));
        assert_eq!(drive_of(r"\\server\share"), None);
    }

    #[test]
    fn the_machines_folders_are_there_and_on_the_windows_drive() {
        let drive = system_drive().expect("Windows is on a drive");
        assert_eq!(drive, windows_dir()[..2]);
        let data = program_data_dir();
        assert!(Path::new(&data).is_dir(), "{data}");
        assert!(Path::new(&data).is_absolute() && !data.contains('%'), "{data}");
    }
}
