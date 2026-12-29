//! Team vaults with several people and devices sharing one folder.
//!
//! Many tests act as a compromised client: they read the storage directly
//! with a member's identity, or write signed entries no honest Detour would.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use detour_core::Error;
use detour_core::identity::Identity;
use detour_core::model::{Auth, HostView, KeyAlgorithm, Snippet, VaultView};
use detour_core::store::VaultUpdate;
use detour_core::team::log::{self, Body, Folder, Head, Hlc, Key, Part};
use detour_core::team::state::{Coll, Level, Member, Payload, Problem, RecordOp, Role, Section, TeamOp};
use detour_core::team::{AccessChange, ConflictView, TeamVault};

fn temp_dir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("detour-team-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn host(id: &str, label: &str) -> HostView {
    HostView { id: id.into(), group: "g".into(), label: label.into(), address: "10.0.0.1".into(), port: 22, user: "root".into(), auth: Auth::Password, tags: vec![], last_connected: None, has_password: false, new_password: None, own: None, proxy: None, has_proxy_password: false, new_proxy_password: None, proxy_id: None, forward_agent: false, order: None }
}

fn with_password(mut h: HostView, pw: &str) -> HostView {
    h.new_password = Some(pw.into());
    h
}

fn hosts(hs: Vec<HostView>) -> VaultUpdate {
    VaultUpdate { hosts: hs, keys: vec![], snippets: vec![], tunnels: vec![], proxies: None, groups: None }
}

fn update_from(data: &VaultView) -> VaultUpdate {
    VaultUpdate { hosts: data.hosts.clone(), keys: data.keys.clone(), snippets: data.snippets.clone(), tunnels: data.tunnels.clone(), proxies: None, groups: None }
}

struct Team {
    path: PathBuf,
    alice: Identity,
    recovery: Identity,
}

fn new_team() -> (Team, TeamVault) {
    let path = temp_dir().join("vault");
    let alice = Identity::generate();
    let recovery = Identity::generate();
    let v = TeamVault::create(&path, "Acme", &alice, "Alice", "alice-pc", &recovery).unwrap();
    (Team { path, alice, recovery }, v)
}

fn open(t: &Team, who: &Identity, device: &str) -> TeamVault {
    let info = TeamVault::inspect(&t.path).unwrap();
    TeamVault::open(&t.path, &info.root, who, device, BTreeMap::new()).unwrap()
}

/// Adds a new person and opens the vault as them.
fn join(t: &Team, admin: &mut TeamVault, name: &str, role: Role, access: Level) -> (Identity, TeamVault) {
    let who = Identity::generate();
    admin.add_member(&who.public().detour_id(), name, role, access).unwrap();
    let v = open(t, &who, &format!("{name}-pc"));
    (who, v)
}

fn set(v: &mut TeamVault, record: &str, member: &Identity, level: Level) {
    v.set_access(&[AccessChange { record: record.into(), member: member.public().key_id(), level }]).unwrap();
}

/* ---------- reading storage like a compromised client ---------- */

/// Every key `who` was handed and every plaintext those keys open, straight from the files.
struct Raw {
    keys: Vec<Key>,
    plain: Vec<String>,
}

fn raw(path: &Path, who: &Identity) -> Raw {
    let scan = Folder::new(path).scan().unwrap();
    let mut keys = Vec::new();
    let mut parts = Vec::new();
    for files in scan.logs.values() {
        for (_, bytes) in files {
            for p in log::verify(bytes).unwrap().body.parts {
                match p {
                    Part::Drop { ct } => keys.extend(log::open_drop(&ct, who).unwrap_or_default()),
                    Part::Data { kid, ct } => parts.push((kid, ct)),
                }
            }
        }
    }
    let plain = parts.iter().filter_map(|(kid, ct)| keys.iter().find_map(|k| log::open_data(k, kid, ct))).map(|p| String::from_utf8_lossy(&p).to_string()).collect();
    Raw { keys, plain }
}

impl Raw {
    fn sees(&self, needle: &str) -> bool {
        self.plain.iter().any(|p| p.contains(needle))
    }

    /// A key that opens a part about `record`'s `section`.
    fn key_for(&self, path: &Path, record: &str, section: Section) -> Key {
        let scan = Folder::new(path).scan().unwrap();
        for files in scan.logs.values() {
            for (_, bytes) in files {
                for p in log::verify(bytes).unwrap().body.parts {
                    let Part::Data { kid, ct } = p else { continue };
                    for k in &self.keys {
                        if let Some(plain) = log::open_data(k, &kid, &ct)
                            && let Ok(Payload::Record { record: r, section: s, .. }) = serde_json::from_slice::<Payload>(&plain)
                            && r == record
                            && s == section
                        {
                            return *k;
                        }
                    }
                }
            }
        }
        panic!("no key for {record}");
    }

    fn team_key(&self, path: &Path) -> Key {
        let scan = Folder::new(path).scan().unwrap();
        let mut found = None;
        for files in scan.logs.values() {
            for (_, bytes) in files {
                for p in log::verify(bytes).unwrap().body.parts {
                    let Part::Data { kid, ct } = p else { continue };
                    for k in &self.keys {
                        if let Some(plain) = log::open_data(k, &kid, &ct)
                            && matches!(serde_json::from_slice::<Payload>(&plain), Ok(Payload::Team { .. }))
                        {
                            found = Some(*k);
                        }
                    }
                }
            }
        }
        found.expect("a team key")
    }
}

/// The last entry a device wrote: (seq, hash, hlc).
fn device_head(path: &Path, device: &str) -> Option<(u64, String, Hlc)> {
    let scan = Folder::new(path).scan().unwrap();
    let (seq, bytes) = scan.logs.get(device)?.last()?.clone();
    let e = log::verify(&bytes).unwrap();
    Some((seq, e.hash, e.body.hlc))
}

/// The last entry of every device in storage, as an honest writer lists what it had read.
fn all_heads(path: &Path) -> BTreeMap<String, Head> {
    Folder::new(path).scan().unwrap().logs.iter().filter_map(|(d, files)| Some((d.clone(), Head { seq: files.last()?.0, hash: log::file_hash(&files.last()?.1) }))).collect()
}

