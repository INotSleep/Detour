//! Interactive SSH sessions.
//!
//! `connect` verifies the server key against the pinned one (trust on first
//! use), authenticates, opens a PTY shell and returns a handle plus a stream of
//! output events. When something needs the user — an unknown host key, a
//! missing password or passphrase — it fails with a dedicated `Error` and the
//! UI calls `connect` again with the answer.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use russh::client;
use russh::keys::agent::AgentIdentity;
use russh::keys::ssh_key::HashAlg;
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect, MethodKind, MethodSet};
use tokio::sync::mpsc;

use crate::model::{AgentKey, Auth, Host, KeyEntry, KnownHost, now_ms};
use crate::login::{self, First, Rest, StepKey};
use crate::store::endpoint;
use crate::agent::SystemKey;
use crate::{Error, Result, SecretKind, agent, algorithms, keys};

/// In `trust_fingerprint`: accept the key of a server none is pinned for yet, whatever it is
/// (an agent allowed to). A pinned key that changed is refused all the same.
pub const ACCEPT_NEW: &str = "*new*";

#[derive(Clone)]
pub struct ConnectRequest {
    pub host: Host,
    pub key: Option<KeyEntry>,
    /// Password or passphrase the user just typed, if any.
    pub secret: Option<String>,
    pub known: Option<KnownHost>,
    /// Fingerprints the user agreed to trust for hosts seen for the first time,
    /// comma separated: this host's and those of hosts on the way.
    pub trust_fingerprint: Option<String>,
    /// Of ssh-agent's keys only the one with this fingerprint: the person picked it for this once.
    pub only_key: Option<String>,
    pub route: Route,
}

/// A trust list without "accept any new key": the fingerprints the person agreed to stay.
pub fn without_accept_new(trust: Option<String>) -> Option<String> {
    let kept: Vec<&str> = trust.as_deref().unwrap_or_default().split(',').filter(|f| !f.is_empty() && *f != ACCEPT_NEW).collect();
    (!kept.is_empty()).then(|| kept.join(","))
}

/// A trust list without one answer for each key `used` (each answer lets in one server).
fn without_used(trust: Option<String>, used: &[KnownHost]) -> Option<String> {
    let mut left: Vec<&str> = trust.as_deref().unwrap_or_default().split(',').filter(|f| !f.is_empty()).collect();
    for k in used {
        if let Some(i) = left.iter().position(|f| *f == k.fingerprint) {
            left.remove(i);
        }
    }
    (!left.is_empty()).then(|| left.join(","))
}

fn accepts_new(trust: &Option<String>) -> bool {
    trust.as_deref().is_some_and(|t| t.split(',').any(|f| f == ACCEPT_NEW))
}

/// How the connection to a host is made.
#[derive(Clone, Default)]
pub enum Route {
    #[default]
    Direct,
    /// A channel of an SSH connection to another host (`ssh -J`).
    Jump(Box<ConnectRequest>),
    /// A saved proxy, with its secrets.
    Proxy(Box<crate::model::ProxyEntry>),
}

impl Route {
    /// Tells kept connections apart by the way they were made.
    fn key(&self) -> String {
        match self {
            Route::Direct => String::new(),
            Route::Jump(j) => format!("|via {}", pool_key(j)),
            Route::Proxy(p) => {
                // The settings too: a proxy changed since is another way.
                use sha2::Digest;
                let h = sha2::Sha256::digest(serde_json::to_vec(p).unwrap_or_default());
                format!("|proxy {} {}", p.id, h.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
            }
        }
    }
}

/// Server keys trusted for the first time during a login, to pin.
pub type NewKeys = Vec<KnownHost>;

#[derive(Debug)]
pub enum SessionEvent {
    Data(Vec<u8>),
    Closed { exit_status: Option<u32> },
}

enum Command {
    Input(Vec<u8>),
    Resize(u32, u32),
    /// Is the connection still there? Answers within the time, else the session ends as dropped.
    Check(Duration, tokio::sync::oneshot::Sender<bool>),
    Close,
}

/// Cheap to clone; dropping every clone closes the session.
#[derive(Clone)]
pub struct SessionHandle {
    tx: mpsc::UnboundedSender<Command>,
}

impl SessionHandle {
    pub fn input(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(Command::Input(bytes));
    }
    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.tx.send(Command::Resize(cols, rows));
    }
    pub fn close(&self) {
        let _ = self.tx.send(Command::Close);
    }
    /// Asks the server for a reply (after the phone slept, say): `false` if none comes within
    /// `wait`, and then the session ends as a dropped connection.
    pub async fn check(&self, wait: Duration) -> bool {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self.tx.send(Command::Check(wait, tx)).is_err() {
            return false;
        }
        rx.await.unwrap_or(false)
    }
}

pub struct Connected {
    pub handle: SessionHandle,
    pub events: mpsc::UnboundedReceiver<SessionEvent>,
    /// Server keys trusted for the first time, to pin.
    pub new_keys: NewKeys,
    /// The fingerprint of this host's own key, if it is among them.
    pub pinned_fingerprint: Option<String>,
    /// Finds out which system the host runs.
    pub os: crate::os::Probe,
}

pub(crate) struct Client {
    pinned: Option<PublicKey>,
    /// The version the server gives, once known.
    server: Arc<Mutex<String>>,
    trust_fingerprint: Option<String>,
    seen: Arc<Mutex<Option<PublicKey>>>,
    forwards: Forwards,
    /// Set when the host forwards ssh-agent; the login key is added once known.
    agent: Option<Arc<Mutex<agent::Forwarded>>>,
    /// What the server says during the login.
    banners: mpsc::UnboundedSender<String>,
}

/// Where connections to a port the server listens on for us (`ssh -R`) go.
#[derive(Clone)]
pub struct RemoteForward {
    pub host: String,
    pub port: u16,
    /// Told +1 when a connection opens and -1 when it ends.
    pub on_connection: Arc<dyn Fn(i32) + Send + Sync>,
}

