use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use e_runtime::{
    agent::{
        AgentStatus, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent, TimelineFact,
    },
    local_ipc::{Connection, Endpoint},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachTarget, ClientMessage, Control, HistoryFact, Route, ServerMessage,
        SubmissionPhase, Update, WorkspaceTrustKey, WorkspaceTrustReview,
    },
    AgentEvent, AgentLifecycle, AgentRegistry, ApprovalDecision, BackendId, Binding,
    RuntimeErrorKind,
};
use e_server::storage::{Inspection, WorkspaceMaintenance};
use serde_json::{json, Value};
use tokio::process::{Child, Command};

#[path = "cursor_native/continuation.rs"]
mod continuation;

const SESSION: &str = "fixture-cursor";
const MODEL: &str = "fixture-fast";
const ATTEMPT: &str = "E_TEST_CURSOR_MODEL_ATTEMPT";
const NATIVE_CONFIG: &str = r#"{"version":1}"#;
const TOOL: &str = "opaque native tool key";
const WAIT: Duration = Duration::from_secs(30);

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut first = args.next();
    if first.as_deref().is_some_and(|arg| {
        Path::new(arg)
            .file_name()
            .is_some_and(|name| name == "index.js")
    }) {
        assert_eq!(
            std::env::var("CURSOR_INVOKED_AS").as_deref(),
            Ok("cursor-agent")
        );
        first = args.next();
    }
    match first.as_deref() {
        Some("--desktop-discovery") => desktop_discovery().await?,
        Some("--native-model-readback") => native_model_readback().await?,
        Some("--probe") => {
            assert_eq!(
                std::env::var_os("EAGENT_CURSOR_EXECUTABLE"),
                Some(std::env::current_exe()?.into_os_string())
            );
            probe().await?;
        }
        Some("--list-models") => panic!("the human-readable listing is not an ACP model catalog"),
        Some("acp") if std::env::var_os(ATTEMPT).is_some() => fixture_discovery()?,
        Some("acp") if Path::new("cursor-native-reuse").is_file() => continuation::fixture(),
        Some("acp") => fixture(false),
        Some("--trust") => {
            assert_eq!(args.collect::<Vec<_>>(), ["acp"]);
            fixture(true);
        }
        Some("--workspace-trust") => {
            workspace_trust_suite().await?;
        }
        Some("--cold-reopen") => {
            complete_conversation().await?;
            failure(std::env::current_exe()?, Failure::Auth, true).await?;
            println!("ok: cold Cursor handoff, trust refusal and signed-out peer");
        }
        Some("--full-access") => full_access_reviews().await?,
        Some("--native-reuse") => continuation::service().await?,
        Some("app-server") => codex_fixture(),
        Some("descendant") => loop {
            std::thread::park()
        },
        Some("--native-unauthenticated") => {
            let path = std::env::var_os("EAGENT_CURSOR_PROBE_EXECUTABLE")
                .expect("isolated official Cursor launcher");
            failure(PathBuf::from(path), Failure::Auth, false).await?;
            println!("official Cursor via e-server: missing authentication verified");
        }
        Some(flag) => panic!("unknown Cursor scenario: {flag}"),
        None => {
            desktop_discovery().await?;
            complete_conversation().await?;
            println!("ok: owned multi-turn, stream, tools, approval, route, cancel, cleanup, history reopen, two-way handoff");
            workspace_trust_suite().await?;
            continuation::service().await?;
            full_access_reviews().await?;
            let fixture = std::env::current_exe()?;
            failure(fixture.clone(), Failure::Auth, true).await?;
            failure(fixture.clone(), Failure::Version, true).await?;
            failure(fixture.clone(), Failure::WrongModel, true).await?;
            failure(fixture.clone(), Failure::WrongEffort, true).await?;
            failure(
                fixture.with_file_name("nonexistent-cursor.exe"),
                Failure::Missing,
                true,
            )
            .await?;
            uncertain(&fixture).await?;
            diagnostic(&fixture).await?;
            println!("ok: auth, incompatible ACP, rejected model, missing CLI, open and detached tools, diagnostic redaction, direct continuation without replay");
            let root = tempfile::tempdir()?;
            let help = packaged_command(env!("CARGO_BIN_EXE_e"), root.path())?;
            let out = isolate(help, root.path())?
                .args(["cursor", "--help"])
                .output()
                .await?;
            assert!(
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains("e cursor")
            );
            println!("ok: CLI cursor alias");
        }
    }
    Ok(())
}

async fn desktop_discovery() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let executable = std::env::current_exe()?;
    let status = isolate(Command::new(&executable), root.path())?
        .current_dir(root.path())
        .env("EAGENT_CURSOR_EXECUTABLE", &executable)
        .env(ATTEMPT, root.path().join("attempt"))
        .arg("--probe")
        .status()
        .await?;
    assert!(status.success());
    println!("ok: bounded desktop discovery, manual retry and automatic recovery");
    Ok(())
}

async fn probe() -> anyhow::Result<()> {
    let mut agents = AgentRegistry::default();
    for id in BackendId::ALL {
        agents.set(id, id == BackendId::Cursor);
    }
    let cwd = tempfile::tempdir()?;
    let attempt = PathBuf::from(std::env::var_os(ATTEMPT).unwrap());
    let config =
        PathBuf::from(std::env::var_os("CURSOR_CONFIG_DIR").unwrap()).join("cli-config.json");
    fs::write(&config, NATIVE_CONFIG)?;
    fs::write(&attempt, "0")?;
    let mut probes =
        e_server::model_probes::ModelProbes::for_desktop(&agents, cwd.path().to_owned());
    let (id, result) = tokio::time::timeout(WAIT, probes.next()).await?.unwrap();
    assert_eq!(id, BackendId::Cursor);
    assert_eq!(result.unwrap_err().kind, RuntimeErrorKind::Transport);
    assert_eq!(fs::read_to_string(&attempt)?, "4");
    assert!(!probes.pending(id));

    // The first metadata read after manual retry also fails. The next must recover automatically.
    probes.register(id);
    let (id, result) = tokio::time::timeout(WAIT, probes.next()).await?.unwrap();
    assert_eq!(id, BackendId::Cursor);
    let directory = result.unwrap();
    let compound = directory[0]
        .models
        .iter()
        .find(|m| m.id == "fixture-default")
        .unwrap();
    assert!(
        compound.reasoning.is_none(),
        "a toggle and an effort cannot be represented as one reasoning value"
    );
    let model = directory[0].models.iter().find(|m| m.id == MODEL).unwrap();
    let reasoning = model.reasoning.as_ref().unwrap();
    assert_eq!(reasoning.default_effort.as_deref(), Some("medium"));
    assert_eq!(
        reasoning
            .efforts
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["none", "medium"]
    );
    assert_eq!(fs::read_to_string(&attempt)?, "6");
    assert_eq!(fs::read_to_string(config)?, NATIVE_CONFIG);
    Ok(())
}

fn fixture_discovery() -> anyhow::Result<()> {
    let counter = PathBuf::from(std::env::var_os(ATTEMPT).unwrap());
    let attempt = fs::read_to_string(&counter)?.parse::<u32>()? + 1;
    fs::write(counter, attempt.to_string())?;
    if attempt <= 5 {
        std::process::exit(1);
    }
    assert_eq!(std::env::var("NO_OPEN_BROWSER").as_deref(), Ok("1"));
    let config =
        PathBuf::from(std::env::var_os("CURSOR_CONFIG_DIR").unwrap()).join("cli-config.json");
    assert_eq!(fs::read_to_string(&config)?, NATIVE_CONFIG);
    fs::write(config, "peer preference update")?;
    let mut initialized = false;
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line?)?;
        match msg["method"].as_str() {
            Some("initialize") if !initialized => {
                initialized = true;
                initialize_cursor(&msg, 1, false);
            }
            Some("cursor/list_available_models") if initialized => {
                result(&msg["id"], model_metadata());
            }
            method => panic!("unexpected detached Cursor ACP method: {method:?}"),
        }
    }
    Ok(())
}

