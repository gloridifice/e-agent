use e_runtime::{
    agent::{
        AgentStatus, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent, TimelineFact,
    },
    local_ipc::Endpoint,
    prompt::{Frontend, Section},
    prompt_queue::PromptDelivery,
    shared_session::{Action, AttachTarget, BtwState, ClientMessage, Route, ServerMessage, Update},
    AgentEvent, ApprovalDecision, BackendId,
};
use std::{path::PathBuf, time::Duration};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

#[tokio::test]
#[ignore = "run through tests/support/omp-loopback.mjs with an isolated OMP CLI"]
async fn omp_parent() {
    timeout(Duration::from_secs(160), scenario()).await.unwrap()
}

async fn scenario() {
    let root = PathBuf::from(std::env::var_os("E_TEST_OMP_ROOT").unwrap());
    let cwd = root.join("project");
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let executable = root.join(if cfg!(windows) {
        "e-server.exe"
    } else {
        "e-server"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_e-server"), &executable).unwrap();
    let mut server = Command::new(executable)
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", root.join("config"))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut connection = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(c) = endpoint.connect().await {
            break c;
        }
        sleep(Duration::from_millis(30)).await;
    };
    let desktop = std::env::var_os("E_TEST_OMP_DESKTOP").is_some();
    let model = Some(ModelSelection {
        provider: "probe".into(),
        model: "localtest".into(),
        reasoning_effort: Some("off".into()),
    });
    connection
        .send(&ClientMessage::AttachWithPrompts {
            frontend: if desktop {
                Frontend::Desktop
            } else {
                Frontend::Tui
            },
            target: AttachTarget::NewOmp {
                cwd: Some(cwd.clone()),
                executable: None,
                route: model.clone(),
            },
            continuity: None,
        })
        .await
        .unwrap();
    let settings = connection
        .recv::<e_runtime::prompt::Settings>()
        .await
        .unwrap()
        .unwrap();
    let mut sections = Vec::new();
    if desktop {
        sections.push(Section {
            id: "desktop.image".into(),
            text: "Image guidance".into(),
        });
        if settings.chart {
            sections.push(Section {
                id: "desktop.chart".into(),
                text: "Chart guidance".into(),
            });
        }
    }
    connection.send(&sections).await.unwrap();
    let reply = connection.recv::<ServerMessage>().await.unwrap().unwrap();
    let ServerMessage::Attached {
        control,
        binding: None,
        backend: BackendId::Omp,
        ..
    } = reply
    else {
        panic!("{}", serde_json::to_string(&reply).unwrap())
    };
    let mut binding = None;
    let mut id = 0;
    for stage in [
        "hello", "deny", "allow", "side", "compact", "history", "stop", "after",
    ] {
        println!("stage {stage}");
        id += 1;
        let action = if stage == "compact" {
            Action::NativeControl {
                control: e_runtime::shared_session::NativeControl::Compact {
                    instructions: String::new(),
                },
            }
        } else if stage == "side" {
            Action::Btw {
                question: "omp-probe-side".into(),
            }
        } else {
            Action::Submit {
                text: format!("omp-probe-{stage}"),
                route: Route {
                    backend: BackendId::Omp,
                    model: model.clone(),
                },
                delivery: PromptDelivery::Asap,
            }
        };
        connection
            .send(&ClientMessage::Act {
                id,
                generation: control.generation,
                binding,
                action,
            })
            .await
            .unwrap();
        let mut answer = String::new();
        let mut streamed = String::new();
        let mut reviewed = false;
        let mut ended = false;
        loop {
            let msg = connection.recv::<ServerMessage>().await.unwrap().unwrap();
            match msg {
                ServerMessage::Reply {
                    error: Some(error), ..
                }
                | ServerMessage::Error { message: error }
                | ServerMessage::Update {
                    update: Update::Failure(error),
                    ..
                } => panic!("{error}"),
                ServerMessage::Reply {
                    id: reply,
                    error: None,
                    ..
                } if stage == "compact" && reply == id => break,
                ServerMessage::Update {
                    update: Update::Binding(value),
                    ..
                } => binding = value,
                ServerMessage::Update {
                    update: Update::Btw { exchange, .. },
                    ..
                } if exchange.state != BtwState::Pending => {
                    assert_eq!(exchange.state, BtwState::Answered("answer- side".into()));
                    break;
                }
                ServerMessage::Update {
                    update: Update::Agent(event),
                    ..
                } => match event {
                    AgentEvent::Interaction(InteractionEvent::Approval {
                        review: Some(review),
                        ..
                    }) => {
                        assert_eq!(Some(review.key.binding), binding);
                        assert!(matches!(stage, "allow" | "deny" | "history"));
                        reviewed = true;
                        id += 1;
                        connection
                            .send(&ClientMessage::Act {
                                id,
                                generation: control.generation,
                                binding,
                                action: Action::DecideApproval {
                                    key: review.key,
                                    decision: if stage == "deny" {
                                        ApprovalDecision::Deny
                                    } else {
                                        ApprovalDecision::Approve
                                    },
                                },
                            })
                            .await
                            .unwrap();
                    }
                    AgentEvent::Timeline(TimelineEvent::Append(record)) => match record.fact {
                        TimelineFact::AssistantMessage { text, .. } => {
                            answer.push_str(&text);
                        }
                        TimelineFact::AssistantChunk { text, .. } => {
                            streamed.push_str(&text);
                            if stage == "stop" && streamed == "waiting" {
                                id += 1;
                                connection
                                    .send(&ClientMessage::Act {
                                        id,
                                        generation: control.generation,
                                        binding,
                                        action: Action::Interrupt,
                                    })
                                    .await
                                    .unwrap();
                            }
                        }
                        TimelineFact::TurnEnd { reason, .. } => {
                            assert_eq!(
                                reason.as_deref(),
                                Some(if stage == "stop" {
                                    "cancelled"
                                } else {
                                    "end_turn"
                                })
                            );
                            ended = true;
                        }
                        _ => {}
                    },
                    AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)) if ended => break,
                    _ => {}
                },
                _ => {}
            }
        }
        if matches!(stage, "side" | "compact") {
            continue;
        }
        if stage != "stop" {
            assert_eq!(streamed, answer);
            assert!(answer.contains(&format!("answer-{stage}")), "{answer}");
        }
        if stage == "deny" {
            assert!(reviewed && !cwd.join("deny.txt").exists());
        }
        if stage == "allow" {
            assert!(reviewed);
            assert_eq!(
                std::fs::read_to_string(cwd.join("allow.txt")).unwrap(),
                "verified-allow"
            );
        }
    }
    drop(connection);
    server.kill().await.unwrap();
}
