//! The exes that undo what they did themselves (`topbar --restore`, `rtaskmgr-win32 --undo-speed`, `debloat --undo`),
//! as an uninstall runs them. An uninstall has to end with Windows' own programs reachable again whatever state these
//! exes are in, so it needs to know more than "it failed".
use crate::*;

/// How a helper answered.
pub(crate) enum Helper {
    Done,
    /// It ran and said no: its files stay, so that removing again tries again.
    Failed(String),
    /// It is not there or cannot be started at all (an antivirus took it, the file is damaged): it will never undo
    /// anything, and an uninstall that waited for it could never finish.
    Broken(String),
}

/// Runs `exe` with `args` and waits for it.
pub(crate) fn helper(exe: &Path, args: &[&str]) -> Helper {
    match Command::new(exe).args(args).creation_flags(0x0800_0000).output() {
        Err(e) => Helper::Broken(format!("{}: {e}", exe.display())),
        Ok(o) if o.status.success() => Helper::Done,
        Ok(o) => Helper::Failed(format!("{} {}: {}{}", exe.display(), args.join(" "), String::from_utf8_lossy(&o.stdout).trim(), String::from_utf8_lossy(&o.stderr).trim())),
    }
}

/// Runs the installed helper; when that one cannot be started, the copy this installer carries does the job
/// (`name` in the payload, with `beside` unpacked next to it). The unpacked copy sits under Program Files like the
/// installed one, see `with_payload`.
pub(crate) fn helper_or_payload(installed: &Path, name: &str, beside: &[&str], args: &[&str]) -> Helper {
    let broken = match helper(installed, args) {
        Helper::Broken(e) => e,
        answered => return answered,
    };
    log(&format!("{broken}; trying the copy from the installer"));
    let need: Vec<&str> = std::iter::once(name).chain(beside.iter().copied()).collect();
    with_payload(&need, |d| Ok(helper(&d.join(name), args))).unwrap_or_else(Helper::Broken)
}