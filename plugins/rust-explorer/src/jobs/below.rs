//! Removing what a job listed, so that it is the listed thing that goes. A delete and the clean-up of a move first walk
//! the tree and remove afterwards, by path. Meanwhile someone who can write to the tree could put a junction where a
//! folder was, and the paths below it would then name files elsewhere. So nothing is removed by path here: the entry
//! is opened (a link as the link itself), the open handle is asked where its file really is, and only when that is
//! the listed place below the folder the user chose, on the same volume, is it deleted, through that same handle.
//! The folder the chosen items are in is taken as the user wrote it, links and all.
use super::volume::long_path;
use std::{io, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, path::{Path, PathBuf}};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_NOT_SAME_DEVICE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileBasicInfo, FileDispositionInfo, GetFileInformationByHandle,
        GetFinalPathNameByHandleW, OPEN_EXISTING, SetFileInformationByHandle,
    },
};

const DELETE: u32 = 0x0001_0000;
const READ_ATTRIBUTES: u32 = 0x80;
const WRITE_ATTRIBUTES: u32 = 0x100;
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
/// FILE_NAME_OPENED | VOLUME_NAME_NONE: the path on its volume, links resolved, as every file system can tell it.
const OPENED_NO_VOLUME: u32 = 0x8 | 0x4;

/// A folder that holds chosen items: where it really is.
struct Root { path: PathBuf, serial: u32, place: String }

pub(crate) struct Below { roots: Vec<Root> }

fn open(path: &Path, access: u32, reparse: u32) -> io::Result<OwnedHandle> {
    let h = unsafe { CreateFileW(long_path(path).as_ptr(), access, SHARE_ALL, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | reparse, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
    Ok(unsafe { OwnedHandle::from_raw_handle(h as _) })
}

/// The volume's serial number, the attributes, and the path on the volume (lower case, no `\` at its end).
fn whereabouts(h: &OwnedHandle) -> io::Result<(u32, u32, String)> {
    let raw = h.as_raw_handle() as HANDLE;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(raw, &mut info) } == 0 { return Err(io::Error::last_os_error()); }
    let mut buf = vec![0u16; 1024];
    loop {
        let n = unsafe { GetFinalPathNameByHandleW(raw, buf.as_mut_ptr(), buf.len() as u32, OPENED_NO_VOLUME) } as usize;
        if n == 0 { return Err(io::Error::last_os_error()); }
        if n < buf.len() { buf.truncate(n); break; }
        buf.resize(n + 1, 0);
    }
    Ok((info.dwVolumeSerialNumber, info.dwFileAttributes, place(&String::from_utf16_lossy(&buf))))
}

fn place(path_on_volume: &str) -> String { path_on_volume.trim_end_matches('\\').to_lowercase() }

/// Where the entry `rel` of a root at `root_place` has to be.
fn expected(root_place: &str, rel: &Path) -> String {
    rel.components().fold(root_place.to_string(), |mut s, c| {
        s.push('\\');
        s += &c.as_os_str().to_string_lossy().to_lowercase();
        s
    })
}

fn refused() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, winrust_common::t!("папка на пути заменена ссылкой", "a folder on the way was replaced by a link", ja: "途中のフォルダーがリンクに置き換えられました", pt: "uma pasta no caminho foi substituída por um link", zh: "路径中的文件夹已被替换为链接", cs: "složka v cestě byla nahrazena odkazem", es: "una carpeta de la ruta fue sustituida por un vínculo", de: "ein Ordner im Pfad wurde durch eine Verknüpfung ersetzt", fr: "un dossier du chemin a été remplacé par un lien", tr: "yoldaki bir klasör bir bağlantıyla değiştirildi", tw: "路徑中的資料夾已被取代為連結", ko: "경로의 폴더가 링크로 바뀌었습니다", uk: "теку на шляху замінено посиланням"))
}

