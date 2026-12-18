pub mod antigravity;
pub(crate) mod claude;
pub mod codex;
pub(crate) mod cursor;
pub mod dsh;
pub mod pi;

#[cfg(test)]
mod tool_contract;

// ACP learns whether host tools are available only after the native handshake.
pub(crate) type Guidance =
    std::sync::Arc<dyn Fn(bool) -> Result<Vec<String>, &'static str> + Send + Sync>;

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
