//! What the two Windows 10 styles add to a flat, square palette: the user's accent colour, the taskbar's own light or
//! dark (Windows' "system" mode, dark unless the user made it light), and the style a new installation starts with.
use super::{Pal, Style, bar_style, mix, rgb, storage::has_file, style, windows_looks::windows_is_light, write_file};
use std::{
    io,
    ptr::null_mut,
    sync::atomic::{AtomicPtr, AtomicU8, AtomicU32, Ordering::Relaxed},
};

/// Windows 10's default accent, for a user who has none.
const DEFAULT: u32 = rgb(0, 120, 215);
const UNREAD: u32 = u32::MAX;

static ACCENT: AtomicU32 = AtomicU32::new(UNREAD); // as Windows has it; read when a Windows 10 style is first drawn
static SHOWN: [AtomicPtr<Pal>; 2] = [const { AtomicPtr::new(null_mut()) }; 2]; // the palettes with it: dark, light

/// Which mode the taskbar is in; `OFF` in every program but the bar.
static TASKBAR: AtomicU8 = AtomicU8::new(OFF);
const OFF: u8 = 0;
const DARK: u8 = 1;
const LIGHT: u8 = 2;

impl Style {
    /// Windows 10, light or dark: flat, square, no gradients.
    pub fn win10(self) -> bool {
        matches!(self, Style::Win10Light | Style::Win10Dark)
    }
}

