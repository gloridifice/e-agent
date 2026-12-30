use std::{path::Path, time::Duration};

use e_adapter_pi::{process::PiLaunchOptions, session_worker::PiFactory};
use e_runtime::{
    agent::{AgentEvent, InteractionEvent, TimelineEvent, TimelineFact},
    operation::*,
    AgentRequest, ApprovalDecision, ApprovalKey, Binding, CommandEnvelope, CommandSender,
    OperationId, PromptInput, RuntimeCommand, RuntimeEventKind, RuntimeHandle, SubmissionTicket,
    ToolOperation,
};
use serde_json::Value;

struct Worker {
    root: tempfile::TempDir,
    runtime: RuntimeHandle,
    seen: Vec<Projection>,
    seq: u64,
}

impl Worker {
    async fn start(instance: u64, shared: bool) -> Self {
        Self::scripted(instance, shared, &[]).await
    }

    async fn scripted(instance: u64, shared: bool, markers: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        for marker in markers {
            std::fs::write(root.path().join(marker), []).unwrap();
        }
        let mut launch = PiLaunchOptions::for_cwd(root.path());
        launch.executable = "node".into();
        launch.executable_args = vec![Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/dispatch_peer.mjs")
            .display()
            .to_string()];
        launch.shared_extension_ui = shared;
        if markers.contains(&"simulate-callback-failure") {
            launch.app_bridge = Some(e_adapter_pi::process::PiAppBridge::new(
                "http://127.0.0.1:1/tasks".into(),
                "a".repeat(64),
                true,
                vec![],
            ));
        }
        launch.session_dir = Some(root.path().join("sessions"));
        Self::launch(instance, root, launch).await
    }

    async fn launch(instance: u64, root: tempfile::TempDir, launch: PiLaunchOptions) -> Self {
        let path = root.path().join("compaction-model.json");
        let runtime = PiFactory::open_dispatch_with_compaction(
            Binding { instance, epoch: 1 },
            launch,
            Some(path),
        )
        .unwrap();
        Self::ready(root, runtime).await
    }

    async fn ready(root: tempfile::TempDir, mut runtime: RuntimeHandle) -> Self {
        loop {
            match tokio::time::timeout(Duration::from_secs(8), runtime.recv())
                .await
                .unwrap()
                .unwrap()
                .kind
            {
                RuntimeEventKind::Ready(_) => break,
                RuntimeEventKind::Error(error) => panic!("Pi startup: {error}"),
                _ => {}
            }
        }
        Self {
            root,
            runtime,
            seen: Vec::new(),
            seq: 0,
        }
    }

    fn sender(&self) -> CommandSender {
        self.runtime.command_sender()
    }

    fn send(&self, id: u64, req: AgentRequest, target: Target) -> SubmissionTicket {
        self.sender()
            .try_submit(
                CommandEnvelope {
                    operation: OperationId(id),
                    command: RuntimeCommand::Agent(req),
                },
                target,
                None,
                None,
            )
            .unwrap()
    }

    fn authorized(&self, id: u64, cmd: RuntimeCommand, target: Target, scope: Scope) -> Revoker {
        let operation = OperationId(id);
        let (revoker, auth) = Revoker::issue(self.runtime.binding(), operation, scope);
        self.sender()
            .try_submit(
                CommandEnvelope {
                    operation,
                    command: cmd,
                },
                target,
                Some(auth),
                None,
            )
            .unwrap();
        revoker
    }

    fn withdraw(&self, id: u64, steer: &SubmissionTicket, run: RunKey, approved: bool) {
        let target = steer.operation();
        let auth = approved.then(|| {
            Revoker::issue(
                self.runtime.binding(),
                OperationId(id),
                Scope::Withdraw {
                    target,
                    group: true,
                },
            )
            .1
        });
        self.sender()
            .try_submit(
                CommandEnvelope {
                    operation: OperationId(id),
                    command: RuntimeCommand::CancelSteer { target },
                },
                Target::Run(run),
                auth,
                Some(steer.clone()),
            )
            .unwrap();
    }

    async fn until(&mut self, predicate: impl Fn(&Projection) -> bool) -> Projection {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(8), self.runtime.recv())
                .await
                .unwrap_or_else(|_| panic!("Pi dispatch timed out: {:?}", self.seen))
                .expect("Pi worker closed before evidence");
            assert_eq!(event.binding, self.runtime.binding());
            match event.kind {
                RuntimeEventKind::Operations(batch) => {
                    assert!(batch.sequence > self.seq);
                    self.seq = batch.sequence;
                    let result = batch.facts.iter().find(|p| predicate(p)).cloned();
                    self.seen.extend(batch.facts);
                    if let Some(result) = result {
                        return result;
                    }
                }
                RuntimeEventKind::Error(error) => {
                    let retry_kinds: Vec<_> =
                        std::fs::read_to_string(self.root.path().join("retry-frames.jsonl"))
                            .unwrap_or_default()
                            .lines()
                            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                            .map(|v| v["type"].to_string())
                            .collect();
                    panic!(
                        "Pi worker failed: {error}; retry frames: {retry_kinds:?}; received {:?}",
                        self.seen
                    )
                }
                event => panic!("Unbatched live event: {event:?}"),
            }
        }
    }

    async fn assert_input_held(&mut self, id: u64) {
        let writes = self.writes();
        self.send(
            id,
            AgentRequest::Input {
                prompt: PromptInput::text("must-not-send"),
            },
            Target::BindingOnly,
        );
        self.until(|p| operation(p, id) && matches!(p.fact, Fact::Refused(_)))
            .await;
        assert_eq!(
            self.runtime.shutdown().await.unwrap_err().kind,
            e_runtime::RuntimeErrorKind::Uncertain
        );
        assert_eq!(self.writes(), writes);
    }

    async fn prompt(&mut self, id: u64, text: &str) -> RunKey {
        self.send(
            id,
            AgentRequest::Input {
                prompt: PromptInput::text(text),
            },
            Target::BindingOnly,
        );
        self.until(|p| {
            p.key.is_some_and(|key| key.operation == OperationId(id))
                && matches!(
                    p.fact,
                    Fact::ReadinessChanged {
                        condition: Condition::Steering,
                        ready: true,
                        ..
                    }
                )
        })
        .await
        .key
        .expect("prompt reservation")
        .run
        .unwrap()
    }

    async fn interrupt(&mut self, id: u64, run: RunKey) {
        self.sender()
            .try_interrupt(OperationId(id), Target::Run(run))
            .unwrap();
        self.until(|p| {
            p.key.expect("operation projection").operation == OperationId(id)
                && matches!(
                    p.fact.as_evidence(),
                    Some(RuntimeEventKind::NativeControlFinished)
                )
        })
        .await;
    }

    async fn saw_prompt_write(&self, text: &str) {
        self.saw_write(|frame| frame["message"].as_str().is_some_and(|s| s.contains(text)))
            .await;
    }

    async fn saw_write(&self, predicate: impl Fn(&Value) -> bool) {
        self.saw_writes(|frames| frames.iter().any(&predicate))
            .await;
    }

    async fn saw_writes(&self, predicate: impl Fn(&[Value]) -> bool) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while !predicate(&self.writes()) {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
    }

    fn writes(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("writes.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn evidence(p: &Projection) -> Option<&RuntimeEventKind> {
    p.fact.as_evidence()
}

fn settled(p: &Projection) -> bool {
    matches!(
        evidence(p),
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
            InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            }
        )))
    )
}

fn consumed(p: &Projection) -> bool {
    matches!(evidence(p), Some(RuntimeEventKind::SteerConsumed(_)))
}

fn notice(p: &Projection) -> Option<&str> {
    let RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) = evidence(p)?
    else {
        return None;
    };
    match &record.fact {
        TimelineFact::Custom {
            namespace, summary, ..
        } if namespace == "pi" => summary.as_deref(),
        _ => None,
    }
}

#[tokio::test]
async fn dispatch_passive_notices_leave_the_shared_turn_and_question_intact() {
    let mut worker = Worker::scripted(72, true, &["simulate-passive-notices"]).await;
    let run = worker.prompt(1, "passive-notices").await;
    let owner = worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Question { request_id, .. }))) if request_id == "notice-question")).await.key.unwrap();
    worker
        .until(|p| notice(p) == Some("Finished indexing"))
        .await;
    worker
        .saw_write(|frame| frame["id"] == "future-question" && frame["cancelled"] == true)
        .await;
    worker
        .saw_write(|frame| frame["id"] == "second-dialog" && frame["confirmed"] == false)
        .await;
    let request = "notice-question".to_owned();
    worker.authorized(
        2,
        RuntimeCommand::Agent(AgentRequest::AnswerQuestions {
            request_id: request.clone(),
            answers: vec![e_runtime::QuestionAnswer {
                id: "value".into(),
                selected: vec!["b".into()],
                custom: None,
            }],
        }),
        Target::Run(run),
        Scope::Decision(DecisionKey {
            owner,
            kind: DecisionKind::Questions,
            request,
        }),
    );
    worker.until(settled).await;
    assert!(worker
        .seen
        .iter()
        .filter(|p| notice(p).is_some())
        .all(|p| p.key.is_none()));
    assert_eq!(
        worker.seen.iter().filter_map(notice).collect::<Vec<_>>(),
        [
            "Fixture: Extension loaded",
            "Startup banner",
            "Mid-turn banner",
            "Widget text",
            "Widget text",
            "Finished indexing",
            "After settlement",
            "Idle notice"
        ],
    );
    assert_eq!(
        worker
            .writes()
            .iter()
            .filter(|frame| frame["type"] == "extension_ui_response")
            .count(),
        4
    );
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_observation_gaps_neither_answer_dialogs_nor_end_the_run() {
    let mut worker = Worker::scripted(73, true, &["damage-startup"]).await;
    let mut identity = None;
    for (n, prompt) in [
        "notice-invalid-json",
        "notice-bad-response",
        "notice-duplicate-dialog",
        "notice-clean",
    ]
    .into_iter()
    .enumerate()
    {
        let start = worker.seen.len();
        worker.prompt(n as u64 + 1, prompt).await;
        let marker = worker
            .until(|p| notice(p).is_some_and(|s| s.starts_with("Still running: ")))
            .await;
        let pid = notice(&marker).unwrap();
        assert_eq!(identity.get_or_insert_with(|| pid.to_owned()), pid);
        assert!(!worker.seen[start..].iter().any(settled));
        let release = worker.root.path().join("allow-end");
        std::fs::write(&release, []).unwrap();
        worker.until(settled).await;
        std::fs::remove_file(release).unwrap();
        let writes = worker.writes();
        assert_eq!(
            writes.iter().filter(|f| f["type"] == "prompt").count(),
            n + 1
        );
        assert!(!writes.iter().any(|f| f["type"] == "extension_ui_response"));
    }
    assert!(!format!("{:?}", worker.seen).contains("PRIVATE_PAYLOAD"));
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_eof_without_a_terminal_receipt_does_not_settle() {
    let prompt = "notice-eof";
    let mut worker = Worker::start(74, true).await;
    worker.send(
        1,
        AgentRequest::Input {
            prompt: PromptInput::text(prompt),
        },
        Target::BindingOnly,
    );
    let error = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(event) = worker.runtime.recv().await {
            match event.kind {
                RuntimeEventKind::Error(error) => return error,
                RuntimeEventKind::Operations(batch) => assert!(
                    !batch.facts.iter().any(settled),
                    "{prompt} fabricated settlement"
                ),
                _ => {}
            }
        }
        panic!("{prompt} closed without reporting the failure");
    })
    .await
    .unwrap();
    assert_eq!(
        error.kind,
        e_runtime::RuntimeErrorKind::Uncertain,
        "{prompt}: {error}"
    );
    assert!(!worker
        .writes()
        .iter()
        .any(|frame| frame["type"] == "extension_ui_response"));
}

