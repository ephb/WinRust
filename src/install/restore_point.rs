//! The restore point an install run makes before it changes anything.
use crate::*;

const SR_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore";
const SR_POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore";

/// The whole script: a constant, nothing is formatted into it. A failure answers with two lines, what kind it is
/// (PowerShell's own id for the error, the same in every language) and the first line of its text.
const SCRIPT: &str = "try { Checkpoint-Computer -Description 'Plugin Launcher' -RestorePointType MODIFY_SETTINGS -ErrorAction Stop } catch { [Console]::Out.WriteLine($_.FullyQualifiedErrorId); [Console]::Out.WriteLine(($_.Exception.Message -split '\\r?\\n')[0]); exit 1 }";

/// What the installer says, once per run, where a restore point cannot be made because the machine has none.
const OFF: &str = "restore point: System Restore is turned off on this PC, none was made";

fn make() -> Result<(), String> {
    let mut ps = winrust_common::launch::powershell_command(SCRIPT).ok_or("powershell: not in the Windows folder")?;
    let o = ps.output().map_err(|e| format!("powershell: {e}"))?;
    if o.status.success() {
        return Ok(());
    }
    match super::checks::restore_point_failure(&String::from_utf8_lossy(&o.stdout)) {
        None => {
            log(OFF);
            Ok(())
        }
        Some(e) => Err(e),
    }
}

// shortcut: Windows makes at most one restore point per 24 h and it needs System Protection on; failures are ignored.
pub(crate) fn checkpoint() -> Result<(), String> {
    // Switched off (by the user or by policy) is the machine's normal state, not a failure of this install: one line
    // in the log, and no PowerShell is started for it.
    if super::checks::system_restore_off(i18n::reg::get_dword(SR_KEY, "RPSessionInterval"), i18n::reg::get_dword(SR_POLICY, "DisableSR")) {
        log(OFF);
        return Ok(());
    }
    // a stuck System Restore must not hold the whole install (#331); powershell is left to finish on its own
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(make()));
    rx.recv_timeout(std::time::Duration::from_secs(120)).unwrap_or_else(|_| Err("Checkpoint-Computer: > 120 s".into()))
}
