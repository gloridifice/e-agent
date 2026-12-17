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

const DESKTOP_GUIDANCE: &str =
    "When presenting generated or modified images, use Markdown image syntax like `![description](output/image.png)` \
     with an absolute or workspace-relative local path for inline preview. Wrap paths containing spaces in angle brackets.\n\n\
     When a chart helps, use a fenced `echart` block with Vega-Lite subset JSON, not Apache ECharts. \
     Use inline data.values and mark bar/line/area with encoding.x.field (unique categories in row order) \
     and y.field (numbers), or arc with color.field and theta.field. Use nonnegative values for area and pie. \
     Provide final single-series data without transforms, aggregation, scales or URLs.";

pub(super) struct New {
    pub project_approval: Option<bool>,
    pub backend: BackendId,
    pub cwd: Option<PathBuf>,
    pub executable: Option<PathBuf>,
    pub route: Option<ModelSelection>,
    pub dsh: Option<dsh::Options>,
}

pub(super) enum Plan {
    Codex(codex::Plan, Bridge),
    Pi(pi::Plan, Bridge, Snapshot),
    Antigravity(antigravity::Plan, Bridge),
    Claude(claude::Plan),
    Cursor(cursor::Plan),
    Dsh(dsh::Plan, Option<Bridge>),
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
        previous_workspace: bool,
        pi_approval: Option<bool>,
        dsh: Option<dsh::Options>,
        fresh: bool,
        desktop_controller: bool,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let desktop_guidance = desktop_controller.then_some(DESKTOP_GUIDANCE);
        match backend {
            BackendId::Codex => {
                let bridge = Bridge::shared_codex().await?;
                let (plan, worker) = codex::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    previous_workspace,
                    bridge.host_mcp(),
                    desktop_guidance,
                )
                .await?;
                Ok((Self::Codex(plan, bridge), worker))
            }
            BackendId::Pi => {
                let bridge = Bridge::shared_pi().await?;
                let aliases = Snapshot::new().await?;
                let (plan, worker) = pi::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    previous_workspace,
                    bridge.pi_launch(),
                    aliases.path(),
                    pi_approval,
                    fresh,
                    desktop_guidance,
                )
                .await?;
                Ok((Self::Pi(plan, bridge, aliases), worker))
            }
            BackendId::Antigravity => {
                let bridge = Bridge::shared_antigravity().await?;
                let (plan, worker) = antigravity::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    previous_workspace,
                    bridge.host_mcp(),
                    desktop_guidance,
                )
                .await?;
                Ok((Self::Antigravity(plan, bridge), worker))
            }
            BackendId::Cursor => {
                let (plan, worker) = cursor::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    previous_workspace,
                    desktop_guidance,
                )
                .await?;
                Ok((Self::Cursor(plan), worker))
            }
            BackendId::Claude => {
                let (plan, worker) = claude::Plan::open(
                    lease,
                    cwd,
                    executable,
                    route,
                    binding,
                    previous_workspace,
                    desktop_guidance,
                )
                .await?;
                Ok((Self::Claude(plan), worker))
            }
            BackendId::Dsh => {
                let options = dsh.ok_or_else(|| {
                    anyhow::anyhow!("Saved DSH history is read-only without a live shared binding")
                })?;
                let bridge = if options.is_acp() {
                    Some(Bridge::shared_mcp().await?)
                } else {
                    None
                };
                let (plan, worker) = dsh::Plan::open(
                    lease,
                    cwd,
                    options,
                    binding,
                    bridge.as_ref().map(Bridge::host_mcp),
                    desktop_guidance,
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
            Self::Antigravity(..) | Self::Claude(_) | Self::Cursor(_) => false,
            Self::Dsh(plan, _) => plan.requires_snapshot(),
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
            Self::Dsh(plan, _) => plan.validate_snapshot(records, truncated),
            Self::Antigravity(..) | Self::Claude(_) | Self::Cursor(_) => {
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
                anyhow::ensure!(continuation.is_none(), "Unexpected Pi continuation event");
                let (log, notice) = plan
                    .commit(lease, attached, current, shared_route, input)
                    .await?;
                Ok((log, notice, Some(bridge), Some(aliases)))
            }
            Self::Antigravity(plan, bridge) => {
                let (log, notice) = plan
                    .commit(lease, attached, current, continuation, shared_route, input)
                    .await?;
                Ok((log, notice, Some(bridge), None))
            }
            Self::Cursor(plan) => {
                anyhow::ensure!(
                    continuation.is_none(),
                    "Unexpected Cursor continuation event"
                );
                let (log, notice) = plan
                    .commit(lease, attached, current, shared_route, input)
                    .await?;
                Ok((log, notice, None, None))
            }
            Self::Claude(plan) => {
                anyhow::ensure!(
                    continuation.is_none(),
                    "Unexpected Claude continuation event"
                );
                let (log, notice) = plan
                    .commit(lease, attached, current, shared_route, input)
                    .await?;
                Ok((log, notice, None, None))
            }
            Self::Dsh(plan, bridge) => {
                anyhow::ensure!(continuation.is_none(), "Unexpected DSH continuation event");
                let (log, notice) = plan.commit(lease, attached).await?;
                Ok((log, notice, bridge, None))
            }
        }
    }
}
