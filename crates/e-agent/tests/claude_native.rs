#[path = "claude_native/dispatch.rs"]
mod dispatch;
#[path = "claude_native/peer.rs"]
mod peer;
#[path = "claude_native/real.rs"]
mod real;

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use e_runtime::{
    agent::{
        AgentStatus, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent, TimelineFact,
    },
    local_ipc::{Connection, Endpoint},
    prompt_queue::{PromptDelivery, SubmissionPhase},
    shared_session::{
        Action, AttachTarget, ClientMessage, Cursor, HistoryFact, ObservationReason,
        ObservationStatus, RecoveryState, Route, ServerMessage, ToolStatus, Update,
    },
    AgentEvent, ApprovalDecision, ApprovalReview, BackendId, Binding,
};
use e_server::storage::{ConversationId, Inspection, RecordContent, RunOutcome};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::{sleep, timeout},
};

const WAIT: Duration = Duration::from_secs(25);
const PRIVATE_THINKING: &str = "synthetic-private-thinking";

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--profile", "acp"] {
        return peer::dsh_child();
    }
    if args.first().is_some_and(|arg| arg == "acp") {
        return peer::acp();
    }
    if args.iter().any(|arg| arg == "--descendant") {
        peer::descendant();
    }
    if args
        .iter()
        .any(|arg| arg == "--input-format" || arg == "--version")
    {
        return peer::run_with_tools(&args, |_, _| unreachable!(), Some(dispatch::peer));
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            if args
                .first()
                .is_some_and(|flag| flag.starts_with("--dispatch"))
            {
                scenario("dispatch", dispatch::run(&args)).await;
            } else if let [flag, path] = args.as_slice() {
                if flag == "--real-claude-cold" {
                    scenario(flag, real::cold_resume(Path::new(path))).await;
                } else {
                    let remote = cfg!(windows) && flag == "--real-claude-lan";
                    assert!(remote || flag == "--real-claude");
                    scenario(flag, real::run(Path::new(path), remote)).await;
                }
            } else {
                assert!(args.is_empty(), "invalid Claude scenario arguments");
                scenario("read-only", read_only()).await;
                scenario("prompt refresh", prompt_refresh()).await;
                scenario("owned turns", owned_turns()).await;
                failure_cases().await;
                println!(
                    "Claude native IPC: owned turns and recovery, rejection and diagnostics passed"
                );
            }
        });
}

async fn scenario(name: &str, run: impl std::future::Future<Output = ()>) {
    timeout(Duration::from_secs(150), run)
        .await
        .unwrap_or_else(|_| panic!("Claude native IPC timed out during {name}"));
}

async fn read_only() {
    use e_runtime::{
        AgentRequest, CommandEnvelope, ExecutionBoundary, LaunchPolicy, LaunchRequest, OperationId,
        PromptInput, RuntimeCommand, RuntimeEventKind,
    };
    let root = tempfile::tempdir().unwrap();
    let factory = e_server::composition::claude::ClaudeFactory {
        executable: Some(env::current_exe().unwrap()),
    };
    for scenario in ["read-only", "wider-tools"] {
        let cwd = root.path().join(scenario);
        fs::create_dir(&cwd).unwrap();
        let mut worker = factory
            .open_dispatch(LaunchRequest {
                binding: Binding {
                    instance: 1,
                    epoch: 1,
                },
                cwd,
                execution: ExecutionBoundary::ReadOnly,
                policy: LaunchPolicy::FullAccess,
                continuation: None,
                initial_route: None,
                host_tools: vec![],
                host_mcp: None,
                system_guidance: vec![],
            })
            .unwrap();
        loop {
            match worker.recv().await.unwrap().kind {
                RuntimeEventKind::Ready(_) => break,
                RuntimeEventKind::Error(error) => panic!("{scenario}: {error}"),
                _ => (),
            }
        }
        worker
            .command_sender()
            .try_send(CommandEnvelope {
                operation: OperationId(1),
                command: RuntimeCommand::Agent(AgentRequest::Input {
                    prompt: PromptInput::text("inspect"),
                }),
            })
            .unwrap();
        if scenario == "wider-tools" {
            let mut health = worker.observation_health();
            timeout(WAIT, health.wait_for(|h| h.quarantined))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(health.borrow().link, e_runtime::ObservationLink::Connected);
            assert_eq!(
                worker.shutdown().await.unwrap_err().kind,
                e_runtime::RuntimeErrorKind::Uncertain
            );
        }
        // Drain committed evidence even if the health notification arrived first.
        'events: loop {
            match worker.recv().await.unwrap().kind {
                RuntimeEventKind::Operations(batch) => {
                    for item in batch.facts {
                        let Some(RuntimeEventKind::Agent(AgentEvent::Interaction(event))) =
                            item.fact.as_evidence()
                        else {
                            continue;
                        };
                        match event {
                            InteractionEvent::Approval { .. } => {
                                panic!("unexpected read-only review")
                            }
                            InteractionEvent::PromptAdmission { .. } => {
                                assert_eq!(scenario, "read-only")
                            }
                            InteractionEvent::PromptSettlement {
                                confirmed: true, ..
                            } => {
                                assert_eq!(scenario, "read-only");
                                assert_eq!(item.key.unwrap().operation, OperationId(1));
                                worker.shutdown().await.unwrap();
                                break 'events;
                            }
                            _ => (),
                        }
                    }
                }
                RuntimeEventKind::Error(error) => {
                    assert_eq!(scenario, "wider-tools", "{error}");
                    assert_eq!(error.kind, e_runtime::RuntimeErrorKind::Uncertain);
                    break;
                }
                _ => (),
            }
        }
    }
}

