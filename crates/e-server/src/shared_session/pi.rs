use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection, TimelineFact, TimelineRecord},
    delegation_guidance::shared_pi_orchestration_sections,
    BackendId, Binding, RuntimeHandle,
};
use sha2::{Digest, Sha256};

use crate::{
    backends::pi::{
        process::{PiAppBridge, PiLaunchOptions},
        session_index,
        session_worker::PiFactory,
    },
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{BindingId, Conversation, NativeSession, Watermark},
};

pub(super) struct Plan {
    cwd: PathBuf,
    directory: PathBuf,
    compatibility: String,
    watermark: Watermark,
    route: Option<ModelSelection>,
    reuse: Option<(BindingId, NativeSession)>,
    pub(super) idle: tokio::sync::watch::Receiver<bool>,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        previous_workspace: bool,
        bridge: PiAppBridge,
        aliases: &Path,
        project_approval: Option<bool>,
        fresh: bool,
        chart_guidance: Option<&str>,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let cwd = cwd.canonicalize()?;
        let directory = lease.pi_session_dir().await?;
        let mut launch = PiLaunchOptions::for_cwd(&cwd);
        if let Some(approve) = project_approval {
            use crate::backends::pi::process::ProjectTrust;
            launch.trust = if approve {
                ProjectTrust::Approve
            } else {
                ProjectTrust::Reject
            };
        }
        if let Some(path) = executable {
            ensure!(
                path.is_absolute() && path.is_file(),
                "Configure an absolute native Pi executable path"
            );
            launch.executable = path
                .into_os_string()
                .into_string()
                .ok()
                .context("Pi executable path must be UTF-8")?;
        }
        let executable = launch
            .locate_executable()
            .context("Pi executable not found; install Pi or pass --pi <absolute path>")?
            .canonicalize()?;
        let profile = serde_json::json!([
            executable,
            format!("{:?}", launch.trust),
            std::env::var("PI_CODING_AGENT_DIR").ok(),
        ]);
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&("pi", &cwd, profile))?).into();
        let compatibility = format!("pi-v2:{digest:02x?}");
        let watermark = lease.watermark().await?;
        let reuse = lease.bindings().await?.into_iter().find_map(|entry| {
            if fresh || entry.agent_instance != "pi" || entry.compatibility != compatibility {
                return None;
            }
            let expected = entry.native?;
            let actual = native(&directory, &cwd, &expected.resume_ref)?;
            (expected.source_id == actual.source_id).then_some((entry.id, expected))
        });
        launch.shared_extension_ui = true;
        launch.app_bridge = Some(bridge);
        launch.model_aliases_file = Some(aliases.to_owned());
        launch
            .system_guidance
            .extend(shared_pi_orchestration_sections());
        launch
            .system_guidance
            .extend(chart_guidance.map(str::to_owned));
        launch.session_dir = Some(directory.clone());
        launch.session = reuse.as_ref().map(|(_, native)| native.resume_ref.clone());
        launch.initial_route = route.clone();
        if previous_workspace {
            launch.system_guidance.push("This conversation has switched worktrees. Its current working directory is authoritative. Verify historical file references against the current checkout before acting.".into());
        }
        let compaction_path = crate::model_aliases::config_dir().join("compaction-model.json");
        let (worker, idle) =
            PiFactory::open_with_idle(binding, launch, Some(compaction_path), false);
        Ok((
            Self {
                cwd,
                directory,
                compatibility,
                watermark,
                route,
                reuse,
                idle,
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
            "Pi did not confirm a fresh native session; nothing was sent"
        );
        Ok(())
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        shared_route: Option<String>,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        ensure!(
            attached.status == AgentStatus::Idle
                && attached.mode.as_deref() == Some("pi")
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "Pi did not confirm an idle attachment in the requested workspace"
        );
        ensure!(
            self.route
                .as_ref()
                .is_none_or(|expected| current.is_some_and(|actual| actual.provider
                    == expected.provider
                    && actual.model == expected.model
                    && (expected.reasoning_effort.is_none()
                        || expected.reasoning_effort == actual.reasoning_effort))),
            "Pi did not confirm the requested model and effort"
        );
        ensure!(
            self.reuse
                .as_ref()
                .is_none_or(|(_, expected)| attached.id == expected.resume_ref
                    && native(&self.directory, &self.cwd, &attached.id)
                        .is_some_and(|actual| actual.source_id == expected.source_id)),
            "Pi did not confirm the saved native attachment; nothing was sent"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let after = match &self.reuse {
            Some((id, _)) => lease.covered(id.clone()).await?,
            None => Watermark::default(),
        };
        let context = history::publish_handoff(lease, after, self.watermark)
            .await?
            .map(|export| ContextReference {
                watermark: self.watermark,
                export,
                prepared: None,
            });
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Pi,
            attached,
            None,
            self.compatibility,
            self.reuse.map(|(id, _)| id),
            context,
            shared_route,
        )
        .await
    }
}

fn native(directory: &Path, cwd: &Path, reference: &str) -> Option<NativeSession> {
    let session = session_index::verify_local_session(directory, cwd, reference)?;
    Some(NativeSession {
        resume_ref: reference.into(),
        source_id: session.id,
    })
}

pub(super) async fn save_native(
    lease: &Conversation,
    cwd: &Path,
    log: &LiveTranscript,
) -> anyhow::Result<()> {
    let directory = lease.pi_session_dir().await?;
    if let Some(session) = native(&directory, cwd, log.session()) {
        log.save_native(session).await?;
    }
    Ok(())
}
