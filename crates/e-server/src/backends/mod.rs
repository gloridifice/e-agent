pub mod antigravity;
pub(crate) mod claude;
pub mod codex;
pub(crate) mod cursor;
pub mod dsh;
pub mod pi;

#[cfg(test)]
mod tool_contract;

use crate::delegation::Bridge;
use e_runtime::{BackendId, RuntimeError, RuntimeErrorKind};
use tokio::sync::oneshot;

// A fresh candidate per native handshake, including a reviewed Cursor restart.
pub(crate) struct ParentMcp {
    backend: BackendId,
    guidance: Guidance,
    ready: oneshot::Sender<Option<Bridge>>,
}

impl ParentMcp {
    pub(crate) fn new(
        backend: BackendId,
        guidance: Guidance,
    ) -> (Self, oneshot::Receiver<Option<Bridge>>) {
        let (ready, receiver) = oneshot::channel();
        (
            Self {
                backend,
                guidance,
                ready,
            },
            receiver,
        )
    }

    async fn candidate(&self) -> Result<Bridge, RuntimeError> {
        Bridge::shared_mcp(self.backend).await.map_err(|_| {
            RuntimeError::new(
                RuntimeErrorKind::Transport,
                "Could not start the application tool bridge",
            )
        })
    }

    fn guidance(&self, enabled: bool) -> Result<Vec<String>, RuntimeError> {
        (self.guidance)(enabled).map_err(|msg| RuntimeError::new(RuntimeErrorKind::Rejected, msg))
    }

    fn confirm(self, bridge: Option<Bridge>) -> Result<(), RuntimeError> {
        self.ready.send(bridge).map_err(|_| {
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
