//! Self-update. SWITCHED OFF IN THIS BUILD: `i18n::install::UPDATES_ENABLED` is false, so no update task is registered
//! (one left by an older install is removed), nothing here contacts the network, and every `autoupdate` command that
//! would check, download or install, like every update check, answers `updates_disabled()` (`schedule::while_off`). The code stays compiled and tested for the day this fork signs its own
//! releases; switching it on again takes that constant, a key in `KEY` and release files at `BASE`.
//!
//! What it does when it is on: a scheduled task runs `WinRust.exe autoupdate watch` as SYSTEM every hour. It reads the
//! latest release's signed manifest (manifest.rs), downloads only the exes whose hash differs from the installed copy,
//! checks each against the manifest and swaps it in. The freshly swapped `WinRust.exe` is then started, as SYSTEM, with
//! `autoupdate apply`: it replaces the installed plugins with the ones it carries, adds companion exes a newer release
//! brought, registers the task again and rewrites the "Installed apps" entry. So an update runs new code with full
//! rights; whoever holds the signing key decides what runs.
//!
//! A running exe cannot be overwritten but can be renamed: the old one becomes `<name>.exe.old` (deleted on the next run)
//! and the new one is used from the program's next start (sign-in, reboot, or when rs-shell restarts it).
//!
//! Rules the code keeps to: downloads are staged only under `%ProgramFiles%\WinRust` (never a temp folder), every
//! download has a size limit, curl is started by full path without any config file, and nothing in a user's profile
//! is read, written or deleted from here.
use crate::*;
mod engine;
mod manifest;
mod schedule;
mod swap;
use engine::{ReleaseConfig, ReleaseTransport, apply_targets, check_release, combine_outcomes, available_version, needs_update, place_own};
use i18n::install::{ARP_KEY as ARP, UPDATES_ENABLED, autoupdate_enabled, home, self_exe, updates_disabled, version_file};
use manifest::{marker_outdated, sha256_hex, ver};

/// The ed25519 public key release manifests are checked against (hex, made by `winrust-sign keygen`); a second one
/// after a space is accepted as well, which is how a key gets replaced. This fork has none yet, and no key refuses
/// every manifest ("bad public key"). The upstream project's key, `update-key.pub`
/// in the repository root, is deliberately not used: nothing signed there is trusted by this build.
const KEY: &str = "";
// Self-update cannot be switched on without a key to check releases against.
const _: () = assert!(!UPDATES_ENABLED || !KEY.is_empty());
pub(crate) const BASE: &str = i18n::install::RELEASE_BASE;
/// Folders of one version check under `home()`: `check-<random>`.
const CHECK_DIR: &str = "check-";
const TASK: &str = "WinRust-update";
const UPDATER_LNK: &str = "WinRust Updater";

mod apply;
mod curl;
mod locks;
mod own_image;
mod settings;
mod release_targets;
mod stage2;
mod watch;

use apply::*;
use curl::*;
use locks::*;
use settings::*;
use release_targets::*;
use stage2::*;
use watch::*;

pub(crate) use apply::{autoupdate, autoupdate_apply};
pub(crate) use settings::{
    manual_check, probe_latest, set_autoupdate, set_notify_only, sync_updater_presence,
    tracked_version, updater_sync,
};
pub(crate) use release_targets::StaleCheck;
pub(crate) use schedule::{WhileOff, while_off};
pub(crate) use own_image::start as start_own_image;
pub(crate) use watch::{
    NEWER, autoupdate_watch, current, internet_online, look_for_update, NOTIFY_SUPPRESSED,
};
