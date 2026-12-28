//! Whose files the service names. It runs as SYSTEM and its index holds every name on the drive, while its pipe is
//! opened to one user (`--allow <SID>`, the user the search was installed for). That user may be a standard user on a
//! PC shared with others, so the answers leave out what belongs to the other accounts: their profile folders and
//! their Recycle Bin folders. Names only are at stake (the service never reads a file), but a name says a lot.
//!
//! This is a fixed rule, not an access check of every hit: folders that are closed to the user by their permissions
//! alone (the profiles of the service accounts, `System Volume Information`) are still named, as before. A server
//! started by hand without `--allow` answers its owner and administrators only and hides nothing.
use crate::*;

const LIST: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";

/// (SID, profile folder) of every account that has a profile on this PC, as Windows records them. The key is written
/// by administrators only.
fn profiles() -> Vec<(String, String)> {
    winrust_common::reg::subkeys(LIST)
        .into_iter()
        .filter_map(|sid| Some((winrust_common::reg::get_text(&format!(r"{LIST}\{sid}"), "ProfileImagePath")?, sid)))
        .map(|(dir, sid)| (sid, expand(&dir)))
        .collect()
}

/// `%SystemDrive%` and `%SystemRoot%` at the start of a recorded folder, from what Windows reports (the service's own
/// environment is not asked). A folder with any other variable stays as it is and then names no drive.
fn expand(dir: &str) -> String {
    let known = [("%systemdrive%", winrust_common::launch::system_drive()), ("%systemroot%", Some(winrust_common::launch::windows_dir()))];
    for (var, value) in known {
        if let (Some(head), Some(value)) = (dir.get(..var.len()), value) {
            if head.eq_ignore_ascii_case(var) {
                return format!("{value}{}", &dir[var.len()..]);
            }
        }
    }
    dir.to_string()
}

/// A folder's lowercase names below the root of `drive`; None for a folder on another drive, or one that is no
/// `X:\folder` path.
fn below_root(dir: &str, drive: char) -> Option<Vec<String>> {
    let rest = dir.strip_prefix(|c: char| c.eq_ignore_ascii_case(&drive))?.strip_prefix(':')?;
    let rest = rest.replace('/', "\\");
    rest.starts_with('\\').then(|| rest.split('\\').filter(|p| !p.is_empty()).map(str::to_lowercase).collect())
}

/// The rules that hide, on `drive`, what belongs to the user accounts other than `allow`: each one's profile folder
/// and its folder in the Recycle Bin. A profile that is, or holds, the allowed user's own is not hidden.
pub(crate) fn rules_for(profiles: &[(String, String)], allow: &str, drive: char) -> Vec<Exclude> {
    let drive = drive.to_ascii_uppercase();
    let own: Vec<Vec<String>> = profiles.iter().filter(|p| p.0.eq_ignore_ascii_case(allow)).filter_map(|p| below_root(&p.1, drive)).collect();
    let mut rules: Vec<Exclude> = vec![];
    // `<SID>.bak` is what Windows calls the key of a profile it could not load: the same account
    let others = profiles.iter().filter(|p| winrust_common::reg::valid_sid(p.0.trim_end_matches(".bak")) && !p.0.trim_end_matches(".bak").eq_ignore_ascii_case(allow));
    for (sid, dir) in others {
        let bin = Exclude { drive: Some(drive), parts: vec!["$recycle.bin".to_string(), sid.trim_end_matches(".bak").to_lowercase()] };
        let home = below_root(dir, drive).filter(|parts| !parts.is_empty() && !own.iter().any(|o| o.starts_with(parts))).map(|parts| Exclude { drive: Some(drive), parts });
        for rule in [Some(bin), home].into_iter().flatten() {
            if !rules.contains(&rule) {
                rules.push(rule);
            }
        }
    }
    rules
}

