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
        previous_workspace: bool,
        bridge: PiAppBridge,
        aliases: &Path,
        project_approval: Option<bool>,
        fresh: bool,
        desktop_guidance: Option<&str>,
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
        let compatibility = format!("pi-v3:{digest:02x?}");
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
                    if verify_seal(&directory, &cwd, &expected, None).await == Some(seal) {
                        reuse = Some((entry.id, expected, seal));
                        break;
                    }
                }
            }
        }
        launch.shared_extension_ui = true;
        launch.app_bridge = Some(bridge);
        launch.model_aliases_file = Some(aliases.to_owned());
        launch
            .system_guidance
            .extend(shared_pi_orchestration_sections());
        launch
            .system_guidance
            .push(e_runtime::delegation_guidance::HISTORY_GUIDANCE.into());
        launch
            .system_guidance
            .extend(desktop_guidance.map(str::to_owned));
        launch.session_dir = Some(directory.clone());
        launch.session = reuse
            .as_ref()
            .map(|(_, native, _)| native.resume_ref.clone());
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
                || verify_seal(&self.directory, &self.cwd, expected, None).await != Some(*seal)
            {
                return Err(StaleContinuation.into());
            }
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
) -> anyhow::Result<()> {
    let directory = lease.pi_session_dir().await?;
    let anchor = log.take_pi_seal_anchor();
    if let Some(session) = native(&directory, cwd, log.session()) {
        let seal = if let Some(anchor) = anchor {
            verify_seal(&directory, cwd, &session, Some(anchor)).await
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
    anchor: Option<([u8; 32], Option<[u8; 32]>)>,
) -> Option<[u8; 32]> {
    let directory = directory.to_owned();
    let cwd = cwd.to_owned();
    let session = session.clone();
    tokio::task::spawn_blocking(move || {
        use std::io::{BufRead, BufReader, Read};

        #[derive(serde::Deserialize)]
        struct Entry {
            #[serde(rename = "type")]
            kind: String,
            message: Option<serde_json::Value>,
        }

        let verified = session_index::verify_local_session(&directory, &cwd, &session.resume_ref)?;
        if verified.id != session.source_id {
            return None;
        }
        let file = std::fs::File::open(verified.path).ok()?;
        let limit = crate::backends::pi::framing::DEFAULT_MAX_RECORD_BYTES as u64;
        let size = file.metadata().ok()?.len();
        if size > limit {
            return None;
        }
        let mut reader = BufReader::new(file.take(size));
        let mut hash = Sha256::new();
        let mut line = Vec::new();
        let mut read = 0u64;
        let mut latest_user: Option<[u8; 32]> = None;
        let mut has_answer = false;
        let prior = anchor.and_then(|(_, prior)| prior);
        let mut at_prior = prior.is_none();
        let mut new_users = 0;
        while reader.read_until(b'\n', &mut line).ok()? != 0 {
            read += line.len() as u64;
            if line.last() != Some(&b'\n') {
                return None;
            }
            let entry = serde_json::from_slice::<Entry>(&line).ok()?;
            match entry.kind.as_str() {
                "compaction" | "branch_summary" => return None,
                "model_change" | "thinking_level_change" | "session_info" => {}
                "message" => {
                    let message = entry.message?;
                    match message["role"].as_str() {
                        Some("user") => {
                            new_users += usize::from(at_prior);
                            let mut input = Sha256::new();
                            if let Some(text) = message["content"].as_str() {
                                input.update(text);
                            } else {
                                for block in message["content"].as_array()? {
                                    if block["type"] != "text" {
                                        return None;
                                    }
                                    input.update(block["text"].as_str()?);
                                }
                            }
                            latest_user = Some(input.finalize().into());
                            has_answer = false;
                        }
                        Some("assistant") => has_answer = true,
                        _ => {}
                    }
                    hash.update(&line);
                }
                _ => hash.update(&line),
            }
            if !at_prior && line.starts_with(b"{") {
                let current: [u8; 32] = hash.clone().finalize().into();
                at_prior = Some(current) == prior;
            }
            line.clear();
        }
        (has_answer
            && latest_user.is_some()
            && anchor
                .is_none_or(|(input, _)| at_prior && new_users == 1 && latest_user == Some(input))
            && size == read
            && reader.get_ref().get_ref().metadata().ok()?.len() == size)
            .then(|| hash.finalize().into())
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
    async fn native_context_seal_is_bound_to_the_admitted_input_and_uncompacted_file(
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
        let seal = |anchor| verify_seal(tmp.path(), tmp.path(), &native, anchor);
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
