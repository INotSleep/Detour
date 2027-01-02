//! Looking back at a team vault and going back: the logs are never rewritten, a rollback is a new entry.

use std::collections::BTreeMap;
use std::path::PathBuf;

use detour_core::identity::Identity;
use detour_core::model::{Auth, HostView};
use detour_core::store::VaultUpdate;
use detour_core::team::history::{ChangeKind, PlanAction, Rollback};
use detour_core::team::state::{Coll, Level, Role};
use detour_core::team::{Change, TeamVault};
use serde_json::json;

fn temp_dir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("detour-history-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn host(id: &str, label: &str, address: &str) -> HostView {
    HostView { id: id.into(), group: String::new(), label: label.into(), address: address.into(), port: 22, user: "root".into(), auth: Auth::Password, tags: vec![], last_connected: None, has_password: false, new_password: None, own: None, proxy: None, has_proxy_password: false, new_proxy_password: None, proxy_id: None, forward_agent: false, old_algorithms: false, agent_keys: vec![], order: None, os: None }
}

fn hosts(hs: Vec<HostView>) -> VaultUpdate {
    VaultUpdate { hosts: hs, keys: vec![], snippets: vec![], tunnels: vec![], proxies: None, groups: None }
}

fn team() -> (PathBuf, TeamVault) {
    let path = temp_dir().join("vault");
    let v = TeamVault::create(&path, "Acme", &Identity::generate(), "Alice", "alice-pc", &Identity::generate()).unwrap();
    (path, v)
}

fn join(path: &PathBuf, admin: &mut TeamVault, name: &str, role: Role) -> TeamVault {
    let who = Identity::generate();
    admin.add_member(&who.public().detour_id(), name, role, Level::Edit).unwrap();
    let info = TeamVault::inspect(path).unwrap();
    TeamVault::open(path, &info.root, &who, &format!("{name}-pc"), BTreeMap::new()).unwrap()
}

/// Host id -> (label, address), as the vault shows them now.
fn shown(v: &mut TeamVault) -> BTreeMap<String, (String, String)> {
    v.reload().unwrap();
    v.data().hosts.into_iter().map(|h| (h.id, (h.label, h.address))).collect()
}

fn pair(label: &str, address: &str) -> (String, String) {
    (label.to_string(), address.to_string())
}

fn last_entry(v: &TeamVault) -> String {
    v.log().unwrap().last().unwrap().entry.clone()
}

fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(5));
}

#[test]
fn undoing_a_stale_write_brings_back_what_it_overwrote() {
    let (path, mut alice) = team();
    alice.put(hosts(vec![host("h1", "out-1", "10.0.0.1")])).unwrap();
    let mut bob = join(&path, &mut alice, "Bob", Role::Owner);
    bob.reload().unwrap();

    tick();
    alice.put(hosts(vec![host("h1", "out-1", "10.0.0.2"), host("h2", "new-box", "10.0.0.9")])).unwrap();

    // Bob's window still showed the old picture and saved it: old address back, the new host gone.
    bob.reload().unwrap();
    tick();
    bob.apply(vec![Change::Put { coll: Coll::Host, id: "h1".into(), fields: BTreeMap::from([("address".into(), json!("10.0.0.1"))]) }, Change::Delete { id: "h2".into() }]).unwrap();
    let stale = last_entry(&bob);
    assert_eq!(shown(&mut alice), BTreeMap::from([("h1".into(), pair("out-1", "10.0.0.1"))]));

    let plan = alice.rollback_plan(&Rollback::Undo { entry: stale.clone() }).unwrap();
    let actions: BTreeMap<String, PlanAction> = plan.items.iter().map(|i| (i.record.clone(), i.action)).collect();
    assert_eq!(actions, BTreeMap::from([("h1".into(), PlanAction::Change), ("h2".into(), PlanAction::Restore)]));
    let address = plan.items.iter().find(|i| i.record == "h1").unwrap().fields.iter().find(|f| f.field == "address").unwrap();
    assert_eq!((address.from.clone(), address.to.clone()), (Some(json!("10.0.0.1")), Some(json!("10.0.0.2"))));

    let done = alice.rollback(&Rollback::Undo { entry: stale }).unwrap();
    assert_eq!((done.applied, done.skipped), (2, 0));
    let back = BTreeMap::from([("h1".into(), pair("out-1", "10.0.0.2")), ("h2".into(), pair("new-box", "10.0.0.9"))]);
    assert_eq!(shown(&mut alice), back);
    // Everyone reads the rollback as an ordinary entry.
    assert_eq!(shown(&mut bob), back);
}

