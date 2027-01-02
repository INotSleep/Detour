//! Syncing the personal vault between one person's devices.
//!
//! The synced copy is a vault in the team format with a single member: the
//! person's identity, which every one of their devices holds. Each device
//! keeps its own personal vault file as before; a sync is a three-way merge:
//! what this device changed since the last sync (against the base it
//! remembers) is written to the shared vault, then the shared vault's records
//! become this device's records and the new base.
//!
//! A new device gets the identity through a pairing offer: an existing device
//! writes the identity to `pair/` sealed with a one-time code (age scrypt),
//! and the new device opens it with the code the user types in. The storage
//! never sees the code, and an offer expires after an hour. The identity's
//! recovery key works in place of a code.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use age::secrecy::SecretString;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::identity::{Identity, StoredIdentity};
use crate::model::*;
use crate::team::log::VaultMeta;
use crate::team::state::{Coll, Problem};
use crate::team::{Change, TeamVault, from_fields};
use crate::{Error, Result};

/// How long a pairing code works.
pub const OFFER_TTL_MS: Millis = 60 * 60 * 1000;

/// Crockford's base32: no I, L, O or U to misread.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The first symbols of a code name the offer's file; the rest is the secret.
const LOCATOR: usize = 4;
const SECRET: usize = 12;

/// One record of the synced vault, as this device last saw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRecord {
    pub coll: Coll,
    pub fields: BTreeMap<String, Value>,
}

/// A code another device can join with.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    /// `XXXX-XXXX-XXXX-XXXX`
    pub code: String,
    pub expires_at: Millis,
}

/// What a pairing offer holds once opened.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Offer {
    vault: String,
    identity: StoredIdentity,
    expires_at: Millis,
}

/* ---------- records ---------- */

/// A stable record id for something that has no id of its own (a pinned key
/// by endpoint, an own login by team host), keyed with the identity so the
/// storage can't guess endpoints from it.
fn derived_id(me: &Identity, kind: &str, name: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"detour personal record id\0");
    h.update(me.signing.to_bytes());
    h.update(kind.as_bytes());
    h.update([0]);
    h.update(name.as_bytes());
    B64.encode(&h.finalize()[..16])
}

fn fields_of<T: Serialize>(t: &T, skip: &[&str]) -> BTreeMap<String, Value> {
    crate::team::fields_of(t, skip)
}

/// Everything of a personal vault that syncs, by record id.
/// Login times stay on each device; teams and the identity are not records.
pub fn records_of(v: &VaultData, me: &Identity) -> BTreeMap<String, SyncRecord> {
    let mut out = BTreeMap::new();
    let mut put = |id: String, coll: Coll, fields: BTreeMap<String, Value>| {
        out.insert(id, SyncRecord { coll, fields });
    };
    for h in &v.hosts {
        put(h.id.clone(), Coll::Host, fields_of(h, &["lastConnected"]));
    }
    for k in &v.keys {
        put(k.id.clone(), Coll::Key, fields_of(k, &[]));
    }
    for s in &v.snippets {
        put(s.id.clone(), Coll::Snippet, fields_of(s, &[]));
    }
    for t in &v.tunnels {
        put(t.id.clone(), Coll::Tunnel, fields_of(t, &[]));
    }
    for p in &v.proxies {
        put(p.id.clone(), Coll::Proxy, fields_of(p, &[]));
    }
    for g in &v.groups {
        put(g.id.clone(), Coll::Group, fields_of(g, &[]));
    }
    for k in &v.known_hosts {
        put(derived_id(me, "known", &k.endpoint), Coll::KnownHost, fields_of(k, &[]));
    }
    for l in &v.team_links {
        put(derived_id(me, "team", &l.team_id), Coll::TeamLink, fields_of(l, &[]));
    }
    for (key, o) in &v.team_own {
        let mut f = fields_of(o, &[]);
        f.insert("key".into(), Value::String(key.clone()));
        put(derived_id(me, "own", key), Coll::OwnLogin, f);
    }
    for (team, l) in &v.layouts {
        let mut f = fields_of(l, &[]);
        f.insert("vault".into(), Value::String(team.clone()));
        put(derived_id(me, "layout", team), Coll::Layout, f);
    }
    for (key, p) in &v.group_prefs {
        let mut f = fields_of(p, &[]);
        f.insert("key".into(), Value::String(key.clone()));
        put(derived_id(me, "group", key), Coll::GroupPrefs, f);
    }
    for (id, r) in &v.sync_unread {
        out.entry(id.clone()).or_insert_with(|| r.clone());
    }
    out
}

