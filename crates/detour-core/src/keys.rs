//! SSH key material: generate, import, export, passphrases.
//!
//! Private keys are always stored in OpenSSH format. A key with a passphrase is
//! stored encrypted with it, exactly like `ssh-keygen -p` would leave it on disk.

use russh::keys::ssh_key::certificate::CertType;
use russh::keys::ssh_key::{HashAlg, LineEnding};
use russh::keys::{Algorithm, Certificate, PrivateKey, PublicKey};

use crate::model::{CertState, CertView, KeyAlgorithm, KeyEntry, Millis, now_ms};
use crate::{Error, Result, new_id};

/// RSA size for generated keys.
const RSA_BITS: usize = 4096;

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidKey { reason: reason.into() }
}

fn algorithm_of(key: &PrivateKey) -> Result<(KeyAlgorithm, Option<u32>)> {
    match key.algorithm() {
        Algorithm::Ed25519 => Ok((KeyAlgorithm::Ed25519, None)),
        Algorithm::Ecdsa { .. } => Ok((KeyAlgorithm::Ecdsa, None)),
        Algorithm::Rsa { .. } => {
            let bits = key.public_key().key_data().rsa().map(|k| k.key_size());
            Ok((KeyAlgorithm::Rsa, bits))
        }
        other => Err(invalid(format!("unsupported algorithm {other}"))),
    }
}

/// Encodes a decrypted key for storage, encrypting it when a passphrase is given.
fn encode(key: &PrivateKey, passphrase: Option<&str>) -> Result<String> {
    let key = match passphrase {
        Some(p) => key.encrypt(&mut rand::rng(), p).map_err(|e| invalid(e.to_string()))?,
        None => key.clone(),
    };
    Ok(key.to_openssh(LineEnding::LF).map_err(|e| invalid(e.to_string()))?.to_string())
}

fn entry(name: &str, key: &PrivateKey, passphrase: Option<&str>, remember: bool) -> Result<KeyEntry> {
    let (algorithm, bits) = algorithm_of(key)?;
    let passphrase = passphrase.filter(|p| !p.is_empty());
    Ok(KeyEntry {
        id: new_id(),
        name: name.to_string(),
        algorithm,
        bits,
        fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        public_key: key.public_key().to_openssh().map_err(|e| invalid(e.to_string()))?,
        private_key: encode(key, passphrase)?,
        has_passphrase: passphrase.is_some(),
        passphrase: passphrase.filter(|_| remember).map(str::to_string),
        created_at: now_ms(),
        certificate: None,
    })
}

/// Generates a new key. `name` also becomes the key comment.
pub fn generate(name: &str, algorithm: KeyAlgorithm, passphrase: Option<&str>, remember: bool) -> Result<KeyEntry> {
    let mut key = match algorithm {
        KeyAlgorithm::Ed25519 => PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519),
        KeyAlgorithm::Rsa => russh::keys::ssh_key::private::RsaKeypair::random(&mut rand::rng(), RSA_BITS).and_then(|pair| PrivateKey::new(pair.into(), name)),
        KeyAlgorithm::Ecdsa => return Err(invalid("ECDSA generation is not offered")),
    }
    .map_err(|e| invalid(e.to_string()))?;
    key.set_comment(name);
    entry(name, &key, passphrase, remember)
}

/// Does this private key text need a passphrase to be read?
pub fn is_encrypted(text: &str) -> bool {
    // PuTTY: `Encryption: none` or `aes256-cbc`.
    if text.contains("PuTTY-User-Key-File") {
        return text.lines().find_map(|l| l.strip_prefix("Encryption:")).is_some_and(|e| e.trim() != "none");
    }
    match PrivateKey::from_openssh(text.trim()) {
        Ok(k) => k.is_encrypted(),
        // Legacy PEM formats mark encryption in their headers.
        Err(_) => text.contains("ENCRYPTED"),
    }
}