#[tokio::test]
async fn dispatch_stop_refuses_the_owned_extension_prompt_after_abort_write() {
    let mut worker = Worker::start(61, true).await;
    let run = worker.prompt(1, "stop-with-extension").await;
    worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Question { request_id, .. }))) if request_id == "stop-question")).await;
    worker.interrupt(2, run).await;
    let writes = worker.writes();
    let abort = writes
        .iter()
        .position(|frame| frame["type"] == "abort")
        .unwrap();
    assert_eq!(writes[abort + 1]["type"], "extension_ui_response");
    assert_eq!(writes[abort + 1]["id"], "stop-question");
    assert_eq!(writes[abort + 1]["cancelled"], true);
    assert_eq!(writes[abort + 2]["type"], "get_state");
    worker.prompt(3, "after-stop").await;
    worker.interrupt(4, RunKey(run.0 + 1)).await;
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_callback_failure_after_pre_start_compaction_holds_without_replay() {
    let mut worker = Worker::scripted(70, true, &["simulate-callback-failure"]).await;
    std::fs::write(worker.root.path().join("start-callback"), []).unwrap();
    let run = worker
        .until(|p| matches!(p.fact, Fact::NativeRun))
        .await
        .key
        .unwrap();
    worker.until(|p| p.key == Some(run) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) if matches!(record.fact, TimelineFact::AutoCompactionFinished { .. }))).await;
    std::fs::write(worker.root.path().join("fail-callback"), []).unwrap();
    worker
        .until(|p| p.key == Some(run) && matches!(p.fact, Fact::Refused(Refusal::Uncertain(_))))
        .await;
    worker.assert_input_held(10).await;
    assert!(!worker
        .writes()
        .iter()
        .any(|frame| frame["type"] == "prompt"));
    assert!(!worker.seen.iter().any(|p| matches!(
        evidence(p),
        Some(RuntimeEventKind::CallbackInput { .. } | RuntimeEventKind::NativeControlFinished)
    )));
}

#[tokio::test]
async fn dispatch_mcp_browser_and_cancel_have_independent_authority() {
    use e_runtime::mcp::{McpEvent, McpRequest};
    let mut worker = Worker::scripted(65, true, &["simulate-oauth", "hold-oauth-prompt"]).await;
    let (owner, url) = mcp_start_login(&mut worker).await;
    let key = |kind, request: &str| {
        Scope::Decision(DecisionKey {
            owner,
            kind,
            request: request.into(),
        })
    };
    let open = |url: &str| {
        RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::OpenUrl {
            id: "login".into(),
            url: url.into(),
        }))
    };
    let cancel =
        || RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::Cancel { id: "login".into() }));
    worker.authorized(
        7,
        cancel(),
        Target::BindingOnly,
        key(DecisionKind::Mcp, "oauth-redirect"),
    );
    worker
        .until(|p| operation(p, 7) && matches!(p.fact, Fact::Refused(Refusal::Failed(_))))
        .await;
    std::fs::write(worker.root.path().join("release-oauth-prompt"), []).unwrap();
    let redirect = mcp_redirect(&mut worker, owner).await;
    worker.authorized(
        8,
        open("http://127.0.0.1:1/late-url"),
        Target::BindingOnly,
        key(DecisionKind::McpOpenUrl, "login"),
    );
    worker
        .until(|p| operation(p, 8) && matches!(p.fact, Fact::Refused(Refusal::Failed(_))))
        .await;
    worker.authorized(
        2,
        open(&url),
        Target::BindingOnly,
        key(DecisionKind::Mcp, &redirect),
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(2))
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        })
        .await;
    worker.authorized(
        3,
        open(&url),
        Target::BindingOnly,
        key(DecisionKind::McpOpenUrl, "login"),
    );
    worker.saw_prompt_write("/__pie_mcp_open_v1 ").await;
    worker.authorized(
        4,
        cancel(),
        Target::BindingOnly,
        key(DecisionKind::McpOpenUrl, "login"),
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(4))
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        })
        .await;
    worker.authorized(
        5,
        cancel(),
        Target::BindingOnly,
        key(DecisionKind::Mcp, &redirect),
    );
    worker.until(|p| p.key == Some(owner) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished { id, error: Some(_) }))) if id == "login")).await;
    let assertion = |p: &Projection| {
        p.key.is_some_and(|k| k.operation == OperationId(3))
            && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Notice { id, .. }))) if id == "login")
    };
    if !worker.seen.iter().any(assertion) {
        worker.until(assertion).await;
    }
    worker.authorized(
        6,
        cancel(),
        Target::BindingOnly,
        key(DecisionKind::Mcp, &redirect),
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(6))
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        })
        .await;
    let frames = worker.writes();
    let replies: Vec<_> = frames
        .iter()
        .filter(|f| f["type"] == "extension_ui_response")
        .collect();
    assert_eq!(
        replies,
        [&serde_json::json!({"type":"extension_ui_response", "id":redirect, "cancelled":true})]
    );
    assert_eq!(
        frames
            .iter()
            .filter(|f| f["message"]
                .as_str()
                .is_some_and(|s| s.starts_with("/__pie_mcp_open_v1 ")))
            .count(),
        1
    );
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_mcp_redirect_reply_is_not_native_settlement() {
    use e_runtime::mcp::{McpEvent, McpRequest};
    let mut worker = Worker::scripted(67, true, &["simulate-oauth", "simulate-oauth-reply"]).await;
    let (owner, _) = mcp_start_login(&mut worker).await;
    let prompt = mcp_redirect(&mut worker, owner).await;
    let reply = |worker: &Worker, operation, id: &str, value: &str| {
        worker.authorized(
            operation,
            RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::Reply {
                id: id.into(),
                prompt_id: prompt.clone(),
                value: value.into(),
            })),
            Target::BindingOnly,
            Scope::Decision(DecisionKey {
                owner,
                kind: DecisionKind::Mcp,
                request: prompt.clone(),
            }),
        );
    };
    let redirect = "http://127.0.0.1:1/callback?code=synthetic";
    for (operation_id, id, value) in [(2, "wrong-action", redirect), (3, "login", "/not-a-url")] {
        reply(&worker, operation_id, id, value);
        worker
            .until(|p| {
                operation(p, operation_id) && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
            })
            .await;
    }
    reply(&worker, 4, "login", redirect);
    worker
        .until(|p| operation(p, 4) && matches!(p.fact, Fact::ReplyWritten))
        .await;
    reply(&worker, 5, "login", redirect);
    worker
        .until(|p| operation(p, 5) && matches!(p.fact, Fact::Refused(Refusal::Failed(_))))
        .await;
    let finished = |p: &Projection| {
        p.key == Some(owner)
            && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished { id, .. }))) if id == "login")
    };
    assert!(!worker.seen.iter().any(finished));
    std::fs::write(worker.root.path().join("finish-oauth-reply"), []).unwrap();
    let settled = worker.until(finished).await;
    assert!(matches!(
        evidence(&settled),
        Some(RuntimeEventKind::Agent(AgentEvent::Mcp(
            McpEvent::Finished { error: None, .. }
        )))
    ));
    let frames = worker.writes();
    let replies: Vec<_> = frames
        .iter()
        .filter(|f| f["type"] == "extension_ui_response")
        .collect();
    assert_eq!(
        replies,
        [&serde_json::json!({"type":"extension_ui_response", "id":prompt, "value":redirect})]
    );
    assert_eq!(frames.last().unwrap()["type"], "get_state");
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_mcp_expiry_does_not_fake_native_cancellation() {
    let mut worker = Worker::scripted(66, true, &["simulate-oauth"]).await;
    let (owner, _) = mcp_start_login(&mut worker).await;
    mcp_redirect(&mut worker, owner).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(301)).await;
    tokio::time::resume();
    worker
        .until(|p| p.key == Some(owner) && matches!(p.fact, Fact::Refused(Refusal::Uncertain(_))))
        .await;
    worker.assert_input_held(10).await;
    assert!(worker
        .writes()
        .iter()
        .all(|frame| frame["type"] != "extension_ui_response"));
}

