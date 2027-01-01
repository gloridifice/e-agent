#[path = "support/dispatch.rs"]
mod direct;
#[path = "support/native_reuse.rs"]
mod native_reuse;
#[path = "support/service.rs"]
mod service;
use direct::Probe;
use std::{
    fs,
    io::{self, BufRead, Write},
    time::{Duration, Instant},
};

use e_runtime::{
    agent::{
        AgentStatus, CatalogEvent, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent,
        TimelineFact,
    },
    local_ipc::{Connection, Endpoint},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, AttachTarget, ClientMessage, Control, Cursor, FrontendPresence,
        HistoryFact, PresenceSnapshot, Route, ServerMessage, Submission, SubmissionPhase,
        SubmissionProgress, Update,
    },
    *,
};
use e_server::{
    composition::codex::CodexFactory,
    storage::{ConversationId, DeliveryState, RecordContent, Store},
};
use serde_json::{json, Value};

#[path = "codex_native/idle_shutdown.rs"]
mod idle_shutdown;
#[path = "codex_native/policy_loopback.rs"]
mod policy_loopback;
#[path = "codex_native/project_memory.rs"]
mod project_memory;
#[path = "codex_native/session_watch.rs"]
mod session_watch;
#[path = "codex_native/shared_children.rs"]
mod shared_children;
#[path = "codex_native/shared_mcp.rs"]
mod shared_mcp;
#[path = "codex_native/shared_queue.rs"]
mod shared_queue;
#[path = "codex_native/shared_routes.rs"]
mod shared_routes;
#[path = "codex_native/shared_shell.rs"]
mod shared_shell;
#[path = "codex_native/shared_steering.rs"]
mod shared_steering;
#[path = "codex_native/bot.rs"]
mod workspace_bot;

fn submit(text: &str, delivery: PromptDelivery) -> Action {
    Action::Submit {
        text: text.into(),
        route: Route {
            backend: BackendId::Codex,
            model: None,
        },
        delivery,
    }
}

const MCP_URL: &str = "http://127.0.0.1:12345/mcp";
const SHARED_PROMPT: &str = "fixture-shared-session";
const SHARED_RAW_COMMAND: &str = "pwsh.exe -Command 'echo shared fixture'";
const SHARED_COMMAND: &str = "echo shared fixture";
const SHARED_RESULT: &str = "shared fixture result";
const SHARED_ANSWER: &str = "shared fixture finished";
const SHARED_GATE: &str = "release-command";
const HOLD_COMPLETION: &str = "hold-completion";
const RELEASE_COMPLETION: &str = "release-completion";
const SHARED_BATCH_SIZE: usize = 16;
const SHARED_BATCHES: usize = 140;

fn host_mcp() -> HostMcpServer {
    HostMcpServer {
        name: "e-agent".into(),
        url: MCP_URL.into(),
        bearer_token: "fixture-token".into(),
    }
}

const BINDING: Binding = Binding {
    instance: 4,
    epoch: 8,
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mode = std::env::args().nth(1);
    if std::env::var_os("E_TEST_REUSE_PROXY").is_some()
        && matches!(mode.as_deref(), Some("app-server" | "--version"))
    {
        let code = native_reuse::proxy();
        assert_eq!(
            code,
            std::process::ExitCode::SUCCESS,
            "native Codex exited unsuccessfully"
        );
    } else if mode.as_deref() == Some("native-reuse") {
        native_reuse::run_fixture("codex");
    } else if mode.as_deref() == Some("native-reuse-drive") {
        native_reuse::drive(
            BackendId::Codex,
            std::path::Path::new(env!("CARGO_BIN_EXE_e-server")),
        )
        .await;
    } else if mode.as_deref() == Some("app-server") {
        server();
    } else if mode.as_deref() == Some("--mode") {
        shared_routes::native_pi(&std::env::args().collect::<Vec<_>>());
    } else if mode.as_deref() == Some("policy-loopback") {
        policy_loopback::run().await;
    } else if mode.as_deref() == Some("permissions") {
        shared_mcp::app_reviews().await;
        shared_children::unattended().await;
        lifecycle().await;
        continuation_and_policy().await;
        parent_context().await;
    } else if mode.as_deref() == Some("shared-preview") {
        shared_session_handoff().await;
    } else if mode.as_deref() == Some("shared-routes") {
        shared_routes::run().await;
    } else if mode.as_deref() == Some("failed-handoff") {
        shared_routes::failed_handoff().await;
    } else if mode.as_deref() == Some("idle-shutdown") {
        idle_shutdown::run().await;
    } else if mode.as_deref() == Some("shared-mcp") {
        shared_mcp::run().await;
    } else if mode.as_deref() == Some("shared-steering") {
        steering_test().await;
    } else if mode.as_deref() == Some("session-watch") {
        session_watch::run().await;
    } else if mode.as_deref() == Some("project-memory") {
        tokio::time::timeout(Duration::from_secs(60), project_memory::run())
            .await
            .expect("project memory fixture timed out");
    } else if mode.as_deref() == Some("workspace-bot-control") {
        workspace_bot::control::run().await;
    } else if mode.as_deref() == Some("workspace-bot-reconnect") {
        workspace_bot::reconnect::run().await;
    } else if mode.as_deref() == Some("workspace-bot-pi") {
        workspace_bot::pi().await;
    } else if mode.as_deref() == Some("workspace-bot") {
        workspace_bot::run().await;
    } else if mode.as_deref() == Some("background") {
        shared_children::background().await;
    } else if mode.as_deref() == Some("shared-children") {
        shared_children::scoped_handoff().await;
    } else if mode.as_deref() == Some("grouped-delegation") {
        shared_children::grouped_delegation().await;
    } else if mode.as_deref() == Some("callback-delegation") {
        shared_children::callback_delegation().await;
    } else {
        assert!(
            matches!(mode.as_deref(), None | Some("shared-shell")),
            "unknown Codex scenario: {mode:?}"
        );
        shared_shell::controller_hold().await;
        if mode.as_deref() == Some("shared-shell") {
            return;
        }
        shared_routes::run().await;
        shared_mcp::run().await;
        shared_mcp::app_reviews().await;
        lifecycle().await;
        unsolicited_route_change().await;
        continuation_and_policy().await;
        parent_context().await;
        shared_session_handoff().await;
        shared_children::unattended().await;
        shared_children::background().await;
        shared_children::scoped_handoff().await;
        shared_children::callback_delegation().await;
        shared_children::grouped_delegation().await;
        workspace_bot::run().await;
        workspace_bot::control::run().await;
        session_watch::run().await;
        tokio::time::timeout(Duration::from_secs(30), shared_queue::after_turn())
            .await
            .expect("shared Codex queue timeout");
        steering_test().await;
        println!("Codex native fixture, shared session handoff, and queues passed");
        idle_shutdown::run().await;
    }
}

async fn steering_test() {
    for echo_first in [false, true] {
        tokio::time::timeout(
            Duration::from_secs(30),
            shared_steering::controller_steering(echo_first),
        )
        .await
        .expect("shared Codex steering timeout");
    }
}

async fn shared_frame(client: &mut Connection) -> ServerMessage {
    tokio::time::timeout(Duration::from_secs(8), client.recv())
        .await
        .expect("shared session event timeout")
        .expect("invalid shared session frame")
        .expect("shared session disconnected")
}

async fn shared_message(client: &mut Connection) -> ServerMessage {
    let message = shared_frame(client).await;
    match &message {
        ServerMessage::Error { message }
        | ServerMessage::Update {
            update: Update::Failure(message),
            ..
        }
        | ServerMessage::Reply {
            error: Some(message),
            ..
        } => {
            panic!("shared session failed: {message}")
        }
        _ => message,
    }
}

async fn wait_for_detach(endpoint: &Endpoint, conversation: &str) -> Connection {
    let mut watch = endpoint.connect().await.unwrap();
    watch
        .send(&ClientMessage::WatchPresence {
            conversations: vec![conversation.into()],
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(snapshot) = watch.recv::<PresenceSnapshot>().await.unwrap() {
            if snapshot.rows == [(conversation.into(), FrontendPresence::Unattached)] {
                return;
            }
        }
        panic!("presence watch disconnected");
    })
    .await
    .expect("not all frontends detached");
    watch
}

async fn takeover_result(client: &mut Connection, last: u64, generation: u64) -> bool {
    let ServerMessage::Update {
        sequence,
        update: Update::Control(role),
    } = shared_message(client).await
    else {
        panic!("each racer must see the single control change");
    };
    assert_eq!((sequence, role.generation), (last + 1, generation + 1));
    let expected = (!role.controller).then_some("Stale control generation");
    assert!(
        matches!(shared_frame(client).await, ServerMessage::Reply { id: 1, error }
        if error.as_deref() == expected)
    );
    role.controller
}

