//! Signs WinRust release manifests for the updater (src/update) and the list of checked mods.
//!   winrust-sign keygen <public key out>   new key pair; the private key goes to %USERPROFILE%\.winrust\update-signing.key
//!   winrust-sign sign <file> <signature out>
//!
//! The private key never goes into the repository. It is taken from, in this order:
//!   WINRUST_SIGNING_KEY_HEX   the key itself (64 hex digits): for a CI secret, so that no key file exists on the runner
//!   WINRUST_SIGNING_KEY       the path of a key file
//!   %USERPROFILE%\.winrust\update-signing.key
//! A key file is plain text that every program of the same user can read: keep the release key off a machine that
//! also builds other people's code, and keep a backup offline. Lose it and installed copies can no longer be updated
//! automatically (they would need a new installer with a new public key).
//!
//! `sign` does not sign whatever it is given. The file has to be one of the two lists the programs check, and a
//! release manifest has to carry an `expires` line that the updater will accept: a manifest that never expires could
//! be served again for ever.
use ed25519_dalek::{Signer, SigningKey};
use std::{env, fs, path::PathBuf, process::exit};

/// Must match `MAX_VALIDITY_SECS` in src/update/manifest.rs: the updater refuses a manifest valid for longer.
const MAX_VALIDITY_SECS: u64 = 90 * 24 * 3600;

fn key_path() -> PathBuf {
    env::var_os("WINRUST_SIGNING_KEY").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default()).join(r".winrust\update-signing.key"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn fail(m: &str) -> ! {
    eprintln!("winrust-sign: {m}");
    exit(1)
}

/// 64 hex digits and nothing else (surrounding white space aside).
fn seed(text: &str) -> Option<[u8; 32]> {
    let t = text.trim();
    if t.len() != 64 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let b: Vec<u8> = (0..64).step_by(2).filter_map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect();
    b.try_into().ok()
}

fn load() -> SigningKey {
    if let Some(v) = env::var_os("WINRUST_SIGNING_KEY_HEX") {
        return SigningKey::from_bytes(&seed(&v.to_string_lossy()).unwrap_or_else(|| fail("WINRUST_SIGNING_KEY_HEX is not 64 hex digits")));
    }
    let p = key_path();
    let s = fs::read_to_string(&p).unwrap_or_else(|e| fail(&format!("{}: {e}", p.display())));
    SigningKey::from_bytes(&seed(&s).unwrap_or_else(|| fail("the key file is damaged")))
}

/// What may be signed: a release manifest with an acceptable `expires` line, or the list of checked mods. The first
/// line says which, and the programs that verify a signature each insist on their own first line, so a signature made
/// for one kind is of no use for the other.
fn signable(data: &[u8], now: u64) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|_| "the file is not UTF-8 text")?;
    let mut lines = text.lines().map(str::trim_end).filter(|l| !l.is_empty());
    match lines.next() {
        Some("winrust-mods 1") => Ok(()),
        Some("winrust-manifest 1") => {
            let expires: Vec<&str> = lines.filter_map(|l| l.strip_prefix("expires ")).collect();
            let [one] = expires.as_slice() else { return Err("a release manifest needs exactly one `expires <unix seconds>` line".into()) };
            let t: u64 = one.parse().map_err(|_| "the `expires` line is not a number of seconds")?;
            if t <= now {
                Err("the manifest has already expired".into())
            } else if t - now > MAX_VALIDITY_SECS {
                Err("the manifest would be valid for more than 90 days: the updater refuses that".into())
            } else {
                Ok(())
            }
        }
        _ => Err("not a WinRust manifest or mod list: this key signs nothing else".into()),
    }
}

fn main() {
    let a: Vec<String> = env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", out] => {
            let p = key_path();
            if p.exists() {
                fail(&format!("{} already exists: refusing to replace a key that installed copies trust", p.display()));
            }
            let mut seed = [0u8; 32];
            getrandom::getrandom(&mut seed).unwrap_or_else(|e| fail(&e.to_string()));
            let k = SigningKey::from_bytes(&seed);
            fs::create_dir_all(p.parent().unwrap()).unwrap_or_else(|e| fail(&e.to_string()));
            // never over a file that appeared in the meantime
            fs::OpenOptions::new().write(true).create_new(true).open(&p).and_then(|mut f| std::io::Write::write_all(&mut f, hex(&seed).as_bytes())).unwrap_or_else(|e| fail(&format!("{}: {e}", p.display())));
            fs::write(out, hex(k.verifying_key().as_bytes()) + "\n").unwrap_or_else(|e| fail(&e.to_string()));
            println!("private key: {} (plain text, readable by every program you run: move it somewhere safe and back it up offline)\npublic key: {out}", p.display());
        }
        ["sign", file, out] => {
            let data = fs::read(file).unwrap_or_else(|e| fail(&format!("{file}: {e}")));
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            signable(&data, now).unwrap_or_else(|e| fail(&format!("{file}: {e}")));
            fs::write(out, hex(&load().sign(&data).to_bytes()) + "\n").unwrap_or_else(|e| fail(&e.to_string()));
        }
        _ => fail("usage: winrust-sign keygen <public key out> | sign <file> <signature out>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_000_000;

    #[test]
    fn only_the_two_lists_are_signed() {
        assert!(signable(b"winrust-mods 1\nabc mod.txt\n", NOW).is_ok());
        assert!(signable(format!("winrust-manifest 1\nversion v1.0.0\nexpires {}\nabc WinRust.exe\n", NOW + 3600).as_bytes(), NOW).is_ok());
        for bad in [&b""[..], b"hello", b"MZ\x90\x00", b"winrust-manifest 2\n", b" winrust-mods 1\n", b"\xff\xfe"] {
            assert!(signable(bad, NOW).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_manifest_is_signed_only_with_an_expiry_the_updater_accepts() {
        let m = |extra: &str| format!("winrust-manifest 1\nversion v1.0.0\n{extra}abc WinRust.exe\n");
        assert!(signable(m("").as_bytes(), NOW).is_err(), "no expiry");
        assert!(signable(m(&format!("expires {NOW}\n")).as_bytes(), NOW).is_err(), "already over");
        assert!(signable(m("expires soon\n").as_bytes(), NOW).is_err());
        assert!(signable(m(&format!("expires {0}\nexpires {0}\n", NOW + 60)).as_bytes(), NOW).is_err(), "two lines");
        assert!(signable(m(&format!("expires {}\n", NOW + MAX_VALIDITY_SECS)).as_bytes(), NOW).is_ok());
        assert!(signable(m(&format!("expires {}\n", NOW + MAX_VALIDITY_SECS + 1)).as_bytes(), NOW).is_err(), "valid for too long");
    }

    #[test]
    fn a_key_is_exactly_64_hex_digits() {
        assert_eq!(seed(&"0f".repeat(32)), Some([0x0f; 32]));
        assert_eq!(seed(&format!("  {}\r\n", "AB".repeat(32))), Some([0xab; 32]));
        for bad in ["", "0f", &"0f".repeat(31), &"0f".repeat(33), &"zz".repeat(32), &format!("+{}", "0".repeat(63))] {
            assert_eq!(seed(bad), None, "{bad}");
        }
    }
}