async fn native_model_readback() -> anyhow::Result<()> {
    use e_runtime::{
        agent::CatalogEvent, AgentRequest, CommandEnvelope, LaunchPolicy, OperationId,
        RuntimeCommand, RuntimeEventKind,
    };
    use e_server::delegation::NativeLaunch;

    let cwd = PathBuf::from(
        std::env::var_os("EAGENT_CURSOR_PROBE_WORKSPACE")
            .expect("use an already-trusted, disposable Cursor workspace"),
    )
    .canonicalize()?;
    let model = std::env::var("EAGENT_CURSOR_PROBE_MODEL").unwrap_or_else(|_| "gpt-6-luna".into());
    let mut agents = AgentRegistry::default();
    for id in BackendId::ALL {
        agents.set(id, id == BackendId::Cursor);
    }
    let mut probes = e_server::model_probes::ModelProbes::for_desktop(&agents, cwd.clone());
    let (backend, directory) = tokio::time::timeout(WAIT, probes.next()).await?.unwrap();
    assert_eq!(backend, BackendId::Cursor);
    let reasoning = directory?
        .into_iter()
        .flat_map(|p| p.models)
        .find(|m| m.id == model)
        .and_then(|m| m.reasoning)
        .expect("expected a separately configurable native model");
    for value in ["none", "medium"] {
        assert!(
            reasoning.efforts.iter().any(|effort| effort.id == value),
            "Cursor metadata did not offer {value}"
        );
    }

    let mut selection = ModelSelection {
        provider: "cursor".into(),
        model: model.clone(),
        reasoning_effort: Some("none".into()),
    };
    let mut worker = NativeLaunch::defaults(BackendId::Cursor, cwd).open(
        Binding {
            instance: 1,
            epoch: 1,
        },
        None,
        Some(selection.clone()),
        LaunchPolicy::NativeDefault,
        None,
        vec![],
    )?;
    let readback = tokio::time::timeout(WAIT, async {
        let operation = OperationId(1);
        let mut confirmed_initial = false;
        while let Some(event) = worker.recv().await {
            match event.kind {
                RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                    current,
                    ..
                })) => {
                    assert_eq!(current.as_ref(), Some(&selection));
                    confirmed_initial = true;
                }
                RuntimeEventKind::Operations(batch) => {
                    for item in batch.facts {
                        if item.key.is_some_and(|key| key.operation == operation) {
                            match item.fact {
                                e_runtime::operation::Fact::RouteConfirmed(current) => {
                                    assert_eq!(current, selection);
                                    return Ok(());
                                }
                                e_runtime::operation::Fact::Refused(reason) => {
                                    anyhow::bail!("Cursor route refused: {reason:?}")
                                }
                                _ => (),
                            }
                        }
                    }
                }
                RuntimeEventKind::Ready(_) => {
                    assert!(confirmed_initial);
                    selection.reasoning_effort = Some("medium".into());
                    worker.command_sender().try_send(CommandEnvelope {
                        operation,
                        command: RuntimeCommand::Agent(AgentRequest::ModelSet {
                            provider: selection.provider.clone(),
                            model: selection.model.clone(),
                            reasoning_effort: selection.reasoning_effort.clone(),
                        }),
                    })?;
                }
                RuntimeEventKind::WorkspaceTrustRequired => {
                    anyhow::bail!("the supplied workspace is not trusted; no trust was granted")
                }
                RuntimeEventKind::Error(error) => return Err(error.into()),
                _ => (),
            }
        }
        anyhow::bail!("Cursor stopped without a correlated model readback")
    })
    .await;
    worker.shutdown().await?;
    readback??;
    println!("ok: installed Cursor ACP metadata and exact {model} / none then medium readback, without prompts");
    Ok(())
}

fn packaged_command(bin: &str, root: &Path) -> io::Result<Command> {
    let source = Path::new(bin);
    let dest = root.join(source.file_name().unwrap());
    fs::copy(source, &dest)?;
    Ok(Command::new(dest))
}

fn isolate(mut child: Command, root: &Path) -> io::Result<Command> {
    child.env_clear();
    for key in [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "ComSpec",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Some(value) = std::env::var_os(key) {
            child.env(key, value);
        }
    }
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "TEMP",
        "TMP",
        "CURSOR_CONFIG_DIR",
        "EAGENT_CONFIG_DIR",
    ] {
        let dir = root.join(key);
        fs::create_dir_all(&dir)?;
        child.env(key, dir);
    }
    child
        .env("NODE_DISABLE_COMPILE_CACHE", "1")
        .env("DO_NOT_TRACK", "1");
    Ok(child)
}

struct Service {
    endpoint: Endpoint,
    process: Child,
}

impl Service {
    fn start(root: &Path, executable: &Path) -> anyhow::Result<Self> {
        let endpoint = Endpoint::new(root.join("state"))?;
        let child = packaged_command(env!("CARGO_BIN_EXE_e-server"), root)?;
        let process = isolate(child, root)?
            .arg("--state-dir")
            .arg(endpoint.state_dir())
            .env("EAGENT_CURSOR_EXECUTABLE", executable)
            .env("EAGENT_CODEX_EXECUTABLE", std::env::current_exe()?)
            .kill_on_drop(true)
            .spawn()?;
        Ok(Self { endpoint, process })
    }

    async fn connect(&mut self, target: AttachTarget) -> anyhow::Result<Peer> {
        let (peer, control, backend) = self.subscribe(target).await?;
        assert_eq!(backend, BackendId::Cursor);
        assert!(control.controller && peer.binding.is_none());
        Ok(peer)
    }

    async fn subscribe(
        &mut self,
        target: AttachTarget,
    ) -> anyhow::Result<(Peer, Control, BackendId)> {
        let mut connection = tokio::time::timeout(WAIT, async {
            loop {
                anyhow::ensure!(
                    self.process.try_wait()?.is_none(),
                    "e-server exited before attaching"
                );
                if let Ok(client) = self.endpoint.connect().await {
                    break Ok::<_, anyhow::Error>(client);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        connection.send(&ClientMessage::Attach { target }).await?;
        let ServerMessage::Attached {
            backend,
            control,
            binding,
            conversation,
            ..
        } = recv(&mut connection).await
        else {
            panic!("expected a shared conversation")
        };
        Ok((
            Peer {
                connection,
                generation: control.generation,
                conversation,
                id: 0,
                binding,
            },
            control,
            backend,
        ))
    }
}

struct Peer {
    connection: Connection,
    generation: u64,
    conversation: String,
    id: u64,
    binding: Option<Binding>,
}

impl Peer {
    async fn act(&mut self, action: Action) -> u64 {
        self.id += 1;
        self.connection
            .send(&ClientMessage::Act {
                generation: self.generation,
                id: self.id,
                binding: self.binding,
                action,
            })
            .await
            .unwrap();
        self.id
    }

    async fn submit(&mut self, text: &str, model: Option<&str>) -> u64 {
        self.act(Action::Submit {
            text: text.into(),
            route: route(model),
            delivery: PromptDelivery::AfterTurn,
        })
        .await
    }

    async fn submit_effort(&mut self, text: &str, effort: &str) -> u64 {
        self.act(Action::Submit {
            text: text.into(),
            route: effort_route(effort),
            delivery: PromptDelivery::AfterTurn,
        })
        .await
    }

    async fn trust(&mut self, key: WorkspaceTrustKey, trust: bool) -> u64 {
        self.act(Action::DecideWorkspaceTrust { key, trust }).await
    }

    async fn trust_review(&mut self, cwd: &Path) -> WorkspaceTrustReview {
        let ServerMessage::WorkspaceTrustRequired { review } = self
            .until(|message| matches!(message, ServerMessage::WorkspaceTrustRequired { .. }))
            .await
        else {
            unreachable!()
        };
        assert_eq!(
            Path::new(&review.workspace).canonicalize().unwrap(),
            cwd.canonicalize().unwrap()
        );
        assert_eq!(review.source, self.binding);
        assert_eq!(review.generation, self.generation);
        for marker in ["native-pid", "descendant-pid"] {
            assert!(!process_alive(
                fs::read_to_string(cwd.join(marker))
                    .unwrap()
                    .parse()
                    .unwrap()
            ));
        }
        review
    }

    async fn next(&mut self) -> ServerMessage {
        let message = recv(&mut self.connection).await;
        match &message {
            ServerMessage::Update {
                update: Update::Binding(binding),
                ..
            } => self.binding = *binding,
            ServerMessage::Update {
                update: Update::Control(control),
                ..
            } => self.generation = control.generation,
            ServerMessage::Error { message } => panic!("IPC error: {message}"),
            _ => (),
        }
        message
    }

    async fn until(&mut self, predicate: impl Fn(&ServerMessage) -> bool) -> ServerMessage {
        loop {
            let message = self.next().await;
            if predicate(&message) {
                return message;
            }
            if let ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } = message
            {
                panic!("unexpected service failure: {message}");
            }
        }
    }

    async fn ack(&mut self, request: u64, success: bool) {
        let ServerMessage::Reply { error, .. } = self
            .until(|m| matches!(m, ServerMessage::Reply { id, .. } if *id == request))
            .await
        else {
            unreachable!()
        };
        assert_eq!(error.is_none(), success, "IPC reply: {error:?}");
    }

    async fn approval(&mut self) -> e_runtime::ApprovalKey {
        let message = self
            .until(|m| {
                matches!(
                    m,
                    ServerMessage::Update {
                        update: Update::Agent(AgentEvent::Interaction(
                            InteractionEvent::Approval { .. }
                        )),
                        ..
                    }
                )
            })
            .await;
        let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })),
            ..
        } = message
        else {
            panic!("missing owned approval review")
        };
        assert_eq!(Some(review.key.binding), self.binding);
        assert_eq!(review.fields[0].value, "echo synthetic");
        review.key
    }

    async fn finish(&mut self, expected: &str) {
        let mut turn_end = None;
        let mut settled = false;
        loop {
            match self.next().await {
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                    ..
                } => {
                    if let TimelineFact::TurnEnd { reason, .. } = record.fact {
                        turn_end = reason;
                    }
                }
                ServerMessage::Update {
                    update:
                        Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                            confirmed,
                            ..
                        })),
                    ..
                } => settled = confirmed,
                ServerMessage::Update {
                    update:
                        Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))),
                    ..
                } => break,
                ServerMessage::Update {
                    update: Update::Failure(message),
                    ..
                } => panic!("{message}"),
                _ => (),
            }
        }
        assert_eq!(turn_end.as_deref(), Some(expected));
        assert!(settled, "idle did not have prior correlated settlement");
    }
}

