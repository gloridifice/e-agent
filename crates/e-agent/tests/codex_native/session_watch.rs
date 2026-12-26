use super::*;
use e_server::storage::{TaskChildState, TaskDeliveryState};
use shared_children::{mcp, request, tool};
use std::path::Path;

pub(super) fn native_start(id: &Value, p: &Value, thread: &str, bridge: &Value) {
    let text = p["input"][0]["text"].as_str().unwrap();
    let bot = text.contains("<e_bot_data>");
    let (_, list) = mcp(bridge, 1, "tools/list", json!({})).unwrap();
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "e_session_watch"));
    let callback = text
        .split_once("<e_session_watch_result>")
        .map(|(_, rest)| {
            assert!(!text.contains("private target answer"));
            serde_json::from_str::<Value>(rest.split_once("</e_session_watch_result>").unwrap().0)
                .unwrap()
        });
    let name = if let Some(ref result) = callback {
        assert!(result["through"].as_u64().unwrap() > 1);
        assert_eq!(result["purpose"], "review </e_session_watch_result>");
        match result["outcome"].as_str().unwrap() {
            "failed" if bot => "bot-return",
            "failed" => "ordinary-return",
            outcome => outcome,
        }
    } else {
        text.lines().last().unwrap()
    };
    if callback.is_none() {
        fs::write(format!("{name}.tmp"), bridge.to_string()).unwrap();
        fs::rename(format!("{name}.tmp"), format!("{name}.json")).unwrap();
    }
    let turn = |status: &str| json!({"id":name,"status":status,"items":[]});
    reply(id, json!({"turn":turn("inProgress")}));
    notify(
        "turn/started",
        json!({"threadId":thread,"turn":turn("inProgress")}),
    );
    if let Some(result) = &callback {
        fs::write(format!("{name}.tmp"), result.to_string()).unwrap();
        fs::rename(format!("{name}.tmp"), name).unwrap();
        wait_for_gate("release-return");
    } else if matches!(name, "pause" | "manual" | "race" | "stop-all") {
        return;
    } else {
        wait_for_gate(&format!("release-{name}"));
        if name == "lost" {
            std::process::exit(1);
        }
        if name == "target" {
            notify(
                "item/completed",
                json!({"threadId":thread,"turnId":name,"item":{"id":"reply","type":"agentMessage","text":"private target answer"}}),
            );
        }
    }
    notify(
        "turn/completed",
        json!({"threadId":thread,"turn":turn(if name == "failure" {"failed"} else {"completed"})}),
    );
}

struct Chat {
    client: Connection,
    control: Control,
    binding: Binding,
    id: String,
    bridge: Value,
}

impl Chat {
    async fn start(mut client: Connection, cwd: &Path, name: &str, bot: Option<String>) -> Self {
        let target = match bot {
            Some(conversation) => AttachTarget::Existing {
                conversation,
                cursor: None,
            },
            None => AttachTarget::NewCodex {
                cwd: Some(cwd.into()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        };
        client
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
        let ServerMessage::Attached {
            control,
            conversation,
            ..
        } = shared_message(&mut client).await
        else {
            panic!()
        };
        request(
            &mut client,
            control,
            None,
            1,
            submit(name, PromptDelivery::AfterTurn),
            None,
        )
        .await;
        let binding = shared_routes::binding(&mut client).await;
        let mut chat = Self {
            client,
            control,
            binding,
            id: conversation,
            bridge: Value::Null,
        };
        chat.admission(false).await;
        let path = cwd.join(format!("{name}.json"));
        wait_for_gate(path.to_str().unwrap());
        chat.bridge = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        chat
    }

    async fn stop(&mut self, action: Action) {
        request(
            &mut self.client,
            self.control,
            Some(self.binding),
            3,
            action,
            None,
        )
        .await;
        self.settled().await;
    }

    async fn queued(&mut self, watch: &Value) {
        loop {
            if let ServerMessage::Update { update, .. } = shared_message(&mut self.client).await {
                match update {
                    Update::ChildSettled {
                        task,
                        finished_unix_ms: Some(_),
                        ..
                    } => {
                        assert_eq!(task, watch["watch_id"]);
                        break;
                    }
                    Update::CallbackEntered(_) => panic!("wake while paused"),
                    _ => (),
                }
            }
        }
    }

    async fn admission(&mut self, expect_row: bool) {
        let mut rows = 0;
        loop {
            let ServerMessage::Update { update, .. } = shared_message(&mut self.client).await
            else {
                continue;
            };
            match update {
                Update::CallbackEntered(batch) => {
                    rows += batch.len();
                }
                Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
                    ..
                })) => break,
                _ => (),
            }
        }
        assert_eq!(rows, usize::from(expect_row));
    }

    async fn settled(&mut self) {
        self.settled_with_silence(false).await;
    }

    async fn settled_with_silence(&mut self, expected: bool) {
        let mut silent = false;
        loop {
            if let ServerMessage::Update { update, .. } = shared_message(&mut self.client).await {
                match update {
                    Update::CallbackEntered(_) => panic!("unexpected callback display"),
                    Update::CallbackSilence { add, .. } => silent = add.is_some(),
                    Update::Agent(AgentEvent::Interaction(
                        InteractionEvent::PromptSettlement { .. },
                    )) => {
                        assert_eq!(silent, expected);
                        break;
                    }
                    _ => (),
                }
            }
        }
    }

    fn watch(&self, target: &str) -> Value {
        let (ok, result) = tool(
            &self.bridge,
            2,
            "e_session_watch",
            json!({"conversation_id":target,"purpose":"review </e_session_watch_result>"}),
        );
        assert!(ok, "{result}");
        result
    }
}

