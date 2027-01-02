use std::{
    fs,
    io::{self, BufRead, Read, Write},
    net::TcpStream,
    path::Path,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use e_runtime::{
    agent::{InteractionEvent, SessionEvent, TimelineEvent, TimelineFact},
    local_ipc::{Connection, Endpoint},
    shared_session::{
        cancellable_submission, Action, AttachMode, AttachTarget, ClientMessage, Cursor,
        FrontendPresence, HistoryFact, PresenceSnapshot, ServerMessage, Update,
    },
    AgentEvent, BackendId, Binding, QuestionAnswer,
};
use e_server::storage::{ConversationId, RecordContent, Store, TaskChildState, TaskDeliveryState};
use serde_json::{json, Value};

fn submit(text: &str, delivery: e_runtime::prompt_queue::PromptDelivery) -> Action {
    Action::Submit {
        text: text.into(),
        route: e_runtime::shared_session::Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery,
    }
}

use e_runtime::prompt_queue::{PromptDelivery, SubmissionPhase};

#[path = "pi_shared/btw.rs"]
mod btw;
#[path = "pi_shared/callbacks.rs"]
mod callbacks;
#[path = "pi_shared/checkpoints.rs"]
mod checkpoints;
#[path = "pi_shared/controls.rs"]
mod controls;
#[path = "pi_shared/convergence.rs"]
mod convergence;
#[path = "pi_shared/parity.rs"]
mod parity;
#[path = "support/parity_codex.rs"]
mod parity_codex;
#[path = "support/service.rs"]
mod service;

const CHILD_BRIEF: &str = "Return the shared Pi fixture's child answer";
const CHILD_ANSWER: &str = "Deterministic Codex child answer";

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<_> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--mode") => native_fixture(&args),
        Some("app-server") if Path::new("parity-codex").is_file() => parity_codex::run(),
        Some("app-server") if Path::new("checkpoint-fixture").is_file() => {
            checkpoints::native_codex()
        }
        Some("app-server") => codex_fixture(),
        Some("acp") if Path::new("checkpoint-fixture").exists() => checkpoints::native_acy(),
        Some("acp" | "--profile") => parity::acp(),
        Some("parity") => parity::check().await,
        _ if args
            .iter()
            .any(|arg| matches!(arg.as_str(), "--version" | "--input-format")) =>
        {
            parity::claude(&args[1..])
        }
        Some("idle-command") => callbacks::idle_command().await,
        Some("callback-batches") => callbacks::check().await,
        Some("checkpoints") => checkpoints::check().await,
        Some("compact-return") => checkpoints::compact_return().await,
        Some("resume") => checkpoints::resume().await,
        Some("steering") => check_steering().await,
        Some("queue") => queue_after_turn().await,
        Some("controls") => controls::check().await,
        Some("convergence") => convergence::check().await,
        Some("receipts") => check_receipts().await,
        Some("callback-delegation") => {
            tokio::time::timeout(Duration::from_secs(45), sharing(ReceiptOrder::Early, None))
                .await
                .expect("Pi callback delegation timed out")
        }
        Some("btw") => btw::check().await,
        Some("read-only") => read_only().await,
        Some("interrupt") => check_interrupt().await,
        None => {
            read_only().await;
            btw::check().await;
            check_receipts().await;
            callbacks::check().await;
            check_interrupt().await;
            queue_after_turn().await;
            check_steering().await;
            controls::check().await;
            convergence::check().await;
            checkpoints::check().await;
            checkpoints::compact_return().await;
            checkpoints::resume().await;
            println!("Pi native worker, shared handoff, managed delegation, and queues passed");
        }
        _ => panic!("unexpected fixture arguments: {args:?}"),
    }
}

async fn read_only() {
    use e_runtime::{
        operation::{Fact, Refusal, Revoker, Scope},
        shared_session::NativeControl,
        AgentRequest, CommandEnvelope, ExecutionBoundary, OperationId, PromptInput, RuntimeCommand,
        RuntimeEventKind,
    };
    use e_server::composition::pi::{process::PiLaunchOptions, session_worker::PiFactory};
    let root = tempfile::tempdir().unwrap();
    let mut options = PiLaunchOptions::for_cwd(root.path());
    options.execution = ExecutionBoundary::ReadOnly;
    options.executable = std::env::current_exe().unwrap().to_str().unwrap().into();
    let binding = Binding {
        instance: 1,
        epoch: 1,
    };
    let mut worker = PiFactory::open_dispatch(binding, options).unwrap();
    let send = worker.command_sender();
    tokio::time::timeout(Duration::from_secs(12), async {
        let mut answered = false;
        let mut sequence = 0;
        let mut refused = 0;
        let (_guard, auth) = Revoker::issue(binding, OperationId(1), Scope::Control);
        let mut auth = Some(auth);
        loop {
            match worker.recv().await.unwrap().kind {
                RuntimeEventKind::Ready(caps) => {
                    assert_eq!(caps.execution, ExecutionBoundary::ReadOnly);
                    send.try_submit(CommandEnvelope { operation: OperationId(1), command: RuntimeCommand::NativeControl(NativeControl::Compact { instructions:String::new() }) }, Default::default(), auth.take(), None).unwrap();
                }
                RuntimeEventKind::Error(error) => panic!("{error}"),
                RuntimeEventKind::Operations(batch) => for item in batch.checked(binding, &mut sequence).unwrap() {
                    let op = item.key.map(|k| k.operation.0);
                    match &item.fact {
                        Fact::Refused(Refusal::Failed(error)) if op == Some(1) => {
                            assert!(error.to_string().contains("Read-only Pi"), "{error}");
                            refused += 1;
                            send.try_send(CommandEnvelope { operation: OperationId(2), command: RuntimeCommand::Agent(AgentRequest::Input { prompt: PromptInput::text("inspect") }) }).unwrap();
                        }
                        Fact::Refused(error) => panic!("{error:?}"),
                        Fact::ControlAccepted => panic!("restricted control accepted"),
                        _ if op == Some(2) => match item.fact.as_evidence() {
                            Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text == "inspected") => answered = true,
                            Some(RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {confirmed:true,..}))) => { assert!(answered); assert_eq!(refused,1); return; }
                            _ => ()
                        },
                        _ => ()
                    }
                },
                _ => {}
            }
        }
    }).await.unwrap();
    worker.shutdown().await.unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiptOrder {
    Early,
    Late,
    Missing,
}

async fn check_receipts() {
    use ReceiptOrder::*;
    for (order, limit) in [
        (Early, None),
        (Late, Some("read_only")),
        (Late, Some("workspace_write")),
        (Missing, None),
    ] {
        tokio::time::timeout(Duration::from_secs(45), sharing(order, limit))
            .await
            .unwrap_or_else(|_| panic!("shared Pi {order:?} receipt timed out (limit: {limit:?})"));
    }
    println!(
        "Pi receipts: early acknowledgement, both arrival orders, and missing receipt retirement"
    );
}

