use std::path::{Path, PathBuf};

use e_runtime::{BackendId, Binding, RuntimeError, RuntimeErrorKind, RuntimeHandle};

pub(super) use crate::backends::cursor::{SelectedWorkspace, TrustProof};

use super::continuation::Parent;
use crate::{
    backends::cursor::{self, Retry},
    storage::Conversation,
};

pub(super) struct Plan {
    pub parent: Parent,
    pub bridge: tokio::sync::oneshot::Receiver<Option<crate::delegation::Bridge>>,
    review: tokio::sync::oneshot::Receiver<Retry>,
    retry: Option<Retry>,
}

impl Plan {
    pub async fn open(
        parent: Parent,
        lease: &Conversation,
        executable: Option<PathBuf>,
        binding: Binding,
        guidance: crate::prompts::Inputs,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let (endpoint, bridge) = super::parent_mcp(BackendId::Cursor, guidance);
        let continuity = match parent.continuity() {
            Some(scope) => Some((scope, lease.cursor_session_dir().await?)),
            None => None,
        };
        let (worker, review) = cursor::open_shared_dispatch(
            executable,
            parent.request(lease, binding),
            Some(endpoint),
            continuity,
        )?;
        Ok((
            Self {
                parent,
                bridge,
                review,
                retry: None,
            },
            worker,
        ))
    }

    pub fn review_trust(&mut self) -> anyhow::Result<String> {
        anyhow::ensure!(
            !self.parent.restoring(),
            "A restored session cannot grant workspace trust"
        );
        let retry = self
            .review
            .try_recv()
            .map_err(|_| anyhow::anyhow!("Cursor workspace trust evidence is unavailable"))?;
        let workspace = retry.workspace();
        self.retry = Some(retry);
        Ok(workspace)
    }

    pub async fn trust(&mut self, cwd: &Path) -> Result<TrustProof, RuntimeError> {
        let retry = self.retry.take().ok_or_else(|| {
            RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Cursor workspace trust is no longer pending",
            )
        })?;
        retry.start(cwd).await
    }
}
