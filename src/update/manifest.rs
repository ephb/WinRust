//! The signed update manifest. A release carries `manifest.txt` and `manifest.sig` (hex ed25519 signature of the exact bytes
//! of manifest.txt, made with the owner's private key by `winrust-sign`). The installer holds only the public key, so a
//! swapped release asset fails the signature and nothing is installed. Also a test target (no crate:: imports here).
//!
//!   winrust-manifest 1
//!   version v0.5.4
//!   expires 1767225600            optional line, unix seconds: after that moment the manifest is no longer accepted
//!   <sha256 hex> <file name>      one line per released exe
//!
//! `expires` is what keeps an old release from being served for ever (a freeze): whoever can replace release assets
//! can re-serve an older signed manifest, and a version check alone only refuses one that is older than the installed
//! copy. The updater asks for the line (`Manifest::fresh`); the parser alone still reads a manifest without it.
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

/// The longest a manifest may be valid from now on. A signer that writes a far-away `expires` would switch the freeze
/// protection off again, so such a manifest is refused: releases are signed anew at least this often.
pub(crate) const MAX_VALIDITY_SECS: u64 = 90 * 24 * 3600;

pub(crate) struct Manifest {
    pub version: String,
    pub expires: Option<u64>, // unix seconds; None = a manifest of the old format
    pub files: Vec<(String, String)>, // (sha256 hex lower-case, file name)
}