impl Below {
    /// For the chosen items `tops`: the folders they are in are looked up now, once.
    pub(crate) fn of<'a>(tops: impl IntoIterator<Item = &'a Path>) -> io::Result<Below> {
        let mut roots: Vec<Root> = Vec::new();
        for top in tops {
            let Some(dir) = top.parent().filter(|d| !d.as_os_str().is_empty()) else { return Err(io::ErrorKind::InvalidInput.into()) };
            if roots.iter().any(|r| r.path == dir) { continue; }
            let (serial, _, place) = whereabouts(&open(dir, READ_ATTRIBUTES, 0)?)?;
            roots.push(Root { path: dir.to_path_buf(), serial, place });
        }
        Ok(Below { roots })
    }

    /// Deletes the file, the empty folder or the link at `path`, which was listed below one of the chosen items. A
    /// read-only one too. Refused when `path` no longer leads to that place.
    pub(crate) fn remove(&self, path: &Path) -> io::Result<()> {
        // the folder of the chosen item it is in: of two that fit, the deeper one
        let root = self.roots.iter().filter(|r| path != r.path && path.starts_with(&r.path)).max_by_key(|r| r.path.as_os_str().len()).ok_or(io::ErrorKind::InvalidInput)?;
        let rel = path.strip_prefix(&root.path).map_err(|_| io::ErrorKind::InvalidInput)?;
        // with the right to clear "read-only" where we have it; a file we may only delete is still deleted
        let h = match open(path, DELETE | READ_ATTRIBUTES | WRITE_ATTRIBUTES, FILE_FLAG_OPEN_REPARSE_POINT) {
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => open(path, DELETE | READ_ATTRIBUTES, FILE_FLAG_OPEN_REPARSE_POINT)?,
            r => r?,
        };
        let (serial, attributes, place) = whereabouts(&h)?;
        if serial != root.serial { return Err(io::Error::from_raw_os_error(ERROR_NOT_SAME_DEVICE as i32)); }
        if place != expected(&root.place, rel) { return Err(refused()); }
        delete(&h, attributes)
    }
}

