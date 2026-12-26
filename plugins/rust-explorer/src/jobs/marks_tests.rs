//! What is unpacked from a downloaded 7z or TAR carries the archive's mark, and no more is written than allowed.
use super::*;
use std::{fs, os::windows::process::CommandExt, path::{Path, PathBuf}};

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rx-marks-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("src/sub")).unwrap();
    fs::write(d.join("src/run.exe"), "MZ").unwrap();
    fs::write(d.join("src/sub/read.txt"), "x").unwrap();
    d
}

fn mark(archive: &Path) {
    fs::write(format!("{}:Zone.Identifier", archive.display()), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
}

fn zone_of(p: PathBuf) -> Option<String> { crate::zone::of(&p).map(|z| z.text().to_string()) }

#[test]
fn files_from_a_marked_7z_are_marked() {
    let d = dir("7z");
    if !crate::zone::holds_marks(&d) { return; }
    let a = d.join("t.7z");
    sevenz_rust2::compress_to_path(d.join("src"), &a).unwrap();
    extract_one(&a, &d.join("plain")).unwrap();
    assert_eq!(zone_of(d.join("plain/run.exe")), None);
    assert_eq!(fs::read(d.join("plain/sub/read.txt")).unwrap(), b"x");
    mark(&a);
    extract_one(&a, &d.join("out")).unwrap();
    for f in ["out/run.exe", "out/sub/read.txt"] {
        assert_eq!(zone_of(d.join(f)).as_deref(), Some("[ZoneTransfer]\r\nZoneId=3\r\n"), "{f}");
    }
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn files_from_a_marked_tar_are_marked() {
    let d = dir("tar");
    if !crate::zone::holds_marks(&d) || tar_rar::stem(Path::new("t.tar")).is_none() { return; }
    let tar = PathBuf::from(winrust_common::launch::system32_dir()).join("tar.exe");
    if !std::process::Command::new(tar).creation_flags(0x0800_0000).current_dir(&d).args(["-cf", "t.tar", "src"]).output().is_ok_and(|o| o.status.success()) { return; }
    mark(&d.join("t.tar"));
    extract_one(&d.join("t.tar"), &d.join("out")).unwrap();
    for f in ["out/src/run.exe", "out/src/sub/read.txt"] {
        assert_eq!(zone_of(d.join(f)).as_deref(), Some("[ZoneTransfer]\r\nZoneId=3\r\n"), "{f}");
    }
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn a_7z_entry_is_a_new_file_never_one_that_is_there() {
    let d = dir("7z-new");
    let a = d.join("t.7z");
    sevenz_rust2::compress_to_path(d.join("src"), &a).unwrap();
    // someone's file under the entry's name: the unpacked one gets a free name beside it
    fs::create_dir_all(d.join("out")).unwrap();
    fs::write(d.join("out/run.exe"), "theirs").unwrap();
    extract_one(&a, &d.join("out")).unwrap();
    assert_eq!(fs::read(d.join("out/run.exe")).unwrap(), b"theirs");
    assert_eq!(fs::read(d.join("out/run (2).exe")).unwrap(), b"MZ");
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}
