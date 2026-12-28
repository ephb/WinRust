use crate::*;

/// A Run-box entry ("cmd", "%appdata%", "control") as a real path the shell has an icon for: %VARIABLES% expanded and a
/// bare name looked up on PATH and in App Paths before trying an installed app's display name.
pub(crate) unsafe fn icon_path(p: &str, run: bool) -> String {
    use windows_sys::Win32::Storage::FileSystem::SearchPathW;
    let e = run::expand(p);
    if e.contains(['\\', '/', ':']) {
        return e;
    }
    let mut b = [0u16; 520];
    let n = SearchPathW(null(), wide(&e).as_ptr(), wide(".exe").as_ptr(), b.len() as u32, b.as_mut_ptr(), null_mut()) as usize;
    if n > 0 && n < b.len() { return String::from_utf16_lossy(&b[..n]); }
    if !run { return e; }
    let ext = if e.as_bytes().last_chunk::<4>().is_some_and(|s| s.eq_ignore_ascii_case(b".exe")) { "" } else { ".exe" };
    for root in ["HKCU", "HKLM"] {
        let key = format!(r"{root}\Software\Microsoft\Windows\CurrentVersion\App Paths\{e}{ext}");
        if let Some(path) = winrust_common::reg::get_text(&key, "") {
            return run::expand(path.trim_matches('"'));
        }
    }
    run::app_row(p, &winrust_common::apps::catalog()).unwrap_or(e)
}

// Icons load on a worker thread: SHGetFileInfoW can hang for minutes on a cloud-only file or an offline drive,
// and on the window thread that froze the card for good (#134). Rows show without an icon until it arrives.
pub(crate) const WM_ICONS: u32 = WM_APP + 9;
pub(crate) static ICONS_DONE: std::sync::Mutex<Vec<(String, isize)>> = std::sync::Mutex::new(Vec::new());

/// Where the IME should put its composition text and its candidate list: the spot the input row draws the caret at.
///
/// The card is a borderless popup without child controls, so there is nothing for the IME to anchor to on its own: without
/// an explicit position Windows falls back to (0, 0), which put the candidate list in the screen's top-left corner. Told once
/// is not enough either — the position has to be re-stated whenever the text, the window height or the input method changes
/// (a switch drops the old one), so `ime_follow` is called from all of those places, not only at the start of a composition.
pub(crate) unsafe fn place_ime(h: HWND) {
    use windows_sys::Win32::UI::Input::Ime::{CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow};
    let (scale, font, text, cursor, extra) = st(|s| (s.scale, s.fonts[F_INPUT], s.text.clone(), s.cursor(), history_h(s)));
    let p = |v: i32| (v as f32 * scale).round() as i32;
    let mut rc: RECT = zeroed();
    if GetClientRect(h, &mut rc) == 0 {
        return;
    }
    let dc = GetDC(h);
    let widths = editor::positions(dc, font, &text);
    ReleaseDC(h, dc);
    let left = st(|s| {
        s.edit.offset = editor::scroll(s.edit.offset, widths[cursor], *widths.last().unwrap(), rc.right - p(86));
        s.edit.offset
    });
    let x = p(58) + widths[cursor] - left + p(2);
    // the composition runs at the input row's baseline; the candidate list opens just under the whole input row, so neither
    // the card nor the typed text hides it (it used to start inside the input box, which read as "jumping to the top")
    let (top, bottom) = (p(extra + INPUT_H / 2 - 12), p(extra + INPUT_H + 6));
    let imc = ImmGetContext(h);
    if !imc.is_null() {
        let mut cf: COMPOSITIONFORM = zeroed();
        cf.dwStyle = CFS_POINT;
        cf.ptCurrentPos = POINT { x, y: top };
        ImmSetCompositionWindow(imc, &cf);
        let mut cand: CANDIDATEFORM = zeroed();
        cand.dwStyle = CFS_CANDIDATEPOS;
        cand.ptCurrentPos = POINT { x, y: bottom };
        ImmSetCandidateWindow(imc, &cand);
        ImmReleaseContext(h, imc);
    }
    // kept for the TSF fallback: `WM_IME_REQUEST` asks for these when no hIMC could be set directly (Microsoft Pinyin and
    // other TSF IMEs do that), and `WM_IME_SETCONTEXT` asks for the composition window
    st(|s| s.ime = Some((x, top, bottom)));
}

