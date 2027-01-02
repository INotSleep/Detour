//! Hosts back out to OpenSSH: `~/.ssh/config` entries and `ssh` commands.
//! The same as `src/lib/sshConfig.ts`, which the app's demo uses.
//!
//! A team's hosts are written by other people, and an ssh config or a pasted command runs
//! what it says: a value goes in only when `valid` allows it, and quoted where ssh or a
//! shell would read it as more than a word.

use std::collections::HashMap;

use crate::model::{Auth, HostView, KeyView, Proxy, ProxyKind, ProxyView};
use crate::valid;

/// A name ssh takes after `Host`: letters, digits and `._+@:-`, nothing it would read as a
/// pattern, a comment or another word.
fn alias(label: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in label.trim().chars() {
        if !(c.is_alphanumeric() || "._+@:-".contains(c)) {
            gap = true;
        } else {
            if gap {
                out.push('-');
                gap = false;
            }
            out.push(c);
        }
    }
    if gap {
        out.push('-');
    }
    if out.is_empty() { "host".into() } else { out }
}

/// A file name for a key, the same on every system.
pub fn key_file_name(name: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.trim().chars() {
        if c.is_whitespace() || valid::is_hidden(c) || "\\/:*?\"<>|".contains(c) {
            gap = true;
        } else {
            if gap {
                out.push('-');
                gap = false;
            }
            out.push(c);
        }
    }
    if gap {
        out.push('-');
    }
    if out.is_empty() { "key".into() } else { out }
}

/// A value of an ssh config line: quoted when it has spaces or quotes, which ssh reads as more
/// than one word.
fn arg(s: &str) -> String {
    if s.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// An argument of a POSIX shell command, quoted when it holds more than plain characters.
pub fn shell_word(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// An argument of a `ProxyCommand`: ssh runs it through the shell after expanding `%` tokens.
fn proxy_word(s: &str) -> String {
    shell_word(s).replace('%', "%%")
}

/// Who logs in: a team host may have this person's own login instead of the shared one.
fn login(h: &HostView) -> (&str, &Auth) {
    match &h.own {
        Some(o) if o.active => (&o.user, &o.auth),
        _ => (&h.user, &h.auth),
    }
}

/// The keys these hosts log in with.
pub fn keys_of<'k>(hosts: &[HostView], keys: &'k [KeyView]) -> Vec<&'k KeyView> {
    let ids: Vec<&str> = hosts.iter().filter_map(|h| if let (_, Auth::Key { key_id }) = login(h) { Some(key_id.as_str()) } else { None }).collect();
    keys.iter().filter(|k| ids.contains(&k.id.as_str())).collect()
}

/// The hosts with the jump hosts they go through, which their entries name.
pub fn with_jumps(hosts: &[HostView], all: &[HostView]) -> Vec<HostView> {
    let mut out: Vec<HostView> = hosts.to_vec();
    let mut i = 0;
    while i < out.len() {
        if let Some(Proxy::Jump { host_id }) = &out[i].proxy
            && let Some(j) = all.iter().find(|h| &h.id == host_id)
            && !out.iter().any(|h| h.id == j.id)
        {
            out.push(j.clone());
        }
        i += 1;
    }
    out
}

