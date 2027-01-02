#[path = "support/dispatch.rs"]
mod direct;
use direct::Probe;
use std::{
    io::{self, BufRead, Write},
    time::Duration,
};

use e_runtime::{
    agent::{
        AgentStatus, CatalogEvent, InteractionEvent, SessionEvent, TimelineEvent, TimelineFact,
    },
    *,
};
use e_server::composition::antigravity::AntigravityFactory;
use serde_json::{json, Value};

#[path = "antigravity_native/dispatch.rs"]
mod dispatch;
#[path = "antigravity_native/managed.rs"]
mod managed;
#[path = "antigravity_native/parent_continuation.rs"]
mod parent_continuation;
#[path = "support/parity_codex.rs"]
mod parity_codex;
#[path = "antigravity_native/routes.rs"]
mod routes;
#[path = "antigravity_native/shared.rs"]
mod shared;

const MCP_URL: &str = "http://127.0.0.1:12345/mcp";
const GUIDANCE: &str = "Fixture orchestration guidance";

const BINDING: Binding = Binding {
    instance: 7,
    epoch: 2,
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("app-server") {
        parity_codex::run();
    } else if std::env::args().nth(1).as_deref() == Some("acp") {
        server();
    } else if std::env::args().nth(1).as_deref() == Some("models") {
        // A detached TUI probes the catalog before the ACP session starts.
        println!("fixture-model\tFixture model");
    } else if std::env::args().nth(1).as_deref() == Some("shared") {
        check_shared().await;
    } else if std::env::args().nth(1).as_deref() == Some("mixed-model-routes") {
        check_mixed_model_routes().await;
    } else if std::env::args().nth(1).as_deref() == Some("follow-up-questions") {
        check_follow_up_questions().await;
    } else if std::env::args().nth(1).as_deref() == Some("streamed-text") {
        let case = std::env::args().nth(2).unwrap().parse::<usize>().unwrap();
        check_streamed_text(shared::STREAM_CASES[case]).await;
    } else if std::env::args().nth(1).as_deref() == Some("continuation") {
        continuation_and_absence().await;
    } else if std::env::args().nth(1).as_deref() == Some("parent-continuation") {
        parent_continuation::check().await;
    } else if std::env::args().nth(1).as_deref() == Some("dispatch") {
        dispatch::check().await;
    } else if std::env::args().nth(1).as_deref() == Some("standalone-full") {
        standalone_full().await;
    } else if std::env::args().nth(1).as_deref() == Some("partial-route") {
        partial_route().await;
    } else if std::env::args().nth(1).as_deref() == Some("managed") {
        managed::check().await;
    } else if std::env::args().nth(1).as_deref() == Some("managed-live") {
        managed::check_live().await;
    } else if let Some(flag) = std::env::args().nth(1) {
        panic!("unknown Antigravity scenario: {flag}");
    } else {
        lifecycle().await;
        dispatch::check().await;
        standalone_full().await;
        partial_route().await;
        disconnect_after_admission().await;
        continuation_and_absence().await;
        parent_guidance().await;
        check_shared().await;
        parent_continuation::check().await;
        check_follow_up_questions().await;
        let [stop, deadline, tool] = shared::STREAM_CASES;
        tokio::join!(
            check_streamed_text(stop),
            check_streamed_text(deadline),
            check_streamed_text(tool)
        );
        managed::check().await;
    }
}

async fn check_shared() {
    tokio::time::timeout(Duration::from_secs(25), shared::sharing())
        .await
        .expect("shared Antigravity scenario timed out");
    tokio::time::timeout(Duration::from_secs(25), shared::daemon_follow_up())
        .await
        .expect("Antigravity daemon follow-up timed out");
    check_mixed_model_routes().await;
}

async fn check_mixed_model_routes() {
    tokio::time::timeout(Duration::from_secs(25), routes::mixed_models())
        .await
        .expect("Antigravity mixed model routes timed out");
}

