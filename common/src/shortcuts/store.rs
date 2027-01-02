//! Shortcut file storage, 1-second cached reads, cross-process broadcast, and editor helpers.
use super::{
    ALL, Action, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, Shortcut, Table, Tool, defaults,
    format_table, parse_table, template_text,
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT},
    WindowsAndMessaging::{ChangeWindowMessageFilterEx, HWND_BROADCAST, MSGFLT_ALLOW, PostMessageW, RegisterWindowMessageW},
};

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The longest `shortcuts.txt` that is read: every line set by hand, with comments, stays far below it.
const MAX_FILE: u64 = 64 * 1024;

/// The test hook `WINRUST_SHORTCUTS` counts only in an unelevated debug build: the environment of an elevated
/// process is the user's to set, and the file named there is written and deleted.
fn test_file() -> Option<PathBuf> {
    if !cfg!(debug_assertions) || crate::secure::elevated() {
        return None;
    }
    std::env::var_os("WINRUST_SHORTCUTS").filter(|p| !p.is_empty()).map(PathBuf::from)
}

pub fn file() -> Option<PathBuf> {
    if let Some(p) = test_file() {
        return Some(p);
    }
    let base = crate::launch::roaming_app_data_dir().unwrap_or_else(|| PathBuf::from(crate::launch::program_data_dir()));
    Some(base.join("WinRust").join("shortcuts.txt"))
}

fn legacy_launcher_file() -> Option<PathBuf> {
    if test_file().is_some() {
        return None;
    }
    crate::launch::roaming_app_data_dir().map(|p| p.join("launcher-hotkey.txt"))
}

/// The text of the shortcut file, `""` when there is none. Only a plain file of at most `MAX_FILE` bytes is read;
/// an elevated process also refuses a link in the file's place or in a folder on the way.
pub(super) fn read_text(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let bytes = if crate::secure::elevated() {
        match crate::secure::read(path, MAX_FILE) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
            r => r?,
        }
    } else {
        let f = match std::fs::File::open(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
            r => r?,
        };
        let m = f.metadata()?;
        if !m.is_file() || m.len() > MAX_FILE {
            return Err(Error::new(ErrorKind::InvalidData, "not a shortcut file"));
        }
        let mut v = Vec::new();
        f.take(MAX_FILE + 1).read_to_end(&mut v)?;
        if v.len() as u64 > MAX_FILE {
            return Err(Error::new(ErrorKind::InvalidData, "not a shortcut file"));
        }
        v
    };
    String::from_utf8(bytes).map_err(|_| Error::new(ErrorKind::InvalidData, "not UTF-8"))
}

/// Migrates `%APPDATA%\launcher-hotkey.txt` (including `off`) into `shortcuts.txt` once, then removes the old file.
/// The launcher that owned the old file runs with the user's rights and moves it; an elevated program only reads.
pub(super) fn migrate_legacy_launcher_hotkey(shortcuts_path: &std::path::Path, legacy_path: &std::path::Path) {
    if crate::secure::elevated() || !legacy_path.is_file() {
        return;
    }
    let Ok(raw) = read_text(legacy_path) else { return };
    let val = raw.trim().trim_start_matches('\u{FEFF}').trim();
    let Ok(existing) = read_text(shortcuts_path) else { return };
    let has_explicit = existing.lines().any(|l| {
        let l = l.trim().trim_start_matches('\u{FEFF}');
        !l.starts_with('#')
            && l.split_once('=')
                .is_some_and(|(id, v)| id.trim() == Action::SearchOpen.id() && Shortcut::parse(v, Action::SearchOpen.global()).is_some())
    });
    if has_explicit {
        let _ = std::fs::remove_file(legacy_path);
        return;
    }
    if let Some(sc) = Shortcut::parse(val, Action::SearchOpen.global()) {
        let mut t = parse_table(&existing);
        t[Action::SearchOpen as usize] = sc;
        let out = format_table(&t);
        if !out.is_empty() && write_atomic(shortcuts_path, &out).is_err() {
            return;
        }
    }
    let _ = std::fs::remove_file(legacy_path);
}

static TABLE: [AtomicU32; ALL.len()] = [const { AtomicU32::new(u32::MAX) }; ALL.len()];
static READ_AT: AtomicU64 = AtomicU64::new(0);

fn store(t: &Table) {
    for (a, s) in TABLE.iter().zip(t) {
        a.store(s.pack(), Relaxed);
    }
    READ_AT.store(now_ms(), Relaxed);
}

/// Reads the file again now.
pub fn reload() {
    if let (Some(f), Some(leg)) = (file(), legacy_launcher_file()) {
        migrate_legacy_launcher_hotkey(&f, &leg);
    }
    match file().map(|f| read_text(&f)) {
        Some(Err(_)) => READ_AT.store(now_ms(), Relaxed), // unreadable: keep the table, not the defaults
        r => store(&parse_table(&r.and_then(Result::ok).unwrap_or_default())),
    }
}

