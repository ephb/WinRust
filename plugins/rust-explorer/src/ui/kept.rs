//! The fonts a paint asks for on every frame, kept between frames. The face comes from a settings file every user of
//! the computer may write and that is read again while the window is open: each new name there would otherwise leave
//! its fonts behind for good, until Windows has no more to give this process.
use std::collections::HashMap;

/// Kept at once: the few sizes of the look, at the few scales and faces a window sees. Far more than one paint asks for,
/// so a font handed out in this paint is never the one that goes.
const MOST: usize = 32;

pub(super) struct Kept<K> {
    made: HashMap<K, (isize, u64)>,
    asked: u64,
}

impl<K: std::hash::Hash + Eq + Copy> Kept<K> {
    pub(super) fn new() -> Self { Kept { made: HashMap::new(), asked: 0 } }

    /// The thing kept for `key`, made now if there is none. When there are `MOST` already, the one not asked for
    /// the longest is given to `free` first.
    pub(super) fn get(&mut self, key: K, make: impl FnOnce() -> isize, free: impl FnOnce(isize)) -> isize {
        self.asked += 1;
        if let Some(e) = self.made.get_mut(&key) {
            e.1 = self.asked;
            return e.0;
        }
        if self.made.len() >= MOST {
            if let Some(old) = self.made.iter().min_by_key(|(_, e)| e.1).map(|(k, _)| *k) {
                if let Some((h, _)) = self.made.remove(&old) { free(h); }
            }
        }
        let h = make();
        self.made.insert(key, (h, self.asked));
        h
    }
}

#[cfg(test)]
#[test]
fn only_so_many_are_kept_and_the_one_unused_longest_goes() {
    let mut k = Kept::new();
    let freed = std::cell::RefCell::new(vec![]);
    let mut ask = |key: usize| k.get(key, || key as isize + 100, |h| freed.borrow_mut().push(h));
    for key in 0..MOST { assert_eq!(ask(key), key as isize + 100); }
    assert_eq!(ask(0), 100); // asked again: no longer the oldest
    assert!(freed.borrow().is_empty());
    for key in MOST..MOST + 1000 { ask(key); ask(0); }
    assert_eq!(freed.borrow().len(), 1000, "one goes for each new one");
    assert_eq!(freed.borrow()[0], 101);
    assert!(!freed.borrow().contains(&100), "what every paint asks for stays");
}