async fn next(client: &mut Connection) -> ServerMessage {
    let message: ServerMessage = client.recv().await.unwrap().expect("session disconnected");
    match &message {
        ServerMessage::Error { message }
        | ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } => panic!("{message}"),
        _ => message,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Race {
    Defer,
    Settle,
    StopBefore,
    StopAfter,
    Disconnect,
    Lost,
}

async fn check_steering() {
    for race in [
        Race::Defer,
        Race::Settle,
        Race::StopBefore,
        Race::StopAfter,
        Race::Disconnect,
        Race::Lost,
    ] {
        tokio::time::timeout(Duration::from_secs(12), steering(race))
            .await
            .expect("shared Pi did not steer and settle within the fixture run");
    }
}

async fn withdrawal_review(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Binding,
    submission: u64,
    count: usize,
) -> Action {
    client
        .send(&ClientMessage::Act {
            generation,
            id,
            binding: Some(binding),
            action: Action::WithdrawAsap {
                submission,
                confirmation: None,
            },
        })
        .await
        .unwrap();
    loop {
        match next(client).await {
            ServerMessage::WithdrawalRequired { id: got, review } => {
                assert_eq!(
                    (got, review.submission, review.count),
                    (id, submission, count)
                );
                return Action::WithdrawAsap {
                    submission,
                    confirmation: Some(review.token),
                };
            }
            ServerMessage::Reply { error, .. } => panic!("expected confirmation, got {error:?}"),
            _ => {}
        }
    }
}

async fn steering(race: Race) {
    let defer = race == Race::Defer;
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("steering-fixture"), []).unwrap();
    if defer {
        fs::write(cwd.join("defer-before-cancel"), []).unwrap();
    }
    if matches!(race, Race::StopBefore | Race::StopAfter) {
        fs::write(cwd.join("hold-withdrawal"), []).unwrap();
    }
    if matches!(race, Race::Disconnect | Race::Lost) {
        fs::write(cwd.join("gate-withdrawal"), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("HERDR_ENV", "1")
        .env("HERDR_PANE_ID", "not-the-workers-pane")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut client = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewPi {
                cwd: Some(cwd.clone()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
                project_approval: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        conversation,
        ..
    } = next(&mut client).await
    else {
        panic!("missing attachment")
    };
    client
        .send(&ClientMessage::Act {
            generation: control.generation,
            id: 1,
            binding: None,
            action: submit("hold run", PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let binding = loop {
        if let ServerMessage::Update {
            update: Update::Binding(Some(binding)),
            ..
        } = next(&mut client).await
        {
            break binding;
        }
    };
    let echo = |message, wanted: &str| {
        matches!(message, ServerMessage::Update { update: Update::SubmissionEcho { record, .. }, .. }
        if matches!(&record.fact, TimelineFact::UserMessage { text, .. } if text == wanted))
    };
    while !echo(next(&mut client).await, "hold run") {}
    for (id, text, delivery) in [
        (2, "keep after turn", PromptDelivery::AfterTurn),
        (3, "withdraw while running", PromptDelivery::Asap),
    ] {
        assert_eq!(
            act(
                &mut client,
                control.generation,
                id,
                binding,
                submit(text, delivery)
            )
            .await,
            None
        );
    }
    let (steer, after_turn) = loop {
        if let ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } = next(&mut client).await
        {
            let [asap, after_turn] = entries.as_slice() else {
                continue;
            };
            if asap.text == "withdraw while running" && asap.phase != SubmissionPhase::Queued {
                assert!(
                    asap.display.is_none(),
                    "unconsumed steering left the queue strip"
                );
                assert_eq!(asap.delivery, PromptDelivery::Asap);
                assert_eq!(cancellable_submission(&entries), Some(asap.id));
                assert_eq!(after_turn.text, "keep after turn");
                break (asap.id, after_turn.id);
            }
        }
    };
    if matches!(race, Race::StopBefore | Race::StopAfter) {
        let pending = race == Race::StopAfter;
        let review = withdrawal_review(&mut client, control.generation, 4, binding, steer, 1).await;
        let stale_review = if pending {
            assert_eq!(
                act(&mut client, control.generation, 5, binding, review).await,
                None
            );
            None
        } else {
            Some(review)
        };
        let mut successor = endpoint.connect().await.unwrap();
        successor
            .send(&ClientMessage::Attach {
                target: AttachTarget::Existing {
                    conversation,
                    cursor: Some(unretained_cursor()),
                },
            })
            .await
            .unwrap();
        let ServerMessage::Attached {
            control: observer, ..
        } = next(&mut successor).await
        else {
            panic!("missing observer")
        };
        assert!(!observer.controller);
        successor
            .send(&ClientMessage::TakeControl {
                generation: observer.generation,
                id: 1,
            })
            .await
            .unwrap();
        let mut control = observer;
        loop {
            match next(&mut successor).await {
                ServerMessage::Update {
                    update: Update::Control(current),
                    ..
                } => control = current,
                ServerMessage::Reply { id: 1, error } => {
                    assert_eq!(error, None);
                    break;
                }
                ServerMessage::WithdrawalRequired { .. } => {
                    panic!("review transferred to replacement controller")
                }
                _ => (),
            }
        }
        assert!(control.controller);
        drop(client);
        let mut client = successor;
        if let Some(review) = stale_review {
            let stale = act(&mut client, control.generation, 2, binding, review).await;
            assert!(stale.unwrap().contains("queue changed"));
            assert_eq!(
                act(
                    &mut client,
                    control.generation,
                    4,
                    binding,
                    submit("newer AT", PromptDelivery::AfterTurn)
                )
                .await,
                None
            );
            client
                .send(&ClientMessage::Act {
                    generation: control.generation,
                    id: 5,
                    binding: Some(binding),
                    action: Action::WithdrawAfterTurn {
                        submission: after_turn,
                    },
                })
                .await
                .unwrap();
            let mut exact = false;
            loop {
                match next(&mut client).await {
                    ServerMessage::Update {
                        update: Update::Submissions(entries),
                        ..
                    } => {
                        exact = matches!(entries.as_slice(), [first, last] if first.id == steer && last.text == "newer AT");
                    }
                    ServerMessage::Reply { id: 5, error } => {
                        assert_eq!(error, None);
                        break;
                    }
                    _ => {}
                }
            }
            assert!(exact, "targeted withdrawal must preserve both neighbors");
        }
        client
            .send(&ClientMessage::Act {
                generation: control.generation,
                id: 6,
                binding: Some(binding),
                action: Action::StopMain,
            })
            .await
            .unwrap();
        let mut cleared = false;
        let mut accepted = false;
        loop {
            match next(&mut client).await {
                ServerMessage::Update {
                    update: Update::Submissions(entries),
                    ..
                } => {
                    if cleared {
                        assert!(entries.is_empty(), "discarded input returned");
                    }
                    cleared |= entries.is_empty();
                }
                ServerMessage::Reply { id: 6, error } => {
                    assert_eq!(error, None);
                    accepted = true;
                }
                ServerMessage::Update {
                    update: Update::SubmissionEcho { .. },
                    ..
                } => panic!("interruption fabricated consumption"),
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                    ..
                } if matches!(record.fact, TimelineFact::RunFinished) => break,
                _ => {}
            }
        }
        assert!(accepted && cleared);
        assert_eq!(
            act(
                &mut client,
                control.generation,
                7,
                binding,
                submit("next run", PromptDelivery::AfterTurn)
            )
            .await,
            None
        );
        loop {
            let msg = next(&mut client).await;
            assert!(
                !matches!(
                    msg,
                    ServerMessage::Update {
                        update: Update::Binding(_),
                        ..
                    }
                ),
                "stopping discarded steering retired the binding"
            );
            if echo(msg, "next run") {
                break;
            }
        }
        let wire = fs::read_to_string(cwd.join("native-wire")).unwrap();
        let calls = wire
            .strip_prefix("start\nhold run\nsteer withdraw while running\n")
            .unwrap();
        assert!(
            calls == "abort\nnext run\n"
                || (pending && calls == "withdraw exact steer\nabort\nnext run\n"),
            "unexpected stop writes: {calls}"
        );
        return;
    }
    if matches!(race, Race::Disconnect | Race::Lost) {
        let review = withdrawal_review(&mut client, control.generation, 4, binding, steer, 1).await;
        assert_eq!(
            act(&mut client, control.generation, 5, binding, review).await,
            None
        );
        while !cwd.join("cancel-written").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            act(
                &mut client,
                control.generation,
                6,
                binding,
                submit("new sibling", PromptDelivery::Asap)
            )
            .await,
            None
        );
        let wire = || fs::read_to_string(cwd.join("native-wire")).unwrap();
        let before = "start\nhold run\nsteer withdraw while running\nwithdraw exact steer\n";
        assert_eq!(wire(), before);
        if race == Race::Disconnect {
            drop(client);
            let mut watch = endpoint.connect().await.unwrap();
            watch
                .send(&ClientMessage::WatchPresence {
                    conversations: vec![conversation.clone()],
                })
                .await
                .unwrap();
            while watch
                .recv::<PresenceSnapshot>()
                .await
                .unwrap()
                .unwrap()
                .rows
                != [(conversation.clone(), FrontendPresence::Unattached)]
            {}
            fs::write(cwd.join("release-cancel"), []).unwrap();
            while !wire().ends_with("keep after turn\n") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(
                wire(),
                format!("{before}steer new sibling\nkeep after turn\n")
            );
        } else {
            fs::write(cwd.join("lose-cancel"), []).unwrap();
            fs::write(cwd.join("release-cancel"), []).unwrap();
            let mut held = false;
            loop {
                match client.recv::<ServerMessage>().await.unwrap().unwrap() {
                    ServerMessage::Update {
                        update: Update::Submissions(rows),
                        ..
                    } => {
                        held |= matches!(&rows[..], [head,sibling,tail] if head.id == steer && head.phase == SubmissionPhase::Uncertain && sibling.text == "new sibling" && tail.id == after_turn);
                    }
                    ServerMessage::Update {
                        update: Update::Binding(None),
                        ..
                    } => break,
                    ServerMessage::Reply { .. } | ServerMessage::WithdrawalRequired { .. } => {
                        panic!("duplicate withdrawal reply")
                    }
                    msg => assert!(!echo(msg, "withdraw while running")),
                }
            }
            assert!(held);
            assert_eq!(wire(), before);
        }
        return;
    }
    let _cancelled = withdrawal_review(&mut client, control.generation, 4, binding, steer, 1).await;
    client
        .send(&ClientMessage::Act {
            generation: control.generation,
            id: 5,
            binding: Some(binding),
            action: submit("later steer", PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let mut accepted = false;
    let mut sibling = None;
    while !accepted || sibling.is_none() {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Submissions(rows),
                ..
            } => {
                sibling = rows
                    .iter()
                    .find(|entry| entry.text == "later steer")
                    .map(|row| row.id);
            }
            ServerMessage::Reply { id: 5, error } => {
                assert_eq!(error, None);
                accepted = true;
            }
            _ => (),
        }
    }
    let sibling = sibling.unwrap();
    let stale = withdrawal_review(&mut client, control.generation, 6, binding, steer, 2).await;
    assert_eq!(
        act(
            &mut client,
            control.generation,
            7,
            binding,
            Action::WithdrawAsap {
                submission: sibling,
                confirmation: None
            }
        )
        .await,
        None
    );
    assert_eq!(
        act(
            &mut client,
            control.generation,
            8,
            binding,
            submit("later steer", PromptDelivery::Asap)
        )
        .await,
        None
    );
    assert!(act(&mut client, control.generation, 9, binding, stale)
        .await
        .unwrap()
        .contains("queue changed"));
    let confirmed = withdrawal_review(&mut client, control.generation, 10, binding, steer, 2).await;
    assert_eq!(
        act(&mut client, control.generation, 11, binding, confirmed).await,
        None
    );
    loop {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } if defer
                && entries
                    .iter()
                    .any(|entry| entry.id == steer && entry.phase == SubmissionPhase::Waiting) =>
            {
                assert!(
                    entries.iter().any(|entry| entry.text == "later steer"),
                    "spontaneous deferral cleared a reviewed sibling"
                );
                assert!(entries.iter().any(|entry| entry.id == after_turn));
                server.kill().await.unwrap();
                return;
            }
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } if !entries.iter().any(|entry| entry.id == steer) => {
                assert!(
                    !defer,
                    "spontaneous deferral removed the original submission"
                );
                assert!(matches!(entries.as_slice(), [entry] if entry.id == after_turn));
                break;
            }
            ServerMessage::Update {
                update: Update::SubmissionEcho { submission, .. },
                ..
            } => {
                assert_ne!(submission, steer);
            }
            _ => {}
        }
    }
    assert_eq!(
        act(
            &mut client,
            control.generation,
            12,
            binding,
            Action::WithdrawAfterTurn {
                submission: after_turn
            },
        )
        .await,
        None
    );
    assert_eq!(
        act(
            &mut client,
            control.generation,
            13,
            binding,
            submit("inside run", PromptDelivery::Asap),
        )
        .await,
        None
    );
    let mut displayed = false;
    let mut raced = false;
    loop {
        let msg = next(&mut client).await;
        assert!(
            !matches!(msg, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(ref record))), .. }
            if matches!(record.fact, TimelineFact::RunFinished))
        );
        if let ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } = &msg
        {
            if let [entry] = entries.as_slice() {
                if entry.phase == SubmissionPhase::Steering {
                    assert_eq!(entry.text, "inside run");
                    let confirmed = withdrawal_review(
                        &mut client,
                        control.generation,
                        14,
                        binding,
                        entry.id,
                        1,
                    )
                    .await;
                    assert_eq!(
                        act(&mut client, control.generation, 15, binding, confirmed).await,
                        None
                    );
                }
                displayed |= entry.text == "inside run" && entry.display.is_some();
            }
        }
        if let ServerMessage::Update {
            update: Update::Notice(notice),
            ..
        } = &msg
        {
            raced |= notice.contains("already consumed");
        }
        if echo(msg, "inside run") {
            assert!(raced, "a lost withdrawal race must be reported");
            assert!(displayed, "consumed steering did not enter the transcript");
            break;
        }
    }
    assert_eq!(
        act(
            &mut client,
            control.generation,
            16,
            binding,
            submit("next run", PromptDelivery::Asap)
        )
        .await,
        None
    );
    let mut deferred = false;
    let mut original_settled = false;
    loop {
        let msg = next(&mut client).await;
        if let ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } = &msg
        {
            if let Some(entry) = entries
                .iter()
                .find(|entry| entry.text == "next run" && entry.phase == SubmissionPhase::Waiting)
            {
                assert!(
                    entry.display.is_none(),
                    "deferred steering left the queue strip"
                );
                deferred = true;
            }
        }
        original_settled |= matches!(msg, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(ref record))), .. }
            if matches!(record.fact, TimelineFact::RunFinished));
        if echo(msg, "next run") {
            break;
        }
    }
    assert!(deferred, "declined steering did not return to waiting");
    assert!(
        original_settled,
        "a declined steer must wait for the enclosing run to settle"
    );
    assert_eq!(
        act(
            &mut client,
            control.generation,
            17,
            binding,
            submit("unverified", PromptDelivery::Asap)
        )
        .await,
        None
    );
    let mut retained = false;
    loop {
        match client.recv::<ServerMessage>().await.unwrap().unwrap() {
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } => {
                retained |= entries.iter().any(|entry| {
                    entry.text == "unverified" && entry.phase == SubmissionPhase::Uncertain
                });
            }
            ServerMessage::Update {
                update: Update::Binding(None),
                ..
            } => panic!("missing Steering echo retired the live Pi binding"),
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => {
                assert!(
                    retained,
                    "missing Steering echo must leave that submission uncertain"
                );
                break;
            }
            message => assert!(!echo(message, "unverified")),
        }
    }
    let mut observer = endpoint.connect().await.unwrap();
    observer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation,
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        binding: current, ..
    } = next(&mut observer).await
    else {
        panic!("missing observer attachment")
    };
    assert_eq!(current, Some(binding));
    assert_eq!(
        fs::read_to_string(cwd.join("native-wire")).unwrap(),
        "start\nhold run\nsteer withdraw while running\nwithdraw exact steer\nsteer inside run\nsteer next run\nnext run\nsteer unverified\n"
    );
    server.kill().await.unwrap();
}

async fn queue_fixture(root: &Path) -> (Endpoint, tokio::process::Child, Connection, AttachTarget) {
    let cwd = root.join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("queue-fixture"), []).unwrap();
    let (endpoint, server, connection) = start_queue_server(root).await;
    let target = AttachTarget::NewPi {
        cwd: Some(cwd),
        executable: Some(std::env::current_exe().unwrap()),
        route: None,
        project_approval: Some(false),
    };
    (endpoint, server, connection, target)
}

