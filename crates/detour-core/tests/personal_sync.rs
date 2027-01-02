//! One person's devices sharing their personal vault through a folder.

use std::path::PathBuf;
use std::sync::Mutex;

use detour_core::Error;
use detour_core::model::{Auth, Group, GroupPrefsView, HostView, KeyAlgorithm, KnownHost, Snippet};
use detour_core::store::{Store, VaultUpdate};
use detour_core::sync;

fn temp_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("detour-psync-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn device(tag: &str) -> Mutex<Store> {
    let mut s = Store::open(temp_dir(tag));
    s.create("m").unwrap();
    Mutex::new(s)
}

fn host(id: &str, label: &str, auth: Auth) -> HostView {
    HostView { id: id.into(), group: String::new(), label: label.into(), address: "10.0.0.7".into(), port: 22, user: "opsuser".into(), auth, tags: vec![], last_connected: None, has_password: false, new_password: None, own: None, proxy: None, has_proxy_password: false, new_proxy_password: None, proxy_id: None, forward_agent: false, old_algorithms: false, agent_keys: vec![], order: None, os: None }
}

/// The UI's edit: the current view with `f` applied.
fn edit(s: &Mutex<Store>, f: impl FnOnce(&mut VaultUpdate)) {
    let mut st = s.lock().unwrap();
    let v = st.view().unwrap();
    let mut u = VaultUpdate { hosts: v.hosts, keys: v.keys, snippets: v.snippets, tunnels: v.tunnels, proxies: None, groups: Some(v.groups) };
    f(&mut u);
    st.put(u).unwrap();
}

fn labels(s: &Mutex<Store>) -> Vec<String> {
    let mut l: Vec<String> = s.lock().unwrap().view().unwrap().hosts.iter().map(|h| h.label.clone()).collect();
    l.sort();
    l
}

/// Laptop with a host (with a saved password) and a key, syncing through a fresh folder.
fn laptop_in_sync() -> (Mutex<Store>, String) {
    let laptop = device("laptop");
    edit(&laptop, |u| {
        let mut h = host("h1", "db", Auth::Password);
        h.new_password = Some("pw-db-1".into());
        u.hosts.push(h);
    });
    laptop.lock().unwrap().generate_key("deploy", KeyAlgorithm::Ed25519, None, false).unwrap();
    let folder = temp_dir("folder").join("vault");
    laptop.lock().unwrap().sync_enable(&folder.display().to_string(), None).unwrap();
    (laptop, folder.display().to_string())
}

#[tokio::test]
async fn a_new_device_joins_with_a_code_and_both_merge() {
    let (laptop, folder) = laptop_in_sync();
    let my_id = laptop.lock().unwrap().my_id().unwrap().detour_id;
    let code = sync::add_device(&laptop).await.unwrap();
    assert_eq!(code.code.len(), 19, "{}", code.code);

    // The desktop already had a host of its own and a pinned server key.
    let desktop = device("desktop");
    edit(&desktop, |u| u.hosts.push(host("h2", "web", Auth::Agent)));
    desktop.lock().unwrap().record_connection("h2", vec![KnownHost { endpoint: "10.0.0.7:22".into(), key: "ssh-ed25519 AAAA".into(), fingerprint: "SHA256:x".into(), added_at: 1 }]).unwrap();
    assert_ne!(desktop.lock().unwrap().my_id().unwrap().detour_id, my_id);

    // Its own records go to the synced vault only when the person agrees.
    let r = sync::join_folder_sync(&desktop, folder.clone(), code.code.clone(), false).await;
    assert!(matches!(r, Err(Error::SyncHasRecords)), "{r:?}");
    assert!(!desktop.lock().unwrap().sync_status().unwrap().enabled);
    assert_ne!(desktop.lock().unwrap().my_id().unwrap().detour_id, my_id);
    sync::join_folder_sync(&desktop, folder.clone(), code.code.to_lowercase().replace('-', " "), true).await.unwrap();
    // The desktop is now the same person: same Detour ID, both hosts, the password and the key.
    assert_eq!(desktop.lock().unwrap().my_id().unwrap().detour_id, my_id);
    assert_eq!(labels(&desktop), ["db", "web"]);
    let d = desktop.lock().unwrap();
    assert_eq!(d.host_password_in("personal", "h1", false).unwrap().as_deref(), Some("pw-db-1"));
    let key = d.view().unwrap().keys[0].clone();
    assert!(d.export_key(&key.id, None).unwrap().contains("OPENSSH PRIVATE KEY"));
    drop(d);

    // The laptop picks up the desktop's host and pinned key.
    assert!(laptop.lock().unwrap().sync_personal().unwrap());
    assert_eq!(labels(&laptop), ["db", "web"]);
    let req = laptop.lock().unwrap().connect_request("h2", None, None).unwrap();
    assert_eq!(req.known.map(|k| k.fingerprint).as_deref(), Some("SHA256:x"));
    assert!(laptop.lock().unwrap().sync_status().unwrap().problems.is_empty());
}

