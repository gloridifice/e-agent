//! Installed app-server; launch only through the isolated Node loopback driver.
use super::*;

pub(super) async fn run() {
    use PermissionLevel::*;
    let base = std::env::var("E_CODEX_LOOPBACK").unwrap();
    assert!(base
        .strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| port != 0));
    let home = std::path::PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
    assert!(
        home.ends_with("home")
            && home
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("e-codex-loopback-")
    );
    let workspace = home.with_file_name("work");
    fs::create_dir(&workspace).unwrap();
    let config = fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(config.contains(&format!("base_url = \"{base}/v1\"")));
    let limited = config.contains("sandbox_mode = \"read-only\"");
    let temp = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::new(temp.path().join("state")).unwrap();
    let (mut server, mut client) =
        start_shared_server(&endpoint, &temp.path().join("fixture.log")).await;
    let model = ModelSelection {
        provider: "offline".into(),
        model: "gpt-5.5".into(),
        reasoning_effort: None,
    };
    client
        .send(&ClientMessage::Attach {
            target: AttachTarget::NewCodex {
                cwd: Some(workspace),
                executable: Some(CodexFactory::locate_executable().unwrap()),
                route: Some(model.clone()),
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        control,
        permissions,
        cwd,
        ..
    } = shared_message(&mut client).await
    else {
        panic!("missing attachment")
    };
    assert_eq!(permissions.effective(), Manual);
    let mut binding = None;
    let mut serial = 0;
    let cases: &[_] = if limited {
        &[
            (Full, "extra"),
            (Full, "mcp"),
            (Full, "patch"),
            (Full, "overlay"),
            (Full, "grant"),
            (Manual, "deny"),
        ]
    } else if config.contains("approval_policy = \"never\"") {
        &[(Full, "blocked")]
    } else if config.contains("approval_policy = \"on-request\"") {
        &[(Manual, "manual"), (Full, "again")]
    } else {
        &[
            (Full, "write"),
            (Manual, "manual"),
            (Automatic, "automatic"),
            (Full, "again"),
        ]
    };
    for &(level, text) in cases {
        serial += 1;
        shared_children::request(
            &mut client,
            control,
            binding,
            serial,
            Action::SetSessionPermission { level: Some(level) },
            None,
        )
        .await;
        serial += 1;
        shared_children::request(
            &mut client,
            control,
            binding,
            serial,
            Action::Submit {
                text: text.into(),
                route: Route {
                    backend: BackendId::Codex,
                    model: Some(model.clone()),
                },
                delivery: PromptDelivery::Asap,
            },
            None,
        )
        .await;
        let mut running = false;
        let mut denied = false;
        loop {
            let ServerMessage::Update { update, .. } = shared_message(&mut client).await else {
                continue;
            };
            match update {
                Update::Binding(Some(current)) => {
                    assert_eq!(*binding.get_or_insert(current), current)
                }
                Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Running))) => {
                    running = true
                }
                Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)))
                    if running =>
                {
                    break
                }
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })) => {
                    assert!(
                        text == "deny" && !denied,
                        "unexpected controller approval for {text}"
                    );
                    serial += 1;
                    shared_children::request(
                        &mut client,
                        control,
                        binding,
                        serial,
                        Action::DecideApproval {
                            key: review.key,
                            decision: ApprovalDecision::Deny,
                        },
                        None,
                    )
                    .await;
                    denied = true;
                }
                _ => {}
            }
        }
        assert_eq!(denied, text == "deny");
        assert!(binding.is_some());
        let output = cwd.join(format!("{text}.txt"));
        if matches!(text, "write" | "again" | "extra" | "patch" | "overlay") {
            assert_eq!(fs::read_to_string(output).unwrap().trim(), "probe-ok");
        } else {
            assert!(!output.exists());
        }
        println!("session {}: {text} settled", level.name());
    }
    server.kill().await.unwrap();
}