/// Server port -> where its connections go.
type Forwards = Arc<Mutex<HashMap<u32, RemoteForward>>>;

fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, server_key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let key = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => cert.public_key().clone().into(),
        };
        *self.seen.lock().unwrap() = Some(key.clone());
        Ok(match &self.pinned {
            Some(pinned) => pinned.key_data() == key.key_data(),
            None => self.trust_fingerprint.as_deref().is_some_and(|t| t.split(',').any(|f| f == ACCEPT_NEW || f == fingerprint(&key))),
        })
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> std::result::Result<(), Self::Error> {
        let _ = self.banners.send(banner.to_string());
        Ok(())
    }

    async fn kex_done(&mut self, _shared_secret: Option<&[u8]>, _names: &russh::Names, session: &mut client::Session) -> std::result::Result<(), Self::Error> {
        *self.server.lock().unwrap() = String::from_utf8_lossy(session.remote_sshid()).trim().to_string();
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        // A port we did not ask for: dropping `reply` refuses the channel.
        let Some(fwd) = self.forwards.lock().unwrap().get(&connected_port).cloned() else { return Ok(()) };
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut tcp) = tokio::net::TcpStream::connect((fwd.host.as_str(), fwd.port)).await {
                (fwd.on_connection)(1);
                let mut ch = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut ch, &mut tcp).await;
                (fwd.on_connection)(-1);
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(&mut self, channel: russh::Channel<client::Msg>, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> std::result::Result<(), Self::Error> {
        // Not asked for: dropping `reply` refuses the channel.
        let Some(keys) = self.agent.as_ref().map(|a| a.lock().unwrap().clone()) else { return Ok(()) };
        reply.accept().await;
        tokio::spawn(agent::serve(channel.into_stream(), keys));
        Ok(())
    }
}

fn connect_error(e: impl std::fmt::Display) -> Error {
    Error::Connect { message: e.to_string() }
}

/// Marks an error from the host a connection goes through as about that host.
fn via(e: Error, id: &str) -> Error {
    let id = id.to_string();
    match e {
        Error::HostKeyUnknown { fingerprint, via: None } => Error::HostKeyUnknown { fingerprint, via: Some(id) },
        Error::HostKeyChanged { expected, actual, via: None } => Error::HostKeyChanged { expected, actual, via: Some(id) },
        Error::NoCommonAlgorithms { offered, old, via: None } => Error::NoCommonAlgorithms { offered, old, via: Some(id) },
        Error::NeedSecret { .. } | Error::AuthFailed { secret: Some(_) } => Error::JumpNeedsLogin { via: id },
        other => other,
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Connects (through a jump host or proxy if the route says so), checks the host key and authenticates.
/// Returns the connection and the keys to pin.
async fn open(req: &ConnectRequest) -> Result<(Session, NewKeys)> {
    let host = &req.host;
    let pinned = match &req.known {
        Some(k) => Some(PublicKey::from_openssh(&k.key).map_err(|e| Error::Internal { message: format!("pinned key: {e}") })?),
        None => None,
    };
    let seen = Arc::new(Mutex::new(None));
    let server = Arc::new(Mutex::new(String::new()));
    let forwards = Forwards::default();
    let forwarded = host.forward_agent.then(|| Arc::new(Mutex::new(agent::Forwarded::default())));
    let (banners, mut said) = mpsc::unbounded_channel();
    let mut handler = Client { pinned: pinned.clone(), server: server.clone(), trust_fingerprint: req.trust_fingerprint.clone(), seen: seen.clone(), forwards: forwards.clone(), agent: forwarded.clone(), banners };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        preferred: algorithms::preferred(host.old_algorithms),
        gex: algorithms::groups(host.old_algorithms),
        ..Default::default()
    });

    let mut new_keys = NewKeys::new();
    let mut keep = None;
    let unreachable = || Error::Unreachable { endpoint: endpoint(host) };
    let connected = match &req.route {
        Route::Direct => {
            let addr = (host.address.as_str(), host.port);
            tokio::time::timeout(CONNECT_TIMEOUT, client::connect(config, addr, handler)).await.map_err(|_| unreachable())?
        }
        Route::Jump(jump) => {
            // The same answers to "trust this key?" hold on the way; accepting any new key holds
            // there only if the jump host's own request allows it (it may be a host an agent's
            // token doesn't reach).
            let mut jump = (**jump).clone();
            let mut trust = without_accept_new(req.trust_fingerprint.clone());
            if accepts_new(&jump.trust_fingerprint) {
                trust = Some(trust.map_or_else(|| ACCEPT_NEW.to_string(), |t| format!("{t},{ACCEPT_NEW}")));
            }
            jump.trust_fingerprint = trust;
            let (via_session, keys) = Box::pin(session(&jump)).await.map_err(|e| via(e, &jump.host.id))?;
            // Each answer holds for one server: a key the hosts on the way were let in with is no
            // answer for the server behind them, which the last of them could answer for itself.
            handler.trust_fingerprint = without_used(handler.trust_fingerprint.take(), &keys);
            // Its new key is pinned only if this login succeeds: until then, don't keep the
            // connection for others, or the next attempt would reuse it and never report the key.
            // One the person confirmed stays, and reports it (see `keep`): the next attempt, with
            // the key of the server behind it trusted, would ask for a code again.
            if !keys.is_empty() && !via_session.0.confirmed {
                forget_pooled(&jump);
            }
            new_keys.extend(keys);
            let from = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
            let stream = via_session.connect_tcp(&host.address, host.port, from).await.map_err(|_| unreachable())?;
            keep = Some(via_session);
            tokio::time::timeout(CONNECT_TIMEOUT, client::connect_stream(config, stream, handler)).await.map_err(|_| unreachable())?
        }
        Route::Proxy(p) => {
            let stream = crate::proxy::connect(p, &host.address, host.port);
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, stream).await.map_err(|_| Error::Proxy { reason: "unreachable".into() })??;
            tokio::time::timeout(CONNECT_TIMEOUT, client::connect_stream(config, stream, handler)).await.map_err(|_| unreachable())?
        }
    };
    let mut session = match connected {
        Ok(s) => s,
        Err(russh::Error::UnknownKey) => {
            let actual = seen.lock().unwrap().clone().ok_or_else(|| connect_error("server sent no host key"))?;
            return Err(match pinned {
                Some(p) => Error::HostKeyChanged { expected: fingerprint(&p), actual: fingerprint(&actual), via: None },
                None => Error::HostKeyUnknown { fingerprint: fingerprint(&actual), via: None },
            });
        }
        Err(russh::Error::NoCommonAlgo { theirs, .. }) => {
            let old = !host.old_algorithms && theirs.iter().any(|n| algorithms::is_old(n));
            return Err(Error::NoCommonAlgorithms { offered: algorithms::shown(&theirs), old, via: None });
        }
        Err(e) => return Err(connect_error(e)),
    };

    // A key passed as the one pinned for another address (the host was pointed elsewhere and
    // the server there has the same key) is pinned for this address too.
    let pinned_here = req.known.as_ref().is_some_and(|k| crate::store::same_endpoint(&k.endpoint, &endpoint(host)));
    if let (false, Some(key)) = (pinned_here, seen.lock().unwrap().clone()) {
        new_keys.push(KnownHost { endpoint: endpoint(host), key: key.to_openssh().map_err(connect_error)?, fingerprint: fingerprint(&key), added_at: now_ms() });
    }

    let logged_in = authenticate(&mut session, req, &mut said).await;
    login::over();
    let confirmed = match logged_in {
        Ok((key, confirmed)) => {
            if let (Some(fwd), Some(key)) = (&forwarded, key) {
                let name = req.key.as_ref().map(|k| k.name.clone()).unwrap_or_default();
                let mut fwd = fwd.lock().unwrap();
                fwd.own = Some((key, name));
                fwd.own_cert = req.key.as_ref().and_then(keys::certificate);
            }
            confirmed
        }
        Err(e) => {
            let _ = session.disconnect(Disconnect::ByApplication, "", "en").await;
            return Err(e);
        }
    };
    let server = server.lock().unwrap().clone();
    let session = Session(Arc::new(SessionInner { handle: Arc::new(session), forwards, server, confirmed, _via: keep }));
    Ok((session, new_keys))
}