async fn check_follow_up_questions() {
    tokio::time::timeout(Duration::from_secs(25), shared::follow_up_questions())
        .await
        .expect("Antigravity follow-up question scenario timed out");
}

async fn check_streamed_text(case: &str) {
    tokio::time::timeout(Duration::from_secs(35), shared::streamed_text(case))
        .await
        .unwrap_or_else(|_| panic!("Antigravity scenario timed out: {case}"));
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

fn factory() -> AntigravityFactory {
    AntigravityFactory::with_executable(std::env::current_exe().unwrap())
        .unwrap()
        .with_permission_review()
}

async fn until(
    runtime: &mut Probe,
    mut accepts: impl FnMut(&RuntimeEvent) -> bool,
) -> RuntimeEvent {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let event = runtime.recv().await.expect("fixture worker closed");
            assert_eq!(event.binding, BINDING);
            if accepts(&event) {
                return event;
            }
            assert!(
                !matches!(event.kind, RuntimeEventKind::Error(_)),
                "unexpected error: {event:?}"
            );
        }
    })
    .await
    .expect("fixture event timeout")
}

async fn send(runtime: &Probe, op: u64, request: AgentRequest) {
    runtime.submit(OperationId(op), RuntimeCommand::Agent(request));
}

async fn input(runtime: &Probe, op: u64, text: &str) {
    send(
        runtime,
        op,
        AgentRequest::Input {
            prompt: PromptInput::text(text),
        },
    )
    .await;
}

async fn decision(runtime: &Probe, op: u64, key: ApprovalKey, decision: ApprovalDecision) {
    send(runtime, op, AgentRequest::DecideApproval { key, decision }).await;
}

async fn approval(runtime: &mut Probe, detail: &str) -> ApprovalKey {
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
    assert_eq!(review.action, ApprovalAction::Command);
    assert_eq!(review.scope, ApprovalScope::Once);
    assert!(
        review
            .fields
            .iter()
            .any(|field| field.value.contains(detail)),
        "incomplete review: {review:?}"
    );
    review.key
}

async fn withdrawn(runtime: &mut Probe, expected: &ApprovalKey) {
    until(runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })) if key == expected)).await;
}

async fn settlement(runtime: &mut Probe, op: u64, confirmed: bool) {
    until(runtime, |e| e.operation == Some(OperationId(op)) && matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement { confirmed: actual, .. })) if *actual == confirmed)).await;
}

