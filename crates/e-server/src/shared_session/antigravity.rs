use std::path::PathBuf;

use e_runtime::{BackendId, Binding, HostMcpServer, RuntimeHandle};

use super::continuation::Parent;
use crate::{delegation::NativeLaunch, storage::Conversation};

pub(super) struct Plan {
    pub parent: Parent,
    pub history_tools: bool,
}

impl Plan {
    pub fn open(
        parent: Parent,
        lease: &Conversation,
        executable: Option<PathBuf>,
        binding: Binding,
        host_mcp: HostMcpServer,
        prompts: crate::prompts::Inputs,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let factory = NativeLaunch::antigravity_factory(
            executable,
            Some(prompts.for_backend(BackendId::Antigravity)),
            Some(&host_mcp),
        )?;
        let mut request = parent.request(lease, binding);
        request.host_mcp = Some(host_mcp);
        let worker = factory.open_shared_dispatch(request, parent.continuity())?;
        Ok((
            Self {
                parent,
                history_tools: false,
            },
            worker,
        ))
    }
}
