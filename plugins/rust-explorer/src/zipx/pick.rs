//! Which entries of an archive belong to the chosen names.
use super::read::central_directory;
use std::{fs, path::Path};

/// Unpacked size of `names` and of what is in them, and how many files and folders that is, as the archive declares
/// them; (0, 0) when the archive cannot be read.
pub fn size_of(archive: &Path, names: &[String]) -> (u64, u64) {
    let (pick, mut total, mut entries) = (chosen(names), 0u64, 0u64);
    let _ = fs::File::open(archive).and_then(|mut f| central_directory(&mut f, |name, e| if pick(&name).is_some() { total = total.saturating_add(e.usize); entries += 1; }));
    (total, entries)
}

/// Whether `names` may be taken out at once, with no progress window and no Cancel: little enough, in few enough
/// files. Anything else goes through a job, or (a drag) for as long as the mouse button is held.
pub fn fits_sync(archive: &Path, names: &[String]) -> bool {
    let (bytes, entries) = size_of(archive, names);
    bytes <= super::SYNC_MAX && entries <= super::SYNC_ENTRIES
}

/// Where an entry goes when `names` are taken out; None for the others.
pub(super) fn chosen(names: &[String]) -> impl Fn(&str) -> Option<String> + '_ {
    let chosen: std::collections::HashSet<&str> = names.iter().map(|s| s.trim_matches('/')).collect();
    move |n: &str| -> Option<String> {
        let n = n.replace('\\', "/");
        let n = n.trim_start_matches('/');
        let entry = n.trim_end_matches('/');
        // the entry itself or a folder above it was chosen: look up each of its prefixes
        let end = entry.match_indices('/').map(|(i, _)| i).chain([entry.len()]).find(|&end| chosen.contains(&entry[..end]))?;
        Some(n[entry[..end].rfind('/').map_or(0, |i| i + 1)..].to_string())
    }
}
