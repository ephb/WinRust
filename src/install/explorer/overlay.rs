//! The overlay's shortcut and its fallback start.
use super::*;

pub(crate) fn rx_lnk() -> PathBuf {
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