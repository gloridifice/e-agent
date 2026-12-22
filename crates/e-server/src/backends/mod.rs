pub(crate) use e_adapter_antigravity as antigravity;
pub(crate) use e_adapter_claude as claude;
pub(crate) use e_adapter_codex as codex;
pub(crate) use e_adapter_cursor as cursor;
pub(crate) use e_adapter_dsh as dsh;
pub(crate) use e_adapter_pi as pi;
pub(crate) use e_agent_adapter::{mcp::Guidance, permission::REVIEW_DECLINED};

#[cfg(test)]
mod tool_contract;

pub(crate) fn readiness_timeout(backend: e_runtime::BackendId) -> std::time::Duration {
    std::time::Duration::from_secs(match backend {
        e_runtime::BackendId::Dsh => 90,
        _ => 30,
    })
}
