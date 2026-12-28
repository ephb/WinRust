//! UI, sans, Oxid, and icon font selection and private font loading.
use super::{Cached, GlassCfg, Style, broadcast, data_dir, glass::GLASS, glass_cfg, glass_text, parse_glass, storage::{clear_file_in, read_file_or_missing_in, write_file_in}, style};
use std::{path::{Path, PathBuf}, sync::atomic::Ordering::Relaxed};


fn font_file(name: &str) -> bool {
    PathBuf::from(crate::launch::windows_dir()).join("Fonts").join(name).is_file()
}

/// The longest name a font can have: LF_FACESIZE (32) UTF-16 units with the closing zero.
const MAX_FACE: usize = 31;

/// Extracts the target font face from a Windows `FontSubstitutes` value (stripping any `,charset` suffix). None for
/// what cannot be a font's name: longer than Windows allows one, or with a control character in it. The text may come
/// from a file every local user can write (`ui-font.txt`).
pub(super) fn parse_font_substitute(raw: &str) -> Option<&str> {
    let face = raw.split(',').next().unwrap_or("").trim();
    let plain = face.encode_utf16().take(MAX_FACE + 1).count() <= MAX_FACE && !face.chars().any(char::is_control);
    (plain && !face.is_empty() && !face.eq_ignore_ascii_case("Segoe UI")).then_some(face)
}

/// Custom system UI font configured by the user via `FontSubstitutes["Segoe UI"]`, if any.
/// Returned directly so GDI+, DirectWrite, and Windows 11's `Segoe UI Variable Text` path honor it too.
pub fn system_font_substitute() -> Option<&'static str> {
    static F: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let raw = crate::reg::get_text(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\FontSubstitutes", "Segoe UI")?;
        parse_font_substitute(&raw).map(str::to_string)
    })
    .as_deref()
}

static CUSTOM_FONT: Cached<Option<String>> = Cached::new("ui-font.txt", None);

/// Custom UI font explicitly chosen in WinRust Settings (%ProgramData%\WinRust\ui-font.txt), re-read once a second.
pub fn custom_ui_font() -> Option<String> {
    CUSTOM_FONT.get(|t| t.and_then(|s| parse_font_substitute(s).map(str::to_string)))
}

/// How many different font names one process keeps for good. A person tries a handful; the name can also come from a
/// file every local user may rewrite, and what is handed out as `&'static str` is never freed.
const MAX_FACES: usize = 64;

/// The name as a `&'static str`: one kept copy per distinct name, at most `MAX_FACES` of at most `MAX_FACE` units
/// each. A name past that is not kept: the Windows font is used instead.
fn intern_face(face: &str) -> &'static str {
    static INTERNED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    intern_in(&mut INTERNED.lock().unwrap_or_else(|e| e.into_inner()), face).unwrap_or("Segoe UI")
}

fn intern_in(list: &mut Vec<&'static str>, face: &str) -> Option<&'static str> {
    if let Some(&s) = list.iter().find(|&&s| s == face) {
        return Some(s);
    }
    if list.len() >= MAX_FACES || face.encode_utf16().count() > MAX_FACE {
        return None;
    }
    let leaked: &'static str = Box::leak(face.to_string().into_boxed_str());
    list.push(leaked);
    Some(leaked)
}

pub(super) fn set_custom_ui_font_in(
    dir: Option<&Path>,
    font_cache: &Cached<Option<String>>,
    glass_cache: &Cached<GlassCfg>,
    face: &str,
) -> Result<(), String> {
    let clean = parse_font_substitute(face).map(str::to_string);
    // Read now, not from the cache: after a failed read that holds the defaults, and writing them would lose the Oxid settings.
    let glass = dir.and_then(|d| read_file_or_missing_in(d, "glass.txt").ok()).map(|t| parse_glass(&t));
    match &clean {
        Some(name) => write_file_in(dir, "ui-font.txt", name).map_err(|e| e.to_string())?,
        None => clear_file_in(dir, "ui-font.txt").map_err(|e| e.to_string())?,
    }
    let next_font = match (&clean, glass.map(|g| g.font)) {
        (Some(_), Some(f)) if f != 3 => Some(3),
        (None, Some(3)) => Some(0),
        _ => None,
    };
    if let (Some(mut g), Some(f)) = (glass, next_font) {
        g.font = f;
        if write_file_in(dir, "glass.txt", &glass_text(&g)).is_ok() {
            glass_cache.store(g);
        }
    }
    font_cache.store(clean);
    Ok(())
}

/// Sets (or clears when empty) the custom UI font. When setting a custom font, also switches Oxid's font selector
/// to `3` ("Other") so both settings apps stay in sync, and broadcasts `msg()` for instant repaint.
pub fn set_custom_ui_font(face: &str) -> Result<(), String> {
    set_custom_ui_font_in(data_dir().as_deref(), &CUSTOM_FONT, &GLASS, face)?;
    broadcast();
    Ok(())
}

// The message font is a per-user setting. Changing it via SPI_SETNONCLIENTMETRICS does not
// create a machine-wide FontSubstitutes entry. Keep the Win32 call out of the paint path.
static WINDOWS_FACE: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

pub(super) fn message_face(name: &[u16]) -> Option<String> {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let name = String::from_utf16(&name[..end]).ok()?;
    let face = name.trim();
    // A vertical CJK face would rotate horizontal labels.
    (!face.is_empty() && !face.starts_with('@')).then(|| face.to_owned())
}

fn windows_message_face() -> Option<&'static str> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW};
    let size = size_of::<NONCLIENTMETRICSW>() as u32;
    let mut metrics = NONCLIENTMETRICSW { cbSize: size, ..Default::default() };
    if unsafe { SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, size, (&raw mut metrics).cast(), 0) } == 0 {
        return None;
    }
    message_face(&metrics.lfMessageFont.lfFaceName).as_deref().map(intern_face)
}