/// Decrypts any private key format russh understands (OpenSSH, PKCS#1, PKCS#8, PuTTY .ppk).
fn decode(text: &str, passphrase: Option<&str>) -> Result<PrivateKey> {
    let text = text.trim();
    if text.starts_with("ssh-") || text.starts_with("ecdsa-") {
        return Err(invalid("this is a public key, a private key is needed"));
    }
    if is_encrypted(text) && passphrase.is_none_or(str::is_empty) {
        return Err(Error::PassphraseRequired);
    }
    russh::keys::decode_secret_key(text, passphrase.filter(|p| !p.is_empty()))
        .map_err(|e| if is_encrypted(text) { Error::WrongPassphrase } else { invalid(e.to_string()) })
}

/// Imports a private key. With a passphrase the key stays encrypted with it in the vault.
pub fn import(name: &str, text: &str, passphrase: Option<&str>, remember: bool) -> Result<KeyEntry> {
    let key = decode(text, passphrase)?;
    let name = if name.trim().is_empty() { key.comment().to_string() } else { name.trim().to_string() };
    let name = if name.is_empty() { "imported-key".to_string() } else { name };
    entry(&name, &key, passphrase, remember)
}

/// Takes an OpenSSH key still encrypted with its passphrase, as it is: its public
/// half is readable without it, and the passphrase is asked when the key is used.
pub fn import_locked(name: &str, text: &str) -> Result<KeyEntry> {
    // A PuTTY key without a passphrase becomes an OpenSSH one; one with a passphrase needs it now.
    if text.contains("PuTTY-User-Key-File") {
        return import(name, text, None, false);
    }
    let key = PrivateKey::from_openssh(text.trim()).map_err(|e| invalid(e.to_string()))?;
    if !key.is_encrypted() {
        return import(name, text, None, false);
    }
    let (algorithm, bits) = algorithm_of(&key)?;
    Ok(KeyEntry {
        id: new_id(),
        name: name.to_string(),
        algorithm,
        bits,
        fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        public_key: key.public_key().to_openssh().map_err(|e| invalid(e.to_string()))?,
        private_key: key.to_openssh(LineEnding::LF).map_err(|e| invalid(e.to_string()))?.to_string(),
        has_passphrase: true,
        passphrase: None,
        created_at: now_ms(),
        certificate: None,
    })
}

/// Opens a stored key for authentication.
pub fn unlock(entry: &KeyEntry, passphrase: Option<&str>) -> Result<PrivateKey> {
    let passphrase = passphrase.or(entry.passphrase.as_deref());
    decode(&entry.private_key, if entry.has_passphrase { passphrase } else { None })
}

/// Private key file contents for export. An encrypted key is exported as is;
/// an unencrypted one can be protected with `new_passphrase` for the file.
pub fn export(entry: &KeyEntry, new_passphrase: Option<&str>) -> Result<String> {
    match new_passphrase.filter(|p| !p.is_empty()) {
        Some(p) if !entry.has_passphrase => encode(&unlock(entry, None)?, Some(p)),
        _ => Ok(entry.private_key.clone()),
    }
}

/// Writes a private key file into `dir`, readable only by its owner (ssh refuses others).
/// A file already there is never overwritten: one with the same key is used as it is,
/// otherwise the key goes to `name-2`, `name-3` and so on. Returns where the key is.
pub fn save_file(dir: &std::path::Path, name: &str, contents: &str) -> Result<std::path::PathBuf> {
    use std::io::Write;
    for n in 1..1000 {
        let path = dir.join(if n == 1 { name.to_string() } else { format!("{name}-{n}") });
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        match opts.open(&path) {
            Ok(mut f) => {
                #[cfg(windows)]
                owner_only(&path)?;
                f.write_all(contents.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::read_to_string(&path).is_ok_and(|t| t.trim() == contents.trim()) {
                    return Ok(path);
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Io { message: format!("{}: too many files named {name}", dir.display()) })
}

/// Lets only this user (and the system) read a file, as OpenSSH for Windows requires of
/// a private key: what the folder would pass on is dropped.
#[cfg(windows)]
pub(crate) fn owner_only(path: &std::path::Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW};
    use windows_sys::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let fail = |what: &str| Error::Io { message: format!("{}: {what}: {}", path.display(), std::io::Error::last_os_error()) };
    // SAFETY: Win32 calls with buffers sized as the calls ask; every handle and allocation is freed below.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(fail("process token"));
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return Err(fail("token user"));
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_text: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid_text) == 0 {
            return Err(fail("user id"));
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_text, (0..).take_while(|&i| *sid_text.add(i) != 0).count()));
        LocalFree(sid_text.cast());
        let sddl: Vec<u16> = format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)").encode_utf16().chain([0]).collect();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(fail("security descriptor"));
        }
        let (mut present, mut dacl, mut defaulted) = (0, std::ptr::null_mut::<ACL>(), 0);
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let r = SetNamedSecurityInfoW(wide.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), dacl, std::ptr::null());
        LocalFree(sd);
        if r != 0 {
            return Err(Error::Io { message: format!("{}: permissions: {}", path.display(), std::io::Error::from_raw_os_error(r as i32)) });
        }
    }
    Ok(())
}