/// What the service hides on `drive` from the user its pipe is opened to. Read for every request: a handful of
/// registry values, and an account made a minute ago is covered.
pub(crate) fn hidden_from(allow: Option<&str>, drive: char) -> Vec<Exclude> {
    allow.map_or_else(Vec::new, |sid| rules_for(&profiles(), sid, drive))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    fn list() -> Vec<(String, String)> {
        [("S-1-5-18", r"C:\Windows\system32\config\systemprofile"), (ME, r"C:\Users\me"), (OTHER, r"C:\Users\Other One"), ("S-1-5-21-1-2-3-1003", r"D:\Homes\third"), ("S-1-5-21-1-2-3-1001.bak", r"C:\Users\me")]
            .iter().map(|(s, d)| (s.to_string(), d.to_string())).collect()
    }

    #[test]
    fn other_accounts_are_hidden_and_the_allowed_one_is_not() {
        let rules = rules_for(&list(), ME, 'c');
        let hides = |path: &[&str]| rules.iter().any(|r| r.hides('C', path));
        assert!(hides(&["Users", "other one"]) && hides(&["Users", "Other One", "Documents", "tax.pdf"]));
        assert!(hides(&["$Recycle.Bin", OTHER, "$R1.docx"]) && hides(&["$RECYCLE.BIN", "S-1-5-21-1-2-3-1003"]));
        assert!(!hides(&["Users", "me", "Documents", "a.txt"]) && !hides(&["Users"]) && !hides(&["Users", "Public", "x"]));
        assert!(!hides(&["$Recycle.Bin", ME, "$R1.docx"]));
        assert!(!hides(&["Windows", "System32", "config", "systemprofile", "x"]), "service accounts: see the module text");
        assert!(!hides(&["Homes", "third"]), "that profile is on another drive");
        assert!(rules_for(&list(), ME, 'D').iter().any(|r| r.hides('D', &["homes", "third", "x"])));
        // seen from the other account, the first one is hidden, under both of its keys
        let rules = rules_for(&list(), OTHER, 'C');
        assert!(rules.iter().any(|r| r.hides('C', &["Users", "me", "x"])) && !rules.iter().any(|r| r.hides('C', &["Users", "Other One", "x"])));
    }

    #[test]
    fn a_profile_that_would_hide_too_much_is_left_out() {
        let odd: Vec<(String, String)> = [(ME, r"C:\Users\me"), (OTHER, r"C:\"), ("S-1-5-21-1-2-3-1003", r"C:\Users"), ("S-1-5-21-1-2-3-1004", r"%USERNAME%\x"), ("S-1-5-21-1-2-3-1005", r"\\server\share\u")]
            .iter().map(|(s, d)| (s.to_string(), d.to_string())).collect();
        let rules = rules_for(&odd, ME, 'C');
        assert!(rules.iter().all(|r| r.parts.first().is_some_and(|p| p == "$recycle.bin")), "{rules:?}");
        assert!(rules.iter().all(|r| !r.hides_drive('C')));
    }

    #[test]
    fn system_folders_in_a_recorded_path_come_from_windows() {
        let win = winrust_common::launch::windows_dir();
        assert_eq!(expand(r"%SystemRoot%\ServiceProfiles\LocalService"), format!(r"{win}\ServiceProfiles\LocalService"));
        assert_eq!(expand(r"%systemdrive%\Users\x"), format!(r"{}\Users\x", &win[..2]));
        assert_eq!(expand(r"C:\Users\x"), r"C:\Users\x");
        assert_eq!(expand("%é"), "%é");
        assert_eq!(below_root(r"c:\Users\X", 'C'), Some(vec!["users".to_string(), "x".to_string()]));
        assert_eq!(below_root(r"C:Users", 'C'), None);
        assert_eq!(below_root(r"D:\Users\X", 'C'), None);
        // no service account is on the list this PC really has (nothing is asserted about its user accounts)
        assert!(hidden_from(None, 'C').is_empty());
    }
}
