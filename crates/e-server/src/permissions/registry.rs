use crate::backends;
use e_agent_adapter::permission::Handler;
use e_runtime::{BackendId, LaunchPolicy, LivePermissions};

pub(crate) fn registered(backend: BackendId) -> &'static dyn Handler {
    match backend {
        BackendId::Pi => backends::pi::PERMISSION_HANDLER,
        BackendId::Codex => backends::codex::PERMISSION_HANDLER,
        BackendId::Claude => backends::claude::PERMISSION_HANDLER,
        BackendId::Antigravity => backends::antigravity::PERMISSION_HANDLER,
        BackendId::Cursor => backends::cursor::PERMISSION_HANDLER,
        BackendId::Dsh => backends::dsh::PERMISSION_HANDLER,
        BackendId::Omp => backends::omp::PERMISSION_HANDLER,
    }
}

pub(crate) fn launch(backend: BackendId, id: &str) -> LaunchPolicy {
    if registered(backend).native_turn_policy() {
        let policy = super::Policy::session(id);
        LaunchPolicy::Managed(LivePermissions::new(move || policy.snapshot().level()))
    } else {
        LaunchPolicy::NativeDefault
    }
}
