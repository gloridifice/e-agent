use std::{
    fs,
    io::{self, BufRead, Write},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use e_adapter_codex::{CodexFactory, CodexPermissions};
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
const STEER_CONFLICTS: &[&str] = &[
    "conflicting-echo",
    "conflicting-summary",
    "conflicting-reply",
    "conflicting-timeout",
];

#[tokio::main(flavor = "current_thread")]
async fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("app-server") => peer(),
        Some("installed") => installed().await,
        Some("loopback") => loopback().await,
        Some("stop-reviews") => reverse_during_stop().await,
        Some("reverse-stalled") => reverse_pressure(true).await,
        Some("reverse-drained") => reverse_pressure(false).await,
        Some("early-ends") => early_ends().await,
        Some("continuation-proof") => continuation_proof().await,
        None => {
            for echo_first in [true, false] {
                steering(echo_first).await;
            }
            controls().await;
            early_stop_and_restricted().await;
            linked_stop().await;
            for mode in STEER_CONFLICTS {
                conflicting_steering(mode).await;
            }
            conflicting_route().await;
            retirement_without_replay("peer-exit").await;
            managed_policy_guards().await;
            managed_reviews(false).await;
            managed_reviews(true).await;
            reverse_during_stop().await;
            reverse_pressure(true).await;
            reverse_pressure(false).await;
            early_ends().await;
            continuation_proof().await;
            definitive_rejections().await;
            retry_clock().await;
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
        .unwrap_or_else(|_| {
            panic!(
                "worker event timed out: {:?}",
                handle.dispatch_diagnostics().get()
            )
        })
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
    .unwrap_or_else(|_| panic!("peer did not produce {flag}"));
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
    projection
        .key
        .is_some_and(|k| k.operation == OperationId(id))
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
        20,
        agent(AgentRequest::ModelGet),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        assert!(!matches!(p.fact, Fact::RouteConfirmed(_)));
        assert!(!matches!(p.fact, Fact::Refused(_)), "{:?}", p.fact);
        has(p, 20, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                    current: Some(route), ..
                })) if route.model == MODEL
            )
        })
    })
    .await;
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
    submit(&handle, 7, agent(AgentRequest::Ping), Target::BindingOnly);
    until(&mut handle, |p| {
        assert!(!has(p, 2, is_idle));
        assert!(!matches!(p.fact, Fact::Refused(_)), "{:?}", p.fact);
        has(p, 7, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Heartbeat))
            )
        })
    })
    .await;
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
    path_exists(&dir, "restricted-declined").await;
    until(&mut handle, |p| has(p, 2, is_idle)).await;
    submit(&handle, 5, input("next ordinary"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 5, is_idle)).await;
    clean(handle).await;
    assert_eq!(dir.writes("turn/interrupt"), 1);
    assert_eq!(dir.writes("turn/start"), 2);
    assert_eq!(dir.writes("turn/steer"), 0);
}

async fn active_steer(dir: &Workspace) -> (RuntimeHandle, RunKey) {
    let mut handle = fixture().open_dispatch(launch(dir)).unwrap();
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
    (handle, run)
}

async fn conflicting_steering(mode: &str) {
    let dir = Workspace::new(mode);
    let (mut handle, run) = active_steer(&dir).await;
    let (key, review) = next_review(&mut handle).await;
    assert_eq!(key.owner.run, Some(run));
    submit(&handle, 3, steer("must wait"), Target::Run(run));
    until(&mut handle, |p| {
        p.key.is_some_and(|key| key.operation == OperationId(3))
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Busy,
                    ..
                })
            )
    })
    .await;
    let expired = mode == "conflicting-timeout";
    if expired {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(65)).await;
        tokio::time::resume();
        until(&mut handle, |p| {
            p.key.is_some_and(|key| key.operation == OperationId(2))
                && matches!(p.fact, Fact::Refused(Refusal::Uncertain(_)))
        })
        .await;
    }
    scoped(
        &handle,
        4,
        key,
        review_command(review.key, ApprovalDecision::Approve),
        false,
    );
    let end = until(&mut handle, |p| {
        assert!(!has(p, 2, |k| matches!(
            k,
            RuntimeEventKind::SteerConsumed(_)
        )));
        has(p, 1, is_idle)
    })
    .await;
    assert_eq!(dir.writes("initialize"), 1);
    assert_eq!(dir.writes("turn/steer"), 1);
    assert_eq!(dir.writes("reverse reply"), 1);
    if expired {
        let error = tokio::time::timeout(WAIT, handle.shutdown())
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind, RuntimeErrorKind::Uncertain);
        return;
    }
    assert!(end
        .facts
        .iter()
        .any(|p| has(p, 2, |k| matches!(k, RuntimeEventKind::SteerUnresolved))));
    submit(&handle, 5, input("next ordinary"), Target::BindingOnly);
    let mut qualified = false;
    until(&mut handle, |p| {
        qualified |= matches!(
            p.fact,
            Fact::ReadinessChanged {
                condition: Condition::Steering,
                ready: true,
                ..
            }
        );
        has(p, 5, is_idle)
    })
    .await;
    assert_eq!(qualified, mode != "conflicting-echo");
    clean(handle).await;
    assert_eq!(dir.writes("turn/start"), 2);
}

async fn linked_stop() {
    let dir = Workspace::new("linked-stop");
    let (mut handle, run) = active_steer(&dir).await;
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
    until(&mut handle, |p| {
        p.key.is_some_and(|k| k.operation == OperationId(1))
            && matches!(p.fact, Fact::Refused(Refusal::Uncertain(_)))
    })
    .await;
    submit(&handle, 2, input("must-not-send"), Target::BindingOnly);
    until(&mut handle, |p| {
        p.key.is_some_and(|k| k.operation == OperationId(2))
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Recovery,
                    ..
                })
            )
    })
    .await;
    submit(
        &handle,
        3,
        agent(AgentRequest::ModelGet),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        has(p, 3, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                    current: None,
                    ..
                }))
            )
        })
    })
    .await;
    let error = tokio::time::timeout(WAIT, handle.shutdown())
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

