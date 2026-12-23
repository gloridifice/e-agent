use std::{
    fs,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use e_adapter_codex::CodexFactory;
use e_runtime::{
    agent::*,
    mcp::{McpEvent, McpRequest},
    operation::*,
    shared_session::NativeControl,
    *,
};
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(8);
const THREAD: &str = "fixture-thread";
const MODEL: &str = "fixture-model";
const OTHER: &str = "fixture-other";
const BINDING: Binding = Binding {
    instance: 73,
    epoch: 2,
};
const EARLY: OperationId = OperationId(4);

#[tokio::main(flavor = "current_thread")]
async fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("app-server") => peer(),
        Some("installed") => installed().await,
        None => {
            for echo_first in [true, false] {
                steering(echo_first).await;
            }
            controls().await;
            early_stop_and_restricted().await;
            linked_stop().await;
            conflicting_route().await;
            retirement_without_replay("reverse-blocked").await;
            retirement_without_replay("peer-exit").await;
            legacy_reviews().await;
        }
        _ => panic!("unknown fixture mode"),
    }
}

struct Workspace(PathBuf);
impl Workspace {
    fn new(mode: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("codex-dispatch-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("case"), mode).unwrap();
        Self(root.canonicalize().unwrap())
    }
    fn flag(&self, name: &str) {
        fs::write(self.0.join(name), "1").unwrap();
    }
    fn writes(&self, method: &str) -> usize {
        fs::read_to_string(self.0.join("writes"))
            .unwrap()
            .lines()
            .filter(|line| *line == method)
            .count()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn launch(workspace: &Workspace) -> LaunchRequest {
    LaunchRequest {
        binding: BINDING,
        cwd: workspace.0.clone(),
        continuation: None,
        initial_route: None,
        policy: LaunchPolicy::NativeDefault,
        execution: ExecutionBoundary::Native,
        host_tools: vec![],
        host_mcp: None,
        system_guidance: vec![],
    }
}

fn fixture() -> CodexFactory {
    CodexFactory::new(std::env::current_exe().unwrap())
        .with_shared_steering()
        .with_approval_review()
}

fn agent(command: AgentRequest) -> RuntimeCommand {
    RuntimeCommand::Agent(command)
}
fn input(text: &str) -> RuntimeCommand {
    agent(AgentRequest::Input {
        prompt: PromptInput::text(text),
    })
}
fn steer(text: &str) -> RuntimeCommand {
    agent(AgentRequest::Steer {
        prompt: PromptInput::text(text),
    })
}
fn submit(handle: &RuntimeHandle, id: u64, command: RuntimeCommand, target: Target) {
    handle
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation: OperationId(id),
                command,
            },
            target,
            None,
            None,
        )
        .unwrap();
}

async fn event(handle: &mut RuntimeHandle) -> RuntimeEvent {
    tokio::time::timeout(WAIT, handle.recv())
        .await
        .expect("worker event timed out")
        .expect("worker disconnected")
}

async fn ready(handle: &mut RuntimeHandle) -> Capabilities {
    loop {
        match event(handle).await.kind {
            RuntimeEventKind::Ready(caps) => return caps,
            RuntimeEventKind::Error(error) => panic!("startup failed: {error}"),
            _ => {}
        }
    }
}

async fn batch(handle: &mut RuntimeHandle) -> Batch {
    match event(handle).await.kind {
        RuntimeEventKind::Operations(batch) => batch,
        other => panic!("expected a dispatch batch, received {other:?}"),
    }
}

async fn until(
    handle: &mut RuntimeHandle,
    mut predicate: impl FnMut(&Projection) -> bool,
) -> Batch {
    loop {
        let batch = batch(handle).await;
        if batch.facts.iter().any(&mut predicate) {
            return batch;
        }
    }
}

async fn path_exists(dir: &Workspace, flag: &str) {
    tokio::time::timeout(WAIT, async {
        while !dir.0.join(flag).exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("peer did not produce its synchronization flag");
}

async fn clean(mut handle: RuntimeHandle) {
    handle.request_shutdown();
    tokio::time::timeout(WAIT, handle.join())
        .await
        .unwrap()
        .unwrap();
}

fn has(
    projection: &Projection,
    id: u64,
    predicate: impl FnOnce(&RuntimeEventKind) -> bool,
) -> bool {
    projection.key.expect("operation projection").operation == OperationId(id)
        && projection.fact.as_evidence().is_some_and(predicate)
}

fn is_idle(kind: &RuntimeEventKind) -> bool {
    matches!(
        kind,
        RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)))
    )
}

