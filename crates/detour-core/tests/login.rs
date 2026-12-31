//! Logins of more than one step, against an in-process russh server: an approval elsewhere (Duo),
//! a code, a password that goes through PAM, a password after the key.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detour_core::login::{Asker, Step, asking};
use detour_core::model::{Auth, Host, KeyAlgorithm, KeyEntry};
use detour_core::ssh::{self, ACCEPT_NEW, ConnectRequest};
use detour_core::{Error, SecretKind, keys};
use futures::FutureExt;
use futures::future::BoxFuture;
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Response, Server as _};
use russh::{MethodKind, MethodSet};
use tokio::net::TcpListener;

#[derive(Clone, Copy, PartialEq)]
enum Wants {
    /// The key, then an approval elsewhere: a question with no prompts, answered after a while.
    KeyAndPush,
    /// The key, then a code.
    KeyAndCode,
    /// The key, then the account's password.
    KeyAndPassword,
    /// The password as an answer to a question, then a code (PAM).
    PamAndCode,
}

#[derive(Clone)]
struct TestServer {
    wants: Wants,
    /// Answers it got, and passwords.
    got: Arc<Mutex<Vec<String>>>,
    /// The PAM conversation: whether the password was right.
    password_ok: Option<bool>,
}

fn only(kind: MethodKind, partial_success: bool) -> server::Auth {
    let mut methods = MethodSet::empty();
    methods.push(kind);
    server::Auth::Reject { proceed_with_methods: Some(methods), partial_success }
}

fn question(prompts: &[(&'static str, bool)]) -> server::Auth {
    let prompts: Vec<_> = prompts.iter().map(|(p, echo)| (Cow::Borrowed(*p), *echo)).collect();
    server::Auth::Partial { name: "Two steps".into(), instructions: "Hello\u{202e}, u".into(), prompts: prompts.into() }
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, _: &str, _: server::VerifiedPublicKey<'_>) -> Result<server::Auth, Self::Error> {
        Ok(match self.wants {
            Wants::KeyAndPush | Wants::KeyAndCode => only(MethodKind::KeyboardInteractive, true),
            Wants::KeyAndPassword => only(MethodKind::Password, true),
            Wants::PamAndCode => only(MethodKind::KeyboardInteractive, false),
        })
    }

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<server::Auth, Self::Error> {
        if self.wants == Wants::PamAndCode {
            return Ok(only(MethodKind::KeyboardInteractive, false));
        }
        self.got.lock().unwrap().push(password.into());
        Ok(if password == "pw" { server::Auth::Accept } else { only(MethodKind::Password, false) })
    }

    async fn auth_keyboard_interactive<'a>(&'a mut self, _: &str, _: &str, response: Option<Response<'a>>) -> Result<server::Auth, Self::Error> {
        let answers: Option<Vec<String>> = response.map(|r| r.map(|b| String::from_utf8_lossy(&b).into_owned()).collect());
        self.got.lock().unwrap().extend(answers.iter().flatten().cloned());
        let answer = answers.as_ref().and_then(|a| a.first().cloned()).unwrap_or_default();
        Ok(match (self.wants, answers) {
            (Wants::KeyAndPush, None) => question(&[]),
            (Wants::KeyAndPush, Some(_)) => {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                server::Auth::Accept
            }
            (Wants::PamAndCode, None) => {
                self.password_ok = None;
                question(&[("Password: ", false)])
            }
            (Wants::PamAndCode, Some(_)) if self.password_ok.is_none() => {
                self.password_ok = Some(answer == "pw");
                question(&[("Verification code: ", true)])
            }
            (_, None) => question(&[("Verification code: ", true)]),
            (_, Some(_)) if answer == "123456" && self.password_ok != Some(false) => server::Auth::Accept,
            _ => only(MethodKind::KeyboardInteractive, false),
        })
    }

    async fn channel_open_session(&mut self, _: russh::Channel<server::Msg>, reply: server::ChannelOpenHandle, _: &mut server::Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }
}

/// The person: answers with what the test says, in order, and remembers what was asked.
#[derive(Default)]
struct Person {
    answers: Mutex<Vec<&'static str>>,
    /// How long it takes to answer.
    slow: Duration,
    asked: Mutex<Vec<Step>>,
    waited: Mutex<Vec<Step>>,
}

impl Asker for Person {
    fn ask(&self, step: Step) -> BoxFuture<'static, Vec<String>> {
        let mut answers = self.answers.lock().unwrap();
        self.asked.lock().unwrap().push(step.clone());
        let given: Vec<String> = answers.drain(..step.prompts.len()).map(String::from).collect();
        let slow = self.slow;
        async move {
            tokio::time::sleep(slow).await;
            given
        }
        .boxed()
    }
    fn waiting(&self, step: Step) {
        self.waited.lock().unwrap().push(step);
    }
}

