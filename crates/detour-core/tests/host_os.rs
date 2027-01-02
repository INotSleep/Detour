//! Finding out which system a host runs, against an in-process SSH server.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use detour_core::model::{Auth, Host, KnownHost};
use detour_core::ssh::{self, ConnectRequest};
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Msg, Server as _, Session};
use russh::{Channel, ChannelId, SshId};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct Sshd {
    /// What a command prints; none: commands are refused, as by a server that gives a shell only.
    answer: Option<&'static str>,
    ran: Arc<Mutex<Vec<String>>>,
}

impl server::Server for Sshd {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for Sshd {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<server::Auth, Self::Error> {
        Ok(server::Auth::Accept)
    }

    async fn channel_open_session(&mut self, _: Channel<Msg>, reply: server::ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.data(channel, b"ready$ ".to_vec())?;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, command: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        self.ran.lock().unwrap().push(String::from_utf8_lossy(command).into_owned());
        match self.answer {
            Some(a) => {
                session.channel_success(channel)?;
                session.data(channel, a.as_bytes().to_vec())?;
                session.exit_status_request(channel, 0)?;
                session.close(channel)?;
            }
            None => session.channel_failure(channel)?,
        }
        Ok(())
    }
}

async fn sshd(version: &'static str, answer: Option<&'static str>) -> (ConnectRequest, Arc<Mutex<Vec<String>>>) {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let config = Arc::new(server::Config { server_id: SshId::Standard(version.into()), keys: vec![key.clone()], ..Default::default() });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut srv = Sshd { answer, ..Default::default() };
    let ran = srv.ran.clone();
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    let pk = key.public_key();
    let known = KnownHost { endpoint: format!("127.0.0.1:{port}"), key: pk.to_openssh().unwrap(), fingerprint: pk.fingerprint(Default::default()).to_string(), added_at: 0 };
    let host = Host { id: "h".into(), group: String::new(), label: "t".into(), address: "127.0.0.1".into(), port, user: "u".into(), auth: Auth::Password, tags: vec![], last_connected: None, password: Some("pw".into()), proxy: None, proxy_password: None, proxy_id: None, forward_agent: false, old_algorithms: false, agent_keys: vec![], order: None };
    (ConnectRequest { host, key: None, secret: None, known: Some(known), trust_fingerprint: None, only_key: None, route: Default::default() }, ran)
}

#[tokio::test]
async fn a_server_that_names_its_system_is_not_asked() {
    let (req, ran) = sshd("SSH-2.0-OpenSSH_10.0p2 Debian-7", Some("Linux\nID=arch\n")).await;
    let c = ssh::connect(req.clone(), 80, 24).await.unwrap();
    let seen = c.os.look().await.unwrap();
    assert_eq!((seen.os.as_deref(), seen.server.as_str()), (Some("debian"), "SSH-2.0-OpenSSH_10.0p2 Debian-7"));
    assert_eq!(seen.endpoint, format!("127.0.0.1:{}", req.host.port));
    assert!(ran.lock().unwrap().is_empty());
}

#[tokio::test]
async fn another_is_asked_once_over_the_same_connection() {
    let (req, ran) = sshd("SSH-2.0-OpenSSH_9.9", Some("Linux\nNAME=\"Alpine Linux\"\nID=alpine\n")).await;
    let c = ssh::connect(req, 80, 24).await.unwrap();
    assert_eq!(c.os.look().await.unwrap().os.as_deref(), Some("alpine"));
    assert_eq!(ran.lock().unwrap().len(), 1);
    // The session goes on.
    assert!(c.handle.check(Duration::from_secs(5)).await);
}

#[tokio::test]
async fn a_server_that_refuses_or_is_no_computer_stays_unknown() {
    let (req, _) = sshd("SSH-2.0-OpenSSH_9.9", None).await;
    let c = ssh::connect(req, 80, 24).await.unwrap();
    assert_eq!(c.os.look().await.unwrap().os, None);
    assert!(c.handle.check(Duration::from_secs(5)).await);

    let (req, ran) = sshd("SSH-2.0-Cisco-1.25", Some("Linux\n")).await;
    let c = ssh::connect(req, 80, 24).await.unwrap();
    assert_eq!(c.os.look().await.unwrap().os, None);
    assert!(ran.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_connection_that_ended_first_says_nothing() {
    let (req, _) = sshd("SSH-2.0-OpenSSH_9.9", Some("Linux\n")).await;
    let mut c = ssh::connect(req, 80, 24).await.unwrap();
    c.handle.close();
    while c.events.recv().await.is_some() {}
    assert!(c.os.look().await.is_none());
}