async fn recv(connection: &mut Connection) -> ServerMessage {
    tokio::time::timeout(WAIT, connection.recv())
        .await
        .expect("IPC timeout")
        .unwrap()
        .expect("IPC disconnected")
}

fn route(model: Option<&str>) -> Route {
    Route {
        backend: BackendId::Cursor,
        model: model.map(|id| ModelSelection {
            provider: "cursor".into(),
            model: id.into(),
            reasoning_effort: None,
        }),
    }
}

fn existing(id: &str) -> AttachTarget {
    AttachTarget::Existing {
        conversation: id.into(),
        cursor: None,
    }
}

async fn complete_conversation() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let state = Some(root.join("state"));
    let cwd = root.join("ordinary-workspace");
    fs::create_dir(&cwd)?;
    let executable = std::env::current_exe()?;
    let mut service = Service::start(root, &executable)?;
    let native_config = root.join("CURSOR_CONFIG_DIR/cli-config.json");
    fs::write(&native_config, NATIVE_CONFIG)?;
    fs::write(cwd.join("ignore-http-mcp"), [])?;
    let mut peer = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        })
        .await?;
    let id = peer.conversation.clone();
    peer.until(|m| matches!(m, ServerMessage::History { .. }))
        .await;
    assert!(
        !cwd.join("native-pid").exists(),
        "read/open started a worker"
    );
    let req = peer
        .act(Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Automatic),
        })
        .await;
    peer.ack(req, true).await;
    let req = peer.submit("remember synthetic orange", None).await;
    peer.ack(req, true).await;
    let mut streamed = String::new();
    loop {
        if let ServerMessage::Update {
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            ..
        } = peer.next().await
        {
            match record.fact {
                TimelineFact::AssistantChunk {
                    text, reasoning, ..
                } => {
                    assert!(text.is_empty(), "thought must precede the answer");
                    streamed.push_str(&reasoning);
                }
                TimelineFact::AssistantMessage {
                    text, reasoning, ..
                } => {
                    assert!(text.is_empty());
                    assert_eq!(streamed, "Checking context");
                    assert_eq!(reasoning, streamed);
                    break;
                }
                _ => (),
            }
        }
    }
    let first = peer.until(|m| matches!(m, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. } if matches!(record.fact, TimelineFact::AssistantChunk { .. }))).await;
    assert!(
        matches!(first, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. } if matches!(&record.fact, TimelineFact::AssistantChunk { text, .. } if text == "Before "))
    );
    peer.until(|m| matches!(m, ServerMessage::Update { update: Update::Notice(message), .. } if message.contains("automatically declined") && !message.contains("secret"))).await;
    let key = peer.approval().await;
    let req = peer
        .act(Action::DecideApproval {
            key: key.clone(),
            decision: ApprovalDecision::Approve,
        })
        .await;
    peer.ack(req, true).await;
    peer.until(|m| {
        matches!(
            m,
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Interaction(
                    InteractionEvent::ApprovalWithdrawn { .. }
                )),
                ..
            }
        )
    })
    .await;
    peer.finish("end_turn").await;
    let previous = key;
    let original = peer.binding.unwrap();

    let req = peer.submit_effort("recall synthetic color", "none").await;
    peer.ack(req, true).await;
    let key = peer.approval().await;
    assert_ne!(key, previous);
    let stale = peer
        .act(Action::DecideApproval {
            key: previous,
            decision: ApprovalDecision::Approve,
        })
        .await;
    peer.ack(stale, false).await;
    let req = peer
        .act(Action::DecideApproval {
            key,
            decision: ApprovalDecision::Deny,
        })
        .await;
    peer.ack(req, true).await;
    peer.finish("end_turn").await;
    assert_eq!(peer.binding, Some(original));
    assert_eq!(
        fs::read_to_string(cwd.join("decisions"))?,
        "onetime\nreject\n"
    );
    assert_eq!(fs::read_to_string(cwd.join("model"))?, MODEL);
    assert_eq!(fs::read_to_string(cwd.join("effort"))?, "none");
    assert_eq!(fs::read_to_string(&native_config)?, NATIVE_CONFIG);
    let req = peer
        .act(Action::AnswerQuestions {
            session_id: SESSION.into(),
            request_id: "not-native".into(),
            answers: Vec::new(),
        })
        .await;
    peer.ack(req, false).await;

    let req = peer.submit("stop synthetic turn", Some(MODEL)).await;
    peer.ack(req, true).await;
    peer.until(|m| matches!(m, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), .. } if matches!(&record.fact, TimelineFact::AssistantChunk { text, .. } if text == "Pending stop"))).await;
    let req = peer.act(Action::Interrupt).await;
    peer.ack(req, true).await;
    let queued = peer.submit_effort("after stop", "medium").await;
    peer.ack(queued, true).await;
    wait_file(&cwd.join("cancel-seen")).await;
    assert_eq!(fs::read_to_string(cwd.join("prompts"))?.lines().count(), 3);
    fs::write(cwd.join("release-stop"), [])?;
    peer.finish("cancelled").await;
    let retired = peer.approval().await;
    peer.until(|m| matches!(m, ServerMessage::Update {update: Update::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })), ..} if key == &retired)).await;
    let stale = peer
        .act(Action::DecideApproval {
            key: retired,
            decision: ApprovalDecision::Approve,
        })
        .await;
    peer.ack(stale, false).await;
    fs::write(cwd.join("checked-withdrawal"), [])?;
    peer.finish("end_turn").await;
    assert_eq!(fs::read_to_string(cwd.join("effort"))?, "medium");
    assert_eq!(
        fs::read_to_string(cwd.join("prompts"))?,
        "remember synthetic orange\nrecall synthetic color\nstop synthetic turn\nafter stop\n"
    );
    peer.connection.send(&ClientMessage::Detach).await?;
    drop(peer);
    assert!(
        tokio::time::timeout(Duration::from_secs(45), service.process.wait())
            .await??
            .success()
    );
    assert_cleanup(&cwd).await;

    let mut service = Service::start(root, &executable)?;
    let mut reopened = service.connect(existing(&id)).await?;
    let mut entries = Vec::new();
    loop {
        let ServerMessage::History {
            before,
            entries: page,
        } = reopened
            .until(|m| matches!(m, ServerMessage::History { .. }))
            .await
        else {
            unreachable!()
        };
        entries.extend(page);
        let Some(before) = before else { break };
        reopened
            .connection
            .send(&ClientMessage::Older { before })
            .await?;
    }
    assert!(entries
        .iter()
        .any(|e| matches!(&e.fact, HistoryFact::Assistant { text, .. } if text == "Before ")));
    assert!(entries
        .iter()
        .any(|e| matches!(&e.fact, HistoryFact::Assistant { text, .. } if text == "after tool")));
    assert_eq!(entries.iter().filter(|e| matches!(&e.fact, HistoryFact::Assistant { text, .. } if text == "remembered: synthetic orange")).count(), 1);
    assert!(entries.iter().any(|entry| matches!(&entry.fact, HistoryFact::Assistant { text, .. } if text.ends_with("🦀After cancellation\n\nError: 示例"))));
    assert_eq!(
        entries
            .iter()
            .filter(
                |entry| matches!(&entry.fact, HistoryFact::Notice(text) if text == "Interrupted")
            )
            .count(),
        1
    );
    for status in [
        e_runtime::shared_session::ToolStatus::Completed,
        e_runtime::shared_session::ToolStatus::Failed,
    ] {
        assert!(entries.iter().any(|entry| matches!(&entry.fact,
            HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. } if facts.status == status)));
    }
    assert!(
        entries.iter().any(|entry| matches!(&entry.fact,
        HistoryFact::Tool { facts, .. } | HistoryFact::ToolSnapshot { facts, .. }
            if facts.operation == Some(e_runtime::tool_observation::Operation::Custom)
                && facts.shell.is_none() && facts.operand.is_none()
                && facts.status == e_runtime::shared_session::ToolStatus::Failed)),
        "an explicitly named MCP tool is not a command, even after sparse execute updates"
    );
    let inspection = Inspection::new(state);
    let used = inspection
        .last_used_model()
        .await?
        .expect("last admitted model");
    assert_eq!(
        (used.backend, used.model.as_str()),
        (BackendId::Cursor, MODEL)
    );
    assert!(inspection
        .detached_model_catalogs()
        .await?
        .iter()
        .any(|(id, providers)| *id == BackendId::Cursor
            && providers
                .iter()
                .flat_map(|p| &p.models)
                .any(|model| model.id == MODEL)));
    assert_eq!(
        fs::read_to_string(cwd.join("launches"))?,
        "ordinary\n",
        "opening history launched a worker"
    );
    let req = reopened
        .submit("fresh binding with application history", None)
        .await;
    reopened.ack(req, true).await;
    reopened.finish("end_turn").await;
    assert!(reopened.binding.is_some());
    assert_eq!(
        fs::read_to_string(cwd.join("launches"))?,
        "ordinary\nordinary\n"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("prompts"))?,
        "remember synthetic orange\nrecall synthetic color\nstop synthetic turn\nafter stop\nfresh binding with application history\n"
    );
    let profiles = fs::read_to_string(cwd.join("preference-snapshots"))?;
    let [old, new]: [&str; 2] = profiles.lines().collect::<Vec<_>>().try_into().unwrap();
    assert_ne!(old, new);
    assert!(
        !Path::new(old).exists(),
        "retired preference snapshot leaked"
    );
    assert_eq!(fs::read_to_string(&native_config)?, NATIVE_CONFIG);

    let reset = reopened
        .act(Action::SetSessionPermission { level: None })
        .await;
    reopened.ack(reset, true).await;
    let before_switch = reopened.binding;
    let request = reopened
        .act(Action::Submit {
            text: "switch to Codex fixture".into(),
            route: Route {
                backend: BackendId::Codex,
                model: None,
            },
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    reopened.ack(request, true).await;
    reopened.finish("completed").await;
    assert_ne!(before_switch, reopened.binding);
    assert!(cwd.join("codex-handoff").exists());

    let codex = reopened.binding;
    fs::write(cwd.join("requires-trust"), "correct")?;
    let request = reopened.submit("return to Cursor", None).await;
    reopened.ack(request, true).await;
    let stopped = reopened.trust_review(&cwd).await;
    let request = reopened.act(Action::StopAll).await;
    reopened.ack(request, true).await;
    let stale = reopened.trust(stopped.key, true).await;
    reopened.ack(stale, false).await;
    assert_eq!(reopened.binding, codex);
    assert!(!cwd.join("simulated-trust").exists());
    let request = reopened.submit("return to Cursor", None).await;
    reopened.ack(request, true).await;
    let denied = reopened.trust_review(&cwd).await;
    let request = reopened.trust(denied.key, false).await;
    reopened.ack(request, true).await;
    assert_eq!(reopened.binding, codex);
    assert!(!cwd.join("cursor-handoff").exists());
    let request = reopened.submit("return to Cursor", None).await;
    reopened.ack(request, true).await;
    let review = reopened.trust_review(&cwd).await;
    assert_ne!(review.key, denied.key);
    assert!(process_alive(
        fs::read_to_string(cwd.join("codex-pid"))?.parse()?
    ));
    assert_eq!(reopened.binding, codex);
    assert!(!cwd.join("cursor-handoff").exists());
    let request = reopened.trust(review.key, true).await;
    reopened.ack(request, true).await;
    reopened.finish("end_turn").await;
    assert_eq!(reopened.binding, Some(review.key.candidate));
    assert_eq!(
        fs::read_to_string(cwd.join("launches"))?
            .matches("trust\n")
            .count(),
        1
    );
    assert_eq!(
        fs::read_to_string(cwd.join("prompts"))?
            .matches("return to Cursor\n")
            .count(),
        1
    );
    assert_ne!(codex, reopened.binding);
    assert!(cwd.join("cursor-handoff").exists());
    reopened.connection.send(&ClientMessage::Detach).await?;
    drop(reopened);
    assert!(
        tokio::time::timeout(Duration::from_secs(45), service.process.wait())
            .await??
            .success()
    );
    assert_cleanup(&cwd).await;
    Ok(())
}

async fn full_access_reviews() -> anyhow::Result<()> {
    use e_runtime::PermissionLevel::{Full, Manual};

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd)?;
    let mut service = Service::start(root, &std::env::current_exe()?)?;
    let mut peer = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        })
        .await?;
    let req = peer
        .act(Action::SetSessionPermission {
            level: Some(Manual),
        })
        .await;
    peer.ack(req, true).await;
    let req = peer.submit("full permission broker", None).await;
    peer.ack(req, true).await;
    let pending = peer.approval().await;
    peer.until(|m| matches!(m, ServerMessage::Update { update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(row))), .. } if matches!(&row.fact, TimelineFact::AssistantChunk { text, .. } if text == "Queued callback updated"))).await;
    let req = peer
        .act(Action::SetSessionPermission { level: Some(Full) })
        .await;
    peer.ack(req, true).await;
    peer.finish("end_turn").await;
    assert_eq!(peer.binding, Some(pending.binding));
    assert_eq!(
        fs::read_to_string(cwd.join("prompts"))?,
        "full permission broker\n"
    );
    assert_eq!(fs::read_to_string(cwd.join("launches"))?, "ordinary\n");
    peer.connection.send(&ClientMessage::Detach).await?;
    drop(peer);
    assert_cleanup(&cwd).await;
    service.process.kill().await?;
    Ok(())
}

