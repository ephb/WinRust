//! What an undo file may name. The file is replayed with administrator rights, so each line is held against what
//! debloat itself can have written: an item of the catalogue, in the shape `apply` gives it. Pure rules, no Windows call.
use crate::catalog::{EXCLUSION_TAILS, OLD_DEF_PROCS};

/// The longest task path or folder taken from an undo file.
const MAX_LEN: usize = 520;

/// Characters no file, folder or task name contains (the separators are handled by the callers).
fn name_char(c: char) -> bool {
    !c.is_control() && !matches!(c, '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// `name` is a task that an entry of `list` stands for: the entry itself, or the entry with more text in the same
/// name ("\Mozilla\Firefox Background Update 308046B0AF4A39CB"). Never a task further down in another folder.
pub(crate) fn task_matches(name: &str, list: &[&str]) -> bool {
    name.len() <= MAX_LEN && list.iter().any(|entry| {
        name.get(..entry.len()).is_some_and(|head| head.eq_ignore_ascii_case(entry))
            && name[entry.len()..].chars().all(|c| c != '\\' && name_char(c))
    })
}

/// A folder as `apply` puts it on Defender's exclusion list: a full path on a drive, plain components, ending in one
/// of the cache or library folders of the catalogue. No wildcard and no `%variable%`, which Defender would expand.
pub(crate) fn exclusion_path(path: &str) -> bool {
    let Some((drive, rest)) = path.split_once(r":\") else { return false };
    let lower = path.to_lowercase();
    path.len() <= MAX_LEN
        && drive.len() == 1
        && drive.chars().all(|c| c.is_ascii_alphabetic())
        && rest.split('\\').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.ends_with([' ', '.']) && part.chars().all(|c| c != '%' && name_char(c))
        })
        && EXCLUSION_TAILS.iter().any(|tail| lower.ends_with(tail))
}

/// A process exclusion debloat has ever added (it adds none now, but an older undo file must still take them back).
pub(crate) fn exclusion_process(name: &str) -> bool {
    OLD_DEF_PROCS.iter().any(|p| p.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::UPD_TASKS;

    #[test]
    fn a_task_is_a_catalogue_entry_with_at_most_a_suffix_in_its_own_name() {
        for ours in [r"\Adobe Acrobat Update Task", r"\adobe acrobat update task", r"\AdobeGCInvoker-1.0-MicrosoftAccount-me@example.com", r"\CCleanerSkipUAC - O'Brien", r"\OneDrive Standalone Update Task-S-1-5-21-1-2-3-1001", r"\DropboxUpdateTaskMachineCore{0A1B}"] {
            assert!(task_matches(ours, UPD_TASKS), "{ours}");
        }
        for planted in [r"\Adobe", r"\Microsoft\x", r"\CCleaner Update\..\..\Microsoft\Windows\Defrag\ScheduledDefrag", r"\CCleaner Update\x", "\\CCleaner Update\"x", "\\CCleaner Update\nx", r"\CCleaner Update|x", r"\CCleaner Update*", ""] {
            assert!(!task_matches(planted, UPD_TASKS), "{planted:?}");
        }
        assert!(!task_matches(&format!(r"\CCleaner Update{}", "x".repeat(600)), UPD_TASKS));
        // a name that is cut inside a character of several bytes is no match, and no panic
        assert!(!task_matches("\\Adobe Acrobat Update Tas\u{2019}", UPD_TASKS));
    }

    #[test]
    fn an_exclusion_is_a_plain_full_path_to_a_folder_of_the_catalogue() {
        for ours in [r"C:\Users\me\.cargo\registry", r"C:\Users\me\.cargo", "c:\\users\\Jos\u{e9}\\AppData\\Local\\npm-cache",r"D:\Users\O'Brien\AppData\Local\pip\cache", r"C:\Program Files\Epic Games", r"E:\SteamLibrary\steamapps\common", r"C:\Users\me\.NuGet\Packages"] {
            assert!(exclusion_path(ours), "{ours}");
        }
        for planted in [
            r"C:\", r"C:\Users\me", r"C:\Windows\System32", r"\\server\share\.cargo", r"\.cargo", r".cargo", r"CC:\x\.cargo",
            r"C:\Users\*\.cargo", r"C:\Users\?\.cargo", r"%USERPROFILE%\.cargo", r"C:\%SystemDrive%\.cargo", r"C:\Users\..\.cargo",
            r"C:\Users\\.cargo", r"C:\Users\me \.cargo", "C:\\Users\\me\n\\.cargo", r"C:\Users\me:stream\.cargo", r"C:/Users/me/.cargo",
            "C:\\Users\\\"\\.cargo", r"C:\Users\me\.cargo\", r"C:\Users\me\.cargo\bin", r"C:\Users\me\x.cargo2",
        ] {
            assert!(!exclusion_path(planted), "{planted:?}");
        }
        assert!(!exclusion_path(&format!(r"C:\{}\.cargo", "x".repeat(600))));
    }

    #[test]
    fn only_the_process_names_of_older_versions_are_taken_back() {
        assert!(exclusion_process("cargo.exe") && exclusion_process("RUSTC.EXE"));
        assert!(!exclusion_process("powershell.exe") && !exclusion_process(r"C:\x\cargo.exe") && !exclusion_process(""));
    }
}