async fn loopback() {
    let home = PathBuf::from(std::env::var_os("CODEX_HOME").expect("isolated loopback CODEX_HOME"));
    let route = std::env::var("E_CODEX_LOOPBACK").expect("loopback endpoint required");
    assert!(route
        .strip_prefix("http://127.0.0.1:")
        .and_then(|v| v.parse::<u16>().ok())
        .is_some());
    let config = fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(config.contains(&format!("base_url = \"{route}/v1\"")));
    let exe = CodexFactory::locate_executable().expect("installed Codex executable");
    let dir = Workspace::new("installed-loopback");
    let mut request = launch(&dir);
    request.initial_route = Some(ModelSelection {
        provider: "offline".into(),
        model: "gpt-5.5".into(),
        reasoning_effort: None,
    });
    let mut handle = CodexFactory::new(exe)
        .with_shared_steering()
        .with_approval_review()
        .open_dispatch_managed(request, CodexPermissions::new(PermissionLevel::Manual))
        .unwrap();
    ready(&mut handle).await;
    for (id, prompt) in [
        (1, "Staged loopback input one"),
        (2, "Staged loopback input two"),
    ] {
        submit(&handle, id, input(prompt), Target::BindingOnly);
        let mut admitted = false;
        let mut answer = false;
        until(&mut handle, |p| {
            admitted |= has(p, id, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission { expects_run: true, .. }))));
            answer |= has(p, id, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(&record.fact, timeline::TimelineFact::AssistantMessage { text, .. } if text.contains(&format!("staged-loopback-answer-{id}")))));
            has(p, id, is_idle)
        }).await;
        assert!(admitted && answer);
    }
    let (_, witness) = Revoker::issue(BINDING, OperationId(3), Scope::Control);
    handle
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation: OperationId(3),
                command: RuntimeCommand::NativeControl(NativeControl::Compact {
                    instructions: String::new(),
                }),
            },
            Target::BindingOnly,
            Some(witness),
            None,
        )
        .unwrap();
    let mut compacted = false;
    until(&mut handle, |p| {
        compacted |= has(p, 3, |k| matches!(k, RuntimeEventKind::NativeCompaction(_)));
        has(p, 3, |k| {
            matches!(k, RuntimeEventKind::NativeControlFinished)
        })
    })
    .await;
    assert!(
        compacted,
        "compact settlement must carry the completed native item"
    );
    clean(handle).await;
    let child = CodexFactory::new(CodexFactory::locate_executable().unwrap()).for_delegated_child();
    for name in ["missing", "invalid"] {
        let mut worker = child
            .clone()
            .with_profile(e_adapter_codex::CodexProfile::named(name.into()).unwrap())
            .open_dispatch(launch(&dir))
            .unwrap();
        assert!(
            matches!(event(&mut worker).await.kind, RuntimeEventKind::Error(error)
            if error.kind == RuntimeErrorKind::Rejected && error.message.contains("profile")
                && !error.message.contains("private-marker"))
        );
        assert!(worker.shutdown().await.is_err());
    }
    let factory = child.with_profile(e_adapter_codex::CodexProfile::named("work".into()).unwrap());
    let mut continuation = None;
    for prompt in ["Profile start", "Profile resume"] {
        let mut request = launch(&dir);
        request.continuation = continuation.clone();
        let mut worker = factory
            .open_dispatch_managed(request, CodexPermissions::new(PermissionLevel::Manual))
            .unwrap();
        loop {
            match event(&mut worker).await.kind {
                RuntimeEventKind::Continuation(next) => {
                    if let Some(previous) = &continuation {
                        assert_eq!(previous.resume_ref, next.resume_ref);
                    }
                    continuation = Some(next);
                }
                RuntimeEventKind::Ready(_) => break,
                RuntimeEventKind::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert!(continuation.is_some());
        submit(&worker, 1, input(prompt), Target::BindingOnly);
        until(&mut worker, |p| has(p, 1, is_idle)).await;
        clean(worker).await;
    }
    println!("Installed Codex managed dispatch: turns, compaction and profile start/resume over loopback");
}

fn review_command(key: ApprovalKey, decision: ApprovalDecision) -> RuntimeCommand {
    agent(AgentRequest::DecideApproval { key, decision })
}

fn reviewed(batch: &Batch) -> (&Projection, &ApprovalReview) {
    batch
        .facts
        .iter()
        .find_map(|p| match p.fact.as_evidence() {
            Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                InteractionEvent::Approval {
                    review: Some(review),
                    ..
                },
            ))) => Some((p, review)),
            _ => None,
        })
        .expect("visible approval")
}

async fn next_review(handle: &mut RuntimeHandle) -> (DecisionKey, ApprovalReview) {
    let batch = until(handle, |p| match p.fact.as_evidence() {
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
            ..
        }))) => true,
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error {
            message,
            ..
        }))) => panic!("expected an approval: {message}"),
        _ => false,
    })
    .await;
    let (p, review) = reviewed(&batch);
    (
        DecisionKey {
            owner: p.key.unwrap(),
            kind: DecisionKind::Tool,
            request: review.key.request_id.clone(),
        },
        review.clone(),
    )
}

fn scoped(handle: &RuntimeHandle, id: u64, key: DecisionKey, cmd: RuntimeCommand, revoked: bool) {
    let (revoker, witness) = Revoker::issue(BINDING, OperationId(id), Scope::Decision(key.clone()));
    handle
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation: OperationId(id),
                command: cmd,
            },
            Target::Run(key.owner.run.unwrap()),
            Some(witness),
            None,
        )
        .unwrap();
    if revoked {
        revoker.revoke();
    }
}

async fn refused(handle: &mut RuntimeHandle, id: u64) {
    until(handle, |p| {
        p.key.is_some_and(|k| k.operation == OperationId(id))
            && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
    })
    .await;
}

async fn written(handle: &mut RuntimeHandle, id: u64) {
    until(handle, |p| {
        p.key.is_some_and(|k| k.operation == OperationId(id))
            && matches!(p.fact, Fact::ReplyWritten)
    })
    .await;
}

fn resume(dir: &Workspace) -> LaunchRequest {
    let mut request = launch(dir);
    request.continuation = Some(NativeContinuation {
        backend: BackendId::Codex,
        source_id: THREAD.into(),
        resume_ref: THREAD.into(),
    });
    request
}

async fn managed_policy_guards() {
    use PermissionLevel::*;
    for mode in ["wrong-approval", "wrong-reviewer"] {
        let dir = Workspace::new(mode);
        let request = if mode == "wrong-approval" {
            resume(&dir)
        } else {
            launch(&dir)
        };
        let mut handle = fixture()
            .open_dispatch_managed(request, CodexPermissions::new(Full))
            .unwrap();
        assert!(
            matches!(event(&mut handle).await.kind, RuntimeEventKind::Error(e)
            if e.kind == RuntimeErrorKind::Rejected && e.message.contains("did not confirm"))
        );
        assert!(handle.shutdown().await.is_err());
        assert_eq!(dir.writes("turn/start"), 0);
        assert_eq!(dir.writes("thread/start") + dir.writes("thread/resume"), 1);
    }
    let dir = Workspace::new("pinned-never");
    let levels = CodexPermissions::new(Manual);
    let mut handle = fixture()
        .open_dispatch_managed(launch(&dir), levels.clone())
        .unwrap();
    assert!(!matches!(
        ready(&mut handle).await.approvals,
        Support::Available { .. }
    ));
    levels.set(Full);
    submit(&handle, 1, input("cannot escalate"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 1, is_idle)).await;
    assert_eq!(dir.writes("reverse reply"), 1);
    clean(handle).await;
}

