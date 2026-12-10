//! Tokens of AI agents: what the person allowed an agent to do, on which hosts, until when.
//!
//! The token itself goes to the agent once; the vault keeps only its SHA-256, so
//! reading the vault (or a backup of it) gives no one the agent's access.
//! Tokens stay on this device: they are not part of what syncs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::{Millis, now_ms};
use crate::store::Store;
use crate::{Error, Result};

/// What an agent may do. Everything it may do on a host needs that host in its token as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Scope {
    /// Open terminal sessions and read them; each command or keystroke it sends waits for the person.
    #[serde(rename = "connect")]
    Connect,
    /// Run commands and type into its sessions without asking.
    #[serde(rename = "exec")]
    Exec,
    #[serde(rename = "files:read")]
    FilesRead,
    #[serde(rename = "files:write")]
    FilesWrite,
    #[serde(rename = "tunnels")]
    Tunnels,
    /// Change hosts and tunnels of the personal vault, create and import keys; in a team, change
    /// the hosts the token reaches. Not snippets: they run anywhere, so they have rights of their own.
    #[serde(rename = "vault:edit")]
    VaultEdit,
    /// Accept the key of a server no one has connected to yet (never a changed one).
    #[serde(rename = "hostkeys:new")]
    HostKeysNew,
    /// See and run the snippets the token names (`AgentToken::snippets`).
    #[serde(rename = "snippets:run")]
    SnippetsRun,
    /// Change and remove the snippets the token names, and add new ones (which it names then).
    #[serde(rename = "snippets:edit")]
    SnippetsEdit,
}

/// Scopes as kept, without the ones this version doesn't know (a later one wrote them): a token
/// is read with less, never not at all.
fn known_scopes<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<BTreeSet<Scope>, D::Error> {
    let raw: Vec<serde_json::Value> = Deserialize::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// Snippets a token names: every snippet, a vault's (its later ones too) or one by one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SnippetReach {
    All,
    Vault { vault_id: String },
    One { vault_id: String, id: String },
}

/// Hosts a token reaches by what they are in, so hosts added there later are in it too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Reach {
    /// Every host of every vault.
    All,
    /// Every host of the personal vault or of a team.
    Vault { vault_id: String },
    /// The hosts of a shared group, by its name.
    Group { vault_id: String, name: String },
    /// The hosts of a group of this person's own grouping of a team's hosts.
    MyGroup { vault_id: String, id: String },
}

/// A host of some vault.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRef {
    pub vault_id: String,
    pub host_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToken {
    pub id: String,
    /// The agent's name, as it gave it (Claude Code, Codex...).
    pub agent: String,
    /// SHA-256 of the token, hex.
    pub hash: String,
    pub hosts: BTreeSet<HostRef>,
    /// Hosts reached by what they are in, besides `hosts`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reach: Vec<Reach>,
    #[serde(deserialize_with = "known_scopes")]
    pub scopes: BTreeSet<Scope>,
    /// The snippets it may see and run (`snippets:run`) or change (`snippets:edit`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<SnippetReach>,
    pub created_at: Millis,
    /// `None`: until revoked.
    pub expires_at: Option<Millis>,
}

impl AgentToken {
    pub fn is_expired(&self) -> bool {
        self.expires_at.is_some_and(|t| t <= now_ms())
    }

    pub fn may(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    /// Names this host itself (not by what it is in: see `Store::token_reaches`).
    pub fn names(&self, vault_id: &str, host_id: &str) -> bool {
        self.hosts.iter().any(|h| h.vault_id == vault_id && h.host_id == host_id)
    }

    /// Reaches every host of this vault: it may add hosts there.
    pub fn reaches_vault(&self, vault_id: &str) -> bool {
        self.reach.iter().any(|r| matches!(r, Reach::All) || matches!(r, Reach::Vault { vault_id: v } if v == vault_id))
    }

    /// Names this snippet (itself, by its vault or all of them). Seeing it needs `snippets:run`
    /// or `snippets:edit` besides.
    pub fn reaches_snippet(&self, vault_id: &str, id: &str) -> bool {
        self.snippets.iter().any(|r| match r {
            SnippetReach::All => true,
            SnippetReach::Vault { vault_id: v } => v == vault_id,
            SnippetReach::One { vault_id: v, id: i } => v == vault_id && i == id,
        })
    }

    /// May see (and so run) snippets at all.
    pub fn sees_snippets(&self) -> bool {
        self.may(Scope::SnippetsRun) || self.may(Scope::SnippetsEdit)
    }
}

/// Where agents' folders are, in the data folder.
const AGENT_FILES: &str = "agent-files";

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A token as the agent gets it: `dtr_` and 256 random bits.
fn new_secret() -> String {
    let bytes: [u8; 32] = rand::rng().random();
    format!("dtr_{}", B64.encode(bytes))
}

impl Store {
    pub fn agent_tokens(&self) -> Result<Vec<AgentToken>> {
        Ok(self.vault()?.agents.clone())
    }

