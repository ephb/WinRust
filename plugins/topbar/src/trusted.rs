//! topbar: where Windows' tools, our other programs and the user's settings folder are, asked of Windows and never
//! of the environment. The bar may run elevated, and the environment of an elevated process is whatever started it
//! (or what `HKCU\Environment` says): a path built from %SystemRoot%, %ProgramFiles% or %APPDATA% would then be one
//! any program of the user chooses. A tool is also never started by its bare name, which Windows would search for.

use std::{os::windows::process::CommandExt, path::{Path, PathBuf}, process::Command};
use winrust_common::launch;

const NO_WINDOW: u32 = 0x0800_0000;

/// A file of System32 by name, there or not.
pub(crate) fn system32(name: &str) -> PathBuf {
    PathBuf::from(launch::system32_dir()).join(name)
}

/// A program of Windows by its bare name, only when the file is there (see `launch::system_tool`).
pub(crate) fn tool(name: &str) -> Option<PathBuf> {
    launch::system_tool(name)
}

/// `rel` under the real Program Files folder, only when the file is there: our other programs.
pub(crate) fn installed(rel: &str) -> Option<PathBuf> {
    under_program_files(&launch::program_files_dir(), rel).filter(|p| p.is_file())
}

/// `rel` must name a file below the folder: no drive, no root and no `..` can lead out of it.
pub(crate) fn under_program_files(program_files: &str, rel: &str) -> Option<PathBuf> {
    use std::path::Component;
    let rel = Path::new(rel);
    let plain = rel.components().all(|c| matches!(c, Component::Normal(_)));
    (plain && rel.file_name().is_some() && Path::new(program_files).is_absolute()).then(|| Path::new(program_files).join(rel))
}

/// The path no file can have: every file call on it fails, so a setting is neither read nor written when the
/// user's folder is not known, instead of landing in whatever the current folder happens to be.
const NOWHERE: &str = "\0";

/// %APPDATA% of the account the bar runs as (see `launch::roaming_app_data_dir`), else the standard place in its profile.
pub(crate) fn appdata() -> PathBuf {
    launch::roaming_app_data_dir()
        .filter(|p| p.is_absolute())
        .or_else(|| launch::profile_dir().map(|p| p.join(r"AppData\Roaming")))
        .unwrap_or_else(|| PathBuf::from(NOWHERE))
}

/// %LOCALAPPDATA% the same way.
pub(crate) fn local_appdata() -> PathBuf {
    launch::local_app_data_dir()
        .filter(|p| p.is_absolute())
        .or_else(|| launch::profile_dir().map(|p| p.join(r"AppData\Local")))
        .unwrap_or_else(|| PathBuf::from(NOWHERE))
}

/// The folder for a file that lives only a moment (a picture on its way to an editor or an upload). Elevated, %TEMP%
/// is not asked: it is the environment's, so the standard place in the profile is taken.
pub(crate) fn temp_dir() -> PathBuf {
    if winrust_common::secure::elevated() { local_appdata().join("Temp") } else { std::env::temp_dir() }
}

/// `std::fs::write` for the bar's files in the user's folders (settings under %APPDATA%, pictures the user asked for).
/// An elevated bar writes there link-safe (`secure::user_write`): no folder on the way may be a junction or a
/// symlink and a link in the file's place is replaced, never followed, so no program of the user can turn the write
/// into one to a file of the system. A bar with the user's own rights writes as before.
pub(crate) fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    winrust_common::secure::user_write(path.as_ref(), bytes.as_ref())
}

/// `std::fs::remove_file` the same way: an elevated bar deletes the name itself, never what a link leads to.
pub(crate) fn remove_file(path: impl AsRef<Path>) -> std::io::Result<()> {
    winrust_common::secure::user_remove_file(path.as_ref())
}