async fn managed_reviews(child: bool) {
    let dir = Workspace::new(if child {
        "child-reviews"
    } else {
        "parent-reviews"
    });
    let levels = CodexPermissions::new(if child {
        PermissionLevel::Manual
    } else {
        PermissionLevel::Full
    });
    let factory = if child {
        CodexFactory::new(std::env::current_exe().unwrap())
            .with_approval_review()
            .for_delegated_child()
    } else {
        fixture()
    };
    let mut handle = factory
        .open_dispatch_managed(
            if child { launch(&dir) } else { resume(&dir) },
            levels.clone(),
        )
        .unwrap();
    assert_eq!(ready(&mut handle).await.full_access, !child);
    levels.set(PermissionLevel::Full);
    submit(&handle, 1, input("reviews"), Target::BindingOnly);
    for (index, expected) in [
        ToolOperation::CurrentRequestOnly,
        ToolOperation::CurrentRequestOnly,
        ToolOperation::Grant,
        ToolOperation::CurrentRequestOnly,
    ]
    .into_iter()
    .enumerate()
    {
        let (key, review) = next_review(&mut handle).await;
        assert_eq!(review.automation, Some(expected));
        let approve = review_command(review.key.clone(), ApprovalDecision::Approve);
        let id = 10 + index as u64;
        if index == 0 {
            scoped(&handle, 20, key.clone(), approve.clone(), true);
            refused(&mut handle, 20).await;
            let mut wrong = review.key.clone();
            wrong.binding.epoch += 1;
            scoped(
                &handle,
                21,
                key.clone(),
                review_command(wrong, ApprovalDecision::Approve),
                false,
            );
            refused(&mut handle, 21).await;
            assert_eq!(dir.writes("reverse reply"), 0);
        }
        if index == 3 {
            levels.set(PermissionLevel::Manual);
            scoped(&handle, 22, key.clone(), approve, false);
            refused(&mut handle, 22).await;
            assert_eq!(dir.writes("reverse reply"), 3);
            scoped(
                &handle,
                id,
                key,
                review_command(review.key, ApprovalDecision::Deny),
                false,
            );
        } else {
            scoped(&handle, id, key, approve, false);
        }
        // Do not wait past the next review if the native peer resolves before flush.
        // The next_review loop intentionally ignores unrelated receipt batches.
    }
    let (key, review) = next_review(&mut handle).await;
    assert!(matches!(
        review.automation,
        Some(ToolOperation::Command { .. })
    ));
    levels.set(PermissionLevel::Full);
    scoped(
        &handle,
        14,
        key,
        review_command(review.key, ApprovalDecision::Approve),
        false,
    );
    until(&mut handle, |p| has(p, 1, is_idle)).await;
    assert_eq!(dir.writes("reverse reply"), 10);
    levels.set(PermissionLevel::Automatic);
    submit(&handle, 2, input("automatic profile"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 2, is_idle)).await;
    levels.set(PermissionLevel::Manual);
    submit(&handle, 3, input("manual profile"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 3, is_idle)).await;
    levels.set(PermissionLevel::Full);
    submit(&handle, 4, input("full again"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 4, is_idle)).await;
    assert_eq!(dir.writes("turn/start"), 4);
    clean(handle).await;
}

async fn reverse_pressure(stalled: bool) {
    let dir = Workspace::new(if stalled {
        "reverse-stalled"
    } else {
        "reverse-drained"
    });
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(
        &handle,
        1,
        input("review under pressure"),
        Target::BindingOnly,
    );
    let (key, review) = next_review(&mut handle).await;
    let mut warnings = 0;
    let mut health = handle.observation_health();
    tokio::select! {
        bad = health.wait_for(|h| h.quarantined || h.missing_evidence) => panic!("lost the run: {bad:?}"),
        _ = until(&mut handle, |p| {
            match p.fact.as_evidence() {
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error { message, .. }))) => {
                    assert!(!message.contains("DO_NOT_FORWARD"));
                    warnings += 1;
                }
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { .. }))) => panic!("lost the open review"),
                _ => {}
            }
            matches!(p.fact, Fact::ReadinessChanged { condition: Condition::Steering, ready: true, .. })
        }) => {}
    }
    scoped(
        &handle,
        2,
        key,
        review_command(review.key, ApprovalDecision::Approve),
        false,
    );
    dir.flag("drain");
    let (key, review) = tokio::select! {
        pair = next_review(&mut handle) => pair,
        _ = path_exists(&dir, "unrequested-refusal") => panic!("new valid review was refused without a decision"),
    };
    if stalled {
        handle
            .command_sender()
            .try_interrupt(OperationId(3), Target::Run(key.owner.run.unwrap()))
            .unwrap();
    } else {
        dir.flag("deny");
        scoped(
            &handle,
            3,
            key,
            review_command(review.key, ApprovalDecision::Deny),
            false,
        );
    }
    let end = until(&mut handle, |p| has(p, 1, is_idle)).await;
    let expected = if stalled { "interrupted" } else { "completed" };
    assert!(end.facts.iter().any(|p| has(p, 1, |k| matches!(k,
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(&record.fact, TimelineFact::TurnEnd { reason: Some(reason), .. } if reason == expected)))));
    assert!(warnings <= 2, "{warnings} repeated reverse-call notices");
    assert!(!stalled || warnings > 0, "missing pressure warning");
    assert!(!health.borrow().quarantined && !health.borrow().missing_evidence);
    submit(&handle, 4, input("next ordinary"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 4, is_idle)).await;
    clean(handle).await;
    assert_eq!(dir.writes("initialize"), 1);
    assert_eq!(dir.writes("turn/start"), 2);
}

async fn reverse_during_stop() {
    let dir = Workspace::new("stop-reviews");
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("ask questions"), Target::BindingOnly);
    for (attempt, expected) in [(2, "answer"), (3, "cancel")] {
        let ask = until(&mut handle, |p| {
            has(p, 1, |k| {
                matches!(
                    k,
                    RuntimeEventKind::Agent(AgentEvent::Interaction(
                        InteractionEvent::Question { .. }
                    ))
                )
            })
        })
        .await;
        let (owner, id) = ask
            .facts
            .iter()
            .find_map(|p| match p.fact.as_evidence() {
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::Question {
                        request_id,
                        questions,
                        ..
                    },
                ))) => {
                    assert_eq!(questions[0].allow_other, expected == "answer");
                    Some((p.key.unwrap(), request_id.clone()))
                }
                _ => None,
            })
            .unwrap();
        let key = DecisionKey {
            owner,
            request: id.clone(),
            kind: DecisionKind::Questions,
        };
        let cmd = if expected == "cancel" {
            let bad = agent(AgentRequest::AnswerQuestions {
                request_id: id.clone(),
                answers: vec![QuestionAnswer {
                    id: "q".into(),
                    custom: Some("free text forbidden".into()),
                    selected: vec![],
                }],
            });
            scoped(&handle, 90, key.clone(), bad, false);
            refused(&mut handle, 90).await;
            assert_eq!(dir.writes("reverse reply"), 1);
            agent(AgentRequest::CancelQuestions { request_id: id })
        } else {
            agent(AgentRequest::AnswerQuestions {
                request_id: id,
                answers: vec![QuestionAnswer {
                    id: "q".into(),
                    custom: Some("with an optional note".into()),
                    selected: vec!["Choice".into()],
                }],
            })
        };
        scoped(&handle, attempt, key, cmd, false);
        path_exists(&dir, expected).await;
        written(&mut handle, attempt).await;
        dir.flag(&format!("release-{expected}"));
    }
    let (key, approval) = next_review(&mut handle).await;
    handle
        .command_sender()
        .try_interrupt(OperationId(4), Target::Run(key.owner.run.unwrap()))
        .unwrap();
    let done = until(&mut handle, |p| has(p, 1, is_idle)).await;
    assert!(done.facts.iter().any(|p| has(p, 1, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })) if key == &approval.key))));
    assert_eq!(dir.writes("turn/interrupt"), 1);
    assert_eq!(dir.writes("reverse reply"), 4);
    submit(&handle, 5, input("normal after stop"), Target::BindingOnly);
    until(&mut handle, |p| has(p, 5, is_idle)).await;
    clean(handle).await;
}