async fn steering(echo_first: bool) {
    let mode = if echo_first {
        "echo-first"
    } else {
        "ack-first"
    };
    let dir = Workspace::new(mode);
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("initial message"), Target::BindingOnly);
    let got = until(&mut handle, |p| {
        has(p, 1, |kind| {
            matches!(
                kind,
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                ))
            )
        })
    })
    .await;
    let run = got.facts[0]
        .key
        .expect("operation projection")
        .run
        .expect("worker run key");
    submit(&handle, 2, steer("too early"), Target::Run(run));
    until(&mut handle, |p| {
        p.key.expect("operation projection").operation == OperationId(2)
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::NotReady(Condition::Steering),
                    observed_revision: 0
                })
            )
    })
    .await;
    assert_eq!(dir.writes("turn/steer"), 0);
    dir.flag("release-initial");
    until(&mut handle, |p| {
        p.key.expect("operation projection").run == Some(run)
            && matches!(
                p.fact,
                Fact::ReadinessChanged {
                    condition: Condition::Steering,
                    revision: 1,
                    ready: true
                }
            )
    })
    .await;
    submit(&handle, 3, steer("one steer"), Target::Run(run));
    path_exists(&dir, "one-receipt").await;
    submit(
        &handle,
        4,
        RuntimeCommand::CancelSteer {
            target: OperationId(3),
        },
        Target::Run(run),
    );
    until(&mut handle, |p| {
        assert!(
            !has(p, 3, |k| matches!(k, RuntimeEventKind::SteerConsumed(_))),
            "one native receipt is not consumption"
        );
        p.key.expect("operation projection").operation == EARLY
            && matches!(p.fact, Fact::Refused(Refusal::Unsupported))
    })
    .await;
    dir.flag("release-second");
    let mut seen = 0;
    loop {
        let batch = batch(&mut handle).await;
        for p in &batch.facts {
            if has(
                p,
                3,
                |k| matches!(k, RuntimeEventKind::SteerConsumed(TimelineRecord { fact: TimelineFact::UserMessage { text, .. }, .. }) if text == "one steer"),
            ) {
                seen += 1
            }
        }
        if batch.facts.iter().any(|p| has(p, 1, is_idle)) {
            break;
        }
    }
    assert_eq!(seen, 1);
    assert_eq!(dir.writes("turn/start"), 1);
    assert_eq!(dir.writes("turn/steer"), 1);
    assert_eq!(dir.writes("turn/interrupt"), 0);
    submit(&handle, 5, input("next ordinary"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 5, is_idle)).await;
    clean(handle).await;
    assert_eq!(dir.writes("turn/start"), 2);
}

