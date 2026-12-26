//! Unpacking a downloaded zip archive into a folder, within limits: an archive is refused as a whole, not unpacked
//! in part, when it holds too much, too many files, or a name that would leave the folder or mean something else
//! to Windows.
use std::path::{Component, Path, PathBuf};

/// What an archive may hold.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    /// Unpacked bytes of all files together, counted while they are written: the sizes an archive declares are its
    /// author's word.
    pub bytes: u64,
}

/// A store app: more than enough for a program with its data, far below what fills a disk.
pub const STORE_LIMITS: Limits = Limits { entries: 20_000, bytes: 1 << 30 };

/// The place of an archive entry under the target folder, or None for a name to refuse: one that leaves the folder
/// (`..`, a drive, a root), names a stream (`a.txt:x`) or a device (`NUL`, `com1.txt`), or that Windows would store
/// under another name (a dot or blank at the end of a part).
pub fn entry_path(name: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in name.components() {
        let Component::Normal(part) = c else { return None };
        let part = part.to_str()?;
        let plain = !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.chars().any(|ch| ch.is_control() || matches!(ch, ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\\' | '/'))
            && !crate::files::is_device_name(part.split('.').next().unwrap_or(part).trim_end());
        if !plain {
            return None;
        }
        out.push(part);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Extract a zip archive's bytes into `dir` (creates it), within `STORE_LIMITS`.
pub fn extract_zip(data: &[u8], dir: &Path) -> Result<(), String> {
    extract_zip_within(data, dir, STORE_LIMITS)
}

/// Extract a zip archive's bytes into `dir` (creates it). Any entry with a refused name, more entries than
/// `limits.entries` or more unpacked bytes than `limits.bytes` end it with an error; the caller removes `dir`.
pub fn extract_zip_within(data: &[u8], dir: &Path, limits: Limits) -> Result<(), String> {
    use std::io::{Cursor, Read, Write};
    let err = |e: std::io::Error| e.to_string();
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    if archive.len() > limits.entries {
        return Err(format!("the archive holds more than {} entries", limits.entries));
    }
    std::fs::create_dir_all(dir).map_err(err)?;
    let mut left = limits.bytes;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let rel = file.enclosed_name().and_then(|n| entry_path(&n)).ok_or_else(|| "the archive holds a file name that is not allowed".to_string())?;
        let outpath = dir.join(rel);
        if file.is_dir() {
            std::fs::create_dir_all(&outpath).map_err(err)?;
            continue;
        }
        if let Some(p) = outpath.parent() {
            std::fs::create_dir_all(p).map_err(err)?;
        }
        // create_new: two entries with one name (or names Windows takes for one) do not overwrite each other
        let mut outfile = std::fs::OpenOptions::new().write(true).create_new(true).open(&outpath).map_err(err)?;
        let mut buf = [0u8; 1 << 16];
        loop {
            let n = file.read(&mut buf).map_err(err)?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64).ok_or_else(|| format!("the archive unpacks to more than {} MB", limits.bytes >> 20))?;
            outfile.write_all(&buf[..n]).map_err(err)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("winrust-unzip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn entry_names_stay_inside_and_mean_what_they_say() {
        for ok in ["app.exe", "data/readme.txt", "a b/c-d_e.dll"] {
            assert!(entry_path(Path::new(ok)).is_some(), "{ok}");
        }
        for bad in ["", "../x", "a/../../x", "/x", "C:/x", "C:x", "a.txt:stream", "NUL", "dir/com1.txt", "dir/aux", "a./b", "a /b", "trail.", "trail ", "q?.txt", "a\u{1}b"] {
            assert!(entry_path(Path::new(bad)).is_none(), "accepted {bad:?}");
        }
    }

    #[test]
    fn an_archive_unpacks_within_its_limits() {
        let d = scratch("ok");
        extract_zip_within(&zip_of(&[("a.txt", b"one"), ("sub/b.txt", b"two")]), &d, Limits { entries: 2, bytes: 6 }).unwrap();
        assert_eq!(std::fs::read(d.join("sub").join("b.txt")).unwrap(), b"two");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn too_much_or_too_many_is_refused() {
        let big = vec![0u8; 1 << 20]; // a megabyte of zeros: a few hundred bytes packed
        let z = zip_of(&[("a.bin", &big), ("b.bin", &big)]);
        assert!(z.len() < 1 << 16);
        let d = scratch("bytes");
        assert!(extract_zip_within(&z, &d, Limits { entries: 10, bytes: (1 << 20) + 5 }).unwrap_err().contains("unpacks"));
        let _ = std::fs::remove_dir_all(&d);
        let d = scratch("count");
        assert!(extract_zip_within(&z, &d, Limits { entries: 1, bytes: 1 << 30 }).unwrap_err().contains("entries"));
        assert!(!d.exists(), "nothing is made for an archive refused by its count");
    }

    #[test]
    fn a_hostile_name_refuses_the_whole_archive() {
        for name in ["../evil.txt", "ok/../../evil.txt", "a.txt:ads", "NUL.txt", "a.txt."] {
            let d = scratch("name");
            let r = extract_zip_within(&zip_of(&[("fine.txt", b"x"), (name, b"y")]), &d, STORE_LIMITS);
            assert!(r.is_err(), "unpacked {name:?}");
            let _ = std::fs::remove_dir_all(&d);
        }
        let d = scratch("twice");
        assert!(extract_zip_within(&zip_of(&[("A.txt", b"x"), ("a.txt", b"y")]), &d, STORE_LIMITS).is_err(), "one name twice");
        let _ = std::fs::remove_dir_all(&d);
    }
}
