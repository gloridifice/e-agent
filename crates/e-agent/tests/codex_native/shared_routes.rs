use super::*;

pub(super) const FIRST: &str = "fixture route first";
const FOLLOWUP: &str = "fixture route follow-up";
const MODEL_CHANGE: &str = "fixture live model change";
const FINISH: &str = "route-source-finished";
const RELEASE: &str = "release-candidate";
const CHILD: &str = "fixture child across handoff";
const TOOL_SENTINEL: &str = "fixture-diag-tool-963ad";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Candidate {
    Ready,
    Cancelled,
    WorkspaceChanged,
    Failed,
    PromptRejected,
}

pub(super) async fn run() {
    for loss in [Loss::Exit, Loss::Restart, Loss::FailedTurn, Loss::ForceEnd] {
        tokio::time::timeout(Duration::from_secs(35), parent_loss(loss))
            .await
            .unwrap_or_else(|_| panic!("parent recovery timed out ({loss:?})"));
    }
    for (delivery, outcome) in [
        (PromptDelivery::Asap, Candidate::Ready),
        (PromptDelivery::AfterTurn, Candidate::Ready),
        (PromptDelivery::AfterTurn, Candidate::Cancelled),
        (PromptDelivery::AfterTurn, Candidate::WorkspaceChanged),
        (PromptDelivery::AfterTurn, Candidate::Failed),
        (PromptDelivery::AfterTurn, Candidate::PromptRejected),
    ] {
        tokio::time::timeout(Duration::from_secs(25), handoff(delivery, outcome, false))
            .await
            .unwrap_or_else(|_| panic!("{delivery:?} {outcome:?} handoff timed out"));
    }
    tokio::time::timeout(Duration::from_secs(25), model_change())
        .await
        .expect("live model change timed out");
    queue_transitions().await;
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Loss {
    Exit,
    Restart,
    FailedTurn,
    ForceEnd,
}

async fn parent_loss(loss: Loss) {
    use e_server::storage::{TaskChildState, TaskDeliveryState};
    let (temp, endpoint, mut server, mut client, control, conversation) = setup(false).await;
    let cwd = temp.path();
    let snapshot = || ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(Cursor {
                stream: "expired".into(),
                sequence: 0,
                before: None,
            }),
        },
    };
    let failed = loss == Loss::FailedTurn;
    fs::write(
        cwd.join(if failed { "fail-turn" } else { "exit-parent" }),
        [],
    )
    .unwrap();
    if loss == Loss::Exit {
        fs::write(cwd.join("review-detached"), []).unwrap();
    }
    let request = shared_children::request;
    request(
        &mut client,
        control,
        None,
        1,
        submit(FIRST, PromptDelivery::Asap),
        None,
    )
    .await;
    let source = binding(&mut client).await;
    user(&mut client, FIRST).await;
    request(
        &mut client,
        control,
        Some(source),
        2,
        Action::DelegateCodex {
            brief: CHILD.into(),
        },
        None,
    )
    .await;
    wait_file(cwd, "child-started").await;
    fs::write(cwd.join(FINISH), []).unwrap();
    loop {
        match shared_frame(&mut client).await {
            ServerMessage::Update {
                update: Update::Binding(None),
                ..
            } => {
                assert!(!failed, "a failed turn need not retire the worker");
                break;
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } if failed && matches!(record.fact, TimelineFact::RunFinished) => break,
            _ => {}
        }
    }
    let id = ConversationId::parse(&conversation).unwrap();
    let tasks = || Store::inspect_tasks(Some(endpoint.state_dir().to_owned()), id.clone(), None);
    assert!(
        !cwd.join("child-interrupted").exists(),
        "parent exit sent a native interrupt to an independent child"
    );
    assert_eq!(
        tasks().await.unwrap()[0].child_state,
        TaskChildState::Running,
        "retiring a failed parent stopped its independent child"
    );
    if loss == Loss::ForceEnd {
        client
            .send(&ClientMessage::Act {
                id: 3,
                generation: control.generation,
                binding: None,
                action: Action::ForceEnd,
            })
            .await
            .unwrap();
        loop {
            match shared_frame(&mut client).await {
                ServerMessage::Reply { id: 3, error } => {
                    assert!(
                        error.is_none(),
                        "verified child cleanup must not block recovery: {error:?}"
                    );
                    break;
                }
                ServerMessage::Update {
                    update: Update::Failure(message),
                    ..
                } => {
                    assert_eq!(
                        message,
                        "Conversation work was force ended; native completion was not confirmed"
                    );
                }
                _ => {}
            }
        }
        assert!(cwd.join("child-interrupted").exists());
        let row = tasks().await.unwrap().remove(0);
        assert_eq!(row.child_state, TaskChildState::Cancelled);
        assert_ne!(row.delivery_state, TaskDeliveryState::Pending);
        assert_ne!(row.delivery_state, TaskDeliveryState::Consumed);
        server.kill().await.unwrap();
        return;
    }
    let control = if loss == Loss::Exit {
        use e_runtime::shared_session::ChildReview;
        fs::write(cwd.join("review-now"), []).unwrap();
        loop {
            if matches!(shared_frame(&mut client).await,ServerMessage::Update{update:Update::ChildDecisions(rows),..} if !rows.is_empty())
            {
                break;
            }
        }
        client.send(&ClientMessage::Detach).await.unwrap();
        drop(client);
        wait_for_detach(&endpoint, &conversation).await;
        client = endpoint.connect().await.unwrap();
        client.send(&snapshot()).await.unwrap();
        let ServerMessage::Attached {
            binding: None,
            control,
            mode: AttachMode::Snapshot { state_events, .. },
            ..
        } = shared_message(&mut client).await
        else {
            panic!("review must not revive the parent")
        };
        assert!(matches!(
            shared_message(&mut client).await,
            ServerMessage::History { .. }
        ));
        let mut review_action = None;
        for _ in 0..state_events {
            if let ServerMessage::SnapshotChildDecisions { decisions } =
                shared_message(&mut client).await
            {
                let child = &decisions[0];
                let ChildReview::Approval { review, .. } = &child.review else {
                    panic!("missing child review")
                };
                review_action = Some(shared_children::approval(child, &review.key));
            }
        }
        request(
            &mut client,
            control,
            None,
            1,
            review_action.expect("lost exact review"),
            None,
        )
        .await;
        wait_file(cwd, "detached-child-denied").await;
        control
    } else {
        control
    };
    fs::write(cwd.join("finish-child"), []).unwrap();
    let task = loop {
        let row = tasks().await.unwrap().remove(0);
        if row.child_state != TaskChildState::Running {
            assert_eq!(row.child_state, TaskChildState::Completed);
            assert_eq!(row.delivery_state, TaskDeliveryState::Pending);
            break row;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let mut expected = vec![task.id.as_str().to_owned()];
    let control = if loss == Loss::Restart {
        drop(client);
        server.kill().await.unwrap();
        expected.extend(
            seed_finished_command_and_watch(&endpoint, &task)
                .await
                .unwrap(),
        );
        (server, client) = start_shared_server(&endpoint, &cwd.join("fixture.log")).await;
        client.send(&snapshot()).await.unwrap();
        let ServerMessage::Attached {
            binding: None,
            control,
            mode: AttachMode::Snapshot { state_events, .. },
            ..
        } = shared_message(&mut client).await
        else {
            panic!("restart must not launch a parent")
        };
        assert!(matches!(
            shared_message(&mut client).await,
            ServerMessage::History { .. }
        ));
        let mut restored = Vec::new();
        for _ in 0..state_events {
            if let ServerMessage::SnapshotChildTasks { tasks, .. } =
                shared_message(&mut client).await
            {
                restored.extend(tasks);
            }
        }
        assert!(restored.iter().all(|row| row.returning()));
        assert_eq!(
            restored.iter().map(|row| &row.task).collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
        assert!(!cwd.join("pi-started").exists());
        control
    } else {
        control
    };
    fs::write(cwd.join(RELEASE), []).unwrap();
    let action = if failed {
        submit(FOLLOWUP, PromptDelivery::AfterTurn)
    } else {
        pi(FOLLOWUP, PromptDelivery::AfterTurn)
    };
    request(
        &mut client,
        control,
        failed.then_some(source),
        3,
        action,
        None,
    )
    .await;
    user(&mut client, FOLLOWUP).await;
    let wire =
        fs::read_to_string(cwd.join(if failed { "codex-input" } else { "pi-input" })).unwrap();
    assert!(wire.starts_with(FOLLOWUP));
    let mut last = 0;
    for id in &expected {
        assert_eq!(wire.matches(id.as_str()).count(), 1);
        let pos = wire.find(id).unwrap();
        assert!(pos > last);
        last = pos;
    }
    if loss == Loss::Restart {
        assert!(wire.contains("nonzero") && wire.contains("watched interval"));
        assert_eq!(wire.matches("</e_command_result>").count(), 1);
    }
    assert!(wire.contains("finished under original binding"));
    assert!(!wire.contains("Continue the original user request"));
    let mut entered = Vec::new();
    while entered.len() < expected.len() {
        if let ServerMessage::Update {
            update: Update::CallbackEntered(rows),
            ..
        } = shared_message(&mut client).await
        {
            entered.extend(rows.into_iter().map(|row| row.task));
        }
    }
    assert_eq!(entered, expected);
    while tasks()
        .await
        .unwrap()
        .iter()
        .any(|row| row.delivery_state != TaskDeliveryState::Consumed)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if failed {
        assert_eq!(
            fs::read_to_string(cwd.join("fixture.log"))
                .unwrap()
                .lines()
                .filter(|s| *s == "routed-prompt")
                .count(),
            3
        );
    } else {
        assert_eq!(
            fs::read_to_string(cwd.join("pi-prompt")).unwrap(),
            format!("{FOLLOWUP}\n")
        );
    }
    let mut replay = endpoint.connect().await.unwrap();
    replay.send(&snapshot()).await.unwrap();
    assert!(matches!(
        shared_message(&mut replay).await,
        ServerMessage::Attached {
            mode: AttachMode::Snapshot { .. },
            ..
        }
    ));
    let ServerMessage::History { entries, .. } = shared_message(&mut replay).await else {
        panic!("expected replacement history")
    };
    use e_runtime::shared_session::HistoryFact;
    let display: Vec<_> = entries
        .iter()
        .filter_map(|entry| match &entry.fact {
            HistoryFact::User(text) if text.starts_with(FOLLOWUP) => Some(text.as_str()),
            HistoryFact::CallbackBatch(rows) => Some(rows[0].task.as_str()),
            HistoryFact::CallbackSilent => Some("silent"),
            _ => None,
        })
        .collect();
    assert_eq!(
        display,
        std::iter::once(FOLLOWUP)
            .chain(expected.iter().map(String::as_str))
            .collect::<Vec<_>>()
    );
    server.kill().await.unwrap();
    let history = e_server::storage::Inspection::new(Some(endpoint.state_dir().to_owned()))
        .history(id)
        .await
        .unwrap()
        .page(Default::default())
        .await
        .unwrap();
    use e_server::storage::RecordContent;
    let entries: Vec<_> = history
        .records
        .iter()
        .filter_map(|(_, record)| match &record.content {
            RecordContent::User { text } if text.starts_with(FOLLOWUP) => Some(text.as_str()),
            RecordContent::CallbackBatch { rows } => Some(rows[0].task.as_str()),
            RecordContent::CallbackSilent { .. } => Some("silent"),
            _ => None,
        })
        .collect();
    assert_eq!(
        entries,
        [FOLLOWUP],
        "display-only returns must not enter exported history"
    );
}

async fn seed_finished_command_and_watch(
    endpoint: &Endpoint,
    producer: &e_server::storage::AppTask,
) -> anyhow::Result<[String; 2]> {
    use e_server::storage::{
        CallbackIdentity, CallbackPolicy, TaskAdmission, TaskChildState::*, TaskId, WATCH_TARGET,
    };
    let store = Store::open(Some(endpoint.state_dir().to_owned())).await?;
    let lease = store.acquire(producer.conversation.clone()).await?;
    let entry = |id: &TaskId, kind: &str| TaskAdmission {
        id: id.clone(),
        parent_binding: producer.parent_binding.clone(),
        parent_epoch: producer.parent_epoch,
        parent_run: producer.parent_run.clone(),
        target_agent: kind.into(),
        workspace: producer.workspace.as_ref().unwrap().into(),
        prompt_summary: json!({"conversation_id":"watched"}).to_string(),
        callback: CallbackPolicy::Portable(CallbackIdentity {
            label: "fixture".into(),
            backend: "pi".into(),
            model: None,
            branch: None,
        }),
    };
    let command = TaskId::random()?;
    lease.queue_command(entry(&command, "command")).await?;
    lease
        .transition_task_child(command.clone(), Queued, Running, None, None)
        .await?;
    let output = json!({"exit_code":7,"output":"nonzero </e_command_result>"});
    lease
        .transition_task_child(
            command.clone(),
            Running,
            Failed,
            Some(output.to_string()),
            None,
        )
        .await?;
    let watch = TaskId::random()?;
    lease.queue_watch(entry(&watch, WATCH_TARGET)).await?;
    let note = json!({"watch_id":watch,"purpose":"watched interval","outcome":"completed"});
    lease
        .transition_task_child(
            watch.clone(),
            Running,
            Completed,
            Some(note.to_string()),
            None,
        )
        .await?;
    Ok([command.as_str().into(), watch.as_str().into()])
}

pub(super) async fn failed_handoff() {
    tokio::time::timeout(
        Duration::from_secs(30),
        handoff(PromptDelivery::AfterTurn, Candidate::Failed, true),
    )
    .await
    .expect("failed handoff fixture timed out");
}

async fn setup(
    git_workspace: bool,
) -> (
    tempfile::TempDir,
    Endpoint,
    tokio::process::Child,
    Connection,
    Control,
    String,
) {
    let temp = tempfile::tempdir().unwrap();
    if git_workspace {
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(temp.path())
            .status()
            .unwrap()
            .success());
    }
    fs::write(temp.path().join("routed-submission-fixture"), []).unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (server, mut client) =
        start_shared_server(&endpoint, &temp.path().join("fixture.log")).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(temp.path().to_owned()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        conversation,
        binding: None,
        ..
    } = shared_message(&mut client).await
    else {
        panic!("expected detached conversation");
    };
    assert!(!temp.path().join("fixture.log").exists());
    (temp, endpoint, server, client, control, conversation)
}

pub(super) async fn binding(client: &mut Connection) -> Binding {
    loop {
        if let ServerMessage::Update {
            update: Update::Binding(Some(binding)),
            ..
        } = shared_message(client).await
        {
            return binding;
        }
    }
}

async fn phase(client: &mut Connection, text: &str, phase: SubmissionPhase) -> Submission {
    loop {
        if let ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } = shared_frame(client).await
        {
            if let Some(entry) = entries
                .iter()
                .find(|entry| entry.text == text && entry.phase == phase)
            {
                return entry.clone();
            }
        }
    }
}

