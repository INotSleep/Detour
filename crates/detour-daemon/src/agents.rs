//! AI agents in the core.
//!
//! An agent reaches the core like any program of this user, so nothing it says
//! about itself is trusted: every call names its token, and the token says which
//! hosts it may use and how. It gets a token by asking (`agent_request`); the
//! person answers in the window or with `detour approve`. Its sessions, file
//! browsers and tunnels are its own: another one's id is refused. Keys and
//! passwords are used for it, never sent to it, and it accepts a server key never
//! seen only where its token allows that. Its edits never send a saved password or
//! ssh-agent somewhere new, and its files on this computer stay in a folder of its own.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detour_core::model::{Auth, HostView, Millis, Snippet, Tunnel, TunnelKind, normalize_address, now_ms};
use detour_core::ssh;
use detour_core::store::{PERSONAL, Store};
use detour_core::tokens::{AgentToken, HostRef, Reach, Scope, SnippetReach};
use detour_core::tunnel::TunnelSpec;
use detour_core::{Error, new_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::rpc::{self, Out, err, poisoned};
use crate::sessions::{Owner, SessionInfo};
use crate::{Core, Ctx};

/// How long a request waits for the person before it is dropped.
const KEEP: Duration = Duration::from_secs(10 * 60);
/// How long a command of a `connect` token waits for "Allow".
const ASK_FOR: Duration = Duration::from_secs(120);
/// The longest an agent may wait in one call.
const MAX_WAIT: u64 = 300;
/// How many requests may wait at once.
const MAX_PENDING: usize = 10;
/// How much of a command's output an agent gets back, per stream.
const MAX_OUTPUT: usize = 1024 * 1024;

/// For how long the person allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ttl {
    #[serde(rename = "2h")]
    Hours2,
    #[serde(rename = "1d")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "never")]
    Never,
}

impl Ttl {
    fn expires_at(self) -> Option<Millis> {
        let hours = match self {
            Ttl::Hours2 => 2,
            Ttl::Day => 24,
            Ttl::Week => 24 * 7,
            Ttl::Never => return None,
        };
        Some(now_ms() + hours * 3600 * 1000)
    }
}

/// A host as the person sees it when asked.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLabel {
    pub vault_id: String,
    pub host_id: String,
    pub label: String,
    /// The team it is in; none for the personal vault.
    pub team: Option<String>,
}

/// A snippet as the person sees it when asked.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetLabel {
    pub vault_id: String,
    pub id: String,
    pub name: String,
    /// The team it is in; none for the personal vault.
    pub team: Option<String>,
}

/// What an agent asks the person for.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ask {
    /// A token: hosts, what on them, snippets (by name, or every one), for how long.
    Access { agent: String, hosts: Vec<HostLabel>, scopes: Vec<Scope>, snippets: Vec<SnippetLabel>, every_snippet: bool, ttl: Ttl, reason: Option<String> },
    /// To run a command (or type something) in its session, for a token without `exec`.
    Command { token_id: String, agent: String, host: HostLabel, command: String },
}

#[derive(Debug, Clone)]
enum Answer {
    Denied,
    Allowed,
    /// The new token's secret, until the agent takes it.
    Token { id: String, secret: String, expires_at: Option<Millis> },
}

struct Pending {
    ask: Ask,
    at: Millis,
    answer: watch::Sender<Option<Answer>>,
}

/// A request as the window and `detour approve` show it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingView {
    pub id: String,
    pub at: Millis,
    #[serde(flatten)]
    pub ask: Ask,
}

/// A token as Settings → Agents shows it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenView {
    id: String,
    agent: String,
    /// Every host it reaches now.
    hosts: Vec<HostLabel>,
    /// The hosts it names itself, and what it reaches by what hosts are in.
    named: Vec<HostLabel>,
    reach: Vec<Reach>,
    scopes: BTreeSet<Scope>,
    /// The snippets it names, and those it names one by one as they are called.
    snippets: Vec<SnippetReach>,
    snippet_names: Vec<SnippetLabel>,
    created_at: Millis,
    expires_at: Option<Millis>,
    expired: bool,
    last_used: Option<Millis>,
}

/// A file browser an agent opened: whose it is and on which host.
struct OwnFiles {
    token: String,
    vault: String,
    host: String,
}

/// Tokens revoked or expired since the core started: what they still run stops.
struct Ended(watch::Sender<BTreeSet<String>>);

impl Default for Ended {
    fn default() -> Self {
        Self(watch::channel(BTreeSet::new()).0)
    }
}

#[derive(Default)]
pub(crate) struct Agents {
    pending: Mutex<HashMap<String, Pending>>,
    /// When each token was last used, since the core started (not worth a vault write each call).
    last_used: Mutex<HashMap<String, Millis>>,
    /// File browsers agents opened, by id.
    files: Mutex<HashMap<String, OwnFiles>>,
    /// Tunnels agents started: key -> token id.
    tunnels: Mutex<HashMap<String, String>>,
    ended: Ended,
}

impl Agents {
    fn ask(&self, core: &Core, ask: Ask) -> Result<(String, watch::Receiver<Option<Answer>>), Value> {
        let (tx, rx) = watch::channel(None);
        let id = new_id();
        let view = {
            let mut p = self.pending.lock().unwrap();
            let now = now_ms();
            p.retain(|_, x| now - x.at < KEEP.as_millis() as i64);
            if p.len() >= MAX_PENDING {
                return Err(json!({ "kind": "tooManyRequests" }));
            }
            p.insert(id.clone(), Pending { ask: ask.clone(), at: now, answer: tx });
            PendingView { id: id.clone(), at: now, ask }
        };
        core.emit("agents.requested", serde_json::to_value(view).unwrap_or_default());
        Ok((id, rx))
    }

    /// Stops asking: answered, or nobody waits any more.
    fn done(&self, core: &Core, id: &str) {
        if self.pending.lock().unwrap().remove(id).is_some() {
            core.emit("agents.answered", json!({ "id": id }));
        }
    }

    pub(crate) fn pending(&self) -> Vec<PendingView> {
        let now = now_ms();
        let mut out: Vec<PendingView> = self
            .pending
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| now - p.at < KEEP.as_millis() as i64 && p.answer.borrow().is_none())
            .map(|(id, p)| PendingView { id: id.clone(), at: p.at, ask: p.ask.clone() })
            .collect();
        out.sort_by_key(|p| p.at);
        out
    }

    /// Ends what a token opened and what it runs (it was revoked or expired).
    fn close_all(&self, core: &Core, token_id: &str) {
        self.ended.0.send_modify(|e| {
            e.insert(token_id.to_string());
        });
        core.sessions.close_owned_by(token_id);
        self.files.lock().unwrap().retain(|id, f| {
            if f.token == token_id {
                core.files.close(id);
            }
            f.token != token_id
        });
        self.tunnels.lock().unwrap().retain(|key, t| {
            if t == token_id {
                core.tunnels.stop(key);
            }
            t != token_id
        });
    }
}

/// Ends what expired tokens opened: an expired token is refused at once, and what it still
/// runs stops here. Called on a timer.
pub(crate) fn sweep(core: &Core) {
    let tokens = match core.store.lock() {
        Ok(s) if s.is_unlocked() => s.agent_tokens().unwrap_or_default(),
        _ => return,
    };
    let ended = core.agents.ended.0.borrow().clone();
    for t in tokens.iter().filter(|t| t.is_expired() && !ended.contains(&t.id)) {
        core.agents.close_all(core, &t.id);
        core.emit("agents.changed", Value::Null);
    }
}

