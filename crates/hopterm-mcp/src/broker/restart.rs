//! Exactly one fixed systemd operation. Only validated policy fields reach
//! the prompt or the remote command. No caller-supplied flags or approval.
use super::{Broker, DENIED, Host, LIMIT, read_local, run};
use crate::approval::{self, Question};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{sync::Semaphore, time::timeout};

static SINGLE_ACTION: Semaphore = Semaphore::const_new(1);
static LAST_PROMPT: Mutex<Option<Instant>> = Mutex::new(None);
const BUSY: &str = "Another approval is pending or was requested recently";
const CHANGED: &str = "Policy or identity changed. Restart the broker.";
const UNCERTAIN: &str = "Restart not confirmed. Check service state before retrying.";

struct Restart<'a> {
    ssh: &'a Path,
    host: &'a Host,
    unit: &'a str,
}

impl Broker {
    fn plan(&self, alias: &str, service: &str) -> Result<Restart<'_>, &'static str> {
        let (ssh, host) = self.lookup(alias)?;
        let unit = host
            .restart_user_services
            .iter()
            .find(|s| *s == service)
            .ok_or(DENIED)?;
        Ok(Restart { ssh, host, unit })
    }

    pub async fn restart(&self, alias: &str, service: &str) -> Result<Value, &'static str> {
        let task = self.plan(alias, service)?;
        let _permit = SINGLE_ACTION.try_acquire().map_err(|_| BUSY)?;
        {
            let mut last = LAST_PROMPT.lock().map_err(|_| BUSY)?;
            if last.is_some_and(|t| t.elapsed() < approval::DEADLINE) {
                return Err(BUSY);
            }
            *last = Some(Instant::now());
        }
        let identity = read_local(&task.host.identity, LIMIT, false)?;
        let question = Question::new(
            &task.host.alias,
            &task.host.host,
            &task.host.user,
            task.host.port,
            task.unit,
        );
        task.execute(
            approval::confirm(question),
            approval::DEADLINE,
            async |command| {
                if Self::load()?.0 != self.0
                    || read_local(&task.host.identity, LIMIT, false)? != identity
                {
                    return Err(CHANGED);
                }
                eprintln!("HopTerm MCP user restart approved once");
                run(task.ssh, task.host, command)
                    .await
                    .map_err(|_| UNCERTAIN)
            },
        )
        .await
    }
}

impl Restart<'_> {
    async fn execute(
        &self,
        confirmation: impl Future<Output = Result<(), &'static str>>,
        deadline: Duration,
        send: impl AsyncFnOnce(&str) -> Result<String, &'static str>,
    ) -> Result<Value, &'static str> {
        let start = Instant::now();
        if !matches!(timeout(deadline, confirmation).await, Ok(Ok(())))
            || start.elapsed() >= deadline
        {
            eprintln!("HopTerm MCP user restart withheld");
            return Err(approval::DENIED);
        }
        let command = format!(
            "/usr/bin/systemctl --user --no-ask-password --no-pager restart -- {}",
            self.unit
        );
        let result = send(&command).await?;
        if !result.trim().is_empty() {
            return Err(UNCERTAIN);
        }
        eprintln!("HopTerm MCP user restart completed");
        Ok(json!({
            "action": "restart_user_service", "alias": self.host.alias,
            "service": self.unit, "result": "completed"
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::Policy;
    use std::sync::Arc;

    fn policy() -> Broker {
        let ssh = if cfg!(windows) {
            "C:/OpenSSH/ssh.exe"
        } else {
            "/usr/bin/ssh"
        };
        let key = if cfg!(windows) {
            "C:/test/id.pub"
        } else {
            "/test/id.pub"
        };
        let config = json!({"ssh":ssh, "hosts":[{
            "alias":"lab", "host":"host.invalid", "user":"worker", "port":22, "identity":key,
            "services":["read.service"],"restart_user_services":["worker.service"]
        }]});
        Broker(Some(Arc::new(
            Policy::parse(&serde_json::to_vec(&config).unwrap()).unwrap(),
        )))
    }

    #[tokio::test]
    async fn each_validated_request_needs_a_new_approval() {
        let broker = policy();
        assert!(broker.restart_enabled());
        for name in [
            "read.service",
            "worker.service;id",
            "worker.*",
            "worker",
            "Worker.service",
        ] {
            assert!(broker.plan("lab", name).is_err());
        }
        assert!(broker.plan("other", "worker.service").is_err());
        let task = broker.plan("lab", "worker.service").unwrap();
        let mut calls = 0;
        let result = task.execute(async { Ok(()) }, approval::DEADLINE, async |command| {
            calls += 1;
            assert_eq!(command, "/usr/bin/systemctl --user --no-ask-password --no-pager restart -- worker.service");
            Ok(String::new())
        }).await.unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            result,
            json!({"action":"restart_user_service","alias":"lab","service":"worker.service","result":"completed"})
        );
        async fn never(_: &str) -> Result<String, &'static str> {
            panic!("unapproved operation")
        }
        assert_eq!(
            task.execute(async { Err("closed") }, approval::DEADLINE, never)
                .await,
            Err(approval::DENIED)
        );
        assert_eq!(
            task.execute(std::future::pending(), Duration::from_millis(1), never)
                .await,
            Err(approval::DENIED)
        );
        assert_eq!(
            task.execute(async { Ok(()) }, Duration::ZERO, never).await,
            Err(approval::DENIED)
        );
        assert_eq!(
            task.execute(async { Ok(()) }, approval::DEADLINE, async |_| Ok(
                "private output".into()
            ))
            .await,
            Err(UNCERTAIN)
        );
    }
}
