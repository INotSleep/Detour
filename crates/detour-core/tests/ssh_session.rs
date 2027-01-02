//! End-to-end SSH tests against an in-process russh server: host key pinning,
//! every auth method's prompts and failures, PTY shell I/O and resize.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use detour_core::model::{Auth, Host, KeyAlgorithm, KnownHost};
use detour_core::ssh::{self, ConnectRequest, SessionEvent};
use detour_core::{Error, SecretKind, keys};
use russh::keys::ssh_key::certificate::CertType;
use russh::keys::{Algorithm, Certificate, PrivateKey, PublicKey};
use russh::server::{self, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use tokio::net::TcpListener;

#[derive(Default)]
struct Seen {
    pty: Option<(u32, u32)>,
    resized: Option<(u32, u32)>,
    /// Comments of the keys a forwarded agent listed.
    agent_keys: Option<Vec<String>>,
    /// The ways a login was tried, in order: "key" or "certificate".
    logins: Vec<String>,
    /// Passwords the server was sent.
    passwords: Vec<String>,
}

#[derive(Clone)]
struct TestServer {
    allowed_key: Option<PublicKey>,
    /// Trusts user certificates this CA signed for the user, and no key alone (`TrustedUserCAKeys`).
    trusted_ca: Option<PublicKey>,
    seen: Arc<Mutex<Seen>>,
    /// A jump host that answers a connection to any server itself, on this port of its own.
    answers_for_all: Option<u16>,
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<server::Auth, Self::Error> {
        self.seen.lock().unwrap().passwords.push(password.into());
        Ok(if user == "u" && password == "pw" { server::Auth::Accept } else { server::Auth::reject() })
    }

    async fn auth_publickey(&mut self, _: &str, key: server::VerifiedPublicKey<'_>) -> Result<server::Auth, Self::Error> {
        self.seen.lock().unwrap().logins.push("key".into());
        Ok(match &self.allowed_key {
            Some(k) if self.trusted_ca.is_none() && k.key_data() == key.public_key.key_data() => server::Auth::Accept,
            _ => server::Auth::reject(),
        })
    }

    async fn auth_openssh_certificate(&mut self, user: &str, cert: &Certificate) -> Result<server::Auth, Self::Error> {
        self.seen.lock().unwrap().logins.push("certificate".into());
        let Some(ca) = &self.trusted_ca else { return Ok(server::Auth::reject()) };
        let trusted = cert.validate([&ca.fingerprint(Default::default())]).is_ok() && cert.cert_type() == CertType::User && cert.valid_principals().iter().any(|p| p == user);
        Ok(if trusted { server::Auth::Accept } else { server::Auth::reject() })
    }

    async fn channel_open_session(&mut self, _: Channel<Msg>, reply: server::ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(&mut self, channel: Channel<Msg>, _: &str, _: u32, _: &str, _: u32, reply: server::ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        let Some(port) = self.answers_for_all else { return Ok(()) };
        let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut tcp).await;
        });
        Ok(())
    }

    async fn pty_request(
        &mut self,
        _: ChannelId,
        _: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.seen.lock().unwrap().pty = Some((cols, rows));
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.data(channel, b"ready$ ".to_vec())?;
        Ok(())
    }

    async fn agent_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<bool, Self::Error> {
        session.channel_success(channel)?;
        // Ask the client's agent for its keys, as `ssh-add -l` on the server would.
        let handle = session.handle();
        let seen = self.seen.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut agent = handle.channel_open_agent().await.unwrap().into_stream();
            agent.write_all(&[0, 0, 0, 1, 11]).await.unwrap();
            let mut len = [0u8; 4];
            agent.read_exact(&mut len).await.unwrap();
            let mut reply = vec![0u8; u32::from_be_bytes(len) as usize];
            agent.read_exact(&mut reply).await.unwrap();
            let mut r = &reply[1..];
            let u32_at = |r: &mut &[u8]| {
                let n = u32::from_be_bytes(r[..4].try_into().unwrap());
                *r = &r[4..];
                n as usize
            };
            let count = u32_at(&mut r);
            let mut comments = Vec::new();
            for _ in 0..count {
                let blob = u32_at(&mut r);
                r = &r[blob..];
                let n = u32_at(&mut r);
                comments.push(String::from_utf8(r[..n].to_vec()).unwrap());
                r = &r[n..];
            }
            seen.lock().unwrap().agent_keys = Some(comments);
        });
        Ok(true)
    }

    async fn window_change_request(&mut self, _: ChannelId, cols: u32, rows: u32, _: u32, _: u32, _: &mut Session) -> Result<(), Self::Error> {
        self.seen.lock().unwrap().resized = Some((cols, rows));
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        // What it relays is not for its shell.
        if self.answers_for_all.is_some() {
            return Ok(());
        }
        if data == b"exit\r" {
            // The end of the output first, as OpenSSH sends them.
            session.eof(channel)?;
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
            return Ok(());
        }
        session.data(channel, [b"echo:".as_slice(), data].concat())?;
        Ok(())
    }
}

