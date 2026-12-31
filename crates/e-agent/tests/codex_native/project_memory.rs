use super::*;
use e_runtime::{
    local_catalog::{Reply, Request},
    project_memory::Preference,
};
use std::path::Path;

const FACT: &str = "Use pnpm 10%";

async fn preference(endpoint: &Endpoint, request: Preference) -> bool {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::LocalCatalog {
            request: Request::ProjectMemoryPreference(request),
        })
        .await
        .unwrap();
    let Reply::ProjectMemoryPreference(result) = client.recv().await.unwrap().unwrap() else {
        panic!("unexpected preference reply")
    };
    result.unwrap()
}

async fn attach(endpoint: &Endpoint, target: AttachTarget) -> (Connection, Control) {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach { target })
        .await
        .unwrap();
    let ServerMessage::Attached { control, .. } = shared_message(&mut client).await else {
        panic!("could not attach")
    };
    (client, control)
}

async fn idle(client: &mut Connection) {
    loop {
        if matches!(
            shared_message(client).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    }
                )),
                ..
            }
        ) {
            break;
        }
    }
}

async fn marker(path: &Path) {
    while !path.exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn git(cwd: &Path, args: &[&str]) {
    assert!(std::process::Command::new("git")
        .current_dir(cwd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", cwd.join(".not-a-git-config"))
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid"
        ])
        .args(args)
        .status()
        .unwrap()
        .success());
}

pub(super) async fn run() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("main");
    let linked = root.path().join("linked");
    fs::create_dir(&cwd).unwrap();
    git(&cwd, &["init", "-q"]);
    git(&cwd, &["commit", "-q", "--allow-empty", "-m", "fixture"]);
    git(
        &cwd,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
        ],
    );
    for dir in [&cwd, &linked] {
        fs::write(dir.join("memory-fixture"), []).unwrap();
    }
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let (mut server, _) = start_shared_server(&endpoint, &root.path().join("service.log")).await;
    assert!(!preference(&endpoint, Preference::Read).await);
    assert!(preference(&endpoint, Preference::Save { enabled: true }).await);
    let store = Store::open(Some(endpoint.state_dir().into()))
        .await
        .unwrap();
    let (mut codex, control) = attach(
        &endpoint,
        AttachTarget::NewCodex {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        },
    )
    .await;
    shared_children::request(
        &mut codex,
        control,
        None,
        1,
        submit("remember pnpm", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    let binding = shared_routes::binding(&mut codex).await;
    marker(&cwd.join("memory-admitted")).await;
    let old_bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    let tools = |bridge| {
        shared_children::mcp(bridge, 3, "tools/list", json!({}))
            .unwrap()
            .1
    };
    let has_memory = |list: Value| {
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "e_memory")
    };
    assert!(has_memory(tools(&old_bridge)));
    let call = |id, name, args| shared_children::tool(&old_bridge, id, name, args);
    assert!(
        !call(
            30,
            "e_memory",
            json!({"operation":"remember","text":"unauthorized","workspace":".."})
        )
        .0
    );
    let saved = call(4, "e_memory", json!({"operation":"remember","text":FACT}));
    assert!(saved.0, "{saved:?}");
    let fact_id = saved.1["facts"][0]["id"].clone();
    assert!(fact_id.is_string());
    assert!(store
        .bot_request(e_runtime::bot::Request::List)
        .await
        .unwrap()
        .profiles
        .is_empty());
    assert!(!preference(&endpoint, Preference::Save { enabled: false }).await);
    assert!(
        !call(
            5,
            "e_memory",
            json!({"operation":"forget","fact_id":fact_id})
        )
        .0
    );
    assert!(!call(6, "e_tool_help", json!({"name":"e_memory"})).0);
    let (ok, batch) = call(
        7,
        "e_tool_help",
        json!({"tools":[{"name":"e_memory","operation":"recall"},{"name":"e_history_search"}]}),
    );
    let rows = &batch["results"];
    assert!(ok && rows[0]["error"].is_string() && rows[0].get("help").is_none());
    assert_eq!(rows[1]["help"]["name"], "e_history_search");
    fs::write(cwd.join("memory-release"), []).unwrap();
    idle(&mut codex).await;
    shared_children::request(
        &mut codex,
        control,
        Some(binding),
        2,
        submit("disabled ordinary turn", PromptDelivery::AfterTurn),
        None,
    )
    .await;
    marker(&cwd.join("memory-disabled")).await;
    let new_bridge: Value =
        serde_json::from_slice(&fs::read(cwd.join("managed-endpoint.json")).unwrap()).unwrap();
    assert!(!has_memory(tools(&new_bridge)));
    idle(&mut codex).await;
    assert!(preference(&endpoint, Preference::Save { enabled: true }).await);
    let (mut pi, control) = attach(
        &endpoint,
        AttachTarget::NewPi {
            cwd: Some(linked.clone()),
            executable: None,
            route: None,
            project_approval: None,
        },
    )
    .await;
    shared_children::request(
        &mut pi,
        control,
        None,
        1,
        Action::Submit {
            text: "read project memory".into(),
            route: Route {
                backend: BackendId::Pi,
                model: None,
            },
            delivery: PromptDelivery::AfterTurn,
        },
        None,
    )
    .await;
    let _ = shared_routes::binding(&mut pi).await;
    loop {
        if matches!(
            shared_message(&mut pi).await,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(
                    InteractionEvent::PromptAdmission { .. }
                )),
                ..
            }
        ) {
            break;
        }
    }
    fs::write(linked.join("memory-pi-admitted"), []).unwrap();
    marker(&linked.join("memory-pi-read")).await;
    idle(&mut pi).await;
    server.kill().await.unwrap();
    println!("Project memory shared from Codex MCP to Pi across worktrees; disable denied old calls and removed the next inventory");
}

