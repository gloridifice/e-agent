use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
    time::Duration,
};

use e_runtime::{
    agent::{InteractionEvent, TimelineEvent},
    shared_session::{Action, ClientMessage, HistoryFact, ServerMessage, Update},
    AgentEvent,
};
use e_server::storage::{ConversationId, Store};
use serde_json::{json, Value};

use super::shared::{act, join, next, open_shared, start_service, submission};

pub(super) const WORKSPACE: &str = "parent-continuation-acp";
const OLD: &str = "fixture-original-native";
const FRESH: &str = "fixture-replacement-native";
const FIRST: &str = "ANTIGRAVITY_FIRST_INPUT";
const ANSWER: &str = "ANTIGRAVITY_FIRST_ANSWER";
const SECOND: &str = "ANTIGRAVITY_SECOND_INPUT";
const INITIAL_WIRE: &str = "initialize\nsession/new\nsession/prompt\n";

pub(super) async fn check() {
    for case in [
        "present",
        "missing",
        "unsettled",
        "changed",
        "busy",
        "refused",
        "permission",
    ] {
        tokio::time::timeout(Duration::from_secs(35), run(case))
            .await
            .unwrap_or_else(|_| panic!("Antigravity parent continuation timed out: {case}"));
    }
}

async fn run(case: &str) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join(WORKSPACE);
    let wire = cwd.join("wire");
    let (endpoint, mut server, mut client) = open_shared(temp.path(), WORKSPACE).await;
    let ServerMessage::Attached {
        conversation,
        control,
        binding: None,
        ..
    } = next(&mut client).await
    else {
        panic!("new parent attached a native worker before input");
    };
    assert!(!wire.exists());
    act(&mut client, control.generation, 1, None, submission(FIRST)).await;
    loop {
        if matches!(next(&mut client).await, ServerMessage::Update {
            update: Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                confirmed: true, session_id, ..
            })), ..
        } if session_id == OLD)
        {
            break;
        }
    }
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    assert!(server.wait().await.unwrap().success());
    assert_eq!(fs::read_to_string(&wire).unwrap(), INITIAL_WIRE);

    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store
        .acquire(ConversationId::parse(&conversation).unwrap())
        .await
        .unwrap();
    let mut bindings = lease.bindings().await.unwrap();
    let prior = bindings.pop().unwrap();
    let native = prior
        .native
        .expect("ordinary parent advertised its identity before Ready");
    assert_eq!(native.source_id, OLD);
    assert!(lease
        .native_context_seal(prior.id.clone())
        .await
        .unwrap()
        .is_some());
    drop(lease);
    drop(store);

    fs::write(cwd.join("restore-case"), case).unwrap();
    let (_, mut server, unused) = start_service(temp.path()).await;
    drop(unused);
    let mut client = join(&endpoint, &conversation, None).await;
    let ServerMessage::Attached {
        binding: None,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!("browsing saved history started a worker");
    };
    assert!(
        matches!(next(&mut client).await, ServerMessage::History { entries, .. }
        if entries.iter().filter(|entry| matches!(&entry.fact, HistoryFact::Assistant { text, .. } if text == ANSWER)).count() == 1)
    );
    assert_eq!(fs::read_to_string(&wire).unwrap(), INITIAL_WIRE);
    act(&mut client, control.generation, 2, None, submission(SECOND)).await;
    loop {
        let message: ServerMessage = client.recv().await.unwrap().unwrap();
        match message {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        session_id,
                        ..
                    })),
                ..
            } => {
                assert!(matches!(
                    (case, session_id.as_str()),
                    ("missing", FRESH) | ("present", OLD)
                ));
                break;
            }
            ServerMessage::Update {
                update: Update::Submissions(items),
                ..
            } => {
                if let Some((submission, failure)) = items
                    .iter()
                    .find_map(|sub| Some((sub.id, sub.display.as_ref()?.failure.as_deref()?)))
                {
                    assert!(
                        !matches!(case, "present" | "missing"),
                        "unexpected startup failure: {failure}"
                    );
                    assert!(
                        failure.contains(match case {
                            "changed" | "busy" => "replay does not confirm",
                            "unsettled" => "unowned traffic",
                            "refused" => "rejected session/load",
                            "permission" => "permission request",
                            _ => unreachable!(),
                        }),
                        "{failure}"
                    );
                    act(
                        &mut client,
                        control.generation,
                        3,
                        None,
                        Action::CancelQueuedPrompt { submission },
                    )
                    .await;
                    loop {
                        if let ServerMessage::Reply { id: 3, error } =
                            client.recv().await.unwrap().unwrap()
                        {
                            assert!(error.is_none(), "{error:?}");
                            break;
                        }
                    }
                    break;
                }
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot { .. })),
                ..
            } => {
                panic!("native replay was projected to the service");
            }
            ServerMessage::Error { message }
            | ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => {
                panic!("{message}");
            }
            _ => {}
        }
    }
    let expected = match case {
        "present" => "session/load\nsession/list\nsession/prompt\n",
        "changed" | "permission" => "session/load\nsession/list\n",
        "refused" => "session/load\n",
        "missing" => INITIAL_WIRE,
        _ => "",
    };
    assert_eq!(
        fs::read_to_string(&wire).unwrap(),
        format!("{INITIAL_WIRE}initialize\nsession/list\n{expected}"),
        "only a confirmed stale candidate may prepare one fresh prompt",
    );
    client.send(&ClientMessage::Detach).await.unwrap();
    drop(client);
    assert!(server.wait().await.unwrap().success());
}

