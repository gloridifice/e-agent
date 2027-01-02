use std::path::PathBuf;

mod parent;
pub(super) use parent::Parent;

#[derive(Debug)]
pub(super) struct StaleContinuation;

impl std::fmt::Display for StaleContinuation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Native continuation could not be verified; nothing was sent")
    }
}

impl std::error::Error for StaleContinuation {}

pub(super) async fn workspace_identity(path: PathBuf) -> Option<String> {
    tokio::task::spawn_blocking(move || crate::storage::directory_identity(&path).ok())
        .await
        .ok()
        .flatten()
}

pub(super) fn unsafe_suffix(error: &crate::storage::Error) -> bool {
    matches!(
        error,
        crate::storage::Error::ContextModelBudget | crate::storage::Error::ContextTransportCapacity
    )
}
