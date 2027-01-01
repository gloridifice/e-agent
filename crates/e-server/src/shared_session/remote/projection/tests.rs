use super::*;
use e_runtime::{
    agent::{
        ActivityState, ContentBlock, Question, TimelineEvent, TimelineFact as F, TimelineRecord,
    },
    prompt_queue::PromptDelivery,
    shared_session::{
        ChildDecision, ChildReview, HistoryEntry, HistoryFact, SubmissionPhase, SubmittedRecord,
        ToolFacts, ToolKind, ToolStatus,
    },
    tool_observation::{Shell, ToolCall},
    tool_snapshot::ToolSnapshot,
    ApprovalAction, ApprovalField, ApprovalKey, ApprovalReview, ApprovalScope, BackendId, Binding,
};

fn projected(message: ServerMessage) -> ServerMessage {
    let wire = Arc::new(message);
    let local = serde_json::to_string(&*wire).unwrap();
    assert!(local.contains("PRIVATE"));
    let remote = serde_json::to_string(&*project(wire.clone(), None).unwrap()).unwrap();
    assert!(!remote.contains("PRIVATE"), "{remote}");
    assert_eq!(serde_json::to_string(&*wire).unwrap(), local);
    serde_json::from_str(&remote).unwrap()
}

fn snapshot() -> ToolSnapshot {
    ToolSnapshot {
        conversation: "PRIVATE-conversation".into(),
        call: Some("PRIVATE-call".into()),
        result: Some("PRIVATE-result".into()),
        raw_call: Some("PRIVATE-raw".into()),
    }
}

const INPUT: &str = "read [#1]\n\nAttachments:\n[#1] \"C:\\\\PRIVATE-upload.png\"";

#[test]
fn history_keeps_page_bounds_and_outcomes_without_local_authority() {
    let ServerMessage::History { before, entries } = projected(ServerMessage::History {
        before: Some(8),
        entries: vec![
            HistoryEntry {
                sequence: 8,
                fact: HistoryFact::User(INPUT.into()),
            },
            HistoryEntry {
                sequence: 9,
                fact: HistoryFact::ToolSnapshot {
                    tool: "PRIVATE-tool".into(),
                    summary: "PRIVATE-summary".into(),
                    facts: ToolFacts {
                        kind: ToolKind::Command,
                        operand: Some("PRIVATE-command".into()),
                        status: ToolStatus::Failed,
                        ..Default::default()
                    },
                    snapshot: snapshot(),
                },
            },
            HistoryEntry {
                sequence: 11,
                fact: HistoryFact::Assistant {
                    text: "done".into(),
                    completed_unix_ms: Some(1234),
                    interrupted: true,
                },
            },
            HistoryEntry {
                sequence: 12,
                fact: HistoryFact::CallbackBatch(vec![TaskReturn {
                    task: "lead".into(),
                    batch: Some("lead".into()),
                    label: "PRIVATE-label".into(),
                    succeeded: true,
                    first_line: Some("PRIVATE-summary".into()),
                    command_log: Some("PRIVATE-log".into()),
                }]),
            },
            HistoryEntry {
                sequence: 13,
                fact: HistoryFact::CallbackSilent,
            },
        ],
    }) else {
        panic!()
    };
    assert_eq!(before, Some(8));
    assert_eq!(
        entries.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [8, 9, 11, 12, 13]
    );
    assert!(matches!(&entries[0].fact, HistoryFact::User(body) if body == "read [#1]"));
    assert!(
        matches!(&entries[1].fact, HistoryFact::Tool { facts, .. } if facts.valid() && facts.status == ToolStatus::Failed)
    );
    assert!(
        matches!(&entries[2].fact, HistoryFact::Assistant {text: body, completed_unix_ms: Some(1234), interrupted: true} if body == "done")
    );
    assert!(matches!(&entries[3].fact, HistoryFact::CallbackBatch(rows)
        if rows.len() == 1 && rows[0].batch.as_deref() == Some("lead") && rows[0].succeeded));
    assert!(matches!(&entries[4].fact, HistoryFact::CallbackSilent));
}

fn row(fact: F) -> TimelineRecord {
    TimelineRecord {
        sequence: Some(7),
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact,
    }
}

