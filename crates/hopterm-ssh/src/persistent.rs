//! Opt-in persistence uses one tmux server per UUID. No title, path, profile
//! field, command history or terminal output is ever put into an exec request.
use crate::{
    Event, Events, Outcome,
    connection::{Stream, Transport, Verifier, accepted},
};
use russh::{ChannelMsg, client::Handle};
use std::time::Duration;
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersistentShell {
    /// Start an isolated session. An existing session of this name is an error.
    Create(Uuid),
    /// Attach to a detached session using an already verified host key.
    Attach(Uuid),
}

const VERIFY: &str = "Could not verify the tmux client for this persistent session.";
const BUSY: &str = "This persistent session is already attached to another client.";
const GONE: &str = "Persistent session is gone. Start a new session to continue.";
const MISSING: &str = "tmux is not installed or unavailable on the SSH server.";
const EXEC: &str = "The server refused the tmux command.";
const PROBE: Duration = Duration::from_secs(3);
const MAX_OUTPUT: usize = 8192 + 1;
const MAX_INITIAL: usize = 1024 * 1024;

impl PersistentShell {
    fn name(self) -> String {
        let (Self::Create(id) | Self::Attach(id)) = self;
        format!("hopterm-{}", id.simple())
    }

    fn command(self) -> String {
        let name = self.name();
        let mut command = String::from("exec sh -c 'command -v tmux >/dev/null 2>&1 || exit 127; ");
        if matches!(self, Self::Attach(_)) {
            command.push_str(&format!(r##"tmux -L {name} has-session -t ={name} >/dev/null 2>&1 || exit 44; clients=$(tmux -L {name} list-clients -t ={name} -F "#{{client_pid}}" 2>/dev/null) || exit 44; [ -z "$clients" ] || exit 45; "##));
        }
        // exec keeps the PID. An SSH exec acknowledgement alone would also
        // succeed when the remote shell immediately reports a missing tmux.
        command.push_str(r#"printf "HOPTERM-TMUX %s\n" "$$"; "#);
        command.push_str(&format!("exec tmux -L {name} -f /dev/null "));
        command.push_str(match self {
            Self::Create(_) => "new-session -s ",
            Self::Attach(_) => "attach-session -t =",
        });
        command.push_str(&name);
        command.push('\'');
        command
    }

    fn failure(self, code: u32) -> &'static str {
        match (self, code) {
            (_, 126 | 127) => MISSING,
            (Self::Attach(_), 44) => GONE,
            (Self::Attach(_), 45) => BUSY,
            (Self::Attach(_), _) => "Could not attach to the existing tmux session.",
            (Self::Create(_), _) => {
                "Could not create a new tmux session. Check for an existing session or server restrictions."
            }
        }
    }
}

// Every probe has a deadline and a combined stdout/stderr limit. A partial
// line, an unsuccessful exit or unsolicited output is never a positive proof.
async fn query(session: &Handle<Verifier>, command: &str) -> Option<String> {
    let mut channel = timeout(PROBE, session.channel_open_session())
        .await
        .ok()?
        .ok()?;
    let output = timeout(PROBE, async {
        channel.exec(true, command.as_bytes()).await.ok()?;
        accepted(&mut channel).await.ok()?;
        let mut data = Vec::new();
        let mut status = None;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Data { data: bytes })
                    if data.len() + bytes.len() <= MAX_OUTPUT =>
                {
                    data.extend_from_slice(&bytes);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(ChannelMsg::Eof) => (),
                Some(ChannelMsg::Close) | None => break,
                _ => return None,
            }
        }
        if status != Some(0) || data.pop()? != b'\n' {
            return None;
        }
        String::from_utf8(data).ok()
    })
    .await
    .ok()
    .flatten();
    let _ = timeout(Duration::from_millis(500), channel.close()).await;
    output
}

fn client_pid(line: &[u8]) -> Option<u32> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let digits = line.strip_prefix(b"HOPTERM-TMUX ")?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits)
        .ok()?
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid > 0)
}

async fn verify(session: &Handle<Verifier>, mode: PersistentShell, pid: u32) -> Outcome<()> {
    let name = mode.name();
    let expected = format!("{pid} {name}");
    let command = format!("tmux -L {name} list-clients -F '#{{client_pid}} #{{session_name}}'");
    // The interactive process may still be starting the tmux server.
    for _ in 0..12 {
        if let Some(clients) = query(session, &command).await {
            if clients == expected {
                return Ok(());
            }
            if !clients.is_empty() {
                return Err(if clients.lines().count() > 1 {
                    BUSY
                } else {
                    VERIFY
                });
            }
        }
        sleep(Duration::from_millis(150)).await;
    }
    Err(VERIFY)
}

async fn output(shell: &mut Stream, mode: PersistentShell, buffer: &mut Vec<u8>) -> Outcome<()> {
    match shell.wait().await {
        Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. })
            if buffer.len() + data.len() <= MAX_INITIAL =>
        {
            buffer.extend_from_slice(&data);
            Ok(())
        }
        Some(ChannelMsg::ExitStatus { exit_status }) => Err(mode.failure(exit_status)),
        Some(ChannelMsg::Eof) => Ok(()), // Some servers send status after EOF.
        _ => Err(VERIFY),
    }
}

