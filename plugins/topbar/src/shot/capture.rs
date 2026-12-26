use super::*;

use super::upload::{send};
use windows::Win32::UI::Shell::FOLDERID_Pictures;

/// PrtSc: the whole desktop (all monitors), saved and copied as the settings say. The system's own capture overlay
/// (ms-screenclip:) does not come up without explorer as the shell. Returns the saved file's path ("": clipboard only).
/// `topbar --shot` does the same from a command line.
pub(crate) unsafe fn screenshot() -> Option<String> {
    let prev = windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _); // real pixels of every monitor (#77)
    let (x, y, w, h) = (GetSystemMetrics(76), GetSystemMetrics(77), GetSystemMetrics(78), GetSystemMetrics(79)); // virtual screen
    let bmp = copy_screen(x, y, w, h);
    windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(prev);
    save_bitmap(bmp?, &window_name(GetForegroundWindow()), false)
}

/// Alt+PrtSc: only the window in front, without its shadow. The whole screen when there is no such window (the desktop).
pub(super) unsafe fn window_shot() -> Option<String> {
    let win = GetForegroundWindow();
    let mut class = [0u16; 32];
    let n = GetClassNameW(win, class.as_mut_ptr(), 32).max(0) as usize;
    if win.is_null() || ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..n]).as_str()) {
        return screenshot();
    }
    let prev = windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _);
    let mut r: RECT = zeroed();
    if DwmGetWindowAttribute(win, 9, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32) != 0 {
        GetWindowRect(win, &mut r); // DWMWA_EXTENDED_FRAME_BOUNDS failed
    }
    // a maximized window sticks out of its monitor: keep to what is on a screen
    r.left = r.left.max(GetSystemMetrics(76));
    r.top = r.top.max(GetSystemMetrics(77));
    r.right = r.right.min(GetSystemMetrics(76) + GetSystemMetrics(78));
    r.bottom = r.bottom.min(GetSystemMetrics(77) + GetSystemMetrics(79));
    let bmp = copy_screen(r.left, r.top, r.right - r.left, r.bottom - r.top);
    windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(prev);
    save_bitmap(bmp?, &window_name(win), false)
}

unsafe fn copy_screen(x: i32, y: i32, w: i32, h: i32) -> Option<HBITMAP> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let scr = GetDC(null_mut());
    if scr.is_null() {
        return None;
    }
    let mem = CreateCompatibleDC(scr);
    let bmp = CreateCompatibleBitmap(scr, w, h);
    if mem.is_null() || bmp.is_null() {
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mem.is_null() {
            DeleteDC(mem);
        }
        ReleaseDC(null_mut(), scr);
        return None;
    }
    let old = SelectObject(mem, bmp);
    BitBlt(mem, 0, 0, w, h, scr, x, y, SRCCOPY | 0x4000_0000); // CAPTUREBLT: layered windows (the wallpaper, overlays) too
    SelectObject(mem, old);
    DeleteDC(mem);
    ReleaseDC(null_mut(), scr);
    Some(bmp)
}

/// The program a window belongs to, as %window names it ("Discord").
pub(crate) unsafe fn window_name(win: HWND) -> String {
    std::path::Path::new(&crate::apps::exe_raw(win)).file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

pub(crate) fn cfg_file() -> PathBuf {
    appdata_file("topbar-shot.txt")
}

pub(crate) fn cfg() -> shotcfg::Cfg {
    // the user's own file: an elevated bar reads it link-safe, and nobody reads more than a settings file is long
    shotcfg::parse(&shotcfg::decode(&crate::trusted::read(cfg_file(), 1 << 20).unwrap_or_default(), ansi))
}

/// Text in the system's ANSI code page.
fn ansi(data: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    let mut wide = vec![0u16; data.len()]; // one unit per byte at most
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, data.as_ptr(), data.len() as i32, wide.as_mut_ptr(), wide.len() as i32) };
    String::from_utf16_lossy(&wide[..n.max(0) as usize])
}

/// The user's own folder `id`, wherever it was moved to; `name` in the profile when Windows does not say.
pub(crate) fn user_folder(id: &windows::core::GUID, name: &str) -> PathBuf {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath}};
    let moved = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().and_then(|p| {
            let path = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            path
        })
    };
    // the profile of the account, as Windows records it for the token (not %USERPROFILE%)
    let profile = winrust_common::launch::profile_dir();
    let standard = profile.as_deref().map(|p| p.join(name));
    let elevated = winrust_common::secure::elevated();
    // where the folder "was moved to" is a value of the user's registry: an elevated bar follows it only inside the profile
    moved.map(PathBuf::from).filter(|p| shotcfg::may_write_to(p, elevated, profile.as_deref())).or(standard).unwrap_or_else(|| PathBuf::from("\0"))
}

