use std::{path::PathBuf, time::Duration};
use tokio::time::{timeout_at, Instant};

use e_runtime::{
    agent::{AgentEvent, TimelineEvent, TimelineFact, ToolActivity, ToolReference},
    tool_data::{literal_tool_path, literal_tool_text, ToolPreviewPrimary},
    tool_snapshot::{self, ToolSnapshot},
    RuntimeEvent, RuntimeEventKind,
};

use crate::storage::RecordId;

use crate::tool_privacy as privacy;

const CAPTURE_BUDGET: Duration = Duration::from_millis(500);

pub(super) type Pending = futures_util::future::BoxFuture<'static, (RuntimeEvent, bool)>;

pub(super) fn prepare(
    actor: &mut super::Actor,
    mut event: RuntimeEvent,
    observed: &mut crate::storage::tracking::Commands,
) -> anyhow::Result<Result<RuntimeEvent, Pending>> {
    use e_runtime::operation::{Fact, Projection};
    let RuntimeEventKind::Operations(batch) = &mut event.kind else {
        return Ok(Ok(event));
    };
    let binding = event.binding;
    if batch.sequence <= actor.batch_sequence {
        return Ok(Ok(event));
    }
    anyhow::ensure!(
        event.operation.is_none() && !actor.bindings.starting(),
        "Unexpected operation batch before readiness"
    );
    actor.scope_batch(binding, batch)?;
    let mut writes = Vec::new();
    batch.facts.retain(|p| {
        !p.fact.as_evidence().is_some_and(|kind| {
            actor
                .log
                .as_mut()
                .is_some_and(|l| l.is_history_tool_event(kind))
        })
    });
    for (i, Projection { key, fact }) in batch.facts.iter_mut().enumerate() {
        if !fact.as_evidence().is_some_and(needs_write) {
            continue;
        }
        let Fact::Evidence(kind) = std::mem::replace(fact, Fact::Reserved) else {
            unreachable!()
        };
        if let RuntimeEventKind::CapturedTool { record, .. }
        | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
            kind.as_ref()
        {
            observed.observe(&record.fact, &actor.cwd, &actor.store, &actor.id, None);
        }
        writes.push((
            i,
            start(
                actor,
                RuntimeEvent {
                    binding,
                    operation: key.map(|k| k.operation),
                    kind: *kind,
                },
            ),
        ));
    }
    if writes.is_empty() {
        return Ok(Ok(event));
    }
    Ok(Err(Box::pin(async move {
        let RuntimeEventKind::Operations(batch) = &mut event.kind else {
            unreachable!()
        };
        let mut missing = false;
        let mut dropped = Vec::new();
        let deadline = Instant::now() + CAPTURE_BUDGET;
        for (i, job) in writes {
            if let Some(update) = timeout_at(deadline, job).await.ok().flatten() {
                missing |= needs_write(&update.kind);
                batch.facts[i].fact = Fact::evidence(update.kind);
            } else {
                missing = true;
                dropped.push(i);
            }
        }
        // A failed Preview job cannot swallow the other facts in this transition.
        for i in dropped.into_iter().rev() {
            batch.facts.remove(i);
        }
        (event, missing)
    })))
}

fn start(
    actor: &super::Actor,
    event: RuntimeEvent,
) -> futures_util::future::BoxFuture<'static, Option<RuntimeEvent>> {
    let capture = actor.preview_slot.clone();
    let root = actor.store.root.clone();
    let conversation = actor.id.as_str().to_owned();
    #[cfg(feature = "lan")]
    let image = actor.image_capture(&event);
    Box::pin(async move {
        // A timed-out blocking write still owns its permit until the filesystem returns.
        let permit = capture.try_acquire_owned().ok()?;
        let event = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            publish(root, conversation, event)
        })
        .await
        .ok()?;
        #[cfg(feature = "lan")]
        if let Some(image) = image {
            // Keep native events ordered without holding up the actor's command queue.
            let _ = image.publish(&event).await;
        }
        Some(event)
    })
}

