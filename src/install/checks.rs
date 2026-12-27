//! Small checks the elevated installer applies to what it reads or passes on. Pure, also a test target (std only).
use std::path::{Component, Path, PathBuf, Prefix};

/// A profile folder as `ProfileList\<sid>\ProfileImagePath` names it, taken only when it is a finished, absolute path on
/// a drive: `C:\Users\name`. The value is a REG_EXPAND_SZ; for the service accounts it reads `%systemroot%\...`, which
/// used unexpanded is a path relative to whatever folder the installer was started in.
pub(crate) fn profile_root(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || matches!(c, '%' | '"' | '<' | '>' | '|' | '?' | '*' | '/')) {
        return None;
    }
    let path = Path::new(raw);
    let mut parts = path.components();
    // a drive letter and its root: not \\server\share, not \\?\, not C:relative
    let drive = matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    let rooted = matches!(parts.next(), Some(Component::RootDir));
    let rest: Vec<Component> = parts.collect();
    let plain = !rest.is_empty() && rest.iter().all(|c| matches!(c, Component::Normal(n) if !n.to_string_lossy().contains(':')));
    // `components()` drops `.` and a trailing separator silently; `..` and `.` written out are refused here
    let dotted = raw.split('\\').any(|s| s == "." || s == "..");
    (drive && rooted && plain && !dotted).then(|| path.to_path_buf())
}

/// `s` as a PowerShell single-quoted string: inside one only the apostrophe is special, and it is doubled. PowerShell
/// also takes the typographic apostrophes for a quote, so they are doubled as well.
pub(crate) fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// Text lines as one PowerShell expression without a line break in it: `('a','b') -join [Environment]::NewLine`.
/// A command line carries it whole, where a here-string would need real line ends.
pub(crate) fn ps_lines(text: &str) -> String {
    let quoted: Vec<String> = text.lines().map(ps_quote).collect();
    format!("(@({}) -join [Environment]::NewLine)", quoted.join(","))
}

/// System Restore is switched off, by what the registry says of it: the policy that disables it, or its own switch
/// (`RPSessionInterval`, 0 while System Protection is off for every drive). Values that are missing say nothing.
pub(crate) fn system_restore_off(session_interval: Option<u32>, policy_disable: Option<u32>) -> bool {
    policy_disable == Some(1) || session_interval == Some(0)
}

/// What the restore point script printed when it failed: the error's id, then the first line of its text. None when
/// the id says System Restore is disabled (no failure of the install); else one line for the log.
pub(crate) fn restore_point_failure(out: &str) -> Option<String> {
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let id = lines.next().unwrap_or_default();
    if id.split(',').next().is_some_and(|i| i.eq_ignore_ascii_case("ServiceDisabled")) {
        return None;
    }
    let text = lines.next().unwrap_or(id);
    Some(if text.is_empty() { "Checkpoint-Computer failed".into() } else { text.chars().take(300).collect() })
}

/// The arguments for cmd.exe that delete the file `exe` once it is no longer in use, and then its folder `dir` if
/// that is empty: up to 15 tries two seconds apart. None unless both are plain absolute paths with nothing in them
/// that cmd.exe reads as more than a name; then nothing is started at all.
pub(crate) fn remove_later_line(exe: &str, dir: &str) -> Option<String> {
    let plain = |p: &str| profile_root(p).is_some() && !p.contains(['&', '^', '!', '(', ')', ';', ',', '=', '\'', '`']) && p == p.trim();
    if !plain(exe) || !plain(dir) || !exe.to_lowercase().starts_with(&format!("{}\\", dir.to_lowercase())) {
        return None;
    }
    Some(format!("/d /q /c \"for /l %i in (1,1,15) do (ping -n 3 127.0.0.1 >nul & del /f /q \"{exe}\" 2>nul & if not exist \"{exe}\" (rd \"{dir}\" 2>nul & exit))\""))
}

