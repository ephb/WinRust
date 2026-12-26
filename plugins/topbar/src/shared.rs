//! topbar: the look files in %ProgramData%\WinRust, which Settings (rust-settings) changes with the user's rights too,
//! and the bar's worker threads.

/// A worker nobody waits for. False when Windows refuses the thread (memory runs short): `thread::spawn` panics then,
/// and a panic ends the bar.
pub(crate) fn spawn(f: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new().spawn(f).is_ok()
}

/// The same for work that must not overlap: nothing starts while `busy` is set, and it is cleared when `f` ends.
pub(crate) fn spawn_one(busy: &'static std::sync::atomic::AtomicBool, f: impl FnOnce() + Send + 'static) {
    if busy.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let started = spawn(move || {
        f();
        busy.store(false, std::sync::atomic::Ordering::Relaxed);
    });
    if !started {
        busy.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
fn work_that_must_not_overlap_runs_again_after_it_ended() {
    use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc::channel};
    static BUSY: AtomicBool = AtomicBool::new(false);
    let (go, wait) = channel::<()>();
    spawn_one(&BUSY, move || _ = wait.recv());
    spawn_one(&BUSY, || panic!("overlapped"));
    go.send(()).unwrap();
    while BUSY.load(Relaxed) { std::thread::yield_now(); }
    let (done, ran) = channel();
    spawn_one(&BUSY, move || done.send(()).unwrap());
    ran.recv().unwrap();
}

/// The shared folder as the suite wants it: owned by administrators, with only the look files (`style::SHARED_FILES`)
/// writable by users. Only an elevated bar can repair it (the installer does it on every install and update); a bar
/// with the user's rights leaves it alone. No tool is started for this and no access is granted by path: the common
/// crate sets the folder's access list through its own handles and refuses links (`style::harden_data_dir`).
pub(crate) fn let_users_write() {
    if !winrust_common::secure::elevated() {
        return;
    }
    spawn(|| {
        let _ = winrust_common::style::harden_data_dir();
    });
}