/// What a token runs, stopped as soon as the token is revoked or expires. When a server asks
/// something to let it in, the person answers in the window.
async fn unless_ended<T>(core: &Core, t: &AgentToken, work: impl Future<Output = Result<T, Value>>) -> Result<T, Value> {
    let mut ended = core.agents.ended.0.subscribe();
    tokio::select! {
        r = core.steps.run_for(t, core.asking_window(), work) => r,
        Ok(_) = ended.wait_for(|e| e.contains(&t.id)) => Err(json!({ "kind": "tokenInvalid" })),
    }
}

/// An agent's name or reason as the person is shown it: no control or direction characters,
/// which could hide or reorder what the request says.
fn plain(text: &str, max: usize) -> String {
    let bidi = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let text: String = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control() && !bidi(*c)).collect();
    text.trim().chars().take(max).collect()
}

async fn wait(mut rx: watch::Receiver<Option<Answer>>, secs: u64) -> Option<Answer> {
    let got = tokio::time::timeout(Duration::from_secs(secs), rx.wait_for(Option::is_some)).await;
    match got {
        Ok(Ok(a)) => a.clone(),
        _ => None,
    }
}

/* ---------- hosts by name ---------- */

/// Every host the person has, with the vault it is in.
fn all_hosts(s: &Store) -> Result<Vec<(HostLabel, Value)>, Value> {
    let mut out = Vec::new();
    for h in s.view().map_err(err)?.hosts {
        out.push((HostLabel { vault_id: PERSONAL.into(), host_id: h.id.clone(), label: h.label.clone(), team: None }, serde_json::to_value(&h).unwrap_or_default()));
    }
    for t in s.teams() {
        let Some(view) = t.view else { continue };
        for h in view.data.hosts {
            out.push((HostLabel { vault_id: t.id.clone(), host_id: h.id.clone(), label: h.label.clone(), team: Some(view.name.clone()) }, serde_json::to_value(&h).unwrap_or_default()));
        }
    }
    Ok(out)
}

fn label_of(s: &Store, r: &HostRef) -> HostLabel {
    all_hosts(s).ok().and_then(|all| all.into_iter().map(|(l, _)| l).find(|l| l.vault_id == r.vault_id && l.host_id == r.host_id)).unwrap_or(HostLabel {
        vault_id: r.vault_id.clone(),
        host_id: r.host_id.clone(),
        label: r.host_id.clone(),
        team: None,
    })
}

/// A host by its name or id; a name in several vaults needs `team/name`.
fn resolve(s: &Store, name: &str) -> Result<HostLabel, Value> {
    let all = all_hosts(s)?;
    let lower = name.to_lowercase();
    let matches = |l: &HostLabel| {
        l.host_id == name || l.label.to_lowercase() == lower || l.team.as_ref().is_some_and(|t| format!("{}/{}", t.to_lowercase(), l.label.to_lowercase()) == lower)
    };
    let found: Vec<HostLabel> = all.into_iter().map(|(l, _)| l).filter(matches).collect();
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap()),
        0 => Err(json!({ "kind": "notFound", "what": format!("host {name}") })),
        _ => Err(json!({ "kind": "ambiguousHost", "name": name, "options": found.iter().map(|l| match &l.team { Some(t) => format!("{t}/{}", l.label), None => l.label.clone() }).collect::<Vec<_>>() })),
    }
}

/// Every snippet, the personal vault's and its teams', with where it is.
fn all_snippets(s: &Store) -> Result<Vec<(SnippetLabel, Snippet)>, Value> {
    let mut out = Vec::new();
    for x in s.view().map_err(err)?.snippets {
        out.push((SnippetLabel { vault_id: PERSONAL.into(), id: x.id.clone(), name: x.name.clone(), team: None }, x));
    }
    for t in s.teams() {
        let Some(view) = t.view else { continue };
        for x in view.data.snippets {
            out.push((SnippetLabel { vault_id: t.id.clone(), id: x.id.clone(), name: x.name.clone(), team: Some(view.name.clone()) }, x));
        }
    }
    Ok(out)
}

/// A snippet by its name or id; a name in several vaults needs `team/name`.
fn resolve_snippet(s: &Store, name: &str) -> Result<SnippetLabel, Value> {
    let lower = name.to_lowercase();
    let matches = |l: &SnippetLabel| l.id == name || l.name.to_lowercase() == lower || l.team.as_ref().is_some_and(|t| format!("{}/{}", t.to_lowercase(), l.name.to_lowercase()) == lower);
    let found: Vec<SnippetLabel> = all_snippets(s)?.into_iter().map(|(l, _)| l).filter(matches).collect();
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap()),
        0 => Err(json!({ "kind": "notFound", "what": format!("snippet {name}") })),
        _ => Err(json!({ "kind": "ambiguousHost", "name": name, "options": found.iter().map(|l| match &l.team { Some(t) => format!("{t}/{}", l.name), None => l.name.clone() }).collect::<Vec<_>>() })),
    }
}

/// The snippets a token sees now: none without `snippets:run` or `snippets:edit`.
fn token_snippets(s: &Store, t: &AgentToken) -> Result<Vec<(SnippetLabel, Snippet)>, Value> {
    if !t.sees_snippets() {
        return Ok(vec![]);
    }
    Ok(all_snippets(s)?.into_iter().filter(|(l, _)| t.reaches_snippet(&l.vault_id, &l.id)).collect())
}

/* ---------- checking a token ---------- */

fn token(core: &Core, secret: &str) -> Result<AgentToken, Value> {
    let s = core.store.lock().map_err(poisoned)?;
    if !s.is_unlocked() {
        return Err(err(Error::Locked));
    }
    let t = s.agent_token_find(secret).map_err(err)?.ok_or_else(|| json!({ "kind": "tokenInvalid" }))?;
    core.agents.last_used.lock().unwrap().insert(t.id.clone(), now_ms());
    Ok(t)
}

fn need(t: &AgentToken, scope: Scope) -> Result<(), Value> {
    if t.may(scope) { Ok(()) } else { Err(json!({ "kind": "agentScope", "scope": scope })) }
}

fn need_host(s: &Store, t: &AgentToken, vault_id: &str, host_id: &str) -> Result<(), Value> {
    if s.token_reaches(t, vault_id, host_id) { Ok(()) } else { Err(json!({ "kind": "agentHost" })) }
}

fn forbidden() -> Value {
    json!({ "kind": "forbidden" })
}

/// A refusal with why, which the agent is told in words (see `detour mcp`): what it may not do
/// through Detour at all, and what only the person does in Detour.
fn refused(reason: &str) -> Value {
    json!({ "kind": "forbidden", "reason": reason })
}

/// A server key no one pinned yet is accepted for a token allowed to; otherwise only the person can.
fn accept_new(t: &AgentToken) -> Option<String> {
    t.may(Scope::HostKeysNew).then(|| ssh::ACCEPT_NEW.to_string())
}

/// A connection for an agent to a host it reaches.
fn agent_request(s: &Store, t: &AgentToken, vault: &str, host_id: &str) -> Result<ssh::ConnectRequest, Value> {
    Ok(fenced(s, t, vault, s.connect_request_in(vault, host_id, None, accept_new(t)).map_err(err)?))
}

/// An agent's connection never forwards ssh-agent, on the way either: from its host, the
/// person's keys would reach hosts its token doesn't name. A new server key on the way is
/// accepted only on a host the token reaches.
fn fenced(s: &Store, t: &AgentToken, vault: &str, mut r: ssh::ConnectRequest) -> ssh::ConnectRequest {
    r.host.forward_agent = false;
    if !s.token_reaches(t, vault, &r.host.id) {
        r.trust_fingerprint = ssh::without_accept_new(r.trust_fingerprint);
    }
    if let ssh::Route::Jump(j) = r.route {
        r.route = ssh::Route::Jump(Box::new(fenced(s, t, vault, *j)));
    }
    r
}

