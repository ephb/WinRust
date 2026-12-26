//! Windows' own tools (schtasks, ipconfig, PowerShell), started the way an elevated program has to start them.
//!
//! - By full path under the Windows folder as Windows reports it. A bare name is searched for along PATH, and
//!   `%SystemRoot%` is whatever the starter of this process put into its environment.
//! - With the system variables the tool itself looks at set from the same source, and PowerShell's module path cut down
//!   to its own folder: its default starts with the user's Documents, where a planted module would be loaded first.
//! - Data never becomes script text. A PowerShell script here is a constant; what it works on (a task name, a folder)
//!   is handed over in environment variables of the child and read there as `$env:NAME`, so no quoting rule of the
//!   language can be turned against it.
//! - Without what the starter's environment could make the child load: the profiler and start-up hook variables of
//!   .NET name a DLL that PowerShell would take in, with this process's rights.
use std::{io, path::PathBuf, process::Command};
use winrust_common::{launch, reg};

/// What every PowerShell script starts with. -ErrorAction does not cover a missing cmdlet: without the first
/// statement the script goes on and exits 0.
const PS_HEAD: &str = r"$ErrorActionPreference='Stop'; $env:PSModulePath=$PSHOME+'\Modules'; ";

/// The module folder of Windows PowerShell itself.
fn ps_modules() -> String {
    format!(r"{}\WindowsPowerShell\v1.0\Modules", launch::system32_dir())
}

/// The drive Windows is on ("C:"), from the Windows folder as Windows reports it.
fn system_drive(windows: &str) -> Option<&str> {
    windows.get(..2).filter(|d| d.as_bytes()[0].is_ascii_alphabetic() && d.ends_with(':'))
}

/// `%ProgramData%` from what the machine's registry says of it (`literal`, not expanded) and the Windows folder.
/// Windows keeps it as `%SystemDrive%\ProgramData`, and the known-folder call expands that with the environment of
/// the process that asks: an elevated process started with another `SystemDrive` would be sent to a folder of the
/// starter's choosing. None for anything that is not then a plain folder on a drive.
pub(crate) fn data_root(literal: Option<&str>, windows: &str) -> Option<PathBuf> {
    const VAR: &str = "%SystemDrive%";
    let drive = system_drive(windows)?;
    let literal = literal.unwrap_or(r"%SystemDrive%\ProgramData");
    let literal = literal.strip_suffix('\\').unwrap_or(literal);
    let path = match literal.get(..VAR.len()) {
        Some(head) if head.eq_ignore_ascii_case(VAR) => format!("{drive}{}", &literal[VAR.len()..]),
        _ => literal.to_string(),
    };
    let (root, rest) = path.split_at_checked(3)?;
    let plain = system_drive(root).is_some() && root.ends_with('\\')
        && rest.split('\\').all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(|c: char| c.is_control() || "%/:*?\"<>|".contains(c)));
    plain.then(|| PathBuf::from(path))
}

