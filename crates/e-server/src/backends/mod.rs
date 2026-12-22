pub mod antigravity;
pub(crate) mod claude;
pub mod codex;
pub(crate) mod cursor;
pub mod dsh;
pub mod pi;

#[cfg(test)]
mod tool_contract;

use e_runtime::{HostMcpServer, RuntimeError, RuntimeErrorKind};
use futures_util::future::BoxFuture;
use tokio::sync::oneshot;

pub(crate) fn readiness_timeout(backend: e_runtime::BackendId) -> std::time::Duration {
    std::time::Duration::from_secs(match backend {
        e_runtime::BackendId::Dsh => 90,
        _ => 30,
    })
}

type StartCandidate<T> =
    dyn Fn() -> BoxFuture<'static, std::io::Result<McpCandidate<T>>> + Send + Sync;

// A fresh candidate per native handshake, including a reviewed Cursor restart.
pub(crate) struct ParentMcp<T> {
    start: Box<StartCandidate<T>>,
    guidance: Guidance,
    ready: oneshot::Sender<Option<T>>,
}

pub(crate) struct McpCandidate<T> {
    owner: T,
    host: fn(&T) -> HostMcpServer,
    tools: fn(&T) -> Vec<String>,
    listed: fn(&T) -> bool,
}

impl<T> McpCandidate<T> {
    pub(crate) fn new(
        owner: T,
        host: fn(&T) -> HostMcpServer,
        tools: fn(&T) -> Vec<String>,
        listed: fn(&T) -> bool,
    ) -> Self {
        Self {
            owner,
            host,
            tools,
            listed,
        }
    }

    fn host_mcp(&self) -> HostMcpServer {
        (self.host)(&self.owner)
    }

    fn tool_names(&self) -> Vec<String> {
        (self.tools)(&self.owner)
    }

    fn listed(&self) -> bool {
        (self.listed)(&self.owner)
    }
}

impl<T> ParentMcp<T> {
    pub(crate) fn new<F>(
        guidance: Guidance,
        start: impl Fn() -> F + Send + Sync + 'static,
    ) -> (Self, oneshot::Receiver<Option<T>>)
    where
        F: std::future::Future<Output = std::io::Result<McpCandidate<T>>> + Send + 'static,
    {
        let (ready, receiver) = oneshot::channel();
        (
            Self {
                start: Box::new(move || Box::pin(start())),
                guidance,
                ready,
            },
            receiver,
        )
    }

    async fn candidate(&self) -> Result<McpCandidate<T>, RuntimeError> {
        (self.start)().await.map_err(|_| {
            RuntimeError::new(
                RuntimeErrorKind::Transport,
                "Could not start the application tool bridge",
            )
        })
    }

    fn guidance(&self, enabled: bool) -> Result<Vec<String>, RuntimeError> {
        (self.guidance)(enabled).map_err(|msg| RuntimeError::new(RuntimeErrorKind::Rejected, msg))
    }

    fn confirm(self, bridge: Option<McpCandidate<T>>) -> Result<(), RuntimeError> {
        self.ready
            .send(bridge.map(|candidate| candidate.owner))
            .map_err(|_| {
                RuntimeError::new(
                    RuntimeErrorKind::Rejected,
                    "Application tool binding retired",
                )
            })
    }
}

// The native handshake determines whether host tools are available.
pub(crate) type Guidance =
    std::sync::Arc<dyn Fn(bool) -> Result<Vec<String>, &'static str> + Send + Sync>;

fn http_mcp(mcp: &e_runtime::HostMcpServer) -> serde_json::Value {
    serde_json::json!({
        "type":"http", "name":mcp.name, "url":mcp.url,
        "headers":[{"name":"Authorization","value":format!("Bearer {}", mcp.bearer_token)}]
    })
}

pub(crate) const REVIEW_DECLINED: &str = "native-review-declined";

fn review_declined(reason: &'static str) -> e_runtime::agent::InteractionEvent {
    e_runtime::agent::InteractionEvent::Error {
        code: REVIEW_DECLINED.into(),
        message: format!("Permission automatically declined: {reason}. No approval was granted."),
    }
}

fn detach_pane_context(command: &mut tokio::process::Command) {
    for key in [
        "HERDR_ENV",
        "HERDR_PANE_ID",
        "HERDR_TAB_ID",
        "HERDR_WORKSPACE_ID",
        "HERDR_SOCKET_PATH",
        "HERDR_BIN_PATH",
    ] {
        command.env_remove(key);
    }
}
