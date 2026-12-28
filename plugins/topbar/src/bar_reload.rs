//! "WinRustReloadBarOpts": the settings program changed an option file, the bar reads them all again. Any program
//! of the user can post that message (to an elevated bar as well), so it is acted on at a bounded rate: the first
//! one at once, the ones that follow within `GAP_MS` as one, when the gap is over.
use super::*;

const GAP_MS: u64 = 250;
const TIMER: usize = 0x7EA1; // with a procedure of its own: never seen by `bar_timer`

thread_local! {
    static LAST: Cell<u64> = const { Cell::new(0) }; // when the files were last read
    static WAITING: Cell<Option<usize>> = const { Cell::new(None) }; // a reload is due: its hint
}

/// What to do with a reload asked at `now`: at once (None), or after so many ms.
fn wait_ms(last: u64, now: u64) -> Option<u32> {
    let due = last.saturating_add(GAP_MS);
    (last != 0 && now < due).then(|| (due - now).clamp(1, GAP_MS) as u32)
}

/// Two hints as one: 1 (only the island's size is being tried out) holds only when both say so.
fn merged(a: usize, b: usize) -> usize {
    if a == b { a } else { 0 }
}

pub(crate) unsafe fn asked(hwnd: HWND, hint: usize) {
    if let Some(waiting) = WAITING.get() {
        WAITING.set(Some(merged(waiting, hint)));
        return;
    }
    match wait_ms(LAST.get(), now_ms()) {
        Some(ms) => {
            WAITING.set(Some(hint));
            if SetTimer(hwnd, TIMER, ms, Some(later)) == 0 {
                WAITING.set(None); // no timer: this one is dropped, the next message reads the files
            }
        }
        None => reload_bar_opts(hwnd, hint),
    }
}

unsafe extern "system" fn later(hwnd: HWND, _: u32, id: usize, _: u32) {
    KillTimer(hwnd, id);
    if let Some(hint) = WAITING.take() {
        reload_bar_opts(hwnd, hint);
    }
}

unsafe fn reload_bar_opts(hwnd: HWND, hint: usize) {
    LAST.set(now_ms().max(1));
    let raw = OPTS.map(|(_, f)| options::read_opt_file(f));
    let mut next = raw.map(|v| v.unwrap_or(0));
    next[Opt::IslandRest as usize] = raw[Opt::IslandRest as usize].or_else(|| raw[Opt::IslandSlim as usize].filter(|&v| v != 0).map(|_| 0)).or_else(|| raw[Opt::IslandKeepOpen as usize].filter(|&v| v != 0).map(|_| 2)).unwrap_or(0);
    next[Opt::Attention as usize] = attention::Mode::from_opt(next[Opt::Attention as usize]) as u32;
    let vals = options::opt_vals();
    let old = std::array::from_fn::<u32, { OPTS.len() }, _>(|i| vals[i].swap(next[i], Relaxed));
    let diff = |o: Opt| old[o as usize] != next[o as usize];
    let clock_changed = settings::clock_format::reload();
    snap::reload_stick();
    if diff(Opt::Attention) { PostMessageW(hwnd, ATTENTION_CHANGED, 0, 0); }
    if diff(Opt::DimIdle) || diff(Opt::DimStrength) || diff(Opt::DimDelay) { PostMessageW(hwnd, DIM_CHANGED, 0, 0); }
    if diff(Opt::NoStartPins) { fly::pinned_page_option_changed(); }
    if diff(Opt::NoStartSearch) || diff(Opt::NoStartPins) { fly::preview_start_settings(); }
    if diff(Opt::StartAll) { crate::shared::spawn(fly::load_apps); }
    if diff(Opt::StartRecent) && next[Opt::StartRecent as usize] == 0 { fly::clear_windows_recent(); }
    if diff(Opt::NoEmoji) && next[Opt::NoEmoji as usize] != 0 { emoji::close(); }
    if diff(Opt::CpuWidget) || diff(Opt::MemWidget) || diff(Opt::GpuWidget) || diff(Opt::NetWidget) || diff(Opt::CompactStats) { widgets::poll(); }
    if diff(Opt::AppIconPx) { reload_icons(); }
    if hint == 1 { island::preview_size(next[Opt::IslandAlertSize as usize]); } else { island::update(); }
    if diff(Opt::NeverCombine) || diff(Opt::SideTitles) || diff(Opt::AppIconPx) { refresh_buttons(); }
    second::invalidate();
    if second::follow_settings() | clock_changed || old != next { relook(true); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reloads_asked_in_a_burst_become_one_after_the_gap() {
        assert_eq!(wait_ms(0, 5), None, "the first one at once");
        assert_eq!(wait_ms(1000, 1000 + GAP_MS), None);
        assert_eq!(wait_ms(1000, 1010), Some(GAP_MS as u32 - 10));
        assert_eq!(wait_ms(1000, 999), Some(GAP_MS as u32), "a clock that went back waits no longer than the gap");
        assert_eq!((merged(1, 1), merged(1, 0), merged(0, 1), merged(0, 0)), (1, 0, 0, 0));
    }
}
