//! Shortcut files (`.lnk`) made and read in memory. Also a test target (std, `windows` and `winrust_common::secure` only).
//!
//! The installer used to have a PowerShell script save its shortcuts by path. That started an elevated PowerShell for
//! every shortcut, and it wrote wherever the path led. Here the shell only turns a shortcut into bytes and back; the
//! file itself is written, read and deleted through the handle of its folder (`secure::Dir`), where a link under the
//! shortcut's name is replaced or removed as the link it is and never followed.
use std::{io, path::Path};
use windows::{
    Win32::{
        Foundation::HGLOBAL,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistStream, IStream, STREAM_SEEK_END, STREAM_SEEK_SET,
            StructuredStorage::CreateStreamOnHGlobal,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{Interface, PCWSTR},
};
use winrust_common::secure::Dir;

/// A shortcut file is a few kilobytes: nothing longer is read or written as one.
const MAX: u64 = 1 << 20;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Runs `f` on a thread of its own that has COM set up for the shell's objects, whatever the caller's thread has.
fn with_com<T: Send>(f: impl FnOnce() -> windows::core::Result<T> + Send) -> Result<T, String> {
    std::thread::scope(|s| {
        s.spawn(|| unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let r = f().map_err(|e| e.message());
            if init.is_ok() {
                CoUninitialize();
            }
            r
        })
        .join()
        .unwrap_or_else(|_| Err("shortcut: the shell failed".into()))
    })
}

/// The bytes of a shortcut to `target` with `args`; `icon` is the number of the icon in `target` (None: its first).
pub(crate) fn bytes(target: &Path, args: &str, icon: Option<i32>) -> Result<Vec<u8>, String> {
    let (path, args) = (wide(&target.to_string_lossy()), wide(args));
    with_com(move || unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(path.as_ptr()))?;
        link.SetArguments(PCWSTR(args.as_ptr()))?;
        if let Some(n) = icon {
            link.SetIconLocation(PCWSTR(path.as_ptr()), n)?;
        }
        let stream: IStream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        link.cast::<IPersistStream>()?.Save(&stream, true)?;
        let mut len = 0u64;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let len = u32::try_from(len).ok().filter(|&n| n > 0 && n as u64 <= MAX).ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let mut out = vec![0u8; len as usize];
        let mut got = 0u32;
        stream.Read(out.as_mut_ptr().cast(), len, Some(&mut got)).ok()?;
        if got != len {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        Ok(out)
    })
}

/// The target and the arguments of a shortcut given as the bytes of its file; None for anything the shell cannot read
/// as one.
pub(crate) fn read(file: &[u8]) -> Option<(String, String)> {
    if file.is_empty() || file.len() as u64 > MAX {
        return None;
    }
    with_com(move || unsafe {
        let stream: IStream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        let mut put = 0u32;
        stream.Write(file.as_ptr().cast(), file.len() as u32, Some(&mut put)).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistStream>()?.Load(&stream)?;
        let (mut path, mut args) = (vec![0u16; 32_768], vec![0u16; 32_768]);
        link.GetPath(&mut path, std::ptr::null_mut(), 0)?;
        link.GetArguments(&mut args)?;
        let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        Ok((text(&path), text(&args)))
    })
    .ok()
}

/// The shortcut `name` in `dir` leads to `target` with exactly `args`. A link under that name, a file that is no
/// shortcut and a missing one all answer no.
fn leads_to(dir: &Dir, name: &str, target: &Path, args: &str) -> bool {
    dir.read(name, MAX).ok().and_then(|b| read(&b)).is_some_and(|(t, a)| t.eq_ignore_ascii_case(&target.to_string_lossy()) && a == args)
}

/// Writes the shortcut `name` (a file name ending in `.lnk`) into `dir`, over whatever has that name.
pub(crate) fn write(dir: &Dir, name: &str, target: &Path, args: &str) -> Result<(), String> {
    let file = bytes(target, args, None)?;
    dir.write(name, &file).map_err(|e| format!("{name}: {e}"))
}