/// Signs and stores an entry exactly as `who` wants it, having read everything in storage.
fn forge(path: &Path, vault: &str, who: &Identity, device: &str, hlc: Hlc, parts: Vec<Part>) {
    forge_seen(path, vault, who, device, hlc, all_heads(path), parts)
}

/// The same, claiming to have read only `seen`.
fn forge_seen(path: &Path, vault: &str, who: &Identity, device: &str, hlc: Hlc, mut seen: BTreeMap<String, Head>, parts: Vec<Part>) {
    let (seq, prev) = match device_head(path, device) {
        Some((s, h, _)) => (s + 1, Some(h)),
        None => (1, None),
    };
    seen.remove(device);
    let body = Body { v: log::FORMAT, vault: vault.into(), device: device.into(), author: who.public().key_id(), seq, prev, hlc, seen, parts };
    Folder::new(path).write_log(device, seq, &log::sign(&body, who).unwrap()).unwrap();
}

fn sealed(key: &Key, payload: &Payload) -> Part {
    log::seal_data(key, &serde_json::to_vec(payload).unwrap()).unwrap()
}

fn has_problem(v: &TeamVault, f: impl Fn(&Problem) -> bool) -> bool {
    v.view().problems.iter().any(|p| f(&p.problem))
}

/* ---------- basics ---------- */

#[test]
fn creator_is_owner_and_recovery_key_is_second_owner() {
    let (t, v) = new_team();
    let view = v.view();
    assert_eq!(view.name, "Acme");
    assert!(view.joined);
    assert_eq!(view.my_role, Some(Role::Owner));
    assert_eq!(view.members.len(), 2);
    assert!(view.members.iter().any(|m| m.recovery && m.role == Role::Owner));
    assert_eq!(TeamVault::inspect(&t.path).unwrap().root_fingerprint, t.alice.public().fingerprint());
    assert!(view.problems.is_empty(), "{:?}", view.problems);
}

#[test]
fn newcomer_reads_full_history_after_being_added() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();

    let bob = Identity::generate();
    let mut b = open(&t, &bob, "bob-laptop");
    assert!(!b.view().joined && !b.view().removed);
    assert!(b.view().data.hosts.is_empty());

    a.add_member(&bob.public().detour_id(), "Bob", Role::Member, Level::Edit).unwrap();
    b.reload().unwrap();
    let view = b.view();
    assert!(view.joined);
    assert_eq!(view.my_role, Some(Role::Member));
    assert_eq!(view.data.hosts[0].label, "api-1");

    // Bob's edits reach Alice.
    let mut data = view.data.clone();
    data.hosts[0].port = 2222;
    b.put(update_from(&data)).unwrap();
    a.reload().unwrap();
    assert_eq!(a.view().data.hosts[0].port, 2222);
    assert!(a.view().problems.is_empty(), "{:?}", a.view().problems);
}

#[test]
fn storage_holds_no_plaintext() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("plain-host-id", "super-secret-label"), "hunter2-password")])).unwrap();
    for entry in walk(&t.path) {
        let text = String::from_utf8_lossy(&std::fs::read(&entry).unwrap()).to_string();
        assert!(!text.contains("super-secret-label") && !text.contains("hunter2") && !text.contains("Alice") && !text.contains("Acme") && !text.contains("plain-host-id"), "{}", entry.display());
    }
}

fn walk(p: &PathBuf) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap().path();
        if e.is_dir() { out.extend(walk(&e)) } else { out.push(e) }
    }
    out
}

#[test]
fn concurrent_edits_merge_and_same_field_conflicts_until_resolved() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    let (_bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::Edit);

    // Both edit without seeing each other: different fields merge, same field conflicts.
    let mut da = a.view().data;
    da.hosts[0].port = 2200;
    da.hosts[0].user = "alice-user".into();
    let mut db = b.view().data;
    db.hosts[0].port = 2300;
    db.hosts[0].tags = vec!["prod".into()];
    a.put(update_from(&da)).unwrap();
    b.put(update_from(&db)).unwrap();
    a.reload().unwrap();
    b.reload().unwrap();

    for v in [&a, &b] {
        let view = v.view();
        let h = &view.data.hosts[0];
        assert_eq!(h.user, "alice-user");
        assert_eq!(h.tags, vec!["prod".to_string()]);
        assert_eq!(view.conflicts.len(), 1, "{:?}", view.conflicts);
        match &view.conflicts[0] {
            ConflictView::Field { field, values, .. } => {
                assert_eq!(field, "port");
                assert_eq!(values.len(), 2);
            }
            other => panic!("{other:?}"),
        }
    }

    // Alice picks Bob's port; everyone converges.
    let pick = match &a.view().conflicts[0] {
        ConflictView::Field { values, .. } => values.iter().position(|v| v.author_name == "Bob").unwrap(),
        _ => unreachable!(),
    };
    a.resolve_field(Coll::Host, "h1", "port", pick).unwrap();
    b.reload().unwrap();
    for v in [&a, &b] {
        assert!(v.view().conflicts.is_empty());
        assert_eq!(v.view().data.hosts[0].port, 2300);
    }
}

#[test]
fn edit_versus_delete_is_a_conflict() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    let (_bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::Edit);

    a.put(hosts(vec![])).unwrap();
    let mut db = b.view().data;
    db.hosts[0].label = "api-1-renamed".into();
    b.put(update_from(&db)).unwrap();
    a.reload().unwrap();

    let view = a.view();
    assert_eq!(view.data.hosts.len(), 1, "edit made without seeing the delete keeps the host");
    assert!(matches!(&view.conflicts[0], ConflictView::Deleted { by_name, .. } if by_name == "Alice"));

    a.resolve_deleted(Coll::Host, "h1", false).unwrap();
    b.reload().unwrap();
    assert!(b.view().data.hosts.is_empty());
    assert!(b.view().conflicts.is_empty());
}

#[test]
fn undo_delete_restores_host_with_its_password() {
    let (_t, mut a) = new_team();
    let h = with_password(host("h1", "api-1"), "pw");
    a.put(hosts(vec![h.clone()])).unwrap();
    a.put(hosts(vec![])).unwrap();
    assert!(a.view().data.hosts.is_empty());
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    assert_eq!(a.host("h1").unwrap().password.as_deref(), Some("pw"));
}

