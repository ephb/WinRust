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
    io::{Read, Write},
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

/// Starts this program again with `args`, with this process's own rights, and does not wait for it. The file is held
/// through `open_locked` from before the start until the new process exists, and what is started is the file behind
/// that handle: by the path the program was loaded from, another file that took its name meanwhile would be started
/// instead (the folder is the user's), elevated and with no question asked. The child's environment is put right
/// first (`launch::clean_env`).
pub(crate) fn start(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let held = open_locked()?;
    let now = image_path().ok_or("this installer's file cannot be named")?;
    let mut cmd = std::process::Command::new(&now);
    winrust_common::launch::clean_env(&mut cmd).args(args).creation_flags(0x0800_0000);
    let started = cmd.spawn().map(|_| ()).map_err(|e| format!("{}: {e}", now.display()));
    drop(held); // not before the new process has its image
    started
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

/// Staged copies that a killed run left in `dir`: a copy in use is younger than this.
pub(crate) fn sweep_staged(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > std::time::Duration::from_secs(3600));
        if old && name.starts_with(STAGED_NAME.0) && name.ends_with(STAGED_NAME.1) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Reads until `buf` is full or the file ends.
fn fill(f: &mut fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// Whether `dst` (the installed copy, in a folder only administrators can write) already holds the bytes of the own
/// exe, read through the locked handle. The installer asks this after every install: without it each time would
/// write a whole copy of itself just to find that nothing has to change. A `dst` that is missing or unreadable is
/// "not the same"; an own exe that cannot be read is an error.
pub(crate) fn same_as(dst: &Path) -> Result<bool, String> {
    let mut own = open_locked()?;
    let Ok(mut other) = fs::File::open(dst) else { return Ok(false) };
    let len = |f: &fs::File| f.metadata().ok().filter(|m| m.is_file()).map(|m| m.len());
    if len(&other).is_none() || len(&own) != len(&other) {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0u8; 65_536], vec![0u8; 65_536]);
    loop {
        let n = fill(&mut own, &mut a).map_err(|e| e.to_string())?;
        let Ok(m) = fill(&mut other, &mut b) else { return Ok(false) };
        if n != m || a[..n] != b[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

pub(crate) fn stage(dir: &Path) -> Result<Staged, String> {
    sweep_staged(dir);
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
        assert_eq!(same_as(&copy), Ok(true), "an installed copy with the same bytes needs no new one");
        let other = dir.join("other.exe");
        let mut bytes = fs::read(&me).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&other, &bytes).unwrap();
        assert_eq!(same_as(&other), Ok(false), "same length, one byte differs");
        fs::write(&other, b"short").unwrap();
        assert_eq!(same_as(&other), Ok(false));
        assert_eq!(same_as(&dir.join("missing.exe")), Ok(false));
        assert_eq!(same_as(&dir), Ok(false), "a folder is not a copy");
        drop(staged);
        assert!(!copy.exists(), "the copy does not outlive its use");
        // a copy a killed run left is found by its name and age; a young one may be in use
        let left = dir.join(format!("{}left{}", STAGED_NAME.0, STAGED_NAME.1));
        fs::write(&left, b"x").unwrap();
        sweep_staged(&dir);
        assert!(left.exists() && other.exists());
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        for f in [&left, &other] {
            fs::OpenOptions::new().write(true).open(f).unwrap().set_modified(long_ago).unwrap();
        }
        sweep_staged(&dir);
        assert!(!left.exists() && other.exists(), "only staged copies go");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_are_compared_whatever_the_case() {
        assert!(same_file_name(Path::new(r"C:\Users\A\WinRust.exe"), Path::new(r"c:\users\a\winrust.EXE")));
        assert!(!same_file_name(Path::new(r"C:\Users\A\WinRust.exe"), Path::new(r"C:\Users\A\WinRust.exe.old")));
    }
}
