use super::*;
use e_runtime::{
    operation::{
        Attempt, Batch, DecisionKey, DecisionKind, Fact, HoldReason, Refusal, Revoker, Scope,
        Target,
    },
    AgentRequest, CommandEnvelope, OperationId, PromptInput, RuntimeCommand, RuntimeError,
    RuntimeErrorKind, RuntimeEvent, RuntimeEventKind, RuntimeHandle, SubmissionTicket,
};
use std::{collections::VecDeque, path::PathBuf};
use tokio::time::{timeout_at, Instant};

const BINDING: Binding = Binding {
    instance: 43,
    epoch: 1,
};

struct Probe<'a> {
    runtime: RuntimeHandle,
    cwd: &'a Path,
    phase: &'static str,
    deadline: Instant,
    sequence: u64,
    recent: VecDeque<(u64, Option<u64>, &'static str)>,
}

impl<'a> Probe<'a> {
    fn open(cwd: &'a Path, executable: PathBuf) -> Self {
        Self {
            runtime: e_adapter_dsh::open_dispatch(
                BINDING,
                cwd.to_owned(),
                Some(executable),
                None,
                None,
                None,
            )
            .unwrap(),
            cwd,
            phase: "readiness",
            deadline: Instant::now() + Duration::from_secs(20),
            sequence: 0,
            recent: VecDeque::with_capacity(16),
        }
    }

    fn phase(&mut self, phase: &'static str, seconds: u64) {
        self.phase = phase;
        self.deadline = Instant::now() + Duration::from_secs(seconds);
    }

    fn fail(&self, reason: &str) -> ! {
        panic!(
            "DSH {} ({}) {reason}; recent (batch, operation, fact): {:?}; fixture prompts: {:?}",
            self.phase,
            self.cwd.display(),
            self.recent,
            fs::read_to_string(self.cwd.join("acp-fixture.log")).ok()
        );
    }

    async fn recv(&mut self) -> Option<RuntimeEvent> {
        let event = timeout_at(self.deadline, self.runtime.recv())
            .await
            .unwrap_or_else(|_| self.fail("timed out"))?;
        assert_eq!(event.binding, BINDING);
        if let RuntimeEventKind::Operations(batch) = &event.kind {
            self.sequence += 1;
            assert_eq!(
                batch.sequence, self.sequence,
                "DSH skipped a batch during {}",
                self.phase
            );
            for p in &batch.facts {
                if self.recent.len() == 16 {
                    self.recent.pop_front();
                }
                let kind = match (&p.fact, interaction(&p.fact), timeline(&p.fact)) {
                    (Fact::ReplyWritten, ..) => "reply written",
                    (Fact::Refused(Refusal::Failed(_)), ..) => "failed",
                    (Fact::Refused(Refusal::Unavailable { .. }), ..) => "unavailable",
                    (Fact::Refused(Refusal::Uncertain(_)), ..) => "uncertain",
                    (Fact::RouteConfirmed(_), ..) => "route confirmed",
                    (_, Some(InteractionEvent::Approval { .. }), _) => "review",
                    (_, Some(InteractionEvent::ApprovalWithdrawn { .. }), _) => "review withdrawn",
                    (_, Some(InteractionEvent::Error { .. }), _) => "interaction error",
                    (_, Some(InteractionEvent::PromptAdmission { .. }), _) => "admitted",
                    (_, Some(InteractionEvent::PromptSettlement { .. }), _) => "settled",
                    (_, _, Some(TimelineFact::TurnEnd { .. })) => "turn end",
                    _ if matches!(
                        p.fact.as_evidence(),
                        Some(RuntimeEventKind::PromptCancelled { .. })
                    ) =>
                    {
                        "cancelled"
                    }
                    _ => "other",
                };
                self.recent
                    .push_back((batch.sequence, p.key.map(|k| k.operation.0), kind));
            }
        }
        Some(event)
    }

    async fn join(&mut self) -> Result<(), RuntimeError> {
        timeout_at(self.deadline, self.runtime.join())
            .await
            .unwrap_or_else(|_| self.fail("timed out joining runtime"))
    }
}

