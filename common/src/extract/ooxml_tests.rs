//! Office documents as they are, and as somebody might craft them.
use super::*;
use std::{io::Write, time::Duration};

fn with_budget(zip: &[u8], text_budget: usize) -> Option<String> {
    text(zip, &plan(zip)?, &Limits { text: text_budget, alive: &|| true, deadline: Instant::now() + Duration::from_secs(60) })
}

fn all(zip: &[u8]) -> Option<String> {
    with_budget(zip, 32 << 20)
}

/// A zip of stored (uncompressed) parts, each directory entry pointing at the local header it is told to.
fn stored(entries: &[(&str, usize)], locals: &[(&str, &[u8])]) -> Vec<u8> {
    let le2 = |v: usize| (v as u16).to_le_bytes();
    let le4 = |v: usize| (v as u32).to_le_bytes();
    let (mut out, mut at) = (Vec::new(), Vec::new());
    for (name, body) in locals {
        at.push(out.len());
        out.extend([&b"PK\x03\x04"[..], &[0; 22], &le2(name.len()), &le2(0), name.as_bytes(), body].concat());
    }
    let dir = out.len();
    for (name, local) in entries {
        let len = locals[*local].1.len();
        out.extend([&b"PK\x01\x02"[..], &[0; 16], &le4(len), &le4(len), &le2(name.len()), &[0; 12], &le4(at[*local]), name.as_bytes()].concat());
    }
    out.extend([&b"PK\x05\x06"[..], &[0; 4], &le2(entries.len()), &le2(entries.len()), &le4(out.len() - dir), &le4(dir), &le2(0)].concat());
    out
}

#[test]
fn parts_listed_twice_are_read_once() {
    let slide = b"<a:p><a:t>once</a:t></a:p>";
    // the same name again, and other names that point at the same bytes
    let names: Vec<String> = (0..2000).map(|i| format!("ppt/slides/slide{i}.xml")).collect();
    let mut entries: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 0)).collect();
    entries.extend([("ppt/slides/slide0.xml", 1), ("ppt/slides/slide0.xml", 0)]);
    let zip = stored(&entries, &[("ppt/slides/slide0.xml", slide), ("ppt/slides/slide0.xml", slide)]);
    assert_eq!(all(&zip).as_deref(), Some("once\n"));
    assert_eq!(plan(&zip).unwrap().declared(), slide.len());
}

#[test]
fn no_more_compressed_bytes_are_gone_through_than_the_file_has() {
    // many local headers, each one's name field reaching over the headers after it to one shared stretch of bytes
    let shared = format!("<a:p><a:t>again{}</a:t></a:p>", " ".repeat(100_000));
    let shared = shared.as_bytes();
    let le2 = |v: usize| (v as u16).to_le_bytes();
    let le4 = |v: usize| (v as u32).to_le_bytes();
    let (count, head) = (200, 30);
    let mut zip = Vec::new();
    for i in 0..count {
        zip.extend([&b"PK\x03\x04"[..], &[0; 22], &le2((count - 1 - i) * head), &le2(0)].concat());
    }
    zip.extend_from_slice(shared);
    let dir = zip.len();
    let names: Vec<String> = (0..count).map(|i| format!("ppt/slides/slide{i}.xml")).collect();
    for (i, name) in names.iter().enumerate() {
        zip.extend([&b"PK\x01\x02"[..], &[0; 16], &le4(shared.len()), &le4(shared.len()), &le2(name.len()), &[0; 12], &le4(i * head), name.as_bytes()].concat());
    }
    zip.extend([&b"PK\x05\x06"[..], &[0; 4], &le2(count), &le2(count), &le4(zip.len() - dir), &le4(dir), &le2(0)].concat());
    let got = all(&zip).unwrap();
    let times = got.matches("again").count();
    assert_eq!(times, 1, "{count} entries name the same {} bytes of a file of {}", shared.len(), zip.len());
}

#[test]
fn a_part_is_not_unpacked_past_the_length_it_declares() {
    let body = "<w:p><w:t>".to_string() + &"x".repeat(100_000) + "</w:t></w:p>";
    let mut doc = zip("word/document.xml", body.as_bytes());
    assert_eq!(all(&doc).map(|t| t.len()), Some(100_001));
    let dir = doc.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    doc[dir + 24..dir + 28].copy_from_slice(&1000u32.to_le_bytes()); // "1000 bytes unpacked"
    assert_eq!(plan(&doc).unwrap().declared(), 1000);
    assert_eq!(all(&doc), None);
}

#[test]
fn extraction_stops_when_nobody_waits_or_time_is_up() {
    let doc = zip("word/document.xml", b"<w:p><w:t>text</w:t></w:p>");
    let p = plan(&doc).unwrap();
    let later = Instant::now() + Duration::from_secs(60);
    assert_eq!(text(&doc, &p, &Limits { text: 1 << 20, alive: &|| true, deadline: later }).as_deref(), Some("text\n"));
    assert_eq!(text(&doc, &p, &Limits { text: 1 << 20, alive: &|| false, deadline: later }), None);
    assert_eq!(text(&doc, &p, &Limits { text: 1 << 20, alive: &|| true, deadline: Instant::now() }), None);
}