async fn lifecycle() {
    let mut runtime = Probe::new(factory().open_dispatch(launch()).unwrap());
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(s))) if s.protocol_version == Some(1) && s.mode.as_deref() == Some("fixture-mode"))).await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models { current: Some(model), .. })) if model.model == "fixture-model")).await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Ready(c) if matches!(c.approvals, Support::Available { .. }) && !matches!(c.history_export, Support::Available { .. }))).await;
    input(&runtime, 1, "fixture-full").await;
    until(&mut runtime, |e| e.operation == Some(OperationId(1)) && matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(&r.fact, TimelineFact::AssistantChunk { text, .. } if text == "ACP fixture stream"))).await;
    for (id, summary) in [
        ("shell", ""),
        ("files", "src/a.rs (+1)"),
        ("mcp", "mcp_fixture_inspect"),
        ("search", "cargo profiles"),
        ("shell", "git status --short"),
    ] {
        let event = until(&mut runtime, |event| {
            matches!(&event.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                if matches!(&record.fact, TimelineFact::ToolCall(_)))
        }).await;
        let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) =
            event.kind
        else {
            unreachable!()
        };
        let TimelineFact::ToolCall(call) = record.fact else {
            unreachable!()
        };
        assert_eq!(call.id, id);
        assert_eq!(call.summary, summary);
        if summary.is_empty() {
            assert_eq!(call.label, "command");
            assert_eq!(
                call.metadata.as_ref().unwrap().shell.as_deref(),
                Some("unknown")
            );
            assert!(call.preview.is_none());
        } else if id == "mcp" {
            assert!(matches!(call.preview.unwrap().primary,
                e_runtime::tool_data::ToolPreviewPrimary::Named { tool, server: None }
                    if tool == "mcp_fixture_inspect"));
        }
    }
    until(&mut runtime, |event| {
        matches!(&event.kind, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(&record.fact, TimelineFact::ToolResult { activity_id, output, .. }
                if activity_id == "shell" && output == "fixture status"))
    }).await;
    until(&mut runtime, |e| match &e.kind {
        RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error {
            code,
            message,
        })) => {
            assert_eq!(code, "native-review-declined");
            assert!(!message.contains("private-marker"));
            true
        }
        RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. })) => {
            panic!("offered an incomplete file review")
        }
        _ => false,
    })
    .await;
    until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { review: Some(r), .. })) if r.action == ApprovalAction::FileChange && r.fields.iter().any(|f| f.value.contains("end-of-file")))).await;
    let allow = approval(&mut runtime, "tail-sentinel").await;
    decision(&runtime, 2, allow.clone(), ApprovalDecision::Approve).await;
    withdrawn(&mut runtime, &allow).await;
    let deny = approval(&mut runtime, "deny-me").await;
    decision(&runtime, 3, deny.clone(), ApprovalDecision::Deny).await;
    withdrawn(&mut runtime, &deny).await;
    let retired = approval(&mut runtime, "withdraw-me").await;
    withdrawn(&mut runtime, &retired).await;
    decision(&runtime, 4, retired, ApprovalDecision::Approve).await;
    until(&mut runtime, |e| e.operation == Some(OperationId(4)) && matches!(&e.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Rejected)).await;
    let pending = approval(&mut runtime, "cancel-me").await;
    send(&runtime, 5, AgentRequest::Interrupt).await;
    withdrawn(&mut runtime, &pending).await;
    settlement(&mut runtime, 1, true).await;
    for (op, answered) in [(8, false), (9, true)] {
        input(
            &runtime,
            op,
            if answered {
                "fixture-answered"
            } else {
                "fixture-no-answer"
            },
        )
        .await;
        let mut notices = Vec::new();
        loop {
            let event = until(&mut runtime, |e| e.operation == Some(OperationId(op))).await;
            match event.kind {
                RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error {
                    code,
                    message,
                })) => {
                    assert_eq!(code, "native-review-declined");
                    assert!(!message.contains("private-marker"));
                    notices.push(message);
                }
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement { confirmed, .. },
                )) => {
                    assert!(confirmed);
                    break;
                }
                RuntimeEventKind::Error(error) => panic!("refusal changed settlement: {error:?}"),
                _ => {}
            }
        }
        assert!(notices[0].contains("conflicting evidence"));
        assert_eq!(
            notices
                .iter()
                .any(|message| message.contains("without a final reply")),
            !answered
        );
    }
    input(&runtime, 6, "fixture-background").await;
    settlement(&mut runtime, 6, false).await;
    input(&runtime, 7, "must-not-be-sent").await;
    runtime
        .expect_hold(7, operation::HoldReason::Recovery)
        .await;
    runtime.shutdown().await.unwrap();
}

async fn standalone_full() {
    let mut launch = launch();
    launch.policy = LaunchPolicy::FullAccess;
    let mut runtime = Probe::new(
        AntigravityFactory::with_executable(std::env::current_exe().unwrap())
            .unwrap()
            .open_dispatch(launch)
            .unwrap(),
    );
    until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::Ready(_))
    })
    .await;
    input(&runtime, 1, "fixture-standalone-full").await;
    until(&mut runtime, |e| match &e.kind {
        RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { .. })) => {
            panic!("a verified one-time tool request waited for a reviewer in Full access")
        }
        RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
            confirmed: true,
            ..
        })) => true,
        _ => false,
    })
    .await;
    runtime.shutdown().await.unwrap();
}

