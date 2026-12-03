//! Moving over from OpenSSH: hosts from `~/.ssh/config` (with their keys and
//! jump hosts) and pinned server keys from `~/.ssh/known_hosts`.
//!
//! The config is read as `ssh` reads it: for each host, every block whose
//! patterns match is applied in order and the first value of an option wins,
//! so `Host *` defaults at the end fill in what the host itself did not say.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use russh::keys::PublicKey;
use russh::keys::ssh_key::HashAlg;
use serde::Serialize;

use crate::model::{KnownHost, now_ms};

/// Steps of matching hosts against patterns a config may take (see `read_config`): far more
/// than a config of thousands of hosts needs, and still a fraction of a second.
const MATCH_STEPS: u64 = 100_000_000;

/// One `Host` or `Match` block: its patterns (none for `Match`, which is not followed) and options.
struct Block {
    patterns: Vec<String>,
    options: Vec<(String, String)>,
}

/// What `~/.ssh/config` says about one host.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigHost {
    pub alias: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    /// `IdentityFile`, expanded; `None` means ssh-agent.
    pub key_file: Option<String>,
    /// Hops of `ProxyJump`, first to last, as written.
    pub jumps: Vec<String>,
    /// Set when the host relies on something Detour does not do (`ProxyCommand`).
    pub unsupported: Option<String>,
    /// `ForwardAgent` is on (`yes` or an agent socket).
    pub forward_agent: bool,
}

/// A line of `known_hosts`, one per name it lists.
#[derive(Debug, Clone)]
pub struct KnownEntry {
    pub endpoint: String,
    pub key: String,
    pub fingerprint: String,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostsFile {
    #[serde(skip)]
    pub entries: Vec<KnownEntry>,
    /// Lines with hashed names: the server is not known, so they can't be used.
    pub hashed: usize,
}

pub fn ssh_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().join(".ssh"))
}

fn local_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "root".into())
}

/// `keyword value` or `keyword=value`; quotes around the value are dropped.
fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let key = line[..end].to_lowercase();
    let rest = line[end..].trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
    Some((key, rest.trim_matches('"').to_string()))
}

/// Words of a `Host` line, honouring quotes.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        // Joined part by part, so the path uses this system's separators.
        Some(rest) => rest.split(['/', '\\']).filter(|p| !p.is_empty()).fold(home.to_path_buf(), |p, part| p.join(part)),
        None if path == "~" => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

/// `*` and `?` as ssh matches host patterns.
fn glob(pattern: &str, text: &str) -> bool {
    glob_counted(pattern, text, &mut 0)
}

/// `glob`, adding the steps it took to `steps`. Only the last `*` is ever gone back to (an
/// earlier one can't match more than it would through the last), so a match takes at most
/// len(pattern) * len(text) steps, whatever the pattern.
fn glob_counted(pattern: &str, text: &str, steps: &mut u64) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut i, mut j) = (0, 0);
    // After the last `*`: where the pattern goes on, and where in the text it was tried from.
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        *steps += 1;
        match p.get(i) {
            Some('*') => {
                i += 1;
                star = Some((i, j));
            }
            Some(&c) if c == '?' || c.eq_ignore_ascii_case(&t[j]) => {
                i += 1;
                j += 1;
            }
            _ => match star {
                Some((si, sj)) => {
                    i = si;
                    j = sj + 1;
                    star = Some((si, j));
                }
                None => return false,
            },
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

/// A host matches a block when one pattern matches and no negated one does.
fn matches(patterns: &[String], host: &str, steps: &mut u64) -> bool {
    let mut hit = false;
    for p in patterns {
        if let Some(neg) = p.strip_prefix('!') {
            if glob_counted(neg, host, steps) {
                return false;
            }
        } else if glob_counted(p, host, steps) {
            hit = true;
        }
    }
    hit
}

/// Files an `Include` names: relative ones are in `~/.ssh`; `*` and `?` in the file name are expanded.
fn included(arg: &str, ssh: &Path, home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for word in words(arg) {
        let path = expand_home(&word, home);
        let path = if path.is_absolute() { path } else { ssh.join(path) };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.contains(['*', '?']) {
            let Some(dir) = path.parent() else { continue };
            let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| glob(&name, &n.to_string_lossy()))).collect();
            found.sort();
            out.extend(found);
        } else {
            out.push(path);
        }
    }
    out
}

