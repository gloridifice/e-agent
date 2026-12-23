use super::*;
use e_runtime::mcp::{McpEvent, McpOperation, McpPatch, McpRequest};

pub(super) struct Operation {
    pub(super) operation: OperationId,
    continuations: Vec<(OperationId, e_runtime::operation::Revoker, bool)>,
    client: u64,
    generation: u64,
    binding: Binding,
    local_id: String,
    wire_id: String,
    cancelled: bool,
    finished: bool,
    prompt: Option<String>,
    link: Option<String>,
    pub(super) deadline: Instant,
}

impl Actor {
    pub(super) async fn mcp_request(
        &mut self,
        client: u64,
        mut request: McpRequest,
    ) -> anyhow::Result<()> {
        let binding = self
            .binding()
            .context("MCP management requires an attached agent")?;
        ensure!(
            valid_label(request.id(), 96),
            "Invalid MCP request identity"
        );
        if request.is_continuation() {
            let owner = self
                .operations
                .mcp_mut()
                .filter(|owner| {
                    owner.client == client
                        && self.subscriptions.owns(client, owner.generation)
                        && owner.binding == binding
                        && owner.local_id == request.id()
                        && !owner.cancelled
                        && !owner.finished
                })
                .context("MCP request is no longer owned by this controller")?;
            let (cancel, reply) = match &request {
                McpRequest::OpenUrl { url, .. } => {
                    ensure!(
                        owner.link.as_ref() == Some(url),
                        "No matching MCP authorization link"
                    );
                    (false, false)
                }
                McpRequest::Reply {
                    prompt_id, value, ..
                } => {
                    ensure!(
                        owner.prompt.as_ref() == Some(prompt_id) && value.len() <= 16 * 1024,
                        "No matching MCP callback, or callback exceeds its limit"
                    );
                    (false, true)
                }
                McpRequest::Cancel { .. } => (true, false),
                _ => unreachable!(),
            };
            request.set_id(owner.wire_id.clone());
            // Codex exchanges cannot be recalled after dispatch. Drop their private reply instead.
            if !cancel || self.backend == BackendId::Pi {
                self.dispatch(AgentRequest::Mcp(request)).await?;
            }
            let owner = self.operations.mcp_mut().expect("MCP owner");
            owner.cancelled = cancel;
            if reply {
                owner.prompt = None;
            }
            return Ok(());
        }

        ensure!(
            matches!(self.backend, BackendId::Pi | BackendId::Codex),
            "MCP management is unavailable for this agent"
        );
        ensure!(
            self.backend != BackendId::Pi || self.evidence.pi_mcp,
            "This Pi binding does not expose its native MCP manager"
        );
        match &request {
            McpRequest::Get { .. } => (),
            McpRequest::Reload { .. } => ensure!(
                self.backend == BackendId::Codex,
                "Use /reload to reload Pi resources"
            ),
            McpRequest::Save {
                server,
                revision,
                patch,
                ..
            } => {
                ensure!(
                    self.backend == BackendId::Pi,
                    "MCP configuration edits are unavailable for this agent"
                );
                ensure!(
                    valid_label(server, 256) && valid_label(revision, 512),
                    "Invalid MCP configuration identity"
                );
                if let McpPatch::Exposure(exposure) = patch {
                    ensure!(valid_label(exposure, 64), "Invalid MCP exposure mode");
                }
            }
            McpRequest::Action { server, .. } => {
                ensure!(
                    self.backend == BackendId::Pi,
                    "Manage MCP server sign-in, sign-out and reconnect in the native CLI"
                );
                ensure!(valid_label(server, 256), "Invalid MCP server identity");
            }
            _ => unreachable!(),
        }
        self.facts().check(super::Operation::Control)?;
        if matches!(request, McpRequest::Save { .. } | McpRequest::Reload { .. }) {
            self.require_reload().await?;
        }
        let local_id = request.id().to_owned();
        let wire_id = format!(
            "shared-mcp-{}",
            self.operation
                .checked_add(1)
                .context("Operation IDs exhausted")?
        );
        request.set_id(wire_id.clone());
        let timeout = if matches!(
            request,
            McpRequest::Action {
                operation: McpOperation::Login,
                ..
            }
        ) {
            420
        } else {
            200
        };
        let operation = self.dispatch(AgentRequest::Mcp(request)).await?;
        self.operations.start(Barrier::Mcp(Operation {
            operation,
            continuations: Vec::new(),
            client,
            generation: self.subscriptions.generation(),
            binding,
            local_id,
            wire_id,
            cancelled: false,
            finished: false,
            prompt: None,
            link: None,
            deadline: Instant::now() + Duration::from_secs(timeout),
        }))?;
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(true),
        )))
    }

    pub(super) fn set_pi_mcp_available(&mut self, available: bool) -> anyhow::Result<()> {
        self.evidence.pi_mcp = self.backend == BackendId::Pi && available;
        self.broadcast(Update::Agent(AgentEvent::Mcp(McpEvent::Available(
            self.evidence.pi_mcp,
        ))))
    }

    pub(super) fn observe_mcp(
        &mut self,
        binding: Binding,
        mut event: McpEvent,
    ) -> anyhow::Result<()> {
        match event {
            McpEvent::Available(available) => return self.set_pi_mcp_available(available),
            McpEvent::ReloadRequired(_) if self.backend == BackendId::Pi => {
                return self.broadcast(Update::Agent(AgentEvent::Mcp(event)))
            }
            _ => (),
        }
        let Some(owner) = self
            .operations
            .mcp_mut()
            .filter(|owner| owner.binding == binding)
        else {
            return Ok(());
        };
        if let Some(id) = event.request_id_mut() {
            if *id != owner.wire_id || owner.finished {
                return Ok(());
            }
            id.clone_from(&owner.local_id);
        } else if !matches!(event, McpEvent::Saved { .. }) {
            return Ok(());
        }
        match &event {
            McpEvent::Finished { .. } => owner.finished = true,
            McpEvent::Prompt { prompt_id, .. } => owner.prompt = Some(prompt_id.clone()),
            McpEvent::Authorization { url, .. }
                if url.len() <= 8192
                    && (url.starts_with("https://") || url.starts_with("http://")) =>
            {
                owner.link = Some(url.clone())
            }
            McpEvent::Authorization { .. } => return Ok(()),
            _ => (),
        }
        if !owner.cancelled && self.subscriptions.owns(owner.client, owner.generation) {
            let client = owner.client;
            self.direct(client, Arc::new(ServerMessage::Mcp { binding, event }));
        }
        Ok(())
    }

    pub(super) async fn advance_mcp(&mut self) -> anyhow::Result<()> {
        let Some(owner) = self.operations.mcp() else {
            return Ok(());
        };
        if owner.finished && (self.backend != BackendId::Pi || self.bindings.idle_confirmed()) {
            self.clear_mcp(None)?;
        } else if !owner.cancelled && !self.subscriptions.owns(owner.client, owner.generation) {
            let id = owner.wire_id.clone();
            if self.backend == BackendId::Pi {
                self.dispatch(AgentRequest::Mcp(McpRequest::Cancel { id }))
                    .await?;
            }
            self.operations.mcp_mut().expect("MCP owner").cancelled = true;
        }
        Ok(())
    }

    pub(super) fn finish_continuation(
        &mut self,
        operation: OperationId,
        error: Option<String>,
    ) -> anyhow::Result<bool> {
        let Some(owner) = self.operations.mcp_mut() else {
            return Ok(false);
        };
        let Some(index) = owner
            .continuations
            .iter()
            .position(|(id, _, _)| *id == operation)
        else {
            return Ok(false);
        };
        let (_, revoke, prompt) = owner.continuations.remove(index);
        revoke.revoke();
        if let Some(message) = error {
            let event = McpEvent::Notice {
                id: owner.wire_id.clone(),
                message,
            };
            let binding = owner.binding;
            self.observe_mcp(binding, event)?;
        } else if prompt {
            owner.prompt = None;
        } else {
            owner.link = None;
        }
        Ok(true)
    }

    pub(super) fn clear_mcp(&mut self, error: Option<&str>) -> anyhow::Result<()> {
        let Some(owner) = self.operations.take_mcp() else {
            return Ok(());
        };
        for (_, revoke, _) in owner.continuations {
            revoke.revoke();
        }
        if let Some(error) = error.filter(|_| {
            !owner.cancelled
                && !owner.finished
                && self.subscriptions.owns(owner.client, owner.generation)
        }) {
            self.direct(
                owner.client,
                Arc::new(ServerMessage::Mcp {
                    binding: owner.binding,
                    event: McpEvent::Finished {
                        id: owner.local_id,
                        error: Some(error.into()),
                    },
                }),
            );
        }
        self.broadcast(Update::Agent(AgentEvent::Session(
            SessionEvent::ControlPending(false),
        )))
    }
}

fn valid_label(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