/// A certificate this close to its end is shown as expiring soon.
pub const EXPIRES_SOON: Millis = 7 * 24 * 60 * 60 * 1000;

/// Checks that `text` is an OpenSSH user certificate (a `-cert.pub` line) of the key whose
/// OpenSSH public key line is `public_key`; returns it as it is to be kept.
pub fn certificate_for(public_key: &str, text: &str) -> Result<String> {
    let line = text.trim();
    let cert = Certificate::from_openssh(line).map_err(|_| Error::InvalidCertificate)?;
    // A host's certificate, or one whose signature doesn't match the CA key it names, is no
    // user certificate whatever the rest says.
    if cert.cert_type() != CertType::User || cert.verify_signature().is_err() {
        return Err(Error::InvalidCertificate);
    }
    let key = PublicKey::from_openssh(public_key).map_err(|e| invalid(e.to_string()))?;
    if cert.public_key() != key.key_data() {
        return Err(Error::CertificateMismatch);
    }
    Ok(line.to_string())
}

/// The key with `certificate` (checked to be its own), or without one.
pub fn with_certificate(entry: KeyEntry, certificate: Option<&str>) -> Result<KeyEntry> {
    let certificate = match certificate.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => Some(certificate_for(&entry.public_key, c)?),
        None => None,
    };
    Ok(KeyEntry { certificate, ..entry })
}

/// The key's certificate, if it has one that is its own. A team's key comes from other people's
/// devices, so what is stored is checked again wherever it is read.
pub fn certificate(entry: &KeyEntry) -> Option<Certificate> {
    let line = certificate_for(&entry.public_key, entry.certificate.as_deref()?).ok()?;
    Certificate::from_openssh(&line).ok()
}

/// Its certificate, if it is a regular file `<key file>-cert.pub` next to the key's or `explicit`
/// (`CertificateFile`), and is the key's own.
pub fn certificate_file(entry: &KeyEntry, key_file: &std::path::Path, explicit: Option<&std::path::Path>) -> Option<String> {
    let next_to = std::path::PathBuf::from(format!("{}-cert.pub", key_file.display()));
    [explicit.map(std::path::Path::to_path_buf), Some(next_to)].into_iter().flatten().find_map(|path| {
        let bytes = crate::import::read_local(&path, 64 * 1024)?;
        certificate_for(&entry.public_key, &String::from_utf8_lossy(&bytes)).ok()
    })
}

fn seconds_to_ms(s: u64) -> Millis {
    Millis::try_from(s).ok().and_then(|s| s.checked_mul(1000)).unwrap_or(Millis::MAX)
}

/// When a certificate is valid, in ms: from (0 for always) and until (`None` for forever).
fn validity(cert: &Certificate) -> (Millis, Option<Millis>) {
    let before = (cert.valid_before() != u64::MAX).then(|| seconds_to_ms(cert.valid_before()));
    (seconds_to_ms(cert.valid_after()), before)
}

/// The state of a certificate valid from `after` until `before`, at `now`.
pub fn cert_state(after: Millis, before: Option<Millis>, now: Millis) -> CertState {
    match before {
        _ if now < after => CertState::NotYetValid,
        Some(b) if now >= b => CertState::Expired,
        Some(b) if b - now <= EXPIRES_SOON => CertState::ExpiresSoon,
        _ => CertState::Valid,
    }
}

/// Whether a certificate can be used to log in at `now`.
pub fn cert_usable(cert: &Certificate, now: Millis) -> bool {
    let (after, before) = validity(cert);
    matches!(cert_state(after, before, now), CertState::Valid | CertState::ExpiresSoon)
}