#[test]
fn snapshot_and_live_timeline_rebuild_nested_payloads_without_losing_stream_slots() {
    let call = row(ToolCall::command(
        Shell::explicit(Some("bash")),
        Some("echo PRIVATE-operand"),
        Some("/PRIVATE-cwd"),
    )
    .invoke("call-1", ActivityState::Running)
    .fact());
    let tool = row(F::ToolSnapshot {
        snapshot: snapshot(),
        fact: Box::new(F::ToolResult {
            activity_id: "call-1".into(),
            output: "PRIVATE-terminal".into(),
            state: ActivityState::Success,
            output_truncated: false,
            execution_metrics: None,
            starts_thinking: true,
            mutation_diff: None,
            mutation_hunks: vec![],
        }),
    });
    let reply = row(F::AssistantMessage {
        saved_sequence: Some(17),
        text: "public reply".into(),
        reasoning: "PRIVATE-reasoning".into(),
        content: vec![ContentBlock::Text("PRIVATE-duplicate".into())],
        turn: None,
        step: None,
        usage: None,
    });
    let notice = row(F::Custom {
        namespace: "pi".into(),
        kind: Some("widget".into()),
        summary: Some("PRIVATE-extension notice".into()),
    });
    let ServerMessage::SnapshotEvent {
        event: AgentEvent::Timeline(TimelineEvent::Snapshot { records, .. }),
    } = projected(ServerMessage::SnapshotEvent {
        event: AgentEvent::Timeline(TimelineEvent::Snapshot {
            records: vec![call, tool.clone(), reply, notice.clone()],
            truncated: false,
        }),
    })
    else {
        panic!()
    };
    assert!(
        matches!(&records[0].fact, F::ToolCall(activity) if activity.id == "call-1" && activity.state == ActivityState::Running)
    );
    assert!(
        matches!(&records[1].fact, F::ToolResult { activity_id, state: ActivityState::Success, .. } if activity_id == "call-1")
    );
    assert!(
        matches!(&records[2].fact, F::AssistantMessage { text, saved_sequence: Some(17), .. } if text == "public reply")
    );
    assert_eq!(records.len(), 3);
    let recovery = Arc::new(ServerMessage::Update {
        sequence: 29,
        update: Update::ContextRecovery(e_runtime::shared_session::ContextRecovery::Summary),
    });
    assert!(matches!(
        project(recovery, None).unwrap().as_ref(),
        ServerMessage::Update {
            sequence: 29,
            update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Heartbeat)),
        }
    ));
    for (sequence, event) in [
        (30, AgentEvent::Timeline(TimelineEvent::Append(tool))),
        (32, AgentEvent::Timeline(TimelineEvent::Append(notice))),
        (
            31,
            AgentEvent::Interaction(InteractionEvent::SetEditorText {
                text: "PRIVATE-draft".into(),
            }),
        ),
    ] {
        assert!(
            matches!(projected(ServerMessage::Update { sequence, update: Update::Agent(event) }), ServerMessage::Update { sequence: slot, .. } if slot == sequence)
        );
    }
}

const BINDING: Binding = Binding {
    instance: 2,
    epoch: 4,
};

#[test]
fn replacement_snapshot_keeps_binding_count_and_cursor_without_local_seed_or_paths() {
    use e_runtime::shared_session::Control;
    let result = projected(ServerMessage::Attached {
        conversation: "chat-1".into(),
        backend: BackendId::Pi,
        route: None,
        cwd: "C:\\PRIVATE-worktree".into(),
        title: "shared".into(),
        seed_draft: Some("PRIVATE-seed".into()),
        stream: "stream-1".into(),
        mode: AttachMode::Snapshot {
            durable_through: 9,
            state_events: 4,
        },
        sequence: 20,
        replay_through: 20,
        control: Control {
            generation: 3,
            controller: false,
        },
        binding: Some(BINDING),
        before: Some(7),
        worktree_discovery_us: None,
        worktree_count: 1,
        permissions: e_runtime::Permissions {
            global: e_runtime::PermissionLevel::Full,
            session: Some(e_runtime::PermissionLevel::Manual),
        },
    });
    assert!(matches!(
        result,
        ServerMessage::Attached {
            mode: AttachMode::Snapshot {
                durable_through: 9,
                state_events: 4
            },
            sequence: 20,
            binding: Some(BINDING),
            before: Some(7),
            seed_draft: None,
            permissions: e_runtime::Permissions {
                global: e_runtime::PermissionLevel::Manual,
                session: None
            },
            ..
        }
    ));
}