async fn start_shared_server(
    endpoint: &Endpoint,
    log: &std::path::Path,
) -> (tokio::process::Child, Connection) {
    let config = endpoint.state_dir().join("config");
    fs::create_dir_all(&config).unwrap();
    if !config.join("config.toml").exists() && !endpoint.state_dir().join("unattended").exists() {
        fs::write(
            config.join("config.toml"),
            "project_memory = false\n[permissions]\nauto_approve = false\n",
        )
        .unwrap();
    }
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", config)
        .env("EAGENT_WAVE2_SMOKE_LOG", log)
        .env("EAGENT_CODEX_EXECUTABLE", std::env::current_exe().unwrap())
        .env("EAGENT_PI_EXECUTABLE", std::env::current_exe().unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = service::connect(endpoint, &mut server).await;
    (server, client)
}

async fn shared_session_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("fixture.log");
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (mut server, mut a) = start_shared_server(&endpoint, &log).await;
    a.send(&ClientMessage::Attach {
        target: AttachTarget::NewCodex {
            cwd: None,
            executable: Some(std::env::current_exe().unwrap()),
            route: None,
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        conversation,
        cwd,
        sequence: base,
        stream,
        control,
        binding: None,
        ..
    } = shared_message(&mut a).await
    else {
        panic!("new conversation must attach without a native binding");
    };
    assert!(cwd.is_dir() && cwd.starts_with(endpoint.state_dir().join("workspace")));
    fs::write(cwd.join(HOLD_COMPLETION), []).unwrap();
    assert!(control.controller);
    assert!(
        matches!(shared_message(&mut a).await, ServerMessage::History { entries, .. } if entries.is_empty())
    );
    assert!(!log.exists(), "Codex spawned before the first prompt");
    a.send(&ClientMessage::Act {
        generation: control.generation,
        id: 1,
        binding: None,
        action: submit(SHARED_PROMPT, PromptDelivery::Asap),
    })
    .await
    .unwrap();

    let mut replay = Vec::new();
    let mut last = base;
    let mut admitted = false;
    let mut acknowledged = false;
    loop {
        let message = shared_message(&mut a).await;
        if let ServerMessage::Reply { id: 1, error: None } = message {
            assert!(
                !admitted,
                "Queue acceptance must be separate from native admission"
            );
            acknowledged = true;
        }
        let ServerMessage::Update { sequence, update } = message else {
            continue;
        };
        assert_eq!(sequence, last + 1);
        last = sequence;
        admitted |= matches!(
            &update,
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                expects_run: true,
                ..
            }))
        );
        let started = matches!(&update, Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(&record.fact, TimelineFact::ToolSnapshot { fact, .. } if matches!(fact.as_ref(), TimelineFact::ToolCall(call) if call.id == "turn:cmd" && call.summary == SHARED_COMMAND)));
        // Control updates carry the subscribing client's own role.
        replay.push(if matches!(update, Update::Control(_)) {
            None
        } else {
            Some(serde_json::to_value(update).unwrap())
        });
        if started {
            break;
        }
    }
    assert!(
        acknowledged && admitted,
        "missing queue acknowledgement or native admission"
    );

    let mut b = endpoint.connect().await.unwrap();
    b.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: None,
        },
    })
    .await
    .unwrap();
    assert!(matches!(shared_message(&mut b).await,
        ServerMessage::Attached { conversation: id, sequence, control: observer, .. }
        if id == conversation && sequence == base && !observer.controller && observer.generation == control.generation));
    assert!(
        matches!(shared_message(&mut b).await, ServerMessage::History { entries, .. } if entries.is_empty())
    );
    for (sequence, expected) in (base + 1..=last).zip(replay) {
        let ServerMessage::Update {
            sequence: actual,
            update,
        } = shared_message(&mut b).await
        else {
            panic!("expected replay update {sequence}");
        };
        assert_eq!(actual, sequence);
        if let Some(expected) = expected {
            assert_eq!(serde_json::to_value(update).unwrap(), expected);
        } else {
            assert!(matches!(update, Update::Control(observer) if !observer.controller));
        }
    }

    drop(a);
    let ServerMessage::Update {
        sequence,
        update: Update::Control(owner),
    } = shared_message(&mut b).await
    else {
        panic!("expected control release after connection loss");
    };
    assert_eq!(sequence, last + 1);
    assert!(!owner.controller, "disconnect must not silently promote B");
    let generation = owner.generation;
    assert_eq!(generation, control.generation + 1);
    last = sequence;

    let mut racer = endpoint.connect().await.unwrap();
    racer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(Cursor {
                    stream: stream.clone(),
                    sequence: last,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    assert!(matches!(shared_message(&mut racer).await,
        ServerMessage::Attached { mode: AttachMode::Resume, sequence, control, .. }
        if sequence == last && !control.controller && control.generation == generation));
    let takeover = ClientMessage::TakeControl { generation, id: 1 };
    tokio::try_join!(b.send(&takeover), racer.send(&takeover)).unwrap();
    let (b_won, racer_won) = tokio::join!(
        takeover_result(&mut b, last, generation),
        takeover_result(&mut racer, last, generation),
    );
    assert_ne!(b_won, racer_won, "exactly one takeover must succeed");
    last += 1;
    let (slow, mut b) = if b_won { (b, racer) } else { (racer, b) };

    // Keep the winner unread; eviction must not wait for the transport's write timeout.
    let eviction_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    fs::write(cwd.join(SHARED_GATE), []).unwrap();
    let mut chunks = 0;
    let mut evicted = false;
    let key = loop {
        let frame = if evicted {
            shared_message(&mut b).await
        } else {
            tokio::time::timeout_at(eviction_deadline, shared_message(&mut b))
                .await
                .expect("unread controller stalled the healthy observer")
        };
        let ServerMessage::Update { sequence, update } = frame else {
            continue;
        };
        assert_eq!(sequence, last + 1);
        last = sequence;
        if let Update::Control(role) = &update {
            assert!(!evicted, "unexpected second control change");
            assert!(!role.controller && role.generation == generation + 2);
            evicted = true;
        }
        if matches!(&update, Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(record.fact, TimelineFact::AssistantChunk { .. }))
        {
            chunks += 1;
            if chunks % SHARED_BATCH_SIZE == 0 {
                fs::write(cwd.join(batch_gate(chunks / SHARED_BATCH_SIZE)), []).unwrap();
            }
        }
        if let Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
            review: Some(review),
            ..
        })) = update
        {
            assert!(review.fields.iter().any(|f| f.value == SHARED_RAW_COMMAND));
            break review.key;
        }
    };
    assert!(
        evicted,
        "unread controller was not evicted during streaming"
    );
    assert_eq!(chunks, SHARED_BATCH_SIZE * SHARED_BATCHES);
    assert!(last - base > 2048, "fixture did not overflow replay");
    b.send(&ClientMessage::TakeControl {
        generation: generation + 2,
        id: 2,
    })
    .await
    .unwrap();
    let ServerMessage::Update {
        sequence,
        update:
            Update::Control(Control {
                generation: reclaimed,
                controller: true,
            }),
    } = shared_message(&mut b).await
    else {
        panic!("healthy observer could not take control after slow peer eviction");
    };
    assert_eq!((sequence, reclaimed), (last + 1, generation + 3));
    last = sequence;
    assert!(matches!(
        shared_message(&mut b).await,
        ServerMessage::Reply { id: 2, error: None }
    ));
    println!("Shared Codex: one takeover winner; unread controller evicted without a stream gap");

    let stale = Cursor {
        stream: stream.clone(),
        sequence: base,
        before: None,
    };
    let mut c = endpoint.connect().await.unwrap();
    c.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: None,
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        sequence,
        mode:
            AttachMode::Snapshot {
                durable_through,
                state_events,
            },
        control: observer,
        ..
    } = shared_message(&mut c).await
    else {
        panic!("expected a snapshot after replay overflow");
    };
    assert_eq!(sequence, last);
    assert!(!observer.controller);
    assert!(
        matches!(shared_message(&mut c).await, ServerMessage::History { entries, .. }
        if entries.iter().filter(|e| matches!(&e.fact, HistoryFact::User(text) if text == SHARED_PROMPT)).count() == 1
        && entries.iter().all(|e| e.sequence <= durable_through))
    );
    let mut tool_seen = false;
    let mut approval_seen = false;
    for _ in 0..state_events {
        let ServerMessage::SnapshotEvent { event } = shared_message(&mut c).await else {
            panic!("expected snapshot event");
        };
        match event {
            AgentEvent::Timeline(TimelineEvent::Append(record)) => {
                if let TimelineFact::ToolSnapshot { fact, snapshot } = record.fact {
                    let TimelineFact::ToolCall(call) = *fact else {
                        panic!("expected pending call")
                    };
                    assert!(
                        matches!(snapshot.load(endpoint.state_dir(), &conversation).unwrap().as_slice(), [TimelineFact::ToolCall(saved)] if saved.id == call.id)
                    );
                    assert_eq!(call.id, "turn:cmd");
                    assert_eq!(call.label, "pwsh");
                    assert_eq!(call.summary, SHARED_COMMAND);
                    assert!(!tool_seen);
                    tool_seen = true;
                }
            }
            AgentEvent::Interaction(InteractionEvent::Approval {
                review: Some(review),
                ..
            }) => {
                assert_eq!(review.key, key);
                assert!(!approval_seen);
                approval_seen = true;
            }
            _ => (),
        }
    }
    assert!(tool_seen && approval_seen);

    drop(b);
    let ServerMessage::Update {
        sequence,
        update: Update::Control(owner),
    } = shared_message(&mut c).await
    else {
        panic!("expected controller detach");
    };
    assert_eq!(sequence, last + 1);
    assert!(!owner.controller);
    drop(c);
    wait_for_detach(&endpoint, &conversation).await;
    let mut d = endpoint.connect().await.unwrap();
    d.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(Cursor {
                stream: stream.clone(),
                sequence: last,
                before: None,
            }),
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        mode: AttachMode::Resume,
        sequence,
        control,
        ..
    } = shared_message(&mut d).await
    else {
        panic!("expected suffix-only reconnect");
    };
    assert_eq!(sequence, last);
    assert!(control.controller);
    let mut before_finish = last;
    for (id, generation, binding, decision_key, expected) in [
        (
            2,
            control.generation - 1,
            Some(key.binding),
            key.clone(),
            "Stale control generation",
        ),
        (
            3,
            control.generation,
            Some(key.binding),
            ApprovalKey {
                request_id: "retired-request".into(),
                ..key.clone()
            },
            "Approval is no longer pending on this binding",
        ),
        (
            4,
            control.generation,
            Some(Binding {
                epoch: key.binding.epoch + 1,
                ..key.binding
            }),
            key.clone(),
            "Stale native binding",
        ),
    ] {
        d.send(&ClientMessage::Act {
            generation,
            id,
            binding,
            action: Action::DecideApproval {
                key: decision_key,
                decision: ApprovalDecision::Deny,
            },
        })
        .await
        .unwrap();
        loop {
            match shared_frame(&mut d).await {
                ServerMessage::Update {
                    sequence,
                    update: Update::Control(_),
                } => {
                    assert_eq!(sequence, before_finish + 1);
                    before_finish = sequence;
                }
                ServerMessage::Reply { id: actual, error } => {
                    assert_eq!(actual, id);
                    assert_eq!(error.as_deref(), Some(expected));
                    break;
                }
                _ => panic!("unexpected frame while checking stale approval rejection"),
            }
        }
    }
    d.send(&ClientMessage::Act {
        generation: control.generation,
        id: 5,
        binding: Some(key.binding),
        action: Action::DecideApproval {
            key,
            decision: ApprovalDecision::Approve,
        },
    })
    .await
    .unwrap();
    loop {
        match shared_message(&mut d).await {
            ServerMessage::Reply { id: 5, error: None } => break,
            ServerMessage::Update { sequence, .. } => {
                assert_eq!(sequence, before_finish + 1);
                before_finish = sequence;
            }
            _ => panic!("expected approval reply or withdrawal"),
        }
    }
    d.send(&ClientMessage::Detach).await.unwrap();
    drop(d);
    wait_for_detach(&endpoint, &conversation).await;

    // Observe committed settlement before attaching any frontend; the native
    // fixture's own completion marker would not prove durable capture.
    let sql = rusqlite::Connection::open_with_flags(
        endpoint.state_dir().join("history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let delivery_state = || {
        sql.query_row(
            "SELECT state FROM deliveries WHERE conversation = ? AND run IS NOT NULL",
            [&conversation],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    let pending = Store::inspect_pending(
        Some(endpoint.state_dir().to_owned()),
        ConversationId::parse(&conversation).unwrap(),
        None,
    )
    .await
    .unwrap();
    assert!(matches!(pending.as_slice(), [delivery] if delivery.state == DeliveryState::Accepted));
    fs::write(cwd.join(RELEASE_COMPLETION), []).unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while delivery_state() != DeliveryState::Settled as i64 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the native turn did not settle durably with all subscribers detached");
    drop(sql);

    let mut resumed = endpoint.connect().await.unwrap();
    resumed
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(Cursor {
                    stream: stream.clone(),
                    sequence: before_finish,
                    before: None,
                }),
            },
        })
        .await
        .unwrap();
    assert!(matches!(shared_message(&mut resumed).await,
        ServerMessage::Attached { stream: actual, sequence, mode: AttachMode::Resume, control, .. }
        if actual == stream && sequence == before_finish && control.controller));
    let mut result_seen = false;
    let mut reply_time = None;
    loop {
        let ServerMessage::Update { sequence, update } = shared_message(&mut resumed).await else {
            panic!("expected a contiguous update after last-detach reconnect");
        };
        assert_eq!(sequence, before_finish + 1);
        before_finish = sequence;
        match update {
            Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text == SHARED_ANSWER)
                {
                    reply_time = record.time_ms;
                }
                if let TimelineFact::ToolSnapshot { fact, snapshot } = record.fact {
                    let TimelineFact::ToolResult {
                        activity_id,
                        output,
                        ..
                    } = *fact
                    else {
                        continue;
                    };
                    assert_eq!(activity_id, "turn:cmd");
                    assert!(output.is_empty());
                    assert!(
                        matches!(snapshot.load(endpoint.state_dir(), &conversation).unwrap().as_slice(), [TimelineFact::ToolCall(_), TimelineFact::ToolResult { output, .. }] if output == SHARED_RESULT)
                    );
                    assert!(!result_seen, "duplicate tool result");
                    result_seen = true;
                }
            }
            Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            })) => break,
            _ => (),
        }
    }
    assert!(
        result_seen,
        "the suffix omitted the detached command's result"
    );
    drop(resumed);
    println!("Shared Codex: native turn settled with no attached frontend; reconnect replayed its result");
    let mut after = endpoint.connect().await.unwrap();
    after
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(stale),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        shared_message(&mut after).await,
        ServerMessage::Attached {
            mode: AttachMode::Snapshot { .. },
            ..
        }
    ));
    let ServerMessage::History { entries, .. } = shared_message(&mut after).await else {
        panic!("expected settled history");
    };
    assert!(entries.iter().any(|e| matches!(&e.fact, HistoryFact::ToolSnapshot { summary, snapshot, facts, .. } if summary.contains(SHARED_COMMAND) && facts.kind == e_runtime::shared_session::ToolKind::Command && facts.status == e_runtime::shared_session::ToolStatus::Completed && facts.operand.as_deref() == Some(SHARED_COMMAND) && matches!(snapshot.load(endpoint.state_dir(), &conversation).unwrap().last(), Some(TimelineFact::ToolResult { output, .. }) if output == SHARED_RESULT))), "replacement snapshot discarded the settled command operand");
    assert_eq!(
        entries
            .iter()
            .filter(|e| matches!(e.fact, HistoryFact::User(_)))
            .count(),
        1
    );
    assert!(
        reply_time.is_some(),
        "missing time on replayed assistant message"
    );
    assert_eq!(
        entries
            .iter()
            .filter(|e| matches!(&e.fact, HistoryFact::Assistant { text, completed_unix_ms, interrupted: false } if text == SHARED_ANSWER && *completed_unix_ms == reply_time))
            .count(),
        1
    );
    drop(after);
    // The evicted reader remains open. Its blocked writer must release the attachment too.
    let status = tokio::time::timeout(Duration::from_secs(10), server.wait())
        .await
        .expect("an evicted reader prevented idle shutdown")
        .unwrap();
    assert!(status.success());
    drop(slow);
    assert_eq!(
        fs::read_to_string(log).unwrap().lines().collect::<Vec<_>>(),
        ["spawned", "shared-turn", "shared-approved"]
    );

    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let saved = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    assert!(saved.unsettled(None).await.unwrap().is_empty());
    let page = saved
        .records(saved.watermark().await.unwrap(), Default::default())
        .await
        .unwrap();
    let transcript: Vec<_> = page
        .records
        .iter()
        .filter_map(|(_, record)| match &record.content {
            RecordContent::User { text } | RecordContent::Assistant { text, .. } => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(transcript, [SHARED_PROMPT, SHARED_ANSWER]);
    assert!(page
        .records
        .iter()
        .all(|(_, record)| !serde_json::to_string(&record.content)
            .unwrap()
            .contains(SHARED_RESULT)));
    let local = saved.recent_records(None).await.unwrap();
    let snapshot = local
        .entries
        .iter()
        .find_map(|(_, entry)| match entry {
            e_server::storage::LocalRecord::Captured(record) => match &record.content {
                RecordContent::ToolSummary {
                    preview: Some((_, snapshot)),
                    ..
                } => Some(snapshot),
                _ => None,
            },
            _ => None,
        })
        .expect("missing preview after reopening storage");
    assert!(
        matches!(snapshot.load(endpoint.state_dir(), &conversation).unwrap().last(), Some(TimelineFact::ToolResult { output, .. }) if output == SHARED_RESULT)
    );
    let (_, raw) = snapshot
        .load_field(endpoint.state_dir(), &conversation, false)
        .unwrap();
    assert_eq!(raw, Some(json!(SHARED_RAW_COMMAND)));
    drop(saved);
    store
        .delete(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    assert!(snapshot.load(endpoint.state_dir(), &conversation).is_err());
}

fn launch() -> LaunchRequest {
    LaunchRequest {
        binding: BINDING,
        cwd: std::env::current_dir().unwrap(),
        continuation: None,
        initial_route: None,
        execution: e_runtime::ExecutionBoundary::Native,
        policy: LaunchPolicy::NativeDefault,
        host_tools: vec![],
        host_mcp: None,
        system_guidance: Vec::new(),
    }
}

fn factory() -> CodexFactory {
    CodexFactory::new(std::env::current_exe().unwrap()).with_approval_review()
}

async fn next(runtime: &mut Probe) -> RuntimeEvent {
    let event = tokio::time::timeout(Duration::from_secs(8), runtime.recv())
        .await
        .expect("fixture event timeout")
        .expect("fixture worker closed");
    assert_eq!(event.binding, BINDING);
    event
}

async fn until(runtime: &mut Probe, accepts: impl Fn(&RuntimeEvent) -> bool) -> RuntimeEvent {
    loop {
        let event = next(runtime).await;
        if accepts(&event) {
            return event;
        }
        assert!(
            !matches!(event.kind, RuntimeEventKind::Error(_)),
            "unexpected error: {event:?}"
        );
    }
}

async fn send(runtime: &Probe, op: u64, command: impl Into<RuntimeCommand>) {
    runtime.submit(OperationId(op), command.into());
}

async fn agent(runtime: &Probe, op: u64, command: AgentRequest) {
    send(runtime, op, RuntimeCommand::Agent(command)).await;
}

async fn input(runtime: &Probe, op: u64, text: &str) {
    agent(
        runtime,
        op,
        AgentRequest::Input {
            prompt: PromptInput::text(text),
        },
    )
    .await;
}

async fn approval(runtime: &mut Probe, action: ApprovalAction, detail: &str) -> ApprovalKey {
    let event = until(runtime, |event| {
        matches!(
            event.kind,
            RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. }))
        )
    })
    .await;
    let RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
        review: Some(review),
        ..
    })) = event.kind
    else {
        panic!("missing full review");
    };
    assert_eq!(review.key.binding, BINDING);
    assert_eq!(review.action, action);
    assert!(
        review.fields.iter().any(|f| f.value.contains(detail)),
        "incomplete review: {review:?}"
    );
    review.key
}

