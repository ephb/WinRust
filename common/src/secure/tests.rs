use super::*;
use std::path::PathBuf;

/// A new empty folder under %TEMP%, by its real path (no link on the way, whatever %TEMP% is).
pub(super) fn scratch(tag: &str) -> PathBuf {
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let dir = base.join(format!("winrust-secure-{tag}-{}", std::process::id()));
    let _ = remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Makes `link` a junction to `target`, as any user can.
pub(super) fn junction(link: &Path, target: &Path) {
    let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let ok = std::process::Command::new(crate::launch::system_program("cmd"))
        .args(["/C", "mklink", "/J", &plain(link), &plain(target)])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "mklink /J {} {}", link.display(), target.display());
}

fn refused<T: std::fmt::Debug>(r: io::Result<T>) -> bool {
    r.is_err_and(|e| is_link_refusal(&e))
}

#[test]
fn files_are_written_read_and_removed() {
    let d = scratch("plain");
    let f = d.join("sub").join("deeper").join("a.txt");
    write(&f, b"one").unwrap();
    assert_eq!(read(&f, 100).unwrap(), b"one");
    write(&f, b"two!").unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"two!");
    assert_eq!(read(&f, 3).unwrap_err().kind(), io::ErrorKind::InvalidData, "longer than allowed");
    assert_eq!(write_new(&f, b"x").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    write_new(&d.join("new.txt"), b"n").unwrap();
    // no temporary file is left behind
    let names: Vec<_> = Dir::open_nolinks(f.parent().unwrap(), false).unwrap().entries().unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["a.txt"]);
    remove_file(&f).unwrap();
    assert_eq!(remove_file(&f).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(read(&d.join("none").join("x"), 9).unwrap_err().kind(), io::ErrorKind::NotFound);
    for bad in [Path::new("relative.txt"), Path::new(r"C:\a\..\b.txt"), Path::new(r"C:\a\b.txt:stream")] {
        assert_eq!(write(bad, b"x").unwrap_err().kind(), io::ErrorKind::InvalidInput, "{bad:?}");
    }
    remove_dir_all(&d).unwrap();
    assert!(!d.exists());
}

#[test]
fn a_log_grows_until_it_is_too_long() {
    let d = scratch("append");
    let f = d.join("logs").join("x.log");
    append(&f, b"first\n", 16).unwrap();
    append(&f, b"second\n", 16).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"first\nsecond\n");
    append(&f, b"long enough now\n", 16).unwrap();
    append(&f, b"anew\n", 16).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"anew\n");
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_junction_on_the_way_is_refused_not_followed() {
    let d = scratch("junction");
    let (real, link) = (d.join("real"), d.join("link"));
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("kept.txt"), "kept").unwrap();
    junction(&link, &real);
    assert!(link.join("kept.txt").is_file(), "the plain call goes through");

    assert!(refused(write(&link.join("new.txt"), b"x")));
    assert!(refused(write_new(&link.join("new.txt"), b"x")));
    assert!(refused(append(&link.join("kept.txt"), b"x", 100)));
    assert!(refused(read(&link.join("kept.txt"), 100)));
    assert!(refused(remove_file(&link.join("kept.txt"))));
    assert!(refused(create_dir_all(&link.join("sub"))));
    assert!(refused(Dir::open_nolinks(&link, false).map(drop)));
    let top = Dir::open_trusted(&d).unwrap();
    assert!(refused(top.dir("link", false).map(drop)));
    assert!(refused(top.descend(Path::new(r"link\sub"), true).map(drop)));
    assert!(top.info("link").unwrap().is_link());
    assert_eq!(std::fs::read_dir(&real).unwrap().count(), 1, "nothing was made behind the link");
    assert_eq!(std::fs::read_to_string(real.join("kept.txt")).unwrap(), "kept");

    // a link in the file's own place is replaced or removed as the link it is
    top.remove_file("link").unwrap_err(); // a folder link is not a file
    top.remove_tree("link").unwrap();
    assert!(!link.exists() && real.join("kept.txt").is_file());
    remove_dir_all(&d).unwrap();
}