pub(crate) async fn open(
    session: &Handle<Verifier>,
    shell: &mut Stream,
    mode: PersistentShell,
) -> Outcome<Vec<u8>> {
    shell.exec(true, mode.command()).await.map_err(|_| EXEC)?;
    accepted(shell).await.map_err(|_| EXEC)?;
    let mut initial = Vec::new();
    let pid = loop {
        output(shell, mode, &mut initial).await?;
        if let Some(end) = initial.iter().position(|&b| b == b'\n') {
            let pid = client_pid(&initial[..end]).ok_or(VERIFY)?;
            initial.drain(..=end);
            break pid;
        }
        if initial.len() > 64 {
            return Err(VERIFY);
        }
    };
    // Drain the PTY during the check, preserving the initial screen and any
    // output produced by a running process. No input is sent during setup.
    let check = verify(session, mode, pid);
    tokio::pin!(check);
    loop {
        tokio::select! {
            result = &mut check => {
                result?;
                return Ok(initial);
            }
            result = output(shell, mode, &mut initial) => result?,
        }
    }
}

fn directory(path: &str) -> bool {
    path.len() <= 8192
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && (path == "/"
            || path.strip_prefix('/').is_some_and(|tail| {
                tail.split('/')
                    .all(|s| !matches!(s, "" | "." | "..") && s.len() <= 1024)
            }))
}

/// tmux does not reliably pass OSC 7 through to the outer terminal.
pub(crate) fn follow(
    transport: Transport,
    events: Events,
    mode: PersistentShell,
) -> JoinHandle<()> {
    let name = mode.name();
    let command =
        format!("tmux -L {name} display-message -p -t '={name}:' '#{{pane_current_path}}'");
    tokio::spawn(async move {
        let mut previous = String::new();
        loop {
            if let Some(path) = query(&transport, &command).await
                && directory(&path)
                && previous != path
            {
                previous = path.clone();
                if events.send(Event::PersistentDirectory(path)).is_err() {
                    break;
                }
            }
            sleep(PROBE).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Auth, Config, connect_persistent};

    #[test]
    fn creation_and_attachment_are_distinct_and_isolated() {
        let id = Uuid::from_u128(0x1cebb3cd_e736_4fed_841e_2e7e32a03daf);
        let name = "hopterm-1cebb3cde7364fed841e2e7e32a03daf";
        let create = PersistentShell::Create(id).command();
        let attach = PersistentShell::Attach(id).command();
        assert!(create.ends_with(&format!("-L {name} -f /dev/null new-session -s {name}'")));
        assert!(!create.contains("attach-session") && !create.contains(" -A"));
        assert!(attach.contains(&format!("has-session -t ={name}")));
        assert!(attach.contains(&format!("list-clients -t ={name}")));
        assert!(attach.ends_with(&format!(
            "-L {name} -f /dev/null attach-session -t ={name}'"
        )));
        assert!(!attach.contains("new-session") && !attach.contains(" -d"));
        assert!(attach.contains("[ -z \"$clients\" ] || exit 45"));
        assert_ne!(attach, PersistentShell::Attach(Uuid::new_v4()).command());
    }

    #[test]
    fn attach_never_prompts_for_a_new_key() {
        let session = connect_persistent(
            Config {
                host: String::new(),
                port: 0,
                user: String::new(),
                auth: Auth::Password(String::new()),
                known_fingerprint: None,
                cols: 80,
                rows: 24,
                monitor: false,
                shell_integration: false,
            },
            PersistentShell::Attach(Uuid::new_v4()),
        );
        assert!(
            matches!(session.rx.recv_timeout(PROBE), Ok(Event::Error(e)) if e.contains("known host key"))
        );
        assert!(matches!(session.rx.recv_timeout(PROBE), Ok(Event::Closed)));
    }

    #[test]
    fn strict_startup_marker_and_explicit_failures() {
        assert_eq!(client_pid(b"HOPTERM-TMUX 17\r"), Some(17));
        assert_eq!(client_pid(b"HOPTERM-TMUX 314"), Some(314));
        for bad in [
            "",
            "17",
            "HOPTERM-TMUX 0",
            "HOPTERM-TMUX -1",
            "HOPTERM-TMUX 4 7",
            "HOPTERM-TMUX 4294967296",
        ] {
            assert_eq!(client_pid(bad.as_bytes()), None);
        }
        let attach = PersistentShell::Attach(Uuid::new_v4());
        assert_eq!(attach.failure(44), GONE);
        assert_eq!(attach.failure(45), BUSY);
        assert_eq!(attach.failure(127), MISSING);
    }

    #[test]
    fn directory_updates_require_single_absolute_sftp_paths() {
        for good in ["/", "/srv/project", "/a b/東京", "/trailing space "] {
            assert!(directory(good));
        }
        for bad in [
            "",
            "relative",
            "../up",
            "/../etc",
            "/a/.",
            "//a",
            "/a//b",
            "/srv\n/etc",
            "/new\r",
            "/a\\b",
            &format!("/{}", "a".repeat(1025)),
        ] {
            assert!(!directory(bad));
        }
    }
}
