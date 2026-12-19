use std::path::PathBuf;

use e_runtime::{
    agent::{AgentEvent, TimelineEvent, TimelineFact, ToolActivity, ToolReference},
    tool_data::{literal_tool_path, literal_tool_text, ToolPreviewPrimary},
    tool_snapshot::{self, ToolSnapshot},
    RuntimeEvent, RuntimeEventKind,
};

use crate::storage::RecordId;

pub(super) type Pending = Option<futures_util::future::BoxFuture<'static, Option<RuntimeEvent>>>;

pub(super) fn start(actor: &super::Actor, event: RuntimeEvent) -> Pending {
    let root = actor.store.root.clone();
    let conversation = actor.id.as_str().to_owned();
    #[cfg(feature = "lan")]
    let image = actor.image_capture(&event);
    let job = tokio::task::spawn_blocking(move || publish(root, conversation, event));
    Some(Box::pin(async move {
        let event = job.await.ok()?;
        #[cfg(feature = "lan")]
        if let Some(image) = image {
            // Keep native events ordered without holding up the actor's command queue.
            let _ = image.publish(&event).await;
        }
        Some(event)
    }))
}

pub(super) fn needs_write(event: &RuntimeEvent) -> bool {
    matches!(&event.kind, RuntimeEventKind::CapturedTool { .. })
        || matches!(&event.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(record.fact, TimelineFact::ToolCall(_) | TimelineFact::ToolResult { .. } | TimelineFact::SubagentStarted{..} | TimelineFact::SubagentFinished{..}))
}

pub(super) async fn receive(pending: &mut Pending) -> Option<RuntimeEvent> {
    let job = pending.as_mut()?;
    let result = job.await;
    *pending = None;
    result
}

pub(super) fn publish(
    root: PathBuf,
    conversation: String,
    mut event: RuntimeEvent,
) -> RuntimeEvent {
    let mut payload = None;
    event.kind = match event.kind {
        RuntimeEventKind::CapturedTool {
            record,
            payload: raw,
        } => {
            payload = Some(raw);
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
        }
        kind => kind,
    };
    if let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
        &mut event.kind
    {
        let save = |fact: &TimelineFact, payload| {
            let id = RecordId::random().ok()?;
            tool_snapshot::write_capture(&root, &conversation, id.as_str(), fact, payload)
                .map_err(|error| eprintln!("Cannot save tool preview: {error}"))
                .ok()?;
            Some(id.as_str().to_owned())
        };
        let raw_call = matches!(record.fact, TimelineFact::ToolCall(_)) && payload.is_some();
        let (call, result) = match &record.fact {
            TimelineFact::ToolCall(_) => (save(&record.fact, payload), None),
            TimelineFact::ToolResult { .. } => (None, save(&record.fact, payload)),
            TimelineFact::SubagentStarted { activity, .. } => {
                (save(&TimelineFact::ToolCall(activity.clone()), None), None)
            }
            TimelineFact::SubagentFinished {
                id,
                failed,
                output,
                output_truncated,
                update,
            } => {
                use e_runtime::{agent::ActivityState, tool_observation::ToolResult};
                let state = if *failed {
                    ActivityState::Failure
                } else {
                    ActivityState::Success
                };
                let fact = ToolResult {
                    output: Some(output.clone()),
                    truncated: *output_truncated,
                    ..Default::default()
                }
                .project(id.clone(), state, false);
                let call = update
                    .as_deref()
                    .filter(|a| a.reference.is_some() || a.preview.is_some())
                    .and_then(|a| save(&TimelineFact::ToolCall(a.clone()), None));
                (call, save(&fact, None))
            }
            _ => return event,
        };
        match &mut record.fact {
            TimelineFact::ToolCall(tool) | TimelineFact::SubagentStarted { activity: tool, .. } => {
                compact(tool)
            }
            TimelineFact::SubagentFinished { output, update, .. } => {
                *output = String::new();
                if let Some(tool) = update {
                    compact(tool);
                }
            }
            TimelineFact::ToolResult {
                output,
                output_truncated,
                execution_metrics,
                mutation_diff,
                mutation_hunks,
                ..
            } => {
                execution_metrics.get_or_insert_with(|| e_runtime::agent::ToolExecutionMetrics {
                    exit_code: None,
                    duration_ms: None,
                    output_lines: Some(output.lines().count()),
                    output_lines_truncated: *output_truncated,
                    started_unix_ms: None,
                    ended_unix_ms: None,
                });
                *output = String::new();
                *mutation_diff = None;
                *mutation_hunks = Vec::new();
            }
            _ => return event,
        }
        if call.is_some() || result.is_some() {
            record.fact = TimelineFact::ToolSnapshot {
                fact: Box::new(record.fact.clone()),
                snapshot: ToolSnapshot {
                    conversation,
                    raw_call: if raw_call { call.clone() } else { None },
                    call,
                    result,
                },
            };
        }
    }
    event
}

