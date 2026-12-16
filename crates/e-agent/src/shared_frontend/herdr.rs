use std::{
    ffi::OsString,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use e_runtime::{prompt_queue::SubmissionPhase, BackendId};
use tokio::{process::Command, sync::watch, task::JoinHandle};

use super::Client;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Unknown,
    Idle,
    Working,
    Blocked(&'static str),
}

impl Client {
    pub(super) fn herdr_status(&self) -> Status {
        if self.subscription.is_none() {
            return Status::Unknown;
        }
        if self.workspace_trust.is_some() {
            return Status::Blocked("Waiting for workspace trust");
        }
        if self.confirming_recovery() {
            return Status::Blocked("Waiting for recovery confirmation");
        }
        let state = self.state.lock().unwrap();
        if state.interaction.approval.is_some() {
            return Status::Blocked("Waiting for approval");
        }
        if self.question.is_some() || state.interaction.question.is_some() {
            return Status::Blocked("Waiting for an answer");
        }
        if let Some(message) = self.children.pending_reason() {
            return Status::Blocked(message);
        }
        if self.local_shell_busy()
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.prompt.is_some())
            || self.queued.first().is_some_and(|entry| {
                !matches!(
                    entry.phase,
                    SubmissionPhase::Failed | SubmissionPhase::Uncertain
                )
            })
            || !state.is_agent_idle()
            || state.session.has_active_delegated_tasks()
        {
            Status::Working
        } else if self
            .queued
            .first()
            .is_some_and(|entry| entry.phase == SubmissionPhase::Uncertain)
            || self.binding.is_some()
                && match self.backend {
                    BackendId::Dsh => state.extension_statuses.contains_key("dsh-shared-delivery"),
                    BackendId::Antigravity => state
                        .extension_statuses
                        .contains_key("antigravity-settlement"),
                    _ => false,
                }
        {
            Status::Unknown
        } else {
            Status::Idle
        }
    }
}

pub(super) struct Reporter {
    status: watch::Sender<Status>,
    worker: JoinHandle<()>,
}

impl Reporter {
    pub fn from_env() -> Option<Self> {
        if std::env::var("HERDR_ENV").as_deref() != Ok("1") {
            return None;
        }
        let env = |key| std::env::var_os(key).filter(|value| !value.is_empty());
        let endpoint = Endpoint {
            executable: env("HERDR_BIN_PATH")?,
            socket: env("HERDR_SOCKET_PATH")?,
            pane: env("HERDR_PANE_ID")?,
        };
        let (status, updates) = watch::channel(Status::Unknown);
        Some(Self {
            status,
            worker: tokio::spawn(endpoint.run(updates)),
        })
    }

    pub fn report(&self, status: Status) {
        self.status.send_if_modified(|current| {
            if *current == status {
                return false;
            }
            *current = status;
            true
        });
    }

    pub async fn shutdown(self) {
        drop(self.status);
        let _ = self.worker.await;
    }
}

struct Endpoint {
    executable: OsString,
    socket: OsString,
    pane: OsString,
}

impl Endpoint {
    async fn run(self, mut updates: watch::Receiver<Status>) {
        let mut seq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_micros()).ok())
            .unwrap_or_default();
        let mut acknowledged = None;
        let initial_delay = Duration::from_millis(250);
        let mut retry_delay = initial_delay;
        while updates.has_changed().is_ok() {
            let status = *updates.borrow_and_update();
            if acknowledged != Some(status) {
                seq = seq.saturating_add(1);
                if self.send(Some(status), seq).await {
                    acknowledged = Some(status);
                    retry_delay = initial_delay;
                } else {
                    acknowledged = None;
                    tokio::select! {
                        changed = updates.changed() => {
                            if changed.is_err() { break; }
                            retry_delay = initial_delay;
                        }
                        _ = tokio::time::sleep(retry_delay) => {
                            retry_delay = (retry_delay * 2).min(Duration::from_secs(8));
                        }
                    }
                    continue;
                }
            }
            if updates.changed().await.is_err() {
                break;
            }
        }
        let _ = self.send(None, seq.saturating_add(1)).await;
    }

    async fn send(&self, status: Option<Status>, seq: u64) -> bool {
        let mut command = Command::new(&self.executable);
        command
            .arg("pane")
            .arg(if status.is_some() {
                "report-agent"
            } else {
                "release-agent"
            })
            .arg(&self.pane)
            .args(["--source", "custom:e", "--agent", "e", "--seq"])
            .arg(seq.to_string())
            .env("HERDR_SOCKET_PATH", &self.socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(status) = status {
            command.args([
                "--state",
                match status {
                    Status::Unknown => "unknown",
                    Status::Idle => "idle",
                    Status::Working => "working",
                    Status::Blocked(_) => "blocked",
                },
            ]);
            if let Status::Blocked(message) = status {
                command.args(["--message", message]);
            }
        }
        #[cfg(windows)]
        command.creation_flags(winapi::um::winbase::CREATE_NO_WINDOW);
        matches!(tokio::time::timeout(Duration::from_secs(1), command.status()).await, Ok(Ok(status)) if status.success())
    }
}