async fn mcp_start_login(worker: &mut Worker) -> (Attempt, String) {
    use e_runtime::mcp::{McpEvent, McpOperation, McpRequest};
    worker.authorized(
        1,
        RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::Action {
            id: "login".into(),
            server: "mock".into(),
            operation: McpOperation::Login,
        })),
        Target::BindingOnly,
        Scope::Control,
    );
    let auth = worker.until(|p| operation(p, 1) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Authorization { id, .. }))) if id == "login")).await;
    let Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Authorization { url, .. }))) =
        evidence(&auth)
    else {
        unreachable!()
    };
    assert_eq!(url, "http://127.0.0.1:1/no-browser-is-launched");
    (auth.key.unwrap(), url.clone())
}

async fn mcp_redirect(worker: &mut Worker, owner: Attempt) -> String {
    use e_runtime::mcp::McpEvent;
    let prompt = worker.until(|p| p.key == Some(owner) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Prompt { id, .. }))) if id == "login")).await;
    let Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Prompt { prompt_id, .. }))) =
        evidence(&prompt)
    else {
        unreachable!()
    };
    let urls: Vec<_> = worker
        .seen
        .iter()
        .filter_map(|p| match evidence(p) {
            Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Authorization { id, url })))
                if id == "login" =>
            {
                Some(url.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(urls, ["http://127.0.0.1:1/no-browser-is-launched"]);
    prompt_id.clone()
}

#[tokio::test]
async fn large_edit_context_preserves_tool_results_and_settlement() {
    let mut worker = Worker::start(1, true).await;
    worker.prompt(1, "large-edit").await;
    worker.until(settled).await;
    let results = worker
        .seen
        .iter()
        .filter_map(|p| {
            let record = match evidence(p)? {
                RuntimeEventKind::CapturedTool { record, .. }
                | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                    record
                }
                _ => return None,
            };
            match &record.fact {
                TimelineFact::ToolResult {
                    output,
                    mutation_diff,
                    ..
                } => Some((
                    output.as_str(),
                    mutation_diff
                        .as_ref()
                        .is_some_and(|d| d.source.ends_with("-a\n+b\n")),
                )),
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(results, [("Saved", true), ("Saved", false)]);
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn settlement_projects_only_the_owned_session_cost() {
    let mut worker = Worker::start(1, true).await;
    for (id, text, expected) in [
        (1, "stats-valid", vec![Some(0.125)]),
        (2, "stats-foreign", vec![]),
        (3, "stats-invalid", vec![None]),
    ] {
        worker.prompt(id, text).await;
        worker.until(settled).await;
        let costs = worker
            .seen
            .iter()
            .filter_map(|p| {
                if let Some(RuntimeEventKind::Agent(AgentEvent::Session(
                    e_runtime::agent::SessionEvent::Cost { session_id, usd },
                ))) = evidence(p)
                {
                    assert_eq!(p.key.unwrap().operation, OperationId(id));
                    assert_eq!(session_id, "native-session");
                    Some(*usd)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(costs, expected);
        worker.seen.clear();
    }
    assert_eq!(
        worker
            .writes()
            .iter()
            .filter(|cmd| cmd["type"] == "get_session_stats")
            .count(),
        3
    );
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_steer_and_confirmed_withdrawal_are_binding_owned() {
    let mut a = Worker::start(1, true).await;
    let mut b = Worker::start(2, true).await;
    let ra = a.prompt(1, "A ordinary input").await;
    let rb = b.prompt(1, "B ordinary input").await;
    let sa = a.send(
        2,
        AgentRequest::Steer {
            prompt: PromptInput::text("withdraw-me"),
        },
        Target::Run(ra),
    );
    b.send(
        2,
        AgentRequest::Steer {
            prompt: PromptInput::text("consume"),
        },
        Target::Run(rb),
    );
    a.withdraw(3, &sa, ra, false);
    a.until(|p| {
        p.key.expect("operation projection").operation == OperationId(3)
            && matches!(
                p.fact,
                Fact::ReviewRequired {
                    target: OperationId(2),
                    group: true
                }
            )
    })
    .await;
    assert!(!a.writes().iter().any(|frame| frame["message"]
        .as_str()
        .is_some_and(|text| text.contains("\"cancel\""))));
    a.withdraw(4, &sa, ra, true);
    a.until(|p| {
        p.key.expect("operation projection").operation == OperationId(4)
            && matches!(
                p.fact,
                Fact::WithdrawalAccepted {
                    target: OperationId(2)
                }
            )
    })
    .await;
    a.until(|p| {
        p.key.expect("operation projection").operation == OperationId(4)
            && matches!(
                p.fact,
                Fact::Withdrawn {
                    target: OperationId(2)
                }
            )
    })
    .await;
    b.until(settled).await;
    a.interrupt(5, ra).await;
    assert_eq!(b.seen.iter().filter(|p| consumed(p)).count(), 1);
    assert!(!a.seen.iter().any(consumed));
    assert!(a.seen.iter().any(settled));
    for (worker, expected) in [(a, 2), (b, 1)] {
        assert_eq!(
            worker
                .writes()
                .iter()
                .filter(|frame| frame["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("/__pie_shared_steer")))
                .count(),
            expected
        );
        let mut runtime = worker.runtime;
        runtime.shutdown().await.unwrap();
    }
}

async fn advance_clock(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
}

#[tokio::test]
async fn dispatch_steer_reconciles_without_replaying_or_replacing_the_run() {
    let mut worker = Worker::start(1, true).await;
    let run = worker.prompt(1, "long run").await;
    for (op, text) in [
        (2, "no-reply"),
        (3, "ack-only"),
        (4, "recover"),
        (5, "consume"),
    ] {
        worker.send(
            op,
            AgentRequest::Steer {
                prompt: PromptInput::text(text),
            },
            Target::Run(run),
        );
        worker.saw_prompt_write(text).await;
        if text == "consume" {
            break;
        }
        let initial = worker.writes();
        let count = initial.len();
        let payload = |frame: &Value| -> Value {
            serde_json::from_str(
                frame["message"]
                    .as_str()
                    .unwrap()
                    .split_once(' ')
                    .unwrap()
                    .1,
            )
            .unwrap()
        };
        let nonce = payload(initial.last().unwrap())["id"].clone();
        advance_clock(110).await;
        tokio::time::sleep(Duration::from_millis(15)).await;
        assert_eq!(worker.writes().len(), count);
        for window in 1..=4 {
            advance_clock(if window == 1 { 10 } else { 120 }).await;
            worker
                .saw_writes(|frames| frames.len() >= count + window)
                .await;
            let frames = worker.writes();
            let frame = &frames[count + window - 1];
            assert!(frames[..count + window - 1]
                .iter()
                .all(|old| old["id"] != frame["id"]));
            let body = payload(frame);
            assert_eq!(body["id"], nonce);
            assert!(body.get("text").is_none());
            assert_eq!(body[if window == 4 { "skip" } else { "check" }], true);
            if text == "recover" {
                break;
            }
        }
        let result = worker
            .until(|p| {
                operation(p, op)
                    && (consumed(p) || matches!(evidence(p), Some(RuntimeEventKind::SteerSkipped)))
            })
            .await;
        assert_eq!(consumed(&result), text == "recover");
    }
    worker.until(settled).await;
    assert_eq!(worker.seen.iter().filter(|p| consumed(p)).count(), 2);
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_steer_expiry_releases_a_settlement_waiting_for_the_handoff_reply() {
    let mut worker = Worker::start(1, true).await;
    let run = worker.prompt(1, "first").await;
    worker.send(
        2,
        AgentRequest::Steer {
            prompt: PromptInput::text("end-before-reply"),
        },
        Target::Run(run),
    );
    worker.saw_write(|f| f["type"] == "get_session_stats").await;
    for count in 1..=4 {
        advance_clock(120).await;
        worker
            .saw_writes(|frames| {
                frames
                    .iter()
                    .filter(|f| {
                        f["message"]
                            .as_str()
                            .is_some_and(|s| s.contains("\"check\"") || s.contains("\"skip\""))
                    })
                    .count()
                    >= count
            })
            .await;
    }
    worker.until(settled).await;
    assert!(worker
        .seen
        .iter()
        .any(|p| operation(p, 2) && matches!(evidence(p), Some(RuntimeEventKind::SteerSkipped))));
    let next = worker.prompt(3, "second").await;
    assert_ne!(run, next);
    worker.interrupt(4, next).await;
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_stop_fences_unresolved_input_without_retiring_healthy_pi() {
    let mut worker = Worker::start(1, true).await;
    let mut run = worker.prompt(1, "first enclosing run").await;
    for (id, (text, wins)) in [("consume-wins", true), ("defer", false)]
        .into_iter()
        .enumerate()
    {
        let steer = worker.send(
            2 + 2 * id as u64,
            AgentRequest::Steer {
                prompt: PromptInput::text(text),
            },
            Target::Run(run),
        );
        worker.saw_prompt_write(text).await;
        let cancel = 3 + 2 * id as u64;
        worker.withdraw(cancel, &steer, run, true);
        let result = worker
            .until(|p| {
                p.key.expect("operation projection").operation == OperationId(cancel)
                    && matches!(p.fact, Fact::Withdrawn { .. } | Fact::Refused(_))
            })
            .await;
        assert!(matches!(result.fact, Fact::Refused(Refusal::Failed(_))));
        assert_eq!(
            worker
                .seen
                .iter()
                .any(
                    |p| p.key.expect("operation projection").operation == steer.operation()
                        && consumed(p)
                ),
            wins
        );
        assert_eq!(
            worker
                .seen
                .iter()
                .any(
                    |p| p.key.expect("operation projection").operation == steer.operation()
                        && matches!(evidence(p), Some(RuntimeEventKind::SteerDeferred))
                ),
            !wins
        );
    }
    worker.send(
        6,
        AgentRequest::Steer {
            prompt: PromptInput::text("stop-pending"),
        },
        Target::Run(run),
    );
    // Wait for actual native writes, not the command's enqueue acknowledgement.
    worker.saw_prompt_write("stop-pending").await;
    worker.interrupt(7, run).await;
    assert!(worker
        .seen
        .iter()
        .any(
            |p| p.key.expect("operation projection").operation == OperationId(6)
                && matches!(evidence(p), Some(RuntimeEventKind::SteerUnresolved))
        ));
    let commands = worker.writes();
    let abort = commands.iter().position(|f| f["type"] == "abort").unwrap();
    assert_eq!(commands[abort + 1]["type"], "get_state");
    run = worker.prompt(8, "successor").await;
    worker.interrupt(9, run).await;
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_stop_before_echo_and_unanswered_withdrawal_preserve_delivery_identity() {
    let mut worker = Worker::start(1, true).await;
    worker.send(
        1,
        AgentRequest::Input {
            prompt: PromptInput::text("stop-before-echo"),
        },
        Target::BindingOnly,
    );
    worker.saw_prompt_write("stop-before-echo").await;
    worker
        .sender()
        .try_interrupt(OperationId(2), Target::Prompt(OperationId(1)))
        .unwrap();
    worker
        .until(|p| {
            p.key.expect("operation projection").operation == OperationId(2)
                && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
        })
        .await;
    assert!(worker
        .seen
        .iter()
        .any(
            |p| p.key.expect("operation projection").operation == OperationId(1)
                && matches!(evidence(p), Some(RuntimeEventKind::PromptCancelled { .. }))
        ));
    assert!(!worker
        .seen
        .iter()
        .any(
            |p| p.key.expect("operation projection").operation == OperationId(1)
                && matches!(
                    evidence(p),
                    Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                        InteractionEvent::PromptAdmission { .. }
                    )))
                )
        ));

    let run = worker.prompt(3, "new input").await;
    let steer = worker.send(
        4,
        AgentRequest::Steer {
            prompt: PromptInput::text("lost-withdrawal"),
        },
        Target::Run(run),
    );
    worker.saw_prompt_write("lost-withdrawal").await;
    worker.withdraw(5, &steer, run, true);
    let err = tokio::time::timeout(Duration::from_secs(8), worker.runtime.join())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, e_runtime::RuntimeErrorKind::Uncertain);
    while let Ok(event) = worker.runtime.try_recv() {
        if let RuntimeEventKind::Operations(batch) = event.kind {
            worker.seen.extend(batch.facts);
        }
    }
    assert!(!worker
        .seen
        .iter()
        .any(|p| consumed(p) || matches!(p.fact, Fact::Withdrawn { .. })));
    assert_eq!(
        worker
            .writes()
            .iter()
            .filter(|frame| frame["message"]
                .as_str()
                .is_some_and(|text| text.contains("\"cancel\"")))
            .count(),
        1
    );
}

#[tokio::test]
async fn dispatch_route_readback_and_handled_command() {
    let mut worker = Worker::start(1, true).await;
    let route = |effort: &str| AgentRequest::ModelSet {
        provider: "fixture".into(),
        model: "updated".into(),
        reasoning_effort: Some(effort.into()),
    };
    worker.send(1, route("max"), Target::BindingOnly);
    worker
        .until(|p| {
            matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
                && p.key.expect("operation projection").operation == OperationId(1)
        })
        .await;
    worker.send(
        2,
        AgentRequest::CapturePromptState { record_id: 21 },
        Target::BindingOnly,
    );
    let capture = worker
        .until(|p| {
            matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptStateCaptured { record_id: 21, .. }
                )))
            )
        })
        .await;
    assert!(
        matches!(capture.fact.as_evidence(), Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptStateCaptured { result: Ok(route), .. }))) if route.model == "initial" && route.reasoning_effort.as_deref() == Some("low"))
    );
    worker.send(3, route("high"), Target::BindingOnly);
    worker.until(|p| matches!(&p.fact, Fact::RouteConfirmed(route) if route.model == "updated" && route.reasoning_effort.as_deref() == Some("high"))).await;
    worker.send(
        4,
        AgentRequest::Record {
            record_id: 22,
            request: Box::new(AgentRequest::Command {
                line: "/fixture_title".into(),
                images: vec![],
            }),
        },
        Target::BindingOnly,
    );
    worker
        .until(|p| p.key.is_some_and(|key| key.operation == OperationId(4)) && settled(p))
        .await;
    assert_eq!(
        worker.seen.iter().filter_map(notice).collect::<Vec<_>>(),
        ["Command message", "Command extension notice"]
    );
    assert!(worker.seen.iter().any(|p| matches!(
        evidence(p),
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
            InteractionEvent::PromptDispatched {
                record_id: Some(22),
                ..
            }
        )))
    )));
    assert!(!worker.seen.iter().any(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) if record.fact == TimelineFact::RunStarted)));
    let writes = worker.writes();
    let command = writes
        .iter()
        .position(|f| f["message"] == "/fixture_title")
        .unwrap();
    assert_eq!(writes[command + 1]["type"], "get_state");
    worker.send(
        5,
        AgentRequest::Command {
            line: "/fixture_title fail".into(),
            images: vec![],
        },
        Target::BindingOnly,
    );
    worker
        .until(|p| {
            p.key.expect("operation projection").operation == OperationId(5)
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        })
        .await;
    assert!(!worker
        .seen
        .iter()
        .any(|p| p.key.is_some_and(|key| key.operation == OperationId(5)) && settled(p)));
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_tool_decision_needs_the_live_kind_binding_and_witness() {
    let mut worker = Worker::start(1, true).await;
    let run = worker.prompt(1, "permission").await;
    let approval = worker
        .until(|p| {
            matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::Approval { .. }
                )))
            )
        })
        .await;
    let Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
        review: Some(review),
        ..
    }))) = evidence(&approval)
    else {
        panic!("No verified tool review");
    };
    assert!(matches!(review.automation, Some(ToolOperation::Native)));
    let binding = worker.runtime.binding();
    let send_decision = |id, kind, revoked: bool| {
        let op = OperationId(id);
        let request_id = "review-1".to_owned();
        let (witness, auth) = Revoker::issue(
            binding,
            op,
            Scope::Decision(DecisionKey {
                owner: approval.key.expect("decision owner"),
                kind,
                request: request_id.clone(),
            }),
        );
        if revoked {
            witness.revoke();
        }
        worker.sender().try_submit(
            CommandEnvelope {
                operation: op,
                command: RuntimeCommand::Agent(AgentRequest::DecideApproval {
                    key: ApprovalKey {
                        binding,
                        request_id,
                    },
                    decision: ApprovalDecision::Approve,
                }),
            },
            Target::Run(run),
            Some(auth),
            None,
        )
    };
    send_decision(2, DecisionKind::Confirmation, false).unwrap();
    assert!(matches!(
        send_decision(3, DecisionKind::Tool, true),
        Err(e_runtime::SubmitError::Invalid)
    ));
    send_decision(4, DecisionKind::Tool, false).unwrap();
    worker.until(settled).await;
    assert!(worker
        .seen
        .iter()
        .any(
            |p| p.key.expect("operation projection").operation == OperationId(2)
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        ));
    let writes = worker.writes();
    let confirms = writes
        .iter()
        .filter(|frame| frame["type"] == "extension_ui_response")
        .collect::<Vec<_>>();
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["id"], "review-1");
    assert_eq!(confirms[0]["confirmed"], true);
    assert!(worker
        .seen
        .iter()
        .any(
            |p| p.key.expect("operation projection").operation == OperationId(4)
                && matches!(
                    evidence(p),
                    Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                        InteractionEvent::ApprovalWithdrawn { .. }
                    )))
                )
        ));
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_private_generation_has_its_own_session_qualified_reply() {
    let mut worker = Worker::start(1, true).await;
    let run = worker.prompt(1, "foreground must remain active").await;
    worker.send(
        2,
        AgentRequest::GenerateText {
            id: 42,
            instruction: "A private title".into(),
            text: "background data".into(),
            max_tokens: 48,
        },
        Target::BindingOnly,
    );
    let result = worker
        .until(|p| {
            matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::GeneratedText {
                    id: 42,
                    ..
                }))
            )
        })
        .await;
    assert_eq!(
        result.key.expect("operation projection").operation,
        OperationId(2)
    );
    assert!(
        matches!(evidence(&result), Some(RuntimeEventKind::Agent(AgentEvent::GeneratedText { text: Some(text), .. })) if text == "tool-free fixture answer")
    );
    assert!(!worker.seen.iter().any(settled));
    worker.interrupt(3, run).await;
    assert_eq!(
        worker
            .writes()
            .iter()
            .filter(|frame| frame["type"] == "prompt")
            .count(),
        2
    );
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dispatch_direct_attach_checks_workspace_and_rekeys_only_after_native_readback() {
    let mut worker = Worker::start(1, false).await;
    let root = worker.root.path();
    let sessions = root.join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    let local = sessions.join("local.jsonl");
    let foreign = sessions.join("foreign.jsonl");
    for (path, cwd) in [(&local, root.to_owned()), (&foreign, root.join("sessions"))] {
        std::fs::write(
            path,
            format!(
                "{}\n",
                serde_json::json!({"type":"session", "cwd":cwd, "id":"attached-session"})
            ),
        )
        .unwrap();
    }
    let attach = |path: &Path| AgentRequest::Attach {
        session_id: path.display().to_string(),
    };
    worker.send(1, attach(&foreign), Target::BindingOnly);
    worker
        .until(|p| {
            p.key.expect("operation projection").operation == OperationId(1)
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        })
        .await;
    worker.send(2, attach(&local), Target::BindingOnly);
    worker
        .until(|p| {
            p.key.expect("operation projection").operation == OperationId(2)
                && matches!(
                    evidence(p),
                    Some(RuntimeEventKind::Agent(AgentEvent::Session(
                        e_runtime::agent::SessionEvent::Status(e_runtime::agent::AgentStatus::Idle)
                    )))
                )
        })
        .await;
    assert!(worker.seen.iter().any(|p| p.key.expect("operation projection").operation == OperationId(2) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Session(e_runtime::agent::SessionEvent::Attached(attached)))) if attached.id.ends_with("local.jsonl"))));
    let writes = worker.writes();
    let switches = writes
        .iter()
        .filter(|frame| frame["type"] == "switch_session")
        .collect::<Vec<_>>();
    assert_eq!(switches.len(), 1);
    assert!(switches[0]["sessionPath"]
        .as_str()
        .unwrap()
        .ends_with("local.jsonl"));
    worker.send(3, AgentRequest::Ping, Target::BindingOnly);
    worker
        .until(|p| {
            p.key.expect("operation projection").operation == OperationId(3)
                && matches!(
                    evidence(p),
                    Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                        InteractionEvent::Heartbeat
                    )))
                )
        })
        .await;
    worker.runtime.shutdown().await.unwrap();
}

