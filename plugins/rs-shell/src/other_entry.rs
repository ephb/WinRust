//! Run and Startup entries that name no program of their own: a shortcut, a script, an address.
use crate::autostart::expand_env;

/// A Run or Startup entry that names no .exe, as (what to open, its arguments), `%VARS%` expanded: the quoted first
/// part; else the whole line when it is a file that is there (a path with blanks); else what stands before the first
/// blank. Nothing in it is taken for a command separator or a redirection.
pub(crate) fn split_other_command(cmd: &str, exists: impl Fn(&str) -> bool) -> (String, String) {
    let c = expand_env(cmd.trim());
    if let Some(rest) = c.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((file, args)) => (file.trim().to_string(), args.trim().to_string()),
            None => (rest.trim().to_string(), String::new()),
        };
    }
    if exists(&c) { return (c, String::new()); }
    match c.split_once(char::is_whitespace) {
        Some((file, args)) => (file.to_string(), args.trim().to_string()),
        None => (c, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_entries_are_split_without_a_command_interpreter() {
        let none = |_: &str| false;
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(split_other_command(r#""C:\Users\u\Startup\A & B.lnk""#, none), s(r"C:\Users\u\Startup\A & B.lnk", ""));
        assert_eq!(split_other_command(r#""C:\x\run me.bat" /quiet "a b""#, none), s(r"C:\x\run me.bat", r#"/quiet "a b""#));
        assert_eq!(split_other_command("script.bat one two", none), s("script.bat", "one two"));
        assert_eq!(split_other_command("steam://run/1&x=^2>y", none), s("steam://run/1&x=^2>y", ""));
        // an unquoted path with blanks is the file when it is there
        assert_eq!(split_other_command(r"C:\My Scripts\go.cmd", |p| p == r"C:\My Scripts\go.cmd"), s(r"C:\My Scripts\go.cmd", ""));
        assert_eq!(split_other_command(r"C:\My Scripts\go.cmd", none), s(r"C:\My", r"Scripts\go.cmd"));
        assert_eq!(split_other_command("  ", none), s("", ""));
        assert_eq!(split_other_command(r#""unclosed"#, none), s("unclosed", ""));
    }
}