/// One of our own shortcuts that may exist under several names (the name follows the language, and a pin keeps the
/// name it was made with): `names` are all of them, `preferred` the one for this language.
///
/// - `remove`: every one of `names` that leads to `target` with `args` is deleted. A shortcut of that name that leads
///   somewhere else is not ours and stays.
/// - otherwise: when one of them is there already it is kept as it is (a pin refers to the file, and the user may
///   have given it another icon). Else `preferred` is made, with icon `icon` of `target`, and only under a name
///   nothing has yet: an unrelated shortcut is never written over.
pub(crate) fn sync_named(dir: &Dir, names: &[String], preferred: &str, target: &Path, args: &str, icon: i32, remove: bool) -> Result<(), String> {
    let mut errs = Vec::new();
    for name in names {
        if !leads_to(dir, name, target, args) {
            continue;
        }
        if !remove {
            return Ok(());
        }
        match dir.remove_file(name) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => errs.push(format!("{name}: {e}")),
            _ => {}
        }
    }
    if !remove {
        let file = bytes(target, args, Some(icon))?;
        dir.write_new(preferred, &file).map_err(|e| format!("{preferred}: {e}"))?;
    }
    if errs.is_empty() { Ok(()) } else { Err(errs.join("; ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn notepad() -> PathBuf {
        PathBuf::from(winrust_common::launch::system_program("notepad.exe"))
    }

    fn temp(n: &str) -> (PathBuf, Dir) {
        let d = std::env::temp_dir().join(format!("winrust-links-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let dir = Dir::open_nolinks(&d, false).unwrap();
        (d, dir)
    }

    #[test]
    fn a_shortcut_made_in_memory_reads_back() {
        let file = bytes(&notepad(), "--profile \"a b\"", Some(3)).unwrap();
        assert!(file.starts_with(&[0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0]), "the ShellLink header");
        let (target, args) = read(&file).unwrap();
        assert!(target.eq_ignore_ascii_case(&notepad().to_string_lossy()), "{target}");
        assert_eq!(args, "--profile \"a b\"");
        assert_eq!(read(b""), None);
        assert_eq!(read(b"not a shortcut at all"), None);
    }

    #[test]
    fn the_file_the_shell_reads_is_the_one_written_through_the_folder() {
        use windows::Win32::System::Com::{IPersistFile, STGM};
        let (d, dir) = temp("write");
        write(&dir, "Tool.lnk", &notepad(), "calc").unwrap();
        write(&dir, "Tool.lnk", &notepad(), "notepad").unwrap(); // over the one that is there
        assert!(leads_to(&dir, "Tool.lnk", &notepad(), "notepad"));
        assert!(!leads_to(&dir, "Tool.lnk", &notepad(), "Notepad"), "arguments are compared exactly");
        assert!(!leads_to(&dir, "Other.lnk", &notepad(), "notepad"));
        let path = wide(&d.join("Tool.lnk").to_string_lossy());
        let args = with_com(move || unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.cast::<IPersistFile>()?.Load(PCWSTR(path.as_ptr()), STGM(0))?;
            let mut args = [0u16; 260];
            link.GetArguments(&mut args)?;
            Ok(String::from_utf16_lossy(&args[..args.iter().position(|&c| c == 0).unwrap()]))
        });
        assert_eq!(args.as_deref(), Ok("notepad"));
        drop(dir);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn our_shortcut_is_kept_found_under_any_name_and_removed_only_when_ours() {
        let (d, dir) = temp("named");
        let names = ["Блокнот WinRust.lnk".to_string(), "WinRust Notepad.lnk".to_string()];
        let other = PathBuf::from(winrust_common::launch::system_program("calc.exe"));
        // nothing there: the preferred name is made
        sync_named(&dir, &names, &names[1], &notepad(), "notepad", 1, false).unwrap();
        assert!(leads_to(&dir, &names[1], &notepad(), "notepad"));
        // there under another name: kept, no second one
        std::fs::rename(d.join(&names[1]), d.join(&names[0])).unwrap();
        sync_named(&dir, &names, &names[1], &notepad(), "notepad", 1, false).unwrap();
        assert!(!d.join(&names[1]).exists());
        // somebody else's shortcut under our name is neither replaced nor removed
        write(&dir, &names[1], &other, "").unwrap();
        std::fs::remove_file(d.join(&names[0])).unwrap();
        assert!(sync_named(&dir, &names, &names[1], &notepad(), "notepad", 1, false).is_err());
        assert!(leads_to(&dir, &names[1], &other, ""));
        sync_named(&dir, &names, &names[1], &notepad(), "notepad", 1, true).unwrap();
        assert!(d.join(&names[1]).exists(), "not ours: stays");
        // ours goes, under whichever name
        write(&dir, &names[0], &notepad(), "notepad").unwrap();
        sync_named(&dir, &names, &names[1], &notepad(), "notepad", 1, true).unwrap();
        assert!(!d.join(&names[0]).exists());
        drop(dir);
        let _ = std::fs::remove_dir_all(d);
    }
}
