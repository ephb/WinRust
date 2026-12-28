//! rust-settings in the two Windows 10 styles: flat fills in place of the films, gradients and glows.

use super::*;

/// The chosen thing: a flat tint of the accent with a 1 px edge.
pub(super) unsafe fn chosen(g: *mut GpGraphics, r: RECT, t: &Theme, d: i32) {
    unsafe {
        fill_rounded_on(g, r, t.accent, 0.2, d);
        outline(g, r, t.accent, 1.0, 1.0, d);
    }
}

/// A thin track and an upright bar as the knob, both in the accent; without a value only the track.
pub(super) unsafe fn slider(g: *mut GpGraphics, l: i32, r: i32, cy: i32, v: Option<f32>, t: &Theme, dpi: i32) {
    let p = |v: i32| v * dpi / 96;
    let bar = RECT { left: l, top: cy - p(1), right: r, bottom: cy + p(1) };
    unsafe {
        fill_rounded_on(g, bar, t.fg, 0.4, 0);
        let Some(v) = v else { return };
        let x = l + ((r - l) as f32 * v.clamp(0.0, 1.0)) as i32;
        fill_rounded_on(g, RECT { right: x, ..bar }, t.accent, 1.0, 0);
        fill_rounded_on(g, RECT { left: x - p(4), top: cy - p(12), right: x + p(4), bottom: cy + p(12) }, t.accent, 1.0, 0);
    }
}