#[tokio::test]
async fn edits_and_deletes_travel_both_ways() {
    let (laptop, folder) = laptop_in_sync();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");
    sync::join_folder_sync(&desktop, folder, code.code, false).await.unwrap();

    // Different fields of one host changed on both, before either synced: both survive.
    edit(&laptop, |u| u.hosts[0].label = "db-main".into());
    edit(&desktop, |u| u.hosts[0].port = 2222);
    laptop.lock().unwrap().sync_personal().unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    laptop.lock().unwrap().sync_personal().unwrap();
    for d in [&laptop, &desktop] {
        let h = d.lock().unwrap().view().unwrap().hosts[0].clone();
        assert_eq!((h.label.as_str(), h.port), ("db-main", 2222));
    }

    // A new snippet and a deleted key.
    edit(&desktop, |u| {
        u.snippets.push(Snippet { id: "s1".into(), name: "disk".into(), command: "df -h".into(), by_agent: None, tags: vec![] });
        u.keys.clear();
    });
    laptop.lock().unwrap().sync_personal().unwrap();
    let v = laptop.lock().unwrap().view().unwrap();
    assert_eq!(v.snippets.len(), 1);
    assert!(v.keys.is_empty());

    // Groups and their order travel too.
    edit(&laptop, |u| {
        u.groups.as_mut().unwrap().push(Group { id: "g1".into(), name: "Databases".into(), order: 1.0, proxy_id: None, jump_host_id: None });
        u.hosts[0].order = Some(3.5);
    });
    laptop.lock().unwrap().sync_personal().unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    let v = desktop.lock().unwrap().view().unwrap();
    assert_eq!(v.groups.iter().map(|g| (g.name.as_str(), g.order)).collect::<Vec<_>>(), [("Databases", 1.0)]);
    assert_eq!(v.hosts[0].order, Some(3.5));

    // A group's jump host, and its going.
    for jump in [Some("h1".to_string()), None] {
        edit(&laptop, |u| u.groups.as_mut().unwrap()[0].jump_host_id = jump.clone());
        laptop.lock().unwrap().sync_personal().unwrap();
        desktop.lock().unwrap().sync_personal().unwrap();
        for d in [&laptop, &desktop] {
            assert_eq!(d.lock().unwrap().view().unwrap().groups[0].jump_host_id, jump);
        }
    }

    // So do this person's settings of a group, its password included.
    let prefs = GroupPrefsView { key: "personal/team:Databases".into(), proxy: None, jump: None, user: Some("dba".into()), auth: Some(Auth::Password), has_password: false, new_password: Some("pw-dba".into()) };
    laptop.lock().unwrap().group_prefs_set(prefs, false).unwrap();
    laptop.lock().unwrap().sync_personal().unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    let got = desktop.lock().unwrap().group_prefs().unwrap();
    assert_eq!((got[0].key.as_str(), got[0].user.as_deref(), got[0].has_password), ("personal/team:Databases", Some("dba"), true));

    // A password set later on one device reaches the other.
    laptop.lock().unwrap().set_host_password("h1", Some("pw-db-2".into())).unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    assert_eq!(desktop.lock().unwrap().host_password_in("personal", "h1", false).unwrap().as_deref(), Some("pw-db-2"));
}