/// Restates the IME position after anything that can move the caret or hand the card to another input method.
pub(crate) unsafe fn ime_follow(h: HWND) {
    // only while the card is on screen and no dialog of ours has it: a hidden card has no caret to point at
    if IsWindowVisible(h) != 0 && st(|s| s.ta > 0.0) {
        place_ime(h);
    }
}

/// `WM_IME_REQUEST`: a TSF input method asks where its text and its list belong. `wParam` names the question, `lParam` the
/// struct to fill in; a non-zero result means "answered". TSF IMEs (Microsoft Pinyin among them) prefer this to `hIMC`, and
/// the card has no `hIMC` to give them when none is attached yet, so answering here is what keeps the list at the caret.
///
/// The answer is written to the address in `lParam`, and any program of the same user can send this message with an
/// address of its choosing. An input method asks from inside this process, on the window's own thread, so a request
/// that was sent from another thread is not answered here, and nothing is written unless the whole struct lies in
/// memory this process may write.
pub(crate) unsafe fn ime_request(h: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::Input::Ime::{CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, IMR_CANDIDATEWINDOW, IMR_COMPOSITIONWINDOW};
    let _ = h;
    let Some((x, top, bottom)) = st(|s| s.ime) else { return 0 };
    let size = match wp as u32 {
        IMR_COMPOSITIONWINDOW => size_of::<COMPOSITIONFORM>(),
        IMR_CANDIDATEWINDOW => size_of::<CANDIDATEFORM>(),
        _ => return 0,
    };
    if InSendMessageEx(null_mut()) & ISMEX_SEND != 0 || !writable(lp as usize, size) {
        return 0;
    }
    match wp as u32 {
        IMR_COMPOSITIONWINDOW => {
            let cf = lp as usize as *mut COMPOSITIONFORM;
            (*cf).dwStyle = CFS_POINT;
            (*cf).ptCurrentPos = POINT { x, y: top };
            1
        }
        IMR_CANDIDATEWINDOW => {
            let cand = lp as usize as *mut CANDIDATEFORM;
            (*cand).dwIndex = 0;
            (*cand).dwStyle = CFS_CANDIDATEPOS;
            (*cand).ptCurrentPos = POINT { x, y: bottom };
            1
        }
        _ => 0,
    }
}

/// Whether `size` bytes at `addr` lie in one committed region of this process that may be written (and is no guard page).
pub(crate) fn writable(addr: usize, size: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery};
    let mut mi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
    if addr == 0 || unsafe { VirtualQuery(addr as *const _, &mut mi, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        return false;
    }
    let end = (mi.BaseAddress as usize).saturating_add(mi.RegionSize);
    mi.State == MEM_COMMIT
        && mi.Protect & PAGE_GUARD == 0
        && mi.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY) != 0
        && addr.checked_add(size).is_some_and(|last| last <= end)
}

/// File types whose icon the shell takes from a place named inside the file: for a shortcut that can be a file on
/// another computer, and asking for the icon would contact it.
const LINK_TYPES: [&str; 8] = [".lnk", ".url", ".pif", ".scf", ".website", ".appref-ms", ".library-ms", ".searchconnector-ms"];

/// The extension (with its dot) of a result that gets the plain icon of its file type instead of its own. Rows get
/// their icons as soon as they are listed, and the index covers every drive: a shortcut somebody put into Downloads
/// or an unpacked archive would be read by the shell without the user ever going there. The shortcuts of the user's
/// own Start Menu folders (`menus`, lower case: `apps::own_start_menus`) are the apps and keep their icons.
pub(crate) fn plain_icon_ext<'a>(path: &'a str, menus: &[String]) -> Option<&'a str> {
    // compared as bytes: the end that matches is ASCII, so it can be cut off wherever the name's other letters are from
    let link = LINK_TYPES.iter().find(|ext| path.len() >= ext.len() && path.as_bytes()[path.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes()))?;
    let lower = path.to_lowercase();
    (!menus.iter().any(|m| lower.starts_with(m.as_str()))).then(|| &path[path.len() - link.len()..])
}

