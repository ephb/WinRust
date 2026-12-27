//! The environment of a child process, and of this process itself, when it may run elevated.
//!
//! An elevated process gets its environment from whatever started it and from `HKCU\Environment`, both of which any
//! program of the user writes. A child obeys much of it: where the system folders are, where PowerShell looks for
//! modules (its default list starts with the user's Documents), and for a .NET program such as Windows PowerShell
//! which profiler DLL the runtime loads. So everything started with this process's rights gets:
//!
//! - the system variables set from what Windows itself reports ([`system_vars`]), never from what was inherited;
//! - no variable that makes a runtime load code ([`loads_code`]);
//! - `PSModulePath` cut down to the module folder of Windows PowerShell itself;
//! - for the tools made here, the System32 folder as its working folder.
//!
//! How to use it:
//!
//! - first thing in `main` of a program that may run elevated: [`clean_own_env`];
//! - a tool of Windows (`reg`, `schtasks`, `sc`): [`clean_command`], then `.args(..)` and `.output()`;
//! - a PowerShell script: [`powershell_command`] with a constant script. What the script works on is handed over with
//!   `.env("WINRUST_X", value)` and read in the script as `$env:WINRUST_X`, so data never becomes script text;
//! - any other program started with this process's rights (an exe of ours by its full path): [`clean_env`] on its
//!   `Command` before it is spawned.
//!
//! A program for the desktop user is not started this way at all: see [`super::program`] and
//! [`super::executable_args`], which give it the user's own token and environment.
use super::{local_app_data_dir, profile_dir, program_data_dir, program_files_dir, program_files_x86_dir, roaming_app_data_dir, system32_dir, system_drive, system_tool, windows_dir};
use std::{os::windows::process::CommandExt, process::Command};

/// CREATE_NO_WINDOW: a console tool started from a windowed program shows no console.
const NO_WINDOW: u32 = 0x0800_0000;

/// What [`powershell_command`] puts in front of every script: modules come from PowerShell's own folder only, also
/// when something later in the script would load one by name. The inherited `PSModulePath` is pinned as well (see
/// [`system_vars`]); this line holds even where PowerShell adds folders of its own to an inherited value.
pub const POWERSHELL_HEAD: &str = r"$env:PSModulePath=$PSHOME+'\Modules'; ";

/// True for the name of an environment variable that makes a program load code its value names: the profiler and
/// start-up hook variables of the .NET runtimes (`COR_*`, `CORECLR_*`, `COMPLUS_*`, `DOTNET_*`; Windows PowerShell is
/// a .NET program) and the compatibility layer (`__COMPAT_LAYER`). Such a variable is never handed to a child that
/// runs with more rights than the user's programs, and is taken out of an elevated process's own environment.
/// The comparison ignores case, as Windows does for variable names.
pub fn loads_code(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["COR_", "CORECLR_", "COMPLUS_", "DOTNET_"].iter().any(|p| name.starts_with(p)) || name == "__COMPAT_LAYER"
}

/// The module folder of Windows PowerShell itself (`System32\WindowsPowerShell\v1.0\Modules`): what `PSModulePath`
/// is set to for a child. Windows PowerShell adds `Program Files\WindowsPowerShell\Modules` (administrators only) to
/// that by itself, and no folder of the user's profile.
pub fn powershell_modules() -> String {
    format!(r"{}\WindowsPowerShell\v1.0\Modules", system32_dir())
}