    /// Saves a new token and returns it with the one copy of its secret.
    pub fn agent_token_add(&mut self, agent: &str, hosts: BTreeSet<HostRef>, reach: Vec<Reach>, scopes: BTreeSet<Scope>, snippets: Vec<SnippetReach>, expires_at: Option<Millis>) -> Result<(AgentToken, String)> {
        let secret = new_secret();
        let token = AgentToken { id: crate::new_id(), agent: agent.to_string(), hash: hash(&secret), hosts, reach, scopes, snippets, created_at: now_ms(), expires_at };
        let agents = &mut self.vault_mut()?.agents;
        agents.retain(|t| !t.is_expired());
        agents.push(token.clone());
        self.save()?;
        Ok((token, secret))
    }

    /// The token with this secret, if it is one and hasn't expired.
    pub fn agent_token_find(&self, secret: &str) -> Result<Option<AgentToken>> {
        let h = hash(secret.trim());
        Ok(self.vault()?.agents.iter().find(|t| t.hash == h && !t.is_expired()).cloned())
    }

    /// Changes what a token reaches and allows, and until when; its secret stays.
    pub fn agent_token_set(&mut self, id: &str, hosts: BTreeSet<HostRef>, reach: Vec<Reach>, scopes: BTreeSet<Scope>, snippets: Vec<SnippetReach>, expires_at: Option<Millis>) -> Result<AgentToken> {
        let t = self.vault_mut()?.agents.iter_mut().find(|t| t.id == id).ok_or_else(|| Error::NotFound { what: "token".into() })?;
        (t.hosts, t.reach, t.scopes, t.snippets, t.expires_at) = (hosts, reach, scopes, snippets, expires_at);
        let t = t.clone();
        self.save()?;
        Ok(t)
    }

    /// Does the token reach this host: by naming it, or by what the host is in now.
    pub fn token_reaches(&self, t: &AgentToken, vault_id: &str, host_id: &str) -> bool {
        if t.names(vault_id, host_id) {
            return true;
        }
        match self.host_group(vault_id, host_id) {
            Some(group) => self.token_reaches_in(t, vault_id, host_id, &group),
            None => false,
        }
    }

    /// Would the token reach this host if it were in `group` (an edit is checked before it is made).
    pub fn token_reaches_in(&self, t: &AgentToken, vault_id: &str, host_id: &str, group: &str) -> bool {
        if t.names(vault_id, host_id) {
            return true;
        }
        t.reach.iter().any(|r| match r {
            Reach::All => true,
            Reach::Vault { vault_id: v } => v == vault_id,
            Reach::Group { vault_id: v, name } => v == vault_id && !group.is_empty() && *name == group,
            Reach::MyGroup { vault_id: v, id } => {
                v == vault_id
                    && self.vault().is_ok_and(|d| d.layouts.get(v).is_some_and(|l| l.groups.iter().any(|g| g.id == *id && g.hosts.iter().any(|h| h == host_id))))
            }
        })
    }

    /// The group of a host there is (`""` for none); `None` when there is no such host.
    fn host_group(&self, vault_id: &str, host_id: &str) -> Option<String> {
        if vault_id == crate::store::PERSONAL {
            return self.vault().ok()?.hosts.iter().find(|h| h.id == host_id).map(|h| h.group.clone());
        }
        self.team(vault_id).ok()?.view().data.hosts.into_iter().find(|h| h.id == host_id).map(|h| h.group)
    }

