use e_adapter_cursor::{open_dispatch, Retry};
use e_runtime::{
    agent::{AgentStatus, InteractionEvent, SessionEvent},
    operation::{
        Attempt, DecisionKey, DecisionKind, Fact, HoldReason, Refusal, Revoker, Scope, Target,
    },
    AgentEvent, AgentRequest as A, ApprovalDecision, Binding, CommandEnvelope, LaunchRequest,
    OperationId as Id, PromptInput, RuntimeCommand, RuntimeErrorKind, RuntimeEventKind as E,
    RuntimeHandle,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    process::Command,
    sync::oneshot,
    time::{sleep, timeout},
};

const WAIT: Duration = Duration::from_secs(20);
const SESSION: &str = "dispatch-cursor";

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [acp] if acp == "acp" => peer(false),
        [trust, acp] if trust == "--trust" && acp == "acp" => peer(true),
        [flag, launcher] if flag == "--native-auth-worker" => native_auth(launcher.into()).await,
        [flag, launcher] if flag == "--native-unauthenticated" => {
            let root = tempfile::tempdir().unwrap();
            let mut cmd = Command::new(env::current_exe().unwrap());
            cmd.env_clear().kill_on_drop(true).current_dir(root.path());
            for name in [
                "SYSTEMROOT",
                "WINDIR",
                "SYSTEMDRIVE",
                "COMSPEC",
                "PATH",
                "PATHEXT",
            ] {
                if let Some(value) = env::var_os(name) {
                    cmd.env(name, value);
                }
            }
            for name in [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "TEMP",
                "TMP",
                "CURSOR_CONFIG_DIR",
                "XDG_CONFIG_HOME",
            ] {
                let path = root.path().join(name);
                fs::create_dir(&path).unwrap();
                cmd.env(name, path);
            }
            // The signed-out probe never sends a prompt or approves trust or auth.
            assert!(timeout(
                WAIT * 3,
                cmd.args(["--native-auth-worker", launcher]).status()
            )
            .await
            .unwrap()
            .unwrap()
            .success());
        }
        [] => timeout(WAIT * 5, scenario()).await.unwrap(),
        _ => panic!("unknown dispatch check"),
    }
}

