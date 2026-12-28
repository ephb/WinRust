//! Listing a directory and moving bytes through an open handle (see `dir.rs`).

use super::{Dir, nt::{Handle, invalid}};
use std::io;
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_NO_MORE_FILES},
    Storage::FileSystem::{GetFileInformationByHandleEx, ReadFile, WriteFile},
};

/// One name in a directory, as the directory lists it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: std::ffi::OsString,
    /// `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    pub size: u64,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.attributes & 0x10 != 0
    }
    /// A symbolic link, a junction or any other reparse point.
    pub fn is_link(&self) -> bool {
        self.attributes & 0x400 != 0
    }
}
impl Dir {
    /// The names in this directory (without `.` and `..`), read through the handle.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        use std::os::windows::ffi::OsStringExt;
        let mut out = vec![];
        let mut buf = vec![0u64; 8192]; // u64: FILE_FULL_DIR_INFO is 8-byte aligned
        let mut class = 15; // FileFullDirectoryRestartInfo, then FileFullDirectoryInfo for the rest
        loop {
            if unsafe { GetFileInformationByHandleEx(self.h.0, class, buf.as_mut_ptr().cast(), size_of_val(&buf[..]) as u32) } == 0 {
                let e = io::Error::last_os_error();
                return if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) { Ok(out) } else { Err(e) };
            }
            class = 14;
            let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), size_of_val(&buf[..])) };
            let u32_at = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            let mut at = 0usize;
            loop {
                // next entry offset 0, end of file 40, attributes 56, name length in bytes 60, name 68
                let (Some(next), Some(attributes), Some(len)) = (u32_at(at), u32_at(at + 56), u32_at(at + 60)) else { return Err(invalid("directory listing")) };
                let size = bytes.get(at + 40..at + 48).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
                let Some(raw) = bytes.get(at + 68..at + 68 + len as usize) else { return Err(invalid("directory listing")) };
                let name: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if name != [b'.' as u16] && name != [b'.' as u16; 2] {
                    out.push(Entry { name: std::ffi::OsString::from_wide(&name), attributes, size });
                }
                if next == 0 { break; }
                at += next as usize;
            }
        }
    }
}

/// The `size` bytes of the open file, refused when that is more than `max`.
pub(crate) fn read_all(h: &Handle, size: u64, max: u64) -> io::Result<Vec<u8>> {
    if size > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    let mut out = vec![0u8; size as usize];
    let mut at = 0;
    while at < out.len() {
        let mut got = 0u32;
        if unsafe { ReadFile(h.0, out[at..].as_mut_ptr(), (out.len() - at).min(1 << 30) as u32, &mut got, std::ptr::null_mut()) } == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) { break; }
            return Err(e);
        }
        if got == 0 { break; }
        at += got as usize;
    }
    out.truncate(at);
    Ok(out)
}

pub(crate) fn write_all(h: &Handle, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let mut done = 0u32;
        if unsafe { WriteFile(h.0, bytes.as_ptr(), bytes.len().min(1 << 30) as u32, &mut done, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if done == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[done as usize..];
    }
    Ok(())
}