/// A connection kept open for more commands (Git sync runs every few seconds, tunnels share it).
#[derive(Clone)]
pub struct Session(Arc<SessionInner>);

struct SessionInner {
    handle: Arc<client::Handle<Client>>,
    forwards: Forwards,
    /// The version the server gave.
    server: String,
    /// The person took part in the login (a code, an approval): see `login`.
    confirmed: bool,
    /// The connection to a jump host this one goes through.
    _via: Option<Session>,
}

impl Session {
    pub fn is_closed(&self) -> bool {
        self.0.handle.is_closed()
    }

    /// A TCP connection made by the server to `host:port` (`ssh -L`, `ssh -D`).
    pub async fn connect_tcp(&self, host: &str, port: u16, from: std::net::SocketAddr) -> Result<russh::ChannelStream<client::Msg>> {
        let channel = self.0.handle.channel_open_direct_tcpip(host, port as u32, from.ip().to_string(), from.port() as u32).await.map_err(connect_error)?;
        Ok(channel.into_stream())
    }

    /// Asks the server to listen on its loopback `port` and send connections to `fwd` (`ssh -R`).
    pub async fn listen_remote(&self, port: u16, fwd: RemoteForward) -> Result<()> {
        self.0.forwards.lock().unwrap().insert(port as u32, fwd);
        if let Err(e) = self.0.handle.tcpip_forward("localhost", port as u32).await {
            self.0.forwards.lock().unwrap().remove(&(port as u32));
            return Err(match e {
                russh::Error::RequestDenied => Error::ForwardRefused { port },
                other => connect_error(other),
            });
        }
        Ok(())
    }

    /// A subsystem such as `sftp` on a new channel.
    pub async fn subsystem(&self, name: &str) -> Result<russh::ChannelStream<client::Msg>> {
        let channel = self.0.handle.channel_open_session().await.map_err(connect_error)?;
        channel.request_subsystem(true, name).await.map_err(connect_error)?;
        Ok(channel.into_stream())
    }

    pub async fn stop_remote(&self, port: u16) {
        self.0.forwards.lock().unwrap().remove(&(port as u32));
        let _ = self.0.handle.cancel_tcpip_forward("localhost", port as u32).await;
    }
}

struct Pooled {
    session: Kept,
    used: Instant,
    /// Server keys its login trusted for the first time: a login that finds them not pinned yet
    /// reports them as its own.
    new_keys: NewKeys,
}

enum Kept {
    /// Open a while longer, for more commands.
    Open(Session),
    /// A terminal's: there for others while it, or one of them, uses it.
    InUse(Weak<SessionInner>),
}

impl Pooled {
    fn session(&self) -> Option<Session> {
        match &self.session {
            Kept::Open(s) if self.used.elapsed() < IDLE => Some(s.clone()),
            Kept::Open(_) => None,
            Kept::InUse(s) => s.upgrade().map(Session),
        }
        .filter(|s| !s.is_closed())
    }
}

/// Open connections by target and login; dropped after a while unused, and on lock.
static POOL: LazyLock<Mutex<HashMap<String, Pooled>>> = LazyLock::new(Default::default);
const IDLE: Duration = Duration::from_secs(300);