#[test]
fn a_directory_longer_than_any_document_is_cut() {
    let names: Vec<String> = (0..MAX_PARTS + 50).map(|i| format!("xl/worksheets/sheet{i}.xml")).collect();
    let locals: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"<worksheet/>"[..])).collect();
    let entries: Vec<(&str, usize)> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    assert_eq!(plan(&stored(&entries, &locals)).unwrap().0.len(), MAX_PARTS);
}

/// A zip with one deflated part, as Office writes it.
fn zip(name: &str, body: &[u8]) -> Vec<u8> {
    let z = miniz_oxide::deflate::compress_to_vec(body, 6);
    let le2 = |v: usize| (v as u16).to_le_bytes();
    let le4 = |v: usize| (v as u32).to_le_bytes();
    let mut out = [&b"PK\x03\x04"[..], &[0; 22], &le2(name.len()), &le2(0), name.as_bytes(), &z].concat();
    let dir = out.len();
    out.extend([&b"PK\x01\x02"[..], &[0; 6], &le2(8), &[0; 8], &le4(z.len()), &le4(body.len()), &le2(name.len()), &[0; 12], &le4(0), name.as_bytes()].concat());
    out.extend([&b"PK\x05\x06"[..], &[0; 4], &le2(1), &le2(1), &le4(out.len() - dir), &le4(dir), &le2(0)].concat());
    out
}

#[test]
fn office_documents_give_their_words() {
    let doc = zip("word/document.xml", "<w:p><w:r><w:t>Го</w:t></w:r><w:r><w:t>довой &amp; отчёт</w:t></w:r></w:p>".as_bytes());
    assert_eq!(all(&doc).unwrap(), "Годовой & отчёт\n");
    assert_eq!(all(b"not a zip"), None);
    assert_eq!(all(&doc[..doc.len() - 30]), None);
}

#[test]
fn oversized_worksheet_does_not_hide_shared_strings_or_expand_budget() {
    use std::io::Cursor;
    use zip::{ZipWriter, write::SimpleFileOptions};
    let shared = b"<sst><si><t>known</t></si></sst>";
    let sheet = b"<worksheet><sheetData><row><c t='inlineStr'><is><t>later</t></is></c></row></sheetData></worksheet>";
    let mut book = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, part) in [("xl/worksheets/sheet1.xml", &sheet[..]), ("xl/sharedStrings.xml", &shared[..])] {
        book.start_file(name, SimpleFileOptions::default()).unwrap();
        book.write_all(part).unwrap();
    }
    let zip = book.finish().unwrap().into_inner();
    assert_eq!(with_budget(&zip, shared.len() + sheet.len() - 1).as_deref(), Some("known\n"));
    assert_eq!(with_budget(&zip, shared.len() + sheet.len()).as_deref(), Some("known\nlater\n"));
    assert_eq!(with_budget(&zip, shared.len() - 1), None);
}
#[test]
fn ooxml_validates_headers_and_compression_methods() {
    let zip_method = |name: &str, body: &[u8], method: u16| {
        let le2 = |v: usize| (v as u16).to_le_bytes();
        let le4 = |v: usize| (v as u32).to_le_bytes();
        let mut out = [&b"PK\x03\x04"[..], &[0; 22], &le2(name.len()), &le2(0), name.as_bytes(), body].concat();
        let dir = out.len();
        out.extend([&b"PK\x01\x02"[..], &[0; 6], &le2(method as usize), &[0; 8], &le4(body.len()), &le4(body.len()), &le2(name.len()), &[0; 12], &le4(0), name.as_bytes()].concat());
        out.extend([&b"PK\x05\x06"[..], &[0; 4], &le2(1), &le2(1), &le4(out.len() - dir), &le4(dir), &le2(0)].concat());
        out
    };
    let body = b"<w:p><w:t>stored</w:t></w:p>";
    let stored = zip_method("word/document.xml", body, 0);
    assert_eq!(all(&stored), Some("stored\n".to_string()));

    // Unknown compression method (e.g. Deflate64 = 9) must be skipped instead of parsed as XML.
    let unknown = zip_method("word/document.xml", body, 9);
    assert_eq!(all(&unknown), Some(String::new()));

    // Corrupt local and central directory signatures must be rejected.
    let mut bad_local = stored.clone();
    bad_local[0] = b'X';
    assert_eq!(all(&bad_local), None);

    let mut bad_cd = stored;
    let cd_pos = bad_cd.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    bad_cd[cd_pos] = b'X';
    assert_eq!(all(&bad_cd), None);
}

