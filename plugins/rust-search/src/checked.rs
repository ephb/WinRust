//! Which mod files are "checked by a moderator" at the moment a mod is loaded, not only when the store installed it.
//!
//! Two signed lists count, each verified against the built-in key every time it is read (`signed.rs`):
//! - the one this program was built with (`mods/verified.txt` + `.sig` of the repository), so it works with the store
//!   switched off and without a network;
//! - the newest one the store downloaded and verified, kept in `<mods>\signed\`. Its signature travels with it, so a
//!   file changed there is simply not a list any more.
//!
//! A mod is checked when its file name and the SHA-256 of its bytes are a line of either list. Nothing is ever taken
//! from a list that does not verify: the mod is then just not checked.
use crate::signed;
use std::{collections::HashSet, path::{Path, PathBuf}, sync::Mutex};

/// (file name in lower case, SHA-256 in lower-case hex).
pub type List = HashSet<(String, String)>;

const BUILT_IN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/verified.txt"));
const BUILT_IN_SIG: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/verified.sig"));
const LIST_FILE: &str = "verified.txt";
const SIG_FILE: &str = "verified.sig";
/// A list is a line per mod: far below this.
const MAX_LIST: u64 = 1 << 20;

/// The lines of a list that verifies under `key`; none when it does not.
pub fn entries(text: &[u8], sig: &str, key: &str) -> List {
    signed::verified(text, sig, key)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, file)| winrust_common::mods::safe_file(file))
        .map(|(hash, file)| (file.to_ascii_lowercase(), hash))
        .collect()
}

pub fn built_in() -> List {
    entries(BUILT_IN.as_bytes(), BUILT_IN_SIG, signed::KEY)
}

/// Where the store's last verified list is kept: a folder of the mods folder, so no `*.txt` or `*.rhai` of it is
/// taken for a mod.
fn keep_dir() -> Option<PathBuf> {
    winrust_common::mods::dir().map(|d| d.join("signed"))
}

fn small_file(p: &Path) -> Option<Vec<u8>> {
    std::fs::metadata(p).ok().filter(|m| m.is_file() && m.len() <= MAX_LIST)?;
    std::fs::read(p).ok()
}

fn kept_in(dir: &Path, key: &str) -> List {
    let (Some(text), Some(sig)) = (small_file(&dir.join(LIST_FILE)), small_file(&dir.join(SIG_FILE))) else { return List::new() };
    entries(&text, &String::from_utf8_lossy(&sig), key)
}

static LIST: Mutex<Option<List>> = Mutex::new(None);

/// Both lists together, read once and again after `keep`. The kept list counts only while the store may download
/// (`store::DOWNLOADS_ENABLED`): with the store switched off nothing writes it, so a file found there was put there
/// by something else, and an old list that still verifies would bring back what a newer one dropped.
pub fn list() -> List {
    let mut l = LIST.lock().unwrap();
    l.get_or_insert_with(|| {
        let mut all = built_in();
        if let Some(d) = keep_dir().filter(|_| winrust_common::store::DOWNLOADS_ENABLED) {
            all.extend(kept_in(&d, signed::KEY));
        }
        all
    })
    .clone()
}

/// The store just downloaded this list and its signature: kept for the next start when it verifies, else left alone.
pub fn keep(text: &str, sig: &str) {
    if signed::verified(text.as_bytes(), sig, signed::KEY).is_none() || text.len() as u64 > MAX_LIST {
        return;
    }
    if let Some(d) = keep_dir() {
        let _ = keep_in(&d, text, sig);
    }
    *LIST.lock().unwrap() = None;
}

fn keep_in(dir: &Path, text: &str, sig: &str) -> std::io::Result<()> {
    // the list first: a signature that does not fit what is there yet only means "no list"
    winrust_common::style::write_atomic_bytes(&dir.join(LIST_FILE), text.as_bytes())?;
    winrust_common::style::write_atomic_bytes(&dir.join(SIG_FILE), sig.as_bytes())
}

/// `bytes` are, byte for byte, what a moderator signed under the name `file`.
pub fn has(list: &List, file: &str, bytes: &[u8]) -> bool {
    list.contains(&(file.to_ascii_lowercase(), signed::sha256_hex(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn signed_list(key: &SigningKey, mods: &[(&str, &[u8])]) -> (String, String) {
        let mut body = String::from("winrust-mods 1\n");
        for (file, bytes) in mods {
            body += &format!("{} {file}\n", signed::sha256_hex(bytes));
        }
        let sig = hex(&key.sign(body.as_bytes()).to_bytes());
        (body, sig)
    }

    #[test]
    fn a_mod_is_checked_by_name_and_bytes_together() {
        let k = SigningKey::from_bytes(&[7; 32]);
        let pubk = hex(k.verifying_key().as_bytes());
        let (body, sig) = signed_list(&k, &[("Snippets.rhai", b"expand"), ("../evil.rhai", b"x")]);
        let l = entries(body.as_bytes(), &sig, &pubk);
        assert_eq!(l.len(), 1, "a name that is no mod file is no entry: {l:?}");
        assert!(has(&l, "snippets.rhai", b"expand") && has(&l, "SNIPPETS.RHAI", b"expand"));
        assert!(!has(&l, "snippets.rhai", b"expand "), "one more byte");
        assert!(!has(&l, "other.rhai", b"expand"), "the same bytes under another name: another mod's settings and data");
        let other = hex(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        assert!(entries(body.as_bytes(), &sig, &other).is_empty(), "another key: nothing is checked");
        assert!(entries(body.replace("Snippets", "snippetz").as_bytes(), &sig, &pubk).is_empty(), "a changed list");
        assert!(entries(body.as_bytes(), "", &pubk).is_empty(), "no signature");
    }

    #[test]
    fn the_kept_list_counts_only_with_its_signature() {
        let k = SigningKey::from_bytes(&[9; 32]);
        let pubk = hex(k.verifying_key().as_bytes());
        let (body, sig) = signed_list(&k, &[("a.rhai", b"one")]);
        let d = std::env::temp_dir().join(format!("winrust-checked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(kept_in(&d, &pubk).is_empty(), "nothing kept yet");
        keep_in(&d, &body, &sig).unwrap();
        assert!(has(&kept_in(&d, &pubk), "a.rhai", b"one"));
        std::fs::write(d.join(LIST_FILE), body.replace("a.rhai", "b.rhai")).unwrap();
        assert!(kept_in(&d, &pubk).is_empty(), "edited in place");
        std::fs::write(d.join(LIST_FILE), &body).unwrap();
        std::fs::remove_file(d.join(SIG_FILE)).unwrap();
        assert!(kept_in(&d, &pubk).is_empty(), "the signature is gone");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The list this build carries verifies under the built-in key and names the repository's files as they are.
    /// After a change of the key, `scripts\sign-mods.ps1` has to sign the list again, or no mod is checked.
    #[test]
    fn the_built_in_list_matches_the_repository() {
        let l = built_in();
        assert!(!l.is_empty(), "mods/verified.txt does not verify under update-key.pub");
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
        for (file, hash) in &l {
            let bytes = std::fs::read(d.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(&signed::sha256_hex(&bytes), hash, "{file} changed after it was signed");
            assert!(has(&l, file, &bytes));
        }
        let snippets = std::fs::read(d.join("snippets.rhai")).unwrap();
        assert!(!has(&l, "snippets.rhai", &snippets), "an unsigned keyboard mod must not count as checked");
    }
}