/// WCAG contrast of two colours.
fn contrast(a: u32, b: u32) -> f32 {
    let luminance = |c: u32| {
        let part = |shift: u32| {
            let v = ((c >> shift) & 255) as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(0) + 0.7152 * part(8) + 0.0722 * part(16)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The accent as drawn on `bg`: Windows' own, moved just as far towards white (dark) or black (light) as text and thin
/// lines in it need to be seen. Windows does the same with its lighter and darker shades of the accent.
fn visible(accent: u32, bg: u32, light: bool) -> u32 {
    let (end, least) = if light { (0, 3.0) } else { (rgb(255, 255, 255), 4.5) };
    (0..=20).map(|i| mix(accent, end, i as f32 / 20.0)).find(|&c| contrast(c, bg) >= least).unwrap_or(end)
}

/// Black or white on the accent, by the rule Windows itself uses.
pub(super) fn ink_on(accent: u32) -> u32 {
    let (r, g, b) = (accent & 255, accent >> 8 & 255, accent >> 16 & 255);
    if 5 * g + 2 * r + b <= 8 * 128 { rgb(255, 255, 255) } else { 0 }
}

fn read_accent() -> u32 {
    // 0xAABBGGRR: a COLORREF under the alpha
    crate::reg::get_dword(r"HKCU\Software\Microsoft\Windows\DWM", "AccentColor").map_or(DEFAULT, |c| c & 0x00FF_FFFF)
}

/// The palette `stock` of style `s` with the user's accent in it; any other style's comes back as it is.
pub(super) fn with_accent(s: Style, stock: &'static Pal) -> &'static Pal {
    if !s.win10() { return stock; }
    let slot = &SHOWN[s.light() as usize];
    // SAFETY: only ever null or a palette leaked below
    if let Some(p) = unsafe { slot.load(Relaxed).as_ref() } { return p; }
    if ACCENT.load(Relaxed) == UNREAD { ACCENT.store(read_accent(), Relaxed); }
    // leaked: pal() hands out a reference, and an accent changes a handful of times at most
    let p: &'static Pal = Box::leak(Box::new(Pal { accent: visible(ACCENT.load(Relaxed), stock.bg, s.light()), ..*stock }));
    slot.store(p as *const Pal as *mut Pal, Relaxed);
    p
}

fn read_taskbar() -> u8 {
    let light = crate::reg::get_dword(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme");
    if light.unwrap_or(0) != 0 { LIGHT } else { DARK }
}

/// Called once by the bar: with the light Windows 10 style, this program follows Windows' mode for the taskbar and Start
/// instead of the one for apps. That one is dark by default, so the taskbar is dark under light windows.
pub fn follow_taskbar_mode() {
    TASKBAR.store(read_taskbar(), Relaxed);
}

/// The style this program draws for the shared style `s`.
pub(super) fn shown(s: Style) -> Style {
    if s == Style::Win10Light && TASKBAR.load(Relaxed) == DARK { Style::Win10Dark } else { s }
}

/// Reads again what came from Windows, if it was ever used: whether this program looks different now.
pub(super) fn refresh() -> bool {
    let mut changed = false;
    if ACCENT.load(Relaxed) != UNREAD {
        let now = read_accent();
        if ACCENT.swap(now, Relaxed) != now {
            SHOWN.iter().for_each(|p| p.store(null_mut(), Relaxed));
            changed = true;
        }
    }
    if TASKBAR.load(Relaxed) != OFF && bar_style().win10() {
        let now = read_taskbar();
        changed |= TASKBAR.swap(now, Relaxed) != now;
    }
    changed && style().win10()
}

/// The style of a new installation: Windows 10's on Windows 10 (light or dark as its apps are), else the normal one.
pub fn fresh_style() -> Style {
    fresh_on(crate::windows_build(), windows_is_light)
}

fn fresh_on(build: u32, light: impl FnOnce() -> bool) -> Style {
    match build {
        1..22000 => if light() { Style::Win10Light } else { Style::Win10Dark },
        _ => Style::Normal,
    }
}

/// For the installer, on a first installation only: writes `fresh_style` unless a style was chosen before. An update must
/// not call it: an empty style.txt there means somebody who has been living with the normal style.
pub fn start_fresh() -> io::Result<()> {
    if has_file("style.txt") || has_file("windows-looks.txt") { return Ok(()); }
    match fresh_style() {
        Style::Normal => Ok(()),
        s => write_file("style.txt", s.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ALL, Corners, OwnStyle, PALS, corners::square_with};
    use super::*;

    fn stock(s: Style) -> &'static Pal {
        &PALS[ALL.iter().position(|&v| v == s).unwrap()]
    }

    #[test]
    fn the_pair_is_square_flat_and_one_of_each_mode() {
        assert_eq!((Style::parse("WIN10-LIGHT"), Style::parse("win10-dark")), (Style::Win10Light, Style::Win10Dark));
        assert_eq!(OwnStyle::parse("win10-dark"), OwnStyle::Fixed(Style::Win10Dark));
        assert!(Style::Win10Light.light() && !Style::Win10Dark.light());
        for s in ALL {
            assert_eq!(s.win10(), s.name().starts_with("win10-"), "{s:?}");
            if s.win10() {
                assert!(square_with(s, Corners::Style) && square_with(s, Corners::Square) && !square_with(s, Corners::Round));
                assert!(!s.beta() && !s.glass() && !s.mono() && s.glows().is_none());
            }
        }
    }

    #[test]
    fn the_palettes_are_windows_10s_greys() {
        let (l, d) = (stock(Style::Win10Light), stock(Style::Win10Dark));
        assert_eq!((l.bg, l.line, l.text), (rgb(240, 240, 240), rgb(204, 204, 204), 0));
        assert_eq!((d.bg, d.line, d.text), (rgb(31, 31, 31), rgb(63, 63, 63), rgb(255, 255, 255)));
        for p in [l, d] {
            assert!(contrast(p.text, p.active) >= 7.0 && contrast(p.dim, p.bg) >= 4.5 && contrast(p.dim, p.hover) >= 4.5);
        }
        // the stock accents are what the default one becomes
        assert_eq!(l.accent, visible(DEFAULT, l.bg, true));
        assert_eq!(d.accent, visible(DEFAULT, d.bg, false));
    }

    #[test]
    fn any_accent_stays_visible_and_a_good_one_stays_itself() {
        for (s, least) in [(Style::Win10Light, 3.0), (Style::Win10Dark, 4.5)] {
            for c in [0, rgb(255, 255, 255), rgb(255, 185, 0), rgb(232, 17, 35), rgb(16, 124, 16), rgb(76, 74, 72), stock(s).bg] {
                assert!(contrast(visible(c, stock(s).bg, s.light()), stock(s).bg) >= least, "{s:?} {c:06x}");
            }
        }
        assert_eq!(visible(DEFAULT, rgb(240, 240, 240), true), DEFAULT);
        assert_eq!(visible(rgb(255, 185, 0), rgb(31, 31, 31), false), rgb(255, 185, 0));
    }

    #[test]
    fn text_on_the_accent_is_white_until_the_accent_is_bright() {
        assert_eq!(ink_on(DEFAULT), rgb(255, 255, 255));
        assert_eq!(ink_on(stock(Style::Win10Dark).accent), rgb(255, 255, 255));
        assert_eq!(ink_on(rgb(255, 185, 0)), 0);
    }

    #[test]
    fn other_styles_keep_their_accent() {
        for s in ALL.into_iter().filter(|s| !s.win10()) {
            assert!(std::ptr::eq(with_accent(s, stock(s)), stock(s)), "{s:?}");
        }
    }

    #[test]
    fn new_installations_on_windows_10_start_with_its_style() {
        assert_eq!(fresh_on(19045, || true), Style::Win10Light);
        assert_eq!(fresh_on(19045, || false), Style::Win10Dark);
        for build in [0, 22000, 26100] {
            assert_eq!(fresh_on(build, || unreachable!()), Style::Normal);
        }
    }
}
