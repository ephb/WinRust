//! This installer's own exe, taken through a handle instead of by its path.
//!
//! The installer is normally started from a folder its user can write (Downloads, a Scoop folder). A running exe
//! cannot be overwritten, but it can be renamed, and another file can then take its name: a copy by path made later
//! (into Program Files, where it becomes the installed `WinRust.exe`) would copy that other file. So the file is first
//! opened in a way that forbids renaming and writing for as long as the handle lives, then it is checked that the
//! running program still is that very file, and only then is it copied, from the handle, to a folder only
//! administrators can write. Also a test target (std, windows-sys and `secure::random_hex` only).
use std::{
    env, fs,
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// Where Windows says this process's image is now. Unlike `env::current_exe` (the path the program was loaded from)
/// this follows a rename of the file.
fn image_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, QueryFullProcessImageNameW};
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(GetCurrentProcess(), 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

fn same_file_name(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

fn moved(p: &Path) -> String {
    format!("{}: this installer's file was renamed or replaced while it runs; start it again", p.display())
}

/// The own exe, open for reading with only reading shared: until the handle is closed nobody renames, deletes or
/// writes the file. An error when the running program is no longer the file at the path it was started from.
pub(crate) fn open_locked() -> Result<fs::File, String> {
    let loaded = env::current_exe().map_err(|e| e.to_string())?;
    let now = image_path().ok_or_else(|| moved(&loaded))?;
    // both through the file system's own spelling: a start through a junction or a short name is still the same file
    let real = |p: &Path| p.canonicalize().map_err(|e| format!("{}: {e}", p.display()));
    if !same_file_name(&real(&loaded)?, &real(&now)?) {
        return Err(moved(&loaded));
    }
    let f = fs::OpenOptions::new().read(true).share_mode(1).open(&now).map_err(|e| format!("{}: {e}", now.display()))?; // 1 = FILE_SHARE_READ
    // From here on the file at `now` is the one behind the handle and cannot change its name. If the program's image
    // has been moved away in the meantime, what was opened is something else that took the name.
    if !image_path().is_some_and(|after| same_file_name(&after, &now)) || !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(moved(&loaded));
    }
    Ok(f)
}

/// A copy of the own exe in `dir` (a folder only administrators can write), deleted when dropped.
pub(crate) struct Staged(PathBuf);

impl Staged {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The prefix and suffix of the staged copies, for `sweep` to find one that a killed run left behind.
pub(crate) const STAGED_NAME: (&str, &str) = ("self-", ".tmp");

pub(crate) fn stage(dir: &Path) -> Result<Staged, String> {
    let mut src = open_locked()?;
    let staged = Staged(dir.join(format!("{}{}{}", STAGED_NAME.0, winrust_common::secure::random_hex(), STAGED_NAME.1)));
    let err = |e: std::io::Error| format!("{}: {e}", staged.path().display());
    let mut dst = fs::OpenOptions::new().write(true).create_new(true).open(staged.path()).map_err(err)?;
    std::io::copy(&mut src, &mut dst).map_err(err)?;
    dst.flush().map_err(err)?;
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_exe_is_copied_from_a_handle_that_forbids_renaming_it() {
        let me = env::current_exe().unwrap();
        let dir = env::temp_dir().join(format!("winrust-own-image-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        {
            let held = open_locked().unwrap();
            assert_eq!(held.metadata().unwrap().len(), fs::metadata(&me).unwrap().len());
            let aside = me.with_extension("moved-by-test");
            let renamed = fs::rename(&me, &aside);
            if renamed.is_ok() {
                fs::rename(&aside, &me).unwrap();
            }
            assert!(renamed.is_err(), "while the handle is open the exe cannot be moved away");
        }
        let staged = stage(&dir).unwrap();
        let copy = staged.path().to_path_buf();
        assert!(fs::read(&copy).unwrap() == fs::read(&me).unwrap());
        drop(staged);
        assert!(!copy.exists(), "the copy does not outlive its use");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_are_compared_whatever_the_case() {
        assert!(same_file_name(Path::new(r"C:\Users\A\WinRust.exe"), Path::new(r"c:\users\a\winrust.EXE")));
        assert!(!same_file_name(Path::new(r"C:\Users\A\WinRust.exe"), Path::new(r"C:\Users\A\WinRust.exe.old")));
    }
}
