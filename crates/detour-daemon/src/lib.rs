//! The Detour core as a process of its own (`detour daemon`).
//!
//! It holds the unlocked vault, terminal sessions, tunnels, file browsers and
//! the background sync, and serves them over a local socket (see `detour-ipc`)
//! to the desktop app, the command line and agents. Closing a client doesn't
//! stop anything; the core ends on `quit`, or by itself once it is locked and idle.

mod agents;
mod background;
mod clock;
mod plain;
mod rpc;
pub mod sessions;
mod steps;
mod trust;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use detour_core::sftp::Files;
use detour_core::store::Store;
use detour_core::tunnel::Tunnels;
use detour_ipc::{Frame, Message, read_frame, write_frame};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, mpsc};

use sessions::Sessions;

/// Settings of the core itself, kept next to the vault (nothing secret).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Lock after this many minutes without anyone using Detour, and when the computer sleeps
    /// or its session locks; 0 never.
    #[serde(default = "default_auto_lock")]
    pub auto_lock_minutes: u32,
}

/// As the window's own default: a core the window never set up (only the command line and
/// agents use it) locks too.
fn default_auto_lock() -> u32 {
    15
}

impl Default for Settings {
    fn default() -> Self {
        Self { auto_lock_minutes: default_auto_lock() }
    }
}

/// What kind of program is on the other end of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientKind {
    #[default]
    Desktop,
    Cli,
    Mcp,
}

struct Conn {
    kind: ClientKind,
    /// May do what the person can (see `trust`).
    trusted: bool,
    peer: trust::Peer,
    out: mpsc::UnboundedSender<Frame>,
    /// Shows the person what a server asks during a login (see `steps`).
    asks: bool,
}

/// Who the core trusts without asking.
#[derive(Debug, Clone)]
pub enum Trust {
    /// The window when it is this program (`detour-desktop`), terminals once allowed.
    App(Option<PathBuf>),
    /// Every client: only for tests in this process.
    #[doc(hidden)]
    Everyone,
}

pub struct Core {
    pub(crate) data_dir: PathBuf,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) sessions: Sessions,
    pub(crate) tunnels: Tunnels,
    pub(crate) files: Files,
    pub(crate) settings: Mutex<Settings>,
    trust: Trust,
    pub(crate) grants: trust::Grants,
    pub(crate) agents: agents::Agents,
    pub(crate) steps: steps::Steps,
    /// Terminals waiting for "Allow" in the window.
    pub(crate) asking: Mutex<HashMap<u64, tokio::sync::oneshot::Sender<bool>>>,
    /// When terminals asked lately, to keep how often they may within bounds.
    pub(crate) asked: Mutex<Vec<Instant>>,
    conns: Mutex<HashMap<u64, Conn>>,
    next_conn: AtomicU64,
    /// When the person last did something, as time since boot with sleep counted (for auto-lock
    /// and for ending when idle).
    last_activity: Mutex<std::time::Duration>,
    quit: Notify,
    /// Why it quits, for the log.
    quit_reason: Mutex<String>,
    /// The MCP bundle an agent's server last came from (`hello`), for the window to say when it needs updating.
    pub(crate) mcp_bundle: Mutex<Option<Value>>,
}

impl Core {
    fn new(data_dir: PathBuf, trust: Trust) -> Arc<Self> {
        let settings = std::fs::read(data_dir.join("core.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let core = Arc::new(Self {
            store: Arc::new(Mutex::new(Store::open(&data_dir))),
            data_dir,
            sessions: Sessions::default(),
            tunnels: Tunnels::new(),
            files: Files::new(),
            settings: Mutex::new(settings),
            trust,
            grants: trust::Grants::default(),
            agents: agents::Agents::default(),
            steps: steps::Steps::default(),
            asking: Mutex::new(HashMap::new()),
            asked: Mutex::new(Vec::new()),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
            last_activity: Mutex::new(clock::since_boot()),
            quit: Notify::new(),
            quit_reason: Mutex::new(String::new()),
            mcp_bundle: Mutex::new(None),
        });
        // How far a long download from a drive is (a team opened from a folder), for its progress bar.
        let weak = Arc::downgrade(&core);
        detour_core::drive::mirror::on_progress(move |done, total| {
            if let Some(c) = weak.upgrade() {
                c.emit("drive.progress", serde_json::json!({ "done": done, "total": total }));
            }
        });
        core
    }

