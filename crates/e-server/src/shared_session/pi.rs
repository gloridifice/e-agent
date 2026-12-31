use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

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
    storage::{Conversation, NativeCandidate, NativeSession, Watermark},
};

use super::continuation::{unsafe_suffix, StaleContinuation};

fn permission(lease: &Conversation) -> e_runtime::PermissionLevel {
    crate::permissions::current(lease.id().as_str()).effective()
}

fn scope_path(path: &OsStr) -> serde_json::Value {
    match path.to_str() {
        Some(path) => serde_json::Value::String(path.into()),
        None => serde_json::json!({"os_bytes": path.as_encoded_bytes()}),
    }
}

fn scoped_seal(digest: [u8; 32], trusted: bool) -> [u8; 32] {
    Sha256::new()
        .chain_update([u8::from(trusted)])
        .chain_update(digest)
        .finalize()
        .into()
}

pub(super) struct Plan {
    project_trusted: std::sync::Arc<std::sync::OnceLock<bool>>,
    cwd: PathBuf,
    directory: PathBuf,
    compatibility: String,
    watermark: Watermark,
    route: Option<ModelSelection>,
    permission: e_runtime::PermissionLevel,
    reuse: Option<NativeCandidate>,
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
        let permission = permission(lease);
        let profile = serde_json::json!([
            scope_path(executable.as_os_str()),
            format!("{:?}", launch.trust),
            std::env::var_os("PI_CODING_AGENT_DIR")
                .as_deref()
                .map(scope_path),
            permission.name(),
            memory,
            guidance,
        ]);
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&(
            "pi",
            scope_path(cwd.as_os_str()),
            profile,
        ))?)
        .into();
        // v3 seals carry no proof of the guidance or permission scope that produced them.
        let compatibility = format!("pi-v4:{digest:02x?}");
        let watermark = lease.watermark().await?;
        let mut reuse = None;
        if !fresh {
            if let Some(candidate) = lease
                .native_candidate("pi".into(), compatibility.clone(), watermark)
                .await?
            {
                if let Some(verified) = verify_seal(&directory, &cwd, &candidate.native, None)
                    .await
                    .filter(|verified| {
                        [false, true]
                            .into_iter()
                            .any(|trusted| scoped_seal(verified.digest, trusted) == candidate.seal)
                    })
                {
                    launch.expected_projection = verified.projection;
                    reuse = Some(candidate);
                }
            }
        }
        launch.shared_extension_ui = true;
        launch.app_bridge = Some(bridge);
        launch.model_aliases_file = Some(aliases.to_owned());
        launch.system_guidance = guidance;
        launch.session_dir = Some(directory.clone());
        launch.session = reuse.as_ref().map(|head| head.native.resume_ref.clone());
        launch.initial_route = route.clone();
        let compaction_path = crate::model_aliases::config_dir().join("compaction-model.json");
        let project_trusted = launch.project_trusted.clone();
        let worker =
            PiFactory::open_dispatch_with_compaction(binding, launch, Some(compaction_path))?;
        let idle = worker.idle();
        Ok((
            Self {
                project_trusted,
                cwd,
                directory,
                compatibility,
                watermark,
                route,
                permission,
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
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        ensure!(
            permission(lease) == self.permission,
            "Pi permission scope changed during startup; nothing was sent"
        );
        let trusted = self.project_trusted.get().copied();
        let mut head = None;
        if let Some(candidate) = &self.reuse {
            let expected = &candidate.native;
            head = verify_seal(&self.directory, &self.cwd, expected, None)
                .await
                .map(|s| s.digest);
            if attached.id != expected.resume_ref
                || continuation.is_none_or(|native| {
                    native.backend != BackendId::Pi
                        || native.source_id != expected.source_id
                        || native.resume_ref != expected.resume_ref
                })
                || head
                    .zip(trusted)
                    .map(|(digest, trust)| scoped_seal(digest, trust))
                    != Some(candidate.seal)
                || lease
                    .native_candidate("pi".into(), self.compatibility.clone(), self.watermark)
                    .await?
                    .as_ref()
                    != Some(candidate)
            {
                return Err(StaleContinuation.into());
            }
        } else {
            ensure!(continuation.is_none(), "Unexpected Pi continuation event");
        }
        let after = self
            .reuse
            .as_ref()
            .map_or_else(Watermark::default, |head| head.covered);
        let context = history::context::prepare(lease, BackendId::Pi, after, self.watermark, input)
            .await
            .map_err(|error| {
                if self.reuse.is_some() && unsafe_suffix(&error) {
                    anyhow::Error::new(error).context(StaleContinuation)
                } else {
                    error.into()
                }
            })?
            .map(ContextReference::new);
        let (mut log, notice) = LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Pi,
            attached,
            None,
            self.compatibility,
            self.reuse.map(|head| head.binding),
            context,
            shared_route,
        )
        .await?;
        log.pi_project_trusted = trusted;
        if trusted.is_some() {
            log.pi_seal_baseline(head, self.watermark);
        }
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

pub(super) async fn recheck_head(lease: &Conversation, cwd: &Path, log: &mut LiveTranscript) {
    let Some((prior, through)) = log.take_pi_recheck() else {
        return;
    };
    let unchanged = async {
        let end = lease.watermark().await.ok()?;
        if through > end
            || !lease.unsettled(None).await.ok()?.is_empty()
            || !lease.context_records(through, end).await.ok()?.is_empty()
        {
            return None;
        }
        let directory = lease.pi_session_dir().await.ok()?;
        let cwd = cwd.to_owned();
        let reference = log.session().to_owned();
        tokio::task::spawn_blocking(move || {
            let session = native(&directory, &cwd, &reference)?;
            continuation::verify(
                &directory,
                &cwd,
                &session.resume_ref,
                &session.source_id,
                None,
            )
        })
        .await
        .ok()?
        .filter(|head| head.digest == prior)
    }
    .await;
    if unchanged.is_some() {
        log.pi_seal_baseline(Some(prior), through);
    }
}

pub(super) async fn save_native(
    lease: &Conversation,
    cwd: &Path,
    log: &mut LiveTranscript,
    callback: Option<[u8; 32]>,
) -> anyhow::Result<()> {
    let directory = lease.pi_session_dir().await?;
    let cwd = cwd.to_owned();
    let reference = log.session().to_owned();
    let anchor = log.take_pi_seal_anchor(callback);
    let attempted = anchor.is_some();
    let head = tokio::task::spawn_blocking(move || {
        let session = native(&directory, &cwd, &reference)?;
        let seal = anchor.and_then(|anchor| {
            continuation::verify(
                &directory,
                &cwd,
                &session.resume_ref,
                &session.source_id,
                Some(anchor),
            )
            .map(|s| s.digest)
        });
        Some((session, seal))
    })
    .await?;
    if let Some((session, seal)) = head {
        let scoped = seal
            .zip(log.pi_project_trusted)
            .map(|(digest, trust)| scoped_seal(digest, trust));
        if let (Some(seal), Some(through)) = (seal, log.publish_native_head(session, scoped).await?)
        {
            log.pi_seal_baseline(Some(seal), through);
            return Ok(());
        }
    }
    if attempted {
        log.discard_pi_run_proof();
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
        let user = json!({"type":"message","id":"u1","parentId":null,"message":{"role":"user","content":"admitted input"}});
        let assistant = json!({"type":"message","id":"a1","parentId":"u1","message":{"role":"assistant","content":"an answer"}});
        let next_user =
            json!({"id":"u2","parentId":"a1","type":"message","message":user["message"]});
        let next_answer =
            json!({"id":"a2","parentId":"u2","type":"message","message":assistant["message"]});
        let anchor = Sha256::digest("admitted input").into();
        let seal = async |anchor: Option<([u8; 32], Option<[u8; 32]>)>| {
            verify_seal(
                tmp.path(),
                tmp.path(),
                &native,
                anchor.map(|(user, prior)| Advance {
                    prior,
                    user: Some(user),
                    steering: Vec::new(),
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
        assert!(seal(None).await.is_none(), "duplicate branch identity");
        std::fs::write(&path, format!("{complete}{next_user}\n{next_answer}\n"))?;
        assert!(seal(Some((anchor, Some(expected)))).await.is_some());
        std::fs::write(
            &path,
            format!(
                "{complete}{}\n",
                json!({"type":"model_change","id":"1","parentId":"a1"})
            ),
        )?;
        assert_eq!(seal(None).await, Some(expected));
        let result = json!({"id":"result","parentId":"a1","type":"custom_message","customType":"pie-app-task-result","details":{"session":"native","task_id":"task","receipt":"attempt"},"content":"done"});
        let callback = async |receipt: &str| {
            verify_seal(
                tmp.path(),
                tmp.path(),
                &native,
                Some(Advance {
                    prior: Some(expected),
                    user: None,
                    steering: Vec::new(),
                    callback: Some(continuation::callback_digest("task", receipt, "done")),
                    compaction: None,
                }),
            )
            .await
        };
        std::fs::write(&path, format!("{complete}{result}\n"))?;
        assert!(callback("attempt").await.is_none());
        let reply =
            json!({"id":"a3","parentId":"result","type":"message","message":assistant["message"]});
        let settled = format!("{complete}{result}\n{reply}\n");
        std::fs::write(&path, &settled)?;
        assert!(callback("stale").await.is_none());
        let next = callback("attempt")
            .await
            .context("confirmed result")?
            .digest;
        let mut next_user = next_user;
        next_user["parentId"] = json!("a3");
        std::fs::write(&path, format!("{settled}{next_user}\n{next_answer}\n"))?;
        assert!(seal(Some((anchor, Some(next)))).await.is_some());
        let steer = json!({"type":"custom_message","id":"steer","parentId":"u2",
            "customType":"pie-shared-steer","display":false,"content":"new direction"});
        let mut final_answer = next_answer;
        final_answer["parentId"] = json!("steer");
        std::fs::write(
            &path,
            format!("{settled}{next_user}\n{steer}\n{final_answer}\n"),
        )?;
        assert!(
            seal(Some((anchor, Some(next)))).await.is_none(),
            "unowned steering"
        );
        for (input, confirmed) in [("new direction", true), ("other direction", false)] {
            let receipt = Advance {
                prior: Some(next),
                user: Some(anchor),
                callback: None,
                compaction: None,
                steering: vec![Sha256::digest(input).into()],
            };
            assert_eq!(
                verify_seal(tmp.path(), tmp.path(), &native, Some(receipt))
                    .await
                    .is_some(),
                confirmed
            );
        }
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