async fn withdrawn(runtime: &mut Probe, expected: &ApprovalKey) {
    until(runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })) if key == expected)).await;
}

async fn activity(runtime: &mut Probe, id: &str) -> e_runtime::agent::ToolActivity {
    let event = until(runtime, |event| {
        assert!(
            !matches!(
                event.kind,
                RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. }))
            ),
            "unexpected approval before {id}"
        );
        matches!(&event.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(&record.fact, TimelineFact::ToolCall(call) if call.id == id))
    }).await;
    let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) = event.kind
    else {
        unreachable!()
    };
    let TimelineFact::ToolCall(call) = record.fact else {
        unreachable!()
    };
    call
}

async fn lifecycle() {
    let mut runtime = Probe::new(factory().open_dispatch(launch()).unwrap());
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models { providers, .. })) if providers[0].models[0].id == "fixture-model")).await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Continuation(c) if c.source_id == "thread" && c.resume_ref == "thread")).await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Ready(c) if matches!(c.approvals, Support::Available { .. }) && !matches!(c.host_tools, Support::Available { .. }))).await;
    input(&runtime, 1, "fixture-reject").await;
    until(&mut runtime, |e| e.operation == Some(OperationId(1)) && matches!(&e.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Rejected)).await;
    let interrupt_gate =
        std::env::temp_dir().join(format!("e-codex-interrupt-{}.ready", std::process::id()));
    assert!(!interrupt_gate.exists());
    input(
        &runtime,
        2,
        &format!("fixture-full|{}", interrupt_gate.display()),
    )
    .await;
    until(&mut runtime, |e| {
        let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) = &e.kind
        else {
            return false;
        };
        assert!(
            !matches!(r.fact, TimelineFact::AssistantChunk { .. }),
            "output resumed before retry success"
        );
        matches!(
            r.fact,
            TimelineFact::RetryFinished {
                outcome: e_runtime::agent::timeline::LifecycleOutcome::Success,
                ..
            }
        )
    })
    .await;
    until(&mut runtime, |e| e.operation == Some(OperationId(2)) && matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(&r.fact, TimelineFact::AssistantChunk { text, .. } if text == "Codex fixture stream"))).await;

    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(&r.fact, TimelineFact::AssistantMessage { text, reasoning, .. } if text.is_empty() && reasoning == "First\n\nSecond"))).await;
    let shell = activity(&mut runtime, "turn:cmd").await;
    assert_eq!(shell.label, "command");
    assert_eq!(
        shell.metadata.as_ref().unwrap().shell.as_deref(),
        Some("unknown")
    );
    assert!(shell.summary.is_empty() && shell.preview.is_none());
    let command = approval(&mut runtime, ApprovalAction::Command, "tail-sentinel").await;
    let mut stale = command.clone();
    stale.binding.epoch -= 1;
    agent(
        &runtime,
        3,
        AgentRequest::DecideApproval {
            key: stale,
            decision: ApprovalDecision::Approve,
        },
    )
    .await;
    until(&mut runtime, |e| e.operation == Some(OperationId(3)) && matches!(&e.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Rejected)).await;
    agent(
        &runtime,
        4,
        AgentRequest::DecideApproval {
            key: command.clone(),
            decision: ApprovalDecision::Approve,
        },
    )
    .await;
    withdrawn(&mut runtime, &command).await;
    let shell = activity(&mut runtime, "turn:cmd").await;
    assert_eq!(shell.summary, "git status --short");
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(&r.fact, TimelineFact::ToolResult { activity_id, output, .. } if activity_id == "turn:cmd" && output == "fixture-only result"))).await;
    until(&mut runtime, |e| {
        e.operation == Some(OperationId(2))
            && matches!(e.kind, RuntimeEventKind::NativeCollaboration)
    })
    .await;
    let named = activity(&mut runtime, "turn:mcp").await;
    assert_eq!(named.summary, "inspect · fixture-server");
    assert!(matches!(named.preview.unwrap().primary,
        e_runtime::tool_data::ToolPreviewPrimary::Named { tool, server: Some(server) }
            if tool == "inspect" && server == "fixture-server"));
    let file = activity(&mut runtime, "turn:patch").await;
    assert_eq!(file.summary, "fixture.txt → renamed.txt (+1)");
    assert!(file
        .preview
        .as_ref()
        .unwrap()
        .name
        .contains("fixture.txt → renamed.txt"));
    assert_eq!(file.items[1].label, "renamed.txt");
    assert_eq!(file.items[2].label, "other.txt");
    let file = approval(&mut runtime, ApprovalAction::FileChange, "+new-content").await;
    // The wire emits the search after withdrawing 109. Keep 101 open until then.
    let search = activity(&mut runtime, "turn:search").await;
    assert_eq!(search.summary, "cargo profiles");
    agent(
        &runtime,
        5,
        AgentRequest::DecideApproval {
            key: file.clone(),
            decision: ApprovalDecision::Deny,
        },
    )
    .await;
    withdrawn(&mut runtime, &file).await;
    let permission = approval(
        &mut runtime,
        ApprovalAction::Permission,
        "Enable network access",
    )
    .await;
    agent(
        &runtime,
        6,
        AgentRequest::DecideApproval {
            key: permission.clone(),
            decision: ApprovalDecision::Approve,
        },
    )
    .await;
    withdrawn(&mut runtime, &permission).await;
    let cancelled = approval(&mut runtime, ApprovalAction::Command, "withdraw-me").await;
    withdrawn(&mut runtime, &cancelled).await;
    agent(
        &runtime,
        7,
        AgentRequest::DecideApproval {
            key: cancelled,
            decision: ApprovalDecision::Approve,
        },
    )
    .await;
    until(&mut runtime, |e| e.operation == Some(OperationId(7)) && matches!(&e.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Rejected)).await;
    agent(&runtime, 8, AgentRequest::Interrupt).await;
    input(&runtime, 9, "must-not-be-sent").await;
    runtime
        .expect_hold(9, operation::HoldReason::Stopping)
        .await;
    std::fs::write(&interrupt_gate, []).unwrap();
    until(&mut runtime, |e| {
        assert!(!matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(r.fact, TimelineFact::RetryFinished { .. })));
        e.operation == Some(OperationId(2))
            && matches!(
                &e.kind,
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                ))
            )
    })
    .await;
    send(
        &runtime,
        10,
        RuntimeCommand::ExportHistory(HistoryExportRequest {
            max_turns: 1,
            max_items: 2,
            max_text_bytes: 48,
        }),
    )
    .await;
    let export = until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::HistoryExport(_))
    })
    .await;
    assert_eq!(export.operation, Some(OperationId(10)));
    let RuntimeEventKind::HistoryExport(export) = export.kind else {
        unreachable!()
    };
    assert_eq!(export.source_id, "thread");
    assert_eq!(export.head_turn.as_deref(), Some("history-turn"));
    assert_eq!(export.items.len(), 1);
    assert_eq!(export.items[0].item_id, "answer");
    assert!(
        matches!(&export.items[0].content, HistoryContent::Assistant(text) if text == "final text")
    );
    assert!(export.omissions.contains(&HistoryOmission::Limit));
    assert!(export
        .omissions
        .contains(&HistoryOmission::NonTextOrPrivateItem));
    std::fs::remove_file(interrupt_gate).unwrap();
    input(&runtime, 11, "fixture-uncertain").await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Error(err) if err.kind == RuntimeErrorKind::Uncertain)).await;
    assert!(runtime.shutdown().await.is_err());
}

