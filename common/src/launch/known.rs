//! A system or profile folder by the name of the environment variable that usually holds it.
use super::{local_app_data_dir, program_data_dir, program_files_dir, program_files_x86_dir, roaming_app_data_dir, windows_dir};
use std::path::PathBuf;

/// The folder an environment variable of this name stands for (`ProgramFiles`, `ProgramFiles(x86)`, `ProgramData`,
/// `SystemRoot` / `windir`, `APPDATA`, `LOCALAPPDATA`), as Windows reports it and not as the environment of this
/// process says: for a table that looks a program up below several of them. None for any other name.
pub fn known_dir(var: &str) -> Option<PathBuf> {
    match var.to_ascii_lowercase().as_str() {
        "programfiles" => Some(PathBuf::from(program_files_dir())),
        "programfiles(x86)" => program_files_x86_dir().map(PathBuf::from),
        "programdata" => Some(PathBuf::from(program_data_dir())),
        "systemroot" | "windir" => Some(PathBuf::from(windows_dir())),
        "appdata" => roaming_app_data_dir(),
        "localappdata" => local_app_data_dir(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_folder_is_named_by_its_variable_and_nothing_else_is() {
        assert_eq!(known_dir("ProgramFiles"), Some(PathBuf::from(program_files_dir())));
        assert_eq!(known_dir("PROGRAMDATA"), Some(PathBuf::from(program_data_dir())));
        assert_eq!(known_dir("windir"), known_dir("SystemRoot"));
        assert_eq!(known_dir("LOCALAPPDATA"), local_app_data_dir());
        for other in ["TEMP", "PATH", "USERPROFILE", "ComSpec", "", "ProgramFiles "] {
            assert_eq!(known_dir(other), None, "{other}");
        }
    }
}