fn submit(
    probe: &Probe<'_>,
    id: u64,
    request: AgentRequest,
    target: Target,
    scope: Option<Scope>,
    linked: Option<SubmissionTicket>,
) -> SubmissionTicket {
    let operation = OperationId(id);
    let authorization = scope.map(|scope| Revoker::issue(BINDING, operation, scope).1);
    probe
        .runtime
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation,
                command: RuntimeCommand::Agent(request),
            },
            target,
            authorization,
            linked,
        )
        .unwrap()
}
fn input(runtime: &Probe<'_>, id: u64, text: &str) -> SubmissionTicket {
    submit(
        runtime,
        id,
        AgentRequest::Input {
            prompt: PromptInput::text(text),
        },
        Target::BindingOnly,
        None,
        None,
    )
}
fn route(runtime: &Probe<'_>, id: u64, model: &str, effort: &str) {
    submit(
        runtime,
        id,
        AgentRequest::ModelSet {
            provider: "fixture".into(),
            model: model.into(),
            reasoning_effort: Some(effort.into()),
        },
        Target::BindingOnly,
        None,
        None,
    );
}

async fn ready(runtime: &mut Probe<'_>) {
    loop {
        let e = runtime
            .recv()
            .await
            .unwrap_or_else(|| runtime.fail("closed before Ready"));
        match e.kind {
            RuntimeEventKind::Ready(_) => return,
            RuntimeEventKind::Error(e) => panic!("DSH launch failed: {e}"),
            _ => {}
        }
    }
}

async fn next(runtime: &mut Probe<'_>) -> Batch {
    loop {
        let e = runtime
            .recv()
            .await
            .unwrap_or_else(|| runtime.fail("closed before expected batch"));
        match e.kind {
            RuntimeEventKind::Operations(batch) => return batch,
            RuntimeEventKind::Error(e) => runtime.fail(&format!("failed: {e}")),
            _ => {}
        }
    }
}
async fn route_result(runtime: &mut Probe<'_>, operation: u64) -> Fact {
    loop {
        for p in next(runtime).await.facts {
            if p.key.is_some_and(|k| k.operation == OperationId(operation))
                && matches!(p.fact, Fact::RouteConfirmed(_) | Fact::Refused(_))
            {
                return p.fact;
            }
        }
    }
}

fn keyed(b: &Batch, id: u64, test: impl Fn(&Fact) -> bool) -> bool {
    b.facts
        .iter()
        .any(|p| p.key.is_some_and(|k| k.operation.0 == id) && test(&p.fact))
}
fn interaction(f: &Fact) -> Option<&InteractionEvent> {
    match f.as_evidence()? {
        RuntimeEventKind::Agent(AgentEvent::Interaction(e)) => Some(e),
        _ => None,
    }
}
fn timeline(f: &Fact) -> Option<&TimelineFact> {
    match f.as_evidence()? {
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(r))) => Some(&r.fact),
        _ => None,
    }
}

async fn observed_answer(runtime: &mut Probe<'_>, id: u64, expected: &str, stop: &str) {
    let mut text = String::new();
    let mut admitted = 0;
    let mut ended = false;
    let mut finished = false;
    loop {
        let batch = next(runtime).await;
        for p in batch
            .facts
            .iter()
            .filter(|p| p.key.is_some_and(|k| k.operation.0 == id))
        {
            if let Fact::Refused(refusal) = &p.fact {
                runtime.fail(&format!("unexpected refusal for prompt {id}: {refusal:?}"));
            }
            match timeline(&p.fact) {
                Some(TimelineFact::AssistantMessage { text: part, .. }) => text.push_str(part),
                Some(TimelineFact::TurnEnd { reason, .. }) => {
                    assert_eq!(reason.as_deref(), Some(stop));
                    ended = true;
                }
                Some(TimelineFact::RunFinished) => {
                    assert!(ended && !finished);
                    finished = true;
                }
                _ => {}
            }
            match interaction(&p.fact) {
                Some(InteractionEvent::PromptAdmission { .. }) => admitted += 1,
                Some(InteractionEvent::PromptSettlement {
                    confirmed: true, ..
                }) => {
                    assert!(finished);
                    assert_eq!(admitted, 1);
                    assert_eq!(text, expected);
                    return;
                }
                _ => {}
            }
        }
    }
}

