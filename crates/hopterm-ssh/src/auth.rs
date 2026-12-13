//! Authentication requests belong to one verified connection and one round.
//! Replies use private one-shot channels, never ordinary terminal input.
use crate::{Auth, Event, Events, Outcome, connection::Verifier};
use russh::{
    MethodKind,
    client::{self, AuthResult, KeyboardInteractiveAuthResponse as Step},
    keys::{
        self, HashAlg, PrivateKeyWithHashAlg,
        agent::{AgentIdentity, client::AgentClient},
    },
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};
use zeroize::Zeroizing;

const MAX_ROUNDS: usize = 12;
const MAX_PROMPTS: usize = 8;
const MAX_ANSWER: usize = 4096;
const CANCELLED: &str = "SSH sign-in cancelled";
const REJECTED: &str = "SSH authentication rejected";
const EXPIRED: &str = "SSH sign-in prompt expired";
const INVALID: &str = "Invalid SSH sign-in response";

#[derive(Debug)]
pub struct Identity {
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
    pub certificate: bool,
}

#[derive(Debug)]
pub struct Prompt {
    pub label: String,
    pub echo: bool,
}

#[derive(Debug)]
pub enum AuthQuestion {
    Agent(Vec<Identity>),
    Interactive {
        round: usize,
        title: String,
        instructions: String,
        prompts: Vec<Prompt>,
    },
}

enum Response {
    Choose(usize),
    Answer(Vec<Zeroizing<String>>),
}

/// A challenge can be consumed only once. Dropping it cancels the login.
pub struct AuthRequest {
    question: AuthQuestion,
    reply: oneshot::Sender<Response>,
}

impl std::fmt::Debug for AuthRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthRequest").finish_non_exhaustive()
    }
}

impl AuthRequest {
    pub fn question(&self) -> &AuthQuestion {
        &self.question
    }
    pub fn expired(&self) -> bool {
        self.reply.is_closed()
    }
    pub fn choose(self, index: usize) -> Outcome<()> {
        if !matches!(self.question, AuthQuestion::Agent(ref ids) if index < ids.len()) {
            return Err(INVALID);
        }
        self.reply
            .send(Response::Choose(index))
            .map_err(|_| EXPIRED)
    }
    pub fn answer(self, answers: Vec<Zeroizing<String>>) -> Outcome<()> {
        let AuthQuestion::Interactive { prompts, .. } = &self.question else {
            return Err(INVALID);
        };
        if answers.len() != prompts.len()
            || answers
                .iter()
                .any(|s| s.len() > MAX_ANSWER || s.contains(['\r', '\n', '\0']))
            || prompts
                .iter()
                .zip(&answers)
                .any(|(p, a)| p.label.is_empty() && !a.is_empty())
        {
            return Err(INVALID);
        }
        self.reply
            .send(Response::Answer(answers))
            .map_err(|_| EXPIRED)
    }
}

async fn ask(events: &Events, question: AuthQuestion) -> Outcome<Response> {
    let (reply, result) = oneshot::channel();
    events.send(Event::Authentication(AuthRequest { question, reply }))?;
    timeout(Duration::from_secs(120), result)
        .await
        .map_err(|_| EXPIRED)?
        .map_err(|_| CANCELLED)
}

// Treat prompt text as untrusted even though the transport is authenticated.
// Refuse oversized text rather than silently hiding the end of an instruction.
fn display(text: &str, max: usize) -> Outcome<String> {
    if text.len() > max {
        return Err("SSH authentication message too long");
    }
    Ok(text.replace(|c:char| c.is_control() ||
        matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'), " "))
}

async fn pick(mut identities: Vec<AgentIdentity>, events: &Events) -> Outcome<AgentIdentity> {
    match identities.len() {
        0 => return Err("The SSH agent has no identities"),
        1 => return Ok(identities.remove(0)),
        2..=128 => (),
        _ => return Err("Too many SSH identities. Load at most 128 keys."),
    }
    let choices = identities
        .iter()
        .map(|identity| {
            let key = identity.public_key();
            Identity {
                algorithm: key.algorithm().to_string(),
                fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                comment: display(identity.comment(), 256).unwrap_or_default(),
                certificate: matches!(identity, AgentIdentity::Certificate { .. }),
            }
        })
        .collect();
    let Response::Choose(index) = ask(events, AuthQuestion::Agent(choices)).await? else {
        return Err(INVALID);
    };
    // Use the exact identity reviewed. Never refetch by position or try every
    // key against the server, which could exhaust its failed-login budget.
    identities.into_iter().nth(index).ok_or(INVALID)
}

async fn interactive(
    session: &mut client::Handle<Verifier>,
    user: &str,
    events: &Events,
) -> Outcome<()> {
    let mut step = session
        .authenticate_keyboard_interactive_start(user, None)
        .await
        .map_err(|_| "Cannot start keyboard-interactive authentication")?;
    let mut round = 0;
    loop {
        match step {
            Step::Success => return Ok(()),
            Step::Failure { .. } => return Err(REJECTED),
            Step::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                round += 1;
                if round > MAX_ROUNDS || prompts.len() > MAX_PROMPTS {
                    return Err("Too many SSH sign-in prompts");
                }
                let prompts = prompts
                    .into_iter()
                    .map(|p| {
                        Ok(Prompt {
                            label: display(&p.prompt, 1024)?,
                            echo: p.echo,
                        })
                    })
                    .collect::<Outcome<Vec<_>>>()?;
                let answers = if prompts.is_empty() && name.is_empty() && instructions.is_empty() {
                    Vec::new()
                } else {
                    let question = AuthQuestion::Interactive {
                        round,
                        title: display(&name, 256)?,
                        instructions: display(&instructions, 4096)?,
                        prompts,
                    };
                    let Response::Answer(answers) = ask(events, question).await? else {
                        return Err(INVALID);
                    };
                    answers
                        .into_iter()
                        .map(|mut a| std::mem::take(&mut *a))
                        .collect()
                };
                step = session
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|_| "Keyboard-interactive exchange failed")?;
            }
        }
    }
}

