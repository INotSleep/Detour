//! What a server asks beyond the login a host has saved: a code, an approval on the person's
//! phone, a password after the key (`AuthenticationMethods publickey,keyboard-interactive`).
//!
//! The answers belong to the connection that asked, so they can't come with a new attempt as a
//! password does: whoever connects runs within [`asking`], and its [`Asker`] puts the questions
//! to the person while the login waits. Without one (background sync, an agent) a server that
//! only waits for an approval still lets in; one that asks something fails with `LoginStep`.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse as Reply};
use russh::{MethodKind, MethodSet};
use serde::Serialize;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::model::Host;
use crate::{Error, Result, SecretKind};

/// Times a question may be answered wrong, as OpenSSH's NumberOfPasswordPrompts.
const TRIES: usize = 3;
/// A server that keeps asking is given up on, as is one that asks for too much at once.
const MAX_ROUNDS: usize = 10;
const MAX_PROMPTS: usize = 10;
/// An answer the person doesn't give for this long (servers give up sooner, in 2 minutes by default).
const PATIENCE: Duration = Duration::from_secs(600);
/// A server that takes longer to answer waits for something: the person is told.
const QUIET: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub text: String,
    /// Whether what is typed may be seen.
    pub echo: bool,
}

/// What a server asks, or with no prompts that it waits (for an approval elsewhere).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub host_id: String,
    /// The host's name in Detour: it may be one on the way to the host being opened.
    pub label: String,
    pub user: String,
    pub address: String,
    /// What the server says about it, without hidden characters.
    pub text: String,
    pub prompts: Vec<Prompt>,
    /// The last answer was not accepted.
    pub again: bool,
}

/// Puts a login's questions to the person.
pub trait Asker: Send + Sync {
    /// The answers, one for each prompt.
    fn ask(&self, step: Step) -> BoxFuture<'static, Vec<String>>;
    /// The server waits for something other than an answer.
    fn waiting(&self, step: Step);
}

tokio::task_local! {
    static ASKER: Arc<dyn Asker>;
}

/// Runs `f` with `asker` answering what servers ask while it connects.
pub async fn asking<F: Future>(asker: Arc<dyn Asker>, f: F) -> F::Output {
    ASKER.scope(asker, f).await
}

/// A server's text as it is shown: no control, bidi or other hidden characters, not endless.
fn shown(s: &str) -> String {
    let s: String = s.replace('\t', " ").chars().filter(|c| *c == '\n' || !crate::valid::is_hidden(*c)).take(2000).collect();
    s.trim().to_string()
}

/// Whether a prompt asks for the account's password, and not a one-time or a new one.
fn wants_password(p: &client::Prompt) -> bool {
    let t = p.prompt.to_lowercase();
    !p.echo && t.contains("password") && !["one-time", "one time", "otp", "new ", "token", "code"].iter().any(|w| t.contains(w))
}

/// How the first step of a login went.
pub(crate) enum First {
    In,
    /// Accepted, and one of these must follow.
    More(MethodSet),
    /// Not accepted; what the server takes instead.
    Refused(MethodSet),
}

impl From<AuthResult> for First {
    fn from(r: AuthResult) -> Self {
        match r {
            AuthResult::Success => First::In,
            AuthResult::Failure { remaining_methods, partial_success: true } => First::More(remaining_methods),
            AuthResult::Failure { remaining_methods, .. } => First::Refused(remaining_methods),
        }
    }
}

enum Outcome {
    In,
    More(MethodSet),
}

/// The rest of a login after its first step.
pub(crate) struct Rest<'a, H: client::Handler> {
    pub session: &'a mut client::Handle<H>,
    pub host: &'a Host,
    /// What the server says on its own during the login (Duo: "Pushed a login request...").
    pub banners: &'a mut UnboundedReceiver<String>,
}

