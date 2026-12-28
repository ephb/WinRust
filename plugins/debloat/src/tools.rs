//! Windows' own tools (schtasks, ipconfig, PowerShell), started the way an elevated program has to start them:
//! through `winrust_common::launch` (`clean_command`, `powershell_command`).
//!
//! - By full path under the Windows folder as Windows reports it, and only by a bare tool name. A bare name handed to
//!   CreateProcess is searched for along PATH, and `%SystemRoot%` is whatever the starter of this process put into
//!   its environment.
//! - With the system variables the tool itself looks at set from the same source, PowerShell's module path cut down
//!   to its own folder, and none of the variables that make a .NET program load a DLL.
//! - Data never becomes script text. A PowerShell script here is a constant; what it works on (a task name, a folder)
//!   is handed over in environment variables of the child and read there as `$env:NAME`, so no quoting rule of the
//!   language can be turned against it.
use winrust_common::launch;

/// What every PowerShell script here starts with. -ErrorAction does not cover a missing cmdlet: without this
/// statement the script goes on and exits 0. (`launch::powershell_command` pins the module path.)
const PS_STOP: &str = "$ErrorActionPreference='Stop'; ";

fn finish(prog: &str, cmd: Option<std::process::Command>, vars: &[(&str, &str)]) -> (bool, String) {
    let Some(mut c) = cmd else { return (false, format!("{prog}: not in the Windows folder")) };
    match c.envs(vars.iter().copied()).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
        Err(e) => (false, e.to_string()),
    }
}

/// Runs a Windows tool by its bare name. Every argument is its own entry: nothing is joined into a command line here.
pub(crate) fn run(prog: &str, args: &[&str]) -> (bool, String) {
    let mut cmd = launch::clean_command(prog);
    if let Some(c) = cmd.as_mut() {
        c.args(args);
    }
    finish(prog, cmd, &[])
}

/// Runs the constant `script`; it reads its data from `vars` as `$env:NAME`. Pass every variable the script reads,
/// empty when there is nothing to say: one that is left out would come from this process's own environment.
pub(crate) fn ps_with(script: &'static str, vars: &[(&str, &str)]) -> (bool, String) {
    finish("powershell", launch::powershell_command(&format!("{PS_STOP}{script}")), vars)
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
        for tool in ["schtasks.exe", "ipconfig.exe", "powershell"] {
            let cmd = launch::clean_command(tool).unwrap();
            assert!(cmd.get_program().to_string_lossy().to_lowercase().starts_with(&sys), "{tool}");
        }
        assert!(!run(r"C:\Temp\schtasks.exe", &[]).0, "only bare names");
        assert!(!run("no-such-tool-winrust", &[]).0);
        // read only: the child sees the machine's folders
        let (ok, out) = run("cmd", &["/d", "/c", "set"]);
        assert!(ok);
        let get = |name: &str| out.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_string()));
        assert_eq!(get("SystemRoot"), Some(launch::windows_dir()));
        assert_eq!(get("SystemDrive").as_deref(), Some(&launch::windows_dir()[..2]));
        assert_eq!(get("ProgramData"), Some(launch::program_data_dir()));
        assert_eq!(get("ALLUSERSPROFILE"), get("ProgramData"));
        assert!(out.lines().all(|l| !l.split_once('=').is_some_and(|(k, _)| launch::loads_code(k))), "{out}");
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
        assert!(out.trim().eq_ignore_ascii_case(&launch::powershell_modules()), "{out}");
    }
}
