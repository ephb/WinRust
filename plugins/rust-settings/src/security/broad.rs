//! Folders too wide to be left out of virus scanning by this helper: the Windows folder, the Program Files folders,
//! ProgramData, the folder that holds the user profiles, and a whole profile. Almost everything that runs lies under
//! one of them, so skipping one switches the protection off in all but name. Folders below them stay possible.
use std::path::Path;

/// The path as lower-case parts, the way Windows itself reads it: `\` and `/` alike, no empty part, no dots or
/// spaces at the end of a part.
fn parts(path: &str) -> Vec<String> {
    path.split(['\\', '/']).map(|p| p.trim_end_matches(['.', ' ']).to_lowercase()).filter(|p| !p.is_empty()).collect()
}

/// `folders`: never excluded themselves. `homes`: neither they nor a folder directly inside them (a profile).
pub(super) fn too_broad(path: &str, folders: &[String], homes: &[String]) -> bool {
    let p = parts(path);
    folders.iter().any(|f| parts(f) == p) || homes.iter().map(|h| parts(h)).any(|h| !h.is_empty() && p.starts_with(&h) && p.len() <= h.len() + 1)
}

/// The folders of this Windows, from Windows itself and not from the environment.
fn roots() -> (Vec<String>, Vec<String>) {
    use winrust_common::launch;
    let mut folders = vec![launch::windows_dir(), launch::program_files_dir(), launch::program_data_dir()];
    folders.extend(launch::program_files_x86_dir());
    let drive = launch::system_drive().unwrap_or_else(|| "C:".into());
    let mut homes = vec![format!(r"{drive}\Users")];
    // where profiles are made on this computer, and where the one of this account really is
    let listed = winrust_common::reg::get_text(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList", "ProfilesDirectory");
    homes.extend(listed.map(|d| if d.to_lowercase().starts_with("%systemdrive%") { format!("{drive}{}", &d[13..]) } else { d }).filter(|d| !d.contains('%')));
    homes.extend(launch::profile_dir().and_then(|p| p.parent().map(|d| d.to_string_lossy().into_owned())));
    (folders, homes)
}

/// `path` under every name it can be checked by: as given, with short (8.3) names written out, and as the folder it
/// finally leads to through links. The last two only for a path that exists.
fn spellings(path: &str) -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    let mut all = vec![path.to_string()];
    let (wide, mut long) = (crate::sys::wide(path), vec![0u16; 1024]);
    let n = unsafe { GetLongPathNameW(wide.as_ptr(), long.as_mut_ptr(), long.len() as u32) } as usize;
    if n > 0 && n < long.len() {
        all.push(String::from_utf16_lossy(&long[..n]));
    }
    if let Ok(real) = std::fs::canonicalize(Path::new(path)) {
        let real = real.to_string_lossy().into_owned();
        all.push(real.strip_prefix(r"\\?\").unwrap_or(&real).to_string());
    }
    all
}

/// True when excluding `path` would leave one of the wide folders unscanned.
pub(super) fn refused(path: &str) -> bool {
    let (folders, homes) = roots();
    spellings(path).iter().any(|p| too_broad(p, &folders, &homes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_folders_and_whole_profiles_are_refused() {
        let folders: Vec<String> = [r"C:\Windows", r"C:\Program Files", r"C:\Program Files (x86)", r"C:\ProgramData"].map(String::from).to_vec();
        let homes: Vec<String> = [r"C:\Users", r"D:\Profiles"].map(String::from).to_vec();
        for no in [r"C:\Windows", r"c:\WINDOWS\", r"C:\Windows.", r"C:\Windows \", r"C:/Windows", r"C:\\Windows", r"C:\Program Files", r"C:\Program Files (x86)\", r"C:\ProgramData", r"C:\Users", r"C:\Users\", r"C:\Users\me", r"C:\USERS\Public\", r"C:\Users\Default", r"D:\Profiles", r"D:\profiles\someone"] {
            assert!(too_broad(no, &folders, &homes), "{no}");
        }
        for yes in [r"C:\Windows\Temp\build", r"C:\Program Files\Some Game", r"C:\ProgramData\Tool\cache", r"C:\Users\me\Projects", r"C:\Users\me\AppData\Local\Temp", r"C:\Dev", r"D:\Games\Some Game", r"C:\WindowsApps2", r"C:\Users2", r"C:\Users2\me", r"E:\Users\me"] {
            assert!(!too_broad(yes, &folders, &homes), "{yes}");
        }
        assert!(!too_broad(r"C:\x", &[], &[String::new()])); // an unknown folder refuses nothing by accident
    }

    #[test]
    fn the_folders_of_this_windows_are_refused_under_every_spelling() {
        let windows = winrust_common::launch::windows_dir();
        assert!(refused(&windows) && refused(&format!(r"{windows}\")) && refused(&windows.to_uppercase()));
        assert!(refused(&winrust_common::launch::program_files_dir()));
        assert!(refused(&winrust_common::launch::program_data_dir()));
        if let Some(profile) = winrust_common::launch::profile_dir() {
            assert!(refused(&profile.to_string_lossy()), "{profile:?}");
            assert!(refused(&profile.parent().unwrap().to_string_lossy()));
            assert!(!refused(&profile.join("Projects").join("build").to_string_lossy()));
        }
        // the short name of Program Files, where this drive keeps short names
        let short = format!(r"{}\PROGRA~1", winrust_common::launch::system_drive().unwrap_or_default());
        if std::fs::canonicalize(&short).is_ok_and(|p| p.to_string_lossy().to_lowercase().ends_with("program files")) {
            assert!(refused(&short));
        }
    }
}