/// The variables that name system folders and search paths, with the values Windows itself reports (the `launch`
/// folder functions), whatever this process inherited: `SystemRoot`, `windir`, `SystemDrive`, `ComSpec`,
/// `ProgramData`, `ALLUSERSPROFILE`, `ProgramFiles`, `CommonProgramFiles` (and the `(x86)` / `W6432` forms on 64-bit
/// Windows), `PATH` (System32, the Windows folder, Wbem, Windows PowerShell: nothing a user can write), `PATHEXT` and
/// `PSModulePath` ([`powershell_modules`]). [`clean_env`] applies them to a `Command`; use this list directly only
/// to look a value up.
pub fn system_vars() -> Vec<(&'static str, String)> {
    let (win, sys, programs, data) = (windows_dir(), system32_dir(), program_files_dir(), program_data_dir());
    let mut vars = vec![("SystemRoot", win.clone()), ("windir", win.clone())];
    if let Some(drive) = system_drive() {
        vars.push(("SystemDrive", drive));
    }
    vars.extend([
        ("ComSpec", format!(r"{sys}\cmd.exe")),
        ("ProgramData", data.clone()),
        ("ALLUSERSPROFILE", data),
        ("CommonProgramFiles", format!(r"{programs}\Common Files")),
        ("ProgramFiles", programs.clone()),
        ("PATH", format!(r"{sys};{win};{sys}\Wbem;{sys}\WindowsPowerShell\v1.0")),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD".to_string()),
        ("PSModulePath", powershell_modules()),
    ]);
    if let Some(x86) = program_files_x86_dir().filter(|_| cfg!(target_pointer_width = "64")) {
        // a 64-bit program on a 64-bit Windows: the 64-bit folders under their second names, and the 32-bit ones
        vars.extend([
            ("CommonProgramW6432", format!(r"{programs}\Common Files")),
            ("ProgramW6432", programs),
            ("CommonProgramFiles(x86)", format!(r"{x86}\Common Files")),
            ("ProgramFiles(x86)", x86),
        ]);
    }
    vars
}

/// The variables that name the folders of the account this process runs as (`USERPROFILE`, `APPDATA`,
/// `LOCALAPPDATA`), from the account's profile as Windows records it. A folder that is not known is left out.
fn user_vars() -> Vec<(&'static str, String)> {
    let text = |p: std::path::PathBuf| Some(p.to_string_lossy().into_owned()).filter(|s| !s.is_empty() && !s.contains('\0'));
    [("USERPROFILE", profile_dir()), ("APPDATA", roaming_app_data_dir()), ("LOCALAPPDATA", local_app_data_dir())]
        .into_iter()
        .filter_map(|(name, dir)| Some((name, text(dir?)?)))
        .collect()
}

/// Makes the environment `cmd`'s child will get safe for a child that runs with this process's (possibly elevated)
/// rights: every variable that [`loads_code`] is removed (inherited ones and ones already set on `cmd`), and the
/// [`system_vars`] and the account's own folder variables are set from Windows. Everything else is inherited as it
/// is (`TEMP`, `USERNAME`, the caller's own `WINRUST_*` variables). Call it before adding the variables a script
/// reads its data from, and before `spawn` / `output`. Returns `cmd` for chaining.
pub fn clean_env(cmd: &mut Command) -> &mut Command {
    let set: Vec<std::ffi::OsString> = cmd.get_envs().map(|(name, _)| name.to_os_string()).collect();
    for name in std::env::vars_os().map(|(name, _)| name).chain(set).filter(|name| loads_code(&name.to_string_lossy())) {
        cmd.env_remove(name);
    }
    cmd.envs(system_vars()).envs(user_vars())
}

/// A tool of Windows by its bare name (`reg`, `schtasks`, `sc.exe`, `icacls`, `cmd`, `powershell`; see
/// [`super::system_tool`]) as a `Command` ready for arguments: its full path under the real Windows folder, a clean
/// environment ([`clean_env`]), System32 as its working folder and no console window. None for a name that carries a
/// path and for a tool this Windows does not have; nothing is then searched for by name.
///
/// ```ignore
/// let out = launch::clean_command("schtasks")?.args(["/query", "/tn", name]).output();
/// ```
pub fn clean_command(name: &str) -> Option<Command> {
    let mut cmd = Command::new(system_tool(name)?);
    clean_env(&mut cmd).current_dir(system32_dir()).creation_flags(NO_WINDOW);
    Some(cmd)
}

/// Windows PowerShell 5.1 ready to run `script`: `powershell.exe` by its full path with `-NoProfile -NonInteractive
/// -Command`, [`POWERSHELL_HEAD`] in front of the script, and everything [`clean_command`] does. None when this
/// Windows has no Windows PowerShell.
///
/// `script` should be a constant. What it works on (a path, a name) is given to the child as environment variables
/// and read there as `$env:NAME`; text that is formatted into a script can end a string or a statement of it:
///
/// ```ignore
/// let mut ps = launch::powershell_command("Remove-Item -LiteralPath $env:WINRUST_FILE")?;
/// let out = ps.env("WINRUST_FILE", path).output();
/// ```
///
/// Pass every variable the script reads, empty when there is nothing to say: one that is left out would come from
/// this process's own environment. The script does not stop at an error by itself: start it with
/// `$ErrorActionPreference='Stop';` when a failing command has to fail the call.
pub fn powershell_command(script: &str) -> Option<Command> {
    let mut cmd = clean_command("powershell")?;
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &format!("{POWERSHELL_HEAD}{script}")]);
    Some(cmd)
}