async fn set_fixture_compaction_route(worker: &mut Worker) {
    worker.authorized(
        1,
        RuntimeCommand::NativeControl(
            e_runtime::shared_session::NativeControl::SetCompactionModel {
                provider: "fixture".into(),
                model: "updated".into(),
            },
        ),
        Target::BindingOnly,
        Scope::Control,
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(1))
                && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
        })
        .await;
    let config = std::fs::read_to_string(worker.root.path().join("compaction-model.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&config).unwrap()["model"],
        "updated"
    );
}

async fn compaction_with_confirmed_route(worker: &mut Worker) -> RunKey {
    use e_runtime::shared_session::NativeControl;
    set_fixture_compaction_route(worker).await;
    worker.authorized(
        2,
        RuntimeCommand::NativeControl(NativeControl::Compact {
            instructions: "loopback".into(),
        }),
        Target::BindingOnly,
        Scope::Control,
    );
    let run = worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(rec)))) if matches!(rec.fact, TimelineFact::CompactionStarted { .. }))).await.key.unwrap().run.unwrap();
    nested_selection(worker, 3, run, "initial", "high");
    worker
        .until(|p| operation(p, 3) && route_confirmed(p, "initial", "high"))
        .await;
    run
}

fn nested_selection(worker: &Worker, id: u64, run: RunKey, model: &str, effort: &str) -> Revoker {
    worker.authorized(
        id,
        RuntimeCommand::Agent(AgentRequest::ModelSet {
            provider: "fixture".into(),
            model: model.into(),
            reasoning_effort: Some(effort.into()),
        }),
        Target::Run(run),
        Scope::Reconcile {
            owner: OperationId(2),
        },
    )
}

