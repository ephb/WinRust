//! Ctrl+Z after a copy only removes what is still the copy.
use super::copy::{copy_now, still_the_copy};
use super::*;
use std::{fs, path::PathBuf};

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rx-stillcopy-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("src/proj/sub")).unwrap();
    fs::create_dir_all(d.join("to")).unwrap();
    fs::write(d.join("src/proj/a.txt"), "a").unwrap();
    fs::write(d.join("src/proj/sub/b.txt"), "b").unwrap();
    fs::write(d.join("src/one.txt"), "one").unwrap();
    d
}

#[test]
fn a_fresh_copy_is_the_copy_and_a_changed_one_is_not() {
    let d = dir("fresh");
    copy_now(&[d.join("src/proj"), d.join("src/one.txt")], &d.join("to"), false, &Progress::new(String::new())).unwrap();
    assert!(still_the_copy(&d.join("src/proj"), &d.join("to/proj")));
    assert!(still_the_copy(&d.join("src/one.txt"), &d.join("to/one.txt")));
    // the user went on working in the copy
    fs::write(d.join("to/proj/sub/new.txt"), "work").unwrap();
    assert!(!still_the_copy(&d.join("src/proj"), &d.join("to/proj")), "a file was added");
    fs::remove_file(d.join("to/proj/sub/new.txt")).unwrap();
    fs::write(d.join("to/proj/a.txt"), "edited since").unwrap();
    assert!(!still_the_copy(&d.join("src/proj"), &d.join("to/proj")), "a file was edited");
    // another file took the name, a folder took a file's place, the source is gone
    fs::write(d.join("to/one.txt"), "someone else's").unwrap();
    assert!(!still_the_copy(&d.join("src/one.txt"), &d.join("to/one.txt")));
    assert!(!still_the_copy(&d.join("src/one.txt"), &d.join("to/proj")));
    assert!(!still_the_copy(&d.join("src/gone.txt"), &d.join("to/one.txt")));
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}