/// Puts this process's own environment right. Call it first thing in `main` of a program that may run elevated,
/// **while it is the only thread** (changing the environment is not safe next to another thread that reads it).
/// It does nothing in a process that is not elevated.
///
/// In an elevated process every variable that [`loads_code`] and `PSModulePath` are removed, and the variables that
/// name system folders and the account's own folders are set to what Windows reports ([`system_vars`] without the
/// search paths). Libraries and children that still ask the environment then get the truth. `PATH`, `PATHEXT` and
/// `TEMP` stay as they are: a program this process starts for the user may inherit them. A child that runs with this
/// process's rights still goes through [`clean_command`], [`powershell_command`] or [`clean_env`], which set the
/// search paths as well.
pub fn clean_own_env() {
    if !crate::secure::elevated() {
        return;
    }
    let drop: Vec<std::ffi::OsString> = std::env::vars_os().map(|(name, _)| name).filter(|name| own_env_drops(&name.to_string_lossy())).collect();
    for name in drop {
        // SAFETY: by this function's contract no other thread exists yet.
        unsafe { std::env::remove_var(name) };
    }
    for (name, value) in system_vars().into_iter().chain(user_vars()).filter(|(name, _)| !own_env_keeps(name)) {
        // SAFETY: as above.
        unsafe { std::env::set_var(name, value) };
    }
}

/// What [`clean_own_env`] takes out of the process's own environment.
fn own_env_drops(name: &str) -> bool {
    loads_code(name) || name.eq_ignore_ascii_case("PSModulePath")
}