fn windows_face() -> &'static str {
    let mut face = WINDOWS_FACE.lock().unwrap_or_else(|e| e.into_inner());
    face.get_or_insert_with(|| system_font_substitute().or_else(windows_message_face).unwrap_or("Segoe UI"))
}

/// Keep explicit WinRust and FontSubstitutes overrides. Use the Windows message font otherwise,
/// retaining the variable face on Windows 11 for the stock Segoe UI setting.
pub fn sans_face() -> &'static str {
    if let Some(custom) = custom_ui_font() {
        return intern_face(&custom);
    }
    static VARIABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let face = windows_face();
    if face.eq_ignore_ascii_case("Segoe UI") && *VARIABLE.get_or_init(|| font_file("SegUIVar.ttf")) { "Segoe UI Variable Text" } else { face }
}

/// The macOS style's font: explicit WinRust Settings font when `font == 3` ("Other"), else Inter (the open-source
/// face closest to Apple's San Francisco) when it is installed, else the Windows sans.
pub fn mac_face() -> &'static str {
    if let Some(custom) = custom_ui_font() {
        return intern_face(&custom);
    }
    match glass_cfg().font {
        1 if font_file("SegUIVar.ttf") => return "Segoe UI Variable Text",
        1 => return sans_face(),
        2 => return windows_face(),
        _ => {}
    }
    if let Some(sub) = system_font_substitute() {
        return sub;
    }
    static F: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let user = crate::launch::local_app_data_dir().map(|p| p.join(r"Microsoft\Windows\Fonts\InterVariable.ttf"));
        if font_file("InterVariable.ttf") || PRIVATE_INTER.load(Relaxed) || user.is_some_and(|p| p.is_file()) { "Inter Variable Text" } else { sans_face() }
    })
}

static PRIVATE_INTER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Loads the fonts that sit next to the program (InterVariable.ttf) for this process only; call before the first paint.
pub fn load_private_fonts() {
    use windows_sys::Win32::Graphics::Gdi::{AddFontResourceExW, FR_PRIVATE};
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) else { return };
    let f = dir.join("InterVariable.ttf");
    if f.is_file() {
        let w: Vec<u16> = f.to_string_lossy().encode_utf16().chain([0]).collect();
        if unsafe { AddFontResourceExW(w.as_ptr(), FR_PRIVATE, std::ptr::null()) } > 0 {
            PRIVATE_INTER.store(true, Relaxed);
        }
    }
}

/// The UI font of the current style.
pub fn ui_face() -> &'static str {
    match style() {
        s if s.mono() => "Consolas",
        Style::Win98 => "Tahoma",
        Style::Mac => mac_face(),
        s if s.win10() => custom_ui_font().map_or_else(windows_face, |f| intern_face(&f)), // not Windows 11's variable face
        _ => sans_face(),
    }
}

/// Puts DWM's frosted glass behind `hwnd` (`tint` a COLORREF laid over the blur with `alpha` 0..255), or takes it off
/// (`alpha` None). GDI paints alpha 0, so DWM adds the painted colours onto the blur: black stays clear glass, white
/// text stays white. Undocumented (user32!SetWindowCompositionAttribute) but stable since Windows 10 1803; does nothing
/// The icon font: Segoe Fluent Icons (Windows 11, same code points) or Segoe MDL2 Assets.
pub fn icon_face() -> &'static str {
    static F: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    F.get_or_init(|| if font_file("SegoeIcons.ttf") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" })
}


pub(super) fn invalidate_fonts() {
    CUSTOM_FONT.invalidate();
    *WINDOWS_FACE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_name_is_as_long_as_windows_allows_and_no_longer() {
        assert_eq!(parse_font_substitute(" Inter , 204"), Some("Inter"));
        assert_eq!(parse_font_substitute("segoe ui"), None);
        assert_eq!(parse_font_substitute(""), None);
        let longest = "x".repeat(MAX_FACE);
        assert_eq!(parse_font_substitute(&longest), Some(longest.as_str()));
        assert_eq!(parse_font_substitute(&"x".repeat(MAX_FACE + 1)), None);
        assert_eq!(parse_font_substitute(&"x".repeat(1 << 20)), None, "a megabyte of name");
        assert_eq!(parse_font_substitute(&"\u{1F600}".repeat(16)), None, "counted in UTF-16 units");
        assert_eq!(parse_font_substitute(&"\u{4E2D}".repeat(MAX_FACE)).map(|f| f.chars().count()), Some(MAX_FACE));
        assert_eq!(parse_font_substitute("Inter\u{7}Bold"), None, "a control character");
        assert_eq!(parse_font_substitute("Inter\nBold"), None);
    }

    #[test]
    fn only_so_many_font_names_are_kept() {
        let mut list = Vec::new();
        let first = intern_in(&mut list, "Face 0").unwrap();
        assert!(std::ptr::eq(first, intern_in(&mut list, "Face 0").unwrap()), "one copy per name");
        for i in 1..MAX_FACES {
            assert!(intern_in(&mut list, &format!("Face {i}")).is_some());
        }
        assert_eq!(intern_in(&mut list, "One more"), None);
        assert_eq!(intern_in(&mut list, "Face 7"), Some("Face 7"), "a kept name is still found");
        assert_eq!(list.len(), MAX_FACES);
        assert_eq!(intern_in(&mut Vec::new(), &"x".repeat(MAX_FACE + 1)), None);
    }
}