#[tokio::test]
async fn the_folder_holds_no_secrets_or_names() {
    let (laptop, folder) = laptop_in_sync();
    sync::add_device(&laptop).await.unwrap();
    let mut all = Vec::new();
    for e in walk(PathBuf::from(&folder)) {
        all.extend(std::fs::read(e).unwrap());
    }
    let text = String::from_utf8_lossy(&all);
    for secret in ["pw-db-1", "10.0.0.7", "\"db\"", "deploy", "OPENSSH", "opsuser"] {
        assert!(!text.contains(secret), "{secret} is in the folder");
    }
}

fn walk(dir: PathBuf) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() { out.extend(walk(e.path())) } else { out.push(e.path()) }
    }
    out
}

#[tokio::test]
async fn wrong_codes_and_wrong_folders_are_refused() {
    let (laptop, folder) = laptop_in_sync();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");

    let mut wrong = code.code.clone().into_bytes();
    let last = wrong.len() - 1;
    wrong[last] = if wrong[last] == b'A' { b'B' } else { b'A' };
    let r = sync::join_folder_sync(&desktop, folder.clone(), String::from_utf8(wrong).unwrap(), false).await;
    assert!(matches!(r, Err(Error::InvalidCode)), "{r:?}");
    assert!(matches!(sync::join_folder_sync(&desktop, folder.clone(), "ABCD".into(), false).await, Err(Error::InvalidCode)));
    assert!(!desktop.lock().unwrap().sync_status().unwrap().enabled);

    // A team vault is not a personal one, and the other way round.
    let team = temp_dir("team").join("t");
    let t = team.display().to_string();
    let recovery = Store::new_recovery_key();
    laptop.lock().unwrap().create_team(&t, "Acme", "Me", &recovery).unwrap();
    assert!(matches!(sync::join_folder_sync(&desktop, t, code.code.clone(), false).await, Err(Error::NotASyncVault)));
    assert!(matches!(Store::inspect_team(&folder), Err(Error::NotATeamVault)));
}

#[tokio::test]
async fn turning_sync_on_where_it_already_is_asks_to_join() {
    let (_laptop, folder) = laptop_in_sync();
    let desktop = device("desktop");
    assert!(matches!(desktop.lock().unwrap().sync_enable(&folder, None), Err(Error::SyncExists)));
    // Something else in the folder is just not empty.
    let other = temp_dir("other");
    std::fs::write(other.join("notes.txt"), "x").unwrap();
    assert!(matches!(desktop.lock().unwrap().sync_enable(&other.display().to_string(), None), Err(Error::FolderNotEmpty)));
    assert!(!desktop.lock().unwrap().sync_status().unwrap().enabled);
}

#[tokio::test]
async fn the_recovery_key_joins_without_another_device() {
    let (laptop, folder) = laptop_in_sync();
    let recovery = laptop.lock().unwrap().sync_recovery_key().unwrap();
    drop(laptop); // lost

    let fresh = device("fresh");
    sync::join_folder_sync(&fresh, folder, recovery, false).await.unwrap();
    assert_eq!(labels(&fresh), ["db"]);
}

#[tokio::test]
async fn a_device_in_teams_keeps_its_own_identity() {
    let (laptop, folder) = laptop_in_sync();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");
    let t = temp_dir("team").join("t").display().to_string();
    desktop.lock().unwrap().create_team(&t, "Acme", "Me", &Store::new_recovery_key()).unwrap();
    assert!(matches!(sync::join_folder_sync(&desktop, folder, code.code, false).await, Err(Error::SyncHasTeams)));
}

#[tokio::test]
async fn sync_survives_locking_and_can_be_turned_off() {
    let (laptop, folder) = laptop_in_sync();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");
    sync::join_folder_sync(&desktop, folder, code.code, false).await.unwrap();

    desktop.lock().unwrap().lock();
    desktop.lock().unwrap().unlock("m").unwrap();
    edit(&laptop, |u| u.hosts.push(host("h3", "cache", Auth::Agent)));
    assert!(desktop.lock().unwrap().sync_personal().unwrap());
    assert_eq!(labels(&desktop), ["cache", "db"]);

    desktop.lock().unwrap().sync_disable().unwrap();
    assert!(!desktop.lock().unwrap().sync_status().unwrap().enabled);
    edit(&laptop, |u| u.hosts.clear());
    // Off: nothing comes in, nothing is lost here.
    assert!(desktop.lock().unwrap().sync_personal().is_err());
    assert_eq!(labels(&desktop), ["cache", "db"]);
}


