//! "Run new task": what is done with a typed line.
//!
//! Not elevated, the line is started as typed: as a command line first (arguments kept), and through the shell when
//! that fails (a web address, a document, a name only the shell knows).
//!
//! Elevated, the program this starts must not get administrator rights just because the task manager has them:
//!
//! - the usual case: the target is started with the session user's own token (`winrust_common::launch`), or not at
//!   all. That covers programs, folders, documents and addresses; whatever handler the user's registry names for them
//!   then runs as that user;
//! - with "with administrator rights" ticked (the choice Windows' own dialog offers): only a program, by its full
//!   path or as a tool of Windows by its bare name, started directly. Nothing is searched for along PATH or in the
//!   current folder, and the shell is never asked: its per-user registrations (file types, App Paths, protocols) are
//!   any program's to change. Only the system's own `%VARIABLES%` are put in, with the values Windows reports.
use std::{path::Path, ptr::null_mut};
use winapi::um::handleapi::CloseHandle;
use super::wide;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Plan {
    /// Not elevated: the line as typed.
    Typed(String),
    /// Elevated: `target` (with `args`, when it is a program) for the session's user.
    User { target: String, args: String },
    /// Elevated and asked for: the program `exe` with the command line `cmdline`, with this process's rights.
    Admin { exe: String, cmdline: String },
}

/// What the lookups of [`plan`] ask Windows: a tool by bare name (its full path), whether a path is a file, and the
/// two sources of `%VARIABLES%`.
pub(super) struct Lookup<'a> {
    pub tool: &'a dyn Fn(&str) -> Option<String>,
    pub is_file: &'a dyn Fn(&str) -> bool,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub system: &'a dyn Fn(&str) -> Option<String>,
}

fn ext(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// A path with a drive letter, written out in full: nothing in it is relative to a current folder.
fn full_local_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && !p.contains(['"', '/']) && !p.split('\\').any(|part| part == "." || part == "..")
}

pub(super) fn plan(typed: &str, elevated: bool, as_admin: bool, look: &Lookup) -> Option<Plan> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    if !elevated {
        return Some(Plan::Typed(expand(typed, look.env)));
    }
    let admin = as_admin;
    let line = expand(typed, if admin { look.system } else { look.env });
    // a path with spaces typed without quotes is still one file
    let (file, args) = if !line.starts_with('"') && (look.is_file)(&line) { (line.as_str(), "") } else { split_args(&line) };
    let bare = !file.contains(['\\', '/', ':']);
    let file = if bare { (look.tool)(file).unwrap_or_else(|| file.to_string()) } else { file.to_string() };
    if !admin {
        // with arguments only a program can be started; anything else goes as one target
        let program = matches!(ext(&file).as_str(), "exe" | "com");
        return (args.is_empty() || (program && full_local_path(&file))).then(|| Plan::User { target: file, args: args.to_string() });
    }
    if !full_local_path(&file) || !(look.is_file)(&file) {
        return None;
    }
    match ext(&file).as_str() {
        "exe" | "com" => Some(Plan::Admin { cmdline: format!("\"{file}\" {args}").trim_end().to_string(), exe: file }),
        // a console of Windows: opened by mmc.exe of the system folder, whatever `.msc` is registered to
        "msc" => (look.tool)("mmc.exe").filter(|mmc| full_local_path(mmc)).map(|mmc| Plan::Admin { cmdline: format!("\"{mmc}\" \"{file}\" {args}").trim_end().to_string(), exe: mmc }),
        _ => None,
    }
}

/// Starts what was typed into "Run new task"; `as_admin` is the dialog's choice and matters only when this process
/// is elevated. True when something was started.
pub fn run_task(cmd: &str, as_admin: bool) -> bool {
    use winrust_common::launch;
    let system = launch::system_vars();
    let look = Lookup {
        tool: &windows_tool,
        is_file: &|path| Path::new(path).is_file(),
        env: &|name| std::env::var(name).ok(),
        system: &|name| system.iter().find(|v| v.0.eq_ignore_ascii_case(name) && !["PATH", "PATHEXT", "PSModulePath"].contains(&v.0)).map(|v| v.1.clone()),
    };
    match plan(cmd, super::is_admin(), as_admin, &look) {
        None => false,
        Some(Plan::Typed(line)) => typed(&line),
        Some(Plan::User { target, args }) if args.is_empty() => launch::program(&target),
        Some(Plan::User { target, args }) => launch::executable_cmdline(Path::new(&target), &args),
        Some(Plan::Admin { exe, cmdline }) => create_process(Some(&exe), &cmdline),
    }
}

