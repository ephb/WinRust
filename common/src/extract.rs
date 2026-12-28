//! The text of a file for the content search: plain text (UTF-8, UTF-16, the ANSI code page and Windows-1251), Office
//! Open XML (.docx/.xlsx/.pptx are zip files; Windows has no filter for them without Office), and PDF and old Office
//! through the filters Windows ships for its own indexer (IFilter).
use std::{
    ffi::{OsStr, c_void},
    io::{Read, Write},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::null_mut,
    sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Globalization::{CP_ACP, GetACP, MultiByteToWideChar},
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STGM_SHARE_DENY_NONE},
        System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode},
        UI::Shell::SHCreateStreamOnFileEx,
    },
    core::GUID,
};

mod budget;
mod ooxml;
mod sandbox;
mod worksheet;

const MAX_TEXT: usize = 32 << 20;
/// No file longer than this is read, whatever its kind (the content search asks for less).
const MAX_FILE: u64 = 64 << 20;
/// What a filter process may send back: its own limit of `MAX_TEXT / 2` UTF-16 units, as UTF-8.
const MAX_FILTERED: usize = MAX_TEXT / 2 * 3;
/// An Office document that takes longer is given up (and tried again by the next search).
const OFFICE_TIME: Duration = Duration::from_secs(10);

/// Lowercased text of the file. Some("") = a binary with no text; None = it could not be read this time.
pub fn text(path: &str) -> Option<String> {
    text_while(path, &|| true)
}

/// [`text`] for a search that may be over before the file is read: once `alive` says false, the work on this file
/// stops (also in the middle of a large document) and the answer is None.
pub fn text_while(path: &str, alive: &dyn Fn() -> bool) -> Option<String> {
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let size = std::fs::metadata(path).ok()?.len();
    if size > MAX_FILE {
        return None;
    }
    let t = match ext.as_str() {
        "docx" | "xlsx" | "pptx" => {
            let _file = budget::FILES.take(size, alive)?;
            let zip = read(path)?;
            let plan = ooxml::plan(&zip)?;
            // the unpacked XML, the text taken from it and the lowercased text
            let _text = budget::TEXTS.take(3 * plan.declared().min(MAX_TEXT) as u64, alive)?;
            ooxml::text(&zip, &plan, &ooxml::Limits { text: MAX_TEXT, alive, deadline: Instant::now() + OFFICE_TIME })?.to_lowercase()
        }
        "pdf" | "doc" | "xls" | "ppt" => {
            // the filter process holds the document several times over, this one its text; small ones run side by side
            let _text = budget::TEXTS.take(size.saturating_mul(4).clamp(16 << 20, 128 << 20), alive)?;
            apart(path, alive)?.to_lowercase()
        }
        _ => {
            // the bytes, their decoded text (twice for a file that is not UTF-8) and the lowercased text
            let _file = budget::FILES.take(size.saturating_mul(5), alive)?;
            plain(&read(path)?).to_lowercase()
        }
    };
    Some(t)
}

/// The whole file, None when it has grown past `MAX_FILE` since it was measured.
fn read(path: &str) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_FILE + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= MAX_FILE).then_some(data)
}

/// The argument that turns a WinRust program into the filter process, see `serve_filter`.
const FILTER_ARG: &str = "--filter-text";
const FILTER_TIME: Duration = Duration::from_secs(20);

/// Windows' filters parse whatever file they are given: in a process of their own with next to no rights (see
/// `sandbox`), so one that crashes, hangs or is taken over by a broken document takes nothing with it. One that
/// crashes counts as without text until it changes; one that ran out of time is tried again by the next search.
fn apart(path: &str, alive: &dyn Fn() -> bool) -> Option<String> {
    let exe = std::env::current_exe().ok().filter(|_| !crate::secure::elevated())?; // other people's parsers: never started from an administrator's process
    run(sandbox::spawn(&exe, &[OsStr::new(FILTER_ARG), OsStr::new(path)])?, FILTER_TIME, alive)
}

/// The child's output; None when it says it could not read the file (exit 1), ran out of time, or nobody waits for it
/// any more. Output past `MAX_FILTERED` is not taken: such a child is ended and counts as crashed.
fn run(mut child: sandbox::Child, limit: Duration, alive: &dyn Fn() -> bool) -> Option<String> {
    let mut pipe = child.out.take()?;
    let over = Arc::new(AtomicBool::new(false));
    let too_much = over.clone();
    // read while it runs: a long text would fill the pipe and stall the child
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = (&mut pipe).take(MAX_FILTERED as u64 + 1).read_to_end(&mut out);
        too_much.store(out.len() > MAX_FILTERED, Relaxed);
        out
    });
    let end = Instant::now() + limit;
    let code = loop {
        if let Some(code) = child.wait(Duration::from_millis(10)) {
            break code;
        }
        if over.load(Relaxed) || Instant::now() >= end || !alive() {
            child.kill();
            break if over.load(Relaxed) { u32::MAX } else { 1 };
        }
    };
    let out = reader.join().ok()?;
    match code {
        _ if out.len() > MAX_FILTERED => Some(String::new()),
        0 => Some(String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
        1 => None,
        _ => Some(String::new()), // crashed
    }
}

