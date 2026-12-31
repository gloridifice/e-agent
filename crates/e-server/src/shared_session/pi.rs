use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection, TimelineFact, TimelineRecord},
    BackendId, Binding, RuntimeHandle,
};
use sha2::{Digest, Sha256};

use crate::{
    backends::pi::{
        continuation::{self, Advance, Seal},
        process::{PiAppBridge, PiLaunchOptions},
        session_index,
        session_worker::PiFactory,
    },
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{BindingId, Conversation, NativeSession, Watermark},
};

#[derive(Debug)]
pub(super) struct StaleContinuation;

impl std::fmt::Display for StaleContinuation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pi native coverage changed during startup; nothing was sent")
    }
}

impl std::error::Error for StaleContinuation {}

pub(super) struct Plan {
    cwd: PathBuf,
    directory: PathBuf,
    compatibility: String,
    watermark: Watermark,
    route: Option<ModelSelection>,
    reuse: Option<(BindingId, NativeSession, [u8; 32])>,
    pub(super) idle: tokio::sync::watch::Receiver<bool>,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        bridge: PiAppBridge,
        aliases: &Path,
        project_approval: Option<bool>,
        fresh: bool,
        memory: bool,
        guidance: Vec<String>,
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
                e_runtime::platform::is_executable(&path),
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
        // Never resume memory-bearing native context on a binding without memory access.
        let version = if memory { "pi-v3-memory" } else { "pi-v3" };
        let compatibility = format!("{version}:{digest:02x?}");
        let watermark = lease.watermark().await?;
        let mut reuse = None;
        if !fresh {
            let checkpoint = lease.context_checkpoint().await?;
            for entry in lease.bindings().await? {
                if entry.agent_instance != "pi" || entry.compatibility != compatibility {
                    continue;
                }
                if let (Some(expected), Some(seal)) = (
                    entry.native,
                    lease.native_context_seal(entry.id.clone()).await?,
                ) {
                    if let Some(checkpoint) = &checkpoint {
                        if lease.covered(entry.id.clone()).await? < checkpoint.covered {
                            continue;
                        }
                    }
                    if let Some(verified) = verify_seal(&directory, &cwd, &expected, None)
                        .await
                        .filter(|verified| verified.digest == seal)
                    {
                        launch.expected_projection = verified.projection;
                        reuse = Some((entry.id, expected, seal));
                        break;
                    }
                }
            }
        }
        launch.shared_extension_ui = true;
        launch.app_bridge = Some(bridge);
        launch.model_aliases_file = Some(aliases.to_owned());
        launch.system_guidance = guidance;
        launch.session_dir = Some(directory.clone());
        launch.session = reuse
            .as_ref()
            .map(|(_, native, _)| native.resume_ref.clone());
        launch.initial_route = route.clone();
        let compaction_path = crate::model_aliases::config_dir().join("compaction-model.json");
        let worker =
            PiFactory::open_dispatch_with_compaction(binding, launch, Some(compaction_path))?;
        let idle = worker.idle();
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
        continuation: Option<e_runtime::NativeContinuation>,
        shared_route: Option<String>,
        input: history::context::Input<'_>,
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
        if let Some((_, expected, seal)) = &self.reuse {
            if attached.id != expected.resume_ref
                || continuation.is_none_or(|native| {
                    native.backend != BackendId::Pi
                        || native.source_id != expected.source_id
                        || native.resume_ref != expected.resume_ref
                })
                || verify_seal(&self.directory, &self.cwd, expected, None)
                    .await
                    .map(|s| s.digest)
                    != Some(*seal)
            {
                return Err(StaleContinuation.into());
            }
        } else {
            ensure!(continuation.is_none(), "Unexpected Pi continuation event");
        }
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let after = match &self.reuse {
            Some((id, _, _)) => lease.covered(id.clone()).await?,
            None => Watermark::default(),
        };
        let context = history::context::prepare(lease, BackendId::Pi, after, self.watermark, input)
            .await?
            .map(ContextReference::new);
        let head = self.reuse.as_ref().map(|(_, _, seal)| *seal);
        let (mut log, notice) = LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Pi,
            attached,
            None,
            self.compatibility,
            self.reuse.map(|(id, _, _)| id),
            context,
            shared_route,
        )
        .await?;
        log.pi_seal_baseline(head);
        Ok((log, notice))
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
    log: &mut LiveTranscript,
    callback: Option<[u8; 32]>,
) -> anyhow::Result<()> {
    let directory = lease.pi_session_dir().await?;
    let anchor = log.take_pi_seal_anchor(callback);
    if let Some(session) = native(&directory, cwd, log.session()) {
        let seal = if let Some(anchor) = anchor {
            verify_seal(&directory, cwd, &session, Some(anchor))
                .await
                .map(|s| s.digest)
        } else {
            None
        };
        log.save_native(session, seal).await?;
        if seal.is_some() {
            log.pi_seal_baseline(seal);
        }
    }
    Ok(())
}