async fn partial_route() {
    let root = tempfile::tempdir().unwrap();
    let mut launch = launch();
    launch.cwd = root.path().join("partial-route-acp");
    std::fs::create_dir(&launch.cwd).unwrap();
    let mut runtime = Probe::new(factory().open_dispatch(launch).unwrap());
    until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::Ready(_))
    })
    .await;
    send(
        &runtime,
        1,
        AgentRequest::ModelSet {
            provider: "antigravity".into(),
            model: "second".into(),
            reasoning_effort: Some("high".into()),
        },
    )
    .await;
    let error = until(&mut runtime, |e| {
        e.operation == Some(OperationId(1)) && matches!(e.kind, RuntimeEventKind::Error(_))
    })
    .await;
    assert!(
        matches!(&error.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Uncertain),
        "partial native change was reported as a definitive refusal: {error:?}"
    );
    assert!(
        runtime.join().await.is_err(),
        "an unconfirmed partial route remained usable"
    );
}

async fn disconnect_after_admission() {
    let mut runtime = Probe::new(factory().open_dispatch(launch()).unwrap());
    until(&mut runtime, |event| {
        matches!(event.kind, RuntimeEventKind::Ready(_))
    })
    .await;
    input(&runtime, 1, "fixture-disconnect").await;
    until(&mut runtime, |event| {
        event.operation == Some(OperationId(1))
            && matches!(
                event.kind,
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                ))
            )
    })
    .await;
    let mut answers = Vec::new();
    until(&mut runtime, |event| match &event.kind {
        RuntimeEventKind::Error(error) => {
            assert_eq!(error.kind, RuntimeErrorKind::Uncertain);
            assert_eq!(event.operation, None, "transport loss retires the binding");
            true
        }
        RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
            ..
        })) => panic!("stdout EOF cannot supply a native settlement"),
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
            assert!(!matches!(record.fact, TimelineFact::RunFinished));
            if let TimelineFact::AssistantMessage { text, .. } = &record.fact {
                assert_eq!(event.operation, Some(OperationId(1)));
                answers.push(text.clone());
            }
            false
        }
        _ => false,
    })
    .await;
    assert_eq!(answers, ["partial response"]);
    assert_eq!(
        runtime.join().await.unwrap_err().kind,
        RuntimeErrorKind::Uncertain
    );
}