async fn approvals(runtime: &mut Probe<'_>) {
    // This peer checks the exact wire selection, terminal/duplicate denials and
    // a changed opaque callback with a different cwd than the announcement.
    runtime.phase("fixture approvals and recovery settlement", 8);
    input(runtime, 1, "recovery");
    let mut reviews = std::collections::HashSet::new();
    let mut written = [false; 3];
    let mut settled = false;
    while !(settled && written.iter().all(|&seen| seen)) {
        for p in next(runtime).await.facts {
            let Some(key) = p.key else { continue };
            match &p.fact {
                Fact::ReplyWritten => {
                    let index = key.operation.0.checked_sub(2).unwrap() as usize;
                    assert!(index < reviews.len() && !std::mem::replace(&mut written[index], true));
                }
                Fact::Refused(reason) => runtime.fail(&format!(
                    "operation {:?} refused: {reason:?}",
                    key.operation
                )),
                _ => {}
            }
            match interaction(&p.fact) {
                Some(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                }) => {
                    assert_eq!(key.operation, OperationId(1));
                    assert!(reviews.insert(review.key.request_id.clone()));
                    assert!(reviews.len() <= written.len());
                    if review.fields.iter().any(|f| f.value == "different") {
                        assert_eq!(
                            review.automation,
                            Some(e_runtime::ToolOperation::CurrentRequestOnly)
                        );
                    }
                    let decision = DecisionKey {
                        owner: key,
                        kind: DecisionKind::Tool,
                        request: review.key.request_id.clone(),
                    };
                    submit(
                        runtime,
                        reviews.len() as u64 + 1,
                        AgentRequest::DecideApproval {
                            key: review.key.clone(),
                            decision: ApprovalDecision::Approve,
                        },
                        Target::Run(key.run.unwrap()),
                        Some(Scope::Decision(decision)),
                        None,
                    );
                }
                Some(InteractionEvent::PromptSettlement {
                    confirmed: true, ..
                }) => {
                    assert_eq!(key.operation, OperationId(1));
                    assert_eq!(reviews.len(), 3);
                    assert!(!std::mem::replace(&mut settled, true));
                }
                _ => {}
            }
        }
    }
}