    /// Tells every trusted client that something changed. `by` is the connection that did it (0: the core itself).
    pub(crate) fn emit(&self, name: &str, data: Value) {
        let frame = Frame::Msg(Message::Event { name: name.into(), data });
        self.conns.lock().unwrap().retain(|_, c| !c.trusted || c.out.send(frame.clone()).is_ok());
    }

    pub(crate) fn asks(&self, conn: u64) -> bool {
        self.conns.lock().unwrap().get(&conn).is_some_and(|c| c.asks)
    }

    /// The window that shows what a server asks an agent's login.
    pub(crate) fn asking_window(&self) -> Option<steps::Client> {
        self.conns.lock().unwrap().iter().find(|(_, c)| c.kind == ClientKind::Desktop && c.trusted && c.asks).map(|(id, c)| (*id, c.out.clone()))
    }

    pub(crate) fn is_trusted(&self, conn: u64) -> bool {
        matches!(self.trust, Trust::Everyone) || self.conns.lock().unwrap().get(&conn).is_some_and(|c| c.trusted)
    }

    /// A connection proved it is the person (master password, "Allow"): it and its terminal are trusted.
    pub(crate) fn trust_conn(&self, conn: u64) {
        if let Some(c) = self.conns.lock().unwrap().get_mut(&conn) {
            c.trusted = true;
            // Only the command line is in a terminal: the window's parent is not one to trust.
            if c.kind == ClientKind::Cli
                && let Some(t) = &c.peer.terminal
            {
                self.grants.grant(t);
            }
        }
    }

    pub(crate) fn terminal_of(&self, conn: u64) -> Option<trust::Terminal> {
        self.conns.lock().unwrap().get(&conn).and_then(|c| c.peer.terminal.clone())
    }

    /// Is a trusted window open to ask in?
    pub(crate) fn has_window(&self) -> bool {
        self.conns.lock().unwrap().values().any(|c| c.kind == ClientKind::Desktop && c.trusted)
    }

    pub(crate) fn touch(&self) {
        *self.last_activity.lock().unwrap() = clock::since_boot();
    }

    pub(crate) fn idle_for(&self) -> std::time::Duration {
        clock::since_boot().saturating_sub(*self.last_activity.lock().unwrap())
    }

    /// Ends the core: what it holds closes and it exits.
    pub(crate) fn quit(&self, reason: &str) {
        *self.quit_reason.lock().unwrap() = reason.chars().take(200).collect();
        self.quit.notify_one();
    }

    /// What kind of program a connection is, as the log names it.
    pub(crate) fn client_name(&self, conn: u64) -> &'static str {
        match self.conns.lock().unwrap().get(&conn).map(|c| c.kind) {
            Some(ClientKind::Desktop) => "the window",
            Some(ClientKind::Cli) => "the command line",
            Some(ClientKind::Mcp) => "an agent's MCP server",
            None => "a client",
        }
    }

    pub(crate) fn has_clients(&self) -> bool {
        !self.conns.lock().unwrap().is_empty()
    }

    /// Whether a client other than `conn` is connected.
    pub(crate) fn has_other_clients(&self, conn: u64) -> bool {
        self.conns.lock().unwrap().keys().any(|&id| id != conn)
    }

    pub(crate) fn save_settings(&self) -> std::io::Result<()> {
        let s = self.settings.lock().unwrap().clone();
        std::fs::write(self.data_dir.join("core.json"), serde_json::to_vec_pretty(&s)?)
    }

    /// Locks the vault: tunnels and file browsers close; terminals stay, as they did in the app.
    pub(crate) fn lock(&self) {
        self.tunnels.stop_all();
        self.files.close_all();
        if let Ok(mut s) = self.store.lock()
            && s.is_unlocked()
        {
            s.lock();
            drop(s);
            self.emit("locked", Value::Null);
        }
        // Terminals are asked again after a lock; the window is still the app.
        self.grants.clear();
        for c in self.conns.lock().unwrap().values_mut().filter(|c| c.kind != ClientKind::Desktop) {
            c.trusted = false;
        }
    }
}

/// The calling connection, as a method sees it.
pub(crate) struct Ctx {
    pub id: u64,
    pub out: mpsc::UnboundedSender<Frame>,
}

