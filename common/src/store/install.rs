//! Store project downloads, SHA-256 verification, zip extraction, and local install/removal.
use super::{IndexEntry, Manifest, extract_zip, fetch_deny_list, gate, is_blocked, pin_matches};
use std::path::{Path, PathBuf};

/// True when `project` is safe to use as a folder name under `%LOCALAPPDATA%\WinRust\store`:
/// ASCII letters, digits, space, `.`, `_` and `-` only, not empty. Windows drops a dot at the end (`...` would be the store
/// folder itself, `App.` another app's) and takes `NUL` for a device: no such names.
pub fn safe_project_name(project: &str) -> bool {
    let n = project.trim();
    !n.is_empty()
        && !n.ends_with('.')
        && !crate::files::is_device_name(n.split('.').next().unwrap_or(n).trim_end())
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
}

/// Per-user install folder for an approved project (never under Program Files).
/// Returns `None` for a name that is not safe to use as a folder name, and when the profile's folder is not known:
/// never a folder relative to wherever the program was started.
pub fn install_dir(project: &str) -> Option<std::path::PathBuf> {
    if !safe_project_name(project) {
        return None;
    }
    let base = crate::launch::local_app_data_dir().filter(|p| p.is_absolute())?;
    Some(base.join("WinRust").join("store").join(project.trim()))
}

/// True if a project is installed per user.
pub fn is_installed(project: &str) -> bool {
    install_dir(project).is_some_and(|d| d.join("winrust.toml").is_file())
}

/// Remove a project installed per user. Returns Ok even if the folder is already gone.
pub fn remove_project(project: &str) -> Result<(), String> {
    let Some(d) = install_dir(project) else {
        return Err("unsafe project name".into());
    };
    gate::not_elevated()?;
    if d.exists() {
        std::fs::remove_dir_all(&d).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The file name a download URL writes to when it is not a zip: the last path segment,
/// with any directory part stripped, falling back to `app.bin`.
pub fn download_file_name(url: &str) -> String {
    let last = url.rsplit('/').next().unwrap_or("");
    std::path::Path::new(last)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
        .unwrap_or("app.bin")
        .to_string()
}

/// Fetch the raw manifest text from a repository at a pinned commit. None on failure, for anything but `owner/name`
/// and a full commit id (both become part of the address), and while the stores are disabled.
pub fn fetch_manifest_text(repo: &str, commit: &str) -> Option<String> {
    if gate::check().is_err() || !super::valid_repo(repo) || !super::valid_commit(commit) {
        return None;
    }
    let url = format!("https://raw.githubusercontent.com/{repo}/{commit}/winrust.toml");
    let text = crate::mods::fetch(&url)?;
    let m = Manifest::parse(&text).ok()?;
    m.validate().ok()?;
    Some(text)
}

/// Fetch and validate a project's manifest from its repository at a pinned commit.
/// Returns None on network failure or invalid manifest.
pub fn fetch_manifest(repo: &str, commit: &str) -> Option<Manifest> {
    let m = fetch_manifest_text(repo, commit).and_then(|t| Manifest::parse(&t).ok())?;
    m.validate().ok()?;
    Some(m)
}

/// URL of an author's projects page (GitHub profile).
pub fn author_url(author: &str) -> String {
    format!("https://github.com/{author}")
}

/// Lower-case hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|x| format!("{x:02x}")).collect()
}

/// Lower-case hex SHA-256 of everything `r` gives, read in pieces so that a large file never sits in memory. `go_on` gets
/// the bytes read so far after each piece; None when it said stop.
pub fn sha256_read(r: &mut impl std::io::Read, mut go_on: impl FnMut(u64) -> bool) -> std::io::Result<Option<String>> {
    use sha2::{Digest, Sha256};
    let (mut sha, mut buf, mut read) = (Sha256::new(), vec![0u8; 1 << 20], 0u64);
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 { break; }
        sha.update(&buf[..n]);
        read += n as u64;
        if !go_on(read) { return Ok(None); }
    }
    Ok(Some(sha.finalize().iter().map(|x| format!("{x:02x}")).collect()))
}

/// Download the bytes of an https URL (curl; `net::MAX_DOWNLOAD` at most). None on failure and while the stores are
/// disabled.
pub fn download(url: &str) -> Option<Vec<u8>> {
    gate::check().ok()?;
    crate::mods::fetch_bytes(url)
}

/// What `prepare_project` found out about an approved project, for the user to read before anything is downloaded:
/// the manifest its repository holds at the pinned commit.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub manifest: Manifest,
    text: String,
}

/// First half of an install, nothing is written yet: the index entry must pin a repository, a full commit and a
/// checksum, the manifest at that commit must match the pin, and the pair must not be on the deny list.
pub fn prepare_project(entry: &IndexEntry) -> Result<Prepared, String> {
    gate::check()?;
    if !entry.pinned() {
        return Err("the index entry does not pin a repository, a full commit and a checksum".into());
    }
    let text = fetch_manifest_text(&entry.repo, &entry.commit).ok_or_else(|| "could not fetch manifest".to_string())?;
    let manifest = Manifest::parse(&text)?;
    manifest.validate()?;
    if !pin_matches(&manifest, entry, &entry.commit) {
        return Err("manifest does not match the pinned index entry".into());
    }
    let deny = fetch_deny_list(crate::mods::DENY_LIST).ok_or_else(|| "could not fetch the deny list".to_string())?;
    if is_blocked(&deny, &entry.commit, &manifest.sha256) {
        return Err("project is on the deny list".into());
    }
    Ok(Prepared { manifest, text })
}

