//! UTF-16 length rules, kept free of Win32 imports so they can be tested anywhere.

/// Bytes of a UNICODE_STRING that form whole `u16` units: an odd trailing byte is not part of any unit.
pub(crate) fn whole_units(bytes: usize) -> usize {
    bytes & !1
}

/// How many UTF-16 units can be read at address `at` without leaving the block of `len` bytes at `start`: 0 for an
/// address outside it.
pub fn units_inside(start: usize, len: usize, at: usize) -> usize {
    if at < start || at - start >= len { 0 } else { (len - (at - start)) / 2 }
}

/// The `claimed` units at `p`, as far as they lie inside `buf`. For a pointer and a length from VerQueryValueW: the
/// length is a field of the file's version resource, its author's claim. Nothing is read past the block the resource
/// was loaded into, and the pointer may be unaligned.
pub fn units_at(buf: &[u8], p: *const u16, claimed: usize) -> Vec<u16> {
    let start = buf.as_ptr() as usize;
    let n = claimed.min(units_inside(start, buf.len(), p as usize));
    if n == 0 {
        return vec![];
    }
    let at = p as usize - start;
    buf[at..at + 2 * n].chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect()
}

/// [`units_at`] as text, up to the first NUL.
pub fn text_at(buf: &[u8], p: *const u16, claimed: usize) -> String {
    let units = units_at(buf, p, claimed);
    String::from_utf16_lossy(&units[..units.iter().position(|&c| c == 0).unwrap_or(units.len())])
}

#[cfg(test)]
mod tests {
    use super::{text_at, units_at, units_inside, whole_units};

    #[test]
    fn a_version_string_is_read_inside_its_block_only() {
        assert_eq!(units_inside(1000, 100, 1000), 50);
        assert_eq!(units_inside(1000, 100, 1090), 5);
        assert_eq!(units_inside(1000, 100, 1099), 0);
        assert_eq!(units_inside(1000, 100, 1100), 0);
        assert_eq!(units_inside(1000, 100, 999), 0);
        assert_eq!(units_inside(usize::MAX - 99, 100, usize::MAX - 1), 1); // at the very top of memory: no overflow
        let buf: Vec<u8> = [97u16, 98, 99].iter().flat_map(|u| u.to_ne_bytes()).chain([0]).collect();
        let p = buf.as_ptr() as *const u16;
        assert_eq!(units_at(&buf, p, 2), [97, 98]);
        assert_eq!(units_at(&buf, p, 60_000), [97, 98, 99]);
        assert_eq!(units_at(&buf, p.wrapping_add(2), 60_000), [99]);
        assert_eq!(units_at(&buf, buf.as_ptr().wrapping_add(1) as *const u16, 60_000).len(), 3, "unaligned");
        assert_eq!(units_at(&buf, buf.as_ptr().wrapping_add(2) as *const u16, 60_000).len(), 2, "the odd byte at the end is left");
        assert!(units_at(&buf, p.wrapping_add(3), 1).is_empty());
        assert!(units_at(&buf, p.wrapping_add(4), 1).is_empty());
        assert!(units_at(&buf, p.wrapping_sub(1), 4).is_empty());
        assert!(units_at(&[], p, 4).is_empty());
        assert_eq!(text_at(&buf, p, 60_000), "abc");
        let nul: Vec<u8> = [97u16, 0, 99].iter().flat_map(|u| u.to_ne_bytes()).collect();
        assert_eq!(text_at(&nul, nul.as_ptr() as *const u16, 3), "a");
    }

    #[test]
    fn odd_byte_lengths_keep_only_whole_units() {
        assert_eq!(whole_units(0), 0);
        assert_eq!(whole_units(2), 2);
        assert_eq!(whole_units(3), 2);
        assert_eq!(whole_units(5), 4);
        assert_eq!(whole_units(16), 16);
    }
}