fn open(cwd: &Path, launcher: PathBuf) -> (RuntimeHandle, oneshot::Receiver<Retry>) {
    open_dispatch(
        Some(launcher),
        LaunchRequest {
            binding: Binding {
                instance: 42,
                epoch: 1,
            },
            cwd: cwd.to_owned(),
            continuation: None,
            initial_route: None,
            policy: Default::default(),
            execution: Default::default(),
            host_tools: vec![],
            host_mcp: None,
            system_guidance: vec![],
        },
    )
    .unwrap()
}
fn envelope(id: u64, r: A) -> CommandEnvelope {
    CommandEnvelope {
        operation: Id(id),
        command: RuntimeCommand::Agent(r),
    }
}
fn submit(w: &RuntimeHandle, id: u64, r: A) {
    w.command_sender().try_send(envelope(id, r)).unwrap();
}
fn prompt(w: &RuntimeHandle, id: u64, text: &str) {
    submit(
        w,
        id,
        A::Input {
            prompt: PromptInput::text(text),
        },
    );
}
fn model(w: &RuntimeHandle, id: u64) {
    submit(
        w,
        id,
        A::ModelSet {
            provider: "cursor".into(),
            model: "chosen".into(),
            reasoning_effort: Some("none".into()),
        },
    );
}
async fn next(w: &mut RuntimeHandle) -> E {
    timeout(WAIT, w.recv())
        .await
        .expect("Cursor event timeout")
        .expect("Cursor process retired")
        .kind
}
async fn ready(w: &mut RuntimeHandle) {
    loop {
        match next(w).await {
            E::Ready(_) => return,
            E::Error(e) => panic!("startup {e}"),
            _ => {}
        }
    }
}
async fn file(path: &Path) {
    timeout(WAIT, async {
        while !path.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("native peer marker");
}
async fn find<T>(w: &mut RuntimeHandle, mut f: impl FnMut(Attempt, &Fact) -> Option<T>) -> T {
    loop {
        let E::Operations(batch) = next(w).await else {
            panic!("expected a dispatch batch")
        };
        for p in &batch.facts {
            if let Some(result) = p.key.and_then(|key| f(key, &p.fact)) {
                return result;
            }
        }
    }
}
async fn settle(w: &mut RuntimeHandle, id: u64, review: Option<e_runtime::ApprovalKey>) {
    let mut withdrawn = review.is_none();
    loop {
        let E::Operations(batch) = next(w).await else {
            panic!("expected a dispatch batch")
        };
        for p in &batch.facts {
            match p.fact.as_evidence() {
                Some(E::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn {
                    key,
                }))) if review.as_ref() == Some(key) => {
                    assert!(!withdrawn, "the same stop review was withdrawn twice");
                    withdrawn = true;
                }
                Some(E::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                    ..
                }))) => assert!(withdrawn),
                _ => {}
            }
        }
        if batch.facts.iter().any(|p| {
            p.key.is_some_and(|k| k.operation == Id(id))
                && matches!(
                    p.fact.as_evidence(),
                    Some(E::Agent(AgentEvent::Interaction(
                        InteractionEvent::PromptSettlement {
                            confirmed: true,
                            ..
                        }
                    )))
                )
        }) {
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

async fn scenario() {
    let root = tempfile::tempdir().unwrap();
    let exe = env::current_exe().unwrap();
    // Exercise a noncanonical launch path even when the temp directory has no aliases.
    let cwd = root.path().join(".").join("trust");
    fs::create_dir(&cwd).unwrap();
    let (mut w, retry) = open(&cwd, exe.clone());
    let first = next(&mut w).await;
    assert!(
        matches!(first, E::WorkspaceTrustRequired),
        "expected workspace trust, received {first:?}"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("starts")).unwrap(),
        "ordinary\n"
    );
    assert!(!cwd.join("wire-prompts").exists());
    let proof = retry.await.unwrap().start(&cwd).await.unwrap();
    proof.verify(&cwd).unwrap();
    ready(&mut w).await;
    model(&w, 1);
    file(&cwd.join("route-held")).await;
    prompt(&w, 2, "no input during writer-owned route");
    find(&mut w, |k, f| {
        (k.operation == Id(2)
            && matches!(
                f,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::RouteBusy,
                    ..
                })
            ))
        .then_some(())
    })
    .await;
    fs::write(cwd.join("release-route"), []).unwrap();
    find(&mut w, |k, f| (k.operation == Id(1) && matches!(f, Fact::RouteConfirmed(s) if s.model == "chosen" && s.reasoning_effort.as_deref() == Some("none"))).then_some(())).await;

    prompt(&w, 3, "valid opaque request");
    let (owner, review) = find(&mut w, |k, f| match f.as_evidence()? {
        E::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
            review: Some(r), ..
        })) => Some((k, r.clone())),
        _ => None,
    })
    .await;
    assert_eq!(owner.operation, Id(3));
    assert_eq!(
        review.automation,
        Some(e_runtime::ToolOperation::CurrentRequestOnly)
    );
    let decision = DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: review.key.request_id.clone(),
    };
    let (cancelled, auth) = Revoker::issue(owner.binding, Id(4), Scope::Decision(decision.clone()));
    cancelled.revoke();
    let tx = w.command_sender();
    assert!(tx
        .try_submit(
            envelope(
                4,
                A::DecideApproval {
                    key: review.key.clone(),
                    decision: ApprovalDecision::Approve
                }
            ),
            Target::Run(owner.run.unwrap()),
            Some(auth),
            None
        )
        .is_err());
    let (_, auth) = Revoker::issue(owner.binding, Id(5), Scope::Decision(decision));
    tx.try_submit(
        envelope(
            5,
            A::DecideApproval {
                key: review.key,
                decision: ApprovalDecision::Approve,
            },
        ),
        Target::Run(owner.run.unwrap()),
        Some(auth),
        None,
    )
    .unwrap();
    let mut reply = false;
    loop {
        let E::Operations(batch) = next(&mut w).await else {
            panic!("expected operations")
        };
        reply |= batch.facts.iter().any(|p| {
            p.key.is_some_and(|k| k.operation == Id(5)) && matches!(p.fact, Fact::ReplyWritten)
        });
        if batch.facts.iter().any(|p| {
            matches!(
                p.fact.as_evidence(),
                Some(E::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement { .. }
                )))
            )
        }) {
            break;
        }
    }
    if !reply {
        find(&mut w, |k, f| {
            (k.operation == Id(5) && matches!(f, Fact::ReplyWritten)).then_some(())
        })
        .await;
    }

    prompt(&w, 6, "native rejects input");
    find(&mut w, |k, f| (k.operation == Id(6) && matches!(f, Fact::Refused(Refusal::Failed(e)) if e.message.contains("refused the ACP prompt"))).then_some(())).await;
    let stop = "stop current run";
    prompt(&w, 7, stop);
    let pending_stop_review = find(&mut w, |k, f| match f.as_evidence()? {
        E::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
            review: Some(review),
            ..
        })) if k.operation == Id(7) => Some(review.key.clone()),
        _ => None,
    })
    .await;
    tx.try_interrupt(Id(8), Target::Prompt(Id(7))).unwrap();
    settle(&mut w, 7, Some(pending_stop_review)).await;
    prompt(&w, 9, "follow up once");
    let mut closed = false;
    find(&mut w, |k, fact| {
        if k.operation != Id(9) {
            return None;
        }
        match fact.as_evidence()? {
            E::Agent(AgentEvent::Timeline(e_runtime::agent::TimelineEvent::Append(record))) => {
                closed |= matches!(
                    record.fact,
                    e_runtime::agent::TimelineFact::ToolResult {
                        state: e_runtime::agent::ActivityState::Failure,
                        ..
                    }
                );
            }
            E::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            })) => {
                assert!(closed, "prompt reply cannot settle before the owned tool");
                return Some(());
            }
            _ => (),
        }
        None
    })
    .await;
    assert_eq!(
        fs::read_to_string(cwd.join("wire-prompts")).unwrap(),
        "valid opaque request\nnative rejects input\nstop current run\nfollow up once\n"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("starts")).unwrap(),
        "ordinary\ntrusted\n"
    );
    prompt(&w, 10, "replay retired review");
    find(&mut w, |k, f| {
        assert!(
            !matches!(
                f.as_evidence(),
                Some(E::Agent(AgentEvent::Interaction(
                    InteractionEvent::Approval { .. }
                )))
            ),
            "retired permission attached to a later prompt"
        );
        (k.operation == Id(10)
            && matches!(
                f.as_evidence(),
                Some(E::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                )))
            ))
        .then_some(())
    })
    .await;
    w.shutdown().await.unwrap();

    let cwd = root.path().join("partial");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("release-route"), []).unwrap();
    let (mut w, _retry) = open(&cwd, exe.clone());
    ready(&mut w).await;
    model(&w, 1);
    find(&mut w, |k, f| {
        (k.operation == Id(1) && matches!(f, Fact::Refused(Refusal::Uncertain(_)))).then_some(())
    })
    .await;
    assert!(!cwd.join("wire-prompts").exists());
    assert!(w.shutdown().await.is_err());

    let cwd = root.path().join("trust-invalid");
    fs::create_dir(&cwd).unwrap();
    let launcher = root.path().join(if cfg!(windows) {
        "replacement.exe"
    } else {
        "replacement"
    });
    fs::copy(exe, &launcher).unwrap();
    let (mut w, retry) = open(&cwd, launcher.clone());
    assert!(matches!(next(&mut w).await, E::WorkspaceTrustRequired));
    fs::rename(&launcher, launcher.with_extension("old")).unwrap();
    fs::write(&launcher, "new locator bytes").unwrap();
    assert!(retry.await.unwrap().start(&cwd).await.is_err());
    assert_eq!(
        fs::read_to_string(cwd.join("starts")).unwrap(),
        "ordinary\n"
    );
    assert!(!cwd.join("wire-prompts").exists());
    w.shutdown().await.unwrap();
    println!("Cursor dispatch peer: qualified trust, route readback, reverse refusals, one-time grant, native rejection, stop and recovery");
}