struct Fixture {
    port: u16,
    host_key: PrivateKey,
    seen: Arc<Mutex<Seen>>,
}

async fn start_server(allowed_key: Option<PublicKey>) -> Fixture {
    start(allowed_key, None).await
}

async fn start(allowed_key: Option<PublicKey>, trusted_ca: Option<PublicKey>) -> Fixture {
    start_as(allowed_key, trusted_ca, false).await
}

async fn start_as(allowed_key: Option<PublicKey>, trusted_ca: Option<PublicKey>, answers_for_all: bool) -> Fixture {
    start_with(allowed_key, trusted_ca, answers_for_all, russh::Preferred::DEFAULT).await
}

/// A server that has only these key exchanges, ciphers and MACs.
async fn start_with(allowed_key: Option<PublicKey>, trusted_ca: Option<PublicKey>, answers_for_all: bool, preferred: russh::Preferred) -> Fixture {
    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![host_key.clone()],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        preferred,
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut srv = TestServer { allowed_key, trusted_ca, seen: seen.clone(), answers_for_all: answers_for_all.then_some(port) };
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    Fixture { port, host_key, seen }
}

fn host(port: u16, auth: Auth) -> Host {
    Host {
        id: "h".into(),
        group: "g".into(),
        label: "test".into(),
        address: "127.0.0.1".into(),
        port,
        user: "u".into(),
        auth,
        tags: vec![],
        last_connected: None,
        password: None,
        proxy: None,
        proxy_password: None, proxy_id: None,
        forward_agent: false, old_algorithms: false, agent_keys: vec![], order: None,
    }
}

fn pinned(f: &Fixture) -> KnownHost {
    let pk = f.host_key.public_key();
    KnownHost {
        endpoint: format!("127.0.0.1:{}", f.port),
        key: pk.to_openssh().unwrap(),
        fingerprint: pk.fingerprint(Default::default()).to_string(),
        added_at: 0,
    }
}

fn req(host: Host, known: Option<KnownHost>) -> ConnectRequest {
    ConnectRequest { host, key: None, secret: None, known, trust_fingerprint: None, only_key: None, route: Default::default() }
}

