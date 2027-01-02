//! Moving over from OpenSSH: a made-up ~/.ssh with the usual tricks.

use std::path::PathBuf;

use detour_core::keys;
use detour_core::model::{Auth, KeyAlgorithm, Proxy};
use detour_core::store::Store;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("detour-import-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

const CONFIG: &str = r#"
# Work
Host web
  HostName 10.0.0.5
  User deploy
  IdentityFile ~/.ssh/id_test

Host db
  HostName db.internal
  ProxyJump web
  ForwardAgent yes
  KexAlgorithms +diffie-hellman-group1-sha1

Host far
    HostName=10.9.9.9
    ProxyJump ops@hop1.example:2200,web

Host *.prod !api-old.prod
  User prodadmin

Host api.prod api-old.prod
  IdentityFile ~/.ssh/id_locked

Include conf.d/*

Host *
  User defuser
  Port 2022
"#;

/// A home folder with `.ssh` in it; returns `.ssh`.
fn home() -> PathBuf {
    let ssh = temp_dir("home").join(".ssh");
    std::fs::create_dir_all(ssh.join("conf.d")).unwrap();
    std::fs::write(ssh.join("config"), CONFIG).unwrap();
    std::fs::write(ssh.join("conf.d/legacy"), "Host legacy\n  HostName 1.2.3.4\n  ProxyCommand nc %h %p\n").unwrap();
    let plain = keys::generate("test", KeyAlgorithm::Ed25519, None, false).unwrap();
    std::fs::write(ssh.join("id_test"), keys::export(&plain, None).unwrap()).unwrap();
    let locked = keys::generate("locked", KeyAlgorithm::Ed25519, Some("secret"), false).unwrap();
    std::fs::write(ssh.join("id_locked"), keys::export(&locked, None).unwrap()).unwrap();
    let pk = plain.public_key.clone();
    let mut parts = pk.split_whitespace();
    let (kind, data) = (parts.next().unwrap(), parts.next().unwrap());
    std::fs::write(
        ssh.join("known_hosts"),
        format!("10.0.0.5,web.example {kind} {data}\n[10.9.9.9]:2022 {kind} {data}\n|1|abc=|def= {kind} {data}\n@cert-authority *.prod {kind} {data}\n*.wild {kind} {data}\n"),
    )
    .unwrap();
    ssh
}

#[test]
fn reads_hosts_as_ssh_does() {
    let ssh = home();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let p = s.ssh_import_preview_from(&ssh).unwrap();
    assert!(p.config_found);
    let get = |a: &str| p.hosts.iter().find(|h| h.host.alias == a).unwrap_or_else(|| panic!("{a}"));
    let names: Vec<&str> = p.hosts.iter().map(|h| h.host.alias.as_str()).collect();
    assert_eq!(names, ["web", "db", "far", "api.prod", "api-old.prod", "legacy"], "patterns are not hosts");

    let web = &get("web").host;
    assert_eq!((web.address.as_str(), web.port, web.user.as_str()), ("10.0.0.5", 2022, "deploy"), "Host * fills in what web did not say");
    assert_eq!(web.key_file.as_deref(), Some(ssh.join("id_test").to_str().unwrap()));
    assert_eq!(get("db").host.jumps, ["web"]);
    assert_eq!(get("far").host.address, "10.9.9.9");
    assert_eq!(get("api.prod").host.user, "prodadmin");
    assert_eq!(get("api-old.prod").host.user, "defuser", "a negated pattern keeps a host out");
    assert_eq!(get("legacy").host.unsupported.as_deref(), Some("proxyCommand"));
    assert_eq!((p.known_new, p.known_hashed), (3, 1), "names of a line count one by one; hashed, wildcard and CA lines don't");
}

#[test]
fn imports_hosts_keys_routes_and_known_hosts() {
    let ssh = home();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let r = s.ssh_import_from(&ssh, &["far".into(), "db".into(), "api.prod".into()], true).unwrap();
    // far, db, web (they go through it), hop1 (written out in far's ProxyJump), api.prod.
    assert_eq!((r.hosts, r.keys, r.known), (5, 2, 3));

    let v = s.view().unwrap();
    let id = |label: &str| v.hosts.iter().find(|h| h.label == label).unwrap_or_else(|| panic!("{label}")).id.clone();
    let host = |label: &str| v.hosts.iter().find(|h| h.label == label).unwrap().clone();
    assert_eq!(host("db").proxy, Some(Proxy::Jump { host_id: id("web") }));
    assert_eq!(host("far").proxy, Some(Proxy::Jump { host_id: id("web") }));
    let hop = host("ops@hop1.example:2200");
    assert_eq!((hop.address.as_str(), hop.port, hop.user.as_str()), ("hop1.example", 2200, "ops"));
    assert!(matches!(host("web").auth, Auth::Key { .. }));
    assert!(host("db").forward_agent && !host("web").forward_agent);
    assert!(host("db").old_algorithms && !host("web").old_algorithms);
    // An encrypted key comes in as it is; its passphrase is asked when it is used.
    let locked = v.keys.iter().find(|k| k.name == "id_locked").unwrap();
    assert!(locked.has_passphrase && !locked.passphrase_saved);
    assert!(s.export_key(&locked.id, None).unwrap().contains("OPENSSH PRIVATE KEY"));

    // The connection to far goes far <- web; web is reachable directly.
    let req = s.connect_request(&id("far"), None, None).unwrap();
    assert!(matches!(&req.route, detour_core::ssh::Route::Jump(j) if j.host.label == "web"));
    assert_eq!(req.known.as_ref().map(|k| k.endpoint.as_str()), Some("10.9.9.9:2022"));

    // A second import changes nothing.
    let again = s.ssh_import_preview_from(&ssh).unwrap();
    assert!(again.hosts.iter().filter(|h| ["far", "db", "web", "api.prod"].contains(&h.host.alias.as_str())).all(|h| h.exists));
    assert_eq!(again.known_new, 0);
    let r = s.ssh_import_from(&ssh, &["far".into(), "db".into()], true).unwrap();
    assert_eq!((r.hosts, r.keys, r.known), (0, 0, 0));
}

#[test]
fn certificates_come_with_their_keys() {
    let ssh = temp_dir("certs").join(".ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    let ca = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    let user = russh::keys::ssh_key::certificate::CertType::User;
    let next = keys::generate("next", KeyAlgorithm::Ed25519, None, false).unwrap();
    let named = keys::generate("named", KeyAlgorithm::Ed25519, None, false).unwrap();
    let next_cert = keys::test_certificate(&next.public_key, &ca, &["deploy"], 0, u64::MAX, user);
    let named_cert = keys::test_certificate(&named.public_key, &ca, &["ops"], 0, u64::MAX, user);
    std::fs::write(ssh.join("id_next"), keys::export(&next, None).unwrap()).unwrap();
    std::fs::write(ssh.join("id_next-cert.pub"), format!("{next_cert}
")).unwrap();
    std::fs::write(ssh.join("id_named"), keys::export(&named, None).unwrap()).unwrap();
    std::fs::write(ssh.join("certs.pub"), format!("{named_cert}
")).unwrap();
    // `id_named-cert.pub` holds another key's certificate: `CertificateFile` is the one that counts.
    std::fs::write(ssh.join("id_named-cert.pub"), &next_cert).unwrap();
    std::fs::write(ssh.join("config"), "Host a
  HostName 10.0.0.1
  IdentityFile ~/.ssh/id_next

Host b
  HostName 10.0.0.2
  IdentityFile ~/.ssh/id_named
  CertificateFile ~/.ssh/certs.pub
").unwrap();

    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    s.ssh_import_from(&ssh, &["a".into(), "b".into()], false).unwrap();
    let v = s.view().unwrap();
    let cert_of = |name: &str| v.keys.iter().find(|k| k.name == name).unwrap().certificate.clone().map(|c| c.principals);
    assert_eq!(cert_of("id_next"), Some(vec!["deploy".to_string()]));
    assert_eq!(cert_of("id_named"), Some(vec!["ops".to_string()]));
    let b = v.hosts.iter().find(|h| h.label == "b").unwrap();
    let c = s.host_certificate_in("personal", &b.id).unwrap().unwrap();
    assert!(!c.for_user, "the host logs in as this computer's user, not ops");
}

#[test]
fn no_config_is_an_empty_preview() {
    let ssh = temp_dir("empty").join(".ssh");
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let p = s.ssh_import_preview_from(&ssh).unwrap();
    assert!(!p.config_found && p.hosts.is_empty() && p.known_new == 0);
}

#[test]
fn key_files_are_read_only_on_import() {
    let ssh = temp_dir("keys").join(".ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    // Not a key: the preview only sees that the file is there.
    std::fs::write(ssh.join("notakey"), "text").unwrap();
    let mut config = String::from("Host plain\n  IdentityFile ~/.ssh/notakey\nHost gone\n  IdentityFile ~/.ssh/nothing\n");
    #[cfg(windows)]
    config.push_str("Host share\n  IdentityFile \\\\192.0.2.1\\keys\\id\nHost device\n  IdentityFile C:\\keys\\NUL\n");
    #[cfg(unix)]
    {
        let fifo = ssh.join("fifo");
        let c = std::ffi::CString::new(fifo.display().to_string()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        config.push_str("Host share\n  IdentityFile ~/.ssh/fifo\nHost device\n  IdentityFile /dev/zero\n");
    }
    std::fs::write(ssh.join("config"), config).unwrap();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let started = std::time::Instant::now();
    let p = s.ssh_import_preview_from(&ssh).unwrap();
    let missing: Vec<(&str, bool)> = p.hosts.iter().map(|h| (h.host.alias.as_str(), h.key_missing)).collect();
    assert_eq!(missing, [("plain", false), ("gone", true), ("share", true), ("device", true)]);
    let r = s.ssh_import_from(&ssh, &["plain".into(), "share".into(), "device".into()], false).unwrap();
    assert_eq!((r.hosts, r.keys), (3, 0));
    assert!(s.view().unwrap().hosts.iter().all(|h| matches!(h.auth, Auth::Agent)));
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "nothing waits on a share, a pipe or a device");
}

#[test]
fn hosts_a_vault_cant_hold_stay_out() {
    let ssh = temp_dir("odd").join(".ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    let config = "Host ok\n  HostName 10.0.0.1\n  User me\n\
                  Host flag\n  HostName -oProxyCommand=x\n\
                  Host spaced\n  HostName 10.0.0.2\n  User \"a b\"\n\
                  Host behind\n  HostName 10.0.0.3\n  ProxyJump flag\n\
                  Host written\n  HostName 10.0.0.4\n  ProxyJump x;y@hop.example\n";
    std::fs::write(ssh.join("config"), config).unwrap();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let p = s.ssh_import_preview_from(&ssh).unwrap();
    let invalid: Vec<(&str, Option<&str>)> = p.hosts.iter().map(|h| (h.host.alias.as_str(), h.invalid.as_deref())).collect();
    assert_eq!(invalid, [("ok", None), ("flag", Some("address")), ("spaced", Some("user")), ("behind", Some("address")), ("written", Some("user"))]);
    let r = s.ssh_import_from(&ssh, &["ok".into(), "flag".into(), "spaced".into(), "behind".into(), "written".into()], false).unwrap();
    assert_eq!(r.hosts, 1);
    assert_eq!(s.view().unwrap().hosts.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), ["ok"]);
}

#[test]
fn imports_into_a_team_as_a_members_edit() {
    use detour_core::store::SshImportFiles;
    let ssh = home();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let team = s.create_team(temp_dir("shared").join("acme").to_str().unwrap(), "Acme", "Me", &Store::new_recovery_key()).unwrap().id;
    let chosen: Vec<String> = vec!["far".into(), "db".into()];
    let r = s.ssh_import_files_in(&team, SshImportFiles::read(&ssh, &chosen), &chosen, true).unwrap();
    assert_eq!((r.hosts, r.keys, r.known), (4, 1, 3));

    // The hosts, the key and the routes are the team's; the server keys and nothing else are this person's.
    let data = s.team_view(&team).unwrap().data;
    let id = |label: &str| data.hosts.iter().find(|h| h.label == label).unwrap_or_else(|| panic!("{label}")).id.clone();
    assert_eq!(data.hosts.iter().find(|h| h.label == "db").unwrap().proxy, Some(Proxy::Jump { host_id: id("web") }));
    assert!(matches!(&data.hosts.iter().find(|h| h.label == "web").unwrap().auth, Auth::Key { key_id } if data.keys.iter().any(|k| &k.id == key_id)));
    let mine = s.view().unwrap();
    assert!(mine.hosts.is_empty() && mine.keys.is_empty());
    let req = s.connect_request_in(&team, &id("far"), None, None).unwrap();
    assert_eq!(req.known.as_ref().map(|k| k.endpoint.as_str()), Some("10.9.9.9:2022"));

    // Against the team they are there already; against the person's own vault they aren't.
    let files = SshImportFiles::read(&ssh, &[]);
    let here = |p: detour_core::store::ImportPreview| p.hosts.iter().filter(|h| h.exists).map(|h| h.host.alias.clone()).collect::<Vec<_>>();
    assert_eq!(here(s.ssh_import_preview_in(&team, &files).unwrap()), ["web", "db", "far"]);
    assert!(here(s.ssh_import_preview_in("personal", &files).unwrap()).is_empty());
    let again = s.ssh_import_files_in(&team, SshImportFiles::read(&ssh, &chosen), &chosen, true).unwrap();
    assert_eq!((again.hosts, again.keys, again.known), (0, 0, 0));
}
