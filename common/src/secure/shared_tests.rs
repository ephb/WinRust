//! The repair of a machine-wide folder, run as a normal user: the owner is left alone, the tester gets an entry of
//! their own in every permission list, and "not an administrators'" is played by the hidden attribute.
use super::*;
use crate::secure::{elevated, remove_dir_all, tests::{junction, scratch}, user_sid};
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::{
    Security::{DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetSecurityDescriptorControl},
    Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW},
};

const SHARED: &[&str] = &["style.txt", "lang.txt"];

fn hide(p: &Path) {
    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    assert_ne!(unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_HIDDEN) }, 0);
}

fn run(parent: &Path) -> io::Result<()> {
    let me = format!("(A;OICI;FA;;;{})", user_sid().unwrap());
    let not_hidden = |h: &Handle| nt::info(h).is_ok_and(|i| i.attributes & FILE_ATTRIBUTE_HIDDEN == 0);
    // "closed to users" is played by the protected list: the tester's own entry is in every list here
    MachineDir { parent, name: "WinRust", users_read: true, user_writable: SHARED }.harden_with(&Rules { set_owner: false, trusted: &not_hidden, closed: &protected_handle, more: &me })
}

/// The permission list of `path` takes nothing from the folder above (SE_DACL_PROTECTED).
fn protected(path: &Path) -> bool {
    let dir = Dir::open_trusted(path.parent().unwrap()).unwrap();
    protected_handle(&nt::open(Some(&dir.h), &wide(path.file_name().unwrap()), nt::READ_CONTROL, nt::OPEN, 0, null()).unwrap().0)
}

fn protected_handle(h: &Handle) -> bool {
    let (mut buf, mut need, mut control, mut revision) = ([0u64; 128], 0u32, 0u16, 0u32);
    unsafe {
        assert_ne!(GetKernelObjectSecurity(h.0, DACL_SECURITY_INFORMATION, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut need), 0);
        assert_ne!(GetSecurityDescriptorControl(buf.as_mut_ptr().cast(), &mut control, &mut revision), 0);
    }
    control & 0x1000 != 0
}