fn compact(tool: &mut ToolActivity) {
    use e_runtime::{
        agent::ToolCapability,
        tool_observation::{sensitive, PROTECTED_DETAIL},
    };
    let private = sensitive(&tool.summary)
        || sensitive(&tool.label)
        || tool.preview.as_ref().is_some_and(|p| match &p.primary {
            ToolPreviewPrimary::Locations { paths, .. } => paths.iter().any(|s| sensitive(s)),
            ToolPreviewPrimary::Location { path, .. } => sensitive(path),
            ToolPreviewPrimary::Search { query, path } => {
                sensitive(query) || path.as_deref().is_some_and(sensitive)
            }
            ToolPreviewPrimary::Command { command, .. } => sensitive(command),
            ToolPreviewPrimary::Named { tool, server } => {
                sensitive(tool) || server.as_deref().is_some_and(sensitive)
            }
            ToolPreviewPrimary::Json { .. } => false,
        });
    if private {
        if sensitive(&tool.label) {
            tool.label = "tool".into();
        }
        if matches!(&tool.capability,ToolCapability::Custom{name,..} if sensitive(name)) {
            tool.capability = ToolCapability::Generic;
        }
        tool.label.push(' ');
        tool.label.push_str(PROTECTED_DETAIL);
        tool.summary.clear();
        tool.items.clear();
        tool.reference = None;
        tool.preview = None;
        if let Some(meta) = &mut tool.metadata {
            meta.operand = None;
        }
        return;
    }
    tool.label = literal_tool_text(&tool.label, 256, false).unwrap_or_else(|| "tool".into());
    tool.summary = literal_tool_text(&tool.summary, 512, false).unwrap_or_default();
    tool.reference = tool.reference.as_ref().and_then(reference).or_else(|| {
        tool.items
            .iter()
            .find_map(|item| reference(&item.reference))
    });
    tool.items = Vec::new();
    if let Some(preview) = &mut tool.preview {
        preview.secondary = None;
        if let ToolPreviewPrimary::Command { command, .. } = &mut preview.primary {
            *command = first_line(command);
        }
        if matches!(preview.primary, ToolPreviewPrimary::Json { .. })
            || serde_json::to_vec(&preview).map_or(true, |bytes| bytes.len() > 8192)
        {
            tool.preview = None;
        }
    }
}

fn first_line(s: &str) -> String {
    literal_tool_text(s.lines().next().unwrap_or_default(), 2048, false).unwrap_or_default()
}

fn reference(value: &ToolReference) -> Option<ToolReference> {
    let path = match value {
        ToolReference::Path { path }
        | ToolReference::Lines { path, .. }
        | ToolReference::Diff {
            path: Some(path), ..
        } => path,
        ToolReference::Hunks(hunks) => hunks.iter().find_map(|h| h.path.as_ref())?,
        ToolReference::Command { command } => {
            return Some(ToolReference::Command {
                command: first_line(command),
            })
        }
        ToolReference::SearchResult { query, .. } => {
            return Some(ToolReference::SearchResult {
                query: first_line(query),
                matches: vec![],
            })
        }
        _ => return None,
    };
    Some(ToolReference::Path {
        path: literal_tool_path(path)?,
    })
}

