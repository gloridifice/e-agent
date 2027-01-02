use std::path::{Path, PathBuf};

use e_runtime::{
    agent::{AttachedSession, ModelSelection, TimelineRecord},
    BackendId, Binding, NativeContinuation, RuntimeHandle,
};

use crate::{
    delegation::Bridge, live_transcript::LiveTranscript, model_aliases::Snapshot,
    storage::Conversation,
};

use super::{antigravity, claude, codex, continuation::Parent, cursor, dsh, pi};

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
    Omp(Parent, Bridge),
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
        ordinary: bool,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let configured = match backend {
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
                return Ok((Self::Codex(plan, bridge), worker));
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
                    launch != Launch::Continue,
                    prompts.memory,
                    prompts.compose(backend, true).map_err(anyhow::Error::msg)?,
                )
                .await?;
                return Ok((Self::Pi(plan, bridge, aliases), worker));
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
                return Ok((Self::Dsh(plan, bridge), worker));
            }
            BackendId::Omp => crate::backends::omp::configured_executable(),
            BackendId::Antigravity => {
                std::env::var_os("EAGENT_ANTIGRAVITY_EXECUTABLE").map(PathBuf::from)
            }
            BackendId::Claude => std::env::var_os("EAGENT_CLAUDE_EXECUTABLE").map(PathBuf::from),
            BackendId::Cursor => std::env::var_os("EAGENT_CURSOR_EXECUTABLE").map(PathBuf::from),
        };
        let executable = executable.or(configured);
        let parent = Parent::prepare(
            lease,
            backend,
            cwd,
            executable.as_deref(),
            route,
            &prompts,
            ordinary,
            launch == Launch::Continue,
        )
        .await?;
        match backend {
            BackendId::Antigravity => {
                let bridge = Bridge::shared_mcp(backend, prompts.bot, prompts.memory).await?;
                let (plan, worker) = antigravity::Plan::open(
                    parent,
                    lease,
                    executable,
                    binding,
                    bridge.host_mcp(),
                    prompts,
                )?;
                Ok((Self::Antigravity(plan, bridge), worker))
            }
            BackendId::Cursor => {
                let (plan, worker) =
                    cursor::Plan::open(parent, lease, executable, binding, prompts).await?;
                Ok((Self::Cursor(plan), worker))
            }
            BackendId::Claude => {
                let (plan, worker) =
                    claude::Plan::open(parent, lease, executable, binding, prompts)?;
                Ok((Self::Claude(plan), worker))
            }
            BackendId::Omp => {
                let bridge = Bridge::shared_mcp(backend, prompts.bot, prompts.memory).await?;
                anyhow::ensure!(
                    parent.cwd.to_str().is_some(),
                    "OMP requires a UTF-8 workspace"
                );
                let worker = crate::backends::omp::open_shared_dispatch(
                    binding,
                    parent.cwd.clone(),
                    executable,
                    parent.route.clone(),
                    Some(bridge.host_mcp()),
                    Some(prompts.for_backend(backend)),
                    parent.continuity(),
                )?;
                Ok((Self::Omp(parent, bridge), worker))
            }
            BackendId::Codex | BackendId::Pi | BackendId::Dsh => unreachable!(),
        }
    }

    pub fn pi_idle(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        match self {
            Self::Pi(plan, _, _) => Some(plan.idle.clone()),
            _ => None,
        }
    }

    pub fn requires_snapshot(&self) -> bool {
        matches!(self, Self::Pi(..) | Self::Codex(..))
    }

    pub fn accepts_stale(&self) -> bool {
        match self {
            Self::Pi(..) | Self::Codex(..) | Self::Dsh(..) => true,
            Self::Antigravity(plan, _) => plan.parent.restoring(),
            Self::Claude(plan) => plan.parent.restoring(),
            Self::Cursor(plan) => plan.parent.restoring(),
            Self::Omp(parent, _) => parent.restoring(),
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
            _ => anyhow::bail!("Unexpected public native history during startup"),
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
        let (parent, bridge) = match self {
            Self::Codex(plan, bridge) => {
                let (log, notice) = plan
                    .commit(lease, attached, current, continuation, shared_route, input)
                    .await?;
                return Ok((log, notice, Some(bridge), None));
            }
            Self::Pi(plan, bridge, aliases) => {
                let (log, notice) = plan
                    .commit(lease, attached, current, continuation, shared_route, input)
                    .await?;
                return Ok((log, notice, Some(bridge), Some(aliases)));
            }
            Self::Dsh(plan, bridge) => {
                anyhow::ensure!(continuation.is_none(), "Unexpected DSH continuation event");
                let (log, notice) = plan
                    .commit(lease, attached, shared_route, input, &bridge)
                    .await?;
                return Ok((log, notice, Some(bridge), None));
            }
            Self::Antigravity(plan, bridge) => (plan.parent, plan.history_tools.then_some(bridge)),
            Self::Cursor(mut plan) => (plan.parent, plan.bridge.try_recv()?),
            Self::Claude(mut plan) => (plan.parent, plan.bridge.try_recv()?),
            Self::Omp(parent, bridge) => {
                anyhow::ensure!(bridge.listed(), "OMP did not list the application tools");
                (parent, Some(bridge))
            }
        };
        let (log, notice) = parent
            .commit(
                lease,
                attached,
                current,
                continuation,
                shared_route,
                input,
                bridge.is_some(),
            )
            .await?;
        Ok((log, notice, bridge, None))
    }
}
