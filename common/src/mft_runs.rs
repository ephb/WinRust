//! Decoding of NTFS data-run lists, shared by the MFT reader.
//! Kept free of Windows calls so it can be tested on any host with `rustc --test`.

/// Little-endian integer of `n` bytes at `o`, or None when the slice is too short.
fn le(b: &[u8], o: usize, n: usize) -> Option<u64> {
    let s = b.get(o..o.checked_add(n)?)?;
    Some(s.iter().rev().fold(0u64, |a, &x| (a << 8) | x as u64))
}

/// The LCN delta of a run offset field of `n` bytes, sign-extended.
fn delta(v: u64, n: usize) -> i64 {
    let shift = 64 - 8 * n as u32;
    ((v << shift) as i64) >> shift
}

/// Decodes a run list into (lcn, clusters) pairs; sparse runs have lcn 0.
/// None for a truncated list or a header whose fields cannot be decoded.
pub fn decode(b: &[u8]) -> Option<Vec<(u64, u64)>> {
    let (mut p, mut lcn, mut runs) = (0, 0i64, vec![]);
    while let Some(&h) = b.get(p) {
        if h == 0 {
            break;
        }
        let (ln, on) = ((h & 15) as usize, (h >> 4) as usize);
        if ln > 8 || on > 8 {
            return None; // the fields are at most 8 bytes; a damaged run list says nothing usable
        }
        let clusters = le(b, p + 1, ln)?;
        let off = le(b, p + 1 + ln, on)?;
        let d = if on == 0 { 0 } else { delta(off, on) };
        lcn = lcn.checked_add(d)?;
        if on != 0 && lcn < 0 {
            return None;
        }
        runs.push((if on == 0 { 0 } else { lcn as u64 }, clusters));
        p += 1 + ln + on;
    }
    Some(runs)
}

/// The runs of the record table lie on a volume of `total` clusters the way a real table does: each one inside the
/// volume, no cluster in two of them, and the table no longer (`valid_len` bytes, clusters of `cluster` bytes) than
/// the volume. A list that names the same clusters over and over would have the same records read again under new
/// numbers, each one kept: memory without end from a volume of any size. Sparse runs (lcn 0) take no clusters.
pub(crate) fn fits_volume(runs: &[(u64, u64)], total: u64, cluster: u64, valid_len: u64) -> bool {
    let mut real: Vec<(u64, u64)> = runs.iter().copied().filter(|&(lcn, clusters)| lcn != 0 && clusters != 0).collect();
    real.sort_unstable();
    let mut end = 0u64; // first cluster after the runs seen so far
    for (lcn, clusters) in real {
        let Some(next) = lcn.checked_add(clusters) else { return false };
        if lcn < end || next > total {
            return false;
        }
        end = next;
    }
    total.checked_mul(cluster).is_some_and(|bytes| valid_len <= bytes)
}

/// Room to reserve for the record table before the first record is read. The table's length is what the volume says of
/// itself (a crafted one may say anything): it is a hint, never an amount of memory to commit up front.
pub(crate) fn reserve(valid_len: u64, record_size: usize) -> usize {
    const MOST: usize = 4 << 20;
    (valid_len / record_size.max(1) as u64 / 2).min(MOST as u64) as usize
}

/// The record number `by` records after `idx`. Record numbers are 32 bits here: None past the end, so a table that claims
/// more ends the scan instead of wrapping round onto records already read.
pub(crate) fn advance(idx: u32, by: u64) -> Option<u32> {
    u32::try_from(by).ok().and_then(|n| idx.checked_add(n))
}

/// How many parent steps summing up `records` sizes may take in all. Real trees are a few folders deep; a volume made
/// to hang every file at the end of a very long chain would otherwise cost records x chain steps.
pub(crate) fn chain_budget(records: usize) -> u64 {
    (records as u64).saturating_mul(64).saturating_add(1 << 22)
}