/// No file access: for hook callbacks. The defaults until the first `reload`/`get`.
pub fn cached(a: Action) -> Shortcut {
    match TABLE[a as usize].load(Relaxed) {
        u32::MAX => a.default(),
        v => Shortcut::unpack(v),
    }
}

/// Snapshot of cached shortcuts without touching the filesystem (safe inside a low-level keyboard hook).
pub fn cached_table() -> Table {
    ALL.map(cached)
}

/// The current shortcut; the file is read again at most once a second, so a program that missed the broadcast follows too.
pub fn get(a: Action) -> Shortcut {
    if TABLE[0].load(Relaxed) == u32::MAX || now_ms().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        reload();
    }
    cached(a)
}

pub fn snapshot() -> Table {
    get(ALL[0]);
    ALL.map(cached)
}

/// The "shortcuts changed" broadcast message.
pub fn msg() -> u32 {
    static M: AtomicU32 = AtomicU32::new(0);
    match M.load(Relaxed) {
        0 => {
            let n: Vec<u16> = "WinRustShortcutsChanged\0".encode_utf16().collect();
            let m = unsafe { RegisterWindowMessageW(n.as_ptr()) };
            M.store(m, Relaxed);
            m
        }
        m => m,
    }
}

/// Lets an elevated window receive the broadcast of an unelevated settings program (UIPI would drop it).
pub fn allow_broadcast(hwnd: *mut core::ffi::c_void) {
    if !hwnd.is_null() {
        unsafe { ChangeWindowMessageFilterEx(hwnd, msg(), MSGFLT_ALLOW, std::ptr::null_mut()) };
    }
}

pub(super) fn write_atomic(path: &std::path::Path, text: &str) -> Result<(), String> {
    crate::style::write_atomic_bytes(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

fn save(t: &Table) -> Result<(), String> {
    let f = file().ok_or("no APPDATA")?;
    if let Err(e) = read_text(&f) {
        return Err(format!("{}: {e}", f.display()));
    }
    let text = format_table(t);
    if text.is_empty() {
        // a file another program holds open cannot go: saying "reset" then would bring the old keys back (#2613)
        if let Err(e) = crate::secure::user_remove_file(&f) {
            if e.kind() != std::io::ErrorKind::NotFound { return Err(format!("{}: {e}", f.display())); }
        }
    } else {
        write_atomic(&f, &text)?;
    }
    store(t);
    unsafe { PostMessageW(HWND_BROADCAST, msg(), 0, 0) };
    Ok(())
}

pub fn set(a: Action, s: Shortcut) -> Result<(), String> {
    let mut t = snapshot();
    t[a as usize] = s;
    save(&t)
}

pub fn reset_tool(tool: Tool) -> Result<(), String> {
    let mut t = snapshot();
    ALL.into_iter().filter(|a| a.tool() == tool).for_each(|a| t[a as usize] = a.default());
    save(&t)
}

pub fn reset_all() -> Result<(), String> {
    save(&defaults())
}

/// Win / Ctrl / Alt / Shift held now, as seen by the thread's message queue (for a window's key messages).
pub fn current_mods() -> u32 {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    (if down(VK_MENU) { MOD_ALT } else { 0 })
        | (if down(VK_CONTROL) { MOD_CONTROL } else { 0 })
        | (if down(VK_SHIFT) { MOD_SHIFT } else { 0 })
        | (if down(VK_LWIN) || down(VK_RWIN) { MOD_WIN } else { 0 })
}

/// rust-shortcuts.exe: where the installer puts it, else next to this program (a development build).
pub fn tool_exe() -> Option<PathBuf> {
    let installed = PathBuf::from(crate::launch::program_files_dir()).join(r"rust-shortcuts\rust-shortcuts.exe");
    let beside = std::env::current_exe().ok().map(|e| e.with_file_name("rust-shortcuts.exe"));
    [Some(installed), beside].into_iter().flatten().find(|p| p.is_file())
}

/// Opens the shortcut settings, on the page of `tool` (a tool id) when given. With the user's normal rights.
pub fn open_tool(tool: Option<&str>) -> bool {
    let Some(exe) = tool_exe() else { return false };
    match tool {
        None => crate::launch::program(&exe.to_string_lossy()),
        Some(t) => crate::launch::executable_args(&exe, &[t]),
    }
}

/// Missing or empty. A file that cannot be read is the user's: Notepad opens it as it is.
pub(super) fn needs_seed(path: &std::path::Path) -> bool {
    read_text(path).is_ok_and(|s| s.trim().is_empty())
}

/// Opens `shortcuts.txt` in Notepad with normal user rights, seeding a commented reference if missing or empty.
pub fn open_file_in_notepad() -> bool {
    let Some(f) = file() else { return false };
    if needs_seed(&f) && write_atomic(&f, &template_text(&snapshot())).is_err() {
        return false;
    }
    let notepad = PathBuf::from(crate::launch::system_program("notepad.exe"));
    let arg = f.to_string_lossy();
    crate::launch::executable_args(&notepad, &[&arg])
}

