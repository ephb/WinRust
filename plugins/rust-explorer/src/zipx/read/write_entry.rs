//! Writing one entry of a ZIP into its new file.
use super::*;

/// The data of the entry `e` (the archive `f` stands at its start) into its new, still empty `file` at `path`. No more
/// is written than the entry declares and `budget` allows; the mark goes on first, so that no moment has the data without it.
pub(super) fn write_entry<F: Read + Seek>(f: &mut F, e: &Entry, file: fs::File, path: &Path, zone: Option<&crate::zone::Zone>, budget: &mut Budget, step: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
    crate::zone::mark(zone, path)?;
    let mut w = Metered::new(BufWriter::with_capacity(1 << 20, file), e.usize, budget);
    let mut src = io::BufReader::with_capacity(1 << 16, f.take(e.csize));
    let (crc, size) = if e.method == 0 {
        let (mut crc, mut n, mut buf) = (0u32, 0u64, vec![0u8; 1 << 16]);
        loop {
            let k = src.read(&mut buf)?;
            if k == 0 {
                break;
            }
            crc = crc32(crc, &buf[..k]);
            n += k as u64;
            w.write_all(&buf[..k])?;
            if !step(k as u64) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
        }
        (crc, n)
    } else {
        inflate(src, &mut w, step)?
    };
    let file = w.into_inner().into_inner().map_err(|x| x.into_error())?;
    if let Some(t) = from_dos(e.time) {
        let _ = file.set_modified(t);
    }
    drop(file);
    if crc != e.crc || size != e.usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, damaged()));
    }
    Ok(())
}
