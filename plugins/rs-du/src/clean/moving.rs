//! Moving a file or folder into the quarantine and back, with administrator rights, without being led elsewhere.
//!
//! One end of every move lies in a folder of the user (Downloads, Videos), which that user's programs can change
//! while this runs: a folder on the way can be swapped for a junction, and a move by path would then take a file
//! from, or put one into, a place of somebody else's choosing. So both ends are opened first and checked on the open
//! handle: the path Windows reports for the handle has to be the very path that was asked for (any link on the way
//! would show as a different one). The move is then done on the handle of the source; the destination folder stays
//! open without delete sharing meanwhile, so neither it nor a folder above it can be renamed or replaced.
use std::{ffi::OsStr, fs, io, os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle}, path::{Component, Path, Prefix}};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO, FileRenameInfo,
    GetFileInformationByHandle, GetFinalPathNameByHandleW, SetFileInformationByHandle,
};

const LIST_AND_TRAVERSE: u32 = 0x0001 | 0x0020;
const READ_ATTRIBUTES: u32 = 0x0080;
const DELETE: u32 = 0x0001_0000;
const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;

fn refused(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, what)
}

/// `X:\a\b` as UTF-16 with a plain drive prefix: an absolute path on a drive, without `.` or `..`. None for anything else.
fn plain(path: &Path) -> Option<Vec<u16>> {
    let mut parts = path.components();
    let drive = match parts.next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => return None,
        },
        _ => return None,
    };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    let mut out: Vec<u16> = vec![u16::from(drive), u16::from(b':')];
    for c in parts {
        let Component::Normal(name) = c else { return None };
        out.push(u16::from(b'\\'));
        out.extend(name.encode_wide());
    }
    if out.len() == 2 {
        out.push(u16::from(b'\\'));
    }
    Some(out)
}

/// The path Windows reports for an open handle (`\\?\X:\a\b`) is `asked`: the same names in the same order, only the
/// case of ASCII letters may differ. Anything Windows had to resolve on the way (a junction, a symbolic link, a
/// short 8.3 name) makes the two differ, and that is refused.
pub(super) fn same_path(reported: &[u16], asked: &Path) -> bool {
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let Some(reported) = reported.strip_prefix(&prefix[..]) else { return false };
    let lower = |c: &u16| if (u16::from(b'A')..=u16::from(b'Z')).contains(c) { c + 32 } else { *c };
    plain(asked).is_some_and(|a| a.len() == reported.len() && a.iter().map(lower).eq(reported.iter().map(lower)))
}

fn by_handle(f: &fs::File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut i) } == 0 { Err(io::Error::last_os_error()) } else { Ok(i) }
}

fn final_path(f: &fs::File) -> io::Result<Vec<u16>> {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(n);
    Ok(buf)
}

/// Opens what is at `path` itself (a link there is opened as the link, not followed) and returns it only when it is
/// no link and really lies at `path`.
fn open_exact(path: &Path, access: u32, share: u32) -> io::Result<(fs::File, BY_HANDLE_FILE_INFORMATION)> {
    let f = fs::OpenOptions::new().access_mode(access | READ_ATTRIBUTES).share_mode(share).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let info = by_handle(&f)?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(refused("a link"));
    }
    if !same_path(&final_path(&f)?, path) {
        return Err(refused("the path leads through a link"));
    }
    Ok((f, info))
}

/// One plain file name: nothing that could name another folder or a stream.
fn plain_name(name: &OsStr) -> bool {
    let n: Vec<u16> = name.encode_wide().collect();
    !n.is_empty() && n != [u16::from(b'.')] && n != [u16::from(b'.'); 2] && !n.iter().any(|&c| c < 32 || b"\\/:*?\"<>|".iter().any(|&b| c == u16::from(b)))
}

/// Moves the file or folder `from` into the folder `dir` under `name`. Both must be absolute paths on the same
/// drive. Refused when either path leads through a link, when `from` is a link or a file with a second hard link,
/// or when something already has that name in `dir`.
pub(super) fn move_into(from: &Path, dir: &Path, name: &OsStr) -> io::Result<()> {
    if !plain_name(name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file name"));
    }
    // no delete sharing: while this is open the folder and those above it stay where they are
    let (_dest, dest_info) = open_exact(dir, LIST_AND_TRAVERSE, SHARE_READ_WRITE)?;
    if dest_info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder"));
    }
    let (src, src_info) = open_exact(from, DELETE, SHARE_ALL)?;
    if src_info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && src_info.nNumberOfLinks > 1 {
        return Err(refused("the file has a hard link"));
    }
    let mut to: Vec<u16> = r"\\?\".encode_utf16().collect();
    to.extend(plain(dir).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not an absolute path on a drive"))?);
    if to.last() != Some(&u16::from(b'\\')) {
        to.push(u16::from(b'\\'));
    }
    to.extend(name.encode_wide());
    rename(&src, &to)
}