async fn user(client: &mut Connection, expected: &str) {
    loop {
        if let ServerMessage::Update {
            update: Update::SubmissionEcho { record, .. },
            ..
        } = shared_message(client).await
        {
            if matches!(record.fact, TimelineFact::UserMessage { ref text, .. } if text == expected)
            {
                return;
            }
        }
    }
}

fn pi(text: &str, delivery: PromptDelivery) -> Action {
    Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery,
    }
}

async fn handoff(delivery: PromptDelivery, outcome: Candidate, verify_shutdown: bool) {
    let (temp, endpoint, mut server, mut client, control, conversation) =
        setup(outcome == Candidate::WorkspaceChanged).await;
    let cwd = temp.path();
    if delivery == PromptDelivery::Asap {
        fs::write(cwd.join("interrupt-source"), []).unwrap();
    }
    if outcome == Candidate::Failed {
        fs::write(cwd.join("fail-candidate"), []).unwrap();
    } else if outcome == Candidate::PromptRejected {
        fs::write(cwd.join("reject-target-prompt"), []).unwrap();
    }
    let request = shared_children::request;
    request(
        &mut client,
        control,
        None,
        1,
        submit(FIRST, PromptDelivery::Asap),
        None,
    )
    .await;
    let startup = phase(&mut client, FIRST, SubmissionPhase::Preparing).await;
    assert_eq!(
        startup.display.unwrap().progress,
        SubmissionProgress::Starting
    );
    let source = binding(&mut client).await;
    let dispatched = phase(&mut client, FIRST, SubmissionPhase::Dispatched).await;
    let display = dispatched.display.unwrap();
    assert_eq!(display.progress, SubmissionProgress::Sending);
    assert!(display.notice.is_none());
    user(&mut client, FIRST).await;
    if delivery == PromptDelivery::Asap {
        request(
            &mut client,
            control,
            Some(source),
            2,
            Action::DelegateCodex {
                brief: CHILD.into(),
            },
            None,
        )
        .await;
        wait_file(cwd, "child-started").await;
    }
    request(
        &mut client,
        control,
        Some(source),
        3,
        pi(FOLLOWUP, delivery),
        None,
    )
    .await;
    if delivery == PromptDelivery::Asap {
        let entry = phase(&mut client, FOLLOWUP, SubmissionPhase::Interrupting).await;
        assert_eq!(
            entry.display.unwrap().progress,
            SubmissionProgress::Switching
        );
        wait_file(cwd, "interrupt-acknowledged").await;
    } else {
        let entry = phase(&mut client, FOLLOWUP, SubmissionPhase::Waiting).await;
        assert!(
            entry.display.is_none(),
            "AfterTurn must stay in the waiting strip until eligible"
        );
    }
    assert!(
        !cwd.join("pi-started").exists(),
        "target started before authoritative source settlement"
    );
    fs::write(cwd.join(FINISH), []).unwrap();
    let preparing = phase(&mut client, FOLLOWUP, SubmissionPhase::Preparing).await;
    assert_eq!(
        preparing.display.unwrap().progress,
        SubmissionProgress::Switching
    );
    let pending = preparing.id;
    wait_file(cwd, "pi-started").await;
    assert!(!cwd.join("pi-prompt").exists());

    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    wait_for_detach(&endpoint, &conversation).await;
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(Cursor {
                    stream: "expired".into(),
                    sequence: 0,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        binding: Some(attached),
        control,
        mode: AttachMode::Snapshot { state_events, .. },
        ..
    } = shared_message(&mut client).await
    else {
        panic!("missing handoff snapshot");
    };
    assert_eq!(attached, source);
    assert!(control.controller);
    assert!(matches!(
        shared_message(&mut client).await,
        ServerMessage::History { .. }
    ));
    let mut found = false;
    for _ in 0..state_events {
        if let ServerMessage::SnapshotSubmissions { entries } = shared_message(&mut client).await {
            found = matches!(entries.as_slice(), [entry] if entry.id == pending && entry.text == FOLLOWUP && entry.route.backend == BackendId::Pi && entry.agent_transition && entry.display.as_ref().is_some_and(|display| display.progress == SubmissionProgress::Switching));
        }
    }
    assert!(found, "handoff ownership or target was lost on reattach");
    if matches!(
        outcome,
        Candidate::Cancelled | Candidate::Failed | Candidate::WorkspaceChanged
    ) {
        if outcome == Candidate::WorkspaceChanged {
            // An unavailable Git query is advisory. Supply a verifiable, different common directory.
            fs::rename(cwd.join(".git"), cwd.join("saved-git")).unwrap();
            fs::write(cwd.join(".git"), "gitdir: saved-git\n").unwrap();
        }
        if outcome != Candidate::Cancelled {
            fs::write(cwd.join(RELEASE), []).unwrap();
            let failed = phase(&mut client, FOLLOWUP, SubmissionPhase::Failed).await;
            assert_eq!(failed.id, pending);
            let display = failed.display.unwrap();
            assert!(display.failure.is_some() && display.notice.is_none());
            if outcome == Candidate::WorkspaceChanged {
                assert!(display.failure.unwrap().contains("workspace"));
                fs::remove_file(cwd.join(".git")).unwrap();
                fs::rename(cwd.join("saved-git"), cwd.join(".git")).unwrap();
            }
        }
        request(
            &mut client,
            control,
            Some(source),
            1,
            Action::CancelQueuedPrompt {
                submission: pending,
            },
            None,
        )
        .await;
        assert_retired(&cwd.join("candidate-lifetime"));
        fs::write(cwd.join(RELEASE), []).unwrap();
        if !verify_shutdown {
            request(
                &mut client,
                control,
                Some(source),
                2,
                submit("fixture original still attached", PromptDelivery::Asap),
                None,
            )
            .await;
            user(&mut client, "fixture original still attached").await;
        }
        assert!(!cwd.join("interrupt-acknowledged").exists());
        assert!(
            !cwd.join("pi-prompt").exists(),
            "cancelled candidate sent a prompt"
        );
    } else {
        fs::write(cwd.join(RELEASE), []).unwrap();
        let committed = binding(&mut client).await;
        assert_ne!(committed, source);
        let sent = phase(&mut client, FOLLOWUP, SubmissionPhase::Dispatched).await;
        let notice = sent.display.unwrap().notice.unwrap();
        assert_eq!(notice.text, "codex (fixture-model) -> pi (pi-fixture)");
        if outcome == Candidate::PromptRejected {
            let failed = phase(&mut client, FOLLOWUP, SubmissionPhase::Failed).await;
            assert_eq!(failed.id, pending);
            let display = failed.display.unwrap();
            assert!(display.failure.is_some());
            assert_eq!(display.notice.as_ref(), Some(&notice));
            let mut observer = endpoint.connect().await.unwrap();
            observer
                .send(&ClientMessage::Attach {
                    target: AttachTarget::Existing {
                        conversation: conversation.clone(),
                        cursor: Some(Cursor {
                            stream: "expired".into(),
                            sequence: 0,
                            before: None,
                        }),
                    },
                })
                .await
                .unwrap();
            let ServerMessage::Attached {
                mode: AttachMode::Snapshot { state_events, .. },
                ..
            } = shared_message(&mut observer).await
            else {
                panic!("expected a replacement snapshot");
            };
            let ServerMessage::History { entries, .. } = shared_message(&mut observer).await else {
                panic!("missing history");
            };
            assert!(
                entries
                    .iter()
                    .all(|entry| entry.sequence != notice.sequence),
                "snapshot must not render the durable notice twice"
            );
            let mut recovered = false;
            for _ in 0..state_events {
                if let ServerMessage::SnapshotSubmissions { entries } =
                    shared_message(&mut observer).await
                {
                    recovered = entries.iter().any(|entry| {
                        entry.id == pending
                            && entry
                                .display
                                .as_ref()
                                .and_then(|display| display.notice.as_ref())
                                == Some(&notice)
                    });
                }
            }
            assert!(recovered);
            client
                .send(&ClientMessage::Act {
                    generation: control.generation,
                    id: 1,
                    binding: Some(committed),
                    action: Action::CancelQueuedPrompt {
                        submission: pending,
                    },
                })
                .await
                .unwrap();
            loop {
                match shared_frame(&mut client).await {
                    ServerMessage::Update {
                        update: Update::Binding(binding),
                        ..
                    } => assert_eq!(binding, Some(committed)),
                    ServerMessage::Reply { id: 1, error } => {
                        assert_eq!(error, None);
                        break;
                    }
                    _ => {}
                }
            }
        } else {
            user(&mut client, FOLLOWUP).await;
        }
        assert_eq!(
            fs::read_to_string(cwd.join("pi-prompt")).unwrap(),
            format!("{FOLLOWUP}\n")
        );
        if delivery == PromptDelivery::Asap {
            use e_server::storage::{TaskChildState, TaskDeliveryState};
            fs::write(cwd.join("finish-child"), []).unwrap();
            let id = ConversationId::parse(&conversation).unwrap();
            loop {
                let tasks = Store::inspect_tasks(
                    Some(endpoint.state_dir().to_path_buf()),
                    id.clone(),
                    None,
                )
                .await
                .unwrap();
                assert!(
                    !tasks
                        .iter()
                        .any(|t| t.delivery_state == TaskDeliveryState::Unreconciled),
                    "Pi did not settle the transferred callback"
                );
                if matches!(tasks.as_slice(), [task] if task.child_state == TaskChildState::Completed && task.delivery_state == TaskDeliveryState::Consumed)
                {
                    let delivery: Value =
                        serde_json::from_slice(&fs::read(cwd.join("pi-callback")).unwrap())
                            .unwrap();
                    assert_eq!(delivery["task_id"], tasks[0].id.as_str());
                    assert!(delivery["content"]
                        .as_str()
                        .unwrap()
                        .contains("finished under original binding"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(
                fs::read_to_string(cwd.join("pi-prompt")).unwrap(),
                format!("{FOLLOWUP}\n")
            );
        } else {
            assert!(!cwd.join("interrupt-acknowledged").exists());
        }
    }
    if verify_shutdown {
        client.send(&ClientMessage::Detach).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(8), server.wait())
            .await
            .expect("failed candidate must not hold shutdown")
            .unwrap()
            .success());
        let wire = fs::read_to_string(cwd.join("fixture.log")).unwrap();
        assert_eq!(
            wire.lines().filter(|line| *line == "routed-prompt").count(),
            1
        );
        let read = e_server::storage::Inspection::new(Some(endpoint.state_dir().to_owned()));
        let records = read
            .history(ConversationId::parse(&conversation).unwrap())
            .await
            .unwrap()
            .page(Default::default())
            .await
            .unwrap();
        assert!(records.records.iter().any(|(_, record)| matches!(
            &record.content, e_server::storage::RecordContent::ToolSummary { summary, .. } if summary.contains(TOOL_SENTINEL)
        )));
        println!(
            "Failed handoff: 1 source dispatch, no candidate dispatch, tool outcome preserved"
        );
    } else {
        server.kill().await.unwrap();
    }
}

async fn wait_file(cwd: &std::path::Path, file: &str) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !cwd.join(file).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "missing {file}; native log: {:?}",
            fs::read_to_string(cwd.join("fixture.log"))
        )
    });
}

