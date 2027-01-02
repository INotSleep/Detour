//! The key exchanges, ciphers and MACs offered to a server.
//!
//! Every server is offered what OpenSSH offers by default, in its order (what russh doesn't have
//! left out, the sizes of groups only it has added). What OpenSSH has
//! turned off since (key exchange with SHA-1, CBC ciphers) is offered only to a host the
//! person allowed it for (`Host::old_algorithms`), and last, so that a server with anything
//! better still uses that.

use std::borrow::Cow;

use russh::client::GexParams;
use russh::{Preferred, cipher, kex, mac};

const KEX: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    // russh has these off by default; some devices (F5, Cisco ASR) have nothing else of the above.
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
];

/// Not key exchanges: what the client can do, told in the same list.
const KEX_EXTENSIONS: &[kex::Name] = &[kex::EXTENSION_SUPPORT_AS_CLIENT, kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT];

const CIPHERS: &[cipher::Name] = &[cipher::CHACHA20_POLY1305, cipher::AES_256_GCM, cipher::AES_128_GCM, cipher::AES_256_CTR, cipher::AES_192_CTR, cipher::AES_128_CTR];

/// SHA-1 is broken for signatures, not in a MAC: OpenSSH still offers it, last.
const MACS: &[mac::Name] = &[mac::HMAC_SHA512_ETM, mac::HMAC_SHA256_ETM, mac::HMAC_SHA1_ETM, mac::HMAC_SHA512, mac::HMAC_SHA256, mac::HMAC_SHA1];

/// A group of a known size first: old devices often have trouble with the exchange of groups.
pub const OLD_KEX: &[kex::Name] = &[kex::DH_G14_SHA1, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

pub const OLD_CIPHERS: &[cipher::Name] = &[cipher::AES_256_CBC, cipher::AES_192_CBC, cipher::AES_128_CBC];

/// What is offered to a server; with `old`, also what only old devices need.
pub fn preferred(old: bool) -> Preferred {
    let more: &[kex::Name] = if old { OLD_KEX } else { &[] };
    Preferred {
        kex: [KEX, more, KEX_EXTENSIONS].concat().into(),
        cipher: if old { [CIPHERS, OLD_CIPHERS].concat().into() } else { Cow::Borrowed(CIPHERS) },
        mac: Cow::Borrowed(MACS),
        ..Preferred::DEFAULT
    }
}

/// The sizes of a group asked for in an exchange of groups. Old devices have small ones only.
pub fn groups(old: bool) -> GexParams {
    if old { GexParams::new(2048, 4096, 4096).unwrap_or_default() } else { GexParams::default() }
}

/// Whether a list in `~/.ssh/config` (`+diffie-hellman-group14-sha1,...`, with `*` and `?`) turns
/// on any of those only old devices need.
pub fn turns_on_old(list: &str) -> bool {
    // `-` takes out of the defaults, which don't have them.
    if list.starts_with('-') {
        return false;
    }
    let old = || OLD_KEX.iter().map(AsRef::as_ref).chain(OLD_CIPHERS.iter().map(AsRef::as_ref));
    let patterns = list.trim_start_matches(['+', '^']).split(',').map(str::trim).filter(|p| p.len() <= 64).take(64);
    patterns.into_iter().any(|p| old().any(|name: &str| crate::import::glob(p, name)))
}

/// Whether `name` is one of those only old devices need.
pub fn is_old(name: &str) -> bool {
    OLD_KEX.iter().any(|k| k.as_ref() == name) || OLD_CIPHERS.iter().any(|c| c.as_ref() == name)
}

/// What a server offers, for showing: its names are its own, so only plain ones, and not too many.
pub fn shown(names: &[String]) -> String {
    let plain = |n: &&String| n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c));
    names.iter().filter(plain).take(6).map(String::as_str).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<T: AsRef<str>>(l: &[T]) -> Vec<&str> {
        l.iter().map(AsRef::as_ref).collect()
    }

    #[test]
    fn old_ones_are_offered_only_when_asked_and_last() {
        let (usual, old) = (preferred(false), preferred(true));
        assert!(!names(&usual.kex).into_iter().chain(names(&usual.cipher)).any(is_old));
        assert_eq!(names(&old.kex)[..KEX.len()], names(&usual.kex)[..KEX.len()]);
        assert_eq!(names(&old.cipher)[..CIPHERS.len()], names(&usual.cipher)[..]);
        assert_eq!(names(&old.cipher).len(), CIPHERS.len() + OLD_CIPHERS.len());
        // What russh offers by itself is all there: a new version of it may bring something.
        for k in Preferred::DEFAULT.kex.iter().filter(|k| ![kex::EXTENSION_SUPPORT_AS_SERVER, kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER].contains(k)) {
            assert!(usual.kex.contains(k), "{k:?}");
        }
        for c in Preferred::DEFAULT.cipher.iter() {
            assert!(usual.cipher.contains(c), "{c:?}");
        }
        for m in Preferred::DEFAULT.mac.iter() {
            assert!(usual.mac.contains(m), "{m:?}");
        }
    }

    #[test]
    fn a_config_that_turns_them_on() {
        for l in ["+diffie-hellman-group14-sha1", "+diffie-hellman-group1-sha1,foo", "aes128-ctr, aes128-cbc", "^*-cbc", "+diffie-hellman-group*-sha1"] {
            assert!(turns_on_old(l), "{l}");
        }
        for l in ["", "-aes128-cbc", "+diffie-hellman-group14-sha256", "aes128-ctr", "+ecdh-sha2-nistp256"] {
            assert!(!turns_on_old(l), "{l}");
        }
    }

    #[test]
    fn a_servers_names_are_shown_only_when_plain() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&l(&["ssh-dss", "x\u{1b}[2J", "gss-group1-sha1-toWM5Slw5Ew8Mqkay+al2g==", "aes128-cbc"])), "ssh-dss, aes128-cbc");
        assert_eq!(shown(&l(&["a", "b", "c", "d", "e", "f", "g"])), "a, b, c, d, e, f");
    }
}