async fn workspace_trust_suite() -> anyhow::Result<()> {
    let executable = std::env::current_exe()?;
    failure(executable.clone(), Failure::GenericInvalid, true).await?;
    failure(executable.clone(), Failure::ForeignWorkspace, true).await?;
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cwd = root.join("长目录 with spaces").join("路".repeat(55));
    fs::create_dir_all(&cwd)?;
    fs::write(cwd.join("requires-trust"), "correct")?;
    let mut service = Service::start(root, &executable)?;
    let target = || AttachTarget::NewCursor {
        cwd: Some(cwd.clone()),
        executable: None,
        route: None,
    };
    let mut peer = service.connect(target()).await?;
    let manual = peer
        .act(Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Manual),
        })
        .await;
    peer.ack(manual, true).await;
    let request = peer.submit("verified workspace prompt", None).await;
    peer.ack(request, true).await;
    let first = peer.trust_review(&cwd).await;
    // Suspend longer than the ordinary readiness budget with no native process.
    assert!(tokio::time::timeout(
        Duration::from_secs(31),
        peer.connection.recv::<ServerMessage>()
    )
    .await
    .is_err());
    let edited = peer
        .act(Action::EditQueuedPrompt {
            submission: first.key.submission,
            expected: "verified workspace prompt".into(),
            text: "changed after review".into(),
        })
        .await;
    peer.ack(edited, false).await;
    let deny = peer.trust(first.key, false).await;
    peer.until(
        |m| matches!(m, ServerMessage::WorkspaceTrustWithdrawn { key } if *key == first.key),
    )
    .await;
    peer.until(|m| matches!(m, ServerMessage::Update { update: Update::Submissions(rows), .. } if rows.iter().any(|entry| entry.id == first.key.submission && entry.phase == SubmissionPhase::Failed && entry.text == "verified workspace prompt"))).await;
    peer.ack(deny, true).await;
    assert!(!cwd.join("prompts").exists());
    assert_eq!(fs::read_to_string(cwd.join("launches"))?, "ordinary\n");

    let request = peer.submit("verified workspace prompt", Some(MODEL)).await;
    peer.ack(request, true).await;
    let second = peer.trust_review(&cwd).await;
    let stale = peer.trust(first.key, true).await;
    peer.ack(stale, false).await;
    let allow = peer.trust(second.key, true).await;
    peer.ack(allow, true).await;
    peer.finish("end_turn").await;
    assert_eq!(peer.binding, Some(second.key.candidate));
    assert_eq!(fs::read_to_string(cwd.join("model"))?, MODEL);
    assert_eq!(
        fs::read_to_string(cwd.join("launches"))?,
        "ordinary\nordinary\ntrust\n"
    );
    assert_eq!(
        fs::read_to_string(cwd.join("prompts"))?,
        "verified workspace prompt\n"
    );
    let mut next = service.connect(target()).await?;
    let request = next.submit("ordinary activation after trust", None).await;
    next.ack(request, true).await;
    next.finish("end_turn").await;
    assert_eq!(
        fs::read_to_string(cwd.join("launches"))?,
        "ordinary\nordinary\ntrust\nordinary\n"
    );
    let selected = root.join("explicit");
    fs::create_dir(&selected)?;
    fs::write(selected.join("requires-trust"), "correct")?;
    let mut full = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(selected.clone()),
            executable: None,
            route: None,
        })
        .await?;
    let request = full
        .submit_effort("verified workspace prompt", "none")
        .await;
    full.ack(request, true).await;
    full.finish("end_turn").await;
    assert_eq!(fs::read_to_string(selected.join("effort"))?, "none");
    assert_eq!(
        fs::read_to_string(selected.join("launches"))?,
        "ordinary\ntrust\n"
    );
    assert_eq!(
        fs::read_to_string(selected.join("prompts"))?,
        "verified workspace prompt\n"
    );
    drop(full);
    drop(peer);
    drop(next);
    assert_cleanup(&selected).await;
    assert_cleanup(&cwd).await;
    tokio::time::timeout(WAIT, service.process.wait()).await??;

    for scenario in [
        "takeover",
        "disconnect",
        "directory",
        "replaced-before-send",
        "launcher",
        "rejected-again",
    ] {
        fenced_trust(&executable, scenario).await?;
    }
    #[cfg(windows)]
    replaced_windows_package(&executable).await?;
    println!("ok: typed workspace trust, cancellation, stale decisions, takeover, disconnect, target changes, single dispatch and ordinary relaunch");
    Ok(())
}