async fn definitive_rejections() {
    let dir = Workspace::new("reject-foreground");
    let mut handle = fixture()
        .open_dispatch_managed(launch(&dir), CodexPermissions::new(PermissionLevel::Full))
        .unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("rejected prompt"), Target::BindingOnly);
    path_exists(&dir, "awaiting-reject").await;
    handle
        .command_sender()
        .try_interrupt(OperationId(2), Target::Prompt(OperationId(1)))
        .unwrap();
    dir.flag("release-reject");
    let mut denied = [false; 2];
    while denied.iter().any(|v| !v) {
        for p in batch(&mut handle).await.facts {
            assert!(
                matches!(p.fact, Fact::Reserved | Fact::Refused(_)),
                "rejection must not invent admission or settlement: {p:?}"
            );
            match (p.key.unwrap().operation.0, p.fact) {
                (1, Fact::Refused(Refusal::Failed(error))) => {
                    assert_eq!(error.kind, RuntimeErrorKind::Rejected);
                    assert_eq!(error.message, "Codex rejected turn/start (code -32602)");
                    denied[0] = true;
                }
                (
                    2,
                    Fact::Refused(Refusal::Unavailable {
                        reason: HoldReason::NoForeground,
                        ..
                    }),
                ) => denied[1] = true,
                _ => {}
            }
        }
    }
    let (_, witness) = Revoker::issue(BINDING, OperationId(3), Scope::Control);
    handle
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation: OperationId(3),
                command: RuntimeCommand::NativeControl(NativeControl::Compact {
                    instructions: String::new(),
                }),
            },
            Target::BindingOnly,
            Some(witness),
            None,
        )
        .unwrap();
    refused(&mut handle, 3).await;
    submit(
        &handle,
        4,
        input("ordinary after rejections"),
        Target::BindingOnly,
    );
    until(&mut handle, |p| has(p, 4, is_idle)).await;
    assert_eq!(dir.writes("thread/compact/start"), 1);
    assert_eq!(dir.writes("turn/interrupt"), 0);
    assert_eq!(dir.writes("turn/start"), 2);
    clean(handle).await;
}

async fn retry_clock() {
    let dir = Workspace::new("retry-clock");
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    submit(&handle, 1, input("quiet then retries"), Target::BindingOnly);
    until(&mut handle, |p| {
        has(p, 1, |k| {
            matches!(
                k,
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                ))
            )
        })
    })
    .await;

    tokio::time::pause();
    // The peer is a separate OS process; keep Tokio from auto-advancing when only
    // its pipes and a test timer are pending. Every clock jump below is explicit.
    let guard = tokio::spawn(async {
        loop {
            tokio::task::yield_now().await
        }
    });
    tokio::time::advance(Duration::from_secs(61 * 60)).await;
    submit(
        &handle,
        2,
        input("competing prompt must not be sent"),
        Target::BindingOnly,
    );
    until(&mut handle, |p| {
        p.key.is_some_and(|key| key.operation == OperationId(2))
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Busy,
                    ..
                })
            )
    })
    .await;

    dir.flag("begin-first-retry");
    until(&mut handle, |p| {
        has(p, 1, |k| matches!(k, RuntimeEventKind::Retrying(true)))
    })
    .await;
    dir.flag("recover-first-retry");
    until(&mut handle, |p| has(p, 1, |k| matches!(k, RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) if matches!(&record.fact, timeline::TimelineFact::RetryFinished { outcome: timeline::LifecycleOutcome::Success, .. })))).await;
    tokio::time::advance(Duration::from_secs(301)).await;
    dir.flag("retry-before-stop");
    until(&mut handle, |p| {
        has(p, 1, |k| matches!(k, RuntimeEventKind::Retrying(true)))
    })
    .await;
    tokio::time::advance(Duration::from_secs(299)).await;
    handle
        .command_sender()
        .try_interrupt(OperationId(3), Target::Prompt(OperationId(1)))
        .unwrap();
    let limit = std::time::Instant::now() + WAIT;
    while !dir.0.join("stop-written").exists() {
        assert!(std::time::Instant::now() < limit);
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(2)).await;
    submit(&handle, 4, input("still stopping"), Target::BindingOnly);
    until(&mut handle, |p| {
        assert!(!has(p, 1, is_idle));
        p.key.is_some_and(|k| k.operation == OperationId(4))
            && matches!(
                p.fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Stopping,
                    ..
                })
            )
    })
    .await;
    dir.flag("release-stop-reply");
    dir.flag("release-interrupt");
    until(&mut handle, |p| has(p, 1, is_idle)).await;
    dir.flag("begin-second-retry");
    submit(&handle, 5, input("successor"), Target::BindingOnly);
    until(&mut handle, |p| {
        has(p, 5, |k| matches!(k, RuntimeEventKind::Retrying(true)))
    })
    .await;
    tokio::time::advance(Duration::from_secs(299)).await;
    handle
        .command_sender()
        .try_interrupt(OperationId(6), Target::Prompt(OperationId(1)))
        .unwrap();
    until(&mut handle, |p| {
        p.key.is_some_and(|k| k.operation == OperationId(6)) && matches!(p.fact, Fact::Refused(_))
    })
    .await;
    dir.flag("repeat-second-retry");
    until(&mut handle, |p| {
        has(p, 5, |k| matches!(k, RuntimeEventKind::Retrying(true)))
    })
    .await;
    tokio::time::advance(Duration::from_secs(3600)).await;
    tokio::time::resume();
    guard.abort();
    dir.flag("finish-second-retry");
    let end = until(&mut handle, |p| has(p, 5, is_idle)).await;
    assert!(end.facts.iter().any(|p| has(p, 5, |k| matches!(k,
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text == "Still here")))));
    assert!(end
        .facts
        .iter()
        .any(|p| has(p, 5, |k| matches!(k, RuntimeEventKind::NativeCollaboration))));
    assert!(!format!("{end:?}").contains("PRIVATE_PAYLOAD"));
    assert!(end.facts.iter().any(|p| has(p, 5, |k| matches!(k,
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
            if matches!(&record.fact, timeline::TimelineFact::Custom { namespace, .. } if namespace == "codex")))));
    assert_eq!(dir.writes("turn/start"), 2);
    assert_eq!(dir.writes("turn/interrupt"), 1);
    assert_eq!(dir.writes("initialize"), 1);
    clean(handle).await;
}