/// Renames the open file to the full path `to`; fails when that name is taken.
fn rename(f: &fs::File, to: &[u16]) -> io::Result<()> {
    let name_at = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = name_at + (to.len() + 1) * 2;
    let mut buf = vec![0u64; bytes.div_ceil(8)]; // u64: the structure holds a handle
    let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = (to.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(to.as_ptr(), buf.as_mut_ptr().cast::<u8>().add(name_at).cast::<u16>(), to.len());
        if SetFileInformationByHandle(f.as_raw_handle(), FileRenameInfo, info.cast(), bytes as u32) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn a_handle_must_report_the_path_that_was_asked_for() {
        assert!(same_path(&wide(r"\\?\C:\Users\me\Downloads\a.exe"), Path::new(r"c:\users\ME\downloads\A.EXE")));
        assert!(same_path(&wide(r"\\?\C:\Users\me\Downloads"), Path::new(r"\\?\C:\Users\me\Downloads")));
        assert!(same_path(&wide(r"\\?\D:\"), Path::new(r"D:\")));
        assert!(same_path(&wide(r"\\?\C:\Users\me\Downloads"), Path::new(r"C:\Users\me\Downloads\")), "a closing backslash is no name");
        for (reported, asked) in [
            (r"\\?\C:\Program Files\App\a.exe", r"C:\Users\me\Downloads\a.exe"), // a junction led elsewhere
            (r"\\?\C:\Users\me\Downloads\a.exe", r"C:\Users\me\DOWNLO~1\a.exe"),  // a short name was resolved
            (r"\\?\C:\Users\me\Downloads\a.exe", r"C:\Users\me\Downloads\..\Downloads\a.exe"),
            (r"\\?\C:\Users\me\Downloads\a.exe", r"Downloads\a.exe"),
            (r"\\?\C:\Users\me\Downloads\a.exe", r"C:Downloads\a.exe"),
            (r"\\?\UNC\server\share\a.exe", r"\\server\share\a.exe"),
            (r"C:\Users\me\a.exe", r"C:\Users\me\a.exe"),                         // not what Windows reports
            (r"\\?\C:\Users\me\ä.exe", r"C:\Users\me\Ä.exe"),                     // only ASCII case is folded
            (r"\\?\C:\Users\me\a.exe", r"C:\Users\me\a.exe.bak"),
        ] {
            assert!(!same_path(&wide(reported), Path::new(asked)), "{reported} / {asked}");
        }
    }

    #[test]
    fn names_that_would_leave_the_folder_are_refused() {
        for ok in ["1_setup.exe", "0_My Video (2).mkv", "3_.hidden"] {
            assert!(plain_name(OsStr::new(ok)), "{ok}");
        }
        for bad in ["", ".", "..", r"a\b", "a/b", "a:b", "a*", "a\nb"] {
            assert!(!plain_name(OsStr::new(bad)), "{bad:?}");
        }
    }

    #[test]
    fn a_move_goes_where_it_was_asked_to_or_nowhere() {
        // the long, link-free form of the temp folder, as the cleaner gets its paths from the file system itself
        let base = fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("rs-du-test-move-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for d in ["from/folder", "to", "elsewhere"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        fs::write(base.join("from/a.bin"), b"a").unwrap();
        fs::write(base.join("from/folder/b.bin"), b"b").unwrap();
        fs::write(base.join("elsewhere/a.bin"), b"not yours").unwrap();

        move_into(&base.join("from/a.bin"), &base.join("to"), OsStr::new("1_a.bin")).unwrap();
        assert_eq!(fs::read(base.join("to/1_a.bin")).unwrap(), b"a");
        assert!(!base.join("from/a.bin").exists());
        move_into(&base.join("from/folder"), &base.join("to"), OsStr::new("2_folder")).unwrap();
        assert_eq!(fs::read(base.join("to/2_folder/b.bin")).unwrap(), b"b");
        // the name is taken: nothing is replaced
        fs::write(base.join("from/a.bin"), b"second").unwrap();
        assert!(move_into(&base.join("from/a.bin"), &base.join("to"), OsStr::new("1_a.bin")).is_err());
        assert_eq!(fs::read(base.join("to/1_a.bin")).unwrap(), b"a");

        // a junction in the place of the source's folder, and in the place of the destination
        let link = base.join("link");
        let cmd = winrust_common::launch::system_program("cmd");
        assert!(std::process::Command::new(&cmd).args(["/c", "mklink", "/J"]).arg(&link).arg(base.join("elsewhere")).output().unwrap().status.success());
        assert!(move_into(&link.join("a.bin"), &base.join("to"), OsStr::new("3_a.bin")).is_err(), "taken from behind a junction");
        assert!(move_into(&base.join("from/a.bin"), &link, OsStr::new("4_a.bin")).is_err(), "put behind a junction");
        assert!(move_into(&link, &base.join("to"), OsStr::new("5_link")).is_err(), "the junction itself");
        assert_eq!(fs::read(base.join("elsewhere/a.bin")).unwrap(), b"not yours");
        assert_eq!(fs::read_dir(base.join("elsewhere")).unwrap().count(), 1);
        assert!(base.join("from/a.bin").is_file());

        // a second name for the file: refused
        fs::hard_link(base.join("from/a.bin"), base.join("from/twin.bin")).unwrap();
        assert!(move_into(&base.join("from/a.bin"), &base.join("to"), OsStr::new("6_a.bin")).is_err());
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }
}
