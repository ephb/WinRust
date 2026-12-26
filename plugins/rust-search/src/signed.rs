//! "Checked by a moderator": `mods/verified.txt` lists the SHA-256 of every reviewed mod file, `mods/verified.sig` is the
//! owner's ed25519 signature of its exact bytes (scripts\sign-mods.ps1, the same key as the update manifests; the first
//! line keeps the two kinds of file apart). Only the public key is built in, so nobody else can mark a mod as checked.
//!
//!   winrust-mods 1
//!   <sha256 hex> <file name>
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

pub const KEY: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../update-key.pub"));

/// `update-key.pub` is still the key of the project this fork came from. That is harmless while the only list that
/// counts is the one in this repository at build time (`checked::list`): what it names was reviewed here before the
/// build. A list that arrives over the network must be signed with a key of this fork's own, kept apart from the
/// release key. Set this to true together with replacing the key and signing `mods/verified.txt` again.
const KEY_IS_THIS_FORKS: bool = false;
const _: () = assert!(!winrust_common::store::DOWNLOADS_ENABLED || KEY_IS_THIS_FORKS, "the mod store must not be switched on while mod lists are verified with another project's key");

pub fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    s.len().is_multiple_of(2).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// (sha256, file) pairs of a correctly signed list; None when the signature or the format is wrong.
pub fn verified(text: &[u8], sig_hex: &str, key_hex: &str) -> Option<Vec<(String, String)>> {
    let key = VerifyingKey::from_bytes(&unhex(key_hex)?.try_into().ok()?).ok()?;
    let sig = Signature::from_bytes(&unhex(sig_hex)?.try_into().ok()?);
    key.verify(text, &sig).ok()?;
    let t = std::str::from_utf8(text).ok()?;
    let mut lines = t.lines();
    (lines.next()?.trim() == "winrust-mods 1").then_some(())?;
    Some(lines.filter_map(|l| l.split_once(' ').map(|(h, f)| (h.trim().to_ascii_lowercase(), f.trim().to_string()))).filter(|(h, f)| h.len() == 64 && !f.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn signed_list() {
        let k = SigningKey::from_bytes(&[7; 32]);
        let pubk = hex(k.verifying_key().as_bytes());
        let body = format!("winrust-mods 1\n{} terminal.txt\n", sha256_hex(b"hotkey Win+T = wt"));
        let sig = hex(&k.sign(body.as_bytes()).to_bytes());
        let v = verified(body.as_bytes(), &sig, &pubk).unwrap();
        assert_eq!(v, vec![(sha256_hex(b"hotkey Win+T = wt"), "terminal.txt".into())]);
        let mut bad = body.clone().into_bytes();
        bad[20] ^= 1;
        assert!(verified(&bad, &sig, &pubk).is_none(), "a changed byte fails");
        let other = hex(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        assert!(verified(body.as_bytes(), &sig, &other).is_none(), "another key fails");
        let manifest = "winrust-manifest 1\n";
        assert!(verified(manifest.as_bytes(), &hex(&k.sign(manifest.as_bytes()).to_bytes()), &pubk).is_none(), "a release manifest is not a mod list");
        assert_eq!(KEY.trim().len(), 64);
    }
}
