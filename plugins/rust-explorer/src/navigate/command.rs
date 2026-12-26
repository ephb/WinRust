//! Where a command typed in the address bar (`powershell`, `code .`, `notepad`) is. The shell would look for it in
//! the folder shown first, and a downloaded folder, a cloned repository or a USB stick can hold a `powershell.exe` or
//! a `code.cmd` of its own. So the program is found here and started by its full path: in Windows' own folders, then
//! among the registered programs (App Paths), then on the PATH, and never in the folder that is shown.
use std::path::{Path, PathBuf};

/// What Windows tries for a name without an ending, in its order.
const ENDINGS: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// The folders a command is looked for in: `system` (Windows' own, which only an administrator can write to: they
/// are searched even while one of them is the folder shown) first, then those of `path` that are full paths and are
/// not the folder shown (a `.` or an empty entry of the PATH is that folder too).
pub(super) fn search_dirs(system: &[PathBuf], path: Option<&std::ffi::OsStr>, shown: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = system.to_vec();
    dirs.extend(path.into_iter().flat_map(std::env::split_paths).filter(|d| d.is_absolute() && !same_dir(d, shown)));
    dirs
}

/// `name` (with one of the endings when it has none) in the first of `dirs` that has it.
pub(super) fn find_in(name: &str, dirs: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let named: Vec<String> = if Path::new(name).extension().is_some() { vec![name.to_string()] } else { ENDINGS.iter().map(|e| format!("{name}{e}")).collect() };
    dirs.iter().find_map(|d| named.iter().map(|n| d.join(n)).find(|p| exists(p)))
}

/// Where registered programs (App Paths) are looked up. A window with administrator rights asks the machine's list
/// only: the user's own list is written by any program of theirs, and what it names would start with those rights.
pub(super) fn app_path_roots(elevated: bool) -> &'static [&'static str] {
    if elevated { &["HKLM"] } else { &["HKCU", "HKLM"] }
}

/// The program registered under `name` (App Paths: `winword`, `chrome`), a full path that is there.
fn registered(name: &str, shown: &Path, elevated: bool) -> Option<PathBuf> {
    let key = if Path::new(name).extension().is_some() { name.to_string() } else { format!("{name}.exe") };
    app_path_roots(elevated).iter().find_map(|root| {
        let value = winrust_common::reg::get_text(&format!(r"{root}\Software\Microsoft\Windows\CurrentVersion\App Paths\{key}"), "")?;
        let p = PathBuf::from(value.trim().trim_matches('"'));
        (p.is_absolute() && is_file(&p) && !p.parent().is_some_and(|d| same_dir(d, shown))).then_some(p)
    })
}

/// A file, or one of the aliases of a Store app (`wt.exe`), which only a look at the link itself finds.
fn is_file(p: &Path) -> bool { std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()) }

/// The full path of the command `name` typed while `shown` is the folder in the window; None when it is found
/// nowhere but there (or nowhere at all): it is then not run. A window with administrator rights does not search
/// the PATH either: it comes with the environment, and its folders are often the user's to write.
pub(super) fn resolve(name: &str, shown: &Path) -> Option<PathBuf> {
    use winrust_common::launch::{system32_dir, windows_dir};
    let elevated = winrust_common::secure::elevated();
    let system = [PathBuf::from(system32_dir()), PathBuf::from(windows_dir())];
    let path = if elevated { None } else { std::env::var_os("PATH") };
    find_in(name, &search_dirs(&system, None, shown), is_file)
        .or_else(|| registered(name, shown, elevated))
        .or_else(|| path.as_deref().and_then(|p| find_in(name, &search_dirs(&[], Some(p), shown), is_file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_shown_is_never_searched() {
        let shown = Path::new(r"D:\Downloads\repo");
        let path = std::ffi::OsString::from(r"C:\Tools;.;;D:\downloads\REPO\;relative\bin;D:\Downloads\repo\bin");
        let dirs = search_dirs(&[PathBuf::from(r"C:\Windows\System32")], Some(&path), shown);
        assert_eq!(dirs, [PathBuf::from(r"C:\Windows\System32"), PathBuf::from(r"C:\Tools"), PathBuf::from(r"D:\Downloads\repo\bin")]);
        // Windows' own folders are not a place someone could have put a program: `notepad` typed while System32 is shown runs
        assert_eq!(search_dirs(&[PathBuf::from(r"C:\Windows")], None, Path::new(r"c:\windows\")), [PathBuf::from(r"C:\Windows")]);
    }

    #[test]
    fn a_planted_program_loses_to_the_real_one_and_is_not_run_alone() {
        let dirs = [PathBuf::from(r"C:\Windows\System32"), PathBuf::from(r"C:\Tools")];
        let there = |files: &'static [&'static str]| move |p: &Path| files.iter().any(|f| Path::new(f) == p);
        assert_eq!(find_in("powershell", &dirs, there(&[r"C:\Tools\powershell.exe", r"D:\Downloads\repo\powershell.exe"])), Some(PathBuf::from(r"C:\Tools\powershell.exe")));
        assert_eq!(find_in("powershell", &dirs, there(&[r"D:\Downloads\repo\powershell.exe"])), None);
        // the endings in Windows' order, and a name that has one is taken as it is
        assert_eq!(find_in("code", &dirs, there(&[r"C:\Tools\code.cmd", r"C:\Tools\code.bat"])), Some(PathBuf::from(r"C:\Tools\code.bat")));
        assert_eq!(find_in("code.cmd", &dirs, there(&[r"C:\Tools\code.cmd", r"C:\Tools\code.bat"])), Some(PathBuf::from(r"C:\Tools\code.cmd")));
        assert_eq!(find_in("notes.txt", &dirs, there(&[r"C:\Tools\notes.txt.exe"])), None);
    }

    #[test]
    fn an_elevated_window_asks_only_the_machines_list_of_programs() {
        assert_eq!(app_path_roots(true), ["HKLM"]);
        assert_eq!(app_path_roots(false), ["HKCU", "HKLM"]);
    }

    #[test]
    fn windows_own_tools_are_found() {
        let shown = std::env::temp_dir();
        let cmd = resolve("cmd", &shown).expect("cmd.exe");
        assert!(cmd.is_absolute() && cmd.to_string_lossy().to_lowercase().ends_with(r"system32\cmd.exe"));
        assert_eq!(resolve(&format!("no-such-command-{}", std::process::id()), &shown), None);
        assert_eq!(resolve("cmd", Path::new(&winrust_common::launch::system32_dir())), Some(cmd), "also while System32 itself is shown");
    }
}