/// `%ProgramData%` of this machine (see `data_root`); an error when the registry names no plain folder.
pub(crate) fn program_data() -> io::Result<PathBuf> {
    let literal = reg::get_text(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList", "ProgramData");
    data_root(literal.as_deref(), &launch::windows_dir()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ProgramData is not a plain folder on a drive"))
}

/// A variable that makes a program load code its value names (.NET profilers and start-up hooks, a compatibility
/// layer): never handed on to a child.
pub(crate) fn loads_code(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["COR_", "CORECLR_", "COMPLUS_", "DOTNET_"].iter().any(|p| name.starts_with(p)) || name == "__COMPAT_LAYER"
}

/// The system variables a child gets, whatever this process inherited.
pub(crate) fn system_vars() -> Vec<(&'static str, String)> {
    let (win, sys) = (launch::windows_dir(), launch::system32_dir());
    let mut vars = vec![];
    if let Some(drive) = system_drive(&win) {
        vars.push(("SystemDrive", drive.to_string()));
    }
    if let Ok(data) = program_data() {
        let data = data.display().to_string();
        vars.extend([("ProgramData", data.clone()), ("ALLUSERSPROFILE", data)]);
    }
    vars.extend([
        ("SystemRoot", win.clone()),
        ("windir", win.clone()),
        ("ComSpec", format!(r"{sys}\cmd.exe")),
        ("PATH", format!(r"{sys};{win};{sys}\Wbem;{sys}\WindowsPowerShell\v1.0")),
        ("PSModulePath", ps_modules()),
    ]);
    vars
}

/// `prog` (a bare tool name) as a command with its full path; None when this Windows has no such tool.
fn command(prog: &str) -> Option<Command> {
    let mut c = Command::new(launch::system_tool(prog)?);
    c.envs(system_vars()).current_dir(launch::system32_dir());
    for (name, _) in std::env::vars_os().filter(|(name, _)| loads_code(&name.to_string_lossy())) {
        c.env_remove(name);
    }
    Some(c)
}

/// Runs a Windows tool with `vars` added to its environment. Every argument is its own entry: nothing is joined into
/// a command line here.
pub(crate) fn run_with(prog: &str, args: &[&str], vars: &[(&str, &str)]) -> (bool, String) {
    let Some(mut c) = command(prog) else { return (false, format!("{prog}: not in the Windows folder")) };
    match c.args(args).envs(vars.iter().copied()).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
        Err(e) => (false, e.to_string()),
    }
}

pub(crate) fn run(prog: &str, args: &[&str]) -> (bool, String) {
    run_with(prog, args, &[])
}

/// Runs the constant `script`; it reads its data from `vars` as `$env:NAME`. Pass every variable the script reads,
/// empty when there is nothing to say: one that is left out would come from this process's own environment.
pub(crate) fn ps_with(script: &'static str, vars: &[(&str, &str)]) -> (bool, String) {
    let script = format!("{PS_HEAD}{script}");
    run_with("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script], vars)
}

pub(crate) fn ps(script: &'static str) -> (bool, String) {
    ps_with(script, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_come_from_the_windows_folder_whatever_the_environment_says() {
        let sys = launch::system32_dir().to_lowercase();
        let vars = system_vars();
        for name in ["SystemRoot", "windir", "ComSpec", "PATH", "PSModulePath"] {
            let value = &vars.iter().find(|v| v.0 == name).unwrap().1;
            assert!(value.to_lowercase().starts_with(&launch::windows_dir().to_lowercase()), "{name}={value}");
        }
        for tool in ["schtasks.exe", "ipconfig.exe", "powershell"] {
            let exe = launch::system_tool(tool).unwrap();
            assert!(exe.to_string_lossy().to_lowercase().starts_with(&sys), "{}", exe.display());
        }
        assert!(command(r"C:\Temp\schtasks.exe").is_none(), "only bare names");
        assert!(!run("no-such-tool-winrust", &[]).0);
    }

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
        // here: the folder Windows names when nobody has touched the environment, and it is there
        let ours = program_data().unwrap();
        assert!(ours.is_dir(), "{}", ours.display());
    }

    #[test]
    fn a_child_gets_the_machines_folders_and_no_variable_that_loads_code() {
        for name in ["COR_ENABLE_PROFILING", "COR_PROFILER", "cor_profiler_path", "CORECLR_PROFILER_PATH_64", "COMPlus_Version", "DOTNET_STARTUP_HOOKS", "__COMPAT_LAYER"] {
            assert!(loads_code(name), "{name}");
        }
        for name in ["PATH", "CORE", "TEMP", "WINRUST_EXCLUSION", "PSModulePath", ""] {
            assert!(!loads_code(name), "{name}");
        }
        let vars = system_vars();
        let get = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| v.1.clone());
        assert_eq!(get("SystemDrive").as_deref(), Some(&launch::windows_dir()[..2]));
        assert_eq!(get("ProgramData"), Some(program_data().unwrap().display().to_string()));
        assert_eq!(get("ALLUSERSPROFILE"), get("ProgramData"));
    }

    #[test]
    fn powershell_takes_data_from_variables_not_from_the_script() {
        // every character PowerShell reads as a quote, and what would end a statement
        let nasty = "a'b\u{2018}c\u{2019}d\u{201A}e\u{201B}f\"; exit 7; $(exit 7) `n #";
        let (ok, out) = ps_with("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $env:WINRUST_T", &[("WINRUST_T", nasty)]);
        assert!(ok);
        assert_eq!(out.trim_end(), nasty);
        let (ok, out) = ps_with("$env:WINRUST_T.Split([char]124) | ForEach-Object { '<'+$_+'>' }", &[("WINRUST_T", r"C:\a b|D:\c")]);
        assert!(ok);
        assert_eq!(out.lines().collect::<Vec<_>>(), [r"<C:\a b>", r"<D:\c>"]);
        // a variable set to nothing reads as nothing
        assert_eq!(ps_with("if (-not $env:WINRUST_T) { 'empty' }", &[("WINRUST_T", "")]).1.trim(), "empty");
    }

    #[test]
    fn powershell_looks_for_modules_in_its_own_folder_only() {
        let (ok, out) = ps("$env:PSModulePath");
        assert!(ok);
        assert!(out.trim().eq_ignore_ascii_case(&ps_modules()), "{out}");
    }
}
