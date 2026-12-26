use super::{QUAR_DAYS, moving, now, size_of};
use crate::*;
use winrust_common::secure::{Dir, MachineDir};

const QNAME: &str = ".rs-du-quarantine";

fn drive_root(drive: char) -> PathBuf { PathBuf::from(format!(r"{}:\", drive.to_ascii_uppercase())) }

fn qroot(drive: char) -> PathBuf { drive_root(drive).join(QNAME) }

/// The list of quarantined items lives next to rs-du.exe (Program Files, admin-only), not in the quarantine folder: under a
/// drive root any user can create and edit files, and a forged row would make this elevated process delete or move any path.
fn mpath(drive: char) -> PathBuf {
    env::current_exe().expect("exe path").with_file_name(format!("quarantine-{}.tsv", drive.to_ascii_uppercase()))
}

/// The drives with a non-empty list of quarantined items.
pub fn quarantined() -> Vec<char> {
    ('A'..='Z').filter(|&d| non_empty_list(&mpath(d))).collect()
}

pub(crate) fn non_empty_list(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.len() > 0)
}

/// The quarantine folder as a machine-wide folder: owner Administrators, a protected permission list with SYSTEM and
/// Administrators only, made with both in one step. A drive root lets every user create folders, and whoever made
/// this one first would keep the rights they gave themselves, whatever is granted on top later.
fn machine_dir(parent: &Path) -> MachineDir<'_> {
    MachineDir { parent, name: QNAME, users_read: false, user_writable: &[] }
}

/// The quarantine folder of `drive` is an administrators' folder: nobody else can put anything into it or swap it.
fn protected(drive: char) -> bool {
    machine_dir(&drive_root(drive)).trusted()
}

/// The quarantine folder of `drive`, opened by handle from the drive's root (a link in its place is refused).
fn open_root(drive: char) -> std::io::Result<Dir> {
    Dir::open_trusted(&drive_root(drive))?.dir(QNAME, false)
}

/// The quarantine folder for new items: made, or taken over, as an administrators' folder, and refused when that
/// cannot be done. A folder somebody else made is replaced by a new one, with what is in it; so that is only done
/// while the list names nothing in it (`harden` removes whatever is not an administrator's, quarantined files too).
fn open_for_new(drive: char) -> std::io::Result<Dir> {
    let parent = drive_root(drive);
    let dir = machine_dir(&parent);
    if !dir.trusted() {
        let refuse = |why: &'static str| std::io::Error::new(std::io::ErrorKind::PermissionDenied, why);
        let listed = read_list(&mpath(drive)).map_or(true, |t| !parse(&t, drive).is_empty());
        if listed && fs::symlink_metadata(dir.path()).is_ok() {
            return Err(refuse("the quarantine folder is not protected and still holds listed items"));
        }
        dir.harden()?;
        if !dir.trusted() {
            return Err(refuse("the quarantine folder cannot be protected on this drive"));
        }
    }
    open_root(drive)
}

fn drive_of(p: &Path) -> Option<char> {
    match p.components().next()? {
        std::path::Component::Prefix(pre) => match pre.kind() {
            std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) => Some(d as char),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn quarantine(p: &Path, stamp: u64, n: usize) -> bool {
    let (Some(drive), Some(name)) = (drive_of(p), p.file_name()) else { return false };
    let root = match open_for_new(drive) {
        Ok(r) => r,
        Err(e) => { eprintln!("{}: {e}", qroot(drive).display()); return false; }
    };
    let dir = qroot(drive).join(stamp.to_string());
    let leaf = format!("{n}_{}", name.to_string_lossy());
    let to = dir.join(&leaf);
    // made through the handle of the protected folder: it takes that folder's permissions
    let made = root.dir(stamp.to_string(), true).is_ok();
    // the row goes down before the move: a moved file with no row could never be restored. A row whose move failed is
    // dropped by the next purge or restore, its quarantined path does not exist.
    made && fs::OpenOptions::new().append(true).create(true).open(mpath(drive)).and_then(|mut f| writeln!(f, "{stamp}\t{}\t{}", p.display(), to.display()).and_then(|_| f.sync_all())).is_ok()
        && moving::move_into(p, &dir, std::ffi::OsStr::new(&leaf)).is_ok()
}

type Row = (u64, PathBuf, PathBuf); // (when, original path, quarantined path)

/// Rows whose quarantined path is not inside this drive's quarantine folder are dropped: purge deletes that path.
pub(super) fn parse(text: &str, drive: char) -> Vec<Row> {
    let root = qroot(drive);
    text.lines().filter_map(|l| {
        let mut s = l.splitn(3, '\t');
        Some((s.next()?.parse().ok()?, s.next()?.into(), s.next()?.into()))
    }).filter(|r: &Row| r.2.starts_with(&root) && !r.2.components().any(|c| c == std::path::Component::ParentDir)).collect()
}

/// None when a list exists but cannot be read: treating that as empty would let `save` erase it.
fn manifest(drive: char) -> Option<(PathBuf, Vec<Row>)> {
    let m = mpath(drive);
    match read_list(&m) {
        Ok(text) => {
            let rows = parse(&text, drive);
            // an unplugged or locked volume looks like "nothing left": saving then would forget what it holds (#2652)
            if !rows.is_empty() {
                if let Err(e) = fs::metadata(qroot(drive)) { eprintln!("{}: {e}", qroot(drive).display()); return None; }
            }
            Some((m, rows))
        }
        Err(e) => { eprintln!("{}: {e}", m.display()); None }
    }
}

pub(super) fn read_list(m: &Path) -> std::io::Result<String> {
    match fs::read_to_string(m) { Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()), r => r }
}

pub(super) fn save(m: &Path, rows: &[Row]) {
    let tmp = m.with_extension("tmp"); // a cut-off write must not lose the list
    let _ = fs::write(&tmp, rows.iter().map(|(t, a, b)| format!("{t}\t{}\t{}\n", a.display(), b.display())).collect::<String>()).and_then(|_| fs::rename(&tmp, m));
}

/// Deletes a folder or file for good, through handles (`crate::wipe`): a link on the way is refused, one inside is
/// removed as the link it is.
pub(super) fn remove(p: &Path) { let _ = crate::wipe::remove(p); }

/// `<stamp>\<name>` of a quarantined path: exactly two plain names below this drive's quarantine folder.
pub(super) fn place(quarantined: &Path, drive: char) -> Option<(&std::ffi::OsStr, &std::ffi::OsStr)> {
    use std::path::Component::Normal;
    let mut parts = quarantined.strip_prefix(qroot(drive)).ok()?.components();
    match (parts.next()?, parts.next()?, parts.next()) {
        (Normal(stamp), Normal(name), None) => Some((stamp, name)),
        _ => None,
    }
}

/// Deletes quarantined items older than 30 days (all of them with `all`). This is when the space really comes back.
/// Everything is deleted through the handle of the quarantine folder, so nothing outside it can go, whatever was
/// put in the place of a folder in it.
pub fn purge(drive: char, all: bool) {
    let Some((m, rows)) = manifest(drive) else { return };
    let root = open_root(drive);
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let (mut keep, mut freed) = (vec![], 0);
    for r in rows {
        if all || now().saturating_sub(r.0) > QUAR_DAYS * 86400 {
            let Some((stamp, name)) = place(&r.2, drive) else { keep.push(r); continue };
            let before = size_of(&r.2);
            // a row whose item is not there any more goes too; one that could not be deleted (in use, a link in the way) stays
            let gone = match &root {
                Ok(q) => q.dir(stamp, false).and_then(|d| d.remove_tree(name)).map_or_else(|e| missing(&e), |()| true),
                Err(e) => missing(e),
            };
            if gone { freed += before; continue; }
        }
        keep.push(r);
    }
    save(&m, &keep);
    if let Ok(q) = &root {
        for e in q.entries().unwrap_or_default().iter().filter(|e| e.is_dir() && !e.is_link()) { let _ = q.remove_empty_dir_if(&e.name, |_| true); } // only empty ones go
    }
    if freed > 0 { println!("{}", tf!("карантин очищен: освобождено {}", "quarantine emptied: {} freed", ja: "隔離を空にしました: {} を解放", pt: "quarentena esvaziada: {} liberados", zh: "隔离区已清空：释放了 {}", es: "cuarentena vaciada: {} liberados", de: "Quarantäne geleert: {} freigegeben", fr: "quarantaine vidée : {} libérés", tr: "karantina boşaltıldı: {} alan açıldı", tw: "隔離區已清空：已釋放 {}", uk: "карантин очищено: звільнено {}", human(freed))); }
}

/// Puts quarantined items back where they were. They are moved into the user's folders with administrator rights:
/// only out of a quarantine folder nobody else could put anything into, and only to the very place the row names
/// (`moving::move_into` refuses a destination that leads through a link).
pub fn restore(drive: char) {
    let Some((m, rows)) = manifest(drive) else { return };
    let safe = protected(drive);
    let there = |p: &Path| fs::symlink_metadata(p).is_ok();
    if !safe && rows.iter().any(|r| there(&r.2)) { eprintln!("{}: not an administrators' folder, nothing is moved out of it", qroot(drive).display()); }
    let mut keep = vec![];
    for r in rows {
        if !there(&r.2) { continue; }
        if there(&r.1) { println!("{}", tf!("не восстановлено (место занято): {}", "not restored (the place is taken): {}", ja: "復元できません (場所が使われています): {}", pt: "não restaurado (o local está ocupado): {}", zh: "未恢复（原位置已被占用）：{}", es: "no restaurado (el lugar está ocupado): {}", de: "nicht wiederhergestellt (der Ort ist belegt): {}", fr: "non restauré (l’emplacement est occupé) : {}", tr: "geri yüklenmedi (konum dolu): {}", tw: "未還原（原位置已有檔案）：{}", uk: "не відновлено (місце зайняте): {}", r.1.display())); keep.push(r); continue; }
        let moved = safe && place(&r.2, drive).is_some() && r.1.parent().zip(r.1.file_name()).is_some_and(|(d, name)| winrust_common::secure::user_create_dir_all(d).is_ok() && moving::move_into(&r.2, d, name).is_ok());
        println!("{} {}", if moved { t!("восстановлено", "restored", ja: "復元しました", pt: "restaurado", zh: "已恢复", es: "restaurado", de: "wiederhergestellt", fr: "restauré", tr: "geri yüklendi", tw: "已還原", uk: "відновлено") } else { t!("ОШИБКА", "FAILED", ja: "失敗", pt: "FALHOU", zh: "失败", es: "FALLÓ", de: "FEHLER", fr: "ÉCHEC", tr: "BAŞARISIZ", tw: "失敗", uk: "ПОМИЛКА") }, r.1.display());
        if !moved { keep.push(r); }
    }
    save(&m, &keep);
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarantined_item_is_one_name_in_one_stamp_folder() {
        let os = std::ffi::OsStr::new;
        assert_eq!(place(Path::new(r"C:\.rs-du-quarantine\17\1_a.exe"), 'c'), Some((os("17"), os("1_a.exe"))));
        for bad in [r"C:\.rs-du-quarantine\17", r"C:\.rs-du-quarantine\17\a\b", r"C:\.rs-du-quarantine\..\Windows\a", r"D:\.rs-du-quarantine\17\a", r"C:\Windows\17\a", r"C:\.rs-du-quarantine"] {
            assert_eq!(place(Path::new(bad), 'C'), None, "{bad}");
        }
        assert_eq!(drive_of(Path::new(r"d:\Users\me\a.iso")), Some('D'));
        assert_eq!(drive_of(Path::new(r"\\server\share\a.iso")), None);
        assert_eq!(drive_of(Path::new(r"a.iso")), None);
    }

    #[test]
    fn a_folder_any_user_could_have_made_is_no_quarantine() {
        // the temp folder stands in for a drive root: a folder made there by a normal user is not an administrators' one
        let parent = env::temp_dir().join(format!("rs-du-test-qroot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir_all(parent.join(QNAME)).unwrap();
        assert!(!machine_dir(&parent).trusted());
        fs::remove_dir_all(&parent).unwrap();
        assert!(!machine_dir(&parent).trusted(), "nor is one that is not there");
    }

    #[test]
    fn an_unavailable_drive_keeps_its_list() {
        let Some(drive) = ('A'..='Z').find(|d| fs::metadata(format!(r"{d}:\")).is_err()) else { return };
        let row = format!("1\tC:\\gone.txt\t{}\n", qroot(drive).join(r"1\0_gone.txt").display());
        fs::write(mpath(drive), &row).unwrap();
        restore(drive);
        purge(drive, true);
        assert_eq!(fs::read_to_string(mpath(drive)).unwrap(), row);
        fs::remove_file(mpath(drive)).unwrap();
    }
}