async fn fenced_trust(executable: &Path, scenario: &str) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd)?;
    fs::write(
        cwd.join("requires-trust"),
        if scenario == "rejected-again" {
            "repeat"
        } else {
            "correct"
        },
    )?;
    let locator = root.join(executable.file_name().unwrap());
    fs::copy(executable, &locator)?;
    let mut service = Service::start(root, &locator)?;
    let mut peer = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        })
        .await?;
    if scenario == "replaced-before-send" {
        fs::rename(&cwd, root.join("selected"))?;
        fs::create_dir(&cwd)?;
        fs::write(cwd.join("requires-trust"), "correct")?;
    } else {
        let automatic = peer
            .act(Action::SetSessionPermission {
                level: Some(e_runtime::PermissionLevel::Automatic),
            })
            .await;
        peer.ack(automatic, true).await;
    }
    let submitted = peer.submit("verified workspace prompt", None).await;
    peer.ack(submitted, true).await;
    let review = peer.trust_review(&cwd).await;
    let observed = root.join("before");
    match scenario {
        "takeover" | "disconnect" => {
            let (mut observer, control, _) =
                service.subscribe(existing(&peer.conversation)).await?;
            assert!(!control.controller);
            if scenario == "takeover" {
                observer.id += 1;
                observer
                    .connection
                    .send(&ClientMessage::TakeControl {
                        generation: observer.generation,
                        id: observer.id,
                    })
                    .await?;
                observer.ack(observer.id, true).await;
            } else {
                drop(peer);
            }
            observer.until(|m| {
                assert!(!matches!(m, ServerMessage::WorkspaceTrustRequired { .. }));
                matches!(m, ServerMessage::Update { update: Update::Submissions(rows), .. } if rows.iter().any(|entry| entry.phase == SubmissionPhase::Failed))
            }).await;
            let request = observer.trust(review.key, true).await;
            observer.ack(request, false).await;
        }
        "replaced-before-send" => {
            let request = peer.trust(review.key, false).await;
            peer.ack(request, true).await;
        }
        "directory" | "launcher" => {
            let changed = if scenario == "directory" {
                &cwd
            } else {
                &locator
            };
            fs::rename(changed, &observed)?;
            if scenario == "directory" {
                fs::create_dir(&cwd)?;
            } else {
                fs::copy(executable, &locator)?;
            }
            let request = peer.trust(review.key, true).await;
            peer.ack(request, false).await;
        }
        "rejected-again" => {
            let request = peer.trust(review.key, true).await;
            peer.ack(request, true).await;
            peer.until(|m| {
                assert!(!matches!(m, ServerMessage::WorkspaceTrustRequired { .. }));
                matches!(m, ServerMessage::Update { update: Update::Submissions(rows), .. } if rows.iter().any(|entry| entry.phase == SubmissionPhase::Failed))
            }).await;
            assert_cleanup(&cwd).await;
        }
        _ => unreachable!(),
    }
    let attempts = if scenario == "directory" {
        &observed
    } else {
        &cwd
    };
    assert!(!attempts.join("prompts").exists());
    assert!(!cwd.join("simulated-trust").exists());
    assert_eq!(
        fs::read_to_string(attempts.join("launches"))?,
        if scenario == "rejected-again" {
            "ordinary\ntrust\n"
        } else {
            "ordinary\n"
        }
    );
    service.process.kill().await?;
    Ok(())
}

#[cfg(windows)]
async fn replaced_windows_package(executable: &Path) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd)?;
    fs::write(cwd.join("requires-trust"), "correct")?;
    let locator = root.join("cursor-agent.cmd");
    fs::write(&locator, "@exit /b 92\r\n")?;
    let package = root.join("versions/2026.12.15-ffee21");
    fs::create_dir_all(&package)?;
    fs::copy(executable, package.join("node.exe"))?;
    fs::write(package.join("index.js"), [])?;
    fs::write(package.join("cursor-agent.cmd"), "@exit /b 92\r\n")?;
    let mut service = Service::start(root, &locator)?;
    let mut peer = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        })
        .await?;
    let manual = peer
        .act(Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Manual),
        })
        .await;
    peer.ack(manual, true).await;
    let request = peer.submit("verified workspace prompt", None).await;
    peer.ack(request, true).await;
    let review = peer.trust_review(&cwd).await;
    let original = root.join("original-package");
    fs::rename(&package, &original)?;
    fs::create_dir(&package)?;
    for file in ["node.exe", "index.js", "cursor-agent.cmd"] {
        fs::hard_link(original.join(file), package.join(file))?;
    }
    let request = peer.trust(review.key, true).await;
    peer.ack(request, false).await;
    assert!(!cwd.join("prompts").exists());
    assert_eq!(fs::read_to_string(cwd.join("launches"))?, "ordinary\n");
    service.process.kill().await?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Failure {
    Auth,
    Version,
    WrongModel,
    WrongEffort,
    Missing,
    GenericInvalid,
    ForeignWorkspace,
}

async fn failure(executable: PathBuf, scenario: Failure, synthetic: bool) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cwd = root.join("workspace");
    fs::create_dir(&cwd)?;
    let (marker, expect) = match scenario {
        Failure::Auth => ("auth", "not authenticated"),
        Failure::Version => ("version", "did not negotiate ACP v1"),
        Failure::WrongModel => ("wrong-model", "different or unverified model"),
        Failure::WrongEffort => ("wrong-effort", "different or unverified reasoning"),
        Failure::Missing => ("missing", "CLI not found"),
        Failure::GenericInvalid => ("requires-trust", "Cursor rejected an ACP setup"),
        Failure::ForeignWorkspace => ("requires-trust", "Cursor rejected an ACP setup"),
    };
    if synthetic {
        fs::write(
            cwd.join(marker),
            match scenario {
                Failure::GenericInvalid => "invalid",
                Failure::ForeignWorkspace => "foreign",
                _ => "",
            },
        )?;
    }
    let mut service = Service::start(root, &executable)?;
    let route = match scenario {
        Failure::WrongModel => route(Some(MODEL)),
        Failure::WrongEffort => effort_route("none"),
        _ => route(None),
    };
    let mut peer = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: route.model.clone(),
        })
        .await?;
    let request = peer
        .act(Action::Submit {
            text: "never dispatched".into(),
            route,
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    peer.ack(request, true).await;
    let message = peer.until(|m| {
        assert!(!matches!(m, ServerMessage::WorkspaceTrustRequired { .. }));
        matches!(m, ServerMessage::Update { update: Update::Failure(text), .. } if text.contains(expect) && !text.contains("private diagnostic"))
    }).await;
    assert!(matches!(
        message,
        ServerMessage::Update {
            update: Update::Failure(_),
            ..
        }
    ));
    assert!(peer.binding.is_none());
    assert!(!cwd.join("prompts").exists());
    if synthetic && !matches!(scenario, Failure::Missing) {
        assert_cleanup(&cwd).await;
        if matches!(scenario, Failure::Auth) {
            assert_eq!(
                fs::read_to_string(cwd.join("auth-wire"))?,
                "initialize\nsession/new\n"
            );
            assert_eq!(fs::read_to_string(cwd.join("launches"))?, "ordinary\n");
        }
    }
    service.process.kill().await?;
    Ok(())
}

async fn uncertain(executable: &Path) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let (id, cwd) = WorkspaceMaintenance::new(Some(temp.path().join("state")))
        .create_temporary(None, route(None))
        .await?;
    let mut service = Service::start(temp.path(), executable)?;
    let mut peer = service.connect(existing(id.as_str())).await?;
    let req = peer.submit("unsettled tool", None).await;
    peer.ack(req, true).await;
    peer.until(|m| {
        matches!(
            m,
            ServerMessage::Update {
                update: Update::Binding(Some(_)),
                ..
            }
        )
    })
    .await;
    let original = peer.binding.unwrap();
    // The peer sends end_turn before the final tool update.
    peer.until(|m| {
        let ServerMessage::Update {
            update: Update::Agent(event),
            ..
        } = m
        else {
            return false;
        };
        match event {
            AgentEvent::Timeline(TimelineEvent::Append(row)) => {
                let fact = match &row.fact {
                    TimelineFact::ToolSnapshot { fact, .. } => fact.as_ref(),
                    fact => fact,
                };
                assert!(!matches!(fact, TimelineFact::TurnEnd { .. }));
                matches!(fact, TimelineFact::ToolResult { .. })
            }
            AgentEvent::Interaction(InteractionEvent::PromptSettlement { .. }) => {
                panic!("settled before tool completion")
            }
            _ => false,
        }
    })
    .await;
    peer.finish("end_turn").await;
    assert_eq!(peer.binding, Some(original));

    let req = peer.submit("background tool", None).await;
    peer.ack(req, true).await;
    peer.until(|m| matches!(m, ServerMessage::Update {
        update: Update::Agent(AgentEvent::Interaction(InteractionEvent::Error { code, message })), ..
    } if code == "detached_tool" && message.contains("reported detached tool work"))).await;
    assert_eq!(peer.binding, Some(original));
    let stop = peer.act(Action::ForceEnd).await;
    loop {
        match peer.next().await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => panic!("detached work was treated as settled"),
            ServerMessage::Reply { id, error } if id == stop => {
                assert_eq!(error, None);
                break;
            }
            _ => (),
        }
    }
    assert!(peer.binding.is_none());
    assert_cleanup(&cwd).await;
    let next = peer.submit("new message", None).await;
    peer.ack(next, true).await;
    peer.finish("end_turn").await;
    assert_ne!(peer.binding.unwrap(), original);
    assert_eq!(
        fs::read_to_string(cwd.join("prompts"))?,
        "unsettled tool\nbackground tool\nnew message\n"
    );
    peer.connection.send(&ClientMessage::Detach).await?;
    drop(peer);
    assert_cleanup(&cwd).await;
    service.process.kill().await?;
    Ok(())
}