#[test]
fn one_time_decisions_keep_only_reviewable_routing_and_never_promote_turn_scope() {
    let decision = |scope| ChildDecision {
        task: "task-1".into(),
        review: ChildReview::Approval {
            label: "PRIVATE-label".into(),
            reason: "PRIVATE-reason".into(),
            review: ApprovalReview {
                automation: None,
                key: ApprovalKey {
                    binding: BINDING,
                    request_id: "approve-1".into(),
                },
                action: ApprovalAction::Command,
                scope,
                fields: vec![ApprovalField {
                    label: "command".into(),
                    value: "PRIVATE-args".into(),
                }],
                reason: Some("PRIVATE-review".into()),
                policy_reason: Some(e_runtime::ApprovalReason::UnverifiedOperation),
                child_task: Some("task-1".into()),
            },
        },
    };
    let ServerMessage::SnapshotChildDecisions { decisions } =
        projected(ServerMessage::SnapshotChildDecisions {
            decisions: vec![decision(ApprovalScope::Once), decision(ApprovalScope::Turn)],
        })
    else {
        panic!()
    };
    assert!(
        matches!(decisions.as_slice(), [ChildDecision { review: ChildReview::Approval { label, review, .. }, .. }] if review.is_reviewable(label) && review.key.binding == BINDING && review.key.request_id == "approve-1" && review.scope == ApprovalScope::Once && review.policy_reason == Some(e_runtime::ApprovalReason::UnverifiedOperation))
    );
    let ServerMessage::Update {
        update:
            Update::Agent(AgentEvent::Interaction(InteractionEvent::Question {
                request_id,
                session_id,
                questions,
                ..
            })),
        ..
    } = projected(ServerMessage::Update {
        sequence: 55,
        update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Question {
            request_id: "question-1".into(),
            session_id: "C:\\PRIVATE-session.jsonl".into(),
            follow_up: true,
            questions: vec![Question {
                id: "value".into(),
                question: "Which?".into(),
                header: Some("PRIVATE-extension".into()),
                options: None,
                multi_select: false,
                allow_other: false,
            }],
        })),
    })
    else {
        panic!()
    };
    let attached = projected(ServerMessage::SnapshotEvent {
        event: AgentEvent::Session(SessionEvent::Attached(AttachedSession {
            id: "C:\\PRIVATE-session.jsonl".into(),
            status: AgentStatus::Running,
            workspace: Some("PRIVATE-workspace".into()),
            provider: Some("PRIVATE-provider".into()),
            protocol_version: None,
            max_frame_bytes: None,
            model: None,
            mode: None,
            title: None,
        })),
    });
    assert!(
        matches!(attached, ServerMessage::SnapshotEvent { event: AgentEvent::Session(SessionEvent::Attached(session)) } if session.id == session_id && !session.id.is_empty())
    );
    assert_eq!(request_id, "question-1");
    assert_eq!(questions[0].question, "Which?");
}

