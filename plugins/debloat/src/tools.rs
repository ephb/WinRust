//! Windows' own tools (schtasks, ipconfig, PowerShell), started the way an elevated program has to start them.
//!
//! - By full path under the Windows folder as Windows reports it. A bare name is searched for along PATH, and
//!   `%SystemRoot%` is whatever the starter of this process put into its environment.
//! - With the system variables the tool itself looks at set from the same source, and PowerShell's module path cut down
//!   to its own folder: its default starts with the user's Documents, where a planted module would be loaded first.
//! - Data never becomes script text. A PowerShell script here is a constant; what it works on (a task name, a folder)
//!   is handed over in environment variables of the child and read there as `$env:NAME`, so no quoting rule of the
//!   language can be turned against it.
use std::process::Command;
use winrust_common::launch;

/// What every PowerShell script starts with. -ErrorAction does not cover a missing cmdlet: without the first
/// statement the script goes on and exits 0.
const PS_HEAD: &str = r"$ErrorActionPreference='Stop'; $env:PSModulePath=$PSHOME+'\Modules'; ";

/// The module folder of Windows PowerShell itself.
fn ps_modules() -> String {
    format!(r"{}\WindowsPowerShell\v1.0\Modules", launch::system32_dir())
}

/// The system variables a child gets, whatever this process inherited.
pub(crate) fn system_vars() -> Vec<(&'static str, String)> {
    let (win, sys) = (launch::windows_dir(), launch::system32_dir());
    vec![
        ("SystemRoot", win.clone()),
        ("windir", win.clone()),
        ("ComSpec", format!(r"{sys}\cmd.exe")),
        ("PATH", format!(r"{sys};{win};{sys}\Wbem;{sys}\WindowsPowerShell\v1.0")),
        ("PSModulePath", ps_modules()),
    ]
}

/// `prog` (a bare tool name) as a command with its full path; None when this Windows has no such tool.
fn command(prog: &str) -> Option<Command> {
    let mut c = Command::new(launch::system_tool(prog)?);
    c.envs(system_vars()).current_dir(launch::system32_dir());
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
        for (name, value) in system_vars() {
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