async fn verify_seal(
    directory: &Path,
    cwd: &Path,
    session: &NativeSession,
    anchor: Option<Advance>,
) -> Option<Seal> {
    let directory = directory.to_owned();
    let cwd = cwd.to_owned();
    let session = session.clone();
    tokio::task::spawn_blocking(move || {
        continuation::verify(
            &directory,
            &cwd,
            &session.resume_ref,
            &session.source_id,
            anchor,
        )
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn native_context_seal_requires_new_admitted_input_or_confirmed_callback(
    ) -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("conversation.jsonl");
        let native = NativeSession {
            resume_ref: path.to_str().unwrap().to_owned(),
            source_id: "native".into(),
        };
        let header = json!({"type":"session","id":"native","cwd":tmp.path()});
        let user = json!({"type":"message","message":{"role":"user","content":"admitted input"}});
        let assistant =
            json!({"type":"message","message":{"role":"assistant","content":"an answer"}});
        let anchor = Sha256::digest("admitted input").into();
        let seal = async |anchor: Option<([u8; 32], Option<[u8; 32]>)>| {
            verify_seal(
                tmp.path(),
                tmp.path(),
                &native,
                anchor.map(|(user, prior)| Advance {
                    prior,
                    user: Some(user),
                    callback: None,
                    compaction: None,
                }),
            )
            .await
            .map(|s| s.digest)
        };
        std::fs::write(&path, format!("{header}\n{user}\n"))?;
        assert!(seal(Some((anchor, None))).await.is_none());
        let complete = format!("{header}\n{user}\n{assistant}\n");
        std::fs::write(&path, &complete)?;
        let expected = seal(Some((anchor, None)))
            .await
            .context("settled native checkpoint")?;
        assert!(seal(Some((Sha256::digest("different input").into(), None)))
            .await
            .is_none());
        assert!(
            seal(Some((anchor, Some(expected)))).await.is_none(),
            "the preceding identical input cannot certify a new turn"
        );
        std::fs::write(&path, format!("{complete}{user}\n{assistant}\n"))?;
        assert!(seal(Some((anchor, Some(expected)))).await.is_some());
        std::fs::write(
            &path,
            format!("{complete}{}\n", json!({"type":"model_change","id":"1"})),
        )?;
        assert_eq!(seal(None).await, Some(expected));
        let result = json!({"type":"custom_message","customType":"pie-app-task-result","details":{"session":"native","task_id":"task","receipt":"attempt"},"content":"done"});
        let callback = async |receipt: &str| {
            verify_seal(
                tmp.path(),
                tmp.path(),
                &native,
                Some(Advance {
                    prior: Some(expected),
                    user: None,
                    callback: Some(continuation::callback_digest("task", receipt, "done")),
                    compaction: None,
                }),
            )
            .await
        };
        std::fs::write(&path, format!("{complete}{result}\n"))?;
        assert!(callback("attempt").await.is_none());
        let settled = format!("{complete}{result}\n{assistant}\n");
        std::fs::write(&path, &settled)?;
        assert!(callback("stale").await.is_none());
        let next = callback("attempt")
            .await
            .context("confirmed result")?
            .digest;
        std::fs::write(&path, format!("{settled}{user}\n{assistant}\n"))?;
        assert!(seal(Some((anchor, Some(next)))).await.is_some());
        std::fs::write(
            &path,
            format!(
                "{complete}{}\n",
                json!({"type":"compaction","summary":"native only"})
            ),
        )?;
        assert_eq!(seal(None).await, None);
        Ok(())
    }
}