#[tokio::test]
async fn teams_follow_their_person_to_other_devices() {
    let (laptop, folder) = laptop_in_sync();
    let team_dir = temp_dir("team").join("acme").display().to_string();
    let team = laptop.lock().unwrap().create_team(&team_dir, "Acme", "Me", &Store::new_recovery_key()).unwrap();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");
    sync::join_folder_sync(&desktop, folder, code.code, false).await.unwrap();

    // A team in a folder: the desktop knows of it and asks for its folder.
    let pending = desktop.lock().unwrap().pending_teams().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!((pending[0].team_id.as_str(), pending[0].name.as_str(), pending[0].url.is_none()), (team.id.as_str(), "Acme", true));
    // Another team's folder is refused.
    let other = temp_dir("other").join("o").display().to_string();
    desktop.lock().unwrap().create_team(&other, "Other", "Me", &Store::new_recovery_key()).unwrap();
    let other_id = desktop.lock().unwrap().teams().iter().find(|t| t.path == other).unwrap().id.clone();
    assert!(matches!(desktop.lock().unwrap().join_linked_team(&team.id, &other), Err(detour_core::Error::NotATeamVault)));
    let view = desktop.lock().unwrap().join_linked_team(&team.id, &team_dir).unwrap();
    assert!(view.joined, "the same person is already a member");
    assert!(desktop.lock().unwrap().pending_teams().unwrap().is_empty());

    // The desktop's own team reaches the laptop; leaving it on the laptop leaves it on the desktop.
    laptop.lock().unwrap().sync_personal().unwrap();
    assert!(laptop.lock().unwrap().pending_teams().unwrap().iter().any(|p| p.team_id == other_id));
    laptop.lock().unwrap().leave_team(&team.id).unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    let left: Vec<String> = desktop.lock().unwrap().teams().iter().map(|t| t.id.clone()).collect();
    assert_eq!(left, [other_id], "left everywhere");
    assert!(std::path::Path::new(&team_dir).join("vault.json").exists(), "the team's storage is untouched");
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy_dir(&e.path(), &t) } else { std::fs::copy(e.path(), t).unwrap(); }
    }
}

fn files_in(dir: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { out.extend(files_in(&p)) } else { out.push((p.clone(), std::fs::read(&p).unwrap())) }
    }
    out.sort();
    out
}

