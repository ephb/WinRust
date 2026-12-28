use super::*;
use super::volume::{seek_penalty};
use super::walk::{Entry, JobError, JobProduct, free_name, spawn, walk};
use crate::exact as fs;
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering::Relaxed}}};
use winrust_common::{t, tf};

// ---------- ZIP / 7z / TAR / RAR ----------

/// Files at most this big are compressed on worker threads in memory; bigger ones are streamed by the writer itself.
const PAR_MAX: u64 = 64 << 20;

pub fn zip(h: isize, from: Vec<PathBuf>, dest: PathBuf) -> bool {
    let what = tf!("Упаковка {}", "Packing {}", ja: "{} を圧縮中", pt: "Compactando {}", zh: "正在压缩 {}", es: "Comprimiendo {}", de: "{} wird gepackt", fr: "Création de l’archive {}", tr: "{} paketleniyor", tw: "正在壓縮 {}", uk: "Пакування {}", dest.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        let r = zip_now(&from, &dest, p);
        if p.cancelled() { return Ok(JobProduct::None); }
        r.map(|_| JobProduct::Invalidate).map_err(Into::into)
    })
}

/// Archive name of an entry: forward slashes, as ZIP wants.
pub(super) fn zip_name(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

pub(super) fn zip_now(from: &[PathBuf], dest: &Path, p: &Progress) -> Result<(), String> {
    let mut entries = vec![];
    let mut taken = std::collections::HashSet::new(); // lowercased: Windows unpacks names that differ in case onto one file
    for src in from {
        let name = src.file_name().ok_or_else(|| format!("{}: no name", src.display()))?.to_string_lossy();
        // search results and the desktop can hold same-named items from different folders: "x.txt", "x (2).txt"...
        let is_dir = fs::is_dir(src);
        let name = (1..).map(|n| crate::new_entry_name(&name, is_dir, n)).find(|n| taken.insert(n.to_lowercase())).unwrap();
        walk(src, PathBuf::from(name), &mut entries).map_err(|e| format!("{}: {e}", src.display()))?;
    }
    entries.retain(|e| e.0 != dest); // packing the folder the archive is written into
    p.total_files.store(entries.iter().filter(|e| e.2.is_some()).count() as u64, Relaxed);
    p.total_bytes.store(entries.iter().filter_map(|e| e.2).sum(), Relaxed);
    // only a file this job made is written and, on failure, removed: the name may have been taken since it was chosen (#2594)
    let file = fs::File::create_new(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    write_zip(file, from, dest, &entries, p).inspect_err(|_| _ = fs::remove_file(dest))
}

fn write_zip(file: std::fs::File, from: &[PathBuf], dest: &Path, entries: &[Entry], p: &Progress) -> Result<(), String> {
    use crate::zipx::{self, Prepared, Writer};
    let cancelled = || t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消", uk: "Скасовано").to_string();
    let mut w = Writer::new(std::io::BufWriter::with_capacity(1 << 20, file));
    let err = |e: &dyn std::fmt::Display, path: &Path| format!("{}: {e}", path.display());
    for (src, rel, size) in entries {
        if size.is_none() {
            w.add_dir(&zip_name(rel), zipx::dos_time(src)).map_err(|e| err(&e, src))?;
        }
    }
    let small: Vec<&Entry> = entries.iter().filter(|e| e.2.is_some_and(|s| s <= PAR_MAX)).collect();
    let hdd = from.iter().any(|p| seek_penalty(p)) || seek_penalty(dest);
    let threads = if hdd { 1 } else { std::thread::available_parallelism().map_or(4, |n| n.get()) };
    let next = AtomicU64::new(0);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<Prepared, String>>(threads * 2); // bounded: memory stays small
    let written: Result<(), String> = std::thread::scope(|s| {
        for _ in 0..threads {
            let tx = tx.clone();
            let (small, next) = (&small, &next);
            s.spawn(move || {
                while let Some(e) = small.get(next.fetch_add(1, Relaxed) as usize) {
                    if !p.wait() { break; }
                    let r = zipx::prepare(zip_name(&e.1), &e.0).map_err(|x| format!("{}: {x}", e.0.display()));
                    if tx.send(r).is_err() {
                        break; // the writer gave up
                    }
                }
            });
        }
        drop(tx);
        for r in rx {
            if !p.wait() { return Err(cancelled()); }
            let f = r?;
            let n = f.uncompressed_size();
            w.add_prepared(f).map_err(|e| e.to_string())?;
            p.bytes.fetch_add(n, Relaxed);
            p.files.fetch_add(1, Relaxed);
        }
        Ok(())
    });
    written?;
    for (src, rel, _) in entries.iter().filter(|e| e.2.is_some_and(|s| s > PAR_MAX)) {
        if !p.wait() { return Err(cancelled()); }
        p.set_current(rel);
        w.add_stream(zip_name(rel), src, |n| { p.bytes.fetch_add(n, Relaxed); p.wait() }).map_err(|e| err(&e, src))?;
        p.files.fetch_add(1, Relaxed);
    }
    if !p.wait() { return Err(cancelled()); } // the workers only stop: without this an empty archive would stay
    w.finish().map_err(|e| err(&e, dest))?;
    Ok(())
}

pub fn is_archive(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("7z")) || tar_rar::stem(p).is_some()
}

/// Unpacks each archive into a new folder named after it, in the folder given with it.
pub fn extract(h: isize, archives: Vec<(PathBuf, PathBuf)>) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", uk: "Розпакування {}", archives.iter().map(|(a, _)| a.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>().join(", "));
    spawn(h, what, move |p| {
        p.total_files.store(archives.len() as u64, Relaxed);
        let mut failed = Vec::new(); // one bad archive does not keep the others packed
        for (a, dir) in &archives {
            if !p.wait() { return Ok(JobProduct::None); }
            p.set_current(a);
            let stem = tar_rar::stem(a).unwrap_or_else(|| a.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            let out = free_name(dir, &stem, true);
            let r = extract_with(a, &out, p);
            if r.is_err() && p.cancelled() {
                return Ok(JobProduct::None);
            }
            if let Err(e) = r { failed.push(format!("{}: {e}", a.display())); }
            p.files.fetch_add(1, Relaxed);
        }
        if failed.is_empty() { return Ok(JobProduct::Invalidate); }
        Err(JobError { message: failed.join("\n"), invalidate_undo: failed.len() < archives.len() })
    })
}

/// Takes the chosen things of a browsed archive out into `out`, a folder that does not exist yet.
pub fn extract_names(h: isize, archive: PathBuf, names: Vec<String>, out: PathBuf) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", uk: "Розпакування {}", archive.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        p.set_current(&archive);
        let r = crate::zipx::extract_some_with(&archive, &names, &out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() });
        if r.is_err() && p.cancelled() { return Ok(JobProduct::None); }
        r.map_err(|e| format!("{}: {e}", archive.display()))?;
        Ok(JobProduct::Invalidate)
    })
}

