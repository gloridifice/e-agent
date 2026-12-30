use super::*;
use e_runtime::{
    operation::{
        Attempt, DecisionKey, DecisionKind, Fact, HoldReason, Refusal, Revoker, Scope, Target,
    },
    AgentRequest as A, CommandEnvelope, LaunchRequest, ObservationLink, OperationId as Id,
    PromptInput, RuntimeCommand, RuntimeErrorKind, RuntimeEventKind as E, RuntimeHandle,
};
use e_server::composition::claude::ClaudeFactory;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

pub(super) async fn run(args: &[String]) {
    match args {
        [flag] if flag == "--dispatch" => {
            let root = tempfile::tempdir().unwrap();
            let mut command = isolated(&env::current_exe().unwrap(), root.path());
            assert!(command
                .arg("--dispatch-fixture")
                .env("CLAUDE_FIXTURE_VERSION", "2.1.330")
                .status()
                .await
                .unwrap()
                .success());
        }
        [flag] if flag == "--dispatch-fixture" => fixture().await,
        [flag, binary] if flag == "--dispatch-real" => {
            let root = tempfile::tempdir().unwrap();
            let mut gateway = gateway::Gateway::start(root.path()).await;
            let mut command = isolated(&env::current_exe().unwrap(), root.path());
            gateway.configure(&mut command);
            let status = command
                .args(["--dispatch-loopback", binary])
                .env("ANTHROPIC_API_KEY", "synthetic-loopback-key")
                .status()
                .await
                .unwrap();
            assert!(status.success());
            assert_eq!(*gateway.write, root.path().join("native-review.txt"));
            assert!(gateway.write.is_file());
            let mut requests = Vec::new();
            while let Ok((step, _)) = gateway.requests.try_recv() {
                requests.push(step);
            }
            assert_eq!(requests, [1, 2, 4, 5]);
        }
        [flag, binary] if flag == "--dispatch-loopback" => native(binary.into()).await,
        _ => panic!("unknown dispatch check"),
    }
}

