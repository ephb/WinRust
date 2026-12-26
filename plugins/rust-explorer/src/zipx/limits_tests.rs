//! An archive is not believed: the sizes it declares, what it would write and where the result may be opened from.
use super::*;
use super::read::extract_where;
use std::{fs, path::{Path, PathBuf}};

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rx-ziplimits-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A ZIP of (name, data) in `d`.
fn zip_of(d: &Path, files: &[(&str, &[u8])]) -> PathBuf {
    let z = d.join("a.zip");
    let mut w = Writer::new(fs::File::create(&z).unwrap());
    for (name, data) in files {
        fs::write(d.join("src.bin"), data).unwrap();
        w.add_prepared(prepare((*name).into(), &d.join("src.bin")).unwrap()).unwrap();
    }
    w.finish().unwrap();
    z
}

/// Rewrites the unpacked size the directory of `zip` declares for its first entry.
fn declare(zip: &Path, size: u32) {
    let mut b = fs::read(zip).unwrap();
    let at = b.windows(4).position(|w| w == [0x50, 0x4B, 0x01, 0x02]).unwrap();
    b[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
    fs::write(zip, b).unwrap();
}

#[test]
fn an_entry_that_holds_more_than_it_declares_is_stopped_and_leaves_no_file() {
    for data in [vec![0u8; 3_000_000], (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()] { // deflated, stored
        let d = dir("lying");
        let z = zip_of(&d, &[("big.bin", &data), ("after.txt", b"x")]);
        declare(&z, 10);
        let mut written = 0u64;
        let e = extract(&z, &d.join("out"), |_| {}, |n| { written += n; true }).unwrap_err();
        assert!(e.starts_with("big.bin: "), "{e}");
        assert!(written <= 10, "{written} bytes went out for an entry that declared 10");
        assert!(!d.join("out/big.bin").exists(), "half a file stayed");
        assert!(!d.join("out/after.txt").exists(), "the extraction went on");
        let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
    }
}

#[test]
fn more_than_the_allowance_takes_everything_back() {
    let d = dir("budget");
    let z = zip_of(&d, &[("one.bin", &[1u8; 600]), ("two.bin", &[2u8; 600])]);
    let out = d.join("out");
    let e = extract_where(&z, &out, |n| Some(n.to_string()), |_| {}, |_| true, Budget::fixed(1000, 9)).unwrap_err();
    assert!(e.starts_with("two.bin: "), "{e}");
    assert!(!out.exists(), "what was unpacked before the limit stayed");
    // within the allowance it is an ordinary extraction
    extract_where(&z, &out, |n| Some(n.to_string()), |_| {}, |_| true, Budget::fixed(1200, 9)).unwrap();
    assert_eq!(fs::read(out.join("two.bin")).unwrap(), [2u8; 600]);
    // and someone else's file in the folder survives the taking back
    fs::write(out.join("mine.txt"), "mine").unwrap();
    fs::remove_file(out.join("two.bin")).unwrap();
    fs::remove_file(out.join("one.bin")).unwrap();
    assert!(extract_where(&z, &out, |n| Some(n.to_string()), |_| {}, |_| true, Budget::fixed(700, 9)).is_err());
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn many_small_entries_are_not_taken_out_without_a_cancel_button() {
    let d = dir("many");
    let z = zip_of(&d, &[("dir/a.txt", b"a"), ("dir/b.txt", b"b"), ("dir/c.txt", b""), ("top.txt", b"t")]);
    // what decides the route counts files as well as bytes
    assert_eq!(pick::size_of(&z, &["dir".into()]), (2, 3));
    assert_eq!(pick::size_of(&z, &["dir".into(), "top.txt".into()]), (3, 4));
    assert!(fits_sync(&z, &["dir".into()]));
    // and the extraction itself stops at the allowance and takes everything back, whatever was decided before
    let out = d.join("out");
    let e = extract_where(&z, &out, |n| Some(n.to_string()), |_| {}, |_| true, Budget::fixed(1000, 2)).unwrap_err();
    assert!(e.starts_with("dir/c.txt: "), "{e}");
    assert!(!out.exists(), "what was unpacked before the limit stayed");
    extract_where(&z, &out, |n| Some(n.to_string()), |_| {}, |_| true, Budget::fixed(1000, 4)).unwrap();
    assert_eq!(fs::read(out.join("top.txt")).unwrap(), b"t");
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn a_cancel_takes_back_the_file_it_stopped_in() {
    let d = dir("cancel");
    let z = zip_of(&d, &[("big.bin", &vec![0u8; 3_000_000])]);
    assert_eq!(extract(&z, &d.join("out"), |_| {}, |_| false).unwrap_err(), "cancelled");
    assert!(!d.join("out").exists());
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn a_directory_the_file_cannot_hold_is_refused_before_it_is_read() {
    let d = dir("directory");
    let z = zip_of(&d, &[("a.txt", b"x")]);
    let mut b = fs::read(&z).unwrap();
    let eocd = b.windows(4).rposition(|w| w == [0x50, 0x4B, 0x05, 0x06]).unwrap();
    b[eocd + 12..eocd + 16].copy_from_slice(&(200u32 << 20).to_le_bytes()); // "the directory is 200 MiB long"
    fs::write(&z, &b).unwrap();
    assert!(list_dir(&z, "").is_err());
    b[eocd + 12..eocd + 16].copy_from_slice(&(300u32 << 20).to_le_bytes()); // beyond the limit itself
    fs::write(&z, &b).unwrap();
    assert!(list_dir(&z, "").is_err());
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn entries_that_point_outside_are_not_listed() {
    let d = dir("rows");
    let z = zip_of(&d, &[("ok.txt", b"x"), ("../up.txt", b"x"), ("C:/drive.txt", b"x"), ("sub/../../up2.txt", b"x"), ("sub/in.txt", b"x")]);
    let names = |inner: &str| list_dir(&z, inner).unwrap().into_iter().map(|i| i.name).collect::<Vec<_>>();
    assert_eq!(names(""), ["ok.txt", "sub"]);
    assert_eq!(names("sub"), ["in.txt"]);
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}

#[test]
fn files_from_a_marked_zip_are_marked_on_every_way_out() {
    let d = dir("zone");
    if !crate::zone::holds_marks(&d) { return; } // a temp folder on FAT keeps no marks
    let z = zip_of(&d, &[("run.exe", b"MZ"), ("docs/read.txt", b"x")]);
    let marked = |p: PathBuf| crate::zone::of(&p).map(|z| z.text().to_string());
    extract(&z, &d.join("plain"), |_| {}, |_| true).unwrap();
    assert_eq!(marked(d.join("plain/run.exe")), None, "an archive without a mark gives none");
    fs::write(format!("{}:Zone.Identifier", z.display()), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://h.example/a.zip\r\n").unwrap();
    let want = Some("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://h.example/a.zip\r\n".to_string());
    extract(&z, &d.join("all"), |_| {}, |_| true).unwrap(); // Extract
    extract_some(&z, &["run.exe".into()], &d.join("open")).unwrap(); // open, drag, copy of something small
    extract_some_with(&z, &["docs".into()], &d.join("job"), |_| {}, |_| true).unwrap(); // "Extract here" and the big ones
    for f in ["all/run.exe", "all/docs/read.txt", "open/run.exe", "job/docs/read.txt"] {
        assert_eq!(marked(d.join(f)), want, "{f}");
    }
    let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
}