/// `std::fs::create_dir_all` the same way.
pub(crate) fn create_dir_all(path: impl AsRef<Path>) -> std::io::Result<()> {
    winrust_common::secure::user_create_dir_all(path.as_ref())
}

/// A file of the user's folders read by an elevated bar: refused when it or a folder on the way is a link, and never
/// more than `max` bytes. A normal bar reads it plainly (with the same limit).
pub(crate) fn read(path: impl AsRef<Path>, max: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let path = path.as_ref();
    if winrust_common::secure::elevated() {
        return winrust_common::secure::read(path, max);
    }
    let mut out = Vec::new();
    std::fs::File::open(path)?.take(max.saturating_add(1)).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(out)
}

/// The most a file that holds one switch or number may be, and the most a list (pins, reminders, an order) may be.
pub(crate) const SWITCH: u64 = 4 << 10;
pub(crate) const LIST: u64 = 1 << 20;

/// `std::fs::read_to_string` for a settings file of the bar, through `read`: every per-user file is read this way,
/// so an elevated bar follows no link and none is read without an end. Text that is not UTF-8 is an error.
pub(crate) fn read_text(path: impl AsRef<Path>, max: u64) -> std::io::Result<String> {
    String::from_utf8(read(path, max)?).map_err(|_| std::io::ErrorKind::InvalidData.into())
}

/// Saves the shortcut `link` as the file `file` in the user's folders (a pin). A bar with the user's own rights lets
/// the shell write it, as before. An elevated one never hands the shell a path there (it would write through
/// whatever link stands on the way): the shortcut is taken as bytes and written link-safe, over the file that is
/// there when `replace`, else only under a name nothing has yet.
pub(crate) unsafe fn save_link(link: &windows::Win32::UI::Shell::IShellLinkW, file: &Path, replace: bool) -> std::io::Result<()> {
    use windows::{core::{Interface, PCWSTR}, Win32::System::Com::IPersistFile};
    if !winrust_common::secure::elevated() {
        let name: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
        return link.cast::<IPersistFile>().and_then(|f| f.Save(PCWSTR(name.as_ptr()), true)).map_err(|e| std::io::Error::other(e.message()));
    }
    let bytes = link_bytes(link)?;
    if replace { winrust_common::secure::write(file, &bytes) } else { winrust_common::secure::write_new(file, &bytes) }
}