async fn start_queue_server(root: &Path) -> (Endpoint, tokio::process::Child, Connection) {
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .env("EAGENT_PI_EXECUTABLE", std::env::current_exe().unwrap())
        .env("EAGENT_CODEX_EXECUTABLE", std::env::current_exe().unwrap())
        .env("EAGENT_CONFIG_DIR", root.join("config"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = service::connect(&endpoint, &mut server).await;
    (endpoint, server, client)
}

async fn check_interrupt() {
    for resume in [
        Some(submit("continue", PromptDelivery::Asap)),
        Some(Action::ResumeCallbacks),
        None,
    ] {
        let scenario = match &resume {
            Some(Action::ResumeCallbacks) => "explicit resume after discard",
            Some(_) => "new submission",
            None => "shutdown while paused",
        };
        tokio::time::timeout(Duration::from_secs(30), interrupted_callbacks(resume))
            .await
            .unwrap_or_else(|_| panic!("timed out: {scenario}"));
    }
    println!("Pi interrupt: existing and late results deferred until admission or explicit resume");
}

async fn interrupted_callbacks(resume: Option<Action>) {
    let temp = tempfile::tempdir().unwrap();
    let (endpoint, mut server, mut client, target) = queue_fixture(temp.path()).await;
    let refresh = matches!(resume, Some(Action::ResumeCallbacks));
    if refresh {
        client
            .send(&ClientMessage::AttachWithPrompts {
                continuity: None,
                target,
                frontend: e_runtime::prompt::Frontend::Tui,
            })
            .await
            .unwrap();
        client
            .recv::<e_runtime::prompt::Settings>()
            .await
            .unwrap()
            .unwrap();
        client
            .send(&Vec::<e_runtime::prompt::Section>::new())
            .await
            .unwrap();
    } else {
        client
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
    }
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut client).await
    else {
        panic!()
    };
    let generation = control.generation;
    client
        .send(&ClientMessage::Act {
            generation,
            id: 1,
            binding: None,
            action: submit("background", PromptDelivery::Asap),
        })
        .await
        .unwrap();
    let mut binding = None;
    let mut completed = 0;
    let mut started = 0;
    while completed < 2 || started < 3 {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::Binding(b),
                ..
            } => binding = b,
            ServerMessage::Update {
                update: Update::SubmissionEcho { .. },
                ..
            } => {
                fs::write(temp.path().join("workspace/admitted"), []).unwrap();
            }
            ServerMessage::Update {
                update: Update::ChildTask(task),
                ..
            } if task.command_log.is_some() => started += 1,
            ServerMessage::Update {
                update:
                    Update::ChildSettled {
                        succeeded: true, ..
                    },
                ..
            } => completed += 1,
            _ => {}
        }
    }
    let binding = binding.unwrap();
    let stop_main = resume.is_none();
    if stop_main {
        let cwd = temp.path().join("workspace");
        fs::write(cwd.join("hold-child"), []).unwrap();
        for (id, action) in [
            (
                2,
                Action::Delegate {
                    agent: "pi".into(),
                    brief: CHILD_BRIEF.into(),
                },
            ),
            (3, submit("discard after turn", PromptDelivery::AfterTurn)),
            (4, submit("discard asap", PromptDelivery::Asap)),
        ] {
            assert_eq!(
                act(&mut client, generation, id, binding, action).await,
                None
            );
        }
        while !cwd.join("child-live").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            act(&mut client, generation, 5, binding, Action::StopMain).await,
            None
        );
    } else {
        assert_eq!(
            act(&mut client, generation, 2, binding, Action::Interrupt).await,
            None
        );
    }
    let expected = 3 + usize::from(stop_main);
    let mut idle = false;
    while !idle || completed < expected {
        match next(&mut client).await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        e_runtime::agent::AgentStatus::Idle,
                    ))),
                ..
            } => idle = true,
            ServerMessage::Update {
                update:
                    Update::ChildSettled {
                        succeeded: true, ..
                    },
                ..
            } => completed += 1,
            _ => {}
        }
    }
    // Round-trip a fresh snapshot after idle; never infer non-delivery from a short timer.
    let mut observer = endpoint.connect().await.unwrap();
    observer
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        mode: AttachMode::Snapshot { state_events, .. },
        control: other,
        ..
    } = next(&mut observer).await
    else {
        panic!("expected a fresh snapshot")
    };
    let tasks = || {
        Store::inspect_tasks(
            Some(endpoint.state_dir().to_owned()),
            ConversationId::parse(&conversation).unwrap(),
            None,
        )
    };
    let pending = tasks().await.unwrap();
    assert_eq!(pending.len(), expected);
    assert!(pending
        .iter()
        .all(|t| t.child_state == TaskChildState::Completed));
    assert!(
        pending
            .iter()
            .all(|t| t.delivery_state == TaskDeliveryState::Pending),
        "interrupt spawned a callback"
    );
    assert!(matches!(
        next(&mut observer).await,
        ServerMessage::History { .. }
    ));
    let mut paused = false;
    for _ in 0..state_events {
        if let ServerMessage::SnapshotChildTasks {
            callbacks_paused,
            tasks,
        } = next(&mut observer).await
        {
            paused = callbacks_paused;
            assert_eq!(tasks.len(), pending.len());
            assert_eq!(tasks.iter().filter(|row| row.command).count(), 3);
            assert!(tasks
                .iter()
                .all(|row| row.returning()
                    && pending.iter().any(|task| task.id.as_str() == row.task)));
        }
    }
    assert!(paused);
    assert_rejected(
        &mut observer,
        other.generation,
        1,
        binding,
        Action::ResumeCallbacks,
        "Observer",
    )
    .await;
    let Some(resume) = resume else {
        observer.send(&ClientMessage::Detach).await.unwrap();
        client.send(&ClientMessage::Detach).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(8), server.wait())
            .await
            .expect("paused results held idle shutdown")
            .unwrap()
            .success());
        fs::write(temp.path().join("workspace/cold-queue"), []).unwrap();
        let (_, mut server, mut fresh) = start_queue_server(temp.path()).await;
        fresh
            .send(&ClientMessage::Attach {
                target: AttachTarget::Existing {
                    conversation: conversation.clone(),
                    cursor: Some(unretained_cursor()),
                },
            })
            .await
            .unwrap();
        let ServerMessage::Attached {
            control,
            binding: None,
            mode: AttachMode::Snapshot { state_events, .. },
            ..
        } = next(&mut fresh).await
        else {
            panic!("unexpected parent on reopen")
        };
        assert!(matches!(
            next(&mut fresh).await,
            ServerMessage::History { .. }
        ));
        let mut restored = Vec::new();
        for _ in 0..state_events {
            if let ServerMessage::SnapshotChildTasks { tasks, .. } = next(&mut fresh).await {
                restored.extend(tasks);
            }
        }
        assert_eq!(restored.len(), expected);
        assert!(restored
            .iter()
            .all(|row| row.returning() && pending.iter().any(|t| t.id.as_str() == row.task)));
        fresh
            .send(&ClientMessage::Act {
                generation: control.generation,
                id: 1,
                binding: None,
                action: submit("Only summarize", PromptDelivery::Asap),
            })
            .await
            .unwrap();
        let mut entered = Vec::new();
        let mut echo = false;
        loop {
            match next(&mut fresh).await {
                ServerMessage::Update {
                    update: Update::SubmissionEcho { record, .. },
                    ..
                } => {
                    assert!(
                        !echo
                            && matches!(record.fact,TimelineFact::UserMessage{ref text,..} if text=="Only summarize")
                    );
                    echo = true;
                }
                ServerMessage::Update {
                    update: Update::CallbackEntered(rows),
                    ..
                } => {
                    assert!(echo);
                    entered.extend(rows.into_iter().map(|row| row.task));
                }
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                    ..
                } if matches!(record.fact, TimelineFact::RunFinished) => break,
                _ => {}
            }
        }
        assert_eq!(
            entered,
            restored.iter().map(|r| r.task.clone()).collect::<Vec<_>>()
        );
        assert!(tasks()
            .await
            .unwrap()
            .iter()
            .all(|task| task.delivery_state == TaskDeliveryState::Consumed));
        server.kill().await.unwrap();
        return;
    };
    let discarded = refresh.then(|| pending[0].id.clone());
    if let Some(id) = &discarded {
        let discard = || Action::DiscardCallback {
            task: id.as_str().into(),
        };
        assert_rejected(
            &mut observer,
            other.generation,
            2,
            binding,
            discard(),
            "Observer",
        )
        .await;
        assert_eq!(
            act(&mut client, generation, 3, binding, discard()).await,
            None
        );
        let list = tasks().await.unwrap();
        let task = list.iter().find(|task| &task.id == id).unwrap();
        assert_eq!(task.delivery_state, TaskDeliveryState::Unreconciled);
        assert!(task.dismissed_unix_ms.is_some());
        assert!(task.result_summary.is_some());
        fs::write(
            temp.path().join("workspace/discarded-callback"),
            id.as_str(),
        )
        .unwrap();
    }
    if refresh {
        let edit = e_runtime::prompt::Edit {
            before: Default::default(),
            after: e_runtime::prompt::Settings {
                common: "refreshed instructions".into(),
                ..Default::default()
            },
            sections: vec![],
        };
        assert_eq!(
            act(
                &mut client,
                generation,
                4,
                binding,
                Action::SavePrompts {
                    edit: Box::new(edit)
                }
            )
            .await,
            None
        );
        assert_eq!(
            act(
                &mut client,
                generation,
                5,
                binding,
                submit("after callbacks", PromptDelivery::Asap)
            )
            .await,
            None
        );
        assert!(tasks()
            .await
            .unwrap()
            .iter()
            .filter(|t| Some(&t.id) != discarded.as_ref())
            .all(|t| t.delivery_state == TaskDeliveryState::Pending));
    }
    assert_eq!(act(&mut client, generation, 6, binding, resume).await, None);
    loop {
        match next(&mut client).await {
            ServerMessage::Update {
                update: Update::CallbackEntered(_),
                ..
            } => {
                panic!("unmatched native input moved the return rows");
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } if matches!(record.fact, TimelineFact::TurnStart) => break,
            _ => {}
        }
    }
    if refresh {
        let reserved = pending
            .iter()
            .find(|t| Some(&t.id) != discarded.as_ref())
            .unwrap();
        assert_rejected(
            &mut client,
            generation,
            7,
            binding,
            Action::DiscardCallback {
                task: reserved.id.as_str().into(),
            },
            "Callback is no longer queued and cannot be discarded",
        )
        .await;
    }
    let workspace = temp.path().join("workspace");
    fs::write(workspace.join("allow-batch-entry"), []).unwrap();
    loop {
        if let ServerMessage::Update {
            update: Update::CallbackEntered(rows),
            ..
        } = next(&mut client).await
        {
            assert_eq!(rows.len(), pending.len() - usize::from(discarded.is_some()));
            assert!(!rows
                .iter()
                .any(|row| discarded.as_ref().is_some_and(|id| id.as_str() == row.task)));
            let delivered = tasks().await.unwrap();
            assert!(rows.iter().all(|row| row.succeeded
                && row.command_log.is_some()
                && delivered.iter().any(|task| task.id.as_str() == row.task
                    && task.delivery_state == TaskDeliveryState::Delivered)));
            fs::write(workspace.join("finish-batch-turn"), []).unwrap();
            break;
        }
    }
    loop {
        let message = next(&mut client).await;
        assert!(!matches!(
            message,
            ServerMessage::Update {
                update: Update::CallbackEntered(_),
                ..
            }
        ));
        if matches!(message, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. } if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text == "batch received"))
        {
            break;
        }
    }
    while !tasks()
        .await
        .unwrap()
        .iter()
        .filter(|t| Some(&t.id) != discarded.as_ref())
        .all(|t| t.delivery_state == TaskDeliveryState::Consumed)
    {
        tokio::task::yield_now().await;
    }
    if let Some(id) = discarded {
        let task = tasks()
            .await
            .unwrap()
            .into_iter()
            .find(|task| task.id == id)
            .unwrap();
        assert_eq!(task.delivery_state, TaskDeliveryState::Unreconciled);
        assert!(task.dismissed_unix_ms.is_some());
    }
    if refresh {
        loop {
            if matches!(next(&mut client).await, ServerMessage::Update { update: Update::SubmissionEcho {record,..}, .. } if matches!(record.fact, TimelineFact::UserMessage { ref text,.. } if text == "after callbacks"))
            {
                break;
            }
        }
        assert_eq!(
            fs::read_to_string(temp.path().join("workspace/native-wire"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["start", "background", "start", "after callbacks"]
        );
    }
    server.kill().await.unwrap();
}

async fn queue_across_detach(
    root: &Path,
) -> (Endpoint, tokio::process::Child, Connection, AttachTarget) {
    // Keep the same prompt when the local controller leaves. Revoking memory authority
    // would require a fresh handoff, not the single-worker path under test.
    let config = root.join("config");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("config.toml"), "project_memory = false\n").unwrap();
    queue_fixture(root).await
}

async fn queue_after_turn() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    let config = temp.path().join("config");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("config.toml"), "project_memory = true\n").unwrap();
    let (endpoint, mut server, a, target) = queue_fixture(temp.path()).await;
    let mut stage = "initial activation and compaction";
    tokio::time::timeout(
        Duration::from_secs(30),
        exercise_queue(&cwd, endpoint, a, target, &mut stage),
    )
    .await
    .unwrap_or_else(|_| panic!("Pi queue timeout during {stage}"));
    server.kill().await.unwrap();
}