/// What [`clean_own_env`] leaves as inherited (see there).
fn own_env_keeps(name: &str) -> bool {
    ["PATH", "PATHEXT", "PSModulePath"].iter().any(|k| name.eq_ignore_ascii_case(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(out: std::process::Output) -> String {
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn the_variables_that_load_code_are_known_by_name() {
        for name in ["COR_ENABLE_PROFILING", "COR_PROFILER", "cor_profiler_path", "CORECLR_PROFILER_PATH_64", "COMPlus_Version", "DOTNET_STARTUP_HOOKS", "__COMPAT_LAYER", "__compat_layer"] {
            assert!(loads_code(name), "{name}");
        }
        for name in ["PATH", "CORE", "COR", "TEMP", "WINRUST_SID", "PSModulePath", "DOTNET", "COMPAT_LAYER", ""] {
            assert!(!loads_code(name), "{name}");
        }
        assert!(own_env_drops("psmodulepath") && own_env_drops("COR_PROFILER") && !own_env_drops("Path") && !own_env_drops("TEMP"));
        assert!(own_env_keeps("Path") && own_env_keeps("PATHEXT") && !own_env_keeps("SystemRoot") && !own_env_keeps("ProgramData"));
    }

    #[test]
    fn system_variables_come_from_windows() {
        let (win, sys) = (windows_dir().to_lowercase(), system32_dir().to_lowercase());
        let vars = system_vars();
        let get = |name: &str| vars.iter().find(|v| v.0.eq_ignore_ascii_case(name)).map(|v| v.1.clone());
        for name in ["SystemRoot", "windir", "ComSpec", "PATH", "PSModulePath"] {
            assert!(get(name).unwrap().to_lowercase().starts_with(&win), "{name}");
        }
        assert_eq!(get("SystemDrive").as_deref(), Some(&windows_dir()[..2]));
        assert_eq!(get("ProgramData"), Some(program_data_dir()));
        assert_eq!(get("ALLUSERSPROFILE"), get("ProgramData"));
        assert_eq!(get("ProgramFiles"), Some(program_files_dir()));
        assert!(get("PATH").unwrap().to_lowercase().split(';').all(|dir| dir.starts_with(&win)), "only folders of Windows");
        assert!(powershell_modules().to_lowercase().starts_with(&sys));
        let mut names: Vec<String> = vars.iter().map(|v| v.0.to_lowercase()).collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n, "every variable once");
    }

    #[test]
    fn a_cleaned_command_drops_loaders_and_sets_the_system_folders() {
        let mut cmd = Command::new(r"C:\no\such\program.exe");
        cmd.env("COR_PROFILER_PATH", r"C:\Users\x\evil.dll").env("DOTNET_STARTUP_HOOKS", "x").env("SystemRoot", r"C:\Users\x").env("WINRUST_KEEP", "1");
        clean_env(&mut cmd);
        let get = |name: &str| cmd.get_envs().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        assert_eq!(get("COR_PROFILER_PATH"), Some(None), "removed, not inherited");
        assert_eq!(get("DOTNET_STARTUP_HOOKS"), Some(None));
        assert_eq!(get("SystemRoot"), Some(Some(windows_dir())));
        assert_eq!(get("PSModulePath"), Some(Some(powershell_modules())));
        assert_eq!(get("WINRUST_KEEP"), Some(Some("1".into())));
        // whatever this process itself inherited of that kind is removed for the child too
        for (name, _) in std::env::vars_os().filter(|(name, _)| loads_code(&name.to_string_lossy())) {
            assert_eq!(get(&name.to_string_lossy()), Some(None), "{name:?}");
        }
    }

    #[test]
    fn tools_come_from_the_windows_folder_and_only_by_bare_name() {
        let sys = system32_dir().to_lowercase();
        for tool in ["schtasks.exe", "reg", "cmd", "powershell"] {
            let cmd = clean_command(tool).unwrap();
            assert!(cmd.get_program().to_string_lossy().to_lowercase().starts_with(&sys), "{tool}");
            assert_eq!(cmd.get_current_dir().map(|d| d.to_string_lossy().to_lowercase()), Some(sys.clone()));
        }
        assert!(clean_command(r"C:\Temp\schtasks.exe").is_none());
        assert!(clean_command(r".\reg.exe").is_none());
        assert!(clean_command("no-such-tool-winrust").is_none());
        assert!(clean_command("").is_none());
    }

    #[test]
    fn a_child_sees_the_real_folders_whatever_it_was_handed() {
        // what the child inherits is overridden: the bogus values are set on the command, as a starter's would be
        let mut cmd = Command::new(system_tool("cmd").unwrap());
        cmd.env("SystemDrive", "Q:").env("ProgramData", r"Q:\Users\x\pd").env("COR_ENABLE_PROFILING", "1").env("PSModulePath", r"Q:\Users\x\Modules");
        clean_env(&mut cmd);
        let out = text(cmd.args(["/d", "/c", "set"]).output().unwrap());
        let get = |name: &str| out.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_string()));
        assert_eq!(get("SystemDrive").as_deref(), Some(&windows_dir()[..2]));
        assert_eq!(get("ProgramData"), Some(program_data_dir()));
        assert_eq!(get("PSModulePath"), Some(powershell_modules()));
        assert_eq!(get("COR_ENABLE_PROFILING"), None);
    }

    #[test]
    fn powershell_takes_data_from_variables_and_modules_from_its_own_folder() {
        // every character PowerShell reads as a quote, and what would end a statement
        let nasty = "a'b\u{2018}c\u{2019}d\u{201A}e\u{201B}f\"; exit 7; $(exit 7) `n #";
        let mut ps = powershell_command("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $env:WINRUST_T").unwrap();
        let out = ps.env("WINRUST_T", nasty).output().unwrap();
        assert!(out.status.success());
        assert_eq!(text(out).trim_end(), nasty);
        // a variable set to nothing reads as nothing
        let out = powershell_command("if (-not $env:WINRUST_T) { 'empty' }").unwrap().env("WINRUST_T", "").output().unwrap();
        assert_eq!(text(out).trim(), "empty");
        // the module path inside the script is PowerShell's own folder, and the inherited one names no user folder
        let out = powershell_command("$env:PSModulePath").unwrap().output().unwrap();
        assert!(text(out).trim().eq_ignore_ascii_case(&powershell_modules()));
        let mut plain = clean_command("powershell").unwrap();
        let out = text(plain.args(["-NoProfile", "-NonInteractive", "-Command", "$env:PSModulePath"]).output().unwrap()).to_lowercase();
        let (win, programs) = (windows_dir().to_lowercase(), program_files_dir().to_lowercase());
        assert!(!out.trim().is_empty() && out.trim().split(';').all(|dir| dir.starts_with(&win) || dir.starts_with(&programs)), "{out}");
    }
}