async fn early_ends() {
    let dir = Workspace::new("early-ends");
    let mut handle = fixture().open_dispatch(launch(&dir)).unwrap();
    ready(&mut handle).await;
    for (id, text) in [
        (1, "Early owned end"),
        (2, "After mismatch"),
        (3, "After conflict"),
        (4, "Enriched completion"),
        (5, "Item before admission"),
    ] {
        submit(&handle, id, input(text), Target::BindingOnly);
        let end = until(&mut handle, |p| has(p, id, is_idle)).await;
        let answers: Vec<_> = end
            .facts
            .iter()
            .filter_map(|p| match p.fact.as_evidence()? {
                RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(
                    TimelineRecord {
                        fact: TimelineFact::AssistantMessage { text, .. },
                        ..
                    },
                ))) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(answers, [text]);
    }
    clean(handle).await;
    assert_eq!(dir.writes("turn/start"), 5);
    assert_eq!(dir.writes("initialize"), 1);
}

async fn continuation_proof() {
    for mode in [
        "proof-success",
        "proof-superseded",
        "proof-timeout",
        "proof-late-start",
        "proof-shutdown",
    ] {
        let dir = Workspace::new(mode);
        let mut request = launch(&dir);
        request.host_mcp = Some(HostMcpServer {
            name: "e-agent".into(),
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "fixture-only".into(),
        });
        let mut handle = fixture()
            .with_shared_context([1; 32], None, None)
            .open_dispatch_managed(request, CodexPermissions::new(PermissionLevel::Full))
            .unwrap();
        ready(&mut handle).await;
        submit(
            &handle,
            1,
            input("first qualified input"),
            Target::BindingOnly,
        );
        if mode == "proof-late-start" {
            path_exists(&dir, "proof-await-start").await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(65)).await;
            tokio::time::resume();
            dir.flag("proof-release-start");
        }
        if mode != "proof-success" {
            path_exists(&dir, "proof-pending").await;
            if matches!(mode, "proof-timeout" | "proof-late-start") {
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(65)).await;
                tokio::time::resume();
            }
        }
        let mut admissions = [0; 2];
        let mut ends = [0; 2];
        let count = if mode == "proof-shutdown" { 1 } else { 2 };
        let health = handle.observation_health();
        let mut warnings = 0;
        for id in 1..=count {
            until(&mut handle, |p| {
                for (index, (admitted, settled)) in admissions.iter_mut().zip(&mut ends).enumerate()
                {
                    let operation = index as u64 + 1;
                    if has(p, operation, |k| {
                        matches!(
                            k,
                            RuntimeEventKind::Agent(AgentEvent::Interaction(
                                InteractionEvent::PromptAdmission { .. }
                            ))
                        )
                    }) {
                        *admitted += 1;
                    }
                    if has(p, operation, |k| {
                        matches!(
                            k,
                            RuntimeEventKind::Agent(AgentEvent::Interaction(
                                InteractionEvent::PromptSettlement {
                                    confirmed: true,
                                    ..
                                }
                            ))
                        )
                    }) {
                        *settled += 1;
                    }
                }
                has(p, id, is_idle)
            })
            .await;
            if mode == "proof-success" || (mode == "proof-superseded" && id == 2) {
                let proof = event(&mut handle).await;
                assert!(
                    matches!(proof.kind, RuntimeEventKind::NativeContextSeal(_)),
                    "{proof:?}"
                );
                assert_eq!(proof.operation, Some(OperationId(id)));
            }
            if id == 1 {
                warnings = health.borrow().warnings;
                if count == 2 {
                    submit(
                        &handle,
                        2,
                        input("next qualified input"),
                        Target::BindingOnly,
                    );
                }
            }
        }
        assert_eq!(
            health.borrow().warnings,
            warnings,
            "late proof replies changed observation health"
        );
        let expected = [1, usize::from(count == 2)];
        assert_eq!(admissions, expected);
        assert_eq!(ends, expected);
        clean(handle).await;
        assert_eq!(dir.writes("turn/start"), count as usize);
        assert_eq!(
            dir.writes("thread/read"),
            match mode {
                "proof-success" => 4,
                "proof-superseded" => 3,
                _ => 1,
            }
        );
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

fn reverse_peer(
    stalled: bool,
    p: &Value,
    cwd: &std::path::Path,
    lines: &mut impl Iterator<Item = io::Result<String>>,
) {
    let mut read = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
    review(5, cwd);
    let wire_id = |i| format!("{i:0256}");
    let unsupported = |i| {
        send(
            json!({"id": wire_id(i), "method":"future/request", "params":{
                "threadId": THREAD, "turnId":"turn-1", "itemId":"extra", "private":"DO_NOT_FORWARD"
            }}),
        )
    };
    // Fill the stdin pipe in one case; in the other, prove every refusal drained.
    let ids = 100..if stalled { 20_000 } else { 4_200 };
    for i in ids.clone() {
        unsupported(i);
        if !stalled {
            let refusal = read();
            assert_eq!(refusal["id"], wire_id(i));
            assert_eq!(refusal["error"]["code"], -32601);
        }
    }
    if stalled {
        // Resolutions retire the calls, not the writer's already queued tokens.
        for i in ids.clone() {
            notify(
                "serverRequest/resolved",
                json!({"threadId":THREAD,"requestId":wire_id(i)}),
            );
        }
        for i in ids.end..ids.end + 50 {
            unsupported(i);
        }
    }
    echo(
        THREAD,
        "turn-1",
        user("initial", &p["clientUserMessageId"], &p["input"][0]["text"]),
    );
    wait("drain");
    let mut last = 0;
    loop {
        let response = read();
        if response["id"] == 5 {
            assert_eq!(response["result"], json!({"decision":"accept"}));
            break;
        }
        let id = response["id"].as_str().unwrap().parse::<i64>().unwrap();
        assert!(stalled && (ids.start..ids.end + 50).contains(&id) && id > last);
        assert_eq!(response["error"]["code"], -32601);
        last = id;
    }
    assert!(!stalled || last != 0);
    unsupported(30_000);
    let fresh = read();
    assert_eq!(fresh["id"], wire_id(30_000));
    assert_eq!(fresh["error"]["code"], -32601);
    review(5, cwd); // Replaying the answered request must not open a new decision.
    review(10, cwd);
    let interrupt = stalled.then(&mut read);
    if let Some(stop) = &interrupt {
        assert_eq!(stop["method"], "turn/interrupt");
        assert_eq!(stop["params"]["turnId"], "turn-1");
    }
    let denial = read();
    assert_eq!(denial["id"], 10);
    if !stalled && !std::path::Path::new("deny").exists() {
        fs::write("unrequested-refusal", "1").unwrap();
    }
    assert_eq!(denial["result"], json!({"decision":"decline"}));
    if let Some(stop) = interrupt {
        reply(&stop["id"], json!({}));
    }
    turn_notice(
        "turn/completed",
        "turn-1",
        if stalled { "interrupted" } else { "completed" },
        vec![],
    );
}