/// The hosts the tunnels an agent changes go through: as it saw them, as it wants them and as
/// they are saved (what it says it saw is not taken on trust).
fn tunnel_vias(base: &Value, next: &Value, saved: &[Tunnel]) -> BTreeSet<String> {
    let ids = |v: &Value| -> HashMap<String, Value> { v["tunnels"].as_array().into_iter().flatten().map(|t| (str_arg(t, "id").to_string(), t.clone())).collect() };
    let (before, after) = (ids(base), ids(next));
    let changed = before.keys().chain(after.keys()).filter(|id| before.get(*id) != after.get(*id));
    let mut vias = BTreeSet::new();
    for id in changed {
        for t in [before.get(id), after.get(id)].into_iter().flatten() {
            vias.insert(str_arg(t, "viaHostId").to_string());
        }
        if let Some(t) = saved.iter().find(|t| t.id == *id) {
            vias.insert(t.via_host_id.clone());
        }
    }
    vias
}

fn rows<T: serde::de::DeserializeOwned>(v: &Value, key: &str) -> Result<Vec<T>, Value> {
    serde_json::from_value(v.get(key).cloned().unwrap_or_else(|| json!([]))).map_err(|e| json!({ "kind": "badArguments", "message": format!("{key}: {e}") }))
}

fn same<T: Serialize>(a: &T, b: &T) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

/// Checks an agent's edit of a vault (`base` as it saw it, `update` as it wants it) before it is
/// made, as the edit will be applied to what is saved now:
/// - every host it changes or removes it reaches now, and every host it changes it still
///   reaches after; new hosts only with the whole vault;
/// - a host a saved password logs in to keeps its address, port, way there, user and login,
///   and no host moves into a group whose own login, or that of a group above it, holds a password;
/// - ssh-agent forwarding stays as the person set it;
/// - tunnels only through hosts it reaches, before and after, and no remote tunnel (a port on
///   the server that dials from this computer) is added or pointed elsewhere;
/// - the vault's keys, proxies and groups stay as they are;
/// - hosts and tunnels change only with `vault:edit`.
///
/// Returns the hosts whose address or way there it sets: a new server key for them waits for the person.
fn check_edit(s: &Store, t: &AgentToken, vault: &str, params: &mut Value) -> Result<Vec<String>, Value> {
    let personal = vault == PERSONAL;
    let (Some(mut base), Some(mut update)) = (params.get("base").filter(|b| b.is_object()).cloned(), params.get("update").filter(|u| u.is_object()).cloned()) else {
        return Err(json!({ "kind": "badArguments", "message": "base" }));
    };
    if ["keys", "proxies", "groups"].iter().any(|key| update.get(*key) != base.get(*key)) {
        return Err(refused("vaultParts"));
    }
    // Hosts and tunnels need `vault:edit`; snippets have rights of their own (`check_snippets`).
    if ["hosts", "tunnels"].iter().any(|key| update.get(*key) != base.get(*key)) {
        need(t, Scope::VaultEdit)?;
    }
    let (current, saved_tunnels): (Vec<HostView>, Vec<Tunnel>) = if personal {
        let v = s.view().map_err(err)?;
        (v.hosts, v.tunnels)
    } else {
        let v = s.team_view(vault).map_err(err)?;
        (v.data.hosts, v.data.tunnels)
    };
    let current: HashMap<String, HostView> = current.into_iter().map(|h| (h.id.clone(), h)).collect();

    // ssh-agent forwarding and old algorithms are the person's: an agent's edit keeps them as they are.
    for (side, list) in [("update", &mut update), ("base", &mut base)] {
        for h in list.get_mut("hosts").and_then(Value::as_array_mut).into_iter().flatten() {
            let Some(o) = h.as_object_mut() else { return Err(json!({ "kind": "badArguments", "message": "hosts" })) };
            let id = o.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
            let was = current.get(&id);
            for (field, now) in [("forwardAgent", was.is_some() && s.host_forwards_agent(vault, &id)), ("oldAlgorithms", was.is_some_and(|h| h.old_algorithms))] {
                if side == "update" && o.get(field).and_then(Value::as_bool).is_some_and(|f| f != now) {
                    return Err(refused(field));
                }
                o.insert(field.into(), json!(now));
            }
        }
    }

    let (before, after): (Vec<HostView>, Vec<HostView>) = (rows(&base, "hosts")?, rows(&update, "hosts")?);
    let mut marks = Vec::new();
    for n in &after {
        let seen = before.iter().find(|b| b.id == n.id);
        let typed = n.new_password.is_some() || n.new_proxy_password.is_some();
        if seen.is_some_and(|b| same(b, n)) && !typed {
            continue;
        }
        match current.get(&n.id) {
            Some(c) => {
                need_host(s, t, vault, &n.id)?;
                if !s.token_reaches_in(t, vault, &n.id, &n.group) {
                    return Err(json!({ "kind": "agentHost" }));
                }
                let moved = normalize_address(&n.address) != normalize_address(&c.address) || n.port != c.port || n.proxy != c.proxy || n.proxy_id != c.proxy_id;
                let login = n.user != c.user || n.auth != c.auth;
                if (moved || login) && s.host_has_saved_login(vault, &n.id) {
                    return Err(refused("savedLogin"));
                }
                if n.group != c.group && s.group_has_saved_login(vault, &n.group) {
                    return Err(refused("groupLogin"));
                }
                if moved {
                    marks.push(n.id.clone());
                }
            }
            None => {
                if !t.reaches_vault(vault) {
                    return Err(json!({ "kind": "agentHost" }));
                }
                if s.group_has_saved_login(vault, &n.group) {
                    return Err(refused("groupLogin"));
                }
                marks.push(n.id.clone());
            }
        }
    }
    for b in before.iter().filter(|b| !after.iter().any(|n| n.id == b.id) && current.contains_key(&b.id)) {
        need_host(s, t, vault, &b.id)?;
    }

    for via in tunnel_vias(&base, &update, &saved_tunnels) {
        need_host(s, t, vault, &via)?;
    }
    let (seen, wanted): (Vec<Tunnel>, Vec<Tunnel>) = (rows(&base, "tunnels")?, rows(&update, "tunnels")?);
    for n in wanted.iter().filter(|n| n.kind == TunnelKind::Remote && !seen.iter().any(|b| b.id == n.id && same(b, *n))) {
        let kept = saved_tunnels.iter().any(|o| o.id == n.id && o.kind == TunnelKind::Remote && o.target == n.target && o.via_host_id == n.via_host_id);
        if !kept {
            return Err(refused("remoteTunnel"));
        }
    }

    params["base"] = base;
    params["update"] = update;
    Ok(marks)
}