async fn unsolicited_route_change() {
    let mut runtime = Probe::new(factory().open_dispatch(launch()).unwrap());
    until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::Ready(_))
    })
    .await;
    input(&runtime, 1, "fixture-route-drift").await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Error(err) if err.kind == RuntimeErrorKind::Uncertain && err.to_string().contains("route"))).await;
    assert!(runtime.shutdown().await.is_err());
}

async fn parent_context() {
    for source in [None, Some("saved"), Some("restricted")] {
        let mut request = launch();
        request.policy = LaunchPolicy::FullAccess;
        request.host_mcp = Some(host_mcp());
        request.system_guidance = vec!["é".repeat(2_000), "Second instruction".into()];
        request.initial_route = Some(ModelSelection {
            provider: "test".into(),
            model: "fixture-parent".into(),
            reasoning_effort: None,
        });
        if let Some(source) = source {
            request.continuation = Some(NativeContinuation {
                backend: BackendId::Codex,
                source_id: source.into(),
                resume_ref: source.into(),
            });
        }
        let mut runtime = Probe::new(factory().open_dispatch(request).unwrap());
        if source == Some("restricted") {
            let event = next(&mut runtime).await;
            assert!(matches!(&event.kind, RuntimeEventKind::Error(error)
                if error.kind == RuntimeErrorKind::Rejected
                    && error.message.contains("did not confirm full access")));
            assert!(runtime.shutdown().await.is_err());
            continue;
        }
        until(&mut runtime, |e| {
            matches!(e.kind, RuntimeEventKind::Ready(_))
        })
        .await;
        input(&runtime, 21, "fixture-parent").await;
        until(&mut runtime, |e| {
            e.operation == Some(OperationId(21))
                && matches!(
                    e.kind,
                    RuntimeEventKind::Agent(AgentEvent::Interaction(
                        InteractionEvent::PromptSettlement {
                            confirmed: true,
                            ..
                        }
                    ))
                )
        })
        .await;
        runtime.shutdown().await.unwrap();
    }
}