fn needs_write(kind: &RuntimeEventKind) -> bool {
    matches!(kind, RuntimeEventKind::CapturedTool { .. })
        || matches!(kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(record.fact, TimelineFact::ToolCall(_) | TimelineFact::ToolResult { .. } | TimelineFact::SubagentStarted{..} | TimelineFact::SubagentFinished{..}))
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
            tool_snapshot::write_capture(&root, &conversation, id.as_str(), fact, payload).ok()?;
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
    let primary = tool.preview.as_ref().map(|p| &p.primary);
    let any_detail = |check: fn(&str) -> bool| {
        check(&tool.summary)
            || check(&tool.label)
            || primary.is_some_and(|p| match p {
                ToolPreviewPrimary::Locations { paths, .. } => paths.iter().any(|s| check(s)),
                ToolPreviewPrimary::Location { path, .. } => check(path),
                ToolPreviewPrimary::Search { query, path } => {
                    check(query) || path.as_deref().is_some_and(check)
                }
                ToolPreviewPrimary::Command { command, .. } => check(command),
                ToolPreviewPrimary::Named { tool, server } => {
                    check(tool) || server.as_deref().is_some_and(check)
                }
                ToolPreviewPrimary::Json { .. } => false,
            })
    };
    let masked = any_detail(privacy::protected)
        || matches!(primary, Some(ToolPreviewPrimary::Json { source, .. }) if privacy::protected(source));
    let restricted = masked || any_detail(sensitive);
    let label = literal_tool_text(&tool.label, 256, false).unwrap_or_else(|| "tool".into());
    if restricted {
        // Only the local label may regain a display operand. Keep the original
        // exclusions for LAN preview publication and portable history facts.
        if masked {
            let name = if sensitive(&tool.label) || privacy::protected(&tool.label) {
                "tool"
            } else {
                &label
            };
            tool.label = format!("{name} {PROTECTED_DETAIL}");
        } else {
            tool.label = label;
            let operand = primary.and_then(ToolPreviewPrimary::activity_operand);
            let text = operand.as_deref().unwrap_or(&tool.summary);
            if let Some(text) =
                literal_tool_text(text, 4096, false).filter(|s| !tool.label.contains(s))
            {
                tool.label.push(' ');
                tool.label.push_str(&text);
            }
        }
        if matches!(&tool.capability, ToolCapability::Custom { name, .. } if sensitive(name) || privacy::protected(name))
        {
            tool.capability = ToolCapability::Generic;
        }
        tool.summary.clear();
        tool.items.clear();
        tool.reference = None;
        tool.preview = None;
        if let Some(meta) = &mut tool.metadata {
            meta.operand = None;
        }
        return;
    }
    tool.label = label;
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
    fn local_activity_distinguishes_identifiers_from_credentials() {
        use e_runtime::tool_observation::{Shell, Targets, ToolCall, PROTECTED_DETAIL};
        let command = |s| ToolCall::command(Shell::Bash, Some(s), None);
        let read = |s| ToolCall::Read {
            targets: Targets::one(Some(s)),
            view: false,
        };
        for (call, visible) in [
            (
                read("src/content/code/tokens.rs"),
                Some("src/content/code/tokens.rs"),
            ),
            (read("task-ui.md"), Some("task-ui.md")),
            (
                ToolCall::search(Some("Authorization"), Some("src")),
                Some("Authorization"),
            ),
            (command("rg token_count src"), Some("rg token_count src")),
            (
                command("rg 'private key' src"),
                Some("rg 'private key' src"),
            ),
            (
                command("curl https://example.org/docs?q=token"),
                Some("https://example.org/docs?q=token"),
            ),
            (command("echo first\nrg password src"), Some("echo first")),
            (command("TOKEN=demo"), None),
            (command("AWS_SECRET_ACCESS_KEY=demo"), None),
            (command("curl -u name:demo https://example.org"), None),
            (command("curl https://example.org/?%74oken=demo"), None),
            (command("curl -H 'Authorization: Basic demo'"), None),
            (command("cli --api-key demo"), None),
            (command("echo Bearer demo"), None),
            (command("curl https://user:demo@example.org"), None),
            (command("curl https://example.org/?access_token=demo"), None),
            (
                command("curl https://example.org/?X-Amz-Signature=demo"),
                None,
            ),
            (command("echo sk-abcdefghijklmnopqrst"), None),
            (command("echo '-----BEGIN RSA PRIVATE KEY-----'"), None),
            (command("cat .env.local"), None),
            (read(r"C:\project\.env"), None),
            (read(".ssh/id_ed25519"), None),
            (ToolCall::search(Some("hello"), Some("config/.env")), None),
        ] {
            let mut tool = call.invoke("id", ActivityState::Running).project();
            let input = tool.summary.clone();
            compact(&mut tool);
            if let Some(text) = visible {
                assert!(!tool.label.contains(PROTECTED_DETAIL), "{input}");
                assert!(
                    tool.label.contains(text) || tool.summary.contains(text),
                    "{input}"
                );
            } else {
                assert!(tool.label.ends_with(PROTECTED_DETAIL), "{input}");
                assert!(
                    tool.summary.is_empty() && tool.reference.is_none() && tool.preview.is_none()
                );
            }
            assert!(tool.metadata.unwrap().operand.is_none(), "handoff: {input}");
        }
    }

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
            None,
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
        let local_path = "src/tokens.rs";
        for (key, root, path) in [
            ("saved", &state, "secret-private-marker.txt"),
            ("blocked", &blocked, "secret-private-marker.txt"),
            ("local", &state, local_path),
        ] {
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
                    saved.push(preview.as_ref().map(|(label, _)| label.clone()));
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
        assert_eq!(
            saved,
            [
                Some("edit (Sensitive information protected)".into()),
                None,
                Some(format!("edit {local_path}")),
            ]
        );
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
            assert_eq!(text.matches("tool_summary").count(), 3);
            assert!(!text.contains("private-marker") && !text.contains(local_path));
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
