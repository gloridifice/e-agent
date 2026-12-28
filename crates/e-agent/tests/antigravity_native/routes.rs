use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
};

use e_runtime::{
    agent::{InteractionEvent, ModelSelection},
    prompt_queue::{PromptDelivery, SubmissionPhase},
    shared_session::{Action, Route, ServerMessage, Update},
    AgentEvent, BackendId,
};
use serde_json::{json, Value};

use super::{reply, shared, update};

pub(super) const WORKSPACE: &str = "mixed-model-acp";
const SESSION: &str = "fixture-session";
const WITH_EFFORT: &str = "fixture-high";
const NEON: &str = "orchestrator-neon";
const CARBON: &str = "orchestrator-carbon";

pub(super) async fn mixed_models() {
    let root = tempfile::tempdir().unwrap();
    let (_, mut server, mut client) = shared::open_shared(root.path(), WORKSPACE).await;
    let ServerMessage::Attached { control, .. } = shared::next(&mut client).await else {
        panic!("missing controller attachment");
    };
    let mut binding = None;
    for (index, model) in [WITH_EFFORT, NEON, CARBON, WITH_EFFORT]
        .into_iter()
        .enumerate()
    {
        let action = Action::Submit {
            text: model.into(),
            route: Route {
                backend: BackendId::Antigravity,
                model: Some(ModelSelection {
                    provider: "antigravity".into(),
                    model: model.into(),
                    reasoning_effort: None,
                }),
            },
            delivery: PromptDelivery::Asap,
        };
        shared::act(
            &mut client,
            control.generation,
            index as u64 + 1,
            binding,
            action,
        )
        .await;
        loop {
            match shared::next(&mut client).await {
                ServerMessage::Reply { error, .. } => assert_eq!(error, None),
                ServerMessage::Update {
                    update: Update::Binding(current),
                    ..
                } => binding = current,
                ServerMessage::Update {
                    update: Update::Submissions(entries),
                    ..
                } => {
                    for entry in entries {
                        assert!(
                            !matches!(
                                entry.phase,
                                SubmissionPhase::Failed | SubmissionPhase::Uncertain
                            ),
                            "{model} submission failed: {:?}",
                            entry.display.and_then(|display| display.failure),
                        );
                    }
                }
                ServerMessage::Update {
                    update:
                        Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                            confirmed,
                            ..
                        })),
                    ..
                } => {
                    assert!(confirmed, "{model} did not settle");
                    break;
                }
                _ => (),
            }
        }
    }
    let wire = fs::read_to_string(root.path().join(WORKSPACE).join("wire")).unwrap();
    assert_eq!(
        wire.lines().collect::<Vec<_>>(),
        [
            "prompt fixture-high",
            "set orchestrator-neon",
            "prompt orchestrator-neon",
            "set orchestrator-carbon",
            "prompt orchestrator-carbon",
            "set fixture-high",
            "prompt fixture-high",
        ]
    );
    server.kill().await.unwrap();
}

pub(super) fn fixture() {
    let mut wire = OpenOptions::new()
        .create(true)
        .append(true)
        .open("wire")
        .unwrap();
    let mut current = WITH_EFFORT.to_owned();
    let config = |model: &str| {
        let base = if model == WITH_EFFORT {
            "fixture"
        } else {
            model
        };
        let choices = |ids: &[&str]| {
            ids.iter()
                .map(|id| json!({"value":id,"name":id}))
                .collect::<Vec<_>>()
        };
        let mut options = vec![
            json!({"id":"model","type":"select","currentValue":base,"options":choices(&["fixture", NEON, CARBON])}),
            json!({"id":"mode","type":"select","currentValue":"default","options":choices(&["default"])}),
        ];
        if model == WITH_EFFORT {
            options.push(json!({"id":"thought_level","type":"select","currentValue":"high","options":choices(&["high"])}));
        }
        options
    };
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let params = &msg["params"];
        match msg["method"].as_str().unwrap() {
            "initialize" => reply(
                id,
                json!({"protocolVersion":1,"agentCapabilities":{"_meta":{"antigravity":{"systemPrompt":{"append":true}}}}}),
            ),
            "session/new" => {
                let models =
                    [WITH_EFFORT, NEON, CARBON].map(|model| json!({"modelId":model,"name":model}));
                reply(
                    id,
                    json!({"sessionId":SESSION,"models":{"currentModelId":current,"availableModels":models},"configOptions":config(&current)}),
                );
            }
            "session/set_model" => {
                assert_eq!(params["sessionId"], SESSION);
                current = params["modelId"].as_str().unwrap().to_owned();
                writeln!(wire, "set {current}").unwrap();
                let notification = json!({"sessionUpdate":"config_option_update","configOptions":config(&current)});
                if current == CARBON {
                    reply(id, json!({}));
                    update(notification);
                } else {
                    update(notification);
                    reply(id, json!({}));
                }
            }
            "session/prompt" => {
                assert_eq!(params["sessionId"], SESSION);
                assert_eq!(params["prompt"][0]["text"], current);
                writeln!(wire, "prompt {current}").unwrap();
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}),
                );
                reply(id, json!({"stopReason":"end_turn"}));
            }
            other => panic!("unexpected ACP method {other}"),
        }
    }
}
