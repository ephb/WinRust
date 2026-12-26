//! The mark Windows puts on a downloaded file (its `Zone.Identifier` stream, "Mark of the Web"): what comes out of a
//! marked archive carries the same mark, or SmartScreen, the "this file came from another computer" question and
//! Office's Protected View would never see that it came from the Internet. Every route out of an archive (extract,
//! "Extract here", open, drag and copy) writes it through here.
use std::{io, path::Path};

const STREAM: &str = ":Zone.Identifier";
/// A mark is a few short lines; anything longer is not read to its end.
const MAX_READ: usize = 16 << 10;
const MAX_URL: usize = 2048;
/// URLZONE_INTERNET: what a mark that cannot be read counts as.
const INTERNET: u32 = 3;

/// The mark of an archive, as the stream text every file from it gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Zone(String);

/// `ZoneId` and, where the archive's own mark has them, `ReferrerUrl` and `HostUrl`; nothing else is carried over.
/// A stream without a zone that can be read counts as the Internet.
pub(crate) fn from_text(text: &str) -> Zone {
    let value = |key: &str| text.lines().map(str::trim).find_map(|l| {
        let (k, v) = l.split_once('=')?;
        k.trim().eq_ignore_ascii_case(key).then(|| v.trim())
    });
    let id = value("ZoneId").and_then(|v| v.parse::<u32>().ok()).filter(|z| *z <= 4).unwrap_or(INTERNET);
    let mut out = format!("[ZoneTransfer]\r\nZoneId={id}\r\n");
    for key in ["ReferrerUrl", "HostUrl"] {
        let Some(v) = value(key) else { continue };
        let v: String = v.chars().filter(|c| !c.is_control()).take(MAX_URL).collect();
        if !v.is_empty() { out += &format!("{key}={v}\r\n"); }
    }
    Zone(out)
}

fn decode(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn stream_of(file: &Path) -> std::ffi::OsString {
    let mut s = crate::exact::exact(file).into_owned().into_os_string();
    s.push(STREAM);
    s
}

/// No such stream, or a volume that has no streams at all: the file has no mark.
fn absent(e: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION, ERROR_INVALID_NAME, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND};
    e.raw_os_error().is_some_and(|c| [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_INVALID_NAME, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED].contains(&(c as u32)))
}

/// The mark of `archive`; None when it has none. One that is there but cannot be read counts as the Internet.
pub(crate) fn of(archive: &Path) -> Option<Zone> {
    use std::io::Read;
    match std::fs::File::open(stream_of(archive)) {
        Ok(f) => {
            let mut bytes = Vec::new();
            match f.take(MAX_READ as u64).read_to_end(&mut bytes) {
                Ok(_) => Some(from_text(&decode(&bytes))),
                Err(_) => Some(from_text("")),
            }
        }
        Err(e) if absent(&e) => None,
        Err(_) => Some(from_text("")),
    }
}

/// Whether files in (or at) `path` can carry a mark: the volume has named streams (NTFS and ReFS, not FAT or exFAT).
pub(crate) fn holds_marks(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    const FILE_NAMED_STREAMS: u32 = 0x0004_0000;
    let p = crate::w(&path.to_string_lossy());
    let mut root = [0u16; 600];
    let mut flags = 0u32;
    unsafe {
        GetVolumePathNameW(p.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
            && GetVolumeInformationW(root.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), &mut flags, std::ptr::null_mut(), 0) != 0
            && flags & FILE_NAMED_STREAMS != 0
    }
}

impl Zone {
    /// Puts the mark on `file` (which exists; it may still be open for writing). On a volume without streams there is
    /// nothing to write and Windows itself keeps no mark there: that alone is no error. Anything else is, and the
    /// caller must not leave the file behind unmarked.
    pub(crate) fn mark(&self, file: &Path) -> io::Result<()> {
        match std::fs::write(stream_of(file), self.0.as_bytes()) {
            Err(_) if !holds_marks(file) => Ok(()),
            r => r,
        }
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> &str { &self.0 }
}

/// `zone.mark(file)` when the archive has a mark.
pub(crate) fn mark(zone: Option<&Zone>, file: &Path) -> io::Result<()> {
    zone.map_or(Ok(()), |z| z.mark(file))
}

/// Whether what comes out of `archive` may be put into the folder `out` to be opened from there: a marked archive
/// needs a place where its files keep the mark.
pub(crate) fn may_open_from(archive: &Path, out: &Path) -> io::Result<()> {
    if of(archive).is_none() || holds_marks(out) { return Ok(()); }
    Err(io::Error::from_raw_os_error(windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rx-zone-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn keeps_the_zone_and_the_two_urls_only() {
        let z = from_text("[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://a.example/\r\nHostUrl=https://a.example/x.zip\r\nLastWriterPackageFamilyName=x\r\n");
        assert_eq!(z.text(), "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://a.example/\r\nHostUrl=https://a.example/x.zip\r\n");
        assert_eq!(from_text("zoneid = 4").text(), "[ZoneTransfer]\r\nZoneId=4\r\n");
    }

    #[test]
    fn a_mark_that_says_nothing_readable_is_the_internet() {
        for odd in ["", "garbage", "ZoneId=abc", "ZoneId=99", "ZoneId=-1"] {
            assert_eq!(from_text(odd).text(), "[ZoneTransfer]\r\nZoneId=3\r\n", "{odd}");
        }
        // a value cannot bring lines of its own
        assert_eq!(from_text("ZoneId=3\nHostUrl=a\u{1}b").text(), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=ab\r\n");
    }

    #[test]
    fn utf16_marks_are_read() {
        let bytes: Vec<u8> = [0xFF, 0xFE].into_iter().chain("ZoneId=2\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(from_text(&decode(&bytes)).text(), "[ZoneTransfer]\r\nZoneId=2\r\n");
    }

    #[test]
    fn a_mark_goes_from_the_archive_to_the_file_even_while_it_is_written() {
        let d = temp("carry");
        if !holds_marks(&d) { return; } // a temp folder on FAT: nothing to test
        let (arc, out) = (d.join("a.zip"), d.join("out.exe"));
        std::fs::write(&arc, "x").unwrap();
        assert_eq!(of(&arc), None);
        std::fs::write(stream_of(&arc), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://h.example/a.zip\r\n").unwrap();
        let zone = of(&arc).expect("the archive is marked");
        let open = crate::exact::File::create_new(&out).unwrap(); // as the extraction holds it
        zone.mark(&out).unwrap();
        drop(open);
        assert_eq!(of(&out), Some(zone));
        assert!(may_open_from(&arc, &d).is_ok());
        let _ = std::fs::remove_dir_all(d); // best effort: a virus scanner may still hold a new file
    }

    #[test]
    fn an_odd_name_is_marked_as_that_very_file() {
        let d = temp("odd");
        if !holds_marks(&d) { return; }
        let file = d.join("nul.txt");
        std::fs::write(crate::exact::exact(&file), "x").unwrap();
        from_text("ZoneId=3").mark(&file).unwrap();
        assert!(of(&file).is_some());
        let _ = std::fs::remove_dir_all(format!(r"\\?\{}", d.display()));
    }
}