fn worker(cwd: PathBuf, executable: PathBuf) -> RuntimeHandle {
    ClaudeFactory {
        executable: Some(executable),
    }
    .open_dispatch(LaunchRequest {
        binding: Binding {
            instance: 20,
            epoch: 1,
        },
        cwd,
        continuation: None,
        initial_route: None,
        execution: Default::default(),
        policy: Default::default(),
        host_tools: vec![],
        host_mcp: None,
        system_guidance: vec![],
    })
    .unwrap()
}
fn request(id: u64, request: A) -> CommandEnvelope {
    CommandEnvelope {
        operation: Id(id),
        command: RuntimeCommand::Agent(request),
    }
}
fn send(worker: &RuntimeHandle, id: u64, r: A) {
    worker.command_sender().try_send(request(id, r)).unwrap();
}
fn text_input(worker: &RuntimeHandle, id: u64, text: &str) {
    send(
        worker,
        id,
        A::Input {
            prompt: PromptInput::text(text),
        },
    );
}
async fn ready(worker: &mut RuntimeHandle) {
    while !matches!(
        timeout(WAIT, worker.recv()).await.unwrap().unwrap().kind,
        E::Ready(_)
    ) {}
}
async fn batch(worker: &mut RuntimeHandle) -> e_runtime::operation::Batch {
    let event = timeout(WAIT, worker.recv())
        .await
        .expect("waiting for batch")
        .expect("worker exited");
    let E::Operations(batch) = event.kind else {
        panic!("unexpected event {:?}", event.kind)
    };
    batch
}
async fn find<T>(worker: &mut RuntimeHandle, mut f: impl FnMut(Attempt, &Fact) -> Option<T>) -> T {
    loop {
        let batch = batch(worker).await;
        for p in &batch.facts {
            if let Some(value) = p.key.and_then(|key| f(key, &p.fact)) {
                return value;
            }
        }
    }
}
fn review(fact: &Fact) -> Option<ApprovalReview> {
    match fact.as_evidence()? {
        E::Agent(AgentEvent::Interaction(InteractionEvent::Approval { review, .. })) => {
            review.clone()
        }
        _ => None,
    }
}
fn decide(
    worker: &RuntimeHandle,
    id: u64,
    owner: Attempt,
    review: ApprovalReview,
    kind: DecisionKind,
) {
    let (_, witness) = Revoker::issue(
        owner.binding,
        Id(id),
        Scope::Decision(DecisionKey {
            owner,
            kind,
            request: review.key.request_id.clone(),
        }),
    );
    worker
        .command_sender()
        .try_submit(
            request(
                id,
                A::DecideApproval {
                    key: review.key,
                    decision: ApprovalDecision::Approve,
                },
            ),
            Target::Run(owner.run.unwrap()),
            Some(witness),
            None,
        )
        .unwrap();
}
fn is_settlement(f: &Fact) -> bool {
    matches!(
        f.as_evidence(),
        Some(E::Agent(AgentEvent::Interaction(
            InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            }
        )))
    )
}
async fn settle(worker: &mut RuntimeHandle, id: u64) {
    loop {
        let batch = batch(worker).await;
        if batch
            .facts
            .iter()
            .any(|p| p.key.is_some_and(|k| k.operation == Id(id)) && is_settlement(&p.fact))
        {
            assert!(batch.facts.iter().any(|p| matches!(
                p.fact.as_evidence(),
                Some(E::Agent(AgentEvent::Session(SessionEvent::Status(
                    AgentStatus::Idle
                ))))
            )));
            return;
        }
    }
}
async fn file(path: &Path) {
    timeout(WAIT, async {
        while !path.is_file() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("native peer marker");
}
fn route() -> A {
    A::ModelSet {
        provider: "claude".into(),
        model: "fixture-exact".into(),
        reasoning_effort: Some("low".into()),
    }
}

const UNSETTLED: [&str; 3] = ["wrong-uuid", "open-tool", "missing-lifecycle"];

async fn fixture() {
    let root = env::current_dir().unwrap();
    let cwd = root.join("dispatch-sdk");
    fs::create_dir(&cwd).unwrap();
    let exe = env::current_exe().unwrap();
    let mut w = worker(cwd.clone(), exe.clone());
    ready(&mut w).await;
    send(&w, 1, route());
    file(&cwd.join("setter-held")).await;
    text_input(&w, 2, "never on the wire");
    find(&mut w, |key, fact| {
        (key.operation == Id(2)
            && matches!(
                fact,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::RouteBusy,
                    ..
                })
            ))
        .then_some(())
    })
    .await;
    fs::write(cwd.join("release-setter"), []).unwrap();
    find(&mut w, |key, fact| match fact {
        Fact::RouteConfirmed(route)
            if key.operation == Id(1)
                && route.model == "fixture-exact"
                && route.reasoning_effort.as_deref() == Some("low") =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    text_input(&w, 3, "owned SDK permission");
    let (owner, pending) = find(&mut w, |k, f| Some((k, review(f)?))).await;
    assert_eq!(owner.operation, Id(3));
    assert_eq!(pending.fields[0].value, "UnfamiliarTool");
    send(
        &w,
        4,
        A::Steer {
            prompt: PromptInput::text("never steered"),
        },
    );
    find(&mut w, |k, f| {
        (k.operation == Id(4) && matches!(f, Fact::Refused(Refusal::Unsupported))).then_some(())
    })
    .await;
    decide(&w, 5, owner, pending.clone(), DecisionKind::Confirmation);
    find(&mut w, |k, f| {
        (k.operation == Id(5) && matches!(f, Fact::Refused(Refusal::Failed(_)))).then_some(())
    })
    .await;
    decide(&w, 6, owner, pending, DecisionKind::Tool);
    find(&mut w, |k, f| {
        (k.operation == Id(6) && matches!(f, Fact::ReplyWritten)).then_some(())
    })
    .await;
    file(&cwd.join("result-held")).await;
    text_input(&w, 7, "blocked by missing lifecycle");
    find(&mut w, |k, f| {
        (k.operation == Id(7) && matches!(f, Fact::Refused(Refusal::Unavailable { .. })))
            .then_some(())
    })
    .await;
    fs::write(cwd.join("release-lifecycle"), []).unwrap();
    settle(&mut w, 3).await;

    text_input(&w, 8, "stop before SDK replay");
    file(&cwd.join("pre-replay")).await;
    w.command_sender()
        .try_interrupt(Id(9), Target::Prompt(Id(8)))
        .unwrap();
    file(&cwd.join("stop-before-ack")).await;
    fs::write(cwd.join("release-ack"), []).unwrap();
    settle(&mut w, 8).await;
    text_input(&w, 10, "follow-up SDK turn");
    settle(&mut w, 10).await;
    assert_eq!(
        fs::read_to_string(cwd.join("wire-prompts")).unwrap(),
        "owned SDK permission\nstop before SDK replay\nfollow-up SDK turn\n"
    );
    w.shutdown().await.unwrap();

    let cwd = root.join("dispatch-sdk-bad-effort");
    fs::create_dir(&cwd).unwrap();
    let mut w = worker(cwd.clone(), exe.clone());
    ready(&mut w).await;
    fs::write(cwd.join("release-setter"), []).unwrap();
    send(&w, 1, route());
    find(&mut w, |k, f| {
        (k.operation == Id(1) && matches!(f, Fact::Refused(Refusal::Uncertain(_)))).then_some(())
    })
    .await;
    assert!(!cwd.join("wire-prompts").exists());
    assert!(w.shutdown().await.is_err());

    for scenario in UNSETTLED {
        let cwd = root.join(format!("dispatch-sdk-{scenario}"));
        fs::create_dir(&cwd).unwrap();
        let mut w = worker(cwd.clone(), exe.clone());
        ready(&mut w).await;
        text_input(&w, 1, scenario);
        // The denial round trip fences the result before we try a dependent send.
        file(&cwd.join("post-result-denied")).await;
        text_input(&w, 2, "must not follow an unsettled turn");
        let mut admissions = 0;
        let mut refused = false;
        while let Some(ev) = timeout(WAIT, w.recv()).await.expect(scenario) {
            let E::Operations(batch) = ev.kind else {
                continue;
            };
            for p in batch.facts {
                assert!(!is_settlement(&p.fact), "{scenario}");
                match p.fact.as_evidence() {
                    Some(E::Agent(AgentEvent::Interaction(
                        InteractionEvent::PromptAdmission { .. },
                    ))) => admissions += 1,
                    Some(E::Agent(AgentEvent::Session(SessionEvent::Status(
                        AgentStatus::Idle,
                    )))) => panic!("{scenario}: premature idle"),
                    _ => {}
                }
                if p.key.is_some_and(|k| k.operation == Id(2)) {
                    let Fact::Refused(Refusal::Unavailable {
                        reason: HoldReason::Busy,
                        ..
                    }) = p.fact
                    else {
                        panic!("{scenario}: expected a busy refusal, got {:?}", p.fact);
                    };
                    assert!(!refused, "{scenario}: duplicate refusal");
                    refused = true;
                    w.request_shutdown();
                }
            }
        }
        assert!(
            refused,
            "{scenario}: worker exited before explicit shutdown"
        );
        assert_eq!(
            admissions,
            usize::from(scenario != "wrong-uuid"),
            "{scenario}"
        );
        assert_eq!(
            w.join().await.unwrap_err().kind,
            RuntimeErrorKind::Uncertain
        );
        assert_eq!(
            w.observation_health().borrow().link,
            ObservationLink::Stopped
        );
        assert_eq!(
            fs::read_to_string(cwd.join("wire-prompts")).unwrap(),
            format!("{scenario}\n")
        );
    }
    println!("Claude dispatch peer: exact route, in-flight refusal, keyed grants, SDK lifecycle, pre-replay stop and recovery");
}

async fn native(executable: PathBuf) {
    let cwd = env::current_dir().unwrap();
    fs::create_dir(cwd.join(".claude")).unwrap();
    fs::write(
        cwd.join(".claude/settings.json"),
        br#"{"permissions":{"defaultMode":"default"}}"#,
    )
    .unwrap();
    let mut w = worker(cwd.clone(), executable);
    ready(&mut w).await;
    text_input(&w, 1, "loopback native review");
    let (owner, pending) = find(&mut w, |k, f| Some((k, review(f)?))).await;
    assert!(pending
        .fields
        .iter()
        .any(|f| f.value.contains("native-review.txt")));
    decide(&w, 2, owner, pending, DecisionKind::Tool);
    find(&mut w, |k, f| {
        (k.operation == Id(2) && matches!(f, Fact::ReplyWritten)).then_some(())
    })
    .await;
    settle(&mut w, 1).await;
    assert!(cwd.join("native-review.txt").exists());
    send(
        &w,
        3,
        A::ModelSet {
            provider: "claude".into(),
            model: gateway::SECOND_MODEL.into(),
            reasoning_effort: None,
        },
    );
    find(&mut w, |k, f| {
        (k.operation == Id(3)
            && matches!(f, Fact::RouteConfirmed(route) if route.model == gateway::SECOND_MODEL))
        .then_some(())
    })
    .await;
    text_input(&w, 4, "loopback interrupt now");
    find(&mut w, |k, f| match f.as_evidence()? {
        E::Agent(AgentEvent::Timeline(TimelineEvent::Append(row))) if k.operation == Id(4)
            && matches!(&row.fact, TimelineFact::AssistantChunk {text, ..} if text == "loopback output 4") => Some(()),
        _ => None,
    }).await;
    w.command_sender()
        .try_interrupt(Id(5), Target::Prompt(Id(4)))
        .unwrap();
    settle(&mut w, 4).await;
    text_input(&w, 6, "loopback continue successfully");
    settle(&mut w, 6).await;
    w.shutdown().await.unwrap();
    println!("Installed Claude dispatch: authorized one-time native file write, interruption and follow-up on loopback");
}

pub(super) fn peer(session: &str, cwd: &Path) {
    let emit = |mut v: Value| {
        if !matches!(
            v["type"].as_str(),
            Some("control_response" | "control_request")
        ) {
            v["session_id"] = json!(session);
        }
        println!("{v}");
        io::stdout().flush().unwrap();
    };
    let ack = |id: &Value, value: Value| {
        emit(
            json!({"type":"control_response","response":{"request_id":id,"subtype":"success","response":value}}),
        )
    };
    let notice = || {
        emit(
            json!({"type":"user","uuid":"native-local-1","isReplay":true,"message":{"role":"user","content":"<local-command-stdout>Set model to `fixture-alias (fixture-exact)`</local-command-stdout>"}}),
        )
    };
    let result = |id: &Value, terminal: &str| {
        emit(
            json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":terminal,"user_message_uuid":id}),
        )
    };
    let lifecycle = |id: &Value, state: &str| {
        emit(json!({"type":"command_lifecycle","command_uuid":id,"state":state}))
    };
    let wait = |name: &str| {
        let until = std::time::Instant::now() + Duration::from_secs(6);
        while !cwd.join(name).exists() {
            assert!(std::time::Instant::now() < until, "missing {name}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let log = |text: &str| {
        writeln!(
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(cwd.join("wire-prompts"))
                .unwrap(),
            "{text}"
        )
        .unwrap()
    };
    let mut current = "fixture-default";
    let mut effort = "high";
    let mut pending_route = None;
    let mut last_prompt = Value::Null;
    let mut grants = 0;
    let mut question_denied = false;
    let arguments = json!({"path":cwd.parent(),"opaque":{"data":"untouched"}});
    let announce = |blocks: Value| {
        emit(json!({"type":"assistant","message":{"id":"turn-message","content":blocks}}))
    };
    let call = |id: &str, tool_id: &str, name: &str, input: &Value| {
        emit(
            json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool","tool_use_id":tool_id,"tool_name":name,"input":input}}),
        )
    };
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let msg: Value = serde_json::from_str(&line).unwrap();
        let id = &msg["request_id"];
        match (
            msg["type"].as_str().unwrap(),
            msg["request"]["subtype"].as_str(),
        ) {
            ("control_request", Some("initialize")) => ack(
                id,
                json!({"claude_code_version":"2.1.330","session_state":"idle","models":[{"value":"fixture-default","resolvedModel":"fixture-default"},{"value":"fixture-alias","resolvedModel":"fixture-exact","supportsEffort":true,"supportedEffortLevels":["low","high"]}]}),
            ),
            ("control_request", Some("get_settings")) => {
                ack(id, json!({"applied":{"model":current,"effort":effort}}));
                emit(json!({"type":"system","subtype":"unknown_progress"}));
            }
            ("control_request", Some("set_model")) => {
                emit(json!({"type":"unknown_notice"}));
                emit(json!({"type":"system","subtype":"unknown_progress"}));
                assert_eq!(msg["request"]["model"], "fixture-alias");
                assert!(pending_route.replace(id.clone()).is_none());
                current = "fixture-exact";
                notice();
                ack(&json!("foreign-control-id"), json!({"model":"wrong"}));
                emit(
                    json!({"type":"control_request","request_id":"setter-call","request":{"subtype":"authentication"}}),
                );
            }
            ("control_response", _) if msg["response"]["request_id"] == "setter-call" => {
                assert_eq!(msg["response"]["response"]["behavior"], "deny");
                fs::write(cwd.join("setter-held"), []).unwrap();
                wait("release-setter");
                let id = pending_route.take().unwrap();
                ack(&id, json!({"model":current}));
                notice();
                ack(&id, json!({"model":"duplicate must not win"}));
            }
            ("control_request", Some("apply_flag_settings")) => {
                assert_eq!(msg["request"]["settings"]["effortLevel"], "low");
                if !cwd.ends_with("dispatch-sdk-bad-effort") {
                    effort = "low";
                }
                ack(id, json!({}));
            }
            ("user", None) => {
                let text = msg["message"]["content"].as_str().unwrap();
                log(text);
                emit(
                    json!({"type":"system","subtype":"init","model":current,"cwd":cwd,"claude_code_version":"2.1.330","tools":[],"mcp_servers":[]}),
                );
                last_prompt = json!({"type":"user","uuid":msg["uuid"],"isReplay":true,"message":msg["message"]});
                if text == "stop before SDK replay" {
                    fs::write(cwd.join("pre-replay"), []).unwrap();
                    continue;
                }
                if text == "wrong-uuid" {
                    last_prompt["uuid"] = json!("foreign");
                }
                emit(last_prompt.clone());
                match text {
                    "owned SDK permission" => {
                        announce(json!([
                            {"type":"tool_use","id":"native-child","name":"Agent","input":{}},
                            {"type":"tool_use","id":"question-1","name":"AskUserQuestion","input":{}}
                        ]));
                        emit(json!({"type":"stream_event","event":{"type":"message_stop"}}));
                        emit(
                            json!({"type":"assistant","parent_tool_use_id":"native-child",
                            "message":{"id":"child-message","content":[
                                {"type":"tool_use","id":"opaque-1","name":"UnfamiliarTool","input":arguments}
                            ]}}),
                        );
                        call("opaque-call", "opaque-1", "UnfamiliarTool", &arguments);
                        call("question-call", "question-1", "AskUserQuestion", &json!({}));
                    }
                    "open-tool" => {
                        announce(
                            json!([{"type":"tool_use","id":"left-open","name":"UnfamiliarTool","input":{}}]),
                        );
                        result(&msg["uuid"], "completed");
                        lifecycle(&msg["uuid"], "completed");
                    }
                    "missing-lifecycle" => result(&msg["uuid"], "completed"),
                    "wrong-uuid" | "follow-up SDK turn" => {
                        lifecycle(&msg["uuid"], "completed");
                        result(&msg["uuid"], "completed");
                    }
                    _ => panic!("unapproved write {text}"),
                }
                if UNSETTLED.contains(&text) {
                    emit(
                        json!({"type":"control_request","request_id":"post-result","request":{"subtype":"authentication"}}),
                    );
                }
            }
            ("control_response", _) if msg["response"]["request_id"] == "post-result" => {
                assert_eq!(msg["response"]["response"]["behavior"], "deny");
                fs::write(cwd.join("post-result-denied"), []).unwrap();
            }
            ("control_response", _) => {
                let received = &msg["response"]["response"];
                match msg["response"]["request_id"].as_str().unwrap() {
                    "opaque-call" => {
                        grants += 1;
                        assert_eq!(grants, 1);
                        assert_eq!(
                            received,
                            &json!({"behavior":"allow","updatedInput":arguments})
                        );
                    }
                    "question-call" => {
                        assert!(!question_denied);
                        question_denied = true;
                        assert_eq!(received["behavior"], "deny");
                    }
                    other => panic!("unexpected response {other}"),
                }
                if grants == 1 && question_denied {
                    emit(
                        json!({"type":"user","parent_tool_use_id":"native-child","message":{"role":"user","content":[
                            {"type":"tool_result","tool_use_id":"opaque-1"}
                        ]}}),
                    );
                    emit(json!({"type":"user","message":{"role":"user","content":[
                        {"type":"tool_result","tool_use_id":"native-child"},{"type":"tool_result","tool_use_id":"question-1","is_error":true}
                    ]}}));
                    result(&last_prompt["uuid"], "completed");
                    fs::write(cwd.join("result-held"), []).unwrap();
                    wait("release-lifecycle");
                    lifecycle(&last_prompt["uuid"], "completed");
                }
            }
            ("control_request", Some("interrupt")) => {
                emit(last_prompt.clone());
                result(&last_prompt["uuid"], "aborted_streaming");
                lifecycle(&last_prompt["uuid"], "cancelled");
                fs::write(cwd.join("stop-before-ack"), []).unwrap();
                wait("release-ack");
                ack(id, json!({}));
            }
            _ => panic!("unexpected frame {msg}"),
        }
    }
}
