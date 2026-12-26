//! The file list of a WM_DROPFILES message, read without trusting the message. Its wParam is meant to be a memory
//! handle of this process (a DROPFILES block), but a posted message is not checked by anyone: the number is whatever
//! the sender wrote. DragQueryFile reads through it and DragFinish frees it, as a block or as a plain address. So the
//! handle is first shown to be a live block of this process's heap, its bytes are copied, and the list is read from
//! the copy within the block's size. Only a block that read as a drop is freed; anything else is left alone.
//!
//! No window of the bar lets WM_DROPFILES or WM_COPYGLOBALDATA past the integrity levels any more: an elevated bar
//! takes no drop from a normal program (the drag's hover still brings windows forward, dwell.rs), a bar with normal
//! rights is an OLE drop target and needs neither.

use std::path::Path;
use windows_sys::Win32::{
    Foundation::{GlobalFree, HGLOBAL},
    Globalization::{CP_ACP, MultiByteToWideChar},
    System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess},
    System::Memory::{
        GetProcessHeap, GlobalHandle, GlobalLock, GlobalSize, GlobalUnlock, HeapLock, HeapUnlock, HeapWalk, MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE,
        PROCESS_HEAP_ENTRY, VirtualQuery,
    },
};

/// A DROPFILES header: pFiles, pt.x, pt.y, fNC, fWide, four bytes each.
const HEADER: usize = 20;
/// More than any real drop: a block past this is not read.
const MAX_BLOCK: usize = 8 << 20;
const MAX_FILES: usize = 4096;
/// PROCESS_HEAP_ENTRY_BUSY: the block is given out, not free.
const HEAP_ENTRY_BUSY: u16 = 4;

#[derive(Debug, PartialEq)]
pub(crate) struct Dropped {
    /// Where the files were let go, in the window's client pixels.
    pub(crate) pt: (i32, i32),
    pub(crate) files: Vec<String>,
}

/// The names in a list of NUL-ended names that an empty name ends. None when the list runs off the end of the block
/// without its end mark, or holds more names than any drop does.
fn names<T: Copy + PartialEq + Default>(list: &[T]) -> Option<Vec<&[T]>> {
    let (mut out, mut rest) = (Vec::new(), list);
    loop {
        let end = rest.iter().position(|&c| c == T::default())?;
        if end == 0 {
            return Some(out);
        }
        if out.len() == MAX_FILES {
            return None;
        }
        out.push(&rest[..end]);
        rest = &rest[end + 1..];
    }
}

/// A full path as a drop carries it: a drive or a share and a file below it. Never a bare name or an option switch,
/// which a program started with the dropped "files" as arguments would take for one.
pub(crate) fn real_path(f: &str) -> bool {
    Path::new(f).is_absolute() && !f.contains(['"', '\0']) && !f.starts_with(['-', '/'])
}

/// Reads a DROPFILES block: the drop point and the names, each a full path. `ansi` turns a name of the old 8-bit
/// form into text. None for anything that is not a well-formed block; one name that is no full path spoils the drop.
pub(crate) fn parse(b: &[u8], ansi: impl Fn(&[u8]) -> String) -> Option<Dropped> {
    let word = |o: usize| b.get(o..o + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    let (start, wide) = (word(0)? as usize, word(16)? != 0);
    if start < HEADER || start >= b.len() {
        return None;
    }
    let files: Vec<String> = if wide {
        let units: Vec<u16> = b[start..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        names(&units)?.into_iter().map(String::from_utf16_lossy).collect()
    } else {
        names(&b[start..])?.into_iter().map(ansi).collect()
    };
    files.iter().all(|f| real_path(f)).then_some(Dropped { pt: (word(4)? as i32, word(8)? as i32), files })
}

fn from_ansi(s: &[u8]) -> String {
    let mut w = vec![0u16; s.len()];
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, s.as_ptr(), s.len() as i32, w.as_mut_ptr(), w.len() as i32) };
    String::from_utf16_lossy(&w[..n.max(0) as usize])
}

/// `p` is the start of a live block of the process heap, where Windows keeps global memory: its size, as the heap's
/// own list of its blocks has it. The heap is never asked about an address directly: HeapValidate and the Global*
/// calls follow whatever they are given and end the program on an address that is no block. The list is walked
/// instead (a drop is rare), and only for an address that is private read-write memory at all.
unsafe fn heap_block(p: *mut core::ffi::c_void) -> Option<usize> {
    let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
    let memory = VirtualQuery(p, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) != 0 && mbi.State == MEM_COMMIT && mbi.Type == MEM_PRIVATE && mbi.Protect == PAGE_READWRITE;
    let heap = GetProcessHeap();
    if !memory || !(p as usize).is_multiple_of(2 * size_of::<usize>()) || HeapLock(heap) == 0 {
        return None;
    }
    let (mut entry, mut size): (PROCESS_HEAP_ENTRY, _) = (std::mem::zeroed(), None);
    while HeapWalk(heap, &mut entry) != 0 {
        if entry.lpData == p {
            size = (entry.wFlags & HEAP_ENTRY_BUSY != 0).then_some(entry.cbData as usize);
            break;
        }
    }
    HeapUnlock(heap);
    size
}