/// The IFEO Debugger value rust-search blocks SearchHost.exe with, in either spelling: the bare `cmd.exe /c exit` of
/// older installs or the full path written now. Another program's debugger is not ours to remove.
pub(crate) fn searchhost_block(debugger: &str) -> bool {
    let d = debugger.trim().to_lowercase();
    let Some(program) = d.strip_suffix("/c exit").map(|p| p.trim().trim_matches('"').to_string()) else { return false };
    program == "cmd.exe" || program == "cmd" || program.ends_with(r"\system32\cmd.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_an_absolute_path_on_a_drive() {
        assert_eq!(profile_root(r"C:\Users\anna"), Some(PathBuf::from(r"C:\Users\anna")));
        assert_eq!(profile_root(r" D:\Profiles\Jörg Müller "), Some(PathBuf::from(r"D:\Profiles\Jörg Müller")));
        assert_eq!(profile_root(r"C:\Users\anna\"), Some(PathBuf::from(r"C:\Users\anna\")));
    }

    #[test]
    fn unexpanded_and_relative_values_are_refused() {
        for bad in [
            "",
            "   ",
            r"%systemroot%\system32\config\systemprofile",
            r"%SystemDrive%\Users\anna",
            r"C:\Users\%USERNAME%",
            r"Users\anna",
            r"\Users\anna",
            r"C:Users\anna",
            r"C:\",
            r"C:",
            r"\\server\share\anna",
            r"\\?\C:\Users\anna",
            r"C:\Users\..\Windows",
            r"C:\Users\.\anna",
            r"C:\Users\anna\..",
            "C:/Users/anna",
            r"C:\Users\an:na",
            "C:\\Users\\anna\r\nC:\\Windows",
            "C:\\Users\\\"anna\"",
        ] {
            assert_eq!(profile_root(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn apostrophes_cannot_end_a_powershell_string() {
        assert_eq!(ps_quote(r"C:\Program Files\x.exe"), r"'C:\Program Files\x.exe'");
        assert_eq!(ps_quote("O'Brien"), "'O''Brien'");
        assert_eq!(ps_quote("a'; Remove-Item x; '"), "'a''; Remove-Item x; '''");
        assert_eq!(ps_quote("\u{2019}"), "'\u{2019}\u{2019}'");
        assert_eq!(ps_quote(""), "''");
        // every quote character inside is doubled: an odd run can never close the string
        let q = ps_quote("x''y'");
        assert_eq!(q, "'x''''y'''");
    }

    #[test]
    fn lines_become_one_expression_without_line_breaks() {
        let e = ps_lines("# a\r\nif ($x) { 'y' }\n");
        assert_eq!(e, "(@('# a','if ($x) { ''y'' }') -join [Environment]::NewLine)");
        assert!(!e.contains('\n') && !e.contains('\r') && !e.contains('"'));
    }

    /// The profile block travels inside one command-line argument of a PowerShell that is started with the user's
    /// token: it has to stay one expression there, with nothing in it the argument quoting would have to escape.
    #[test]
    fn the_profile_block_fits_into_one_command_line_argument() {
        let block = include_str!("profile.ps1");
        assert!(!block.contains('"') && !block.contains('\0'));
        let e = ps_lines(block);
        assert!(!e.contains('\n') && !e.contains('\r') && !e.contains('"'));
        assert!(e.len() < 8000, "far below the 32k a command line may have");
        assert!(e.contains("'# >>> topbar >>>'") && e.contains("'# <<< topbar <<<'"));
    }

    #[test]
    fn a_switched_off_system_restore_is_not_a_failure() {
        assert!(system_restore_off(Some(0), None));
        assert!(system_restore_off(Some(1), Some(1)), "the policy wins");
        assert!(system_restore_off(None, Some(1)));
        assert!(!system_restore_off(Some(1), None));
        assert!(!system_restore_off(Some(1), Some(0)));
        assert!(!system_restore_off(None, None), "nothing known: the restore point is tried");
        assert_eq!(restore_point_failure("ServiceDisabled,Microsoft.PowerShell.Commands.CheckpointComputerCommand\r\nThe computer restore point could not be created.\r\n"), None);
        assert_eq!(restore_point_failure("servicedisabled"), None);
        assert_eq!(restore_point_failure("SomethingElse,Microsoft.PowerShell.Commands.CheckpointComputerCommand\r\nAccess denied.\r\nAt line:1 char:7\r\n").as_deref(), Some("Access denied."));
        assert_eq!(restore_point_failure("OnlyAnId").as_deref(), Some("OnlyAnId"));
        assert_eq!(restore_point_failure("").as_deref(), Some("Checkpoint-Computer failed"));
        assert!(!restore_point_failure(&format!("Id\n{}", "x".repeat(5000))).unwrap().contains('\n'));
        assert_eq!(restore_point_failure(&format!("Id\n{}", "x".repeat(5000))).unwrap().len(), 300);
    }

    #[test]
    fn the_installed_copy_is_removed_only_by_plain_paths() {
        let line = remove_later_line(r"C:\Program Files\WinRust\WinRust.exe", r"C:\Program Files\WinRust").unwrap();
        assert!(line.starts_with("/d /q /c \"for /l "));
        assert_eq!(line.matches(r#""C:\Program Files\WinRust\WinRust.exe""#).count(), 2);
        assert!(line.contains(r#"rd "C:\Program Files\WinRust" 2>nul"#), "the folder only when it is empty: no /s");
        assert!(!line.contains("/s"));
        for (exe, dir) in [
            (r"C:\Program Files\A&B\WinRust.exe", r"C:\Program Files\A&B"),
            (r"C:\Program Files\%TEMP%\WinRust.exe", r"C:\Program Files\%TEMP%"),
            (r"C:\Program Files\a^b\WinRust.exe", r"C:\Program Files\a^b"),
            (r"C:\Program Files\WinRust\WinRust.exe", r"C:\Users\me"),
            (r"C:\Program Files\WinRust.exe", r"C:\Program Files\WinRust"),
            (r"WinRust.exe", r"."),
            (r"\\server\share\WinRust\WinRust.exe", r"\\server\share\WinRust"),
            ("C:\\Program Files\\WinRust\\Win\"Rust.exe", r"C:\Program Files\WinRust"),
            (r"C:\Program Files\WinRust\..\x.exe", r"C:\Program Files\WinRust"),
        ] {
            assert_eq!(remove_later_line(exe, dir), None, "{exe} | {dir}");
        }
    }

    #[test]
    fn only_our_own_searchhost_block_is_recognised() {
        for ours in ["cmd.exe /c exit", "CMD.EXE /C EXIT", "\"C:\\Windows\\System32\\cmd.exe\" /c exit", r"C:\WINDOWS\system32\cmd.exe /c exit ", "cmd /c exit"] {
            assert!(searchhost_block(ours), "{ours}");
        }
        for other in ["", "/c exit", r"C:\Tools\procexp.exe", r"C:\Temp\cmd.exe /c exit", "cmd.exe /c calc.exe", "notcmd.exe /c exit", r"C:\Windows\System32\cmd.exe /c exit & calc"] {
            assert!(!searchhost_block(other), "{other}");
        }
    }
}