async fn read_until(events: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>, needle: &str) -> String {
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !out.contains(needle) {
            match events.recv().await {
                Some(SessionEvent::Data(d)) => out.push_str(&String::from_utf8_lossy(&d)),
                other => panic!("unexpected {other:?} while waiting for {needle:?}, got {out:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}, got {out:?}"));
    out
}

#[tokio::test]
async fn first_connect_asks_to_trust_then_pins_and_runs_shell() {
    let f = start_server(None).await;
    let mut h = host(f.port, Auth::Password);
    h.password = Some("pw".into());

    let fp = match ssh::connect(req(h.clone(), None), 80, 24).await {
        Err(Error::HostKeyUnknown { fingerprint, .. }) => fingerprint,
        other => panic!("expected HostKeyUnknown, got {:?}", other.err()),
    };
    assert_eq!(fp, pinned(&f).fingerprint);

    let mut r = req(h, None);
    r.trust_fingerprint = Some(fp.clone());
    let mut c = ssh::connect(r, 100, 30).await.unwrap();
    assert_eq!(c.new_keys[0].fingerprint, fp);
    read_until(&mut c.events, "ready$ ").await;
    assert_eq!(f.seen.lock().unwrap().pty, Some((100, 30)));

    c.handle.input(b"ls\r".to_vec());
    read_until(&mut c.events, "echo:ls").await;

    c.handle.resize(120, 40);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.seen.lock().unwrap().resized, Some((120, 40)));

    c.handle.input(b"exit\r".to_vec());
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(SessionEvent::Closed { exit_status }) = c.events.recv().await {
                return exit_status;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(closed, Some(0));
}

#[tokio::test]
async fn changed_host_key_is_refused() {
    let f = start_server(None).await;
    let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let mut known = pinned(&f);
    known.key = other.public_key().to_openssh().unwrap();
    known.fingerprint = other.public_key().fingerprint(Default::default()).to_string();

    match ssh::connect(req(host(f.port, Auth::Password), Some(known.clone())), 80, 24).await {
        Err(Error::HostKeyChanged { expected, actual, .. }) => {
            assert_eq!(expected, known.fingerprint);
            assert_eq!(actual, pinned(&f).fingerprint);
        }
        other => panic!("expected HostKeyChanged, got {:?}", other.err()),
    }
}

#[tokio::test]
async fn password_prompt_wrong_and_right() {
    let f = start_server(None).await;
    let known = Some(pinned(&f));
    let h = host(f.port, Auth::Password);

    match ssh::connect(req(h.clone(), known.clone()), 80, 24).await {
        Err(Error::NeedSecret { secret: SecretKind::Password, prompt }) => assert_eq!(prompt, format!("u@127.0.0.1's password: ")),
        other => panic!("expected NeedSecret, got {:?}", other.err()),
    }

    let mut r = req(h.clone(), known.clone());
    r.secret = Some("wrong".into());
    assert!(matches!(ssh::connect(r, 80, 24).await, Err(Error::AuthFailed { secret: Some(SecretKind::Password) })));

    let mut r = req(h, known);
    r.secret = Some("pw".into());
    let mut c = ssh::connect(r, 80, 24).await.unwrap();
    assert!(c.new_keys.is_empty());
    read_until(&mut c.events, "ready$ ").await;
}

#[tokio::test]
async fn key_with_passphrase_prompt_wrong_and_right() {
    let entry = keys::generate("k", KeyAlgorithm::Ed25519, Some("secret"), false).unwrap();
    let allowed = PublicKey::from_openssh(&entry.public_key).unwrap();
    let f = start_server(Some(allowed)).await;
    let h = host(f.port, Auth::Key { key_id: entry.id.clone() });
    let mk = |secret: Option<&str>| ConnectRequest { host: h.clone(), key: Some(entry.clone()), secret: secret.map(str::to_string), known: Some(pinned(&f)), trust_fingerprint: None, only_key: None, route: Default::default() };

    assert!(matches!(ssh::connect(mk(None), 80, 24).await, Err(Error::NeedSecret { secret: SecretKind::Passphrase, .. })));
    assert!(matches!(ssh::connect(mk(Some("nope")), 80, 24).await, Err(Error::AuthFailed { secret: Some(SecretKind::Passphrase) })));
    let mut c = ssh::connect(mk(Some("secret")), 80, 24).await.unwrap();
    read_until(&mut c.events, "ready$ ").await;
}

#[tokio::test]
async fn key_not_accepted_by_server_fails_cleanly() {
    let entry = keys::generate("k", KeyAlgorithm::Ed25519, None, false).unwrap();
    let f = start_server(None).await;
    let r = ConnectRequest { host: host(f.port, Auth::Key { key_id: entry.id.clone() }), key: Some(entry), secret: None, known: Some(pinned(&f)), trust_fingerprint: None, only_key: None, route: Default::default() };
    assert!(matches!(ssh::connect(r, 80, 24).await, Err(Error::AuthFailed { secret: None })));
}

#[tokio::test]
async fn a_certificate_logs_in_where_the_key_alone_is_refused() {
    let ca = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let entry = keys::generate("k", KeyAlgorithm::Ed25519, None, false).unwrap();
    let f = start(Some(PublicKey::from_openssh(&entry.public_key).unwrap()), Some(ca.public_key().clone())).await;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let with = |after: u64, before: u64| {
        let cert = keys::test_certificate(&entry.public_key, &ca, &["u"], after, before, CertType::User);
        let key = keys::with_certificate(entry.clone(), Some(&cert)).unwrap();
        ConnectRequest { host: host(f.port, Auth::Key { key_id: entry.id.clone() }), key: Some(key), secret: None, known: Some(pinned(&f)), trust_fingerprint: None, only_key: None, route: Default::default() }
    };

    // Without its certificate the key is refused.
    let mut plain = with(0, u64::MAX);
    plain.key.as_mut().unwrap().certificate = None;
    assert!(matches!(ssh::connect(plain, 80, 24).await, Err(Error::AuthFailed { secret: None })));
    assert_eq!(std::mem::take(&mut f.seen.lock().unwrap().logins), ["key"]);

    let mut c = ssh::connect(with(now - 60, now + 3600), 80, 24).await.unwrap();
    read_until(&mut c.events, "ready$ ").await;
    assert_eq!(std::mem::take(&mut f.seen.lock().unwrap().logins), ["certificate"], "the certificate first, and it is enough");

    // One that ran out is not offered at all: the key alone is, and refused.
    assert!(matches!(ssh::connect(with(now - 7200, now - 3600), 80, 24).await, Err(Error::AuthFailed { secret: None })));
    assert_eq!(std::mem::take(&mut f.seen.lock().unwrap().logins), ["key"]);
}

#[tokio::test]
async fn a_server_with_little_or_old_encryption() {
    use russh::{cipher, kex, mac};
    let entry = keys::generate("k", KeyAlgorithm::Ed25519, None, false).unwrap();
    let allowed = PublicKey::from_openssh(&entry.public_key).unwrap();
    let logs_in = async |kex: &'static [kex::Name], cipher: &'static [cipher::Name], mac: &'static [mac::Name], old: bool| {
        let p = russh::Preferred { kex: kex.into(), cipher: cipher.into(), mac: mac.into(), ..russh::Preferred::DEFAULT };
        let f = start_with(Some(allowed.clone()), None, false, p).await;
        let mut h = host(f.port, Auth::Key { key_id: entry.id.clone() });
        h.old_algorithms = old;
        let r = ConnectRequest { host: h, key: Some(entry.clone()), secret: None, known: Some(pinned(&f)), trust_fingerprint: None, only_key: None, route: Default::default() };
        ssh::connect(r, 80, 24).await.map(|_| ())
    };
    // What an F5 and a Cisco ASR have works as it is, as with OpenSSH.
    for kex in [&[kex::ECDH_SHA2_NISTP256] as &[_], &[kex::ECDH_SHA2_NISTP384], &[kex::ECDH_SHA2_NISTP521]] {
        logs_in(kex, &[cipher::AES_128_CTR], &[mac::HMAC_SHA1], false).await.unwrap();
    }
    // What only old devices have is refused, telling so, until the person allows it.
    for (kex, cipher) in [(kex::DH_G14_SHA1, cipher::AES_128_CTR), (kex::DH_G1_SHA1, cipher::AES_128_CBC), (kex::CURVE25519, cipher::AES_256_CBC)] {
        let (kex, cipher): (&'static [_], &'static [_]) = (Box::leak(Box::new([kex])), Box::leak(Box::new([cipher])));
        let e = logs_in(kex, cipher, &[mac::HMAC_SHA1], false).await.unwrap_err();
        assert!(matches!(&e, Error::NoCommonAlgorithms { old: true, via: None, offered } if !offered.is_empty()), "{e:?}");
        logs_in(kex, cipher, &[mac::HMAC_SHA1], true).await.unwrap();
    }
}

