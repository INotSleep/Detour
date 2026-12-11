//! Moving over from other SSH clients: PuTTY sessions with a .ppk key, forwards and a proxy,
//! MobaXterm bookmarks through a gateway.

use std::path::PathBuf;

use detour_core::foreign::Client;
use detour_core::model::{Auth, Proxy, TunnelKind};
use detour_core::store::Store;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("detour-foreign-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

const PPK: &str = "PuTTY-User-Key-File-3: ssh-ed25519
Encryption: none
Comment: user@example.com
Public-Lines: 2
AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XF
Sqti
Private-Lines: 1
AAAAILYGwiLRDBba4WxwpNRRc0cuxhfgXGVpINJuVsCPtZHt
Private-MAC: 94140d0344fad6aa1bf7b71e9c93db11ccac8a232f8a51e11c024869d608c82d
";

#[test]
fn putty_sessions_come_with_their_key_forwards_and_proxy() {
    let dir = temp_dir("putty");
    let key = dir.join("web.ppk");
    std::fs::write(&key, PPK).unwrap();
    // In a .reg file a backslash in a value is written twice.
    let k = key.display().to_string().replace('\\', r"\\");
    let reg = format!(
        r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\web]
"HostName"="10.0.0.5"
"PortNumber"=dword:00000016
"UserName"="deploy"
"Protocol"="ssh"
"PublicKeyFile"="{k}"
"PortForwardings"="L8080=localhost:80,D1080"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\behind]
"HostName"="10.1.0.9"
"PortNumber"=dword:00000016
"Protocol"="ssh"
"ProxyMethod"=dword:00000002
"ProxyHost"="proxy.lan"
"ProxyPort"=dword:00000438
"#
    )
    .replace('\n', "\r\n");
    // .reg files are UTF-16 with a byte order mark.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(reg.encode_utf16().flat_map(u16::to_le_bytes));
    let file = dir.join("putty.reg");
    std::fs::write(&file, bytes).unwrap();

    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let p = s.foreign_preview(Client::Putty, Some(&file)).unwrap();
    assert_eq!(p.hosts.len(), 2);
    assert!(p.hosts.iter().all(|h| !h.exists && !h.key_missing));

    let r = s.foreign_import(Client::Putty, Some(&file), &["web".into(), "behind".into()]).unwrap();
    assert_eq!((r.hosts, r.keys, r.tunnels), (2, 1, 2));
    let v = s.view().unwrap();
    let web = v.hosts.iter().find(|h| h.label == "web").unwrap();
    assert_eq!((web.address.as_str(), web.user.as_str(), web.group.as_str()), ("10.0.0.5", "deploy", "PuTTY"));
    let Auth::Key { key_id } = &web.auth else { panic!("{:?}", web.auth) };
    assert!(s.export_key(key_id, None).unwrap().contains("OPENSSH PRIVATE KEY"), "a .ppk key is kept as OpenSSH");
    let kinds: Vec<_> = v.tunnels.iter().map(|t| (t.kind, t.bind_port, t.via_host_id == web.id)).collect();
    assert_eq!(kinds, [(TunnelKind::Local, 8080, true), (TunnelKind::Dynamic, 1080, true)]);
    let behind = v.hosts.iter().find(|h| h.label == "behind").unwrap();
    assert!(matches!(&behind.proxy, Some(Proxy::Socks5 { address, port: 1080, .. }) if address == "proxy.lan"));

    // Again: nothing new.
    let p = s.foreign_preview(Client::Putty, Some(&file)).unwrap();
    assert!(p.hosts.iter().all(|h| h.exists));
    let r = s.foreign_import(Client::Putty, Some(&file), &["web".into()]).unwrap();
    assert_eq!(r.hosts, 0);
}

#[test]
fn mobaxterm_bookmarks_go_through_their_gateway() {
    let dir = temp_dir("moba");
    let ini = dir.join("MobaXterm.ini");
    std::fs::write(&ini, "[Bookmarks_1]\r\nSubRep=Prod\r\nImgNum=41\r\ndb= #109#0%db.lan%22%pg%%-1%-1%%gw.lan%2222%ops%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10#0# #-1\r\n").unwrap();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let r = s.foreign_import(Client::Mobaxterm, Some(&ini), &["Prod/db".into()]).unwrap();
    assert_eq!(r.hosts, 2, "the gateway comes as a host of its own");
    let v = s.view().unwrap();
    let db = v.hosts.iter().find(|h| h.label == "db").unwrap();
    let gw = v.hosts.iter().find(|h| h.address == "gw.lan").unwrap();
    assert_eq!((gw.port, gw.user.as_str(), db.group.as_str()), (2222, "ops", "Prod"));
    assert_eq!(db.proxy, Some(Proxy::Jump { host_id: gw.id.clone() }));
}

