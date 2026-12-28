//! View Bar Spotify: a now-playing widget for the bar, written by a third party (`plugins/view-bar-spotify`).
//!
//! A component of its own that is installed only when it is picked. It used to come with topbar unasked: the exe, a
//! rust-search mod that starts it at sign-in and a `viewbar` command, none of them mentioned anywhere.
//!
//! Its files are the only ones the installer keeps in a user's profile (the widget writes its settings.ini next to its
//! exe). Every folder there is the user's to replace with a link, and the installer has administrator rights: so
//! nothing here opens a profile path by name. All of it goes through `winrust_common::secure`, which walks down from
//! the drive's root, refuses to cross a link and works on handles. The widget itself is only ever started with the
//! desktop user's token (`launch`).
use crate::*;
use winrust_common::{launch, secure};

const EXE: &str = "view-bar-spotify.exe";
const MOD: &str = "view-bar-spotify.txt";
const CMD: &str = "viewbar.cmd";
/// The first lines of the command file this installer writes; only a file that starts with them is ours to delete.
const CMD_HEAD: &str = "@echo off\r\nrem View Bar Spotify\r\n";

fn local() -> Option<PathBuf> {
    user_profile().map(|p| p.join(r"AppData\Local"))
}

/// Where the widget lives: the signed-in user's profile. None when that user cannot be told.
pub(crate) fn vbs_dir() -> Option<PathBuf> {
    local().map(|d| d.join(r"WinRust\spotify-widget"))
}

/// The mod that lists the widget in the search and starts it at sign-in (rs-launcher reads `%APPDATA%\WinRust\mods`).
fn mod_file() -> Option<PathBuf> {
    user_profile().map(|p| p.join(r"AppData\Roaming\WinRust\mods").join(MOD))
}

/// `viewbar` / `viewbar off` from Win+R or a terminal: the user's WindowsApps folder is on their PATH.
fn cmd_file() -> Option<PathBuf> {
    local().map(|d| d.join(r"Microsoft\WindowsApps").join(CMD))
}

/// A real file under that name in a real folder: a link in its place is not an installed widget.
fn plain_file(dir: &Path, name: &str) -> bool {
    secure::Dir::open_nolinks(dir, false).and_then(|d| d.info(name)).is_ok_and(|i| !i.is_dir() && !i.is_link())
}

pub(crate) fn vbs_installed() -> bool {
    vbs_dir().is_some_and(|d| plain_file(&d, EXE))
}

/// Something of the widget is still in the profile although its exe is gone: it must stay removable.
pub(crate) fn vbs_leftovers() -> bool {
    vbs_dir().is_some_and(|d| secure::Dir::open_nolinks(&d, false).is_ok())
        || mod_file().is_some_and(|f| f.parent().is_some_and(|d| plain_file(d, MOD)))
}

/// Asks the running widget to close and ends it only when it does not. A widget that is killed while its backdrop is
/// on leaves Spotify's miniplayer enlarged and off screen; closing by itself it puts the miniplayer back. Only the
/// processes started from this very file are ended, not everything that carries the name.
fn close(dir: &Path) {
    let exe = dir.join(EXE);
    let running = || i18n::proc::pids(EXE).into_iter().any(|p| i18n::proc::exe_path(p).is_some_and(|e| e.eq_ignore_ascii_case(&exe.to_string_lossy())));
    if !running() {
        return;
    }
    if plain_file(dir, EXE) && launch::executable_args(&exe, &["--close"]) {
        for _ in 0..20 {
            thread::sleep(std::time::Duration::from_millis(200));
            if !running() {
                return;
            }
        }
    }
    i18n::proc::kill_exe(&exe);
}

/// `secure::write`, tried again for ~6 s while the exe that was just closed is still held (by Windows or an antivirus scan).
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut r = secure::write(path, bytes);
    for _ in 0..30 {
        if !matches!(&r, Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && !secure::is_link_refusal(e)) {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(200));
        r = secure::write(path, bytes);
    }
    r.map_err(|e| format!("{}: {e}", path.display()))
}

/// The command file: plain ASCII with `%LOCALAPPDATA%` in it, like the `viewbar.cmd` the widget ships. cmd.exe reads
/// a batch file in the console's code page, where a profile path with other letters written out would name another
/// folder; and the variable is right for whichever user runs the file.
fn cmd_text() -> String {
    format!("{CMD_HEAD}set \"how=\"\r\nif /i \"%~1\"==\"off\" set \"how=--close\"\r\nstart \"\" \"%LOCALAPPDATA%\\WinRust\\spotify-widget\\{EXE}\" %how%\r\n")
}

pub(crate) fn vbs_install() -> Result<(), String> {
    let dir = vbs_dir().ok_or_else(no_user)?;
    with_payload(&[EXE], |d| {
        staged(&d.join(EXE))?;
        // read from the unpacked copy under Program Files, where no user can swap it
        let bytes = fs::read(d.join(EXE)).map_err(|e| format!("{EXE}: {e}"))?;
        close(&dir);
        let exe = dir.join(EXE);
        write(&exe, &bytes)?;
        if let Some(f) = mod_file() {
            soft(MOD, write(&f, include_bytes!("../../mods/view-bar-spotify.txt")));
        }
        if let Some(f) = cmd_file() {
            soft(CMD, write(&f, cmd_text().as_bytes()));
        }
        // with the desktop user's token, or not at all: it then starts at the next sign-in
        start_now(&exe);
        Ok(())
    })
}

/// A missing file is removed already; anything else (a link on the way included) is reported.
fn gone(what: &Path, r: std::io::Result<()>) {
    match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => soft(&what.display().to_string(), Err(e.to_string())),
        _ => {}
    }
}

pub(crate) fn vbs_uninstall() -> Result<(), String> {
    if let Some(f) = mod_file() {
        gone(&f, secure::remove_file(&f)); // first: nothing starts the widget again while it is being removed
    }
    if let Some(f) = cmd_file() {
        // only the file this installer wrote: the name is short enough for something else to have it
        if secure::read(&f, 4096).is_ok_and(|b| b.starts_with(CMD_HEAD.as_bytes())) {
            gone(&f, secure::remove_file(&f));
        }
    }
    let Some(dir) = vbs_dir() else { return Ok(()) };
    close(&dir);
    let mut r = secure::remove_dir_all(&dir);
    for _ in 0..30 {
        if !matches!(&r, Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 145)) && !secure::is_link_refusal(e)) {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(200));
        r = secure::remove_dir_all(&dir);
    }
    match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", dir.display())),
        _ => Ok(()),
    }
}