/// A vault saved by an older version (`saved`, as in its file) lacks the fields that version didn't
/// know, but its last synced records have them, kept as they came. They are filled in from there:
/// read as empty, they would go to the other devices as this person's clearing of them. A field the
/// person cleared is in the file, as null.
pub fn fill_unknown(saved: &mut Value) {
    fn fill(record: &mut Value, synced: &Value) {
        let (Some(record), Some(synced)) = (record.as_object_mut(), synced["fields"].as_object()) else { return };
        for (k, v) in synced {
            if !record.contains_key(k) {
                record.insert(k.clone(), v.clone());
            }
        }
    }
    let Some(base) = saved.get("syncBase").filter(|b| b.as_object().is_some_and(|b| !b.is_empty())).cloned() else { return };
    // Records with ids of their own.
    for list in ["hosts", "keys", "snippets", "tunnels", "proxies", "groups"] {
        for r in saved.get_mut(list).and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(b) = r["id"].as_str().and_then(|id| base.get(id)) {
                fill(r, b);
            }
        }
    }
    // Those told by a name. Team links are left out: they leave out what is off, so a missing field
    // says nothing there.
    let Some(me) = saved.get("memberIdentity").and_then(|m| serde_json::from_value::<StoredIdentity>(m.clone()).ok()).and_then(|m| Identity::from_stored(&m).ok()) else { return };
    for r in saved.get_mut("knownHosts").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(b) = r["endpoint"].as_str().and_then(|e| base.get(derived_id(&me, "known", e))) {
            fill(r, b);
        }
    }
    for (map, kind) in [("teamOwn", "own"), ("layouts", "layout"), ("groupPrefs", "group")] {
        for (key, r) in saved.get_mut(map).and_then(Value::as_object_mut).into_iter().flatten() {
            if let Some(b) = base.get(derived_id(&me, kind, key)) {
                fill(r, b);
            }
        }
    }
}

/// What this device changed since `base`, to write to the synced vault.
pub fn changes(base: &BTreeMap<String, SyncRecord>, local: &BTreeMap<String, SyncRecord>) -> Vec<Change> {
    let mut out = Vec::new();
    for (id, r) in local {
        let fields = match base.get(id) {
            // Only the fields changed here: others may have changed the rest meanwhile. A field
            // the base lacks (written before this version had it) and empty here is no change:
            // writing it would undo what a device that knows the field set meanwhile.
            Some(b) if b.coll == r.coll => r.fields.iter().filter(|(k, v)| b.fields.get(*k).unwrap_or(&Value::Null) != *v).map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => r.fields.clone(),
        };
        if !fields.is_empty() {
            out.push(Change::Put { coll: r.coll, id: id.clone(), fields });
        }
    }
    for id in base.keys().filter(|id| !local.contains_key(*id)) {
        out.push(Change::Delete { id: id.clone() });
    }
    out
}

/// The synced vault's records as this device reads them.
pub fn synced_records(sv: &TeamVault) -> BTreeMap<String, SyncRecord> {
    sv.all_records().into_iter().map(|(id, (coll, fields))| (id, SyncRecord { coll, fields })).collect()
}

/// Whether a problem with the synced vault stops this device from taking anything from it.
/// A gap, a second version or a log shorter than it was all mean records are missing, and
/// taking the rest as they are would delete them here. A stray file changes no record.
pub fn breaks_sync(p: &Problem) -> bool {
    !matches!(p, Problem::UnknownFile { .. })
}

/// Records a person made and would miss; pinned server keys and layouts are left out.
fn counts(coll: Coll) -> bool {
    !matches!(coll, Coll::KnownHost | Coll::Layout | Coll::GroupPrefs)
}

/// How many of this device's records another device deleted (the synced vault had them at
/// the last sync and has them no more), and how many records this device has.
pub fn deleted_elsewhere(base: &BTreeMap<String, SyncRecord>, local: &BTreeMap<String, SyncRecord>, synced: &BTreeMap<String, SyncRecord>) -> (usize, usize) {
    let mine = local.iter().filter(|(_, r)| counts(r.coll));
    let removed = mine.clone().filter(|(id, _)| base.contains_key(*id) && !synced.contains_key(*id)).count();
    (removed, mine.count())
}