#[path = "support/claude_gateway.rs"]
mod gateway;
use gateway::{copy_binary, isolated};

fn server(root: &Path, endpoint: &Endpoint) -> Command {
    let binary = copy_binary(Path::new(env!("CARGO_BIN_EXE_e-server")), root);
    server_from(&binary, root, endpoint)
}

fn server_from(binary: &Path, root: &Path, endpoint: &Endpoint) -> Command {
    let mut command = isolated(binary, root);
    fs::write(
        root.join("config/config.toml"),
        "permissions.auto_approve = false",
    )
    .unwrap();
    command.arg("--state-dir").arg(endpoint.state_dir());
    command
}

async fn connect(endpoint: &Endpoint, child: &mut Child) -> Connection {
    timeout(WAIT, async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "server exited before connect"
            );
            if let Ok(conn) = endpoint.connect().await {
                return conn;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

async fn next(connection: &mut Connection) -> ServerMessage {
    let message = timeout(WAIT, connection.recv())
        .await
        .expect("shared IPC timeout")
        .unwrap()
        .expect("IPC disconnected");
    assert!(
        !serde_json::to_string(&message)
            .unwrap()
            .contains(PRIVATE_THINKING),
        "private thinking leaked to live IPC or history"
    );
    message
}

async fn find<T>(
    connection: &mut Connection,
    mut select: impl FnMut(ServerMessage) -> Option<T>,
) -> T {
    timeout(WAIT, async {
        loop {
            if let Some(value) = select(next(connection).await) {
                return value;
            }
        }
    })
    .await
    .expect("expected shared IPC event not found")
}

struct Client {
    connection: Connection,
    conversation: String,
    generation: u64,
    binding: Option<Binding>,
    request: u64,
}

impl Client {
    async fn attach(mut connection: Connection, target: AttachTarget) -> Self {
        connection
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
        let ServerMessage::Attached {
            backend: BackendId::Claude,
            conversation,
            control,
            binding,
            ..
        } = next(&mut connection).await
        else {
            panic!("expected a Claude Code attachment");
        };
        assert!(control.controller);
        Self {
            connection,
            conversation,
            generation: control.generation,
            binding,
            request: 0,
        }
    }

    async fn action(&mut self, action: Action) -> u64 {
        self.request += 1;
        self.connection
            .send(&ClientMessage::Act {
                id: self.request,
                generation: self.generation,
                binding: self.binding,
                action,
            })
            .await
            .unwrap();
        self.request
    }

    async fn reply(&mut self, id: u64) -> Option<String> {
        find(&mut self.connection, |m| match m {
            ServerMessage::Reply { id: got, error } if id == got => Some(error),
            _ => None,
        })
        .await
    }

    async fn send(&mut self, text: &str) {
        let id = self.action(submit(text)).await;
        assert_eq!(self.reply(id).await, None);
    }

    async fn bind(&mut self) {
        self.binding = Some(
            find(&mut self.connection, |m| match m {
                ServerMessage::Update {
                    update: Update::Binding(Some(binding)),
                    ..
                } => Some(binding),
                ServerMessage::Update {
                    update: Update::Submissions(entries),
                    ..
                } if entries.iter().any(|e| e.phase == SubmissionPhase::Failed) => {
                    let failures: Vec<_> = entries
                        .iter()
                        .filter_map(|entry| entry.display.as_ref()?.failure.as_deref())
                        .collect();
                    panic!("Claude Code failed to bind: {failures:?}")
                }
                _ => None,
            })
            .await,
        );
    }

    async fn review(&mut self) -> ApprovalReview {
        find(&mut self.connection, |m| match agent(m) {
            Some(AgentEvent::Interaction(InteractionEvent::Approval { review, .. })) => review,
            _ => None,
        })
        .await
    }

    async fn turn(&mut self, expected: Option<&str>, interrupted: bool) {
        let mut finals = Vec::new();
        let mut settled = false;
        let mut cancelled = false;
        find(&mut self.connection, |m| match agent(m) {
            Some(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))) => Some(()),
            Some(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed, ..
            })) => {
                settled = confirmed;
                None
            }
            Some(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                match record.fact {
                    TimelineFact::AssistantMessage { text, .. } => finals.push(text),
                    TimelineFact::TurnEnd { reason, .. } => {
                        cancelled = reason.as_deref() == Some("cancelled")
                    }
                    _ => {}
                }
                None
            }
            _ => None,
        })
        .await;
        assert!(settled, "idle cannot precede settlement");
        assert_eq!(cancelled, interrupted);
        if let Some(expected) = expected {
            assert_eq!(finals, [expected]);
        }
    }
}

