# Code signing, updates and network use

This is the policy of the fork [ephb/WinRust](https://github.com/ephb/WinRust). It is not affiliated with the upstream WinRust project and nothing here speaks for it.

## Status

- **No binaries are published.** The fork is built from source by the person who runs it (see [README](README.md#build)). There is no release to download and nothing to verify a download against.
- **Not code-signed.** A self-built `WinRust.exe` carries no Authenticode signature, so Windows SmartScreen may warn about it. Signing in CI with the fork owner's own identity is planned; until then no signed build exists, and a file that claims to be a signed build of this fork is not from here.
- **No CI at present.** GitHub Actions is switched off for this repository, so no build, test or artifact comes from it. The workflow files under `.github/` are kept for when the owner turns it on.
- **Self-update is switched off** (`UPDATES_ENABLED = false` in `common/src/install/updates.rs`). The installer registers no update task and removes the `WinRust-update` task of an older install; no program asks any server for a newer version.

## Who can change the code

| Role | Who |
|---|---|
| Owner, the only account with write access | [ephb](https://github.com/ephb) |
| How changes land | pull requests that the owner reviews and merges. `hardened` is the reviewed branch; it started at the audited upstream commit `b9cbbdd7` |
| Where the fixes are now | on the `integration` branch and in open pull requests. Until they are merged, `hardened` is still `b9cbbdd7` without any fix (see the [README](README.md#about-this-fork) for how to check) |

Upstream changes are not merged automatically. Moving the fork forward means reviewing the difference between two pinned upstream commits.

## The update mechanism that is switched off

The code is kept (`src/update/`) so that it can be used once the fork signs its own releases. What it does, stated plainly, because the upstream description understates it:

- It runs from a scheduled task as **SYSTEM, every hour** (not "at boot and daily"), and each run contacts the release server.
- It downloads `manifest.txt` and `manifest.sig`, checks an ed25519 signature against a public key compiled into the installer, downloads the exes whose SHA-256 differs, and swaps them in.
- It then **runs the freshly downloaded `WinRust.exe` as SYSTEM**. That program replaces the installed components with the ones it carries, may add companion programs that were not installed before, registers the task again and rewrites the "Installed apps" entry. Whoever holds the signing key therefore decides what runs with full rights on every machine that updates.
- The same hourly run also starts `rs-du.exe --purge-old`, which deletes quarantined files older than 30 days.

Before it is switched on again, all of this has to be true:

1. The fork has its own key pair. The upstream key (`update-key.pub`) is not used by this build: the updater's key is empty, and an empty key refuses every manifest.
2. The private key is not a file beside a checkout that builds other people's code. `winrust-sign` takes it from a CI secret (`WINRUST_SIGNING_KEY_HEX`), and it signs only release manifests and the mod list, nothing else it is handed.
3. Releases are built in CI from the tagged commit with `--locked`, and the manifest is signed in a separate, protected step.
4. Every manifest carries an `expires` line. The updater refuses a manifest without one, an expired one, and one valid for more than 90 days, so an old release cannot be served again for ever; manifests are signed anew before they run out.
5. The update popup is shown by a program that runs with the user's normal rights. This build no longer starts it with the user's administrator token, so until such a program exists the popup of a SYSTEM-run check does not appear.

A second public key can be listed beside the current one, which is how a key is replaced without cutting off installed copies.

## Network use

WinRust has no telemetry, analytics or accounts. The table lists the network use found in the audited source; it is a description of that source, not a guarantee about every code path.

| When | Where | What for |
|---|---|---|
| Never in this build: update checks (installer window, Settings, bar, scheduled task) | (upstream: GitHub releases, hourly) | disabled, see above |
| Windows reports that there is no internet, while the WinRust bar runs | TCP connection to `1.1.1.1` or `8.8.8.8`, port 443, no data sent | to check the network icon against reality |
| Never in this build: the mod store and the app store | (upstream: `raw.githubusercontent.com`, GitHub, and the download address in an app's manifest) | disabled until the catalogs are signed |
| A mod that you installed asks for data | only the hosts named in the mod's `net:` permission | whatever the mod does |
| You set an upload address for screenshots | that address only | to upload your screenshot. Nothing is sent without it |
| You add a wallpaper by its web address in Settings (Wallpapers) | the address you gave, and the picture a web page at that address names (for `images.unsplash.com` and `images.pexels.com` the full-size original) | to download that picture |
| Only if you install the optional `view-bar-spotify` widget (not installed by default in this fork), its video backdrop is on and Spotify is playing | `itunes.apple.com` (the search sends the track title, the artist and your country code), then a preview video from an `apple.com` host | to show a video for the track |
| You turn on the weekly `winget upgrade` | the sources configured in winget | to update your apps |
| You click a link (releases page, help, a web search row) | that address, in your browser | to open the page |

As with any web request, the servers above see your IP address. Their own privacy policies apply.

Community `.txt` mods run arbitrary commands and can use the network in any way. Read a mod before you install it.

## System changes and removal

What each component changes in Windows is listed in the [README](README.md#what-gets-installed). Components can be removed in the installer or with `WinRust.exe uninstall <name>`. The exception is **purge**, which removes bundled Windows apps and cannot be undone.