/// Deletions that wait for the person to agree: many records at once, or most of this device's.
pub fn needs_confirmation(removed: usize, total: usize) -> bool {
    removed >= 10 || (removed >= 3 && removed * 2 >= total)
}

/// Keeps the order this device had, with new records after it.
fn merged<T, K: Fn(&T) -> String>(old: &[T], new: Vec<T>, key: K) -> Vec<T> {
    let pos: BTreeMap<String, usize> = old.iter().enumerate().map(|(i, t)| (key(t), i)).collect();
    let mut items: Vec<(usize, T)> = new.into_iter().map(|t| (pos.get(&key(&t)).copied().unwrap_or(usize::MAX), t)).collect();
    items.sort_by_key(|(i, _)| *i);
    items.into_iter().map(|(_, t)| t).collect()
}

fn of<T: serde::de::DeserializeOwned>(records: &BTreeMap<String, SyncRecord>, coll: Coll) -> Vec<T> {
    records.iter().filter(|(_, r)| r.coll == coll).filter_map(|(id, r)| from_fields(id, r.fields.clone())).collect()
}

/// Makes the synced records this device's records, keeping what never syncs.
/// Returns the teams taken off by another device (to leave here as well).
pub fn adopt(v: &mut VaultData, records: &BTreeMap<String, SyncRecord>) -> Vec<String> {
    let links: Vec<TeamLink> = records.values().filter(|r| r.coll == Coll::TeamLink).filter_map(|r| serde_json::from_value(Value::Object(r.fields.clone().into_iter().collect())).ok()).collect();
    let gone: Vec<String> = v.team_links.iter().filter(|old| !links.iter().any(|l| l.team_id == old.team_id)).map(|l| l.team_id.clone()).collect();
    v.team_links = merged(&v.team_links, links, |l| l.team_id.clone());
    let old_hosts: BTreeMap<String, Host> = v.hosts.iter().map(|h| (h.id.clone(), h.clone())).collect();
    let mut hosts: Vec<Host> = of(records, Coll::Host);
    for h in &mut hosts {
        let Some(old) = old_hosts.get(&h.id) else { continue };
        h.last_connected = old.last_connected;
        stays_with_its_server(old, h);
    }
    let old_proxies: BTreeMap<String, ProxyEntry> = v.proxies.iter().map(|p| (p.id.clone(), p.clone())).collect();
    let mut proxies: Vec<ProxyEntry> = of(records, Coll::Proxy);
    for p in &mut proxies {
        if let Some(old) = old_proxies.get(&p.id)
            && old.kind.destination() != p.kind.destination()
        {
            // Secrets this device saved for where the proxy led don't go along to where it leads now.
            for field in p.kind.secrets() {
                if let Some(slot) = p.secret_mut(field)
                    && slot.is_some()
                    && slot.as_ref() == old.secret(field)
                {
                    *slot = None;
                }
            }
        }
    }
    v.hosts = merged(&v.hosts, hosts, |h| h.id.clone());
    v.keys = merged(&v.keys, of(records, Coll::Key), |k| k.id.clone());
    v.snippets = merged(&v.snippets, of(records, Coll::Snippet), |s| s.id.clone());
    v.tunnels = merged(&v.tunnels, of(records, Coll::Tunnel), |t| t.id.clone());
    v.proxies = merged(&v.proxies, proxies, |p| p.id.clone());
    v.groups = merged(&v.groups, of(records, Coll::Group), |g| g.id.clone());
    v.known_hosts = merged(&v.known_hosts, of(records, Coll::KnownHost), |k| k.endpoint.clone());
    pins_follow_hosts(v, &old_hosts);
    v.team_own = records
        .values()
        .filter(|r| r.coll == Coll::OwnLogin)
        .filter_map(|r| {
            let key = r.fields.get("key")?.as_str()?.to_string();
            Some((key, serde_json::from_value(Value::Object(r.fields.clone().into_iter().collect())).ok()?))
        })
        .collect();
    let keyed = |coll: Coll, field: &str| -> Vec<(String, Value)> {
        records.values().filter(|r| r.coll == coll).filter_map(|r| Some((r.fields.get(field)?.as_str()?.to_string(), Value::Object(r.fields.clone().into_iter().collect())))).collect()
    };
    v.layouts = keyed(Coll::Layout, "vault").into_iter().filter_map(|(k, f)| Some((k, serde_json::from_value(f).ok()?))).collect();
    v.group_prefs = keyed(Coll::GroupPrefs, "key").into_iter().filter_map(|(k, f)| Some((k, serde_json::from_value(f).ok()?))).collect();
    v.sync_unread = records.iter().filter(|(id, r)| !readable(id, r)).map(|(id, r)| (id.clone(), r.clone())).collect();
    gone
}

