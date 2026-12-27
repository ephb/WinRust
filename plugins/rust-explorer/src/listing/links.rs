//! Where a link in a listed folder leads, found out without going there. Windows follows a link to a server like any
//! other, and offers that server the user's sign-in on the way: a folder someone else prepared must not get that for
//! being shown. So each step of the way is read from the link itself (which opens only the link), and the target is
//! asked for its size and date only when every step stays on this computer's own drives.
use std::{ffi::OsString, fs::Metadata, path::{Component, Path, PathBuf, Prefix}};

/// What one name on the way is.
pub(super) enum Step {
    /// A file or a folder of its own.
    Plain,
    /// A link, with the target written in it.
    Link(PathBuf),
    /// Not there, or a kind of link that does not say where it leads.
    Unknown,
}

/// Links followed before giving up: a link may lead to another, and two may lead to each other.
const HOPS: u32 = 32;

/// The root (`C:\`) of a path with a drive letter, and what follows it.
fn drive_root(p: &Path) -> Option<(PathBuf, Vec<OsString>)> {
    let mut parts = p.components();
    let (Some(Component::Prefix(pre)), Some(Component::RootDir)) = (parts.next(), parts.next()) else { return None };
    let (Prefix::Disk(d) | Prefix::VerbatimDisk(d)) = pre.kind() else { return None };
    Some((PathBuf::from(format!(r"{}:\", d as char)), parts.map(|c| c.as_os_str().to_os_string()).collect()))
}

/// The file or folder the entry `name` of `dir` stands for, when the way there never leaves the drives `local` allows.
/// `dir` itself is taken as it is: it was just read. None: show the entry's own data.
pub(super) fn settle(dir: &Path, name: &OsString, local: impl Fn(&Path) -> bool, step: impl Fn(&Path) -> Step) -> Option<PathBuf> {
    let (root, _) = drive_root(dir)?;
    if !local(&root) { return None; }
    let (mut at, mut todo, mut hops) = (dir.to_path_buf(), vec![name.clone()], 0);
    while let Some(part) = todo.pop() {
        if part == ".." { if !at.pop() { return None; } continue; }
        if part == "." { continue; }
        at.push(&part);
        match step(&at) {
            Step::Plain => {}
            Step::Unknown => return None,
            Step::Link(to) => {
                hops += 1;
                if hops > HOPS { return None; }
                at.pop();
                if matches!(to.components().next(), Some(Component::Prefix(_) | Component::RootDir)) {
                    // from a root: `\x` is the root of the link's drive. Every folder on the way could be a link too,
                    // so the way starts again; a server, a volume by its number or `C:x` has no such root to start at
                    let (root, rest) = drive_root(&at.join(to))?;
                    if !local(&root) { return None; }
                    at = root;
                    todo.extend(rest.into_iter().rev());
                } else {
                    todo.extend(to.components().rev().map(|c| c.as_os_str().to_os_string())); // next to the link
                }
            }
        }
    }
    Some(at)
}

/// A fixed, removable or optical drive, or a RAM disk: not a mapped network drive, not one that is not there.
fn local_drive(root: &Path) -> bool {
    let wide: Vec<u16> = root.to_string_lossy().encode_utf16().chain([0]).collect();
    matches!(unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 5 | 6)
}

fn step_on_disk(p: &Path) -> Step {
    use std::os::windows::fs::MetadataExt;
    match crate::exact::symlink_metadata(p) {
        Ok(m) if m.is_symlink() => std::fs::read_link(crate::exact::exact(p)).map_or(Step::Unknown, Step::Link),
        // marked as leading elsewhere, yet not a link that says where: its own data
        Ok(m) if m.file_attributes() & 0x400 != 0 && m.is_dir() => Step::Unknown,
        Ok(_) => Step::Plain,
        Err(_) => Step::Unknown,
    }
}

/// The size and date to show for the link `name` in the listed folder `dir`: its target's, when that is on this
/// computer. The target is asked by the path worked out here, without following anything: where Windows would go by
/// itself is never tried.
pub(super) fn target_metadata(dir: &Path, name: &OsString) -> Option<Metadata> {
    crate::exact::symlink_metadata(settle(dir, name, local_drive, step_on_disk)?).ok()
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