/// Runs the core of a vault folder until it is told to quit or ends by itself.
/// Fails at once when another core already serves this folder.
/// `app` is the window's program, which is trusted when it connects.
pub async fn run(data_dir: &Path, app: Option<PathBuf>) -> std::io::Result<()> {
    serve(data_dir, Trust::App(app), false).await
}

/// The core as the command line or an agent's MCP server starts it. On a computer with a
/// desktop the app comes up in the tray (its window hidden): what the core holds shows
/// there, and an agent's or a terminal's request reaches the person.
pub async fn run_with_tray(data_dir: &Path, app: Option<PathBuf>) -> std::io::Result<()> {
    serve(data_dir, Trust::App(app), true).await
}

#[doc(hidden)]
pub async fn serve_with(data_dir: &Path, trust: Trust) -> std::io::Result<()> {
    serve(data_dir, trust, false).await
}

/// Whether a window can show here: not over SSH, and on Linux with a display.
fn desktop_session() -> bool {
    let var = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if var("DETOUR_NO_TRAY") || var("SSH_CONNECTION") || var("SSH_TTY") {
        return false;
    }
    cfg!(any(windows, target_os = "macos")) || var("DISPLAY") || var("WAYLAND_DISPLAY")
}

/// Starts the app in the tray unless a window joins by itself first.
fn tray_app(core: Arc<Core>, app: PathBuf) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if core.has_window() {
            return;
        }
        // A vault folder of its own (a test vault, a portable copy) goes with it.
        let dir = core.data_dir.clone();
        let envs: Vec<(&str, &std::ffi::OsStr)> = if dir != detour_core::store::Store::default_dir() { vec![("DETOUR_DATA_DIR", dir.as_os_str())] } else { vec![] };
        let _ = detour_ipc::start_process_with(&app, &["--tray".into()], &envs);
    });
}

async fn serve(data_dir: &Path, trust: Trust, tray: bool) -> std::io::Result<()> {
    let listener = detour_ipc::listen(&detour_ipc::socket_name(data_dir)).await?;
    let os = match (sysinfo::System::long_os_version(), sysinfo::System::kernel_version()) {
        (Ok(name), Ok(build)) => format!("{name}, build {build}"),
        (Ok(name), _) => name,
        _ => std::env::consts::OS.to_string(),
    };
    // The window it trusts is the one the starter named only where Detour is installed.
    let trust = match trust {
        Trust::App(named) => Trust::App(trust::window_program(named)),
        Trust::Everyone => Trust::Everyone,
    };
    let app = match &trust {
        Trust::App(app) => app.clone(),
        Trust::Everyone => None,
    };
    // Which window it trusts: with none, a window that finds it holding nothing starts its own.
    let window = app.as_ref().map_or("no window".to_string(), |a| format!("window {}", a.display()));
    detour_core::logfile::start(data_dir, "core", &format!("Detour core {} started ({os}, {}), {window}", detour_core::VERSION, std::env::consts::ARCH));
    let core = Core::new(data_dir.to_path_buf(), trust);
    background::spawn(core.clone());
    if let Some(app) = app.filter(|a| tray && a.is_file() && desktop_session()) {
        tray_app(core.clone(), app);
    }
    loop {
        tokio::select! {
            conn = listener.accept() => {
                let Ok(conn) = conn else { continue };
                tokio::spawn(serve_conn(core.clone(), conn));
            }
            _ = core.quit.notified() => break,
        }
    }
    detour_core::logfile::stop(&core.quit_reason.lock().unwrap());
    core.tunnels.stop_all();
    core.files.close_all();
    for s in core.sessions.list() {
        if let Some(s) = core.sessions.get(&s.id) {
            let _ = s.record_stop();
            s.close();
        }
    }
    Ok(())
}

/// The core inside an app's own process (the iOS app, where nothing runs beside the app):
/// no socket, and the app is its one client, trusted as the window is. What the core sends
/// the app (events, terminal output, a session's end) goes to `deliver`.
pub struct Embedded {
    core: Arc<Core>,
    id: u64,
    out: mpsc::UnboundedSender<Frame>,
}