pub fn cert_view(cert: &Certificate, now: Millis) -> CertView {
    let (valid_after, valid_before) = validity(cert);
    CertView {
        line: cert.to_openssh().unwrap_or_default(),
        key_id: cert.key_id().to_string(),
        principals: cert.valid_principals().to_vec(),
        valid_after,
        valid_before,
        ca_fingerprint: cert.signature_key().fingerprint(HashAlg::Sha256).to_string(),
        state: cert_state(valid_after, valid_before, now),
    }
}

/// Re-encrypts a key with a new passphrase (`None` removes it). Returns the updated entry.
pub fn change_passphrase(entry: &KeyEntry, current: Option<&str>, new: Option<&str>, remember: bool) -> Result<KeyEntry> {
    let key = unlock(entry, current)?;
    let new = new.filter(|p| !p.is_empty());
    Ok(KeyEntry {
        private_key: encode(&key, new)?,
        has_passphrase: new.is_some(),
        passphrase: new.filter(|_| remember).map(str::to_string),
        ..entry.clone()
    })
}

/// An OpenSSH user certificate of `public_key` signed by `ca`, valid from `after` until `before`
/// (Unix seconds) for `principals` (any user when empty), as `ssh-keygen -s` makes them. For tests.
#[doc(hidden)]
pub fn test_certificate(public_key: &str, ca: &PrivateKey, principals: &[&str], after: u64, before: u64, cert_type: CertType) -> String {
    use russh::keys::ssh_key::certificate::Builder;
    let key = PublicKey::from_openssh(public_key).expect("public key");
    let mut b = Builder::new([7u8; 16].to_vec(), key.key_data().clone(), after, before).expect("validity");
    b.serial(42).and_then(|b| b.key_id("alice@ci")).and_then(|b| b.cert_type(cert_type)).expect("fields");
    if principals.is_empty() {
        b.all_principals_valid().expect("principals");
    }
    for p in principals {
        b.valid_principal(*p).expect("principal");
    }
    b.comment("alice").expect("comment");
    b.sign(ca).expect("signed").to_openssh().expect("encoded")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ca() -> PrivateKey {
        PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
    }

    const DAY: u64 = 24 * 60 * 60;

    fn now_s() -> u64 {
        (now_ms() / 1000) as u64
    }

    #[test]
    fn a_keys_own_certificate_is_kept_and_shown() {
        let k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        let ca = ca();
        let cert = test_certificate(&k.public_key, &ca, &["deploy", "root"], now_s() - DAY, now_s() + 30 * DAY, CertType::User);
        let k = with_certificate(k, Some(&format!("\n{cert}\n"))).unwrap();
        assert_eq!(k.certificate.as_deref(), Some(cert.as_str()), "kept as given, without the blank around it");
        let v = crate::model::KeyView::from(&k).certificate.unwrap();
        assert_eq!(v.principals, ["deploy", "root"]);
        assert_eq!(v.key_id, "alice@ci");
        assert_eq!(v.ca_fingerprint, ca.public_key().fingerprint(HashAlg::Sha256).to_string());
        assert_eq!(v.valid_before, Some(((now_s() + 30 * DAY) * 1000) as Millis));
        assert_eq!(v.state, CertState::Valid);
        assert!(with_certificate(k, None).unwrap().certificate.is_none(), "removed");
    }

    #[test]
    fn reads_what_ssh_keygen_makes() {
        let ca_fp = "SHA256:Q30ImY22Re6OI2+vYlASfnI0FQa8DU5CTTc6DvbPqts";
        let ed = certificate_for(include_str!("../tests/certs/id_user.pub").trim(), include_str!("../tests/certs/id_user-cert.pub")).unwrap();
        let v = cert_view(&Certificate::from_openssh(&ed).unwrap(), now_ms());
        assert_eq!((v.key_id.as_str(), v.principals.clone(), v.valid_after, v.valid_before, v.ca_fingerprint.as_str(), v.state), ("forever@ci", vec!["deploy".to_string(), "root".to_string()], 0, None, ca_fp, CertState::Valid));
        let rsa = certificate_for(include_str!("../tests/certs/id_rsa_user.pub").trim(), include_str!("../tests/certs/id_rsa_user-cert.pub")).unwrap();
        let v = cert_view(&Certificate::from_openssh(&rsa).unwrap(), now_ms());
        assert_eq!((v.key_id.as_str(), v.ca_fingerprint.as_str()), ("rsa@ci", ca_fp));
        assert!(matches!(certificate_for(include_str!("../tests/certs/id_user.pub").trim(), include_str!("../tests/certs/id_rsa_user-cert.pub")), Err(Error::CertificateMismatch)));
    }

    #[test]
    fn a_certificate_of_another_key_or_not_one_at_all_is_refused() {
        let k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        let other = generate("q", KeyAlgorithm::Ed25519, None, false).unwrap();
        let ca = ca();
        let theirs = test_certificate(&other.public_key, &ca, &["u"], 0, u64::MAX, CertType::User);
        assert!(matches!(certificate_for(&k.public_key, &theirs), Err(Error::CertificateMismatch)));
        let host = test_certificate(&k.public_key, &ca, &["web.example"], 0, u64::MAX, CertType::Host);
        assert!(matches!(certificate_for(&k.public_key, &host), Err(Error::InvalidCertificate)), "a host's certificate");
        assert!(matches!(certificate_for(&k.public_key, &k.public_key), Err(Error::InvalidCertificate)), "a plain public key");
        assert!(matches!(certificate_for(&k.public_key, "hello"), Err(Error::InvalidCertificate)));
        // Its signature changed: it doesn't verify against the CA key it names.
        let ours = test_certificate(&k.public_key, &ca, &["u"], 0, u64::MAX, CertType::User);
        let mut bytes = Certificate::from_openssh(&ours).unwrap().to_bytes().unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        let tampered = Certificate::from_bytes(&bytes).unwrap().to_openssh().unwrap();
        assert!(matches!(certificate_for(&k.public_key, &tampered), Err(Error::InvalidCertificate)));
    }

    #[test]
    fn a_stored_certificate_of_another_key_is_not_used() {
        // A team's key comes from other people's devices: what it holds is checked when read.
        let mut k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        let other = generate("q", KeyAlgorithm::Ed25519, None, false).unwrap();
        k.certificate = Some(test_certificate(&other.public_key, &ca(), &["u"], 0, u64::MAX, CertType::User));
        assert!(certificate(&k).is_none());
        assert!(crate::model::KeyView::from(&k).certificate.is_none());
    }

    #[test]
    fn states_follow_the_validity() {
        let now = 1_000_000_000_000;
        let day = DAY as Millis * 1000;
        assert_eq!(cert_state(0, None, now), CertState::Valid, "forever");
        assert_eq!(cert_state(now + 1, None, now), CertState::NotYetValid);
        assert_eq!(cert_state(now, Some(now), now), CertState::Expired, "valid before, not at");
        assert_eq!(cert_state(0, Some(now + 7 * day), now), CertState::ExpiresSoon);
        assert_eq!(cert_state(0, Some(now + 8 * day), now), CertState::Valid);

        let k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        let ca = ca();
        let at = |after: u64, before: u64| Certificate::from_openssh(&test_certificate(&k.public_key, &ca, &[], after, before, CertType::User)).unwrap();
        assert!(cert_usable(&at(0, u64::MAX), now_ms()));
        assert!(cert_usable(&at(now_s() - DAY, now_s() + DAY), now_ms()), "expiring soon still logs in");
        assert!(!cert_usable(&at(now_s() - 2 * DAY, now_s() - DAY), now_ms()), "expired");
        assert!(!cert_usable(&at(now_s() + DAY, now_s() + 2 * DAY), now_ms()), "not yet");
        let v = cert_view(&at(0, u64::MAX), now_ms());
        assert_eq!((v.valid_after, v.valid_before, v.principals.len()), (0, None, 0), "always, forever, any user");
    }

    #[test]
    fn the_certificate_next_to_a_key_file_comes_with_it() {
        let dir = std::env::temp_dir().join(format!("detour-certfile-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        let ca = ca();
        let cert = test_certificate(&k.public_key, &ca, &["u"], 0, u64::MAX, CertType::User);
        let file = dir.join("id_ed25519");
        assert_eq!(certificate_file(&k, &file, None), None);
        std::fs::write(dir.join("id_ed25519-cert.pub"), format!("{cert}\n")).unwrap();
        assert_eq!(certificate_file(&k, &file, None).as_deref(), Some(cert.as_str()));
        // `CertificateFile` names another; one of another key there is passed over.
        let other = generate("q", KeyAlgorithm::Ed25519, None, false).unwrap();
        std::fs::write(dir.join("elsewhere.pub"), test_certificate(&other.public_key, &ca, &["u"], 0, u64::MAX, CertType::User)).unwrap();
        assert_eq!(certificate_file(&k, &file, Some(&dir.join("elsewhere.pub"))).as_deref(), Some(cert.as_str()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn generated_ed25519_roundtrips_through_import() {
        let k = generate("test", KeyAlgorithm::Ed25519, None, false).unwrap();
        assert!(k.public_key.starts_with("ssh-ed25519 "));
        assert!(k.fingerprint.starts_with("SHA256:"));
        assert!(!k.has_passphrase);
        let again = import("", &k.private_key, None, false).unwrap();
        assert_eq!(again.fingerprint, k.fingerprint);
        assert_eq!(again.name, "test");
    }

    #[test]
    fn passphrase_protects_stored_key() {
        let k = generate("p", KeyAlgorithm::Ed25519, Some("hunter2"), false).unwrap();
        assert!(k.has_passphrase);
        assert!(k.passphrase.is_none());
        assert!(is_encrypted(&k.private_key));
        assert!(matches!(unlock(&k, None), Err(Error::PassphraseRequired)));
        assert!(matches!(unlock(&k, Some("nope")), Err(Error::WrongPassphrase)));
        assert!(unlock(&k, Some("hunter2")).is_ok());
    }

    #[test]
    fn remembered_passphrase_unlocks_without_asking() {
        let k = generate("p", KeyAlgorithm::Ed25519, Some("pw"), true).unwrap();
        assert_eq!(k.passphrase.as_deref(), Some("pw"));
        assert!(unlock(&k, None).is_ok());
    }

    #[test]
    fn change_and_remove_passphrase() {
        let k = generate("p", KeyAlgorithm::Ed25519, Some("old"), false).unwrap();
        let k2 = change_passphrase(&k, Some("old"), Some("new"), false).unwrap();
        assert!(unlock(&k2, Some("new")).is_ok());
        let k3 = change_passphrase(&k2, Some("new"), None, false).unwrap();
        assert!(!k3.has_passphrase && !is_encrypted(&k3.private_key));
        assert_eq!(k3.fingerprint, k.fingerprint);
    }

    #[test]
    fn export_protects_plain_key_when_asked() {
        let k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        assert!(!is_encrypted(&export(&k, None).unwrap()));
        let file = export(&k, Some("file-pw")).unwrap();
        assert!(is_encrypted(&file));
        assert_eq!(import("", &file, Some("file-pw"), false).unwrap().fingerprint, k.fingerprint);
    }

    #[test]
    fn saved_key_files_never_overwrite_another_key() {
        let dir = std::env::temp_dir().join(format!("detour-keyfiles-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("id_ed25519"), "someone else's key").unwrap();
        let k = export(&generate("p", KeyAlgorithm::Ed25519, None, false).unwrap(), None).unwrap();
        let first = save_file(&dir, "id_ed25519", &k).unwrap();
        assert_eq!(first, dir.join("id_ed25519-2"));
        assert_eq!(std::fs::read_to_string(dir.join("id_ed25519")).unwrap(), "someone else's key");
        assert_eq!(save_file(&dir, "id_ed25519", &k).unwrap(), first, "the same key is reused");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn import_rejects_public_key_and_garbage() {
        let k = generate("p", KeyAlgorithm::Ed25519, None, false).unwrap();
        assert!(matches!(import("", &k.public_key, None, false), Err(Error::InvalidKey { .. })));
        assert!(matches!(import("", "hello", None, false), Err(Error::InvalidKey { .. })));
        let enc = generate("p", KeyAlgorithm::Ed25519, Some("x"), false).unwrap();
        assert!(matches!(import("", &enc.private_key, None, false), Err(Error::PassphraseRequired)));
    }
}