async fn diagnostic(executable: &Path) -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path().join("workspace");
    fs::create_dir(&cwd)?;
    let mut service = Service::start(tmp.path(), executable)?;
    let mut peer = service
        .connect(AttachTarget::NewCursor {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        })
        .await?;
    let request = peer.submit("native diagnostic", None).await;
    peer.ack(request, true).await;
    let mut failed_turn = false;
    loop {
        match peer.next().await {
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } => {
                assert!(
                    !matches!(
                        record.fact,
                        TimelineFact::AssistantChunk { .. } | TimelineFact::AssistantMessage { .. }
                    ),
                    "native diagnostics leaked into assistant text"
                );
                if let TimelineFact::TurnEnd {
                    reason,
                    error_message,
                    ..
                } = record.fact
                {
                    assert_eq!(reason.as_deref(), Some("error"));
                    let message = error_message.unwrap();
                    assert!(
                        message.contains("reported a native request failure")
                            && !message.contains("private diagnostic")
                    );
                    failed_turn = true;
                }
            }
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => panic!("a settled diagnostic retired the binding: {message}"),
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                        confirmed: true,
                        ..
                    })),
                ..
            } => {
                assert!(failed_turn);
                break;
            }
            _ => (),
        }
    }
    service.process.kill().await?;
    Ok(())
}