fn pool_key(req: &ConnectRequest) -> String {
    let h = &req.host;
    let login = match &h.auth {
        Auth::Key { key_id } => format!("key:{key_id}:{}", req.key.as_ref().map(|k| k.fingerprint.as_str()).unwrap_or_default()),
        // Picked for this once, a key is what it is about: no connection made with another.
        Auth::Agent => format!("agent:{}", req.only_key.as_deref().unwrap_or_default()),
        Auth::Password => "password".into(),
    };
    // A different pinned server key means a different server: never reuse. A connection that
    // forwards ssh-agent answers the server's requests for keys: one that doesn't is another.
    let pinned = req.known.as_ref().map(|k| k.fingerprint.as_str()).unwrap_or_default();
    let forward = if h.forward_agent { "|agent" } else { "" };
    // One made with old algorithms isn't used once they aren't allowed any more.
    let old = if h.old_algorithms { "|old" } else { "" };
    format!("{}@{}|{login}|{pinned}{forward}{old}{}", h.user, endpoint(h), req.route.key())
}

/// The key of a connection the person confirmed: only for whom they confirmed it.
fn confirmed_key(req: &ConnectRequest) -> String {
    format!("{}|{}", login::owner(), pool_key(req))
}

/// The request as it is once the keys its login found new are pinned.
fn pinned(req: &ConnectRequest, new_keys: &NewKeys) -> ConnectRequest {
    let mut req = req.clone();
    if req.known.is_none() {
        req.known = new_keys.iter().find(|k| k.endpoint == endpoint(&req.host)).cloned();
    }
    if let Route::Jump(j) = &mut req.route {
        **j = pinned(j, new_keys);
    }
    req
}

/// Whether the person trusted this new key in this login, or any new key is accepted.
fn trusts(req: &ConnectRequest, key: &KnownHost) -> bool {
    req.trust_fingerprint.as_deref().is_some_and(|t| t.split(',').any(|f| f == ACCEPT_NEW || f == key.fingerprint))
}

/// An open connection for this target and login, and the keys of it not pinned yet.
fn pooled(req: &ConnectRequest) -> Option<(Session, NewKeys)> {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    pool.retain(|_, p| p.session().is_some());
    [pool_key(req), confirmed_key(req)].iter().find_map(|key| {
        let p = pool.get_mut(key).filter(|p| p.new_keys.iter().all(|k| trusts(req, k)))?;
        p.used = Instant::now();
        Some((p.session()?, p.new_keys.clone()))
    })
}

/// Keeps a connection for others to the same target and login.
fn keep(req: &ConnectRequest, session: &Session, new_keys: &NewKeys, kept: impl Fn() -> Kept) {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let mut add = |key: String, new_keys: NewKeys| pool.insert(key, Pooled { session: kept(), used: Instant::now(), new_keys });
    if !session.0.confirmed {
        add(pool_key(req), NewKeys::new());
        return;
    }
    add(confirmed_key(req), new_keys.clone());
    if !new_keys.is_empty() {
        add(confirmed_key(&pinned(req, new_keys)), NewKeys::new());
    }
}

/// Drops the kept connection for this target, e.g. after the server closed it.
pub fn forget_pooled(req: &ConnectRequest) {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    pool.remove(&pool_key(req));
    pool.remove(&confirmed_key(req));
}