/// Checks an agent's edit of a vault's snippets (`base` as it saw them, `update` as it wants them):
/// any change needs `snippets:edit`; a snippet it changes or removes must be one its token names,
/// and one it adds may not take the id of one there is (the edit would change that one). Returns
/// the snippets it adds, which its token names from then on.
fn check_snippets(s: &Store, t: &AgentToken, vault: &str, params: &Value) -> Result<Vec<String>, Value> {
    let (before, after): (Vec<Snippet>, Vec<Snippet>) = (rows(&params["base"], "snippets")?, rows(&params["update"], "snippets")?);
    if before.len() == after.len() && before.iter().zip(&after).all(|(a, b)| same(a, b)) {
        return Ok(vec![]);
    }
    need(t, Scope::SnippetsEdit)?;
    let current: Vec<Snippet> = if vault == PERSONAL { s.view().map_err(err)?.snippets } else { s.team_view(vault).map_err(err)?.data.snippets };
    let named = |id: &str| t.reaches_snippet(vault, id);
    for b in &before {
        let kept = after.iter().find(|n| n.id == b.id);
        if !kept.is_some_and(|n| same(n, b)) && !named(&b.id) {
            return Err(refused("snippetNotGiven"));
        }
    }
    let mut added = Vec::new();
    for n in after.iter().filter(|n| !before.iter().any(|b| b.id == n.id)) {
        if current.iter().any(|c| c.id == n.id) {
            if !named(&n.id) {
                return Err(refused("snippetNotGiven"));
            }
        } else {
            added.push(n.id.clone());
        }
    }
    Ok(added)
}

/// Signs the snippets an agent's edit makes or changes with its name and the time: the person (and
/// a team's members) see the command before they run it, whatever the agent wrote there itself.
fn mark_snippets(params: &mut Value, agent: &str) {
    let before = params["base"]["snippets"].as_array().cloned().unwrap_or_default();
    let at = now_ms();
    for n in params["update"]["snippets"].as_array_mut().into_iter().flatten() {
        if !before.contains(n) {
            n["byAgent"] = json!({ "agent": agent, "at": at });
        }
    }
}

/// The personal vault as far as a token reaches it: its hosts and the tunnels through them,
/// the keys, proxies and groups they use (all of those to change them, with `vault:edit`), and
/// the snippets it names (with `snippets:run` or `snippets:edit`).
fn scoped_vault(s: &Store, t: &AgentToken) -> Result<Value, Value> {
    let v = s.view().map_err(err)?;
    let edit = t.may(Scope::VaultEdit);
    let hosts: Vec<HostView> = v.hosts.into_iter().filter(|h| s.token_reaches(t, PERSONAL, &h.id)).collect();
    let ids: BTreeSet<&str> = hosts.iter().map(|h| h.id.as_str()).collect();
    let groups: Vec<_> = v.groups.into_iter().filter(|g| edit || hosts.iter().any(|h| detour_core::groups::up(&h.group).any(|n| n == g.name))).collect();
    let used_keys: BTreeSet<&str> = hosts.iter().filter_map(|h| if let Auth::Key { key_id } = &h.auth { Some(key_id.as_str()) } else { None }).collect();
    let used_proxies: BTreeSet<&str> = hosts.iter().filter_map(|h| h.proxy_id.as_deref()).chain(groups.iter().filter_map(|g| g.proxy_id.as_deref())).collect();
    let keys: Vec<_> = v.keys.into_iter().filter(|k| edit || used_keys.contains(k.id.as_str())).collect();
    let proxies: Vec<_> = v.proxies.into_iter().filter(|p| edit || used_proxies.contains(p.id.as_str())).collect();
    let tunnels: Vec<_> = v.tunnels.into_iter().filter(|x| ids.contains(x.via_host_id.as_str())).collect();
    let snippets: Vec<_> = v.snippets.into_iter().filter(|x| t.sees_snippets() && t.reaches_snippet(PERSONAL, &x.id)).collect();
    Ok(json!({ "hosts": hosts, "keys": keys, "snippets": snippets, "tunnels": tunnels, "proxies": proxies, "groups": groups }))
}

/// The agent's own session, on a host it still reaches; another one's is refused as if it
/// didn't exist, and one on a host it no longer reaches ends.
fn own_session(core: &Core, t: &AgentToken, id: &str) -> Result<Arc<crate::sessions::Session>, Value> {
    let session = owned_session(core, t, id)?;
    let reached = core.store.lock().map_err(poisoned)?.token_reaches(t, &session.info.vault_id, &session.info.host_id);
    if !reached {
        session.close();
        return Err(json!({ "kind": "agentHost" }));
    }
    Ok(session)
}

fn owned_session(core: &Core, t: &AgentToken, id: &str) -> Result<Arc<crate::sessions::Session>, Value> {
    core.sessions.get(id).filter(|s| s.info.owner.token_id() == Some(t.id.as_str())).ok_or_else(|| json!({ "kind": "notYourSession" }))
}

/// Something that runs on a host: free with `exec`, asked each time with `connect`.
async fn may_run(core: &Core, t: &AgentToken, session: &SessionInfo, command: &str) -> Result<(), Value> {
    if t.may(Scope::Exec) {
        return Ok(());
    }
    need(t, Scope::Connect)?;
    let host = label_of(&*core.store.lock().map_err(poisoned)?, &HostRef { vault_id: session.vault_id.clone(), host_id: session.host_id.clone() });
    let (id, rx) = core.agents.ask(core, Ask::Command { token_id: t.id.clone(), agent: t.agent.clone(), host, command: command.to_string() })?;
    let answer = unless_ended(core, t, async { Ok(wait(rx, ASK_FOR.as_secs()).await) }).await;
    core.agents.done(core, &id);
    match answer? {
        Some(Answer::Allowed) => Ok(()),
        Some(_) => Err(json!({ "kind": "denied" })),
        None => Err(json!({ "kind": "approvalTimedOut", "window": core.has_window() })),
    }
}

fn strip_secrets(mut p: Value) -> Value {
    if let Some(o) = p.as_object_mut() {
        // An agent can't log in with a password of its own, nor accept a server key.
        o.remove("secret");
        o.remove("trustFingerprint");
    }
    p
}

fn str_arg<'a>(p: &'a Value, key: &str) -> &'a str {
    p.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A transfer of an agent's, apart from the person's and other agents' with the same id.
fn transfer_id(t: &AgentToken, p: &Value) -> String {
    format!("agent-{}-{}", t.id, str_arg(p, "transfer"))
}

/* ---------- what agents call ---------- */