async fn native_auth(launcher: PathBuf) {
    let cwd = env::current_dir().unwrap();
    let (mut w, _retry) = open(&cwd, launcher);
    let error = loop {
        match next(&mut w).await {
            E::Error(error) => break error,
            E::Ready(_) | E::WorkspaceTrustRequired => {
                panic!("signed-out isolated profile unexpectedly reached a launch state")
            }
            _ => {}
        }
    };
    assert_eq!(error.kind, RuntimeErrorKind::Rejected);
    assert!(error.message.contains("not authenticated"), "{error}");
    assert!(w.shutdown().await.is_err());
    println!("Installed Cursor dispatch: isolated native authentication refusal without trust, login or inference");
}

fn catalog(model: &str, effort: &str) -> Value {
    json!([
        {"category":"model","id":"model-id","type":"select","currentValue":model,"options":[{"value":"base","name":"Base"},{"value":"chosen","name":"Chosen"}]},
        {"category":"thought_level","id":"effort-id","type":"select","currentValue":effort,"options":[{"value":"medium","name":"Medium"},{"value":"none","name":"None"}]}
    ])
}
fn emit(value: Value) {
    let mut value = value;
    value["jsonrpc"] = json!("2.0");
    println!("{value}");
    io::stdout().flush().unwrap();
}
fn response(id: &Value, result: Value) {
    emit(json!({"id":id,"result":result}));
}
fn update(body: Value) {
    emit(json!({"method":"session/update","params":{"sessionId":SESSION,"update":body}}));
}
fn append(path: &Path, line: &str) {
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap(),
        "{line}"
    )
    .unwrap();
}
fn peer(trust: bool) {
    let cwd = env::current_dir().unwrap();
    append(
        &cwd.join("starts"),
        if trust { "trusted" } else { "ordinary" },
    );
    let mut model = "base";
    let mut effort = "medium";
    let mut setter = None;
    let mut current = None;
    let mut auth_rejected = false;
    let mut stopping = false;
    let mut granted = false;
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let rpc: Value = serde_json::from_str(&line).unwrap();
        let id = &rpc["id"];
        let p = &rpc["params"];
        match rpc["method"].as_str() {
            Some("initialize") => {
                println!("{{broken");
                response(
                    id,
                    json!({"protocolVersion":1,"authMethods":[{"id":"cursor_login"}]}),
                );
            }
            Some("session/new") => {
                if !trust
                    && cwd
                        .file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .starts_with("trust")
                {
                    let workspace = p["cwd"].as_str().unwrap();
                    emit(
                        json!({"id":id,"error":{"code":-32600,"message":format!("Workspace Trust Required: {workspace} is not trusted."),"data":{"workspacePath":workspace}}}),
                    );
                } else {
                    response(
                        id,
                        json!({"sessionId":SESSION,"configOptions":catalog(model, effort)}),
                    );
                }
            }
            Some("cursor/list_available_models") => emit(json!({"id":id,"error":{"code":-32601}})),
            Some("session/set_config_option") => {
                assert_eq!(p["sessionId"], SESSION);
                match p["configId"].as_str() {
                    Some("model-id") => {
                        assert_eq!(p["value"], "chosen");
                        model = "chosen";
                        assert!(setter.replace(id.clone()).is_none());
                        // Reverse ID deliberately equals the outstanding forward RPC ID.
                        emit(
                            json!({"id":id,"method":"fs/read_text_file","params":{"sessionId":SESSION}}),
                        );
                    }
                    Some("effort-id") => {
                        assert_eq!(model, "chosen");
                        assert_eq!(p["value"], "none");
                        update(
                            json!({"sessionUpdate":"config_option_update","configOptions":catalog(model,"none")}),
                        );
                        if !cwd.ends_with("partial") {
                            effort = "none";
                        }
                        response(id, json!({"configOptions":catalog(model,effort)}));
                    }
                    _ => panic!("unadvertised option"),
                }
            }
            None if setter.as_ref() == Some(id) => {
                assert_eq!(rpc["error"]["code"], -32601);
                fs::write(cwd.join("route-held"), []).unwrap();
                let until = std::time::Instant::now() + WAIT;
                while !cwd.join("release-route").exists() {
                    assert!(std::time::Instant::now() < until);
                    std::thread::sleep(Duration::from_millis(10));
                }
                response(
                    &setter.take().unwrap(),
                    json!({"configOptions":catalog(model,effort)}),
                );
            }
            Some("session/prompt") => {
                assert_eq!(p["sessionId"], SESSION);
                assert_eq!((model, effort), ("chosen", "none"));
                let text = p["prompt"][0]["text"].as_str().unwrap();
                append(&cwd.join("wire-prompts"), text);
                match text {
                    "valid opaque request" => {
                        assert!(current.replace(id.clone()).is_none());
                        println!("{{broken");
                        emit(
                            json!({"id":"trace-id","method":"session/update","params":{"sessionId":SESSION,"update":{"sessionUpdate":"future","private":"not-for-display"}}}),
                        );
                        response(id, json!({"sessionId":"unrelated","stopReason":"end_turn"}));
                        for (id, tool, status) in [
                            ("known-auth", "interaction_auth", "pending"),
                            ("opaque", "unknown-tool", "pending"),
                        ] {
                            emit(
                                json!({"id":id,"method":"session/request_permission","params":{"sessionId":SESSION,
                                    "toolCall":{"toolCallId":tool,"kind":"other","status":status,"rawInput":{"command":"synthetic unknown","cwd":cwd.parent()}},
                                    "options":[{"optionId":"persist","kind":"allow_always"},{"optionId":"only-once","kind":"allow_once"}]
                                }}),
                            );
                        }
                    }
                    "native rejects input" => emit(json!({"id":id,"error":{"code":-32602}})),
                    "stop current run" | "replay retired review" => {
                        assert!(current.replace(id.clone()).is_none());
                        emit(
                            json!({"id":"stop-review","method":"session/request_permission","params":{"sessionId":SESSION,
                                "toolCall":{"toolCallId":"not-executed","kind":"other","status":"pending"},
                                "options":[{"optionId":"only-once","kind":"allow_once"}]
                            }}),
                        );
                        if text == "replay retired review" {
                            response(&current.take().unwrap(), json!({"stopReason":"end_turn"}));
                        }
                    }
                    "follow up once" => {
                        update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"late","status":"in_progress","kind":"other"}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"late","status":"future"}),
                        );
                        response(id, json!({"stopReason":"end_turn"}));
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"late","status":"failed"}),
                        );
                    }
                    _ => panic!("unexpected prompt {text}"),
                }
            }
            Some("session/cancel") => {
                assert_eq!(p["sessionId"], SESSION);
                assert!(!std::mem::replace(&mut stopping, true));
            }
            None if id == "stop-review" => {
                assert!(stopping, "native denial must follow the cancel frame");
                assert_eq!(rpc["result"]["outcome"]["outcome"], "cancelled");
                response(&current.take().unwrap(), json!({"stopReason":"cancelled"}));
            }
            None if id == "known-auth" => {
                assert!(!auth_rejected);
                auth_rejected = true;
                assert_eq!(rpc["result"]["outcome"]["outcome"], "cancelled");
            }
            None if id == "opaque" => {
                assert!(!granted);
                granted = true;
                assert_eq!(
                    rpc["result"]["outcome"],
                    json!({"outcome":"selected","optionId":"only-once"})
                );
            }
            _ => panic!("unexpected frame {rpc}"),
        }
        if auth_rejected && granted && current.is_some() {
            response(&current.take().unwrap(), json!({"stopReason":"end_turn"}));
            auth_rejected = false;
        }
    }
}