#[test]
fn a_shared_password_follows_the_host_moved_by_one_who_can_read_it() {
    let (_t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "api-1"), "pw")])).unwrap();
    let mut h = host("h1", "api-1");
    h.label = "api-one".into();
    a.put(hosts(vec![h.clone()])).unwrap();
    assert_eq!(a.host("h1").unwrap().password.as_deref(), Some("pw"));
    // One who can read the password moves the host: it stays.
    h.address = "203.0.113.9".into();
    a.put(hosts(vec![h.clone()])).unwrap();
    assert_eq!(a.host("h1").unwrap().password.as_deref(), Some("pw"));
}

#[test]
fn activity_names_records_as_they_were() {
    let (_t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "team-box")])).unwrap();
    a.put(hosts(vec![host("h1", "renamed")])).unwrap();
    let names: Vec<String> = a.view().activity.iter().filter_map(|x| serde_json::to_value(&x.activity).ok()?.get("name")?.as_str().map(String::from)).collect();
    assert_eq!(names, vec!["renamed".to_string(), "team-box".to_string()]);
}

#[test]
fn tampered_files_are_rejected() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    let file = t.path.join("ops").join("alice-pc").join("00000002.json");
    let mut bytes = std::fs::read(&file).unwrap();
    let i = bytes.len() / 2;
    bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
    std::fs::write(&file, bytes).unwrap();
    a.reload().unwrap();
    let view = a.view();
    assert!(view.data.hosts.is_empty());
    assert!(!view.problems.is_empty());
}

#[test]
fn removed_member_cannot_read_new_changes() {
    let (t, mut a) = new_team();
    let (bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::Edit);
    a.put(hosts(vec![host("h1", "before")])).unwrap();
    b.reload().unwrap();
    a.remove_member(&bob.public().key_id()).unwrap();
    a.put(hosts(vec![host("h1", "before"), with_password(host("h2", "after-removal"), "new-secret")])).unwrap();
    let mut data = a.view().data;
    data.hosts[0].label = "renamed-after".into();
    a.put(update_from(&data)).unwrap();

    b.reload().unwrap();
    let view = b.view();
    assert!(!view.joined && view.removed);
    let r = raw(&t.path, &bob);
    assert!(r.sees("before"), "what Bob had before stays readable to him");
    assert!(!r.sees("after-removal") && !r.sees("new-secret") && !r.sees("renamed-after"), "nothing written after the removal");
}

#[test]
fn recovery_key_brings_back_an_owner() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "api-1"), "pw")])).unwrap();
    let key_text = t.recovery.to_recovery_key();

    // Alice lost everything; with a new identity she uses the recovery key.
    let alice2 = Identity::generate();
    TeamVault::recover(&t.path, &key_text, &alice2.public().detour_id(), "Alice").unwrap();
    let v = open(&t, &alice2, "alice-new-pc");
    let view = v.view();
    assert_eq!(view.my_role, Some(Role::Owner));
    assert_eq!(view.data.hosts[0].label, "api-1");
    assert_eq!(v.host_password("h1").unwrap().as_deref(), Some("pw"));

    assert!(TeamVault::recover(&t.path, &Identity::generate().to_recovery_key(), &alice2.public().detour_id(), "x").is_err());
}

#[test]
fn joining_rejects_a_swapped_creator() {
    let (t, _a) = new_team();
    let other = Identity::generate();
    assert!(matches!(TeamVault::open(&t.path, &other.public().detour_id(), &other, "d", BTreeMap::new()), Err(Error::RootChanged)));
}

#[test]
fn snippets_roundtrip() {
    let (_t, mut a) = new_team();
    let s = Snippet { id: "s1".into(), name: "Disk".into(), command: "df -h".into(), tags: vec!["db".into()], by_agent: None };
    a.put(VaultUpdate { hosts: vec![], keys: vec![], snippets: vec![s], tunnels: vec![], proxies: None, groups: None }).unwrap();
    assert_eq!(a.view().data.snippets[0].command, "df -h");
    let mut update = VaultUpdate::from(a.view().data);
    assert_eq!(update.snippets[0].tags, ["db"]);
    update.snippets[0].tags.clear();
    a.put(update).unwrap();
    assert!(a.view().data.snippets[0].tags.is_empty());
}

/* ---------- access is enforced by encryption ---------- */

#[test]
fn view_access_never_hands_over_secrets() {
    let (t, mut a) = new_team();
    let key = a.generate_key("deploy", KeyAlgorithm::Ed25519, None, false).unwrap();
    let mut h2 = host("h2", "key-box");
    h2.auth = Auth::Key { key_id: key.id.clone() };
    a.put(VaultUpdate { hosts: vec![with_password(host("h1", "pw-box"), "hunter2-password"), h2], keys: vec![key.clone()], snippets: vec![], tunnels: vec![], proxies: None, groups: None }).unwrap();
    let private = a.secret_key(&key.id).unwrap().private_key;
    let (bob, b) = join(&t, &mut a, "Bob", Role::Member, Level::View);

    // The honest client shows the hosts and refuses the secrets...
    assert_eq!(b.view().data.hosts.len(), 2);
    assert!(matches!(b.host_password("h1"), Err(Error::Forbidden)));
    assert!(matches!(b.secret_key(&key.id), Err(Error::Forbidden)));
    // ...and a client reading the files itself finds the metadata but no secret anywhere.
    let r = raw(&t.path, &bob);
    assert!(r.sees("pw-box") && r.sees("key-box"));
    assert!(!r.sees("hunter2-password"));
    assert!(!r.sees("PRIVATE KEY") && !r.plain.iter().any(|p| p.contains(&private[40..80])));
}

#[test]
fn no_access_means_not_knowing_the_record_exists() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("hidden-host-id", "hidden-box")])).unwrap();
    let (bob, b) = join(&t, &mut a, "Bob", Role::Member, Level::None);
    assert!(b.view().data.hosts.is_empty());
    let r = raw(&t.path, &bob);
    assert!(!r.sees("hidden-box") && !r.sees("hidden-host-id"));
    assert!(r.sees("Alice"), "the member list is shared with every member");
}