pub(crate) async fn call(core: &Arc<Core>, ctx: &Ctx, method: &str, p: Value) -> Out {
    macro_rules! a {
        ({ $($name:ident : $ty:ty),* $(,)? }) => {{
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct A { $($name: $ty),* }
            rpc::args::<A>(method, p)?
        }};
    }
    match method {
        // Every host by name, so an agent knows what to ask for; where a host is and how it is
        // logged in to only for those its token reaches. Nothing secret is in it.
        "agent_hosts" => {
            let a = a!({ token: Option<String> });
            let t = a.token.as_deref().map(|s| token(core, s)).transpose()?;
            let s = core.store.lock().map_err(poisoned)?;
            if !s.is_unlocked() {
                return Err(err(Error::Locked));
            }
            let hosts: Vec<Value> = all_hosts(&s)?
                .into_iter()
                .map(|(l, h)| {
                    let granted = t.as_ref().is_some_and(|t| s.token_reaches(t, &l.vault_id, &l.host_id));
                    let mut out = json!({ "id": l.host_id, "vaultId": l.vault_id, "team": l.team, "name": l.label, "granted": granted });
                    if granted {
                        for k in ["address", "port", "user", "group", "tags"] {
                            out[k] = h[k].clone();
                        }
                    }
                    out
                })
                .collect();
            Ok(json!(hosts))
        }
        // The tunnels through hosts the token reaches, the person's and their teams': each as saved, with where it is.
        "agent_tunnels" => {
            let a = a!({ token: String });
            let t = token(core, &a.token)?;
            let s = core.store.lock().map_err(poisoned)?;
            let hosts = all_hosts(&s)?;
            let mut vaults = vec![(PERSONAL.to_string(), None, s.view().map_err(err)?.tunnels)];
            vaults.extend(s.teams().into_iter().filter_map(|t| t.view.map(|v| (t.id, Some(v.name), v.data.tunnels))));
            let mut out = Vec::new();
            for (vault_id, team, tunnels) in vaults {
                for x in tunnels.into_iter().filter(|x| s.token_reaches(&t, &vault_id, &x.via_host_id)) {
                    let via = hosts.iter().find(|(l, _)| l.vault_id == vault_id && l.host_id == x.via_host_id).map(|(l, _)| l.label.clone());
                    out.push(json!({ "vaultId": vault_id, "team": team, "via": via, "tunnel": x }));
                }
            }
            Ok(json!(out))
        }
        // Hosts by name, and snippets by name (`*`: every snippet); either may be left out.
        "agent_request" => {
            let a = a!({ agent: String, hosts: Option<Vec<String>>, scopes: Vec<Scope>, snippets: Option<Vec<String>>, ttl: Option<Ttl>, reason: Option<String>, wait_secs: Option<u64> });
            let (names, snippet_names) = (a.hosts.unwrap_or_default(), a.snippets.unwrap_or_default());
            if (names.is_empty() && snippet_names.is_empty()) || a.scopes.is_empty() {
                return Err(json!({ "kind": "badArguments", "message": "hosts and scopes" }));
            }
            let every_snippet = snippet_names.iter().any(|n| n == "*");
            let (hosts, snippets) = {
                let s = core.store.lock().map_err(poisoned)?;
                if !s.is_unlocked() {
                    return Err(err(Error::Locked));
                }
                let mut hosts: Vec<HostLabel> = Vec::new();
                for name in &names {
                    let h = resolve(&s, name)?;
                    if !hosts.iter().any(|x| x.vault_id == h.vault_id && x.host_id == h.host_id) {
                        hosts.push(h);
                    }
                }
                let mut snippets: Vec<SnippetLabel> = Vec::new();
                for name in snippet_names.iter().filter(|n| *n != "*") {
                    let x = resolve_snippet(&s, name)?;
                    if !snippets.iter().any(|y| y.vault_id == x.vault_id && y.id == x.id) {
                        snippets.push(x);
                    }
                }
                (hosts, snippets)
            };
            let scopes: Vec<Scope> = a.scopes.into_iter().collect::<BTreeSet<_>>().into_iter().collect();
            let agent = plain(&a.agent, 64);
            let reason = a.reason.map(|r| plain(&r, 500)).filter(|r| !r.is_empty());
            let (id, rx) = core.agents.ask(core, Ask::Access { agent, hosts, scopes, snippets, every_snippet, ttl: a.ttl.unwrap_or(Ttl::Hours2), reason })?;
            answered(core, &id, rx, a.wait_secs.unwrap_or(0)).await
        }
        "agent_wait" => {
            let a = a!({ request_id: String, wait_secs: Option<u64> });
            let rx = core.agents.pending.lock().unwrap().get(&a.request_id).filter(|p| matches!(p.ask, Ask::Access { .. })).map(|p| p.answer.subscribe());
            let Some(rx) = rx else { return Err(json!({ "kind": "notFound", "what": "request" })) };
            answered(core, &a.request_id, rx, a.wait_secs.unwrap_or(0)).await
        }
        "agent_whoami" => {
            let a = a!({ token: String });
            let t = token(core, &a.token)?;
            Ok(serde_json::to_value(view(core, &t)).unwrap_or_default())
        }
        // The hosts of a vault it reaches, as they are kept (no secrets), for changing them (`vault:edit`).
        "agent_vault_hosts" => {
            let a = a!({ token: String, vault_id: String });
            let t = token(core, &a.token)?;
            need(&t, Scope::VaultEdit)?;
            let s = core.store.lock().map_err(poisoned)?;
            let hosts = if a.vault_id == PERSONAL { s.view().map_err(err)?.hosts } else { s.team_view(&a.vault_id).map_err(err)?.data.hosts };
            let mut hosts = serde_json::to_value(hosts.into_iter().filter(|h| s.token_reaches(&t, &a.vault_id, &h.id)).collect::<Vec<_>>()).unwrap_or_default();
            // What only this device keeps doesn't go back into the team.
            for h in hosts.as_array_mut().into_iter().flatten() {
                if let Some(o) = h.as_object_mut() {
                    for k in ["lastConnected", "own", "forwardAgent", "access", "os"] {
                        o.remove(k);
                    }
                }
            }
            Ok(hosts)
        }

        // The snippets it sees (`snippets:run` or `snippets:edit`), the person's and their teams'.
        "agent_snippets" => {
            let a = a!({ token: String });
            let t = token(core, &a.token)?;
            if !t.sees_snippets() {
                return Err(json!({ "kind": "agentScope", "scope": Scope::SnippetsRun }));
            }
            let s = core.store.lock().map_err(poisoned)?;
            let list: Vec<Value> = token_snippets(&s, &t)?.into_iter().map(|(l, x)| json!({ "vaultId": l.vault_id, "team": l.team, "id": x.id, "name": x.name, "command": x.command, "tags": x.tags })).collect();
            Ok(json!(list))
        }

        /* ---------- sessions ---------- */
        "agent_session_open" => {
            let a = a!({ token: String, host: String, cols: Option<u32>, rows: Option<u32> });
            let t = token(core, &a.token)?;
            if !t.may(Scope::Connect) && !t.may(Scope::Exec) {
                return Err(json!({ "kind": "agentScope", "scope": Scope::Connect }));
            }
            let (h, request) = {
                let s = core.store.lock().map_err(poisoned)?;
                let h = resolve(&s, &a.host)?;
                need_host(&s, &t, &h.vault_id, &h.host_id)?;
                let request = agent_request(&s, &t, &h.vault_id, &h.host_id)?;
                (h, request)
            };
            let size = (a.cols.unwrap_or(120), a.rows.unwrap_or(40));
            let connected = unless_ended(core, &t, async { ssh::connect(request, size.0, size.1).await.map_err(err) }).await?;
            core.store.lock().map_err(poisoned)?.record_connection_in(&h.vault_id, &h.host_id, connected.new_keys).map_err(err)?;
            let id = format!("a{}", new_id());
            let info = SessionInfo { id: id.clone(), vault_id: h.vault_id, host_id: h.host_id, owner: Owner::Agent { token_id: t.id.clone(), agent: t.agent.clone() }, started_at: now_ms(), transient: false, recording: None };
            let c = core.clone();
            core.sessions.add(info, size, connected.handle, connected.events, None, move || c.emit("sessions.changed", json!({ "by": 0 })));
            core.emit("sessions.changed", json!({ "by": ctx.id }));
            Ok(json!({ "sessionId": id, "host": h.label }))
        }
        "agent_sessions" => {
            let a = a!({ token: String });
            let t = token(core, &a.token)?;
            // Where the person records it on their computer is not the agent's to know.
            let mine: Vec<SessionInfo> = core.sessions.list().into_iter().filter(|s| s.owner.token_id() == Some(t.id.as_str())).map(|s| SessionInfo { recording: None, ..s }).collect();
            Ok(serde_json::to_value(mine).unwrap_or_default())
        }
        "agent_session_close" => {
            let a = a!({ token: String, session_id: String });
            let t = token(core, &a.token)?;
            owned_session(core, &t, &a.session_id)?.close();
            Ok(Value::Null)
        }
        "agent_input" => {
            let a = a!({ token: String, session_id: String, data: String });
            let t = token(core, &a.token)?;
            let session = own_session(core, &t, &a.session_id)?;
            may_run(core, &t, &session.info, &a.data).await?;
            session.input(a.data.into_bytes());
            Ok(Value::Null)
        }
        // The session's recent output as it came (escape sequences included).
        "agent_screen" => {
            let a = a!({ token: String, session_id: String, bytes: Option<usize> });
            let t = token(core, &a.token)?;
            let session = own_session(core, &t, &a.session_id)?;
            let tail = session.recent(a.bytes.unwrap_or(64 * 1024).min(1024 * 1024));
            let (cols, rows) = session.size();
            Ok(json!({ "output": String::from_utf8_lossy(&tail), "cols": cols, "rows": rows }))
        }
        // A command on the session's host, on a channel of its own: its output comes back
        // whole. The person sees it in the session's tab, beside the terminal. It stops when
        // the token is revoked or expires.
        "agent_run" => {
            let a = a!({ token: String, session_id: String, command: String, timeout_secs: Option<u64> });
            let t = token(core, &a.token)?;
            let session = own_session(core, &t, &a.session_id)?;
            may_run(core, &t, &session.info, &a.command).await?;
            let request = {
                let s = core.store.lock().map_err(poisoned)?;
                need_host(&s, &t, &session.info.vault_id, &session.info.host_id)?;
                agent_request(&s, &t, &session.info.vault_id, &session.info.host_id)?
            };
            let run = session.run_started(&a.command, now_ms());
            let ran = || core.emit("session.runs", json!({ "sessionId": session.info.id }));
            ran();
            let (out, errs) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
            let collect = |into: Arc<Mutex<Vec<u8>>>| {
                let s = session.clone();
                move |bytes: &[u8]| {
                    s.run_output(run, bytes);
                    let mut v = into.lock().unwrap();
                    let room = MAX_OUTPUT.saturating_sub(v.len());
                    v.extend_from_slice(&bytes[..bytes.len().min(room)]);
                }
            };
            let secs = a.timeout_secs.unwrap_or(60).clamp(1, 3600);
            let command = tokio::time::timeout(Duration::from_secs(secs), ssh::run_command(&request, &a.command, &[], collect(out.clone()), collect(errs.clone())));
            let result = unless_ended(core, &t, async { Ok(command.await) }).await;
            let (status, timed_out) = match result {
                Ok(Ok(Ok((status, keys)))) => {
                    let _ = core.store.lock().map_err(poisoned)?.record_connection_in(&session.info.vault_id, &session.info.host_id, keys);
                    (status, false)
                }
                Ok(Ok(Err(e))) => {
                    session.run_output(run, e.to_string().as_bytes());
                    session.run_finished(run, now_ms(), None, false);
                    ran();
                    return Err(err(e));
                }
                Ok(Err(_)) => (None, true),
                Err(e) => {
                    session.run_finished(run, now_ms(), None, false);
                    ran();
                    return Err(e);
                }
            };
            session.run_finished(run, now_ms(), status, timed_out);
            ran();
            let text = |v: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&v.lock().unwrap()).to_string();
            Ok(json!({ "stdout": text(&out), "stderr": text(&errs), "exitStatus": status, "timedOut": timed_out }))
        }
        // The folder its files on this computer stay in (downloads go there, uploads come from there).
        "agent_files_dir" => {
            let a = a!({ token: String });
            let t = token(core, &a.token)?;
            if !t.may(Scope::FilesRead) && !t.may(Scope::FilesWrite) {
                return Err(json!({ "kind": "agentScope", "scope": Scope::FilesRead }));
            }
            let dir = core.store.lock().map_err(poisoned)?.agent_files_dir(&t.id).map_err(err)?;
            Ok(json!(dir.display().to_string()))
        }

        /* ---------- everything else, through the person's methods ---------- */
        "agent_call" => {
            let a = a!({ token: String, method: String, params: Option<Value> });
            let t = token(core, &a.token)?;
            let params = strip_secrets(a.params.unwrap_or_else(|| json!({})));
            agent_call(core, ctx, &t, &a.method, params).await
        }
        _ => Err(json!({ "kind": "unknownMethod", "message": method })),
    }
}

