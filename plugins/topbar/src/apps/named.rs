//! Paths another program chooses. A window names an icon file and a command to start its app again in its properties
//! (PKEY_AppUserModel_Relaunch*), and any window can: the bar opens such a path only on a disk built into this
//! computer (no network share, no device, no address), and loads the icon on a worker, never on its own thread.
use super::*;
use std::sync::{Mutex, OnceLock, atomic::{AtomicU32, Ordering::Relaxed}, mpsc};

/// The drive of a plain `X:\...` path. None for anything else: a share (`\\server\...`), a device or `\\?\` path, a
/// relative or drive-relative one, an address, a stream (`file:stream`) and the old device names (`NUL`, `COM1`).
pub(crate) fn plain_drive_path(path: &str) -> Option<char> {
    let mut c = path.chars();
    let (drive, colon, sep) = (c.next()?, c.next()?, c.next()?);
    let rest = c.as_str();
    let device = |part: &str| {
        let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let numbered = stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit();
        numbered || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
    };
    let plain = drive.is_ascii_alphabetic() && colon == ':' && matches!(sep, '\\' | '/')
        && !rest.chars().any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        && !rest.split(['\\', '/']).any(device);
    plain.then_some(drive.to_ascii_uppercase())
}

/// `path` is a plain path on a fixed disk of this computer: not a network drive, not a removable one.
pub(crate) fn local_file_path(path: &str) -> bool {
    const DRIVE_FIXED: u32 = 3;
    plain_drive_path(path).is_some_and(|d| unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide(&format!(r"{d}:\")).as_ptr()) } == DRIVE_FIXED)
}

/// The file a string resource names: "@C:\app.dll,-101", or the resource file of "@{C:\app\resources.pri?ms-resource://...}".
/// None when it names no file (a package by its name).
pub(crate) fn indirect_file(name: &str) -> Option<&str> {
    let s = name.trim().strip_prefix('@')?;
    match s.strip_prefix('{') {
        Some(inner) => inner.split(['?', '}']).next().filter(|head| head.contains(['\\', '/', ':'])),
        None => Some(s.rsplit_once(',').map_or(s, |x| x.0)),
    }
}

type Key = (String, i32); // the icon resource as the window wrote it, pixels

const NAMED_CAP: usize = 128; // icons windows named, per cache: beyond it a window keeps its program's icon
const DONE_CAP: usize = 64; // loaded and not yet taken
static DONE: Mutex<Vec<(Key, isize)>> = Mutex::new(Vec::new());
static PENDING: Mutex<Vec<Key>> = Mutex::new(Vec::new()); // with the worker now
static LOADED: AtomicU32 = AtomicU32::new(0);

/// True once after the worker loaded icons: what the bar remembers of its windows is then due again.
pub(crate) fn named_arrived() -> bool {
    thread_local!(static SEEN: Cell<u32> = const { Cell::new(0) });
    let now = LOADED.load(Relaxed);
    SEEN.replace(now) != now
}

/// The icon a window names (see `icon_res`) from `EXE_ICONS`. The first time it is null and a worker loads it: the
/// window is drawn with its program's icon until then. A resource that cannot be loaded stays null.
pub(super) unsafe fn named_icon(res: &str, px: i32) -> HICON {
    let name = format!("relaunch:{res}");
    if let Some(ic) = EXE_ICONS.with_borrow(|m| m.get(&name).copied()) {
        return ic;
    }
    // every changed string is a new entry: a window that keeps changing its own cannot grow the cache without end
    if EXE_ICONS.with_borrow(|m| m.keys().filter(|k| k.starts_with("relaunch:")).count() >= NAMED_CAP) {
        return null_mut();
    }
    let key = (res.to_string(), px);
    let loaded = { let mut d = DONE.lock().unwrap(); d.iter().position(|x| x.0 == key).map(|i| d.swap_remove(i).1 as HICON) };
    let known = loaded.or_else(|| (!local_file_path(&icon_res(res).0)).then_some(null_mut()));
    if let Some(ic) = known {
        EXE_ICONS.with_borrow_mut(|m| m.insert(name, ic));
        return ic;
    }
    ask(key);
    null_mut()
}

fn ask(key: Key) {
    static WORK: OnceLock<mpsc::Sender<Key>> = OnceLock::new();
    let tx = WORK.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Key>();
        crate::shared::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for key in rx {
                let icon = relaunch_icon(&key.0, key.1);
                let mut done = DONE.lock().unwrap();
                if done.len() >= DONE_CAP {
                    // nobody came for these (their windows are gone)
                    done.drain(..).filter(|d| d.1 != 0).for_each(|d| _ = DestroyIcon(d.1 as HICON));
                }
                done.push((key.clone(), icon as isize));
                drop(done);
                PENDING.lock().unwrap().retain(|k| *k != key);
                LOADED.fetch_add(1, Relaxed);
            }
        });
        tx
    });
    let mut pending = PENDING.lock().unwrap();
    if pending.len() < DONE_CAP && !pending.contains(&key) && tx.send(key.clone()).is_ok() {
        pending.push(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_path_on_a_drive_is_a_path_a_window_may_name() {
        for (path, drive) in [(r"C:\Program Files\App\app.exe", 'C'), (r"d:\x\app.ico", 'D'), ("C:/x/app.dll", 'C'), (r"C:\x\..\y.exe", 'C'), (r"C:\x\com.exe", 'C'), (r"C:\x\COM10.exe", 'C')] {
            assert_eq!(plain_drive_path(path), Some(drive), "{path}");
        }
        for path in ["", "C:", "C:app.exe", "app.exe", r".\app.exe", r"\app.exe", r"\\server\share\app.ico", r"\\?\C:\app.ico", r"\\.\pipe\x", r"\??\C:\x", "//server/share/x", "file:///C:/x", "https://host/x.ico",
            r"C:\x\app.exe:stream", r"C:\x\NUL", r"C:\x\nul.ico", r"C:\x\COM1", r"C:\con\app.ico", r"C:\x\LPT9.txt", "C:\\x\\a\nb", r"C:\x\*.ico", "1:\\x"] {
            assert_eq!(plain_drive_path(path), None, "{path}");
        }
    }

    #[test]
    fn the_system_drive_is_local_and_a_share_is_not() {
        let system = winrust_common::launch::system_program("shell32.dll");
        assert!(local_file_path(&system), "{system}");
        assert!(!local_file_path(r"\\localhost\c$\Windows\System32\shell32.dll"));
        assert!(!local_file_path("shell32.dll"));
    }

    #[test]
    fn a_string_resource_names_its_file() {
        assert_eq!(indirect_file(r"@C:\app\app.dll,-101"), Some(r"C:\app\app.dll"));
        assert_eq!(indirect_file(r"@\\server\share\x.dll,-1"), Some(r"\\server\share\x.dll"));
        assert_eq!(indirect_file("@shell32.dll,-21769"), Some("shell32.dll"));
        assert_eq!(indirect_file(r"@{C:\app\resources.pri?ms-resource://App/Name}"), Some(r"C:\app\resources.pri"));
        assert_eq!(indirect_file("@{Microsoft.App_1.0.0.0_x64__8wekyb3d8bbwe?ms-resource://Microsoft.App/Name}"), None);
        assert_eq!(indirect_file("Netflix"), None);
    }
}