async fn controls() {
    let dir = Workspace::new("controls");
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, agent(AgentRequest::Ping), Target::BindingOnly);
    until(&mut handle, |p| {
        has(p, 1, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Heartbeat))
            )
        })
    })
    .await;
    submit(
        &handle,
        2,
        agent(AgentRequest::ModelSet {
            provider: "fixture".into(),
            model: OTHER.into(),
            reasoning_effort: Some("high".into()),
        }),
        Target::BindingOnly,
    );
    path_exists(&dir, "settings-only").await;
    submit(
        &handle,
        3,
        input("must wait for owned settings reply"),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        assert!(
            !matches!(p.fact, Fact::RouteConfirmed(_)),
            "notification alone confirmed a route"
        );
        p.key.expect("operation projection").operation == OperationId(3)
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::RouteBusy,
                    ..
                })
            )
    })
    .await;
    assert_eq!(dir.writes("turn/start"), 0);
    dir.flag("release-settings");
    until(&mut handle, |p| p.key.expect("operation projection").operation == OperationId(2) && matches!(&p.fact, Fact::RouteConfirmed(route) if route.model == OTHER && route.reasoning_effort.as_deref() == Some("high"))).await;
    submit(
        &handle,
        4,
        agent(AgentRequest::ModelGet),
        Target::BindingOnly,
    );
    until(&mut handle, |p| has(p, 4, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models { current: Some(route), .. })) if route.model == OTHER))).await;

    submit(
        &handle,
        5,
        agent(AgentRequest::Mcp(McpRequest::Get {
            id: "inventory".into(),
        })),
        Target::BindingOnly,
    );
    until(&mut handle, |p| has(p, 5, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Snapshot { snapshot, .. })) if snapshot.servers[0].name == "fixture-mcp" && snapshot.servers[0].runtime_status.as_deref() == Some("unknown")))).await;
    until(&mut handle, |p| {
        has(p, 5, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished { error: None, .. }))
            )
        })
    })
    .await;
    submit(
        &handle,
        6,
        agent(AgentRequest::Mcp(McpRequest::Reload {
            id: "reload".into(),
        })),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        has(p, 6, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished { error: None, .. }))
            )
        })
    })
    .await;
    assert_eq!(dir.writes("config/mcpServer/reload"), 1);
    assert_eq!(dir.writes("mcpServerStatus/list"), 2);

    submit(
        &handle,
        7,
        agent(AgentRequest::ListSessions),
        Target::BindingOnly,
    );
    until(&mut handle, |p| has(p, 7, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::List { sessions, .. })) if sessions.len() == 1 && sessions[0].id == THREAD))).await;
    submit(
        &handle,
        8,
        RuntimeCommand::ExportHistory(HistoryExportRequest {
            max_turns: 2,
            max_items: 10,
            max_text_bytes: 4096,
        }),
        Target::BindingOnly,
    );
    until(&mut handle, |p| has(p, 8, |k| matches!(k, RuntimeEventKind::HistoryExport(export) if export.items.len() == 1 && matches!(&export.items[0].content, HistoryContent::Assistant(text) if text == "final text")))).await;
    assert_eq!(dir.writes("thread/read"), 2);
    assert_eq!(dir.writes("thread/turns/list"), 1);

    let (_, witness) = Revoker::issue(BINDING, OperationId(9), Scope::Control);
    handle
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation: OperationId(9),
                command: RuntimeCommand::NativeControl(NativeControl::Compact {
                    instructions: String::new(),
                }),
            },
            Target::BindingOnly,
            Some(witness),
            None,
        )
        .unwrap();
    path_exists(&dir, "compact-ack").await;
    until(&mut handle, |p| {
        assert!(!has(p, 9, |k| matches!(
            k,
            RuntimeEventKind::NativeCompaction(_) | RuntimeEventKind::NativeControlFinished
        )));
        p.key.expect("operation projection").operation == OperationId(9)
            && matches!(p.fact, Fact::ControlAccepted)
    })
    .await;
    dir.flag("release-compact");
    let done = until(&mut handle, |p| {
        has(p, 9, |k| {
            matches!(k, RuntimeEventKind::NativeControlFinished)
        })
    })
    .await;
    assert!(done.facts.iter().any(|p| has(p, 9, |k| matches!(
        k,
        RuntimeEventKind::NativeCompaction(NativeCompaction { reusable: None, .. })
    ))));
    assert_eq!(dir.writes("thread/compact/start"), 1);
    clean(handle).await;
}

