//! An absolute Win32 path as NT sees it: the name of its volume root and the plain components below.

use super::nt::{component_ok, invalid, wide};
use std::{io, path::Path};

/// The NT directory drive letters are looked up in. An elevated or SYSTEM process asks the machine's own table: the
/// usual `\??\` looks at the names of the caller's logon session first, where a drive letter can be redefined without
/// any rights. (A drive mapped or substituted for one session only is then not found, and the operation fails.)
pub(crate) fn device_root() -> &'static str {
    if super::elevated() { GLOBAL_DEVICES } else { SESSION_DEVICES }
}

pub(crate) const GLOBAL_DEVICES: &str = r"\GLOBAL??\";
pub(crate) const SESSION_DEVICES: &str = r"\??\";

/// An absolute path as the NT name of its volume root (`\??\C:\`, `\??\UNC\server\share\`) and the components below it.
/// A relative path, a device path, `.` or `..` and names that are not plain components are refused.
pub(crate) fn split(path: &Path) -> io::Result<(Vec<u16>, Vec<Vec<u16>>)> {
    split_under(path, device_root())
}

pub(crate) fn split_under(path: &Path, devices: &str) -> io::Result<(Vec<u16>, Vec<Vec<u16>>)> {
    let w = wide(path.as_os_str());
    let sep = |c: u16| c == b'\\' as u16 || c == b'/' as u16;
    let is = |i: usize, ch: u8| w.get(i).is_some_and(|&c| c == ch as u16);
    // \\?\C:\x and \\?\UNC\server\share\x are the same places as C:\x and \\server\share\x
    let (mut rest, mut unc) = (&w[..], false);
    if w.len() >= 4 && sep(w[0]) && sep(w[1]) && is(2, b'?') && sep(w[3]) {
        rest = &w[4..];
        if rest.len() >= 4 && String::from_utf16_lossy(&rest[..3]).eq_ignore_ascii_case("UNC") && sep(rest[3]) {
            (rest, unc) = (&rest[4..], true);
        }
    } else if w.len() >= 2 && sep(w[0]) && sep(w[1]) {
        (rest, unc) = (&w[2..], true);
    }
    let mut parts = rest.split(|&c| sep(c)).filter(|p| !p.is_empty());
    let mut root: Vec<u16> = devices.encode_utf16().collect();
    if unc {
        let (server, share) = (parts.next().ok_or_else(|| invalid("no server"))?, parts.next().ok_or_else(|| invalid("no share"))?);
        if !component_ok(server) || !component_ok(share) {
            return Err(invalid("not a share"));
        }
        root.extend("UNC\\".encode_utf16());
        root.extend(server);
        root.push(b'\\' as u16);
        root.extend(share);
    } else {
        let drive = parts.next().ok_or_else(|| invalid("not an absolute path"))?;
        let letter = drive.len() == 2 && drive[1] == b':' as u16 && u8::try_from(drive[0]).is_ok_and(|c| c.is_ascii_alphabetic());
        if !letter || !rest.get(2).is_some_and(|&c| sep(c)) {
            return Err(invalid("not an absolute path"));
        }
        root.extend(drive);
    }
    root.push(b'\\' as u16);
    let parts: Vec<Vec<u16>> = parts.map(<[u16]>::to_vec).collect();
    if parts.iter().any(|p| !component_ok(p)) {
        return Err(invalid("not a plain path"));
    }
    Ok((root, parts))
}