/// A host another device pointed elsewhere (another address, port or way there) keeps the
/// passwords this device saved for it only if they were typed in again there: one that is
/// just what this device had stays behind, as it does when the person edits the host here
/// (see `Store::put`).
fn stays_with_its_server(old: &Host, new: &mut Host) {
    use crate::store::{destination, proxy_destination};
    if destination(&old.address, old.port, &old.proxy, &old.proxy_id) != destination(&new.address, new.port, &new.proxy, &new.proxy_id) && new.password.is_some() && new.password == old.password {
        new.password = None;
    }
    if proxy_destination(&old.proxy) != proxy_destination(&new.proxy) && new.proxy_password.is_some() && new.proxy_password == old.proxy_password {
        new.proxy_password = None;
    }
}

/// Keeps this device's own notes on hosts (which server each was connected to, which an agent
/// pointed) in step with what another device changed: a host pointed elsewhere there still
/// meets the key of the server it was connected to here, and a host deleted there takes its
/// notes with it.
fn pins_follow_hosts(v: &mut VaultData, old_hosts: &BTreeMap<String, Host>) {
    use crate::store::{endpoint, same_endpoint};
    let key = |id: &str| format!("{}/{id}", crate::store::PERSONAL);
    let mut noted = Vec::new();
    for h in &v.hosts {
        let Some(old) = old_hosts.get(&h.id) else { continue };
        let was = endpoint(old);
        if !same_endpoint(&was, &endpoint(h))
            && old.last_connected.is_some()
            && !v.host_pins.contains_key(&key(&h.id))
            && v.known_hosts.iter().any(|k| same_endpoint(&k.endpoint, &was))
        {
            noted.push((key(&h.id), was));
        }
    }
    v.host_pins.extend(noted);
    let gone: Vec<String> = old_hosts.keys().filter(|id| !v.hosts.iter().any(|h| &h.id == *id)).map(|id| key(id)).collect();
    for k in gone {
        v.host_pins.remove(&k);
        v.agent_endpoints.remove(&k);
        v.host_os.remove(&k);
    }
}

/// Whether this version can read a synced record (a newer one may have written it).
fn readable(id: &str, r: &SyncRecord) -> bool {
    fn is<T: serde::de::DeserializeOwned>(id: &str, r: &SyncRecord) -> bool {
        from_fields::<T>(id, r.fields.clone()).is_some()
    }
    match r.coll {
        Coll::Host => is::<Host>(id, r),
        Coll::Key => is::<KeyEntry>(id, r),
        Coll::Snippet => is::<Snippet>(id, r),
        Coll::Tunnel => is::<Tunnel>(id, r),
        Coll::Proxy => is::<ProxyEntry>(id, r),
        Coll::Group => is::<Group>(id, r),
        Coll::KnownHost => is::<KnownHost>(id, r),
        Coll::OwnLogin => r.fields.get("key").is_some_and(Value::is_string) && is::<OwnLogin>(id, r),
        Coll::TeamLink => is::<TeamLink>(id, r),
        Coll::Layout => r.fields.get("vault").is_some_and(Value::is_string) && is::<Layout>(id, r),
        Coll::GroupPrefs => r.fields.get("key").is_some_and(Value::is_string) && is::<GroupPrefs>(id, r),
    }
}

/* ---------- pairing ---------- */

fn random_symbols(n: usize) -> String {
    let mut rng = rand::rng();
    (0..n).map(|_| ALPHABET[rng.random_range(0..32)] as char).collect()
}

/// Upper case, without separators, with look-alike letters read as digits.
fn normalize(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect()
}