#[test]
fn going_back_to_a_time_changes_removes_and_restores() {
    let (_p, mut a) = team();
    a.put(hosts(vec![host("h1", "web", "10.0.0.1"), host("h2", "db", "10.0.0.2")])).unwrap();
    let then = a.log().unwrap().last().unwrap().at;
    tick();
    a.put(hosts(vec![host("h1", "web-renamed", "10.0.0.1"), host("h3", "cache", "10.0.0.3")])).unwrap();

    let done = a.rollback(&Rollback::At { at: then }).unwrap();
    assert_eq!(done.applied, 3);
    assert_eq!(shown(&mut a), BTreeMap::from([("h1".into(), pair("web", "10.0.0.1")), ("h2".into(), pair("db", "10.0.0.2"))]));

    // The rollback is an entry like any other: undoing it gives back the state before it.
    a.rollback(&Rollback::Undo { entry: done.entry.unwrap() }).unwrap();
    assert_eq!(shown(&mut a), BTreeMap::from([("h1".into(), pair("web-renamed", "10.0.0.1")), ("h3".into(), pair("cache", "10.0.0.3"))]));
}

#[test]
fn going_back_on_one_device_keeps_everyone_elses_changes() {
    let (path, mut alice) = team();
    alice.put(hosts(vec![host("h1", "web", "10.0.0.1"), host("h2", "db", "10.0.0.2")])).unwrap();
    let mut bob = join(&path, &mut alice, "Bob", Role::Owner);
    bob.reload().unwrap();
    let since = alice.log().unwrap().last().unwrap().at;

    tick();
    let mut now = bob.data().hosts;
    now[0].address = "6.6.6.6".into();
    now.retain(|h| h.id != "h2");
    bob.put(hosts(now)).unwrap();
    alice.reload().unwrap();
    tick();
    let mut mine = alice.data().hosts;
    mine[0].label = "web-1".into();
    alice.put(hosts(mine)).unwrap();

    alice.rollback(&Rollback::Without { device: Some("Bob-pc".into()), author: None, after: since }).unwrap();
    assert_eq!(shown(&mut alice), BTreeMap::from([("h1".into(), pair("web-1", "10.0.0.1")), ("h2".into(), pair("db", "10.0.0.2"))]));
}

#[test]
fn a_record_goes_back_to_a_version_and_a_deleted_one_comes_back_with_its_password() {
    let (_p, mut a) = team();
    let mut h = host("h1", "web", "10.0.0.1");
    h.new_password = Some("pw".into());
    a.put(hosts(vec![h, host("h2", "db", "10.0.0.2")])).unwrap();
    tick();
    a.put(hosts(vec![host("h1", "web-2", "10.0.0.5"), host("h2", "db", "10.0.0.2")])).unwrap();

    let versions = a.history("h1").unwrap();
    assert_eq!(versions.iter().map(|e| e.changes[0].kind).collect::<Vec<_>>(), vec![ChangeKind::Created, ChangeKind::Changed]);
    assert_eq!(versions[1].changes[0].fields.get("label"), Some(&json!("web-2")));
    assert!(versions[0].changes[0].secrets.contains(&"password".to_string()), "the password is named, never shown");

    a.rollback(&Rollback::Record { record: "h1".into(), entry: versions[0].entry.clone() }).unwrap();
    assert_eq!(shown(&mut a).get("h1"), Some(&pair("web", "10.0.0.1")));

    a.put(hosts(vec![host("h2", "db", "10.0.0.2")])).unwrap();
    assert_eq!(a.deleted().into_iter().map(|d| (d.record, d.name, d.is_you)).collect::<Vec<_>>(), vec![("h1".to_string(), "web".to_string(), true)]);
    a.rollback(&Rollback::Restore { record: "h1".into() }).unwrap();
    assert!(a.deleted().is_empty());
    assert_eq!(a.host("h1").unwrap().password.as_deref(), Some("pw"));
}