#[test]
fn a_new_folder_is_made_with_its_shared_files() {
    let d = scratch("machine-new");
    run(&d).unwrap();
    let dir = d.join("WinRust");
    assert!(dir.is_dir() && protected(&dir));
    for f in SHARED {
        assert_eq!(std::fs::read(dir.join(f)).unwrap(), b"", "{f}");
        assert!(protected(&dir.join(f)), "{f}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), SHARED.len());
    remove_dir_all(&d).unwrap();
}

#[test]
fn an_administrators_folder_is_kept_and_cleaned() {
    let d = scratch("machine-keep");
    let (dir, victim) = (d.join("WinRust"), d.join("victim"));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("keep.txt"), "keep").unwrap();
    std::fs::write(dir.join("style.txt"), "glass").unwrap();
    std::fs::write(dir.join("update-state.txt"), "checked=1").unwrap();
    std::fs::write(dir.join("sub").join("deep.txt"), "deep").unwrap();
    // what somebody else put there: a link out of the folder, a second name for a file elsewhere, their own files
    junction(&dir.join("out"), &victim);
    junction(&dir.join("sub").join("out"), &victim);
    std::fs::hard_link(victim.join("keep.txt"), dir.join("profile.txt")).unwrap();
    std::fs::write(dir.join("autopurge.txt"), "").unwrap();
    hide(&dir.join("autopurge.txt"));
    std::fs::create_dir_all(dir.join("theirs")).unwrap();
    std::fs::write(dir.join("theirs").join("x.txt"), "x").unwrap();
    hide(&dir.join("theirs"));
    std::fs::write(dir.join("lang.txt"), "uk").unwrap();
    hide(&dir.join("lang.txt")); // a shared file is the users' anyway: kept whoever owns it
    assert!(!protected(&dir));

    run(&d).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["lang.txt", "style.txt", "sub", "update-state.txt"]);
    assert_eq!(std::fs::read_to_string(dir.join("style.txt")).unwrap(), "glass");
    assert_eq!(std::fs::read_to_string(dir.join("lang.txt")).unwrap(), "uk");
    assert_eq!(std::fs::read_to_string(dir.join("update-state.txt")).unwrap(), "checked=1");
    assert_eq!(std::fs::read_dir(dir.join("sub")).unwrap().count(), 1, "the link in the subfolder went");
    assert_eq!(std::fs::read_to_string(victim.join("keep.txt")).unwrap(), "keep", "nothing behind a link was touched");
    for p in [dir.clone(), dir.join("style.txt"), dir.join("update-state.txt"), dir.join("sub"), dir.join("sub").join("deep.txt")] {
        assert!(protected(&p), "{}", p.display());
    }
    run(&d).unwrap(); // and again: nothing left to do, nothing lost
    assert_eq!(std::fs::read_to_string(dir.join("style.txt")).unwrap(), "glass");
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_folder_somebody_else_made_is_replaced() {
    let d = scratch("machine-replace");
    let (dir, victim) = (d.join("WinRust"), d.join("victim"));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("keep.txt"), "keep").unwrap();
    std::fs::write(dir.join("style.txt"), "glass").unwrap();
    std::fs::write(dir.join("update-state.txt"), "latest=v9.9.9").unwrap();
    std::fs::write(dir.join("sub").join("deep.txt"), "deep").unwrap();
    junction(&dir.join("out"), &victim);
    std::fs::hard_link(victim.join("keep.txt"), dir.join("lang.txt")).unwrap(); // a shared name aimed at another file
    hide(&dir);

    run(&d).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["lang.txt", "style.txt"], "only the shared settings came along");
    assert_eq!(std::fs::read_to_string(dir.join("style.txt")).unwrap(), "glass");
    assert_eq!(std::fs::read_to_string(dir.join("lang.txt")).unwrap(), "", "the hard link was not read");
    assert_eq!(std::fs::read_to_string(victim.join("keep.txt")).unwrap(), "keep");
    assert!(protected(&dir) && protected(&dir.join("style.txt")));
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "no leftover beside the folder and the victim");
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_link_in_the_folders_place_is_removed() {
    let d = scratch("machine-link");
    let victim = d.join("victim");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("style.txt"), "theirs").unwrap();
    junction(&d.join("WinRust"), &victim);
    run(&d).unwrap();
    assert!(!Dir::open_trusted(&d).unwrap().info("WinRust").unwrap().is_link());
    assert_eq!(std::fs::read_to_string(d.join("WinRust").join("style.txt")).unwrap(), "");
    assert_eq!(std::fs::read_to_string(victim.join("style.txt")).unwrap(), "theirs");
    assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 1);
    // a file under that name goes the same way
    remove_dir_all(&d.join("WinRust")).unwrap();
    std::fs::write(d.join("WinRust"), "not a folder").unwrap();
    run(&d).unwrap();
    assert!(d.join("WinRust").join("lang.txt").is_file());
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_shared_file_somebody_holds_or_links_does_not_stop_the_repair() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = scratch("machine-held");
    let (dir, elsewhere) = (d.join("WinRust"), d.join("elsewhere"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(dir.join("style.txt"), "glass").unwrap();
    std::fs::write(dir.join("lang.txt"), "uk").unwrap();
    std::fs::write(dir.join("update-state.txt"), "checked=1").unwrap();
    // one shared file held open with nothing shared, the other given a second name outside the folder
    let held = std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(dir.join("style.txt")).unwrap();
    std::fs::hard_link(dir.join("lang.txt"), elsewhere.join("lang-alias.txt")).unwrap();
    run(&d).unwrap();
    assert!(protected(&dir) && protected(&dir.join("update-state.txt")), "the rest was done");
    assert!(!protected(&dir.join("style.txt")), "the held file was left as it was");
    assert_eq!(std::fs::read(dir.join("lang.txt")).unwrap(), b"", "the linked file gave way to a new one");
    assert_eq!(std::fs::read(elsewhere.join("lang-alias.txt")).unwrap(), b"uk", "and was not touched under its other name");
    assert!(protected(&dir.join("lang.txt")));
    // held and linked at once: neither settled nor removable, and still no reason to fail
    std::fs::hard_link(dir.join("style.txt"), elsewhere.join("style-alias.txt")).unwrap();
    run(&d).unwrap();
    assert!(!protected(&dir.join("style.txt")));
    let open = Dir::open_trusted(&dir).unwrap();
    assert!(crate::secure::is_link_refusal(&open.write_in_place("style.txt", b"x").unwrap_err()) || nt::busy(&open.write_in_place("style.txt", b"x").unwrap_err()), "a writer still checks the file itself");
    drop(held);
    run(&d).unwrap();
    assert!(protected(&dir.join("style.txt")), "settled once it is let go: a new file, the linked one is gone");
    assert_eq!(std::fs::read(dir.join("style.txt")).unwrap(), b"");
    assert_eq!(std::fs::read(elsewhere.join("style-alias.txt")).unwrap(), b"glass");
    remove_dir_all(&d).unwrap();
}

#[test]
fn an_entry_that_cannot_be_dealt_with_fails_the_repair_only_after_the_rest_was_done() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = scratch("machine-stuck");
    let dir = d.join("WinRust");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a-theirs.txt"), "x").unwrap();
    hide(&dir.join("a-theirs.txt")); // not an administrators' file: it has to go, and cannot while it is held
    std::fs::write(dir.join("z-ours.txt"), "kept").unwrap();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub").join("keep.txt"), "kept").unwrap();
    std::fs::write(dir.join("sub").join("theirs.txt"), "x").unwrap();
    hide(&dir.join("sub").join("theirs.txt"));
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.join("a-theirs.txt")).unwrap();
    let held_below = std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.join("sub").join("theirs.txt")).unwrap();
    assert!(run(&d).is_err());
    assert_eq!(std::fs::read(dir.join("sub").join("keep.txt")).unwrap(), b"kept", "a folder is not thrown away for one entry in it");
    assert!(protected(&dir.join("sub").join("keep.txt")));
    drop(held_below);
    assert!(protected(&dir) && protected(&dir.join("z-ours.txt")), "the entries after it were gone through");
    assert!(dir.join("style.txt").is_file() && dir.join("lang.txt").is_file(), "and the shared files made");
    // an administrators' file that is merely held open is no reason to fail: it is as the repair leaves it already
    drop(held);
    run(&d).unwrap();
    assert!(!dir.join("a-theirs.txt").exists() && !dir.join("sub").join("theirs.txt").exists() && dir.join("sub").join("keep.txt").is_file());
    let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.join("z-ours.txt")).unwrap();
    run(&d).unwrap();
    drop(_held);
    remove_dir_all(&d).unwrap();
}

#[test]
fn hardening_needs_an_administrator() {
    if elevated() {
        return;
    }
    let d = scratch("machine-user");
    let m = MachineDir { parent: &d, name: "WinRust", users_read: true, user_writable: SHARED };
    assert_eq!(m.harden().unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(!m.path().exists() && !m.trusted());
    std::fs::create_dir_all(m.path()).unwrap();
    assert!(!m.trusted(), "a folder a normal user made");
    let bad = MachineDir { parent: &d, name: r"a\b", users_read: true, user_writable: SHARED };
    assert!(!bad.trusted());
    remove_dir_all(&d).unwrap();
}
