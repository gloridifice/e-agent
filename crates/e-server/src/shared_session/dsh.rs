use std::path::{Path, PathBuf};

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, TimelineFact, TimelineRecord},
    BackendId, Binding, LaunchRequest, RuntimeFactory, RuntimeHandle,
};

use crate::{
    backends::dsh::{
        acp,
        protocol::{MAX_WIRE_FRAME_BYTES, WIRE_PROTOCOL_VERSION},
        runtime::DshFactory,
    },
    live_transcript::LiveTranscript,
    storage::{Conversation, Watermark},
};

pub(super) const DESKTOP_ACP: &str = "dsh-acp-routed-v1";
pub(super) const STATUS_KEY: &str = "dsh-shared-delivery";
pub(super) const UNCONFIRMED: &str =
    "DSH submission and settlement cannot be confirmed; it will not be retried. Only one prompt is allowed on this shared DSH binding.";
pub(super) const ADMITTED: &str =
    "DSH admitted this prompt, but native settlement cannot be confirmed. It will not be retried; no further prompts are allowed on this binding.";
pub(super) const SETTLING: &str =
    "Waiting for native DSH input settlement; it will not be retried.";

#[derive(Clone)]
pub(super) enum Options {
    Bridge { url: String, mode: String },
    ExperimentalAcp,
    DesktopAcp,
}

impl Options {
    pub fn new(url: String, mode: String) -> anyhow::Result<Self> {
        if acp::requested() {
            let executable = acp::configured_executable();
            ensure!(
                executable.as_ref().is_none_or(|path| path.is_absolute()),
                "EAGENT_DSH_ACP_EXECUTABLE must be an absolute path"
            );
            return Ok(Self::ExperimentalAcp);
        }
        ensure!(url.len() <= 4096, "DSH WebSocket URL is too long");
        let parsed = url::Url::parse(&url)?;
        ensure!(
            matches!(parsed.scheme(), "ws" | "wss") && parsed.has_host(),
            "DSH requires a valid WebSocket URL"
        );
        ensure!(mode.len() <= 256, "DSH preset name is too long");
        Ok(Self::Bridge { url, mode })
    }

    pub fn routed(&self) -> bool {
        matches!(self, Self::DesktopAcp)
    }

    pub fn managed(&self) -> bool {
        self.is_acp() && acp::requested()
    }

    pub fn is_acp(&self) -> bool {
        matches!(self, Self::ExperimentalAcp | Self::DesktopAcp)
    }
}

pub(super) struct Plan {
    cwd: PathBuf,
    watermark: Watermark,
    acp: bool,
    routed: bool,
    refresh: bool,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        options: Options,
        binding: Binding,
        host_mcp: Option<e_runtime::HostMcpServer>,
        prompts: crate::prompts::Inputs,
        refresh: bool,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let watermark = lease.watermark().await?;
        let acp = options.is_acp();
        let routed = options.routed();
        let worker = match options {
            Options::ExperimentalAcp | Options::DesktopAcp => {
                let executable = acp::configured_executable();
                ensure!(cwd.to_str().is_some(), "DSH ACP requires a UTF-8 workspace");
                acp::open(
                    binding,
                    cwd.to_owned(),
                    executable,
                    host_mcp,
                    Some(prompts.for_backend(BackendId::Dsh)),
                )
            }
            Options::Bridge { url, mode } => DshFactory::new(url, mode, MAX_WIRE_FRAME_BYTES)
                .shared()
                .open(LaunchRequest {
                    binding,
                    cwd: cwd.to_owned(),
                    continuation: None,
                    initial_route: None,
                    execution: e_runtime::ExecutionBoundary::Native,
                    policy: crate::permissions::registry::launch(
                        BackendId::Dsh,
                        lease.id().as_str(),
                    ),
                    host_tools: Vec::new(),
                    host_mcp: None,
                    system_guidance: Vec::new(),
                })?,
        };
        Ok((
            Self {
                cwd: cwd.into(),
                watermark,
                acp,
                routed,
                refresh,
            },
            worker,
        ))
    }

    pub fn requires_snapshot(&self) -> bool {
        !self.acp
    }

    pub fn validate_snapshot(
        &self,
        records: &[TimelineRecord],
        truncated: bool,
    ) -> anyhow::Result<()> {
        ensure!(!self.acp, "Fresh DSH ACP unexpectedly replayed history");
        ensure!(
            !truncated
                && records.iter().all(|record| matches!(
                    record.fact,
                    TimelineFact::SessionTitle { .. }
                        | TimelineFact::PresetSelected { .. }
                        | TimelineFact::SessionState { .. }
                        | TimelineFact::ModeChanged { .. }
                        | TimelineFact::Audit { .. }
                )),
            "Fresh DSH attachment reported prior or incomplete work"
        );
        Ok(())
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        shared_route: Option<String>,
        input: crate::history::context::Input<'_>,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        ensure!(
            !attached.id.is_empty()
                && attached.status == AgentStatus::Idle
                && attached.protocol_version
                    == Some(if self.acp { 1 } else { WIRE_PROTOCOL_VERSION })
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "DSH did not confirm an idle native session in the requested workspace"
        );
        ensure!(
            lease.watermark().await? == self.watermark
                && lease.unsettled(None).await?.is_empty()
                && !lease.has_unsettled_tasks().await?,
            "Source history or delivery changed during startup; nothing was sent"
        );
        let context = if self.routed || (self.acp && self.refresh) {
            crate::history::context::prepare_for(
                lease,
                BackendId::Dsh,
                Watermark::default(),
                self.watermark,
                input,
                false,
            )
            .await?
            .map(crate::live_transcript::ContextReference::new)
        } else {
            None
        };
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Dsh,
            attached,
            None,
            if self.routed {
                DESKTOP_ACP
            } else if self.acp {
                "dsh-acp-shared-fresh-v1"
            } else {
                "dsh-shared-fresh-v1"
            }
            .into(),
            None,
            context,
            shared_route.filter(|_| self.routed),
        )
        .await
    }
}