/// Takes one step from the budget: false once it is used up (the remaining chains are not walked).
pub(crate) fn spend(steps: &mut u64) -> bool {
    *steps = steps.saturating_sub(1);
    *steps > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_are_decoded_with_signed_offsets() {
        // 2 clusters at LCN 0x10, a sparse run of 3, then 1 cluster one back (delta -1)
        let b = [0x11, 0x02, 0x10, 0x03, 0x03, 0x00, 0x00, 0x11, 0x01, 0xFF, 0x00];
        assert_eq!(decode(&b), Some(vec![(0x10, 2), (0, 3), (0xF, 1)]));
    }

    #[test]
    fn a_header_with_more_than_eight_length_bytes_is_rejected() {
        // ln = 9: a cluster count wider than the u64 it is stored in
        assert_eq!(decode(&[0x09]), None);
    }

    #[test]
    fn an_overflowing_lcn_is_rejected() {
        // a run at i64::MAX followed by a +1 delta cannot be represented
        let b = [0x81, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x11, 0x01, 0x01];
        assert_eq!(decode(&b), None);
    }

    #[test]
    fn a_header_with_more_than_eight_offset_bytes_is_rejected() {
        // on = 9: no u64 LCN can be stored in a 9-byte offset field
        assert_eq!(decode(&[0x91, 0x01, 1, 2, 3, 4, 5, 6, 7, 8, 9]), None);
    }

    #[test]
    fn negative_first_non_sparse_lcn_is_rejected() {
        // first non-sparse run with delta -1 -> cumulative lcn = -1
        assert_eq!(decode(&[0x11, 0x01, 0xFF, 0x00]), None);
    }

    #[test]
    fn negative_delta_back_to_zero_is_valid() {
        // LCN 5 then delta -5 -> LCN 0
        let b = [0x11, 0x02, 0x05, 0x11, 0x03, 0xFB, 0x00];
        assert_eq!(decode(&b), Some(vec![(5, 2), (0, 3)]));
    }

    #[test]
    fn negative_delta_past_zero_is_rejected() {
        // LCN 5 then delta -6 -> LCN -1
        let b = [0x11, 0x02, 0x05, 0x11, 0x03, 0xFA, 0x00];
        assert_eq!(decode(&b), None);
    }

    #[test]
    fn sparse_run_after_positive_run_keeps_lcn() {
        // LCN 5, sparse run of 4 (on == 0), then delta +2 -> LCN 7
        let b = [0x11, 0x02, 0x05, 0x01, 0x04, 0x11, 0x01, 0x02, 0x00];
        assert_eq!(decode(&b), Some(vec![(5, 2), (0, 4), (7, 1)]));
    }

    #[test]
    fn a_table_lies_inside_its_volume_and_names_no_cluster_twice() {
        let fits = |runs: &[(u64, u64)]| fits_volume(runs, 1000, 4096, 100 * 4096);
        assert!(fits(&[(10, 20), (0, 500), (40, 60), (30, 10)]), "fragments in any order, a sparse run between");
        assert!(fits(&[(990, 10)]), "up to the last cluster");
        assert!(!fits(&[(990, 11)]), "past the end of the volume");
        assert!(!fits(&[(10, 20), (29, 5)]), "the last cluster of one run again");
        assert!(!fits(&[(10, 20), (10, 20)]), "the same run twice");
        assert!(!fits(&[(40, 60), (10, 31)]), "overlapping, the later one first on the disk");
        assert!(!fits(&[(u64::MAX, 2)]));
        assert!(!fits(&[(5, u64::MAX)]));
        assert!(fits(&[(0, u64::MAX)]), "a sparse run names no cluster; the table's length bounds it");
        assert!(fits_volume(&[(1, 1)], 1000, 4096, 1000 * 4096));
        assert!(!fits_volume(&[(1, 1)], 1000, 4096, 1000 * 4096 + 1), "a table longer than the volume");
        assert!(!fits_volume(&[(1, 1)], u64::MAX, 4096, 1), "a volume size that cannot be");
        assert!(!fits_volume(&[(1, 1)], 0, 4096, 1));
    }

    #[test]
    fn what_a_volume_claims_is_bounded() {
        assert_eq!(reserve(1024 * 1000, 1024), 500);
        assert_eq!(reserve(u64::MAX, 1024), 4 << 20, "a table that claims exabytes");
        assert_eq!(reserve(4096, 0), 2048, "no division by zero");
        assert_eq!(advance(5, 3), Some(8));
        assert_eq!(advance(u32::MAX - 1, 1), Some(u32::MAX));
        assert_eq!(advance(u32::MAX, 1), None, "no wrapping onto record 0");
        assert_eq!(advance(0, 1 << 32), None);
        assert!(chain_budget(1000) >= 1000 * 64);
        assert_eq!(chain_budget(usize::MAX), u64::MAX);
        let mut steps = 3;
        assert_eq!([spend(&mut steps), spend(&mut steps), spend(&mut steps), spend(&mut steps)], [true, true, false, false]);
    }
}
