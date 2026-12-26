//! Copies an unpacked plugin exe into place. Also a test target (std and the t!/tf! texts only).
use std::{fs, io, path::{Path, PathBuf}, thread, time::Duration};
use winrust_common::tf;

/// The unpacked exe is still there. An antivirus may delete it between unpacking and copying; the copy would then fail
/// with "cannot find the file" next to the destination's name, as if the installed program were missing.
pub(crate) fn staged(src: &Path) -> Result<(), String> {
    if src.is_file() {
        return Ok(());
    }
    Err(tf!("{}: распакованного файла нет, возможно, его удалил антивирус", "{}: the unpacked file is gone, an antivirus may have removed it", ja: "{}: 展開したファイルがありません。ウイルス対策ソフトが削除した可能性があります", pt: "{}: o arquivo descompactado sumiu; talvez um antivírus o tenha removido", zh: "{}：解压的文件不见了，可能已被杀毒软件删除", es: "{}: el archivo desempaquetado ya no está; puede que un antivirus lo haya eliminado", de: "{}: Die entpackte Datei fehlt; möglicherweise hat ein Antivirenprogramm sie entfernt", fr: "{} : le fichier décompressé a disparu ; un antivirus l’a peut-être supprimé", tr: "{}: çıkarılan dosya yok; bir antivirüs programı onu silmiş olabilir", tw: "{}：解壓縮的檔案不見了，可能已被防毒軟體刪除", uk: "{}: розпакованого файлу немає, можливо, його видалив антивірус", src.display()))
}

/// Where the new copy is written before it takes `dst`'s name: next to it, so the rename stays on one volume. The
/// updater sweeps a leftover `<name>.exe.new` (and never moves one into place by itself).
fn stage_of(dst: &Path) -> PathBuf {
    PathBuf::from(format!("{}.new", dst.display()))
}

/// The whole new file under a temporary name, on disk, then one rename over the installed one. A copy that is cut
/// (power, a full disk, an antivirus) leaves the installed exe as it was, never half of the new one: Notepad, regedit
/// and Task Manager are redirected to these exes, and a broken one would take those down with it.
fn replace(src: &Path, dst: &Path) -> io::Result<()> {
    let stage = stage_of(dst);
    let r = fs::copy(src, &stage)
        .and_then(|_| fs::OpenOptions::new().write(true).open(&stage)?.sync_all())
        .and_then(|_| fs::rename(&stage, dst));
    if r.is_err() {
        let _ = fs::remove_file(&stage);
    }
    r
}

/// Puts the unpacked exe in the place of one that was just killed: taskkill returns before Windows (or an antivirus
/// scan) releases the file, so retry ~6 s.
pub(crate) fn put(src: &Path, dst: &Path) -> Result<(), String> {
    staged(src)?;
    let mut r = replace(src, dst);
    for _ in 0..30 {
        if !matches!(&r, Err(e) if e.raw_os_error() == Some(32) || e.raw_os_error() == Some(5)) {
            break;
        }
        thread::sleep(Duration::from_millis(200));
        r = replace(src, dst);
    }
    // the source can also go while the copy is retried
    r.map_err(|e| staged(src).err().unwrap_or_else(|| format!("{}: {e}", dst.display())))
}
#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("winrust-put-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copies_the_unpacked_exe() {
        let d = dir("copy");
        let (src, dst) = (d.join("tmp.exe"), d.join("installed.exe"));
        fs::write(&src, b"new").unwrap();
        fs::write(&dst, b"old").unwrap();
        put(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"new");
        assert!(!stage_of(&dst).exists(), "the staged copy became the installed one");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_source_is_named_not_the_installed_copy() {
        let d = dir("gone");
        let (src, dst) = (d.join("plugin-launcher-tmp-1").join("rust-explorer.exe"), d.join("rust-explorer.exe"));
        fs::write(&dst, b"old").unwrap();
        let e = put(&src, &dst).unwrap_err();
        assert!(e.starts_with(&src.display().to_string()), "{e}");
        assert!(!e.contains(&dst.display().to_string()), "{e}");
        assert!(e.contains("антивирус"), "tests run in Russian: {e}");
        assert_eq!(fs::read(&dst).unwrap(), b"old", "the installed copy is left alone");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn staged_accepts_only_a_file() {
        let d = dir("staged");
        assert!(staged(&d).is_err(), "a folder is not an exe");
        fs::write(d.join("a.exe"), b"x").unwrap();
        assert!(staged(&d.join("a.exe")).is_ok());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_first_install_has_nothing_to_replace() {
        let d = dir("first");
        let (src, dst) = (d.join("tmp.exe"), d.join("installed.exe"));
        fs::write(&src, b"new").unwrap();
        put(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"new");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_copy_that_cannot_finish_leaves_the_installed_exe_whole() {
        let d = dir("cut");
        let (src, dst) = (d.join("tmp.exe"), d.join("installed.exe"));
        fs::write(&src, b"new").unwrap();
        fs::write(&dst, b"old").unwrap();
        // a folder in the staging name: the new copy cannot be written at all
        fs::create_dir(stage_of(&dst)).unwrap();
        assert!(put(&src, &dst).is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"old");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_stage_sits_next_to_the_exe() {
        assert_eq!(stage_of(Path::new(r"C:\Program Files\wintools\wintools.exe")), PathBuf::from(r"C:\Program Files\wintools\wintools.exe.new"));
    }
}