async fn early_stop_and_restricted() {
    let dir = Workspace::new("restricted");
    let mut request = launch(&dir);
    request.policy = LaunchPolicy::Managed(LivePermissions::new(|| {
        panic!("the staged SDK must not call the legacy permission resolver")
    }));
    assert!(
        matches!(fixture().open_dispatch(request.clone()), Err(e) if e.kind == RuntimeErrorKind::Rejected)
    );
    assert!(!dir.0.join("writes").exists());
    request.execution = ExecutionBoundary::ReadOnly;
    let mut handle = fixture().open_dispatch(request).unwrap();
    let caps = ready(&mut handle).await;
    assert_eq!(caps.execution, ExecutionBoundary::ReadOnly);
    submit(
        &handle,
        1,
        agent(AgentRequest::Mcp(McpRequest::Get {
            id: "restricted".into(),
        })),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        p.key.expect("operation projection").operation == OperationId(1)
            && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
    })
    .await;
    assert_eq!(
        dir.writes("mcpServerStatus/list"),
        1,
        "only the restricted launch inventory check is allowed"
    );
    submit(&handle, 2, input("early stop"), Target::BindingOnly);
    path_exists(&dir, "awaiting-id").await;
    let reserved = until(&mut handle, |p| {
        p.key.expect("operation projection").operation == OperationId(2)
            && matches!(p.fact, Fact::Reserved)
    })
    .await;
    let run = reserved.facts[0]
        .key
        .expect("operation projection")
        .run
        .expect("worker run key");
    submit(&handle, 6, steer("restricted steer"), Target::Run(run));
    until(&mut handle, |p| {
        p.key.expect("operation projection").operation == OperationId(6)
            && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
    })
    .await;
    handle
        .command_sender()
        .try_interrupt(OperationId(3), Target::Prompt(OperationId(2)))
        .unwrap();
    assert_eq!(dir.writes("turn/interrupt"), 0);
    dir.flag("release-id");
    path_exists(&dir, "interrupt-ack").await;
    submit(
        &handle,
        4,
        input("must not run before completion"),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        assert!(
            !has(p, 2, is_idle),
            "interrupt acknowledgment is not turn settlement"
        );
        p.key.expect("operation projection").operation == OperationId(4)
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Stopping,
                    ..
                })
            )
    })
    .await;
    dir.flag("release-interrupt");
    until(&mut handle, |p| has(p, 2, is_idle)).await;
    submit(&handle, 5, input("next ordinary"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 5, is_idle)).await;
    clean(handle).await;
    assert_eq!(dir.writes("turn/interrupt"), 1);
    assert_eq!(dir.writes("turn/start"), 2);
    assert_eq!(dir.writes("turn/steer"), 0);
}

async fn linked_stop() {
    let dir = Workspace::new("linked-stop");
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("initial message"), Target::BindingOnly);
    let ready = until(&mut handle, |p| {
        matches!(
            p.fact,
            Fact::ReadinessChanged {
                condition: Condition::Steering,
                ready: true,
                ..
            }
        )
    })
    .await;
    let run = ready
        .facts
        .last()
        .unwrap()
        .key
        .expect("operation projection")
        .run
        .unwrap();
    submit(&handle, 2, steer("may have been written"), Target::Run(run));
    path_exists(&dir, "steer-written").await;
    handle
        .command_sender()
        .try_interrupt(OperationId(3), Target::Run(run))
        .unwrap();
    path_exists(&dir, "one-receipt").await;
    submit(
        &handle,
        4,
        input("must wait for both replies"),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        assert!(!has(p, 1, is_idle));
        assert!(!has(p, 2, |k| matches!(
            k,
            RuntimeEventKind::SteerUnresolved | RuntimeEventKind::SteerConsumed(_)
        )));
        p.key.expect("operation projection").operation == OperationId(4)
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Stopping,
                    ..
                })
            )
    })
    .await;
    dir.flag("release-second");
    let settlement = until(&mut handle, |p| has(p, 1, is_idle)).await;
    let idle = settlement
        .facts
        .iter()
        .position(|p| has(p, 1, is_idle))
        .unwrap();
    assert!(settlement.facts[idle + 1..]
        .iter()
        .any(|p| has(p, 2, |k| matches!(k, RuntimeEventKind::SteerUnresolved))));
    submit(&handle, 5, input("next ordinary"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 5, is_idle)).await;
    clean(handle).await;
    assert_eq!(dir.writes("turn/start"), 2);
    assert_eq!(dir.writes("turn/steer"), 1);
    assert_eq!(dir.writes("turn/interrupt"), 1);
}

async fn conflicting_route() {
    let dir = Workspace::new("conflict");
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(
        &handle,
        1,
        agent(AgentRequest::ModelSet {
            provider: "fixture".into(),
            model: OTHER.into(),
            reasoning_effort: Some("high".into()),
        }),
        Target::BindingOnly,
    );
    let error = tokio::time::timeout(WAIT, handle.join())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind, RuntimeErrorKind::Uncertain);
    assert_eq!(dir.writes("thread/settings/update"), 1);
    assert_eq!(dir.writes("turn/start"), 0);
}