/// The person's methods an agent may call, each within its token.
async fn agent_call(core: &Arc<Core>, ctx: &Ctx, t: &AgentToken, inner: &str, mut params: Value) -> Out {
    // A file browser of its own, on a host it still reaches.
    let own_files = |p: &Value| -> Result<(), Value> {
        let id = str_arg(p, "id");
        let (vault, host) = match core.agents.files.lock().unwrap().get(id) {
            Some(f) if f.token == t.id => (f.vault.clone(), f.host.clone()),
            _ => return Err(json!({ "kind": "notYourFiles" })),
        };
        let reached = core.store.lock().map_err(poisoned)?.token_reaches(t, &vault, &host);
        if !reached {
            core.agents.files.lock().unwrap().remove(id);
            core.files.close(id);
            return Err(json!({ "kind": "agentHost" }));
        }
        Ok(())
    };
    // A path of its folder on this computer, in place of the one it named.
    let local = |p: &mut Value, key: &str, make: bool| -> Result<std::path::PathBuf, Value> {
        let path = core.store.lock().map_err(poisoned)?.agent_path(&t.id, str_arg(p, key), make).map_err(err)?;
        p[key] = json!(path.display().to_string());
        Ok(path)
    };
    match inner {
        "files_open" => {
            need(t, Scope::FilesRead)?;
            let (vault, host) = (str_arg(&params, "vaultId").to_string(), str_arg(&params, "hostId").to_string());
            let request = {
                let s = core.store.lock().map_err(poisoned)?;
                need_host(&s, t, &vault, &host)?;
                agent_request(&s, t, &vault, &host)?
            };
            let (id, home, keys) = unless_ended(core, t, async { core.files.open(&request).await.map_err(err) }).await?;
            core.store.lock().map_err(poisoned)?.record_connection_in(&vault, &host, keys).map_err(err)?;
            core.agents.files.lock().unwrap().insert(id.clone(), OwnFiles { token: t.id.clone(), vault, host });
            return Ok(json!({ "id": id, "home": home }));
        }
        "files_list" | "files_resolve" => {
            need(t, Scope::FilesRead)?;
            own_files(&params)?;
        }
        // Downloads land in its folder; the answer says where.
        "files_download" => {
            need(t, Scope::FilesRead)?;
            own_files(&params)?;
            params["transfer"] = json!(transfer_id(t, &params));
            let path = local(&mut params, "local", true)?;
            rpc::dispatch(core, ctx, inner, params).await?;
            return Ok(json!(path.display().to_string()));
        }
        "files_download_into" => {
            need(t, Scope::FilesRead)?;
            own_files(&params)?;
            params["transfer"] = json!(transfer_id(t, &params));
            let dir = local(&mut params, "localDir", true)?;
            if !dir.exists() {
                std::fs::create_dir(&dir).map_err(|e| err(e.into()))?;
            }
        }
        "files_upload" => {
            need(t, Scope::FilesWrite)?;
            own_files(&params)?;
            params["transfer"] = json!(transfer_id(t, &params));
            local(&mut params, "local", false)?;
        }
        "files_remove" => {
            need(t, Scope::FilesWrite)?;
            own_files(&params)?;
            params["transfer"] = json!(transfer_id(t, &params));
        }
        "files_mkdir" | "files_rename" | "files_chmod" => {
            need(t, Scope::FilesWrite)?;
            own_files(&params)?;
        }
        "files_close" => {
            let id = str_arg(&params, "id").to_string();
            let mine = core.agents.files.lock().unwrap().get(&id).is_some_and(|f| f.token == t.id);
            if !mine {
                return Err(json!({ "kind": "notYourFiles" }));
            }
            core.agents.files.lock().unwrap().remove(&id);
            core.files.close(&id);
            return Ok(Value::Null);
        }
        // Only its own transfers.
        "files_cancel" => {
            need(t, Scope::FilesRead)?;
            core.files.cancel(&transfer_id(t, &params));
            return Ok(Value::Null);
        }
        "tunnel_start" => {
            need(t, Scope::Tunnels)?;
            let (vault, tunnel) = (str_arg(&params, "vaultId").to_string(), str_arg(&params, "tunnelId").to_string());
            let key = format!("{vault}/{tunnel}");
            // The person's tunnel running (or stopped by itself) stays theirs.
            let theirs = core.tunnels.statuses().iter().any(|x| x.key == key) && core.agents.tunnels.lock().unwrap().get(&key) != Some(&t.id);
            if theirs {
                return Err(json!({ "kind": "notYourTunnel" }));
            }
            let (spec, via, request) = {
                let s = core.store.lock().map_err(poisoned)?;
                let x = s.tunnel_in(&vault, &tunnel).map_err(err)?;
                need_host(&s, t, &vault, &x.via_host_id)?;
                let request = agent_request(&s, t, &vault, &x.via_host_id)?;
                (TunnelSpec { kind: x.kind, bind_port: x.bind_port, target: x.target }, x.via_host_id, request)
            };
            core.agents.tunnels.lock().unwrap().insert(key.clone(), t.id.clone());
            let started = unless_ended(core, t, async { core.tunnels.start(&key, spec, &request).await.map_err(err) }).await;
            let keys = match started {
                Ok(keys) => keys,
                Err(e) => {
                    core.agents.tunnels.lock().unwrap().remove(&key);
                    core.tunnels.stop(&key);
                    return Err(e);
                }
            };
            core.store.lock().map_err(poisoned)?.record_connection_in(&vault, &via, keys).map_err(err)?;
            return Ok(Value::Null);
        }
        "tunnel_stop" => {
            need(t, Scope::Tunnels)?;
            let key = format!("{}/{}", str_arg(&params, "vaultId"), str_arg(&params, "tunnelId"));
            {
                let mut mine = core.agents.tunnels.lock().unwrap();
                if mine.get(&key) != Some(&t.id) {
                    return Err(json!({ "kind": "notYourTunnel" }));
                }
                mine.remove(&key);
            }
            core.tunnels.stop(&key);
            return Ok(Value::Null);
        }
        // Those through hosts it reaches.
        "tunnels_status" => {
            need(t, Scope::Tunnels)?;
            let s = core.store.lock().map_err(poisoned)?;
            let reached = |key: &str| key.split_once('/').and_then(|(v, id)| s.tunnel_in(v, id).ok().map(|x| s.token_reaches(t, v, &x.via_host_id))).unwrap_or(false);
            let list: Vec<_> = core.tunnels.statuses().into_iter().filter(|x| reached(&x.key)).collect();
            return Ok(serde_json::to_value(list).unwrap_or_default());
        }
        "vault_get" => return scoped_vault(&*core.store.lock().map_err(poisoned)?, t),
        // Only its own changes (`base` is what it saw), within what its token reaches.
        "vault_put" | "team_put" => {
            if !t.may(Scope::VaultEdit) && !t.may(Scope::SnippetsEdit) {
                return Err(json!({ "kind": "agentScope", "scope": Scope::VaultEdit }));
            }
            let vault = if inner == "vault_put" { PERSONAL.to_string() } else { str_arg(&params, "id").to_string() };
            let added = {
                let mut s = core.store.lock().map_err(poisoned)?;
                let marks = check_edit(&s, t, &vault, &mut params)?;
                let added = check_snippets(&s, t, &vault, &params)?;
                mark_snippets(&mut params, &t.agent);
                // Marked before the edit is saved: no moment where a new key there is the agent's to accept.
                s.mark_agent_endpoints(&vault, &marks).map_err(err)?;
                added
            };
            let r = rpc::dispatch(core, ctx, inner, params).await?;
            // The snippets it made are its own to see and change.
            core.store.lock().map_err(poisoned)?.agent_token_snippets_add(&t.id, &vault, &added).map_err(err)?;
            core.emit("data.changed", json!({ "by": ctx.id, "method": inner }));
            if !added.is_empty() {
                core.emit("agents.changed", Value::Null);
            }
            return Ok(r);
        }
        "key_generate" | "key_import" => {
            need(t, Scope::VaultEdit)?;
            if str_arg(&params, "vaultId") != PERSONAL {
                return Err(refused("teamKey"));
            }
        }
        "sync_now" => need(t, Scope::VaultEdit)?,
        _ => return Err(forbidden()),
    }
    let r = rpc::dispatch(core, ctx, inner, params).await?;
    if !rpc::READ_ONLY.contains(&inner) {
        core.emit("data.changed", json!({ "by": ctx.id, "method": inner }));
    }
    Ok(r)
}