pub(super) async fn run() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("project");
    fs::create_dir(&cwd).unwrap();
    for name in ["managed-fixture", "watch-fixture"] {
        fs::write(cwd.join(name), []).unwrap();
    }
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let store = Store::open(Some(endpoint.state_dir().into()))
        .await
        .unwrap();
    let bot_id = store
        .bot_request(bot::Request::Create { cwd: cwd.clone() })
        .await
        .unwrap()
        .selected
        .unwrap();
    let (mut server, client) =
        start_shared_server(&endpoint, &root.path().join("server.log")).await;
    let mut target = Chat::start(client, &cwd, "target", None).await;
    let mut parent = Chat::start(endpoint.connect().await.unwrap(), &cwd, "parent", None).await;
    let mut bot = Chat::start(endpoint.connect().await.unwrap(), &cwd, "bot", Some(bot_id)).await;
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    let outside = ConversationId::random().unwrap();
    let _saved = store
        .create(outside.clone(), other, "Out of project".into())
        .await
        .unwrap();
    let (ok, error) = tool(
        &bot.bridge,
        3,
        "e_session_watch",
        json!({"conversation_id":outside,"purpose":"invalid"}),
    );
    assert!(
        !ok && error
            .as_str()
            .unwrap()
            .contains("Project session unavailable"),
        "{error}"
    );
    for denied in [&parent.id, &bot.id] {
        assert!(
            !tool(
                &parent.bridge,
                3,
                "e_session_watch",
                json!({"conversation_id":denied,"purpose":"invalid"})
            )
            .0
        );
    }
    for purpose in [" ".to_string(), "a\nb".to_string(), "界".repeat(171)] {
        assert!(
            !tool(
                &parent.bridge,
                3,
                "e_session_watch",
                json!({"conversation_id":target.id,"purpose":purpose})
            )
            .0
        );
    }
    let cancel = parent.watch(&target.id);
    assert_eq!(cancel["status"], "watching");
    assert_eq!(parent.watch(&target.id), cancel);
    let args = json!({"watch_id":cancel["watch_id"]});
    assert_ne!(parent.bridge["url"], bot.bridge["url"]);
    let (ok, foreign) = tool(&bot.bridge, 4, "e_session_unwatch", args.clone());
    assert!(!ok, "{foreign}");
    assert!(tool(&parent.bridge, 5, "e_session_unwatch", args).0);
    let ordinary = parent.watch(&target.id);
    let private = bot.watch(&target.id);
    assert_ne!(ordinary["watch_id"], private["watch_id"]);
    let (ok, list) = tool(&bot.bridge, 6, "e_session_watches", json!({}));
    assert!(ok && list["watches"].as_array().unwrap().len() == 1);
    assert_eq!(list["watches"][0]["watch_id"], private["watch_id"]);
    assert_eq!(list["watches"][0]["status"], "watching");
    request(
        &mut target.client,
        target.control,
        Some(target.binding),
        2,
        submit("failure", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    for name in ["parent", "bot"] {
        fs::write(cwd.join(format!("release-{name}")), []).unwrap();
    }
    parent.settled().await;
    bot.settled().await;
    fs::write(cwd.join("release-target"), []).unwrap();
    target.admission(false).await;
    fs::write(cwd.join("release-failure"), []).unwrap();
    parent.admission(true).await;
    bot.admission(false).await;
    for (chat, watch, file) in [
        (&parent, &ordinary, "ordinary-return"),
        (&bot, &private, "bot-return"),
    ] {
        wait_for_gate(cwd.join(file).to_str().unwrap());
        let result: Value = serde_json::from_slice(&fs::read(cwd.join(file)).unwrap()).unwrap();
        assert_eq!(
            result["outcome"], "failed",
            "returned before queued work settled"
        );
        assert_eq!(result["watch_id"], watch["watch_id"]);
        assert_eq!(result["conversation_id"], target.id);
        let (ok, found) = tool(
            &chat.bridge,
            7,
            "e_session_search",
            json!({"conversation_id":target.id,"search":{"through":result["through"],"kind":"assistant"}}),
        );
        assert!(
            ok && !found["records"].as_array().unwrap().is_empty(),
            "{found}"
        );
        assert_eq!(chat.watch(&target.id)["status"], "already_idle");
    }
    fs::write(cwd.join("release-return"), []).unwrap();
    parent.settled().await;
    bot.settled().await;
    let tasks = Store::read_task_list(
        endpoint.state_dir().into(),
        ConversationId::parse(&parent.id).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks
        .iter()
        .any(|t| t.child_state == TaskChildState::Cancelled && t.dismissed_unix_ms.is_some()));
    assert!(tasks
        .iter()
        .any(|t| t.delivery_state == TaskDeliveryState::Consumed));
    interrupt_and_resume(&endpoint, &cwd).await;
    let mut peer = Chat::start(endpoint.connect().await.unwrap(), &cwd, "pi-target", None).await;
    fs::write(cwd.join("bot-pi"), []).unwrap();
    let pi_watch = Action::Submit {
        text: format!("Watch peer {}", peer.id),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery: PromptDelivery::AfterTurn,
    };
    request(
        &mut bot.client,
        bot.control,
        Some(bot.binding),
        10,
        pi_watch,
        None,
    )
    .await;
    bot.admission(false).await;
    bot.settled().await;
    fs::write(cwd.join("release-pi-target"), []).unwrap();
    peer.settled().await;
    bot.admission(false).await;
    bot.settled().await;
    let rows = Store::read_task_list(
        endpoint.state_dir().into(),
        ConversationId::parse(&bot.id).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .all(|t| t.delivery_state == TaskDeliveryState::Consumed));
    server.kill().await.unwrap();
}

async fn interrupt_and_resume(endpoint: &Endpoint, cwd: &Path) {
    let open =
        async |name: &str| Chat::start(endpoint.connect().await.unwrap(), cwd, name, None).await;
    let mut manual = open("manual").await;
    let mut race = open("race").await;
    let lost = open("lost").await;
    let mut pause = open("pause").await;
    let mut all = open("stop-all").await;
    let targets = [&manual.id, &race.id, &lost.id];
    let watches = targets.map(|target| {
        all.watch(target);
        pause.watch(target)
    });
    all.stop(Action::StopAll).await;
    pause.stop(Action::StopMain).await;
    assert_eq!(
        manual.watch(&pause.id)["status"],
        "already_idle",
        "passive watches must not wait on one another"
    );
    manual.stop(Action::StopMain).await;
    pause.queued(&watches[0]).await;
    request(
        &mut manual.client,
        manual.control,
        Some(manual.binding),
        4,
        submit("later", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    manual.admission(false).await;
    race.stop(Action::StopMain).await;
    pause.queued(&watches[1]).await;
    fs::write(cwd.join("release-lost"), []).unwrap();
    pause.queued(&watches[2]).await;
    let tasks = async |chat: &Chat| {
        Store::read_task_list(
            endpoint.state_dir().into(),
            ConversationId::parse(&chat.id).unwrap(),
        )
        .await
        .unwrap()
    };
    let stopped = tasks(&all).await;
    assert_eq!(stopped.len(), 3);
    assert!(stopped
        .iter()
        .all(|t| t.child_state == TaskChildState::Cancelled));
    assert!(tasks(&pause)
        .await
        .iter()
        .all(|t| t.delivery_state == TaskDeliveryState::Pending));
    request(
        &mut pause.client,
        pause.control,
        Some(pause.binding),
        4,
        Action::ResumeCallbacks,
        None,
    )
    .await;
    for _ in 0..3 {
        pause.admission(true).await;
        pause.settled_with_silence(true).await;
    }
    for (outcome, watch) in ["user_interrupted", "completed", "uncertain"]
        .into_iter()
        .zip(watches)
    {
        let result: Value = serde_json::from_slice(&fs::read(cwd.join(outcome)).unwrap()).unwrap();
        assert_eq!(result["watch_id"], watch["watch_id"]);
    }
    fs::write(cwd.join("release-later"), []).unwrap();
    manual.settled().await;
    assert!(tasks(&pause)
        .await
        .iter()
        .all(|t| t.delivery_state == TaskDeliveryState::Consumed));
}
