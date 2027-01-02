use std::path::PathBuf;

use e_runtime::{BackendId, Binding, RuntimeHandle};

use super::continuation::Parent;
use crate::{backends::claude::ClaudeFactory, storage::Conversation};

pub(super) struct Plan {
    pub parent: Parent,
    pub bridge: tokio::sync::oneshot::Receiver<Option<crate::delegation::Bridge>>,
}

impl Plan {
    pub fn open(
        parent: Parent,
        lease: &Conversation,
        executable: Option<PathBuf>,
        binding: Binding,
        guidance: crate::prompts::Inputs,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let (endpoint, bridge) = super::parent_mcp(BackendId::Claude, guidance);
        let worker = ClaudeFactory { executable }.open_shared_dispatch(
            parent.request(lease, binding),
            Some((endpoint, crate::delegation::mcp_stdio::helper)),
            parent.continuity(),
        )?;
        Ok((Self { parent, bridge }, worker))
    }
}