#[test]
fn deleting_a_tree_never_crosses_a_link() {
    let d = scratch("tree");
    let (victim, tree) = (d.join("victim"), d.join("tree"));
    std::fs::create_dir_all(victim.join("inner")).unwrap();
    std::fs::write(victim.join("inner").join("keep.txt"), "keep").unwrap();
    std::fs::create_dir_all(tree.join("a").join("b")).unwrap();
    std::fs::write(tree.join("a").join("b").join("x.txt"), "x").unwrap();
    std::fs::write(tree.join("top.txt"), "t").unwrap();
    junction(&tree.join("a").join("out"), &victim);
    junction(&tree.join("out2"), &victim.join("inner"));
    remove_dir_all(&tree).unwrap();
    assert!(!tree.exists());
    assert_eq!(std::fs::read_to_string(victim.join("inner").join("keep.txt")).unwrap(), "keep");
    // the tree itself being a link: only the link goes
    junction(&tree, &victim);
    remove_dir_all(&tree).unwrap();
    assert!(!tree.exists() && victim.join("inner").join("keep.txt").is_file());
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_hard_link_is_not_written_through() {
    let d = scratch("hardlink");
    let (target, alias) = (d.join("target.txt"), d.join("alias.txt"));
    std::fs::write(&target, "precious").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let dir = Dir::open_nolinks(&d, false).unwrap();
    assert!(refused(dir.write_in_place("alias.txt", b"x")));
    assert!(refused(dir.append("alias.txt", b"x", 100)));
    assert!(refused(dir.read("alias.txt", 100)));
    assert_eq!(dir.remove_file_if("alias.txt", |i| i.links == 1).unwrap(), None);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
    // replacing takes the name away from the old file and leaves that file as it was
    dir.write("alias.txt", b"mine").unwrap();
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_file_link_is_refused_or_replaced() {
    let d = scratch("symlink");
    let (target, link) = (d.join("target.txt"), d.join("link.txt"));
    std::fs::write(&target, "precious").unwrap();
    if std::os::windows::fs::symlink_file(&target, &link).is_err() {
        let _ = remove_dir_all(&d);
        return; // making a symbolic link needs Developer Mode or a privilege
    }
    let dir = Dir::open_nolinks(&d, false).unwrap();
    assert!(refused(dir.write_in_place("link.txt", b"x")));
    assert!(refused(dir.append("link.txt", b"x", 100)));
    assert!(refused(dir.read("link.txt", 100)));
    assert_eq!(dir.write_new("link.txt", b"x").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
    dir.write("link.txt", b"mine").unwrap();
    assert!(!dir.info("link.txt").unwrap().is_link());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "precious");
    std::fs::remove_file(&link).unwrap();
    std::os::windows::fs::symlink_file(&target, &link).unwrap();
    dir.remove_file("link.txt").unwrap();
    assert!(target.is_file() && std::fs::symlink_metadata(&link).is_err());
    // a link that points nowhere is not followed to create its target either
    std::os::windows::fs::symlink_file(d.join("nowhere.txt"), &link).unwrap();
    assert!(refused(dir.append("link.txt", b"x", 100)));
    assert!(!d.join("nowhere.txt").exists());
    remove_dir_all(&d).unwrap();
}

#[test]
fn writing_in_place_keeps_the_file() {
    let d = scratch("inplace");
    let dir = Dir::open_nolinks(&d, false).unwrap();
    dir.write_in_place("s.txt", b"a long first text").unwrap();
    let before = dir.info("s.txt").unwrap();
    dir.write_in_place("s.txt", b"short").unwrap();
    let after = dir.info("s.txt").unwrap();
    assert_eq!(std::fs::read(d.join("s.txt")).unwrap(), b"short");
    assert_eq!((before.created, after.size), (after.created, 5), "the same file, cut to the new length");
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_directory_is_listed_and_emptied_by_rule() {
    let d = scratch("list");
    let dir = Dir::open_nolinks(&d, false).unwrap();
    assert!(dir.entries().unwrap().is_empty());
    for i in 0..300 {
        dir.write_new(format!("file with a longer name number {i}.txt"), b"abc").unwrap();
    }
    dir.dir("sub", true).unwrap().write_new("in.txt", b"1").unwrap();
    let entries = dir.entries().unwrap();
    assert_eq!(entries.len(), 301);
    assert_eq!(entries.iter().filter(|e| e.is_dir()).count(), 1);
    assert!(entries.iter().all(|e| !e.is_link() && (e.is_dir() || e.size == 3)));
    assert_eq!(dir.remove_file_if("file with a longer name number 0.txt", |_| false).unwrap(), None);
    assert_eq!(dir.remove_file_if("file with a longer name number 0.txt", |i| i.size == 3).unwrap().map(|i| i.size), Some(3));
    assert_eq!(dir.remove_file_if("sub", |_| true).unwrap_or(None), None, "a folder is not a file");
    assert!(dir.remove_empty_dir_if("sub", |_| true).is_err(), "not empty");
    dir.dir("sub", false).unwrap().remove_file("in.txt").unwrap();
    assert!(!dir.remove_empty_dir_if("sub", |_| false).unwrap());
    assert!(dir.remove_empty_dir_if("sub", |_| true).unwrap());
    assert_eq!(dir.entries().unwrap().len(), 299);
    remove_dir_all(&d).unwrap();
}

#[test]
fn profile_helpers_do_the_plain_thing_for_a_normal_process() {
    let d = scratch("user");
    let f = d.join("a").join("b.txt");
    user_write(&f, b"1").unwrap();
    user_write_atomic(&f, b"22").unwrap();
    user_append(&f, b"3", 100).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"223");
    user_append(&f, b"4", 2).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"4");
    user_create_dir_all(&d.join("c").join("d")).unwrap();
    assert!(d.join("c").join("d").is_dir());
    user_remove_file(&f).unwrap();
    assert!(!f.exists());
    remove_dir_all(&d).unwrap();
}

#[test]
fn only_an_administrators_file_is_obeyed() {
    // what Windows installed belongs to TrustedInstaller or SYSTEM (most of it has a second name in WinSxS: refused)
    let sys = PathBuf::from(crate::launch::system32_dir());
    let etc = Dir::open_trusted(&sys.join(r"drivers\etc")).unwrap();
    let single = ["services", "protocol", "networks", "hosts", "lmhosts.sam"].into_iter().find(|f| etc.info(f).is_ok_and(|i| i.links == 1 && i.size > 16));
    if let Some(name) = single {
        let rel = Path::new(r"drivers\etc").join(name);
        assert!(admin_owned(&sys, &rel), "{name}");
        assert!(read_admin_owned(&sys, &rel, 1 << 20).is_some_and(|b| !b.is_empty()), "{name}");
        assert!(read_admin_owned(&sys, &rel, 16).is_none(), "longer than allowed");
    }
    assert!(!admin_owned(&sys, Path::new("no-such-winrust-file.txt")));
    if !elevated() {
        // what a normal user makes is theirs
        let d = scratch("owner");
        std::fs::write(d.join("profile.txt"), "game").unwrap();
        assert!(!admin_owned(&d, Path::new("profile.txt")));
        assert!(read_admin_owned(&d, Path::new("profile.txt"), 100).is_none());
        remove_dir_all(&d).unwrap();
    }
}