/// The shortcut `link` as the bytes of a .lnk file: the shell writes it into memory and is given no path.
pub(crate) unsafe fn link_bytes(link: &windows::Win32::UI::Shell::IShellLinkW) -> std::io::Result<Vec<u8>> {
    use windows::{core::Interface, Win32::{Foundation::HGLOBAL, System::Com::{IPersistStream, STREAM_SEEK_END, STREAM_SEEK_SET, StructuredStorage::CreateStreamOnHGlobal}}};
    let failed = |e: windows::core::Error| std::io::Error::other(e.message());
    let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).map_err(failed)?;
    link.cast::<IPersistStream>().and_then(|s| s.Save(&stream, true)).map_err(failed)?;
    let mut len = 0u64;
    stream.Seek(0, STREAM_SEEK_END, Some(&mut len)).map_err(failed)?;
    stream.Seek(0, STREAM_SEEK_SET, None).map_err(failed)?;
    // a shortcut is a few kilobytes: anything else is not written
    let len = u32::try_from(len).ok().filter(|&n| n > 0 && n <= 1 << 20).ok_or(std::io::ErrorKind::InvalidData)?;
    let mut bytes = vec![0u8; len as usize];
    let mut got = 0u32;
    if stream.Read(bytes.as_mut_ptr().cast(), len, Some(&mut got)).is_err() || got != len {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

/// Starts a tool of Windows that shows nothing (`shutdown`, `rundll32`) with the bar's own token. False when Windows
/// has no such tool or it did not start.
pub(crate) fn run_hidden(name: &str, args: &[&str]) -> bool {
    hidden(name, args).is_some_and(|mut cmd| cmd.spawn().is_ok())
}

/// The command `run_hidden` starts, for a caller that waits for it. From an elevated bar the tool gets a fresh
/// environment (`clean_env`), not the bar's own with the user's search path in it. None when Windows has no such tool.
pub(crate) fn hidden(name: &str, args: &[&str]) -> Option<Command> {
    let mut cmd = Command::new(tool(name)?);
    if winrust_common::secure::elevated() {
        clean_env(&mut cmd);
    }
    cmd.args(args).creation_flags(NO_WINDOW);
    Some(cmd)
}

/// Starts a program of Windows that shows a window (the mixer, the on-screen keyboard, a Control Panel page) with the
/// desktop user's normal token: never with the bar's, should that be an administrator's. False when it did not start.
pub(crate) fn run_as_user(name: &str, args: &[&str]) -> bool {
    tool(name).is_some_and(|exe| launch::executable_args(&exe, args))
}

/// At the very start of an elevated bar, before any other thread exists: its own environment is put right. The
/// switches that steer the bar or its graphics stack (`WINRUST_STYLE`, `WGPU_*`, a trace file's name), and the ones a
/// .NET child would load code by, are taken out; the variables that name system folders and the user's own are set
/// to what Windows says. Libraries and children that still ask the environment (the font loader, a tool the bar
/// starts) then get the truth. PATH and TEMP stay: programs the user starts from the bar expect their own.
pub(crate) fn clean_own_env() {
    if !winrust_common::secure::elevated() {
        return;
    }
    let names: Vec<std::ffi::OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    for name in names.iter().filter(|n| is_switch(&n.to_string_lossy())) {
        // SAFETY: called first thing in `main`, while this is the only thread.
        unsafe { std::env::remove_var(name) };
    }
    let keep = ["Path", "PATHEXT", "TEMP", "TMP", "PROCESSOR_ARCHITECTURE"];
    for (name, value) in clean_vars(&launch::windows_dir(), &launch::system32_dir(), &launch::program_files_dir(), &launch::program_data_dir(), &appdata(), &local_appdata(), launch::profile_dir().as_deref()) {
        if !keep.contains(&name) && !value.contains('\0') {
            // SAFETY: as above.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

/// A variable an elevated bar must not obey: a switch of the bar, of its graphics stack (the Vulkan loader's `VK_*`
/// name driver and layer files, `ENABLE_VK_*` / `DISABLE_VK_*` switch layers), or of the .NET runtime.
pub(crate) fn is_switch(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["WGPU_", "RUST_GLASS_", "OXID_PREVIEW_", "VK_", "ENABLE_VK_", "DISABLE_VK_", "COR_", "CORECLR_", "COMPLUS_", "DOTNET_"].iter().any(|p| n.starts_with(p))
        || matches!(n.as_str(), "WINRUST_STYLE" | "WINRUST_GLASS_TRACE" | "PSMODULEPATH" | "__PSLOCKDOWNPOLICY")
}

/// Replaces the environment a child of an elevated bar would inherit by one built from what Windows says: the bar's
/// own comes from whoever started it and from `HKCU\Environment`, and a tool obeys much of it (the folders it looks
/// in, and for a .NET program such as PowerShell the profiler DLL the `COR_*` variables name).
pub(crate) fn clean_env(cmd: &mut Command) {
    cmd.env_clear();
    for (name, value) in clean_vars(&launch::windows_dir(), &launch::system32_dir(), &launch::program_files_dir(), &launch::program_data_dir(), &appdata(), &local_appdata(), launch::profile_dir().as_deref()) {
        if !value.contains('\0') { // a folder that is not known is not named
            cmd.env(name, value);
        }
    }
}

/// The variables of `clean_env`: system folders, the user's folders, a search path of System32 only.
pub(crate) fn clean_vars(windows: &str, system32: &str, program_files: &str, program_data: &str, appdata: &Path, local: &Path, profile: Option<&Path>) -> Vec<(&'static str, String)> {
    let drive: String = windows.chars().take(2).collect();
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let mut v = vec![
        ("SystemRoot", windows.to_string()),
        ("windir", windows.to_string()),
        ("SystemDrive", drive),
        ("ComSpec", format!(r"{system32}\cmd.exe")),
        ("Path", format!(r"{system32};{windows};{system32}\Wbem;{system32}\WindowsPowerShell\v1.0")),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD".to_string()),
        ("ProgramFiles", program_files.to_string()),
        ("CommonProgramFiles", format!(r"{program_files}\Common Files")),
        ("ProgramData", program_data.to_string()),
        ("ALLUSERSPROFILE", program_data.to_string()),
        ("APPDATA", text(appdata)),
        ("LOCALAPPDATA", text(local)),
        ("TEMP", text(&local.join("Temp"))),
        ("TMP", text(&local.join("Temp"))),
        ("PROCESSOR_ARCHITECTURE", if cfg!(target_arch = "aarch64") { "ARM64" } else { "AMD64" }.to_string()),
    ];
    if let Some(p) = profile {
        v.push(("USERPROFILE", text(p)));
    }
    v
}

/// Starts `exe` (a full path of a file only administrators can change) with admin rights and waits until it ends, at
/// most `wait_ms`: Windows asks the user first unless the bar is elevated already. False when the user said no, it
/// did not start or did not end in time.
pub(crate) fn run_admin_wait(exe: &Path, args: &str, wait_ms: u32) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::WaitForSingleObject, UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW}};
    if !exe.is_absolute() || !exe.is_file() {
        return false;
    }
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file, args) = (w("runas"), w(&exe.to_string_lossy()), w(args));
    // SAFETY: the structure is zeroed, sized, and its strings outlive the call; the process handle is closed here.
    unsafe {
        let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
        i.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = SEE_MASK_NOCLOSEPROCESS;
        i.lpVerb = verb.as_ptr();
        i.lpFile = file.as_ptr();
        i.lpParameters = args.as_ptr();
        i.nShow = 0; // SW_HIDE
        if ShellExecuteExW(&mut i) == 0 || i.hProcess.is_null() {
            return false;
        }
        let ended = WaitForSingleObject(i.hProcess, wait_ms) == 0;
        CloseHandle(i.hProcess);
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_programs_are_looked_for_below_program_files_only() {
        let pf = r"C:\Program Files";
        assert_eq!(under_program_files(pf, r"purge\purge.exe"), Some(PathBuf::from(r"C:\Program Files\purge\purge.exe")));
        for out in [r"..\Users\me\x.exe", r"C:\Users\me\x.exe", r"\Users\me\x.exe", r"a\..\..\x.exe", "", r"\\server\share\x.exe", r".\x.exe"] {
            assert_eq!(under_program_files(pf, out), None, "{out}");
        }
        assert_eq!(under_program_files("", r"purge\purge.exe"), None);
        assert_eq!(under_program_files("relative", r"purge\purge.exe"), None);
    }

    #[test]
    fn a_clean_environment_names_only_what_windows_said() {
        let v = clean_vars(r"C:\Windows", r"C:\Windows\System32", r"C:\Program Files", r"C:\ProgramData", Path::new(r"C:\Users\u\AppData\Roaming"), Path::new(r"C:\Users\u\AppData\Local"), Some(Path::new(r"C:\Users\u")));
        let get = |k: &str| v.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, s)| s.as_str());
        assert_eq!(get("Path"), Some(r"C:\Windows\System32;C:\Windows;C:\Windows\System32\Wbem;C:\Windows\System32\WindowsPowerShell\v1.0"));
        assert_eq!(get("SystemDrive"), Some("C:"));
        assert_eq!(get("TEMP"), Some(r"C:\Users\u\AppData\Local\Temp"));
        assert_eq!(get("USERPROFILE"), Some(r"C:\Users\u"));
        // nothing a .NET program or PowerShell would load code by
        assert!(v.iter().all(|(n, _)| !n.to_ascii_uppercase().starts_with("COR") && !n.eq_ignore_ascii_case("PSModulePath") && !n.to_ascii_uppercase().starts_with("COMPLUS")));
    }

    #[test]
    fn switches_of_the_bar_and_its_libraries_are_not_obeyed_elevated() {
        for s in ["WINRUST_STYLE", "winrust_glass_trace", "WGPU_BACKEND", "WGPU_DX12_COMPILER", "WGPU_DX12_AGILITY_SDK_PATH", "RUST_GLASS_TRACE", "OXID_PREVIEW_SHOT", "COR_PROFILER_PATH", "COR_ENABLE_PROFILING", "CORECLR_PROFILER", "COMPlus_Version", "DOTNET_STARTUP_HOOKS", "PSModulePath", "VK_DRIVER_FILES", "VK_ICD_FILENAMES", "vk_layer_path", "VK_ADD_LAYER_PATH", "VK_INSTANCE_LAYERS", "VK_LOADER_DEBUG", "ENABLE_VK_LAYER_x", "DISABLE_VK_LAYER_x"] {
            assert!(is_switch(s), "{s}");
        }
        for s in ["Path", "TEMP", "SystemRoot", "APPDATA", "USERNAME", "CORE_COUNT", "WINRUST_SID", "LANG", "VKEY", "ENABLED"] {
            assert!(!is_switch(s), "{s}");
        }
    }

    #[test]
    fn nothing_is_read_or_written_at_the_path_that_stands_for_no_folder() {
        let f = PathBuf::from(NOWHERE).join("topbar-test.txt");
        assert!(std::fs::write(&f, "1").is_err());
        assert!(std::fs::read(&f).is_err());
        assert!(!f.is_file());
    }

    /// What an elevated bar writes for a pin is a whole .lnk file: the shell reads the same target and arguments back.
    #[test]
    fn a_shortcut_taken_as_bytes_is_the_file_the_shell_would_write() {
        use windows::{core::{Interface, PCWSTR}, Win32::{System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM}, UI::Shell::{IShellLinkW, ShellLink}}};
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let target = launch::system_program("notepad.exe");
        let file = std::env::temp_dir().join(format!("winrust-link-bytes-{}.lnk", std::process::id()));
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(w(&target).as_ptr())).unwrap();
            link.SetArguments(PCWSTR(w("--profile \"a b\"").as_ptr())).unwrap();
            let bytes = link_bytes(&link).unwrap();
            assert!(bytes.starts_with(&[0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0]), "the ShellLink header");
            std::fs::write(&file, &bytes).unwrap();
            let back: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            back.cast::<IPersistFile>().unwrap().Load(PCWSTR(w(&file.to_string_lossy()).as_ptr()), STGM(0)).unwrap();
            let (mut path, mut args) = ([0u16; 520], [0u16; 260]);
            back.GetPath(&mut path, std::ptr::null_mut(), 0).unwrap();
            back.GetArguments(&mut args).unwrap();
            let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
            assert!(text(&path).eq_ignore_ascii_case(&target), "{}", text(&path));
            assert_eq!(text(&args), "--profile \"a b\"");
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn tools_come_with_their_full_path_and_never_from_a_given_one() {
        let s = tool("shutdown").expect("shutdown.exe");
        assert!(s.is_absolute() && s.starts_with(launch::system32_dir()));
        assert_eq!(tool(r"C:\Users\me\shutdown.exe"), None);
        assert_eq!(tool(r".\shutdown.exe"), None);
        assert!(system32("rasdial.exe").starts_with(launch::system32_dir()));
        assert!(appdata().is_absolute() && local_appdata().is_absolute());
    }
}