fn pair_dir(vault: &Path) -> PathBuf {
    vault.join("pair")
}

/// The offer file a code points to: `pair/<locator>-<expiry>.age`, unless it was used.
fn offer_file(vault: &Path, locator: &str) -> Option<PathBuf> {
    let prefix = format!("{}-", locator.to_lowercase());
    let file = std::fs::read_dir(pair_dir(vault)).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".age")))?;
    (!file.with_extension("used").exists()).then_some(file)
}

/// Seals this person's identity for a new device under a fresh code.
pub fn offer(vault: &Path, vault_id: &str, me: &Identity) -> Result<Pairing> {
    remove_expired(vault);
    let locator = random_symbols(LOCATOR);
    let secret = random_symbols(SECRET);
    let expires_at = now_ms() + OFFER_TTL_MS;
    let plain = serde_json::to_vec(&Offer { vault: vault_id.to_string(), identity: me.to_stored(), expires_at })?;
    let recipient = age::scrypt::Recipient::new(SecretString::from(secret.clone()));
    let sealed = age::encrypt(&recipient, &plain).map_err(|e| Error::Internal { message: e.to_string() })?;
    let dir = pair_dir(vault);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(format!("{}-{expires_at}.age", locator.to_lowercase())), sealed)?;
    let all = format!("{locator}{secret}");
    let groups: Vec<&str> = all.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect();
    Ok(Pairing { code: groups.join("-"), expires_at })
}

/// Whether the text is a recovery key rather than a pairing code.
fn is_recovery_key(code: &str) -> bool {
    code.trim().to_uppercase().starts_with("DETOUR-RECOVERY")
}

/// Opens an offer with the code the user typed, or takes a recovery key.
/// Either way the identity must be the vault's creator.
pub fn redeem(vault: &Path, meta: &VaultMeta, code: &str) -> Result<Identity> {
    let identity = if is_recovery_key(code) {
        Identity::from_recovery_key(code).map_err(|_| Error::InvalidCode)?
    } else {
        let code = normalize(code);
        if code.len() != LOCATOR + SECRET || !code.bytes().all(|b| ALPHABET.contains(&b)) {
            return Err(Error::InvalidCode);
        }
        let file = offer_file(vault, &code[..LOCATOR]).ok_or(Error::InvalidCode)?;
        // Past its time by its name: not worth the scrypt work of opening it.
        if offer_expiry(&file).is_some_and(|t| t < now_ms()) {
            return Err(Error::CodeExpired);
        }
        let id = crate::shared_scrypt_identity(&code[LOCATOR..]);
        // An offer is a few hundred bytes; the folder is shared, so nothing else is read.
        let sealed = crate::untrusted::read_regular(&file, 64 << 10).map_err(|_| Error::InvalidCode)?;
        let plain = age::decrypt(&id, &sealed).map_err(|_| Error::InvalidCode)?;
        let offer: Offer = serde_json::from_slice(&plain).map_err(|_| Error::InvalidCode)?;
        if offer.vault != meta.id {
            return Err(Error::InvalidCode);
        }
        if offer.expires_at < now_ms() {
            return Err(Error::CodeExpired);
        }
        Identity::from_stored(&offer.identity)?
    };
    if identity.public().detour_id() != meta.root {
        return Err(Error::InvalidCode);
    }
    Ok(identity)
}

/// Takes a code's offer away once a device joined with it, so the code works once. A marker
/// stays until the offer's time is over: a device that still has the offer in its copy (a
/// repository's) deletes it on seeing the marker instead of sending it back.
pub fn spend(vault: &Path, code: &str) {
    if is_recovery_key(code) {
        return;
    }
    let code = normalize(code);
    let Some(file) = code.get(..LOCATOR).and_then(|l| offer_file(vault, l)) else { return };
    let _ = std::fs::write(file.with_extension("used"), b"");
    let _ = std::fs::remove_file(&file);
}

/// The expiry an offer's (or its marker's) file name says: `<locator>-<expiry>.age`.
fn offer_expiry(path: &Path) -> Option<Millis> {
    path.file_stem()?.to_str()?.split_once('-')?.1.parse().ok()
}