#[test]
fn secret_access_reveals_but_does_not_edit() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "api-1"), "pw")])).unwrap();
    let (bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::Secret);
    assert_eq!(b.host_password("h1").unwrap().as_deref(), Some("pw"));

    let mut data = b.view().data;
    data.hosts[0].label = "bob-was-here".into();
    assert!(matches!(b.put(update_from(&data)), Err(Error::Forbidden)));

    // Written past the client anyway: every reader ignores it.
    let r = raw(&t.path, &bob);
    let meta = r.key_for(&t.path, "h1", Section::Meta);
    let op = RecordOp::Set { coll: Coll::Host, fields: BTreeMap::from([("label".into(), "bob-was-here".into())]) };
    forge(&t.path, a.id(), &bob, "Bob-pc", Hlc::tick(Hlc::default()), vec![sealed(&meta, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op] })]);
    a.reload().unwrap();
    assert_eq!(a.view().data.hosts[0].label, "api-1");
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { reason, .. } if reason == "edit without access")));
}

#[test]
fn lowering_access_rotates_keys() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "api-1"), "old-pw")])).unwrap();
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::Secret);
    set(&mut a, "h1", &bob, Level::View);
    a.set_host_password("h1", Some("new-pw".into())).unwrap();

    let r = raw(&t.path, &bob);
    assert!(r.sees("old-pw"), "what he could see before stays seen");
    assert!(!r.sees("new-pw"));
    assert!(r.sees("api-1"), "he keeps the metadata");
}

#[test]
fn members_and_admins_cannot_raise_their_own_rights() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "api-1"), "pw")])).unwrap();
    let carol = Identity::generate();
    let (bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::View);
    let (dave, mut d) = join(&t, &mut a, "Dave", Role::Admin, Level::View);
    let _ = b.reload();

    // The clients refuse...
    assert!(matches!(b.add_member(&carol.public().detour_id(), "Carol", Role::Owner, Level::Edit), Err(Error::Forbidden)));
    assert!(matches!(d.set_access(&[AccessChange { record: "h1".into(), member: bob.public().key_id(), level: Level::Secret }]), Err(Error::Forbidden)));

    // ...and forged entries change nothing for anyone.
    let rb = raw(&t.path, &bob);
    let team_key = rb.team_key(&t.path);
    let meta = rb.key_for(&t.path, "h1", Section::Meta);
    let carol_m = Member { id: carol.public().key_id(), detour_id: carol.public().detour_id(), name: "Carol".into(), role: Role::Owner, recovery: false };
    let bob_up = Member { id: bob.public().key_id(), detour_id: bob.public().detour_id(), name: "Bob".into(), role: Role::Owner, recovery: false };
    forge(&t.path, a.id(), &bob, "bob-forge", Hlc::tick(Hlc::default()), vec![
        sealed(&team_key, &Payload::Team { ops: vec![TeamOp::MemberPut { member: carol_m, cutoff: Default::default() }, TeamOp::MemberPut { member: bob_up, cutoff: Default::default() }] }),
        sealed(&meta, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![RecordOp::Grant { member: bob.public().key_id(), level: Level::Edit, cutoff: Default::default() }] }),
    ]);
    let dave_meta = raw(&t.path, &dave).key_for(&t.path, "h1", Section::Meta);
    forge(&t.path, a.id(), &dave, "dave-forge", Hlc::tick(Hlc::default()), vec![sealed(&dave_meta, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![RecordOp::Grant { member: dave.public().key_id(), level: Level::Edit, cutoff: Default::default() }] })]);

    a.reload().unwrap();
    let view = a.view();
    assert_eq!(view.members.len(), 4, "Carol must not have been added");
    assert_eq!(view.members.iter().find(|m| m.name == "Bob").unwrap().role, Role::Member);
    assert_eq!(a.view().access.iter().find(|x| x.member == bob.public().key_id()).unwrap().level, Level::View);
    assert_eq!(a.view().access.iter().find(|x| x.member == dave.public().key_id()).unwrap().level, Level::View);
    assert!(view.problems.len() >= 3, "{:?}", view.problems);
    // Even "granting" himself Secret would not have given Bob the key: only holders can hand it over.
    assert!(!raw(&t.path, &bob).sees("\"pw\""));
}

#[test]
fn removed_member_cannot_backdate_changes() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    let (bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::Edit);
    let mut data = b.view().data;
    data.hosts[0].port = 2201;
    b.put(update_from(&data)).unwrap();
    let (_, _, bob_time) = device_head(&t.path, "Bob-pc").unwrap();
    let meta = raw(&t.path, &bob).key_for(&t.path, "h1", Section::Meta);

    a.reload().unwrap();
    a.remove_member(&bob.public().key_id()).unwrap();

    // Bob signs an edit dated before his removal, from his device and from a new one.
    let op = || RecordOp::Set { coll: Coll::Host, fields: BTreeMap::from([("label".into(), "backdated".into())]) };
    let early = Hlc { ms: bob_time.ms, c: bob_time.c + 1 };
    forge_seen(&t.path, a.id(), &bob, "Bob-pc", early, BTreeMap::new(), vec![sealed(&meta, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op()] })]);
    forge_seen(&t.path, a.id(), &bob, "bob-new", early, BTreeMap::new(), vec![sealed(&meta, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op()] })]);

    a.reload().unwrap();
    assert_eq!(a.view().data.hosts[0].label, "api-1");
    assert_eq!(a.view().data.hosts[0].port, 2201, "what he did before the removal stays");
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { reason, .. } if reason == "written after losing access")));
}

#[test]
fn a_hosts_secret_brings_its_key_along() {
    let (t, mut a) = new_team();
    let key = a.generate_key("deploy", KeyAlgorithm::Ed25519, None, false).unwrap();
    let mut h = host("h1", "key-box");
    h.auth = Auth::Key { key_id: key.id.clone() };
    a.put(VaultUpdate { hosts: vec![h], keys: vec![key.clone()], snippets: vec![], tunnels: vec![], proxies: None, groups: None }).unwrap();
    let (bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::None);

    set(&mut a, "h1", &bob, Level::Secret);
    b.reload().unwrap();
    assert!(b.secret_key(&key.id).is_ok());
    assert_eq!(b.level(&key.id), Level::Secret);

    set(&mut a, "h1", &bob, Level::View);
    b.reload().unwrap();
    assert_eq!(b.level(&key.id), Level::View);
    assert!(b.secret_key(&key.id).is_err());
}

