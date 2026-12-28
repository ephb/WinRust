//! Иконки, описание и издатель исполняемых файлов. Всё читается в фоновом потоке и кэшируется.
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
    sync::{mpsc, Arc, Mutex},
};
use winapi::um::{
    shellapi::ExtractIconExW,
    winver::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
};

#[derive(Clone, Default)]
pub struct Res {
    pub icon: isize, // HICON (0 — нет)
    pub desc: String,
    pub company: String,
}

pub struct ResCache {
    map: Arc<Mutex<HashMap<String, Option<Res>>>>, // None — запрошено, ещё не готово
    tx: mpsc::Sender<String>,
    /// Поднимается, когда в кэше появились новые данные — интерфейсу пора перерисоваться.
    /// Стандартный значок приложения (для процессов без своего значка).
    pub generic_icon: isize,
}

/// The languages of a version resource that are tried for its texts.
const MAX_LANGS: usize = 16;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

unsafe fn version_string(buf: &[u8], lang: &str, key: &str) -> Option<String> {
    let q = wide(&format!(r"\StringFileInfo\{lang}\{key}"));
    let (mut p, mut len) = (null_mut(), 0u32);
    let ok = unsafe { VerQueryValueW(buf.as_ptr() as *const _, q.as_ptr(), &mut p, &mut len) };
    if ok == 0 || p.is_null() || len == 0 {
        return None;
    }
    let units = unsafe { units_at(buf, p as *const u16, len as usize) };
    let s = String::from_utf16_lossy(&units[..units.iter().position(|&c| c == 0).unwrap_or(units.len())]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// How many UTF-16 units can be read at address `at` without leaving the block of `len` bytes at `start`: 0 for an
/// address outside it.
fn units_inside(start: usize, len: usize, at: usize) -> usize {
    if at < start || at - start >= len { 0 } else { (len - (at - start)) / 2 }
}

/// The `claimed` units at `p`, as far as they lie inside `buf`. The pointer and the length come from VerQueryValueW,
/// and the length is a field of the file's version resource: its author's claim. Nothing is read past the block the
/// resource was loaded into, and the pointer may be unaligned.
unsafe fn units_at(buf: &[u8], p: *const u16, claimed: usize) -> Vec<u16> {
    let n = claimed.min(units_inside(buf.as_ptr() as usize, buf.len(), p as usize));
    (0..n).map(|i| unsafe { std::ptr::read_unaligned(p.add(i)) }).collect()
}

fn load(path: &str) -> Res {
    let mut r = Res::default();
    let w = wide(path);
    unsafe {
        let mut small = null_mut();
        if ExtractIconExW(w.as_ptr(), 0, null_mut(), &mut small, 1) > 0 {
            r.icon = small as isize;
        }
        let mut h = 0u32;
        let size = GetFileVersionInfoSizeW(w.as_ptr(), &mut h);
        if size > 0 {
            let mut buf = vec![0u8; size as usize];
            if GetFileVersionInfoW(w.as_ptr(), 0, size, buf.as_mut_ptr() as *mut _) != 0 {
                // языки ресурса: пары (язык, кодовая страница); берём первый, затем английский как запасной
                let (mut p, mut len) = (null_mut(), 0u32);
                let q = wide(r"\VarFileInfo\Translation");
                let mut langs: Vec<String> = vec![];
                if VerQueryValueW(buf.as_ptr() as *const _, q.as_ptr(), &mut p, &mut len) != 0 && len >= 4 {
                    // a few languages at most: a resource that claims thousands is not believed for the rest
                    let pairs = units_at(&buf, p as *const u16, ((len / 2) as usize).min(2 * MAX_LANGS));
                    for c in pairs.as_chunks::<2>().0 {
                        langs.push(format!("{:04x}{:04x}", c[0], c[1]));
                    }
                }
                langs.push("040904b0".into());
                langs.push("040904e4".into());
                for l in &langs {
                    if r.desc.is_empty() {
                        r.desc = version_string(&buf, l, "FileDescription").unwrap_or_default();
                    }
                    if r.company.is_empty() {
                        r.company = version_string(&buf, l, "CompanyName").unwrap_or_default();
                    }
                }
            }
        }
    }
    let _ = null::<u8>();
    // «битые» строки (управляющие символы, U+FFFD) не показываем — берём имя файла
    let bad = |s: &str| s.chars().any(|c| c.is_control() || c == '\u{FFFD}');
    if bad(&r.desc) {
        r.desc.clear();
    }
    if bad(&r.company) {
        r.company.clear();
    }
    r
}

impl ResCache {
    pub fn new() -> Self {
        let map: Arc<Mutex<HashMap<String, Option<Res>>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<String>();
        let m = map.clone();
        std::thread::spawn(move || {
            for path in rx {
                let r = load(&path);
                if let Ok(mut g) = m.lock() {
                    g.insert(path.to_lowercase(), Some(r)); // ключ в том же регистре, в котором его ищет get()
                }
            }
        });
        let generic_icon = unsafe {
            let mut small = null_mut();
            let w = wide("shell32.dll");
            if ExtractIconExW(w.as_ptr(), 2, null_mut(), &mut small, 1) > 0 { small as isize } else { 0 } // значок 2 — «приложение»
        };
        Self { map, tx, generic_icon }
    }

    /// Готовые данные или None (и запрос в очередь, если ещё не запрашивали).
    pub fn get(&self, path: &str) -> Option<Res> {
        let key = path.to_lowercase();
        let Ok(mut g) = self.map.lock() else { return None };
        match g.get(&key) {
            Some(v) => v.clone(),
            None => {
                g.insert(key, None);
                let _ = self.tx.send(path.to_string());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_description_and_icon_of_a_system_file() {
        let r = load(r"C:\Windows\System32\notepad.exe");
        assert!(!r.desc.is_empty(), "описание файла должно читаться");
        assert!(r.company.to_lowercase().contains("microsoft"));
        assert_ne!(r.icon, 0, "иконка должна извлекаться");
    }

    #[test]
    fn a_version_text_is_read_inside_its_block_only() {
        assert_eq!(units_inside(1000, 100, 1000), 50);
        assert_eq!(units_inside(1000, 100, 1090), 5);
        assert_eq!(units_inside(1000, 100, 1099), 0);
        assert_eq!(units_inside(1000, 100, 1100), 0);
        assert_eq!(units_inside(1000, 100, 999), 0);
        assert_eq!(units_inside(usize::MAX - 99, 100, usize::MAX - 1), 1); // at the very top of memory: no overflow
        // a length that claims more than the block holds is cut to the block; a pointer outside it gives nothing
        let buf: Vec<u8> = [b'a' as u16, b'b' as u16, b'c' as u16].iter().flat_map(|u| u.to_le_bytes()).collect();
        let p = buf.as_ptr() as *const u16;
        unsafe {
            assert_eq!(units_at(&buf, p, 2), [97, 98]);
            assert_eq!(units_at(&buf, p, 60_000), [97, 98, 99]);
            assert_eq!(units_at(&buf, p.add(2), 60_000), [99]);
            assert_eq!(units_at(&buf, buf.as_ptr().add(1) as *const u16, 60_000).len(), 2, "unaligned, and the odd byte at the end is left");
            assert!(units_at(&buf, p.add(3), 1).is_empty());
            assert!(units_at(&buf, p.wrapping_sub(1), 4).is_empty());
        }
    }

    #[test]
    fn missing_file_gives_empty_resources() {
        let r = load(r"C:\no\such\file.exe");
        assert!(r.desc.is_empty() && r.icon == 0);
    }
}
