use std::{env, fs, path::PathBuf, time::Duration};

use e_adapter_claude::ClaudeFactory;
use e_runtime::{
    agent::InteractionEvent, AgentEvent, AgentRequest, Binding, CommandEnvelope, ExecutionBoundary,
    LaunchPolicy, LaunchRequest, NativeContinuation, OperationId, ParentContinuity, PromptInput,
    RuntimeCommand, RuntimeErrorKind, RuntimeEventKind, RuntimeHandle,
};

#[test]
#[ignore = "requires the isolated installed-CLI loopback runner in tools/probe-claude-continuation.py"]
fn native_context_and_writer_fences() {
    let exe = PathBuf::from(env::var_os("EAGENT_CLAUDE_LOOPBACK_EXE").unwrap());
    let cwd = env::current_dir().unwrap();
    let config = PathBuf::from(env::var_os("CLAUDE_CONFIG_DIR").unwrap());
    let url = env::var("ANTHROPIC_BASE_URL").unwrap();
    let address: std::net::SocketAddrV4 = url.strip_prefix("http://").unwrap().parse().unwrap();
    assert!(address.ip().is_loopback());
    assert!(exe.is_absolute() && cwd.starts_with(config.parent().unwrap()));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(90), async {
                let open = |epoch, resume, guidance: &str| {
                    ClaudeFactory {
                        executable: Some(exe.clone()),
                    }
                    .open_shared_dispatch::<()>(
                        LaunchRequest {
                            binding: Binding { instance: 1, epoch },
                            cwd: cwd.clone(),
                            execution: ExecutionBoundary::Native,
                            policy: LaunchPolicy::NativeDefault,
                            continuation: None,
                            initial_route: None,
                            host_tools: vec![],
                            host_mcp: None,
                            system_guidance: vec![guidance.into()],
                        },
                        None,
                        Some(ParentContinuity { resume }),
                    )
                    .unwrap()
                };
                let guidance = "probe-old-guidance";
                let mut first = open(1, None, guidance);
                let native = ready(&mut first).await;
                let (first_seal, first_input) = turn(&mut first, "probe-old-input").await;
                let mut unsafe_restore = open(2, Some((native.clone(), first_seal)), guidance);
                match unsafe_restore.recv().await.unwrap().kind {
                    RuntimeEventKind::Error(error) => {
                        assert_eq!(error.kind, RuntimeErrorKind::Uncertain)
                    }
                    _ => panic!("active native writer must hold, not fall back"),
                }
                first.shutdown().await.unwrap();

                let mut incompatible =
                    open(3, Some((native.clone(), first_seal)), "probe-new-guidance");
                assert!(matches!(
                    incompatible.recv().await.unwrap().kind,
                    RuntimeEventKind::StaleContinuation
                ));
                incompatible.shutdown().await.unwrap();
                let mut second = open(4, Some((native.clone(), first_seal)), guidance);
                assert_eq!(ready(&mut second).await, native);
                let (second_seal, second_input) = turn(&mut second, "probe-new-input").await;
                assert_ne!(first_seal, second_seal);
                assert_ne!(first_input, second_input);
                second.shutdown().await.unwrap();
                println!(
                    "exact native UUID {}; new native request UUID {second_input}",
                    native.source_id
                );

                let path = fs::read_dir(config.join("projects"))
                    .unwrap()
                    .map(|project| {
                        project
                            .unwrap()
                            .path()
                            .join(format!("{}.jsonl", native.source_id))
                    })
                    .find(|path| path.is_file())
                    .expect("ordinary parent did not persist its native transcript");
                let mut transcript = fs::OpenOptions::new().append(true).open(&path).unwrap();
                use std::io::Write;
                writeln!(transcript, "{{\"type\":\"unexpected-record\"}}").unwrap();
                drop(transcript);
                let mut changed = open(5, Some((native.clone(), second_seal)), guidance);
                assert!(matches!(
                    changed.recv().await.unwrap().kind,
                    RuntimeEventKind::StaleContinuation
                ));
                changed.shutdown().await.unwrap();
                fs::remove_file(path).unwrap();
                let mut missing = open(6, Some((native, second_seal)), guidance);
                assert!(matches!(
                    missing.recv().await.unwrap().kind,
                    RuntimeEventKind::StaleContinuation
                ));
                missing.shutdown().await.unwrap();
            })
            .await
            .expect("Claude native continuation timed out");
        });
}

async fn ready(worker: &mut RuntimeHandle) -> NativeContinuation {
    let mut candidate = None;
    loop {
        match worker.recv().await.unwrap().kind {
            RuntimeEventKind::Continuation(value) => assert!(candidate.replace(value).is_none()),
            RuntimeEventKind::StaleContinuation => panic!("known native branch was rejected"),
            RuntimeEventKind::Ready(_) => {
                return candidate.expect("missing pre-ready continuation");
            }
            RuntimeEventKind::Error(e) => panic!("Claude readiness failed: {e}"),
            _ => (),
        }
    }
}

async fn turn(worker: &mut RuntimeHandle, text: &str) -> ([u8; 32], String) {
    let operation = OperationId(1);
    worker
        .command_sender()
        .try_send(CommandEnvelope {
            operation,
            command: RuntimeCommand::Agent(AgentRequest::Input {
                prompt: PromptInput::text(text),
            }),
        })
        .unwrap();
    let mut seal = None;
    let mut input = None;
    loop {
        match worker.recv().await.unwrap().kind {
            RuntimeEventKind::Operations(batch) => {
                for fact in batch.facts {
                    match fact.fact.as_evidence() {
                        Some(RuntimeEventKind::NativeContextSeal(value)) => {
                            assert_eq!(fact.key.unwrap().operation, operation);
                            assert!(seal.replace(*value).is_none());
                        }
                        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::PromptAdmission { request_id, .. },
                        ))) => {
                            assert!(input.replace(request_id.clone()).is_none());
                        }
                        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::PromptSettlement {
                                confirmed: true, ..
                            },
                        ))) => {
                            return (
                                seal.expect("missing pre-settlement native seal"),
                                input.unwrap(),
                            );
                        }
                        _ => (),
                    }
                }
            }
            RuntimeEventKind::Error(e) => panic!("Claude turn failed: {e}"),
            _ => (),
        }
    }
}