fn operation(p: &Projection, id: u64) -> bool {
    p.key.is_some_and(|k| k.operation == OperationId(id))
}

fn route_confirmed(p: &Projection, model: &str, effort: &str) -> bool {
    matches!(&p.fact, Fact::RouteConfirmed(route) if route.provider == "fixture" && route.model == model && route.reasoning_effort.as_deref() == Some(effort))
}

#[tokio::test]
async fn dispatch_compaction_stop_fences_a_partially_applied_selection() {
    for bad_fence in [false, true] {
        let mut worker = Worker::scripted(73, true, &["race-compaction"]).await;
        let run = compaction_with_confirmed_route(&mut worker).await;
        nested_selection(&worker, 4, run, "raced", "medium");
        worker.saw_write(|f| f["modelId"] == "raced").await;
        worker
            .sender()
            .try_interrupt(OperationId(5), Target::Run(run))
            .unwrap();
        worker.saw_write(|f| f["type"] == "abort").await;
        std::fs::write(worker.root.path().join("release-raced-model"), []).unwrap();
        worker
            .until(|p| operation(p, 4) && matches!(p.fact, Fact::Refused(Refusal::Failed(_))))
            .await;
        std::fs::write(worker.root.path().join("release-compaction-abort"), []).unwrap();

        // First read verifies restoration; the independent stop read is still outstanding.
        worker
            .saw_writes(|frames| {
                frames
                    .iter()
                    .skip_while(|f| f["type"] != "abort")
                    .filter(|f| f["type"] == "get_state")
                    .count()
                    == 2
            })
            .await;
        worker.send(
            6,
            AgentRequest::Input {
                prompt: PromptInput::text("must-not-write"),
            },
            Target::BindingOnly,
        );
        worker
            .until(|p| {
                operation(p, 6) && matches!(p.fact, Fact::Refused(Refusal::Unavailable { .. }))
            })
            .await;
        assert!(!worker.seen.iter().any(|p| operation(p, 5)
            && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))));
        let writes = worker.writes();
        let abort = writes.iter().position(|f| f["type"] == "abort").unwrap();
        assert_eq!(writes[abort + 1]["modelId"], "initial");
        assert_eq!(writes[abort + 2]["level"], "high");
        assert_eq!(writes[abort + 3]["type"], "get_state");
        assert_eq!(writes[abort + 4]["type"], "get_state");
        assert_eq!(writes.len(), abort + 5);
        assert!(writes.iter().all(|f| f["level"] != "medium"));
        if bad_fence {
            std::fs::write(worker.root.path().join("bad-stop-fence"), []).unwrap();
        }
        std::fs::write(worker.root.path().join("release-stop-fence"), []).unwrap();
        if bad_fence {
            while let Some(event) =
                tokio::time::timeout(Duration::from_secs(8), worker.runtime.recv())
                    .await
                    .unwrap()
            {
                if let RuntimeEventKind::Operations(batch) = event.kind {
                    assert!(
                        !batch.facts.iter().any(|p| {
                            (operation(p, 5)
                                && matches!(
                                    evidence(p),
                                    Some(RuntimeEventKind::NativeControlFinished)
                                ))
                                || (operation(p, 2)
                                    && matches!(p.fact, Fact::Refused(Refusal::Failed(_))))
                        }),
                        "incomplete idle reply released compaction or stop"
                    );
                }
            }
            assert_eq!(
                worker.runtime.join().await.unwrap_err().kind,
                e_runtime::RuntimeErrorKind::Uncertain
            );
            assert_eq!(worker.writes(), writes);
        } else {
            worker
                .until(|p| {
                    operation(p, 5)
                        && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
                })
                .await;
            let run = worker.prompt(7, "after-compaction-fence").await;
            worker.interrupt(8, run).await;
            worker.runtime.shutdown().await.unwrap();
        }
    }
}

#[tokio::test]
async fn dispatch_compaction_finalization_waits_for_the_admitted_selection() {
    for revoked in [false, true] {
        let mut worker = Worker::scripted(
            74,
            true,
            &["race-compaction", "finish-compaction-naturally"],
        )
        .await;
        let run = compaction_with_confirmed_route(&mut worker).await;
        let auth = nested_selection(&worker, 4, run, "raced", "medium");
        worker.saw_write(|f| f["modelId"] == "raced").await;
        let before_end = worker.writes();
        std::fs::write(worker.root.path().join("finish-compaction"), []).unwrap();
        worker.until(|p| operation(p, 2) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(rec)))) if matches!(rec.fact, TimelineFact::CompactionFinished { .. }))).await;
        nested_selection(&worker, 5, run, "updated", "off");
        worker
            .until(|p| {
                operation(p, 5) && matches!(p.fact, Fact::Refused(Refusal::Unavailable { .. }))
            })
            .await;
        assert_eq!(worker.writes(), before_end);
        if revoked {
            auth.revoke();
        }
        std::fs::write(worker.root.path().join("release-raced-model"), []).unwrap();
        worker
            .until(|p| {
                operation(p, 4)
                    && if revoked {
                        matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
                    } else {
                        route_confirmed(p, "raced", "medium")
                    }
            })
            .await;
        worker
            .until(|p| {
                operation(p, 2)
                    && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
            })
            .await;
        let writes = worker.writes();
        let suffix = &writes[before_end.len()..];
        if revoked {
            assert_eq!(suffix.len(), 3);
            assert_eq!(suffix[0]["modelId"], "initial");
            assert_eq!(suffix[1]["level"], "high");
        } else {
            assert_eq!(suffix.len(), 5);
            assert_eq!(suffix[0]["level"], "medium");
            assert_eq!(suffix[1]["type"], "get_state");
            assert_eq!(suffix[2]["modelId"], "raced");
            assert_eq!(suffix[3]["level"], "medium");
        }
        assert_eq!(suffix.last().unwrap()["type"], "get_state");
        worker.runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn dispatch_compaction_stop_can_overtake_the_native_start_notice() {
    use e_runtime::shared_session::NativeControl;
    let mut worker = Worker::scripted(71, true, &["hold-compaction-start"]).await;
    set_fixture_compaction_route(&mut worker).await;
    worker.authorized(
        2,
        RuntimeCommand::NativeControl(NativeControl::Compact {
            instructions: String::new(),
        }),
        Target::BindingOnly,
        Scope::Control,
    );
    let run = worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(2)) && matches!(p.fact, Fact::Reserved)
        })
        .await
        .key
        .unwrap()
        .run
        .unwrap();
    worker.saw_write(|frame| frame["type"] == "compact").await;
    worker
        .sender()
        .try_interrupt(OperationId(3), Target::Run(run))
        .unwrap();
    std::fs::write(worker.root.path().join("release-compaction-start"), []).unwrap();
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(3))
                && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
        })
        .await;
    assert!(worker
        .seen
        .iter()
        .any(|p| p.key.is_some_and(|k| k.operation == OperationId(2))
            && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))));
    worker.send(4, AgentRequest::ModelGet, Target::BindingOnly);
    worker.until(|p| p.key.is_some_and(|k| k.operation == OperationId(4)) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Catalog(e_runtime::agent::CatalogEvent::Models { current: Some(route), .. }))) if route.model == "initial" && route.reasoning_effort.as_deref() == Some("low"))).await;
    assert_eq!(
        worker
            .writes()
            .iter()
            .filter(|frame| frame["type"] == "abort")
            .count(),
        1
    );
    worker.runtime.shutdown().await.unwrap();
}

async fn installed_worker(delegated_child: bool) -> Worker {
    installed_worker_with_bridge(delegated_child, None).await
}

