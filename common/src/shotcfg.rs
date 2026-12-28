//! `%APPDATA%\topbar-shot.txt`, the bar's screenshot settings that are text: its lines, its encoding, and changing one
//! line. The bar acts on it and Settings shows what the bar will do, so both read it with this one parser.

/// `%APPDATA%\topbar-shot.txt`: `key = value` lines, `#` comments.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Cfg {
    pub folder: String, // empty: Pictures\Screenshots
    pub name: String,
    pub url: String,
    pub method: String,
    pub body: String,
    pub file_field: String,
    pub fields: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub template: String, // the json / xml body
    pub link: String,     // where the picture's address is in a JSON answer ("attachments.0.url"); empty: the whole answer
}

pub fn parse(text: &str) -> Cfg {
    let mut c = Cfg::default();
    for line in text.lines().map(|l| l.trim_start_matches('\u{feff}').trim()).filter(|l| !l.starts_with('#')) {
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim().to_string());
        match k {
            "folder" => c.folder = v,
            "name" => c.name = v,
            "url" => c.url = v,
            "method" => c.method = v.to_ascii_uppercase(),
            "body" => c.body = v.to_ascii_lowercase(),
            "file_field" => c.file_field = v,
            "template" => c.template = v,
            "link" => c.link = v,
            _ => {
                if let Some(k) = k.strip_prefix("field.") {
                    c.fields.push((k.to_string(), v));
                } else if let Some(k) = k.strip_prefix("header.") {
                    c.headers.push((k.to_string(), v));
                }
            }
        }
    }
    c
}

/// The settings file's text when its bytes say for certain what it is: UTF-16 with a byte order mark, or UTF-8.
/// Only this may be written back: a guessed text can differ from what the user typed.
pub fn exact(bytes: &[u8]) -> Option<String> {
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

/// The settings file's text for reading: `exact`, or else the system's ANSI code page, which `ansi` decodes.
pub fn decode(bytes: &[u8], ansi: impl FnOnce(&[u8]) -> String) -> String {
    exact(bytes).unwrap_or_else(|| ansi(bytes))
}

/// The text with `key = value` in place of the key's line, or added at the end. Of several lines with the key the
/// last one is replaced: the one `parse` takes the value from. A `#` line is a comment and never the key's line.
pub fn with_line(text: &str, key: &str, value: &str) -> String {
    let new = format!("{key} = {value}");
    let is_key = |l: &str| {
        let l = l.trim_start_matches('\u{feff}').trim();
        !l.starts_with('#') && l.split_once('=').is_some_and(|(k, _)| k.trim() == key)
    };
    let mut out: Vec<String> = text.lines().map(String::from).collect();
    match out.iter().rposition(|l| is_key(l)) {
        Some(at) => out[at] = new,
        None => out.push(new),
    }
    out.join("\r\n") + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip() {
        let text = "\u{feff}# c\nname = %window\nmethod=put\nfield.reqtype = fileupload\nheader.X = a=b\n";
        let c = parse(text);
        assert_eq!((c.name.as_str(), c.method.as_str()), ("%window", "PUT"));
        assert_eq!(c.fields, [("reqtype".into(), "fileupload".into())]);
        assert_eq!(c.headers, [("X".into(), "a=b".into())]);
        assert_eq!(parse(&with_line(text, "name", "n")).name, "n");
        assert_eq!(parse(&with_line(text, "folder", r"D:\s")).folder, r"D:\s");
    }

    #[test]
    fn the_line_that_is_read_is_the_line_that_is_replaced() {
        let text = "folder = C:\\first\n# folder = C:\\comment\nname = a\nfolder = C:\\last\n";
        assert_eq!(parse(text).folder, r"C:\last");
        let new = with_line(text, "folder", r"D:\s");
        assert_eq!(parse(&new).folder, r"D:\s");
        assert_eq!(new, "folder = C:\\first\r\n# folder = C:\\comment\r\nname = a\r\nfolder = D:\\s\r\n");
        assert_eq!(with_line("# name = x\n", "name", "n"), "# name = x\r\nname = n\r\n", "a comment is not the key's line");
        assert_eq!(with_line("", "name", "n"), "name = n\r\n");
    }

    #[test]
    fn settings_saved_as_utf16_or_ansi_are_read() {
        let text = "folder = D:\\Снимки\nurl = https://x.test\n";
        let utf16 = |unit: fn(u16) -> [u8; 2]| "\u{feff}".encode_utf16().chain(text.encode_utf16()).flat_map(unit).collect::<Vec<u8>>();
        let latin1 = |b: &[u8]| b.iter().map(|&b| b as char).collect::<String>(); // stands for the ANSI code page
        for bytes in [text.into(), format!("\u{feff}{text}").into_bytes(), utf16(u16::to_le_bytes), utf16(u16::to_be_bytes)] {
            assert_eq!(parse(&decode(&bytes, latin1)), parse(text), "{:?}", &bytes[..4]);
        }
        let c = parse(&decode(b"folder = D:\\Espa\xf1a\nurl = https://x.test\n", latin1));
        assert_eq!((c.folder.as_str(), c.url.as_str()), ("D:\\España", "https://x.test"));
    }

    #[test]
    fn settings_not_read_exactly_are_not_written_back() {
        let ansi = b"name = Caf\xe9\nurl = https://x.test\n";
        assert_eq!(parse(&decode(ansi, |b| String::from_utf8_lossy(b).into())).url, "https://x.test"); // read all the same
        assert_eq!(exact(ansi), None);
        assert_eq!(exact("name = Снимок\n# é\n".as_bytes()).as_deref(), Some("name = Снимок\n# é\n"));
        assert_eq!(exact(&["name = Снимок\n# ".as_bytes(), b"\xe9\n"].concat()), None); // UTF-8 but for one byte
        assert_eq!(exact(b"\xff\xfea\0=\0b\0").as_deref(), Some("a=b"));
        assert_eq!(exact(b"\xff\xfea\0=\0\x00\xd8"), None); // half a surrogate pair
        assert_eq!(exact(b"\xff\xfea\0=\0b"), None); // half a character
    }
}