async fn model_change() {
    let (temp, _, mut server, mut client, control, _) = setup(false).await;
    let cwd = temp.path();
    let request = shared_children::request;
    request(
        &mut client,
        control,
        None,
        1,
        submit(FIRST, PromptDelivery::Asap),
        None,
    )
    .await;
    let original = binding(&mut client).await;
    user(&mut client, FIRST).await;
    request(
        &mut client,
        control,
        Some(original),
        2,
        Action::Submit {
            text: MODEL_CHANGE.into(),
            route: Route {
                backend: BackendId::Codex,
                model: Some(ModelSelection {
                    provider: "test".into(),
                    model: "fixture-switch".into(),
                    reasoning_effort: Some("persistent".into()),
                }),
            },
            delivery: PromptDelivery::Asap,
        },
        None,
    )
    .await;
    phase(&mut client, MODEL_CHANGE, SubmissionPhase::Waiting).await;
    assert!(!cwd.join("live-settings").exists());
    fs::write(cwd.join(FINISH), []).unwrap();
    loop {
        match shared_message(&mut client).await {
            ServerMessage::Update {
                update: Update::Binding(binding),
                ..
            } => assert_eq!(binding, Some(original)),
            ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } if matches!(record.fact, TimelineFact::UserMessage { ref text, .. } if text == MODEL_CHANGE) => {
                break
            }
            _ => {}
        }
    }
    assert!(!cwd.join("interrupt-acknowledged").exists());
    assert_eq!(
        fs::read_to_string(cwd.join("live-settings")).unwrap(),
        "fixture-switch:persistent"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("fixture.log"))
            .unwrap()
            .lines()
            .filter(|line| *line == "spawned")
            .count(),
        1
    );
    server.kill().await.unwrap();
}

