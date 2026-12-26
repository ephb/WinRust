//! The right-click menu, and what is done with the file shown: copy, show in its folder, Recycle Bin.
use crate::{APP, decode::Img, load, wide, wndproc::{KeyAction, run}};
use std::{os::windows::ffi::OsStrExt, path::{Path, PathBuf}, ptr::null};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER, ClientToScreen},
    System::{DataExchange::*, Memory::*},
    UI::{
        Shell::{DROPFILES, FO_DELETE, FOF_ALLOWUNDO, SHFILEOPSTRUCTW, SHFileOperationW},
        WindowsAndMessaging::*,
    },
};
use winrust_common::{shortcuts::{self, Action}, t};

/// The file on screen. The previous picture stays there while the next one decodes: nothing may be done with one not shown yet.
fn shown() -> Option<PathBuf> {
    APP.with_borrow(|a| a.files.get(a.idx).filter(|_| a.note != "...").cloned())
}

/// The list SHFileOperation takes: the path exactly as the file system has it (a name need not be valid UTF-16, and a
/// changed name would be another file), ended by a double NUL.
pub(crate) fn delete_list(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0, 0]).collect()
}

/// Moves the current file to the Recycle Bin and shows the next picture. Windows asks before that only when its
/// "display delete confirmation" setting is on, which it is not by default; a key held down deletes one picture
/// (`allow_key_event`). Only a file goes: a folder that happens to be named like a picture stays.
pub(crate) fn delete_current(hwnd: HWND) {
    let Some(p) = shown() else { return };
    if !std::fs::metadata(&p).is_ok_and(|m| m.is_file()) {
        return;
    }
    let from = delete_list(&p);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    (op.hwnd, op.wFunc, op.pFrom, op.fFlags) = (hwnd, FO_DELETE, from.as_ptr(), FOF_ALLOWUNDO as u16);
    if unsafe { SHFileOperationW(&mut op) } == 0 && op.fAnyOperationsAborted == 0 {
        APP.with_borrow_mut(|a| {
            a.files.remove(a.idx);
            a.idx = a.idx.min(a.files.len().saturating_sub(1));
            a.img = None;
        });
        load(hwnd);
    }
}

pub(crate) fn reveal() {
    if let Some(p) = shown() {
        winrust_common::reveal(&p.to_string_lossy());
    }
}

/// `lp`: the screen point, or -1 from the keyboard (the middle of the window then).
pub(crate) fn open(hwnd: HWND, lp: LPARAM) {
    if shown().is_none() {
        return;
    }
    let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: (lp >> 16) as i16 as i32 };
    if lp as i32 == -1 {
        let mut rc: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetClientRect(hwnd, &mut rc) };
        pt = POINT { x: rc.right / 2, y: rc.bottom / 2 };
        unsafe { ClientToScreen(hwnd, &mut pt) };
    }
    let picture = APP.with_borrow(|a| a.img.is_some());
    let own = |a: Action| {
        let key = shortcuts::get(a);
        if key.is_none() { a.label().to_string() } else { format!("{}\t{}", a.label(), key.format()) }
    };
    let copy = t!("Копировать\tCtrl+C", "Copy\tCtrl+C", ja: "コピー\tCtrl+C", pt: "Copiar\tCtrl+C", zh: "复制\tCtrl+C", es: "Copiar\tCtrl+C", de: "Kopieren\tStrg+C", fr: "Copier\tCtrl+C", tr: "Kopyala\tCtrl+C", tw: "複製\tCtrl+C", uk: "Копіювати\tCtrl+C");
    let folder = t!("Открыть расположение файла", "Open file location", ja: "ファイルの場所を開く", pt: "Abrir local do arquivo", zh: "打开文件所在的位置", es: "Abrir ubicación del archivo", de: "Dateispeicherort öffnen", fr: "Ouvrir l’emplacement du fichier", tr: "Dosya konumunu aç", tw: "開啟檔案位置", uk: "Відкрити розташування файлу");
    // None: a line between two groups; `false`: greyed without a picture
    let items = [
        Some((KeyAction::Copy, copy.to_string(), true)),
        Some((KeyAction::Reveal, folder.to_string(), true)),
        None,
        Some((KeyAction::ActualSize, own(Action::PhotoActualSize), picture)),
        Some((KeyAction::Fit, own(Action::PhotoFit), picture)),
        Some((KeyAction::Rotate(true), own(Action::PhotoRotateCw), picture)),
        Some((KeyAction::Rotate(false), own(Action::PhotoRotateCcw), picture)),
        None,
        Some((KeyAction::Delete, own(Action::PhotoDelete), true)),
    ];
    let cmd = unsafe {
        let m = CreatePopupMenu();
        for (i, item) in items.iter().enumerate() {
            match item {
                Some((_, label, on)) => AppendMenuW(m, MF_STRING | if *on { 0 } else { MF_GRAYED }, i + 1, wide(label).as_ptr()),
                None => AppendMenuW(m, MF_SEPARATOR, 0, null()),
            };
        }
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
        DestroyMenu(m);
        cmd as usize
    };
    if let Some(Some((act, ..))) = cmd.checked_sub(1).and_then(|i| items.get(i)) {
        run(hwnd, *act);
    }
}