/// The folder screenshots go to. The one topbar-shot.txt names is a line any program of the user can write: an
/// elevated bar takes it only when it lies in the user's own profile (`shotcfg::may_write_to`), and the standard
/// folder otherwise, so the file cannot send an administrator's write anywhere else.
pub(crate) fn folder(c: &shotcfg::Cfg) -> PathBuf {
    let own = (!c.folder.is_empty()).then(|| PathBuf::from(&c.folder))
        .filter(|p| shotcfg::may_write_to(p, winrust_common::secure::elevated(), winrust_common::launch::profile_dir().as_deref()));
    own.unwrap_or_else(|| user_folder(&FOLDERID_Pictures, "Pictures").join("Screenshots"))
}

/// Creates the picture file `path` with `bytes`: never over a file that is there, and from an elevated bar never
/// through a link (no folder on the way may be a junction or a symlink). `AlreadyExists` when the name is taken.
pub(crate) fn write_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if winrust_common::secure::elevated() {
        return winrust_common::secure::write_new(path, bytes);
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::File::create_new(path)?;
    file.write_all(bytes).inspect_err(|_| _ = std::fs::remove_file(path))
}

/// Writes `bytes` under the first free name of the series "`stem`.`ext`", "`stem` (2).`ext`", ... in `dir`.
fn write_series(dir: &std::path::Path, stem: &str, ext: &str, bytes: &[u8]) -> Option<PathBuf> {
    for n in 1..1000 {
        let path = dir.join(if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") });
        match write_new(&path, bytes) {
            Ok(()) => return Some(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue, // a series within one second must not overwrite itself
            Err(_) => return None,
        }
    }
    None
}

/// Saves a screen bitmap to the folder, puts it on the clipboard (which then owns it) and uploads it, each as the
/// settings say. Returns the file's path ("": none wanted) when anything worked, None also when a wanted file was not
/// written: the bar is told that itself. `app`: what %window stands for. `file`: the user asked for one, whatever the settings say.
pub(crate) unsafe fn save_bitmap(bmp: HBITMAP, app: &str, file: bool) -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    let mut t: SYSTEMTIME = zeroed();
    GetLocalTime(&mut t);
    let c = cfg();
    let (ext, mime) = [("png", "image/png"), ("jpg", "image/jpeg"), ("webp", "image/webp")][opt(Opt::ShotFormat).min(2) as usize];
    let stem = shotcfg::file_name(&c.name, [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond], app);
    let (disk, upload) = (file || opt(Opt::ShotNoFile) == 0, opt(Opt::ShotUpload) != 0);
    let mut saved = String::new();
    let mut sent = false;
    // The picture is encoded in memory once. What is uploaded is those bytes, never a file read back from a folder
    // other programs can change in between, and an upload without a file writes none at all.
    if (disk || upload) && let Some(bytes) = encode_bytes(bmp, ext) {
        if disk && let Some(path) = write_series(&folder(&c), &stem, ext, &bytes) {
            saved = path.to_string_lossy().into_owned();
        }
        if upload && (!disk || !saved.is_empty()) {
            send(c, format!("{stem}.{ext}"), mime, bytes);
            sent = true;
        }
    }
    let mut clip = false;
    if (opt(Opt::ShotNoClip) == 0 || !disk) && crate::hist::open_clipboard(BAR.load(Relaxed) as HWND) {
        EmptyClipboard();
        clip = !SetClipboardData(2, bmp as _).is_null(); // CF_BITMAP: the clipboard owns the bitmap from here on
        CloseClipboard();
    }
    if !clip {
        DeleteObject(bmp);
    }
    // posted: the bar says it after whatever the caller says about a None
    shotcfg::outcome(disk, saved, clip, sent).unwrap_or_else(|on_clipboard| {
        PostMessageW(BAR.load(Relaxed) as HWND, SNIP, 12, on_clipboard as isize);
        None
    })
}

/// Puts `bmp` directly on the clipboard (`CF_BITMAP`, which takes ownership on success; frees it on failure).
pub(crate) unsafe fn copy_bitmap(bmp: HBITMAP) -> bool {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    let mut ok = false;
    if crate::hist::open_clipboard(BAR.load(Relaxed) as HWND) {
        EmptyClipboard();
        ok = !SetClipboardData(2, bmp as _).is_null();
        CloseClipboard();
    }
    if !ok {
        DeleteObject(bmp);
    }
    ok
}

/// Writes the picture to `path`, a file the user named in a dialog (and may have chosen to replace) or a new one of
/// the temp folder. From an elevated bar the write is link-safe (`trusted::write`).
pub(crate) unsafe fn encode(bmp: HBITMAP, path: &std::path::Path, ext: &str) -> bool {
    encode_bytes(bmp, ext).is_some_and(|bytes| crate::trusted::write(path, bytes).is_ok())
}

/// The picture as the bytes of a png, jpg or webp file. GDI+ writes into a stream in memory: it is given no path.
pub(crate) unsafe fn encode_bytes(bmp: HBITMAP, ext: &str) -> Option<Vec<u8>> {
    use windows::Win32::{Foundation::HGLOBAL, System::Com::{STREAM_SEEK_END, STREAM_SEEK_SET, StructuredStorage::CreateStreamOnHGlobal}};
    use windows_sys::Win32::Graphics::GdiPlus::{EncoderParameter, EncoderParameters, GdipCreateBitmapFromHBITMAP, GdipDisposeImage, GdipSaveImageToStream, GpBitmap, GpImage};
    if ext == "webp" {
        return webp(bmp);
    }
    let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).ok()?;
    let mut gb: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromHBITMAP(bmp, null_mut(), &mut gb) != 0 || gb.is_null() {
        return None;
    }
    let jpg = ext == "jpg";
    let codec = windows_sys::core::GUID { data1: if jpg { 0x557c_f401 } else { 0x557c_f406 }, data2: 0x1a04, data3: 0x11d3, data4: [0x9a, 0x73, 0x00, 0x00, 0xf8, 0x1e, 0xf3, 0x2e] };
    let mut quality: u32 = match opt(Opt::ShotQuality) { 0 => 90, q => q };
    let params = EncoderParameters {
        Count: 1,
        Parameter: [EncoderParameter {
            Guid: windows_sys::core::GUID { data1: 0x1d5b_e4b5, data2: 0xfa4a, data3: 0x452d, data4: [0x9c, 0xdd, 0x5d, 0xb3, 0x51, 0x05, 0xe7, 0xeb] }, // quality
            NumberOfValues: 1,
            Type: 4, // a long
            Value: &mut quality as *mut u32 as _,
        }],
    };
    let ok = GdipSaveImageToStream(gb as *mut GpImage, windows::core::Interface::as_raw(&stream), &codec, if jpg { &params } else { null() }) == 0;
    GdipDisposeImage(gb as *mut GpImage);
    if !ok {
        return None;
    }
    let mut len = 0u64;
    stream.Seek(0, STREAM_SEEK_END, Some(&mut len)).ok()?;
    stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
    // a screen's picture: far below this, and the length must fit the one read
    let len = u32::try_from(len).ok().filter(|&n| n > 0 && n <= 1 << 30)?;
    let mut bytes = vec![0u8; len as usize];
    let mut got = 0u32;
    (stream.Read(bytes.as_mut_ptr().cast(), len, Some(&mut got)).is_ok() && got == len).then_some(bytes)
}