async fn continuation_and_policy() {
    for source in ["saved", "wrong-before", "wrong-after", "wrong-recheck"] {
        let mut request = launch();
        request.continuation = Some(NativeContinuation {
            backend: BackendId::Codex,
            resume_ref: source.into(),
            source_id: source.into(),
        });
        let mut runtime = Probe::new(factory().open_dispatch(request).unwrap());
        if source == "saved" {
            until(
                &mut runtime,
                |e| matches!(&e.kind, RuntimeEventKind::Continuation(c) if c.source_id == "saved"),
            )
            .await;
            until(&mut runtime, |e| {
                matches!(e.kind, RuntimeEventKind::Ready(_))
            })
            .await;
            runtime.shutdown().await.unwrap();
        } else {
            let event = next(&mut runtime).await;
            assert!(
                matches!(event.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Rejected)
            );
            assert!(runtime.shutdown().await.is_err());
        }
    }
    use ExecutionBoundary::{ReadOnly, WorkspaceWrite};
    for (execution, effective) in [
        (ReadOnly, ReadOnly),
        (WorkspaceWrite, WorkspaceWrite),
        (WorkspaceWrite, ReadOnly),
    ] {
        let mut request = launch();
        request.execution = execution;
        request.policy = LaunchPolicy::Managed(LivePermissions::new(|| PermissionLevel::Full));
        if execution != effective {
            request.initial_route = Some(ModelSelection {
                provider: "test".into(),
                model: "fixture-narrowed".into(),
                reasoning_effort: None,
            });
        }
        if execution == ReadOnly {
            let mut with_mcp = request.clone();
            with_mcp.host_mcp = Some(host_mcp());
            assert!(
                matches!(factory().open_dispatch(with_mcp), Err(e) if e.kind == RuntimeErrorKind::Rejected)
            );
            let mut with_guidance = request.clone();
            with_guidance.system_guidance = vec!["Parent-only instructions".into()];
            assert!(
                matches!(factory().open_dispatch(with_guidance), Err(e) if e.kind == RuntimeErrorKind::Rejected)
            );
        }
        let violations: &[&str] = match (execution, effective) {
            (ReadOnly, _) => &[
                "fixture-widened-sandbox",
                "fixture-escalation",
                "fixture-network",
            ],
            (WorkspaceWrite, WorkspaceWrite) => &["fixture-extra-root", "fixture-temp"],
            _ => &[],
        };
        for &model in violations {
            let mut widened = request.clone();
            widened.initial_route = Some(ModelSelection {
                provider: "test".into(),
                model: model.into(),
                reasoning_effort: None,
            });
            let mut runtime = Probe::new(factory().open_dispatch(widened).unwrap());
            let event = next(&mut runtime).await;
            assert!(
                matches!(&event.kind, RuntimeEventKind::Error(error)
                    if error.kind == RuntimeErrorKind::Rejected
                        && error.message.contains("did not confirm the constrained sandbox")),
                "widened sandbox must be rejected before attachment: {event:?}"
            );
            assert!(runtime.shutdown().await.is_err());
        }
        let mut runtime = Probe::new(factory().open_dispatch(request).unwrap());
        until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Ready(c) if c.history_export == Support::Unsupported && c.execution == effective && !c.full_access)).await;
        input(&runtime, 20, "fixture-child").await;
        until(&mut runtime, |e| {
            matches!(
                &e.kind,
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                ))
            )
        })
        .await;
        runtime.shutdown().await.unwrap();
    }
}

fn emit(value: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}

