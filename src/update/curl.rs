//! How curl.exe is asked for a release file. Pure (std only), and also a test target.
use std::path::Path;

/// The command line for one download. `-q` has to be the first argument: without it curl reads `.curlrc` / `_curlrc`
/// from the profile of whoever started the installer, and such a file can add transfers and output files of its own
/// to a curl that runs elevated. https only, also after a redirect; `max` bytes at most.
pub(crate) fn curl_args(url: &str, dst: &Path, max: u64) -> Vec<String> {
    let mut a: Vec<String> = ["-q", "-sSL", "--proto", "=https", "--proto-redir", "=https", "--tlsv1.2", "--max-redirs", "5", "--retry", "2", "--max-time", "600", "--max-filesize"].map(String::from).to_vec();
    a.extend([max.to_string(), "-w".into(), "%{http_code}".into(), "-o".into(), dst.to_string_lossy().into_owned(), "--url".into(), url.into()]);
    a
}

/// An address this updater may ask: https, and nothing in it that curl would read as more than one plain URL
/// (braces and brackets are its "globbing", a space or a control character has no place in an address).
pub(crate) fn plain_https_url(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/') && rest.chars().all(|c| c.is_ascii_graphic() && !"{}[]\"'\\<>|^`".contains(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_reads_no_config_file_and_keeps_to_https_and_the_size_limit() {
        let a = curl_args("https://example.test/a.exe", Path::new(r"C:\Program Files\WinRust\update-1\a.exe"), 4096);
        assert_eq!(a[0], "-q", "-q only counts as the first argument");
        let pair = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].as_str());
        assert_eq!(pair("--proto"), Some("=https"));
        assert_eq!(pair("--proto-redir"), Some("=https"));
        assert_eq!(pair("--max-filesize"), Some("4096"));
        assert_eq!(pair("-o"), Some(r"C:\Program Files\WinRust\update-1\a.exe"));
        assert_eq!(pair("--url"), Some("https://example.test/a.exe"));
        assert_eq!(a.last().map(String::as_str), Some("https://example.test/a.exe"));
    }

    #[test]
    fn only_a_plain_https_address_is_fetched() {
        assert!(plain_https_url("https://github.com/ephb/WinRust/releases/latest/download/manifest.txt"));
        assert!(plain_https_url("https://github.com/ephb/WinRust/releases/download/v0.9.0/Task.manager.exe"));
        for bad in ["http://github.com/x", "file:///C:/x", "https://", "https:///x", "ftp://h/x", "https://h/a b", "https://h/{a,b}", "https://h/[1-9]", "https://h/a\nb", "https://h/\"x", "-o https://h/x", "https://h/a\\b", ""] {
            assert!(!plain_https_url(bad), "{bad}");
        }
    }
}
