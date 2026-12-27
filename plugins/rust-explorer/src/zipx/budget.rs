//! How much an extraction may write. The sizes an archive declares are its author's claim: a few kilobytes can unpack
//! to more than a disk holds. So the bytes really written are counted, for every archive format, and the extraction
//! ends when they pass what was allowed, with everything it made taken back.
use std::{io, path::Path};

/// Kept free on the volume written to, so that a hostile archive cannot leave the system without room to work:
/// a tenth of what is free, at most this much.
const RESERVE: u64 = 1 << 30;

/// The most files and folders one extraction makes: empty ones cost no bytes that could be counted, and millions of
/// them fill the volume's file table all the same. Far above what a source tree or a backup holds.
const ENTRIES: u64 = 2_000_000;

pub struct Budget {
    left: u64,
    /// How many files and folders may still be made.
    entries: u64,
    /// The error to end with: the disk is full, or (a fixed allowance) the archive holds more than it said.
    disk: bool,
    spent: bool,
}

impl Budget {
    /// At most `bytes` in at most `entries` files and folders, whatever the archive says: for things taken out
    /// without a Cancel button. A great many empty files take as long to make as a few big ones.
    pub fn fixed(bytes: u64, entries: u64) -> Budget { Budget { left: bytes, entries, disk: false, spent: false } }

    /// What the volume of `out` (a folder that need not exist yet) has free now, less the reserve, in at most `ENTRIES`
    /// files and folders. No limit of bytes when Windows cannot tell: a full disk still ends the writing.
    pub fn for_dir(out: &Path) -> Budget {
        Budget { left: free_space(out).map_or(u64::MAX, allowance), entries: ENTRIES, disk: true, spent: false }
    }

    /// Counts `bytes` about to be written; an error when that is more than allowed.
    pub fn take(&mut self, bytes: u64) -> io::Result<()> {
        if bytes > self.left {
            self.spent = true;
            self.left = 0;
            return Err(if self.disk { io::Error::from_raw_os_error(112) /* ERROR_DISK_FULL */ } else { io::Error::new(io::ErrorKind::InvalidData, super::damaged()) });
        }
        self.left -= bytes;
        Ok(())
    }

    /// Counts one file or folder about to be made; an error when that is one more than allowed.
    pub fn take_entry(&mut self) -> io::Result<()> {
        if self.entries == 0 {
            self.spent = true;
            return Err(io::Error::new(io::ErrorKind::InvalidData, super::damaged()));
        }
        self.entries -= 1;
        Ok(())
    }

    /// The limit ended the extraction: what it made is to be removed.
    pub fn spent(&self) -> bool { self.spent }
}

/// Of `free` bytes an extraction may fill all but the reserve.
fn allowance(free: u64) -> u64 { free - (free / 10).min(RESERVE) }

fn free_space(out: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir = out.ancestors().find(|p| p.is_dir())?;
    let wide: Vec<u16> = dir.to_string_lossy().encode_utf16().chain([0]).collect();
    let mut free = 0u64;
    (unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
}

/// A writer that lets through no more than its entry declares and no more than the extraction may write.
pub struct Metered<'a, W> {
    w: W,
    entry_left: u64,
    budget: &'a mut Budget,
}

impl<'a, W: io::Write> Metered<'a, W> {
    pub fn new(w: W, declared: u64, budget: &'a mut Budget) -> Self { Metered { w, entry_left: declared, budget } }
    pub fn into_inner(self) -> W { self.w }
}

impl<W: io::Write> io::Write for Metered<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len() as u64;
        if n > self.entry_left { return Err(io::Error::new(io::ErrorKind::InvalidData, super::damaged())); }
        self.budget.take(n)?;
        self.w.write_all(buf)?;
        self.entry_left -= n;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> { self.w.flush() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_tenth_stays_free_but_never_more_than_the_reserve() {
        assert_eq!(allowance(0), 0);
        assert_eq!(allowance(1000), 900);
        assert_eq!(allowance(100 << 30), (100 << 30) - RESERVE);
    }

    #[test]
    fn nothing_passes_the_allowance() {
        let mut b = Budget::fixed(10, 9);
        assert!(b.take(4).is_ok() && b.take(6).is_ok() && !b.spent());
        assert!(b.take(1).is_err() && b.spent());
        assert!(b.take(1).is_err(), "and nothing after it");
        let mut disk = Budget { left: 3, entries: 1, disk: true, spent: false };
        assert_eq!(disk.take(4).unwrap_err().raw_os_error(), Some(112));
        // and no more files or folders than allowed
        let mut few = Budget::fixed(10, 2);
        assert!(few.take_entry().is_ok() && few.take_entry().is_ok() && !few.spent());
        assert!(few.take_entry().is_err() && few.spent());
        let mut any = Budget { left: 0, entries: u64::MAX, disk: true, spent: false };
        assert!((0..10_000).all(|_| any.take_entry().is_ok()));
    }

    #[test]
    fn an_extraction_into_a_folder_makes_only_so_many_files() {
        let mut b = Budget::for_dir(&std::env::temp_dir());
        assert!((0..ENTRIES).all(|_| b.take_entry().is_ok()) && !b.spent());
        assert!(b.take_entry().is_err() && b.spent(), "what was made is taken back");
    }

    #[test]
    fn an_entry_writes_no_more_than_it_declared() {
        let mut b = Budget::fixed(100, 9);
        let mut out = Vec::new();
        let mut w = Metered::new(&mut out, 5, &mut b);
        w.write_all(b"12345").unwrap();
        assert_eq!(w.write_all(b"6").unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!b.spent(), "the entry lied; the allowance was not reached");
        assert_eq!(out, b"12345");
        // and the allowance holds across entries
        let mut b = Budget::fixed(6, 9);
        let mut sink = Vec::new();
        Metered::new(&mut sink, 5, &mut b).write_all(b"12345").unwrap();
        assert!(Metered::new(&mut sink, 5, &mut b).write_all(b"12").is_err() && b.spent());
    }
}