async fn continuation_and_absence() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("continuation-acp");
    std::fs::create_dir(&cwd).unwrap();
    #[cfg(target_os = "macos")]
    let cwd = cwd.canonicalize().unwrap();
    let wire = cwd.join("wire");
    for source in ["saved", "wrong-workspace"] {
        let mut request = launch();
        request.cwd = cwd.clone();
        request.continuation = Some(NativeContinuation {
            backend: BackendId::Antigravity,
            resume_ref: source.into(),
            source_id: source.into(),
        });
        let mut runtime = Probe::new(factory().open_dispatch(request).unwrap());
        if source == "saved" {
            until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(s))) if s.id == source && s.status == AgentStatus::Waiting)).await;
            let snapshot = until(&mut runtime, |e| {
                matches!(
                    e.kind,
                    RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot { .. }))
                )
            })
            .await;
            let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
                records,
                truncated: true,
            })) = snapshot.kind
            else {
                panic!("the incomplete replay must be marked truncated");
            };
            assert!(matches!(records.as_slice(), [question, reply]
                if matches!(&question.fact, TimelineFact::UserMessage { text, .. } if text == "old fixture input")
                && matches!(&reply.fact, TimelineFact::AssistantMessage { text, .. } if text == "old fixture output")));
            until(&mut runtime, |e| {
                matches!(e.kind, RuntimeEventKind::Ready(_))
            })
            .await;
            send(&runtime, 1, AgentRequest::ListSessions).await;
            until(&mut runtime, |e| match &e.kind {
                RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::List { .. })) => {
                    assert_eq!(e.operation, Some(OperationId(1)));
                    true
                }
                RuntimeEventKind::CapturedTool { .. }
                | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(_)))
                | RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    ..
                })) => panic!("late replay became live evidence: {e:?}"),
                _ => false,
            })
            .await;
            input(&runtime, 2, "must not reach loaded session").await;
            runtime
                .expect_hold(2, operation::HoldReason::Recovery)
                .await;
            runtime.shutdown().await.unwrap();
            assert_eq!(
                std::fs::read_to_string(&wire).unwrap(),
                "initialize\nsession/list\nsession/load\nsession/list\nsession/list\nreplay review refused\n"
            );
        } else {
            until(&mut runtime, |e| matches!(&e.kind, RuntimeEventKind::Error(error) if error.kind == RuntimeErrorKind::Rejected)).await;
            assert!(runtime.shutdown().await.is_err());
            assert_eq!(
                std::fs::read_to_string(&wire).unwrap(),
                "initialize\nsession/list\n"
            );
        }
        std::fs::remove_file(&wire).unwrap();
    }
    let missing = std::env::current_exe().unwrap().with_file_name(format!(
        "agy-wave2-missing-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    assert!(!missing.exists());
    let mut runtime = Probe::new(
        AntigravityFactory::with_executable(missing)
            .unwrap()
            .open_dispatch(launch())
            .unwrap(),
    );
    until(
        &mut runtime,
        |e| matches!(&e.kind, RuntimeEventKind::Error(error) if error.message.contains("agy")),
    )
    .await;
    assert!(runtime.shutdown().await.is_err());
}

async fn parent_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    // Match the physical cwd reported by the ACP fixture under Darwin's /var alias.
    #[cfg(target_os = "macos")]
    let base = base.canonicalize().unwrap();
    for scenario in ["append", "fallback", "http-disabled"] {
        let mut request = launch();
        request.cwd = base.join(scenario);
        std::fs::create_dir_all(&request.cwd).unwrap();
        request.host_mcp = Some(HostMcpServer {
            name: "fixture-mcp".into(),
            url: MCP_URL.into(),
            bearer_token: "fixture-token".into(),
        });
        request.system_guidance = vec![GUIDANCE.into()];
        let mut runtime = Probe::new(factory().open_dispatch(request).unwrap());
        until(&mut runtime, |e| {
            matches!(e.kind, RuntimeEventKind::Ready(_))
        })
        .await;
        for (op, prompt) in [
            (1, "/fixture-help"),
            (2, "first ordinary input"),
            (3, "second ordinary input"),
        ] {
            input(&runtime, op, prompt).await;
            settlement(&mut runtime, op, true).await;
        }
        runtime.shutdown().await.unwrap();
    }
    temp.close().unwrap();
}

fn emit(value: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}
fn reply(id: &Value, result: Value) {
    emit(json!({"jsonrpc":"2.0","id":id,"result":result}));
}
fn notify(method: &str, params: Value) {
    emit(json!({"jsonrpc":"2.0","method":method,"params":params}));
}
fn update(update: Value) {
    notify(
        "session/update",
        json!({"sessionId":"fixture-session","update":update}),
    );
}
fn permission(id: &str, cwd: &str, command: &str) {
    emit(
        json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":"fixture-session","toolCall":{"toolCallId":id,"title":"Fixture command; never executed","kind":"execute","rawInput":{"CommandLine":command,"Cwd":cwd}},"options":[{"optionId":"one","kind":"allow_once","name":"Run once"},{"optionId":"deny","kind":"reject_once","name":"Deny once"},{"optionId":"persist","kind":"allow_always","name":"Always"}]}}),
    );
}
fn mark(label: &str) {
    if let Some(path) = std::env::var_os("EAGENT_WAVE2_SMOKE_LOG") {
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(log, "{label}").unwrap();
    }
}

