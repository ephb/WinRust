//! rust-explorer: things inside a .zip as files on disk, for the clipboard, a drag and "open".

use super::*;

/// Things from an archive as real files in a temp folder: the clipboard, drag and "open with" need files on disk. One path per name.
pub(crate) fn materialize(arc: &Path, names: &[String]) -> Result<Vec<PathBuf>, String> {
    materialize_with(arc, names, |out| zipx::extract_some(arc, names, out))
}

fn materialize_with(arc: &Path, names: &[String], extract: impl FnOnce(&Path) -> Result<(), String>) -> Result<Vec<PathBuf>, String> {
    let out = temp_out().map_err(|e| format!("{}: {e}", env::temp_dir().display()))?;
    // files of a downloaded archive are opened from here: only where they keep its mark (`zone`)
    let r = zone::may_open_from(arc, &out).map_err(|e| format!("Zone.Identifier: {e}")).and_then(|()| extract(&out));
    if let Err(e) = r {
        let _ = fs::remove_dir_all(&out); // made just now, for this: nothing half unpacked stays
        return Err(e);
    }
    Ok(taken_out(&out, names))
}

/// The permissions of such a temp folder, as SDDL: this user, SYSTEM and administrators, nothing inherited from above.
/// For an elevated process the user's own account is no protection (the same account also runs unelevated programs):
/// administrators alone, and the folder is theirs.
fn private_sddl(elevated: bool, user_sid: Option<&str>) -> Option<String> {
    if elevated { return Some("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)".into()); }
    let sid = user_sid.filter(|s| s.starts_with("S-1-") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))?;
    Some(format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"))
}

/// Makes the folder `dir` with the permissions `sddl`. Fails when anything has that name already, a link too: what is
/// unpacked and then opened must land in a folder nobody else prepared.
fn create_private_dir(dir: &Path, sddl: &str) -> std::io::Result<()> {
    use windows_sys::Win32::{Foundation::LocalFree, Security::{Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES}, Storage::FileSystem::CreateDirectoryW};
    unsafe {
        let mut sd = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(w(sddl).as_ptr(), 1, &mut sd, ptr::null_mut()) == 0 { return Err(std::io::Error::last_os_error()); }
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let r = if CreateDirectoryW(w(&dir.to_string_lossy()).as_ptr(), &sa) != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
        LocalFree(sd);
        r
    }
}

/// A new, empty temp folder for things from an archive, under a name nobody can guess and with permissions of its own.
fn temp_out() -> std::io::Result<PathBuf> {
    use winrust_common::secure;
    let elevated = secure::elevated();
    let sddl = private_sddl(elevated, secure::user_sid().as_deref()).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::PermissionDenied))?;
    if elevated {
        // never into the user's own temp folder with these rights: Windows' temp folder, where only an administrator
        // can rename or replace what is on the way to ours
        let root = PathBuf::from(winrust_common::launch::windows_dir()).join("Temp");
        let out = root.join(format!("WinRust-zip-{}", secure::random_hex()));
        return create_private_dir(&out, &sddl).map(|()| out);
    }
    let root = env::temp_dir().join("WinRust-zip");
    fs::create_dir_all(&root)?;
    if !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory)); // a link in its place leads elsewhere
    }
    clean_up(&root);
    for _ in 0..8 {
        let out = root.join(secure::random_hex());
        match create_private_dir(&out, &sddl) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            r => return r.map(|()| out),
        }
    }
    Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
}

/// Folders of earlier days are cleaned up here.
fn clean_up(root: &Path) {
    for e in fs::read_dir(root).into_iter().flatten().flatten() {
        // a real folder only: a link is not ours and is not looked into
        if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) && e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > std::time::Duration::from_secs(86_400)) {
            // a folder somebody has worked in stays: those edits exist nowhere else
            let marker = e.path().with_extension("done");
            let since = fs::metadata(&marker).and_then(|m| m.modified())
                .or_else(|_| e.metadata().and_then(|m| m.created()).map(|t| t + std::time::Duration::from_secs(60)));
            if since.is_ok_and(|since| !changed_after(&e.path(), since)) {
                let _ = fs::remove_dir_all(e.path());
                let _ = fs::remove_file(marker);
            }
        }
    }
}