#[tokio::test]
async fn a_team_put_in_place_of_the_synced_vault_is_refused() {
    let (laptop, folder) = laptop_in_sync();
    let team = temp_dir("team").join("t");
    let recovery = Store::new_recovery_key();
    laptop.lock().unwrap().create_team(&team.display().to_string(), "Acme", "Me", &recovery).unwrap();
    let sync = std::path::Path::new(&folder);
    let sync_meta: serde_json::Value = serde_json::from_slice(&std::fs::read(sync.join("vault.json")).unwrap()).unwrap();

    // The storage serves the team's entries as this person's vault: with the team's id, then with the sync's.
    for keep_team_id in [true, false] {
        std::fs::remove_dir_all(sync).unwrap();
        copy_dir(&team, sync);
        let mut meta: serde_json::Value = serde_json::from_slice(&std::fs::read(sync.join("vault.json")).unwrap()).unwrap();
        meta["personal"] = true.into();
        if !keep_team_id {
            meta["id"] = sync_meta["id"].clone();
        }
        std::fs::write(sync.join("vault.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        let before = files_in(sync);
        assert!(matches!(laptop.lock().unwrap().sync_personal(), Err(Error::NotASyncVault)));
        edit(&laptop, |u| {
            let mut h = host("h9", "bank", Auth::Password);
            h.new_password = Some("PERSONAL-PW".into());
            u.hosts.retain(|h| h.id != "h9");
            u.hosts.push(h);
        });
        assert!(laptop.lock().unwrap().sync_personal().is_err());
        assert_eq!(files_in(sync), before, "nothing of this person's is written there");
    }

    // Nor is this person's own vault joined as a team.
    let (other, mine) = laptop_in_sync();
    let copy = temp_dir("copy").join("v");
    copy_dir(std::path::Path::new(&mine), &copy);
    let mut meta: serde_json::Value = serde_json::from_slice(&std::fs::read(copy.join("vault.json")).unwrap()).unwrap();
    meta["personal"] = false.into();
    std::fs::write(copy.join("vault.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
    let root = meta["root"].as_str().unwrap().to_string();
    assert!(matches!(other.lock().unwrap().join_team(&copy.display().to_string(), &root), Err(Error::NotATeamVault)));
}

/// Deletes from a synced folder every entry but each device's first.
fn keep_first_entries(folder: &str) {
    for d in std::fs::read_dir(std::path::Path::new(folder).join("ops")).unwrap() {
        for f in std::fs::read_dir(d.unwrap().path()).unwrap() {
            let f = f.unwrap();
            if f.file_name() != "00000001.json" {
                std::fs::remove_file(f.path()).unwrap();
            }
        }
    }
}

#[tokio::test]
async fn a_synced_vault_that_lost_changes_changes_nothing_here() {
    let (laptop, folder) = laptop_in_sync();
    let team = temp_dir("team").join("t").display().to_string();
    laptop.lock().unwrap().create_team(&team, "Acme", "Me", &Store::new_recovery_key()).unwrap();
    laptop.lock().unwrap().sync_personal().unwrap();
    edit(&laptop, |u| u.hosts.push(host("h2", "web", Auth::Agent)));

    keep_first_entries(&folder);
    let r = laptop.lock().unwrap().sync_personal();
    assert!(matches!(r, Err(Error::SyncDamaged)), "{r:?}");
    // Everything here stays, the team too, and the status says why syncing stopped.
    assert_eq!(labels(&laptop), ["db", "web"]);
    assert_eq!(laptop.lock().unwrap().view().unwrap().keys.len(), 1);
    assert_eq!(laptop.lock().unwrap().teams().len(), 1);
    let st = laptop.lock().unwrap().sync_status().unwrap();
    assert_eq!(st.error.as_ref().and_then(|e| e["kind"].as_str()), Some("syncDamaged"));
    assert!(!st.problems.is_empty());
    // Nothing was written to it either: the folder still holds just the first entries.
    let ops = std::path::Path::new(&folder).join("ops");
    for d in std::fs::read_dir(&ops).unwrap() {
        assert_eq!(std::fs::read_dir(d.unwrap().path()).unwrap().count(), 1);
    }
    // After locking (heads come from the saved vault) it stays paused.
    laptop.lock().unwrap().lock();
    laptop.lock().unwrap().unlock("m").unwrap();
    assert!(matches!(laptop.lock().unwrap().sync_personal(), Err(Error::SyncDamaged)));
    assert_eq!(labels(&laptop), ["db", "web"]);
}

#[tokio::test]
async fn many_deletions_from_another_device_wait_for_the_person() {
    let (laptop, folder) = laptop_in_sync();
    edit(&laptop, |u| {
        for i in 2..=4 {
            u.hosts.push(host(&format!("h{i}"), &format!("web{i}"), Auth::Agent));
        }
    });
    laptop.lock().unwrap().sync_personal().unwrap();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");
    sync::join_folder_sync(&desktop, folder, code.code, false).await.unwrap();
    assert_eq!(labels(&desktop).len(), 4);

    // One deletion goes through by itself.
    edit(&desktop, |u| u.hosts.retain(|h| h.id != "h4"));
    desktop.lock().unwrap().sync_personal().unwrap();
    laptop.lock().unwrap().sync_personal().unwrap();
    assert_eq!(labels(&laptop), ["db", "web2", "web3"]);

    // All hosts at once wait: nothing is deleted or sent until the person agrees.
    edit(&desktop, |u| u.hosts.clear());
    desktop.lock().unwrap().sync_personal().unwrap();
    edit(&laptop, |u| u.snippets.push(Snippet { id: "s1".into(), name: "disk".into(), command: "df".into(), by_agent: None, tags: vec![] }));
    let r = laptop.lock().unwrap().sync_personal();
    assert!(matches!(r, Err(Error::SyncDeletes { count: 3 })), "{r:?}");
    assert_eq!(labels(&laptop), ["db", "web2", "web3"]);
    let r = laptop.lock().unwrap().sync_personal();
    assert!(matches!(r, Err(Error::SyncDeletes { count: 3 })), "asked again until answered: {r:?}");

    laptop.lock().unwrap().sync_allow_deletions().unwrap();
    laptop.lock().unwrap().sync_personal().unwrap();
    assert!(labels(&laptop).is_empty());
    assert_eq!(laptop.lock().unwrap().view().unwrap().snippets.len(), 1, "what was made here meanwhile went out");
    desktop.lock().unwrap().sync_personal().unwrap();
    assert_eq!(desktop.lock().unwrap().view().unwrap().snippets.len(), 1);
    // Agreeing counts once.
    assert!(laptop.lock().unwrap().sync_allow_deletions().is_err());
}

#[tokio::test]
async fn a_pairing_code_works_once() {
    let (laptop, folder) = laptop_in_sync();
    let code = sync::add_device(&laptop).await.unwrap();
    sync::join_folder_sync(&device("desktop"), folder.clone(), code.code.clone(), false).await.unwrap();
    let r = sync::join_folder_sync(&device("tablet"), folder.clone(), code.code.clone(), false).await;
    assert!(matches!(r, Err(Error::InvalidCode)), "{r:?}");
    // The offer is gone from the folder once a device that had it syncs.
    laptop.lock().unwrap().sync_personal().unwrap();
    let pair = std::path::Path::new(&folder).join("pair");
    assert!(std::fs::read_dir(pair).unwrap().flatten().all(|e| e.path().extension().is_some_and(|x| x == "used")));
    // A new code still works.
    let code = sync::add_device(&laptop).await.unwrap();
    sync::join_folder_sync(&device("tablet"), folder, code.code, false).await.unwrap();
}

#[test]
fn a_github_sign_in_goes_only_to_github() {
    use detour_core::team::git::GitRemote;
    let mut s = Store::open(temp_dir("gh"));
    s.create("m").unwrap();
    let remote = |url: &str| GitRemote { url: url.into(), auth: Auth::Password, token: None, github: true };
    for other in ["https://example.com/me/vault.git", "https://github.com.example.com/me/vault.git", "https://x@evil.example/github.com/vault.git"] {
        let r = s.git_remote(&remote(other), None);
        assert!(matches!(&r, Err(Error::Git { message }) if message.contains("only for github.com")), "{other}: {:?}", r.is_ok());
    }
    assert!(s.git_remote(&remote("https://github.com/me/vault.git"), None).is_ok());
}

#[tokio::test]
async fn an_agents_mark_on_a_snippet_and_its_going_reach_the_other_device() {
    use detour_core::model::AgentMark;
    let (laptop, folder) = laptop_in_sync();
    let code = sync::add_device(&laptop).await.unwrap();
    let desktop = device("desktop");
    sync::join_folder_sync(&desktop, folder, code.code, true).await.unwrap();

    // As the core writes an agent's edit: the snippet with its mark.
    edit(&laptop, |u| u.snippets.push(Snippet { id: "s1".into(), name: "deploy".into(), command: "make deploy".into(), by_agent: Some(AgentMark { agent: "Codex".into(), at: 7 }), tags: vec![] }));
    laptop.lock().unwrap().sync_personal().unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    assert_eq!(desktop.lock().unwrap().snippet_mark("personal", "s1").unwrap().map(|m| m.agent), Some("Codex".into()));

    // Said yes to on the desktop: the laptop no longer asks either.
    desktop.lock().unwrap().snippet_ack("personal", "s1").unwrap();
    desktop.lock().unwrap().sync_personal().unwrap();
    laptop.lock().unwrap().sync_personal().unwrap();
    assert!(laptop.lock().unwrap().snippet_mark("personal", "s1").unwrap().is_none());
}