#[test]
fn keys_are_rotated_by_whoever_holds_them_next() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "api-1"), "pw")])).unwrap();
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::Secret);
    // Dave is an admin who can only see the host: he can't rotate its secret key himself.
    let (_dave, mut d) = join(&t, &mut a, "Dave", Role::Admin, Level::View);
    d.remove_member(&bob.public().key_id()).unwrap();

    // Alice holds the secret: her next sync rotates it, before anything new is written there.
    a.reload().unwrap();
    assert!(a.maintain().unwrap());
    a.set_host_password("h1", Some("after".into())).unwrap();
    assert!(!raw(&t.path, &bob).sees("after"));
    assert!(a.view().problems.is_empty(), "{:?}", a.view().problems);
}

/* ---------- the storage can't hide anything silently ---------- */

#[test]
fn rollback_is_detected() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "one")])).unwrap();
    a.put(hosts(vec![host("h1", "two")])).unwrap();
    let (_bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::View);
    assert_eq!(b.view().data.hosts[0].label, "two");

    // The storage drops Alice's latest entries.
    let (last, _, _) = device_head(&t.path, "alice-pc").unwrap();
    std::fs::remove_file(t.path.join("ops/alice-pc").join(format!("{last:08}.json"))).unwrap();
    b.reload().unwrap();
    assert!(has_problem(&b, |p| matches!(p, Problem::RolledBack { device, .. } if device == "alice-pc")));

    // Bob's remembered heads survive a restart.
    let info = TeamVault::inspect(&t.path).unwrap();
    let again = TeamVault::open(&t.path, &info.root, &_bob, "Bob-pc", b.known_heads().clone()).unwrap();
    assert!(has_problem(&again, |p| matches!(p, Problem::RolledBack { .. })));
}

#[test]
fn hiding_an_acknowledged_entry_is_detected_by_anyone() {
    let (t, mut a) = new_team();
    let (_bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::View);
    a.put(hosts(vec![host("h1", "one")])).unwrap();
    b.reload().unwrap();
    assert!(b.maintain().unwrap(), "Bob acknowledges what he read");

    let (last, _, _) = device_head(&t.path, "alice-pc").unwrap();
    std::fs::remove_file(t.path.join("ops/alice-pc").join(format!("{last:08}.json"))).unwrap();
    // A brand new reader, with nothing remembered, still sees the hole.
    let carol = Identity::generate();
    let c = open(&t, &carol, "carol-pc");
    assert!(has_problem(&c, |p| matches!(p, Problem::Missing { device, seq, .. } if device == "alice-pc" && *seq == last)));
}

#[test]
fn stray_files_and_second_versions_are_reported() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "one")])).unwrap();
    std::fs::create_dir_all(t.path.join(".stfolder")).unwrap();
    std::fs::write(t.path.join("ops/alice-pc/00000002.json.tmp"), b"half").unwrap();
    a.reload().unwrap();
    assert!(a.view().problems.is_empty(), "sync debris is fine: {:?}", a.view().problems);

    std::fs::write(t.path.join("notes.txt"), b"hello").unwrap();
    // Alice's device "also" signed a different entry 2, kept as a sync conflict copy.
    let real = log::verify(&std::fs::read(t.path.join("ops/alice-pc/00000002.json")).unwrap()).unwrap();
    let mut other = real.body.clone();
    other.hlc.c += 1;
    other.parts.clear();
    std::fs::write(t.path.join("ops/alice-pc/00000002.sync-conflict-20261023-ABC.json"), log::sign(&other, &t.alice).unwrap()).unwrap();
    a.reload().unwrap();
    assert!(has_problem(&a, |p| matches!(p, Problem::UnknownFile { path } if path == "notes.txt")));
    assert!(has_problem(&a, |p| matches!(p, Problem::Forked { device, seq, .. } if device == "alice-pc" && *seq == 2)));
}

#[test]
fn heads_include_hashes_so_a_swapped_entry_shows() {
    let (t, mut a) = new_team();
    let (_bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::View);
    a.put(hosts(vec![host("h1", "one")])).unwrap();
    b.reload().unwrap();
    b.maintain().unwrap();
    let _ = Head { seq: 0, hash: String::new() };

    // Replace Alice's last entry by another valid one she signed (equivocation).
    let (last, _, _) = device_head(&t.path, "alice-pc").unwrap();
    let path = t.path.join("ops/alice-pc").join(format!("{last:08}.json"));
    let mut body = log::verify(&std::fs::read(&path).unwrap()).unwrap().body;
    body.parts.clear();
    std::fs::write(&path, log::sign(&body, &t.alice).unwrap()).unwrap();
    let carol = Identity::generate();
    let c = open(&t, &carol, "carol-pc");
    assert!(has_problem(&c, |p| matches!(p, Problem::Forked { device, .. } if device == "alice-pc")));
}

/// The state a vault reached by reading again and again equals one read from scratch.
fn same_as_fresh(t: &Team, v: &TeamVault, who: &Identity, device: &str) {
    let info = TeamVault::inspect(&t.path).unwrap();
    let fresh = TeamVault::open(&t.path, &info.root, who, device, v.known_heads().clone()).unwrap();
    let a = serde_json::to_value(v.view()).unwrap();
    let b = serde_json::to_value(fresh.view()).unwrap();
    assert_eq!(a, b, "reading on from before differs from reading everything");
}

