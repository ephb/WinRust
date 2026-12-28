//! Windows' own tools (schtasks, taskkill, reg, PowerShell), started the way an elevated program has to start them:
//! through `winrust_common::launch` (`clean_command`, `powershell_command`, `clean_env`). A tool comes by its full
//! path from the real Windows folder, runs in the system folder with the system variables set from what Windows
//! reports, loads PowerShell modules from PowerShell's own folder only, and gets none of the variables that make a
//! program load code. Data never becomes script text: a script is a constant and reads what it works on from
//! variables of the child.
use std::process::{Command, Output};
use winrust_common::launch;

#[cfg(test)]
pub(crate) fn resolve_program(prog: &str) -> String {
    launch::system_program(prog)
}

/// `prog` ready for its arguments: a tool of Windows by its bare name, or a program by its full path (the
/// uninstallers of OneDrive and Edge), with the clean environment either way. None for a tool this Windows lacks.
fn command(prog: &str) -> Option<Command> {
    if !prog.contains(['\\', '/', ':']) {
        return launch::clean_command(prog);
    }
    let mut c = Command::new(prog);
    launch::clean_env(&mut c).current_dir(launch::system32_dir());
    Some(c)
}

/// Whether the program succeeded and what it wrote to its output, as bytes; Err when it could not be started. Every
/// argument is its own entry.
pub(crate) fn run_raw(prog: &str, args: &[&str]) -> Result<(bool, Vec<u8>), String> {
    let mut c = command(prog).ok_or_else(|| format!("{prog}: not in the Windows folder"))?;
    match c.args(args).output() {
        Ok(o) => Ok((o.status.success(), o.stdout)),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn run(prog: &str, args: &[&str]) -> (bool, String) {
    match run_raw(prog, args) {
        Ok((ok, out)) => (ok, String::from_utf8_lossy(&out).into_owned()),
        Err(e) => (false, e),
    }
}

/// Runs the constant `script` and returns everything the child wrote. What the script works on is in `vars`, read
/// there as `$env:NAME`: data never becomes script text, so no quoting rule of the language can be turned against it.
pub(crate) fn ps_output(script: &'static str, vars: &[(&str, &str)]) -> Result<Output, String> {
    let mut c = launch::powershell_command(script).ok_or("powershell: not in the Windows folder")?;
    c.envs(vars.iter().copied()).output().map_err(|e| e.to_string())
}

pub(crate) fn ps_with(script: &'static str, vars: &[(&str, &str)]) -> (bool, String) {
    match ps_output(script, vars) {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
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
    fn a_tool_comes_from_the_windows_folder_and_a_full_path_stays_what_it_is() {
        let sys = launch::system32_dir().to_lowercase();
        for tool in ["schtasks.exe", "taskkill", "reg", "powershell"] {
            let c = command(tool).unwrap();
            assert!(c.get_program().to_string_lossy().to_lowercase().starts_with(&sys), "{tool}");
        }
        assert!(command("no-such-tool-winrust").is_none());
        assert!(run_raw("no-such-tool-winrust", &[]).is_err());
        let full = r"C:\Custom\OneDriveSetup.exe";
        let c = command(full).unwrap();
        assert_eq!(c.get_program().to_string_lossy(), full);
        // the clean environment for it too
        let get = |name: &str| c.get_envs().find(|(k, _)| k.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        assert_eq!(get("SystemRoot"), Some(launch::windows_dir()));
        assert_eq!(get("ProgramData"), Some(launch::program_data_dir()));
        assert_eq!(get("PSModulePath"), Some(launch::powershell_modules()));
    }
}