/// A tool of Windows by its bare name, as a full path: from System32 (`launch::system_tool`), else from the Windows
/// folder itself (regedit, notepad on older systems). None for anything else; nothing is searched for along PATH.
fn windows_tool(name: &str) -> Option<String> {
    use winrust_common::launch;
    if let Some(tool) = launch::system_tool(name) {
        return Some(tool.to_string_lossy().into_owned());
    }
    if name.is_empty() || name.starts_with('.') || name.contains(['\\', '/', ':', '"']) {
        return None;
    }
    let file = if Path::new(name).extension().is_some() { name.to_string() } else { format!("{name}.exe") };
    Some(format!(r"{}\{file}", launch::windows_dir())).filter(|p| Path::new(p).is_file())
}

/// CreateProcessW for `cmdline`; with `exe` that file is the program, and nothing is searched for by name.
fn create_process(exe: Option<&str>, cmdline: &str) -> bool {
    use winapi::um::processthreadsapi::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let app = exe.map(wide);
        let mut line = wide(cmdline);
        let ok = CreateProcessW(app.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()), line.as_mut_ptr(), null_mut(), null_mut(), 0, 0, null_mut(), null_mut(), &mut si, &mut pi) != 0;
        if ok {
            CloseHandle(pi.hProcess);
            CloseHandle(pi.hThread);
        }
        ok
    }
}

/// Not elevated: the line as a whole command line (arguments kept), then through ShellExecute (addresses, documents,
/// associations). Explorer's own "Run" box is not used: it lives in a separate COM process of explorer.exe that
/// stays for tens of seconds after the dialog is closed.
fn typed(cmd: &str) -> bool {
    if create_process(None, cmd) {
        return true;
    }
    let open = |file: &str, args: &str| {
        let (op, file, args) = (wide("open"), wide(file), wide(args));
        unsafe { winapi::um::shellapi::ShellExecuteW(null_mut(), op.as_ptr(), file.as_ptr(), args.as_ptr(), std::ptr::null(), 1) as usize > 32 }
    };
    // "chrome https://…": only the shell knows where such a program is (App Paths), and it wants its arguments apart
    let (file, args) = split_args(cmd);
    open(cmd, "") || (!args.is_empty() && open(file, args))
}

/// The program and its arguments (empty when there are none).
fn split_args(cmd: &str) -> (&str, &str) {
    let parts = match cmd.strip_prefix('"') {
        Some(rest) => rest.split_once('"'),
        None => cmd.split_once(' '),
    };
    match parts {
        Some((file, args)) => (file, args.trim()),
        None => (cmd.trim_matches('"'), ""),
    }
}