pub(crate) unsafe fn ensure_icons(h: HWND) {
    st(|s| {
        if s.icons.len() > 300 {
            for (_, i) in s.icons.drain() {
                if i != 0 {
                    DestroyIcon(i as _);
                }
            }
        }
    });
    // a pending path is cached as 0 at once, so it is asked for only once even if its worker never returns
    let need: Vec<String> = st(|s| {
        let need: Vec<String> = s.results.iter().skip(s.top).take(MAX_ROWS).filter(|p| !s.icons.contains_key(*p) && quick::split(p).is_none()).cloned().collect();
        need.iter().for_each(|p| _ = s.icons.insert(p.clone(), 0));
        need
    });
    if need.is_empty() {
        return;
    }
    let run = st(|s| s.run);
    let hw = h as isize;
    std::thread::spawn(move || unsafe {
        let _com = ComStaGuard::enter();
        let menus = winrust_common::apps::own_start_menus();
        for p in need {
            let path = icon_path(&p, run);
            let mut fi: SHFILEINFOW = zeroed();
            if let Some(ext) = plain_icon_ext(&path, &menus) {
                // by the type alone: the file is not opened, and only a made-up name of that type is handed over
                SHGetFileInfoW(wide(&format!("file{ext}")).as_ptr(), 0x80, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES);
                ICONS_DONE.lock().unwrap().push((p, fi.hIcon as isize));
                PostMessageW(hw as HWND, WM_ICONS, 0, 0);
                continue;
            }
            if winrust_common::apps::id_of(&path).is_some() {
                fi.hIcon = shell_item_icon(&path) as _;
            } else if run {
                fi.hIcon = run::alias_row(&path).map_or(0, |row| shell_item_icon(&row)) as _;
            }
            if fi.hIcon.is_null() {
                let path = wide(&path);
                SHGetFileInfoW(path.as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
                if fi.hIcon.is_null() {
                    // no icon of its own (unregistered type, vanished file): the generic one for that extension
                    SHGetFileInfoW(path.as_ptr(), 0x80, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES);
                }
            }
            ICONS_DONE.lock().unwrap().push((p, fi.hIcon as isize));
            PostMessageW(hw as HWND, WM_ICONS, 0, 0); // each icon shows as soon as it is ready
        }
    });
}

/// The icon of a shell item that is no file ("shell:AppsFolder\<app id>"): the path form of SHGetFileInfoW does not
/// parse it, its item id list does. 0 = none. Runs on the icon worker (COM is initialized there).
pub(crate) unsafe fn shell_item_icon(name: &str) -> isize {
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::{SHGFI_PIDL, SHParseDisplayName}};
    let mut pidl = null_mut();
    if SHParseDisplayName(wide(name).as_ptr(), null_mut(), &mut pidl, 0, null_mut()) != 0 || pidl.is_null() {
        return 0;
    }
    let mut fi: SHFILEINFOW = zeroed();
    SHGetFileInfoW(pidl as *const u16, 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON);
    CoTaskMemFree(pidl as *const _);
    fi.hIcon as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_outside_the_start_menu_get_the_icon_of_their_type() {
        let menus = [r"c:\programdata\microsoft\windows\start menu\programs\".to_string(), r"c:\users\me\appdata\roaming\microsoft\windows\start menu\programs\".to_string()];
        for (path, ext) in [(r"C:\Users\me\Downloads\Invoice.LNK", ".LNK"), (r"D:\unpacked\site.url", ".url"), (r"C:\Users\me\Desktop\x.library-ms", ".library-ms"), (r"C:\Users\other\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\App.lnk", ".lnk"), (r"D:\Start Menu\Programs\App.lnk", ".lnk"), (r"C:\İ\a.scf", ".scf")] {
            assert_eq!(plain_icon_ext(path, &menus), Some(ext), "{path}");
        }
        for path in [r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Editor.lnk", r"C:\Users\Me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Tools\T.lnk", r"C:\Windows\notepad.exe", r"C:\Users\me\a.txt", r"C:\Users\me\lnk", "calc", "C:\\a.ln\u{212a}", ".url\u{e9}"] {
            assert_eq!(plain_icon_ext(path, &menus), None, "{path}");
        }
        // with no Start Menu known, no shortcut is read
        assert_eq!(plain_icon_ext(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Editor.lnk", &[]), Some(".lnk"));
    }

    #[test]
    fn an_answer_is_written_only_into_memory_of_this_process() {
        let mut here = [0u8; 64];
        assert!(writable(here.as_mut_ptr() as usize, here.len()));
        assert!(!writable(0, 16) && !writable(1, 16) && !writable(usize::MAX - 8, 16));
        static FIXED: [u8; 64] = [7; 64];
        assert!(!writable(FIXED.as_ptr() as usize, 16), "read-only data");
        assert!(!writable(here.as_mut_ptr() as usize, usize::MAX));
    }
}
