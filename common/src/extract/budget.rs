//! Memory for the content search, shared by all its threads. Up to 32 of them read files at once, and each large
//! document costs its size several times over (the file, the unpacked XML, the text, the lowercased text): the limits
//! per file say nothing about the sum. A thread sets aside what its file may cost before it reads, and waits while the
//! others have the room.
use std::{sync::{Condvar, Mutex}, time::Duration};

/// A file below this is read without asking: 32 threads of them stay small.
pub(super) const SMALL: u64 = 1 << 20;

/// So many bytes at once, for everything that asks this gate.
pub(super) struct Gate {
    total: u64,
    used: Mutex<u64>,
    freed: Condvar,
}

/// For the files as they are read from the disk (and, for plain text, their decoded copies).
pub(super) static FILES: Gate = Gate::new(256 << 20);
/// For what comes out of a document: unpacked XML and its text, or the output of a filter process. Asked for after
/// `FILES`, never the other way round, and whoever holds a share of it needs nothing more to finish.
pub(super) static TEXTS: Gate = Gate::new(256 << 20);

/// A share of a gate, given back when dropped.
pub(super) struct Room<'a>(&'a Gate, u64);

impl Drop for Room<'_> {
    fn drop(&mut self) {
        *self.0.used.lock().unwrap_or_else(|e| e.into_inner()) -= self.1;
        self.0.freed.notify_all();
    }
}

impl Gate {
    pub(super) const fn new(total: u64) -> Gate {
        Gate { total, used: Mutex::new(0), freed: Condvar::new() }
    }

    /// Waits until `bytes` are free and takes them. A request for more than the gate has gets the gate to itself.
    /// None once `alive` says nobody waits for the result any more. Nothing is taken for a small amount.
    pub(super) fn take(&self, bytes: u64, alive: &dyn Fn() -> bool) -> Option<Room<'_>> {
        if bytes < SMALL {
            return Some(Room(self, 0));
        }
        let bytes = bytes.min(self.total);
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        while *used + bytes > self.total {
            if !alive() {
                return None;
            }
            used = self.freed.wait_timeout(used, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
        }
        *used += bytes;
        Some(Room(self, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    #[test]
    fn the_sum_of_what_is_taken_stays_under_the_total() {
        let gate = Gate::new(8 * SMALL);
        let (now, most) = (AtomicU64::new(0), AtomicU64::new(0));
        std::thread::scope(|s| {
            for i in 0..16u64 {
                let (gate, now, most) = (&gate, &now, &most);
                s.spawn(move || {
                    for k in 0..20 {
                        let bytes = SMALL * (1 + (i + k) % 5);
                        let _room = gate.take(bytes, &|| true).unwrap();
                        most.fetch_max(now.fetch_add(bytes, Relaxed) + bytes, Relaxed);
                        std::thread::yield_now();
                        now.fetch_sub(bytes, Relaxed);
                    }
                });
            }
        });
        assert!(most.load(Relaxed) <= 8 * SMALL, "{}", most.load(Relaxed));
        assert_eq!(*gate.used.lock().unwrap(), 0, "everything was given back");
    }

    #[test]
    fn small_and_oversized_requests_and_a_search_nobody_waits_for() {
        let gate = Gate::new(4 * SMALL);
        let whole = gate.take(u64::MAX, &|| true).unwrap();
        assert_eq!(whole.1, 4 * SMALL, "more than there is: the gate alone");
        assert_eq!(gate.take(SMALL - 1, &|| true).unwrap().1, 0, "a small file does not wait");
        assert!(gate.take(SMALL, &|| false).is_none(), "given up once the search is over");
        drop(whole);
        assert!(gate.take(SMALL, &|| false).is_some(), "free room is taken without asking");
    }
}