fn peer() {
    let mode = fs::read_to_string("case").unwrap();
    let restricted = mode == "restricted";
    let managed_reviews = matches!(mode.as_str(), "parent-reviews" | "child-reviews");
    let stop_reviews = mode == "stop-reviews";
    let conflicting_steer = STEER_CONFLICTS.contains(&mode.as_str());
    let cwd = std::env::current_dir().unwrap();
    let proof = mode.starts_with("proof-");
    let mut history: Vec<Value> = Vec::new();
    let mut proof_reply = None;
    let mut thread = json!({"id":THREAD,"cwd":cwd,"preview":"fixture","status":{"type":"idle"},"createdAt":1,"environments":[{"environmentId":"local","cwd":cwd}]});
    if proof {
        thread.as_object_mut().unwrap().extend(json!({
            "sessionId":THREAD,"historyMode":"paginated","ephemeral":false,"cliVersion":"0.178.0",
            "originator":"eagent","modelProvider":"fixture","model":MODEL,"reasoningEffort":"high",
            "turns":[],"canAcceptDirectInput":true,
            "environments":[{"environmentId":"local","cwd":cwd,"runtimeWorkspaceRoots":[cwd]}]
        }).as_object().unwrap().clone());
    }
    let models: Vec<_> = [MODEL, OTHER].into_iter().map(|model| json!({"model":model,"displayName":model,"description":"","hidden":false,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{"reasoningEffort":"high","description":""}]})).collect();
    let mut review_id = 0;
    let mut pending_steer = None;
    let mut stop_id = None;
    let mut turns = 0;
    let mut lines = io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let p = &msg["params"];
        let method = msg["method"].as_str().unwrap_or("reverse reply");
        log(method);
        match method {
            "initialize" => {
                if mode == "retry-clock" {
                    println!("bad startup");
                    reply(&json!(777), json!({}));
                }
                reply(
                    id,
                    if proof {
                        json!({"userAgent":"eagent/0.178.0","codexHome":cwd})
                    } else {
                        json!({"userAgent":"codex-test-fixture"})
                    },
                );
            }
            "initialized" => (),
            "config/read" if proof => reply(
                id,
                json!({"config":{
                "model_provider":"fixture","model_providers":{"fixture":{
                    "wire_api":"responses","requires_openai_auth":false,"supports_websockets":false,"base_url":"http://127.0.0.1:1/v1"
                }}, "history":{"persistence":"save-all"},"mcp_servers":{},"plugins":{},"marketplaces":{},"profiles":{},
                "features":{"plugins":false,"memories":false},"skills":{"include_instructions":false}
            }, "origins":{}}),
            ),
            "account/read" if proof => {
                assert_eq!(p["refreshToken"], false);
                reply(id, json!({"requiresOpenaiAuth":false,"account":null}));
            }
            "config/read" if mode == "child-reviews" => reply(
                id,
                json!({"config":{"approval_policy":"on-request"}, "origins":{}}),
            ),
            "config/read" if mode == "pinned-never" => reply(
                id,
                json!({"config":{"approval_policy":"never"}, "origins":{}}),
            ),
            "config/read" => reply(id, json!({"config": {}, "origins": {}})),
            "configRequirements/read" => reply(id, json!({"requirements":null})),
            "thread/start" if proof => {
                assert_eq!(p["historyMode"], "paginated");
                reply(
                    id,
                    json!({"thread":thread,"cwd":cwd,"model":MODEL,"modelProvider":"fixture","reasoningEffort":"high",
                    "approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"},
                    "instructionSources":[],"multiAgentMode":"explicitRequestOnly","runtimeWorkspaceRoots":[cwd]}),
                );
            }
            "thread/start" | "thread/resume" => {
                let pinned = restricted || mode == "pinned-never";
                let read_only = pinned || mode == "child-reviews";
                if mode == "parent-reviews" || mode == "wrong-approval" {
                    assert_eq!(method, "thread/resume");
                    assert_eq!(p["threadId"], THREAD);
                }
                if pinned
                    || managed_reviews
                    || matches!(mode.as_str(), "wrong-approval" | "wrong-reviewer")
                {
                    assert_eq!(
                        p["sandbox"],
                        if read_only {
                            "read-only"
                        } else {
                            "danger-full-access"
                        }
                    );
                    assert_eq!(
                        p["approvalPolicy"],
                        if pinned { "never" } else { "on-request" }
                    );
                    assert_eq!(p["approvalsReviewer"], "user");
                }
                if restricted {
                    assert_eq!(p["ephemeral"], true);
                }
                if mode == "child-reviews" {
                    assert_eq!(p["config"]["agents.enabled"], false);
                    assert_eq!(p["config"]["features.multi_agent_v2"], false);
                }
                reply(
                    id,
                    json!({"thread":thread,"cwd":cwd,"model":MODEL,"modelProvider":"fixture","reasoningEffort":"high",
                    "approvalPolicy":if pinned || mode == "wrong-approval" {"never"} else {"on-request"},
                    "approvalsReviewer":if mode == "wrong-reviewer" {"auto_review"} else {"user"},
                    "sandbox":{"type":if read_only {"readOnly"} else {"dangerFullAccess"}}}),
                );
            }
            "model/list" => reply(id, json!({"data":models})),
            "thread/read" if proof && mode != "proof-success" && turns == 1 => {
                proof_reply = Some(id.clone());
                fs::write("proof-pending", "1").unwrap();
            }
            "thread/read" => reply(id, json!({"thread":thread})),
            "thread/list" => reply(id, json!({"data":[thread]})),
            "thread/turns/list" if proof => {
                let view = &p["itemsView"];
                let mut data = history.clone();
                for turn in &mut data {
                    turn["itemsView"] = view.clone();
                    if view == "notLoaded" {
                        turn["items"] = json!([]);
                    } else if view == "summary" {
                        turn["metadata"] = json!({"data":[],"nextCursor":null});
                    }
                }
                reply(
                    id,
                    json!({"itemsRevision":format!("revision-{turns}"),"data":data}),
                );
            }
            "thread/turns/list" => reply(
                id,
                json!({"data":[turn("old","completed",vec![json!({"id":"a","type":"agentMessage","text":"final text"})])]}),
            ),
            "config/mcpServer/reload" => reply(id, json!({})),
            "mcpServerStatus/list" if proof => reply(
                id,
                json!({"data":[{
                    "name":"e-agent","httpUrl":"http://127.0.0.1:1/mcp","authStatus":"bearerToken","runtimeStatus":"connected",
                    "tools":{"e_history_read":{"name":"e_history_read"},"e_history_search":{"name":"e_history_search"}}
                }]}),
            ),
            "mcpServerStatus/list" => reply(
                id,
                if restricted {
                    json!({"data":[]})
                } else {
                    json!({"data":[{"name":"fixture-mcp","tools":{},"authStatus":"unsupported"}]})
                },
            ),
            "thread/settings/update" => {
                if mode == "controls" {
                    notify(
                        "thread/settings/updated",
                        json!({"threadId":THREAD,"threadSettings":{"model":OTHER,"modelProvider":"fixture","effort":{}}}),
                    );
                }
                let model = if mode == "conflict" { MODEL } else { OTHER };
                notify(
                    "thread/settings/updated",
                    json!({"threadId":THREAD,"threadSettings":{"model":model,"modelProvider":"fixture","effort":"high"}}),
                );
                if mode != "conflict" {
                    send(json!({"id":id,"method":"account/chatgptAuthTokens/refresh"}));
                    fs::write("settings-only", "1").unwrap();
                    wait("release-settings");
                    reply(id, json!({}));
                }
            }
            "thread/compact/start" => {
                if mode == "reject-foreground" {
                    send(json!({"id":id,"error":{"code":-32602,"message":"fixture refusal"}}));
                    continue;
                }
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
                if proof {
                    if let Some(late) = proof_reply.take() {
                        reply(&late, json!({"thread":thread}));
                        reply(&late, json!({"thread":thread}));
                    }
                    let items = vec![
                        json!({"type":"userMessage","id":"user","clientId":p["clientUserMessageId"],
                            "content":[{"type":"text","text":p["input"][0]["text"],"text_elements":[]}],"startedAtMs":1,"completedAtMs":2}),
                        json!({"type":"agentMessage","id":"answer","text":"fixture answer","startedAtMs":3,"completedAtMs":4}),
                    ];
                    let early = mode == "proof-late-start" && turns == 1;
                    if !early {
                        reply(id, json!({"turn":turn(&native,"inProgress",vec![])}));
                    }
                    turn_notice("turn/completed", &native, "completed", items.clone());
                    history.push(
                        json!({"id":native,"rootTurnId":native,"status":"completed","items":items,
                        "startedAt":1,"completedAt":2,"durationMs":1}),
                    );
                    if early {
                        fs::write("proof-await-start", "1").unwrap();
                        wait("proof-release-start");
                        reply(id, json!({"turn":turn(&native,"inProgress",vec![])}));
                    }
                    continue;
                }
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
                        review(2, &cwd);
                        continue;
                    }
                }
                if mode == "peer-exit" {
                    return;
                }
                if mode == "reject-foreground" && turns == 1 {
                    assert_eq!(p["sandboxPolicy"]["type"], "dangerFullAccess");
                    assert_eq!(p["approvalPolicy"], "on-request");
                    assert_eq!(p["approvalsReviewer"], "user");
                    fs::write("awaiting-reject", "1").unwrap();
                    wait("release-reject");
                    send(json!({"id":id,"error":{"code":-32602,"message":"fixture refusal"}}));
                    continue;
                }
                if managed_reviews {
                    let reviewer = if turns == 2 { "auto_review" } else { "user" };
                    assert_eq!(p["approvalsReviewer"], reviewer);
                    assert_eq!(p["approvalPolicy"], "on-request");
                    assert_eq!(
                        p["sandboxPolicy"],
                        if matches!(turns, 1 | 4) {
                            json!({"type":"dangerFullAccess"})
                        } else {
                            json!({"type":"readOnly","networkAccess":false})
                        }
                    );
                }
                if mode == "early-ends" {
                    reply(
                        &json!("far-too-late"),
                        json!({"turn":turn("unrelated", "completed", vec![])}),
                    );
                    send(
                        json!({"id":"trace-id", "method":"item/reasoning/summaryTextDelta", "params":{"threadId":THREAD,"turnId":"old"}}),
                    );
                    turn_notice("turn/started", "stale-turn", "inProgress", vec![]);
                    let completed = |turn: &str, text: &Value| {
                        turn_notice(
                            "turn/completed",
                            turn,
                            "completed",
                            vec![json!({"type":"agentMessage","id":"answer","text":text})],
                        )
                    };
                    let text = &p["input"][0]["text"];
                    if turns == 1 {
                        completed("earlier-unrelated", &json!("not this turn"));
                        completed(&native, text);
                        completed(&native, text);
                    } else if turns == 3 {
                        completed(&native, &json!("conflict"));
                        turn_notice("turn/completed", &native, "failed", vec![]);
                    } else if turns == 4 {
                        turn_notice("turn/completed", &native, "completed", vec![]);
                        completed(&native, text);
                    } else if turns == 5 {
                        echo(
                            THREAD,
                            &native,
                            json!({"type":"agentMessage","id":"answer","text":text}),
                        );
                        echo(
                            THREAD,
                            "foreign",
                            json!({"type":"agentMessage","id":"answer","text":"not ours"}),
                        );
                        turn_notice("turn/completed", &native, "completed", vec![]);
                    }
                    completed("stale-turn", &json!("unrelated"));
                    reply(id, json!({"turn":turn(&native,"inProgress",vec![])}));
                    if matches!(turns, 2 | 3) {
                        completed(&native, text);
                    }
                    continue;
                }
                reply(id, json!({"turn":turn(&native,"inProgress",vec![])}));
                if turns == 1 && matches!(mode.as_str(), "reverse-stalled" | "reverse-drained") {
                    reverse_peer(mode == "reverse-stalled", p, &cwd, &mut lines);
                    continue;
                }
                if mode == "pinned-never" {
                    assert!(p.get("approvalPolicy").is_none() && p.get("sandboxPolicy").is_none());
                    review(2, &cwd);
                    continue;
                }
                if mode == "retry-clock" {
                    let flags: &[&str] = if turns == 1 {
                        &[
                            "begin-first-retry",
                            "recover-first-retry",
                            "retry-before-stop",
                        ]
                    } else {
                        &["begin-second-retry", "repeat-second-retry"]
                    };
                    for &flag in flags {
                        wait(flag);
                        if flag == "recover-first-retry" {
                            notify(
                                "item/agentMessage/delta",
                                json!({"threadId":THREAD,"turnId":native,"itemId":"assistant","delta":"Resumed"}),
                            );
                        } else {
                            notify(
                                "error",
                                json!({"threadId":THREAD,"turnId":native,"willRetry":true,"error":{"message":"Temporary native failure"}}),
                            );
                        }
                    }
                    if turns == 2 {
                        wait("finish-second-retry");
                        println!("broken record");
                        for i in 0..300 {
                            notify(
                                "item/started",
                                json!({"threadId":THREAD,"turnId":native,"item":{"id":format!("pending-{i}"),"type":"contextCompaction"}}),
                            );
                        }
                        flood_display(&native);
                        turn_notice("turn/completed", "foreign", "failed", vec![]);
                        turn_notice("turn/completed", &native, "futureStatus", vec![]);
                        notify(
                            "turn/completed",
                            json!({"threadId":THREAD,"turn":{"id":native,"status":"completed","items":null}}),
                        );
                        notify(
                            "item/agentMessage/delta",
                            json!({"threadId":THREAD,"turnId":native,"itemId":"answer","delta":{}}),
                        );
                        notify(
                            "serverRequest/resolved",
                            json!({"threadId":THREAD,"requestId":[]}),
                        );
                        turn_notice(
                            "turn/completed",
                            &native,
                            "completed",
                            vec![
                                json!({"type":"subAgentActivity", "id":"native-child"}),
                                json!({"type":"futureToolCall", "id":"answer", "payload":"PRIVATE_PAYLOAD"}),
                                json!({"type":"agentMessage", "id":"answer", "text":"Still here", "extra":42}),
                            ],
                        );
                    }
                } else if stop_reviews && turns == 1 {
                    question(1);
                } else if managed_reviews && turns == 1 {
                    if mode == "parent-reviews" {
                        flood_display(&native);
                        for i in 0..4096 {
                            let plan = json!({"id":format!("plan-{i}"),"type":"plan","text":"."});
                            notify(
                                "item/started",
                                json!({"threadId":THREAD,"turnId":native,"item":plan}),
                            );
                            echo(THREAD, &native, plan);
                        }
                    }
                    review_id = 1;
                    review(review_id, &cwd);
                } else {
                    if turns == 1 && matches!(mode.as_str(), "echo-first" | "ack-first") {
                        wait("release-initial");
                        if mode == "echo-first" {
                            flood_display(&native);
                        }
                    }
                    if mode == "conflicting-echo" && turns == 2 {
                        echo(
                            THREAD,
                            &native,
                            user("initial", &p["clientUserMessageId"], &json!("wrong text")),
                        );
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
                let client = &p["clientUserMessageId"];
                let item = user("steer", client, &p["input"][0]["text"]);
                if mode == "linked-stop" {
                    pending_steer = Some((id.clone(), item));
                    fs::write("steer-written", "1").unwrap();
                    continue;
                }
                if conflicting_steer {
                    if matches!(mode.as_str(), "conflicting-echo" | "conflicting-timeout") {
                        reply(id, json!({"turnId":"turn-1"}));
                        echo(
                            THREAD,
                            "turn-1",
                            user("steer", client, &json!("wrong text")),
                        );
                    } else {
                        echo(THREAD, "turn-1", item.clone());
                    }
                    pending_steer = Some((id.clone(), item));
                    review(5, &cwd);
                    continue;
                }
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
                if stop_reviews {
                    stop_id = Some(id.clone());
                    continue;
                }
                if mode == "linked-stop" {
                    turn_notice("turn/completed", "turn-1", "interrupted", vec![]);
                    let (steer_id, _) = pending_steer.take().expect("steer was written first");
                    reply(&steer_id, json!({"turnId":"turn-1"}));
                    fs::write("one-receipt", "1").unwrap();
                    wait("release-second");
                    reply(id, json!({}));
                    continue;
                }
                if mode == "retry-clock" {
                    fs::write("stop-written", "1").unwrap();
                    wait("release-stop-reply");
                }
                reply(id, json!({}));
                fs::write("interrupt-ack", "1").unwrap();
                wait("release-interrupt");
                turn_notice("turn/completed", "turn-1", "interrupted", vec![]);
            }
            "reverse reply" if conflicting_steer => {
                assert_eq!(id, &json!(5));
                assert_eq!(msg["result"], json!({"decision":"accept"}));
                let (steer_id, mut item) = pending_steer.take().unwrap();
                if mode == "conflicting-summary" {
                    item["id"] = json!("another-item");
                }
                turn_notice("turn/completed", "turn-1", "completed", vec![item]);
                if mode == "conflicting-summary" {
                    reply(&steer_id, json!({"turnId":"turn-1"}));
                } else if mode == "conflicting-reply" {
                    reply(&steer_id, json!({"turnId":"wrong-turn"}));
                }
            }
            "reverse reply" if mode == "controls" => {
                assert_eq!(id, &json!("e-op-2-1"));
                assert_eq!(msg["error"]["code"], -32601);
            }
            "reverse reply" if mode == "pinned-never" => {
                assert_eq!(id, &json!(2));
                assert_eq!(msg["result"], json!({"decision":"decline"}));
                turn_notice("turn/completed", "turn-1", "completed", vec![]);
            }
            "reverse reply" if restricted => {
                assert_eq!(id, &json!(2));
                assert_eq!(msg["result"], json!({"decision":"decline"}));
                fs::write("restricted-declined", "1").unwrap();
            }
            "reverse reply" if stop_reviews => match id.as_u64().unwrap() {
                1 => {
                    assert_eq!(
                        msg["result"],
                        json!({"answers":{"q":{"answers":["Choice","with an optional note"]}}})
                    );
                    fs::write("answer", "1").unwrap();
                    wait("release-answer");
                    question(2);
                }
                2 => {
                    assert_eq!(msg["result"], json!({"answers":{}}));
                    fs::write("cancel", "1").unwrap();
                    wait("release-cancel");
                    review(5, &cwd);
                    question(3);
                }
                5 => {
                    assert!(
                        stop_id.is_some(),
                        "only refuse the owned review after stop was written"
                    );
                    assert_eq!(msg["result"], json!({"decision":"decline"}));
                }
                3 => {
                    assert_eq!(msg["result"], json!({"answers":{}}));
                    turn_notice("turn/completed", "turn-1", "interrupted", vec![]);
                    reply(
                        &stop_id.take().expect("interrupt must precede the denials"),
                        json!({}),
                    );
                }
                _ => unreachable!(),
            },
            "reverse reply" if managed_reviews => {
                assert_eq!(id, &json!(review_id));
                match review_id {
                    1 | 2 | 5 => assert_eq!(msg["result"], json!({"decision":"accept"})),
                    3 => assert_eq!(
                        msg["result"],
                        json!({"scope":"turn","permissions":{"network":{"enabled":true}}})
                    ),
                    4 | 6 | 7 | 9 | 10 => assert_eq!(msg["result"], json!({"decision":"decline"})),
                    8 => assert_eq!(msg["error"]["code"], -32601),
                    _ => unreachable!(),
                }
                notify(
                    "serverRequest/resolved",
                    json!({"threadId":THREAD,"requestId":review_id}),
                );
                review_id += 1;
                if review_id == 11 {
                    turn_notice("turn/completed", "turn-1", "completed", vec![]);
                } else {
                    if review_id == 10 {
                        let ended = if mode == "parent-reviews" {
                            json!({"type":"commandExecution","id":"tool-5","status":"completed"})
                        } else {
                            json!({"type":"plan","id":"tool-5"})
                        };
                        echo(THREAD, "turn-1", ended);
                    }
                    review(review_id, &cwd);
                }
            }
            other => panic!("unowned peer request {other}"),
        }
    }
}