impl Manifest {
    /// Whether the manifest may still be used at `now` (unix seconds). None = the caller does not check (tests of the
    /// parser and of the swap logic). With a time, a manifest without `expires`, a past one, and one valid for longer
    /// than `MAX_VALIDITY_SECS` are all refused.
    pub(crate) fn fresh(&self, now: Option<u64>) -> Result<(), String> {
        let Some(now) = now else { return Ok(()) };
        match self.expires {
            None => Err("manifest has no expiry: refused".into()),
            Some(t) if t < now => Err("manifest has expired: refused".into()),
            Some(t) if t - now > MAX_VALIDITY_SECS => Err("manifest expiry is too far ahead: refused".into()),
            Some(_) => Ok(()),
        }
    }
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// `v0.5.4` -> [0, 5, 4]; compared lexicographically.
pub(crate) fn ver(s: &str) -> Option<Vec<u64>> {
    s.strip_prefix('v')?.split('.').map(|p| p.parse().ok()).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VersionAction {
    Rollback,
    UpToDate,
    Proceed,
}

/// Decides whether `new_v` is a rollback, already completely installed, or should be applied.
/// `recorded` is `version.txt` (written only after every file in a release succeeded);
/// `running_own` is the installed `WinRust.exe`'s own version when running from Program Files.
///
/// Rollbacks are checked against the highest known version so a fresh install or newer `WinRust.exe`
/// never downgrades (#429). Up-to-date skips trust `recorded` when present so a partial update that
/// replaced `WinRust.exe` before another file failed still retries the remaining files (#648).
pub(crate) fn version_action(new_v: &[u64], recorded: Option<&[u64]>, running_own: Option<&[u64]>) -> VersionAction {
    if recorded.max(running_own).is_some_and(|floor| new_v < floor) {
        return VersionAction::Rollback;
    }
    if recorded.or(running_own).is_some_and(|done| new_v == done) {
        return VersionAction::UpToDate;
    }
    VersionAction::Proceed
}

/// `version.txt` names an older release than the installer that has just put itself in place.
pub(crate) fn marker_outdated(recorded: &str, own: &str) -> bool {
    ver(recorded.trim()).zip(ver(own)).is_some_and(|(recorded, own)| own > recorded)
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// SHA-256 of a file read in pieces, and an error instead when it is longer than `max`: a download is never loaded
/// whole into memory, whatever size the server sent.
pub(crate) fn sha256_file(path: &std::path::Path, max: u64) -> Result<String, String> {
    use std::io::Read;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut f = std::fs::File::open(path).map_err(err)?;
    let (mut h, mut buf, mut total) = (Sha256::new(), vec![0u8; 65_536], 0u64);
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(err(e)),
        };
        total += n as u64;
        if total > max {
            return Err(too_big(path, max));
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn too_big(path: &std::path::Path, max: u64) -> String {
    format!("{}: larger than {max} bytes, refused", path.file_name().unwrap_or_default().to_string_lossy())
}

/// A small downloaded file as bytes, and an error instead when it is longer than `max`.
pub(crate) fn read_capped(path: &std::path::Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut b = Vec::new();
    std::fs::File::open(path).map_err(err)?.take(max + 1).read_to_end(&mut b).map_err(err)?;
    if b.len() as u64 > max { Err(too_big(path, max)) } else { Ok(b) }
}

/// Signature first, then the contents: nothing from an unsigned file is looked at.
/// `keys_hex` is one public key, or several separated by white space: the signature has to be made with one of them.
/// Two keys are how a key is replaced without cutting installed copies off: a release ships the next key beside the
/// current one before the signer changes over. Every key listed must be well-formed, and no key at all refuses everything.
pub(crate) fn verify(text: &[u8], sig_hex: &str, keys_hex: &str) -> Result<Manifest, String> {
    let keys = keys_hex.split_whitespace().map(|k| unhex(k).and_then(|k| <[u8; 32]>::try_from(k).ok()).and_then(|k| VerifyingKey::from_bytes(&k).ok())).collect::<Option<Vec<_>>>().filter(|k| !k.is_empty()).ok_or("bad public key")?;
    let sig: [u8; 64] = unhex(sig_hex.trim()).and_then(|s| s.try_into().ok()).ok_or("bad signature format")?;
    let sig = Signature::from_bytes(&sig);
    // strict: no small-order keys and no non-canonical signatures, so one manifest has one valid signature per key
    if !keys.iter().any(|k| k.verify_strict(text, &sig).is_ok()) {
        return Err("signature does not match: the release was not signed by the owner".into());
    }
    parse(std::str::from_utf8(text).map_err(|_| "manifest is not UTF-8")?)
}

/// A name ends up in a path and a URL: plain file names only.
fn safe_name(n: &str) -> bool {
    n.to_ascii_lowercase().ends_with(".exe") && !n.contains("..") && !n.starts_with(' ') && n.chars().all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c))
}

fn parse(text: &str) -> Result<Manifest, String> {
    let mut lines = text.lines().map(str::trim_end).filter(|l| !l.is_empty());
    if lines.next() != Some("winrust-manifest 1") {
        return Err("not a WinRust manifest".into());
    }
    let version = lines.next().and_then(|l| l.strip_prefix("version ")).filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))).ok_or("manifest has no version")?;
    let (mut files, mut expires) = (vec![], None);
    for l in lines {
        // one `expires` line, before the files: digits only, so a file can never be taken for it nor it for a file
        if let Some(t) = l.strip_prefix("expires ") {
            let digits = !t.is_empty() && t.len() <= 12 && t.bytes().all(|b| b.is_ascii_digit());
            if expires.is_some() || !files.is_empty() || !digits {
                return Err(format!("bad manifest line: {l}"));
            }
            expires = t.parse().ok();
            continue;
        }
        let (sha, name) = l.split_once(' ').ok_or_else(|| format!("bad manifest line: {l}"))?;
        if sha.len() != 64 || unhex(sha).is_none() || !safe_name(name) {
            return Err(format!("bad manifest line: {l}"));
        }
        files.push((sha.to_ascii_lowercase(), name.to_string()));
    }
    Ok(Manifest { version: version.to_string(), expires, files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(text: &str) -> (Vec<u8>, String, String) {
        let k = SigningKey::from_bytes(&[7; 32]);
        (text.as_bytes().to_vec(), hex(&k.sign(text.as_bytes()).to_bytes()), hex(k.verifying_key().as_bytes()))
    }

    const GOOD: &str = "winrust-manifest 1\nversion v0.5.4\n\
        e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 topbar.exe\n\
        e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 Task manager.exe\n";

    #[test]
    fn signed_manifest_is_read() {
        let (t, s, k) = signed(GOOD);
        let m = verify(&t, &s, &k).unwrap();
        assert_eq!(m.version, "v0.5.4");
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.files[1].1, "Task manager.exe");
        assert_eq!(sha256_hex(b""), m.files[0].0);
    }

    #[test]
    fn changed_byte_or_other_key_is_refused() {
        let (mut t, s, k) = signed(GOOD);
        t[30] ^= 1;
        assert!(verify(&t, &s, &k).is_err());
        let (t, s, _) = signed(GOOD);
        let other = hex(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        assert!(verify(&t, &s, &other).is_err());
    }

    #[test]
    fn any_listed_key_may_have_signed_and_a_broken_or_missing_key_refuses_everything() {
        let (t, s, k) = signed(GOOD);
        let other = hex(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        assert!(verify(&t, &s, &format!("{other}\n{k}\n")).is_ok(), "the current key and the next");
        assert!(verify(&t, &s, &format!("{k} {other}")).is_ok());
        assert!(verify(&t, &s, &format!("{other} {other}")).is_err());
        for none in ["", "  \n", "zz", &k[..62], &format!("{k} nonsense")] {
            assert_eq!(verify(&t, &s, none).err().as_deref(), Some("bad public key"), "{none:?}");
        }
    }

    #[test]
    fn unsafe_names_are_refused_even_when_signed() {
        for bad in [r"..\x.exe", "a/b.exe", "evil.dll", r"C:\x.exe"] {
            let (t, s, k) = signed(&format!("winrust-manifest 1\nversion v1\n{} {bad}\n", "0".repeat(64)));
            assert!(verify(&t, &s, &k).is_err(), "{bad}");
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(ver("v0.10.0") > ver("v0.9.9"));
        assert!(ver("v0.5.4") == ver("v0.5.4"));
        assert_eq!(ver("0.5.4"), None);
        assert_eq!(ver("v1.x"), None);
    }

    #[test]
    fn a_hand_run_newer_installer_outdates_the_marker() {
        assert!(marker_outdated("v0.8.4\n", "v0.8.5"));
        assert!(!marker_outdated("v0.8.5", "v0.8.5"));
        assert!(!marker_outdated("v0.8.6", "v0.8.5"));
        assert!(!marker_outdated("", "v0.8.5"));
    }

    #[test]
    fn a_manifest_without_expiry_is_still_read_and_only_the_updater_asks_for_one() {
        let (t, s, k) = signed(GOOD);
        let m = verify(&t, &s, &k).unwrap();
        assert_eq!(m.expires, None);
        assert!(m.fresh(None).is_ok(), "no time given: no check");
        assert!(m.fresh(Some(1_700_000_000)).is_err(), "the updater refuses a manifest that never expires");
    }

    #[test]
    fn an_expiry_line_limits_how_long_a_manifest_is_accepted() {
        let now = 1_700_000_000u64;
        let with = |line: &str| format!("winrust-manifest 1\nversion v0.5.4\n{line}\n{} topbar.exe\n", "0".repeat(64));
        let read = |line: &str| {
            let (t, s, k) = signed(&with(line));
            verify(&t, &s, &k)
        };
        let m = read(&format!("expires {}", now + 3600)).unwrap();
        assert_eq!((m.expires, m.files.len()), (Some(now + 3600), 1));
        assert!(m.fresh(Some(now)).is_ok());
        assert!(m.fresh(Some(now + 3600)).is_ok(), "valid up to and including the moment itself");
        assert!(m.fresh(Some(now + 3601)).is_err(), "an old release served again later is refused");
        assert!(read(&format!("expires {}", now + MAX_VALIDITY_SECS)).unwrap().fresh(Some(now)).is_ok());
        assert!(read(&format!("expires {}", now + MAX_VALIDITY_SECS + 1)).unwrap().fresh(Some(now)).is_err(), "valid for too long");
        for bad in ["expires", "expires ", "expires -1", "expires 1e9", "expires 17 00", "expires 0x10", "expires 9999999999999", "expires 1\nexpires 2"] {
            assert!(read(bad).is_err(), "{bad}");
        }
        // after a file line it is not an expiry any more, and not a file either
        let (t, s, k) = signed(&format!("winrust-manifest 1\nversion v1\n{} a.exe\nexpires 5\n", "0".repeat(64)));
        assert!(verify(&t, &s, &k).is_err());
    }

    #[test]
    fn a_file_is_hashed_in_pieces_and_refused_when_too_long() {
        let p = std::env::temp_dir().join(format!("winrust-manifest-hash-{}", std::process::id()));
        let data = vec![7u8; 200_000];
        std::fs::write(&p, &data).unwrap();
        assert_eq!(sha256_file(&p, 200_000).unwrap(), sha256_hex(&data));
        assert!(sha256_file(&p, 199_999).is_err());
        assert_eq!(read_capped(&p, 200_000).unwrap().len(), 200_000);
        assert!(read_capped(&p, 199_999).is_err());
        std::fs::remove_file(&p).unwrap();
        assert!(sha256_file(&p, 10).is_err() && read_capped(&p, 10).is_err());
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(unhex(&hex(&[0, 255, 16])), Some(vec![0, 255, 16]));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }

    #[test]
    fn partial_update_retries_when_exe_is_newer_than_version_file() {
        let v3 = ver("v0.8.3").unwrap();
        let v4 = ver("v0.8.4").unwrap();
        let v5 = ver("v0.8.5").unwrap();
        // WinRust.exe updated to v0.8.4, another plugin failed so version.txt stayed at v0.8.3 (#648)
        assert_eq!(version_action(&v4, Some(&v3), Some(&v4)), VersionAction::Proceed);
        // Rollback below the already-updated WinRust.exe is still refused (#429)
        assert_eq!(version_action(&v3, Some(&v3), Some(&v4)), VersionAction::Rollback);
        // A still-newer release also proceeds
        assert_eq!(version_action(&v5, Some(&v3), Some(&v4)), VersionAction::Proceed);
    }

    #[test]
    fn fresh_and_complete_installs_keep_existing_version_guards() {
        let v3 = ver("v0.8.3").unwrap();
        let v4 = ver("v0.8.4").unwrap();
        let v5 = ver("v0.8.5").unwrap();
        // Fresh install before version.txt exists (#429)
        assert_eq!(version_action(&v3, None, Some(&v4)), VersionAction::Rollback);
        assert_eq!(version_action(&v4, None, Some(&v4)), VersionAction::UpToDate);
        assert_eq!(version_action(&v5, None, Some(&v4)), VersionAction::Proceed);
        // Complete install with matching version.txt
        assert_eq!(version_action(&v3, Some(&v4), Some(&v4)), VersionAction::Rollback);
        assert_eq!(version_action(&v4, Some(&v4), Some(&v4)), VersionAction::UpToDate);
        assert_eq!(version_action(&v5, Some(&v4), Some(&v4)), VersionAction::Proceed);
        // Running from outside Program Files (running_own is None)
        assert_eq!(version_action(&v4, Some(&v4), None), VersionAction::UpToDate);
        assert_eq!(version_action(&v4, None, None), VersionAction::Proceed);
    }
}