#[test]
fn key_files_named_by_a_list_are_read_only_on_import() {
    let dir = temp_dir("keys");
    std::fs::write(dir.join("notakey.ppk"), "text").unwrap();
    std::fs::write(dir.join("web.ppk"), PPK).unwrap();
    // In a .reg file a backslash in a value is written twice.
    let path = |name: &str| dir.join(name).display().to_string().replace('\\', r"\\");
    let share = if cfg!(windows) { r"\\\\192.0.2.1\\keys\\id.ppk".to_string() } else { "/dev/zero".to_string() };
    let session = |name: &str, key: &str| format!("[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\{name}]\r\n\"HostName\"=\"{name}.lan\"\r\n\"PublicKeyFile\"=\"{key}\"\r\n");
    let reg = [session("plain", &path("notakey.ppk")), session("web", &path("web.ppk")), session("share", &share)].concat();
    let file = dir.join("putty.reg");
    std::fs::write(&file, reg).unwrap();

    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let started = std::time::Instant::now();
    let p = s.foreign_preview(Client::Putty, Some(&file)).unwrap();
    let missing: Vec<(&str, bool)> = p.hosts.iter().map(|h| (h.host.label.as_str(), h.key_missing)).collect();
    assert_eq!(missing, [("plain", false), ("web", false), ("share", true)]);
    let r = s.foreign_import(Client::Putty, Some(&file), &["plain".into(), "web".into(), "share".into()]).unwrap();
    assert_eq!((r.hosts, r.keys), (3, 1));
    let v = s.view().unwrap();
    let auth = |label: &str| v.hosts.iter().find(|h| h.label == label).unwrap().auth.clone();
    assert!(matches!(auth("web"), Auth::Key { .. }) && matches!(auth("plain"), Auth::Agent) && matches!(auth("share"), Auth::Agent));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn import_files_are_read_apart_from_the_store() {
    let dir = temp_dir("apart");
    let ini = dir.join("MobaXterm.ini");
    std::fs::write(&ini, "[Bookmarks]\r\nbox= #109#0%10.0.0.9%22%root%\r\n").unwrap();
    // Read with nothing unlocked; brought in afterwards.
    let files = detour_core::store::ForeignFiles::read(Client::Mobaxterm, Some(&ini), &["/box".into()]).unwrap();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    assert_eq!(s.foreign_import_files(files, &["/box".into()]).unwrap().hosts, 1);
}

#[test]
fn a_host_whose_way_there_a_vault_cant_hold_stays_out() {
    let dir = temp_dir("moba-odd");
    let ini = dir.join("MobaXterm.ini");
    std::fs::write(&ini, "[Bookmarks_1]\r\nSubRep=Prod\r\nImgNum=41\r\ndb= #109#0%db.lan%22%pg%%-1%-1%%gw.lan%2222%o;ps%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10#0# #-1\r\n").unwrap();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let p = s.foreign_preview(Client::Mobaxterm, Some(&ini)).unwrap();
    assert_eq!(p.hosts[0].invalid.as_deref(), Some("user"));
    let r = s.foreign_import(Client::Mobaxterm, Some(&ini), &["Prod/db".into()]).unwrap();
    assert_eq!(r.hosts, 0);
    assert!(s.view().unwrap().hosts.is_empty());
}

#[test]
fn a_list_goes_into_a_team_with_its_passwords() {
    use detour_core::store::ForeignFiles;
    let dir = temp_dir("csv");
    let file = dir.join("hosts.csv");
    std::fs::write(&file, "Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password\nProd,web,,10.0.0.1,ssh,22,root,s3cret\nProd,db,,10.0.0.2,ssh,22,root,\n").unwrap();
    let mut s = Store::open(temp_dir("store"));
    s.create("m").unwrap();
    let shared = temp_dir("shared").join("acme");
    let team = s.create_team(shared.to_str().unwrap(), "Acme", "Me", &Store::new_recovery_key()).unwrap().id;

    let preview = s.foreign_preview_in(&team, ForeignFiles::read(Client::Csv, Some(&file), &[]).unwrap()).unwrap();
    let keys: Vec<String> = preview.hosts.iter().map(|h| h.host.key.clone()).collect();
    let r = s.foreign_import_files_in(&team, ForeignFiles::read(Client::Csv, Some(&file), &keys).unwrap(), &keys).unwrap();
    assert_eq!(r.hosts, 2);
    let data = s.team_view(&team).unwrap().data;
    let web = data.hosts.iter().find(|h| h.label == "web").unwrap();
    assert!(web.has_password && web.group == "Prod");
    assert!(!data.hosts.iter().find(|h| h.label == "db").unwrap().has_password);
    assert_eq!(s.connect_request_in(&team, &web.id, None, None).unwrap().host.password.as_deref(), Some("s3cret"));
    assert!(s.view().unwrap().hosts.is_empty());
    assert!(s.foreign_preview_in(&team, ForeignFiles::read(Client::Csv, Some(&file), &[]).unwrap()).unwrap().hosts.iter().all(|h| h.exists));
}