pub(super) async fn fixture() {
    let root = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let cwd = root.path().join("approval");
    fs::create_dir(&cwd).unwrap();
    // Do not start live ingress until both lanes have been filled. This uses
    // the real ACP handshake, not the executor's scheduling as a barrier.
    fs::write(cwd.join("hold-session-new"), []).unwrap();
    let mut runtime = Probe::open(&cwd, exe.clone());
    wait_for_file(&cwd, "session-new-held", "ready").await;
    let queued = input(&runtime, 101, "revoked before ingress");
    submit(
        &runtime,
        102,
        AgentRequest::Interrupt,
        Target::Prompt(OperationId(101)),
        None,
        Some(queued.clone()),
    );
    assert!(
        queued.pending(),
        "ordinary ingress opened before startup release"
    );
    fs::write(cwd.join("release-session-new"), []).unwrap();
    ready(&mut runtime).await;
    runtime.phase("pre-ingress prompt and stop receipts", 5);
    let mut receipts = [false; 2];
    while !receipts.iter().all(|&seen| seen) {
        for p in next(&mut runtime).await.facts {
            let key = p.key.expect("pre-ingress refusal must be keyed");
            let offset = match (key.operation.0, &p.fact) {
                (101, Fact::Refused(Refusal::Failed(e)))
                    if e.kind == RuntimeErrorKind::Rejected =>
                {
                    0
                }
                (
                    102,
                    Fact::Refused(Refusal::Unavailable {
                        reason: HoldReason::NoForeground,
                        observed_revision: 0,
                    }),
                ) => 1,
                _ => panic!("unexpected pre-ingress projection: {p:?}"),
            };
            assert_eq!(
                key,
                Attempt {
                    binding: BINDING,
                    operation: OperationId(101 + offset as u64),
                    run: None
                }
            );
            assert!(!std::mem::replace(&mut receipts[offset], true));
        }
    }
    assert!(!queued.pending());
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\n"
    );
    approvals(&mut runtime).await;
    runtime.phase("fixture follow-up answer", 5);
    input(&runtime, 5, "follow-up");
    observed_answer(&mut runtime, 5, "answer-follow-up", "end_turn").await;
    runtime.phase("idle approval fixture shutdown", 8);
    runtime.runtime.request_shutdown();
    runtime.join().await.unwrap();
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nrecovery\nfollow-up\n"
    );

    let cwd = root.path().join("routes");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("model-selection"), []).unwrap();
    let mut runtime = Probe::open(&cwd, exe.clone());
    ready(&mut runtime).await;
    runtime.phase("route setter confirmation", 5);
    route(&runtime, 1, "family/selected", "high");
    let confirmation = route_result(&mut runtime, 1).await;
    assert!(
        matches!(&confirmation, Fact::RouteConfirmed(r) if r.model == "family/selected" && r.reasoning_effort.as_deref() == Some("high")),
        "{confirmation:?}"
    );
    runtime.phase("routed answer", 5);
    input(&runtime, 2, "route-first");
    observed_answer(&mut runtime, 2, "route-first", "end_turn").await;
    input(&runtime, 3, "route-refused");
    observed_answer(&mut runtime, 3, "route-refused", "refusal").await;
    runtime.phase(
        "mismatched effort holds dependent input until explicit shutdown",
        8,
    );
    route(&runtime, 4, "family/selected", "max");
    let refusal = route_result(&mut runtime, 4).await;
    assert!(
        matches!(refusal, Fact::Refused(Refusal::Uncertain(_))),
        "{refusal:?}"
    );
    input(&runtime, 5, "must-not-dispatch");
    assert!(matches!(
        route_result(&mut runtime, 5).await,
        Fact::Refused(_)
    ));
    runtime.runtime.request_shutdown();
    assert!(runtime.join().await.is_err());
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nroute-first\nroute-refused\n"
    );
    while let Some(event) = runtime.recv().await {
        if let RuntimeEventKind::Operations(b) = event.kind {
            assert!(!keyed(&b, 4, |f| matches!(f, Fact::RouteConfirmed(_))));
        }
    }

    for matched in [false, true] {
        let cwd = root.path().join(if matched {
            "cancel-early"
        } else {
            "unowned-cancel"
        });
        fs::create_dir(&cwd).unwrap();
        if cfg!(windows) && matched {
            fs::write(cwd.join("dispatch-tree"), []).unwrap();
        }
        let mut runtime = Probe::open(&cwd, exe.clone());
        ready(&mut runtime).await;
        runtime.phase("prompt delivery before interrupt", 8);
        let ticket = input(
            &runtime,
            1,
            if matched {
                "cancel-early"
            } else {
                "unowned-cancel"
            },
        );
        if matched {
            // The native peer confirms it read the prompt, but sends no admission.
            wait_for_file(&cwd, "acp-fixture.log", "cancel-early").await;
            if cfg!(windows) {
                wait_for_file(&cwd, "descendant-ready", "ready").await;
                assert!(!descendant_released(&cwd));
            }
        } else {
            while !keyed(&next(&mut runtime).await, 1, |f| {
                matches!(
                    interaction(f),
                    Some(InteractionEvent::PromptAdmission { .. })
                )
            }) {}
        }
        runtime.phase("keyed cancellation and process-tree cleanup", 18);
        submit(
            &runtime,
            2,
            AgentRequest::Interrupt,
            Target::Prompt(OperationId(1)),
            None,
            Some(ticket),
        );
        fs::write(cwd.join("release-cancel"), []).unwrap();
        let mut receipt = false;
        let mut end = false;
        let mut settlement = false;
        while let Some(e) = runtime.recv().await {
            match e.kind {
                RuntimeEventKind::Operations(b) => {
                    let mut this_batch = false;
                    for p in b.facts {
                        if p.key.is_none_or(|k| k.operation != OperationId(1)) {
                            continue;
                        }
                        if matches!(
                            p.fact.as_evidence(),
                            Some(RuntimeEventKind::PromptCancelled { .. })
                        ) {
                            assert!(matched && !receipt && !end && !settlement);
                            assert!(descendant_released(&cwd));
                            receipt = true;
                            this_batch = true;
                        }
                        if matches!(timeline(&p.fact), Some(TimelineFact::TurnEnd { reason, .. }) if reason.as_deref() == Some("cancelled"))
                        {
                            assert!(this_batch && !end);
                            end = true;
                        }
                        if matches!(
                            interaction(&p.fact),
                            Some(InteractionEvent::PromptSettlement {
                                confirmed: true,
                                ..
                            })
                        ) {
                            assert!(this_batch && end && !settlement);
                            settlement = true;
                        }
                        if matched {
                            assert!(!matches!(
                                interaction(&p.fact),
                                Some(InteractionEvent::PromptAdmission { .. })
                            ));
                        }
                    }
                }
                RuntimeEventKind::Error(e) if cfg!(unix) => {
                    assert_eq!(e.kind, RuntimeErrorKind::CleanupUnconfirmed)
                }
                _ => {}
            }
        }
        let exit = runtime.join().await;
        let verified = cfg!(windows) && matched;
        assert_eq!(exit.is_ok(), verified, "{exit:?}");
        assert_eq!((receipt, end, settlement), (verified, verified, verified));
    }
}

