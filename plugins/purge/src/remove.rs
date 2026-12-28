//! Removing one app: the two PowerShell scripts, and what their answer means.
//!
//! An installed app. `Remove-AppxPackage -AllUsers` works on the parent package: for an app that came as a bundle
//! (nearly every bundled Store app) that is the bundle, and naming the main package, which is what a plain
//! `Get-AppxPackage -AllUsers` lists, is refused. So the script goes from the most to the least sweeping way and
//! stops as soon as no account has the app installed any more:
//!
//! 1. the bundle(s) of that name, for all users;
//! 2. the package itself, for all users (an app that is not a bundle);
//! 3. the package for each account that still has it, by the account's SID;
//! 4. the package for the account this program runs as.
//!
//! Whether it worked is read from the package list afterwards, not from which of the steps complained. The first
//! error PowerShell gave is kept and reported when the app is still there.
//!
//! A provisioned app (what a new account would get) is removed with `Remove-AppxProvisionedPackage`; when that
//! fails but the package is not provisioned any more (removing the bundle for all users can take it along), it
//! counts as removed.
//!
//! The scripts are constants. The package reaches them in variables of the child, never as script text.
use crate::tools::ps_output;

/// The variables the scripts read: the package's full name, and for an installed app its name.
pub(crate) const VAR_PACKAGE: &str = "WINRUST_PACKAGE";
pub(crate) const VAR_NAME: &str = "WINRUST_NAME";

/// The last line is `ok`, or `fail|<accounts that still have it>|<first error>`.
pub(crate) const REMOVE_APPX: &str = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $full=$env:WINRUST_PACKAGE; $name=$env:WINRUST_NAME; $script:first=$null;
function Note($e) { if (-not $script:first) { $script:first=[string]$e.Exception.Message } }
function Left { @(Get-AppxPackage -AllUsers -Name $name | Where-Object { $_.PackageFullName -eq $full } | ForEach-Object { $_.PackageUserInformation } | Where-Object { [string]$_.InstallState -eq 'Installed' }) }
try { $bundles=@(Get-AppxPackage -AllUsers -PackageTypeFilter Bundle -Name $name) } catch { $bundles=@() }
foreach ($b in $bundles) { try { Remove-AppxPackage -Package $b.PackageFullName -AllUsers } catch { Note $_ } }
try { $left=@(Left) } catch { Note $_; $left=@(1) }
if ($left.Count) { try { Remove-AppxPackage -Package $full -AllUsers } catch { Note $_ }; try { $left=@(Left) } catch { Note $_ } }
if ($left.Count) { foreach ($u in $left) { $sid=[string]$u.UserSecurityId.Sid; if ($sid) { try { Remove-AppxPackage -Package $full -User $sid } catch { Note $_ } } }; try { $left=@(Left) } catch { Note $_ } }
if ($left.Count) { try { Remove-AppxPackage -Package $full } catch { Note $_ }; try { $left=@(Left) } catch { Note $_ } }
if ($left.Count) { "fail|$($left.Count)|$script:first" } else { "ok" }"#;

/// The last line is `ok`, or `fail|0|<error>`.
pub(crate) const REMOVE_PROV: &str = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $pkg=$env:WINRUST_PACKAGE;
try { $null=Remove-AppxProvisionedPackage -Online -PackageName $pkg; "ok" } catch { $e=[string]$_.Exception.Message; $still=$true; try { $still=[bool]@(Get-AppxProvisionedPackage -Online | Where-Object { $_.PackageName -eq $pkg }).Count } catch { }; if ($still) { "fail|0|$e" } else { "ok" } }"#;

/// At most this much of an error is shown: one line of a console.
const MAX_REASON: usize = 160;

/// `text` as one short line: the first line that says anything, blanks collapsed, cut at `MAX_REASON` characters.
pub(crate) fn one_line(text: &str) -> String {
    let line = text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).find(|l| !l.is_empty()).unwrap_or_default();
    if line.chars().count() <= MAX_REASON {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_REASON - 3).collect();
    cut.push_str("...");
    cut
}

/// What a removal script answered. `started` is false when PowerShell itself failed; `stdout` and `stderr` are what
/// it wrote. Ok only for a last line `ok`; otherwise the reason, one line, never empty.
pub(crate) fn outcome(started: bool, stdout: &str, stderr: &str) -> Result<(), String> {
    let last = stdout.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
    if started && last == "ok" {
        return Ok(());
    }
    let reason = match last.strip_prefix("fail|").and_then(|rest| rest.split_once('|')) {
        Some((_, why)) => one_line(why),
        // the script did not get to its answer: a parse error, a missing module, a killed process
        None => one_line(stderr),
    };
    Err(if reason.is_empty() { "PowerShell gave no reason".into() } else { reason })
}

