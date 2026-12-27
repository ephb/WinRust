//! The island's permission card for Claude Code (crate::agent): who asks, where, the whole call, and three buttons.
//! "Allow" is offered only when every part of the request is on the card as it is: the tool's name and the working
//! folder uncut, every field of the call, and no character that hides or reorders text (`event::showable`).
use super::*;
use crate::agent::event;

pub(super) const SIZE: (f32, f32) = (380.0, 176.0);
const TEXT_H: i32 = 80; // the box for the working folder and the call, logical px

/// Deny, "In terminal" and Allow along the bottom.
pub(super) fn buttons(w: i32, h: i32) -> [(RECT, Btn); 3] {
    let gap = sc(8);
    let bw = (w - sc(32) - 2 * gap) / 3;
    let at = |i: i32| RECT { left: sc(16) + i * (bw + gap), top: h - sc(40), right: sc(16) + i * (bw + gap) + bw, bottom: h - sc(12) };
    [(at(0), Btn::Deny), (at(1), Btn::Term), (at(2), Btn::Allow)]
}

pub(super) struct Colors {
    pub bg: u32,
    pub white: u32,
    pub dim: u32,
    pub accent: u32,
}

pub(super) unsafe fn draw(dc: HDC, w: i32, h: i32, top: i32, hot: Option<Btn>, title: HFONT, small: HFONT, c: Colors) {
    let mut a = agent::lock();
    let Some(card) = a.card.as_mut() else { return };
    let y = |v: i32| top + sc(v);
    let row = |t: i32, b: i32| RECT { left: sc(16), top: y(t), right: w - sc(16), bottom: y(b) };
    let width = w - sc(32);
    // a row of one line: drawn with an ellipsis when it is too long, and then the card does not show all of it
    let one_line = |s: &str| winrust_common::dwrite::measure_text(dc, s, 0, DT_SINGLELINE | DT_NOPREFIX).0 < width;
    let name = format!("Claude · {}", card.ask.project);
    SelectObject(dc, title);
    let mut whole = event::showable(&card.ask) && one_line(&name);
    text(dc, &name, row(10, 28), c.white, DT_LEFT);
    SelectObject(dc, small);
    whole &= one_line(&card.ask.tool);
    text(dc, &card.ask.tool, row(28, 44), mix(c.accent, c.white, 0.35), DT_LEFT); // some accents are too dark on black
    // the working folder in full, then the call: both wrapped into the one box, and both must end inside it
    let flags = DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX | DT_EXPANDTABS;
    let (mut at, end) = (y(48), y(48 + TEXT_H));
    for (part, ink) in [(card.ask.cwd.clone(), c.dim), (event::detail(&card.ask.tool, &card.ask.input), c.white)] {
        let mut wide: Vec<u16> = part.chars().take(event::MAX_DETAIL).collect::<String>().encode_utf16().collect();
        if wide.is_empty() {
            continue;
        }
        let mut size = RECT { left: 0, top: 0, right: width, bottom: 0 };
        DrawTextW(dc, wide.as_ptr(), wide.len() as i32, &mut size, flags | DT_CALCRECT);
        whole &= size.right <= width;
        if at < end {
            SetTextColor(dc, ink);
            DrawTextW(dc, wide.as_mut_ptr(), wide.len() as i32, &mut RECT { left: sc(16), top: at, right: sc(16) + width, bottom: end }, flags);
        }
        at += size.bottom;
    }
    // judged once the card has its full width: while it grows nothing can be allowed anyway
    let grown = w >= sc(SIZE.0 as i32) - 2;
    card.fits = grown && whole && at <= end;
    if grown && card.shown == 0 {
        card.shown = now();
    }
    let ready = card.fits && now() >= card.shown + agent::ARM_MS;
    let fits = card.fits;
    drop(a);
    if h < sc(SIZE.1 as i32) - 2 {
        return;
    }
    SelectObject(dc, title);
    for (r, b) in buttons(w, h) {
        let is_hot = hot == Some(b);
        let (label, fill, ink) = match b {
            Btn::Deny => (t!("Отклонить", "Deny", zh: "拒绝", tw: "拒絕", es: "Denegar", uk: "Відхилити"), mix(c.bg, c.white, if is_hot { 0.22 } else { 0.11 }), c.white),
            Btn::Term => (t!("В терминале", "In terminal", zh: "在终端中", tw: "在終端機中", es: "En la terminal", uk: "У терміналі"), mix(c.bg, c.white, if is_hot { 0.22 } else { 0.11 }), c.white),
            _ if !fits => (t!("Не помещается", "Too long", zh: "内容过长", tw: "內容過長", es: "Demasiado largo", uk: "Не вміщується"), mix(c.bg, c.white, 0.05), c.dim),
            _ => (t!("Разрешить", "Allow", zh: "允许", tw: "允許", es: "Permitir", uk: "Дозволити"), mix(c.bg, c.accent, if !ready { 0.25 } else if is_hot { 0.85 } else { 0.65 }), if ready { c.white } else { c.dim }),
        };
        round_fill(dc, r, fill, (r.bottom - r.top) as f32);
        text(dc, label, r, ink, DT_CENTER);
    }
}

/// From the pipe's threads.
pub(super) fn changed() {
    let h = HWND_ISL.load(Relaxed) as HWND;
    if !h.is_null() {
        unsafe { PostMessageW(h, WM_AGENT, 0, 0) };
    }
}

/// A session finished, or a new state to draw.
pub(super) fn notice() {
    let notice = agent::lock().notice.take();
    ST.with_borrow_mut(|s| {
        if let Some(n) = notice.filter(|_| hud_on()) {
            s.flash("\u{E73E}", n, -1, 4000);
        }
        s.dirty = true;
    });
}

/// While a card is up its buttons are the only ones.
pub(super) unsafe fn button_at(x: i32, y: i32) -> Option<Option<(RECT, Btn)>> {
    agent::lock().card.as_ref()?;
    let (w, h) = ST.with_borrow(|s| (sc(s.w as i32), sc(s.h as i32)));
    Some(buttons(w, h).into_iter().find(|(r, _)| hit(r, x, y)))
}

pub(super) fn click(b: Btn) {
    agent::answer(match b { Btn::Deny => "deny", Btn::Allow => "allow", _ => "" }, now());
}
