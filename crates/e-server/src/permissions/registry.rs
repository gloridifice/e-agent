use super::handlers::Handler;
use crate::backends;
use e_runtime::{BackendId, LaunchPolicy, LivePermissions};

pub(crate) fn registered(backend: BackendId) -> &'static dyn Handler {
    match backend {
        BackendId::Pi => &backends::pi::permission::Handler,
        BackendId::Codex => &backends::codex::permission::Handler,
        BackendId::Claude => &backends::claude::permission::Handler,
        BackendId::Antigravity => &backends::antigravity::permission::Handler,
        BackendId::Cursor => &backends::cursor::permission::Handler,
        BackendId::Dsh => &backends::dsh::permission::Handler,
    }
}

pub(crate) fn launch(backend: BackendId, id: &str) -> LaunchPolicy {
    if registered(backend).native_turn_policy() {
        let id = id.to_owned();
        LaunchPolicy::Managed(LivePermissions::new(move || {
            super::current(&id).effective()
        }))
    } else {
        LaunchPolicy::NativeDefault
    }
}