/// Call first in `main` of a program that searches file contents: true = this process was the filter and is done.
/// It reads the document only as the limited process `sandbox` starts: with an ordinary user's rights or more it
/// refuses, so that no other way of starting it has a filter parse a file with those.
pub fn serve_filter() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != FILTER_ARG) {
        return false;
    }
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) }; // no crash dialog for a broken file
    let limited = crate::secure::integrity_level().is_some_and(|level| level < crate::secure::INTEGRITY_MEDIUM);
    match args.next().filter(|_| limited).and_then(|p| filtered(&p.to_string_lossy())) {
        Some(text) => {
            let _ = std::io::stdout().write_all(text.as_bytes());
        }
        None => std::process::exit(1),
    }
    true
}

fn plain(data: &[u8]) -> String {
    let be = data.starts_with(b"\xfe\xff");
    if be || data.starts_with(b"\xff\xfe") {
        let unit = if be { u16::from_be_bytes } else { u16::from_le_bytes };
        let units: Vec<u16> = data[2..].as_chunks::<2>().0.iter().map(|c| unit(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    if data[..data.len().min(8192)].contains(&0) {
        return String::new();
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    // not UTF-8: the system's code page, and 1251 too, so Russian files are found on a Western system
    let mut s = ansi(data, CP_ACP);
    if unsafe { GetACP() } != 1251 {
        s.push('\0');
        s += &ansi(data, 1251);
    }
    s
}

fn ansi(data: &[u8], page: u32) -> String {
    let mut wide = vec![0u16; data.len()]; // one unit per byte at most
    let n = unsafe { MultiByteToWideChar(page, 0, data.as_ptr(), data.len() as i32, wide.as_mut_ptr(), wide.len() as i32) };
    String::from_utf16_lossy(&wide[..n.max(0) as usize])
}

#[link(name = "query")]
unsafe extern "system" {
    fn LoadIFilter(path: *const u16, outer: *mut c_void, filter: *mut *mut *const FilterVtbl) -> i32;
}

type This = *mut *const FilterVtbl;

/// Windows' own PDF filter (Windows.Data.Pdf.dll) takes a stream only, so LoadIFilter, which hands over a path, fails.
unsafe fn pdf_filter(path: &[u16]) -> Option<This> {
    const CLASS: GUID = GUID::from_u128(0x6c337b26_3e38_4f98_813b_fba18bab64f5);
    const UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
    const WITH_STREAM: GUID = GUID::from_u128(0xb824b49d_22ac_4161_ac8a_9916e8fa3f7f);
    const FILTER: GUID = GUID::from_u128(0x89bcb740_6119_101a_bcb7_00dd010655af);
    #[repr(C)]
    struct Unknown {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        initialize: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> i32, // IInitializeWithStream only
    }
    unsafe {
        let vtbl = |p: *mut c_void| &**(p as *const *const Unknown);
        let (mut object, mut init, mut filter, mut stream) = (null_mut(), null_mut(), null_mut(), null_mut());
        if CoCreateInstance(&CLASS, null_mut(), CLSCTX_INPROC_SERVER, &UNKNOWN, &mut object) < 0 {
            return None;
        }
        if (vtbl(object).query_interface)(object, &WITH_STREAM, &mut init) >= 0 {
            if SHCreateStreamOnFileEx(path.as_ptr(), STGM_SHARE_DENY_NONE, 0, 0, null_mut(), &mut stream) >= 0 {
                if (vtbl(init).initialize)(init, stream, 0) >= 0 {
                    (vtbl(object).query_interface)(object, &FILTER, &mut filter);
                }
                (vtbl(stream).release)(stream);
            }
            (vtbl(init).release)(init);
        }
        (vtbl(object).release)(object);
        (!filter.is_null()).then_some(filter as This)
    }
}

#[repr(C, align(8))]
struct ChunkBuf([u32; 32]); // STAT_CHUNK is 64 B, align 8 on 64-bit Windows

#[repr(C)]
struct FilterVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(This) -> u32,
    init: unsafe extern "system" fn(This, u32, u32, *const c_void, *mut u32) -> i32,
    get_chunk: unsafe extern "system" fn(This, *mut ChunkBuf) -> i32, // STAT_CHUNK: [0] idChunk, [1] breakType, [2] flags
    get_text: unsafe extern "system" fn(This, *mut u32, *mut u16) -> i32,
}

fn filtered(path: &str) -> Option<String> {
    let wide: Vec<u16> = Path::new(path).as_os_str().encode_wide().chain([0]).collect();
    let mut f: This = null_mut();
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32); // once per thread; later calls change nothing
        if LoadIFilter(wide.as_ptr(), null_mut(), &mut f) < 0 || f.is_null() {
            f = pdf_filter(&wide)?;
        }
        let v = &**f;
        let (mut out, mut flags, mut buf) = (Vec::<u16>::new(), 0u32, [0u16; 4096]);
        // canonical paragraphs, line breaks, hyphens and spaces; apply index attributes
        let ok = (v.init)(f, 1 | 2 | 4 | 8 | 16, 0, std::ptr::null(), &mut flags) >= 0;
        while ok && out.len() < MAX_TEXT / 2 {
            let mut chunk = ChunkBuf([0; 32]); // zeroed per call; larger than STAT_CHUNK
            let hr = (v.get_chunk)(f, &mut chunk);
            // embedding / link unavailable: that chunk only
            if hr == 0x80041707u32 as i32 || hr == 0x80041708u32 as i32 {
                continue;
            }
            if hr < 0 {
                break;
            }
            if chunk.0[2] & 1 == 0 {
                continue; // not text
            }
            if chunk.0[1] != 0 {
                out.push(b'\n' as u16);
            }
            loop {
                let mut n = buf.len() as u32;
                if (v.get_text)(f, &mut n, buf.as_mut_ptr()) < 0 || n == 0 || out.len() >= MAX_TEXT / 2 {
                    break;
                }
                out.extend_from_slice(&buf[..(n as usize).min(buf.len())]);
            }
        }
        (v.release)(f);
        ok.then(|| String::from_utf16_lossy(&out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(line: &str) -> sandbox::Child {
        sandbox::spawn(Path::new(&crate::launch::system_program("cmd")), &[OsStr::new("/c"), OsStr::new(line)]).expect("a limited process")
    }

    #[test]
    fn a_filter_that_fails_or_hangs_is_cut_off() {
        let long = Duration::from_secs(20);
        assert_eq!(run(cmd("echo hi"), long, &|| true).unwrap().trim(), "hi");
        assert_eq!(run(cmd("exit 1"), long, &|| true), None);
        assert_eq!(run(cmd("exit 9"), long, &|| true), Some(String::new()), "a crash");
        let t = Instant::now();
        let ping = || sandbox::spawn(Path::new(&crate::launch::system_program("ping")), &[OsStr::new("-n"), OsStr::new("30"), OsStr::new("127.0.0.1")]).unwrap();
        assert_eq!(run(ping(), Duration::from_millis(300), &|| true), None, "not cached as empty");
        assert_eq!(run(ping(), long, &|| t.elapsed() < Duration::from_millis(600)), None, "nobody waits any more");
        assert!(t.elapsed() < long);
    }

    #[test]
    fn a_filter_process_has_next_to_no_rights() {
        // whoami lists the groups of its token with their SIDs: the label is Low (S-1-16-4096), not Medium (S-1-16-8192)
        let who = sandbox::spawn(Path::new(&crate::launch::system_program("whoami")), &[OsStr::new("/groups"), OsStr::new("/fo"), OsStr::new("csv")]).unwrap();
        let groups = run(who, Duration::from_secs(20), &|| true).unwrap();
        assert!(groups.contains("S-1-16-4096") && !groups.contains("S-1-16-8192"), "{groups}");
        let privileges = sandbox::spawn(Path::new(&crate::launch::system_program("whoami")), &[OsStr::new("/priv"), OsStr::new("/fo"), OsStr::new("csv")]).unwrap();
        let privileges = run(privileges, Duration::from_secs(20), &|| true).unwrap();
        assert!(privileges.contains("SeChangeNotifyPrivilege") && !privileges.contains("SeShutdownPrivilege") && !privileges.contains("SeDebugPrivilege"), "{privileges}");
        // one process and no more: the shell cannot start another program
        let child = run(cmd("whoami"), Duration::from_secs(20), &|| true);
        assert!(child.as_ref().is_none_or(|out| !out.contains('\\')), "{child:?}");
        // and what it writes into the user's files is refused: a Low process writes only where Low is let in
        let dir = std::env::temp_dir().join(format!("winrust-filter-low-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("written.txt");
        let _ = run(cmd(&format!("echo x> \"{}\"", target.display())), Duration::from_secs(20), &|| true);
        let written = target.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!written);
    }

    /// A one-page PDF with one line of text.
    fn pdf(words: &str) -> Vec<u8> {
        let stream = format!("BT /F1 24 Tf 40 100 Td ({words}) Tj ET");
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>".to_string(),
            format!("<</Length {}>>\nstream\n{stream}\nendstream", stream.len()),
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_string(),
        ];
        let (mut out, mut at) = ("%PDF-1.4\n".to_string(), Vec::new());
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let xref = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        at.iter().for_each(|a| out += &format!("{a:010} 00000 n \n"));
        out += &format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1);
        out.into_bytes()
    }

    /// What `filters_read_a_document_in_the_limited_process` starts this test program again for, as the limited
    /// process: the document's text goes to the output. Run as a test, without a document to read, it does nothing.
    #[test]
    fn filter_child() {
        let Some(doc) = std::env::args().find(|a| a.ends_with("winrust-filter-test.pdf")) else { return };
        println!("LEVEL<{:?}> TEXT<{:?}>", crate::secure::integrity_level(), filtered(&doc));
    }

    #[test]
    fn filters_read_a_document_in_the_limited_process() {
        let dir = std::env::temp_dir().join(format!("winrust-filter-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("winrust-filter-test.pdf");
        std::fs::write(&doc, pdf("WinRustNeedle in a document")).unwrap();
        let here = filtered(&doc.to_string_lossy());
        let out = here.as_ref().filter(|t| t.contains("WinRustNeedle")).map(|_| {
            let me = std::env::current_exe().unwrap();
            let child = sandbox::spawn(&me, &[OsStr::new("extract::tests::filter_child"), doc.as_os_str(), OsStr::new("--exact"), OsStr::new("--nocapture")]).unwrap();
            run(child, Duration::from_secs(60), &|| true)
        });
        let _ = std::fs::remove_dir_all(&dir);
        let Some(out) = out else { return eprintln!("no PDF filter on this system ({here:?}): nothing compared") };
        let out = out.expect("the limited process answered");
        assert!(out.contains(&format!("LEVEL<Some({})>", 0x1000)), "{out}");
        assert!(out.contains("WinRustNeedle"), "the filter gave the text there too: {out}");
    }

    #[test]
    fn more_output_than_a_filter_may_send_ends_it() {
        // cmd repeats a line for as long as it is let: far past the limit
        let t = Instant::now();
        let flood = cmd("for /l %i in (1,1,2000000) do @echo 0123456789012345678901234567890123456789012345678901234567890123456789");
        assert_eq!(run(flood, Duration::from_secs(120), &|| true), Some(String::new()));
        assert!(t.elapsed() < Duration::from_secs(120));
    }


    #[test]
    fn stat_chunk_buffer_meets_com_alignment_and_layout() {
        use std::mem::{align_of, size_of};
        assert!(align_of::<ChunkBuf>() >= align_of::<*const c_void>());
        assert!(align_of::<ChunkBuf>() >= 8);
        assert!(size_of::<ChunkBuf>() >= 64);

        let chunk = ChunkBuf([0; 32]);
        let base = (&raw const chunk).cast::<u8>();
        assert_eq!(base.align_offset(align_of::<*const c_void>()), 0);
        assert_eq!(base.align_offset(8), 0);
        // STAT_CHUNK starts with ULONG idChunk (0), CHUNK_BREAKTYPE breakType (4), CHUNKSTATE flags (8).
        assert_eq!(unsafe { (&raw const chunk.0[0]).cast::<u8>().offset_from(base) }, 0);
        assert_eq!(unsafe { (&raw const chunk.0[1]).cast::<u8>().offset_from(base) }, 4);
        assert_eq!(unsafe { (&raw const chunk.0[2]).cast::<u8>().offset_from(base) }, 8);
    }

    #[test]
    fn plain_text_in_any_of_the_encodings() {
        assert_eq!(plain("Мир".as_bytes()), "Мир");
        assert_eq!(plain(b"\xff\xfeH\0i\0"), "Hi");
        assert_eq!(plain(b"\xfe\xff\0H\0i"), "Hi");
        assert_eq!(plain(b"\xfe\xff\x04\x1c\x04\x38\x04\x40"), "Мир");
        assert_eq!(plain(b"MZ\0text"), "");
        assert!(plain(b"\xcf\xf0\xe8\xe2\xe5\xf2").contains("Привет"));
    }
}