/// Closes every kept connection (when the vault locks).
pub fn close_pooled() {
    POOL.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// A command's stdin and stdout as one stream (Git over SSH).
pub struct Exec {
    pub stream: russh::ChannelStream<client::Msg>,
    pub new_known_host: Option<KnownHost>,
    /// Keeps the connection open while the stream is used.
    pub session: Session,
}

async fn run(session: &Session, command: &str) -> Result<russh::ChannelStream<client::Msg>> {
    let channel = session.0.handle.channel_open_session().await.map_err(connect_error)?;
    channel.exec(true, command).await.map_err(connect_error)?;
    Ok(channel.into_stream())
}

/// A kept connection for this target and login, or a new one (then also kept).
pub async fn session(req: &ConnectRequest) -> Result<(Session, NewKeys)> {
    if let Some(found) = pooled(req) {
        return Ok(found);
    }
    let (session, new_keys) = open(req).await?;
    keep(req, &session, &new_keys, || Kept::Open(session.clone()));
    Ok((session, new_keys))
}

/// Runs a command, over a kept connection when there is one.
pub async fn exec(req: &ConnectRequest, command: &str) -> Result<Exec> {
    let (session, new_keys) = session(req).await?;
    match run(&session, command).await {
        Ok(stream) => Ok(Exec { stream, new_known_host: new_keys.into_iter().last(), session }),
        // A kept connection the server dropped in the meantime: connect again.
        Err(_) if new_keys.is_empty() => {
            forget_pooled(req);
            let (session, new_keys) = self::session(req).await?;
            let stream = run(&session, command).await?;
            Ok(Exec { stream, new_known_host: new_keys.into_iter().last(), session })
        }
        Err(e) => Err(e),
    }
}

/// Runs a command over a kept connection, passing its output on as it comes:
/// `out` gets stdout, `err` stderr. Returns its exit status and server keys to pin.
/// Runs a command on its own channel: `input` is its stdin, closed after it (none: closed at once).
pub async fn run_command(req: &ConnectRequest, command: &str, input: &[u8], mut out: impl FnMut(&[u8]), mut err: impl FnMut(&[u8])) -> Result<(Option<u32>, NewKeys)> {
    let (session, new_keys) = session(req).await?;
    let channel = match session.0.handle.channel_open_session().await {
        Ok(c) => c,
        // A kept connection the server dropped in the meantime: connect again.
        Err(_) if new_keys.is_empty() => {
            forget_pooled(req);
            let (session, _) = self::session(req).await?;
            session.0.handle.channel_open_session().await.map_err(connect_error)?
        }
        Err(e) => return Err(connect_error(e)),
    };
    let mut channel = channel;
    channel.exec(true, command).await.map_err(connect_error)?;
    if !input.is_empty() {
        channel.data(input).await.map_err(connect_error)?;
    }
    channel.eof().await.map_err(connect_error)?;
    let mut status = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => out(&data),
            ChannelMsg::ExtendedData { data, ext: 1 } => err(&data),
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    Ok((status, new_keys))
}

/// Is a connection kept for this target and login (for tests)?
#[doc(hidden)]
pub fn pooled_count_for(req: &ConnectRequest) -> usize {
    POOL.lock().unwrap_or_else(|e| e.into_inner()).keys().filter(|k| **k == pool_key(req)).count()
}

/// Opens a terminal: over a connection of its own, unless the person confirmed one that is open.
pub async fn connect(req: ConnectRequest, cols: u32, rows: u32) -> Result<Connected> {
    if let Some((session, new_keys)) = pooled(&req).filter(|(s, _)| s.0.confirmed) {
        // The server may allow no more terminals on it, or have dropped it: then a login again.
        if let Ok(c) = shell(&req, session, new_keys, cols, rows).await {
            return Ok(c);
        }
        forget_pooled(&req);
    }
    let (session, new_keys) = open(&req).await?;
    if session.0.confirmed {
        keep(&req, &session, &new_keys, || Kept::InUse(Arc::downgrade(&session.0)));
    }
    shell(&req, session, new_keys, cols, rows).await
}

async fn shell(req: &ConnectRequest, session: Session, new_keys: NewKeys, cols: u32, rows: u32) -> Result<Connected> {
    let handle = &session.0.handle;
    let os = crate::os::Probe { handle: Arc::downgrade(handle), server: session.0.server.clone(), endpoint: endpoint(&req.host) };
    let channel = handle.channel_open_session().await.map_err(connect_error)?;
    channel.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[]).await.map_err(connect_error)?;
    if req.host.forward_agent {
        channel.agent_forward(false).await.map_err(connect_error)?;
    }
    channel.request_shell(false).await.map_err(connect_error)?;

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut channel = channel;
        let mut exit_status = None;
        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(Command::Input(bytes)) => { if channel.data(&bytes[..]).await.is_err() { break; } }
                    Some(Command::Resize(c, r)) => { let _ = channel.window_change(c, r, 0, 0).await; }
                    Some(Command::Check(wait, reply)) => {
                        let alive = matches!(tokio::time::timeout(wait, session.0.handle.send_ping()).await, Ok(Ok(())));
                        let _ = reply.send(alive);
                        if !alive { break; }
                    }
                    Some(Command::Close) | None => { let _ = channel.close().await; break; }
                },
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { data }) => { let _ = ev_tx.send(SessionEvent::Data(data.to_vec())); }
                    Some(ChannelMsg::ExtendedData { data, .. }) => { let _ = ev_tx.send(SessionEvent::Data(data.to_vec())); }
                    Some(ChannelMsg::ExitStatus { exit_status: s }) => exit_status = Some(s),
                    // Not at Eof: OpenSSH sends the exit status after it.
                    Some(ChannelMsg::Close) | None => break,
                    Some(_) => {}
                },
            }
        }
        let _ = ev_tx.send(SessionEvent::Closed { exit_status });
        // The last on its connection says goodbye; others on it go on.
        if Arc::strong_count(&session.0) == 1 {
            let _ = session.0.handle.disconnect(Disconnect::ByApplication, "", "en").await;
        }
    });

    let pinned_fingerprint = new_keys.iter().find(|k| k.endpoint == endpoint(&req.host)).map(|k| k.fingerprint.clone());
    Ok(Connected { handle: SessionHandle { tx: cmd_tx }, events: ev_rx, new_keys, pinned_fingerprint, os })
}

/// Logs in; returns the private key it used, if any (for a forwarded agent), and whether the
/// person took part.
async fn authenticate(session: &mut client::Handle<Client>, req: &ConnectRequest, banners: &mut mpsc::UnboundedReceiver<String>) -> Result<(Option<Arc<PrivateKey>>, bool)> {
    let host = &req.host;
    let mut rest = Rest { session, host, banners, person: false };
    match &host.auth {
        Auth::Password => {
            let Some(password) = req.secret.clone().or_else(|| host.password.clone()) else {
                return Err(Error::NeedSecret { secret: SecretKind::Password, prompt: format!("{}@{}'s password: ", host.user, host.address) });
            };
            let res = rest.session.authenticate_password(&host.user, password.clone()).await.map_err(connect_error)?;
            match First::from(res) {
                First::In => {}
                First::More(methods) => rest.finish(methods).await?,
                // Through PAM (with a code after it, or not) the password is an answer to a question.
                First::Refused(methods) if methods.contains(&MethodKind::KeyboardInteractive) => rest.with_password(&password).await?,
                First::Refused(_) => return Err(Error::AuthFailed { secret: Some(SecretKind::Password) }),
            }
        }
        Auth::Key { .. } => {
            let entry = req.key.as_ref().ok_or_else(|| Error::NotFound { what: "key".into() })?;
            let key = match keys::unlock(entry, req.secret.as_deref()) {
                Ok(k) => k,
                Err(Error::PassphraseRequired) => {
                    return Err(Error::NeedSecret { secret: SecretKind::Passphrase, prompt: format!("Enter passphrase for key '{}': ", entry.name) });
                }
                Err(Error::WrongPassphrase) => return Err(Error::AuthFailed { secret: Some(SecretKind::Passphrase) }),
                Err(e) => return Err(e),
            };
            let key = Arc::new(key);
            let hash = rest.session.best_supported_rsa_hash().await.map_err(connect_error)?.flatten();
            // A key's certificate first, while it is valid: a server that trusts its CA may not
            // take the key alone. Then the key, as without one.
            let (cert, run_out) = match keys::certificate(entry) {
                Some(c) if keys::cert_usable(&c, now_ms()) => (Some(c), None),
                c => (None, c.map(|c| not_valid(&c, &entry.name))),
            };
            if let Some(cert) = cert {
                let res = rest.session.authenticate_certificate_with(&host.user, cert, hash, &mut KeySigner(key.clone())).await.map_err(connect_error)?;
                match First::from(res) {
                    First::In => return Ok((Some(key), false)),
                    First::More(methods) => {
                        rest.finish(methods).await?;
                        return Ok((Some(key), rest.person));
                    }
                    First::Refused(_) => {}
                }
            }
            let res = rest.session.authenticate_publickey(&host.user, PrivateKeyWithHashAlg::new(key.clone(), hash)).await.map_err(connect_error)?;
            match First::from(res) {
                First::In => {}
                First::More(methods) => rest.finish(methods).await?,
                First::Refused(_) => return Err(run_out.unwrap_or(Error::AuthFailed { secret: None })),
            }
            return Ok((Some(key), rest.person));
        }
        Auth::Agent => {
            if let Some(methods) = authenticate_with_agent(rest.session, host, req.only_key.as_deref()).await? {
                rest.finish(methods).await?;
            }
        }
    }
    Ok((None, rest.person))
}