/// The file for programs that take files (a folder, a chat), and its pixels as shown for those that take a picture.
pub(crate) fn copy(hwnd: HWND) {
    let Some(path) = shown() else { return };
    let img = APP.with_borrow(|a| a.img.clone());
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return;
        }
        EmptyClipboard();
        put(CF_HDROP, &[&drop_files(&path)]);
        if let Some(i) = img {
            let (head, rows) = dib(&i);
            put(CF_DIB, &[&[&head[..]], &rows[..]].concat());
        }
        CloseClipboard();
    }
}

const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;

/// Gives the open clipboard one block made of `parts`, without joining them first: a photo has hundreds of megabytes.
unsafe fn put(format: u32, parts: &[&[u8]]) {
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, parts.iter().map(|p| p.len()).sum());
        let mut to = GlobalLock(block).cast::<u8>();
        if to.is_null() {
            GlobalFree(block);
            return;
        }
        for p in parts {
            to.copy_from_nonoverlapping(p.as_ptr(), p.len());
            to = to.add(p.len());
        }
        GlobalUnlock(block);
        if SetClipboardData(format, block).is_null() {
            GlobalFree(block); // else the clipboard owns it from here on
        }
    }
}

/// CF_HDROP: the header, then the path as UTF-16 with two NULs.
fn drop_files(path: &Path) -> Vec<u8> {
    let head = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, pt: POINT { x: 0, y: 0 }, fNC: 0, fWide: 1 };
    let mut b = unsafe { std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of::<DROPFILES>()) }.to_vec();
    b.extend(path.as_os_str().encode_wide().chain([0, 0]).flat_map(u16::to_le_bytes));
    b
}

/// CF_DIB: the header and the rows, the lowest one first.
fn dib(i: &Img) -> ([u8; size_of::<BITMAPINFOHEADER>()], Vec<&[u8]>) {
    let mut head: BITMAPINFOHEADER = unsafe { std::mem::zeroed() };
    (head.biSize, head.biWidth, head.biHeight) = (size_of::<BITMAPINFOHEADER>() as u32, i.w, i.h);
    (head.biPlanes, head.biBitCount, head.biCompression) = (1, 32, BI_RGB);
    (unsafe { std::mem::transmute::<BITMAPINFOHEADER, [u8; size_of::<BITMAPINFOHEADER>()]>(head) }, i.bgra.chunks_exact(i.w as usize * 4).rev().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_to_delete_is_named_exactly_as_it_is() {
        use std::os::windows::ffi::OsStringExt;
        assert_eq!(delete_list(Path::new(r"C:\é.png")), "C:\\é.png\0\0".encode_utf16().collect::<Vec<_>>());
        // half a surrogate pair is a legal file name: it must not turn into U+FFFD, the name of another file
        let odd: Vec<u16> = "C:\\a".encode_utf16().chain([0xD800]).chain(".jpg".encode_utf16()).collect();
        let list = delete_list(Path::new(&std::ffi::OsString::from_wide(&odd)));
        assert_eq!(list, [&odd[..], &[0, 0]].concat());
        assert!(!list.contains(&0xFFFD));
    }

    #[test]
    fn a_folder_named_like_a_picture_is_not_in_the_album() {
        let dir = std::env::temp_dir().join(format!("photoview-album-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("holiday.jpg")).unwrap();
        std::fs::write(dir.join("real.jpg"), b"x").unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(crate::is_file_entry).map(|e| e.file_name()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, ["real.jpg"]);
    }

    #[test]
    fn a_copied_file_is_a_list_of_one_path() {
        let b = drop_files(Path::new(r"C:\é.png"));
        assert_eq!((b[0], b[16]), (20, 1)); // where the list starts, UTF-16
        let text: Vec<u16> = b[20..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&text).unwrap(), "C:\\é.png\0\0");
    }

    #[test]
    fn copied_pixels_start_with_the_lowest_row() {
        let i = Img { w: 1, h: 2, bgra: vec![1, 2, 3, 255, 4, 5, 6, 255] };
        let (head, rows) = dib(&i);
        assert_eq!((head[0], head[4], head[8], head[14]), (40, 1, 2, 32));
        assert_eq!(rows, [[4, 5, 6, 255], [1, 2, 3, 255]]);
    }
}