async fn wait_file(path: &Path) {
    tokio::time::timeout(WAIT, async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn assert_cleanup(cwd: &Path) {
    for name in ["native-pid", "descendant-pid"] {
        let marker = cwd.join(name);
        wait_file(&marker).await;
        let pid = fs::read_to_string(marker).unwrap().parse::<u32>().unwrap();
        tokio::time::timeout(WAIT, async {
            while process_alive(pid) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("owned {name} process did not exit"));
    }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, WaitForSingleObject},
    };
    // Wait with a zero timeout on the exact owned PID, not process names.
    unsafe {
        let handle = OpenProcess(0x0010_0000, 0, pid);
        if handle.is_null() {
            return false;
        }
        let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        CloseHandle(handle);
        alive
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn fixture(trust: bool) {
    let cwd = std::env::current_dir().unwrap();
    append(
        &cwd.join("launches"),
        if trust { "trust" } else { "ordinary" },
    );
    fs::write(cwd.join("native-pid"), std::process::id().to_string()).unwrap();
    let descendant = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("descendant")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    fs::write(cwd.join("descendant-pid"), descendant.id().to_string()).unwrap();
    let auth_refusal = cwd.join("auth").exists();
    let http = cwd.join("ignore-http-mcp").exists() || auth_refusal;
    let mut ignored = None;
    let mut current = "fixture-default";
    let mut effort = "medium";
    let mut prompt = None;
    let mut created = false;
    let mut memory = false;
    let mut full_replies = std::collections::HashMap::new();
    let mut stop = None;
    let cancelling = Arc::new(AtomicBool::new(false));
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let reply_id = id
            .as_str()
            .and_then(|s| s.strip_prefix("recall-"))
            .map(Value::from);
        let id = reply_id.as_ref().unwrap_or(id);
        let p = &msg["params"];
        if auth_refusal {
            append(&cwd.join("auth-wire"), msg["method"].as_str().unwrap());
        }
        match msg["method"].as_str() {
            Some("initialize") => {
                event(json!({"method":"extension/ready","params":{}}));
                initialize_cursor(
                    &msg,
                    if cwd.join("version").exists() { 99 } else { 1 },
                    http,
                );
            }
            Some("cursor/list_available_models") => result(id, model_metadata()),
            Some("session/new") => {
                assert!(!created, "session creation was repeated on one process");
                if cwd.join("ignore-http-mcp").exists() {
                    let profile = PathBuf::from(std::env::var_os("CURSOR_CONFIG_DIR").unwrap());
                    assert_eq!(
                        fs::read_to_string(profile.join("cli-config.json")).unwrap(),
                        NATIVE_CONFIG
                    );
                    append(&cwd.join("preference-snapshots"), profile.to_str().unwrap());
                }
                if http {
                    assert!(ignored.is_none(), "refused MCP was retried");
                    let [server] = p["mcpServers"].as_array().unwrap().as_slice() else {
                        panic!("expected one server")
                    };
                    assert_eq!(server["type"], "http");
                    assert_eq!(server["name"], "e-agent");
                    let port = server["url"]
                        .as_str()
                        .unwrap()
                        .strip_prefix("http://127.0.0.1:")
                        .unwrap()
                        .strip_suffix("/mcp")
                        .unwrap()
                        .parse::<u16>()
                        .unwrap();
                    ignored = Some(port);
                } else {
                    assert_eq!(p["mcpServers"], json!([]));
                }
                assert_eq!(
                    Path::new(p["cwd"].as_str().unwrap())
                        .canonicalize()
                        .unwrap(),
                    cwd.canonicalize().unwrap()
                );
                if auth_refusal {
                    event(
                        json!({"id":id,"error":{"code":-32000,"message":"private diagnostic must not be relayed"}}),
                    );
                } else if let Ok(mode) = fs::read_to_string(cwd.join("requires-trust")) {
                    if (trust && mode == "correct") || cwd.join("simulated-trust").exists() {
                        if trust {
                            fs::write(cwd.join("simulated-trust"), []).unwrap();
                        }
                        created = true;
                        result(
                            id,
                            json!({"sessionId":SESSION,"configOptions":catalog(current, effort)}),
                        );
                    } else {
                        let wire_cwd = p["cwd"].as_str().unwrap();
                        let named = if mode == "foreign" {
                            format!("{wire_cwd}-other")
                        } else {
                            wire_cwd.to_owned()
                        };
                        let context = if mode == "invalid" {
                            "private diagnostic: "
                        } else {
                            ""
                        };
                        let diagnostic = format!("Invalid request: {context}Workspace Trust Required: {named} is not trusted. private diagnostic");
                        event(
                            json!({"id":id,"error":{"code":-32600,"message":diagnostic,"data":{"workspacePath":named}}}),
                        );
                    }
                } else {
                    assert!(!trust, "trust without a genuine challenge");
                    created = true;
                    result(
                        id,
                        json!({"sessionId":SESSION,"configOptions":catalog(current, effort)}),
                    );
                }
            }
            Some("session/set_config_option") => {
                assert_eq!(p["sessionId"], SESSION);
                match p["configId"].as_str() {
                    Some("fixture-option") => {
                        assert_eq!(p["value"], MODEL);
                        assert_ne!(current, MODEL, "effort changes must not reselect the model");
                        if !cwd.join("wrong-model").exists() {
                            current = MODEL;
                        }
                        fs::write(cwd.join("model"), current).unwrap();
                    }
                    Some("reasoning") => {
                        assert_eq!(current, MODEL);
                        let requested = match p["value"].as_str() {
                            Some("none") => "none",
                            Some("medium") => "medium",
                            other => panic!("unadvertised reasoning value: {other:?}"),
                        };
                        if cwd.join("wrong-effort").exists() {
                            update(
                                json!({"sessionUpdate":"config_option_update", "configOptions":catalog(current, requested)}),
                            );
                        } else {
                            effort = requested;
                        }
                        fs::write(cwd.join("effort"), effort).unwrap();
                    }
                    other => panic!("unexpected config option {other:?}"),
                }
                fs::write(
                    PathBuf::from(std::env::var_os("CURSOR_CONFIG_DIR").unwrap())
                        .join("cli-config.json"),
                    "peer preference update",
                )
                .unwrap();
                result(id, json!({"configOptions":catalog(current, effort)}));
            }
            Some("session/prompt") => {
                assert!(created, "input arrived without a successful session/new");
                assert_eq!(p["sessionId"], SESSION);
                update(json!({"sessionUpdate":"future_progress"}));
                assert!(
                    !cancelling.load(Ordering::Acquire),
                    "input sent before native cancellation reply"
                );
                let text = p["prompt"][0]["text"].as_str().unwrap();
                if let Some(port) = ignored.take() {
                    assert!(
                        !text.contains("e_history_search") && !text.contains("e_spawn_session")
                    );
                    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                    assert!(
                        std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200))
                            .is_err(),
                        "unconfirmed MCP endpoint remained live"
                    );
                }
                let user_text = text
                    .split_once("<user_request>\n")
                    .map_or(text, |(_, request)| request);
                let input = [
                    "new message",
                    "return to Cursor",
                    "fresh binding with application history",
                    "remember synthetic orange",
                    "recall synthetic color",
                    "stop synthetic turn",
                    "after stop",
                    "unsettled tool",
                    "background tool",
                    "native diagnostic",
                    "verified workspace prompt",
                    "ordinary activation after trust",
                    "full permission broker",
                ]
                .into_iter()
                .find(|candidate| user_text.lines().next() == Some(*candidate))
                .expect("unexpected or replayed prompt");
                append(&cwd.join("prompts"), input);
                match input {
                    "remember synthetic orange" | "recall synthetic color" => {
                        if input.starts_with("recall") {
                            assert!(memory && current == MODEL && effort == "none");
                        } else {
                            memory = true;
                        }
                        event(
                            json!({"method":"session/update","params":{"sessionId":"stale","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"must never appear"}}}}),
                        );
                        if !input.starts_with("recall") {
                            for part in ["Checking ", "context"] {
                                update(
                                    json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":part}}),
                                );
                            }
                        }
                        chunk(if input.starts_with("recall") {
                            "Checking "
                        } else {
                            "Before "
                        });
                        tool("tool_call", "pending");
                        // Reverse request IDs, unlike tool labels, identify a single call on this connection.
                        let event = |mut call: Value| {
                            if input.starts_with("recall") {
                                call["id"] =
                                    json!(format!("recall-{}", call["id"].as_str().unwrap()));
                            }
                            event(call);
                        };
                        update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"changed-read","kind":"read","title":"Read `first.txt`","status":"pending"}),
                        );
                        event(
                            json!({"id":"changed-read","method":"session/request_permission","params":{"sessionId":SESSION,"toolCall":{"toolCallId":"changed-read","kind":"read","title":"Read `second.txt`"},"options":[{"optionId":"once","kind":"allow_once"}]}}),
                        );
                        event(
                            json!({"id":"conflict-path","method":"session/request_permission","params":{"sessionId":SESSION,"toolCall":{"toolCallId":"file","title":"Delete `a.txt`","kind":"edit","locations":[{"path":"b.txt"}]},"options":[{"optionId":"once","kind":"allow_once"}]}}),
                        );
                        event(
                            json!({"id":"conflict","method":"session/request_permission","params":{"sessionId":SESSION,"toolCall":{"toolCallId":"inconsistent","title":"`echo synthetic`","kind":"execute","rawInput":{"command":"secret"}},"options":[{"optionId":"once","kind":"allow_once"}]}}),
                        );
                        event(
                            json!({"id":"question-fallback","method":"session/request_permission","params":{"sessionId":SESSION,"toolCall":{"toolCallId":"other","title":"Choose an answer","kind":"other","status":"pending"},"options":[{"optionId":"only-option","kind":"allow_once","name":"Option"}]}}),
                        );
                        event(
                            json!({"id":"unexpected-fs","method":"fs/read_text_file","params":{"sessionId":SESSION,"path":"synthetic-do-not-read"}}),
                        );
                        event(
                            json!({"id":"explicit", "method":"session/request_permission", "params":{
                                "sessionId":SESSION,"toolCall":{"toolCallId":"qualified","title":"`pwd`","kind":"execute","rawInput":{"command":"pwd","cwd":cwd}},
                                "options":[{"optionId":"one","kind":"allow_once"},{"optionId":"always","kind":"allow_always"}]
                            }}),
                        );
                        let key = if input.starts_with("recall") {
                            "deny"
                        } else {
                            "approve"
                        };
                        event(
                            json!({"id":key,"method":"session/request_permission","params":{"sessionId":SESSION,"toolCall":{"toolCallId":TOOL,"title":"`echo synthetic`","kind":"execute","status":"pending"},"options":[{"optionId":"onetime","kind":"allow_once","name":"Allow once"},{"optionId":"dangerous-persistent","kind":"allow_always","name":"Always allow"},{"optionId":"reject","kind":"reject_once","name":"Deny"}]}}),
                        );
                        prompt = Some(id.clone());
                    }
                    "full permission broker" => {
                        prompt = Some(id.clone());
                        permission_call(
                            "pending-upgrade",
                            SESSION,
                            json!({"toolCallId":"pending-tool", "kind":"execute", "title":"`echo synthetic`"}),
                            json!([{"optionId":"one", "kind":"allow_once"}]),
                        );
                        full_replies.insert("full-later-conflict", Some("one"));
                        permission_call(
                            "full-later-conflict",
                            SESSION,
                            json!({"toolCallId":"later-conflict", "kind":"execute", "title":"`echo original`", "rawInput":{"command":"echo original"}}),
                            json!([{"optionId":"one", "kind":"allow_once"}]),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update", "toolCallId":"later-conflict", "kind":"execute", "title":"`echo conflicting`", "status":"pending"}),
                        );
                        chunk("Queued callback updated");
                    }
                    "stop synthetic turn" => {
                        stop = Some(id.clone());
                        chunk("Pending stop");
                    }
                    "unsettled tool" => {
                        tool("tool_call", "pending");
                        end(id, "end_turn");
                        tool("tool_call_update", "completed");
                    }
                    "background tool" => {
                        chunk("Before loss");
                        tool("tool_call", "pending");
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":TOOL,"status":"completed","rawOutput":{"isBackground":true}}),
                        );
                        end(id, "end_turn");
                    }
                    "after stop" => {
                        prompt = Some(id.clone());
                        event(
                            json!({"id":"expired","method":"session/request_permission","params":{"sessionId":SESSION,"toolCall":{"toolCallId":TOOL,"title":"`echo synthetic`","kind":"execute"},"options":[{"optionId":"once","kind":"allow_once"}]}}),
                        );
                        tool("tool_call_update", "completed");
                        update(
                            json!({"sessionUpdate":"tool_call","toolCallId":"mcp-call","kind":"execute","status":"in_progress","_meta":{"is_mcp_tool_call":true},"name":"mcp_example_read","rawInput":{"command":"never expose"}}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"mcp-call","kind":"execute","status":"in_progress","rawOutput":{"exitCode":7}}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"mcp-call","status":"completed"}),
                        );
                    }
                    "native diagnostic" => {
                        chunk("\n\nError: private diagnostic");
                        end(id, "end_turn");
                    }
                    "new message" => {
                        assert!(text.contains("Before loss"));
                        chunk("Recovered with application history");
                        end(id, "end_turn");
                    }
                    "return to Cursor" => {
                        assert!(!process_alive(
                            fs::read_to_string(cwd.join("codex-pid"))
                                .unwrap()
                                .parse()
                                .unwrap()
                        ));
                        assert_eq!(text.matches("<historical-reference>").count(), 1);
                        assert_eq!(text.matches("codex handoff response").count(), 1);
                        assert_eq!(text.matches("remembered: synthetic orange").count(), 1);
                        fs::write(cwd.join("cursor-handoff"), []).unwrap();
                        chunk("Cursor handoff response");
                        end(id, "end_turn");
                    }
                    "fresh binding with application history" => {
                        assert!(!memory, "fresh binding restored fixture-native context");
                        for marker in [
                            "<historical-reference>",
                            "remember synthetic orange",
                            "remembered: synthetic orange",
                            "🦀After cancellation",
                            "fresh binding with application history",
                        ] {
                            assert_eq!(
                                text.matches(marker).count(),
                                1,
                                "missing or duplicated handoff marker: {marker}"
                            );
                        }
                        chunk("Fresh session");
                        end(id, "end_turn");
                    }
                    _ => {
                        chunk("After cancellation");
                        end(id, "end_turn");
                    }
                }
            }
            Some("session/cancel") => {
                assert_eq!(p["sessionId"], SESSION);
                assert!(!cancelling.swap(true, Ordering::AcqRel));
                let prompt = stop.take().expect("only one cancel");
                fs::write(cwd.join("cancel-seen"), []).unwrap();
                let release = cwd.join("release-stop");
                let cancelling = cancelling.clone();
                std::thread::spawn(move || {
                    while !release.exists() {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    cancelling.store(false, Ordering::Release);
                    end(&prompt, "cancelled");
                });
            }
            None if id == "pending-upgrade" => {
                assert_eq!(msg["result"]["outcome"]["optionId"], "one");
                full_replies.insert("full-mcp", Some("allow-once"));
                full_replies.insert("full-question", None);
                update(
                    json!({"sessionUpdate":"tool_call", "toolCallId":"mcp", "kind":"other", "status":"pending",
                    "rawInput":{"providerIdentifier":"e-agent", "toolName":"e_tool_help", "args":{"name":"e_delegate"}}}),
                );
                update(
                    json!({"sessionUpdate":"tool_call_update", "toolCallId":"mcp", "status":"in_progress"}),
                );
                permission_call(
                    "full-mcp",
                    SESSION,
                    json!({"toolCallId":"mcp", "kind":"other", "status":"pending", "title":"e-agent: e_tool_help",
                        "content":[{"type":"content", "content":{"type":"text", "text":"```json\n{\"name\":\"e_delegate\"}\n```"}}]}),
                    json!([{"optionId":"allow-once", "kind":"allow_once", "name":"Allow once"},
                        {"optionId":"allow-always", "kind":"allow_always", "name":"Allow always"},
                        {"optionId":"reject-once", "kind":"reject_once", "name":"Reject"}]),
                );
                permission_call(
                    "full-question",
                    SESSION,
                    json!({"toolCallId":"ask_1_q0", "kind":"other", "status":"pending", "title":"Which option?",
                        "content":[{"type":"content", "content":{"type":"text", "text":"Which option?"}}]}),
                    json!([{"optionId":"answer", "kind":"allow_once", "name":"Option"},
                        {"optionId":"__ask_question_skip__", "kind":"reject_once", "name":"Skip"}]),
                );
                let once = json!([{"optionId":"always", "kind":"allow_always"}, {"optionId":"one", "kind":"allow_once"}]);
                update(
                    json!({"sessionUpdate":"tool_call", "toolCallId":"unfamiliar", "kind":"other", "status":"pending", "rawInput":{"command":"prior announcement", "cwd":cwd}}),
                );
                for (id, session, tool, options, allow) in [
                    (
                        "full-opaque",
                        SESSION,
                        json!({"toolCallId":"opaque", "kind":"other"}),
                        once.clone(),
                        true,
                    ),
                    (
                        "full-command",
                        SESSION,
                        json!({"toolCallId":"unfamiliar", "kind":"unfamiliar-operation", "rawInput":{"command":"echo synthetic", "cwd":cwd.parent()}}),
                        once.clone(),
                        true,
                    ),
                    (
                        "full-interaction",
                        SESSION,
                        json!({"toolCallId":"interaction_question", "kind":"other"}),
                        once.clone(),
                        false,
                    ),
                    (
                        "full-auth",
                        SESSION,
                        json!({"toolCallId":"auth-control", "kind":"other", "rawInput":{"authentication":true}}),
                        once.clone(),
                        false,
                    ),
                    (
                        "full-closed",
                        SESSION,
                        json!({"toolCallId":"already-ended", "kind":"other"}),
                        once.clone(),
                        false,
                    ),
                    (
                        "full-stale",
                        "foreign-session",
                        json!({"toolCallId":"foreign", "kind":"other"}),
                        once.clone(),
                        false,
                    ),
                    (
                        "full-persistent",
                        SESSION,
                        json!({"toolCallId":"permanent", "kind":"other"}),
                        json!([{"optionId":"always", "kind":"allow_always"}]),
                        false,
                    ),
                    (
                        "full-ambiguous",
                        SESSION,
                        json!({"toolCallId":"ambiguous", "kind":"other"}),
                        json!([{"optionId":"one", "kind":"allow_once"}, {"optionId":"two", "kind":"allow_once"}]),
                        false,
                    ),
                ] {
                    if id == "full-closed" {
                        update(
                            json!({"sessionUpdate":"tool_call", "toolCallId":"already-ended", "kind":"other", "status":"completed"}),
                        );
                    }
                    full_replies.insert(id, allow.then_some("one"));
                    permission_call(id, session, tool, options);
                }
            }
            None if id.as_str().is_some_and(|id| id.starts_with("full-")) => {
                let outcome = &msg["result"]["outcome"];
                let id = id.as_str().unwrap();
                if let Some(option) = full_replies
                    .remove(id)
                    .expect("owned callback answered once")
                {
                    assert_eq!(
                        outcome,
                        &json!({"outcome":"selected", "optionId":option}),
                        "{id}"
                    );
                } else {
                    assert_eq!(outcome, &json!({"outcome":"cancelled"}), "{id}");
                }
                let closed = match id {
                    "full-mcp" => Some("mcp"),
                    "full-command" => Some("unfamiliar"),
                    "full-later-conflict" => Some("later-conflict"),
                    _ => None,
                };
                if let Some(tool) = closed {
                    update(
                        json!({"sessionUpdate":"tool_call_update", "toolCallId":tool, "status":"completed"}),
                    );
                }
                if full_replies.is_empty() {
                    end(&prompt.take().unwrap(), "end_turn");
                }
            }
            None if id == "expired" => {
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled");
                while !cwd.join("checked-withdrawal").exists() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                for _ in 0..15 {
                    chunk(&"x".repeat(16 * 1024));
                }
                chunk(&"y".repeat(16 * 1024 - 1));
                chunk("🦀After cancellation");
                chunk("\n\n");
                chunk("Error: 示例");
                end(&prompt.take().unwrap(), "end_turn");
            }
            None if id == "changed-read" => {
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled");
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"changed-read","status":"cancelled"}),
                );
            }
            None if id == "question-fallback" || id == "conflict" || id == "conflict-path" => {
                assert_eq!(msg["result"]["outcome"]["outcome"], "cancelled")
            }
            None if id == "unexpected-fs" => assert_eq!(msg["error"]["code"], -32601),
            None if id == "explicit" => assert_eq!(msg["result"]["outcome"]["optionId"], "one"),
            None if matches!(id.as_str(), Some("approve" | "deny")) => {
                let option = msg["result"]["outcome"]["optionId"].as_str().unwrap();
                let approved = id == "approve";
                assert_eq!(option, if approved { "onetime" } else { "reject" });
                append(&cwd.join("decisions"), option);
                if approved {
                    tool("tool_call_update", "in_progress");
                }
                tool(
                    "tool_call_update",
                    if approved { "completed" } else { "failed" },
                );
                chunk(if approved {
                    "after tool"
                } else {
                    "remembered: synthetic orange"
                });
                end(&prompt.take().unwrap(), "end_turn");
            }
            _ => panic!("fixture received an unsupported native action"),
        }
    }
    let mut descendant = descendant;
    let _ = descendant.kill();
    let _ = descendant.wait();
}

