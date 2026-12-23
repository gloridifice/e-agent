use super::*;
use e_runtime::operation::{
    Attempt, Batch, DecisionKey, DecisionKind, Fact, HoldReason, Refusal, Revoker, Scope, Target,
};

fn submit(
    runtime: &RuntimeHandle,
    id: u64,
    request: AgentRequest,
    target: Target,
    scope: Option<Scope>,
) {
    let operation = OperationId(id);
    let auth = scope.map(|scope| Revoker::issue(BINDING, operation, scope).1);
    runtime
        .command_sender()
        .try_submit(
            CommandEnvelope {
                operation,
                command: RuntimeCommand::Agent(request),
            },
            target,
            auth,
            None,
        )
        .unwrap();
}

async fn batch(runtime: &mut RuntimeHandle, matches: impl Fn(&Batch) -> bool) -> Batch {
    let event = until(
        runtime,
        |event| matches!(&event.kind, RuntimeEventKind::Operations(b) if matches(b)),
    )
    .await;
    let RuntimeEventKind::Operations(b) = event.kind else {
        unreachable!()
    };
    b
}

fn request(text: &str) -> AgentRequest {
    AgentRequest::Input {
        prompt: PromptInput::text(text),
    }
}
fn on(b: &Batch, id: u64, f: impl Fn(&Fact) -> bool) -> bool {
    b.facts
        .iter()
        .any(|p| p.key.is_some_and(|k| k.operation.0 == id) && f(&p.fact))
}
fn evidence(fact: &Fact) -> Option<&AgentEvent> {
    match fact.as_evidence()? {
        RuntimeEventKind::Agent(e) => Some(e),
        _ => None,
    }
}