/// Lossless WebP (GDI+ has no encoder for it).
unsafe fn webp(bmp: HBITMAP) -> Option<Vec<u8>> {
    let mut b: BITMAP = zeroed();
    if GetObjectW(bmp as _, size_of::<BITMAP>() as i32, &mut b as *mut _ as *mut _) == 0 {
        return None;
    }
    let (w, h) = (b.bmWidth, b.bmHeight);
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..zeroed() };
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let dc = GetDC(null_mut());
    let lines = GetDIBits(dc, bmp, 0, h as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
    ReleaseDC(null_mut(), dc);
    let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let mut out = Vec::new();
    (lines == h && image_webp::WebPEncoder::new(&mut out).encode(&rgb, w as u32, h as u32, image_webp::ColorType::Rgb8).is_ok()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GDI+ writes the picture into memory: the bytes are a whole file of the asked kind.
    #[test]
    fn a_bitmap_is_encoded_in_memory_as_png_jpg_and_webp() {
        unsafe {
            let (mut tok, mut inp): (usize, GdiplusStartupInput) = (0, zeroed());
            inp.GdiplusVersion = 1;
            assert_eq!(GdiplusStartup(&mut tok, &inp, null_mut()), 0);
            let dc = GetDC(null_mut());
            let bmp = CreateCompatibleBitmap(dc, 8, 6);
            ReleaseDC(null_mut(), dc);
            assert!(!bmp.is_null());
            let png = encode_bytes(bmp, "png").expect("png");
            assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) && png.ends_with(&[b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]));
            let jpg = encode_bytes(bmp, "jpg").expect("jpg");
            assert!(jpg.starts_with(&[0xFF, 0xD8]) && jpg.ends_with(&[0xFF, 0xD9]));
            let webp = encode_bytes(bmp, "webp").expect("webp");
            assert!(webp.starts_with(b"RIFF") && &webp[8..12] == b"WEBP");
            DeleteObject(bmp);
        }
    }

    /// A picture never replaces a file that is there: the series goes on to the next free name.
    #[test]
    fn a_series_of_pictures_takes_free_names_and_overwrites_nothing() {
        let dir = std::env::temp_dir().join(format!("winrust-shot-series-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = write_series(&dir, "Shot", "png", b"one").expect("first");
        let second = write_series(&dir, "Shot", "png", b"two").expect("second");
        assert_eq!(first, dir.join("Shot.png"));
        assert_eq!(second, dir.join("Shot (2).png"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(write_new(&first, b"three").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