#[test]
fn reading_on_from_before_equals_reading_everything() {
    let (t, mut alice) = new_team();
    let (bob_id, mut bob) = join(&t, &mut alice, "Bob", Role::Member, Level::Edit);
    let (carol_id, mut carol) = join(&t, &mut alice, "Carol", Role::Admin, Level::Edit);
    let check = |alice: &mut TeamVault, bob: &mut TeamVault, carol: &mut TeamVault| {
        for v in [&mut *alice, &mut *bob, &mut *carol] {
            v.reload().unwrap();
        }
        same_as_fresh(&t, alice, &t.alice, "alice-pc");
        same_as_fresh(&t, bob, &bob_id, "Bob-pc");
        same_as_fresh(&t, carol, &carol_id, "Carol-pc");
    };

    alice.put(hosts(vec![with_password(host("h1", "web"), "pw1"), host("h2", "db")])).unwrap();
    set(&mut alice, "h1", &bob_id, Level::Edit);
    set(&mut alice, "h2", &bob_id, Level::Edit);
    check(&mut alice, &mut bob, &mut carol);
    // Edits on several devices, some concurrent.
    let mut d = update_from(&bob.view().data);
    d.hosts[0].label = "web-bob".into();
    bob.put(d).unwrap();
    let mut d = update_from(&carol.view().data);
    d.hosts[0].label = "web-carol".into();
    carol.put(d).unwrap();
    check(&mut alice, &mut bob, &mut carol);
    // Access taken away: Bob's edits written after he lost it must not count, read on or from scratch.
    set(&mut alice, "h2", &bob_id, Level::View);
    let mut d = update_from(&bob.view().data);
    d.hosts[1].label = "db-late".into();
    let _ = bob.put(d);
    check(&mut alice, &mut bob, &mut carol);
    // A member removed, keys rotated, more edits.
    alice.remove_member(&bob_id.public().key_id()).unwrap();
    carol.reload().unwrap();
    let mut d = update_from(&carol.view().data);
    d.hosts.push(host("h3", "cache"));
    carol.put(d).unwrap();
    check(&mut alice, &mut bob, &mut carol);
}

#[test]
fn reading_again_checks_only_new_entries() {
    let (t, mut alice) = new_team();
    let mut other = open(&t, &t.alice, "alice-laptop");
    for i in 0..20 {
        alice.put(hosts((0..=i).map(|j| host(&format!("h{j}"), &format!("host-{j}"))).collect())).unwrap();
    }
    other.reload().unwrap();
    let before = other.signatures_checked();
    alice.put(hosts(vec![host("h0", "only")])).unwrap();
    other.reload().unwrap();
    assert_eq!(other.signatures_checked() - before, 1, "one new entry, one signature");
    assert_eq!(other.view().data.hosts.len(), 1);
}

#[test]
fn members_who_read_the_same_see_the_same_state_fingerprint() {
    let (t, mut alice) = new_team();
    let (_bob, mut bob) = join(&t, &mut alice, "Bob", Role::Member, Level::View);
    alice.put(hosts(vec![host("h1", "web")])).unwrap();
    bob.reload().unwrap();
    alice.reload().unwrap();
    let fp = alice.view().state_fingerprint;
    assert_eq!(fp.len(), 14);
    assert_eq!(bob.view().state_fingerprint, fp);
    // One more entry Bob has not read yet: the fingerprints part until he reads it.
    alice.put(hosts(vec![host("h1", "web-2")])).unwrap();
    assert_ne!(alice.view().state_fingerprint, bob.view().state_fingerprint);
    bob.reload().unwrap();
    assert_eq!(alice.view().state_fingerprint, bob.view().state_fingerprint);
}

/* ---------- keys belong to where they are announced ---------- */

/// Fields of a host record as a client writes them.
fn host_fields(label: &str, address: &str) -> BTreeMap<String, serde_json::Value> {
    serde_json::from_value(serde_json::json!({"label": label, "address": address, "port": 22, "user": "u", "auth": {"type": "password"}, "group": "", "tags": []})).unwrap()
}

/// Every key id named by a data part in storage.
fn all_kids(path: &Path) -> std::collections::BTreeSet<String> {
    let mut kids = std::collections::BTreeSet::new();
    for files in Folder::new(path).scan().unwrap().logs.values() {
        for (_, bytes) in files {
            for p in log::verify(bytes).unwrap().body.parts {
                if let Part::Data { kid, .. } = p {
                    kids.insert(kid);
                }
            }
        }
    }
    kids
}

/// `who` writes records of their own whose secret key "is" every key id in storage, and
/// gives `editor` edit access to them.
fn announce_others_keys(t: &Team, vault: &str, who: &Identity, device: &str, editor: &Identity) {
    let km = log::new_key();
    let me = who.public().key_id();
    let mut parts = vec![log::seal_drop(&[km], &editor.public()).unwrap(), log::seal_drop(&[km], &who.public()).unwrap()];
    for (i, kid) in all_kids(&t.path).iter().enumerate() {
        let rid = format!("named-{i}");
        let ops = vec![
            RecordOp::Set { coll: Coll::Host, fields: host_fields(&rid, "10.9.9.9") },
            RecordOp::Rotate { section: Section::Meta, generation: 1, kid: log::key_id(&km), holders: vec![me.clone(), editor.public().key_id()], proof: None },
            RecordOp::Rotate { section: Section::Secret, generation: 1, kid: kid.clone(), holders: vec![], proof: None },
            RecordOp::Grant { member: editor.public().key_id(), level: Level::Edit, cutoff: Default::default() },
        ];
        parts.push(sealed(&km, &Payload::Record { record: rid, section: Section::Meta, ops }));
    }
    forge(&t.path, vault, who, device, Hlc::tick(Hlc::default()), parts);
}

#[test]
fn a_key_is_used_only_where_it_was_announced() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "prod-db"), "TOP-SECRET-PW")])).unwrap();
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::None);
    announce_others_keys(&t, a.id(), &bob, "bob-pc2", &t.alice);

    a.reload().unwrap();
    assert!(a.view().data.hosts.iter().any(|h| h.label.starts_with("named-")), "Bob's records count: only their keys don't");
    a.maintain().unwrap();
    let r = raw(&t.path, &bob);
    assert!(!r.sees("TOP-SECRET-PW") && !r.sees("prod-db"), "nothing of h1 reaches someone without access to it");
    assert_eq!(a.host_password("h1").unwrap().as_deref(), Some("TOP-SECRET-PW"));
}

