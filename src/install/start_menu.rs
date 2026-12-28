//! The installer's shortcuts below `%ProgramData%`: the all-users Start menu and its own `plugin-launcher` folder.
//! Made, read and removed through the folder's handle (`links.rs`), never by a script and never by plain path.
use crate::*;

/// Start Menu shortcut: search and the bar's Start panel list Start Menu shortcuts only.
pub(crate) fn start_lnk(name: &str) -> PathBuf {
    program_data().join(format!(r"Microsoft\Windows\Start Menu\Programs\{name}.lnk"))
}

/// The folder of `lnk` (a shortcut the installer keeps below `%ProgramData%`: the all-users Start menu, or its own
/// `plugin-launcher` folder), opened from `%ProgramData%` down with no link crossed on the way, and the file's name.
fn lnk_place(lnk: &Path) -> Result<(winrust_common::secure::Dir, String), String> {
    let at = || lnk.display().to_string();
    let name = lnk.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(at)?;
    let rel = lnk.parent().and_then(|p| p.strip_prefix(program_data()).ok()).ok_or_else(at)?;
    let dir = winrust_common::secure::Dir::open_trusted(&program_data()).and_then(|d| d.descend(rel, false)).map_err(|e| format!("{}: {e}", lnk.display()))?;
    Ok((dir, name))
}

/// Writes the shortcut `lnk` to `target`. The shell makes it in memory and the file is written through its folder's
/// handle (`links.rs`): no PowerShell is started for it, and a link under the shortcut's name is replaced, not followed.
pub(crate) fn shortcut(lnk: &Path, target: &Path, args: &str) -> Result<(), String> {
    let (dir, name) = lnk_place(lnk)?;
    super::links::write(&dir, &name, target, args)
}

/// Takes the Start Menu shortcut `name` away; one that is not there is gone already. Through the folder's handle: a
/// link under that name is removed as the link it is.
pub(crate) fn remove_start_lnk(name: &str) {
    let lnk = start_lnk(name);
    match lnk_place(&lnk).and_then(|(dir, file)| dir.remove_file(file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(format!("{}: {e}", lnk.display())) })) {
        Ok(()) => {}
        Err(e) => log(&format!("shortcut not removed: {e}")),
    }
}

/// The wintools shortcuts (`links::sync_named`) in the all-users Start menu.
pub(crate) fn start_links_sync(names: &[&str], preferred: &str, target: &Path, args: &str, icon: i32, remove: bool) -> Result<(), String> {
    let (dir, preferred) = lnk_place(&start_lnk(preferred))?;
    let names: Vec<String> = names.iter().map(|n| format!("{n}.lnk")).collect();
    super::links::sync_named(&dir, &names, &preferred, target, args, icon, remove)
}
