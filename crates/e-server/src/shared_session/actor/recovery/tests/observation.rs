use super::*;

#[tokio::test]
async fn session_observation_transport_permissions_and_live_status() -> anyhow::Result<()> {
    use crate::delegation::{Bridge, Request};
    use crate::storage::{BindingId, Record, RecordId, RunId};
    use e_runtime::{
        agent::{ActivityState, TimelineFact},
        ApprovalDecision,
    };
    use serde_json::{json, Value};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Isolate permission preferences from other tests and the user's configuration.
    if std::env::var_os("EAGENT_OBSERVATION_TEST_CHILD").is_none() {
        let config = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "shared_session::actor::recovery::tests::observation::session_observation_transport_permissions_and_live_status", "--nocapture"])
            .env("EAGENT_OBSERVATION_TEST_CHILD", "1")
            .env("EAGENT_CONFIG_DIR", config.path())
            .status()?;
        assert!(status.success());
        return Ok(());
    }

    async fn call(
        actor: &mut Actor,
        out: &mut mpsc::Receiver<Wire>,
        name: &str,
        args: Value,
        decision: ApprovalDecision,
    ) -> anyhow::Result<Result<Value, String>> {
        let binding = actor.binding().unwrap();
        let bridge = &actor.tasks.bridge.as_ref().unwrap().1;
        let host = bridge.host_mcp();
        let pi = actor.backend == BackendId::Pi;
        let url = if pi { &bridge.url } else { &host.url };
        let (address, path) = url
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let address = address.to_owned();
        let path = path.to_owned();
        let body = if pi {
            let mut body = args.clone();
            body["session_id"] = json!("native");
            body["action"] = json!(name.trim_start_matches("e_"));
            body
        } else { json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}) }.to_string();
        let wire = async move {
            let mut socket = tokio::net::TcpStream::connect(&address).await?;
            socket.write_all(format!("POST /{path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{body}",host.bearer_token,body.len()).as_bytes()).await?;
            let mut response = String::new();
            socket.read_to_string(&mut response).await?;
            Ok::<_, anyhow::Error>(response)
        };
        tokio::pin!(wire);
        let request: Request = tokio::select! {
            request = actor.tasks.bridge.as_mut().unwrap().1.recv() => request,
            result = &mut wire => panic!("bridge did not dispatch: {result:?}"),
        };
        actor.bridge_request(binding, request).await;
        if actor.history_access.reviewing() {
            let review = std::iter::from_fn(|| out.try_recv().ok())
                .find_map(|row| match row.as_ref() {
                    ServerMessage::Update {
                        update:
                            Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                                review: Some(review),
                                ..
                            })),
                        ..
                    } => Some(review.clone()),
                    _ => None,
                })
                .expect("raw field release must reach the local controller");
            assert!(review
                .fields
                .iter()
                .any(|f| f.label == "Source conversation"
                    && f.value == args["conversation_id"].as_str().unwrap()));
            actor.decide_history_access(review.key, decision).await?;
        }
        let response = timeout(Duration::from_secs(5), wire).await??;
        let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1)?;
        Ok(if pi {
            if response.starts_with("HTTP/1.1 200") {
                Ok(body)
            } else {
                Err(body["error"].as_str().unwrap().into())
            }
        } else {
            let text = body["result"]["content"][0]["text"].as_str().unwrap();
            if body["result"]["isError"] == true {
                Err(text.into())
            } else {
                Ok(serde_json::from_str(text)?)
            }
        })
    }

    for level in ["manual", "automatic", "full"] {
        std::fs::write(
            crate::permissions::path()?,
            format!("[permissions]\nlevel = \"{level}\"\n"),
        )?;
        for backend in [BackendId::Pi, BackendId::Dsh] {
            let root = tempfile::tempdir()?;
            let (mut actor, mut peer) = conversation(root.path(), backend, Ok(())).await?;
            let binding = actor.binding().unwrap();
            actor.tasks.bridge = Some((
                binding,
                if backend == BackendId::Pi {
                    Bridge::shared_pi(false, false).await?
                } else {
                    Bridge::shared_mcp(backend, false, false).await?
                },
            ));
            let (tx, mut out) = mpsc::channel(128);
            actor.subscriptions.register(7, None, None, tx, None);
            submit(&mut actor, "Observe another conversation").await?;
            actor.dispatch_queued().await?;
            dispatched(&mut peer).await;
            let prompt = actor.scheduler.prompt().unwrap();
            actor
                .native(run_batch(
                    binding,
                    1,
                    vec![
                        (prompt, Fact::Reserved),
                        (
                            prompt,
                            interaction(InteractionEvent::PromptDispatched {
                                session_id: "native".into(),
                                request_id: "first".into(),
                                record_id: None,
                            }),
                        ),
                        (
                            prompt,
                            interaction(InteractionEvent::PromptAdmission {
                                session_id: "native".into(),
                                request_id: "first".into(),
                                expects_run: true,
                            }),
                        ),
                        (prompt, status(AgentStatus::Running)),
                    ],
                ))
                .await?;
            let unavailable = call(
                &mut actor,
                &mut out,
                "e_session_list",
                json!({}),
                ApprovalDecision::Approve,
            )
            .await?;
            assert!(unavailable.unwrap_err().contains("live local controller"));
            for (name, args) in [
                (
                    "e_session_watch",
                    json!({"conversation_id":ConversationId::random()?,"purpose":"wait"}),
                ),
                ("e_session_watches", json!({})),
                ("e_session_unwatch", json!({"watch_id":"not-owned"})),
            ] {
                let denied =
                    call(&mut actor, &mut out, name, args, ApprovalDecision::Approve).await?;
                assert!(denied.unwrap_err().contains("live local controller"));
            }
            actor.subscriptions.take_control(7)?;
            let mut facts = Vec::new();
            for (id, name) in [("lookup", "e_session_read"), ("ordinary", "ordinary_tool")] {
                let call = e_runtime::tool_observation::ToolCall::custom(
                    None,
                    Some(name),
                    Some("e-agent"),
                    None,
                )
                .invoke(id, ActivityState::Running)
                .fact();
                let result = TimelineFact::ToolResult {
                    activity_id: id.into(),
                    output: "saved result".into(),
                    state: ActivityState::Success,
                    output_truncated: false,
                    execution_metrics: None,
                    starts_thinking: false,
                    mutation_diff: None,
                    mutation_hunks: vec![],
                };
                for fact in [call, result] {
                    facts.push((
                        prompt,
                        Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
                            TimelineEvent::Append(e_runtime::agent::TimelineRecord {
                                sequence: None,
                                time_ms: None,
                                surface: None,
                                source_sequences: vec![],
                                fact,
                            }),
                        ))),
                    ));
                }
            }
            let event = run_batch(binding, 2, facts);
            let mut tracked = crate::storage::tracking::Commands::default();
            let event = match super::super::super::tool_preview::prepare(
                &mut actor,
                event,
                &mut tracked,
            )? {
                Ok(event) => event,
                Err(pending) => {
                    let (event, missing) = pending.await;
                    assert!(!missing, "expected captured tools");
                    event
                }
            };
            actor.native(event).await?;
            let stored_tools = crate::storage::Inspection::new(Some(actor.store.root.clone()))
                .session_search(
                    actor.id.clone(),
                    serde_json::from_value(json!({"kind":"tool_summary"}))?,
                )
                .await?;
            assert_eq!(stored_tools["records"].as_array().unwrap().len(), 1,
                "observation tool output must not be copied into caller history; ordinary tools must remain: {backend:?}/{level} {stored_tools}");
            let foreign_workspace = root.path().join("foreign");
            std::fs::create_dir(&foreign_workspace)?;
            let target_id = ConversationId::random()?;
            let target = actor
                .store
                .create(target_id.clone(), foreign_workspace, "Observed".into())
                .await?;
            let stored = BindingId::random()?;
            target
                .add_binding(crate::storage::Binding {
                    id: stored.clone(),
                    agent_instance: "pi".into(),
                    compatibility: "test".into(),
                    native: None,
                })
                .await?;
            target
                .activate(None, stored.clone(), RecordId::random()?)
                .await?;
            let payload = "original 雪🙂 payload";
            let snapshot_id = RecordId::random()?;
            e_runtime::tool_snapshot::write_capture(
                &actor.store.root,
                target_id.as_str(),
                snapshot_id.as_str(),
                &TimelineFact::ToolResult {
                    activity_id: "tool".into(),
                    output: "summary".into(),
                    state: ActivityState::Success,
                    output_truncated: false,
                    execution_metrics: None,
                    starts_thinking: false,
                    mutation_diff: None,
                    mutation_hunks: vec![],
                },
                Some(json!(payload)),
            )?;
            let mut records = Vec::new();
            for _ in 0..3 {
                let id = RecordId::random()?;
                target
                    .append(Record {
                        id: id.clone(),
                        binding: stored.clone(),
                        run: Some(RunId::random()?),
                        native_item: None,
                        content: RecordContent::ToolSummary {
                            tool: "Read".into(),
                            summary: "Completed".into(),
                            facts: Default::default(),
                            preview: Some((
                                "private".into(),
                                Box::new(e_runtime::tool_snapshot::ToolSnapshot {
                                    conversation: target_id.as_str().into(),
                                    call: None,
                                    result: Some(snapshot_id.as_str().into()),
                                    raw_call: None,
                                }),
                            )),
                        },
                        attachments: vec![],
                    })
                    .await?;
                records.push(id);
            }
            let service = crate::shared_session::Service::new(actor.store.clone());
            actor.registry = Arc::downgrade(&service.0);
            drop(target);
            let watch = json!({"conversation_id":target_id,"purpose":"review outcome"});
            let absent = call(
                &mut actor,
                &mut out,
                "e_session_watch",
                watch.clone(),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(absent["status"], "unavailable");
            let target_tx = {
                let mut sessions = service.0.sessions.lock().unwrap();
                service.0.start_actor(
                    &mut sessions,
                    target_id.clone(),
                    None,
                    BranchLaunch::default(),
                )?
            };
            timeout(Duration::from_secs(5), async {
                loop {
                    let ready = service
                        .0
                        .sessions
                        .lock()
                        .unwrap()
                        .entries
                        .get(&target_id)
                        .is_some_and(|s| s.presence.frontend().is_some());
                    if ready {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await?;
            let listed = call(
                &mut actor,
                &mut out,
                "e_session_list",
                json!({"name":"Observed","all_workspaces":true}),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(listed["resolution"], "unique");
            assert_eq!(listed["sessions"][0]["id"], json!(target_id));
            let observed = call(
                &mut actor,
                &mut out,
                "e_session_status",
                json!({"conversation_id":target_id}),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(observed["live"]["status"], json!(AgentStatus::Idle));
            assert!(observed["live"]["active_tools"]
                .as_array()
                .unwrap()
                .is_empty());
            assert!(!observed.to_string().contains(payload));
            let idle = call(
                &mut actor,
                &mut out,
                "e_session_watch",
                watch,
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(idle["status"], "already_idle");
            let watches = call(
                &mut actor,
                &mut out,
                "e_session_watches",
                json!({}),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(watches["watches"], json!([]));
            let search = call(&mut actor,&mut out,"e_session_search",json!({"conversation_id":target_id,"search":{"kind":"tool_summary","limit":1,"order":"asc"}}),ApprovalDecision::Approve).await?.unwrap();
            assert_eq!(search["records"][0]["id"], json!(records[0]));
            assert!(!search["next"].is_null());
            let read = |record: &RecordId| json!({"conversation_id":target_id,"read":{"id":record,"field":"result","bytes":4}});
            let denied = call(
                &mut actor,
                &mut out,
                "e_session_read",
                read(&records[0]),
                ApprovalDecision::Deny,
            )
            .await?
            .unwrap();
            if level != "full" {
                assert_eq!(denied["result"]["status"], "denied");
            }
            actor.withdraw_history_access("cancelled");
            let page = call(
                &mut actor,
                &mut out,
                "e_session_read",
                read(&records[1]),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(page["result"]["text"], "orig");
            let mut next = read(&records[1]);
            next["read"]["grant"] = page["result"]["grant"].clone();
            next["read"]["offset"] = page["result"]["next_offset"].clone();
            let mut wrong = next.clone();
            wrong["conversation_id"] = json!(actor.id);
            assert!(call(
                &mut actor,
                &mut out,
                "e_session_read",
                wrong,
                ApprovalDecision::Approve
            )
            .await?
            .is_err());
            let mut wrong = next.clone();
            wrong["read"]["offset"] = json!(5);
            assert!(call(
                &mut actor,
                &mut out,
                "e_session_read",
                wrong,
                ApprovalDecision::Approve
            )
            .await?
            .is_err());
            let mut text = page["result"]["text"].as_str().unwrap().to_owned();
            loop {
                let page = call(
                    &mut actor,
                    &mut out,
                    "e_session_read",
                    next.clone(),
                    ApprovalDecision::Approve,
                )
                .await?
                .unwrap();
                text.push_str(page["result"]["text"].as_str().unwrap());
                if page["result"]["next_offset"].is_null() {
                    break;
                }
                next["read"]["offset"] = page["result"]["next_offset"].clone();
            }
            assert_eq!(text, payload);
            let spent = call(
                &mut actor,
                &mut out,
                "e_session_read",
                read(&records[1]),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            assert_eq!(spent["result"]["status"], "permission_spent");
            let page = call(
                &mut actor,
                &mut out,
                "e_session_read",
                read(&records[2]),
                ApprovalDecision::Approve,
            )
            .await?
            .unwrap();
            let mut resume = read(&records[2]);
            resume["read"]["grant"] = page["result"]["grant"].clone();
            resume["read"]["offset"] = page["result"]["next_offset"].clone();
            let (tx, _other) = mpsc::channel(16);
            actor.subscriptions.register(8, None, None, tx, None);
            actor.update_subscriptions(|subscriptions| subscriptions.take_control(8))?;
            assert!(call(
                &mut actor,
                &mut out,
                "e_session_read",
                resume,
                ApprovalDecision::Approve
            )
            .await?
            .is_err());
            assert_eq!(
                actor.lease.as_ref().unwrap().unsettled(None).await?.len(),
                1
            );
            assert!(
                peer.commands.try_recv().is_err(),
                "observation must not dispatch native work"
            );
            assert!(
                actor.store.acquire(target_id.clone()).await.is_err(),
                "target lease must remain owned"
            );
            drop(target_tx);
            service.shutdown().await;
            actor.stop_worker().await;
        }
    }
    Ok(())
}