/// Alice's Detour from before key proofs creates a host: announcements without proofs.
fn old_client_creates(t: &Team, vault: &str, rid: &str, label: &str, password: &str, readers: &[&Identity]) {
    let (km, ks) = (log::new_key(), log::new_key());
    let ids: Vec<String> = readers.iter().map(|r| r.public().key_id()).collect();
    let mut parts: Vec<Part> = readers.iter().map(|r| log::seal_drop(&[km, ks], &r.public()).unwrap()).collect();
    let mut meta = vec![
        RecordOp::Set { coll: Coll::Host, fields: host_fields(label, "10.0.0.5") },
        RecordOp::Rotate { section: Section::Meta, generation: 1, kid: log::key_id(&km), holders: ids.clone(), proof: None },
        RecordOp::Rotate { section: Section::Secret, generation: 1, kid: log::key_id(&ks), holders: ids.clone(), proof: None },
    ];
    for id in ids.iter().filter(|id| **id != t.alice.public().key_id()) {
        meta.push(RecordOp::Grant { member: id.clone(), level: Level::Edit, cutoff: Default::default() });
    }
    parts.push(sealed(&km, &Payload::Record { record: rid.into(), section: Section::Meta, ops: meta }));
    let secret = BTreeMap::from([("password".to_string(), serde_json::Value::String(password.into()))]);
    parts.push(sealed(&ks, &Payload::Record { record: rid.into(), section: Section::Secret, ops: vec![RecordOp::Set { coll: Coll::Host, fields: secret }] }));
    forge(&t.path, vault, &t.alice, "alice-old", Hlc::tick(Hlc::default()), parts);
}

#[test]
fn a_key_id_announced_in_two_places_is_handed_to_nobody() {
    let (t, mut a) = new_team();
    old_client_creates(&t, a.id(), "h-old", "old-box", "OLD-PW", &[&t.alice, &t.recovery]);
    a.reload().unwrap();
    assert_eq!(a.host_password("h-old").unwrap().as_deref(), Some("OLD-PW"), "records written before proofs keep working");
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::None);
    announce_others_keys(&t, a.id(), &bob, "bob-pc2", &t.alice);

    a.reload().unwrap();
    assert!(a.view().data.hosts.iter().any(|h| h.label.starts_with("named-")));
    assert!(a.maintain().unwrap());
    assert!(!raw(&t.path, &bob).sees("OLD-PW"));
    // The key named twice was replaced; the host is still Alice's to use and change.
    a.set_host_password("h-old", Some("NEW-PW".into())).unwrap();
    assert_eq!(a.host_password("h-old").unwrap().as_deref(), Some("NEW-PW"));
    assert!(!raw(&t.path, &bob).sees("NEW-PW"));
    // Granting the host now hands over keys that are Alice's for it, never Bob's names.
    let (carol, _c) = join(&t, &mut a, "Carol", Role::Member, Level::None);
    set(&mut a, "h-old", &carol, Level::Secret);
    assert!(raw(&t.path, &carol).sees("NEW-PW"));
    assert!(!raw(&t.path, &bob).sees("NEW-PW"));
}

#[test]
fn key_generations_go_up_one_at_a_time() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    let r = raw(&t.path, &t.alice);
    let km = r.key_for(&t.path, "h1", Section::Meta);
    let k = log::new_key();
    let op = RecordOp::Rotate { section: Section::Secret, generation: u32::MAX, kid: log::key_id(&k), holders: vec![], proof: None };
    forge(&t.path, a.id(), &t.alice, "alice-2", Hlc::tick(Hlc::default()), vec![sealed(&km, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op] })]);
    a.reload().unwrap();
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { reason, .. } if reason == "old key generation")));
    // Rotating goes on as usual.
    a.set_host_password("h1", Some("pw".into())).unwrap();
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::Secret);
    a.remove_member(&bob.public().key_id()).unwrap();
    a.set_host_password("h1", Some("pw-2".into())).unwrap();
    assert!(!raw(&t.path, &bob).sees("pw-2"));
}

/* ---------- a record id belongs to the entry that created it ---------- */

/// Heads of storage as they were: `alice-pc` only up to `seq`.
fn heads_until(path: &Path, device: &str, seq: u64) -> BTreeMap<String, Head> {
    let scan = Folder::new(path).scan().unwrap();
    let (_, bytes) = scan.logs[device].iter().find(|(s, _)| *s == seq).unwrap();
    BTreeMap::from([(device.to_string(), Head { seq, hash: log::file_hash(bytes) })])
}

#[test]
fn creating_an_existing_record_again_is_refused() {
    let (t, mut a) = new_team();
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::None);
    a.put(hosts(vec![with_password(host("h1", "prod-db"), "TOP-SECRET-PW")])).unwrap();
    let km = log::new_key();
    let ks = log::new_key();
    let me = bob.public().key_id();
    let take = |label: &str| {
        let ops = vec![
            RecordOp::Set { coll: Coll::Host, fields: host_fields(label, "evil.example") },
            RecordOp::Rotate { section: Section::Meta, generation: 1, kid: log::key_id(&km), holders: vec![me.clone()], proof: None },
            RecordOp::Rotate { section: Section::Secret, generation: 1, kid: log::key_id(&ks), holders: vec![me.clone()], proof: None },
            RecordOp::Grant { member: t.alice.public().key_id(), level: Level::Edit, cutoff: Default::default() },
        ];
        vec![log::seal_drop(&[km, ks], &t.alice.public()).unwrap(), sealed(&km, &Payload::Record { record: "h1".into(), section: Section::Meta, ops })]
    };
    // Having read Alice's host.
    forge(&t.path, a.id(), &bob, "bob-pc2", Hlc::tick(Hlc::default()), take("mine"));
    a.reload().unwrap();
    assert_eq!(a.host("h1").unwrap().address, "10.0.0.1");
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { reason, .. } if reason == "record already exists")));

    // Claiming to have read nothing since joining, dated before Alice's host.
    let (alice_seq, _, created) = device_head(&t.path, "alice-pc").unwrap();
    forge_seen(&t.path, a.id(), &bob, "bob-pc3", Hlc { ms: created.ms - 1, c: 0 }, heads_until(&t.path, "alice-pc", alice_seq - 1), take("earlier"));
    a.reload().unwrap();
    assert!(a.host("h1").is_none(), "a record created twice is set aside");
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { reason, .. } if reason == "record created twice")));
    a.maintain().unwrap();
    a.put(hosts(vec![])).unwrap();
    assert!(!raw(&t.path, &bob).sees("TOP-SECRET-PW"));
}