async fn installed_worker_with_bridge(
    delegated_child: bool,
    bridge: Option<e_adapter_pi::process::PiAppBridge>,
) -> Worker {
    installed_worker_profile(delegated_child, true, bridge).await
}

async fn installed_worker_profile(
    delegated_child: bool,
    shared: bool,
    bridge: Option<e_adapter_pi::process::PiAppBridge>,
) -> Worker {
    let root = tempfile::tempdir().unwrap();
    let mut launch = installed_launch(root.path());
    launch.shared_extension_ui = shared;
    launch.delegated_child = delegated_child;
    launch.app_bridge = bridge;
    Worker::launch(1, root, launch).await
}

fn installed_launch(root: &Path) -> PiLaunchOptions {
    let package = std::env::var("EAGENT_PI_PACKAGE")
        .expect("Set EAGENT_PI_PACKAGE to Pi's installed npm package directory");
    let mut launch = PiLaunchOptions::for_cwd(root);
    launch.executable = "node".into();
    launch.executable_args = vec![
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/dispatch_native.mjs")
            .display()
            .to_string(),
        package,
    ];
    launch.trust = e_adapter_pi::process::ProjectTrust::Reject;
    launch.session_dir = Some(root.join("sessions"));
    launch.initial_route = Some(e_runtime::agent::ModelSelection {
        provider: "dispatch-test".into(),
        model: "baseline".into(),
        reasoning_effort: Some("off".into()),
    });
    launch
}