fn read_blocks(path: &Path, ssh: &Path, home: &Path, depth: usize, blocks: &mut Vec<Block>) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for line in text.lines() {
        let Some((key, value)) = split_line(line) else { continue };
        match key.as_str() {
            "host" => blocks.push(Block { patterns: words(&value), options: Vec::new() }),
            // Match conditions depend on how ssh is run: its options are not taken.
            "match" => blocks.push(Block { patterns: Vec::new(), options: Vec::new() }),
            "include" if depth < 8 => {
                for file in included(&value, ssh, home) {
                    read_blocks(&file, ssh, home, depth + 1, blocks);
                }
            }
            _ => {
                // Options before any Host line apply to every host.
                if blocks.is_empty() {
                    blocks.push(Block { patterns: vec!["*".into()], options: Vec::new() });
                }
                blocks.last_mut().unwrap().options.push((key, value));
            }
        }
    }
}

/// The hosts a config names (patterns are defaults, not hosts), with every option resolved.
pub fn read_config(path: &Path, home: &Path) -> Vec<ConfigHost> {
    let ssh = path.parent().unwrap_or(home).to_path_buf();
    let mut blocks = Vec::new();
    read_blocks(path, &ssh, home, 0, &mut blocks);
    let mut aliases: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for b in &blocks {
        for p in &b.patterns {
            if !p.starts_with('!') && !p.contains(['*', '?']) && seen.insert(p) {
                aliases.push(p.clone());
            }
        }
    }
    // Every host is matched against every block: past this much work the rest of the hosts are
    // left out, so a config made to be slow to match can't keep the import busy.
    let mut steps = 0u64;
    aliases
        .into_iter()
        .map_while(|alias| {
            if steps > MATCH_STEPS {
                return None;
            }
            let mut opts: BTreeMap<String, String> = BTreeMap::new();
            for b in &blocks {
                if b.patterns.is_empty() || !matches(&b.patterns, &alias, &mut steps) {
                    continue;
                }
                for (k, v) in &b.options {
                    opts.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
            let address = opts.get("hostname").map(|h| expand_tokens(h, &[("%h", &alias)])).unwrap_or_else(|| alias.clone());
            let user = opts.get("user").cloned().unwrap_or_else(local_user);
            let key_file = match opts.get("identityfile") {
                Some(f) if f.eq_ignore_ascii_case("none") => None,
                Some(f) => {
                    let f = expand_tokens(f, &[("%d", &home.display().to_string()), ("%u", &local_user()), ("%h", &address), ("%r", &user)]);
                    Some(expand_home(&f, home).display().to_string())
                }
                // As ssh does: the first of its default keys there is.
                None => default_key(home),
            };
            let jumps = opts.get("proxyjump").filter(|j| !j.eq_ignore_ascii_case("none")).map(|j| j.split(',').map(|h| h.trim().trim_start_matches("ssh://").to_string()).filter(|h| !h.is_empty()).collect()).unwrap_or_default();
            Some(ConfigHost {
                port: opts.get("port").and_then(|p| p.parse().ok()).unwrap_or(22),
                forward_agent: opts.get("forwardagent").is_some_and(|v| !v.eq_ignore_ascii_case("no")),
                unsupported: opts.get("proxycommand").filter(|c| !c.eq_ignore_ascii_case("none")).map(|_| "proxyCommand".to_string()),
                alias,
                address,
                user,
                key_file,
                jumps,
            })
        })
        .collect()
}

/// `%h` and the like in a value, as ssh expands them. A value that would grow past any real
/// name or path is left as written instead.
fn expand_tokens(value: &str, tokens: &[(&str, &str)]) -> String {
    const MAX: usize = 4096;
    let mut out = value.to_string();
    for (token, with) in tokens {
        let grows = out.matches(token).count().saturating_mul(with.len());
        if out.len().saturating_add(grows) > MAX {
            return value.to_string();
        }
        out = out.replace(token, with);
    }
    out
}

/// The key ssh uses for a host whose config names none: the first of its defaults that exists.
fn default_key(home: &Path) -> Option<String> {
    ["id_rsa", "id_ecdsa", "id_ed25519"].iter().map(|n| home.join(".ssh").join(n)).find(|p| p.is_file()).map(|p| p.display().to_string())
}

/// `[user@]host[:port]` of a `ProxyJump` hop.
pub fn parse_hop(hop: &str, default_user: &str) -> (String, String, u16) {
    let (user, rest) = match hop.rsplit_once('@') {
        Some((u, r)) => (u.to_string(), r),
        None => (default_user.to_string(), hop),
    };
    let (host, port) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((h, p)) => (h.to_string(), p.trim_start_matches(':').parse().unwrap_or(22)),
        None => match rest.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().unwrap_or(22)),
            _ => (rest.to_string(), 22),
        },
    };
    (user, host, port)
}

