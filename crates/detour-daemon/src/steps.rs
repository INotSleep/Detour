//! What a server asks while someone logs in to it (a code, an approval on a phone: see
//! `detour_core::login`) goes to them as an event, `login.step`, and the answer comes back
//! with `login_answer`. `login.over` says there is nothing to answer any more.
//!
//! A client is asked itself, if it said it can (`hello` with `asks`); for others the login fails
//! with what the server wanted. An agent never is: the person at the window answers for it.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use detour_core::Error;
use detour_core::login::{Asker, Step, asking};
use detour_core::tokens::AgentToken;
use detour_ipc::{Frame, Message};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};

/// Calls that log in for the person at the client.
const LOG_IN: &[&str] = &["session_open", "files_open", "tunnel_start", "host_exec"];

pub(crate) fn logs_in(method: &str) -> bool {
    LOG_IN.contains(&method)
}

/// A client that shows questions: its connection and the way to it.
pub(crate) type Client = (u64, mpsc::UnboundedSender<Frame>);

#[derive(Default)]
pub(crate) struct Steps {
    next: AtomicU64,
    logins: Mutex<HashMap<u64, Arc<Login>>>,
}

/// One call that logs in.
struct Login {
    id: u64,
    client: Option<Client>,
    /// The agent it is for: its token and name.
    agent: Option<(String, String)>,
    answer: Mutex<Option<oneshot::Sender<Vec<String>>>>,
    /// Whether the client shows something of it now.
    shown: Mutex<bool>,
    cancel: Notify,
}

impl Login {
    fn send(&self, name: &str, data: Value) {
        if let Some((_, out)) = &self.client {
            let _ = out.send(Frame::Msg(Message::Event { name: name.into(), data }));
        }
    }

    fn show(&self, step: &Step) {
        *self.shown.lock().unwrap() = true;
        let mut data = serde_json::to_value(step).unwrap_or_default();
        data["id"] = json!(self.id);
        if let Some((_, name)) = &self.agent {
            data["agent"] = json!(name);
        }
        self.send("login.step", data);
    }

    /// Nothing is asked any more; the call itself may go on (a command it runs).
    fn over(&self) {
        if std::mem::take(&mut *self.shown.lock().unwrap()) {
            self.send("login.over", json!({ "id": self.id }));
        }
    }
}

struct ToClient(Arc<Login>);

impl Asker for ToClient {
    fn ask(&self, step: Step) -> Option<Pin<Box<dyn Future<Output = Vec<String>> + Send>>> {
        self.0.client.as_ref()?;
        let (tx, rx) = oneshot::channel();
        *self.0.answer.lock().unwrap() = Some(tx);
        self.0.show(&step);
        Some(Box::pin(async move {
            match rx.await {
                Ok(answers) => answers,
                // Another question took its place: this one's login is gone.
                Err(_) => std::future::pending().await,
            }
        }))
    }

    fn waiting(&self, step: Step) {
        self.0.show(&step);
    }

    fn over(&self) {
        self.0.over();
    }

    fn owner(&self) -> String {
        self.0.agent.as_ref().map_or("person".into(), |(token, _)| format!("agent {token}"))
    }
}

/// Takes a login off the list however its call ends, given up from outside included.
struct Listed<'a>(&'a Steps, Arc<Login>);

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.0.logins.lock().unwrap().remove(&self.1.id);
        self.1.over();
    }
}

impl Steps {
    /// Runs a call that logs in, with its client answering what the server asks.
    pub async fn run<T>(&self, client: Client, call: impl Future<Output = Result<T, Value>>) -> Result<T, Value> {
        self.with(Some(client), None, call).await
    }

    /// The same for an agent: the window answers, when there is one.
    pub async fn run_for<T>(&self, t: &AgentToken, window: Option<Client>, call: impl Future<Output = Result<T, Value>>) -> Result<T, Value> {
        self.with(window, Some((t.id.clone(), t.agent.clone())), call).await
    }

    async fn with<T>(&self, client: Option<Client>, agent: Option<(String, String)>, call: impl Future<Output = Result<T, Value>>) -> Result<T, Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let login = Arc::new(Login { id, client, agent, answer: Mutex::new(None), shown: Mutex::new(false), cancel: Notify::new() });
        self.logins.lock().unwrap().insert(id, login.clone());
        let listed = Listed(self, login.clone());
        // Dropping the call closes its connection.
        let result = tokio::select! {
            // Boxed: a call to the core is a big future, too big to be moved about on the stack.
            r = asking(Arc::new(ToClient(login.clone())), Box::pin(call)) => r,
            _ = login.cancel.notified() => Err(serde_json::to_value(Error::Cancelled).unwrap_or_default()),
        };
        drop(listed);
        result
    }

    /// The person's answers, or that they give up. Only from the client that was asked.
    pub fn answer(&self, conn: u64, id: u64, answers: Option<Vec<String>>) {
        let Some(login) = self.logins.lock().unwrap().get(&id).filter(|l| l.client.as_ref().is_some_and(|c| c.0 == conn)).cloned() else { return };
        match answers {
            Some(a) => {
                if let Some(tx) = login.answer.lock().unwrap().take() {
                    let _ = tx.send(a);
                }
            }
            // A cancel that crossed the login's end is no reason to stop what runs.
            None if *login.shown.lock().unwrap() => login.cancel.notify_one(),
            None => {}
        }
    }

    /// The client went away: the questions it was shown end with it.
    pub fn drop_conn(&self, conn: u64) {
        for l in self.logins.lock().unwrap().values().filter(|l| l.client.as_ref().is_some_and(|c| c.0 == conn)) {
            if *l.shown.lock().unwrap() {
                l.cancel.notify_one();
            }
        }
    }
}