fn run(script: &'static str, vars: &[(&str, &str)]) -> Result<(), String> {
    let out = ps_output(script, vars).map_err(|e| one_line(&e))?;
    outcome(out.status.success(), &String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr))
}

/// Removes the installed app `full` (its package full name; `name` is the package name) for every account.
pub(crate) fn appx(full: &str, name: &str) -> Result<(), String> {
    run(REMOVE_APPX, &[(VAR_PACKAGE, full), (VAR_NAME, name)])
}

/// Removes the provisioned package `pkg`.
pub(crate) fn provisioned(pkg: &str) -> Result<(), String> {
    run(REMOVE_PROV, &[(VAR_PACKAGE, pkg), (VAR_NAME, "")])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ps_with;

    #[test]
    fn the_answer_of_a_script_is_its_last_line() {
        assert_eq!(outcome(true, "ok\r\n", ""), Ok(()));
        assert_eq!(outcome(true, "noise\r\nok\r\n\r\n", "a warning"), Ok(()));
        assert_eq!(outcome(true, "fail|2|Removal failed. Please contact your software vendor.\r\n", ""), Err("Removal failed. Please contact your software vendor.".into()));
        // the error text may hold the separator, and more than one line: the first line is kept
        assert_eq!(outcome(true, "fail|1|a|b\r\n", ""), Err("a|b".into()));
        assert_eq!(outcome(true, "fail|1|\r\n", ""), Err("PowerShell gave no reason".into()));
        // no answer at all: what PowerShell wrote as its error
        assert_eq!(outcome(false, "", "\r\nGet-AppxPackage : Access is denied.\r\nAt line:1 char:1\r\n"), Err("Get-AppxPackage : Access is denied.".into()));
        assert_eq!(outcome(false, "", ""), Err("PowerShell gave no reason".into()));
        assert!(outcome(false, "ok\r\n", "").is_err(), "a failed child is not believed");
        assert!(outcome(true, "okay\r\n", "").is_err());
    }

    #[test]
    fn a_reason_is_one_short_line() {
        assert_eq!(one_line("  first   line \r\n second"), "first line");
        assert_eq!(one_line("\r\n\r\n"), "");
        let long = one_line(&"é".repeat(500));
        assert_eq!(long.chars().count(), MAX_REASON);
        assert!(long.ends_with("..."));
    }

    #[test]
    fn removal_takes_the_package_from_variables() {
        for script in [REMOVE_APPX, REMOVE_PROV] {
            assert!(script.contains(&format!("$env:{VAR_PACKAGE}")), "{script}");
            // nothing is formatted into a script: no placeholder of `format!`, and every variable it reads is ours
            assert!(!script.contains("{}") && !script.contains("{0}"), "{script}");
            for var in script.split("$env:").skip(1).map(|rest| rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap()) {
                assert!([VAR_PACKAGE, VAR_NAME].contains(&var), "{var}");
            }
        }
        assert!(REMOVE_APPX.contains(&format!("$env:{VAR_NAME}")));
        // the bundle first, for all users; then by account
        let at = |what: &str| REMOVE_APPX.find(what).unwrap_or_else(|| panic!("{what}"));
        assert!(at("-PackageTypeFilter Bundle") < at("Remove-AppxPackage -Package $full -AllUsers"));
        assert!(at("Remove-AppxPackage -Package $full -AllUsers") < at("Remove-AppxPackage -Package $full -User $sid"));
    }

    #[test]
    fn the_scripts_parse_and_a_variable_arrives_whole() {
        // read only: both scripts are valid PowerShell (parsed, not run)
        for script in [REMOVE_APPX, REMOVE_PROV] {
            let (ok, out) = ps_with("$e=$null; $null=[Management.Automation.Language.Parser]::ParseInput($env:WINRUST_T, [ref]$null, [ref]$e); $e.Count", &[("WINRUST_T", script)]);
            assert!(ok && out.trim() == "0", "{out}");
        }
        // the variable arrives whole, whatever is in it, and modules come from PowerShell's own folder
        let nasty = "a'b\u{2019}; exit 7; $(exit 7)";
        let (ok, out) = ps_with("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $env:WINRUST_PACKAGE; $env:PSModulePath", &[(VAR_PACKAGE, nasty)]);
        assert!(ok, "{out}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], nasty);
        assert!(lines[1].to_ascii_lowercase().ends_with(r"\system32\windowspowershell\v1.0\modules"), "{out}");
    }
}