impl<H: client::Handler> Rest<'_, H> {
    /// Goes through the steps a server still wants after accepting one.
    pub async fn finish(&mut self, mut methods: MethodSet) -> Result<()> {
        for _ in 0..MAX_ROUNDS {
            let outcome = if methods.contains(&MethodKind::KeyboardInteractive) {
                self.interactive(None).await?
            } else if methods.contains(&MethodKind::Password) {
                self.password().await?
            } else {
                return Err(Error::LoginRefused);
            };
            match outcome {
                Outcome::In => return Ok(()),
                Outcome::More(next) => methods = next,
            }
        }
        Err(Error::LoginRefused)
    }

    /// Logs in where the server takes the password only as an answer to its question (PAM,
    /// often followed by a code).
    pub async fn with_password(&mut self, password: &str) -> Result<()> {
        match self.interactive(Some(password)).await? {
            Outcome::In => Ok(()),
            Outcome::More(methods) => self.finish(methods).await,
        }
    }

    /// `password` answers a question for it once: refused, the person is asked for all of it.
    async fn interactive(&mut self, mut password: Option<&str>) -> Result<Outcome> {
        // What the server said before is about the connection, not this step.
        while self.banners.try_recv().is_ok() {}
        let by_password = password.is_some();
        for attempt in 0..TRIES {
            let mut asked = false;
            let user = self.host.user.clone();
            // After a refusal the server may have had enough and hung up.
            let mut reply = match self.session.authenticate_keyboard_interactive_start(user, None).await {
                Err(_) if attempt > 0 => return Err(Error::LoginRefused),
                r => r.map_err(|_| Error::LoginClosed)?,
            };
            let mut rounds = 0;
            let methods = loop {
                match reply {
                    Reply::Success => return Ok(Outcome::In),
                    Reply::Failure { remaining_methods, partial_success: true } => return Ok(Outcome::More(remaining_methods)),
                    Reply::Failure { remaining_methods, .. } => break remaining_methods,
                    Reply::InfoRequest { name, instructions, prompts } => {
                        rounds += 1;
                        if rounds > MAX_ROUNDS || prompts.len() > MAX_PROMPTS {
                            return Err(Error::LoginRefused);
                        }
                        let text = shown(&format!("{name}\n{instructions}"));
                        let mut answers: Vec<Option<String>> = Vec::with_capacity(prompts.len());
                        for p in &prompts {
                            let known = password.filter(|_| wants_password(p));
                            if known.is_some() {
                                password = None;
                            }
                            answers.push(known.map(str::to_string));
                        }
                        let open: Vec<Prompt> = prompts.iter().zip(&answers).filter(|(_, a)| a.is_none()).map(|(p, _)| Prompt { text: shown(&p.prompt), echo: p.echo }).collect();
                        if !open.is_empty() {
                            asked = true;
                            let again = attempt > 0 && rounds == 1;
                            let mut typed = self.ask(self.step(text.clone(), open, again)).await?.into_iter();
                            for a in answers.iter_mut().filter(|a| a.is_none()) {
                                *a = Some(typed.next().unwrap_or_default());
                            }
                        }
                        reply = self.respond(answers.into_iter().flatten().collect(), text).await?;
                    }
                }
            };
            if !asked {
                // Nothing the person could type better, except the password.
                return Err(if by_password { Error::AuthFailed { secret: Some(SecretKind::Password) } } else { Error::LoginRefused });
            }
            if !methods.contains(&MethodKind::KeyboardInteractive) {
                break;
            }
        }
        Err(Error::LoginRefused)
    }

    /// The account's password as a step of its own (`AuthenticationMethods publickey,password`).
    async fn password(&mut self) -> Result<Outcome> {
        for attempt in 0..TRIES {
            let prompt = Prompt { text: format!("{}@{}'s password:", self.host.user, self.host.address), echo: false };
            let typed = self.ask(self.step(String::new(), vec![prompt], attempt > 0)).await?;
            let user = self.host.user.clone();
            let r = self.session.authenticate_password(user, typed.into_iter().next().unwrap_or_default()).await;
            match r.map_err(|_| Error::LoginClosed)?.into() {
                First::In => return Ok(Outcome::In),
                First::More(methods) => return Ok(Outcome::More(methods)),
                First::Refused(methods) if methods.contains(&MethodKind::Password) => {}
                First::Refused(_) => break,
            }
        }
        Err(Error::LoginRefused)
    }

    fn step(&self, text: String, prompts: Vec<Prompt>, again: bool) -> Step {
        Step { host_id: self.host.id.clone(), label: self.host.label.clone(), user: self.host.user.clone(), address: self.host.address.clone(), text, prompts, again }
    }

    /// The person's answers. That the server hung up meanwhile (LoginGraceTime) shows only when
    /// they are sent: russh doesn't read the connection while a question waits.
    async fn ask(&self, step: Step) -> Result<Vec<String>> {
        let Ok(asker) = ASKER.try_with(Arc::clone) else {
            return Err(Error::LoginStep { prompt: step.prompts.first().map(|p| p.text.clone()).unwrap_or_default() });
        };
        tokio::time::timeout(PATIENCE, asker.ask(step)).await.map_err(|_| Error::Cancelled)
    }

    /// Sends the answers. While the server takes its time (it waits for a tap on a phone), the
    /// person hears so, with what the server says meanwhile.
    async fn respond(&mut self, answers: Vec<String>, mut text: String) -> Result<Reply> {
        let asker = ASKER.try_with(Arc::clone).ok();
        let step = self.step(String::new(), Vec::new(), false);
        let tell = |text: &str| {
            if let Some(a) = &asker {
                a.waiting(Step { text: text.to_string(), ..step.clone() });
            }
        };
        let reply = self.session.authenticate_keyboard_interactive_respond(answers);
        let quiet = tokio::time::sleep(QUIET);
        tokio::pin!(reply, quiet);
        let mut told = false;
        loop {
            tokio::select! {
                biased;
                r = &mut reply => return r.map_err(|_| Error::LoginClosed),
                Some(b) = self.banners.recv() => {
                    text = shown(&format!("{text}\n{b}"));
                    tell(&text);
                    told = true;
                }
                _ = &mut quiet, if !told => {
                    tell(&text);
                    told = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_password_answers_only_a_question_for_it() {
        let asks = |text: &str, echo| wants_password(&client::Prompt { prompt: text.into(), echo });
        assert!(asks("Password: ", false) && asks("(u@web) Password for u@web:", false) && asks("(current) UNIX password: ", false));
        assert!(!asks("Password: ", true), "what shows on the screen is no password");
        for other in ["Verification code: ", "One-time password (OATH) for `u': ", "New password: ", "Password + token: ", "Passcode or option (1-2): "] {
            assert!(!asks(other, false), "{other}");
        }
    }

    #[test]
    fn a_servers_text_shows_as_it_is() {
        assert_eq!(shown("  Duo\n\x1b[31mlogin\u{202e}\tfor u\r\n"), "Duo\n[31mlogin for u");
        assert_eq!(shown(&"x".repeat(5000)).len(), 2000);
    }
}
