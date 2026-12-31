//! The core as a process serves: a real core on a temporary vault folder and
//! clients talking to it over its socket, as the app and the CLI will.

use std::sync::Arc;
use std::time::Duration;

use detour_ipc::{Client, StreamItem};
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use serde_json::{Value, json};
use tokio::net::TcpListener;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("detour-core-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Starts a core on its own folder and returns a way to connect to it.
async fn start(tag: &str) -> String {
    let dir = temp_dir(tag);
    let socket = detour_ipc::socket_name(&dir);
    tokio::spawn(async move { detour_daemon::serve_with(&dir, detour_daemon::Trust::Everyone).await.unwrap() });
    for _ in 0..100 {
        if Client::connect(&socket).await.is_ok() {
            return socket;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the core did not start");
}

async fn client(socket: &str) -> Client {
    let c = Client::connect(socket).await.unwrap();
    c.call("hello", json!({ "client": "desktop" })).await.unwrap();
    c
}

async fn ok(c: &Client, method: &str, params: Value) -> Value {
    c.call(method, params).await.unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn snippet(id: &str, command: &str) -> Value {
    json!({ "id": id, "name": id, "command": command })
}

fn update(snippets: Vec<Value>) -> Value {
    json!({ "hosts": [], "keys": [], "snippets": snippets, "tunnels": [] })
}

#[tokio::test]
async fn second_client_needs_no_password_and_edits_merge() {
    let socket = start("merge").await;
    let app = client(&socket).await;
    assert_eq!(ok(&app, "vault_status", json!({})).await["initialized"], false);
    ok(&app, "vault_create", json!({ "masterPassword": "master" })).await;

    // The command line comes later: the core is already unlocked.
    let cli = Client::connect(&socket).await.unwrap();
    let cli_id = ok(&cli, "hello", json!({ "client": "cli" })).await["connId"].clone();
    assert_eq!(ok(&cli, "vault_status", json!({})).await["unlocked"], true);
    let mut events = app.events();

    // Both start from the same vault.
    let base = update(vec![snippet("a", "ls")]);
    ok(&app, "vault_put", json!({ "update": base })).await;
    // The CLI adds a snippet...
    ok(&cli, "vault_put", json!({ "base": base, "update": update(vec![snippet("a", "ls"), snippet("b", "df")]) })).await;
    // ...and the app, not having seen it, edits another one.
    let view = ok(&app, "vault_put", json!({ "base": base, "update": update(vec![snippet("a", "ls -la")]) })).await;
    let got: Vec<(String, String)> = view["snippets"].as_array().unwrap().iter().map(|s| (s["id"].as_str().unwrap().into(), s["command"].as_str().unwrap().into())).collect();
    assert_eq!(got, [("a".into(), "ls -la".into()), ("b".into(), "df".into())]);

    // The app heard about the CLI's edit.
    let ev = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let e = events.recv().await.unwrap();
            if e.name == "data.changed" && e.data["by"] == cli_id {
                return e;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(ev.data["method"], "vault_put");

    // Wrong arguments and unknown methods are errors, not crashes.
    assert_eq!(cli.call("vault_unlock", json!({})).await.unwrap_err()["kind"], "badArguments");
    assert_eq!(cli.call("nope", json!({})).await.unwrap_err()["kind"], "unknownMethod");
}

#[derive(Clone)]
struct Sshd;

impl server::Server for Sshd {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for Sshd {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<server::Auth, Self::Error> {
        if user == "two-steps" && password == "pw" {
            let mut methods = russh::MethodSet::empty();
            methods.push(russh::MethodKind::KeyboardInteractive);
            return Ok(server::Auth::Reject { proceed_with_methods: Some(methods), partial_success: true });
        }
        Ok(if user == "u" && password == "pw" { server::Auth::Accept } else { server::Auth::reject() })
    }

    async fn auth_keyboard_interactive<'a>(&'a mut self, _: &str, _: &str, response: Option<server::Response<'a>>) -> Result<server::Auth, Self::Error> {
        Ok(match response.and_then(|mut r| r.next()) {
            None => server::Auth::Partial { name: "".into(), instructions: "".into(), prompts: vec![("Code: ".into(), true)].into() },
            Some(code) if &code[..] == b"123456" => server::Auth::Accept,
            Some(_) => server::Auth::reject(),
        })
    }

    async fn channel_open_session(&mut self, _: Channel<Msg>, reply: server::ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.data(channel, b"ready$ ".to_vec())?;
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        if data == b"exit\r" {
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
            return Ok(());
        }
        session.data(channel, [b"echo:".as_slice(), data].concat())?;
        Ok(())
    }
}

async fn sshd() -> u16 {
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = Sshd.run_on_socket(config, &listener).await;
    });
    port
}

/// Reads a stream until its text contains `needle`; returns all of it.
async fn read_until(rx: &mut tokio::sync::mpsc::UnboundedReceiver<StreamItem>, needle: &str) -> String {
    let mut text = String::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !text.contains(needle) {
            match rx.recv().await {
                Some(StreamItem::Data(d)) => text.push_str(&String::from_utf8_lossy(&d)),
                Some(StreamItem::Json(_)) => {}
                None => break,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {needle:?} in {text:?}"));
    text
}

#[tokio::test]
async fn a_session_outlives_its_window_and_comes_back_with_its_output() {
    let socket = start("session").await;
    let port = sshd().await;
    let app = client(&socket).await;
    ok(&app, "vault_create", json!({ "masterPassword": "master" })).await;
    let host = json!({ "id": "h1", "group": "", "label": "test", "address": "127.0.0.1", "port": port, "user": "u",
                       "auth": { "type": "password" }, "tags": [], "hasPassword": false, "newPassword": "pw" });
    ok(&app, "vault_put", json!({ "update": { "hosts": [host], "keys": [], "snippets": [], "tunnels": [] } })).await;

    // A new server's key is asked about first, as in the app.
    let (stream, mut out) = app.stream();
    let open = json!({ "args": { "vaultId": "personal", "hostId": "h1", "cols": 80, "rows": 24 }, "stream": stream });
    let fp = app.call("session_open", open.clone()).await.unwrap_err();
    assert_eq!(fp["kind"], "hostKeyUnknown");
    let mut open = open;
    open["args"]["trustFingerprint"] = fp["fingerprint"].clone();
    let opened = ok(&app, "session_open", open).await;
    let id = opened["sessionId"].as_str().unwrap().to_string();
    read_until(&mut out, "ready$ ").await;
    ok(&app, "session_input", json!({ "sessionId": id, "data": "hello" })).await;
    read_until(&mut out, "echo:hello").await;

    // The window closes; the session stays in the core.
    drop(out);
    drop(app);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let again = client(&socket).await;
    let list = ok(&again, "sessions_list", json!({})).await;
    assert_eq!(list[0]["id"], json!(id));
    assert_eq!(list[0]["hostId"], "h1");
    let (stream, mut out) = again.stream();
    ok(&again, "session_attach", json!({ "sessionId": id, "stream": stream })).await;
    let replay = read_until(&mut out, "echo:hello").await;
    assert!(replay.starts_with("ready$ "), "{replay:?}");

    // It ends as before: the stream gets the exit status, the core forgets the session.
    ok(&again, "session_input", json!({ "sessionId": id, "data": "exit\r" })).await;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(StreamItem::Json(j)) = out.recv().await {
                return j;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(closed, json!({ "closed": true, "exitStatus": 0 }));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(ok(&again, "sessions_list", json!({})).await, json!([]));
}

#[tokio::test]
async fn a_session_is_recorded_to_a_file_as_text() {
    let dir = temp_dir("record-files");
    let file = dir.join("web.txt");
    let socket = start("record").await;
    let port = sshd().await;
    let app = client(&socket).await;
    ok(&app, "vault_create", json!({ "masterPassword": "master" })).await;
    let host = json!({ "id": "h1", "group": "", "label": "test", "address": "127.0.0.1", "port": port, "user": "u",
                       "auth": { "type": "password" }, "tags": [], "hasPassword": false, "newPassword": "pw" });
    ok(&app, "vault_put", json!({ "update": { "hosts": [host], "keys": [], "snippets": [], "tunnels": [] } })).await;
    let (stream, mut out) = app.stream();
    let mut open = json!({ "args": { "vaultId": "personal", "hostId": "h1", "cols": 80, "rows": 24 }, "stream": stream });
    open["args"]["trustFingerprint"] = app.call("session_open", open.clone()).await.unwrap_err()["fingerprint"].clone();
    let id = ok(&app, "session_open", open).await["sessionId"].clone();
    let input = async |text: &str| ok(&app, "session_input", json!({ "sessionId": id, "data": text })).await;
    read_until(&mut out, "ready$ ").await;
    input("before\r\n").await;
    read_until(&mut out, "before\r\n").await;

    // Where there is no folder, nothing is recorded and the error says where.
    let nowhere = dir.join("no").join("web.txt");
    let refused = app.call("session_record", json!({ "sessionId": id, "path": nowhere })).await.unwrap_err();
    assert_eq!((&refused["kind"], &refused["path"]), (&json!("cantWrite"), &json!(dir.join("no"))));
    assert!(ok(&app, "sessions_list", json!({})).await[0].get("recording").is_none());

    std::fs::write(&file, "an older file, longer than what is recorded first").unwrap();
    ok(&app, "session_record", json!({ "sessionId": id, "path": file })).await;
    assert_eq!(ok(&app, "sessions_list", json!({})).await[0]["recording"], json!(file));
    input("\x1b[31mred\x1b[0m\r\nhal").await;
    read_until(&mut out, "hal").await;
    // It reaches the file while the session goes on, the unfinished line too.
    let read = || std::fs::read_to_string(&file).unwrap();
    for _ in 0..100 {
        if read().contains("hal") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(read(), "echo:red\nhal\n");

    ok(&app, "session_record", json!({ "sessionId": id, "path": null })).await;
    input("after\r\n").await;
    read_until(&mut out, "after").await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(read(), "echo:red\nhal\n");

    // The session's end leaves the file whole.
    ok(&app, "session_record", json!({ "sessionId": id, "path": file })).await;
    input("last\r\n").await;
    read_until(&mut out, "last").await;
    input("exit\r").await;
    tokio::time::timeout(Duration::from_secs(5), async { while !matches!(out.recv().await, Some(StreamItem::Json(_)) | None) {} }).await.unwrap();
    assert_eq!(read(), "echo:last\n");
}

#[tokio::test]
async fn only_one_core_serves_a_folder() {
    let dir = temp_dir("one");
    let d = dir.clone();
    tokio::spawn(async move { detour_daemon::serve_with(&d, detour_daemon::Trust::Everyone).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let second = detour_daemon::serve_with(&dir, detour_daemon::Trust::Everyone).await;
    assert_eq!(second.unwrap_err().kind(), std::io::ErrorKind::AddrInUse);
}

/// The next event with this name.
async fn event(rx: &mut tokio::sync::broadcast::Receiver<detour_ipc::Event>, name: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = rx.recv().await.unwrap();
            if e.name == name {
                return e.data;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {name}"))
}

#[tokio::test]
async fn a_code_the_server_wants_is_asked_of_the_client_that_logs_in() {
    let socket = start("steps").await;
    let port = sshd().await;
    let app = Client::connect(&socket).await.unwrap();
    app.call("hello", json!({ "client": "desktop", "asks": true })).await.unwrap();
    ok(&app, "vault_create", json!({ "masterPassword": "master" })).await;
    let host = json!({ "id": "h1", "group": "", "label": "web", "address": "127.0.0.1", "port": port, "user": "two-steps",
                       "auth": { "type": "password" }, "tags": [], "hasPassword": false, "newPassword": "pw" });
    ok(&app, "vault_put", json!({ "update": { "hosts": [host], "keys": [], "snippets": [], "tunnels": [] } })).await;
    let mut open = json!({ "args": { "vaultId": "personal", "hostId": "h1", "cols": 80, "rows": 24 } });
    open["args"]["trustFingerprint"] = app.call("session_open", open.clone()).await.unwrap_err()["fingerprint"].clone();

    // Another client neither hears the question nor can answer it.
    let other = client(&socket).await;
    let (mut mine, mut theirs) = (app.events(), other.events());
    let answered = async {
        let step = event(&mut mine, "login.step").await;
        assert_eq!((&step["label"], &step["hostId"], &step["again"]), (&json!("web"), &json!("h1"), &json!(false)));
        assert_eq!(step["prompts"], json!([{ "text": "Code:", "echo": true }]));
        ok(&other, "login_answer", json!({ "id": step["id"], "answers": null })).await;
        ok(&app, "login_answer", json!({ "id": step["id"], "answers": ["000000"] })).await;
        let step = event(&mut mine, "login.step").await;
        assert_eq!(step["again"], true);
        ok(&app, "login_answer", json!({ "id": step["id"], "answers": ["123456"] })).await;
        assert_eq!(event(&mut mine, "login.over").await["id"], step["id"]);
    };
    let (opened, ()) = tokio::join!(app.call("session_open", open.clone()), answered);
    let session = opened.unwrap()["sessionId"].clone();
    while let Ok(e) = theirs.try_recv() {
        assert!(!e.name.starts_with("login."), "{}", e.name);
    }

    // With the session closed the next login is asked again; giving up ends it.
    ok(&app, "session_close", json!({ "sessionId": session })).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let gives_up = async {
        let step = event(&mut mine, "login.step").await;
        ok(&app, "login_answer", json!({ "id": step["id"], "answers": null })).await;
        event(&mut mine, "login.over").await;
    };
    let (opened, ()) = tokio::join!(app.call("files_open", json!({ "vaultId": "personal", "hostId": "h1" })), gives_up);
    assert_eq!(opened.unwrap_err()["kind"], "cancelled");

    // A client that can't ask hears what the server wanted.
    let e = other.call("session_open", open).await.unwrap_err();
    assert_eq!((&e["kind"], &e["prompt"]), (&json!("loginStep"), &json!("Code:")));
}