async fn queue_transitions() {
    let (temp, _, mut server, mut client, control, _) = setup(false).await;
    fs::write(temp.path().join("route-approval"), []).unwrap();
    let request = shared_children::request;
    request(
        &mut client,
        control,
        None,
        1,
        submit(FIRST, PromptDelivery::Asap),
        None,
    )
    .await;
    let source = binding(&mut client).await;
    loop {
        if matches!(
            shared_message(&mut client).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. })),
                ..
            }
        ) {
            break;
        }
    }
    async fn mutate(
        client: &mut Connection,
        control: Control,
        binding: Binding,
        id: u64,
        action: Action,
    ) -> Vec<e_runtime::shared_session::Submission> {
        client
            .send(&ClientMessage::Act {
                generation: control.generation,
                id,
                binding: Some(binding),
                action,
            })
            .await
            .unwrap();
        let mut entries = None;
        loop {
            match shared_message(client).await {
                ServerMessage::Update {
                    update: Update::Submissions(queue),
                    ..
                } => entries = Some(queue),
                ServerMessage::Reply {
                    id: actual,
                    error: None,
                } if actual == id => return entries.expect("missing queue projection"),
                _ => {}
            }
        }
    }
    request(
        &mut client,
        control,
        Some(source),
        2,
        pi("pi later", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    request(
        &mut client,
        control,
        Some(source),
        3,
        submit("codex later", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    let queue = mutate(
        &mut client,
        control,
        source,
        4,
        pi("pi first", PromptDelivery::Asap),
    )
    .await;
    let view = |entries: &[e_runtime::shared_session::Submission]| {
        entries
            .iter()
            .map(|entry| {
                (
                    entry.text.clone(),
                    entry.route.backend,
                    entry.agent_transition,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        view(&queue),
        [
            ("pi first".into(), BackendId::Pi, true),
            ("pi later".into(), BackendId::Pi, false),
            ("codex later".into(), BackendId::Codex, true),
        ]
    );
    let updated = mutate(
        &mut client,
        control,
        source,
        5,
        Action::CancelQueuedPrompt {
            submission: queue[0].id,
        },
    )
    .await;
    assert_eq!(
        view(&updated),
        [
            ("pi later".into(), BackendId::Pi, true),
            ("codex later".into(), BackendId::Codex, true),
        ]
    );
    assert_eq!((updated[0].id, updated[1].id), (queue[1].id, queue[2].id));
    assert!(!temp.path().join("pi-started").exists());
    server.kill().await.unwrap();
}

pub(super) fn hold_worker(name: &str) -> fs::File {
    let file = fs::File::create(name).unwrap();
    file.try_lock()
        .expect("another worker still owns this role");
    file
}

fn assert_retired(path: &std::path::Path) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .try_lock()
        .expect("previous worker still running");
}

pub(super) fn native_pi(args: &[String]) {
    let bot_fixture = std::path::Path::new("bot-pi").exists();
    let memory_fixture = std::path::Path::new("memory-fixture").exists();
    let _worker = (!bot_fixture && !memory_fixture).then(|| hold_worker("candidate-lifetime"));
    if !bot_fixture && !memory_fixture {
        fs::write("pi-started", []).unwrap();
        wait_for_gate(RELEASE);
    }
    if std::path::Path::new("fail-candidate").exists() {
        return;
    }
    let dir = args
        .windows(2)
        .find(|pair| pair[0] == "--session-dir")
        .unwrap();
    let session = std::path::Path::new(&dir[1]).join("routed-fixture.jsonl");
    let hook = args
        .iter()
        .find(|arg| arg.ends_with("pie-permission.mjs"))
        .unwrap();
    let source = fs::read_to_string(hook).unwrap();
    let tag = source
        .split_once("const title = \"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    for suffix in ["ready", "bridge"] {
        emit(
            json!({"type":"extension_ui_request","id":"notice","method":"setStatus","statusKey":format!("{tag}-{suffix}"),"statusText":"routed-fixture"}),
        );
    }
    let cwd = std::env::current_dir().unwrap();
    let model = json!({"id":"pi-fixture","name":"Pi fixture","provider":"test","contextWindow":65536,"reasoning":bot_fixture});
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = request["type"].as_str().unwrap();
        let respond = |data| {
            emit(
                json!({"id":request["id"],"type":"response","command":command,"success":true,"data":data}),
            )
        };
        match command {
            "get_state"
                if bot_fixture
                    && !std::env::var("EAGENT_APP_BRIDGE_TOOLS")
                        .is_ok_and(|tools| tools.contains("\"e_bot\""))
                    && fs::remove_file("fail-first-start").is_ok() =>
            {
                return
            }
            "get_state" => respond(
                json!({"sessionId":"routed-fixture","sessionFile":session,"isStreaming":false,"model":model,"thinkingLevel":"off"}),
            ),
            "get_messages" => respond(json!({"messages":[]})),
            "get_commands" => respond(json!({"commands":[]})),
            "get_available_models" => respond(json!({"models":[model]})),
            "get_session_stats" => respond(json!({"sessionId":"routed-fixture","cost":0})),
            "prompt" if cwd.join("memory-fixture").exists() => {
                respond(json!({"disposition":"started"}));
                project_memory::pi_prompt(&session, request["message"].as_str().unwrap());
            }
            "prompt" if bot_fixture => {
                respond(json!({"disposition":"started"}));
                workspace_bot::pi_prompt(hook, &session, &request["message"]);
            }
            "prompt" => {
                assert_retired(&cwd.join("source-lifetime"));
                let text = request["message"].as_str().unwrap();
                assert!(
                    text.starts_with(FOLLOWUP),
                    "unexpected native prompt: {text}"
                );
                let mut file = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("pi-prompt")
                    .unwrap();
                writeln!(file, "{FOLLOWUP}").unwrap();
                fs::write("pi-input", text).unwrap();
                if cwd.join("reject-target-prompt").exists() {
                    emit(
                        json!({"id":request["id"],"type":"response","command":command,"success":false,"error":"fixture rejected target prompt"}),
                    );
                    continue;
                }
                fs::write(
                    &session,
                    format!(
                        "{}\n",
                        json!({"type":"session","version":3,"id":"routed-fixture","cwd":cwd})
                    ),
                )
                .unwrap();
                respond(json!({"disposition":"started"}));
                emit(json!({"type":"agent_start"}));
                let message = json!({"role":"user","content":[{"type":"text","text":text}]});
                emit(json!({"type":"message_end","message":message}));
                emit(json!({"type":"turn_start"}));
                let answer = json!({"role":"assistant","content":[{"type":"text","text":"routed answer"}],"stopReason":"stop"});
                emit(json!({"type":"message_end","message":answer}));
                emit(json!({"type":"turn_end","message":answer}));
                emit(json!({"type":"agent_settled"}));
                if cwd.join("interrupt-source").exists() {
                    let session = session.clone();
                    let tag = tag.to_owned();
                    std::thread::spawn(move || {
                        let delivery =
                            shared_children::pi_request(&session, json!({"action":"receive"}));
                        fs::write("pi-callback", delivery.to_string()).unwrap();
                        let details = json!({"task_id":delivery["task_id"],"receipt":delivery["receipt"],"session":"routed-fixture"});
                        emit(
                            json!({"type":"extension_ui_request","id":"notice","method":"setStatus","statusKey":format!("{tag}-callback"),"statusText":details.to_string()}),
                        );
                        emit(json!({"type":"agent_start"}));
                        emit(
                            json!({"type":"message_start","message":{"role":"custom","customType":"pie-app-task-result","details":details}}),
                        );
                        emit(json!({"type":"turn_start"}));
                        shared_children::pi_request(
                            &session,
                            json!({"action":"receipt","task_id":delivery["task_id"],"receipt":delivery["receipt"]}),
                        );
                        emit(json!({"type":"message_end","message":answer}));
                        emit(json!({"type":"turn_end","message":answer}));
                        emit(json!({"type":"agent_settled"}));
                    });
                }
            }
            _ => panic!("unexpected Pi command {request}"),
        }
    }
}

pub(super) fn native_start(id: &Value, params: &Value, thread: &str) {
    let text = params["input"][0]["text"].as_str().unwrap();
    mark("routed-prompt");
    let turn_id = if text == FIRST || text.contains(CHILD) {
        "turn".to_owned()
    } else {
        format!("turn-{id}")
    };
    let turn = |status: &str| json!({"id":turn_id,"status":status,"items":[]});
    reply(id, json!({"turn":turn("inProgress")}));
    if text.contains(CHILD) {
        fs::write("child-started", []).unwrap();
        let thread = thread.to_owned();
        std::thread::spawn(move || {
            if std::path::Path::new("review-detached").exists() {
                wait_for_gate("review-now");
                emit(
                    json!({"id":890,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"detached-review","environmentId":"local","cwd":std::env::current_dir().unwrap(),"command":"fixture only","reason":"No process executes"}}),
                );
            }
            wait_for_gate("finish-child");
            notify(
                "item/completed",
                json!({"threadId":thread,"turnId":"turn","item":{"id":"answer","type":"agentMessage","text":"finished under original binding"}}),
            );
            notify("turn/completed", scoped(&thread, "completed"));
        });
        return;
    }
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":turn_id,"item":{
            "id":format!("route-user-{id}"),"type":"userMessage","clientId":params["clientUserMessageId"],
            "content":[{"type":"text","text":text}]
        }}),
    );
    if text == FIRST {
        if std::path::Path::new("route-approval").exists() {
            let cwd = std::env::current_dir().unwrap();
            command_review(107, cwd.to_str().unwrap(), "route approval fixture");
        } else if !std::path::Path::new("interrupt-source").exists() {
            wait_for_gate(FINISH);
            if std::path::Path::new("exit-parent").exists() {
                std::process::exit(1);
            }
            if std::path::Path::new("fail-turn").exists() {
                notify("turn/completed", scoped(thread, "failed"));
                return;
            }
            if std::path::Path::new("fail-candidate").exists() {
                let item = |status| json!({"id":"diag-tool","type":"commandExecution","command":TOOL_SENTINEL,"status":status,"exitCode":0});
                notify(
                    "item/started",
                    json!({"threadId":thread,"turnId":"turn","item":item("inProgress")}),
                );
                notify(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"turn","item":item("completed")}),
                );
            }
            notify("turn/completed", scoped(thread, "completed"));
        }
    } else {
        if text.starts_with(FOLLOWUP) {
            fs::write("codex-input", text).unwrap();
        }
        assert!(
            text.starts_with(FOLLOWUP)
                || matches!(text, MODEL_CHANGE | "fixture original still attached"),
            "unexpected routed prompt: {text}"
        );
        if text == MODEL_CHANGE {
            assert!(std::path::Path::new("live-settings").exists());
        }
        notify(
            "turn/completed",
            json!({"threadId":thread,"turn":turn("completed")}),
        );
    }
}

pub(super) fn native_interrupt(id: &Value, params: &Value, thread: &str) {
    assert_eq!(params, &json!({"threadId":thread,"turnId":"turn"}));
    if std::path::Path::new("exit-parent").exists() {
        fs::write("child-interrupted", []).unwrap();
        reply(id, json!({}));
        notify("turn/completed", scoped(thread, "interrupted"));
        return;
    }
    assert!(
        std::path::Path::new("interrupt-source").exists(),
        "unexpected interrupt"
    );
    reply(id, json!({}));
    fs::write("interrupt-acknowledged", []).unwrap();
    notify("turn/completed", scoped("retired-thread", "interrupted"));
    wait_for_gate(FINISH);
    notify("turn/completed", scoped(thread, "interrupted"));
}

pub(super) fn native_settings(id: &Value, params: &Value, thread: &str) {
    assert_eq!(
        params,
        &json!({"threadId":thread,"model":"fixture-switch","effort":"persistent"})
    );
    fs::write("live-settings", "fixture-switch:persistent").unwrap();
    notify(
        "thread/settings/updated",
        json!({"threadId":thread,"threadSettings":{"modelProvider":"test","model":"fixture-switch","effort":"persistent"}}),
    );
    reply(id, json!({}));
}
