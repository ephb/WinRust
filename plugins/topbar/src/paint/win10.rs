//! The bar in the two Windows 10 styles: the running-app line and the grey of the button in use. Everything else is the
//! general bar with flat fills.

use super::*;

/// The fill of the focused app's button: a lighter grey on Windows 10, elsewhere with a hint of the accent.
pub(crate) fn bar_active_bg() -> u32 {
    if win10() { mix(pal().bg, pal().text, 0.2) } else { mix(pal().active, pal().accent, 0.12) }
}

/// The space between a panel and the bar or the screen's edge: none on Windows 10.
pub(crate) fn air() -> i32 {
    if win10() { 0 } else { sc(8) }
}

/// Where the line under a button goes: on the bar's edge, as long as the button (`along`) for the focused app, 4 px short
/// at both ends for the others. `r` is the pill of the other styles; on a side bar it stands at the outer edge.
fn line_at(r: RECT, along: i32, active: bool, vertical: bool, unit: i32) -> RECT {
    let (thick, len) = (2 * unit, (along - if active { 0 } else { 8 * unit }).max(1));
    if vertical {
        let (l, mid) = (if r.left <= unit { 0 } else { r.left + 4 * unit - thick }, (r.top + r.bottom) / 2);
        RECT { left: l, top: mid - len / 2, right: l + thick, bottom: mid - len / 2 + len }
    } else {
        let mid = (r.left + r.right) / 2;
        RECT { left: mid - len / 2, top: r.top, right: mid - len / 2 + len, bottom: r.top + thick }
    }
}

/// The line under a running app, in the accent. With several windows its end is set apart, like the edge of the second
/// button Windows 10 shows behind the first.
pub(super) unsafe fn app_line(dc: HDC, r: RECT, along: i32, windows: usize, col: u32, active: bool, vertical: bool) {
    let unit = sc(1).max(1);
    let r = line_at(r, along, active, vertical, unit);
    if vertical || windows < 2 || r.right - r.left < 16 * unit {
        return fill(dc, r, col, 0);
    }
    let end = r.right - 4 * unit;
    fill(dc, RECT { right: end - unit, ..r }, col, 0);
    fill(dc, RECT { left: end, ..r }, mix(pal().bg, col, 0.7), 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(r: RECT) -> [i32; 4] {
        [r.left, r.top, r.right, r.bottom]
    }

    #[test]
    fn the_line_is_on_the_edge_and_full_length_for_the_focused_app() {
        // a 40 px bar, a button from 100 to 136: the pill is 2 px above the bottom and centred at 118
        let pill = RECT { left: 115, top: 38, right: 121, bottom: 41 };
        assert_eq!(at(line_at(pill, 36, true, false, 1)), [100, 38, 136, 40]);
        assert_eq!(at(line_at(pill, 36, false, false, 1)), [104, 38, 132, 40]);
    }

    #[test]
    fn on_a_side_bar_it_stands_at_the_screens_edge() {
        let left = RECT { left: 1, top: 115, right: 4, bottom: 121 };
        assert_eq!(at(line_at(left, 36, true, true, 1)), [0, 100, 2, 136]);
        let right = RECT { left: 56, top: 115, right: 59, bottom: 121 }; // the bar is 60 px wide
        assert_eq!(at(line_at(right, 36, true, true, 1)), [58, 100, 60, 136]);
    }
}
