//! Files that somebody else has open, has locked, or has given a second name.
use super::{nt, tests::scratch, *};
use std::{os::windows::{fs::OpenOptionsExt, io::AsRawHandle}, ptr::null, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::ERROR_IO_PENDING, System::IO::{DeviceIoControl, OVERLAPPED}};

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn a_file_under_an_opportunistic_lock_is_in_use_not_waited_for() {
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const FSCTL_REQUEST_OPLOCK_LEVEL_1: u32 = 0x0009_0000;
    let d = scratch("oplock");
    std::fs::write(d.join("s.txt"), "glass").unwrap();
    let holder = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OVERLAPPED).open(d.join("s.txt")).unwrap();
    let mut pending: OVERLAPPED = unsafe { std::mem::zeroed() };
    // granted and held: the request stays pending for as long as nobody is told to let go, and this holder never answers
    let asked = unsafe { DeviceIoControl(holder.as_raw_handle(), FSCTL_REQUEST_OPLOCK_LEVEL_1, null(), 0, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut pending) };
    if asked != 0 || io::Error::last_os_error().raw_os_error() != Some(ERROR_IO_PENDING as i32) {
        drop(holder);
        let _ = remove_dir_all(&d);
        eprintln!("no opportunistic lock on this file system: nothing tested");
        return;
    }
    let (done, wait) = std::sync::mpsc::channel();
    let dir = d.clone();
    std::thread::spawn(move || {
        let t = Instant::now();
        let open = Dir::open_nolinks(&dir, false).unwrap();
        let read = open.read("s.txt", 100);
        let write = open.write_in_place("s.txt", b"x");
        let _ = done.send((read, write, t.elapsed()));
    });
    let (got, put, took) = wait.recv_timeout(Duration::from_secs(20)).expect("the open waited for the lock's holder");
    assert!(got.is_err_and(|e| nt::busy(&e)));
    assert!(put.is_err_and(|e| nt::busy(&e)));
    assert!(took < Duration::from_secs(5), "{took:?}");
    drop(holder);
    assert_eq!(read(&d.join("s.txt"), 100).unwrap(), b"glass", "readable again once the holder is gone");
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_file_that_is_written_in_place_keeps_its_names_meanwhile() {
    let d = scratch("hold");
    std::fs::write(d.join("log.txt"), "one").unwrap();
    std::fs::write(d.join("other.txt"), "other").unwrap();
    let dir = Dir::open_nolinks(&d, false).unwrap();
    let (h, info, created) = dir.file(&w("log.txt"), nt::WRITE, nt::OPEN_IF, null()).unwrap();
    assert!(!created && info.links == 1);
    // nobody takes the name away, or puts another file under it, between the check and the write
    assert!(std::fs::remove_file(d.join("log.txt")).is_err());
    assert!(std::fs::rename(d.join("log.txt"), d.join("moved.txt")).is_err());
    assert!(std::fs::rename(d.join("other.txt"), d.join("log.txt")).is_err());
    assert!(dir.remove_file("log.txt").is_err_and(|e| nt::busy(&e)));
    assert_eq!(std::fs::read(d.join("log.txt")).unwrap(), b"one", "readers are not kept out");
    drop(h);
    // and while somebody holds a handle that could delete a name, the write does not start
    let deleter = std::fs::OpenOptions::new().access_mode(0x0001_0000).share_mode(7).open(d.join("log.txt")).unwrap();
    assert!(dir.append("log.txt", b"two", 100).is_err_and(|e| nt::busy(&e)));
    assert!(dir.write_in_place("log.txt", b"two").is_err_and(|e| nt::busy(&e)));
    drop(deleter);
    dir.append("log.txt", b"two", 100).unwrap();
    assert_eq!(std::fs::read(d.join("log.txt")).unwrap(), b"onetwo");
    dir.remove_file("log.txt").unwrap();
    remove_dir_all(&d).unwrap();
}

#[test]
fn a_second_name_is_followed_only_where_asked() {
    let d = scratch("linked");
    let (target, alias) = (d.join("target.txt"), d.join("alias.txt"));
    std::fs::write(&target, "shared").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let dir = Dir::open_nolinks(&d, false).unwrap();
    assert!(dir.read("alias.txt", 100).is_err_and(|e| is_link_refusal(&e)));
    assert_eq!(dir.read_linked("alias.txt", 100).unwrap(), b"shared");
    assert_eq!(dir.read_linked("alias.txt", 3).unwrap_err().kind(), io::ErrorKind::InvalidData, "the size limit stays");
    assert!(dir.write_in_place("alias.txt", b"x").is_err_and(|e| is_link_refusal(&e)));
    if elevated() {
        assert!(dir.write_in_place_linked("alias.txt", b"x").is_err_and(|e| is_link_refusal(&e)), "never from an elevated process");
    } else {
        dir.write_in_place_linked("alias.txt", b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }
    assert!(dir.can_write("alias.txt") && !dir.can_write("none.txt"));
    remove_dir_all(&d).unwrap();
}
