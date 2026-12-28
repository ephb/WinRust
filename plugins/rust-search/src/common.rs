// Shared by rs and rs-launcher: drive discovery and the pipe client.
#![allow(dead_code)]
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};

const DRIVE_FIXED: u32 = 3;

#[allow(unused_imports)] // each binary uses its own part
pub use winrust_common::search::{ask, drive_letters, pipe_name};

/// Which lines of a service's reply are results (`winrust_common::search::reply`): the pipe client drops the others,
/// and what rs and the launcher show, open or ask an icon for is checked with the same two once more.
#[allow(unused_imports)]
pub use winrust_common::search::{drive_path, path_on};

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