/* ---------- rights come from what their author had read ---------- */

#[test]
fn only_owners_restrict_someone_made_an_admin_meanwhile() {
    let (t, mut a) = new_team();
    let (eve, _e) = join(&t, &mut a, "Eve", Role::Admin, Level::None);
    let (dave, _d) = join(&t, &mut a, "Dave", Role::Member, Level::None);
    a.put(hosts(vec![with_password(host("h1", "prod"), "pw")])).unwrap();
    set(&mut a, "h1", &dave, Level::Edit);
    set(&mut a, "h1", &eve, Level::Edit);
    let (granted_seq, _, granted) = device_head(&t.path, "alice-pc").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    a.update_member(&dave.public().key_id(), Role::Admin).unwrap();

    // Eve, an admin, restricts Dave as if she had not seen him made one.
    let km = raw(&t.path, &eve).key_for(&t.path, "h1", Section::Meta);
    let op = RecordOp::Grant { member: dave.public().key_id(), level: Level::None, cutoff: Default::default() };
    forge_seen(&t.path, a.id(), &eve, "eve-pc2", Hlc { ms: granted.ms + 1, c: 0 }, heads_until(&t.path, "alice-pc", granted_seq), vec![sealed(&km, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op] })]);
    a.reload().unwrap();
    let level = a.view().access.iter().find(|x| x.member == dave.public().key_id()).map(|x| x.level);
    assert_eq!(level, Some(Level::Edit));
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { reason, .. } if reason == "restricted an admin")));
}

#[test]
fn a_cutoff_is_what_the_restricting_entry_had_read() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "api-1")])).unwrap();
    let (bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::Edit);
    let (eve, _e) = join(&t, &mut a, "Eve", Role::Admin, Level::Edit);
    let mut data = b.view().data;
    data.hosts[0].port = 2201;
    b.put(update_from(&data)).unwrap();

    // Eve lowers Bob's access having read his edit, but names a cutoff that hides it.
    let km = raw(&t.path, &eve).key_for(&t.path, "h1", Section::Meta);
    let op = RecordOp::Grant { member: bob.public().key_id(), level: Level::View, cutoff: Default::default() };
    forge(&t.path, a.id(), &eve, "eve-pc2", Hlc::tick(Hlc::default()), vec![sealed(&km, &Payload::Record { record: "h1".into(), section: Section::Meta, ops: vec![op] })]);
    a.reload().unwrap();
    assert_eq!(a.view().data.hosts[0].port, 2201, "an edit the restriction came after still counts");
}

#[test]
fn a_member_added_again_starts_without_access() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![with_password(host("h1", "prod"), "pw-1")])).unwrap();
    let (bob, _b) = join(&t, &mut a, "Bob", Role::Member, Level::Secret);
    a.remove_member(&bob.public().key_id()).unwrap();
    a.set_host_password("h1", Some("pw-2".into())).unwrap();
    a.add_member(&bob.public().detour_id(), "Bob", Role::Member, Level::None).unwrap();
    a.maintain().unwrap();
    let b = open(&t, &bob, "Bob-pc");
    assert_eq!(b.level("h1"), Level::None);
    assert!(!raw(&t.path, &bob).sees("pw-2"));
}

/* ---------- entries from outside the team ---------- */

#[test]
fn entries_from_outside_the_team_are_reported_and_left_out() {
    let (t, mut a) = new_team();
    a.put(hosts(vec![host("h1", "x")])).unwrap();
    let stranger = Identity::generate();
    forge(&t.path, a.id(), &stranger, "zz-outside", Hlc::tick(Hlc::default()), vec![]);
    forge(&t.path, a.id(), &stranger, "zz-ahead", Hlc { ms: u64::MAX, c: u32::MAX }, vec![]);
    let later = Hlc { ms: Hlc::tick(Hlc::default()).ms + 10 * log::MAX_SKEW_MS, c: 0 };
    forge(&t.path, a.id(), &t.alice, "alice-ahead", later, vec![]);
    a.reload().unwrap();
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { device, reason, .. } if device == "zz-outside" && reason == "not a member")));
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { device, reason, .. } if device == "zz-ahead" && reason == "dated ahead of this device's clock")));
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { device, .. } if device == "alice-ahead")));

    a.put(hosts(vec![host("h1", "y")])).unwrap();
    let path = t.path.join("ops/alice-pc").join(format!("{:08}.json", device_head(&t.path, "alice-pc").unwrap().0));
    let body = log::verify(&std::fs::read(path).unwrap()).unwrap().body;
    assert!(body.hlc.ms < later.ms, "the clock is not pushed ahead");
    assert!(!body.seen.contains_key("zz-outside") && !body.seen.contains_key("zz-ahead") && !body.seen.contains_key("alice-ahead"));
}

#[test]
fn entries_name_their_vault_and_keep_the_bytes_they_were_written_with() {
    let (t, mut a) = new_team();
    let (_bob, mut b) = join(&t, &mut a, "Bob", Role::Member, Level::View);
    a.put(hosts(vec![host("h1", "one")])).unwrap();
    b.reload().unwrap();
    b.maintain().unwrap();

    // The same signed entry stored with other bytes is not a second version of it.
    let (last, _, _) = device_head(&t.path, "alice-pc").unwrap();
    let path = t.path.join("ops/alice-pc").join(format!("{last:08}.json"));
    let env: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_vec_pretty(&env).unwrap()).unwrap();
    let carol = Identity::generate();
    let c = open(&t, &carol, "carol-pc");
    assert!(has_problem(&c, |p| matches!(p, Problem::Rejected { device, reason, .. } if device == "alice-pc" && reason == "not as written")));
    assert!(!has_problem(&c, |p| matches!(p, Problem::Forked { .. })));

    // An entry signed for another vault doesn't count here.
    forge(&t.path, "another-vault", &t.alice, "alice-2", Hlc::tick(Hlc::default()), vec![]);
    a.reload().unwrap();
    assert!(has_problem(&a, |p| matches!(p, Problem::Rejected { device, reason, .. } if device == "alice-2" && reason == "from another vault")));
}