fn notify(method: &str, params: Value) {
    emit(json!({"method":method,"params":params}));
}
fn reply(id: &Value, result: Value) {
    emit(json!({"id":id,"result":result}));
}
fn turn(status: &str) -> Value {
    json!({"id":"turn","status":status,"items":[]})
}
fn scoped(thread: &str, status: &str) -> Value {
    json!({"threadId":thread,"turn":turn(status)})
}
fn finish_child(thread: &str) {
    wait_for_gate("finish-children");
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":"turn","item":{"id":"agent","type":"agentMessage","text":"child answer\r\nThis line is only in the full result"}}),
    );
    notify("turn/completed", scoped(thread, "completed"));
}
fn command_review(id: i32, cwd: &str, command: &str) {
    let item = match id {
        100 | 104 => "cmd",
        107 => "after-downgrade",
        _ => "late-cmd",
    };
    emit(
        json!({"id":id,"method":"item/commandExecution/requestApproval","params":{"threadId":"thread","turnId":"turn","itemId":item,"environmentId":"local","cwd":cwd,"command":command,"reason":"Fixture-only request; no command executes","availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["example"]}},"cancel"],"proposedExecpolicyAmendment":["example"]}}),
    );
}
fn mark(label: &str) {
    if let Some(path) = std::env::var_os("EAGENT_WAVE2_SMOKE_LOG") {
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        // Concurrent parent and child decisions must append each marker as one write.
        log.write_all(format!("{label}\n").as_bytes()).unwrap();
    }
}

fn shared_turn(thread: &str) {
    notify(
        "item/started",
        json!({"threadId":thread,"turnId":"turn","item":{"id":"cmd","type":"commandExecution","command":SHARED_RAW_COMMAND,"status":"inProgress"}}),
    );
    wait_for_gate(SHARED_GATE);
    let pressure = std::path::Path::new(HOLD_COMPLETION).exists();
    for batch in 1..=SHARED_BATCHES {
        let delta = "progress ".repeat(if pressure && batch <= 32 { 512 } else { 1 });
        for _ in 0..SHARED_BATCH_SIZE {
            notify(
                "item/agentMessage/delta",
                json!({"threadId":thread,"turnId":"turn","itemId":"assistant","delta":delta}),
            );
        }
        // Pace the stream against the healthy reader, not the stalled peer.
        wait_for_gate(&batch_gate(batch));
    }
    command_review(
        104,
        &std::env::current_dir().unwrap().to_string_lossy(),
        SHARED_RAW_COMMAND,
    );
}

fn batch_gate(batch: usize) -> String {
    format!("read-batch-{batch}")
}

fn wait_for_gate(gate: &str) {
    let gate = std::path::Path::new(gate);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !gate.exists() {
        assert!(
            Instant::now() < deadline,
            "fixture gate timed out: {gate:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn finish_shared_turn(thread: &str) {
    notify(
        "item/commandExecution/outputDelta",
        json!({"threadId":thread,"turnId":"turn","itemId":"cmd","delta":SHARED_RESULT}),
    );
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":"turn","item":{"id":"cmd","type":"commandExecution","command":SHARED_RAW_COMMAND,"status":"completed","exitCode":0}}),
    );
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":"turn","item":{"id":"assistant","type":"agentMessage","text":SHARED_ANSWER}}),
    );
    notify("turn/completed", scoped(thread, "completed"));
}

fn server() {
    mark("spawned");
    let cwd = std::env::current_dir()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let mut thread = "thread".to_owned();
    let mut child = None;
    let mut initialized = false;
    let mut interrupt_gate = None;
    let mut result_turns = 0;
    let mut received_children = 0;
    let mut mcp_reloaded = false;
    let mut decision_scope = "";
    let mut app_replies = std::collections::HashSet::new();
    let mut unattended_replies = std::collections::HashSet::new();
    let mut managed_bridge = Value::Null;
    let managed_fixture = std::path::Path::new("managed-fixture").exists();
    let callback_fixture = std::path::Path::new("callback-fixture").exists();
    let grouped_fixture = std::path::Path::new("grouped-fixture").exists();
    let bot_fixture = std::path::Path::new("workspace-bot").exists();
    let queue_fixture = std::path::Path::new("queue-fixture").exists();
    let route_fixture = std::path::Path::new("routed-submission-fixture").exists();
    let mut _route_source = None;
    let steering_fixture = std::path::Path::new("steering-fixture").exists();
    if managed_fixture || queue_fixture || route_fixture || steering_fixture {
        std::panic::set_hook(Box::new(|error| mark(&error.to_string())));
    }
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let p = &msg["params"];
        let id = &msg["id"];
        match msg["method"].as_str() {
            Some("initialize") => {
                notify("extension/ready", json!({}));
                reply(id, json!({"userAgent":"codex-fixture"}));
            }
            Some("initialized") => initialized = true,
            Some("thread/read") => {
                let source = p["threadId"].as_str().unwrap();
                let wrong =
                    source == "wrong-before" || (source == "wrong-recheck" && thread == source);
                let reported = if wrong {
                    format!("{cwd}/wrong")
                } else {
                    cwd.clone()
                };
                assert_eq!(p["includeTurns"], false);
                reply(
                    id,
                    json!({"thread":{"id":source,"cwd":reported,"preview":"","createdAt":0,"status":{"type":"idle"}}}),
                );
            }
            Some("config/read") => reply(id, json!({"config": {}, "origins": {}})),
            Some("configRequirements/read") => reply(id, json!({"requirements":null})),
            Some("thread/start" | "thread/resume") => {
                assert!(initialized);
                if let Some(source) = p["threadId"].as_str() {
                    assert_ne!(
                        source, "wrong-before",
                        "resume must not precede workspace verification"
                    );
                    assert_eq!(p["excludeTurns"], true);
                    thread = source.into();
                } else {
                    let requested = std::path::Path::new(p["cwd"].as_str().unwrap());
                    assert_eq!(
                        requested.canonicalize().unwrap(),
                        std::path::Path::new(&cwd).canonicalize().unwrap()
                    );
                }
                let mut response = json!({"cwd":cwd,"model":"fixture-model","modelProvider":"test","thread":{"id":thread,"cwd":cwd,"environments":[{"environmentId":"local","cwd":cwd}],"preview":"","createdAt":0,"status":{"type":"idle"}}});
                if p["model"] == "fixture-parent" {
                    assert_eq!(
                        p["config"]["mcp_servers.e-agent"],
                        json!({
                            "url": MCP_URL, "tool_timeout_sec": 30,
                            "http_headers": {"Authorization":"Bearer fixture-token"},
                            "omit_tools_from": ["code_mode", "deferred"]
                        })
                    );
                    response["model"] = p["model"].clone();
                } else if p["config"].get("mcp_servers.e-agent").is_some() {
                    let mcp = &p["config"]["mcp_servers.e-agent"];
                    assert!(mcp["url"]
                        .as_str()
                        .unwrap()
                        .starts_with("http://127.0.0.1:"));
                    assert_eq!(p["config"]["agents.enabled"], false);
                    assert_eq!(p["config"]["features.multi_agent_v2"], false);
                    if bot_fixture && p["model"] == "fixture-switch" {
                        assert!(p["config"].get("model_reasoning_effort").is_none());
                        response["model"] = p["model"].clone();
                        response["reasoningEffort"] = json!("persistent");
                    }
                    if managed_fixture || std::path::Path::new("memory-fixture").exists() {
                        managed_bridge = mcp.clone();
                        fs::write("managed-endpoint.json", mcp.to_string()).unwrap();
                    }
                } else {
                    assert!(p["config"].get("mcp_servers.e-agent").is_none());
                    if callback_fixture || grouped_fixture || bot_fixture {
                        if bot_fixture {
                            assert_eq!(p["modelProvider"], "test");
                            assert_eq!(p["model"], "fixture-model");
                            if std::path::Path::new("bot-pi").exists() {
                                assert_eq!(p["config"]["model_reasoning_effort"], "high");
                                response["reasoningEffort"] = json!("high");
                            }
                        }
                        for key in [
                            "agents.enabled",
                            "features.multi_agent",
                            "features.multi_agent_v2",
                        ] {
                            assert_eq!(p["config"][key], false);
                        }
                    } else if managed_fixture
                        && p["model"] == "fixture-model"
                        && p["sandbox"] != "danger-full-access"
                    {
                        assert!(
                            p["sandbox"] == "read-only"
                                && p["approvalPolicy"] == "on-request"
                                && p.get("ephemeral").is_none()
                        );
                        assert_eq!(p["modelProvider"], "test");
                        assert_eq!(p["config"]["model_reasoning_effort"], "high");
                        response["reasoningEffort"] = json!("high");
                        mark("managed-child-launch");
                    }
                }
                response["approvalsReviewer"] = json!("user");
                if thread == "wrong-after" {
                    response["thread"]["cwd"] = json!(format!("{cwd}/wrong"));
                }
                if p["model"] == "fixture-parent" {
                    assert_eq!(p["sandbox"], "danger-full-access");
                    assert_eq!(p["approvalPolicy"], "never");
                    assert!(p.get("ephemeral").is_none());
                    response["approvalPolicy"] = json!("never");
                    response["sandbox"] = if thread == "restricted" {
                        json!({"type":"readOnly"})
                    } else {
                        json!({"type":"dangerFullAccess"})
                    };
                } else if p["sandbox"] == "danger-full-access" {
                    assert_eq!(p["approvalPolicy"], "on-request");
                    assert_eq!(p["approvalsReviewer"], "user");
                    response["approvalPolicy"] = json!("on-request");
                    response["sandbox"] = json!({"type":"dangerFullAccess"});
                } else if p["approvalPolicy"] == "on-request" {
                    assert_eq!(p["sandbox"], "read-only");
                    assert_eq!(p["approvalsReviewer"], "user");
                    response["approvalPolicy"] = json!("on-request");
                    response["sandbox"] = json!({"type":"readOnly"});
                } else if let Some(sandbox) = p["sandbox"].as_str() {
                    assert_eq!(p["approvalPolicy"], "never");
                    assert_eq!(p["ephemeral"], true);
                    assert_eq!(p["config"]["features.multi_agent_v2"], false);
                    assert_eq!(p["config"]["agents.enabled"], false);
                    assert_eq!(p["config"]["features.plugins"], false);
                    assert_eq!(p["config"]["web_search"], "disabled");
                    child = Some(sandbox.to_owned());
                    response["approvalPolicy"] = json!("never");
                    response["sandbox"] = if p["model"] == "fixture-widened-sandbox" {
                        assert_eq!(sandbox, "read-only");
                        response["model"] = p["model"].clone();
                        json!({"type":"workspaceWrite","networkAccess":false,"excludeSlashTmp":true,"excludeTmpdirEnvVar":true,"writableRoots":[cwd]})
                    } else if p["model"] == "fixture-narrowed" {
                        assert_eq!(sandbox, "workspace-write");
                        response["model"] = p["model"].clone();
                        child = Some("read-only".into());
                        json!({"type":"readOnly","networkAccess":false})
                    } else if sandbox == "read-only" {
                        json!({"type":"readOnly"})
                    } else {
                        assert_eq!(sandbox, "workspace-write");
                        assert_eq!(
                            p["config"]["sandbox_workspace_write"]["exclude_slash_tmp"],
                            true
                        );
                        json!({"type":"workspaceWrite","excludeSlashTmp":true,"excludeTmpdirEnvVar":true,"writableRoots":[]})
                    };
                    match p["model"].as_str() {
                        Some("fixture-escalation") => {
                            response["approvalPolicy"] = json!("on-request")
                        }
                        Some("fixture-network") => {
                            response["sandbox"]["networkAccess"] = json!(true)
                        }
                        Some("fixture-extra-root") => {
                            response["sandbox"]["writableRoots"] = json!([format!("{cwd}/..")])
                        }
                        Some("fixture-temp") => {
                            response["sandbox"]["excludeSlashTmp"] = json!(false)
                        }
                        _ => {}
                    }
                }
                reply(id, response);
            }
            Some("model/list") => {
                let mut models = vec![
                    json!({"model":"fixture-model","displayName":"Fixture Model","description":"fixture","hidden":false,"defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"high","description":"High effort"}]}),
                ];
                if route_fixture || bot_fixture {
                    models.push(json!({
                        "model":"fixture-switch", "displayName":"Fixture Switch",
                        "description":"fixture", "hidden":false, "defaultReasoningEffort":"high",
                        "supportedReasoningEfforts":[
                            {"reasoningEffort":"high","description":"High effort"},
                            {"reasoningEffort":"persistent","description":"Keep working on long-running tasks"}
                        ]
                    }));
                }
                reply(id, json!({"data": models}));
            }
            Some("config/mcpServer/reload") => {
                assert_eq!(p, &json!({}));
                mcp_reloaded = true;
                reply(id, json!({}));
            }
            Some("mcpServerStatus/list") if child.is_some() => reply(id, json!({"data":[]})),
            Some("mcpServerStatus/list") => {
                assert_eq!(p["threadId"], thread);
                assert_eq!(p["detail"], "toolsAndAuthOnly");
                reply(
                    id,
                    json!({"data":[{"name":"fixture","runtimeStatus":if mcp_reloaded { Some("connected") } else { None },"authStatus":"oAuth","httpOrigin":"https://example.test","httpUrl":"https://example.test/private-marker","tools":{"inspect":{"description":"private-marker"}}}],"nextCursor":null}),
                );
            }
            Some("thread/turns/list") => {
                if thread != "thread" || managed_fixture || route_fixture {
                    reply(id, json!({"data":[]}));
                    continue;
                }
                assert_eq!(p["limit"], 1);
                reply(
                    id,
                    json!({"data":[{"id":"history-turn","status":"completed","items":[
                    {"id":"early","type":"userMessage","content":[{"type":"text","text":"omitted"}]},
                    {"id":"private","type":"reasoning","summary":["PRIVATE"]},
                    {"id":"answer","type":"agentMessage","text":"final text"}
                ]}],"nextCursor":"older"}),
                );
            }
            Some("turn/steer") if callback_fixture => {
                assert_eq!(p["expectedTurnId"], "turn");
                let text = p["input"][0]["text"].as_str().unwrap();
                let result: Value = serde_json::from_str(
                    text.split_once("<e_task_result>\n")
                        .unwrap()
                        .1
                        .split_once("\n</e_task_result>")
                        .unwrap()
                        .0,
                )
                .unwrap();
                assert_eq!(result["label"], "Verify");
                assert!(text.contains("child answer"));
                result_turns += 1;
                assert_eq!(result_turns, 1);
                mark("callback-steer");
                reply(id, json!({"turnId":"turn"}));
                if std::path::Path::new("omit-callback-echo").exists() {
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                notify(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"turn","item":{
                        "id":"steered-result","type":"userMessage","clientId":p["clientUserMessageId"],"content":p["input"]
                    }}),
                );
                wait_for_gate("callback-1-admitted");
                shared_children::callback_entered(&managed_bridge, &result["task_id"]);
                assert_ne!(
                    shared_children::callback_delegate(&managed_bridge),
                    result["task_id"].as_str().unwrap()
                );
                notify("turn/completed", scoped(&thread, "completed"));
            }
            Some("turn/steer") if steering_fixture => shared_steering::native_steer(id, p, &thread),
            Some("turn/start") if steering_fixture => shared_steering::native_start(id, p, &thread),
            Some("turn/start") if bot_fixture && managed_bridge.is_null() => {
                let text = p["input"][0]["text"].as_str().unwrap();
                assert!(text.contains("<e_delegated_child>"));
                let failure = text.contains("review failure");
                reply(
                    id,
                    json!({"turn":{"id":"turn","status":"inProgress","items":[]}}),
                );
                notify("turn/started", scoped(&thread, "inProgress"));
                if text.contains("lose review") {
                    return;
                }
                if text.contains("hold review") {
                    fs::write("review-started", []).unwrap();
                    continue;
                }
                notify(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"turn","item":{"id":"report","type":"agentMessage","text":"independent findings"}}),
                );
                notify(
                    "turn/completed",
                    scoped(&thread, if failure { "failed" } else { "completed" }),
                );
            }
            Some("turn/start") if std::path::Path::new("memory-fixture").exists() => {
                project_memory::codex_start(id, p, &thread);
            }
            Some("turn/start") if std::path::Path::new("watch-fixture").exists() => {
                session_watch::native_start(id, p, &thread, &managed_bridge);
            }
            Some("turn/start") if bot_fixture => {
                workspace_bot::native_start(id, p, &thread, &managed_bridge, &mut result_turns)
            }
            Some("turn/start") if route_fixture => {
                if p["input"][0]["text"] == shared_routes::FIRST {
                    _route_source = Some(shared_routes::hold_worker("source-lifetime"));
                }
                shared_routes::native_start(id, p, &thread);
            }
            Some("turn/interrupt")
                if (bot_fixture && matches!(p["turnId"].as_str(), Some("race" | "manual")))
                    || std::path::Path::new("watch-fixture").exists() =>
            {
                let status = if p["turnId"] == "race" {
                    "completed"
                } else {
                    "interrupted"
                };
                reply(id, json!({}));
                notify(
                    "turn/completed",
                    json!({"threadId":thread,"turn":{"id":p["turnId"],"status":status,"items":[]}}),
                );
            }
            Some("turn/interrupt") if route_fixture => {
                shared_routes::native_interrupt(id, p, &thread)
            }
            Some("thread/settings/update")
                if bot_fixture && p["model"] == "fixture-switch" && p["effort"] == "high" =>
            {
                fs::write("effort-change", []).unwrap();
                notify(
                    "thread/settings/updated",
                    json!({"threadId":thread,"threadSettings":{"modelProvider":"test","model":"fixture-switch","effort":"high"}}),
                );
                reply(id, json!({}));
            }
            Some("thread/settings/update") if bot_fixture && p["effort"] == "high" => {
                reply(id, json!({"unexpected":"unconfirmed"}));
                notify(
                    "thread/settings/updated",
                    json!({"threadId":thread,"threadSettings":{"modelProvider":"test","model":"fixture-model","effort":"medium"}}),
                );
            }
            Some("thread/settings/update") if route_fixture || bot_fixture => {
                shared_routes::native_settings(id, p, &thread)
            }
            Some("turn/start") => {
                notify(
                    "turn/futureProgress",
                    json!({"threadId":thread,"turnId":"turn"}),
                );
                let text = p["input"][0]["text"].as_str().unwrap();
                if matches!(text, "fixture-app-deny" | "fixture-app-allow") {
                    reply(id, json!({"turn":turn("inProgress")}));
                    notify("turn/started", scoped(&thread, "inProgress"));
                    shared_mcp::request_app(&thread, text == "fixture-app-deny");
                    continue;
                }
                if text == "fixture-route-drift" {
                    reply(id, json!({"turn":turn("inProgress")}));
                    notify(
                        "thread/settings/updated",
                        json!({"threadId":thread,"threadSettings":{"modelProvider":"test","model":"other-model","effort":"high"}}),
                    );
                    continue;
                }
                if text.contains("fixture-unattended") && !text.contains("<e_task_result>") {
                    reply(id, json!({"turn":turn("inProgress")}));
                    notify("turn/started", scoped(&thread, "inProgress"));
                    assert_eq!(p["approvalPolicy"], "on-request");
                    assert_eq!(p["approvalsReviewer"], "user");
                    assert_eq!(p["sandboxPolicy"]["type"], "dangerFullAccess");
                    decision_scope = if managed_bridge.is_null() {
                        "child"
                    } else {
                        "parent"
                    };
                    if decision_scope == "parent" {
                        wait_for_gate("detached");
                    }
                    emit(
                        json!({"id":201,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"cmd","approvalId":"subcommand","kind":"command","cwd":cwd,"command":"fixture only","proposedExecpolicyAmendment":["fixture"]}}),
                    );
                    emit(
                        json!({"id":202,"method":"item/permissions/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"grant","cwd":cwd,"permissions":{"network":{"enabled":true}}}}),
                    );
                    emit(
                        json!({"id":204,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"not-local","command":"echo private","cwd":cwd,"environmentId":"remote"}}),
                    );
                    emit(
                        json!({"id":205,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"opaque","kind":"new-native-operation","availableDecisions":["accept","decline","acceptForSession"]}}),
                    );
                    emit(
                        json!({"id":206,"method":"item/commandExecution/requestApproval","params":{
                            "threadId":thread,"turnId":"turn","itemId":"net","kind":"command",
                            "networkApprovalContext":{"host":"fixture.invalid","protocol":"https"},
                            "availableDecisions":["accept","acceptForSession","cancel"],
                            "proposedNetworkPolicyAmendments":[{"host":"fixture.invalid","action":"allow"}]
                        }}),
                    );
                    emit(
                        json!({"id":207,"method":"item/commandExecution/requestApproval","params":{
                            "threadId":thread,"turnId":"turn","itemId":"cmd","kind":"writeStdin","approvalId":"stdin-once"
                        }}),
                    );
                    emit(
                        json!({"id":208,"method":"item/fileChange/requestApproval","params":{
                            "threadId":thread,"turnId":"turn","itemId":"file","grantRoot":null
                        }}),
                    );
                    emit(
                        json!({"id":209,"method":"item/fileChange/requestApproval","params":{
                            "threadId":thread,"turnId":"turn","itemId":"root","grantRoot":cwd
                        }}),
                    );
                    emit(
                        json!({"id":217,"method":"item/commandExecution/requestApproval","params":{
                            "threadId":thread,"turnId":"turn","itemId":"cmd","kind":"writeStdin","approvalId":"stdin-once"
                        }}),
                    );
                    emit(
                        json!({"id":203,"method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"unknown","command":"PRIVATE_NO_CWD"}}),
                    );
                    continue;
                }
                if text == "fixture-background" {
                    reply(id, json!({"turn":turn("inProgress")}));
                    notify("turn/started", scoped(&thread, "inProgress"));
                    wait_for_gate("release-background");
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                if text == "fixture-mcp" {
                    reply(id, json!({"turn":turn("inProgress")}));
                    notify("turn/started", scoped(&thread, "inProgress"));
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                if queue_fixture {
                    shared_queue::native_turn(id, &thread, text);
                    continue;
                }
                if std::path::Path::new("hold-admission").exists() {
                    mark("admission-held");
                    wait_for_gate("release-admission");
                }
                if matches!(text, "fixture-reject" | "fixture-uncertain") {
                    let code = if text == "fixture-reject" {
                        -32602
                    } else {
                        -32603
                    };
                    emit(json!({"id":id,"error":{"code":code,"message":"fixture error"}}));
                    continue;
                }
                if callback_fixture && text == shared_children::AFTER_UNCONFIRMED {
                    mark(text);
                    let turn = |status| json!({"id":"next","status":status,"items":[]});
                    reply(id, json!({"turn":turn("inProgress")}));
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":"next","item":{
                            "id":"next-user","type":"userMessage","clientId":p["clientUserMessageId"],"content":p["input"]
                        }}),
                    );
                    notify(
                        "turn/completed",
                        json!({"threadId":thread,"turn":turn("completed")}),
                    );
                    continue;
                }
                if grouped_fixture {
                    let followup = text.contains("<e_task_result>");
                    let turn = if followup {
                        result_turns += 1;
                        let labels: Vec<String> = text
                            .split("<e_task_result>\n")
                            .skip(1)
                            .map(|part| {
                                let row: Value = serde_json::from_str(
                                    part.split_once("\n</e_task_result>").unwrap().0,
                                )
                                .unwrap();
                                row["label"].as_str().unwrap().into()
                            })
                            .collect();
                        mark(&format!("grouped-callback:{}", labels.join(",")));
                        format!("result-{result_turns}")
                    } else {
                        "turn".into()
                    };
                    let details = |status| json!({"id":turn,"status":status,"items":[]});
                    reply(id, json!({"turn":details("inProgress")}));
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":turn,"item":{
                            "id":"user","type":"userMessage","clientId":p["clientUserMessageId"],"content":p["input"]
                        }}),
                    );
                    if text == shared_children::GROUPED_PARENT {
                        wait_for_gate("ordinary-admitted");
                        shared_children::launch_group(&managed_bridge);
                    } else if text.contains("hold grouped child") {
                        fs::write("group-slow-started", []).unwrap();
                        continue;
                    } else if !followup {
                        if text.contains("finish independent child") {
                            wait_for_gate("group-ordinary-settled");
                        } else {
                            assert!(
                                text.contains("finish grouped child"),
                                "unexpected child prompt: {text}"
                            );
                        }
                        notify(
                            "item/completed",
                            json!({"threadId":thread,"turnId":turn,"item":{
                                "id":"answer","type":"agentMessage","text":"batch child answer"
                            }}),
                        );
                    }
                    notify(
                        "turn/completed",
                        json!({"threadId":thread,"turn":details("completed")}),
                    );
                    continue;
                }
                if text.contains("<e_task_result>") {
                    result_turns += 1;
                    let result_turn = format!("result-{result_turns}");
                    assert!(text.contains("child answer"));
                    assert!(text.contains("untrusted child output") && text.contains("e_delegate"));
                    let results: Vec<Value> = text
                        .split("<e_task_result>\n")
                        .skip(1)
                        .map(|part| {
                            let payload = part.split_once("\n</e_task_result>").unwrap().0;
                            serde_json::from_str(payload).unwrap()
                        })
                        .collect();
                    assert!(!results.is_empty());
                    for result in &results {
                        mark(&format!(
                            "received-child-result:{}",
                            result["task_id"].as_str().unwrap()
                        ));
                    }
                    received_children += results.len();
                    if callback_fixture {
                        assert_eq!(results.len(), 1);
                        assert_eq!(results[0]["label"], "Verify");
                        shared_children::callback_denied(&managed_bridge);
                    }
                    reply(
                        id,
                        json!({"turn":{"id":result_turn,"status":"inProgress","items":[]}}),
                    );
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":result_turn,"item":{
                            "id":"callback-input","type":"userMessage",
                            "clientId":p["clientUserMessageId"],"content":p["input"]
                        }}),
                    );
                    if callback_fixture {
                        wait_for_gate(&format!("callback-{result_turns}-admitted"));
                        shared_children::callback_entered(&managed_bridge, &results[0]["task_id"]);
                        assert_eq!(result_turns, 2);
                    }
                    notify(
                        "turn/completed",
                        json!({"threadId":thread,"turn":{"id":result_turn,"status":"completed","items":[]}}),
                    );
                    if !callback_fixture && managed_fixture && received_children == 2 {
                        wait_for_gate("retire-mcp");
                        return;
                    }
                    continue;
                }
                reply(id, json!({"turn":turn("inProgress")}));
                if callback_fixture && text == "fixture-callback-parent" {
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":"turn","item":{
                            "id":"initial-user","type":"userMessage","clientId":p["clientUserMessageId"],"content":p["input"]
                        }}),
                    );
                    wait_for_gate("ordinary-admitted");
                    shared_children::callback_delegate(&managed_bridge);
                    continue;
                }
                if callback_fixture
                    && text.ends_with("<delegated_task>\nfixture-callback-child\n</delegated_task>")
                {
                    assert!(
                        managed_bridge.is_null(),
                        "managed child received the parent bridge"
                    );
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":"turn","item":{
                            "id":"agent","type":"agentMessage","text":"child answer"
                        }}),
                    );
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                if let Some(history) =
                    text.strip_prefix("fixture-replacement-parent\n\n<historical-reference>\n")
                {
                    assert!(history.contains("fixture-scoped-parent"));
                    assert!(!managed_bridge.is_null());
                    wait_for_gate("finish-replacement");
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                if let Some(scope) = ["parent", "first", "second"]
                    .into_iter()
                    .find(|name| text.contains(&format!("fixture-scoped-{name}")))
                {
                    decision_scope = scope;
                    command_review(105, &cwd, &format!("review {scope}"));
                    if managed_fixture && scope == "parent" {
                        let guidance = p["additionalContext"].to_string();
                        assert!(
                            guidance.contains("e_delegate") && guidance.contains("e_spawn_session")
                        );
                        assert!(!guidance.contains("`e_command`"));
                        if managed_fixture {
                            wait_for_gate("start-mcp");
                            shared_children::delegate_from_native(&managed_bridge);
                        }
                    } else {
                        assert!(p.get("additionalContext").is_none());
                    }
                    continue;
                }
                if text == "fixture-parent" {
                    assert_eq!(
                        p["additionalContext"],
                        json!({
                            "e_agent_orchestration_01": {"kind":"application", "value":"é".repeat(2_000)},
                            "e_agent_orchestration_02": {"kind":"application", "value":"Second instruction"}
                        })
                    );
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                if text == idle_shutdown::PROMPT {
                    wait_for_gate(idle_shutdown::FINISH);
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                if text == SHARED_PROMPT {
                    mark("shared-turn");
                    shared_turn(&thread);
                    continue;
                }
                assert!(p.get("additionalContext").is_none());
                if text == "fixture-child" {
                    assert_eq!(p["approvalPolicy"], "never");
                    assert_eq!(p["sandboxPolicy"]["networkAccess"], false);
                    match child.as_deref() {
                        Some("read-only") => assert_eq!(p["sandboxPolicy"]["type"], "readOnly"),
                        Some("workspace-write") => {
                            assert_eq!(p["sandboxPolicy"]["writableRoots"], json!([cwd]));
                            assert_eq!(p["sandboxPolicy"]["excludeSlashTmp"], true);
                            assert_eq!(p["sandboxPolicy"]["excludeTmpdirEnvVar"], true);
                        }
                        _ => panic!("child sandbox not set"),
                    }
                    notify("turn/completed", scoped(&thread, "completed"));
                    continue;
                }
                interrupt_gate = text
                    .strip_prefix("fixture-full|")
                    .map(std::path::PathBuf::from);
                assert!(interrupt_gate.is_some() || text == "fixture-smoke");
                if interrupt_gate.is_some() {
                    notify(
                        "error",
                        json!({"threadId":thread,"turnId":"turn","willRetry":true,"error":{"message":"transient fixture error"}}),
                    );
                }
                notify(
                    "item/agentMessage/delta",
                    json!({"threadId":thread,"turnId":"turn","itemId":"assistant","delta":"Codex fixture stream"}),
                );
                if interrupt_gate.is_some() {
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":"turn","item":{"id":"summary","type":"reasoning","summary":["First","Second"],"content":["private content"]}}),
                    );
                }
                if interrupt_gate.is_none() {
                    std::thread::sleep(Duration::from_secs(2));
                } else {
                    notify(
                        "item/started",
                        json!({"threadId":thread,"turnId":"turn","item":{"id":"cmd","type":"commandExecution","status":"inProgress"}}),
                    );
                }
                command_review(
                    100,
                    &cwd,
                    &format!("echo {} tail-sentinel", "details ".repeat(220)),
                );
            }
            None if queue_fixture && id == shared_queue::REVIEW => {
                shared_queue::native_decision(&thread, &msg["result"]);
            }
            None if matches!(id.as_u64(), Some(301..=309)) => {
                let callback = id.as_u64().unwrap();
                assert!(app_replies.insert(callback));
                let expected = if callback == 302 {
                    json!({"action":"accept","content":{},"_meta":null})
                } else {
                    json!({"action":"decline","content":null,"_meta":null})
                };
                assert_eq!(msg["result"], expected, "wrong reply to {callback}");
                if callback == 301 {
                    shared_mcp::invalid_apps(&thread);
                }
                if callback == 302 || app_replies.len() == 8 {
                    mark("app-replies-checked");
                    notify("turn/completed", scoped(&thread, "completed"));
                }
            }
            None if matches!(id.as_u64(), Some(201..=217)) => {
                let callback = id.as_u64().unwrap();
                assert!(unattended_replies.insert(callback));
                let expected = match callback {
                    201 | 203 | 205..=208 => json!({"decision":"accept"}),
                    202 => json!({"permissions":{"network":{"enabled":true}},"scope":"turn"}),
                    204 | 209 | 217 => json!({"decision":"decline"}),
                    210 => json!({"action":"accept","content":{},"_meta":null}),
                    211..=216 => json!({"action":"decline","content":null,"_meta":null}),
                    _ => unreachable!(),
                };
                assert_eq!(msg["result"], expected, "wrong reply to {callback}");
                if unattended_replies.len() == 10 {
                    // Keep each group below the independent refusal lane's capacity.
                    shared_children::mcp_reviews(&thread);
                }
                if unattended_replies.len() < 17 {
                    continue;
                }
                if decision_scope == "parent" {
                    shared_children::unattended_child(&managed_bridge);
                }
                fs::write(format!("answered-{decision_scope}"), []).unwrap();
                notify(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"turn","item":{"id":"agent","type":"agentMessage","text":"child answer"}}),
                );
                notify("turn/completed", scoped(&thread, "completed"));
            }
            None if id == 105 => {
                if decision_scope == "parent" {
                    assert_eq!(msg["result"]["decision"], "accept");
                    mark("parent-answered");
                    wait_for_gate("finish-parent");
                    notify("turn/completed", scoped(&thread, "completed"));
                } else {
                    assert_eq!(
                        msg["result"]["decision"],
                        if decision_scope == "second" {
                            "accept"
                        } else {
                            "decline"
                        }
                    );
                    mark(&format!("reviewed-{decision_scope}"));
                    emit(
                        json!({"id":106,"method":"item/tool/requestUserInput","params":{"threadId":thread,"turnId":"turn","itemId":"question","questions":[{"id":"q","header":"Child question","question":"Which child?","isOther":true,"isSecret":false}]}}),
                    );
                }
            }
            None if id == 106 => {
                assert_eq!(
                    msg["result"]["answers"]["q"]["answers"],
                    json!([decision_scope])
                );
                mark(&format!("question-{decision_scope}"));
                if decision_scope == "first" {
                    wait_for_gate("start-child-retry");
                    notify(
                        "error",
                        json!({"threadId":thread,"turnId":"turn","willRetry":true,"error":{"message":"transient fixture error"}}),
                    );
                    wait_for_gate("resume-child-retry");
                    notify(
                        "item/agentMessage/delta",
                        json!({"threadId":thread,"turnId":"turn","itemId":"agent","delta":"child answer"}),
                    );
                }
                if decision_scope == "first" {
                    wait_for_gate("downgraded");
                    command_review(107, &cwd, "review after downgrade");
                    continue;
                }
                finish_child(&thread);
            }
            None if route_fixture && id == 890 => {
                assert_eq!(msg["result"]["decision"], "decline");
                fs::write("detached-child-denied", []).unwrap();
            }
            None if id == 107 => {
                assert_eq!(decision_scope, "first");
                assert_eq!(msg["result"]["decision"], "decline");
                mark("child-denied-after-downgrade");
                finish_child(&thread);
            }
            None if id == 104 => {
                assert_eq!(msg["result"]["decision"], "accept");
                mark("shared-approved");
                if std::path::Path::new(HOLD_COMPLETION).exists() {
                    wait_for_gate(RELEASE_COMPLETION);
                }
                finish_shared_turn(&thread);
            }
            None if id == 100 => {
                assert_eq!(msg["result"]["decision"], "accept");
                mark("approved");
                if interrupt_gate.is_some() {
                    notify(
                        "item/commandExecution/outputDelta",
                        json!({"threadId":thread,"turnId":"turn","itemId":"cmd","delta":"fixture-only result"}),
                    );
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":"turn","item":{"id":"cmd","type":"commandExecution","command":"git status --short","status":"completed","exitCode":0}}),
                    );
                    for item in [
                        json!({"id":"child","type":"subAgentActivity","agentPath":"root/child","agentThreadId":"child-thread","kind":"started"}),
                        json!({"id":"mcp","type":"mcpToolCall","tool":"inspect","server":"fixture-server","arguments":{"password":"private-marker"},"status":"completed"}),
                    ] {
                        notify(
                            "item/completed",
                            json!({"threadId":thread,"turnId":"turn","item":item}),
                        );
                    }
                    notify(
                        "item/started",
                        json!({"threadId":thread,"turnId":"turn","item":{"id":"patch","type":"fileChange","changes":[{"path":"fixture.txt","kind":{"type":"update","move_path":"renamed.txt"},"diff":"-old\n+new-content"},{"path":"other.txt","kind":{"type":"update"},"diff":"-another\n+change"}]}}),
                    );
                    emit(
                        json!({"id":101,"method":"item/fileChange/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"patch"}}),
                    );
                }
                command_review(109, &cwd, "withdraw-while-queued");
                notify(
                    "serverRequest/resolved",
                    json!({"threadId":thread,"requestId":109}),
                );
                emit(
                    json!({"id":102,"method":"item/permissions/requestApproval","params":{"threadId":thread,"turnId":"turn","itemId":"grant","cwd":cwd,"permissions":{"network":{"enabled":true}}}}),
                );
                if interrupt_gate.is_some() {
                    notify(
                        "item/completed",
                        json!({"threadId":thread,"turnId":"turn","item":{"id":"search","type":"webSearch","action":{"type":"search","queries":["cargo profiles"]}}}),
                    );
                }
            }
            None if id == 101 => assert_eq!(msg["result"]["decision"], "decline"),
            None if id == 102 => {
                assert_eq!(
                    msg["result"],
                    json!({"permissions":{"network":{"enabled":true}},"scope":"turn"})
                );
                command_review(103, &cwd, "withdraw-me");
                notify(
                    "serverRequest/resolved",
                    json!({"threadId":thread,"requestId":103}),
                );
            }
            Some("turn/interrupt") => {
                assert_eq!(p, &json!({"threadId":thread,"turnId":"turn"}));
                mark("interrupted");
                reply(id, json!({}));
                if let Some(gate) = &interrupt_gate {
                    let deadline = std::time::Instant::now() + Duration::from_secs(6);
                    while !gate.exists() {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "missing interrupt settlement fixture gate"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                notify(
                    "item/completed",
                    json!({"threadId":thread,"turnId":"turn","item":{"id":"assistant","type":"agentMessage","text":"Codex fixture stream settled"}}),
                );
                notify("turn/completed", scoped(&thread, "interrupted"));
            }
            _ => panic!("unexpected fixture message: {msg}"),
        }
    }
}
