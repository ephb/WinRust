// Shared by rs and rs-launcher: drive discovery and the pipe client.
#![allow(dead_code)]
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};

const DRIVE_FIXED: u32 = 3;

#[allow(unused_imports)] // each binary uses its own part
pub use winrust_common::search::{ask, drive_letters, pipe_name};

/// A line of a service's reply that is a file on a drive of this PC: `X:\name...`, with no control character in it.
/// The service is trusted, the names in its index are whatever a disk holds: a line that is no such path (a network
/// path, a relative one, an instant row's marker) is not shown, not opened and not asked for an icon.
pub fn drive_path(line: &str) -> bool {
    let b = line.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && b[3] != b'\\' && !line.chars().any(char::is_control)
}

/// [`drive_path`] on drive `d`.
pub fn path_on(line: &str, d: char) -> bool {
    drive_path(line) && line.starts_with(|c: char| c.eq_ignore_ascii_case(&d))
}

/// Fixed (non-removable, non-network) drives formatted as NTFS: the ones the service can index.
pub fn fixed_ntfs_drives() -> Vec<char> {
    drive_letters()
        .into_iter()
        .filter(|d| {
            let root: Vec<u16> = format!("{d}:\\").encode_utf16().chain([0]).collect();
            let mut fs = [0u16; 16];
            let (ty, ok) = unsafe {
                let ty = GetDriveTypeW(root.as_ptr());
                let null = std::ptr::null_mut();
                (ty, GetVolumeInformationW(root.as_ptr(), null, 0, null as _, null as _, null as _, fs.as_mut_ptr(), 16))
            };
            ty == DRIVE_FIXED && ok != 0 && String::from_utf16_lossy(&fs).trim_end_matches('\0') == "NTFS"
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_on_a_local_drive_are_results() {
        for good in [r"C:\a", r"d:\Users\me\Report Final.TXT", "C:\\公司\\報表.txt"] {
            assert!(drive_path(good), "{good}");
        }
        for bad in ["", "C:", r"C:\", r"\\server\share\a.lnk", r"\\?\C:\a", r"C:\\server\a", "a.txt", r"..\a", "C:a", "\u{1}row", "\u{2}ok", "C:\\a\rb", "C:\\a\tb", "C:\\a\u{85}b", "... 5 more (page:2)", "https://x.org/a"] {
            assert!(!drive_path(bad), "{bad:?}");
        }
        assert!(path_on(r"c:\a", 'C') && path_on(r"C:\a", 'c') && !path_on(r"D:\a", 'C') && !path_on(r"\\C\a", 'C'));
    }
}