/// Server keys from a `known_hosts` file. Hashed names, wildcards and `@revoked`
/// or `@cert-authority` lines are left out.
pub fn read_known_hosts(path: &Path) -> KnownHostsFile {
    let mut out = KnownHostsFile::default();
    let Ok(text) = std::fs::read_to_string(path) else { return out };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('@') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(names), Some(kind), Some(data)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if names.starts_with("|1|") {
            out.hashed += 1;
            continue;
        }
        let key_line = format!("{kind} {data}");
        let Ok(key) = PublicKey::from_openssh(&key_line) else { continue };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        for name in names.split(',').filter(|n| !n.starts_with('!') && !n.contains(['*', '?'])) {
            let endpoint = match name.strip_prefix('[').and_then(|r| r.split_once("]:")) {
                Some((h, p)) => format!("{h}:{p}"),
                None => format!("{name}:22"),
            };
            out.entries.push(KnownEntry { endpoint, key: key_line.clone(), fingerprint: fingerprint.clone() });
        }
    }
    out
}

impl KnownEntry {
    pub fn to_known(&self) -> KnownHost {
        KnownHost { endpoint: self.endpoint.clone(), key: self.key.clone(), fingerprint: self.fingerprint.clone(), added_at: now_ms() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_without_identity_file_gets_sshs_default_key() {
        let home = std::env::temp_dir().join(format!("detour-import-home-{}", std::process::id()));
        let ssh = home.join(".ssh");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::write(ssh.join("config"), "Host plain
  HostName 10.0.0.1
Host none
  IdentityFile none
Host named
  IdentityFile ~/.ssh/work
").unwrap();
        let hosts = |home: &Path| read_config(&home.join(".ssh").join("config"), home);
        // No default key: ssh-agent.
        assert_eq!(hosts(&home)[0].key_file, None);
        std::fs::write(ssh.join("id_ed25519"), "key").unwrap();
        let h = hosts(&home);
        assert_eq!(h[0].key_file.as_deref(), Some(ssh.join("id_ed25519").display().to_string().as_str()));
        assert_eq!(h[1].key_file, None, "IdentityFile none means ssh-agent");
        assert_eq!(h[2].key_file.as_deref(), Some(ssh.join("work").display().to_string().as_str()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn tokens_expand_only_to_a_bounded_length() {
        assert_eq!(expand_tokens("%h.lan", &[("%h", "web")]), "web.lan");
        let many = "%h".repeat(50_000);
        assert_eq!(expand_tokens(&many, &[("%h", &"x".repeat(50_000))]), many);
    }

    #[test]
    fn hops() {
        assert_eq!(parse_hop("bastion", "me"), ("me".into(), "bastion".into(), 22));
        assert_eq!(parse_hop("ops@10.0.0.1:2200", "me"), ("ops".into(), "10.0.0.1".into(), 2200));
        assert_eq!(parse_hop("[fe80::1]:22", "me"), ("me".into(), "fe80::1".into(), 22));
    }

    #[test]
    fn patterns() {
        assert!(glob("*.prod", "db.prod") && !glob("*.prod", "db.dev") && glob("web-?", "web-1"));
        assert!(!matches(&["*".into(), "!db".into()], "db", &mut 0) && matches(&["*".into(), "!db".into()], "web", &mut 0));
        for (p, t, m) in [("*", "", true), ("", "", true), ("", "a", false), ("?", "", false), ("a*b*c", "aXbYc", true), ("a*b*c", "aXbYcZ", false), ("*c", "cccc", true), ("**a", "ba", true), ("a?c", "ABC", true), ("*ab", "aab", true), ("*?", "", false), ("*.é?", "x.éé", true)] {
            assert_eq!(glob(p, t), m, "{p} {t}");
        }
    }

    #[test]
    fn patterns_match_in_linear_time() {
        let text = "a".repeat(2000);
        let pattern = format!("{}b", "*a".repeat(1000));
        let mut steps = 0;
        assert!(!glob_counted(&pattern, &text, &mut steps));
        assert!(steps <= (pattern.len() * text.len()) as u64, "{steps}");
        let mut steps = 0;
        assert!(glob_counted(&format!("{}*", "*a".repeat(1000)), &text, &mut steps));
        assert!(steps <= 2 * text.len() as u64, "{steps}");
    }

    #[test]
    fn a_config_slow_to_match_is_cut_short() {
        let dir = std::env::temp_dir().join(format!("detour-import-slow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Every host against every pattern, each match as slow as a pattern can make it.
        let hosts: String = (0..400).map(|i| format!("Host {}{i}\n", "a".repeat(250))).collect();
        let patterns: String = (0..400).map(|_| format!("Host *{}b\n", "a".repeat(250))).collect();
        std::fs::write(dir.join("config"), format!("{hosts}{patterns}")).unwrap();
        let started = std::time::Instant::now();
        let found = read_config(&dir.join("config"), &dir).len();
        assert!(found > 0 && found < 400, "{found}");
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
