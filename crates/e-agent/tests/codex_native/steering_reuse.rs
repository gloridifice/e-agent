use super::*;
use std::path::{Path, PathBuf};

const STEER: &str = "QSTEER_INPUT";
const TURNS: u64 = 9;

fn prompt(id: u64) -> String {
    format!("QUSER_{id:02}")
}

fn answer(id: u64) -> String {
    format!("QANSWER_{id:02}")
}

pub(super) async fn run(root: PathBuf) {
    let cwd = root.join("work");
    let wire = root.join("wire");
    assert!(root.is_absolute() && cwd.is_dir() && wire.is_dir());
    let source = Path::new(env!("CARGO_BIN_EXE_e-server"));
    let executable = root.join(source.file_name().unwrap());
    fs::copy(source, &executable).unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let (mut server, mut client) = start(&executable, &endpoint).await;
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(cwd),
                executable: None,
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        binding: None,
        ..
    } = shared_message(&mut client).await
    else {
        panic!("expected lazy Codex attachment");
    };
    let mut source_id = None;
    let mut binding = None;
    for id in 1..=TURNS {
        act(
            &mut client,
            control.generation,
            id,
            binding,
            submit(&prompt(id), PromptDelivery::Asap),
        )
        .await;
        wait_reply(&mut client, id, None).await;
        if binding.is_none() {
            binding = Some(shared_routes::binding(&mut client).await);
        }
        if id == TURNS {
            tokio::time::timeout(Duration::from_secs(5), async {
                while !root.join("steer-ready").is_file() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the provider never received the initial input");
            act(
                &mut client,
                control.generation,
                id + 1,
                binding,
                steer(STEER),
            )
            .await;
        }
        settle(&mut client, id, id == TURNS).await;
        let source = sealed_thread(&endpoint, &conversation).await;
        assert!(source_id.get_or_insert(source.clone()) == &source);
    }
    drop(client);
    stop(&mut server).await;

    let before = fs::read_dir(&wire).unwrap().count();
    let (mut server, mut client) = start(&executable, &endpoint).await;
    let target = || AttachTarget::Existing {
        conversation: conversation.clone(),
        cursor: Some(Cursor {
            stream: "unretained".into(),
            sequence: 0,
            before: None,
        }),
    };
    let control = history(&mut client, target(), TURNS).await;
    assert_eq!(fs::read_dir(&wire).unwrap().count(), before);
    act(
        &mut client,
        control.generation,
        1,
        None,
        submit(&prompt(TURNS + 1), PromptDelivery::Asap),
    )
    .await;
    settle(&mut client, TURNS + 1, false).await;
    assert_eq!(
        sealed_thread(&endpoint, &conversation).await,
        source_id.unwrap()
    );
    drop(client);
    stop(&mut server).await;

    let before = fs::read_dir(&wire).unwrap().count();
    let (mut server, mut client) = start(&executable, &endpoint).await;
    history(&mut client, target(), TURNS + 1).await;
    assert_eq!(fs::read_dir(&wire).unwrap().count(), before);
    drop(client);
    stop(&mut server).await;
}

async fn start(executable: &Path, endpoint: &Endpoint) -> (tokio::process::Child, Connection) {
    let mut process = tokio::process::Command::new(executable)
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = service::connect(endpoint, &mut process).await;
    (process, client)
}

async fn stop(process: &mut tokio::process::Child) {
    assert!(tokio::time::timeout(Duration::from_secs(8), process.wait())
        .await
        .expect("service did not stop after detach")
        .unwrap()
        .success());
}

async fn settle(connection: &mut Connection, id: u64, steered: bool) {
    let mut answer_seen = false;
    let mut steer_count = 0;
    loop {
        match shared_message(connection).await {
            ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } => {
                if matches!(record.fact, TimelineFact::UserMessage { text, .. } if text == STEER) {
                    steer_count += 1;
                }
            }
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } => {
                answer_seen |= matches!(record.fact, TimelineFact::AssistantMessage { text, .. } if text == answer(id));
            }
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => break,
            _ => {}
        }
    }
    assert!(answer_seen, "missing answer for turn {id}");
    assert_eq!(steer_count, usize::from(steered));
}

async fn sealed_thread(endpoint: &Endpoint, conversation: &str) -> String {
    let sql = rusqlite::Connection::open_with_flags(
        endpoint.state_dir().join("history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            use rusqlite::OptionalExtension;
            let source: Option<String> = sql.query_row(
                "SELECT b.source_id FROM bindings b JOIN conversations c ON c.active_binding = b.id
                 WHERE c.id = ? AND b.source_id = b.resume_ref AND length(b.context_seal) = 32",
                [conversation],
                |row| row.get(0),
            ).optional().unwrap();
            if let Some(source) = source {
                return source;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("settled turn did not publish verified native coverage")
}

async fn history(connection: &mut Connection, target: AttachTarget, count: u64) -> Control {
    connection
        .send(&ClientMessage::Attach { target })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        binding: None,
        mode,
        ..
    } = shared_message(connection).await
    else {
        panic!("cold open must remain lazy");
    };
    let mut page = shared_message(connection).await;
    if let AttachMode::Snapshot { state_events, .. } = mode {
        for _ in 0..state_events {
            shared_message(connection).await;
        }
    }
    let mut actual = Vec::new();
    loop {
        let ServerMessage::History { entries, before } = page else {
            panic!("expected saved dialogue page");
        };
        actual.extend(
            entries
                .into_iter()
                .rev()
                .filter_map(|entry| match entry.fact {
                    HistoryFact::User(text) | HistoryFact::Assistant { text, .. } => Some(text),
                    _ => None,
                }),
        );
        let Some(before) = before else { break };
        connection
            .send(&ClientMessage::Older { before })
            .await
            .unwrap();
        page = shared_message(connection).await;
    }
    actual.reverse();
    let mut expected = (1..=count)
        .flat_map(|id| [prompt(id), answer(id)])
        .collect::<Vec<_>>();
    expected.insert((TURNS as usize) * 2 - 1, STEER.into());
    assert_eq!(actual, expected);
    control
}
