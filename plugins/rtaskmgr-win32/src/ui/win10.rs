//! The task manager in the Windows 10 styles: their greys and the user's accent, in the light or dark chosen here.
use super::{Rgb, Theme};
use winrust_common::style::{Pal, Style, mix, pal_of};

pub(super) fn theme(dark: bool) -> Theme {
    of(dark, pal_of(if dark { Style::Win10Dark } else { Style::Win10Light }))
}

fn of(dark: bool, p: &Pal) -> Theme {
    let rgb = |c: u32| Rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8);
    let bg = if dark { p.bg } else { 0x00FF_FFFF }; // the light one has white pages in its grey frame
    // as much of the accent as asked for, less of a bright one: the text goes on top of it
    let tint = |t: f32| (0..10).map(|i| rgb(mix(bg, p.accent, t - t * i as f32 / 10.0))).find(|c| c.contrast(rgb(p.text)) >= 4.6).unwrap_or(rgb(bg));
    Theme {
        dark,
        bg: rgb(bg),
        nav: if dark { Rgb(43, 43, 43) } else { rgb(p.bg) },
        panel: if dark { Rgb(43, 43, 43) } else { rgb(bg) },
        text: rgb(p.text),
        dim: rgb(p.dim),
        border: rgb(p.line),
        sel: tint(if dark { 0.35 } else { 0.2 }),
        hover: tint(if dark { 0.15 } else { 0.1 }),
        accent: rgb(p.accent),
        heat0: tint(if dark { 0.12 } else { 0.1 }),
        heat1: tint(if dark { 0.6 } else { 0.5 }),
        warn: if dark { Rgb(255, 214, 10) } else { Rgb(157, 93, 0) },
        bad: if dark { Rgb(255, 69, 58) } else { Rgb(196, 43, 28) },
    }
}

#[cfg(test)]
mod tests {
    use super::super::heat;
    use super::*;
    use winrust_common::style::{ALL, PALS};

    #[test]
    fn text_is_readable_on_rows_and_heat_with_any_accent() {
        for (dark, style) in [(true, Style::Win10Dark), (false, Style::Win10Light)] {
            let stock = PALS[ALL.iter().position(|&s| s == style).unwrap()];
            for accent in [stock.accent, 0x0000_B9FF, 0x0023_11E8, 0x0010_7C10, if dark { 0x00FF_FFFF } else { 0 }] {
                let th = of(dark, &Pal { accent, ..stock });
                let heats = (0..=100).map(|v| heat(&th, v as f64, 100.0));
                for bg in heats.chain([th.bg, th.nav, th.panel, th.hover, th.sel]) {
                    for c in [th.text, th.dim, th.warn, th.bad] {
                        assert!(c.readable_on(bg, th.text).contrast(bg) >= 4.5, "dark={dark} {accent:06x} {c:?} on {bg:?}");
                    }
                }
            }
        }
    }
}