impl Embedded {
    /// Opens the core of a vault folder. Must run inside a Tokio runtime.
    pub fn start(data_dir: &Path, deliver: impl Fn(Frame) + Send + Sync + 'static) -> Self {
        detour_core::logfile::init(data_dir, "app");
        detour_core::logfile::info(&format!("Detour core {} started in the app ({} {})", detour_core::VERSION, std::env::consts::OS, std::env::consts::ARCH));
        let core = Core::new(data_dir.to_path_buf(), Trust::App(None));
        background::spawn(core.clone());
        let id = core.next_conn.fetch_add(1, Ordering::Relaxed);
        let (out, mut rx) = mpsc::unbounded_channel::<Frame>();
        core.conns.lock().unwrap().insert(id, Conn { kind: ClientKind::Desktop, trusted: true, peer: trust::Peer::default(), out: out.clone(), asks: true });
        tokio::spawn(async move {
            while let Some(frame) = rx.recv().await {
                deliver(frame);
            }
        });
        Self { core, id, out }
    }

    /// A call as a client makes it over the socket (`vault_unlock`, `session_open`, ...).
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, Value> {
        let ctx = Ctx { id: self.id, out: self.out.clone() };
        let r = rpc::call(&self.core, &ctx, method, params).await;
        if let Err(e) = &r {
            logged(method, e);
        }
        r
    }

    /// Ends the sessions, tunnels and file browsers (the app is going away).
    pub fn stop(&self) {
        self.core.tunnels.stop_all();
        self.core.files.close_all();
        for s in self.core.sessions.list() {
            if let Some(s) = self.core.sessions.get(&s.id) {
                s.close();
            }
        }
    }
}

/// A call that failed, by its method and error (never its arguments). What is asked of the
/// person on the way (a password, a key to trust, unlocking) and refusals that are how things
/// work (an agent without the access, an old token, a request already answered, a file
/// browser whose session closed) are not errors.
fn logged(method: &str, err: &Value) {
    if !worth_logging(method, err) {
        return;
    }
    detour_core::logfile::write("warn", &format!("{method}: {err}"));
}

fn worth_logging(method: &str, err: &Value) -> bool {
    const NORMAL: &[&str] = &["needSecret", "loginStep", "cancelled", "hostKeyUnknown", "locked", "notTrusted", "denied", "tokenInvalid", "agentScope", "notYourFiles"];
    let kind = err["kind"].as_str().unwrap_or("");
    let normal = NORMAL.contains(&kind)
        || method == "log_write"
        || (kind == "sftp" && err["message"] == "session closed")
        || (method == "agents_answer" && kind == "notFound")
        || (method == "trust_request" && kind == "timedOut");
    !normal
}