/// `%VARIABLES%` put in from `var`; unknown ones stay as typed.
fn expand(s: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('%') {
        out += before;
        match after.split_once('%').and_then(|(name, tail)| Some((var(name).filter(|_| !name.is_empty())?, tail))) {
            Some((value, tail)) => { out += &value; rest = tail; }
            None => { out.push('%'); rest = after; }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYS: &str = r"C:\Windows\System32";

    fn look_at(typed: &str, elevated: bool, as_admin: bool) -> Option<Plan> {
        let look = Lookup {
            tool: &|name| ["cmd", "cmd.exe", "notepad", "mmc.exe", "services.msc"].contains(&name).then(|| format!(r"{SYS}\{}", if name.contains('.') { name.to_string() } else { format!("{name}.exe") })),
            is_file: &|path| [r"C:\Program Files\My App\app.exe", r"C:\Tools\a.exe", r"C:\Tools\a.bat", r"C:\Docs\note.txt"].contains(&path) || path.starts_with(SYS),
            env: &|name| match name { "TEMP" => Some(r"C:\Users\x\Temp".into()), "windir" => Some(r"C:\Users\x\fake".into()), _ => None },
            system: &|name| name.eq_ignore_ascii_case("windir").then(|| r"C:\Windows".to_string()),
        };
        plan(typed, elevated, as_admin, &look)
    }

    fn user(target: &str, args: &str) -> Option<Plan> {
        Some(Plan::User { target: target.into(), args: args.into() })
    }

    fn admin(exe: &str, cmdline: &str) -> Option<Plan> {
        Some(Plan::Admin { exe: exe.into(), cmdline: cmdline.into() })
    }

    #[test]
    fn a_typed_line_is_split_into_program_and_arguments() {
        assert_eq!(split_args("msedge https://example.com /x"), ("msedge", "https://example.com /x"));
        assert_eq!(split_args(r#""C:\My Apps\a.exe"  -v"#), (r"C:\My Apps\a.exe", "-v"));
        assert_eq!(split_args("msedge"), ("msedge", ""));
        assert_eq!(split_args(r#""C:\My Apps\a.exe""#), (r"C:\My Apps\a.exe", ""));
    }

    #[test]
    fn known_variables_are_put_in() {
        let var = |name: &str| (name == "A").then(|| "x y".to_string());
        assert_eq!(expand("a %A% b", &var), "a x y b");
        assert_eq!(expand("50% %no such one% %%", &var), "50% %no such one% %%");
    }

    #[test]
    fn a_tool_of_windows_is_found_in_its_two_folders_only() {
        let (win, sys) = (winrust_common::launch::windows_dir().to_lowercase(), winrust_common::launch::system32_dir().to_lowercase());
        assert_eq!(windows_tool("cmd").map(|p| p.to_lowercase()), Some(format!(r"{sys}\cmd.exe")));
        assert_eq!(windows_tool("regedit").map(|p| p.to_lowercase()), Some(format!(r"{win}\regedit.exe")));
        assert_eq!(windows_tool("explorer.exe").map(|p| p.to_lowercase()), Some(format!(r"{win}\explorer.exe")));
        for none in ["", "no-such-tool-winrust", r"..\cmd", r"C:\Windows\regedit.exe", "sub/cmd", ".hidden"] {
            assert_eq!(windows_tool(none), None, "{none:?}");
        }
    }

    #[test]
    fn without_administrator_rights_the_line_goes_as_typed() {
        assert_eq!(look_at("  ", false, false), None);
        assert_eq!(look_at(r" %TEMP%\a.exe -v ", false, true), Some(Plan::Typed(r"C:\Users\x\Temp\a.exe -v".into())));
        assert_eq!(look_at("https://example.com", false, false), Some(Plan::Typed("https://example.com".into())));
    }

    #[test]
    fn an_elevated_task_manager_starts_it_for_the_user_unless_asked_otherwise() {
        assert_eq!(look_at("cmd", true, false), user(r"C:\Windows\System32\cmd.exe", ""));
        assert_eq!(look_at("cmd /k echo hi", true, false), user(r"C:\Windows\System32\cmd.exe", "/k echo hi"));
        assert_eq!(look_at(r#""C:\Tools\a.exe" -v "x y""#, true, false), user(r"C:\Tools\a.exe", r#"-v "x y""#));
        assert_eq!(look_at(r"C:\Program Files\My App\app.exe", true, false), user(r"C:\Program Files\My App\app.exe", ""), "one file, typed without quotes");
        // a folder, a document, an address, a name only the shell knows: one target, handed over with the user's token
        assert_eq!(look_at("https://example.com", true, false), user("https://example.com", ""));
        assert_eq!(look_at(r"C:\Docs\note.txt", true, false), user(r"C:\Docs\note.txt", ""));
        assert_eq!(look_at("chrome", true, false), user("chrome", ""));
        assert_eq!(look_at(r"%TEMP%\a.exe", true, false), user(r"C:\Users\x\Temp\a.exe", ""), "the user's own variables are theirs to use");
        // with arguments only a program by its full path
        assert_eq!(look_at("chrome https://example.com", true, false), None);
        assert_eq!(look_at(r"C:\Tools\a.bat /x", true, false), None);
        assert_eq!(look_at(r"..\a.exe /x", true, false), None);
    }

    #[test]
    fn with_administrator_rights_only_a_program_named_in_full_or_a_tool_of_windows() {
        assert_eq!(look_at("cmd", true, true), admin(r"C:\Windows\System32\cmd.exe", r#""C:\Windows\System32\cmd.exe""#));
        assert_eq!(look_at("notepad C:\\x y.txt", true, true), admin(r"C:\Windows\System32\notepad.exe", r#""C:\Windows\System32\notepad.exe" C:\x y.txt"#));
        assert_eq!(look_at(r#""C:\Tools\a.exe" -v"#, true, true), admin(r"C:\Tools\a.exe", r#""C:\Tools\a.exe" -v"#));
        assert_eq!(look_at(r"C:\Program Files\My App\app.exe", true, true), admin(r"C:\Program Files\My App\app.exe", r#""C:\Program Files\My App\app.exe""#));
        assert_eq!(look_at("services.msc", true, true), admin(r"C:\Windows\System32\mmc.exe", r#""C:\Windows\System32\mmc.exe" "C:\Windows\System32\services.msc""#));
        // the system's variables with the values Windows reports, never the inherited ones; others stay as typed
        assert_eq!(look_at(r"%windir%\System32\cmd.exe", true, true), admin(r"C:\Windows\System32\cmd.exe", r#""C:\Windows\System32\cmd.exe""#));
        assert_eq!(look_at(r"%TEMP%\a.exe", true, true), None);
        // nothing the shell or a search along PATH would have to resolve
        for refused in ["chrome", "chrome https://example.com", "https://example.com", r"C:\Docs\note.txt", r"C:\Tools\a.bat", r"C:\Tools\missing.exe", r"\\server\share\a.exe", r"a.exe", r".\a.exe", r"C:\Tools\..\Tools\a.exe", r"C:/Tools/a.exe"] {
            assert_eq!(look_at(refused, true, true), None, "{refused}");
        }
    }
}