/// Logs in with a key of the agent; what the server wants after it, if anything.
async fn authenticate_with_agent(session: &mut client::Handle<Client>, host: &Host, only: Option<&str>) -> Result<Option<MethodSet>> {
    let mut agent = agent::system().await?;
    authenticate_with(session, host, only, &mut agent).await
}

/// The agent's keys in the order they are tried: those the host has first, in its order, each with
/// its certificate before it (a server that trusts their CA may not take the key alone). Then the
/// rest, all certificates first. With `only`, nothing but that key.
fn in_order(all: Vec<AgentIdentity>, first: &[AgentKey], only: Option<&str>) -> Vec<(SystemKey, AgentIdentity)> {
    let mut all: Vec<_> = all.into_iter().map(|id| (agent::describe(&id), id)).filter(|(k, _)| only.is_none_or(|f| k.fingerprint == f)).collect();
    all.sort_by_key(|(k, id)| (first.iter().position(|f| f.fingerprint == k.fingerprint).unwrap_or(first.len()), !matches!(id, AgentIdentity::Certificate { .. })));
    all
}

async fn authenticate_with(session: &mut client::Handle<Client>, host: &Host, only: Option<&str>, agent: &mut agent::SystemAgent) -> Result<Option<MethodSet>> {
    let identities = agent::identities(agent).await?;
    let hash = session.best_supported_rsa_hash().await.map_err(connect_error)?.flatten();
    let now = now_ms();
    // A key may be listed and still not sign: its security key isn't plugged in, or the person
    // declined. The next one is tried, and the first of them is the error when none logs in.
    let mut unsigned = None;
    let mut run_out = None;
    for (key, id) in in_order(identities, &host.agent_keys, only) {
        let mut signer = AgentSigner { agent: &mut *agent, host, key: &key };
        let res = match id {
            AgentIdentity::Certificate { certificate, .. } if !keys::cert_usable(&certificate, now) => {
                run_out.get_or_insert(not_valid(&certificate, &key.name));
                continue;
            }
            AgentIdentity::Certificate { certificate, .. } => session.authenticate_certificate_with(&host.user, certificate, hash, &mut signer).await,
            AgentIdentity::PublicKey { key, .. } => session.authenticate_publickey_with(&host.user, key, hash, &mut signer).await,
        };
        match res {
            Err(russh::AgentAuthError::Key(russh::keys::Error::AgentFailure)) => {
                unsigned.get_or_insert(Error::AgentRefused { key: key.name, security: key.security });
            }
            res => match First::from(res.map_err(connect_error)?) {
                First::In => return Ok(None),
                First::More(methods) => return Ok(Some(methods)),
                First::Refused(_) => {}
            },
        }
    }
    Err(unsigned.or(run_out).unwrap_or(Error::AuthFailed { secret: None }))
}

/// What to say when a login fails without this certificate: who it is for, as its CA wrote it.
fn not_valid(cert: &russh::keys::Certificate, key: &str) -> Error {
    let name = login::shown(cert.key_id());
    Error::CertificateNotValid { name: if name.is_empty() { key.to_string() } else { name.chars().take(200).collect() } }
}

/// The agent, telling the person when it waits for them to sign with `key`.
struct AgentSigner<'a> {
    agent: &'a mut agent::SystemAgent,
    host: &'a Host,
    key: &'a SystemKey,
}

impl russh::Signer for AgentSigner<'_> {
    type Error = russh::AgentAuthError;

    async fn auth_sign(&mut self, id: &AgentIdentity, hash_alg: Option<HashAlg>, to_sign: Vec<u8>) -> std::result::Result<Vec<u8>, Self::Error> {
        let key = StepKey { name: self.key.name.clone(), security: self.key.security };
        login::while_agent_signs(self.host, key, self.agent.auth_sign(id, hash_alg, to_sign)).await
    }
}

/// Signs a login with a key of the vault, for logins that send something else than the key
/// itself (its certificate).
struct KeySigner(Arc<PrivateKey>);

impl russh::Signer for KeySigner {
    type Error = russh::AgentAuthError;