fn flood_display(native: &str) {
    for i in 0..600 {
        notify(
            "item/agentMessage/delta",
            json!({"threadId":THREAD,"turnId":native,"itemId":format!("partial-{i}"),"delta":"."}),
        );
    }
}

fn question(id: u32) {
    send(
        json!({"id":id,"method":"item/tool/requestUserInput","params":{
            "threadId":THREAD,"turnId":"turn-1","itemId":format!("q-{id}"),
            "questions":[{"id":"q","header":"Selection","question":"Choose one","isOther":id == 1,"options":[{"label":"Choice","description":"Fixture"}]}]
        }}),
    );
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
            if id == 1 {
                p["approvalId"] = json!("opaque-callback-identity");
                p["additionalPermissions"] = json!({"network":{"enabled":true}});
            }
        }
        2 => method = "item/fileChange/requestApproval",
        3 => {
            method = "item/permissions/requestApproval";
            p["cwd"] = json!(cwd);
            p["environmentId"] = json!("local");
            p["permissions"]["network"]["enabled"] = json!(true);
        }
        5 | 10 => {
            p["itemId"] = json!("tool-5");
            p["cwd"] = json!(std::env::temp_dir());
            p["command"] = json!("unlisted-tool --arbitrary-option");
        }
        8 => method = "account/chatgptAuthTokens/refresh",
        _ => unreachable!(),
    }
    send(json!({"id":id,"method":method,"params":p}));
}
