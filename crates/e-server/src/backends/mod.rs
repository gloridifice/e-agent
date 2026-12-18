pub mod antigravity;
pub(crate) mod claude;
pub mod codex;
pub(crate) mod cursor;
pub mod dsh;
pub mod pi;

// Each adapter selects its typed handler. Erase the request type only for service-wide dispatch.
pub(crate) fn permission_handler(
    backend: e_runtime::BackendId,
) -> &'static dyn crate::permissions::Handler {
    use e_runtime::BackendId;
    match backend {
        BackendId::Pi => &pi::PermissionHandler,
        BackendId::Codex => &codex::PermissionHandler,
        BackendId::Claude => &claude::PermissionHandler,
        BackendId::Antigravity => &antigravity::PermissionHandler,
        BackendId::Cursor => &cursor::PermissionHandler,
        BackendId::Dsh => &dsh::PermissionHandler,
    }
}

#[cfg(test)]
mod tool_contract;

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