async fn exercise_queue(
    cwd: &Path,
    endpoint: Endpoint,
    mut a: Connection,
    target: AttachTarget,
    stage: &mut &'static str,
) {
    a.send(&ClientMessage::Attach { target }).await.unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = next(&mut a).await
    else {
        panic!("missing attachment");
    };
    a.send(&ClientMessage::Act {
        generation: control.generation,
        id: 1,
        binding: None,
        action: submit("initial", PromptDelivery::Asap),
    })
    .await
    .unwrap();
    let binding = loop {
        match next(&mut a).await {
            ServerMessage::Reply { id: 1, error } => assert_eq!(error, None),
            ServerMessage::Update {
                update: Update::Binding(Some(binding)),
                ..
            } => break binding,
            _ => {}
        }
    };
    loop {
        if matches!(next(&mut a).await, ServerMessage::Update { update: Update::Agent(
            AgentEvent::Timeline(TimelineEvent::Append(record))), .. }
            if matches!(record.fact, TimelineFact::AutoCompactionStarted { .. }))
        {
            break;
        }
    }
    *stage = "queue admission and detach";
    use e_runtime::session_activity::{Activity, Frame, Outcome};
    let mut activity = endpoint.connect().await.unwrap();
    activity.send(&ClientMessage::WatchActivity).await.unwrap();
    let snapshot = activity.recv::<Frame>().await.unwrap().unwrap();
    assert!(
        matches!(snapshot.changes.as_slice(), [(key, Some(row))] if key.conversation == conversation && row.outcome.is_none())
    );
    let queue = |text: &str| submit(text, PromptDelivery::AfterTurn);
    let mut b = endpoint.connect().await.unwrap();
    b.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(unretained_cursor()),
        },
    })
    .await
    .unwrap();
    assert!(
        matches!(next(&mut b).await, ServerMessage::Attached { control, .. } if !control.controller)
    );
    assert_rejected(
        &mut b,
        control.generation,
        1,
        binding,
        queue("observer"),
        "Observer",
    )
    .await;
    assert_rejected(
        &mut a,
        control.generation,
        2,
        binding,
        queue("!temporary route"),
        "Send a bounded ordinary",
    )
    .await;
    for (id, text) in [
        (3, "second"),
        (4, "uncertain"),
        (5, "must not start"),
        (6, "cancelled"),
    ] {
        let action = match id {
            3 | 4 => submit(text, PromptDelivery::Asap),
            _ => queue(text),
        };
        assert_eq!(
            act(&mut a, control.generation, id, binding, action).await,
            None
        );
    }
    assert_rejected(
        &mut a,
        control.generation,
        7,
        binding,
        queue("overflow"),
        "The submission queue is full",
    )
    .await;
    assert_rejected(
        &mut b,
        control.generation,
        2,
        binding,
        Action::CancelQueuedPrompt { submission: 5 },
        "Observer",
    )
    .await;
    assert_eq!(
        act(
            &mut a,
            control.generation,
            8,
            binding,
            Action::CancelQueuedPrompt { submission: 5 }
        )
        .await,
        None
    );
    fs::write(cwd.join("release-compaction"), []).unwrap();
    loop {
        if matches!(next(&mut a).await, ServerMessage::Update { update: Update::Agent(
            AgentEvent::Timeline(TimelineEvent::Append(record))), .. }
            if matches!(record.fact, TimelineFact::AutoCompactionFinished { .. }))
        {
            break;
        }
    }
    let mut watch = endpoint.connect().await.unwrap();
    watch
        .send(&ClientMessage::WatchPresence {
            conversations: vec![conversation.clone()],
        })
        .await
        .unwrap();
    a.send(&ClientMessage::Detach).await.unwrap();
    b.send(&ClientMessage::Detach).await.unwrap();
    loop {
        let presence: PresenceSnapshot = watch.recv().await.unwrap().unwrap();
        if presence.rows == [(conversation.clone(), FrontendPresence::Unattached)] {
            break;
        }
    }
    assert_eq!(
        fs::read_to_string(cwd.join("native-wire")).unwrap(),
        "start\ninitial\n"
    );
    let sql = rusqlite::Connection::open_with_flags(
        endpoint.state_dir().join("history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let states = || {
        let mut statement = sql.prepare("SELECT state FROM deliveries WHERE conversation = ? AND run IS NOT NULL ORDER BY rowid").unwrap();
        statement
            .query_map([&conversation], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    use e_server::storage::DeliveryState;
    let settled = DeliveryState::Settled as i64;
    assert_eq!(
        states(),
        [DeliveryState::Accepted as i64],
        "compaction completion must not release the still-running turn"
    );
    *stage = "detached queue and failed binding retirement";
    fs::write(cwd.join("release-initial"), []).unwrap();
    loop {
        let update = activity.recv::<Frame>().await.unwrap().unwrap();
        let [(key, Some(row))] = update.changes.as_slice() else {
            panic!("lost detached queue")
        };
        assert_eq!(key.conversation, conversation);
        assert!(row.outcome.is_none(), "alert before final settlement");
        if row.state == Activity::Failed {
            break;
        }
    }
    assert_eq!(
        states(),
        [settled, settled, DeliveryState::Uncertain as i64],
        "failed activity; native trace: {:?}",
        fs::read_to_string(cwd.join("native-wire"))
    );
    *stage = "replacement snapshot and takeover";
    let mut c = endpoint.connect().await.unwrap();
    let generation = {
        c.send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
        let ServerMessage::Attached {
            binding: active,
            control,
            mode: AttachMode::Snapshot { state_events, .. },
            ..
        } = next(&mut c).await
        else {
            panic!("missing queue replacement snapshot");
        };
        assert!(active.is_none(), "retired worker still attached");
        let ServerMessage::History { entries, .. } = next(&mut c).await else {
            panic!("missing durable history page");
        };
        let users: Vec<_> = entries
            .iter()
            .filter_map(|entry| match &entry.fact {
                HistoryFact::User(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(users.last(), Some(&"second"), "history page: {users:?}");
        assert!(users
            .iter()
            .all(|text| matches!(*text, "initial" | "second")));
        let mut recovered = false;
        for _ in 0..state_events {
            recovered |= matches!(next(&mut c).await, ServerMessage::SnapshotSubmissions { entries } if entries.iter().map(|entry| entry.text.as_str()).eq(["uncertain", "must not start"]));
        }
        assert!(recovered, "failed and held queue entries were not retained");
        assert!(control.controller);
        control.generation
    };
    let mut successor = endpoint.connect().await.unwrap();
    successor
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
    assert!(
        matches!(next(&mut successor).await, ServerMessage::Attached { control, .. } if !control.controller && control.generation == generation)
    );
    successor
        .send(&ClientMessage::TakeControl { generation, id: 1 })
        .await
        .unwrap();
    assert_eq!(reply(&mut successor, 1).await, None);
    c.send(&ClientMessage::Act {
        generation,
        id: 1,
        binding: None,
        action: queue("previous controller"),
    })
    .await
    .unwrap();
    assert!(reply(&mut c, 1).await.is_some());
    assert_eq!(
        fs::read_to_string(cwd.join("native-wire")).unwrap(),
        "start\ninitial\nstart\nsecond\nuncertain\n"
    );
    drop(c);
    *stage = "fresh binding and final queue settlement";
    let mut c = successor;
    c.send(&ClientMessage::Act {
        generation: generation + 1,
        id: 2,
        binding: None,
        action: queue("continue"),
    })
    .await
    .unwrap();
    assert_eq!(reply(&mut c, 2).await, None);
    let replacement = loop {
        if let ServerMessage::Update {
            update: Update::Binding(Some(current)),
            ..
        } = next(&mut c).await
        {
            break current;
        }
    };
    assert_ne!(replacement, binding);
    loop {
        let update = activity.recv::<Frame>().await.unwrap().unwrap();
        let [(key, Some(row))] = update.changes.as_slice() else {
            panic!("lost live queue")
        };
        assert_eq!(key.conversation, conversation);
        if row.state == Activity::Idle {
            let result = row.outcome.expect("final queued run should alert");
            assert_eq!(result.kind, Outcome::Completed);
            assert_eq!(
                result.revision.get(),
                1,
                "intermediate or uncertain result alerted"
            );
            break;
        }
        assert!(row.outcome.is_none(), "alert before final settlement");
    }
    assert!(Store::inspect_pending(
        Some(endpoint.state_dir().to_owned()),
        ConversationId::parse(&conversation).unwrap(),
        None
    )
    .await
    .unwrap()
    .is_empty());
    assert_eq!(
        states(),
        [
            settled,
            settled,
            DeliveryState::Uncertain as i64,
            settled,
            settled
        ]
    );
    assert_eq!(
        fs::read_to_string(cwd.join("native-wire")).unwrap(),
        "start\ninitial\nstart\nsecond\nuncertain\nstart\nmust not start\ncontinue\n"
    );
}

async fn sharing(order: ReceiptOrder, limit: Option<&str>) {
    let early_receipt = order == ReceiptOrder::Early;
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    if let Some(limit) = limit {
        fs::write(cwd.join("child-limit"), limit).unwrap();
    }
    if early_receipt {
        fs::write(cwd.join("early-receipt"), []).unwrap();
    } else if order == ReceiptOrder::Missing {
        fs::write(cwd.join("missing-receipt"), []).unwrap();
    }
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .env("EAGENT_CONFIG_DIR", temp.path().join("config"))
        .env("EAGENT_CODEX_EXECUTABLE", std::env::current_exe().unwrap())
        .env("EAGENT_DSH_ACP_EXECUTABLE", cwd.join("missing-dsh.exe"))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut a = loop {
        assert!(server.try_wait().unwrap().is_none());
        if let Ok(client) = endpoint.connect().await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    a.send(&ClientMessage::Attach {
        target: AttachTarget::NewPi {
            cwd: Some(cwd.clone()),
            executable: Some(std::env::current_exe().unwrap()),
            route: None,
            project_approval: None,
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        conversation,
        backend: BackendId::Pi,
        control,
        binding: None,
        ..
    } = next(&mut a).await
    else {
        panic!("new Pi attachment must be lazy")
    };
    assert!(control.controller);
    assert!(
        matches!(next(&mut a).await, ServerMessage::History { entries, .. } if entries.is_empty())
    );
    assert!(!cwd.join("native-wire").exists());
    a.send(&ClientMessage::Act {
        generation: control.generation,
        id: 1,
        binding: None,
        action: submit("ordinary Pi fixture prompt", PromptDelivery::Asap),
    })
    .await
    .unwrap();
    let mut echo = false;
    let mut accepted = false;
    let mut session = None;
    loop {
        match next(&mut a).await {
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Session(SessionEvent::Attached(attached))),
                ..
            } => session = Some(attached.id),
            ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } => {
                echo |= matches!(&record.fact, TimelineFact::UserMessage { text, .. } if text == "ordinary Pi fixture prompt");
            }
            ServerMessage::Reply { id: 1, error } => {
                assert_eq!(error, None);
                accepted = true;
            }
            ServerMessage::Update {
                update: Update::Submissions(entries),
                ..
            } if entries.is_empty() => {
                assert!(
                    accepted && echo,
                    "Pi delivery must remain pending until the matching native echo"
                );
                break;
            }
            _ => {}
        }
    }
    let session = session.expect("missing Pi native attachment");
    loop {
        if matches!(next(&mut a).await, ServerMessage::Update { update: Update::Agent(
            AgentEvent::Timeline(TimelineEvent::Append(record))), .. }
            if matches!(record.fact, TimelineFact::AwaitingModel))
        {
            break;
        }
    }
    let mut b = endpoint.connect().await.unwrap();
    b.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(unretained_cursor()),
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        conversation: same,
        backend: BackendId::Pi,
        binding: Some(binding),
        stream,
        sequence,
        mode: AttachMode::Snapshot { state_events, .. },
        control: observer,
        ..
    } = next(&mut b).await
    else {
        panic!("late join did not find the original Pi binding")
    };
    assert_eq!(same, conversation);
    assert!(!observer.controller);
    assert!(
        matches!(next(&mut b).await, ServerMessage::History { entries, .. } if entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::User(text) if text == "ordinary Pi fixture prompt")))
    );
    let mut streaming = false;
    let mut waiting = false;
    for _ in 0..state_events {
        if let ServerMessage::SnapshotEvent {
            event: AgentEvent::Timeline(TimelineEvent::Append(record)),
        } = next(&mut b).await
        {
            match record.fact {
                TimelineFact::AssistantChunk { text, .. } if text == "Pi fixture" => {
                    streaming = true
                }
                TimelineFact::AwaitingModel => waiting = streaming,
                _ => {}
            }
        }
    }
    assert!(
        waiting,
        "a late join must restore the wait after the Markdown chunk"
    );
    let cursor = Cursor {
        stream,
        sequence,
        before: None,
    };
    assert_rejected(
        &mut a,
        control.generation,
        2,
        binding,
        Action::Delegate {
            agent: "dsh".into(),
            brief: "Missing DSH CLI must not launch a task".into(),
        },
        "DSH executable not found",
    )
    .await;
    fs::write(cwd.join("ask"), b"").unwrap();
    let mut presented = false;
    loop {
        match next(&mut b).await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        id,
                        review: None,
                        ..
                    })),
                ..
            } if id == "tool-confirm" => presented = true,
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })),
                ..
            } if key.request_id == "tool-confirm" => break,
            _ => {}
        }
    }
    assert!(
        presented,
        "an extension cannot authorize itself with a command-like title"
    );
    fs::write(cwd.join("expired"), b"").unwrap();
    loop {
        if matches!(next(&mut b).await, ServerMessage::Update { update: Update::Agent(AgentEvent::Interaction(
            InteractionEvent::Approval { id, label, review: None, .. })), .. }
            if id == "confirm-1" && label == "Continue fixture?")
        {
            break;
        }
    }
    a.send(&ClientMessage::Detach).await.unwrap();
    b.send(&ClientMessage::Detach).await.unwrap();
    let mut watch = endpoint.connect().await.unwrap();
    watch
        .send(&ClientMessage::WatchPresence {
            conversations: vec![conversation.clone()],
        })
        .await
        .unwrap();
    loop {
        let presence: PresenceSnapshot = watch.recv().await.unwrap().unwrap();
        if presence.rows == [(conversation.clone(), FrontendPresence::Unattached)] {
            break;
        }
    }
    let mut c = endpoint.connect().await.unwrap();
    c.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(unretained_cursor()),
        },
    })
    .await
    .unwrap();
    let ServerMessage::Attached {
        conversation: same,
        backend: BackendId::Pi,
        binding: Some(current),
        control,
        mode: AttachMode::Snapshot { state_events, .. },
        ..
    } = next(&mut c).await
    else {
        panic!("missing replacement snapshot for pending Pi confirmation")
    };
    assert_eq!(same, conversation);
    assert_eq!(current, binding);
    assert!(control.controller);
    let ServerMessage::History { entries, .. } = next(&mut c).await else {
        panic!("missing reconnect history")
    };
    assert_eq!(
        entries
            .iter()
            .filter(|entry| matches!(&entry.fact, HistoryFact::User(_)))
            .count(),
        1
    );
    let mut confirmation = false;
    for _ in 0..state_events {
        confirmation |= matches!(next(&mut c).await, ServerMessage::SnapshotEvent { event:
            AgentEvent::Interaction(InteractionEvent::Approval { id, label, reason, review: None, .. }) }
            if id == "confirm-1" && label == "Continue fixture?" && reason == "Exact native reason");
    }
    assert!(
        confirmation,
        "pending confirmation must survive last detach"
    );
    let mut d = endpoint.connect().await.unwrap();
    d.send(&ClientMessage::Attach {
        target: AttachTarget::Existing {
            conversation: conversation.clone(),
            cursor: Some(cursor),
        },
    })
    .await
    .unwrap();
    assert!(
        matches!(next(&mut d).await, ServerMessage::Attached { mode: AttachMode::Resume, control: observer, .. }
        if !observer.controller && observer.generation == control.generation)
    );
    loop {
        if matches!(next(&mut d).await, ServerMessage::Update { update: Update::Agent(AgentEvent::Interaction(
            InteractionEvent::Approval { id, .. })), .. } if id == "confirm-1")
        {
            break;
        }
    }
    d.send(&ClientMessage::TakeControl {
        id: 1,
        generation: control.generation,
    })
    .await
    .unwrap();
    assert_eq!(reply(&mut d, 1).await, None);
    let generation = control.generation + 1;
    let confirm = |native: &str, id: &str, allow| Action::AnswerConfirmation {
        session_id: native.into(),
        request_id: id.into(),
        allow,
    };
    assert_rejected(
        &mut c,
        generation,
        1,
        binding,
        confirm(&session, "confirm-1", false),
        "Observer",
    )
    .await;
    assert_rejected(
        &mut d,
        control.generation,
        2,
        binding,
        confirm(&session, "confirm-1", false),
        "Stale control generation",
    )
    .await;
    assert_rejected(
        &mut d,
        generation,
        3,
        Binding {
            epoch: binding.epoch + 1,
            ..binding
        },
        confirm(&session, "confirm-1", false),
        "Stale native binding",
    )
    .await;
    assert_rejected(
        &mut d,
        generation,
        4,
        binding,
        confirm("other-session", "confirm-1", false),
        "Confirmation is no longer pending",
    )
    .await;
    assert_rejected(
        &mut d,
        generation,
        5,
        binding,
        confirm(&session, "wrong-request", false),
        "Confirmation is no longer pending",
    )
    .await;
    assert_eq!(
        act(
            &mut d,
            generation,
            6,
            binding,
            confirm(&session, "confirm-1", true)
        )
        .await,
        None
    );
    // The fixture releases the next request only after the duplicate check, so
    // this must be rejected for consumption, not for a conflicting question.
    assert_rejected(
        &mut d,
        generation,
        7,
        binding,
        confirm(&session, "confirm-1", false),
        "Confirmation is no longer pending",
    )
    .await;
    fs::write(cwd.join("choose"), b"").unwrap();
    loop {
        if matches!(next(&mut d).await, ServerMessage::Update { update: Update::Agent(AgentEvent::Interaction(
            InteractionEvent::Question { request_id, session_id, questions, .. })), .. }
            if request_id == "select-1" && session_id == session && questions[0].options.as_ref().unwrap()[1].label == "second")
        {
            break;
        }
    }
    let select = |label: &str| Action::AnswerQuestions {
        session_id: session.clone(),
        request_id: "select-1".into(),
        answers: vec![QuestionAnswer {
            id: "value".into(),
            selected: vec![label.into()],
            custom: None,
        }],
    };
    assert_rejected(
        &mut d,
        generation,
        8,
        binding,
        select("wrong option"),
        "Answer each pending question",
    )
    .await;
    let conversation_id = ConversationId::parse(&conversation).unwrap();
    let read_tasks = || {
        Store::inspect_tasks(
            Some(endpoint.state_dir().to_owned()),
            conversation_id.clone(),
            None,
        )
    };
    let original_child = loop {
        let tasks = read_tasks().await.unwrap();
        assert_eq!(tasks.len(), 1, "repeated call must admit only one child");
        let task = &tasks[0];
        assert!(task.parent_run.is_some());
        assert_eq!(task.delivery_state, TaskDeliveryState::Pending);
        match task.child_state {
            TaskChildState::Completed => break task.id.clone(),
            TaskChildState::Queued | TaskChildState::Running => {}
            other => panic!(
                "unexpected child state {other:?}: {task:?}; fixture: {:?}",
                fs::read_to_string(cwd.join("codex-failure")).ok()
            ),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        act(&mut d, generation, 9, binding, select("second")).await,
        None
    );
    while !matches!(next(&mut d).await, ServerMessage::Update {
        update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Question {
            request_id, session_id, ..
        })), ..
    } if request_id == "select-2" && session_id == session)
    {}
    let cancel = |id: &str| Action::CancelQuestions {
        session_id: session.clone(),
        request_id: id.into(),
    };
    assert_rejected(
        &mut d,
        generation,
        10,
        binding,
        cancel("select-1"),
        "Question is no longer pending",
    )
    .await;
    assert_eq!(
        act(&mut d, generation, 11, binding, cancel("select-2")).await,
        None
    );
    for (id, method, text) in [
        (12, "input", "a short answer"),
        (13, "editor", "two\nlines"),
    ] {
        loop {
            if matches!(next(&mut d).await, ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Question {
                    request_id, session_id, questions, follow_up: false
                })), ..
            } if request_id == method && session_id == session && questions[0].options.is_none())
            {
                break;
            }
        }
        assert_eq!(
            act(
                &mut d,
                generation,
                id,
                binding,
                Action::AnswerQuestions {
                    session_id: session.clone(),
                    request_id: method.into(),
                    answers: vec![QuestionAnswer {
                        id: "value".into(),
                        selected: vec![],
                        custom: Some(text.into())
                    }],
                }
            )
            .await,
            None
        );
    }
    loop {
        if matches!(next(&mut d).await, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. }
            if matches!(&record.fact, TimelineFact::RunFinished))
        {
            break;
        }
    }
    if !early_receipt {
        loop {
            if matches!(next(&mut d).await, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. }
                if matches!(&record.fact, TimelineFact::RunFinished))
            {
                break;
            }
        }
    }
    c.send(&ClientMessage::Detach).await.unwrap();
    d.send(&ClientMessage::Detach).await.unwrap();
    loop {
        let presence: PresenceSnapshot = watch.recv().await.unwrap().unwrap();
        if presence.rows == [(conversation.clone(), FrontendPresence::Unattached)] {
            break;
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(2300), server.wait())
            .await
            .is_err(),
        "server exited with result or receipt outstanding"
    );
    if early_receipt {
        assert_eq!(
            read_tasks().await.unwrap()[0].delivery_state,
            TaskDeliveryState::Pending
        );
        fs::write(cwd.join("allow-offer"), []).unwrap();
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if cwd.join("receipt-acknowledged").exists() {
                    let tasks = read_tasks().await.unwrap();
                    let next = tasks.iter().find(|t| t.target_agent == "command").unwrap();
                    assert_eq!(next.delivery_state, TaskDeliveryState::Pending);
                    if next.child_state == TaskChildState::Completed {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("Pi receipt was not acknowledged with the next callback held before settlement");
    }
    let tasks = read_tasks().await.unwrap();
    let first = tasks.iter().find(|t| t.id == original_child).unwrap();
    assert_eq!(first.delivery_state, TaskDeliveryState::Delivered);
    fs::write(cwd.join("release-result"), []).unwrap();
    let expected = if order == ReceiptOrder::Missing {
        TaskDeliveryState::Unreconciled
    } else {
        TaskDeliveryState::Consumed
    };
    let settled = async {
        loop {
            let tasks = read_tasks().await.unwrap();
            let expected_tasks = if early_receipt { 4 } else { 1 };
            assert!(tasks.len() <= expected_tasks, "duplicate launch: {tasks:?}");
            if tasks.len() != expected_tasks {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
            if tasks.iter().all(|task| task.delivery_state == expected) {
                assert!(
                    tasks
                        .iter()
                        .all(|task| task.child_state == TaskChildState::Completed),
                    "{tasks:?}"
                );
                break;
            }
            if order != ReceiptOrder::Missing {
                assert!(tasks
                    .iter()
                    .all(|t| t.delivery_state != TaskDeliveryState::Unreconciled));
            } else {
                assert_eq!(tasks[0].delivery_state, TaskDeliveryState::Delivered);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    if early_receipt {
        tokio::time::timeout(Duration::from_secs(5), settled)
            .await
            .expect("the next Pi callback did not run promptly after settlement");
    } else {
        settled.await;
    }
    let wire = fs::read_to_string(cwd.join("native-wire")).unwrap();
    assert_eq!(
        fs::read_to_string(cwd.join("codex-turns")).unwrap(),
        if early_receipt {
            "child\nchild\n"
        } else {
            "child\n"
        }
    );
    assert_eq!(wire.lines().filter(|line| *line == "start").count(), 1);
    assert_eq!(wire.lines().filter(|line| *line == "prompt").count(), 1);
    assert_eq!(
        wire.lines()
            .filter(|line| line.starts_with("decision "))
            .collect::<Vec<_>>(),
        [
            "decision confirm-1 true",
            "decision select-1 second",
            "decision select-2 cancelled",
            "decision input accepted",
            "decision editor accepted"
        ]
    );
    let mut rejoined = endpoint.connect().await.unwrap();
    rejoined
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation,
                cursor: Some(unretained_cursor()),
            },
        })
        .await
        .unwrap();
    assert!(
        matches!(next(&mut rejoined).await, ServerMessage::Attached { binding: Some(current), control, .. } if current == binding && control.controller)
    );
    rejoined.send(&ClientMessage::Detach).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(8), server.wait())
        .await
        .expect("idle shutdown")
        .unwrap()
        .success());
    let store = Store::open(Some(endpoint.state_dir().to_owned()))
        .await
        .unwrap();
    let lease = store.acquire(conversation_id).await.unwrap();
    assert!(lease.unsettled(None).await.unwrap().is_empty());
    let bindings = lease.bindings().await.unwrap();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].agent_instance, "pi");
    assert_eq!(bindings[0].native.as_ref().unwrap().source_id, "fixture-id");
    let records = lease
        .records(lease.watermark().await.unwrap(), Default::default())
        .await
        .unwrap()
        .records;
    assert_eq!(records.iter().filter(|(_, row)| matches!(&row.content, RecordContent::Assistant { text, .. } if text == "Pi fixture finished")).count(), 1);
}