    async fn auth_sign(&mut self, _: &AgentIdentity, hash_alg: Option<HashAlg>, mut to_sign: Vec<u8>) -> std::result::Result<Vec<u8>, Self::Error> {
        use russh::keys::ssh_encoding::Encode;
        let sig = agent::sign(&self.0, hash_alg, &to_sign).ok_or(russh::keys::Error::KeyIsCorrupt)?;
        sig.encode_vec().map_err(russh::keys::Error::from)?.encode(&mut to_sign).map_err(russh::keys::Error::from)?;
        Ok(to_sign)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::Certificate;
    use russh::keys::agent::client::AgentClient;
    use russh::keys::ssh_key::certificate::CertType;
    use russh::server;

    /// A server that trusts user certificates of one CA (as `TrustedUserCAKeys`) and no key alone.
    #[derive(Clone)]
    struct CaServer {
        ca: russh::keys::ssh_key::Fingerprint,
        /// What was tried: "cert <key id>" or "key".
        tried: Arc<Mutex<Vec<String>>>,
    }

    impl server::Handler for CaServer {
        type Error = russh::Error;

        async fn auth_publickey(&mut self, _: &str, _: server::VerifiedPublicKey<'_>) -> std::result::Result<server::Auth, Self::Error> {
            self.tried.lock().unwrap().push("key".into());
            Ok(server::Auth::reject())
        }

        async fn auth_openssh_certificate(&mut self, user: &str, cert: &Certificate) -> std::result::Result<server::Auth, Self::Error> {
            self.tried.lock().unwrap().push(format!("cert {}", cert.key_id()));
            let ok = cert.validate([&self.ca]).is_ok() && cert.cert_type() == CertType::User && cert.valid_principals().iter().any(|p| p == user);
            Ok(if ok { server::Auth::Accept } else { server::Auth::reject() })
        }
    }

    const DAY: u64 = 24 * 60 * 60;

    fn now_s() -> u64 {
        (now_ms() / 1000) as u64
    }

    /// A login to a `CaServer` of `ca`, before authenticating.
    async fn session_to(ca: &PrivateKey) -> (client::Handle<Client>, Arc<Mutex<Vec<String>>>) {
        let tried = Arc::new(Mutex::new(Vec::new()));
        let srv = CaServer { ca: ca.public_key().fingerprint(HashAlg::Sha256), tried: tried.clone() };
        (session_with(srv).await, tried)
    }

    async fn session_with<H: server::Handler + Send + 'static>(srv: H) -> client::Handle<Client> {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let config = Arc::new(server::Config {
            keys: vec![PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap()],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            ..Default::default()
        });
        tokio::spawn(async move {
            if let Ok(running) = server::run_stream(config, theirs, srv).await {
                let _ = running.await;
            }
        });
        let handler = Client { pinned: None, server: Default::default(), trust_fingerprint: Some(ACCEPT_NEW.into()), seen: Default::default(), forwards: Default::default(), agent: None, banners: mpsc::unbounded_channel().0 };
        client::connect_stream(Arc::new(client::Config::default()), ours, handler).await.unwrap()
    }

    /// A server that takes any key, once it has signed.
    struct KeyServer;

    impl server::Handler for KeyServer {
        type Error = russh::Error;

        async fn auth_publickey(&mut self, _: &str, _: server::VerifiedPublicKey<'_>) -> std::result::Result<server::Auth, Self::Error> {
            Ok(server::Auth::Accept)
        }
    }

    /// An agent that lists `absent`, then `held`, and signs only with `held`: the other one is on
    /// a security key that isn't plugged in.
    fn agent_missing(absent: &PrivateKey, held: Option<&PrivateKey>) -> agent::SystemAgent {
        use russh::keys::ssh_encoding::Encode;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (ours, mut theirs) = tokio::io::duplex(1 << 16);
        let held = held.cloned();
        let listed: Vec<Vec<u8>> = std::iter::once(absent).chain(held.as_ref()).map(|k| k.public_key().to_bytes().unwrap()).collect();
        tokio::spawn(async move {
            while let Ok(len) = theirs.read_u32().await {
                let mut frame = vec![0u8; len as usize];
                theirs.read_exact(&mut frame).await.unwrap();
                let mut out = Vec::new();
                if frame[0] == 11 {
                    out.push(12);
                    out.extend((listed.len() as u32).to_be_bytes());
                    for blob in &listed {
                        blob.encode(&mut out).unwrap();
                        "k".encode(&mut out).unwrap();
                    }
                } else {
                    let string = |at: usize| {
                        let len = u32::from_be_bytes(frame[at..at + 4].try_into().unwrap()) as usize;
                        &frame[at + 4..at + 4 + len]
                    };
                    let blob = string(1);
                    let data = string(5 + blob.len());
                    match held.as_ref().filter(|k| k.public_key().to_bytes().unwrap() == blob) {
                        Some(key) => {
                            out.push(14);
                            agent::sign(key, None, data).unwrap().encode_vec().unwrap().encode(&mut out).unwrap();
                        }
                        None => out.push(5),
                    }
                }
                theirs.write_u32(out.len() as u32).await.unwrap();
                theirs.write_all(&out).await.unwrap();
            }
        });
        AgentClient::connect(ours).dynamic()
    }

    /// The host these log in to.
    fn someone() -> Host {
        serde_json::from_value(serde_json::json!({ "id": "h", "group": "", "label": "web", "address": "x", "port": 22, "user": "u", "auth": { "type": "agent" } })).unwrap()
    }

    #[test]
    fn the_agents_keys_go_in_the_hosts_order() {
        let keys: Vec<PublicKey> = (0..3).map(|_| user_key().1.public_key().clone()).collect();
        let fp = |i: usize| keys[i].fingerprint(HashAlg::Sha256).to_string();
        let all = || keys.iter().enumerate().map(|(i, k)| AgentIdentity::PublicKey { key: k.clone(), comment: if i == 1 { String::new() } else { format!("k{i}\u{202e}") } }).collect::<Vec<_>>();
        let first = |l: &[usize]| l.iter().map(|&i| AgentKey { fingerprint: fp(i), name: String::new() }).collect::<Vec<_>>();
        let names = |first: &[AgentKey], only: Option<&str>| in_order(all(), first, only).into_iter().map(|(k, _)| k.name).collect::<Vec<_>>();
        assert_eq!(names(&[], None), ["k0", &fp(1), "k2"], "a key without a name is called by its fingerprint");
        assert_eq!(names(&first(&[2, 1]), None), ["k2", &fp(1), "k0"]);
        // One the agent doesn't have now (it is on the other YubiKey) takes no place.
        let gone = AgentKey { fingerprint: "SHA256:gone".into(), name: "backup".into() };
        assert_eq!(names(&[gone, first(&[2]).remove(0)], None), ["k2", "k0", &fp(1)]);
        assert_eq!(names(&first(&[2]), Some(&fp(0))), ["k0"]);
        assert!(names(&[], Some("SHA256:gone")).is_empty());
    }

    #[tokio::test]
    async fn an_agents_key_that_cant_sign_leaves_the_next_one_to_log_in() {
        let ((_, absent), (_, held)) = (user_key(), user_key());
        let mut session = session_with(KeyServer).await;
        assert!(authenticate_with(&mut session, &someone(), None, &mut agent_missing(&absent, Some(&held))).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_agent_that_signs_with_no_key_is_the_error() {
        let (_, absent) = user_key();
        let mut session = session_with(KeyServer).await;
        let res = authenticate_with(&mut session, &someone(), None, &mut agent_missing(&absent, None)).await;
        assert!(matches!(&res, Err(Error::AgentRefused { security: false, .. })), "says which key, not as if the server had refused it: {:?}", res.err());
    }

    /// An agent holding `key` and, when given, its certificate (as a forwarded one does).
    fn agent_with(key: &PrivateKey, cert: Option<&str>) -> agent::SystemAgent {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let held = agent::Forwarded { own: Some((Arc::new(key.clone()), "k".into())), own_cert: cert.map(|c| Certificate::from_openssh(c).unwrap()) };
        tokio::spawn(agent::serve(theirs, held));
        AgentClient::connect(ours).dynamic()
    }

    fn user_key() -> (crate::model::KeyEntry, PrivateKey) {
        let entry = keys::generate("k", crate::model::KeyAlgorithm::Ed25519, None, false).unwrap();
        let key = keys::unlock(&entry, None).unwrap();
        (entry, key)
    }

    #[tokio::test]
    async fn an_agents_certificate_logs_in_before_its_key() {
        let ca = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        let (entry, key) = user_key();
        let cert = keys::test_certificate(&entry.public_key, &ca, &["u"], now_s() - DAY, now_s() + DAY, CertType::User);
        let (mut session, tried) = session_to(&ca).await;
        authenticate_with(&mut session, &someone(), None, &mut agent_with(&key, Some(&cert))).await.unwrap();
        assert_eq!(*tried.lock().unwrap(), ["cert alice@ci"]);
    }

    #[tokio::test]
    async fn an_expired_certificate_in_the_agent_is_not_offered() {
        let ca = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        let (entry, key) = user_key();
        let cert = keys::test_certificate(&entry.public_key, &ca, &["u"], now_s() - 2 * DAY, now_s() - DAY, CertType::User);
        let (mut session, tried) = session_to(&ca).await;
        assert!(matches!(authenticate_with(&mut session, &someone(), None, &mut agent_with(&key, Some(&cert))).await, Err(Error::CertificateNotValid { name }) if name == "alice@ci"));
        assert_eq!(*tried.lock().unwrap(), ["key"], "only the key, which this server doesn't take alone");
    }

    #[tokio::test]
    async fn an_rsa_keys_certificate_signs_with_sha2() {
        let ca = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        let pair = russh::keys::ssh_key::private::RsaKeypair::random(&mut rand::rng(), 2048).unwrap();
        let key = PrivateKey::new(pair.into(), "rsa").unwrap();
        let cert = keys::test_certificate(&key.public_key().to_openssh().unwrap(), &ca, &["u"], 0, u64::MAX, CertType::User);
        let (mut session, tried) = session_to(&ca).await;
        let hash = session.best_supported_rsa_hash().await.unwrap().flatten();
        assert!(hash.is_some(), "the server takes rsa-sha2");
        let res = session.authenticate_certificate_with("u", Certificate::from_openssh(&cert).unwrap(), hash, &mut KeySigner(Arc::new(key))).await.unwrap();
        assert!(res.success());
        assert_eq!(*tried.lock().unwrap(), ["cert alice@ci"]);
    }

    #[tokio::test]
    async fn a_vault_keys_certificate_logs_in_and_falls_back_to_the_key() {
        let ca = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        let (entry, _) = user_key();
        let cert = keys::test_certificate(&entry.public_key, &ca, &["u"], 0, u64::MAX, CertType::User);
        let entry = keys::with_certificate(entry, Some(&cert)).unwrap();
        let host = Host {
            id: "h".into(), group: String::new(), label: "h".into(), address: "x".into(), port: 22, user: "u".into(), auth: Auth::Key { key_id: entry.id.clone() },
            tags: vec![], last_connected: None, password: None, proxy: None, proxy_password: None, proxy_id: None, forward_agent: false, old_algorithms: false, agent_keys: vec![], order: None,
        };
        let req = ConnectRequest { host, key: Some(entry), secret: None, known: None, trust_fingerprint: None, only_key: None, route: Route::Direct };
        let (mut session, tried) = session_to(&ca).await;
        assert!(authenticate(&mut session, &req, &mut mpsc::unbounded_channel().1).await.unwrap().0.is_some());
        assert_eq!(*tried.lock().unwrap(), ["cert alice@ci"]);

        // For a user it doesn't name the server refuses it, and the key alone is tried next.
        let mut other = req.clone();
        other.host.user = "root".into();
        let (mut session, tried) = session_to(&ca).await;
        assert!(matches!(authenticate(&mut session, &other, &mut mpsc::unbounded_channel().1).await, Err(Error::AuthFailed { secret: None })));
        assert_eq!(*tried.lock().unwrap(), ["cert alice@ci", "key"]);
    }
}