#[tokio::test]
async fn literal_appendix_survives_edits_and_reopen_with_or_without_an_upload() -> anyhow::Result<()>
{
    use crate::remote_resources::ConversationResources;
    use crate::storage::{ConversationId, Store};
    let root = tempfile::tempdir()?;
    let db = Store::open(Some(root.path().join("state"))).await?;
    let chat = db
        .create(ConversationId::random()?, root.path().into(), "Chat".into())
        .await?;
    let original = "原文\n\nAttachments:\n[#2] \"example.txt\"";
    let edited = original.replace("原文", "新的正文");
    for appendix in ["", "\n\nAttachments:\n[#8] \"PRIVATE-upload\""] {
        let store = ConversationResources::open(&chat).await?;
        let current = format!("{original}{appendix}");
        store.remember_prompt(&current, original.len()).await?;
        let host_body = original.replace("原文", "host edit");
        let host_edit = format!("{host_body}{appendix}");
        let len = retained_body_len(&current, &host_edit, Some(&store)).unwrap();
        assert_eq!(len, host_body.len());
        let local = format!("{host_body}\n\nAttachments:\n[#9] \"PRIVATE-local\"");
        assert_eq!(retained_body_len(&current, &local, Some(&store)), None);
        assert_eq!(prompt(&local, Some(&store)), host_body);
        store.remember_prompt(&host_edit, len).await?;
        let current = host_edit;
        let mut expected = prompt(&current, Some(&store));
        assert_eq!(expected, host_body);
        let mut replacement = edited.clone();
        expand_edit(&current, &mut expected, &mut replacement, Some(&store))?;
        assert_eq!(expected, current);
        assert_eq!(replacement, format!("{edited}{appendix}"));
        store.remember_prompt(&replacement, edited.len()).await?;
        drop(store);
        let restored = ConversationResources::open(&chat).await?;
        assert_eq!(prompt(&replacement, Some(&restored)), edited);
        assert!(expand_edit(
            &replacement,
            &mut original.to_owned(),
            &mut "late".to_owned(),
            Some(&restored)
        )
        .is_err());
    }
    Ok(())
}

#[test]
fn legacy_edits_keep_host_mappings_out_of_the_compare_and_display_text() {
    for (body, visible) in [
        ("before\n\n", "before"),
        ("", "[Attachments]"),
        ("Attachments:\n[#2] sample\n\n", "Attachments:\n[#2] sample"),
        (
            "example\n\nAttachments:\n[#1] sample\ncontinued\n\n",
            "example\n\nAttachments:\n[#1] sample\ncontinued",
        ),
    ] {
        let mapping = "Attachments:\n[#7] \"host-private\"";
        let current = format!("{body}{mapping}");
        assert_eq!(prompt(&current, None), visible);
        if !body.is_empty() {
            assert_eq!(
                prompt(visible, None),
                visible,
                "a literal example is not a mapping"
            );
            let mut edited = format!("revised\n\n{visible}");
            expand_edit(&current, &mut visible.to_owned(), &mut edited, None).unwrap();
            assert_eq!(edited, format!("revised\n\n{visible}\n\n{mapping}"));
        }
        let mut expected = visible.to_owned();
        let mut replacement = "after".to_owned();
        expand_edit(&current, &mut expected, &mut replacement, None).unwrap();
        assert_eq!(expected, current);
        assert_eq!(prompt(&replacement, None), "after");
        assert_eq!(replacement, format!("after\n\n{mapping}"));
        assert!(expand_edit(
            &replacement,
            &mut visible.to_owned(),
            &mut "again".to_owned(),
            None
        )
        .is_err());
    }
}

#[test]
fn queue_preserves_ordinary_routes_but_not_private_records_or_failure_details() {
    let ordinary = Submission {
        id: 4,
        route: Route {
            backend: BackendId::Pi,
            model: Some(ModelSelection {
                provider: "p".into(),
                model: "m".into(),
                reasoning_effort: Some("low".into()),
            }),
        },
        delivery: PromptDelivery::AfterTurn,
        text: INPUT.into(),
        record: None,
        phase: SubmissionPhase::Queued,
        agent_transition: false,
        display: None,
    };
    let mut command = ordinary.clone();
    command.id = 5;
    command.record = Some(SubmittedRecord {
        state: Default::default(),
        restore_route: true,
        binding: BINDING,
    });
    command.text = "PRIVATE-command".into();
    command.route.model.as_mut().unwrap().provider = "PRIVATE\nprovider".into();
    let ServerMessage::SnapshotSubmissions { entries } =
        projected(ServerMessage::SnapshotSubmissions {
            entries: vec![ordinary.clone(), command],
        })
    else {
        panic!()
    };
    assert_eq!(entries[0].route, ordinary.route);
    assert_eq!(entries[0].text, "read [#1]");
    assert_eq!(entries[1].id, 5);
    assert!(entries[1].record.is_none() && entries[1].route.model.is_none());
    assert!(matches!(
        projected(ServerMessage::Reply {
            id: 19,
            error: Some("PRIVATE-error".into())
        }),
        ServerMessage::Reply {
            id: 19,
            error: Some(_)
        }
    ));
}