async fn wait_for_file(cwd: &Path, file: &str, text: &str) {
    timeout(Duration::from_secs(25), async {
        while !fs::read_to_string(cwd.join(file)).is_ok_and(|s| s.contains(text)) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing fixture signal {file}"));
}

pub(super) fn spawn_descendant() {
    std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--dispatch-descendant")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
}

pub(super) fn descendant() -> ExitCode {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _lock = OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open("descendant-lock")
            .unwrap();
        fs::write("descendant-ready", "ready").unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }
    ExitCode::SUCCESS
}

fn descendant_released(cwd: &Path) -> bool {
    #[cfg(windows)]
    {
        fs::File::open(cwd.join("descendant-lock")).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = cwd;
        true
    }
}

pub(super) async fn native() {
    let launcher =
        std::env::var_os("E_TEST_DSH_LAUNCHER").expect("set E_TEST_DSH_LAUNCHER to DSH lib/bin.js");
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/probe-dsh-acp.py");
    let mut harness = Command::new("python")
        .arg(helper)
        .arg(&launcher)
        .arg("--serve-fixture")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut from_harness = BufReader::new(harness.stdout.take().unwrap()).lines();
    let fixture: Value =
        serde_json::from_str(&from_harness.next_line().await.unwrap().unwrap()).unwrap();
    let cwd = Path::new(fixture["cwd"].as_str().unwrap());
    let base = fixture["baseUrl"].as_str().unwrap();
    assert!(base.starts_with("http://127.0.0.1:"));
    #[cfg(windows)]
    let shim = cwd.join("dsh-test.cmd");
    #[cfg(not(windows))]
    let shim = cwd.join("dsh-test.sh");
    #[cfg(windows)]
    fs::write(
        &shim,
        "@echo off\r\n\"%E_TEST_DSH_NODE%\" \"%E_TEST_DSH_SCRIPT%\" %*\r\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &shim,
            "#!/bin/sh\nexec \"$E_TEST_DSH_NODE\" \"$E_TEST_DSH_SCRIPT\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut worker = isolated_child(&std::env::current_exe().unwrap());
    worker
        .arg("--dispatch-native-worker")
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env("E_TEST_DSH_NODE", fixture["node"].as_str().unwrap())
        .env("E_TEST_DSH_SCRIPT", fixture["launcher"].as_str().unwrap())
        .env("EAGENT_DSH_ACP_EXECUTABLE", shim)
        .env("DSH_HOME", cwd.join("home"))
        .env("HOME", cwd)
        .env("USERPROFILE", cwd)
        .env("APPDATA", cwd.join("appdata"))
        .env("LOCALAPPDATA", cwd.join("localappdata"))
        .env("XDG_CONFIG_HOME", cwd.join("xdg"))
        .env("DEEPSEEK_BASE_URL", base)
        .env("DEEPSEEK_API_KEY", "sk-local-acp-probe")
        .env("NODE_USE_ENV_PROXY", "1")
        .env("HTTP_PROXY", base)
        .env("HTTPS_PROXY", base)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("DSH_TELEMETRY_DISABLED", "1")
        .env("DSH_PERMISSION_MODE", "workspace-write");
    let mut worker = worker.spawn().unwrap();
    let mut progress = BufReader::new(worker.stdout.take().unwrap()).lines();
    for (expected, seconds) in [
        ("ready", 21),
        ("review", 13),
        ("approved", 13),
        ("follow-up", 13),
    ] {
        let stage = timeout(Duration::from_secs(seconds), progress.next_line()).await;
        if !matches!(&stage, Ok(Ok(Some(stage))) if stage == expected) {
            harness
                .stdin
                .as_mut()
                .unwrap()
                .write_all(b"progress\n")
                .await
                .unwrap();
            let model = timeout(Duration::from_secs(1), from_harness.next_line()).await;
            panic!("installed DSH worker did not reach {expected}: {stage:?}; loopback requests: {model:?}");
        }
    }
    harness
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"wait-slow\n")
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(10), from_harness.next_line())
            .await
            .expect("loopback did not report the in-flight cancellation request")
            .unwrap()
            .as_deref(),
        Some("true")
    );
    worker
        .stdin
        .take()
        .unwrap()
        .write_all(b"stop\n")
        .await
        .unwrap();
    assert!(timeout(Duration::from_secs(20), worker.wait())
        .await
        .expect("native DSH worker did not exit after cancellation")
        .unwrap()
        .success());
    drop(harness.stdin.take());
    assert!(harness.wait().await.unwrap().success());
}

