//! What a worker thread hands to the window with a message.
//!
//! The message carries the address of the result, and any program on the same desktop can post a message with any
//! number in that place. So every address sent is noted here, and the window takes back only one that is on the list:
//! a made-up one is ignored instead of being read and freed as if it were ours.
use std::{marker::PhantomData, sync::{Mutex, MutexGuard}};

pub(crate) struct Sent<T> {
    out: Mutex<Vec<usize>>,
    of: PhantomData<fn() -> T>,
}

impl<T: Send> Sent<T> {
    pub(crate) const fn new() -> Self {
        Sent { out: Mutex::new(Vec::new()), of: PhantomData }
    }

    fn list(&self) -> MutexGuard<'_, Vec<usize>> {
        self.out.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Boxes `payload` and gives its address to `post`; when `post` fails (false) it is taken back and dropped.
    pub(crate) fn send(&self, payload: T, post: impl FnOnce(isize) -> bool) -> bool {
        let lp = Box::into_raw(Box::new(payload)) as isize;
        self.list().push(lp as usize);
        if post(lp) {
            return true;
        }
        drop(self.take(lp));
        false
    }

    /// The payload at `lp`: once, and only when `send` put it there.
    pub(crate) fn take(&self, lp: isize) -> Option<T> {
        let mut out = self.list();
        let i = out.iter().position(|&p| p == lp as usize)?;
        out.swap_remove(i);
        drop(out);
        Some(*unsafe { Box::from_raw(lp as *mut T) })
    }
}

#[cfg(test)]
mod tests {
    use super::Sent;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_failed_post_drops_the_payload_and_a_sent_one_comes_back_once() {
        let sent = Sent::<Flag>::new();
        let dropped_fail = Arc::new(AtomicBool::new(false));
        assert!(!sent.send(Flag(Arc::clone(&dropped_fail)), |_| false));
        assert!(dropped_fail.load(Ordering::SeqCst));

        let dropped_ok = Arc::new(AtomicBool::new(false));
        let mut at = 0;
        assert!(sent.send(Flag(Arc::clone(&dropped_ok)), |lp| {
            at = lp;
            true
        }));
        assert!(!dropped_ok.load(Ordering::SeqCst));
        let back = sent.take(at);
        assert!(back.is_some() && !dropped_ok.load(Ordering::SeqCst));
        drop(back);
        assert!(dropped_ok.load(Ordering::SeqCst));
        assert!(sent.take(at).is_none(), "not a second time");
    }

    #[test]
    fn an_address_nobody_sent_is_not_touched() {
        let sent = Sent::<String>::new();
        for made_up in [0isize, 1, -1, 0x1000, isize::MAX] {
            assert!(sent.take(made_up).is_none());
        }
        let mut at = 0;
        sent.send("a".to_string(), |lp| {
            at = lp;
            true
        });
        assert!(sent.take(at + 8).is_none());
        assert_eq!(sent.take(at).as_deref(), Some("a"));
    }
}
