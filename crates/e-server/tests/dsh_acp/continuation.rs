use super::*;

struct Fixture {
    process: Child,
    output: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    config: Value,
}

impl Fixture {
    async fn launch() -> Self {
        let launcher = std::env::var_os("E_TEST_DSH_LAUNCHER").expect("set E_TEST_DSH_LAUNCHER");
        let python = std::env::var_os("E_TEST_DSH_PYTHON").unwrap_or_else(|| "python".into());
        let mut process = Command::new(python)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/probe-dsh-acp.py"))
            .arg(launcher)
            .arg("--serve-continuation-fixture")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut output = BufReader::new(process.stdout.take().unwrap()).lines();
        let config = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
        Self {
            process,
            output,
            config,
        }
    }

    async fn ask(&mut self, command: &str) -> Value {
        self.process
            .stdin
            .as_mut()
            .unwrap()
            .write_all(format!("{command}\n").as_bytes())
            .await
            .unwrap();
        serde_json::from_str(&self.output.next_line().await.unwrap().unwrap()).unwrap()
    }

    async fn stop(mut self) {
        drop(self.process.stdin.take());
        assert!(self.process.wait().await.unwrap().success());
    }
}

pub(super) async fn check(case: &str) {
    assert!(matches!(
        case,
        "default" | "read" | "clone" | "checksum" | "unknown" | "oversized" | "cancel"
    ));
    let root = tempfile::tempdir().unwrap();
    let mut fixture = Fixture::launch().await;
    let cwd = std::path::PathBuf::from(fixture.config["cwd"].as_str().unwrap());
    let (mut client, mut server) = Client::connect(
        root.path(),
        &cwd,
        Some(&fixture.config),
        Some(new_dsh(&cwd)),
    )
    .await;
    if case == "read" {
        fs::write(cwd.join("sample.txt"), "synthetic replay sample\n").unwrap();
        observed_read_turn(&mut client, root.path()).await;
    } else {
        let first = submit(&mut client, "probe-first", Some("off")).await;
        assert_eq!(client.reply(first).await, None);
        client.answer("reply probe-first").await;
        client.finish("end_turn").await;
    }
    let original = client.conversation.clone();
    stop_server(&mut server).await;
    let (old_id, sealed) = active(root.path(), &original).await;
    assert!(
        sealed,
        "settled first input did not publish a reusable DSH head"
    );
    let artifact = fs::read_dir(cwd.join("home/sessions"))
        .unwrap()
        .map(|project| {
            project
                .unwrap()
                .path()
                .join(&old_id)
                .join("session.v4.jsonl.zstd")
        })
        .find(|p| p.is_file())
        .expect("original native artifact");
    let before = fixture.ask("continuation-inputs").await;
    let turns_before = if case == "read" { 2 } else { 1 };
    assert_eq!(before.as_array().unwrap().len(), turns_before);
    match case {
        "clone" => {
            let original = cwd.join("saved-original.zstd");
            fs::rename(&artifact, &original).unwrap();
            fs::copy(original, &artifact).unwrap();
        }
        "checksum" => {
            let mut bytes = fs::read(&artifact).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            fs::write(&artifact, bytes).unwrap();
        }
        "unknown" => assert_eq!(fixture.ask("append-unknown-event").await, true),
        "oversized" => OpenOptions::new()
            .write(true)
            .open(&artifact)
            .unwrap()
            .set_len(8 * 1024 * 1024 + 1)
            .unwrap(),
        _ => {}
    }
    let saved = || AttachTarget::Existing {
        conversation: original.clone(),
        cursor: None,
    };
    let (mut client, mut server) =
        Client::connect(root.path(), &cwd, Some(&fixture.config), Some(saved())).await;
    assert_eq!(
        fixture.ask("continuation-inputs").await,
        before,
        "opening contacted the model"
    );

    if matches!(case, "unknown" | "oversized") {
        let input = client.submit("probe-second").await;
        assert_eq!(client.reply(input).await, None);
        client.receive_until(|m| matches!(m, ServerMessage::Update { update: Update::Failure(message), .. }
            if message.contains("DSH could not verify exclusive native continuation; no input was sent"))).await;
        assert!(client.binding.is_none());
        assert_eq!(
            fixture.ask("continuation-inputs").await,
            before,
            "unverified history authorized dispatch"
        );
        stop_server(&mut server).await;
        assert_eq!(active(root.path(), &original).await, (old_id, true));
    } else if case == "cancel" {
        let pending = submit(&mut client, "probe-cancel", Some("off")).await;
        assert_eq!(client.reply(pending).await, None);
        client.ready_prompt().await;
        assert_eq!(fixture.ask("wait-slow").await, true);
        let interrupt = client.act(Action::Interrupt).await;
        assert_eq!(client.reply(interrupt).await, None);
        let confirmed = client.finish_cancellation().await;
        assert!(client.binding.is_none());
        let inputs = fixture.ask("continuation-inputs").await;
        assert_eq!(inputs.as_array().unwrap().len(), 2);
        assert_eq!(inputs[1]["marker"], "probe-cancel");
        assert_eq!(inputs[1]["counts"], json!([2, 1, 0, 0, 0]));
        assert!(!inputs[1]["lastUser"]
            .as_str()
            .unwrap()
            .contains("<historical-reference>"));
        stop_server(&mut server).await;
        let (resumed_id, sealed) = active(root.path(), &original).await;
        assert_eq!(
            resumed_id, old_id,
            "cancellation did not run on a reused native session"
        );
        assert!(!sealed, "a cancelled send retained or republished a seal");
        if confirmed {
            let (mut client, mut server) =
                Client::connect(root.path(), &cwd, Some(&fixture.config), Some(saved())).await;
            let recovery = client.submit("probe-recovery").await;
            assert_eq!(client.reply(recovery).await, None);
            client.answer("reply probe-recovery").await;
            client.finish("end_turn").await;
            stop_server(&mut server).await;
            assert_ne!(active(root.path(), &original).await.0, old_id);
            let inputs = fixture.ask("continuation-inputs").await;
            assert_eq!(
                inputs.as_array().unwrap().len(),
                3,
                "retry or duplicate send after cancellation"
            );
            assert_eq!(inputs[2]["marker"], "probe-recovery");
        }
    } else {
        let second = submit(
            &mut client,
            "probe-second",
            if case == "read" { Some("off") } else { None },
        )
        .await;
        assert_eq!(client.reply(second).await, None);
        client.answer("reply probe-second").await;
        client.finish("end_turn").await;
        assert!(
            !client.inbox.iter().any(|m| match fact(m) {
                Some(TimelineFact::ToolSnapshot { .. }) => true,
                Some(TimelineFact::AssistantMessage { text, .. }) =>
                    text.contains("reply probe-first"),
                _ => false,
            }),
            "native history was replayed as new live events"
        );
        stop_server(&mut server).await;
        let (current, sealed) = active(root.path(), &original).await;
        assert!(sealed, "second turn failed to publish verified coverage");
        let all = fixture.ask("continuation-inputs").await;
        assert_eq!(all.as_array().unwrap().len(), turns_before + 1);
        let second = &all[turns_before];
        assert_eq!(second["marker"], "probe-second");
        assert_eq!(second["counts"], json!([2, 1, 1, 0, 0]));
        let latest = second["lastUser"].as_str().unwrap();
        let native = fixture.ask(&format!("persisted-inputs {current}")).await;
        let native = native.as_array().unwrap();
        let stored = native.last().unwrap().as_str().unwrap();
        if matches!(case, "clone" | "checksum") {
            assert_ne!(current, old_id, "an obsolete artifact was reused");
            assert_eq!(native.len(), 1);
            for context in [latest, stored] {
                assert_eq!(context.matches("<historical-reference>").count(), 1);
                assert_eq!(context.matches("reply probe-first").count(), 1);
            }
        } else {
            assert_eq!(current, old_id, "a verified native target was not reused");
            assert_eq!(native.len(), 2);
            assert_eq!(
                stored, "probe-second",
                "native input contained a history wrapper"
            );
            assert!(!latest.contains("probe-first") && !latest.contains("<historical-reference>"));
            if case == "read" {
                assert_eq!(
                    second["readIdCount"], 2,
                    "old read call/result not paired exactly once"
                );
                assert_eq!(
                    second["readResultCount"], 1,
                    "persisted read result missing or duplicated"
                );
            } else {
                assert_eq!(before[0]["thinking"]["type"], "disabled");
                assert_eq!(
                    second["thinking"]["type"], "enabled",
                    "explicit old effort survived native-default selection"
                );
            }
        }
    }
    fixture.stop().await;
    println!("Installed DSH ACP service continuation: {case} passed");
}

async fn submit(client: &mut Client, text: &str, effort: Option<&str>) -> u64 {
    client
        .act(Action::Submit {
            text: text.into(),
            route: Route {
                backend: BackendId::Dsh,
                model: Some(ModelSelection {
                    provider: "deepseek-official".into(),
                    model: "deepseek-v4-flash".into(),
                    reasoning_effort: effort.map(str::to_owned),
                }),
            },
            delivery: PromptDelivery::Asap,
        })
        .await
}

async fn active(root: &Path, id: &str) -> (String, bool) {
    let store = Store::open(Some(root.join("state"))).await.unwrap();
    let lease = store
        .acquire(ConversationId::parse(id).unwrap())
        .await
        .unwrap();
    let active = lease.info().await.unwrap().active_binding.unwrap();
    let sealed = lease
        .native_context_seal(active.clone())
        .await
        .unwrap()
        .is_some();
    let binding = lease
        .bindings()
        .await
        .unwrap()
        .into_iter()
        .find(|binding| binding.id == active)
        .unwrap();
    (binding.native.unwrap().source_id, sealed)
}
