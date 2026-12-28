//! Plain text on the clipboard.
use std::ffi::c_void;
use windows::{core::*, Win32::{Foundation::*, System::{DataExchange::IsClipboardFormatAvailable, Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock}, Ole::CF_UNICODETEXT}}};

/// Plain text on the clipboard ("Copy as path").
pub fn clip_text(h: *mut c_void, text: &str) -> Result<()> {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(Some(HWND(h)))?;
        let put = (|| {
            EmptyClipboard()?;
            let hg = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let to = GlobalLock(hg) as *mut u16;
            if to.is_null() {
                let _ = GlobalFree(Some(hg));
                return Err(E_OUTOFMEMORY.into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), to, wide.len());
            let _ = GlobalUnlock(hg);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hg.0)))?; // the clipboard owns the memory from here
            Ok(())
        })();
        let _ = CloseClipboard();
        put
    }
}

/// The text on the clipboard. Waits for a program that holds the clipboard or is slow to give the text: for worker threads.
pub fn clip_text_get() -> Option<String> {
    use windows::Win32::System::{DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard}, Memory::GlobalSize};
    unsafe {
        IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).ok()?;
        let mut tries = 0;
        while OpenClipboard(None).is_err() {
            tries += 1;
            if tries == 10 { return None; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|data| {
            let hg = HGLOBAL(data.0);
            let p = GlobalLock(hg) as *const u16;
            if p.is_null() { return None; }
            let units = std::slice::from_raw_parts(p, GlobalSize(hg) / 2);
            let text = units.split(|&c| c == 0).next().map(String::from_utf16_lossy);
            let _ = GlobalUnlock(hg);
            text
        });
        let _ = CloseClipboard();
        text
    }
}