pub(super) async fn check() {
    let root = tempfile::tempdir().unwrap();
    let mut launch = super::launch();
    launch.cwd = root.path().join("dispatch-acp");
    std::fs::create_dir(&launch.cwd).unwrap();
    let level = std::sync::Arc::new(std::sync::Mutex::new(PermissionLevel::Manual));
    let resolve = level.clone();
    launch.policy = LaunchPolicy::Managed(LivePermissions::new(move || *resolve.lock().unwrap()));
    let mut runtime = factory()
        .with_managed_authentication()
        .open_dispatch(launch)
        .unwrap();
    until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::Ready(_))
    })
    .await;

    submit(
        &runtime,
        1,
        AgentRequest::ModelSet {
            provider: "antigravity".into(),
            model: "variant-high".into(),
            reasoning_effort: None,
        },
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| on(b, 1, |f| matches!(f, Fact::RouteConfirmed(route) if route.model == "variant-high" && route.reasoning_effort.is_none()))).await;
    submit(
        &runtime,
        2,
        request("approved unknown tool"),
        Target::BindingOnly,
        None,
    );
    let b = batch(&mut runtime, |b| {
        on(b, 2, |f| {
            matches!(
                evidence(f),
                Some(AgentEvent::Interaction(InteractionEvent::Approval { .. }))
            )
        })
    })
    .await;
    let (owner, review) = b
        .facts
        .iter()
        .find_map(|p| match evidence(&p.fact) {
            Some(AgentEvent::Interaction(InteractionEvent::Approval {
                review: Some(review),
                ..
            })) => Some((p.key.unwrap(), review)),
            _ => None,
        })
        .unwrap();
    assert_eq!(review.automation, Some(ToolOperation::CurrentRequestOnly));
    *level.lock().unwrap() = PermissionLevel::Full;
    let key = review.key.clone();
    let decision = DecisionKey {
        owner,
        kind: DecisionKind::Tool,
        request: key.request_id.clone(),
    };
    let authorize = |operation, decision: DecisionKey| {
        submit(
            &runtime,
            operation,
            AgentRequest::DecideApproval {
                key: key.clone(),
                decision: ApprovalDecision::Approve,
            },
            Target::Run(owner.run.unwrap()),
            Some(Scope::Decision(decision)),
        )
    };
    authorize(
        3,
        DecisionKey {
            owner: Attempt {
                operation: OperationId(999),
                ..owner
            },
            ..decision.clone()
        },
    );
    batch(&mut runtime, |b| {
        on(b, 3, |f| matches!(f, Fact::Refused(Refusal::Failed(_))))
    })
    .await;
    submit(
        &runtime,
        4,
        AgentRequest::Steer {
            prompt: PromptInput::text("must not write"),
        },
        Target::Run(owner.run.unwrap()),
        None,
    );
    batch(&mut runtime, |b| {
        on(b, 4, |f| matches!(f, Fact::Refused(Refusal::Unsupported)))
    })
    .await;
    submit(
        &runtime,
        5,
        AgentRequest::DecideApproval {
            key,
            decision: ApprovalDecision::Approve,
        },
        Target::Run(owner.run.unwrap()),
        Some(Scope::Decision(decision)),
    );
    batch(&mut runtime, |b| {
        on(b, 5, |f| matches!(f, Fact::ReplyWritten))
    })
    .await;
    batch(&mut runtime, |b| {
        on(b, 2, |f| {
            matches!(
                evidence(f),
                Some(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                ))
            )
        })
    })
    .await;

    submit(
        &runtime,
        11,
        request("stop with a review"),
        Target::BindingOnly,
        None,
    );
    let review = batch(&mut runtime, |b| {
        on(b, 11, |f| {
            matches!(
                evidence(f),
                Some(AgentEvent::Interaction(InteractionEvent::Approval { .. }))
            )
        })
    })
    .await;
    let run = review
        .facts
        .iter()
        .find_map(|p| p.key.and_then(|k| k.run))
        .unwrap();
    submit(
        &runtime,
        12,
        AgentRequest::Interrupt,
        Target::Run(run),
        None,
    );
    let stopped = batch(&mut runtime, |b| {
        on(b, 12, |f| {
            matches!(
                f.as_evidence(),
                Some(RuntimeEventKind::NativeControlFinished)
            )
        })
    })
    .await;
    assert!(on(&stopped, 11, |f| matches!(
        evidence(f),
        Some(AgentEvent::Interaction(
            InteractionEvent::PromptSettlement {
                confirmed: true,
                ..
            }
        ))
    )));

    *level.lock().unwrap() = PermissionLevel::Automatic;
    submit(
        &runtime,
        6,
        request("automatic mode"),
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| {
        on(b, 6, |f| {
            matches!(
                evidence(f),
                Some(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                ))
            )
        })
    })
    .await;
    *level.lock().unwrap() = PermissionLevel::Manual;
    submit(
        &runtime,
        7,
        request("detached work"),
        Target::BindingOnly,
        None,
    );
    let detached = batch(&mut runtime, |b| on(b, 7, |f| matches!(f, Fact::Detached))).await;
    assert!(on(&detached, 7, |f| matches!(
        evidence(f),
        Some(AgentEvent::Interaction(
            InteractionEvent::PromptSettlement {
                confirmed: false,
                ..
            }
        ))
    )));
    submit(
        &runtime,
        8,
        AgentRequest::Interrupt,
        Target::Prompt(OperationId(7)),
        None,
    );
    batch(&mut runtime, |b| {
        on(b, 8, |f| {
            matches!(
                f,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::NoForeground,
                    ..
                })
            )
        })
    })
    .await;
    submit(
        &runtime,
        9,
        AgentRequest::ListSessions,
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| b.facts.iter().any(|p| p.key.is_none() && matches!(evidence(&p.fact), Some(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(&r.fact, TimelineFact::ToolResult { activity_id, .. } if activity_id == "detached-tool")))).await;
    batch(&mut runtime, |b| on(b, 9, |f| matches!(evidence(f), Some(AgentEvent::Session(SessionEvent::List { sessions, .. })) if sessions.len() == 1 && sessions[0].id == "fixture-session"))).await;
    submit(
        &runtime,
        10,
        request("blocked successor"),
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| {
        on(b, 10, |f| {
            matches!(
                f,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Recovery,
                    ..
                })
            )
        })
    })
    .await;
    runtime.shutdown().await.unwrap();

    let mut late = super::launch();
    late.cwd = root.path().join("late").join("dispatch-acp");
    std::fs::create_dir_all(&late.cwd).unwrap();
    std::fs::write(late.cwd.join("tool-during-setter"), []).unwrap();
    let mut runtime = factory()
        .with_managed_authentication()
        .open_dispatch(late)
        .unwrap();
    until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::Ready(_))
    })
    .await;
    submit(
        &runtime,
        1,
        AgentRequest::ModelSet {
            provider: "antigravity".into(),
            model: "variant-high".into(),
            reasoning_effort: None,
        },
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| b.facts.iter().any(|p| p.key.is_none() && matches!(evidence(&p.fact), Some(AgentEvent::Timeline(TimelineEvent::Append(r))) if matches!(&r.fact, TimelineFact::ToolResult { activity_id, .. } if activity_id == "tool-from-before-setter")))).await;
    batch(&mut runtime, |b| {
        on(
            b,
            1,
            |f| matches!(f, Fact::RouteConfirmed(route) if route.model == "variant-high"),
        )
    })
    .await;
    submit(
        &runtime,
        2,
        request("held after unsolicited work"),
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| {
        on(b, 2, |f| {
            matches!(
                f,
                Fact::Refused(Refusal::Unavailable {
                    reason: HoldReason::Recovery,
                    ..
                })
            )
        })
    })
    .await;
    runtime.shutdown().await.unwrap();

    let mut launch = super::launch();
    launch.cwd = root.path().join("partial-route-acp");
    std::fs::create_dir(&launch.cwd).unwrap();
    let mut runtime = factory().open_dispatch(launch).unwrap();
    until(&mut runtime, |e| {
        matches!(e.kind, RuntimeEventKind::Ready(_))
    })
    .await;
    submit(
        &runtime,
        1,
        AgentRequest::ModelSet {
            provider: "antigravity".into(),
            model: "second".into(),
            reasoning_effort: Some("high".into()),
        },
        Target::BindingOnly,
        None,
    );
    batch(&mut runtime, |b| {
        on(b, 1, |f| matches!(f, Fact::Refused(Refusal::Uncertain(_))))
    })
    .await;
    assert!(runtime.join().await.is_err());
}