async fn retirement_without_replay(mode: &str) {
    let dir = Workspace::new(mode);
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("reverse"), Target::BindingOnly);
    assert_eq!(
        tokio::time::timeout(WAIT, handle.join())
            .await
            .unwrap()
            .unwrap_err()
            .kind,
        RuntimeErrorKind::Uncertain
    );
    assert_eq!(dir.writes("reverse reply"), 0);
    assert_eq!(dir.writes("turn/start"), 1);
}

async fn legacy_reviews() {
    let dir = Workspace::new("legacy-reviews");
    let level = Arc::new(Mutex::new(PermissionLevel::Full));
    let live = level.clone();
    let mut request = launch(&dir);
    request.policy = LaunchPolicy::Managed(LivePermissions::new(move || *live.lock().unwrap()));
    let mut handle = fixture().open(request).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("reviews"), Target::BindingOnly);
    let mut count = 0;
    loop {
        match event(&mut handle).await.kind {
            RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                review: Some(review),
                ..
            })) => {
                count += 1;
                match count {
                    1 | 2 | 4 => {
                        assert_eq!(review.automation, Some(ToolOperation::CurrentRequestOnly))
                    }
                    3 => assert_eq!(review.automation, Some(ToolOperation::Grant)),
                    5 => assert!(matches!(
                        review.automation,
                        Some(ToolOperation::Command { .. })
                    )),
                    _ => panic!("unexpected review"),
                }
                if count == 4 {
                    *level.lock().unwrap() = PermissionLevel::Manual;
                }
                if count == 5 {
                    *level.lock().unwrap() = PermissionLevel::Full;
                }
                // The service chooses one-time approvals; assert actual bytes in the peer.
                submit(
                    &handle,
                    (count + 1) as u64,
                    agent(AgentRequest::DecideApproval {
                        key: review.key,
                        decision: ApprovalDecision::Approve,
                    }),
                    Target::BindingOnly,
                );
            }
            kind if is_idle(&kind) => break,
            RuntimeEventKind::Error(error) => panic!("legacy review worker failed: {error}"),
            _ => {}
        }
    }
    assert_eq!(count, 5);
    clean(handle).await;
    assert_eq!(dir.writes("reverse reply"), 9);
}

async fn installed() {
    let exe = CodexFactory::locate_executable().expect("installed Codex executable");
    for execution in [ExecutionBoundary::Native, ExecutionBoundary::ReadOnly] {
        let dir = Workspace::new("installed");
        let mut request = launch(&dir);
        request.execution = execution;
        let mut handle = CodexFactory::new(exe.clone())
            .with_shared_steering()
            .open_dispatch(request)
            .unwrap();
        assert_eq!(ready(&mut handle).await.execution, execution);
        submit(
            &handle,
            1,
            agent(AgentRequest::ModelGet),
            Target::BindingOnly,
        );
        until(&mut handle, |p| {
            has(p, 1, |kind| {
                matches!(
                    kind,
                    RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                        current: Some(_),
                        ..
                    }))
                )
            })
        })
        .await;
        clean(handle).await;
        println!("Installed Codex ({execution:?}): startup, live model snapshot, and verified cleanup; no inference");
    }
}