/// Takes `names` out of a .zip into the new temp folder `out`, to open the file or for the clipboard.
pub fn take_out(h: isize, archive: PathBuf, names: Vec<String>, out: PathBuf, open: bool) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", uk: "Розпакування {}", archive.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        p.set_current(&archive);
        // what is taken out here is opened next: only where it keeps the mark of a downloaded archive (`zone`)
        let r = crate::zone::may_open_from(&archive, &out).map_err(|e| format!("Zone.Identifier: {e}"))
            .and_then(|()| crate::zipx::extract_some_with(&archive, &names, &out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() }));
        if r.is_err() { let _ = fs::remove_dir_all(&out); } // made just now, for this
        if p.cancelled() { return Ok(JobProduct::None); }
        r.map_err(|e| format!("{}: {e}", archive.display()))?;
        Ok(JobProduct::Taken(crate::taken_out(&out, &names), open))
    })
}

/// A 7z entry's data that stops when the job is cancelled (and waits while it is paused).
struct Stoppable<'a>(&'a mut dyn std::io::Read, &'a Progress);

impl std::io::Read for Stoppable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // not `Interrupted`: io::copy would just try again
        if !self.1.wait() { return Err(std::io::Error::other("cancelled")); }
        self.0.read(buf)
    }
}

/// The data of a 7z entry into its new, still empty `file` at `path`, with the times the archive has for it.
fn write_7z(entry: &sevenz_rust2::ArchiveEntry, data: &mut dyn std::io::Read, file: std::fs::File, path: &Path, zone: Option<&crate::zone::Zone>, budget: &mut crate::zipx::Budget) -> std::io::Result<()> {
    crate::zone::mark(zone, path)?;
    let mut w = crate::zipx::Metered::new(std::io::BufWriter::new(file), entry.size(), budget);
    std::io::copy(data, &mut w)?;
    let file = w.into_inner().into_inner().map_err(|e| e.into_error())?;
    // a time the archive does not have stays unset
    let time = |has: bool, t: sevenz_rust2::NtTime| has.then(|| nt_time(t.into())).flatten();
    let mut times = std::fs::FileTimes::new();
    if let Some(t) = time(entry.has_access_date, entry.access_date()) { times = times.set_accessed(t); }
    if let Some(t) = time(entry.has_last_modified_date, entry.last_modified_date()) { times = times.set_modified(t); }
    if let Some(t) = time(entry.has_creation_date, entry.creation_date()) { times = std::os::windows::fs::FileTimesExt::set_created(times, t); }
    let _ = file.set_times(times);
    Ok(())
}