/// The hosts as `~/.ssh/config` entries. A key file is where `key_paths` says (by key id),
/// otherwise `~/.ssh/<key name>`; a key's certificate where `cert_paths` says, otherwise next to
/// it (`<key file>-cert.pub`). Passwords can't go into an ssh config.
pub fn ssh_config(hosts: &[HostView], all: &[HostView], keys: &[KeyView], proxies: &[ProxyView], key_paths: &HashMap<String, String>, cert_paths: &HashMap<String, String>) -> String {
    let mut list = with_jumps(hosts, all);
    // Hosts without a group first, then group by group, so a group's comment heads only its hosts.
    list.sort_by(|a, b| match (a.group.is_empty(), b.group.is_empty()) {
        _ if a.group == b.group => std::cmp::Ordering::Equal,
        (true, _) => std::cmp::Ordering::Less,
        (_, true) => std::cmp::Ordering::Greater,
        _ => a.group.cmp(&b.group),
    });
    let mut names: HashMap<String, String> = HashMap::new();
    let mut taken: Vec<String> = Vec::new();
    for h in &list {
        let base = alias(&h.label);
        let mut name = base.clone();
        let mut n = 2;
        while taken.contains(&name.to_lowercase()) {
            name = format!("{base}-{n}");
            n += 1;
        }
        taken.push(name.to_lowercase());
        names.insert(h.id.clone(), name);
    }

    let mut blocks: Vec<String> = Vec::new();
    let mut group: Option<&str> = None;
    for h in &list {
        let mut lines: Vec<String> = Vec::new();
        if !h.group.is_empty() && group != Some(h.group.as_str()) {
            lines.push(format!("# {}", valid::without_hidden(&h.group)));
        }
        group = Some(h.group.as_str());
        let (user, auth) = login(h);
        if !valid::address(&h.address) || !valid::user(user) {
            lines.push(format!("# {}: left out, its address or user name has characters ssh would misread", names[&h.id]));
            blocks.push(lines.join("\n"));
            continue;
        }
        lines.push(format!("Host {}", names[&h.id]));
        lines.push(format!("  HostName {}", h.address));
        lines.push(format!("  User {user}"));
        if h.port != 22 {
            lines.push(format!("  Port {}", h.port));
        }
        if let Auth::Key { key_id } = auth
            && let Some(k) = keys.iter().find(|k| &k.id == key_id)
        {
            let path = key_paths.get(&k.id).cloned().unwrap_or_else(|| format!("~/.ssh/{}", key_file_name(&k.name)));
            lines.push(format!("  IdentityFile {}", arg(&path)));
            if k.certificate.is_some() {
                let cert = cert_paths.get(&k.id).cloned().unwrap_or_else(|| format!("{path}-cert.pub"));
                lines.push(format!("  CertificateFile {}", arg(&cert)));
            }
            lines.push("  IdentitiesOnly yes".into());
        }
        let saved = h.proxy_id.as_ref().and_then(|id| proxies.iter().find(|p| &p.id == id));
        let route = match saved {
            Some(p) => match &p.kind {
                ProxyKind::Socks5 { address, port, user } => Some(Proxy::Socks5 { address: address.clone(), port: *port, user: user.clone() }),
                ProxyKind::Http { address, port, user } => Some(Proxy::Http { address: address.clone(), port: *port, user: user.clone() }),
                // OpenSSH has no way through these.
                ProxyKind::Wireguard { .. } | ProxyKind::Vless { .. } => {
                    let kind = if matches!(p.kind, ProxyKind::Wireguard { .. }) { "WireGuard" } else { "VLESS" };
                    lines.push(format!("  # Detour reaches it through {kind} proxy \"{}\"", valid::without_hidden(&p.name)));
                    None
                }
            },
            None => h.proxy.clone(),
        };
        match &route {
            Some(Proxy::Jump { host_id }) => {
                let safe = list.iter().find(|j| &j.id == host_id).is_some_and(|j| valid::address(&j.address) && valid::user(login(j).0));
                match names.get(host_id) {
                    Some(n) if safe => lines.push(format!("  ProxyJump {n}")),
                    Some(n) => lines.push(format!("  # goes through {n}, which is left out")),
                    None => {}
                }
            }
            Some(Proxy::Socks5 { address, .. } | Proxy::Http { address, .. }) if !valid::address(address) || !route.as_ref().and_then(Proxy::user).is_none_or(valid::user) => {
                lines.push("  # its proxy is left out: its address or user name has characters ssh would misread".into());
            }
            Some(Proxy::Socks5 { address, port, .. }) => lines.push(format!("  ProxyCommand nc -X 5 -x {} %h %p", proxy_word(&format!("{address}:{port}")))),
            Some(Proxy::Http { address, port, user }) => {
                let p = if user.is_empty() { String::new() } else { format!(" -P {}", proxy_word(user)) };
                lines.push(format!("  ProxyCommand nc -X connect -x {}{p} %h %p", proxy_word(&format!("{address}:{port}"))));
            }
            None => {}
        }
        if h.forward_agent {
            lines.push("  ForwardAgent yes".into());
        }
        if h.old_algorithms {
            lines.extend(old_options(auth).iter().map(|(k, v)| format!("  {k} {v}")));
        }
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n") + "\n"
}

/// What turns on for `ssh` what the host may use as an old device. Detour takes a server's RSA key
/// signed with SHA-1, and signs so with an RSA key of the person's, without this setting: what an
/// old device has of keys.
fn old_options(auth: &Auth) -> Vec<(&'static str, String)> {
    let list = |names: Vec<&str>| format!("+{}", names.join(","));
    let mut out = vec![
        ("KexAlgorithms", list(crate::algorithms::OLD_KEX.iter().map(AsRef::as_ref).collect())),
        ("Ciphers", list(crate::algorithms::OLD_CIPHERS.iter().map(AsRef::as_ref).collect())),
        ("HostKeyAlgorithms", "+ssh-rsa".into()),
    ];
    if *auth != Auth::Password {
        // The name of PubkeyAcceptedAlgorithms that older and newer versions of ssh know.
        out.push(("PubkeyAcceptedKeyTypes", "+ssh-rsa".into()));
    }
    out
}

/// One host as an `ssh` command, or None when its login or a host it goes through has an
/// address or user name a shell or ssh would misread.
pub fn ssh_command(h: &HostView, all: &[HostView]) -> Option<String> {
    let safe = |x: &HostView| valid::address(&x.address) && valid::user(login(x).0);
    if !safe(h) {
        return None;
    }
    let mut parts: Vec<String> = vec!["ssh".into()];
    if h.forward_agent {
        parts.push("-A".into());
    }
    if h.old_algorithms {
        for (k, v) in old_options(login(h).1) {
            parts.extend(["-o".into(), format!("{k}={v}")]);
        }
    }
    // -J a,b: the first hop first.
    let mut hops: Vec<String> = Vec::new();
    let mut at = h;
    for _ in 0..8 {
        let Some(Proxy::Jump { host_id }) = &at.proxy else { break };
        let Some(j) = all.iter().find(|x| &x.id == host_id) else { break };
        if !safe(j) {
            return None;
        }
        let port = if j.port != 22 { format!(":{}", j.port) } else { String::new() };
        hops.insert(0, format!("{}@{}{port}", login(j).0, j.address));
        at = j;
    }
    if !hops.is_empty() {
        parts.push("-J".into());
        parts.push(shell_word(&hops.join(",")));
    }
    if h.port != 22 {
        parts.push("-p".into());
        parts.push(h.port.to_string());
    }
    // Nothing after `--` is an option, whatever it starts with.
    parts.push("--".into());
    parts.push(shell_word(&format!("{}@{}", login(h).0, h.address)));
    Some(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str, label: &str, group: &str, auth: Auth, proxy: Option<Proxy>) -> HostView {
        serde_json::from_value(serde_json::json!({ "id": id, "group": group, "label": label, "address": format!("10.0.0.{}", id.len()), "port": 22, "user": "u", "auth": auth, "proxy": proxy })).unwrap()
    }

    #[test]
    fn matches_the_apps_export() {
        let key: KeyView = serde_json::from_value(serde_json::json!({ "id": "k", "name": "Work key", "algorithm": "ed25519", "fingerprint": "", "publicKey": "", "hasPassphrase": false, "createdAt": 0 })).unwrap();
        let b = host("b", "bastion", "Edge", Auth::Agent, None);
        let mut d = host("dd", "db internal", "Data", Auth::Key { key_id: "k".into() }, Some(Proxy::Jump { host_id: "b".into() }));
        d.forward_agent = true;
        d.port = 2222;
        let w = host("www", "web", "", Auth::Password, Some(Proxy::Http { address: "proxy".into(), port: 3128, user: "me".into() }));
        let all = vec![b.clone(), d.clone(), w.clone()];
        let text = ssh_config(&[d.clone(), w], &all, &[key], &[], &HashMap::new(), &HashMap::new());
        assert_eq!(
            text,
            "Host web\n  HostName 10.0.0.3\n  User u\n  ProxyCommand nc -X connect -x proxy:3128 -P me %h %p\n\n# Data\nHost db-internal\n  HostName 10.0.0.2\n  User u\n  Port 2222\n  IdentityFile ~/.ssh/Work-key\n  IdentitiesOnly yes\n  ProxyJump bastion\n  ForwardAgent yes\n\n# Edge\nHost bastion\n  HostName 10.0.0.1\n  User u\n"
        );
        assert_eq!(ssh_command(&d, &all).unwrap(), "ssh -A -J u@10.0.0.1 -p 2222 -- u@10.0.0.2");
    }

    #[test]
    fn an_old_device_goes_out_with_what_ssh_needs_for_it() {
        let mut a = host("a", "switch", "", Auth::Password, None);
        a.old_algorithms = true;
        let (kex, ciphers) = ("+diffie-hellman-group14-sha1,diffie-hellman-group-exchange-sha1,diffie-hellman-group1-sha1", "+aes256-cbc,aes192-cbc,aes128-cbc");
        let text = ssh_config(std::slice::from_ref(&a), std::slice::from_ref(&a), &[], &[], &HashMap::new(), &HashMap::new());
        assert_eq!(text, format!("Host switch\n  HostName 10.0.0.1\n  User u\n  KexAlgorithms {kex}\n  Ciphers {ciphers}\n  HostKeyAlgorithms +ssh-rsa\n"));
        a.auth = Auth::Agent;
        assert_eq!(ssh_command(&a, &[]).unwrap(), format!("ssh -o KexAlgorithms={kex} -o Ciphers={ciphers} -o HostKeyAlgorithms=+ssh-rsa -o PubkeyAcceptedKeyTypes=+ssh-rsa -- u@10.0.0.1"));
    }

    #[test]
    fn a_keys_certificate_goes_next_to_it() {
        let cert = serde_json::json!({ "line": "ssh-ed25519-cert-v01@openssh.com AAAA", "keyId": "ci", "validAfter": 0, "caFingerprint": "SHA256:x", "state": "valid" });
        let key: KeyView = serde_json::from_value(serde_json::json!({ "id": "k", "name": "deploy", "algorithm": "ed25519", "fingerprint": "", "publicKey": "", "hasPassphrase": false, "createdAt": 0, "certificate": cert })).unwrap();
        let a = host("a", "a", "", Auth::Key { key_id: "k".into() }, None);
        let (a, key) = (std::slice::from_ref(&a), std::slice::from_ref(&key));
        let text = ssh_config(a, a, key, &[], &HashMap::new(), &HashMap::new());
        assert!(text.contains("  IdentityFile ~/.ssh/deploy
  CertificateFile ~/.ssh/deploy-cert.pub
  IdentitiesOnly yes"), "{text}");
        let saved = |p: &str| HashMap::from([("k".to_string(), p.to_string())]);
        let text = ssh_config(a, a, key, &[], &saved("/keys/deploy-2"), &saved("/keys/deploy-2-cert.pub-2"));
        assert!(text.contains("  IdentityFile /keys/deploy-2
  CertificateFile /keys/deploy-2-cert.pub-2
"), "{text}");
    }

    #[test]
    fn saved_proxies_go_out_as_openssh_can_use_them() {
        let proxy = |id: &str, kind: serde_json::Value| -> ProxyView { serde_json::from_value(serde_json::json!({ "id": id, "name": id, "kind": kind })).unwrap() };
        let socks = proxy("office", serde_json::json!({ "type": "socks5", "address": "10.9.9.9", "port": 1080 }));
        let wg = proxy("vpn", serde_json::json!({ "type": "wireguard", "endpoint": "vpn.example:51820", "publicKey": "k" }));
        let mut a = host("a", "a", "", Auth::Agent, None);
        a.proxy_id = Some("office".into());
        let mut b = host("bb", "b", "", Auth::Agent, None);
        b.proxy_id = Some("vpn".into());
        let text = ssh_config(&[a.clone(), b.clone()], &[a, b], &[], &[socks, wg], &HashMap::new(), &HashMap::new());
        assert!(text.contains("Host a\n  HostName 10.0.0.1\n  User u\n  ProxyCommand nc -X 5 -x 10.9.9.9:1080 %h %p"), "{text}");
        assert!(text.contains("Host b\n  HostName 10.0.0.2\n  User u\n  # Detour reaches it through WireGuard proxy \"vpn\""), "{text}");
    }
    #[test]
    fn values_ssh_or_a_shell_would_misread_stay_out() {
        let mut a = host("a", "web\nMatch exec \"x\"", "Ops\nMatch exec \"touch /tmp/x\"", Auth::Agent, None);
        a.user = "root".into();
        let mut b = host("bb", "db", "", Auth::Agent, Some(Proxy::Socks5 { address: "p;touch x".into(), port: 1080, user: String::new() }));
        b.user = "me".into();
        let mut c = host("ccc", "evil", "", Auth::Agent, None);
        c.address = "-oProxyCommand=touch x".into();
        let mut d = host("dddd", "via", "", Auth::Agent, Some(Proxy::Jump { host_id: "ccc".into() }));
        d.user = "deploy".into();
        let all = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        let text = ssh_config(&[a.clone(), b.clone(), c.clone(), d.clone()], &all, &[], &[], &HashMap::new(), &HashMap::new());
        // Every line is a comment or one of the keywords written here: nothing else got in.
        for line in text.lines() {
            let line = line.trim();
            assert!(line.is_empty() || line.starts_with('#') || ["Host ", "HostName ", "User ", "Port ", "ProxyJump ", "ProxyCommand ", "IdentityFile ", "CertificateFile ", "IdentitiesOnly ", "ForwardAgent "].iter().any(|k| line.starts_with(k)), "{line:?}");
        }
        assert!(!text.contains("Match") || text.lines().all(|l| !l.trim_start().starts_with("Match")), "{text}");
        assert!(!text.contains("touch x"), "{text}");
        assert!(text.contains("# evil: left out"), "{text}");
        assert!(text.contains("# goes through evil, which is left out"), "{text}");
        assert!(text.contains("# its proxy is left out"), "{text}");
        assert_eq!(ssh_command(&c, &all), None);
        assert_eq!(ssh_command(&d, &all), None);

        let mut e = host("e", "e", "", Auth::Agent, Some(Proxy::Http { address: "fe80::1%eth0".into(), port: 3128, user: r"CORP\me".into() }));
        e.user = r"CORP\me".into();
        let text = ssh_config(&[e.clone()], &[e.clone()], &[], &[], &HashMap::new(), &HashMap::new());
        assert!(text.contains(r"ProxyCommand nc -X connect -x fe80::1%%eth0:3128 -P 'CORP\me' %h %p"), "{text}");
        assert_eq!(ssh_command(&e, &[e.clone()]).unwrap(), r"ssh -- 'CORP\me@10.0.0.1'");
    }
}
