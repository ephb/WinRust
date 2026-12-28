//! Reading `AppxManifest.xml` of a package whose folder is named in the user's own registry (`HKCU`): the value is
//! any program's to write, and this may run elevated. So the folder has to be a plain path on a local fixed drive (no
//! share, device or pipe, nothing relative), and the file a real file of a few megabytes at most that is where the
//! path says: one reached through a link (a junction, a symbolic link, a mapped name) is somewhere else and is left
//! alone. An entry whose manifest fails any of this is not shown.
use std::{fs::File, io::Read, os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle}, path::Path};

/// A manifest is a few kilobytes; one of Windows' largest (Office) stays well under a megabyte.
const MAX_BYTES: u64 = 4 << 20;

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_TYPE_DISK: u32 = 1;
const DRIVE_FIXED: u32 = 3;

/// `X:\folder\...` written out in full: a drive letter, plain components, nothing a device or stream name could hide in.
pub(super) fn plain_drive_path(root: &str) -> bool {
    let b = root.as_bytes();
    if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return false;
    }
    let rest = root[3..].strip_suffix('\\').unwrap_or(&root[3..]);
    !rest.is_empty() && rest.split('\\').all(|part| {
        !part.is_empty() && part != "." && part != ".." && !part.ends_with([' ', '.']) && !part.contains(|c: char| c.is_control() || "/:*?\"<>|".contains(c))
    })
}

/// The drive of `root` is a fixed disk of this machine (not a network, removable or virtual one).
fn on_fixed_drive(root: &str) -> bool {
    let drive = super::w(&format!("{}\\", &root[..2]));
    unsafe { winapi::um::fileapi::GetDriveTypeW(drive.as_ptr()) == DRIVE_FIXED }
}

/// The path Windows gives for an open file, as `X:\...`; None for anything that is not on a drive letter.
fn final_path(file: &File) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { winapi::um::fileapi::GetFinalPathNameByHandleW(file.as_raw_handle().cast(), buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..n]);
    let path = path.strip_prefix(r"\\?\")?;
    (!path.starts_with("UNC\\")).then(|| path.to_string())
}

/// The bytes of `AppxManifest.xml` in the package folder `root`; None when the folder or the file is not acceptable
/// (see the module text) or cannot be read.
pub(super) fn read(root: &str) -> Option<Vec<u8>> {
    if !plain_drive_path(root) || !on_fixed_drive(root) {
        return None;
    }
    let path = Path::new(root).join("AppxManifest.xml");
    // a link in the file's own place is opened as itself and then refused, not followed
    let file = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&path).ok()?;
    let meta = file.metadata().ok()?;
    let disk = unsafe { winapi::um::fileapi::GetFileType(file.as_raw_handle().cast()) } == FILE_TYPE_DISK;
    if !disk || !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || meta.len() > MAX_BYTES {
        return None;
    }
    // a folder on the way that is a link leads somewhere else: the file must be where the path says
    if !final_path(&file)?.eq_ignore_ascii_case(&path.to_string_lossy()) {
        return None;
    }
    let mut bytes = Vec::new();
    // the size was checked on the handle; the limit here holds even if the file grows meanwhile
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_folder_is_a_plain_path_on_a_drive() {
        for ok in [r"C:\Program Files\WindowsApps\Microsoft.YourPhone_1.0.0.0_x64__8wekyb3d8bbwe", r"C:\Windows\SystemApps\Microsoft.Windows.Search_cw5n1h2txyewy", r"D:\WindowsApps\Pkg\", r"c:\a"] {
            assert!(plain_drive_path(ok), "{ok}");
        }
        for bad in ["", r"C:\", r"C:", r"\\server\share\Pkg", r"\\?\C:\Pkg", r"\\.\pipe\x", r"\\.\C:\Pkg", r"\Pkg", r"Pkg", r"C:Pkg", r"C:/Pkg", r"C:\a\..\b", r"C:\a\.\b", r"C:\a\\b", r"C:\a:stream", r"C:\a\b ", r"C:\a.\b", "C:\\a\nb", r"C:\a*", r"1:\a"] {
            assert!(!plain_drive_path(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_manifest_is_read_only_as_a_real_file_where_the_path_says() {
        let dir = std::env::temp_dir().join(format!("rtaskmgr-manifest-{}", std::process::id()));
        let (pkg, other) = (dir.join("pkg"), dir.join("other"));
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        // the temp folder may be named through a link or a short name: take the path Windows gives for it
        let real = |p: &Path| std::fs::canonicalize(p).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let (pkg, other) = (real(&pkg), real(&other));
        assert_eq!(read(&pkg), None, "no manifest");
        std::fs::write(Path::new(&pkg).join("AppxManifest.xml"), b"<Package/>").unwrap();
        if on_fixed_drive(&pkg) {
            assert_eq!(read(&pkg).as_deref(), Some(&b"<Package/>"[..]));
            assert_eq!(read(&format!(r"{pkg}\")).as_deref(), Some(&b"<Package/>"[..]));
            // a folder that is a junction to the package is not the package
            let link = format!(r"{other}\link");
            let made = std::process::Command::new(winrust_common::launch::system_program("cmd.exe")).args(["/d", "/c", "mklink", "/J", &link, &pkg]).output().is_ok_and(|o| o.status.success());
            if made {
                assert!(Path::new(&link).join("AppxManifest.xml").is_file());
                assert_eq!(read(&link), None, "through a junction");
                let _ = std::fs::remove_dir(&link);
            }
        }
        // too long
        std::fs::write(Path::new(&other).join("AppxManifest.xml"), vec![b' '; (MAX_BYTES + 1) as usize]).unwrap();
        assert_eq!(read(&other), None);
        assert_eq!(read(r"\\localhost\C$\Windows"), None);
        assert_eq!(read(r"\\.\pipe\rtaskmgr-no-such-pipe"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