fn agent(m: ServerMessage) -> Option<AgentEvent> {
    match m {
        ServerMessage::Update {
            update: Update::Agent(event),
            ..
        }
        | ServerMessage::SnapshotEvent { event } => Some(event),
        ServerMessage::Error { message }
        | ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } => panic!("{message}"),
        _ => None,
    }
}

fn submit(text: &str) -> Action {
    Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Claude,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    }
}

fn target(cwd: &Path, exe: PathBuf, route: Option<ModelSelection>) -> AttachTarget {
    AttachTarget::NewClaude {
        cwd: Some(cwd.into()),
        executable: Some(exe),
        route,
    }
}

async fn child_address(cwd: &Path) -> String {
    let address = timeout(WAIT, async {
        loop {
            if let Ok(address) = fs::read_to_string(cwd.join("child-address")) {
                if address.parse::<std::net::SocketAddr>().is_ok() {
                    break address;
                }
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(TcpStream::connect(&address).await.is_ok());
    address
}

async fn prompt_refresh() {
    use e_runtime::prompt::{Edit, Frontend, Section, Settings};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("prompt-refresh");
    fs::create_dir(&cwd).unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mut process = server(root, &endpoint).spawn().unwrap();
    let mut connection = connect(&endpoint, &mut process).await;
    connection
        .send(&ClientMessage::AttachWithPrompts {
            continuity: None,
            target: target(&cwd, env::current_exe().unwrap(), None),
            frontend: Frontend::Tui,
        })
        .await
        .unwrap();
    let mut settings = connection.recv::<Settings>().await.unwrap().unwrap();
    connection.send(&Vec::<Section>::new()).await.unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut connection).await
    else {
        panic!("expected session")
    };
    let mut client = Client {
        connection,
        conversation,
        generation: control.generation,
        binding: None,
        request: 0,
    };
    async fn save(client: &mut Client, settings: &mut Settings, text: &str) {
        let before = settings.clone();
        settings.common = text.into();
        settings.tui = "LOCAL_FIXTURE".into();
        let sections = vec![Section {
            id: "tui.custom".into(),
            text: settings.tui.clone(),
        }];
        let id = client
            .action(Action::SavePrompts {
                edit: Box::new(Edit {
                    before,
                    after: settings.clone(),
                    sections,
                }),
            })
            .await;
        assert_eq!(client.reply(id).await, None);
    }
    save(&mut client, &mut settings, "FIRST_FIXTURE").await;
    assert!(!cwd.join("starts").exists());
    client.send("review first").await;
    client.bind().await;
    let binding = client.binding;
    let review = client.review().await;
    save(&mut client, &mut settings, "INTERMEDIATE_FIXTURE").await;
    client.send("continue after refresh").await;
    save(&mut client, &mut settings, "LATEST_FIXTURE").await;
    assert_eq!(
        fs::read_to_string(cwd.join("starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let id = client
        .action(Action::DecideApproval {
            key: review.key,
            decision: ApprovalDecision::Deny,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    client.bind().await;
    assert_ne!(client.binding, binding);
    find(&mut client.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } if entries.iter().any(|e| {
            e.display
                .as_ref()
                .and_then(|d| d.notice.as_ref())
                .is_some_and(|n| n.text == e_runtime::prompt::REFRESH_NOTICE)
        }) =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    client.turn(Some("progress 1 and final"), false).await;
    save(&mut client, &mut settings, "LATEST_FIXTURE").await;
    client.send("clean turn").await;
    client.turn(Some("progress 2 and final"), false).await;
    assert_eq!(
        fs::read_to_string(cwd.join("starts"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert_eq!(
        fs::read_to_string(cwd.join("sends"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    save(&mut client, &mut settings, "REJECT_FIXTURE").await;
    client.send("must never be sent").await;
    let submission = find(&mut client.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } => {
            assert!(entries
                .iter()
                .all(|e| e.display.as_ref().is_none_or(|d| d.notice.is_none())));
            entries
                .iter()
                .find(|e| e.phase == SubmissionPhase::Failed)
                .map(|e| e.id)
        }
        ServerMessage::Update {
            update: Update::Binding(_),
            ..
        } => panic!("rejected candidate replaced a live binding"),
        _ => None,
    })
    .await;
    let cancel = client
        .action(Action::CancelQueuedPrompt { submission })
        .await;
    assert_eq!(client.reply(cancel).await, None);
    save(&mut client, &mut settings, "STALE_FIXTURE").await;
    client.send("explicit retry").await;
    timeout(WAIT, async {
        while !cwd.join("candidate-ready").exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    save(&mut client, &mut settings, "RECOVERED_FIXTURE").await;
    let mut connection = connect(&endpoint, &mut process).await;
    connection
        .send(&ClientMessage::AttachWithPrompts {
            continuity: None,
            target: AttachTarget::Existing {
                conversation: client.conversation.clone(),
                cursor: Some(Cursor {
                    stream: "retired-actor".into(),
                    sequence: 0,
                    before: None,
                }),
            },
            frontend: Frontend::Desktop,
        })
        .await
        .unwrap();
    let advertised = connection.recv::<Settings>().await.unwrap().unwrap();
    assert!(advertised.tui.is_empty() && advertised.common.is_empty());
    let section = |id: &str, text: &str| Section {
        id: id.into(),
        text: text.into(),
    };
    connection
        .send(&[
            section("desktop.image", "image template"),
            section("desktop.chart", "chart template"),
        ])
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        conversation,
        binding,
        ..
    } = next(&mut connection).await
    else {
        panic!("expected desktop observer")
    };
    assert!(!control.controller);
    let mut desktop = Client {
        connection,
        conversation,
        generation: control.generation,
        binding,
        request: 0,
    };
    let mut settings_read = connect(&endpoint, &mut process).await;
    settings_read
        .send(&ClientMessage::ReadPrompts {
            frontend: Frontend::Desktop,
        })
        .await
        .unwrap();
    let before = settings_read
        .recv::<Result<Settings, String>>()
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(before.common, "RECOVERED_FIXTURE");
    assert!(before.tui.is_empty());
    let change = || Action::SavePrompts {
        edit: Box::new(Edit {
            before: before.clone(),
            after: Settings {
                desktop: "DESKTOP_FIXTURE".into(),
                chart: false,
                ..before.clone()
            },
            sections: vec![
                section("desktop.image", "image template"),
                section("desktop.custom", "DESKTOP_FIXTURE"),
            ],
        }),
    };
    let denied = desktop.action(change()).await;
    assert!(desktop.reply(denied).await.unwrap().contains("Observer"));
    desktop
        .connection
        .send(&ClientMessage::TakeControl {
            generation: desktop.generation,
            id: 2,
        })
        .await
        .unwrap();
    desktop.generation = find(&mut desktop.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Control(control),
            ..
        } if control.controller => Some(control.generation),
        _ => None,
    })
    .await;
    desktop.request = 2;
    assert_eq!(desktop.reply(2).await, None);
    let edit = desktop.action(change()).await;
    assert_eq!(desktop.reply(edit).await, None);
    drop(client);
    let mut client = desktop;
    fs::write(cwd.join("release-candidate"), []).unwrap();
    client.bind().await;
    client.turn(Some("progress 1 and final"), false).await;
    assert_eq!(
        fs::read_to_string(cwd.join("starts"))
            .unwrap()
            .lines()
            .count(),
        5
    );
    assert_eq!(
        fs::read_to_string(cwd.join("sends"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    fs::write(cwd.join("desktop-dispatch"), []).unwrap();
    client.send("first desktop submission").await;
    client.bind().await;
    client.turn(Some("progress 1 and final"), false).await;
    drop(client);
    assert!(timeout(WAIT, process.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    println!(
        "Prompt refresh: configuration coalesced behind review, history retained and clean turns reused"
    );
}

async fn owned_turns() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd).unwrap();
    let executable = env::current_exe().unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let binary = copy_binary(Path::new(env!("CARGO_BIN_EXE_e")), root);
    let output = isolated(&binary, root)
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .args(["claude", "--help"])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("Claude Code: e claude")
    );
    let mut server_process = server(root, &endpoint)
        .env("EAGENT_CLAUDE_EXECUTABLE", &executable)
        .spawn()
        .unwrap();
    let connection = connect(&endpoint, &mut server_process).await;
    let mut client = Client::attach(connection, target(&cwd, executable.clone(), None)).await;
    assert!(client.binding.is_none());
    assert!(
        matches!(next(&mut client.connection).await, ServerMessage::History { entries, .. } if entries.is_empty())
    );
    assert!(!cwd.join("starts").exists());
    let id = client.action(submit("!resume synthetic-id")).await;
    assert!(client
        .reply(id)
        .await
        .is_some_and(|error| error.contains("bounded ordinary text")));
    assert!(!cwd.join("starts").exists());
    client.send("review first").await;
    client.bind().await;
    let progress = find(&mut client.connection, |m| match &m {
        ServerMessage::Update { sequence, update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(row))) }
            if matches!(&row.fact, TimelineFact::AssistantChunk { text, .. } if text == "progress 1") => Some(*sequence),
        _ => None,
    }).await;
    let review = client.review().await;
    assert!(progress > 0);
    assert_eq!(review.key.binding, client.binding.unwrap());
    assert!(review.fields.iter().any(|f| f.value == "synthetic edit"));
    // Replacement snapshot carries exact pending review and only durable admitted input.
    let mut observer = endpoint.connect().await.unwrap();
    observer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: client.conversation.clone(),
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
        control,
        binding,
        stream,
        ..
    } = next(&mut observer).await
    else {
        panic!("observer failed to attach")
    };
    assert!(!control.controller && binding == client.binding);
    assert!(
        matches!(next(&mut observer).await, ServerMessage::History { entries, .. } if entries.iter().any(|e| matches!(&e.fact, HistoryFact::User(text) if text == "review first")))
    );
    assert_eq!(
        find(&mut observer, |m| match agent(m) {
            Some(AgentEvent::Interaction(InteractionEvent::Approval { review, .. })) => review,
            _ => None,
        })
        .await,
        review
    );
    let id = client
        .action(Action::DecideApproval {
            key: review.key.clone(),
            decision: ApprovalDecision::Deny,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    client.turn(None, false).await;
    let mut withdrawn = Vec::new();
    find(&mut observer, |m| match agent(m) {
        Some(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })) => {
            withdrawn.push(key);
            None
        }
        Some(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))) => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(withdrawn.as_slice(), std::slice::from_ref(&review.key));
    drop(observer);
    for cursor in [
        None,
        Some(Cursor {
            stream,
            sequence: progress,
            before: None,
        }),
    ] {
        let mut late = endpoint.connect().await.unwrap();
        late.send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: client.conversation.clone(),
                cursor,
            },
        })
        .await
        .unwrap();
        let mut cleared = false;
        find(&mut late, |frame| {
            assert!(!serde_json::to_string(&frame)
                .unwrap()
                .contains("synthetic edit"));
            match agent(frame) {
                Some(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key }))
                    if key == review.key =>
                {
                    assert!(!cleared);
                    cleared = true;
                    None
                }
                Some(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))) if cleared => {
                    Some(())
                }
                _ => None,
            }
        })
        .await;
    }
    assert!(!cwd.join("owned.txt").exists());
    let id = client
        .action(Action::DecideApproval {
            key: review.key,
            decision: ApprovalDecision::Approve,
        })
        .await;
    assert!(client.reply(id).await.is_some());
    let id = client
        .action(Action::Delegate {
            agent: "pi".into(),
            brief: "synthetic child".into(),
        })
        .await;
    assert!(client
        .reply(id)
        .await
        .is_some_and(|error| error.contains("unsupported")));
    client.send("review second").await;
    let review = client.review().await;
    let id = client
        .action(Action::DecideApproval {
            key: review.key,
            decision: ApprovalDecision::Approve,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    client.turn(None, false).await;
    assert_eq!(
        fs::read_to_string(cwd.join("owned.txt")).unwrap(),
        "synthetic edit"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("permission-count")).unwrap(),
        "3"
    );
    client.send("interrupt me").await;
    find(&mut client.connection, |m| match agent(m) {
        Some(AgentEvent::Timeline(TimelineEvent::Append(row)))
            if matches!(row.fact, TimelineFact::AssistantChunk { .. }) =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    let id = client.action(Action::Interrupt).await;
    assert_eq!(client.reply(id).await, None);
    timeout(WAIT, async {
        while !cwd.join("interrupt-ack").exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    client.send("continue after interrupt").await;
    let early_dispatch = timeout(Duration::from_millis(250), async {
        loop {
            if matches!(
                agent(next(&mut client.connection).await),
                Some(
                    AgentEvent::Interaction(InteractionEvent::PromptDispatched { .. })
                        | AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)),
                )
            ) {
                break;
            }
        }
    })
    .await;
    assert!(
        early_dispatch.is_err(),
        "interrupt acknowledgment released dependent work"
    );
    fs::write(cwd.join("finish-interrupt"), "release terminal result").unwrap();
    client.turn(None, true).await;
    for expected in [Some("Retrying"), Some("Thinking"), None] {
        find(&mut client.connection, |m| match agent(m) {
            Some(AgentEvent::Session(SessionEvent::ExtensionStatus { key, text }))
                if key == "model-progress"
                    && text
                        .as_deref()
                        .map(|value| value.split(" · ").next().unwrap())
                        == expected =>
            {
                Some(())
            }
            Some(AgentEvent::Timeline(TimelineEvent::Append(record)))
                if matches!(record.fact, TimelineFact::TurnEnd { .. }) =>
            {
                panic!("missing live progress transition: {expected:?}")
            }
            _ => None,
        })
        .await;
    }
    client.turn(Some("progress 4 and final"), false).await;
    assert_eq!(
        fs::read_to_string(cwd.join("starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        fs::read_to_string(cwd.join("sends"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    let address = child_address(&cwd).await;
    fs::remove_file(cwd.join("child-address")).unwrap();
    let conversation = client.conversation.clone();
    drop(client);
    assert!(timeout(WAIT, server_process.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    assert!(
        TcpStream::connect(address).await.is_err(),
        "Claude Code child process survived service shutdown"
    );
    let inspection = Inspection::new(Some(endpoint.state_dir().into()));
    let page = inspection
        .history(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap()
        .page(Default::default())
        .await
        .unwrap();
    let outcomes: Vec<_> = page
        .records
        .into_iter()
        .filter_map(|(_, record)| match record.content {
            RecordContent::RunOutcome { outcome } => Some(outcome),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            outcomes.as_slice(),
            [
                RunOutcome::Completed,
                RunOutcome::Completed,
                RunOutcome::Interrupted,
                RunOutcome::Completed
            ]
        ),
        "unexpected saved Claude run outcomes: {outcomes:?}"
    );
    assert_eq!(
        inspection.last_used_model().await.unwrap().unwrap().model,
        "claude-fixture-1"
    );
    assert!(inspection
        .detached_model_catalogs()
        .await
        .unwrap()
        .iter()
        .any(|(b, p)| *b == BackendId::Claude && p[0].models[0].id == "claude-fixture-1"));
    let mut server_process = server(root, &endpoint)
        .env("EAGENT_CLAUDE_EXECUTABLE", &executable)
        .env("EAGENT_ANTIGRAVITY_EXECUTABLE", &executable)
        .spawn()
        .unwrap();
    let connection = connect(&endpoint, &mut server_process).await;
    let mut client = Client::attach(
        connection,
        AttachTarget::Existing {
            conversation,
            cursor: None,
        },
    )
    .await;
    assert!(client.binding.is_none());
    let mut entries = Vec::new();
    loop {
        let (page, before) = find(&mut client.connection, |m| match m {
            ServerMessage::History { entries, before } => Some((entries, before)),
            _ => None,
        })
        .await;
        entries.extend(page);
        let Some(before) = before else {
            break;
        };
        client
            .connection
            .send(&ClientMessage::Older { before })
            .await
            .unwrap();
    }
    assert_eq!(
        entries
            .iter()
            .filter(|e| matches!(e.fact, HistoryFact::User(_)))
            .count(),
        4
    );
    entries.sort_by_key(|entry| entry.sequence);
    let replies: Vec<_> = entries
        .iter()
        .filter_map(|entry| match &entry.fact {
            HistoryFact::Assistant {
                text,
                interrupted,
                completed_unix_ms,
            } => {
                assert!(completed_unix_ms.is_some(), "missing reply time: {text}");
                Some((text.as_str(), *interrupted))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        replies,
        [
            ("progress 1 and final", false),
            ("progress 2 and final", false),
            ("progress 3", true),
            ("progress 4 and final", false),
        ]
    );
    assert!(entries.iter().any(|e| matches!(&e.fact, HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. } if facts.status == ToolStatus::Failed)));
    assert!(entries.iter().any(|e| matches!(&e.fact, HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. } if facts.status == ToolStatus::Completed)));
    assert_eq!(
        fs::read_to_string(cwd.join("starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    client.send("reopened").await;
    client.bind().await;
    client.turn(Some("progress 1 and final"), false).await;
    assert_eq!(
        fs::read_to_string(cwd.join("sends"))
            .unwrap()
            .lines()
            .count(),
        5
    );
    client.send("stop before echo").await;
    find(&mut client.connection, |m| match agent(m) {
        Some(AgentEvent::Session(SessionEvent::Status(AgentStatus::Running))) => Some(()),
        _ => None,
    })
    .await;
    let id = client.action(Action::StopAll).await;
    assert_eq!(client.reply(id).await, None);
    client.turn(None, true).await;
    let before_handoff = child_address(&cwd).await;
    let id = client
        .action(Action::Submit {
            text: "handoff from Claude".into(),
            route: Route {
                backend: BackendId::Antigravity,
                model: None,
            },
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    client.bind().await;
    client.turn(Some("ACP fixture destination"), false).await;
    assert!(
        TcpStream::connect(before_handoff).await.is_err(),
        "committed handoff retained the Claude process tree"
    );
    let with_model = |text: &str| Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Claude,
            model: Some(ModelSelection {
                provider: "claude".into(),
                model: "claude-fixture-2".into(),
                reasoning_effort: None,
            }),
        },
        delivery: PromptDelivery::AfterTurn,
    };
    let id = client
        .action(Action::SetPermissionLevel {
            level: e_runtime::PermissionLevel::Full,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    let id = client.action(with_model("return to Claude")).await;
    assert_eq!(client.reply(id).await, None);
    client.bind().await;
    client.turn(Some("progress 1 and final"), false).await;
    let starts = fs::read_to_string(cwd.join("starts")).unwrap();
    assert_eq!(starts.lines().count(), 3);
    assert_eq!(
        starts
            .lines()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        3,
        "live, cold and return launches must have distinct native identities"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("sends"))
            .unwrap()
            .lines()
            .count(),
        7
    );
    assert_eq!(
        inspection.last_used_model().await.unwrap().unwrap().model,
        "claude-fixture-2"
    );
    let id = client.action(with_model("long streamed answer")).await;
    assert_eq!(client.reply(id).await, None);
    client
        .turn(Some(&format!("{} revised", "x".repeat(272 * 1024))), false)
        .await;
    fs::remove_file(cwd.join("owned.txt")).unwrap();
    let id = client.action(with_model("review automatic")).await;
    assert_eq!(client.reply(id).await, None);
    client.turn(None, false).await;
    assert_eq!(
        fs::read_to_string(cwd.join("owned.txt")).unwrap(),
        "synthetic edit"
    );
    for name in [
        "Glob",
        "Bash",
        "Agent",
        "mcp__fixture__check",
        "UnfamiliarTool",
        "UnfamiliarChildTool",
        "AskUserQuestion",
    ] {
        let id = client
            .action(with_model(&format!("native permission {name}")))
            .await;
        assert_eq!(client.reply(id).await, None);
        client.turn(None, false).await;
    }
    drop(client);
    assert!(timeout(WAIT, server_process.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    println!(
        "Claude native IPC: streamed turns, decisions, interruption, cleanup and cold handoff passed"
    );
}

async fn check_live_fault(client: &mut Client, case: &str) {
    client.bind().await;
    let recoverable = matches!(case, "foreign-thinking" | "bad-frame");
    let mut gap = false;
    let mut settled = false;
    let mut answer = false;
    find(&mut client.connection, |m| {
        assert!(!serde_json::to_string(&m)
            .unwrap()
            .contains("foreign provider payload"));
        let ServerMessage::Update { update, .. } = m else {
            return None;
        };
        match update {
            Update::Failure(message) => {
                assert_eq!(case, "process-loss", "{message}");
                assert_eq!(message, RecoveryState::DISCONNECTED);
                return Some(());
            }
            Update::Binding(_) => panic!("unexpected binding change during {case}"),
            Update::Notice(message)
                if matches!(case, "wrong-echo" | "foreign-tool-result")
                    && message.contains("automatically declined") =>
            {
                return Some(());
            }
            Update::Agent(AgentEvent::Session(SessionEvent::ExtensionStatus { key, text }))
                if key == ObservationStatus::KEY =>
            {
                if let Some(ObservationStatus::Degraded { reason, .. }) =
                    ObservationStatus::from_status(text.as_deref())
                {
                    match case {
                        "version-mismatch" | "auth" => {
                            assert_eq!(reason, ObservationReason::MissingEvidence);
                            return Some(());
                        }
                        "foreign-thinking" | "bad-frame" => {
                            assert_eq!(reason, ObservationReason::InvalidRecord);
                            gap = true;
                        }
                        _ => (),
                    }
                }
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                ..
            })) => {
                assert!(!matches!(
                    case,
                    "wrong-echo" | "version-mismatch" | "process-loss"
                ));
            }
            Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => match record.fact
            {
                TimelineFact::AssistantMessage { text, .. } if recoverable => {
                    assert_eq!(text, "progress 1 and final");
                    answer = true;
                }
                TimelineFact::TurnEnd { .. } => assert!(recoverable, "false turn end: {case}"),
                _ => (),
            },
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            })) => {
                assert!(recoverable, "false settlement: {case}");
                settled = true;
            }
            _ => (),
        }
        (gap && answer && settled).then_some(())
    })
    .await;
    if recoverable {
        return;
    }
    let stop = if case == "process-loss" {
        None
    } else {
        Some(client.action(Action::ForceEnd).await)
    };
    find(&mut client.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Binding(None),
            ..
        } => Some(()),
        ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                    confirmed: true,
                    ..
                })),
            ..
        } => panic!("cleanup certified an unknown outcome: {case}"),
        ServerMessage::Reply { error, .. } => panic!("stop did not retire the binding: {error:?}"),
        _ => None,
    })
    .await;
    client.binding = None;
    if let Some(id) = stop {
        assert_eq!(client.reply(id).await, None);
    }
}

async fn failure_cases() {
    let temp = tempfile::tempdir().unwrap();
    let binary = copy_binary(Path::new(env!("CARGO_BIN_EXE_e-server")), temp.path());
    for case in [
        "missing",
        "model",
        "unqualified-version",
        "wrong-effort",
        "refused-mcp",
        "extra-mcp",
        "version-mismatch",
        "wrong-echo",
        "foreign-tool-result",
        "foreign-thinking",
        "bad-frame",
        "process-loss",
        "auth",
    ] {
        println!("Claude native IPC: verifying {case}");
        let root = temp.path().join(case);
        timeout(WAIT * 2, failure_case(&binary, &root, case))
            .await
            .unwrap_or_else(|_| panic!("Claude native IPC timed out during {case}"));
    }
}

async fn failure_case(binary: &Path, root: &Path, case: &str) {
    let cwd = root.join(case);
    fs::create_dir_all(&cwd).unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mut command = server_from(binary, root, &endpoint);
    if case == "unqualified-version" {
        command.env("CLAUDE_FIXTURE_VERSION", "2.1.331");
    } else if case == "wrong-effort" {
        command.env("CLAUDE_FIXTURE_VERSION", "2.1.330");
    }
    let mut server_process = command.spawn().unwrap();
    let connection = connect(&endpoint, &mut server_process).await;
    let exe = if case == "missing" {
        root.join("missing.exe")
    } else {
        env::current_exe().unwrap()
    };
    let route = match case {
        "model" => Some(ModelSelection {
            provider: "claude".into(),
            model: "wrong-model".into(),
            reasoning_effort: None,
        }),
        "wrong-effort" => Some(ModelSelection {
            provider: "claude".into(),
            model: "claude-fixture-1".into(),
            reasoning_effort: Some("low".into()),
        }),
        _ => None,
    };
    let mut client = Client::attach(connection, target(&cwd, exe, route.clone())).await;
    let id = client
        .action(Action::Submit {
            text: "synthetic failure".into(),
            route: Route {
                backend: BackendId::Claude,
                model: route,
            },
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
    let rejection = match case {
        "missing" => Some("executable not found"),
        "model" | "wrong-effort" => Some("did not confirm the exact model and effort"),
        "unqualified-version" => Some("Unsupported Claude Code CLI"),
        "refused-mcp" | "extra-mcp" => Some("did not confirm the isolated application tool server"),
        _ => None,
    };
    if let Some(needle) = rejection {
        find(&mut client.connection, |m| {
            let wire = serde_json::to_string(&m).unwrap();
            assert!(!wire.contains("foreign provider payload"));
            wire.contains(needle).then_some(())
        })
        .await;
    } else {
        check_live_fault(&mut client, case).await;
    }
    if case == "unqualified-version" {
        assert!(!cwd.join("starts").exists());
    } else if case == "wrong-effort" {
        assert!(cwd.join("effort-readback").exists());
    }
    assert_eq!(
        fs::read_to_string(cwd.join("sends"))
            .unwrap_or_default()
            .lines()
            .count(),
        usize::from(rejection.is_none())
    );
    if rejection.is_none() && client.binding.is_none() {
        let inspection = Inspection::new(Some(endpoint.state_dir().into()));
        assert!(!inspection
            .pending(ConversationId::parse(&client.conversation).unwrap(), None)
            .await
            .unwrap()
            .is_empty());
        let id = client.action(submit("do not replay")).await;
        assert_eq!(client.reply(id).await, None);
    }
    drop(client);
    server_process.kill().await.unwrap();
}