#[tokio::test]
#[ignore = "requires EAGENT_PI_PACKAGE pointing at the installed Pi npm package; loopback only"]
async fn dispatch_installed_pi_child_uses_the_same_one_time_tool_receipt() {
    let mut worker = installed_worker(true).await;
    std::fs::write(worker.root.path().join("release-model"), "release").unwrap();
    worker.send(
        1,
        AgentRequest::Input {
            prompt: PromptInput::text("dispatch native child"),
        },
        Target::BindingOnly,
    );
    approve_installed_tool(&mut worker, 2).await;
    worker.until(settled).await;
    assert!(worker.root.path().join("approved-tool.json").exists());
    assert!(!worker.root.path().join("sessions").exists());
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "requires EAGENT_PI_PACKAGE pointing at the installed Pi npm package; loopback only"]
async fn dispatch_installed_pi_consumes_and_redacts_under_the_real_companion() {
    let mut worker = installed_worker(false).await;
    let run = worker.prompt(1, "dispatch native main").await;
    let root = worker.root.path().to_owned();
    let wait_admissions = |count| {
        let file = root.join("steer-admission");
        async move {
            tokio::time::timeout(Duration::from_secs(8), async {
                while std::fs::read_to_string(&file).map_or(0, |text| text.lines().count()) < count
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
        }
    };
    let steer = worker.send(
        2,
        AgentRequest::Steer {
            prompt: PromptInput::text("WITHDRAW_BEFORE_NATIVE_BOUNDARY"),
        },
        Target::Run(run),
    );
    wait_admissions(1).await;
    worker.withdraw(3, &steer, run, true);
    worker
        .until(|p| {
            p.key.expect("operation projection").operation == OperationId(3)
                && matches!(
                    p.fact,
                    Fact::Withdrawn {
                        target: OperationId(2)
                    }
                )
        })
        .await;
    worker.send(
        4,
        AgentRequest::Steer {
            prompt: PromptInput::text("EXPIRE_BEFORE_NATIVE_BOUNDARY"),
        },
        Target::Run(run),
    );
    wait_admissions(2).await;
    for count in 3..=5 {
        advance_clock(120).await;
        wait_admissions(count).await;
    }
    advance_clock(120).await;
    worker
        .until(|p| operation(p, 4) && matches!(evidence(p), Some(RuntimeEventKind::SteerSkipped)))
        .await;
    worker.send(
        5,
        AgentRequest::Steer {
            prompt: PromptInput::text("CONSUME_AFTER_NATIVE_BOUNDARY"),
        },
        Target::Run(run),
    );
    wait_admissions(6).await;
    assert!(!root.join("approved-tool.json").exists());
    std::fs::write(root.join("release-model"), "release").unwrap();
    approve_installed_tool(&mut worker, 6).await;
    worker.until(settled).await;
    assert_eq!(
        worker
            .seen
            .iter()
            .filter(|p| consumed(p))
            .map(|p| p.key.expect("operation projection").operation)
            .collect::<Vec<_>>(),
        vec![OperationId(5)]
    );
    assert!(root.join("approved-tool.json").exists());
    worker.runtime.shutdown().await.unwrap();
    let requests = std::fs::read_to_string(root.join("model-requests.jsonl")).unwrap();
    assert!(requests.contains("CONSUME_AFTER_NATIVE_BOUNDARY"));
    assert!(!requests.contains("WITHDRAW_BEFORE_NATIVE_BOUNDARY"));
    assert!(!requests.contains("EXPIRE_BEFORE_NATIVE_BOUNDARY"));
    let sessions: Vec<_> = std::fs::read_dir(root.join("sessions"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    assert_eq!(sessions.len(), 1);
    let session = std::fs::read_to_string(&sessions[0]).unwrap();
    assert_eq!(session.matches("CONSUME_AFTER_NATIVE_BOUNDARY").count(), 1);
    assert!(!session.contains("EXPIRE_BEFORE_NATIVE_BOUNDARY"));
    assert!(!session.contains("WITHDRAW_BEFORE_NATIVE_BOUNDARY"));
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_keeps_read_only_above_review_authority() {
    use e_runtime::{mcp::McpRequest, shared_session::NativeControl, ExecutionBoundary};
    let root = tempfile::tempdir().unwrap();
    let mut launch = installed_launch(root.path());
    launch.execution = ExecutionBoundary::ReadOnly;
    let mut worker = Worker::launch(1, root, launch).await;
    for (id, command) in [
        (1, RuntimeCommand::NativeControl(NativeControl::Reload)),
        (
            2,
            RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::Get {
                id: "readonly".into(),
            })),
        ),
    ] {
        worker.authorized(id, command, Target::BindingOnly, Scope::Control);
        worker
            .until(|p| {
                p.key.is_some_and(|k| k.operation == OperationId(id))
                    && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
            })
            .await;
    }
    assert!(!worker.root.path().join("model-requests.jsonl").exists());
    std::fs::write(worker.root.path().join("release-model"), "1").unwrap();
    std::fs::write(worker.root.path().join("no-initial-tool"), "1").unwrap();
    worker.send(
        3,
        AgentRequest::Input {
            prompt: PromptInput::text("read-only normal prompt"),
        },
        Target::BindingOnly,
    );
    worker.until(settled).await;
    assert!(!worker.root.path().join("sessions").exists());
    assert!(!worker.root.path().join("approved-tool.json").exists());
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_retries_natively_under_the_seeded_side_run() {
    let root = tempfile::tempdir().unwrap();
    let launch = installed_launch(root.path());
    let seed = e_runtime::side::SideSessionSeed {
        session_id: None,
        workspace: root.path().display().to_string(),
        model: launch.initial_route.clone(),
        editor_text: String::new(),
        parent_session_id: None,
    };
    let runtime = PiFactory::open_dispatch_seeded(
        Binding {
            instance: 1,
            epoch: 1,
        },
        launch,
        None,
        seed,
    )
    .unwrap();
    let mut worker = Worker::ready(root, runtime).await;
    let workspace = worker.root.path();
    std::fs::write(workspace.join("force-retry"), "1").unwrap();
    std::fs::write(workspace.join("release-model"), "1").unwrap();
    worker.send(
        1,
        AgentRequest::Input {
            prompt: PromptInput::text("OWNED_NATIVE_RETRY"),
        },
        Target::BindingOnly,
    );
    worker.until(settled).await;
    let retry = worker
        .seen
        .iter()
        .filter_map(|p| match evidence(p) {
            Some(RuntimeEventKind::Retrying(retrying)) => {
                Some((p.key.unwrap().operation, *retrying))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(retry, vec![(OperationId(1), true), (OperationId(1), false)]);
    let calls = std::fs::read_to_string(worker.root.path().join("model-requests.jsonl")).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|line| line.contains("OWNED_NATIVE_RETRY"))
            .count(),
        2
    );
    assert_eq!(
        worker
            .seen
            .iter()
            .filter(|p| matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                )))
            ))
            .count(),
        1
    );
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_direct_new_record_admits_one_expanded_skill() {
    let mut worker = installed_worker_profile(false, false, None).await;
    let root = worker.root.path().to_owned();
    std::fs::write(root.join("release-model"), "release").unwrap();
    worker.send(
        1,
        AgentRequest::Record {
            record_id: 42,
            request: Box::new(AgentRequest::NewInput {
                mode: "fixture".into(),
                prompt: PromptInput::text("/skill dispatch-fixture LOCAL_SKILL_ARGUMENT"),
            }),
        },
        Target::BindingOnly,
    );
    worker.until(settled).await;
    assert!(worker.seen.iter().any(|p| matches!(
        evidence(p),
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
            InteractionEvent::PromptDispatched {
                record_id: Some(42),
                ..
            }
        )))
    )));
    assert_eq!(
        worker
            .seen
            .iter()
            .filter(|p| matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission {
                        expects_run: true,
                        ..
                    }
                )))
            ))
            .count(),
        1
    );
    let requests = std::fs::read_to_string(root.join("model-requests.jsonl")).unwrap();
    assert_eq!(
        requests
            .lines()
            .next()
            .unwrap()
            .matches("LOCAL_SKILL_ARGUMENT")
            .count(),
        1
    );
    assert!(requests.contains("OWNED_SKILL_BODY"));
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_separates_extension_confirm_and_question_from_tool_review() {
    let mut worker = installed_worker(false).await;
    let root = worker.root.path().to_owned();
    std::fs::write(root.join("release-model"), "release").unwrap();
    std::fs::write(root.join("extension-ui"), "1").unwrap();
    let run = worker.prompt(1, "native separate reviews").await;
    approve_installed_tool(&mut worker, 2).await;
    let extension = worker
        .until(|p| {
            matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::Approval { review: None, .. }
                )))
            )
        })
        .await;
    let Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
        id,
        ..
    }))) = evidence(&extension)
    else {
        unreachable!()
    };
    let key = DecisionKey {
        owner: extension.key.unwrap(),
        kind: DecisionKind::Confirmation,
        request: id.clone(),
    };
    let confirm = RuntimeCommand::Agent(AgentRequest::ApprovalAnswer {
        id: id.clone(),
        allow: true,
    });
    worker.authorized(
        3,
        confirm.clone(),
        Target::Run(run),
        Scope::Decision(DecisionKey {
            kind: DecisionKind::Tool,
            ..key.clone()
        }),
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(3))
                && matches!(p.fact, Fact::Refused(Refusal::Failed(_)))
        })
        .await;
    assert!(!root.join("extension-choice").exists());
    worker.authorized(4, confirm, Target::Run(run), Scope::Decision(key));
    let requests = [
        (
            5,
            "Independent extension question",
            "extension-choice",
            "Beta",
        ),
        (6, "Short extension answer", "extension-input", "short text"),
        (
            7,
            "Long extension answer",
            "extension-editor",
            "first line\nsecond line",
        ),
    ];
    for (operation, title, _, text) in requests {
        let request = worker
            .until(|p| {
                matches!(
                    evidence(p),
                    Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                        InteractionEvent::Question { .. }
                    )))
                )
            })
            .await;
        let Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Question {
            request_id,
            questions,
            ..
        }))) = evidence(&request)
        else {
            unreachable!()
        };
        assert_eq!(questions[0].question, title);
        let choice = operation == 5;
        assert_eq!(questions[0].options.is_some(), choice);
        worker.authorized(
            operation,
            RuntimeCommand::Agent(AgentRequest::AnswerQuestions {
                request_id: request_id.clone(),
                answers: vec![e_runtime::QuestionAnswer {
                    id: "value".into(),
                    selected: if choice { vec![text.into()] } else { vec![] },
                    custom: (!choice).then(|| text.into()),
                }],
            }),
            Target::Run(run),
            Scope::Decision(DecisionKey {
                owner: request.key.unwrap(),
                kind: DecisionKind::Questions,
                request: request_id.clone(),
            }),
        );
    }
    worker.until(settled).await;
    for (_, _, file, text) in requests {
        assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), text);
    }
    for operation in 4..=7 {
        assert!(worker.seen.iter().any(|p| p
            .key
            .is_some_and(|k| k.operation == OperationId(operation))
            && matches!(p.fact, Fact::ReplyWritten)));
    }
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_compacts_and_restores_the_conversation_route() {
    use e_runtime::shared_session::NativeControl;
    let mut worker = installed_worker(false).await;
    let root = worker.root.path().to_owned();
    std::fs::write(root.join("release-model"), "1").unwrap();
    std::fs::write(root.join("no-initial-tool"), "1").unwrap();
    for (id, text) in [
        (1, "OLDER_COMPLETE_USER_TURN ".repeat(60)),
        (2, "LATEST_TURN ".repeat(60)),
    ] {
        worker.prompt(id, &text).await;
        worker.until(settled).await;
    }
    worker.authorized(
        3,
        RuntimeCommand::NativeControl(NativeControl::SetCompactionModel {
            provider: "dispatch-test".into(),
            model: "compactor".into(),
        }),
        Target::BindingOnly,
        Scope::Control,
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(3))
                && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
        })
        .await;
    worker.authorized(
        4,
        RuntimeCommand::NativeControl(NativeControl::Compact {
            instructions: "Summarize the local test".into(),
        }),
        Target::BindingOnly,
        Scope::Control,
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(4))
                && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
        })
        .await;
    assert!(worker.seen.iter().any(|p| p.key.is_some_and(|k| k.operation == OperationId(4)) && matches!(evidence(p), Some(RuntimeEventKind::NativeCompaction(checkpoint)) if checkpoint.reusable.as_ref().is_some_and(|summary| summary.prefix.iter().any(|entry| entry.user && entry.text.contains("OLDER_COMPLETE_USER_TURN"))))));
    let log = std::fs::read_to_string(root.join("model-requests.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 3);
    let file = std::fs::read_dir(root.join("sessions"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .unwrap();
    assert!(std::fs::read_to_string(file).unwrap().lines().any(|line| {
        serde_json::from_str::<Value>(line).is_ok_and(|value| {
            value["type"] == "compaction" && value["summary"] == "LOCAL_PI_REPLY"
        })
    }));
    worker.send(5, AgentRequest::ModelGet, Target::BindingOnly);
    worker.until(|p| p.key.is_some_and(|k| k.operation == OperationId(5)) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Catalog(e_runtime::agent::CatalogEvent::Models {current:Some(route), ..}))) if route.model == "baseline" && route.reasoning_effort.as_deref() == Some("off"))).await;
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_reconnects_its_live_mcp_server() {
    use e_runtime::mcp::{McpEvent, McpOperation, McpRequest};
    let root = tempfile::tempdir().unwrap();
    let mut launch = installed_launch(root.path());
    launch.shared_extension_ui = true;
    std::fs::write(root.path().join("live-mcp"), "1").unwrap();
    let mut worker = Worker::launch(1, root, launch).await;
    worker.authorized(
        1,
        RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::Action {
            id: "reconnect".into(),
            server: "reconnect_probe".into(),
            operation: McpOperation::Reconnect,
        })),
        Target::BindingOnly,
        Scope::Control,
    );
    worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished { id, error:None }))) if id == "reconnect")).await;
    assert!(worker.seen.iter().any(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Snapshot { id, snapshot }))) if id == "reconnect" && snapshot.servers.iter().any(|server| server.name == "reconnect_probe" && server.runtime_status.as_deref() == Some("connected")))));
    assert_eq!(
        std::fs::read_to_string(worker.root.path().join("mcp-connections"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_saves_mcp_then_requalifies_the_same_binding() {
    use e_runtime::mcp::{McpEvent, McpPatch, McpRequest};
    let mut worker = installed_worker(false).await;
    worker.send(
        1,
        AgentRequest::Mcp(McpRequest::Get { id: "open".into() }),
        Target::BindingOnly,
    );
    let catalog = worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Snapshot { id, .. }))) if id == "open")).await;
    let Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Snapshot { snapshot, .. }))) =
        evidence(&catalog)
    else {
        unreachable!()
    };
    assert_eq!(
        snapshot.servers[0].runtime_status.as_deref(),
        Some("disabled")
    );
    let revision = snapshot.revision.clone();
    worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished {id, error:None}))) if id == "open")).await;
    worker.authorized(
        2,
        RuntimeCommand::Agent(AgentRequest::Mcp(McpRequest::Save {
            id: "save".into(),
            server: "offline_probe".into(),
            revision,
            patch: McpPatch::Exposure("hidden".into()),
        })),
        Target::BindingOnly,
        Scope::Control,
    );
    worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished {id, error:None}))) if id == "save")).await;
    assert!(worker.seen.iter().any(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Snapshot {id,snapshot}))) if id == "save" && snapshot.servers[0].exposure == "hidden")));
    let path = worker.root.path().join("profile/mcp.json");
    let config: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(config["mcpServers"]["offline_probe"]["exposure"], "hidden");
    assert!(!worker.root.path().join("model-requests.jsonl").exists());
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_branch_has_one_claimant() {
    let mut worker = installed_worker(false).await;
    let workspace = worker.root.path().to_owned();
    std::fs::write(workspace.join("release-model"), "release").unwrap();
    worker.prompt(1, "BRANCH_SOURCE_TEXT").await;
    approve_installed_tool(&mut worker, 2).await;
    worker.until(settled).await;
    let directory = workspace.join("branches");
    std::fs::create_dir(&directory).unwrap();
    for id in [3, 4] {
        worker.authorized(
            id,
            RuntimeCommand::PrepareBranch {
                directory: directory.clone(),
                before_user: None,
            },
            Target::BindingOnly,
            Scope::Control,
        );
        let result = worker
            .until(|p| {
                p.key.is_some_and(|k| k.operation == OperationId(id))
                    && matches!(p.fact, Fact::BranchOffered(_) | Fact::Refused(_))
            })
            .await;
        let Fact::BranchOffered(offer) = result.fact else {
            panic!("expected native branch, got {result:?}")
        };
        let key = result.key.unwrap();
        assert!(offer
            .claim(Attempt {
                operation: OperationId(99),
                ..key
            })
            .is_none());
        if id == 3 {
            let continuation = offer.claim(key).expect("exact branch owner");
            assert!(offer.claim(key).is_none());
            assert!(std::fs::read_to_string(continuation.resume_ref)
                .unwrap()
                .contains("BRANCH_SOURCE_TEXT"));
        }
    }
    worker.runtime.shutdown().await.unwrap();
    assert_eq!(
        std::fs::read_dir(&directory).unwrap().count(),
        1,
        "unclaimed file must be removed even while its batch survives"
    );
}