/// Second half, after the user agreed to what `prepare_project` showed: download, verify the SHA-256, unpack beside
/// the store folder and put the whole folder in place. Returns the install dir. Per user and never elevated.
pub fn install_prepared(entry: &IndexEntry, prepared: &Prepared) -> Result<std::path::PathBuf, String> {
    gate::check()?;
    gate::not_elevated()?;
    let manifest = &prepared.manifest;
    if !entry.pinned() || !pin_matches(manifest, entry, &entry.commit) {
        return Err("manifest does not match the pinned index entry".into());
    }
    let dir = install_dir(&entry.name).ok_or_else(|| "unsafe project name".to_string())?;
    let bytes = download(&manifest.download).ok_or_else(|| "download failed".to_string())?;
    if !sha256_hex(&bytes).eq_ignore_ascii_case(&manifest.sha256) {
        return Err("download hash does not match the manifest".into());
    }
    let stage = beside(&dir, "new")?;
    let ready = unpack(entry, prepared, &bytes, &stage).and_then(|_| replace_dir(&stage, &dir));
    let _ = std::fs::remove_dir_all(&stage);
    ready.map(|_| dir)
}

/// An empty place for `dir`'s next or previous version: `store-new\\<name>`, next to the store folder and on its drive.
fn beside(dir: &Path, what: &str) -> Result<PathBuf, String> {
    let (Some(store), Some(name)) = (dir.parent(), dir.file_name()) else { return Err("bad folder".into()) };
    let p = store.with_file_name(format!("store-{what}")).join(name);
    if p.exists() {
        std::fs::remove_dir_all(&p).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(p.parent().unwrap_or(&p)).map_err(|e| e.to_string())?;
    Ok(p)
}

/// Puts the complete `new` folder where `dir` is. Until that worked the installed version stays.
fn replace_dir(new: &Path, dir: &Path) -> Result<(), String> {
    let err = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(dir.parent().unwrap_or(dir)).map_err(err)?;
    let old = beside(dir, "old")?;
    let had = dir.exists();
    if had {
        std::fs::rename(dir, &old).map_err(err)?;
    }
    if let Err(e) = std::fs::rename(new, dir) {
        if had {
            let _ = std::fs::rename(&old, dir);
        }
        return Err(err(e));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// The download into `dir`: an archive unpacked within the store's limits, anything else under the file name the
/// index pinned. Then the manifest that was shown and checked (not fetched a second time), as the "installed" mark.
fn unpack(entry: &IndexEntry, prepared: &Prepared, bytes: &[u8], dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if bytes.starts_with(b"PK") {
        extract_zip(bytes, dir)?;
    } else {
        let fname = download_file_name(&prepared.manifest.download);
        if fname != entry.file || !super::valid_file_name(&fname) || fname.eq_ignore_ascii_case("winrust.toml") {
            return Err("the download has no usable file name".into());
        }
        std::fs::write(dir.join(fname), bytes).map_err(|e| e.to_string())?;
    }
    std::fs::write(dir.join("winrust.toml"), &prepared.text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_read_in_pieces_has_the_checksum_of_the_whole() {
        assert_eq!(sha256_read(&mut &b"abc"[..], |_| true).unwrap().unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_read(&mut &b""[..], |_| true).unwrap().unwrap(), sha256_hex(b""));
        let big: Vec<u8> = (0..(2 << 20) + 7).map(|i| (i % 251) as u8).collect();
        let mut seen = vec![];
        assert_eq!(sha256_read(&mut &big[..], |n| { seen.push(n); true }).unwrap().unwrap(), sha256_hex(&big));
        assert_eq!(seen, [1 << 20, 2 << 20, (2 << 20) + 7]);
    }

    #[test]
    fn the_installed_version_stays_until_the_new_one_is_whole() {
        let root = std::env::temp_dir().join(format!("winrust-replace-{}", std::process::id()));
        let dir = root.join("store").join("App");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("v"), "1").unwrap();
        let version = || std::fs::read_to_string(dir.join("v")).unwrap();
        let new = beside(&dir, "new").unwrap();
        assert!(replace_dir(&new, &dir).is_err(), "nothing was unpacked");
        assert_eq!(version(), "1");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("v"), "2").unwrap();
        replace_dir(&new, &dir).unwrap();
        assert_eq!(version(), "2");
        assert!(!new.exists() && !root.join("store-old").join("App").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_checksum_stops_when_asked() {
        let mut calls = 0;
        assert_eq!(sha256_read(&mut std::io::repeat(0), |_| { calls += 1; calls < 3 }).unwrap(), None);
        assert_eq!(calls, 3);
    }
}