pub(super) fn peer(cwd: &str) {
    let mut lines = io::stdin()
        .lock()
        .lines()
        .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap());
    let mut current = "variant-low";
    let mut mode = "default";
    let mut oauth = false;
    let modes = || json!([{"id":"default","name":"Default"},{"id":"auto","name":"Auto"}]);
    let config = |effort: &str| {
        json!([
            {"id":"m","category":"model","type":"select","currentValue":"variant","options":[{"value":"variant","name":"Variant"}]},
            {"id":"e","category":"thought_level","type":"select","currentValue":effort,"options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}
        ])
    };
    let permission = |id, session, tool: Value| {
        emit(
            json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":session,"toolCall":tool,"options":[{"optionId":"once","kind":"allow_once","name":"Allow once"},{"optionId":"always","kind":"allow_always","name":"Always"}]}}),
        )
    };
    while let Some(msg) = lines.next() {
        let id = &msg["id"];
        let p = &msg["params"];
        match msg["method"].as_str().unwrap() {
            "initialize" => reply(
                id,
                json!({"protocolVersion":1,"authMethods":[{"id":"oauth-personal"}],"agentCapabilities":{"sessionCapabilities":{"list":{}}}}),
            ),
            "authenticate" => {
                assert_eq!(p["methodId"], "oauth-personal");
                oauth = true;
                reply(id, json!({}));
            }
            "session/new" => {
                assert!(oauth);
                assert_eq!(p["cwd"], cwd);
                reply(
                    id,
                    json!({"sessionId":"fixture-session","cwd":cwd,"modes":{"currentModeId":mode,"availableModes":modes()},"models":{"currentModelId":current,"availableModels":[{"modelId":"variant-low","name":"Low"},{"modelId":"variant-high","name":"High"}]},"configOptions":config("low")}),
                );
            }
            "session/set_model" => {
                assert_eq!(
                    p,
                    &json!({"sessionId":"fixture-session","modelId":"variant-high"})
                );
                current = "variant-high";
                if std::path::Path::new(cwd)
                    .join("tool-during-setter")
                    .exists()
                {
                    update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-from-before-setter","kind":"other","title":"Late tool","status":"completed"}),
                    );
                }
                update(
                    json!({"sessionUpdate":"config_option_update","configOptions":config("high")}),
                );
                reply(id, json!({}));
            }
            "session/set_mode" => {
                assert_eq!(p["sessionId"], "fixture-session");
                mode = match p["modeId"].as_str() {
                    Some("auto") if mode == "default" => "auto",
                    Some("default") if mode == "auto" => "default",
                    _ => panic!("unexpected native mode write"),
                };
                reply(id, json!({}));
            }
            "session/prompt" => {
                assert_eq!(current, "variant-high");
                assert_eq!(p["sessionId"], "fixture-session");
                match p["prompt"][0]["text"].as_str().unwrap() {
                    "approved unknown tool" => {
                        assert_eq!(mode, "default");
                        let tool = json!({"toolCallId":"opaque","kind":"unknown_future_tool","title":"Opaque tool","rawInput":{"cwd":"elsewhere","operation":"opaque"}});
                        permission("foreign", "foreign-session", tool.clone());
                        let refusal = lines.next().unwrap();
                        assert_eq!(refusal["id"], "foreign");
                        assert_eq!(refusal["result"]["outcome"]["outcome"], "cancelled");
                        update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"opaque","kind":"execute","title":"Earlier native announcement","rawInput":{"command":"earlier"}}),
                        );
                        permission("live", "fixture-session", tool);
                        let answer = lines.next().unwrap();
                        assert_eq!(answer["id"], "live");
                        assert_eq!(
                            answer["result"]["outcome"],
                            json!({"outcome":"selected","optionId":"once"})
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"opaque","status":"completed"}),
                        );
                    }
                    "stop with a review" => {
                        update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"stop-tool","kind":"other","title":"Pending tool"}),
                        );
                        permission(
                            "stopping",
                            "fixture-session",
                            json!({"toolCallId":"stop-tool","kind":"other","title":"Pending tool","rawInput":{"operation":"wait"}}),
                        );
                        let cancel = lines.next().unwrap();
                        assert_eq!(cancel["method"], "session/cancel");
                        assert_eq!(cancel["params"]["sessionId"], "fixture-session");
                        let refusal = lines.next().unwrap();
                        assert_eq!(refusal["id"], "stopping");
                        assert_eq!(refusal["result"]["outcome"]["outcome"], "cancelled");
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"stop-tool","status":"cancelled"}),
                        );
                        reply(id, json!({"stopReason":"cancelled"}));
                        continue;
                    }
                    "automatic mode" => assert_eq!(mode, "auto"),
                    "detached work" => {
                        assert_eq!(mode, "default");
                        update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"detached-tool","kind":"other","title":"Detached tool","status":"in_progress"}),
                        );
                    }
                    other => panic!("unexpected or duplicated native input: {other}"),
                }
                reply(id, json!({"stopReason":"end_turn"}));
            }
            "session/list" => {
                assert_eq!(p["cwd"], cwd);
                emit(json!({"jsonrpc":"2.0","id":id,"method":"fs/read_text_file","params":{}}));
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"detached-tool","status":"completed"}),
                );
                let refusal = lines.next().unwrap();
                assert_eq!(&refusal["id"], id);
                assert_eq!(refusal["error"]["code"], -32601);
                reply(
                    id,
                    json!({"sessions":[{"sessionId":"fixture-session","cwd":cwd}]}),
                );
            }
            method => panic!("unexpected native method: {method}"),
        }
    }
}