/// `names` are in the temp folder `out` now: one path for each.
pub(crate) fn taken_out(out: &Path, names: &[String]) -> Vec<PathBuf> {
    // newer than anything just taken out (an elevated window's folder is never cleaned up by age: no marker)
    if !winrust_common::secure::elevated() { let _ = fs::write(out.with_extension("done"), ""); }
    // where the extraction put them: a name Windows cannot store was changed on the way out
    names.iter().filter_map(|n| zipx::safe_path(out, n.rsplit('/').next().unwrap_or(n)).ok().flatten()).collect()
}

/// Much to take out of an archive: a job with its progress and Cancel does it, then opens the file or fills the clipboard.
/// False: not in an archive, or small enough to do at once.
pub(super) fn taken_by_job(h: HWND, paths: &[PathBuf], open: bool) -> bool {
    let Some((arc, names)) = zip_names(paths).filter(|(arc, names)| zipx::size_of(arc, names) > zipx::SYNC_MAX) else { return false };
    match temp_out() {
        Ok(out) => { jobs::take_out(h as isize, arc, names, out, open); }
        Err(e) => warn(h, &format!("{}: {e}", env::temp_dir().display())),
    }
    true
}

/// Copy / Cut of `paths`, things in an archive too.
pub(crate) fn copy_paths(h: HWND, paths: &[PathBuf], cut: bool) {
    if taken_by_job(h, paths, false) { return; }
    match real_paths(paths) {
        Ok(p) => if let Err(e) = sh::clip_set(h, &p, cut && !in_zip()) { warn(h, &e.message()) },
        Err(e) => warn(h, &e),
    }
}

/// Some file under `dir` was written after `since`.
pub(super) fn changed_after(dir: &Path, since: std::time::SystemTime) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|e| match e.metadata() {
        Ok(m) if m.is_dir() => changed_after(&e.path(), since),
        Ok(m) => m.modified().is_ok_and(|t| t > since),
        Err(_) => true,
    })
}

/// `paths` as files on disk: unchanged, or taken out of the archive they are in first.
pub(crate) fn real_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    match zip_names(paths) {
        Some((arc, names)) => materialize(&arc, &names),
        None => Ok(paths.to_vec()),
    }
}

/// `paths` as files on disk for a drag that has just begun. A drag cannot wait for a job, so much to take out of an
/// archive is taken out here, for as long as the mouse button is held: letting go of it, or Esc, stops the extraction
/// ("cancelled") and takes back what it made. It writes no more than the disk may take.
pub(crate) fn dragged_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON};
    let Some((arc, names)) = zip_names(paths) else { return Ok(paths.to_vec()) };
    if zipx::size_of(&arc, &names) <= zipx::SYNC_MAX { return materialize(&arc, &names); }
    let held = || unsafe { GetAsyncKeyState(VK_ESCAPE as i32) >= 0 && (GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0) };
    materialize_with(&arc, &names, |out| zipx::extract_some_with(&arc, &names, out, |_| {}, |_| held()))
}

/// Such a job is done: the file opens, or the files are on the clipboard.
pub(crate) fn taken(h: HWND, mut files: Vec<PathBuf>, open: bool) {
    if open { unsafe { activate(h, files.remove(0), false) } } else if let Err(e) = sh::clip_set(h, &files, false) { warn(h, &e.message()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temp_folder_is_for_this_user_or_for_administrators_alone() {
        assert_eq!(private_sddl(false, Some("S-1-5-21-1-2-3-1001")).as_deref(), Some("D:P(A;OICI;FA;;;S-1-5-21-1-2-3-1001)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
        assert_eq!(private_sddl(true, Some("S-1-5-21-1-2-3-1001")).as_deref(), Some("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
        // no account to name, or a text that is no SID: no folder rather than one with other permissions
        assert_eq!(private_sddl(false, None), None);
        assert_eq!(private_sddl(false, Some("S-1-5-21)(A;;FA;;;WD")), None);
    }

    #[test]
    fn each_temp_folder_is_new_and_never_one_that_was_there() {
        if winrust_common::secure::elevated() { return; } // an elevated test run would write to Windows' temp folder
        let (a, b) = (temp_out().unwrap(), temp_out().unwrap());
        assert!(a != b && a.is_dir() && b.is_dir());
        assert_eq!(fs::read_dir(&a).unwrap().count(), 0);
        let sddl = private_sddl(false, winrust_common::secure::user_sid().as_deref()).unwrap();
        assert_eq!(create_private_dir(&a, &sddl).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        fs::write(a.join("x"), "the user can write here").unwrap();
        for d in [a, b] { let _ = fs::remove_dir_all(d); }
    }
}
