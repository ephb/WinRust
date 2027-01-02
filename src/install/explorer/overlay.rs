//! The overlay's shortcut and its fallback start.
use super::*;

fn rx_lnk() -> PathBuf {
    program_data().join(r"plugin-launcher\rs-overlay.lnk")
}

/// Writes the shortcut. It lives in `%ProgramData%\plugin-launcher`, which is made an administrators' folder first
/// (`log_dir`): it is opened later, and nobody else may have put another one in its place.
pub(super) fn write_overlay_link(overlay: &Path) -> Result<(), String> {
    let lnk = rx_lnk();
    if log_dir().is_none() {
        return Err(lnk.display().to_string());
    }
    shortcut(&lnk, overlay, "--overlay")
}

/// The fallback start of the overlay, through its shortcut: with the desktop user's token or not at all
/// (`launch::program`). The installer does not spawn explorer.exe itself: with Explorer replaced there is no shell
/// instance to take the request over, and the new one would open the shortcut with the installer's rights.
pub(super) fn start_overlay_link() {
    let lnk = rx_lnk();
    if log_dir().is_some() && lnk.is_file() {
        let _ = winrust_common::launch::program(&lnk.to_string_lossy());
    }
}

/// Takes the shortcut away at uninstall. Like every other use of that folder only after it is an administrators' own
/// (`log_dir`), and through the folder's handle: by plain path a folder some user made first, and turned into a link,
/// would have the installer delete a file somewhere else.
pub(super) fn remove_overlay_link() {
    let Some(dir) = log_dir() else { return };
    let _ = winrust_common::secure::Dir::open_trusted(&dir).and_then(|d| d.remove_file("rs-overlay.lnk"));
}