    /// The folder an agent's file transfers on this computer stay in, made if missing.
    pub fn agent_files_dir(&self, token_id: &str) -> Result<PathBuf> {
        if token_id.is_empty() || !token_id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Error::Forbidden);
        }
        let root = self.dir.join(AGENT_FILES);
        let dir = root.join(token_id);
        for d in [&root, &dir] {
            match std::fs::symlink_metadata(d) {
                Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(Error::Forbidden),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => crate::localfs::new_private_dir(d)?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(dir)
    }

    /// A path an agent names for its files: in its folder, through no link, never `..`. A path
    /// it got back (absolute, in the folder) names the same. With `make`, missing folders on the
    /// way are made. The file itself may not be a link either: a transfer neither reads nor
    /// writes through one.
    pub fn agent_path(&self, token_id: &str, name: &str, make: bool) -> Result<PathBuf> {
        let dir = self.agent_files_dir(token_id)?;
        let rel = match Path::new(name).strip_prefix(&dir) {
            Ok(r) => r.to_string_lossy().to_string(),
            Err(_) => name.to_string(),
        };
        let parts: Vec<&str> = rel.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").collect();
        // Each part one plain name (no `..`, drive or stream colon, hidden characters), as names
        // from servers are held to; a trailing dot or space is dropped on Windows, naming another
        // file than the one checked, so it isn't taken on any system.
        let plain = |p: &&str| crate::untrusted::plain_file_name(p) && !p.ends_with(['.', ' ']);
        if Path::new(&rel).has_root() || !parts.iter().all(plain) {
            return Err(Error::Forbidden);
        }
        let mut path = dir;
        for (i, part) in parts.iter().enumerate() {
            path.push(part);
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => return Err(Error::Forbidden),
                Ok(m) if i + 1 < parts.len() && !m.is_dir() => return Err(Error::Forbidden),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if make && i + 1 < parts.len() {
                        std::fs::create_dir(&path)?;
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(path)
    }

    /// Snippets an agent made: they are its to see and change from then on.
    pub fn agent_token_snippets_add(&mut self, id: &str, vault_id: &str, snippet_ids: &[String]) -> Result<()> {
        if snippet_ids.is_empty() {
            return Ok(());
        }
        let t = self.vault_mut()?.agents.iter_mut().find(|t| t.id == id).ok_or_else(|| Error::NotFound { what: "token".into() })?;
        for s in snippet_ids {
            let r = SnippetReach::One { vault_id: vault_id.to_string(), id: s.clone() };
            if !t.snippets.contains(&r) {
                t.snippets.push(r);
            }
        }
        self.save()
    }

    pub fn agent_token_scope_add(&mut self, id: &str, scope: Scope) -> Result<()> {
        let t = self.vault_mut()?.agents.iter_mut().find(|t| t.id == id).ok_or_else(|| Error::NotFound { what: "token".into() })?;
        t.scopes.insert(scope);
        self.save()
    }

    /// Forgets a token; `false` when there was none.
    pub fn agent_token_remove(&mut self, id: &str) -> Result<bool> {
        let agents = &mut self.vault_mut()?.agents;
        let before = agents.len();
        agents.retain(|t| t.id != id);
        let removed = agents.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_with_a_right_this_version_doesnt_know_is_read_without_it() {
        let t: AgentToken = serde_json::from_value(serde_json::json!({
            "id": "t", "agent": "A", "hash": "h", "hosts": [], "createdAt": 1, "expiresAt": null,
            "scopes": ["connect", "snippets:run", "something:later"],
        }))
        .unwrap();
        assert_eq!(t.scopes, BTreeSet::from([Scope::Connect, Scope::SnippetsRun]));
        assert!(t.snippets.is_empty() && t.sees_snippets() && !t.reaches_snippet("personal", "s1"));
    }

    #[test]
    fn an_agents_paths_stay_in_its_folder() {
        let dir = std::env::temp_dir().join(format!("detour-test-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store::open(&dir);
        s.create("m").unwrap();
        let folder = s.agent_files_dir("t1").unwrap();
        assert!(folder.starts_with(&dir) && folder.is_dir());

        let made = s.agent_path("t1", "logs/today/app.log", true).unwrap();
        assert_eq!(made, folder.join("logs").join("today").join("app.log"));
        assert!(folder.join("logs").join("today").is_dir());
        // A path it was given back names the same file.
        assert_eq!(s.agent_path("t1", &made.display().to_string(), false).unwrap(), made);
        let outside = std::env::temp_dir().join("elsewhere.txt").display().to_string();
        for bad in ["../x", "logs/../../x", "/etc/passwd", r"C:\Windows\x", r"..\x", "x:stream", "name.", &outside] {
            assert!(matches!(s.agent_path("t1", bad, true), Err(Error::Forbidden)), "{bad}");
        }
        assert!(matches!(s.agent_files_dir("../t1"), Err(Error::Forbidden)));

        // A link in the folder is not gone through (where the system lets a test make one).
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(std::env::temp_dir(), folder.join("out")).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(std::env::temp_dir(), folder.join("out")).is_ok();
        if linked {
            assert!(matches!(s.agent_path("t1", "out/x", true), Err(Error::Forbidden)));
            assert!(matches!(s.agent_path("t1", "out", false), Err(Error::Forbidden)));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
