//! The text of an Office Open XML document (.docx/.xlsx/.pptx are zip files; Windows has no filter for them without
//! Office): the parts that hold text, found through the zip's central directory.
//!
//! The file is whatever somebody sent the user, so everything it says about itself has a limit here: how many parts
//! are read, how many compressed bytes are gone through in all (no more than the file has: parts of a real zip do not
//! share bytes, a crafted one may list the same bytes thousands of times), how much text comes out, and how long it
//! takes.
use super::worksheet;
use std::{collections::HashSet, time::Instant};

/// More text parts (slides, sheets) than any document has; the rest of a longer list is not read.
const MAX_PARTS: usize = 4096;

/// What one extraction may use, and when it has to stop.
pub(super) struct Limits<'a> {
    /// Bytes of text (uncompressed XML) in all.
    pub text: usize,
    /// False once nobody waits for the result (the user typed on).
    pub alive: &'a dyn Fn() -> bool,
    pub deadline: Instant,
}

/// One part that holds text, as the central directory describes it.
struct Part {
    sheet: bool,
    method: usize,
    /// Compressed and uncompressed length, and where the local header is.
    size: usize,
    unpacked: usize,
    local: usize,
}

/// The wanted parts of a document, before anything is unpacked.
pub(super) struct Plan(Vec<Part>);

impl Plan {
    /// How much text the parts say they hold: what `text` may at most allocate for the XML, since no part is
    /// unpacked beyond the length it declares.
    pub(super) fn declared(&self) -> usize {
        self.0.iter().fold(0usize, |sum, p| sum.saturating_add(p.unpacked))
    }
}

fn le(d: &[u8], at: usize, n: usize) -> Option<usize> {
    Some(d.get(at..at.checked_add(n)?)?.iter().rev().fold(0, |v, &b| v << 8 | b as usize))
}

/// Reads the central directory. None for what is no zip. A part name that comes twice counts once, and so does a
/// local header that two entries point at.
pub(super) fn plan(zip: &[u8]) -> Option<Plan> {
    let end = zip.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (count, mut at) = (le(zip, end.checked_add(10)?, 2)?, le(zip, end.checked_add(16)?, 4)?);
    let mut parts = Vec::new();
    let (mut names, mut locals) = (HashSet::new(), HashSet::new());
    for _ in 0..count {
        if zip.get(at..at.checked_add(4)?)? != b"PK\x01\x02" {
            return None;
        }
        let method = le(zip, at.checked_add(10)?, 2)?;
        let size = le(zip, at.checked_add(20)?, 4)?;
        let unpacked = le(zip, at.checked_add(24)?, 4)?;
        let name_len = le(zip, at.checked_add(28)?, 2)?;
        let skip = le(zip, at.checked_add(30)?, 2)?.checked_add(le(zip, at.checked_add(32)?, 2)?)?;
        let local = le(zip, at.checked_add(42)?, 4)?;
        let name_start = at.checked_add(46)?;
        let name_end = name_start.checked_add(name_len)?;
        let name = std::str::from_utf8(zip.get(name_start..name_end)?).unwrap_or("");
        at = name_end.checked_add(skip)?;
        let sheet = name.strip_prefix("xl/worksheets/").is_some_and(|n| n.ends_with(".xml") && !n.contains('/'));
        let wanted = sheet || name == "word/document.xml" || name == "xl/sharedStrings.xml" || (name.starts_with("ppt/slides/slide") && name.ends_with(".xml"));
        if wanted && parts.len() < MAX_PARTS && names.insert(name) && locals.insert(local) {
            parts.push(Part { sheet, method, size, unpacked, local });
        }
    }
    // Preserve shared strings even when large worksheets cannot fit in the extraction budget.
    parts.sort_by_key(|part| part.sheet);
    Some(Plan(parts))
}

/// The text of the planned parts. None for a damaged file, and when the limits ran out in a way that leaves no
/// honest answer (out of time, nobody waiting): the caller then has no text to remember for this file.
pub(super) fn text(zip: &[u8], plan: &Plan, limits: &Limits) -> Option<String> {
    let mut budget = limits.text;
    // every part's compressed bytes come out of what the file has: bytes listed twice run out before the time does
    let mut input = zip.len();
    let mut out = String::new();
    for part in &plan.0 {
        if !(limits.alive)() || Instant::now() >= limits.deadline {
            return None;
        }
        if part.sheet && part.unpacked > budget {
            continue;
        }
        if zip.get(part.local..part.local.checked_add(4)?)? != b"PK\x03\x04" {
            return None;
        }
        let local_name = le(zip, part.local.checked_add(26)?, 2)?;
        let local_extra = le(zip, part.local.checked_add(28)?, 2)?;
        let start = part.local.checked_add(30)?.checked_add(local_name)?.checked_add(local_extra)?;
        let raw = zip.get(start..start.checked_add(part.size)?)?;
        let Some(left) = input.checked_sub(raw.len()) else { break };
        input = left;
        let xml = match part.method {
            0 if raw.len() <= budget => raw.to_vec(),
            0 => return None,
            // no further than the part says it is long: the memory set aside for this file was sized by that
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, budget.min(part.unpacked)).ok()?,
            _ => continue,
        };
        let Some(left) = budget.checked_sub(xml.len()) else { break };
        budget = left;
        let xml = String::from_utf8_lossy(&xml);
        if part.sheet {
            worksheet::inline_text(&xml, &mut out)?;
        } else {
            strip_tags(&xml, &mut out);
        }
    }
    Some(out)
}

/// Tags go (Word splits one word across several of them); the end of a paragraph or cell becomes a line break.
fn strip_tags(xml: &str, out: &mut String) {
    for (i, piece) in xml.split('<').enumerate() {
        let (tag, text) = if i == 0 { ("", piece) } else { piece.split_once('>').unwrap_or((piece, "")) };
        if matches!(tag, "/w:p" | "/a:p" | "/si" | "w:tab/" | "w:br/") {
            out.push('\n');
        }
        if text.contains('&') {
            out.push_str(&text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"));
        } else {
            out.push_str(text);
        }
    }
}

#[cfg(test)]
#[path = "ooxml_tests.rs"]
mod tests;