#[tokio::test]
async fn unreachable_host_reports_connect_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    assert!(matches!(ssh::connect(req(host(port, Auth::Agent), None), 80, 24).await, Err(Error::Connect { .. } | Error::Unreachable { .. })));
}

#[tokio::test]
async fn forwarded_agent_offers_the_login_key() {
    let entry = keys::generate("deploy", KeyAlgorithm::Ed25519, None, false).unwrap();
    let allowed = PublicKey::from_openssh(&entry.public_key).unwrap();
    let f = start_server(Some(allowed)).await;
    let mut h = host(f.port, Auth::Key { key_id: entry.id.clone() });
    h.forward_agent = true;
    let r = ConnectRequest { host: h, key: Some(entry), secret: None, known: Some(pinned(&f)), trust_fingerprint: None, only_key: None, route: Default::default() };
    let mut c = ssh::connect(r, 80, 24).await.unwrap();
    read_until(&mut c.events, "ready$ ").await;
    for _ in 0..100 {
        if f.seen.lock().unwrap().agent_keys.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let listed = f.seen.lock().unwrap().agent_keys.clone().expect("the server reached the agent");
    assert!(listed.iter().any(|c| c == "deploy"), "{listed:?}");
}

#[tokio::test]
async fn agent_is_not_forwarded_unless_asked() {
    let entry = keys::generate("deploy", KeyAlgorithm::Ed25519, None, false).unwrap();
    let allowed = PublicKey::from_openssh(&entry.public_key).unwrap();
    let f = start_server(Some(allowed)).await;
    let r = ConnectRequest { host: host(f.port, Auth::Key { key_id: entry.id.clone() }), key: Some(entry), secret: None, known: Some(pinned(&f)), trust_fingerprint: None, only_key: None, route: Default::default() };
    let mut c = ssh::connect(r, 80, 24).await.unwrap();
    read_until(&mut c.events, "ready$ ").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(f.seen.lock().unwrap().agent_keys.is_none());
}

#[tokio::test]
async fn a_key_trusted_for_a_jump_host_is_not_taken_for_the_server_behind_it() {
    // A jump host that, asked for a server behind it, answers as that server with its own key.
    let b = start_as(None, None, true).await;
    let mut bastion = host(b.port, Auth::Password);
    (bastion.id, bastion.password) = ("bastion".into(), Some("pw".into()));
    let mut target = host(22, Auth::Password);
    (target.id, target.address, target.password) = ("target".into(), "10.0.0.5".into(), Some("target-pw".into()));
    let request = |trust: Option<String>| ConnectRequest { route: ssh::Route::Jump(Box::new(req(bastion.clone(), None))), trust_fingerprint: trust, ..req(target.clone(), None) };

    let fp = match ssh::connect(request(None), 80, 24).await {
        Err(Error::HostKeyUnknown { fingerprint, via: Some(via) }) if via == "bastion" => fingerprint,
        other => panic!("expected the jump host's key to be asked about, got {:?}", other.err()),
    };
    // Trusting the jump host's key is no answer for the server behind it.
    match ssh::connect(request(Some(fp.clone())), 80, 24).await {
        Err(Error::HostKeyUnknown { fingerprint, via: None }) => assert_eq!(fingerprint, fp),
        other => panic!("expected the server's own key to be asked about, got {:?}", other.err()),
    }
    assert!(!b.seen.lock().unwrap().passwords.contains(&"target-pw".to_string()), "the server's password went to the jump host");
    // Answered for each of them (servers cloned with one key), it is trusted for both.
    assert!(matches!(ssh::connect(request(Some(format!("{fp},{fp}"))), 80, 24).await.err(), Some(Error::AuthFailed { .. })));
}
