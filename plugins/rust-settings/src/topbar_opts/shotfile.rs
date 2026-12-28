//! `%APPDATA%\topbar-shot.txt` as the bar itself reads it (`plugins/topbar/src/shotcfg.rs`, `shot/capture.rs`): the
//! same bytes-to-text rules, the same `url` line. What Settings shows about the upload and what it writes back must
//! not differ from what the bar does with the file.
use std::path::Path;

/// As much as the bar reads of the file.
const MAX: u64 = 1 << 20;

/// The file's text when its bytes say for certain what it is: UTF-16 with a byte order mark, or UTF-8.
/// Only this may be written back: a guessed text can differ from what the user typed.
pub(super) fn exact(bytes: &[u8]) -> Option<String> {
    let units = |b: &[u8], unit: fn([u8; 2]) -> u16| {
        let text = String::from_utf16(&b.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect::<Vec<_>>()).ok();
        text.filter(|_| b.chunks_exact(2).remainder().is_empty())
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => units(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => units(rest, u16::from_be_bytes),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

/// Text in the system's ANSI code page: what the bar falls back to for reading.
fn ansi(data: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    let mut wide = vec![0u16; data.len()]; // one unit per byte at most
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, data.as_ptr(), data.len() as i32, wide.as_mut_ptr(), wide.len() as i32) };
    String::from_utf16_lossy(&wide[..n.max(0) as usize])
}

/// The value of the `url` line the bar uses: the key in lower case only, `#` lines skipped, the last one wins.
pub(super) fn url(text: &str) -> String {
    let lines = text.lines().map(|l| l.trim_start_matches('\u{feff}').trim()).filter(|l| !l.starts_with('#'));
    lines.filter_map(|l| l.split_once('=')).filter(|(k, _)| k.trim() == "url").next_back().map(|(_, v)| v.trim().to_string()).unwrap_or_default()
}

/// The computer an upload to `url` goes to, with its port when one is named. None for an address the bar refuses
/// (anything but http and https) and for an empty one. A name and password in front of the host are left out: they
/// can be made to look like another site.
pub(super) fn host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| host.to_string())
}

/// The file's bytes; as administrator never through a link.
fn bytes(file: &Path) -> std::io::Result<Vec<u8>> {
    if winrust_common::secure::elevated() {
        return winrust_common::secure::read(file, MAX);
    }
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(file)?.take(MAX + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX { Err(std::io::ErrorKind::InvalidData.into()) } else { Ok(data) }
}

/// The host the bar would upload to with the file as it is now.
pub(super) fn upload_host(file: &Path) -> Option<String> {
    let data = bytes(file).ok()?;
    host(&url(&exact(&data).unwrap_or_else(|| ansi(&data))))
}

/// The text to change and write back: the file's, or `template` when there is no file yet. None when the file is
/// there but cannot be read exactly (another encoding, too long, not readable): writing would lose the user's settings.
pub(super) fn to_rewrite(file: &Path, template: &str) -> Option<String> {
    match bytes(file) {
        Ok(b) => exact(&b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(template.to_string()),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_line_is_the_one_the_bar_uses() {
        assert_eq!(url("url = https://a.test/u\n"), "https://a.test/u");
        // the last one wins, as in the bar's parser
        assert_eq!(url("url = https://first.test\nname = x\nurl=https://last.test/u\n"), "https://last.test/u");
        // only the lower-case key is a url line there
        assert_eq!(url("URL = https://upper.test\nurl = https://lower.test\nUrl = https://mixed.test\n"), "https://lower.test");
        assert_eq!(url("URL = https://upper.test\n"), "");
        assert_eq!(url("# url = https://comment.test\n  # url = https://b.test\n"), "");
        assert_eq!(url("\u{feff}url = https://bom.test\n"), "https://bom.test");
        assert_eq!(url("url = https://a.test\nurl =\n"), ""); // emptied again further down
        assert_eq!(url("header.url = https://h.test\nfolder = D:\\url = x\n"), "");
    }

    #[test]
    fn the_host_shown_is_where_the_upload_goes() {
        assert_eq!(host("https://catbox.moe/user/api.php").as_deref(), Some("catbox.moe"));
        assert_eq!(host("http://127.0.0.1:8080").as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(host("https://known.test@other.test/u").as_deref(), Some("other.test"));
        assert_eq!(host("https://user:pw@other.test:444?x=1").as_deref(), Some("other.test:444"));
        assert_eq!(host("https://a.test#b@c.test").as_deref(), Some("a.test"));
        for refused in ["", "file:///c:/x", "ftp://a.test/x", "a.test/x", "https://", "https:///x", "HTTPS://a.test"] {
            assert_eq!(host(refused), None, "{refused}");
        }
    }

    #[test]
    fn only_text_read_for_certain_is_written_back() {
        let utf16: Vec<u8> = "\u{feff}url = https://x.test\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(exact(&utf16).as_deref(), Some("url = https://x.test\n"));
        assert_eq!(exact(b"name = Caf\xe9\n"), None); // ANSI: readable for the hint, never rewritten
        assert_eq!(exact(b"\xff\xfea\0=\0b"), None); // half a character
        let dir = std::env::temp_dir().join(format!("winrust-shotfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("topbar-shot.txt");
        assert_eq!(to_rewrite(&file, "T").as_deref(), Some("T")); // no file yet: the template
        std::fs::write(&file, &utf16).unwrap();
        assert_eq!(to_rewrite(&file, "T").as_deref(), Some("url = https://x.test\n"));
        assert_eq!(upload_host(&file).as_deref(), Some("x.test"));
        std::fs::write(&file, b"name = Caf\xe9\nurl = https://ansi.test/u\n").unwrap();
        assert_eq!(to_rewrite(&file, "T"), None);
        assert_eq!(upload_host(&file).as_deref(), Some("ansi.test"));
        std::fs::write(&file, vec![b'#'; MAX as usize + 1]).unwrap();
        assert_eq!(to_rewrite(&file, "T"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