async fn reply(client: &mut Connection, expected: u64) -> Option<String> {
    loop {
        if let ServerMessage::Reply { id, error } = next(client).await {
            assert_eq!(id, expected);
            return error;
        }
    }
}

async fn act(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Binding,
    action: Action,
) -> Option<String> {
    client
        .send(&ClientMessage::Act {
            generation,
            id,
            binding: Some(binding),
            action,
        })
        .await
        .unwrap();
    reply(client, id).await
}

async fn assert_rejected(
    client: &mut Connection,
    generation: u64,
    id: u64,
    binding: Binding,
    action: Action,
    expected: &str,
) {
    let error = act(client, generation, id, binding, action)
        .await
        .unwrap_or_else(|| panic!("request {id} unexpectedly accepted; expected {expected}"));
    assert!(
        error.starts_with(expected),
        "expected {expected:?}, got {error:?}"
    );
}

fn wait_for_file(name: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !Path::new(name).exists() {
        assert!(Instant::now() < deadline, "test did not signal {name}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn unretained_cursor() -> Cursor {
    Cursor {
        stream: "retired-actor".into(),
        sequence: 0,
        before: None,
    }
}

#[derive(Clone)]
struct TaskBridge {
    address: std::net::SocketAddr,
    token: String,
    session: String,
}

impl TaskBridge {
    fn from_env(session: &Path) -> Self {
        let url = std::env::var("EAGENT_APP_BRIDGE_URL").expect("missing Pi tasks endpoint");
        let address: std::net::SocketAddr = url
            .strip_prefix("http://")
            .and_then(|url| url.strip_suffix("/tasks"))
            .expect("invalid Pi tasks endpoint")
            .parse()
            .unwrap();
        assert!(address.ip().is_loopback());
        Self {
            address,
            token: std::env::var("EAGENT_APP_BRIDGE_TOKEN").expect("missing Pi tasks token"),
            session: session.to_str().unwrap().to_owned(),
        }
    }

    fn post(&self, mut request: Value) -> (u16, Value) {
        if request.get("session_id").is_none() {
            request["session_id"] = json!(self.session);
        }
        self.http("tasks", request)
    }

    fn http(&self, path: &str, request: Value) -> (u16, Value) {
        let body = request.to_string();
        let mut socket = TcpStream::connect_timeout(&self.address, Duration::from_secs(2)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let request = format!("POST /{path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", self.address, self.token, body.len());
        socket.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap())
    }

    fn ok(&self, request: Value) -> Value {
        let (code, body) = self.post(request);
        assert_eq!(code, 200, "{body}");
        body
    }

    fn delegate(&self) -> (Value, JoinHandle<Value>) {
        let batch = self.ok(json!({"action":"tool_help","tools":[{"name":"e_delegate"},{"name":"e_bot"},{"name":"e_command"},{"name":"e_session_watch"}]}));
        let results = &batch["results"];
        assert!(results[1]["error"].is_string() && results[1].get("help").is_none());
        assert!(results[3]["help"]["watch_limit"].is_number());
        let caps = &results[0]["help"];
        let targets = caps["targets"].as_array().unwrap();
        let tools: Vec<Value> = serde_json::from_str(
            &std::env::var("EAGENT_APP_BRIDGE_TOOLS").expect("missing Pi tools"),
        )
        .unwrap();
        let schema = &tools
            .iter()
            .find(|tool| tool["name"] == "e_delegate")
            .unwrap()["parameters"];
        assert_eq!(
            schema["properties"]["agent"]["enum"],
            json!(targets.iter().map(|t| &t["agent"]).collect::<Vec<_>>())
        );
        assert_eq!(
            schema["properties"]["execution"]["enum"],
            json!(["read_only", "workspace_write"])
        );
        let help = tools
            .iter()
            .find(|tool| tool["name"] == "e_tool_help")
            .unwrap();
        let svg = tools.iter().find(|tool| tool["name"] == "e_svg").unwrap();
        let guide = self.ok(json!({"action":svg["action"]}));
        assert_eq!(guide.get("colors"), Some(&Value::Null));
        assert!(guide["guide"].as_str().is_some_and(|s| !s.is_empty()));
        let info = self.ok(json!({"action":help["action"], "name":"e_command"}));
        assert_eq!(results[2]["help"], info);
        assert!(info["commands"]["active"].is_number() && info["commands"]["limit"].is_number());
        assert_eq!(info["fields"]["command"]["required"], true);
        assert_eq!(info["fields"]["timeout"]["required"], false);
        assert!(info["fields"]["timeout"]["description"]
            .as_str()
            .unwrap()
            .contains("3600"));
        let (code, error) = self.post(json!({"action":"delegate", "call_id":"dsh-probe",
            "agent":"dsh", "prompt":"An unavailable target must not launch"}));
        assert_eq!(code, 409, "{error}");
        let dsh = targets.iter().find(|t| t["agent"] == "dsh").unwrap();
        assert_eq!(dsh["available"], false);
        assert!(dsh["reason"]
            .as_str()
            .unwrap()
            .contains("EAGENT_DSH_ACP_EXECUTABLE"));
        assert_eq!(error["error"], dsh["reason"]);
        assert_eq!(caps["default_execution"], "native");
        assert!(caps["execution_guidance"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));
        let pi = targets.iter().find(|t| t["agent"] == "pi").unwrap();
        assert_eq!(pi["optional_execution_limits"], json!(["read_only"]));
        assert!(pi.get("execution").is_none() && pi.get("mode").is_none());
        let target = targets.iter().find(|t| t["agent"] == "codex").unwrap();
        assert_eq!(target["available"], true);
        let mut request = json!({"action":"delegate", "call_id":"fixture-call", "agent":"codex",
            "prompt":CHILD_BRIEF, "label":"Managed"});
        if let Ok(limit) = fs::read_to_string("child-limit") {
            assert_eq!(
                target["optional_execution_limits"],
                json!(["read_only", "workspace_write"])
            );
            request["execution"] = json!(limit);
        }
        let mut wrong_session = request.clone();
        // Pi's native file is the attachment key, not the ID inside its header.
        wrong_session["session_id"] = json!("fixture-id");
        let (code, error) = self.post(wrong_session);
        assert_eq!(code, 403, "{error}");
        assert_ne!(error["code"], "parent_run_pending");
        let result = self.ok(request.clone());
        let task = result["task_id"].clone();
        assert!(task.is_string());
        assert_eq!(self.ok(request.clone())["task_id"], task);
        if request.get("execution").is_some() {
            request.as_object_mut().unwrap().remove("execution");
            let (code, error) = self.post(request);
            assert_eq!(code, 409, "{error}");
        }
        assert_eq!(
            self.ok(json!({"action":"status", "task_id":task}))["task_id"],
            task
        );
        let receiver = self.clone();
        let receive = std::thread::spawn(move || {
            if Path::new("early-receipt").exists() {
                wait_for_file("allow-offer");
            }
            let result = receiver.ok(json!({"action":"receive"}));
            assert!(
                Path::new("pi-finishing").exists(),
                "child result offered during the ordinary Pi run"
            );
            result
        });
        (task, receive)
    }

    fn consume(&self, task: Value, receiver: JoinHandle<Value>, next_command: Option<Value>) {
        let delivery = receiver.join().unwrap();
        assert_eq!(delivery["task_id"], task);
        let payloads = callbacks::payloads(&delivery, "e_task_result");
        let [payload] = payloads.as_slice() else {
            panic!("expected one child result")
        };
        assert_eq!(payload["task_id"], task);
        assert_eq!(payload["agent"], "codex");
        assert_eq!(payload["label"], "Managed");
        if fs::read_to_string("child-limit").is_ok_and(|s| s == "workspace_write") {
            let result = payload["result"].as_str().unwrap();
            assert!(
                result.contains("read_only") && result.ends_with(CHILD_ANSWER),
                "{result}"
            );
        } else {
            assert_eq!(payload["result"], CHILD_ANSWER);
        }
        let (code, error) = self.post(json!({"action":"status", "task_id":task}));
        assert_eq!(code, 403, "{error}");
        assert_eq!(error["code"], "parent_run_pending");
        let receipt = delivery["receipt"].as_str().expect("missing receipt");
        let wrong = if receipt.starts_with('0') { "1" } else { "0" }.repeat(32);
        let (code, error) = self.post(json!({"action":"receipt", "task_id":task, "receipt":wrong}));
        assert_eq!(code, 409, "{error}");
        // A start or an unrelated custom message does not admit the reserved callback.
        callback_start(&delivery);
        emit(
            json!({"type":"message_end","message":{"role":"custom","customType":"pie-app-task-result","details":{"task_id":task,"receipt":wrong,"session":"fixture-id"}}}),
        );
        emit(json!({"type":"turn_start"}));
        let launch = json!({"action":"delegate", "call_id":"fixture-call", "agent":"codex",
            "prompt":CHILD_BRIEF, "label":"Followup"});
        let (code, error) = self.post(launch.clone());
        assert_eq!(code, 403, "{error}");
        assert_eq!(error["code"], "parent_run_pending");
        Self::callback_entry(&task, receipt);
        let request = json!({"action":"receipt", "task_id":task, "receipt":receipt});
        let answer = "Pi fixture incorporated the child answer";
        if let Some(next_command) = next_command {
            let mut wrong_session = request.clone();
            wrong_session["session_id"] = json!("fixture-id");
            assert_eq!(self.post(wrong_session).0, 403);
            self.ok(request.clone());
            assert_eq!(self.post(request).0, 409, "duplicate receipt");
            let child = self.delegate_in_callback(&launch);
            assert_ne!(
                child, task,
                "same call ID across scopes must start new work"
            );
            assert_eq!(
                self.post(json!({"action":"spawn_session", "call_id":"standalone", "workspace":".",
                    "agent":"codex", "model":"test/fixture-model", "prompt":"No standalone from callback"})).0,
                403,
            );
            fs::write("receipt-acknowledged", []).unwrap();
            wait_for_file("release-result");
            finish_pi_turn(answer);
            let next = self.ok(json!({"action":"receive"}));
            assert_eq!(next["task_id"], next_command);
            assert_eq!(
                callbacks::payloads(&next, "e_command_result")[0]["agent"],
                "command"
            );
            callback_start(&next);
            Self::callback_entry(&next_command, next["receipt"].as_str().unwrap());
            emit(json!({"type":"turn_start"}));
            let mut pi_child = launch.clone();
            pi_child["agent"] = json!("pi");
            let third = self.delegate_in_callback(&pi_child);
            assert_ne!(third, child);
            assert_ne!(third, task);
            finish_pi_turn("Pi fixture incorporated the next result");
            self.ok(json!({"action":"receipt", "task_id":next_command, "receipt":next["receipt"]}));
            let mut remaining = vec![child, third];
            while !remaining.is_empty() {
                let next = self.ok(json!({"action":"receive"}));
                let id = &next["task_id"];
                let index = remaining
                    .iter()
                    .position(|expected| expected == id)
                    .unwrap();
                remaining.swap_remove(index);
                callback_start(&next);
                Self::callback_entry(id, next["receipt"].as_str().unwrap());
                emit(json!({"type":"turn_start"}));
                finish_pi_turn("Pi fixture incorporated the follow-up child");
                self.ok(json!({"action":"receipt", "task_id":id, "receipt":next["receipt"]}));
            }
        } else {
            finish_pi_turn(answer);
            wait_for_file("release-result");
            if Path::new("missing-receipt").exists() {
                let mut mismatch = request;
                mismatch["receipt"] = json!(wrong);
                assert_eq!(self.post(mismatch).0, 409);
            } else {
                assert_eq!(self.post(launch).0, 403, "settled run awaiting receipt");
                assert_eq!(self.ok(request.clone())["status"], "consumed");
                assert_eq!(self.post(request).0, 409, "receipt after consumption");
            }
        }
    }

    fn callback_entry(task: &Value, receipt: &str) {
        emit(json!({"type":"message_start", "message":{"role":"custom",
            "customType":"pie-app-task-result", "details":{"task_id":task,"receipt":receipt,"session":"fixture-id"}}}));
    }

    fn delegate_in_callback(&self, launch: &Value) -> Value {
        let mut attempt = 0;
        let task = loop {
            let (code, body) = self.post(launch.clone());
            if code != 403 || body["code"] != "parent_run_pending" || attempt == 20 {
                assert_eq!(code, 200, "{body}");
                break body["task_id"].clone();
            }
            attempt += 1;
            std::thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(self.ok(launch.clone())["task_id"], task);
        assert_eq!(
            self.ok(json!({"action":"status", "task_id":task}))["task_id"],
            task
        );
        task
    }
}

fn emit(value: Value) {
    println!("{value}");
    io::stdout().flush().unwrap();
}

fn finish_pi_turn(text: &str) {
    end_pi_turn(text);
    emit(json!({"type":"agent_settled"}));
}

fn end_pi_turn(text: &str) {
    let assistant =
        json!({"role":"assistant","content":[{"type":"text","text":text}],"stopReason":"stop"});
    emit(json!({"type":"message_end","message":assistant}));
    emit(json!({"type":"turn_end","message":assistant}));
}

fn codex_fixture() {
    std::panic::set_hook(Box::new(|error| {
        let _ = fs::write("codex-failure", error.to_string());
    }));
    assert!(std::env::var_os("EAGENT_APP_BRIDGE_URL").is_none());
    assert!(std::env::var_os("EAGENT_APP_BRIDGE_TOKEN").is_none());
    let cwd = std::env::current_dir().unwrap();
    assert!(cwd.join("native-wire").is_file());
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &request["params"];
        let reply = |result| emit(json!({"id":request["id"],"result":result}));
        match request["method"].as_str().unwrap() {
            "initialize" => reply(json!({"userAgent":"codex-fixture"})),
            "initialized" => {}
            "model/list" => reply(json!({"data":[]})),
            "config/read" => reply(json!({"config":{},"origins":{}})),
            "configRequirements/read" => reply(json!({"requirements":null})),
            "thread/start" => {
                assert!(params["config"].get("mcp_servers.e-agent").is_none());
                for key in [
                    "agents.enabled",
                    "features.multi_agent",
                    "features.multi_agent_v2",
                ] {
                    assert_eq!(params["config"][key], false);
                }
                let requested = Path::new(params["cwd"].as_str().unwrap());
                assert_eq!(
                    requested.canonicalize().unwrap(),
                    cwd.canonicalize().unwrap()
                );
                let sandbox = if let Ok(limit) = fs::read_to_string(cwd.join("child-limit")) {
                    assert_eq!(params["sandbox"], limit.replace('_', "-"));
                    assert_eq!(params["approvalPolicy"], "never");
                    json!({"type":"readOnly","networkAccess":false})
                } else {
                    assert_eq!(params["sandbox"], "danger-full-access");
                    assert_eq!(params["approvalPolicy"], "on-request");
                    json!({"type":"dangerFullAccess"})
                };
                reply(
                    json!({"cwd":cwd,"model":"fixture-model","modelProvider":"test",
                    "approvalPolicy":params["approvalPolicy"],"approvalsReviewer":"user","sandbox":sandbox,
                    "thread":{"id":"child","cwd":cwd,"preview":"","createdAt":0,"status":{"type":"idle"}}}),
                );
            }
            "mcpServerStatus/list" => reply(json!({"data":[]})),
            "turn/start" => {
                if cwd.join("child-limit").exists() {
                    assert_eq!(params["sandboxPolicy"]["type"], "readOnly");
                    assert_eq!(params["sandboxPolicy"]["networkAccess"], false);
                    assert_eq!(params["approvalPolicy"], "never");
                }
                let prompt = params["input"][0]["text"].as_str().unwrap();
                let held = prompt
                    .ends_with("<delegated_task>\nWait for queued callbacks\n</delegated_task>");
                assert!(
                    held || prompt.ends_with(&format!(
                        "<delegated_task>\n{CHILD_BRIEF}\n</delegated_task>"
                    )),
                    "{prompt}"
                );
                let mut wire = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("codex-turns")
                    .unwrap();
                writeln!(wire, "child").unwrap();
                reply(json!({"turn":{"id":"turn","status":"inProgress","items":[]}}));
                if held {
                    fs::write("holding-child", []).unwrap();
                    wait_for_file("release-child");
                }
                emit(
                    json!({"method":"item/completed","params":{"threadId":"child","turnId":"turn",
                    "item":{"id":"assistant","type":"agentMessage","text":CHILD_ANSWER}}}),
                );
                emit(
                    json!({"method":"turn/completed","params":{"threadId":"child",
                    "turn":{"id":"turn","status":"completed","items":[]}}}),
                );
            }
            _ => panic!("unexpected Codex command: {request}"),
        }
    }
}

fn pi_child_fixture(args: &[String]) {
    assert!(std::env::var_os("EAGENT_APP_BRIDGE_URL").is_none());
    assert!(std::env::var_os("EAGENT_APP_BRIDGE_TOKEN").is_none());
    let extensions: Vec<_> = args
        .windows(2)
        .filter_map(|flags| {
            (flags[0] == "--extension")
                .then(|| Path::new(&flags[1]).file_name().unwrap().to_str().unwrap())
        })
        .collect();
    assert_eq!(
        extensions,
        ["pie-permission.mjs"],
        "a child must not have the Pi delegation companion"
    );
    let model =
        json!({"id":"fixture-model","name":"Fixture","provider":"fixture","contextWindow":65536});
    let mut lines = io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = request["type"].as_str().unwrap();
        let reply = |data| {
            emit(
                json!({"id":request["id"],"type":"response","command":command,"success":true,"data":data}),
            )
        };
        match command {
            "get_state" => reply(
                json!({"sessionId":"child-fixture","sessionFile":null,"isStreaming":false,"model":model,"thinkingLevel":"off"}),
            ),
            "get_messages" => reply(json!({"messages":[]})),
            "get_commands" => reply(json!({"commands":[]})),
            "get_available_models" => reply(json!({"models":[model]})),
            "get_session_stats" => reply(json!({"sessionId":"child-fixture","cost":0})),
            "prompt" => {
                let text = request["message"].as_str().unwrap();
                assert!(text.ends_with(&format!(
                    "<delegated_task>\n{CHILD_BRIEF}\n</delegated_task>"
                )));
                reply(json!({"disposition":"started"}));
                emit(json!({"type":"agent_start"}));
                emit(json!({"type":"message_end","message":{"role":"user","content":text}}));
                emit(json!({"type":"turn_start"}));
                if Path::new("hold-child").exists() {
                    fs::write("child-live", []).unwrap();
                    wait_for_file("parent-aborted");
                } else {
                    for (i, tool) in ["read", "write"].into_iter().enumerate() {
                        let id = format!("child-review-{i}");
                        let call = format!("child-call-{i}");
                        let nonce = format!("11111111-2222-4333-a444-{i:012}");
                        emit(
                            json!({"type":"extension_ui_request", "method":"confirm", "id":id,
                            "title":hook_title(), "message":json!({"id":call,"nonce":nonce,
                            "tool":tool,"input":{"path":"marker.txt"}}).to_string()}),
                        );
                        let answer: Value =
                            serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                        assert_eq!(answer["type"], "extension_ui_response");
                        assert_eq!(answer["id"], id);
                        assert_eq!(answer["confirmed"], true);
                        hook_status(
                            "result",
                            &json!({"id":call,"nonce":nonce,"allowed":true}).to_string(),
                        );
                    }
                }
                finish_pi_turn("Deterministic Pi child answer");
            }
            _ => panic!("unexpected Pi child command: {request}"),
        }
    }
}

fn hook_title() -> String {
    let extension = std::env::args()
        .find(|arg| arg.ends_with("pie-permission.mjs"))
        .unwrap();
    let source = fs::read_to_string(extension).unwrap();
    source
        .split_once("const title = \"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
        .to_owned()
}

fn hook_status(suffix: &str, value: &str) {
    let tag = hook_title();
    emit(
        json!({"type":"extension_ui_request","id":"notice","method":"setStatus","statusKey":format!("{tag}-{suffix}"),"statusText":value}),
    );
}
fn announce_hooks(session: &str) {
    hook_status("ready", session);
    if std::env::var_os("EAGENT_APP_BRIDGE_URL").is_some() {
        let trusted = !Path::new("untrusted-project").exists();
        hook_status(
            "trust",
            &json!({"session":session,"trusted":trusted}).to_string(),
        );
        hook_status("bridge", session);
    }
}
fn callback_start(delivery: &Value) {
    hook_status("callback",&json!({"task_id":delivery["task_id"],"receipt":delivery["receipt"],"session":"fixture-id"}).to_string());
    emit(json!({"type":"agent_start"}));
}

fn native_fixture(args: &[String]) {
    let restricted = args.iter().any(|arg| arg == "--no-session");
    let child =
        restricted && (Path::new("early-receipt").exists() || Path::new("hold-child").exists());
    if args.iter().any(|arg| arg.ends_with("pie-permission.mjs")) {
        let session = if child {
            "child-fixture"
        } else if !restricted && Path::new("checkpoint-fixture").exists() {
            "checkpoints-pi"
        } else {
            "fixture-id"
        };
        announce_hooks(session);
    }
    if child {
        return pi_child_fixture(args);
    }
    if restricted && (Path::new("btw-fixture").exists() || Path::new("checkpoint-fixture").exists())
    {
        assert!(!args
            .iter()
            .any(|arg| matches!(arg.as_str(), "--tools" | "--no-extensions" | "--session")));
        assert!(std::env::var_os("EAGENT_APP_BRIDGE_TOKEN").is_none());
    } else if restricted {
        assert!(args
            .windows(2)
            .any(|p| p == ["--tools", "read,grep,find,ls"]));
        for flag in [
            "--no-extensions",
            "--no-mcp",
            "--no-approve",
            "--no-skills",
            "--no-prompt-templates",
        ] {
            assert!(args.iter().any(|arg| arg == flag));
        }
        assert!(!args.iter().any(|arg| arg == "--extension"));
        assert!(std::env::var_os("EAGENT_APP_BRIDGE_TOKEN").is_none());
    }
    let dir = args.windows(2).find(|pair| pair[0] == "--session-dir");
    assert_eq!(dir.is_none(), restricted);
    let session = dir
        .map(|d| Path::new(&d[1]).join("fixture.jsonl"))
        .unwrap_or_default();
    let cwd = std::env::current_dir().unwrap();
    if !restricted && cwd.join("checkpoint-fixture").is_file() {
        let resume = args.windows(2).find(|pair| pair[0] == "--session");
        let session = if cwd.join("compact-return-fixture").is_file() {
            match resume {
                Some(pair) => std::path::PathBuf::from(&pair[1]),
                None => session.with_file_name(format!("fixture-{}.jsonl", std::process::id())),
            }
        } else {
            session
        };
        checkpoints::native_pi(&session, resume.is_some());
        return;
    }
    if cwd.join("controls-fixture").is_file() {
        controls::native(&session);
        return;
    }
    assert_eq!(
        args.iter().any(|arg| arg == "--no-approve"),
        restricted || (cwd.join("queue-fixture").exists() && !cwd.join("cold-queue").exists())
    );
    assert!(!args.iter().any(|arg| arg == "--approve"));
    let mut wire = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("native-wire")
        .unwrap();
    writeln!(wire, "start").unwrap();
    let model =
        json!({"id":"fixture-model","name":"Fixture","provider":"fixture","contextWindow":65536});
    let bridge = std::cell::LazyCell::new(|| TaskBridge::from_env(&session));
    if !restricted {
        std::cell::LazyCell::force(&bridge);
    }
    let steering = cwd.join("steering-fixture").is_file();
    let callback_steering = cwd.join("callback-steering").is_file();
    let mut accept_callback = false;
    let mut saw_initial = false;
    if steering {
        assert!(
            std::env::var_os("HERDR_PANE_ID").is_none(),
            "headless Pi must not own a frontend pane"
        );
    }
    let mut late_command = None;
    let mut managed = None;
    let mut pending_steer = None;
    let mut delayed_ack = None;
    let steer_status = |id: &str, disposition: &str| {
        emit(
            json!({"type":"extension_ui_request","method":"setStatus","statusKey":"__pie_shared_steer_v4","statusText":format!("{id} {disposition}")}),
        );
    };
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let command = request["type"].as_str().unwrap();
        let reply = |data| {
            emit(
                json!({"id":request["id"],"type":"response","command":command,"success":true,"data":data}),
            )
        };
        match command {
            "get_state" => reply(
                json!({"sessionId":"fixture-id","sessionFile":(!restricted).then_some(&session),"isStreaming":false,"isCompacting":false,"pendingMessageCount":0,"model":model,"thinkingLevel":"off"}),
            ),
            "get_commands" if steering || callback_steering => {
                reply(json!({"commands":[{"name":"__pie_shared_steer_v4","source":"extension"}]}))
            }
            "get_commands" => reply(json!({"commands":[]})),
            "get_messages" => reply(json!({"messages":[]})),
            "get_available_models" => reply(json!({"models":[model]})),
            "get_session_stats" => reply(json!({"sessionId":"fixture-id","cost":0})),
            "prompt" if restricted && cwd.join("checkpoint-fixture").exists() => {
                reply(json!({"disposition":"started"}));
                checkpoints::side_question(request["message"].as_str().unwrap());
            }
            "prompt" if restricted && cwd.join("btw-fixture").exists() => {
                reply(json!({"disposition":"started"}));
                btw::native(&request);
            }
            "prompt" if restricted => {
                assert_eq!(request["message"], "inspect");
                reply(json!({"disposition":"started"}));
                emit(json!({"type":"agent_start"}));
                emit(json!({"type":"message_end","message":{"role":"user","content":"inspect"}}));
                emit(json!({"type":"turn_start"}));
                finish_pi_turn("inspected");
            }
            "prompt" => {
                if callback_steering {
                    let text = request["message"].as_str().unwrap();
                    if let Some(payload) = text.strip_prefix("/__pie_shared_steer_v4 ") {
                        let payload: Value = serde_json::from_str(payload).unwrap();
                        let id = payload["id"].as_str().unwrap();
                        let content = payload["text"].as_str().unwrap();
                        let user = content == "user after callback";
                        assert!(
                            user || content.contains("<e_command_result>")
                                || content.contains("<e_task_result>")
                        );
                        steer_status(
                            id,
                            if accept_callback {
                                "sending"
                            } else {
                                "deferred"
                            },
                        );
                        reply(json!({"disposition":"handled"}));
                        if accept_callback {
                            emit(
                                json!({"type":"message_end","message":{"role":"custom","customType":"pie-shared-steer","details":{"id":id},"content":content}}),
                            );
                            if user {
                                finish_pi_turn("Steered callback received");
                            }
                        }
                        continue;
                    }
                    accept_callback = text == "callback-fixture:steered";
                }
                if steering {
                    let text = request["message"].as_str().unwrap();
                    if let Some(payload) = text.strip_prefix("/__pie_shared_steer_v4 ") {
                        let payload: Value = serde_json::from_str(payload).unwrap();
                        let id = payload["id"].as_str().unwrap();
                        if payload["cancel"] == true {
                            let (pending, text) = pending_steer.take().unwrap();
                            assert_eq!(id, pending);
                            assert!(request["id"].is_string());
                            if cwd.join("defer-before-cancel").exists() {
                                steer_status(id, "deferred");
                                steer_status(id, "too_late");
                                emit(delayed_ack.take().unwrap());
                            } else if text == "inside run" {
                                emit(
                                    json!({"type":"message_end","message":{"role":"custom","customType":"pie-shared-steer","details":{"id":id},"content":text}}),
                                );
                                steer_status(id, "too_late");
                            } else {
                                writeln!(wire, "withdraw exact steer").unwrap();
                                if cwd.join("gate-withdrawal").exists() {
                                    fs::write("cancel-written", []).unwrap();
                                    wait_for_file("release-cancel");
                                    if cwd.join("lose-cancel").exists() {
                                        return;
                                    }
                                }
                                if !cwd.join("hold-withdrawal").exists() {
                                    steer_status(id, "withdrawn");
                                    emit(
                                        json!({"type":"message_end","message":{"role":"custom","customType":"pie-shared-steer","details":{"id":id,"withdrawn":true},"content":[]}}),
                                    );
                                }
                            }
                            reply(json!({"disposition":"handled"}));
                            continue;
                        }
                        assert!(request["id"].is_string());
                        let text = payload["text"].as_str().unwrap();
                        writeln!(wire, "steer {text}").unwrap();
                        if cwd.join("defer-before-cancel").exists() {
                            delayed_ack = Some(
                                json!({"id":request["id"],"type":"response","command":"prompt","success":true,"data":{"disposition":"handled"}}),
                            );
                            pending_steer = Some((id.to_owned(), text.to_owned()));
                            continue;
                        }
                        steer_status(
                            id,
                            if text == "next run" {
                                "deferred"
                            } else {
                                "sending"
                            },
                        );
                        reply(json!({"disposition":"handled"}));
                        match text {
                            "withdraw while running" | "inside run" => {
                                pending_steer = Some((id.to_owned(), text.to_owned()));
                            }
                            "new sibling" => {
                                emit(
                                    json!({"type":"message_end","message":{"role":"custom","customType":"pie-shared-steer","details":{"id":id},"content":text}}),
                                );
                                finish_pi_turn("sibling consumed");
                            }
                            "next run" => finish_pi_turn("fixture original run settled"),
                            "unverified" => {
                                finish_pi_turn("fixture original run settled");
                            }
                            _ => panic!("unexpected steering text: {text}"),
                        }
                        continue;
                    }
                    assert!(matches!(text, "hold run" | "next run" | "keep after turn"));
                    writeln!(wire, "{text}").unwrap();
                    reply(json!({"disposition":"started"}));
                    emit(json!({"type":"agent_start"}));
                    emit(json!({"type":"message_end","message":{"role":"user","content":text}}));
                    emit(json!({"type":"turn_start"}));
                    continue;
                }
                let queue_fixture = cwd.join("queue-fixture").exists();
                if queue_fixture {
                    let text = request["message"].as_str().unwrap();
                    let original = text.lines().next().unwrap();
                    writeln!(wire, "{original}").unwrap();
                    if original == "uncertain" {
                        return;
                    }
                    if original == "Only summarize" {
                        let bundle = json!({"content":text});
                        assert_eq!(callbacks::payloads(&bundle, "e_command_result").len(), 3);
                        assert_eq!(callbacks::payloads(&bundle, "e_task_result").len(), 1);
                        assert!(!text.contains("Continue the original user request"));
                    } else if original == "after callbacks" {
                        let path = &args
                            .windows(2)
                            .find(|p| p[0] == "--append-system-prompt")
                            .unwrap()[1];
                        assert!(fs::read_to_string(path)
                            .unwrap()
                            .ends_with("refreshed instructions"));
                        assert!(text.contains("<historical-reference>"));
                    } else if matches!(original, "second" | "must not start") {
                        assert!(!args.iter().any(|arg| arg == "--session"));
                        if original == "second" && saw_initial {
                            // Convergence keeps the original worker; only a handoff needs history.
                            assert_eq!(text, "second");
                        } else {
                            assert!(text.contains("<historical-reference>"));
                        }
                    } else {
                        assert!(
                            matches!(text, "initial" | "continue" | "background")
                                || text.starts_with("callback-fixture:")
                        );
                    }
                } else {
                    writeln!(wire, "prompt").unwrap();
                }
                fs::write(
                    &session,
                    format!(
                        "{}\n",
                        json!({"type":"session","version":3,"id":"fixture-id","cwd":cwd})
                    ),
                )
                .unwrap();
                reply(json!({"disposition":"started"}));
                emit(json!({"type":"agent_start"}));
                emit(
                    json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":request["message"]}]}}),
                );
                emit(json!({"type":"turn_start"}));
                if queue_fixture {
                    if let Some(scenario) = request["message"]
                        .as_str()
                        .unwrap()
                        .strip_prefix("callback-fixture:")
                    {
                        callbacks::native(scenario, bridge.clone());
                        continue;
                    }
                    if request["message"] == "background" {
                        wait_for_file("admitted");
                        let receiver = bridge.clone();
                        std::thread::spawn(move || {
                            let delivery = receiver.ok(json!({"action":"receive"}));
                            let discarded = fs::read_to_string("discarded-callback").ok();
                            let results = callbacks::payloads(&delivery, "e_command_result");
                            assert_eq!(results.len(), 3 - usize::from(discarded.is_some()));
                            if let Some(id) = discarded {
                                assert!(results.iter().all(|result| result["task_id"] != id));
                            }
                            let start = |receipt: &str| {
                                TaskBridge::callback_entry(&delivery["task_id"], receipt)
                            };
                            callback_start(&delivery);
                            let receipt = delivery["receipt"].as_str().unwrap();
                            let wrong = if receipt.starts_with('0') { "1" } else { "0" }.repeat(32);
                            assert_eq!(receiver.post(json!({"action":"receipt","task_id":delivery["task_id"],"receipt":wrong})).0,409);
                            emit(json!({"type":"turn_start"}));
                            wait_for_file("allow-batch-entry");
                            start(receipt);
                            start(receipt);
                            wait_for_file("finish-batch-turn");
                            finish_pi_turn("batch received");
                            receiver.ok(json!({"action":"receipt", "task_id":delivery["task_id"], "receipt":delivery["receipt"]}));
                        });
                        for command in ["one", "two", "late"] {
                            let started = bridge.ok(
                                json!({"action":"command", "call_id":command, "command":command}),
                            );
                            let result = json!({"action":"command_output", "task_id":started["task_id"], "output":command, "replace":true, "finished":true, "exit_code":0});
                            if command == "late" {
                                late_command = Some(result);
                            } else {
                                bridge.ok(result);
                            }
                        }
                        continue;
                    }
                    if request["message"] == "initial" {
                        saw_initial = true;
                        emit(json!({"type":"compaction_start","reason":"threshold"}));
                        wait_for_file("release-compaction");
                        emit(json!({"type":"compaction_end","reason":"threshold"}));
                        wait_for_file("release-initial");
                    }
                    finish_pi_turn("queue fixture finished");
                    continue;
                }
                emit(
                    json!({"type":"message_update", "assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Pi fixture"}}),
                );
                emit(
                    json!({"type":"message_update", "assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"Pi fixture"}}),
                );
                wait_for_file("ask");
                managed = Some(bridge.delegate());
                emit(
                    json!({"type":"extension_ui_request","id":"tool-confirm","method":"confirm","title":"Allow command?","message":"pwd","timeout":250}),
                );
                wait_for_file("expired");
                emit(
                    json!({"type":"extension_ui_request","id":"confirm-1","method":"confirm","title":"Continue fixture?","message":"Exact native reason"}),
                );
            }
            "abort" if steering => {
                writeln!(wire, "abort").unwrap();
                emit(json!({"type":"turn_end","message":{"stopReason":"aborted"}}));
                emit(json!({"type":"agent_settled","aborted":true}));
                reply(json!({}));
            }
            "abort" if late_command.is_some() => {
                emit(json!({"type":"turn_end","message":{"stopReason":"aborted"}}));
                emit(json!({"type":"agent_settled","aborted":true}));
                reply(json!({}));
                bridge.ok(late_command.take().unwrap());
                fs::write("parent-aborted", []).unwrap();
            }
            "extension_ui_response" if request["id"] == "tool-confirm" => {
                panic!("expired native confirmation received an answer")
            }
            "extension_ui_response" if request["id"] == "confirm-1" => {
                assert_eq!(request["confirmed"], true);
                writeln!(wire, "decision confirm-1 true").unwrap();
                wait_for_file("choose");
                emit(
                    json!({"type":"extension_ui_request","id":"select-1","method":"select","title":"Pick fixture value","options":["first", "second"]}),
                );
            }
            "extension_ui_response" if request["id"] == "select-1" => {
                assert_eq!(request["value"], "second");
                writeln!(wire, "decision select-1 second").unwrap();
                emit(
                    json!({"type":"extension_ui_request","id":"select-2","method":"select","title":"Pick fixture value","options":["first", "second"]}),
                );
            }
            "extension_ui_response" if request["id"] == "select-2" => {
                assert_eq!(request["cancelled"], true);
                assert!(request.get("value").is_none());
                writeln!(wire, "decision select-2 cancelled").unwrap();
                emit(
                    json!({"type":"extension_ui_request","id":"input","method":"input","title":"Short answer"}),
                );
            }
            "extension_ui_response" if request["id"] == "input" => {
                assert_eq!(request["value"], "a short answer");
                writeln!(wire, "decision input accepted").unwrap();
                emit(
                    json!({"type":"extension_ui_request","id":"editor","method":"editor","title":"Long answer"}),
                );
            }
            "extension_ui_response" if request["id"] == "editor" => {
                assert_eq!(request["value"], "two\nlines");
                writeln!(wire, "decision editor accepted").unwrap();
                let next_command = Path::new("early-receipt").exists().then(|| {
                    let started = bridge.ok(json!({"action":"command", "call_id":"next", "command":"printf next"}));
                    let task_id = started["task_id"].clone();
                    bridge.ok(json!({"action":"command_output", "task_id":task_id, "output":"next", "finished":true, "exit_code":0}));
                    task_id
                });
                fs::write("pi-finishing", b"").unwrap();
                finish_pi_turn("Pi fixture finished");
                let (task, receiver) = managed.take().expect("managed task");
                let bridge = bridge.clone();
                std::thread::spawn(move || bridge.consume(task, receiver, next_command));
            }
            _ => panic!("unexpected Pi command: {request}"),
        }
    }
}