fn permission_call(id: &str, session: &str, tool: Value, options: Value) {
    event(
        json!({"id":id,"method":"session/request_permission","params":{
            "sessionId":session,"toolCall":tool,"options":options
        }}),
    );
}

fn codex_fixture() {
    let cwd = std::env::current_dir().unwrap();
    fs::write(cwd.join("codex-pid"), std::process::id().to_string()).unwrap();
    let thread = "fixture-codex";
    for line in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &msg["id"];
        let p = &msg["params"];
        match msg["method"].as_str() {
            Some("initialize") => result(id, json!({"userAgent":"codex-fixture"})),
            Some("initialized") => (),
            Some("config/read") => result(id, json!({"config":{},"origins":{}})),
            Some("configRequirements/read") => result(id, json!({"requirements":null})),
            Some("thread/start") => result(
                id,
                json!({
                    "cwd":cwd,"model":"codex-fixture-model","modelProvider":"test",
                    "approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"},
                    "thread":{"id":thread,"cwd":cwd,"preview":"","createdAt":0,"status":{"type":"idle"}},
                }),
            ),
            Some("model/list") => result(
                id,
                json!({"data":[{"model":"codex-fixture-model","displayName":"Fixture","description":"fixture","hidden":false,"defaultReasoningEffort":"medium","supportedReasoningEfforts":[]}]}),
            ),
            Some("turn/start") => {
                assert_eq!(p["threadId"], thread);
                assert!(!process_alive(
                    fs::read_to_string(cwd.join("native-pid"))
                        .unwrap()
                        .parse()
                        .unwrap()
                ));
                let prompt = p["input"][0]["text"].as_str().unwrap();
                assert!(
                    prompt.contains("switch to Codex fixture") && prompt.contains("Fresh session")
                );
                assert!(!cwd.join("codex-handoff").exists());
                fs::write(cwd.join("codex-handoff"), []).unwrap();
                result(
                    id,
                    json!({"turn":{"id":"turn","status":"inProgress","items":[]}}),
                );
                event(
                    json!({"method":"item/completed","params":{"threadId":thread,"turnId":"turn","item":{"id":"reply","type":"agentMessage","text":"codex handoff response"}}}),
                );
                event(
                    json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":"turn","status":"completed","items":[]}}}),
                );
            }
            _ => panic!("unexpected Codex fixture request"),
        }
    }
}

fn append(path: &Path, text: &str) {
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap(),
        "{text}"
    )
    .unwrap();
}
fn event(mut value: Value) {
    value["jsonrpc"] = json!("2.0");
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}
fn result(id: &Value, value: Value) {
    event(json!({"id":id,"result":value}));
}
fn end(id: &Value, reason: &str) {
    result(id, json!({"stopReason":reason}));
}
fn update(value: Value) {
    event(json!({"method":"session/update","params":{"sessionId":SESSION,"update":value}}));
}
fn chunk(text: &str) {
    update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}));
}
fn tool(method: &str, status: &str) {
    update(json!({"sessionUpdate":method,"toolCallId":TOOL,"kind":"execute","status":status}));
}
fn initialize_cursor(msg: &Value, version: u32, http: bool) {
    assert_eq!(msg["params"]["protocolVersion"], 1);
    assert_eq!(
        msg["params"]["clientCapabilities"]["_meta"]["parameterizedModelPicker"],
        true
    );
    result(
        &msg["id"],
        json!({"protocolVersion":version,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":http}},"authMethods":[{"id":"cursor_login","name":"Cursor Login"}]}),
    );
}

fn effort_option(current: &str) -> Value {
    json!({"id":"reasoning","name":"Reasoning","category":"thought_level","type":"select","currentValue":current,"options":[{"value":"none","name":"None"},{"value":"medium","name":"Medium"}]})
}

fn compound_effort() -> [Value; 2] {
    [
        json!({"id":"thinking","name":"Thinking","category":"thought_level","type":"select","currentValue":"true","options":[{"value":"false","name":"Off"},{"value":"true","name":"On"}]}),
        effort_option("medium"),
    ]
}

fn model_metadata() -> Value {
    json!({"models":[{"value":"fixture-default","name":"Fixture Default","configOptions":compound_effort()},{"value":MODEL,"name":"Fixture Fast","configOptions":[effort_option("medium")]}]})
}

fn effort_route(effort: &str) -> Route {
    let mut route = route(Some(MODEL));
    route.model.as_mut().unwrap().reasoning_effort = Some(effort.into());
    route
}

fn catalog(current: &str, effort: &str) -> Value {
    let mut options = vec![
        json!({"id":"fixture-option","name":"Model","category":"model","type":"select","currentValue":current,"options":[{"value":"fixture-default","name":"Fixture Default"},{"value":MODEL,"name":"Fixture Fast"}]}),
    ];
    if current == MODEL {
        options.push(effort_option(effort));
    } else {
        options.extend(compound_effort());
    }
    json!(options)
}
