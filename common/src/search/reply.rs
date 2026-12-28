//! What a line of a service's reply may be. The service is trusted, the names in its index are whatever a disk holds:
//! a line that is no path on the drive that was asked is not shown, not opened and not asked for an icon.

use super::NAMED;

/// A file on a drive of this PC: `X:\name...`, with no control character in it. Not a network path, a relative one, a
/// `\\?\` one or an instant row's marker.
pub fn drive_path(line: &str) -> bool {
    let b = line.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && b[3] != b'\\' && !line.chars().any(char::is_control)
}

/// [`drive_path`] on drive `d`.
pub fn path_on(line: &str, d: char) -> bool {
    drive_path(line) && line.starts_with(|c: char| c.eq_ignore_ascii_case(&d))
}

/// [`drive_path`] below `folder` (`C:\dir`, any case, a closing `\` or not), compared the way the service compares
/// when it lists a folder. A line with a `.` or `..` name is below nothing.
pub fn path_below(line: &str, folder: &str) -> bool {
    let folder = folder.replace('/', "\\");
    let folder = folder.trim_end_matches('\\');
    let b = folder.as_bytes();
    if b.len() < 2 || b[1] != b':' || !path_on(line, b[0] as char) || line.split('\\').any(|c| c == "." || c == "..") {
        return false;
    }
    line.to_lowercase().strip_prefix(folder.to_lowercase().as_str()).is_some_and(|rest| rest.starts_with('\\'))
}

/// The "... N more" line that ends a cut reply.
fn more(line: &str) -> bool {
    line.starts_with("... ") && !line.chars().any(char::is_control)
}

/// The reply of drive `d`'s service, without the lines that are not its to send: paths of that drive, the "... N more"
/// line, and as the first line the word that says which request was answered. A marker of an instant row (U+0001), a
/// network path or another drive's would otherwise be shown, opened or run by whoever reads the reply.
pub(super) fn paths_only(reply: &str, d: char) -> String {
    let keep = |(i, l): &(usize, &str)| {
        let line = l.strip_suffix('\n').unwrap_or(l);
        path_on(line, d) || more(line) || (*i == 0 && (line == "\u{2}ok" || line == NAMED))
    };
    reply.split_inclusive('\n').enumerate().filter(keep).map(|(_, l)| l).collect()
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

    #[test]
    fn a_reply_keeps_its_drives_paths_its_head_and_its_tail() {
        assert_eq!(paths_only("C:\\a\n\u{1}x\u{1}\u{1}\u{1}run:calc\nC:\\b\n", 'C'), "C:\\a\nC:\\b\n");
        assert_eq!(paths_only("\u{2}ok\nC:\\a", 'c'), "\u{2}ok\nC:\\a");
        assert_eq!(paths_only("\u{2}named\nC:\\a\n\u{2}ok\n", 'C'), "\u{2}named\nC:\\a\n", "the head is the first line only");
        assert_eq!(paths_only("\u{2}other\nC:\\a\n", 'C'), "C:\\a\n");
        assert_eq!(paths_only("C:\\a\nD:\\b\n\\\\server\\share\\c.lnk\nrelative.exe\n\\\\?\\C:\\d\nC:\\e\tf\n... 7 more (page:2)\n", 'C'), "C:\\a\n... 7 more (page:2)\n");
        assert_eq!(paths_only("... 7\u{1b}[2J more\n", 'C'), "");
        assert_eq!(paths_only("", 'C'), "");
    }

    #[test]
    fn below_a_folder_means_below_it() {
        for (line, folder) in [(r"C:\Users\Me\a.txt", r"c:\users\me"), (r"C:\Users\Me\a.txt", r"C:\Users\Me\"), (r"C:\a.txt", r"C:\"), (r"c:\a.txt", "C:"), ("D:\\\u{c4}rger\\x", "d:/\u{e4}RGER")] {
            assert!(path_below(line, folder), "{line} in {folder}");
        }
        for (line, folder) in [(r"C:\Users\Me2\a.txt", r"C:\Users\Me"), (r"C:\Users\Me", r"C:\Users\Me"), (r"D:\Users\Me\a.txt", r"C:\Users\Me"), (r"C:\Users\Me\..\Other\a.txt", r"C:\Users\Me"), (r"\\server\Users\Me\a.txt", r"C:\Users\Me"), (r"C:\a.txt", ""), (r"C:\a.txt", r"\"), (r"C:\Users\a.txt", r"Users")] {
            assert!(!path_below(line, folder), "{line} in {folder}");
        }
    }
}