/// Tells the agent how its request went, waiting for the person up to `secs`.
async fn answered(core: &Core, id: &str, rx: watch::Receiver<Option<Answer>>, secs: u64) -> Out {
    let answer = if secs == 0 { rx.borrow().clone() } else { wait(rx, secs.min(MAX_WAIT)).await };
    match answer {
        None => Ok(json!({ "status": "pending", "requestId": id, "window": core.has_window() })),
        Some(a) => {
            core.agents.done(core, id);
            match a {
                Answer::Token { id, secret, expires_at } => Ok(json!({ "status": "approved", "token": secret, "tokenId": id, "expiresAt": expires_at })),
                _ => Ok(json!({ "status": "denied" })),
            }
        }
    }
}

fn view(core: &Core, t: &AgentToken) -> TokenView {
    let (hosts, named) = core
        .store
        .lock()
        .map(|s| {
            let reached = all_hosts(&s).map(|all| all.into_iter().map(|(l, _)| l).filter(|l| s.token_reaches(t, &l.vault_id, &l.host_id)).collect()).unwrap_or_default();
            (reached, t.hosts.iter().map(|r| label_of(&s, r)).collect())
        })
        .unwrap_or_default();
    TokenView {
        id: t.id.clone(),
        agent: t.agent.clone(),
        hosts,
        named,
        reach: t.reach.clone(),
        scopes: t.scopes.clone(),
        snippets: t.snippets.clone(),
        snippet_names: core.store.lock().ok().and_then(|s| all_snippets(&s).ok()).map(|all| all.into_iter().map(|(l, _)| l).filter(|l| t.snippets.contains(&SnippetReach::One { vault_id: l.vault_id.clone(), id: l.id.clone() })).collect()).unwrap_or_default(),
        created_at: t.created_at,
        expires_at: t.expires_at,
        expired: t.is_expired(),
        last_used: core.agents.last_used.lock().unwrap().get(&t.id).copied(),
    }
}

/* ---------- what the person calls ---------- */