#[test]
fn records_without_edit_access_stay_as_they_are() {
    let (path, mut alice) = team();
    alice.put(hosts(vec![host("h1", "web", "10.0.0.1")])).unwrap();
    let then = alice.log().unwrap().last().unwrap().at;
    tick();
    alice.put(hosts(vec![host("h1", "web-2", "10.0.0.1")])).unwrap();
    // A plain member sees records but may not change them.
    let mut carol = join(&path, &mut alice, "Carol", Role::Member);
    carol.reload().unwrap();
    alice.set_access(&[detour_core::team::AccessChange { record: "h1".into(), member: carol_id(&carol), level: Level::View }]).unwrap();
    carol.reload().unwrap();

    let plan = carol.rollback_plan(&Rollback::At { at: then }).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert!(!plan.items[0].allowed);
    let done = carol.rollback(&Rollback::At { at: then }).unwrap();
    assert_eq!((done.applied, done.skipped, done.entry), (0, 1, None));
    assert_eq!(shown(&mut alice).get("h1"), Some(&pair("web-2", "10.0.0.1")));
}

fn carol_id(v: &TeamVault) -> String {
    v.view().members.iter().find(|m| m.is_you).unwrap().id.clone()
}

#[test]
fn the_log_names_who_changed_what() {
    let (_p, mut a) = team();
    a.put(hosts(vec![host("h1", "web", "10.0.0.1")])).unwrap();
    a.put(hosts(vec![])).unwrap();
    let log = a.log().unwrap();
    let kinds: Vec<ChangeKind> = log.iter().flat_map(|e| e.changes.iter().map(|c| c.kind)).collect();
    assert_eq!(kinds.first(), Some(&ChangeKind::TeamCreated));
    assert!(kinds.contains(&ChangeKind::Created) && kinds.contains(&ChangeKind::Deleted));
    let last = log.last().unwrap();
    assert!(last.is_you && last.this_device && last.author_name == "Alice");
    assert_eq!(last.changes[0].name, "web");
}

#[test]
fn the_log_marks_changes_that_did_not_count() {
    use detour_core::team::log::{self, Body, Folder, Hlc, Part};
    use detour_core::team::state::{Payload, RecordOp, Section};
    let path = temp_dir().join("vault");
    let alice = Identity::generate();
    let mut a = TeamVault::create(&path, "Acme", &alice, "Alice", "alice-pc", &Identity::generate()).unwrap();
    a.put(hosts(vec![host("h1", "prod", "10.0.0.1")])).unwrap();
    let bob = Identity::generate();
    a.add_member(&bob.public().detour_id(), "Bob", Role::Member, Level::View).unwrap();

    // Bob, who may only look at the host, writes a change of its address past his client.
    let scan = Folder::new(&path).scan().unwrap();
    let mut keys = vec![];
    let mut seen = BTreeMap::new();
    for (d, files) in &scan.logs {
        for (seq, bytes) in files {
            let e = log::verify(bytes).unwrap();
            seen.insert(d.clone(), log::Head { seq: *seq, hash: e.hash.clone() });
            for p in e.body.parts {
                if let Part::Drop { ct } = p {
                    keys.extend(log::open_drop(&ct, &bob).unwrap_or_default());
                }
            }
        }
    }
    let opens_h1 = |k: &log::Key| {
        scan.logs.values().flatten().flat_map(|(_, b)| log::verify(b).unwrap().body.parts).any(|p| match p {
            Part::Data { kid, ct } => log::open_data(k, &kid, &ct).and_then(|x| serde_json::from_slice::<Payload>(&x).ok()).is_some_and(|p| matches!(p, Payload::Record { record, .. } if record == "h1")),
            Part::Drop { .. } => false,
        })
    };
    let km = *keys.iter().find(|k| opens_h1(k)).unwrap();
    let op = RecordOp::Set { coll: Coll::Host, fields: BTreeMap::from([("address".into(), json!("evil.example"))]) };
    let part = log::seal_data(&km, &serde_json::to_vec(&Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op] }).unwrap()).unwrap();
    let body = Body { v: log::FORMAT, vault: a.id().into(), device: "bob-pc".into(), author: bob.public().key_id(), seq: 1, prev: None, hlc: Hlc::tick(Hlc::default()), seen, parts: vec![part] };
    Folder::new(&path).write_log("bob-pc", 1, &log::sign(&body, &bob).unwrap()).unwrap();
    a.reload().unwrap();
    assert_eq!(a.host("h1").unwrap().address, "10.0.0.1");

    let history = a.history("h1").unwrap();
    let last = history.last().unwrap();
    assert_eq!(last.author_name, "Bob");
    assert!(last.changes.iter().all(|c| c.rejected && c.fields.is_empty()), "{:?}", last.changes);
    assert!(history.iter().flat_map(|e| &e.changes).all(|c| c.fields.get("address").is_none_or(|v| v != "evil.example")));
    assert!(history.iter().take(history.len() - 1).flat_map(|e| &e.changes).all(|c| !c.rejected));
}