pub(super) fn peer(cwd: &str) {
    let mut wire = OpenOptions::new()
        .create(true)
        .append(true)
        .open("wire")
        .unwrap();
    let case = fs::read_to_string("restore-case").ok();
    let mut active = None;
    let mut lines = io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &message["id"];
        let method = message["method"].as_str().unwrap();
        let params = &message["params"];
        writeln!(wire, "{method}").unwrap();
        let result = match method {
            "initialize" => json!({"protocolVersion":1,"agentCapabilities":{
                "loadSession":true,"sessionCapabilities":{"list":{},"resume":{}},
                "_meta":{"antigravity":{"systemPrompt":{"append":true}}}
            }}),
            "session/new" => {
                let session = if case.is_some() { FRESH } else { OLD };
                active = Some(session);
                json!({"sessionId":session,"cwd":cwd})
            }
            "session/list" => {
                assert!(active.is_none() || active == Some(OLD));
                assert_eq!(
                    fs::canonicalize(params["cwd"].as_str().unwrap()).unwrap(),
                    fs::canonicalize(cwd).unwrap()
                );
                match case.as_deref().unwrap() {
                    "missing" => json!({"sessions":[]}),
                    "present" | "changed" | "refused" | "permission" => {
                        json!({"sessions":[{"sessionId":OLD,"cwd":cwd}]})
                    }
                    "busy" => json!({"sessions":[{"sessionId":OLD,"cwd":cwd,"status":"running"}]}),
                    "unsettled" => {
                        super::notify(
                            "session/update",
                            json!({"sessionId":OLD,"update":{
                                "sessionUpdate":"tool_call","toolCallId":"pending","status":"in_progress"
                            }}),
                        );
                        json!({"sessions":[]})
                    }
                    _ => unreachable!(),
                }
            }
            "session/load" => {
                assert_eq!(params["sessionId"], OLD);
                if case.as_deref() == Some("refused") {
                    super::emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32001,"message":"busy"}}),
                    );
                    continue;
                }
                if case.as_deref() == Some("permission") {
                    super::emit(
                        json!({"jsonrpc":"2.0","id":"old-review","method":"session/request_permission",
                        "params":{"sessionId":OLD,"toolCall":{"toolCallId":"old-tool"}}}),
                    );
                    let reply: Value =
                        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                    assert_eq!(reply["id"], "old-review");
                    assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
                }
                active = Some(OLD);
                let answer = if case.as_deref() == Some("changed") {
                    "other answer"
                } else {
                    ANSWER
                };
                for (kind, text) in [
                    ("user_message_chunk", FIRST),
                    ("agent_message_chunk", answer),
                ] {
                    super::notify(
                        "session/update",
                        json!({"sessionId":OLD,"update":{
                            "sessionUpdate":kind,"content":{"type":"text","text":text}
                        }}),
                    );
                }
                json!({"sessionId":OLD,"cwd":cwd})
            }
            "session/prompt" => {
                let session = active.expect("prompt without an attachment");
                assert_eq!(params["sessionId"], session);
                let text = params["prompt"][0]["text"].as_str().unwrap();
                if session == OLD {
                    assert_eq!(params["prompt"].as_array().unwrap().len(), 1);
                    assert_eq!(text, if case.is_none() { FIRST } else { SECOND });
                } else {
                    assert_eq!(case.as_deref(), Some("missing"));
                    for marker in ["<historical-reference>", FIRST, ANSWER, SECOND] {
                        assert_eq!(
                            text.matches(marker).count(),
                            1,
                            "missing or repeated {marker}"
                        );
                    }
                }
                let text = if session == OLD {
                    ANSWER
                } else {
                    "fixture replacement answer"
                };
                super::notify(
                    "session/update",
                    json!({"sessionId":session,"update":{
                        "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}
                    }}),
                );
                json!({"stopReason":"end_turn"})
            }
            _ => panic!("unexpected native request: {method}"),
        };
        super::reply(id, result);
    }
}