pub(crate) async fn person(core: &Arc<Core>, method: &str, p: Value) -> Out {
    match method {
        "agents_pending" => Ok(serde_json::to_value(core.agents.pending()).unwrap_or_default()),
        "agents_list" => {
            let tokens = core.store.lock().map_err(poisoned)?.agent_tokens().map_err(err)?;
            Ok(json!(tokens.iter().map(|t| view(core, t)).collect::<Vec<_>>()))
        }
        // Allows or denies a request; for access, the person may keep fewer hosts and scopes than asked.
        "agents_answer" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct A {
                id: String,
                allow: bool,
                ttl: Option<Ttl>,
                scopes: Option<Vec<Scope>>,
                hosts: Option<Vec<HostRef>>,
                /// Instead of (or besides) the hosts asked for: everything in a team, a group...
                #[serde(default)]
                reach: Vec<Reach>,
                /// The snippets it gets: of those asked for by name, or by vault, or all. None: as asked.
                snippets: Option<Vec<SnippetReach>>,
                /// For a command: allow its token every command from now on.
                always: Option<bool>,
            }
            let a: A = rpc::args(method, p)?;
            let (ask, tx) = {
                let pending = core.agents.pending.lock().unwrap();
                let x = pending.get(&a.id).ok_or_else(|| json!({ "kind": "notFound", "what": "request" }))?;
                (x.ask.clone(), x.answer.clone())
            };
            if !a.allow {
                tx.send_replace(Some(Answer::Denied));
                if matches!(ask, Ask::Command { .. }) {
                    core.agents.done(core, &a.id);
                } else {
                    core.emit("agents.answered", json!({ "id": a.id }));
                }
                return Ok(Value::Null);
            }
            match ask {
                Ask::Access { agent, hosts, scopes, snippets, every_snippet, ttl, .. } => {
                    let asked: BTreeSet<HostRef> = hosts.iter().map(|h| HostRef { vault_id: h.vault_id.clone(), host_id: h.host_id.clone() }).collect();
                    let keep_hosts: BTreeSet<HostRef> = a.hosts.map(|h| h.into_iter().filter(|r| asked.contains(r)).collect()).unwrap_or(asked);
                    // The person may give more than was asked: it is theirs to give. Snippets one by
                    // one only among those asked for (unless all were), like hosts.
                    let keep_scopes: BTreeSet<Scope> = a.scopes.map(|s| s.into_iter().collect()).unwrap_or_else(|| scopes.into_iter().collect());
                    let asked_snippet = |v: &str, id: &str| every_snippet || snippets.iter().any(|x| x.vault_id == v && x.id == id);
                    let keep_snippets: Vec<SnippetReach> = match a.snippets {
                        Some(list) => list.into_iter().filter(|r| !matches!(r, SnippetReach::One { vault_id, id } if !asked_snippet(vault_id, id))).collect(),
                        None if every_snippet => vec![SnippetReach::All],
                        None => snippets.iter().map(|x| SnippetReach::One { vault_id: x.vault_id.clone(), id: x.id.clone() }).collect(),
                    };
                    if (keep_hosts.is_empty() && a.reach.is_empty() && keep_snippets.is_empty()) || keep_scopes.is_empty() {
                        return Err(json!({ "kind": "badArguments", "message": "hosts and scopes" }));
                    }
                    let expires_at = a.ttl.unwrap_or(ttl).expires_at();
                    let (token, secret) = core.store.lock().map_err(poisoned)?.agent_token_add(&agent, keep_hosts, a.reach, keep_scopes, keep_snippets, expires_at).map_err(err)?;
                    tx.send_replace(Some(Answer::Token { id: token.id.clone(), secret: secret.clone(), expires_at }));
                    core.emit("agents.answered", json!({ "id": a.id }));
                    core.emit("agents.changed", Value::Null);
                    Ok(json!({ "tokenId": token.id, "token": secret }))
                }
                Ask::Command { token_id, .. } => {
                    if a.always == Some(true) {
                        core.store.lock().map_err(poisoned)?.agent_token_scope_add(&token_id, Scope::Exec).map_err(err)?;
                        core.emit("agents.changed", Value::Null);
                    }
                    tx.send_replace(Some(Answer::Allowed));
                    core.agents.done(core, &a.id);
                    Ok(Value::Null)
                }
            }
        }
        // A token the person makes or changes themselves, before any agent asks: its secret comes
        // back once, when it is made. What it no longer reaches closes at once.
        "agents_set" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct A {
                id: Option<String>,
                agent: Option<String>,
                #[serde(default)]
                hosts: Vec<HostRef>,
                #[serde(default)]
                reach: Vec<Reach>,
                scopes: Vec<Scope>,
                /// None keeps the snippets it names (a new one names none).
                snippets: Option<Vec<SnippetReach>>,
                /// None keeps the time it ends.
                ttl: Option<Ttl>,
            }
            let a: A = rpc::args(method, p)?;
            if (a.hosts.is_empty() && a.reach.is_empty() && a.snippets.as_ref().is_none_or(Vec::is_empty)) || a.scopes.is_empty() {
                return Err(json!({ "kind": "badArguments", "message": "hosts and scopes" }));
            }
            let (hosts, scopes) = (a.hosts.into_iter().collect::<BTreeSet<_>>(), a.scopes.into_iter().collect::<BTreeSet<_>>());
            let out = match a.id {
                Some(id) => {
                    let mut s = core.store.lock().map_err(poisoned)?;
                    let old = s.agent_tokens().map_err(err)?.into_iter().find(|t| t.id == id).ok_or_else(|| json!({ "kind": "notFound", "what": "token" }))?;
                    let expires_at = a.ttl.map(Ttl::expires_at).unwrap_or(old.expires_at);
                    let t = s.agent_token_set(&id, hosts, a.reach, scopes, a.snippets.unwrap_or(old.snippets), expires_at).map_err(err)?;
                    // Sessions on hosts it no longer reaches end; so do its files and tunnels if those went.
                    for x in core.sessions.list().into_iter().filter(|x| x.owner.token_id() == Some(id.as_str())) {
                        if (!t.may(Scope::Connect) && !t.may(Scope::Exec) || !s.token_reaches(&t, &x.vault_id, &x.host_id))
                            && let Some(session) = core.sessions.get(&x.id)
                        {
                            session.close();
                        }
                    }
                    drop(s);
                    let (files, tunnels) = (!t.may(Scope::FilesRead) || t.reach != old.reach || t.hosts != old.hosts, !t.may(Scope::Tunnels));
                    {
                        if files {
                            core.agents.files.lock().unwrap().retain(|fid, f| {
                                if f.token == id {
                                    core.files.close(fid);
                                }
                                f.token != id
                            });
                        }
                        if tunnels {
                            core.agents.tunnels.lock().unwrap().retain(|key, owner| {
                                if *owner == id {
                                    core.tunnels.stop(key);
                                }
                                *owner != id
                            });
                        }
                    }
                    json!({ "tokenId": t.id })
                }
                None => {
                    let agent = plain(&a.agent.unwrap_or_default(), 64);
                    if agent.is_empty() {
                        return Err(json!({ "kind": "badArguments", "message": "agent" }));
                    }
                    let expires_at = a.ttl.unwrap_or(Ttl::Never).expires_at();
                    let (t, secret) = core.store.lock().map_err(poisoned)?.agent_token_add(&agent, hosts, a.reach, scopes, a.snippets.unwrap_or_default(), expires_at).map_err(err)?;
                    json!({ "tokenId": t.id, "token": secret })
                }
            };
            core.emit("agents.changed", Value::Null);
            Ok(out)
        }
        // Takes a token away; what it opened closes at once, and what it runs stops.
        "agents_revoke" => {
            let a: TokenId = rpc::args(method, p)?;
            let removed = core.store.lock().map_err(poisoned)?.agent_token_remove(&a.id).map_err(err)?;
            core.agents.close_all(core, &a.id);
            if removed {
                core.emit("agents.changed", Value::Null);
            }
            Ok(json!(removed))
        }
        _ => Err(json!({ "kind": "unknownMethod", "message": method })),
    }
}

#[derive(Deserialize)]
struct TokenId {
    id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_reasons_lose_control_and_direction_characters() {
        assert_eq!(plain("Claude\u{1b}[2J\rCode\u{202E}evil\u{2066}", 64), "Claude[2J Codeevil");
        assert_eq!(plain("  a\nb\tc\u{85}d  ", 64), "a b c d");
        assert_eq!(plain("x".repeat(100).as_str(), 64).len(), 64);
    }
}