fn person(answers: &[&'static str]) -> Arc<Person> {
    Arc::new(Person { answers: Mutex::new(answers.to_vec()), ..Default::default() })
}

struct Fixture {
    port: u16,
    got: Arc<Mutex<Vec<String>>>,
}

async fn start(wants: Wants) -> Fixture {
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        auth_rejection_time: Duration::from_millis(5),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let mut srv = TestServer { wants, got: got.clone(), password_ok: None };
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    Fixture { port, got }
}

fn key() -> KeyEntry {
    keys::generate("k", KeyAlgorithm::Ed25519, None, false).unwrap()
}

fn request(f: &Fixture, key: Option<KeyEntry>, password: Option<&str>) -> ConnectRequest {
    let auth = key.as_ref().map_or(Auth::Password, |k| Auth::Key { key_id: k.id.clone() });
    let host = Host {
        id: "h".into(), group: String::new(), label: "web".into(), address: "127.0.0.1".into(), port: f.port, user: "u".into(), auth,
        tags: vec![], last_connected: None, password: password.map(Into::into), proxy: None, proxy_password: None, proxy_id: None, forward_agent: false, order: None,
    };
    ConnectRequest { host, key, secret: None, known: None, trust_fingerprint: Some(ACCEPT_NEW.into()), route: Default::default() }
}

async fn log_in(r: ConnectRequest, who: &Arc<Person>) -> Result<(), Error> {
    let r = asking(who.clone(), ssh::connect(r, 80, 24));
    tokio::time::timeout(Duration::from_secs(20), r).await.expect("the login ends").map(|_| ())
}

#[tokio::test]
async fn an_approval_elsewhere_is_waited_for() {
    let f = start(Wants::KeyAndPush).await;
    let who = person(&[]);
    log_in(request(&f, Some(key()), None), &who).await.unwrap();
    assert!(who.asked.lock().unwrap().is_empty(), "there is nothing to type");
    let waited = std::mem::take(&mut *who.waited.lock().unwrap());
    assert_eq!(waited.len(), 1);
    assert_eq!((waited[0].label.as_str(), waited[0].text.as_str(), waited[0].prompts.len()), ("web", "Two steps\nHello, u", 0));
    // With no one to tell (background sync, an agent) it logs in too.
    ssh::connect(request(&f, Some(key()), None), 80, 24).await.map(|_| ()).unwrap();
}

#[tokio::test]
async fn a_code_after_the_key_is_asked_for_until_it_is_right() {
    let f = start(Wants::KeyAndCode).await;
    let who = person(&["000000", "123456"]);
    log_in(request(&f, Some(key()), None), &who).await.unwrap();
    let asked = std::mem::take(&mut *who.asked.lock().unwrap());
    assert_eq!(asked.iter().map(|s| (s.prompts[0].text.as_str(), s.prompts[0].echo, s.again)).collect::<Vec<_>>(), [("Verification code:", true, false), ("Verification code:", true, true)]);

    let who = person(&["1", "2", "3", "123456"]);
    assert!(matches!(log_in(request(&f, Some(key()), None), &who).await, Err(Error::LoginRefused)));
    assert_eq!(who.asked.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn a_code_no_one_can_type_is_an_error_of_its_own() {
    let f = start(Wants::KeyAndCode).await;
    match ssh::connect(request(&f, Some(key()), None), 80, 24).await.map(|_| ()) {
        Err(Error::LoginStep { prompt }) => assert_eq!(prompt, "Verification code:"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_saved_password_goes_through_pam_and_the_code_is_asked_for() {
    let f = start(Wants::PamAndCode).await;
    let who = person(&["123456"]);
    log_in(request(&f, None, Some("pw")), &who).await.unwrap();
    assert_eq!(*f.got.lock().unwrap(), ["pw", "123456"]);
    assert_eq!(who.asked.lock().unwrap().len(), 1, "the saved password isn't asked for");

    // Whether the password or the code was wrong isn't said: then both are asked for.
    let who = person(&["123456", "pw", "123456"]);
    log_in(request(&f, None, Some("old")), &who).await.unwrap();
    assert_eq!(who.asked.lock().unwrap().iter().map(|s| (s.prompts[0].text.clone(), s.prompts[0].echo, s.again)).collect::<Vec<_>>(), [
        ("Verification code:".to_string(), true, false),
        ("Password:".to_string(), false, true),
        ("Verification code:".to_string(), true, false),
    ]);
}

#[tokio::test]
async fn a_password_after_the_key_is_asked_for() {
    let f = start(Wants::KeyAndPassword).await;
    let who = person(&["no", "pw"]);
    log_in(request(&f, Some(key()), None), &who).await.unwrap();
    assert_eq!(*f.got.lock().unwrap(), ["no", "pw"]);
    let asked = who.asked.lock().unwrap();
    assert_eq!((asked[0].prompts[0].text.as_str(), asked[0].prompts[0].echo, asked[1].again), ("u@127.0.0.1's password:", false, true));
}

#[tokio::test]
async fn a_server_that_hung_up_meanwhile_is_said_so() {
    let mut f = start(Wants::KeyAndCode).await;
    let slow = Arc::new(Person { answers: Mutex::new(vec!["123456"]), slow: Duration::from_millis(1500), ..Default::default() });
    // What stands between them closes the connection after a second, as a server does when the
    // time for the login is over.
    let between = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = std::mem::replace(&mut f.port, between.local_addr().unwrap().port());
    tokio::spawn(async move {
        let (mut ours, _) = between.accept().await.unwrap();
        let mut theirs = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(1), tokio::io::copy_bidirectional(&mut ours, &mut theirs)).await;
    });
    assert!(matches!(log_in(request(&f, Some(key()), None), &slow).await, Err(Error::LoginClosed)));
}

#[tokio::test]
async fn a_wrong_password_is_still_a_wrong_password() {
    let f = start(Wants::KeyAndPassword).await;
    assert!(matches!(log_in(request(&f, None, Some("no")), &person(&[])).await, Err(Error::AuthFailed { secret: Some(SecretKind::Password) })));
}
