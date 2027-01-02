//! Windows' own tools (schtasks, taskkill, reg, PowerShell), started the way an elevated program has to start them,
//! and the folders this program takes from Windows instead of from its environment.
//!
//! - By full path, in the system folder, with the system variables the tools look at set from what Windows reports:
//!   the environment of an elevated process is whatever started it.
//! - PowerShell loads modules from its own folder only: its default list starts with the user's Documents.
//! - Without the variables that make a program load code their value names (.NET profilers and start-up hooks).
//! - Data never becomes script text: a script is a constant and reads what it works on from variables of the child.
use std::{io, path::PathBuf, process::Command};
use winrust_common::{launch, reg};

pub(crate) fn resolve_program(prog: &str) -> String {
    launch::system_program(prog)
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

/// A variable that makes a program load code its value names: never handed on to a child.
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
        ("PSModulePath", format!(r"{sys}\WindowsPowerShell\v1.0\Modules")),
    ]);
    vars
}

/// Whether the program succeeded and what it wrote to its output, as bytes; Err when it could not be started. Every
/// argument is its own entry, and `vars` are added to the child's environment.
pub(crate) fn run_raw(prog: &str, args: &[&str], vars: &[(&str, &str)]) -> Result<(bool, Vec<u8>), String> {
    let mut c = Command::new(resolve_program(prog));
    c.args(args).envs(system_vars()).envs(vars.iter().copied()).current_dir(launch::system32_dir());
    for (name, _) in std::env::vars_os().filter(|(name, _)| loads_code(&name.to_string_lossy())) {
        c.env_remove(name);
    }
    match c.output() {
        Ok(o) => Ok((o.status.success(), o.stdout)),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn run(prog: &str, args: &[&str]) -> (bool, String) {
    match run_raw(prog, args, &[]) {
        Ok((ok, out)) => (ok, String::from_utf8_lossy(&out).into_owned()),
        Err(e) => (false, e),
    }
}

/// PowerShell loads modules from its own folder only: its default list starts with the user's Documents, where a
/// planted module would be loaded into this elevated process first.
const PS_HEAD: &str = r"$env:PSModulePath=$PSHOME+'\Modules'; ";

/// Runs the constant `script`. What it works on is in `vars`, read there as `$env:NAME`: data never becomes script
/// text, so no quoting rule of the language can be turned against it.
pub(crate) fn ps_with(script: &'static str, vars: &[(&str, &str)]) -> (bool, String) {
    match run_raw("powershell", &["-NoProfile", "-NonInteractive", "-Command", &format!("{PS_HEAD}{script}")], vars) {
        Ok((ok, out)) => (ok, String::from_utf8_lossy(&out).into_owned()),
        Err(e) => (false, e),
    }
}

pub(crate) fn ps(script: &'static str) -> (bool, String) {
    ps_with(script, &[])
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
    }

    #[test]
    fn a_child_gets_the_machines_folders_and_no_variable_that_loads_code() {
        for name in ["COR_ENABLE_PROFILING", "COR_PROFILER", "cor_profiler_path", "CORECLR_PROFILER_PATH_64", "COMPlus_Version", "DOTNET_STARTUP_HOOKS", "__COMPAT_LAYER"] {
            assert!(loads_code(name), "{name}");
        }
        for name in ["PATH", "CORE", "TEMP", "WINRUST_PACKAGE", "PSModulePath", ""] {
            assert!(!loads_code(name), "{name}");
        }
        let vars = system_vars();
        let get = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| v.1.clone());
        assert_eq!(get("SystemDrive").as_deref(), Some(&launch::windows_dir()[..2]));
        assert_eq!(get("ProgramData"), Some(program_data().unwrap().display().to_string()));
        assert!(get("PSModulePath").is_some_and(|m| m.to_lowercase().starts_with(&launch::system32_dir().to_lowercase())));
    }
}