#[cfg(all(test, feature = "lan", windows))]
mod images;

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::{
        agent::{ActivityState, TimelineRecord},
        local_ipc::MAX_FRAME_BYTES,
        Binding,
    };

    #[test]
    fn sensitive_command_is_local_even_if_publication_fails() {
        use e_runtime::tool_observation::{Operation, Shell, ToolCall};
        let dir = tempfile::tempdir().unwrap();
        let conversation = "b".repeat(32);
        let command = "echo first\necho token=private-marker";
        for writable in [true, false] {
            let fact = ToolCall::command(Shell::Bash, Some(command), None)
                .invoke("command", ActivityState::Running)
                .fact();
            let event = RuntimeEvent {
                binding: Binding {
                    instance: 1,
                    epoch: 1,
                },
                operation: None,
                kind: RuntimeEventKind::CapturedTool {
                    record: TimelineRecord {
                        sequence: None,
                        time_ms: None,
                        surface: None,
                        source_sequences: vec![],
                        fact,
                    },
                    payload: serde_json::json!({"command":command}),
                },
            };
            let root = if writable {
                dir.path().to_owned()
            } else {
                let blocked = dir.path().join("not-a-directory");
                std::fs::write(&blocked, []).unwrap();
                blocked
            };
            let event = publish(root, conversation.clone(), event);
            let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
                event.kind
            else {
                panic!()
            };
            assert!(!serde_json::to_string(&record)
                .unwrap()
                .contains("private-marker"));
            let fact = match record.fact {
                TimelineFact::ToolSnapshot { fact, snapshot } if writable => {
                    assert!(
                        matches!(snapshot.load(dir.path(), &conversation).unwrap().as_slice(), [TimelineFact::ToolCall(call)] if matches!(&call.reference, Some(ToolReference::Command { command: original }) if original == command))
                    );
                    *fact
                }
                fact if !writable => fact,
                _ => panic!("expected an immutable local call"),
            };
            let TimelineFact::ToolCall(call) = fact else {
                panic!()
            };
            let meta = call.metadata.unwrap();
            assert_eq!(meta.operation, Operation::Command);
            assert_eq!(meta.shell.as_deref(), Some("bash"));
            assert_eq!(call.label, "bash (Sensitive information protected)");
            assert!(meta.operand.is_none() && call.summary.is_empty() && call.reference.is_none());
        }
    }

    #[tokio::test]
    async fn edit_bodies_stay_local_across_publication_replay_and_handoff() -> anyhow::Result<()> {
        use crate::{
            history::{context, publish_application},
            live_transcript::LiveTranscript,
            storage::{ArtifactId, ConversationId, LocalRecord, RecordContent, Store, Watermark},
        };
        use e_runtime::{
            agent::{AgentStatus, AttachedSession, InteractionEvent},
            tool_data::{MutationDiff, MutationHunk},
            tool_observation::{Operation, Targets, ToolCall, ToolResult},
            AgentRequest, BackendId, OperationId, PromptInput,
        };
        let tmp = tempfile::tempdir()?;
        let state = tmp.path().join("state");
        let blocked = tmp.path().join("file");
        std::fs::write(&blocked, [])?;
        let store = Store::open(Some(state.clone())).await?;
        let id = ConversationId::random()?;
        let chat = store
            .create(id.clone(), tmp.path().to_owned(), "Test".into())
            .await?;
        let session = AttachedSession {
            id: "native".into(),
            status: AgentStatus::Idle,
            protocol_version: None,
            max_frame_bytes: None,
            provider: None,
            model: None,
            mode: None,
            title: None,
            workspace: None,
        };
        let (mut log, _) = LiveTranscript::attach(
            chat.clone(),
            BackendId::Codex,
            &session,
            None,
            "test".into(),
            None,
            None,
        )
        .await?;
        let op = OperationId(1);
        log.before_send(
            op,
            &mut AgentRequest::Input {
                prompt: PromptInput::text("edit"),
            },
            vec![],
        )
        .await?;
        for event in [
            InteractionEvent::PromptDispatched {
                request_id: "1".into(),
                session_id: session.id.clone(),
                record_id: None,
            },
            InteractionEvent::PromptAdmission {
                request_id: "1".into(),
                session_id: session.id.clone(),
                expects_run: true,
            },
        ] {
            log.observe(Some(op), &AgentEvent::Interaction(event), None)
                .await?;
        }
        for (key, root) in [("saved", &state), ("blocked", &blocked)] {
            let path = "secret-private-marker.txt";
            let hunk = MutationHunk {
                path: Some(path.into()),
                old: Some("private-marker-old".into()),
                new: Some("private-marker-new".into()),
                anchor_line: None,
            };
            let call = ToolCall::Edit {
                targets: Targets::one(Some(path)),
                mode: Default::default(),
                hunks: vec![hunk.clone()],
            }
            .invoke(key, ActivityState::Running)
            .fact();
            let result = ToolResult {
                output: Some("first\nprivate-marker-output".into()),
                diff: Some(MutationDiff {
                    path: Some(path.into()),
                    source: "+private-marker-patch".into(),
                }),
                hunks: vec![hunk],
                ..Default::default()
            }
            .project(key.into(), ActivityState::Success, false);
            for fact in [call, result] {
                let event = publish(
                    root.clone(),
                    id.as_str().into(),
                    RuntimeEvent {
                        binding: Binding {
                            instance: 1,
                            epoch: 1,
                        },
                        operation: Some(op),
                        kind: RuntimeEventKind::CapturedTool {
                            record: TimelineRecord {
                                sequence: None,
                                time_ms: None,
                                surface: None,
                                source_sequences: vec![],
                                fact,
                            },
                            payload: serde_json::json!({"text":"private-marker-raw"}),
                        },
                    },
                );
                let RuntimeEventKind::Agent(event) = event.kind else {
                    panic!()
                };
                assert!(!serde_json::to_string(&event)?.contains("private-marker"));
                log.observe(Some(op), &event, None).await?;
            }
        }
        log.observe(
            Some(op),
            &AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                request_id: "1".into(),
                session_id: session.id,
                confirmed: true,
            }),
            None,
        )
        .await?;
        drop(log);
        drop(chat);
        let chat = store.acquire(id.clone()).await?;
        let mut saved = vec![];
        for (_, entry) in chat.recent_records(None).await?.entries {
            if let LocalRecord::Captured(record) = entry {
                assert!(!format!("{record:?}").contains("private-marker"));
                if let RecordContent::ToolSummary { facts, preview, .. } = record.content {
                    assert_eq!(facts.operation, Some(Operation::Edit));
                    assert!(facts.operand.is_none());
                    saved.push(preview.is_some());
                    if let Some((_, snapshot)) = preview {
                        let body = serde_json::to_string(&snapshot.load(&state, id.as_str())?)?;
                        assert!(
                            body.contains("private-marker-output")
                                && body.contains("private-marker-patch")
                        );
                    }
                }
            }
        }
        assert_eq!(saved, [true, false]);
        let export = publish_application(&chat, ArtifactId::random()?).await?;
        let public = std::fs::read_to_string(
            export
                .index
                .application_transcript
                .unwrap()
                .file
                .absolute_path,
        )?;
        let handoff = context::prepare(
            &chat,
            BackendId::Pi,
            Watermark::default(),
            chat.watermark().await?,
            context::Input::new("continue", None),
        )
        .await?
        .unwrap();
        for text in [public, handoff.prompt(BackendId::Pi, "continue")?] {
            assert_eq!(text.matches("tool_summary").count(), 2);
            assert!(!text.contains("private-marker"));
        }
        Ok(())
    }

    #[test]
    fn output_larger_than_an_ipc_frame_stays_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let conversation = "c".repeat(32);
        let len = MAX_FRAME_BYTES + 1;
        let event = RuntimeEvent {
            binding: Binding {
                instance: 1,
                epoch: 1,
            },
            operation: None,
            kind: RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(
                TimelineRecord {
                    sequence: Some(1),
                    time_ms: None,
                    surface: None,
                    source_sequences: vec![],
                    fact: TimelineFact::ToolResult {
                        activity_id: "read".into(),
                        output: "x".repeat(len),
                        state: ActivityState::Success,
                        output_truncated: false,
                        execution_metrics: None,
                        starts_thinking: false,
                        mutation_diff: None,
                        mutation_hunks: vec![],
                    },
                },
            ))),
        };
        let event = publish(dir.path().to_owned(), conversation.clone(), event);
        let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
            event.kind
        else {
            panic!()
        };
        assert!(serde_json::to_vec(&record).unwrap().len() < 2048);
        let TimelineFact::ToolSnapshot { snapshot, .. } = record.fact else {
            panic!()
        };
        assert!(
            matches!(snapshot.load(dir.path(), &conversation).unwrap().as_slice(), [TimelineFact::ToolResult { output, .. }] if output.len() == len && output.bytes().all(|b| b == b'x'))
        );
    }
}
