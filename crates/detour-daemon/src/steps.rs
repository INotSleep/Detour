//! What a server asks while a client logs in to it (a code, an approval on a phone: see
//! `detour_core::login`) goes to that client as an event, `login.step`, and its answer comes
//! back with `login_answer`. `login.over` says there is nothing to answer any more.
//!
//! Only to a client that said it can ask (`hello` with `asks`): for others the login fails
//! with what the server wanted.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use detour_core::Error;
use detour_core::login::{Asker, Step, asking};
use detour_ipc::{Frame, Message};
use serde_json::json;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::rpc::Out;

/// Calls that log in for the person at the client.
const LOG_IN: &[&str] = &["session_open", "files_open", "tunnel_start"];

#[derive(Default)]
pub(crate) struct Steps {
    next: AtomicU64,
    logins: Mutex<HashMap<u64, Arc<Login>>>,
}

/// One call that logs in.
struct Login {
    id: u64,
    conn: u64,
    out: mpsc::UnboundedSender<Frame>,
    answer: Mutex<Option<oneshot::Sender<Vec<String>>>>,
    /// Whether the client was shown anything.
    shown: Mutex<bool>,
    cancel: Notify,
}

impl Login {
    fn show(&self, step: &Step) {
        *self.shown.lock().unwrap() = true;
        let mut data = serde_json::to_value(step).unwrap_or_default();
        data["id"] = json!(self.id);
        let _ = self.out.send(Frame::Msg(Message::Event { name: "login.step".into(), data }));
    }
}

struct ToClient(Arc<Login>);

impl Asker for ToClient {
    fn ask(&self, step: Step) -> Pin<Box<dyn Future<Output = Vec<String>> + Send>> {
        let (tx, rx) = oneshot::channel();
        *self.0.answer.lock().unwrap() = Some(tx);
        self.0.show(&step);
        let login = self.0.clone();
        Box::pin(async move {
            match rx.await {
                Ok(answers) => answers,
                // Only when the login is given up, which ends this wait too.
                Err(_) => {
                    login.cancel.notify_one();
                    std::future::pending().await
                }
            }
        })
    }

    fn waiting(&self, step: Step) {
        self.0.show(&step);
    }
}

pub(crate) fn logs_in(method: &str) -> bool {
    LOG_IN.contains(&method)
}

impl Steps {
    /// Runs a call that logs in, with the client answering what the server asks.
    pub async fn run(&self, conn: u64, out: &mpsc::UnboundedSender<Frame>, call: impl Future<Output = Out>) -> Out {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let login = Arc::new(Login { id, conn, out: out.clone(), answer: Mutex::new(None), shown: Mutex::new(false), cancel: Notify::new() });
        self.logins.lock().unwrap().insert(id, login.clone());
        // Dropping the call closes its connection.
        let result = tokio::select! {
            r = asking(Arc::new(ToClient(login.clone())), call) => r,
            _ = login.cancel.notified() => Err(serde_json::to_value(Error::Cancelled).unwrap_or_default()),
        };
        self.logins.lock().unwrap().remove(&id);
        if *login.shown.lock().unwrap() {
            let _ = out.send(Frame::Msg(Message::Event { name: "login.over".into(), data: json!({ "id": id }) }));
        }
        result
    }

    /// The person's answers, or that they give up. Only from the client that was asked.
    pub fn answer(&self, conn: u64, id: u64, answers: Option<Vec<String>>) {
        let Some(login) = self.logins.lock().unwrap().get(&id).filter(|l| l.conn == conn).cloned() else { return };
        match answers {
            Some(a) => {
                if let Some(tx) = login.answer.lock().unwrap().take() {
                    let _ = tx.send(a);
                }
            }
            None => login.cancel.notify_one(),
        }
    }

    /// The client went away: its logins end with it.
    pub fn drop_conn(&self, conn: u64) {
        for l in self.logins.lock().unwrap().values().filter(|l| l.conn == conn) {
            l.cancel.notify_one();
        }
    }
}
