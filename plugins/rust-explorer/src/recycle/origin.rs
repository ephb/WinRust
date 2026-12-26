//! Where an item of the bin may be put back.
use std::path::Path;

/// Whether `orig`, the place an `$I` file names, is one an item can have been deleted from: a full path without `..`
/// on the drive its `$R` data is on. The bin of a drive someone else prepared could name any place.
pub(super) fn restorable(orig: &Path, data: &Path) -> bool {
    use std::path::Component;
    let drive = |p: &Path| match p.components().next() { Some(Component::Prefix(d)) => Some(d.as_os_str().to_ascii_lowercase()), _ => None };
    orig.is_absolute() && drive(orig).is_some() && drive(orig) == drive(data) && orig.components().all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
}

#[cfg(test)]
#[test]
fn an_item_is_only_put_back_on_its_own_drive_by_a_full_path() {
    let data = Path::new(r"D:\$Recycle.Bin\S-1-5-21-1\$RABC.txt");
    assert!(restorable(Path::new(r"D:\docs\a.txt"), data) && restorable(Path::new(r"d:\a.txt"), data));
    for bad in [r"C:\Users\v\Startup\a.lnk", r"docs\a.txt", r"D:a.txt", r"\a.txt", r"D:\docs\..\..\a.txt", r"\\server\share\a.txt"] {
        assert!(!restorable(Path::new(bad), data), "{bad}");
    }
}