async fn read_bridge_request(conn: &mut tokio::net::TcpStream, token: &str) -> Value {
    use tokio::io::AsyncReadExt;
    let mut buffer = Vec::new();
    loop {
        let mut bytes = [0u8; 2048];
        let n = conn.read(&mut bytes).await.unwrap();
        assert!(n > 0 && buffer.len() < 16 * 1024);
        buffer.extend_from_slice(&bytes[..n]);
        if let Some((headers, body)) = std::str::from_utf8(&buffer).unwrap().split_once("\r\n\r\n")
        {
            assert!(headers
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {token}")));
            if let Ok(json) = serde_json::from_str(body) {
                return json;
            }
        }
    }
}

async fn bridge_reply(conn: &mut tokio::net::TcpStream, value: Value) {
    use tokio::io::AsyncWriteExt;
    let body = value.to_string();
    conn.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "installed Pi and native Bash, loopback only"]
async fn dispatch_installed_pi_detached_bash_needs_a_binding_scoped_one_time_grant() {
    use tokio::io::AsyncReadExt;
    let bridge = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token = "a".repeat(64);
    let url = format!("http://{}/tasks", bridge.local_addr().unwrap());
    let task = "b".repeat(32);
    let (completed, output) = tokio::sync::oneshot::channel();
    let server = {
        let token = token.clone();
        let task = task.clone();
        tokio::spawn(async move {
            loop {
                let (mut conn, _) = bridge.accept().await.unwrap();
                let request = read_bridge_request(&mut conn, &token).await;
                match request["action"].as_str() {
                    Some("receive" | "command_watch") => {
                        tokio::spawn(async move {
                            let _ = conn.read_u8().await;
                        });
                    }
                    Some("command") => {
                        assert_eq!(request["call_id"], "command-fixture");
                        bridge_reply(
                            &mut conn,
                            serde_json::json!({"task_id":task,"execute":true}),
                        )
                        .await;
                    }
                    Some("command_output") => {
                        assert_eq!(request["task_id"], task);
                        bridge_reply(&mut conn, serde_json::json!({})).await;
                        if request["finished"] == true {
                            completed.send(request).unwrap();
                            break;
                        }
                    }
                    other => panic!("unexpected bridge request {other:?}"),
                }
            }
        })
    };
    let root = tempfile::tempdir().unwrap();
    for marker in ["detached-command", "release-model"] {
        std::fs::write(root.path().join(marker), []).unwrap();
    }
    let mut launch = installed_launch(root.path());
    launch.shared_extension_ui = true;
    launch.app_bridge = Some(e_adapter_pi::process::PiAppBridge::new(
        url,
        token,
        true,
        vec![e_adapter_pi::process::PiTool {
            name: "e_command",
            description: "Run a background command",
            action: "command",
            parameters: serde_json::json!({"type":"object","properties":{"command":{"type":"string"},"timeout":{"type":"integer"}},"required":["command"]}),
        }],
    ));
    let mut worker = Worker::launch(67, root, launch).await;
    worker.prompt(1, "DETACHED_PARENT").await;
    approve_installed_tool(&mut worker, 2).await;
    worker.until(settled).await;
    worker.authorized(
        3,
        RuntimeCommand::NativeControl(e_runtime::shared_session::NativeControl::Reload),
        Target::BindingOnly,
        Scope::Control,
    );
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(3))
                && matches!(
                    p.fact,
                    Fact::Refused(Refusal::Unavailable {
                        reason: HoldReason::Busy,
                        ..
                    })
                )
        })
        .await;
    let successor = worker.prompt(4, "DETACHED_SUCCESSOR").await;
    std::fs::write(worker.root.path().join("release-nested-bash"), []).unwrap();
    let background = worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { label, .. }))) if label == "Pi: bash")).await;
    let owner = background.key.unwrap();
    assert_eq!(
        owner,
        DecisionKey::background_tool(worker.runtime.binding(), String::new()).owner
    );
    let review = tool_review(&background);
    assert!(review
        .fields
        .iter()
        .any(|field| field.label == "Background task" && field.value == task));
    assert!(
        matches!(&review.automation, Some(ToolOperation::Command { line, .. }) if line == "printf DETACHED_COMMAND_RAN")
    );
    let approval = || {
        RuntimeCommand::Agent(AgentRequest::DecideApproval {
            key: review.key.clone(),
            decision: ApprovalDecision::Approve,
        })
    };
    let decision = Scope::Decision(DecisionKey::background_tool(
        owner.binding,
        review.key.request_id.clone(),
    ));
    worker.authorized(5, approval(), Target::Run(successor), decision.clone());
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(5))
                && matches!(p.fact, Fact::Refused(_))
        })
        .await;
    worker.authorized(6, approval(), Target::BindingOnly, decision.clone());
    let result = tokio::time::timeout(Duration::from_secs(8), output)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["output"], "DETACHED_COMMAND_RAN");
    assert_eq!(result["exit_code"], 0);
    server.await.unwrap();
    std::fs::write(worker.root.path().join("release-successor-model"), []).unwrap();
    let next = worker.until(|p| matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { label, .. }))) if label == "Pi: dispatch_probe")).await;
    assert_eq!(next.key.unwrap().run, Some(successor));
    worker.authorized(7, approval(), Target::BindingOnly, decision);
    worker
        .until(|p| {
            p.key.is_some_and(|k| k.operation == OperationId(7))
                && matches!(p.fact, Fact::Refused(_))
        })
        .await;
    assert!(!worker.root.path().join("approved-tool.json").exists());
    worker.interrupt(8, successor).await;
    assert!(!worker.root.path().join("approved-tool.json").exists());
    worker.runtime.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "installed Pi loopback only"]
async fn dispatch_installed_pi_compacts_before_an_owned_callback_without_a_host_prompt() {
    use tokio::io::AsyncReadExt;
    let root = tempfile::tempdir().unwrap();
    for marker in ["callback-seed", "release-model", "no-initial-tool"] {
        std::fs::write(root.path().join(marker), []).unwrap();
    }
    let mut launch = installed_launch(root.path());
    launch.shared_extension_ui = true;
    let mut seed = Worker::launch(68, root, launch.clone()).await;
    for (id, text) in [
        (1, "OLDER_CALLBACK_CONTEXT ".repeat(60)),
        (2, "LATEST_CALLBACK_CONTEXT ".repeat(60)),
    ] {
        seed.prompt(id, &text).await;
        seed.until(settled).await;
    }
    seed.runtime.shutdown().await.unwrap();
    let root = seed.root;
    std::fs::remove_file(root.path().join("callback-seed")).unwrap();
    std::fs::write(root.path().join("callback-autocompact"), []).unwrap();
    let session = std::fs::read_dir(root.path().join("sessions"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|file| file.extension().is_some_and(|ext| ext == "jsonl"))
        .unwrap();
    launch.session = Some(session.to_str().unwrap().to_owned());
    let bridge = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token = "a".repeat(64);
    let url = format!("http://{}/tasks", bridge.local_addr().unwrap());
    let (give, delivered) = tokio::sync::oneshot::channel();
    let (acked, ack) = tokio::sync::oneshot::channel();
    let expected = token.clone();
    let server = tokio::spawn(async move {
        let mut delivery = Some(delivered);
        let task = "b".repeat(32);
        let receipt = "c".repeat(32);
        loop {
            let (mut conn, _) = bridge.accept().await.unwrap();
            let request = read_bridge_request(&mut conn, &expected).await;
            let value = match request["action"].as_str() {
                Some("receive") => {
                    let Some(trigger) = delivery.take() else {
                        // The task endpoint holds the next long poll while the callback runs.
                        tokio::spawn(async move {
                            let _ = conn.read_u8().await;
                        });
                        continue;
                    };
                    trigger.await.unwrap();
                    serde_json::json!({"task_id":task,"receipt":receipt,"content":"LOCAL_CALLBACK_ONLY"})
                }
                Some("receipt") => {
                    assert_eq!(request["task_id"], task);
                    assert_eq!(request["receipt"], receipt);
                    let _ = acked.send(());
                    break;
                }
                other => panic!("unexpected bridge request {other:?}"),
            };
            bridge_reply(&mut conn, value).await;
        }
    });
    launch.app_bridge = Some(e_adapter_pi::process::PiAppBridge::new(
        url,
        token,
        true,
        vec![],
    ));
    let mut worker = Worker::launch(69, root, launch).await;
    give.send(()).unwrap();
    let run = worker
        .until(|p| matches!(p.fact, Fact::NativeRun))
        .await
        .key
        .unwrap();
    let input = worker
        .until(|p| matches!(evidence(p), Some(RuntimeEventKind::CallbackInput { .. })))
        .await;
    assert_eq!(input.key, Some(run));
    assert!(worker.seen.iter().any(|p| p.key == Some(run) && matches!(evidence(p), Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) if matches!(record.fact, TimelineFact::AutoCompactionFinished { .. }))));
    worker
        .until(|p| {
            p.key == Some(run)
                && matches!(evidence(p), Some(RuntimeEventKind::NativeControlFinished))
        })
        .await;
    tokio::time::timeout(Duration::from_secs(8), ack)
        .await
        .unwrap()
        .unwrap();
    server.await.unwrap();
    assert!(
        std::fs::read_to_string(worker.root.path().join("model-requests.jsonl"))
            .unwrap()
            .contains("LOCAL_CALLBACK_ONLY")
    );
    assert!(!worker.seen.iter().any(|p| matches!(
        evidence(p),
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
            InteractionEvent::PromptDispatched { .. }
        )))
    )));
    worker.runtime.shutdown().await.unwrap();
}

async fn approve_installed_tool(worker: &mut Worker, operation: u64) {
    let tool = worker
        .until(|p| {
            matches!(
                evidence(p),
                Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::Approval {
                        review: Some(_),
                        ..
                    }
                )))
            )
        })
        .await;
    let review = tool_review(&tool);
    assert!(matches!(review.automation, Some(ToolOperation::Native)));
    assert!(!worker.root.path().join("approved-tool.json").exists());
    let key = review.key.clone();
    let (_, auth) = Revoker::issue(
        key.binding,
        OperationId(operation),
        Scope::Decision(DecisionKey {
            owner: tool.key.expect("decision owner"),
            kind: DecisionKind::Tool,
            request: key.request_id.clone(),
        }),
    );
    worker
        .sender()
        .try_submit(
            CommandEnvelope {
                operation: OperationId(operation),
                command: RuntimeCommand::Agent(AgentRequest::DecideApproval {
                    key,
                    decision: ApprovalDecision::Approve,
                }),
            },
            Target::Run(tool.key.expect("operation projection").run.unwrap()),
            Some(auth),
            None,
        )
        .unwrap();
}

fn tool_review(projection: &Projection) -> &e_runtime::ApprovalReview {
    match evidence(projection) {
        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
            review: Some(review),
            ..
        }))) => review,
        _ => panic!("expected Pi tool review, got {projection:?}"),
    }
}