/// Marks the open file for deletion; it goes when the handle closes.
fn delete(h: &OwnedHandle, attributes: u32) -> io::Result<()> {
    let raw = h.as_raw_handle() as HANDLE;
    // FILE_DISPOSITION_INFO_EX: DELETE | POSIX_SEMANTICS | IGNORE_READONLY_ATTRIBUTE (NTFS since Windows 10 1809)
    let flags: u32 = 0x1 | 0x2 | 0x10;
    if unsafe { SetFileInformationByHandle(raw, 21, (&raw const flags).cast(), 4) } != 0 { return Ok(()); }
    let one = 1u8; // FILE_DISPOSITION_INFO { DeleteFile: TRUE }
    let plain = |raw| unsafe { SetFileInformationByHandle(raw, FileDispositionInfo, (&raw const one).cast(), 1) } != 0;
    if plain(raw) { return Ok(()); }
    let e = io::Error::last_os_error();
    if attributes & FILE_ATTRIBUTE_READONLY == 0 { return Err(e); }
    // other file systems: "read-only" off first, on this very file
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() }; // times of 0: left as they are
    basic.FileAttributes = match attributes & !FILE_ATTRIBUTE_READONLY { 0 => FILE_ATTRIBUTE_NORMAL, a => a };
    if unsafe { SetFileInformationByHandle(raw, FileBasicInfo, (&raw const basic).cast(), size_of::<FILE_BASIC_INFO>() as u32) } == 0 { return Err(e); }
    if plain(raw) { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exact::exact;
    use std::{fs, os::windows::process::CommandExt};

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rx-below-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(format!(r"\\?\{}", d.display()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn junction(link: &Path, to: &Path) {
        let ok = std::process::Command::new(winrust_common::launch::system_tool("cmd").unwrap()).creation_flags(0x0800_0000).args(["/c", "mklink", "/J"]).arg(link).arg(to).output().unwrap().status.success();
        assert!(ok, "mklink /J");
    }

    #[test]
    fn where_an_entry_has_to_be() {
        assert_eq!(expected(r"\users\u\docs", Path::new(r"Proj\A.txt")), r"\users\u\docs\proj\a.txt");
        assert_eq!(expected("", Path::new("top")), r"\top"); // chosen in the root of a drive
        assert_eq!(place(r"\Users\U\"), r"\users\u");
        assert_eq!(place(r"\"), "");
    }

    #[test]
    fn removes_files_folders_read_only_ones_and_odd_names() {
        let d = dir("plain");
        let top = d.join("top");
        fs::create_dir_all(top.join("sub")).unwrap();
        for f in ["a.txt", "sub/b.txt", "sub/ro.txt"] { fs::write(top.join(f), "x").unwrap(); }
        let mut ro = fs::metadata(top.join("sub/ro.txt")).unwrap().permissions();
        ro.set_readonly(true);
        fs::set_permissions(top.join("sub/ro.txt"), ro).unwrap();
        // `foo.` beside `foo`: only the one that was listed goes
        fs::write(top.join("foo"), "plain").unwrap();
        fs::write(exact(&top.join("foo.")), "dot").unwrap();
        let below = Below::of([top.as_path()]).unwrap();
        assert_eq!(below.remove(&top.join("sub")).unwrap_err().raw_os_error(), Some(145), "a folder that holds something stays");
        for f in ["a.txt", r"sub\b.txt", r"sub\ro.txt", "foo.", "sub"] { below.remove(&top.join(f)).unwrap_or_else(|e| panic!("{f}: {e}")); }
        assert_eq!(fs::read_to_string(top.join("foo")).unwrap(), "plain");
        below.remove(&top.join("foo")).unwrap();
        below.remove(&top).unwrap();
        assert!(!top.exists());
        // not below a chosen item: not ours to remove
        fs::write(d.join("other.txt"), "x").unwrap();
        assert!(below.remove(&d).is_err());
        assert!(Below::of([top.as_path()]).unwrap().remove(&d.join("elsewhere").join("x")).is_err());
        let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
    }

    #[test]
    fn a_folder_swapped_for_a_junction_does_not_redirect_the_delete() {
        let d = dir("swap");
        let (top, elsewhere) = (d.join("top"), d.join("elsewhere"));
        fs::create_dir_all(top.join("sub")).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(top.join("sub").join("f.txt"), "listed").unwrap();
        fs::write(elsewhere.join("f.txt"), "someone else's").unwrap();
        let below = Below::of([top.as_path()]).unwrap();
        // after the walk: the folder is moved away and a junction with its name points elsewhere
        fs::rename(top.join("sub"), top.join("sub-moved")).unwrap();
        junction(&top.join("sub"), &elsewhere);
        let e = below.remove(&top.join("sub").join("f.txt")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        assert_eq!(fs::read_to_string(elsewhere.join("f.txt")).unwrap(), "someone else's");
        // the junction itself is removed as the link it is, and what it points to stays
        below.remove(&top.join("sub")).unwrap();
        assert!(fs::symlink_metadata(top.join("sub")).is_err());
        assert_eq!(fs::read_to_string(elsewhere.join("f.txt")).unwrap(), "someone else's");
        let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
    }

    #[test]
    fn another_spelling_of_the_way_there_is_the_same_place() {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let d = dir("spelling");
        let long = d.join("A Folder With A Long Name");
        let put = |name: &str| {
            fs::create_dir_all(long.join("top")).unwrap();
            fs::write(long.join("top").join(name), "x").unwrap();
        };
        // other letter case, as typed into the address bar
        put("f.txt");
        let top = PathBuf::from(long.to_string_lossy().to_uppercase()).join("top");
        let below = Below::of([top.as_path()]).unwrap();
        below.remove(&top.join("f.txt")).unwrap();
        below.remove(&top).unwrap();
        assert!(!long.join("top").exists());
        // the short (8.3) name of a folder on the way, where the volume keeps such names
        put("g.txt");
        let mut buf = [0u16; 600];
        let n = unsafe { GetShortPathNameW(long_path(&long).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let short = PathBuf::from(String::from_utf16_lossy(&buf[..n.min(buf.len())]).trim_start_matches(r"\\?\").to_string());
        if n > 0 && n < buf.len() && short.file_name() != long.file_name() {
            let top = short.join("top");
            let below = Below::of([top.as_path()]).unwrap();
            below.remove(&top.join("g.txt")).unwrap();
            below.remove(&top).unwrap();
            assert!(!long.join("top").exists());
        }
        let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
    }

    #[test]
    fn items_reached_through_a_link_the_user_chose_are_removed() {
        let d = dir("through");
        fs::create_dir_all(d.join("real").join("top")).unwrap();
        fs::write(d.join("real").join("top").join("f.txt"), "x").unwrap();
        junction(&d.join("link"), &d.join("real"));
        // the user is in `link` and deletes `top`: the way there is theirs, as written
        let top = d.join("link").join("top");
        let below = Below::of([top.as_path()]).unwrap();
        below.remove(&top.join("f.txt")).unwrap();
        below.remove(&top).unwrap();
        assert!(!d.join("real").join("top").exists());
        fs::remove_dir(d.join("link")).unwrap();
        let _ = fs::remove_dir_all(&d); // best effort: a virus scanner may still hold a new file
    }
}