/// The size of the block `h` when it is a live global memory block of this process. A fixed one is the block's own
/// address. A movable one is the address of a cell that holds the block's address, and the block names that handle
/// back (GlobalHandle): a cell anyone could write does not pass for a handle. None for every other number.
unsafe fn block_size(h: HGLOBAL) -> Option<usize> {
    let size = match heap_block(h) {
        Some(size) => size,
        None => {
            let mut block: *mut core::ffi::c_void = std::ptr::null_mut();
            // read without following the address: memory that is not there fails the call, not the program
            if ReadProcessMemory(GetCurrentProcess(), h, (&raw mut block).cast(), size_of::<usize>(), std::ptr::null_mut()) == 0 {
                return None;
            }
            heap_block(block)?;
            if GlobalHandle(block) != h {
                return None;
            }
            GlobalSize(h)
        }
    };
    (HEADER..=MAX_BLOCK).contains(&size).then_some(size)
}

/// A copy of the block's bytes; None when `h` is no block of ours (see [`block_size`]).
unsafe fn bytes(h: HGLOBAL) -> Option<Vec<u8>> {
    let size = block_size(h)?;
    let p = GlobalLock(h);
    if p.is_null() {
        return None;
    }
    let copy = std::slice::from_raw_parts(p as *const u8, size).to_vec();
    GlobalUnlock(h);
    Some(copy)
}

/// What a WM_DROPFILES message with this wParam drops. The block is freed here, as DragFinish would, only once it
/// read as a drop: the heap cannot tell a drop's block from any other of the bar's, so one that holds something else
/// is left alone (a few bytes lost at worst), like a number that is no block. None: nothing to act on.
pub(crate) unsafe fn take(wparam: usize) -> Option<Dropped> {
    let h = wparam as HGLOBAL;
    let drop = parse(&bytes(h)?, from_ansi)?;
    GlobalFree(h);
    Some(drop).filter(|d| !d.files.is_empty())
}