pub(crate) async fn authenticate(
    session: &mut client::Handle<Verifier>,
    user: &str,
    auth: Auth,
    events: &Events,
) -> Outcome<()> {
    let result = match auth {
        Auth::Interactive => return interactive(session, user, events).await,
        Auth::Password(password) => session
            .authenticate_password(user, password)
            .await
            .map_err(|_| "SSH password authentication failed")?,
        Auth::KeyFile { path, passphrase } => {
            let passphrase = passphrase.map(Zeroizing::new);
            let key = tokio::task::spawn_blocking(move || {
                keys::load_secret_key(path, passphrase.as_ref().map(|p| p.as_str()))
            })
            .await
            .map_err(|_| "Key reader failed")?
            .map_err(|_| "Could not open or decrypt the SSH key")?;
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(|_| "SSH key negotiation failed")?
                .flatten();
            session
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|_| "SSH key authentication failed")?
        }
        Auth::Agent => {
            #[cfg(unix)]
            let agent = AgentClient::connect_env().await;
            #[cfg(windows)]
            let agent = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await;
            let mut agent = agent.map_err(|_| "Could not connect to the OpenSSH agent")?;
            if let Some(binding) = session.agent_session_binding() {
                // Older and third-party agents may not implement this optional extension.
                let _ = agent.bind_session(binding, false).await;
            }
            let identities = agent
                .request_identities()
                .await
                .map_err(|_| "Could not read agent identities")?;
            let id = pick(identities, events).await?;
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(|_| "SSH key negotiation failed")?
                .flatten();
            match id {
                AgentIdentity::PublicKey { key, .. } => {
                    session
                        .authenticate_publickey_with(user, key, hash, &mut agent)
                        .await
                }
                AgentIdentity::Certificate { certificate, .. } => {
                    session
                        .authenticate_certificate_with(user, certificate, hash, &mut agent)
                        .await
                }
            }
            .map_err(|_| "SSH agent authentication failed")?
        }
    };
    match result {
        AuthResult::Success => Ok(()),
        AuthResult::Failure {
            partial_success: true,
            remaining_methods,
        } if remaining_methods.contains(&MethodKind::KeyboardInteractive) => {
            interactive(session, user, events).await
        }
        AuthResult::Failure {
            partial_success: true,
            ..
        } => Err("The server requires another sign-in method that HopTerm cannot provide."),
        AuthResult::Failure { .. } => Err(REJECTED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn identity(comment: &str) -> AgentIdentity {
        let private = keys::PrivateKey::random(&mut rand::rng(), keys::Algorithm::Ed25519).unwrap();
        AgentIdentity::PublicKey {
            key: private.public_key().clone(),
            comment: comment.to_owned(),
        }
    }

    #[tokio::test]
    async fn agent_chooser_only_offers_the_exact_reviewed_key() {
        let (tab, _, events) = Session::channels();
        let second = identity("second\nidentity");
        let fingerprint = second.public_key().fingerprint(HashAlg::Sha256);
        let (result, ()) = tokio::join!(
            biased;
            pick(vec![identity("first"),second],&events),
            async {
                let Event::Authentication(request)=tab.rx.try_recv().unwrap() else {panic!()};
                let AuthQuestion::Agent(choices)=request.question() else {panic!()};
                assert_eq!(choices[1].fingerprint,fingerprint.to_string());
                assert_eq!(choices[1].comment,"second identity");
                request.choose(1).unwrap();
            }
        );
        assert_eq!(
            result.unwrap().public_key().fingerprint(HashAlg::Sha256),
            fingerprint
        );
        assert!(pick(vec![], &events).await.is_err());
        assert!(pick(vec![identity("only")], &events).await.is_ok());
        assert!(tab.rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn invalid_or_declined_selection_ends_the_exchange() {
        let (tab, _, events) = Session::channels();
        for decline in [true, false] {
            let (result, ()) = tokio::join!(
                biased;
                pick(vec![identity("one"),identity("two")],&events),
                async {
                    let Event::Authentication(request)=tab.rx.try_recv().unwrap() else {panic!()};
                    if !decline {assert!(request.choose(2).is_err());}
                }
            );
            assert!(result.is_err());
            assert!(tab.rx.try_recv().is_err());
        }
    }
}