/// FILETIME ticks (100 ns since 1601) as a time of day; None for one before 1970 or beyond what can be held.
fn nt_time(ticks: u64) -> Option<std::time::SystemTime> {
    let since = ticks.checked_sub(116_444_736_000_000_000)?;
    std::time::UNIX_EPOCH.checked_add(std::time::Duration::new(since / 10_000_000, (since % 10_000_000) as u32 * 100))
}

/// The most a 7z decoder may ask for (its dictionary, a PPMd model): the archive names the size, and a few bytes can
/// name gigabytes. A quarter of the installed memory, between 64 MB (what 7-Zip's strongest preset takes) and 1 GB.
fn decoder_limit_kb(installed: u64) -> usize {
    ((installed / 4).clamp(64 << 20, 1 << 30) >> 10) as usize
}

#[cfg(test)]
#[test]
fn a_7z_decoder_gets_a_share_of_the_memory_within_bounds() {
    assert_eq!(decoder_limit_kb(0), 64 << 10, "memory not told: what an ordinary archive needs");
    assert_eq!(decoder_limit_kb(2 << 30), 512 << 10);
    assert_eq!(decoder_limit_kb(64 << 30), 1 << 20, "never more than 1 GB");
}

/// One thread: several of them unpack a whole block into memory before a byte of it is counted or can be cancelled.
fn open_7z(archive: &Path) -> Result<sevenz_rust2::ArchiveReader<std::fs::File>, sevenz_rust2::Error> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { std::mem::zeroed() } };
    let installed = if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 { m.ullTotalPhys } else { 0 };
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(fs::File::open(archive)?, sevenz_rust2::Password::empty(), decoder_limit_kb(installed))?;
    reader.set_thread_count(1);
    Ok(reader)
}

/// Entry names that would land outside `out` are refused (zip-slip).
#[cfg(test)]
pub(super) fn extract_one(archive: &Path, out: &Path) -> Result<(), String> {
    extract_with(archive, out, &Progress::new(String::new()))
}

fn extract_with(archive: &Path, out: &Path, p: &Progress) -> Result<(), String> {
    if !p.wait() { return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消", uk: "Скасовано").to_string()); }
    if tar_rar::stem(archive).is_some() { return tar_rar::extract(archive, out, p); }
    let is7z = archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    if is7z {
        // the library's own path lets a drive letter inside a name ("a/D:/x") leave the folder: take ours, as for ZIP
        // and the writing is ours too: a new file only, with the archive's mark, and no more bytes than the entry
        // declares and the disk may take
        let mut made = crate::zipx::Made::default();
        made.add(out);
        let zone = crate::zone::of(archive);
        let mut budget = crate::zipx::Budget::for_dir(out);
        let r = open_7z(archive).and_then(|mut reader| {
            fs::create_dir_all(out)?;
            reader.for_each_entries(|entry, data| {
                if !p.wait() { return Ok(false); }
                let Some(path) = crate::zipx::safe_path(out, entry.name()).map_err(|e| sevenz_rust2::Error::Other(e.into()))? else { return Ok(true) };
                budget.take_entry()?;
                made.add(&path);
                if entry.is_directory() {
                    fs::create_dir_all(&path)?;
                    return Ok(true);
                }
                let path = crate::zipx::unused(path);
                made.add(&path);
                if let Some(d) = path.parent() { fs::create_dir_all(d)?; }
                let file = fs::File::create_new(&path)?;
                if let Err(e) = write_7z(entry, &mut Stoppable(data, p), file, &path, zone.as_ref(), &mut budget) {
                    let _ = fs::remove_file(&path); // half a file, or one without its mark, does not stay
                    return Err(e.into());
                }
                Ok(true)
            })
        });
        if p.cancelled() || (r.is_err() && budget.spent()) { made.remove(); }
        if p.cancelled() { return Err("cancelled".into()); }
        return r.map_err(|e| e.to_string());
    }
    crate::zipx::extract(archive, out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() })
}
