use super::*;

pub(super) const PROMPT: &str = "fixture-idle-shutdown";
pub(super) const FINISH: &str = "finish-idle-shutdown";
const GRACE: Duration = Duration::from_secs(2);

pub(super) async fn run() {
    tokio::join!(detach_before_idle(), idle_before_detach());
    println!(
        "Shared Codex: idle shutdown, startup guard, observer and replacement attaches passed"
    );
}

async fn detach_before_idle() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (mut server, mut presence) =
        start_shared_server(&endpoint, &temp.path().join("fixture.log")).await;
    presence
        .send(&ClientMessage::WatchPresence {
            conversations: vec![ConversationId::random().unwrap().as_str().into()],
        })
        .await
        .unwrap();
    let snapshot =
        tokio::time::timeout(Duration::from_secs(5), presence.recv::<PresenceSnapshot>())
            .await
            .expect("presence watch did not attach")
            .unwrap()
            .unwrap();
    assert!(snapshot.rows.is_empty());
    stays_up(
        &mut server,
        GRACE + Duration::from_millis(200),
        "before the first TUI attaches",
    )
    .await;

    let mut controller = endpoint.connect().await.unwrap();
    let (conversation, generation) = attach_new(&mut controller, &cwd).await;
    send_prompt(&mut controller, generation).await;
    let mut other = endpoint.connect().await.unwrap();
    attach_new(&mut other, &cwd).await;
    detach(controller).await;
    wait_for_detach(&endpoint, &conversation).await;
    detach(other).await;
    stays_up(
        &mut server,
        GRACE + Duration::from_millis(200),
        "with a native turn still running",
    )
    .await;

    let released = Instant::now();
    fs::write(cwd.join(FINISH), []).unwrap();
    exits_gracefully(
        &mut server,
        released,
        "native settlement after the last detach",
    )
    .await;
    let sql = rusqlite::Connection::open_with_flags(
        endpoint.state_dir().join("history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        sql.query_row(
            "SELECT state FROM deliveries WHERE conversation = ? AND run IS NOT NULL",
            [&conversation],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        DeliveryState::Settled as i64,
        "shutdown must not discard the detached turn's settlement"
    );
    assert!(
        endpoint.listen().is_ok(),
        "service did not release its endpoint"
    );
}

async fn idle_before_detach() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join(FINISH), []).unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (mut server, mut controller) =
        start_shared_server(&endpoint, &temp.path().join("fixture.log")).await;
    let (conversation, generation) = attach_new(&mut controller, &cwd).await;
    send_prompt(&mut controller, generation).await;
    while !matches!(
        shared_message(&mut controller).await,
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
            ..
        }
    ) {}

    let mut observer = reattach(&endpoint, &conversation).await;
    assert!(
        matches!(shared_message(&mut observer).await, ServerMessage::Attached { control, .. } if !control.controller)
    );
    detach(controller).await;
    stays_up(
        &mut server,
        GRACE + Duration::from_millis(200),
        "with only an observer attached",
    )
    .await;
    detach(observer).await;
    wait_for_detach(&endpoint, &conversation).await;
    tokio::time::sleep(Duration::from_millis(800)).await;

    let mut rejoined = reattach(&endpoint, &conversation).await;
    assert!(matches!(
        shared_message(&mut rejoined).await,
        ServerMessage::Attached { .. }
    ));
    let mut replacement = endpoint.connect().await.unwrap();
    attach_new(&mut replacement, &cwd).await;
    detach(rejoined).await;
    // Keep the replacement alive across the old deadline. Opening it before
    // detaching the source is the same handoff used by /resume and /new.
    stays_up(
        &mut server,
        GRACE,
        "after reattaching and switching conversations",
    )
    .await;
    let mut watch = wait_for_detach(&endpoint, &conversation).await;
    let retired = tokio::time::timeout(Duration::from_secs(35), watch.recv::<PresenceSnapshot>())
        .await
        .expect("detached idle worker retained its session while another tab stayed open")
        .unwrap()
        .expect("presence watch disconnected");
    assert!(retired.rows.is_empty());
    let mut reopened = reattach(&endpoint, &conversation).await;
    assert!(matches!(
        shared_message(&mut reopened).await,
        ServerMessage::Attached { binding: None, .. }
    ));
    assert!(matches!(shared_message(&mut reopened).await,
        ServerMessage::History { entries, .. }
        if entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::User(text) if text == PROMPT))
    ));
    detach(reopened).await;
    let detached = Instant::now();
    detach(replacement).await;
    exits_gracefully(&mut server, detached, "last detach after native settlement").await;
}

async fn attach_new(client: &mut Connection, cwd: &std::path::Path) -> (String, u64) {
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(cwd.to_path_buf()),
                executable: Some(std::env::current_exe().unwrap()),
                route: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        conversation,
        control,
        ..
    } = shared_message(client).await
    else {
        panic!("expected a new Codex attachment");
    };
    (conversation, control.generation)
}

async fn send_prompt(client: &mut Connection, generation: u64) {
    client
        .send(&ClientMessage::Act {
            generation,
            id: 1,
            binding: None,
            action: submit(PROMPT, PromptDelivery::Asap),
        })
        .await
        .unwrap();
    while !matches!(
        shared_message(client).await,
        ServerMessage::Reply { id: 1, error: None }
    ) {}
    while !matches!(
        shared_message(client).await,
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Interaction(
                InteractionEvent::PromptAdmission { .. }
            )),
            ..
        }
    ) {}
}

async fn reattach(endpoint: &Endpoint, conversation: &str) -> Connection {
    let mut client = endpoint.connect().await.unwrap();
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.into(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    client
}

async fn detach(mut client: Connection) {
    client.send(&ClientMessage::Detach).await.unwrap();
}

async fn stays_up(server: &mut tokio::process::Child, duration: Duration, why: &str) {
    assert!(
        tokio::time::timeout(duration, server.wait()).await.is_err(),
        "service stopped {why}"
    );
}

async fn exits_gracefully(server: &mut tokio::process::Child, since: Instant, why: &str) {
    let status = tokio::time::timeout(GRACE + Duration::from_secs(4), server.wait())
        .await
        .unwrap_or_else(|_| panic!("service did not stop after {why}"))
        .unwrap();
    assert!(status.success(), "service exited with {status} after {why}");
    assert!(
        since.elapsed() >= GRACE,
        "service skipped the grace after {why}"
    );
}
