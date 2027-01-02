//! HTTPS downloads for the stores and for a script mod's `fetch`, through the curl.exe that ships with Windows 10
//! 1803+: bounded in size and time, never the user's `.curlrc`, never another protocol.
use std::io::Read;

/// The most a catalog, a signed list, a manifest, a mod file or a `fetch` answer may weigh.
pub const MAX_TEXT: u64 = 1 << 20;
/// The most a store app's download may weigh. It is held in memory for its checksum.
pub const MAX_DOWNLOAD: u64 = 256 << 20;

/// An `https://` address curl gets as it is: printable ASCII only, so no blank, control character or quote can turn
/// into something else on the way.
pub fn plain_https(url: &str) -> bool {
    url.len() <= 2048 && url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) && url.len() > 8 && url.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'`' | b'\\'))
}

/// curl's arguments for one download. `-q` comes first (only there does curl skip `.curlrc`, which could name a proxy
/// or switch certificate checks off); `-g` stops `{a,b}` / `[1-9]` globbing; redirects, when followed, stay on HTTPS.
fn args(url: &str, max: u64, secs: u32, redirects: u32) -> Vec<String> {
    let mut a: Vec<String> = ["-q", "-fsSLg", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "10"].iter().map(|s| s.to_string()).collect();
    for (k, v) in [("--max-redirs", redirects.to_string()), ("--max-time", secs.to_string()), ("--max-filesize", max.to_string())] {
        a.push(k.into());
        a.push(v);
    }
    a.push(url.to_string());
    a
}

/// At most `max` bytes of what `r` gives; None when there is more (or reading failed).
fn read_capped(r: &mut impl Read, max: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    r.take(max.saturating_add(1)).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max).then_some(out)
}

/// The bytes at `url`: at most `max` of them, within `secs` seconds, following at most `redirects` redirects. None on
/// any failure, a longer answer included: `--max-filesize` only helps when the server says the length, so the answer
/// is also counted here and curl is ended once it is too long.
pub fn get(url: &str, max: u64, secs: u32, redirects: u32) -> Option<Vec<u8>> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    if !plain_https(url) {
        return None;
    }
    let curl = crate::launch::system_tool("curl")?;
    let mut child = Command::new(curl).args(args(url, max, secs, redirects)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000).spawn().ok()?;
    let body = child.stdout.take().and_then(|mut o| read_capped(&mut o, max));
    if body.is_none() {
        let _ = child.kill();
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    body.filter(|_| ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_addresses_reach_curl() {
        for ok in ["https://raw.githubusercontent.com/a/b/main/x.txt", "HTTPS://api.example.com/v1?q=a%20b&c=[1]"] {
            assert!(plain_https(ok), "{ok}");
        }
        for bad in ["", "https://", "http://a.example/", "file:///C:/Windows/win.ini", "-o C:\\x https://a.example/", "https://a.example/ -o x", "https://a.example/\"x", "https://a.example/'x", "https://a.example/\r\nHost: b", "https://a.example/\\x", "https://пример.example/", " https://a.example/"] {
            assert!(!plain_https(bad), "{bad:?}");
        }
        assert!(!plain_https(&format!("https://a.example/{}", "x".repeat(2048))));
    }

    #[test]
    fn curl_skips_the_users_config_and_is_bounded() {
        let a = args("https://a.example/x", 1024, 15, 0);
        assert_eq!(a[0], "-q", "-q only counts as the first argument");
        assert_eq!(a.last().map(String::as_str), Some("https://a.example/x"));
        let after = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
        assert_eq!((after("--proto"), after("--proto-redir")), (Some("=https".into()), Some("=https".into())));
        assert_eq!((after("--max-redirs"), after("--max-time"), after("--max-filesize")), (Some("0".into()), Some("15".into()), Some("1024".into())));
        assert!(after("--connect-timeout").is_some());
    }

    #[test]
    fn a_longer_answer_than_allowed_is_refused_not_cut() {
        assert_eq!(read_capped(&mut &b"abcd"[..], 4), Some(b"abcd".to_vec()));
        assert_eq!(read_capped(&mut &b"abcde"[..], 4), None);
        assert_eq!(read_capped(&mut std::io::repeat(0), 1 << 16), None, "an endless answer stops");
        assert_eq!(read_capped(&mut &b""[..], 0), Some(vec![]));
    }
}
