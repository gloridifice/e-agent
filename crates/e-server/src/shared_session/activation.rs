use std::path::{Path, PathBuf};

use e_runtime::{
    agent::{AttachedSession, ModelSelection, TimelineRecord},
    BackendId, Binding, NativeContinuation, RuntimeHandle,
};

use crate::{
    delegation::Bridge, live_transcript::LiveTranscript, model_aliases::Snapshot,
    storage::Conversation,
};

use super::{antigravity, claude, codex, cursor, dsh, pi};

pub(super) struct New {
    pub project_approval: Option<bool>,
    pub backend: BackendId,
    pub cwd: Option<PathBuf>,
    pub executable: Option<PathBuf>,
    pub route: Option<ModelSelection>,
}

pub(super) enum Plan {
    Codex(codex::Plan, Bridge),
    Pi(pi::Plan, Bridge, Snapshot),
    Antigravity(antigravity::Plan, Bridge),
    Claude(claude::Plan),
    Cursor(cursor::Plan),
    Dsh(dsh::Plan, Bridge),
    Omp(PathBuf, crate::storage::Watermark, Bridge),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Launch {
    Continue,
    Fresh,
    Refresh,
}

impl Plan {
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        backend: BackendId,
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        prompts: crate::prompts::Inputs,
        pi_approval: Option<bool>,
        launch: Launch,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        match backend {
            BackendId::Codex => {
                let bridge = Bridge::shared_mcp(backend, prompts.bot, prompts.memory).await?;
                let (plan, worker) = codex::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    bridge.host_mcp(),
                    prompts,
                    launch != Launch::Continue,
                )
                .await?;
                Ok((Self::Codex(plan, bridge), worker))
            }
            BackendId::Pi => {
                let bridge = Bridge::shared_pi(prompts.bot, prompts.memory).await?;
                let aliases = Snapshot::new().await?;
                let (plan, worker) = pi::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    bridge.pi_launch(),
                    aliases.path(),
                    pi_approval,
                    !matches!(launch, Launch::Continue),
                    prompts.memory,
                    prompts.compose(backend, true).map_err(anyhow::Error::msg)?,
                )
                .await?;
                Ok((Self::Pi(plan, bridge, aliases), worker))
            }
            BackendId::Antigravity => {
                let bridge = Bridge::shared_mcp(backend, prompts.bot, prompts.memory).await?;
                let (plan, worker) = antigravity::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    bridge.host_mcp(),
                    prompts,
                )
                .await?;
                Ok((Self::Antigravity(plan, bridge), worker))
            }
            BackendId::Cursor => {
                let (plan, worker) =
                    cursor::Plan::open(lease, cwd, executable, route, binding, prompts).await?;
                Ok((Self::Cursor(plan), worker))
            }
            BackendId::Claude => {
                let (plan, worker) =
                    claude::Plan::open(lease, cwd, executable, route, binding, prompts).await?;
                Ok((Self::Claude(plan), worker))
            }
            BackendId::Omp => {
                anyhow::ensure!(
                    backend.available_for_selection(),
                    "Experimental OMP requires an absolute EAGENT_OMP_ACP_EXECUTABLE"
                );
                let bridge = Bridge::shared_mcp(backend, prompts.bot, prompts.memory).await?;
                let cwd = tokio::fs::canonicalize(cwd).await?;
                let cwd = e_agent_adapter::path::native(&cwd).into_owned();
                anyhow::ensure!(cwd.to_str().is_some(), "OMP requires a UTF-8 workspace");
                let worker = crate::backends::omp::open_dispatch(
                    binding,
                    cwd.clone(),
                    executable.or_else(crate::backends::omp::configured_executable),
                    route,
                    Some(bridge.host_mcp()),
                    Some(prompts.for_backend(backend)),
                )?;
                Ok((Self::Omp(cwd, lease.watermark().await?, bridge), worker))
            }
            BackendId::Dsh => {
                let bridge = Bridge::shared_mcp(backend, prompts.bot, prompts.memory).await?;
                let (plan, worker) = dsh::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    bridge.host_mcp(),
                    prompts,
                    launch != Launch::Continue,
                )
                .await?;
                Ok((Self::Dsh(plan, bridge), worker))
            }
        }
    }

    pub fn pi_idle(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        match self {
            Self::Pi(plan, _, _) => Some(plan.idle.clone()),
            _ => None,
        }
    }

    pub fn requires_snapshot(&self) -> bool {
        match self {
            Self::Antigravity(..)
            | Self::Claude(_)
            | Self::Cursor(_)
            | Self::Omp(..)
            | Self::Dsh(..) => false,
            _ => true,
        }
    }

    pub fn validate_snapshot(
        &self,
        records: &[TimelineRecord],
        truncated: bool,
    ) -> anyhow::Result<()> {
        match self {
            Self::Codex(plan, _) => plan.validate_snapshot(records, truncated),
            Self::Pi(plan, _, _) => plan.validate_snapshot(records, truncated),
            Self::Antigravity(..)
            | Self::Claude(_)
            | Self::Cursor(_)
            | Self::Omp(..)
            | Self::Dsh(..) => {
                anyhow::bail!("Fresh binding unexpectedly replayed native history")
            }
        }
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        continuation: Option<NativeContinuation>,
        shared_route: Option<String>,
        input: crate::history::context::Input<'_>,
    ) -> anyhow::Result<(
        LiveTranscript,
        Option<String>,
        Option<Bridge>,
        Option<Snapshot>,
    )> {
        match self {
            Self::Codex(plan, bridge) => {
                let (log, notice) = plan
                    .commit(lease, attached, current, continuation, shared_route, input)
                    .await?;
                Ok((log, notice, Some(bridge), None))
            }
            Self::Pi(plan, bridge, aliases) => {
                let (log, notice) = plan
                    .commit(lease, attached, current, continuation, shared_route, input)
                    .await?;
                Ok((log, notice, Some(bridge), Some(aliases)))
            }
            Self::Antigravity(plan, bridge) => {
                let bridge = plan.history_tools.then_some(bridge);
                let (log, notice) = plan
                    .commit(lease, attached, current, continuation, shared_route, input)
                    .await?;
                Ok((log, notice, bridge, None))
            }
            Self::Cursor(mut plan) => {
                anyhow::ensure!(
                    continuation.is_none(),
                    "Unexpected Cursor continuation event"
                );
                let bridge = plan.bridge.try_recv()?;
                let (log, notice) = plan
                    .commit(
                        lease,
                        attached,
                        current,
                        shared_route,
                        input,
                        bridge.is_some(),
                    )
                    .await?;
                Ok((log, notice, bridge, None))
            }
            Self::Claude(mut plan) => {
                anyhow::ensure!(
                    continuation.is_none(),
                    "Unexpected Claude continuation event"
                );
                let bridge = plan.bridge.try_recv()?;
                let (log, notice) = plan
                    .commit(
                        lease,
                        attached,
                        current,
                        shared_route,
                        input,
                        bridge.is_some(),
                    )
                    .await?;
                Ok((log, notice, bridge, None))
            }
            Self::Omp(cwd, watermark, bridge) => {
                anyhow::ensure!(
                    continuation.is_none()
                        && !attached.id.is_empty()
                        && attached.status == e_runtime::agent::AgentStatus::Idle
                        && attached.protocol_version == Some(1)
                        && attached
                            .workspace
                            .as_deref()
                            .is_some_and(|path| crate::worktrees::same_path(Path::new(path), &cwd)),
                    "OMP did not confirm a fresh idle session"
                );
                anyhow::ensure!(
                    lease.watermark().await? == watermark
                        && lease.unsettled(None).await?.is_empty(),
                    "History changed during OMP startup"
                );
                anyhow::ensure!(bridge.listed(), "OMP did not list the application tools");
                let context = crate::history::context::prepare_for(
                    lease,
                    BackendId::Omp,
                    Default::default(),
                    watermark,
                    input,
                    true,
                )
                .await?;
                let (log, notice) = LiveTranscript::attach_with_route(
                    lease.clone(),
                    BackendId::Omp,
                    attached,
                    None,
                    "omp-acp-v1".into(),
                    None,
                    context.map(crate::live_transcript::ContextReference::new),
                    shared_route,
                )
                .await?;
                Ok((log, notice, Some(bridge), None))
            }
            Self::Dsh(plan, bridge) => {
                anyhow::ensure!(continuation.is_none(), "Unexpected DSH continuation event");
                let (log, notice) = plan
                    .commit(lease, attached, shared_route, input, &bridge)
                    .await?;
                Ok((log, notice, Some(bridge), None))
            }
        }
    }
}
