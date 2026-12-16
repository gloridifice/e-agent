use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection, TimelineFact, TimelineRecord},
    delegation_guidance::shared_codex_orchestration_sections,
    BackendId, Binding, HostMcpServer, LaunchPolicy, LaunchRequest, NativeContinuation,
    RuntimeFactory, RuntimeHandle,
};
use sha2::{Digest, Sha256};

use crate::{
    backends::codex::CodexFactory,
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{BindingId, Conversation, Watermark},
};

pub(super) fn observed_collaboration(event: &e_runtime::RuntimeEventKind) -> bool {
    use e_runtime::{
        agent::{TimelineEvent, ToolCapability},
        AgentEvent, RuntimeEventKind,
    };
    let collaboration = |record: &TimelineRecord| {
        let fact = match &record.fact {
            TimelineFact::ToolSnapshot { fact, .. } => fact.as_ref(),
            fact => fact,
        };
        matches!(fact, TimelineFact::ToolCall(tool) if matches!(&tool.capability,
            ToolCapability::Custom { namespace, name } if namespace == "codex" && name == "collaboration"))
    };
    match event {
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
            records, ..
        })) => records.iter().any(collaboration),
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
            collaboration(record)
        }
        _ => false,
    }
}

pub(super) struct Plan {
    cwd: PathBuf,
    compatibility: String,
    pub route: Option<ModelSelection>,
    watermark: Watermark,
    reuse: Option<(BindingId, NativeContinuation)>,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        previous_workspace: bool,
        host_mcp: HostMcpServer,
        fresh: bool,
        chart_guidance: Option<&str>,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let cwd = cwd.canonicalize()?;
        let executable =
            executable.or_else(|| std::env::var_os("EAGENT_CODEX_EXECUTABLE").map(PathBuf::from));
        ensure!(
            executable.as_ref().is_none_or(|path| path.is_absolute()
                && path.is_file()
                && (!cfg!(windows)
                    || path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))),
            "Configure an absolute native Codex executable path"
        );
        let profile = serde_json::json!([
            executable
                .clone()
                .or_else(CodexFactory::locate_executable)
                .and_then(|path| path.canonicalize().ok()),
            "native-default; approval-review",
            std::env::var("CODEX_HOME").ok(),
        ]);
        let digest: [u8; 32] =
            Sha256::digest(serde_json::to_vec(&("codex", &cwd, profile))?).into();
        let compatibility = format!("codex-v3:{digest:02x?}");
        let watermark = lease.watermark().await?;
        let reuse = lease.bindings().await?.into_iter().find_map(|entry| {
            if fresh || entry.agent_instance != "codex" || entry.compatibility != compatibility {
                return None;
            }
            let native = entry.native?;
            Some((
                entry.id,
                NativeContinuation {
                    backend: BackendId::Codex,
                    resume_ref: native.resume_ref,
                    source_id: native.source_id,
                },
            ))
        });
        let factory = executable
            .map(CodexFactory::new)
            .unwrap_or_default()
            .with_approval_review()
            .with_shared_steering();
        let mut system_guidance = shared_codex_orchestration_sections();
        system_guidance.push(e_runtime::delegation_guidance::HISTORY_GUIDANCE.into());
        system_guidance.extend(chart_guidance.map(str::to_owned));
        if previous_workspace {
            system_guidance.push("This conversation has switched worktrees. Its current working directory is authoritative. Verify historical file references against the current checkout before acting.".into());
        }
        let worker = factory.open(LaunchRequest {
            binding,
            cwd: cwd.clone(),
            continuation: reuse.as_ref().map(|(_, continuation)| continuation.clone()),
            initial_route: route.clone(),
            policy: LaunchPolicy::FullAccess,
            host_tools: Vec::new(),
            host_mcp: Some(host_mcp),
            system_guidance,
        })?;
        Ok((
            Self {
                cwd,
                compatibility,
                route,
                watermark,
                reuse,
            },
            worker,
        ))
    }

    pub fn validate_snapshot(
        &self,
        records: &[TimelineRecord],
        truncated: bool,
    ) -> anyhow::Result<()> {
        ensure!(
            self.reuse.is_some()
                || (!truncated
                    && !records.iter().any(|record| matches!(
                        record.fact,
                        TimelineFact::UserMessage { .. }
                            | TimelineFact::AssistantMessage { .. }
                            | TimelineFact::ToolCall(_)
                            | TimelineFact::ToolResult { .. }
                    ))),
            "Native startup did not confirm a fresh session; nothing was sent"
        );
        Ok(())
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        continuation: Option<NativeContinuation>,
        shared_route: Option<String>,
        input: &str,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        let cwd = Path::new(
            attached
                .workspace
                .as_deref()
                .context("Missing native workspace on readiness")?,
        );
        ensure!(
            attached.status == AgentStatus::Idle && crate::worktrees::same_path(cwd, &self.cwd),
            "Native startup did not confirm an idle session in the requested workspace"
        );
        ensure!(
            self.route
                .as_ref()
                .is_none_or(|expected| current.is_some_and(|actual| actual.provider
                    == expected.provider
                    && actual.model == expected.model
                    && (expected.reasoning_effort.is_none()
                        || expected.reasoning_effort == actual.reasoning_effort))),
            "Native startup did not confirm the requested model and effort"
        );
        let native = continuation.context("Missing persisted Codex continuation")?;
        ensure!(
            native.backend == BackendId::Codex
                && native.source_id == attached.id
                && self
                    .reuse
                    .as_ref()
                    .is_none_or(|(_, expected)| *expected == native),
            "Native continuation does not match the verified attachment"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let after = match &self.reuse {
            Some((id, _)) => lease.covered(id.clone()).await?,
            None => Watermark::default(),
        };
        let context =
            history::context::prepare(lease, BackendId::Codex, after, self.watermark, input)
                .await?
                .map(ContextReference::new);
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Codex,
            attached,
            Some(native),
            self.compatibility,
            self.reuse.map(|(id, _)| id),
            context,
            shared_route,
        )
        .await
    }
}
