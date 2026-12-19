use super::*;
use gateway::{Gateway, SECOND_MODEL};
#[cfg(windows)]
use tokio::sync::mpsc;

#[cfg(windows)]
#[path = "lan.rs"]
mod lan;

async fn send_exact(client: &mut Client, text: &str) {
    let id = client
        .action(Action::Submit {
            text: text.into(),
            route: Route {
                backend: BackendId::Claude,
                model: Some(ModelSelection {
                    provider: "claude".into(),
                    model: SECOND_MODEL.into(),
                    reasoning_effort: None,
                }),
            },
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    assert_eq!(client.reply(id).await, None);
}

pub(super) async fn run(executable: &Path, remote: bool) {
    #[cfg(not(windows))]
    assert!(!remote);
    assert!(
        executable.is_absolute() && executable.is_file(),
        "pass the qualified native Claude Code executable"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(cwd.join(".claude")).unwrap();
    fs::write(
        cwd.join(".claude/settings.json"),
        br#"{"permissions":{"defaultMode":"acceptEdits"}}"#,
    )
    .unwrap();
    fs::write(cwd.join("CLAUDE.md"), "synthetic repository marker").unwrap();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mut gateway = Gateway::start(&cwd).await;
    let write = gateway.write.clone();
    let with_gateway = |gateway: &Gateway| {
        let mut command = server(root, &endpoint);
        gateway.configure(&mut command);
        command
    };

    {
        let mut random = [0; 24];
        getrandom::fill(&mut random).unwrap();
        let placeholder: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut command = with_gateway(&gateway);
        let requests = &mut gateway.requests;
        command.env("ANTHROPIC_API_KEY", placeholder);
        #[cfg(windows)]
        if remote {
            command.env("EAGENT_CLAUDE_EXECUTABLE", executable);
            fs::write(root.join("config/config.toml"), format!("permissions.auto_approve = false\nstartup_model = {{agent='claude', provider='claude', model='{SECOND_MODEL}'}}\n")).unwrap();
            let mut server_process = command.spawn().unwrap();
            let connection = connect(&endpoint, &mut server_process).await;
            lan::run(connection, &cwd, &write, requests).await.unwrap();
            assert!(timeout(WAIT, server_process.wait())
                .await
                .unwrap()
                .unwrap()
                .success());
            gateway.tasks.shutdown().await;
            println!("Claude Code + real e-server: QUIC approval recovery, lost acknowledgement, host model selection, interrupt and image replay passed");
            return;
        }
        let mut server_process = command.spawn().unwrap();
        let connection = connect(&endpoint, &mut server_process).await;
        let mut client = Client::attach(connection, target(&cwd, executable.into(), None)).await;
        assert!(client.binding.is_none());
        assert!(requests.try_recv().is_err());
        client.send("loopback native review").await;
        client.bind().await;
        let review = client.review().await;
        assert!(!write.exists());
        let id = client
            .action(Action::DecideApproval {
                key: review.key,
                decision: ApprovalDecision::Approve,
            })
            .await;
        assert_eq!(client.reply(id).await, None);
        client.turn(Some("loopback output 2"), false).await;
        assert_eq!(
            fs::read_to_string(&*write).unwrap(),
            "synthetic native write"
        );
        send_exact(&mut client, "loopback keep prior turn").await;
        client.turn(Some("loopback output 3"), false).await;
        send_exact(&mut client, "loopback interrupt now").await;
        find(&mut client.connection, |m| match agent(m) {
            Some(AgentEvent::Timeline(TimelineEvent::Append(row)))
                if matches!(row.fact, TimelineFact::AssistantChunk { ref text, .. } if text == "loopback output 4") => Some(()),
            _ => None,
        }).await;
        let id = client.action(Action::Interrupt).await;
        assert_eq!(client.reply(id).await, None);
        client.turn(None, true).await;
        send_exact(&mut client, "loopback continue successfully").await;
        client.turn(Some("loopback output 5"), false).await;
        let mut observations = Vec::new();
        while let Ok(observation) = requests.try_recv() {
            observations.push(observation);
        }
        assert_eq!(
            observations,
            [(1, false), (2, true), (3, true), (4, true), (5, true)]
        );
        drop(client);
        assert!(timeout(WAIT, server_process.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
    }
    let mut server_process = with_gateway(&gateway).spawn().unwrap();
    let connection = connect(&endpoint, &mut server_process).await;
    let mut client = Client::attach(connection, target(&cwd, executable.into(), None)).await;
    client.send("isolated unauthenticated turn").await;
    find(&mut client.connection, |m| match m {
        ServerMessage::Update {
            update: Update::Failure(message),
            ..
        } if message.contains("authentication failed") => Some(()),
        _ => None,
    })
    .await;
    assert!(gateway.requests.try_recv().is_err());
    drop(client);
    server_process.kill().await.unwrap();
    gateway.tasks.shutdown().await;
    println!("Claude Code 2.1.185 + local e-server: loopback context, streaming, native write approval, interruption and isolated no-auth passed");
}