pub(super) fn codex_start(id: &Value, params: &Value, thread: &str) {
    let text = params["input"][0]["text"].as_str().unwrap();
    let first = text.starts_with("remember pnpm");
    assert!(
        !text.contains("<e_project_memory>"),
        "unexpected injection: {text}"
    );
    if !first {
        assert!(text.starts_with("disabled ordinary turn"));
    }
    reply(id, json!({"turn":turn("inProgress")}));
    notify("turn/started", scoped(thread, "inProgress"));
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":"turn","item":{"id":"user","type":"userMessage","content":params["input"]}}),
    );
    if first {
        fs::write("memory-admitted", []).unwrap();
        wait_for_gate("memory-release");
    } else {
        fs::write("memory-disabled", []).unwrap();
    }
    notify(
        "item/completed",
        json!({"threadId":thread,"turnId":"turn","item":{"id":"answer","type":"agentMessage","text":"memory fixture settled"}}),
    );
    notify("turn/completed", scoped(thread, "completed"));
}

pub(super) fn pi_prompt(session: &Path, text: &str) {
    let (_, data) = text
        .split_once("<e_project_memory>")
        .expect("missing memory reference");
    let (data, remaining) = data.split_once("</e_project_memory>").unwrap();
    let fields: Value = serde_json::from_str(data).unwrap();
    assert_eq!(fields["facts"][0]["text"], FACT);
    assert!(remaining.contains("read project memory"));
    let tools: Value =
        serde_json::from_str(&std::env::var("EAGENT_APP_BRIDGE_TOOLS").unwrap()).unwrap();
    assert!(tools
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "e_memory"));
    assert!(!tools
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "e_bot"));
    emit(json!({"type":"agent_start"}));
    emit(
        json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":text}]}}),
    );
    emit(json!({"type":"turn_start"}));
    wait_for_gate("memory-pi-admitted");
    let recalled = shared_children::pi_request(
        session,
        json!({"action":"memory","call_id":"memory-recall","request":{"operation":"recall","query":"%"}}),
    );
    assert_eq!(recalled["facts"], fields["facts"]);
    fs::write("memory-pi-read", []).unwrap();
    let answer = json!({"role":"assistant","content":[{"type":"text","text":"memory fixture settled"}],"stopReason":"stop"});
    emit(json!({"type":"message_end","message":answer}));
    emit(json!({"type":"turn_end","message":answer}));
    emit(json!({"type":"agent_settled"}));
}
