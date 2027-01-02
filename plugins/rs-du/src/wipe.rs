//! Emptying and deleting folders through handles.
//!
//! The cleaner runs with administrator rights in places other accounts can write to (Temp folders, caches, crash
//! dumps). Looking at a path and then deleting by that path can be led elsewhere: the folder may be swapped for a
//! junction between the look and the delete. So every folder is opened through the handle of its parent without
//! following a link (`winrust_common::secure::Dir`), and what is judged and what is deleted is the same open entry.
use std::{ffi::OsStr, io, path::Path, time::{Duration, SystemTime}};
use winrust_common::secure::{self, Dir, Info};

/// How deep a tree is looked into; deeper counts as "new", and stays.
const MAX_DEPTH: usize = 64;

/// The folder `p` for work on what is in it. Elevated, no folder on the way from the drive's root may be a link;
/// a normal process crosses no boundary and opens the path as Windows resolves it.
pub(crate) fn open(p: &Path) -> io::Result<Dir> {
    if secure::elevated() { Dir::open_nolinks(p, false) } else { Dir::open_trusted(p) }
}

/// Now as a FILETIME: 100 ns units since 1601, as handles report their dates.
fn now() -> u64 {
    const TO_1970: u64 = 11_644_473_600;
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| (d.as_secs() + TO_1970) * 10_000_000 + u64::from(d.subsec_nanos()) / 100)
}

/// Written and created at least `age` before `now`; a date in the future counts as new.
pub(crate) fn aged(modified: u64, created: u64, now: u64, age: Duration) -> bool {
    [modified, created].into_iter().all(|t| t <= now && u128::from(now - t) >= age.as_nanos() / 100)
}

/// The entry `name` of `dir` was neither written nor created within `age` (a folder: nothing inside it either).
/// Whatever cannot be looked at counts as new.
fn old_entry(dir: &Dir, name: &OsStr, age: Duration, now: u64, depth: usize) -> bool {
    let Ok(i): io::Result<Info> = dir.info(name) else { return false };
    let own = aged(i.modified, i.created, now, age);
    if !own || i.is_link() || !i.is_dir() {
        return own;
    }
    if depth == 0 {
        return false;
    }
    // `dir` refuses a link, also one that took the folder's place after the look above
    let Ok(sub) = dir.dir(name, false) else { return false };
    let Ok(entries) = sub.entries() else { return false };
    entries.iter().all(|e| old_entry(&sub, &e.name, age, now, depth - 1))
}

/// Neither written nor created within `age` (a folder: nothing inside it either).
#[cfg(test)]
pub(crate) fn older(p: &Path, age: Duration) -> bool {
    let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else { return false };
    open(parent).is_ok_and(|d| old_entry(&d, name, age, now(), MAX_DEPTH))
}

/// Empties a folder. Entries touched within `min_age` stay: running programs and installers still need them.
/// Nothing outside the folder is deleted: a link in it is removed as the link it is, never followed.
pub(crate) fn wipe(p: &Path, min_age: Duration) {
    if let Ok(dir) = open(p) {
        wipe_in(&dir, min_age, now(), MAX_DEPTH);
    }
}

fn wipe_in(dir: &Dir, min_age: Duration, now: u64, depth: usize) {
    let Ok(entries) = dir.entries() else { return };
    for e in entries {
        if !min_age.is_zero() && !old_entry(dir, &e.name, min_age, now, MAX_DEPTH) {
            // it, or something in it, is new: it stays, even if empty now
            if e.is_dir() && !e.is_link() && depth > 0 && let Ok(sub) = dir.dir(&e.name, false) {
                wipe_in(&sub, min_age, now, depth - 1);
            }
            continue;
        }
        let _ = dir.remove_tree(&e.name); // locked/in-use: skipped
    }
}

/// Deletes the file or folder at `p` with everything in it, never crossing a link.
pub(crate) fn remove(p: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else { return Err(io::ErrorKind::InvalidInput.into()) };
    open(parent)?.remove_tree(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn age_is_counted_from_both_dates_and_never_from_the_future() {
        let (hour, day) = (36_000_000_000u64, Duration::from_secs(86400));
        let now = 1_000 * hour;
        assert!(aged(now - 48 * hour, now - 72 * hour, now, day));
        assert!(!aged(now - 48 * hour, now - hour, now, day), "created an hour ago");
        assert!(!aged(now - hour, now - 48 * hour, now, day), "written an hour ago");
        assert!(!aged(now + hour, now - 48 * hour, now, day), "a date in the future is not old");
        assert!(aged(now, now, now, Duration::ZERO));
    }

    #[test]
    fn a_junction_is_removed_as_itself_and_what_it_points_to_stays() {
        let d = std::env::temp_dir().join(format!("rs-du-test-wipe-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("victim/sub")).unwrap();
        fs::write(d.join("victim/sub/keep.txt"), b"keep").unwrap();
        fs::create_dir_all(d.join("temp/real")).unwrap();
        fs::write(d.join("temp/real/junk"), b"junk").unwrap();
        let link = d.join("temp").join("link");
        let made = std::process::Command::new(winrust_common::launch::system_program("cmd")).args(["/c", "mklink", "/J"]).arg(&link).arg(d.join("victim")).output().unwrap();
        assert!(made.status.success());
        // by age: the fresh junction is not gone into; at once: it goes, its target does not
        wipe(&d.join("temp"), Duration::from_secs(3600));
        assert!(link.symlink_metadata().is_ok() && d.join("victim/sub/keep.txt").is_file());
        wipe(&d.join("temp"), Duration::ZERO);
        assert_eq!(fs::read_dir(d.join("temp")).unwrap().count(), 0);
        assert!(d.join("victim/sub/keep.txt").is_file(), "nothing behind the junction was touched");
        // the same for deleting a whole folder that holds a junction
        fs::create_dir_all(d.join("tree")).unwrap();
        let link = d.join("tree").join("link");
        assert!(std::process::Command::new(winrust_common::launch::system_program("cmd")).args(["/c", "mklink", "/J"]).arg(&link).arg(d.join("victim")).output().unwrap().status.success());
        remove(&d.join("tree")).unwrap();
        assert!(!d.join("tree").exists() && d.join("victim/sub/keep.txt").is_file());
        fs::remove_dir_all(&d).unwrap();
    }
}
