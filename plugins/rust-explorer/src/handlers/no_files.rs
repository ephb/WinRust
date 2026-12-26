//! Folders whose rows are no files on disk.
use super::*;

thread_local! { static NO_FILES: std::cell::RefCell<(PathBuf, bool)> = const { std::cell::RefCell::new((PathBuf::new(), false)) }; }

/// The rows of `dir` are no files on disk: entries of an archive, things on a phone, the shares of a server. Nothing is
/// read by path for them (pictures, previews): the names come from the archive or the other side. Asked for every row,
/// so the answer for the folder shown is kept.
pub(crate) fn no_files_in(dir: &Path) -> bool {
    NO_FILES.with_borrow_mut(|(known, no_files)| {
        if known != dir {
            *no_files = zipx::split_zip(dir).is_some() || sh::is_portable(&dir.to_path_buf()) || unc_server(dir).is_some();
            *known = dir.to_path_buf();
        }
        *no_files
    })
}