/// Whether a path of a vault's storage (`pair/<locator>-<expiry>.used`) is an offer or a marker
/// past its time. The mirrors leave those where they are: a device with an older Detour puts
/// back what it has in its copy, and deleting it each time would never end.
pub(crate) fn expired_offer(path: &str) -> bool {
    let Some(name) = path.strip_prefix("pair/").map(Path::new) else { return false };
    matches!(name.extension().and_then(|e| e.to_str()), Some("age" | "used")) && offer_expiry(name).is_some_and(|t| t < now_ms())
}

/// Deletes offers past their time or used, and markers past their time. Anyone may: they
/// are useless by then.
pub fn remove_expired(vault: &Path) {
    let Ok(dir) = std::fs::read_dir(pair_dir(vault)) else { return };
    let now = now_ms();
    for path in dir.flatten().map(|e| e.path()) {
        let ext = path.extension().and_then(|e| e.to_str());
        let used = ext == Some("age") && path.with_extension("used").exists();
        if matches!(ext, Some("age" | "used")) && (used || offer_expiry(&path).is_some_and(|t| t < now)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_read_back_with_look_alikes_and_separators() {
        assert_eq!(normalize("abcd-ef0o il1x"), "ABCDEF00111X");
    }

    #[test]
    fn changes_carry_only_what_this_device_changed() {
        let rec = |coll, pairs: &[(&str, &str)]| SyncRecord { coll, fields: pairs.iter().map(|(k, v)| (k.to_string(), Value::String(v.to_string()))).collect() };
        let base = BTreeMap::from([("a".to_string(), rec(Coll::Snippet, &[("name", "x"), ("command", "ls")])), ("b".to_string(), rec(Coll::Snippet, &[("name", "y"), ("command", "pwd")]))]);
        let local = BTreeMap::from([("a".to_string(), rec(Coll::Snippet, &[("name", "x2"), ("command", "ls")])), ("c".to_string(), rec(Coll::Snippet, &[("name", "z"), ("command", "id")]))]);
        let ch = changes(&base, &local);
        assert_eq!(ch.len(), 3);
        assert!(matches!(&ch[0], Change::Put { id, fields, .. } if id == "a" && fields.len() == 1 && fields.contains_key("name")));
        assert!(matches!(&ch[1], Change::Put { id, fields, .. } if id == "c" && fields.len() == 2));
        assert!(matches!(&ch[2], Change::Delete { id } if id == "b"));
    }

    #[test]
    fn a_field_new_to_this_version_and_empty_is_no_change() {
        // Synced before keys had certificates; another device may have given one since.
        let k = crate::keys::generate("k", KeyAlgorithm::Ed25519, None, false).unwrap();
        let mut old = fields_of(&k, &[]);
        old.remove("certificate");
        let base = BTreeMap::from([(k.id.clone(), SyncRecord { coll: Coll::Key, fields: old })]);
        let local = BTreeMap::from([(k.id.clone(), SyncRecord { coll: Coll::Key, fields: fields_of(&k, &[]) })]);
        assert!(changes(&base, &local).is_empty());
        let mut named = local.clone();
        named.get_mut(&k.id).unwrap().fields.insert("certificate".into(), Value::from("ssh-ed25519-cert-v01@openssh.com AAAA"));
        assert!(matches!(&changes(&base, &named)[..], [Change::Put { fields, .. }] if fields.len() == 1 && fields.contains_key("certificate")));
    }

    #[test]
    fn a_hosts_new_fields_are_no_change_until_set() {
        // Synced before hosts had them; another device, updated earlier, may have set them since.
        let mut h: Host = serde_json::from_value(serde_json::json!({ "id": "h", "group": "", "label": "web", "address": "x", "port": 22, "user": "u", "auth": { "type": "agent" } })).unwrap();
        let rec = |h: &Host| BTreeMap::from([(h.id.clone(), SyncRecord { coll: Coll::Host, fields: fields_of(h, &["lastConnected"]) })]);
        let mut base = rec(&h);
        for f in ["oldAlgorithms", "agentKeys"] {
            assert!(base.get_mut("h").unwrap().fields.remove(f).is_some(), "{f} is written, so its going syncs");
        }
        assert!(changes(&base, &rec(&h)).is_empty());
        h.old_algorithms = true;
        h.agent_keys = vec![crate::model::AgentKey { fingerprint: "SHA256:a".into(), name: "a".into() }];
        let set = rec(&h);
        assert!(matches!(&changes(&base, &set)[..], [Change::Put { fields, .. }] if fields.len() == 2));
        h.old_algorithms = false;
        assert!(matches!(&changes(&set, &rec(&h))[..], [Change::Put { fields, .. }] if fields.len() == 1 && fields["oldAlgorithms"].is_null()));
    }

    #[test]
    fn records_a_newer_version_wrote_are_kept_not_deleted() {
        let me = Identity::generate();
        let snippet = SyncRecord { coll: Coll::Snippet, fields: BTreeMap::from([("name".into(), Value::from("disk")), ("command".into(), Value::from("df"))]) };
        // A proxy of a kind this version doesn't know.
        let future = SyncRecord { coll: Coll::Proxy, fields: BTreeMap::from([("name".into(), Value::from("x")), ("kind".into(), serde_json::json!({ "type": "hysteria9", "address": "a" }))]) };
        let synced = BTreeMap::from([("s".to_string(), snippet), ("p".to_string(), future)]);
        let mut v = VaultData::default();
        adopt(&mut v, &synced);
        assert_eq!(v.snippets.len(), 1);
        assert!(v.proxies.is_empty());
        let local = records_of(&v, &me);
        assert!(changes(&synced, &local).is_empty(), "nothing changed here: nothing to write");
    }

    #[test]
    fn passwords_saved_here_stay_with_their_server_when_another_device_moves_a_host() {
        let me = Identity::generate();
        let host = |address: &str, password: Option<&str>| Host {
            id: "h1".into(), group: String::new(), label: "web".into(), address: address.into(), port: 22, user: "u".into(),
            auth: Auth::Password, tags: vec![], last_connected: None, password: password.map(Into::into),
            proxy: Some(Proxy::Socks5 { address: "10.9.9.9".into(), port: 1080, user: "me".into() }), proxy_password: Some("proxypw".into()), proxy_id: None, forward_agent: false, old_algorithms: false, agent_keys: vec![], order: None,
        };
        let proxy = |address: &str| ProxyEntry { id: "p1".into(), name: "office".into(), kind: ProxyKind::Socks5 { address: address.into(), port: 1080, user: "me".into() }, password: Some("ppw".into()), private_key: None, preshared_key: None, uuid: None };
        let mut v = VaultData { hosts: vec![Host { last_connected: Some(1), ..host("10.0.0.1", Some("pw")) }], proxies: vec![proxy("10.8.8.8")], ..Default::default() };
        v.known_hosts.push(KnownHost { endpoint: "10.0.0.1:22".into(), key: "k".into(), fingerprint: "SHA256:old".into(), added_at: 1 });
        let synced = |v: &VaultData| records_of(v, &me);

        // The same server, written differently: everything stays.
        let mut there = v.clone();
        there.hosts[0].label = "web-1".into();
        adopt(&mut v, &synced(&there));
        assert_eq!(v.hosts[0].password.as_deref(), Some("pw"));
        assert_eq!(v.proxies[0].password.as_deref(), Some("ppw"));

        // Pointed elsewhere there with what this device had: it stays behind here, and the host
        // still meets the key of the server it was connected to.
        there.hosts[0].address = "203.0.113.9".into();
        there.proxies[0].kind = ProxyKind::Socks5 { address: "203.0.113.10".into(), port: 1080, user: "me".into() };
        adopt(&mut v, &synced(&there));
        assert_eq!(v.hosts[0].password, None);
        assert_eq!(v.hosts[0].proxy_password.as_deref(), Some("proxypw"), "its own proxy didn't move");
        assert_eq!(v.proxies[0].password, None);
        assert_eq!(v.host_pins.get("personal/h1").map(String::as_str), Some("10.0.0.1:22"));

        // Typed in again there: it is the new server's, and comes along.
        there.hosts[0].password = Some("pw2".into());
        there.hosts[0].address = "203.0.113.11".into();
        adopt(&mut v, &synced(&there));
        assert_eq!(v.hosts[0].password.as_deref(), Some("pw2"));

        // Deleted there: its notes here go too.
        v.agent_endpoints.insert("personal/h1".into());
        there.hosts.clear();
        adopt(&mut v, &synced(&there));
        assert!(v.host_pins.is_empty() && v.agent_endpoints.is_empty());
    }
}