fn server() {
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), ["acp"]);
    mark("spawned");
    let cwd = std::env::current_dir()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let scenario = std::path::Path::new(&cwd)
        .file_name()
        .and_then(|name| name.to_str());
    if scenario == Some("dispatch-acp") {
        return dispatch::peer(&cwd);
    }
    if scenario == Some("shared-acp") {
        return shared::fixture(&cwd);
    }
    if scenario == Some(parent_continuation::WORKSPACE) {
        return parent_continuation::peer(&cwd);
    }
    if scenario == Some(routes::WORKSPACE) {
        return routes::fixture();
    }
    if scenario == Some("managed-acp") {
        return managed::fixture(&cwd);
    }
    let parent = matches!(scenario, Some("append" | "fallback" | "http-disabled"));
    let mut continuation_wire =
        (scenario == Some("continuation-acp")).then(|| std::fs::File::create("wire").unwrap());
    let mut parent_prompts = 0;
    let mut prompt_id = Value::Null;
    let mut negotiated = false;
    let mut full = false;
    let mut cancel = false;
    let mut workspace_checks = 0;
    let mut lines = io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(msg["jsonrpc"], "2.0");
        if let Some(wire) = &mut continuation_wire {
            writeln!(
                wire,
                "{}",
                msg["method"]
                    .as_str()
                    .expect("unexpected reply during replay")
            )
            .unwrap();
        }
        let p = &msg["params"];
        let id = &msg["id"];
        match msg["method"].as_str() {
            Some("initialize") => {
                notify("extension/ready", json!({}));
                assert_eq!(p["protocolVersion"], 1);
                assert_eq!(p["clientCapabilities"]["terminal"], false);
                negotiated = true;
                let mut capabilities =
                    json!({"loadSession":true,"sessionCapabilities":{"list":{}}});
                if scenario == Some("append") {
                    capabilities["_meta"] = json!({"antigravity":{"systemPrompt":{"append":true}}});
                } else if scenario == Some("http-disabled") {
                    capabilities["mcpCapabilities"] = json!({"http":false});
                }
                reply(
                    id,
                    json!({"protocolVersion":1,"agentCapabilities":capabilities}),
                );
            }
            Some("session/new" | "session/load") => {
                assert!(negotiated);
                assert_eq!(p["cwd"], cwd);
                if parent && scenario != Some("http-disabled") {
                    assert_eq!(
                        p["mcpServers"],
                        json!([{"type":"http","name":"fixture-mcp","url":MCP_URL,
                        "headers":[{"name":"Authorization","value":"Bearer fixture-token"}]}])
                    );
                } else {
                    assert_eq!(p["mcpServers"], json!([]));
                }
                if scenario == Some("append") {
                    assert_eq!(
                        p["_meta"]["antigravity"]["systemPrompt"]["append"],
                        GUIDANCE
                    );
                } else {
                    assert!(p.get("_meta").is_none());
                }
                let session = p["sessionId"].as_str().unwrap_or("fixture-session");
                if msg["method"] == "session/load" {
                    assert_eq!(workspace_checks, 1);
                    assert_eq!(session, "saved");
                    for (owner, kind, text) in [
                        (session, "user_message_chunk", "old fixture input"),
                        (
                            "another-session",
                            "agent_message_chunk",
                            "foreign fixture output",
                        ),
                        (session, "agent_message_chunk", "old fixture output"),
                    ] {
                        notify(
                            "session/update",
                            json!({"sessionId":owner,"update":{
                                "sessionUpdate":kind,"content":{"type":"text","text":text}
                            }}),
                        );
                    }
                }
                if scenario == Some("partial-route-acp") {
                    let choice = |value| json!({"value":value,"name":value});
                    reply(
                        id,
                        json!({"sessionId":session,"cwd":cwd,"configOptions":[
                            {"id":"m","category":"model","type":"select","currentValue":"first","options":[choice("first"),choice("second")]},
                            {"id":"e","category":"thought_level","type":"select","currentValue":"low","options":[choice("low"),choice("high")]}
                        ]}),
                    );
                } else {
                    reply(
                        id,
                        json!({"sessionId":session,"cwd":cwd,"modes":{"currentModeId":"fixture-mode","availableModes":[{"id":"fixture-mode","name":"Fixture Mode"}]},"models":{"currentModelId":"fixture-model","availableModels":[{"modelId":"fixture-model","name":"Fixture model"}]}}),
                    );
                }
            }
            Some("session/set_config_option") if scenario == Some("partial-route-acp") => {
                assert_eq!(
                    p,
                    &json!({"sessionId":"fixture-session","configId":"m","value":"second"})
                );
                reply(
                    id,
                    json!({"configOptions":[{"id":"m","category":"model","type":"select","currentValue":"second","options":[{"value":"second","name":"second"}]}]}),
                );
            }
            Some("session/list") => {
                workspace_checks += 1;
                if scenario == Some("continuation-acp") && workspace_checks == 3 {
                    notify(
                        "session/update",
                        json!({"sessionId":"saved","update":{
                            "sessionUpdate":"tool_call","toolCallId":"replayed-daemon","kind":"execute",
                            "name":"run_command","status":"in_progress","rawInput":{"IsDaemon":true}
                        }}),
                    );
                    emit(
                        json!({"jsonrpc":"2.0","id":"replay-review","method":"session/request_permission",
                            "params":{"sessionId":"saved","toolCall":{"toolCallId":"replayed-daemon",
                            "kind":"execute","rawInput":{"CommandLine":"echo fixture","Cwd":cwd}},
                            "options":[{"optionId":"one","kind":"allow_once","name":"Run once"}]}
                        }),
                    );
                    let answer: Value =
                        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                    assert_eq!(answer["id"], "replay-review");
                    assert_eq!(answer["result"]["outcome"]["outcome"], "cancelled");
                    writeln!(continuation_wire.as_mut().unwrap(), "replay review refused").unwrap();
                }
                reply(
                    id,
                    json!({"sessions":[{"sessionId":"saved","cwd":cwd},{"sessionId":"wrong-workspace","cwd":format!("{cwd}/wrong")}]}),
                );
            }
            Some("session/prompt") => {
                assert_eq!(p["sessionId"], "fixture-session");
                update(json!({"sessionUpdate":"future_progress"}));
                prompt_id = id.clone();
                let input = p["prompt"][0]["text"].as_str().unwrap();
                if parent {
                    let expected = match parent_prompts {
                        0 => "/fixture-help".into(),
                        1 if scenario != Some("append") => format!("<e_agent_instructions>\n{GUIDANCE}\n</e_agent_instructions>\n\n<user_request>\nfirst ordinary input\n</user_request>"),
                        1 => "first ordinary input".into(),
                        2 => "second ordinary input".into(),
                        _ => panic!("unexpected parent prompt"),
                    };
                    assert_eq!(input, expected);
                    parent_prompts += 1;
                    reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                }
                if input == "fixture-standalone-full" {
                    emit(
                        json!({"jsonrpc":"2.0","id":"opaque-once","method":"session/request_permission","params":{"sessionId":"fixture-session","toolCall":{"toolCallId":"opaque","kind":"future_tool_kind","title":"Native opaque tool","rawInput":{"target":"somewhere else"}},"options":[{"optionId":"one","kind":"allow_once","name":"Allow once"},{"optionId":"persist","kind":"allow_always","name":"Always"}]}}),
                    );
                    continue;
                }
                if input == "fixture-disconnect" {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial response"}}),
                    );
                    return;
                }
                if matches!(input, "fixture-answered" | "fixture-no-answer") {
                    emit(
                        json!({"jsonrpc":"2.0","id":input,"method":"session/request_permission","params":{"sessionId":"fixture-session","toolCall":{"toolCallId":input,"title":"Run command","kind":"execute","rawInput":{"CommandLine":"private-marker","command":"different"}},"options":[{"optionId":"one","kind":"allow_once","name":"Run once"}]}}),
                    );
                    continue;
                }
                if input == "fixture-background" {
                    update(
                        json!({"sessionUpdate":"tool_call","toolCallId":"background","title":"Run schedule","kind":"other","status":"in_progress"}),
                    );
                    reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                }
                full = input == "fixture-full";
                assert!(full || input == "fixture-smoke");
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP fixture stream"}}),
                );
                if !full {
                    std::thread::sleep(Duration::from_secs(2));
                } else {
                    for tool in [
                        json!({"sessionUpdate":"tool_call","toolCallId":"shell","kind":"execute","title":"Running shell","status":"in_progress"}),
                        json!({"sessionUpdate":"tool_call","toolCallId":"files","kind":"edit","title":"Edit files","locations":[{"path":"src/a.rs"}],"content":[{"type":"diff","path":"src/b.rs","oldText":"old","newText":"new"}],"status":"completed"}),
                        json!({"sessionUpdate":"tool_call","toolCallId":"mcp","kind":"other","name":"mcp_fixture_inspect","_meta":{"is_mcp_tool_call":true},"title":"Inspect","rawInput":{"token":"private-marker"},"status":"in_progress"}),
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"mcp","kind":"execute","status":"completed","rawInput":{"command":"echo fixture"}}),
                        json!({"sessionUpdate":"tool_call","toolCallId":"search","kind":"search","title":"Search","rawInput":{"query":"cargo profiles"},"status":"completed"}),
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"shell","rawInput":{"CommandLine":"git status --short"}}),
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"shell","status":"completed","content":[{"type":"content","content":{"type":"text","text":"fixture status"}}]}),
                    ] {
                        update(tool);
                    }
                }
                if full {
                    let body = format!("{}end-of-file", "a".repeat(34_000));
                    for (id, input, content) in [
                        (
                            "missing-target",
                            json!({"Overwrite":true,"private-marker":1}),
                            json!([]),
                        ),
                        (
                            "conflicting-target",
                            json!({"Path":"C:/a.html","Content":body}),
                            json!([{"type":"diff","path":"/C:/different.html","newText":body}]),
                        ),
                        (
                            "full-file",
                            json!({"Path":if cfg!(windows) { r"C:\src\a.html" } else { "a.html" },"Content":body}),
                            json!([{"type":"diff","path":if cfg!(windows) { "/C:/src/a.html" } else { "a.html" },"newText":body}]),
                        ),
                    ] {
                        emit(
                            json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":"fixture-session","toolCall":{"toolCallId":id,"title":"Write file","kind":"edit","rawInput":input,"content":content},"options":[{"optionId":"a","kind":"allow_once","name":"Write once"}]}}),
                        );
                    }
                    update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"full-file","status":"cancelled"}),
                    );
                }
                permission(
                    "perm-1",
                    &cwd,
                    &format!("echo {} tail-sentinel", "details ".repeat(220)),
                );
            }
            None if id == "opaque-once" => {
                assert_eq!(
                    msg["result"]["outcome"],
                    json!({"outcome":"selected","optionId":"one"})
                );
                reply(&prompt_id, json!({"stopReason":"end_turn"}));
            }
            None if id == "missing-target" || id == "conflicting-target" || id == "full-file" => {
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled");
            }
            None if id == "fixture-no-answer" || id == "fixture-answered" => {
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled");
                if id == "fixture-answered" {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Alternative answer"}}),
                    );
                }
                reply(&prompt_id, json!({"stopReason":"end_turn"}));
            }
            None if id == "perm-1" => {
                assert_eq!(msg["result"]["outcome"]["optionId"], "one");
                mark("approved");
                if full {
                    permission("perm-2", &cwd, "deny-me");
                }
            }
            None if id == "perm-2" => {
                assert_eq!(msg["result"]["outcome"]["optionId"], "deny");
                permission("perm-3", &cwd, "withdraw-me");
                notify("$/cancelRequest", json!({"id":"perm-3"}));
            }
            None if id == "perm-3" => {
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled");
                permission("perm-4", &cwd, "cancel-me");
            }
            None if id == "perm-4" => {
                assert!(cancel);
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled");
                reply(&prompt_id, json!({"stopReason":"cancelled"}));
            }
            Some("session/cancel") => {
                assert!(id.is_null());
                assert_eq!(p["sessionId"], "fixture-session");
                mark("interrupted");
                cancel = true;
                if !full {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" settled"}}),
                    );
                    reply(&prompt_id, json!({"stopReason":"cancelled"}));
                }
            }
            _ => panic!("unexpected ACP fixture message: {msg}"),
        }
    }
}