async fn serve_conn(core: Arc<Core>, stream: detour_ipc::Stream) {
    let pid = detour_ipc::peer_pid(&stream);
    let peer = tokio::task::spawn_blocking(move || trust::peer(pid)).await.unwrap_or_default();
    let stream = Arc::new(stream);
    let id = core.next_conn.fetch_add(1, Ordering::Relaxed);
    let (out, mut out_rx) = mpsc::unbounded_channel::<Frame>();
    core.conns.lock().unwrap().insert(id, Conn { kind: ClientKind::Desktop, trusted: false, peer, out: out.clone(), asks: false });

    let writer = stream.clone();
    let write_task = tokio::spawn(async move {
        let mut w = &*writer;
        while let Some(frame) = out_rx.recv().await {
            if write_frame(&mut w, &frame).await.is_err() {
                break;
            }
        }
    });

    let mut r = &*stream;
    while let Ok(frame) = read_frame(&mut r).await {
        let Frame::Msg(Message::Call { id: call, method, params }) = frame else { continue };
        // The first call says who is on the other end.
        if method == "hello" {
            let kind = params.get("client").and_then(|k| serde_json::from_value(k.clone()).ok()).unwrap_or_default();
            let app = match &core.trust {
                Trust::App(app) => app.clone(),
                Trust::Everyone => None,
            };
            if kind == ClientKind::Mcp
                && let Some(b) = params.get("bundle").filter(|b| b.is_object())
            {
                let launcher = b["launcher"].as_u64().unwrap_or(0);
                let stale = launcher < u64::from(detour_core::mcp_clients::MCPB_LAUNCHER);
                *core.mcp_bundle.lock().unwrap() = Some(serde_json::json!({ "version": b["version"], "launcher": launcher, "stale": stale }));
            }
            if let Some(c) = core.conns.lock().unwrap().get_mut(&id) {
                c.kind = kind;
                c.asks = params["asks"] == true;
                c.trusted = match kind {
                    ClientKind::Desktop => c.peer.exe.as_deref().is_some_and(|exe| trust::is_app(exe, app.as_deref())),
                    ClientKind::Cli => c.peer.terminal.as_ref().is_some_and(|t| core.grants.holds(t)),
                    ClientKind::Mcp => false,
                };
            }
        }
        let (core, out) = (core.clone(), out.clone());
        tokio::spawn(async move {
            let ctx = Ctx { id, out: out.clone() };
            let reply = match rpc::call(&core, &ctx, &method, params).await {
                Ok(ok) => Message::Reply { id: call, ok, err: None },
                Err(err) => {
                    logged(&method, &err);
                    Message::Reply { id: call, ok: Value::Null, err: Some(err) }
                }
            };
            let _ = out.send(Frame::Msg(reply));
        });
    }

    core.conns.lock().unwrap().remove(&id);
    core.sessions.drop_conn(id);
    core.steps.drop_conn(id);
    write_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A core with one connection of each kind the test needs, not over a socket.
    fn core_with(trusted: bool) -> (Arc<Core>, Ctx) {
        let dir = std::env::temp_dir().join(format!("detour-idle-{}", detour_core::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir, Trust::App(None));
        let (out, _rx) = mpsc::unbounded_channel();
        let id = core.next_conn.fetch_add(1, Ordering::Relaxed);
        core.conns.lock().unwrap().insert(id, Conn { kind: ClientKind::Cli, trusted, peer: trust::Peer::default(), out: out.clone(), asks: false });
        (core, Ctx { id, out })
    }

    /// The person was last seen when the computer started, however long ago that was.
    fn away_since_boot(core: &Core) {
        *core.last_activity.lock().unwrap() = std::time::Duration::ZERO;
    }

    fn still_away(core: &Core) -> bool {
        *core.last_activity.lock().unwrap() == std::time::Duration::ZERO
    }

    #[tokio::test]
    async fn only_what_the_person_does_keeps_the_vault_unlocked() {
        let (core, stranger) = core_with(false);
        away_since_boot(&core);
        // A client nobody trusts, and an agent with a made-up token, are no one using Detour.
        let _ = rpc::call(&core, &stranger, "vault_status", Value::Null).await;
        let _ = rpc::call(&core, &stranger, "vault_unlock", json!({ "masterPassword": "guess" })).await;
        let _ = rpc::call(&core, &stranger, "agent_whoami", json!({ "token": "made-up" })).await;
        assert!(still_away(&core));

        let (core, person) = core_with(true);
        away_since_boot(&core);
        // Reading what changed (a window refreshing) isn't use either; the window saying the person is at it is.
        let _ = rpc::call(&core, &person, "vault_status", Value::Null).await;
        assert!(still_away(&core));
        rpc::call(&core, &person, "activity", Value::Null).await.unwrap();
        assert!(!still_away(&core));
        assert!(core.idle_for() < std::time::Duration::from_secs(60));
    }

    #[test]
    fn a_core_locks_by_default() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.auto_lock_minutes, 15);
        assert_eq!(Settings::default().auto_lock_minutes, 15);
    }

    #[test]
    fn only_real_failures_go_into_the_log() {
        assert!(!worth_logging("agent_whoami", &json!({ "kind": "tokenInvalid" })));
        assert!(!worth_logging("agent_call", &json!({ "kind": "agentScope", "scope": "files:read" })));
        assert!(!worth_logging("agent_call", &json!({ "kind": "sftp", "message": "session closed" })));
        assert!(!worth_logging("agents_answer", &json!({ "kind": "notFound", "what": "request" })));
        assert!(!worth_logging("trust_request", &json!({ "kind": "timedOut" })));
        assert!(!worth_logging("session_open", &json!({ "kind": "needSecret" })));
        assert!(worth_logging("session_open", &json!({ "kind": "unreachable", "endpoint": "10.0.0.1:22" })));
        assert!(worth_logging("agent_call", &json!({ "kind": "sftp", "message": "permission denied" })));
        assert!(worth_logging("session_open", &json!({ "kind": "hostKeyChanged" })));
        assert!(worth_logging("vault_unlock", &json!({ "kind": "notFound", "what": "vault" })));
    }
}