fn send(value: Value) {
    println!("{value}");
    io::stdout().flush().unwrap();
}
fn reply(id: &Value, result: Value) {
    send(json!({"id":id,"result":result}));
}
fn notify(method: &str, params: Value) {
    send(json!({"method":method,"params":params}));
}
fn turn(id: &str, status: &str, items: Vec<Value>) -> Value {
    json!({"id":id,"status":status,"items":items})
}
fn turn_notice(method: &str, id: &str, status: &str, items: Vec<Value>) {
    notify(
        method,
        json!({"threadId":THREAD,"turn":turn(id,status,items)}),
    );
}
fn user(id: &str, client: &Value, text: &Value) -> Value {
    json!({"id":id,"type":"userMessage","clientId":client,"content":[{"type":"text","text":text}]})
}
fn echo(thread: &str, turn: &str, item: Value) {
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":turn,"item":item}),
    );
}
fn wait(flag: &str) {
    let start = std::time::Instant::now();
    while !std::path::Path::new(flag).exists() {
        assert!(start.elapsed() < WAIT, "test did not release {flag}");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn log(method: &str) {
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("writes")
            .unwrap(),
        "{method}"
    )
    .unwrap();
}

fn peer() {
    let mode = fs::read_to_string("case").unwrap();
    let restricted = mode == "restricted";
    let cwd = std::env::current_dir().unwrap();
    let thread = json!({"id":THREAD,"cwd":cwd,"preview":"fixture","status":{"type":"idle"},"createdAt":1,"environments":[{"environmentId":"local","cwd":cwd}]});
    let models: Vec<_> = [MODEL, OTHER].into_iter().map(|model| json!({"model":model,"displayName":model,"description":"","hidden":false,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{"reasoningEffort":"high","description":""}]})).collect();
    let mut review_id = 0;
    let mut steer_id = None;
    let mut turns = 0;
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let p = &msg["params"];
        let method = msg["method"].as_str().unwrap_or("reverse reply");
        log(method);
        match method {
            "initialize" => reply(id, json!({"userAgent":"codex-test-fixture"})),
            "initialized" => (),
            "config/read" => reply(id, json!({"config": {}, "origins": {}})),
            "configRequirements/read" => reply(id, json!({"requirements":null})),
            "thread/start" => {
                if restricted {
                    assert_eq!(p["sandbox"], "read-only");
                    assert_eq!(p["approvalPolicy"], "never");
                    assert_eq!(p["ephemeral"], true);
                }
                reply(
                    id,
                    json!({"thread":thread,"cwd":cwd,"model":MODEL,"modelProvider":"fixture","reasoningEffort":"high",
                    "approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":if restricted {"readOnly"} else {"dangerFullAccess"}}}),
                );
            }
            "model/list" => reply(id, json!({"data":models})),
            "thread/read" => reply(id, json!({"thread":thread})),
            "thread/list" => reply(id, json!({"data":[thread]})),
            "thread/turns/list" => reply(
                id,
                json!({"data":[turn("old","completed",vec![json!({"id":"a","type":"agentMessage","text":"final text"})])]}),
            ),
            "config/mcpServer/reload" => reply(id, json!({})),
            "mcpServerStatus/list" => reply(
                id,
                if restricted {
                    json!({"data":[]})
                } else {
                    json!({"data":[{"name":"fixture-mcp","tools":{},"authStatus":"unsupported"}]})
                },
            ),
            "thread/settings/update" => {
                let model = if mode == "conflict" { MODEL } else { OTHER };
                notify(
                    "thread/settings/updated",
                    json!({"threadId":THREAD,"threadSettings":{"model":model,"modelProvider":"fixture","effort":"high"}}),
                );
                if mode != "conflict" {
                    fs::write("settings-only", "1").unwrap();
                    wait("release-settings");
                    reply(id, json!({}));
                }
            }
            "thread/compact/start" => {
                reply(id, json!({}));
                fs::write("compact-ack", "1").unwrap();
                wait("release-compact");
                turn_notice("turn/started", "compact", "inProgress", vec![]);
                turn_notice(
                    "turn/completed",
                    "compact",
                    "completed",
                    vec![json!({"id":"compaction","type":"contextCompaction"})],
                );
            }
            "turn/start" => {
                turns += 1;
                let native = format!("turn-{turns}");
                if restricted {
                    assert_eq!(p["approvalPolicy"], "never");
                    assert_eq!(
                        p["sandboxPolicy"],
                        json!({"type":"readOnly","networkAccess":false})
                    );
                    if turns == 1 {
                        fs::write("awaiting-id", "1").unwrap();
                        wait("release-id");
                        turn_notice("turn/started", &native, "inProgress", vec![]);
                        reply(id, json!({"turn":turn(&native,"inProgress",vec![])}));
                        continue;
                    }
                }
                if mode == "peer-exit" {
                    return;
                }
                reply(id, json!({"turn":turn(&native,"inProgress",vec![])}));
                if mode == "reverse-blocked" {
                    send(json!({"id":777,"method":"account/chatgptAuthTokens/refresh"}));
                } else if mode == "legacy-reviews" {
                    review_id = 1;
                    review(review_id, &cwd);
                } else {
                    if turns == 1 && matches!(mode.as_str(), "echo-first" | "ack-first") {
                        wait("release-initial");
                    }
                    echo(
                        THREAD,
                        &native,
                        user("initial", &p["clientUserMessageId"], &p["input"][0]["text"]),
                    );
                    if turns != 1 || restricted {
                        turn_notice("turn/completed", &native, "completed", vec![]);
                    }
                }
            }
            "turn/steer" => {
                assert_eq!(p["threadId"], THREAD);
                assert_eq!(p["expectedTurnId"], "turn-1");
                if mode == "linked-stop" {
                    steer_id = Some(id.clone());
                    fs::write("steer-written", "1").unwrap();
                    continue;
                }
                let item = user("steer", &p["clientUserMessageId"], &p["input"][0]["text"]);
                echo("foreign-thread", "turn-1", item.clone());
                echo(THREAD, "old-turn", item.clone());
                if mode == "echo-first" {
                    echo(THREAD, "turn-1", item.clone());
                } else {
                    reply(id, json!({"turnId":"turn-1"}));
                }
                fs::write("one-receipt", "1").unwrap();
                wait("release-second");
                if mode == "echo-first" {
                    reply(id, json!({"turnId":"turn-1"}));
                }
                echo(THREAD, "turn-1", item.clone());
                reply(id, json!({"turnId":"turn-1"}));
                turn_notice("turn/completed", "turn-1", "completed", vec![item]);
            }
            "turn/interrupt" => {
                assert_eq!(p["threadId"], THREAD);
                assert_eq!(p["turnId"], "turn-1");
                if mode == "linked-stop" {
                    turn_notice("turn/completed", "turn-1", "interrupted", vec![]);
                    reply(
                        &steer_id.take().expect("steer was written first"),
                        json!({"turnId":"turn-1"}),
                    );
                    fs::write("one-receipt", "1").unwrap();
                    wait("release-second");
                    reply(id, json!({}));
                    continue;
                }
                reply(id, json!({}));
                fs::write("interrupt-ack", "1").unwrap();
                wait("release-interrupt");
                turn_notice("turn/completed", "turn-1", "interrupted", vec![]);
            }
            "reverse reply" if mode == "legacy-reviews" => {
                assert_eq!(id, &json!(review_id));
                match review_id {
                    1 | 2 | 5 => assert_eq!(msg["result"], json!({"decision":"accept"})),
                    3 => assert_eq!(
                        msg["result"],
                        json!({"scope":"turn","permissions":{"network":{"enabled":true}}})
                    ),
                    4 | 6 | 7 | 9 => assert_eq!(msg["result"], json!({"decision":"decline"})),
                    8 => assert_eq!(msg["error"]["code"], -32601),
                    _ => unreachable!(),
                }
                notify(
                    "serverRequest/resolved",
                    json!({"threadId":THREAD,"requestId":review_id}),
                );
                review_id += 1;
                if review_id == 10 {
                    turn_notice("turn/completed", "turn-1", "completed", vec![]);
                } else {
                    review(review_id, &cwd);
                }
            }
            other => panic!("unowned peer request {other}"),
        }
    }
}

fn review(id: u32, cwd: &std::path::Path) {
    let mut p = json!({"threadId":THREAD,"turnId":"turn-1","itemId":format!("tool-{id}")});
    let mut method = "item/commandExecution/requestApproval";
    match id {
        1 | 4 | 6 | 7 | 9 => {
            p["kind"] = json!("opaque-one-time-operation");
            p["availableDecisions"] = json!(if id == 6 {
                vec!["acceptForSession", "decline"]
            } else if id == 7 {
                vec!["accept", "accept"]
            } else {
                vec!["accept", "decline"]
            });
            if id == 9 {
                p["environmentId"] = json!("external");
            }
        }
        2 => method = "item/fileChange/requestApproval",
        3 => {
            method = "item/permissions/requestApproval";
            p["cwd"] = json!(cwd);
            p["environmentId"] = json!("local");
            p["permissions"]["network"]["enabled"] = json!(true);
        }
        5 => {
            p["cwd"] = json!(std::env::temp_dir());
            p["command"] = json!("unlisted-tool --arbitrary-option");
        }
        8 => method = "account/chatgptAuthTokens/refresh",
        _ => unreachable!(),
    }
    send(json!({"id":id,"method":method,"params":p}));
}
