# Publishes a GitHub release of this fork with a fresh WinRust.exe, built from exactly the commit that gets the tag.
#   release.ps1 v0.2.0 [-Notes "text"]
#
# NOT IN USE YET. Self-update is switched off in this build (UPDATES_ENABLED in common/src/install/updates.rs) and the
# fork has no signing key; releases are meant to come from CI, with the manifest signed in a separate protected step.
# This script is the by-hand form of the same steps, kept so that the order is written down and checked:
#   1. The version in Cargo.toml is already the one asked for (the bump is an ordinary reviewed commit).
#   2. The working tree is clean and the commit is on GitHub: what is built is what the tag names, nothing else.
#      Clean includes the files git ignores: target\ and payload\ are ignored, and cargo reuses what it finds there.
#      So the script runs only in a tree without any ignored or untracked file (a fresh clone or worktree) and
#      without environment variables that change how cargo or rustc build.
#      Not checked, and to be ruled out by where this runs: the user's own cargo configuration (%CARGO_HOME%\config.toml,
#      one in a folder above the checkout) and the installed toolchain. A release machine should hold nothing else.
#   3. Everything is built with --locked.
#   4. manifest.txt gets an `expires` line (the updater refuses a manifest without one, see src/update/manifest.rs)
#      and is signed with winrust-sign. Without a key the release stops before anything is tagged.
#   5. The tag is pushed and the release created in ephb/WinRust.
param([Parameter(Mandatory)][string]$Version, [string]$Notes, [int]$ValidDays = 60)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root
if ($Version -notmatch '^v\d+\.\d+\.\d+$') { throw 'version must look like v0.2.0' }
if ($ValidDays -lt 1 -or $ValidDays -gt 90) { throw 'ValidDays must be 1..90: the updater refuses a manifest that is valid for longer' }
if ((git remote get-url origin) -notmatch 'github\.com[/:]ephb/WinRust(\.git)?$') { throw 'origin is not ephb/WinRust' }
function Clean { -not (git status --porcelain) }
if (-not (Clean)) { throw 'the working tree has changes: commit them (through a pull request) before a release' }
# `git status` alone does not list ignored files, and the whole build cache is ignored (.gitignore: target/, payload exes).
# An object file or exe left there that cargo takes for up to date would be hashed into the manifest and signed.
$left = @(git status --porcelain --ignored)
if ($LASTEXITCODE) { throw 'git status failed' }
if ($left) { throw "the tree holds ignored or untracked files (target\, payload\, ...): release from a fresh clone. First: $($left[0])" }
foreach ($d in 'target', 'payload', 'plugins\rust-search\target') {
    # an empty folder is invisible to git; a link in its place would send the build output somewhere else
    if (Test-Path -LiteralPath "$root\$d") { throw "$d already exists: release from a fresh clone" }
}
$set = @(Get-ChildItem Env: | Where-Object { $_.Name -match '^(RUSTFLAGS|RUSTDOCFLAGS|RUSTC|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|RUSTC_BOOTSTRAP|RUSTUP_TOOLCHAIN|CARGO_ENCODED_RUSTFLAGS|CARGO_INCREMENTAL|CARGO_(BUILD|PROFILE|TARGET|UNSTABLE)_.*)$' } | ForEach-Object Name)
if ($set) { throw "unset these build overrides before a release: $($set -join ', ')" }
# the installer shows its own version (CARGO_PKG_VERSION) and compares it with the latest release
if ((Get-Content "$root\Cargo.toml" -Raw) -notmatch "(?m)^version = `"$([regex]::Escape($Version.TrimStart('v')))`"") {
    throw "Cargo.toml does not say version $($Version.TrimStart('v')): change it in a commit first"
}
$head = git rev-parse HEAD
$branch = git branch --show-current
if (-not $branch) { throw 'not on a branch' }
# only the branch that changes through reviewed pull requests: a work branch is whatever its last push made it
if ($branch -ne 'hardened') { throw "releases are cut from hardened, not from $branch" }
$remote = "$(git ls-remote origin "refs/heads/$branch")".Split("`t")[0]
if ($remote -ne $head) { throw "$branch on GitHub is not this commit: push or pull first" }
if (git tag --list $Version) { throw "tag $Version already exists" }

& "$PSScriptRoot\build-all.ps1"
cargo build --release --locked -p winrust-sign; if ($LASTEXITCODE) { throw 'winrust-sign build failed' }
# a build that changed a tracked file (Cargo.lock, generated sources) did not build the commit
if (-not (Clean) -or (git rev-parse HEAD) -ne $head) { throw 'the build changed the working tree: nothing was released' }

# staged inside target\ (git-ignored), not in %TEMP%
$dir = Join-Path $root "target\release-stage\$Version"
if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
New-Item -ItemType Directory $dir -Force | Out-Null
$exe = Join-Path $dir 'WinRust.exe'
Copy-Item "$root\target\release\plugin-launcher.exe" $exe -Force
$sha = { param($p) (Get-FileHash $p -Algorithm SHA256).Hash.ToLower() }
$expires = [DateTimeOffset]::UtcNow.AddDays($ValidDays).ToUnixTimeSeconds()
# manifest names are the payload.txt names; the asset gets dots for spaces (GitHub would rename it that way anyway)
# only WinRust.exe is attached (the plugins ride inside it); the manifest lists it alone, which the updater accepts
$lines = @('winrust-manifest 1', "version $Version", "expires $expires", "$(& $sha $exe) WinRust.exe")
$manifest = Join-Path $dir 'manifest.txt'
[IO.File]::WriteAllText($manifest, ($lines -join "`n") + "`n", (New-Object Text.UTF8Encoding $false))
& "$root\target\release\winrust-sign.exe" sign $manifest (Join-Path $dir 'manifest.sig')
if ($LASTEXITCODE) { throw 'signing failed: no key (see tools/winrust-sign), nothing was tagged or uploaded' }
$assets = @(Get-ChildItem $dir | ForEach-Object FullName)

git tag $Version $head
git push origin $Version
if ($LASTEXITCODE) { throw "could not push the tag $Version" }
if ($Notes) {
    # through a file: Windows PowerShell mangles double quotes inside a multi-line argument to a native exe
    $nf = Join-Path $dir 'notes.md'
    [IO.File]::WriteAllText($nf, $Notes, (New-Object Text.UTF8Encoding $false))
    gh release create $Version @assets --repo ephb/WinRust --title "WinRust $Version" --notes-file $nf
}
else { gh release create $Version @assets --repo ephb/WinRust --title "WinRust $Version" --generate-notes }
if ($LASTEXITCODE) { throw "gh release create failed (the tag $Version is already pushed: rerun only this step)" }
Write-Host "released $Version from $head; the manifest is valid until $([DateTimeOffset]::FromUnixTimeSeconds($expires).ToString('u')): sign and upload it again before then"