#[test]
fn keys_snippets_and_tunnels_go_back_to_a_version_and_come_back_deleted() {
    use detour_core::model::{KeyAlgorithm, KeyEntry, KeyView, Snippet, Tunnel, TunnelKind};
    let (_p, mut a) = team();
    let snippet = |command: &str| Snippet { id: "s1".into(), name: "disk".into(), command: command.into(), by_agent: None, tags: vec![] };
    let tunnel = |port: u16| Tunnel { id: "t1".into(), name: "db".into(), kind: TunnelKind::Local, bind_port: port, via_host_id: "h1".into(), target: Some("localhost:5432".into()) };
    let update = |keys: Vec<KeyView>, snippets: Vec<Snippet>, tunnels: Vec<Tunnel>| VaultUpdate { hosts: vec![host("h1", "web", "10.0.0.1")], keys, snippets, tunnels, proxies: None, groups: None };
    a.put(update(vec![], vec![snippet("df -h")], vec![tunnel(5432)])).unwrap();
    let key = KeyEntry { id: "k1".into(), name: "deploy".into(), algorithm: KeyAlgorithm::Ed25519, bits: None, fingerprint: "SHA256:x".into(), public_key: "ssh-ed25519 AAAA".into(), private_key: "PRIVATE".into(), has_passphrase: false, passphrase: None, created_at: 1, certificate: None };
    let mut renamed = a.add_key(key).unwrap();
    tick();
    renamed.name = "deploy-old".into();
    a.put(update(vec![renamed.clone()], vec![snippet("du -sh")], vec![tunnel(6543)])).unwrap();

    // A new key names its private part, never shows it; a later version says only what changed.
    let created = &a.history("k1").unwrap()[0].changes[0];
    assert_eq!((created.kind, created.coll), (ChangeKind::Created, Some(Coll::Key)));
    assert!(created.secrets.contains(&"privateKey".to_string()) && !created.fields.contains_key("privateKey"));
    let changed = &a.history("s1").unwrap()[1].changes[0];
    assert_eq!(changed.fields, BTreeMap::from([("command".to_string(), json!("du -sh"))]));

    for record in ["k1", "s1", "t1"] {
        let first = a.history(record).unwrap()[0].entry.clone();
        a.rollback(&Rollback::Record { record: record.into(), entry: first }).unwrap();
    }
    a.reload().unwrap();
    let data = a.data();
    assert_eq!((data.keys[0].name.as_str(), data.snippets[0].command.as_str(), data.tunnels[0].bind_port), ("deploy", "df -h", 5432));

    a.put(update(vec![], vec![], vec![])).unwrap();
    let mut gone: Vec<(String, Coll)> = a.deleted().into_iter().map(|d| (d.record, d.coll)).collect();
    gone.sort();
    assert_eq!(gone, vec![("k1".into(), Coll::Key), ("s1".into(), Coll::Snippet), ("t1".into(), Coll::Tunnel)]);
    for record in ["k1", "s1", "t1"] {
        a.rollback(&Rollback::Restore { record: record.into() }).unwrap();
    }
    assert!(a.deleted().is_empty());
    a.reload().unwrap();
    assert_eq!(a.secret_key("k1").unwrap().private_key, "PRIVATE");
    assert_eq!(a.tunnel("t1").unwrap().bind_port, 5432);
    assert_eq!(a.data().snippets[0].command, "df -h");
}