/// For a handler that reads the block itself (DragQueryFile, then DragFinish): true when the wParam is a block that
/// holds a well-formed drop with files in it, which that handler then owns. Otherwise false, and nothing is touched.
pub(crate) unsafe fn checked(wparam: usize) -> bool {
    bytes(wparam as HGLOBAL).and_then(|copy| parse(&copy, from_ansi)).is_some_and(|d| !d.files.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{GMEM_FIXED, GMEM_MOVEABLE, GlobalAlloc};

    fn block(pt: (i32, i32), wide: bool, list: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(20u32.to_le_bytes());
        b.extend(pt.0.to_le_bytes());
        b.extend(pt.1.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend((wide as u32).to_le_bytes());
        b.extend(list);
        b
    }

    fn wide_list(names: &[&str]) -> Vec<u8> {
        let mut v: Vec<u16> = names.iter().flat_map(|n| n.encode_utf16().chain([0])).collect();
        v.push(0);
        v.iter().flat_map(|u| u.to_le_bytes()).collect()
    }

    fn latin(s: &[u8]) -> String {
        s.iter().map(|&c| c as char).collect()
    }

    #[test]
    fn a_drop_gives_its_point_and_its_full_paths() {
        let b = block((-12, 40), true, &wide_list(&[r"C:\Users\me\a b.txt", r"\\server\share\c.lnk"]));
        assert_eq!(parse(&b, latin), Some(Dropped { pt: (-12, 40), files: vec![r"C:\Users\me\a b.txt".into(), r"\\server\share\c.lnk".into()] }));
        let old = block((1, 2), false, b"D:\\x.exe\0\0");
        assert_eq!(parse(&old, latin).unwrap().files, [r"D:\x.exe"]);
        assert_eq!(parse(&block((0, 0), true, &wide_list(&[])), latin).unwrap().files, Vec::<String>::new());
    }

    #[test]
    fn a_block_that_is_no_file_list_is_refused() {
        let good = block((0, 0), true, &wide_list(&[r"C:\a.txt"]));
        assert!(parse(&good, latin).is_some());
        assert!(parse(&good[..good.len() - 2], latin).is_none(), "the list's end mark is missing");
        assert!(parse(&good[..good.len() - 4], latin).is_none(), "the last name is not ended");
        assert!(parse(&good[..19], latin).is_none());
        assert!(parse(&[], latin).is_none());
        for start in [0u32, 4, 19, good.len() as u32, u32::MAX] {
            let mut b = good.clone();
            b[..4].copy_from_slice(&start.to_le_bytes());
            assert!(parse(&b, latin).is_none(), "the list cannot start at {start}");
        }
        let many: Vec<&str> = std::iter::repeat_n(r"C:\a", MAX_FILES + 1).collect();
        assert!(parse(&block((0, 0), true, &wide_list(&many)), latin).is_none());
    }

    #[test]
    fn a_name_that_is_no_full_path_spoils_the_drop() {
        for bad in ["-NoProfile", "/c", "calc.exe", r"..\x.exe", r"\Windows\x.exe", "C:x.exe", "C:\\a\"b.exe", ""] {
            assert!(!real_path(bad), "{bad}");
        }
        for ok in [r"C:\Program Files\app\app.exe", r"\\server\share\x.txt", r"D:\", r"\\?\C:\long\x.txt"] {
            assert!(real_path(ok), "{ok}");
        }
        assert!(parse(&block((0, 0), true, &wide_list(&[r"C:\a.txt", "-Command"])), latin).is_none());
    }

    /// A real drop must never be refused for where the heap happened to put its block: many blocks of one size (which
    /// the heap then serves from its small-block lists), and one large enough to get pages of its own.
    #[test]
    fn a_drop_is_found_wherever_the_heap_keeps_it() {
        unsafe {
            let small = block((3, 4), true, &wide_list(&[r"C:\Windows\notepad.exe"]));
            let name = format!(r"C:\{}.txt", "x".repeat(200));
            let large = block((5, 6), true, &wide_list(&std::iter::repeat_n(name.as_str(), 4000).collect::<Vec<_>>()));
            assert!(large.len() > 1 << 20 && large.len() < MAX_BLOCK);
            for (data, count) in [(&small, 200), (&large, 2)] {
                for flags in [GMEM_MOVEABLE, GMEM_FIXED] {
                    let handles: Vec<HGLOBAL> = (0..count)
                        .map(|_| {
                            let h = GlobalAlloc(flags, data.len());
                            assert!(!h.is_null());
                            std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(h).cast::<u8>(), data.len());
                            GlobalUnlock(h);
                            h
                        })
                        .collect();
                    for h in handles {
                        assert!(checked(h as usize), "block of {} bytes, flags {flags}", data.len());
                        assert_eq!(take(h as usize).map(|d| d.files.len()), Some(if data.len() > 1 << 20 { 4000 } else { 1 }));
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_live_block_of_this_process_is_read_and_freed() {
        unsafe {
            let data = block((7, 9), true, &wide_list(&[r"C:\Windows\notepad.exe"]));
            for flags in [GMEM_MOVEABLE, GMEM_FIXED] {
                let h = GlobalAlloc(flags, data.len());
                assert!(!h.is_null());
                let p = GlobalLock(h);
                std::ptr::copy_nonoverlapping(data.as_ptr(), p.cast::<u8>(), data.len());
                GlobalUnlock(h);
                assert!(block_size(h).is_some_and(|n| n >= data.len()));
                assert!(checked(h as usize), "a well-formed drop stays for its reader");
                let d = take(h as usize).expect("a drop");
                assert_eq!((d.pt, d.files), ((7, 9), vec![r"C:\Windows\notepad.exe".to_string()]));
            }
            // numbers that are no block: a local, a static, code, the middle of a heap block, small and huge values
            let local = [0u8; 64];
            static FIXED: [u8; 64] = [0; 64];
            let boxed = vec![0u8; 256];
            let code = block_size as unsafe fn(HGLOBAL) -> Option<usize> as usize;
            // and a cell that holds a real block's address, as a movable handle does, but is not that block's handle
            let cell = Box::new(boxed.as_ptr() as usize);
            let fake = &raw const *cell as usize;
            for n in [0, 1, 4, 0x10, 0xFFFF, local.as_ptr() as usize, FIXED.as_ptr() as usize, code, boxed.as_ptr() as usize + 32, boxed.as_ptr() as usize + 36, fake, usize::MAX, usize::MAX - 15] {
                assert!(take(n).is_none(), "{n:#x}");
                assert!(!checked(n), "{n:#x}");
            }
            // a block of the bar's own that is no drop is read, at most: never freed
            assert!(take(boxed.as_ptr() as usize).is_none() && !checked(boxed.as_ptr() as usize));
            assert_eq!(boxed.iter().map(|&b| b as usize).sum::<usize>(), 0);
            drop((boxed, cell));
            // a real block that holds no drop (any other allocation of the bar) is neither handed on nor freed
            let junk = GlobalAlloc(GMEM_MOVEABLE | 0x40 /* GMEM_ZEROINIT */, 64);
            assert!(!checked(junk as usize) && take(junk as usize).is_none());
            assert!(block_size(junk).is_some(), "still a block");
            assert!(GlobalFree(junk).is_null());
        }
    }
}
