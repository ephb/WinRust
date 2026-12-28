//! What a worker thread hands to a window. The data waits in a queue of this process and the posted message only says
//! "look": a window message can be sent by any program of the same user, so nothing that arrives in one is taken for a
//! pointer. A message that nobody of ours posted finds the queue empty and does nothing.
use std::sync::{Mutex, MutexGuard};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{IsWindow, PostMessageW}};

/// The queue of one kind of message: `(window, value)` in the order they were posted.
pub(crate) struct Inbox<T>(Mutex<Vec<(isize, T)>>);

impl<T> Inbox<T> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn queue(&self) -> MutexGuard<'_, Vec<(isize, T)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, hwnd: isize, value: T) {
        self.queue().push((hwnd, value));
    }

    /// Queues `value` for the window `hwnd` and wakes it with the message `msg`. When the window is gone, what was
    /// queued for it is dropped.
    pub(crate) fn post(&self, hwnd: isize, msg: u32, value: T) {
        self.push(hwnd, value);
        if unsafe { PostMessageW(hwnd as HWND, msg, 0, 0) } == 0 {
            self.queue().retain(|(h, _)| *h != hwnd);
        }
    }

    /// Everything queued for the window `hwnd`, oldest first; what waits for a window that no longer exists is
    /// dropped. Call it from that window's procedure, and use the values after it returned (the queue is not held).
    pub(crate) fn take(&self, hwnd: isize) -> Vec<T> {
        let mut q = self.queue();
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *q).into_iter().partition(|(h, _)| *h == hwnd);
        *q = rest.into_iter().filter(|(h, _)| unsafe { IsWindow(*h as HWND) } != 0).collect();
        mine.into_iter().map(|(_, v)| v).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetDesktopWindow, GetShellWindow};

    #[test]
    fn a_window_gets_what_was_queued_for_it_and_only_once() {
        let (a, b) = unsafe { (GetDesktopWindow() as isize, GetShellWindow() as isize) };
        let inbox = Inbox::<String>::new();
        assert!(inbox.take(a).is_empty(), "a message nobody of ours posted");
        inbox.push(a, "one".into());
        inbox.push(0x7fff_fff1, "for a window that is gone".into());
        inbox.push(a, "two".into());
        if b != 0 && b != a {
            inbox.push(b, "other".into());
            assert_eq!(inbox.take(b), ["other"]);
        }
        assert_eq!(inbox.take(a), ["one", "two"]);
        assert!(inbox.take(a).is_empty());
        assert!(inbox.queue().is_empty(), "nothing stays for a window that does not exist");
    }

    #[test]
    fn nothing_is_kept_for_a_window_that_cannot_be_woken() {
        let inbox = Inbox::<Vec<u8>>::new();
        inbox.post(0x7fff_fff1, windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 99, vec![1]);
        assert!(inbox.queue().is_empty());
    }
}