pub(super) async fn native_worker() {
    let cwd = std::env::current_dir().unwrap();
    let mut runtime = Probe::open(&cwd, e_adapter_dsh::configured_executable().unwrap());
    ready(&mut runtime).await;
    println!("ready");
    runtime.phase("installed DSH permission request", 12);
    input(&runtime, 1, "probe-approval");
    let (owner, review) = loop {
        let batch = next(&mut runtime).await;
        if let Some(review) = batch
            .facts
            .into_iter()
            .find_map(|p| match interaction(&p.fact) {
                Some(InteractionEvent::Approval {
                    review: Some(r), ..
                }) if p.key.is_some_and(|k| k.operation == OperationId(1)) => {
                    Some((p.key.unwrap(), r.clone()))
                }
                _ => None,
            })
        {
            break review;
        }
    };
    assert!(review
        .fields
        .iter()
        .any(|f| f.value.contains("approval-fixture-only")));
    println!("review");
    let key = DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: review.key.request_id.clone(),
    };
    submit(
        &runtime,
        2,
        AgentRequest::DecideApproval {
            key: review.key.clone(),
            decision: ApprovalDecision::Approve,
        },
        Target::Run(owner.run.unwrap()),
        Some(Scope::Decision(key)),
        None,
    );
    runtime.phase("installed DSH approval flush and settlement", 12);
    let mut written = false;
    let mut tool_succeeded = false;
    let mut answer = String::new();
    let mut settled = false;
    while !(written && settled) {
        let b = next(&mut runtime).await;
        assert!(
            !keyed(&b, 2, |f| matches!(f, Fact::Refused(_))),
            "native DSH rejected the scoped decision: {b:?}"
        );
        if keyed(&b, 2, |f| matches!(f, Fact::ReplyWritten)) {
            assert!(!std::mem::replace(&mut written, true));
        }
        tool_succeeded |= keyed(&b, 1, |f| {
            matches!(
                timeline(f),
                Some(TimelineFact::ToolResult {
                    activity_id,
                    state: e_runtime::agent::ActivityState::Success,
                    ..
                }) if activity_id == "toolu_probe_approval"
            )
        });
        for p in &b.facts {
            if p.key == Some(owner) {
                if let Some(TimelineFact::AssistantMessage { text, .. }) = timeline(&p.fact) {
                    answer.push_str(text);
                }
            }
        }
        settled |= keyed(&b, 1, |f| {
            matches!(
                interaction(f),
                Some(InteractionEvent::PromptSettlement {
                    confirmed: true,
                    ..
                })
            )
        });
    }
    assert!(
        tool_succeeded,
        "native DSH did not run the approved one-time fixture tool"
    );
    assert_eq!(answer, "reply probe-approval");
    println!("approved");
    runtime.phase("installed DSH follow-up answer", 12);
    input(&runtime, 3, "probe-second");
    observed_answer(&mut runtime, 3, "reply probe-second", "end_turn").await;
    println!("follow-up");
    let ticket = input(&runtime, 4, "probe-cancel");
    let signal = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        timeout(Duration::from_secs(12), signal)
            .await
            .expect("parent did not confirm the in-flight loopback request")
            .unwrap()
            .trim_end(),
        "stop"
    );
    runtime.phase("installed DSH cancellation and cleanup", 18);
    submit(
        &runtime,
        5,
        AgentRequest::Interrupt,
        Target::Prompt(OperationId(4)),
        None,
        Some(ticket),
    );
    let mut receipt = false;
    while let Some(event) = runtime.recv().await {
        if let RuntimeEventKind::Operations(b) = event.kind {
            receipt |= keyed(&b, 4, |f| {
                matches!(
                    f.as_evidence(),
                    Some(RuntimeEventKind::PromptCancelled { .. })
                )
            });
        }
    }
    let exit = runtime.join().await;
    if cfg!(windows) {
        exit.unwrap();
        assert!(receipt, "missing verified native cancellation receipt");
    } else {
        assert_eq!(exit.unwrap_err().kind, RuntimeErrorKind::CleanupUnconfirmed);
        assert!(!receipt);
    }
}
