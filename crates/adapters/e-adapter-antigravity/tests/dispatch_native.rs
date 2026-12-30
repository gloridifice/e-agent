use e_adapter_antigravity::AntigravityFactory;
use e_runtime::{
    agent::{InteractionEvent, TimelineEvent, TimelineFact},
    AgentEvent, AgentRequest, Binding, CommandEnvelope, LaunchRequest, OperationId, PromptInput,
    RuntimeCommand, RuntimeEventKind as Event,
};
use serde_json::{json, Value};
use std::{
    env,
    io::{self, BufRead, Write},
    time::Duration,
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("acp") {
        return peer();
    }
    tokio::time::timeout(Duration::from_secs(20), scenario())
        .await
        .unwrap();
}

async fn scenario() {
    let factory = AntigravityFactory::with_executable(env::current_exe().unwrap()).unwrap();
    let mut worker = factory
        .open_dispatch(LaunchRequest {
            binding: Binding {
                instance: 1,
                epoch: 1,
            },
            cwd: env::current_dir().unwrap(),
            continuation: None,
            initial_route: None,
            policy: Default::default(),
            execution: Default::default(),
            host_tools: vec![],
            host_mcp: None,
            system_guidance: vec![],
        })
        .unwrap();
    loop {
        match worker.recv().await.unwrap().kind {
            Event::Ready(_) => break,
            Event::Error(e) => panic!("{e}"),
            _ => (),
        }
    }
    for (number, input) in [(1, "daemon"), (2, "next"), (3, "unconfirmed")] {
        worker
            .command_sender()
            .try_send(CommandEnvelope {
                operation: OperationId(number),
                command: RuntimeCommand::Agent(AgentRequest::Input {
                    prompt: PromptInput::text(input),
                }),
            })
            .unwrap();
        let mut answer = false;
        'turn: loop {
            let event = worker.recv().await.unwrap().kind;
            assert!(!format!("{event:?}").contains("PRIVATE_PAYLOAD"));
            let Event::Operations(batch) = event else {
                panic!("unexpected event: {event:?}");
            };
            for p in &batch.facts {
                let Some(Event::Agent(event)) = p.fact.as_evidence() else {
                    continue;
                };
                match event {
                    AgentEvent::Interaction(InteractionEvent::Approval { .. }) => {
                        panic!("unowned review")
                    }
                    AgentEvent::Timeline(TimelineEvent::Append(record)) => match &record.fact {
                        TimelineFact::AssistantMessage { text, .. } => {
                            assert_eq!(text, input);
                            answer = true;
                        }
                        TimelineFact::ToolResult { .. } => {
                            panic!("daemon or unknown status became a foreground result")
                        }
                        _ => (),
                    },
                    AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed,
                        session_id,
                        ..
                    }) => {
                        assert_eq!(session_id, "owned");
                        assert_eq!(p.key.unwrap().operation, OperationId(number));
                        assert!(answer);
                        assert_eq!(*confirmed, number != 3);
                        break 'turn;
                    }
                    _ => (),
                }
            }
        }
    }
    worker.shutdown().await.unwrap();
}

fn peer() {
    let mut lines = io::stdin().lock().lines();
    let mut read = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
    let send = |mut frame: Value| {
        frame["jsonrpc"] = json!("2.0");
        println!("{frame}");
        io::stdout().flush().unwrap();
    };
    let update = |u: Value| {
        send(
            json!({"id":"trace", "method":"session/update", "params":{"sessionId":"owned", "update":u}}),
        )
    };
    let init = read();
    assert_eq!(init["method"], "initialize");
    println!("PRIVATE_PAYLOAD");
    send(json!({"id":init["id"], "result":{"protocolVersion":1}}));
    let new = read();
    assert_eq!(new["method"], "session/new");
    send(json!({"id":new["id"], "result":{"sessionId":"owned"}}));
    for expected in ["daemon", "next", "unconfirmed"] {
        let frame = read();
        assert_eq!(frame["method"], "session/prompt");
        assert_eq!(frame["params"]["sessionId"], "owned");
        assert_eq!(frame["params"]["prompt"][0]["text"], expected);
        match expected {
            "daemon" => {
                update(json!({"sessionUpdate":"future", "text":"PRIVATE_PAYLOAD"}));
                send(
                    json!({"id":"unsupported","method":"fs/read_text_file","params":{"sessionId":"owned"}}),
                );
                let denial = read();
                assert_eq!(denial["id"], "unsupported");
                assert_eq!(denial["error"]["code"], -32601);
                update(
                    json!({"sessionUpdate":"tool_call","toolCallId":"d","name":"run_command","kind":"execute","status":"in_progress","rawInput":{"IsDaemon":true,"CommandLine":"fixture"}}),
                );
            }
            "next" => {
                println!("not JSON");
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"d","status":"completed"}),
                );
            }
            _ => update(
                json!({"sessionUpdate":"tool_call","toolCallId":"u","name":"future","status":"future","rawInput":{"IsDaemon":true}}),
            ),
        }
        update(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":expected}}),
        );
        send(json!({"id":frame["id"], "result":{"stopReason":"end_turn"}}));
    }
    assert!(lines.next().is_none());
}
