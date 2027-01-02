use std::{
    fs::{self, OpenOptions},
    io::{BufRead, Write},
    path::Path,
    process::{ExitCode, Stdio},
    time::Duration,
};

use e_runtime::{
    agent::{
        AgentStatus, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent, TimelineFact,
    },
    local_catalog::{Reply as CatalogReply, Request as CatalogRequest},
    local_ipc::{Connection, Endpoint},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachTarget, ClientMessage, HistoryFact, Route, ServerMessage, Update,
    },
    tool_observation::{OperandAvailability, Operation},
    AgentEvent, ApprovalDecision, ApprovalKey, ApprovalReason, ApprovalReview, BackendId, Binding,
    PermissionLevel,
};
use e_server::storage::{ConversationId, Store, TaskChildState, TaskDeliveryState};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    time::{sleep, timeout},
};

#[path = "continuation.rs"]
mod continuation;
#[path = "dispatch.rs"]
mod dispatch;
#[path = "../../../e-agent/tests/support/native_reuse.rs"]
mod native_reuse;

pub fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--state-dir") => e_server::cli::main(),
        Some("--profile" | "--version") if std::env::var_os("E_TEST_REUSE_PROXY").is_some() => {
            native_reuse::proxy()
        }
        Some("--native-reuse") => {
            native_reuse::run_fixture("dsh");
            ExitCode::SUCCESS
        }
        Some("native-reuse-drive") => {
            run(
                native_reuse::drive(BackendId::Dsh, &std::env::current_exe().unwrap()),
                300,
            );
            ExitCode::SUCCESS
        }
        Some("--profile" | "acp") => {
            peer();
            ExitCode::SUCCESS
        }
        Some("--native-continuation") => {
            let case = std::env::args()
                .nth(2)
                .expect("choose a DSH continuation case");
            run(continuation::check(&case), 150);
            ExitCode::SUCCESS
        }
        Some(flag @ ("--native" | "--native-parity" | "--native-models" | "--native-tools")) => {
            run(native(flag), 100);
            ExitCode::SUCCESS
        }
        Some("--dispatch") => {
            run(dispatch::fixture(), 60);
            ExitCode::SUCCESS
        }
        Some("--dispatch-native") => {
            run(dispatch::native(), 60);
            ExitCode::SUCCESS
        }
        Some("--dispatch-native-worker") => {
            run(dispatch::native_worker(), 45);
            ExitCode::SUCCESS
        }
        Some("--dispatch-descendant") => dispatch::descendant(),
        Some("--replay-tools") => {
            run(tool_replay(), 40);
            ExitCode::SUCCESS
        }
        Some("--slow-start") => {
            run(fixture(), 100);
            ExitCode::SUCCESS
        }
        Some("--slow-cursor-start") => {
            run(slow_cursor_start(), 100);
            ExitCode::SUCCESS
        }
        Some("--model-selection") => {
            run(model_selection(), 35);
            ExitCode::SUCCESS
        }
        Some("--managed-live") => {
            run(managed_live(), 85);
            ExitCode::SUCCESS
        }
        Some(flag) => panic!("unknown DSH ACP scenario: {flag}"),
        None => {
            scenario("Staged live ACP endpoint", dispatch::fixture());
            scenario(
                "Detached model discovery and confirmed ACP selection",
                model_selection(),
            );
            scenario(
                "Unsupported steering, progress and ordinary FIFO delivery",
                queued_after_refusal(),
            );
            scenario("Routed handoff", desktop_handoff());
            scenario(
                "Cold reopen, cancellation and fresh activation",
                desktop_resume(),
            );
            scenario("One-time reviews and prompt refresh", fixture());
            scenario("Detach and rejoin an active DSH turn", live_rejoin());
            scenario("Native process loss", unconfirmed("process-death"));
            scenario("Mismatched cancellation", unconfirmed("unowned-cancel"));
            scenario("Startup failures", startup_failures());
            ExitCode::SUCCESS
        }
    }
}

fn isolated_child(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear().kill_on_drop(true);
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "PATHEXT",
        "COMSPEC",
        "TMP",
        "TEMP",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

fn scenario(name: &str, future: impl std::future::Future<Output = ()>) {
    println!("{name}");
    run(future, 45);
}

fn run(future: impl std::future::Future<Output = ()>, seconds: u64) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            timeout(Duration::from_secs(seconds), future)
                .await
                .expect("DSH ACP test timed out");
        });
}

struct Client {
    connection: Connection,
    generation: u64,
    binding: Option<Binding>,
    next_id: u64,
    inbox: Vec<ServerMessage>,
    conversation: String,
}

impl Client {
    async fn start(root: &Path, cwd: &Path, native: Option<&Value>) -> (Self, Child) {
        Self::connect(root, cwd, native, None).await
    }

    async fn connect(
        root: &Path,
        cwd: &Path,
        native: Option<&Value>,
        desktop_target: Option<AttachTarget>,
    ) -> (Self, Child) {
        let desktop = desktop_target.is_some();
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(
            root.join("config/config.toml"),
            "permissions.level = 'manual'\n",
        )
        .unwrap();
        let endpoint = Endpoint::new(root.join("state")).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut cmd = isolated_child(&exe);
        cmd.arg("--state-dir")
            .arg(endpoint.state_dir())
            .env("EAGENT_CONFIG_DIR", root.join("config"));
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
        ] {
            cmd.env(key, root);
        }
        if let Some(config) = native {
            if let (Some(node), Some(launcher)) =
                (config["node"].as_str(), config["launcher"].as_str())
            {
                let shim = root.join(if cfg!(windows) {
                    "dsh-probe.cmd"
                } else {
                    "dsh-probe"
                });
                let contents = if cfg!(windows) {
                    "@echo off\r\n\"%E_TEST_DSH_NODE%\" \"%E_TEST_DSH_SCRIPT%\" %*\r\n"
                } else {
                    "#!/bin/sh\nexec \"$E_TEST_DSH_NODE\" \"$E_TEST_DSH_SCRIPT\" \"$@\"\n"
                };
                fs::write(&shim, contents).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
                }
                cmd.env("EAGENT_DSH_ACP_EXECUTABLE", shim)
                    .env("E_TEST_DSH_NODE", node)
                    .env("E_TEST_DSH_SCRIPT", launcher);
            } else {
                cmd.env_remove("EAGENT_DSH_ACP_EXECUTABLE");
            }
            cmd.env("DSH_HOME", cwd.join("home"))
                .env("HOME", cwd)
                .env("USERPROFILE", cwd)
                .env("DEEPSEEK_BASE_URL", config["baseUrl"].as_str().unwrap())
                .env("DEEPSEEK_API_KEY", if config["live"] == true {
                    std::env::var_os("DEEPSEEK_API_KEY").filter(|key| !key.is_empty())
                        .expect("set DEEPSEEK_API_KEY to a credential authorized for the live probe")
                } else { "sk-local-acp-probe".into() })
                .env("DSH_TELEMETRY_DISABLED", "1")
                .env("NO_PROXY", "127.0.0.1,localhost");
            if config["live"] != true {
                let base = config["baseUrl"].as_str().unwrap();
                assert!(base.starts_with("http://127.0.0.1:"));
                cmd.env("NODE_USE_ENV_PROXY", "1")
                    .env("HTTP_PROXY", base)
                    .env("HTTPS_PROXY", base);
            }
            if config["parity"] == true {
                cmd.env("APPDATA", cwd.join("appdata"))
                    .env("LOCALAPPDATA", cwd.join("localappdata"))
                    .env("XDG_CONFIG_HOME", cwd.join("xdg"));
            } else {
                cmd.env("DSH_PERMISSION_MODE", "workspace-write");
            }
        } else {
            cmd.env("EAGENT_DSH_ACP_EXECUTABLE", &exe)
                .env("DSH_HOME", root.join("dsh-home"))
                .env("CURSOR_CONFIG_DIR", root.join("cursor-config"));
        }
        let mut server = cmd.spawn().unwrap();
        let mut connection = loop {
            assert!(server.try_wait().unwrap().is_none());
            if let Ok(connection) = endpoint.connect().await {
                break connection;
            }
            sleep(Duration::from_millis(15)).await;
        };
        use e_runtime::prompt::{Frontend, Section};
        let frontend = if desktop {
            Frontend::Desktop
        } else {
            Frontend::Tui
        };
        let target = desktop_target.unwrap_or_else(|| new_dsh(cwd));
        let expected = match &target {
            AttachTarget::NewAntigravity { .. } => BackendId::Antigravity,
            AttachTarget::NewCursor { .. } => BackendId::Cursor,
            _ => BackendId::Dsh,
        };
        connection
            .send(&ClientMessage::AttachWithPrompts {
                frontend,
                target,
                continuity: None,
            })
            .await
            .unwrap();
        let settings = connection
            .recv::<e_runtime::prompt::Settings>()
            .await
            .unwrap()
            .unwrap();
        assert!(settings.tui.is_empty());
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
        let response = connection.recv::<ServerMessage>().await.unwrap().unwrap();
        let ServerMessage::Attached {
            binding: None,
            control,
            conversation,
            backend,
            ..
        } = response
        else {
            panic!(
                "expected detached attachment: {}",
                serde_json::to_string(&response).unwrap()
            )
        };
        assert_eq!(backend, expected);
        assert!(control.controller);
        (
            Self {
                connection,
                binding: None,
                generation: control.generation,
                next_id: 1,
                inbox: Vec::new(),
                conversation,
            },
            server,
        )
    }

    async fn act(&mut self, action: Action) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.connection
            .send(&ClientMessage::Act {
                id,
                generation: self.generation,
                binding: self.binding,
                action,
            })
            .await
            .unwrap();
        id
    }

    async fn submit(&mut self, text: &str) -> u64 {
        self.act(Action::Submit {
            text: text.into(),
            route: Route {
                backend: BackendId::Dsh,
                model: None,
            },
            delivery: PromptDelivery::Asap,
        })
        .await
    }

    async fn receive(&mut self) -> ServerMessage {
        let msg = self.connection.recv().await.unwrap().unwrap();
        if let ServerMessage::Update {
            update: Update::Failure(ref message),
            ..
        } = msg
        {
            eprintln!("Service failure: {message}");
        }
        if let ServerMessage::Update {
            update: Update::Binding(binding),
            ..
        } = &msg
        {
            self.binding = *binding;
        }
        if let ServerMessage::Error { message } = &msg {
            panic!("{message}");
        }
        msg
    }

    async fn receive_until(&mut self, predicate: impl Fn(&ServerMessage) -> bool) -> ServerMessage {
        if let Some(i) = self.inbox.iter().position(&predicate) {
            return self.inbox.remove(i);
        }
        loop {
            let msg = self.receive().await;
            if predicate(&msg) {
                return msg;
            }
            self.inbox.push(msg);
        }
    }

    async fn reply(&mut self, id: u64) -> Option<String> {
        let ServerMessage::Reply { error, .. } = self
            .receive_until(
                |msg| matches!(msg, ServerMessage::Reply { id: actual, .. } if *actual == id),
            )
            .await
        else {
            unreachable!()
        };
        error
    }

    async fn ready_prompt(&mut self) {
        self.receive_until(|msg| {
            matches!(
                msg,
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        AgentStatus::Running
                    ))),
                    ..
                }
            )
        })
        .await;
    }

    async fn approval(&mut self, argument: &str, reason: ApprovalReason) -> ApprovalReview {
        let ServerMessage::Update {
            update:
                Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                    review: Some(review),
                    ..
                })),
            ..
        } = self
            .receive_until(|msg| {
                matches!(
                    msg,
                    ServerMessage::Update {
                        update: Update::Agent(AgentEvent::Interaction(
                            InteractionEvent::Approval { .. }
                        )),
                        ..
                    }
                )
            })
            .await
        else {
            unreachable!()
        };
        assert!(
            review.fields.iter().any(|field| field.value == argument),
            "{review:?}"
        );
        assert_eq!(Some(review.key.binding), self.binding);
        assert_eq!(review.policy_reason, Some(reason));
        review
    }

    async fn finish(&mut self, reason: &str) {
        self.receive_until(|msg| ended(msg, reason)).await;
        self.receive_until(|msg| {
            matches!(
                msg,
                ServerMessage::Update {
                    update: Update::Agent(AgentEvent::Session(SessionEvent::Status(
                        AgentStatus::Idle
                    ))),
                    ..
                }
            )
        })
        .await;
    }

    async fn finish_cancellation(&mut self) -> bool {
        if cfg!(windows) {
            self.finish("cancelled").await;
            assert!(self.binding.is_none());
            return true;
        }
        self.receive_until(|msg| {
            matches!(
                msg,
                ServerMessage::Update {
                    update: Update::Binding(None),
                    ..
                }
            )
        })
        .await;
        assert!(!self.inbox.iter().any(|msg| ended(msg, "cancelled")));
        let retry = self.submit("must-not-dispatch").await;
        assert!(self
            .reply(retry)
            .await
            .unwrap()
            .contains("previous native work"));
        false
    }

    async fn answer(&mut self, expected: &str) {
        self.receive_until(|msg| matches!(fact(msg), Some(TimelineFact::AssistantMessage { text, .. }) if text.contains(expected))).await;
    }
}

fn fact(msg: &ServerMessage) -> Option<&TimelineFact> {
    match msg {
        ServerMessage::Update {
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            ..
        } => Some(&record.fact),
        _ => None,
    }
}

fn ended(msg: &ServerMessage, reason: &str) -> bool {
    matches!(fact(msg), Some(TimelineFact::TurnEnd { reason: Some(actual), .. }) if actual == reason)
}

fn new_dsh(cwd: &Path) -> AttachTarget {
    AttachTarget::NewDsh {
        cwd: Some(cwd.to_owned()),
        executable: None,
    }
}

async fn discover(root: &Path, cwd: &Path) -> Vec<e_runtime::agent::ModelProvider> {
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mut conn = endpoint.connect().await.unwrap();
    conn.send(&ClientMessage::LocalCatalog {
        request: CatalogRequest::Models {
            backend: BackendId::Dsh,
            cwd: cwd.into(),
        },
    })
    .await
    .unwrap();
    let CatalogReply::Models(result) = conn.recv().await.unwrap().unwrap() else {
        panic!("expected model directory")
    };
    result.unwrap()
}

async fn model_selection() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    fs::write(cwd.join("model-selection"), "").unwrap();
    let profile = cwd.join("dsh-home/profiles/acp");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("cordis.yml"), "native sentinel").unwrap();
    fs::write(profile.join("cordis.patch.yml"), "[]").unwrap();
    let (mut client, mut server) = Client::connect(cwd, cwd, None, Some(new_dsh(cwd))).await;
    let providers = discover(cwd, cwd).await;
    let [provider] = providers.as_slice() else {
        panic!("expected configured provider")
    };
    assert_eq!(provider.id, "fixture");
    assert_eq!(
        provider
            .models
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["default", "family/selected"]
    );
    assert_eq!(provider.models[1].name, "Selected Model");
    assert_eq!(provider.models[1].context_window, Some(64000));
    assert_eq!(
        provider.models[1].reasoning.as_ref().unwrap().efforts.len(),
        1
    );
    assert_eq!(
        provider.models[0]
            .reasoning
            .as_ref()
            .unwrap()
            .efforts
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["low", "high", "max"]
    );
    assert_eq!(
        fs::read_to_string(profile.join("cordis.yml")).unwrap(),
        "native sentinel"
    );
    let trace = cwd.join("acp-fixture.log");
    assert!(
        !trace.exists(),
        "model discovery must not launch in the real workspace"
    );

    for (text, effort) in [
        ("route-first", Some("high")),
        ("route-second", Some("low")),
        ("route-effort-default", None),
        ("route-default", None),
        ("route-failed", Some("max")),
    ] {
        let model = (text != "route-default").then(|| ModelSelection {
            provider: "fixture".into(),
            model: "family/selected".into(),
            reasoning_effort: effort.map(str::to_owned),
        });
        let id = client
            .act(Action::Submit {
                text: text.into(),
                route: Route {
                    backend: BackendId::Dsh,
                    model,
                },
                delivery: PromptDelivery::Asap,
            })
            .await;
        assert_eq!(client.reply(id).await, None);
        if text == "route-failed" {
            client.receive_until(|msg| matches!(msg, ServerMessage::Update { update: Update::Submissions(entries), .. }
                if entries.iter().any(|entry| entry.text == text
                    && entry.phase == e_runtime::prompt_queue::SubmissionPhase::Uncertain
                    && entry.display.as_ref().and_then(|d| d.failure.as_deref()).is_some_and(|msg| msg.contains("did not confirm the requested route"))))).await;
        } else {
            client.answer(text).await;
            client.finish("end_turn").await;
        }
    }
    assert_eq!(
        fs::read_to_string(trace).unwrap(),
        "launch\nroute-first\nroute-second\nroute-effort-default\nlaunch\nroute-default\n"
    );
    stop_server(&mut server).await;
}

fn compact(instructions: &str) -> Action {
    Action::NativeControl {
        control: e_runtime::shared_session::NativeControl::Compact {
            instructions: instructions.into(),
        },
    }
}

async fn queued_after_refusal() {
    use e_runtime::prompt_queue::SubmissionPhase;
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let (mut client, mut server) = Client::start(cwd, cwd, None).await;
    let detached = client.act(compact("")).await;
    assert!(client.reply(detached).await.is_some());
    assert!(!cwd.join("acp-fixture.log").exists());
    let id = client.submit("queue-source").await;
    assert_eq!(client.reply(id).await, None);
    client
        .receive_until(|msg| {
            matches!(
                msg,
                ServerMessage::Update {
                    update: Update::SubmissionEcho { .. },
                    ..
                }
            )
        })
        .await;
    for text in ["queue-removed", "queue-asap"] {
        let id = client.submit(text).await;
        assert_eq!(client.reply(id).await, None);
        let message = client
            .receive_until(|msg| {
                matches!(msg, ServerMessage::Update { update: Update::Submissions(entries), .. }
                if entries.first().is_some_and(|s| s.text == text && s.phase == SubmissionPhase::Waiting))
            })
            .await;
        let ServerMessage::Update {
            update: Update::Submissions(entries),
            ..
        } = message
        else {
            unreachable!()
        };
        assert!(
            !client.inbox.iter().any(|msg| matches!(msg, ServerMessage::Update { update: Update::Submissions(entries), .. }
                if entries.iter().any(|s| s.text == text && s.phase == SubmissionPhase::Steering))),
            "reported unsupported steering"
        );
        let submission = entries[0].id;
        if text == "queue-removed" {
            let remove = client
                .act(Action::WithdrawAsap {
                    submission,
                    confirmation: None,
                })
                .await;
            assert_eq!(client.reply(remove).await, None);
        }
    }
    let b = client
        .act(Action::Submit {
            text: "queue-after".into(),
            route: Route {
                backend: BackendId::Dsh,
                model: None,
            },
            delivery: PromptDelivery::AfterTurn,
        })
        .await;
    assert_eq!(client.reply(b).await, None);
    fs::write(cwd.join("release-queue"), []).unwrap();
    for expected in ["progress", "answer-queue-asap", "answer-queue-after"] {
        client.answer(expected).await;
        client.finish("end_turn").await;
    }
    for msg in &client.inbox {
        if let ServerMessage::Update { update, .. } = msg {
            match update {
                Update::Failure(message) => panic!("unexpected queue failure: {message}"),
                Update::Submissions(entries) => assert!(
                    !entries.iter().any(|s| s.phase == SubmissionPhase::Steering),
                    "retried unsupported steering"
                ),
                _ => (),
            }
        }
    }
    let options = client.act(compact("retain decisions")).await;
    assert!(client
        .reply(options)
        .await
        .unwrap()
        .contains("does not support"));
    let bare = client.act(compact("")).await;
    assert_eq!(client.reply(bare).await, None);
    client.receive_until(|msg| matches!(msg, ServerMessage::Update { update: Update::Notice(text), .. } if text == e_runtime::shared_session::LOCAL_COMPACT_NOTICE)).await;
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nqueue-source\nqueue-asap\nqueue-after\n"
    );
    let target = AttachTarget::Existing {
        conversation: client.conversation.clone(),
        cursor: None,
    };
    stop_server(&mut server).await;
    let (mut reopened, mut server) = Client::connect(cwd, cwd, None, Some(target)).await;
    let mut inputs = Vec::new();
    loop {
        let history = reopened
            .receive_until(|msg| matches!(msg, ServerMessage::History { .. }))
            .await;
        let ServerMessage::History { entries, before } = history else {
            unreachable!()
        };
        inputs.splice(
            ..0,
            entries.into_iter().filter_map(|entry| match entry.fact {
                HistoryFact::User(text) => Some(text),
                _ => None,
            }),
        );
        let Some(before) = before else { break };
        reopened
            .connection
            .send(&ClientMessage::Older { before })
            .await
            .unwrap();
    }
    assert_eq!(inputs, ["queue-source", "queue-asap", "queue-after"]);
    stop_server(&mut server).await;
}

async fn desktop_resume() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let (mut client, mut server) = Client::connect(cwd, cwd, None, Some(new_dsh(cwd))).await;
    let first = client.submit("first").await;
    assert_eq!(client.reply(first).await, None);
    client.finish("end_turn").await;
    let compact = client.act(compact("")).await;
    assert!(client
        .reply(compact)
        .await
        .unwrap()
        .contains("No older complete turn"));
    let target = AttachTarget::Existing {
        conversation: client.conversation.clone(),
        cursor: None,
    };
    stop_server(&mut server).await;
    let (mut client, mut server) = Client::connect(cwd, cwd, None, Some(target)).await;
    let cancel = client.submit("cancel-early").await;
    assert_eq!(client.reply(cancel).await, None);
    client.ready_prompt().await;
    fs::write(cwd.join("release-cancel"), "").unwrap();
    let interrupt = client.act(Action::Interrupt).await;
    assert_eq!(client.reply(interrupt).await, None);
    if !client.finish_cancellation().await {
        stop_server(&mut server).await;
        return;
    }
    let next = client.submit("to-dsh").await;
    assert_eq!(client.reply(next).await, None);
    client.answer("answer-to-dsh").await;
    client.finish("end_turn").await;
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nfirst\nlaunch\ncancel-early\nlaunch\nto-dsh\n"
    );
    stop_server(&mut server).await;
}

async fn desktop_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let target = AttachTarget::NewAntigravity {
        cwd: Some(cwd.to_owned()),
        executable: Some(std::env::current_exe().unwrap()),
        route: None,
    };
    let (mut client, mut server) = Client::connect(cwd, cwd, None, Some(target)).await;
    for (backend, text) in [
        (BackendId::Antigravity, "first"),
        (BackendId::Dsh, "to-dsh"),
        (BackendId::Dsh, "follow-up"),
        (BackendId::Antigravity, "back"),
    ] {
        let id = client
            .act(Action::Submit {
                text: text.into(),
                route: Route {
                    backend,
                    model: None,
                },
                delivery: PromptDelivery::Asap,
            })
            .await;
        assert_eq!(client.reply(id).await, None, "{text}");
        client.answer(&format!("answer-{text}")).await;
        client.finish("end_turn").await;
        let echoes = client.inbox.iter().filter(|msg| {
            let ServerMessage::Update {
                update: Update::SubmissionEcho { record, .. },
                ..
            } = msg
            else {
                return false;
            };
            matches!(&record.fact, TimelineFact::UserMessage { text: echoed, .. } if echoed == text)
        });
        assert_eq!(echoes.count(), 1, "expected one clean echo for {text}");
    }
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nfirst\nlaunch\nto-dsh\nfollow-up\nlaunch\nback\n"
    );
    stop_server(&mut server).await;
}

async fn fixture() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let (mut client, mut server) = Client::start(cwd, cwd, None).await;
    let trace = cwd.join("acp-fixture.log");
    assert!(
        !trace.exists(),
        "attaching without a send started a native worker"
    );
    if std::env::args().nth(1).as_deref() == Some("--slow-start") {
        fs::write(cwd.join("slow-start"), []).unwrap();
    }
    let first = client.submit("first").await;
    client.answer("answer-first").await;
    assert_eq!(client.reply(first).await, None);
    client.finish("end_turn").await;
    let original = client.binding.expect("active DSH ACP binding");
    let full = client
        .act(Action::SetSessionPermission {
            level: Some(e_runtime::PermissionLevel::Full),
        })
        .await;
    assert_eq!(client.reply(full).await, None);
    let recovery = client.submit("recovery").await;
    assert_eq!(client.reply(recovery).await, None);
    client.answer("recovered").await;
    client.finish("end_turn").await;
    let reset = client
        .act(Action::SetSessionPermission { level: None })
        .await;
    assert_eq!(client.reply(reset).await, None);
    let second = client.submit("approval").await;
    assert_eq!(client.reply(second).await, None);
    let message = client.receive_until(|msg| matches!(fact(msg), Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(), TimelineFact::ToolCall(call) if call.id == "one-tool"))).await;
    let Some(TimelineFact::ToolSnapshot {
        fact: call,
        snapshot,
    }) = fact(&message)
    else {
        unreachable!()
    };
    let TimelineFact::ToolCall(call) = call.as_ref() else {
        unreachable!()
    };
    assert_eq!(call.label, "pwsh");
    assert_eq!(call.capability, e_runtime::agent::ToolCapability::Command);
    let thoughts = client
        .inbox
        .iter()
        .filter_map(|msg| match fact(msg) {
            Some(TimelineFact::AssistantMessage {
                text,
                reasoning,
                turn: Some(turn),
                step: Some(step),
                ..
            }) if text.is_empty() && reasoning.starts_with("Public thought ") => {
                Some((*turn, *step, reasoning.as_str()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        matches!(thoughts.as_slice(), [(a, first, "Public thought one"), (b, second, "Public thought two")] if a == b && first != second)
    );
    assert!(call.reference.is_some());
    let preview = snapshot
        .load(&cwd.join("state"), &client.conversation)
        .unwrap();
    assert!(snapshot.raw_call.is_none());
    let encoded = serde_json::to_string(&preview).unwrap();
    assert!(encoded.contains("exact-request"));
    assert!(!encoded.contains("Fixture review") && !encoded.contains("danger-full-access"));
    let metadata = call.metadata.as_ref().unwrap();
    assert_eq!(metadata.operation, Operation::Command);
    assert_eq!(metadata.shell.as_deref(), Some("pwsh"));
    assert_eq!(metadata.availability, Some(OperandAvailability::Present));
    let review = client
        .approval("exact-request", ApprovalReason::ManualPolicy)
        .await;
    let workdir = review.fields.iter().find(|f| f.label == "workdir").unwrap();
    let workdir = Path::new(&workdir.value);
    assert!(workdir.is_absolute());
    assert_eq!(workdir.canonicalize().unwrap(), cwd.canonicalize().unwrap());
    assert!(review
        .fields
        .iter()
        .any(|f| f.label == "sandbox_permissions" && f.value == "danger-full-access"));
    let key = review.key;
    let automatic = client
        .act(Action::SetSessionPermission {
            level: Some(PermissionLevel::Automatic),
        })
        .await;
    assert_eq!(client.reply(automatic).await, None);
    assert_eq!(
        client
            .approval("exact-request", ApprovalReason::NativeReview)
            .await
            .key,
        key
    );
    client.inbox.retain(|msg| {
        !matches!(
            msg,
            ServerMessage::Update {
                update: Update::Permissions(_),
                ..
            }
        )
    });
    let full = client
        .act(Action::SetSessionPermission {
            level: Some(PermissionLevel::Full),
        })
        .await;
    assert_eq!(client.reply(full).await, None);
    client.receive_until(|msg| matches!(msg, ServerMessage::Update { update: Update::Permissions(permissions), .. } if permissions.session == Some(PermissionLevel::Full))).await;
    let wrong = ApprovalKey {
        binding: Binding {
            epoch: original.epoch + 1,
            ..original
        },
        request_id: key.request_id.clone(),
    };
    let stale = client
        .act(Action::DecideApproval {
            key: wrong,
            decision: ApprovalDecision::Approve,
        })
        .await;
    assert!(client.reply(stale).await.is_some());
    let decision = client
        .act(Action::DecideApproval {
            key: key.clone(),
            decision: ApprovalDecision::Deny,
        })
        .await;
    assert!(client.reply(decision).await.is_some());
    let result = client.receive_until(|msg| matches!(fact(msg), Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(), TimelineFact::ToolResult { activity_id, .. } if activity_id == "sparse-exit"))).await;
    let withdrawn = client.inbox.iter().position(|msg| matches!(msg, ServerMessage::Update { update: Update::Agent(AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key: retired })), .. } if *retired == key)).unwrap();
    let terminal = client.inbox.iter().position(|msg| matches!(fact(msg), Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(), TimelineFact::ToolResult { activity_id, .. } if activity_id == "one-tool"))).unwrap();
    assert!(
        withdrawn < terminal,
        "review withdrawal must precede the result"
    );
    assert_eq!(client.inbox.iter().filter(|msg| matches!(fact(msg), Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(), TimelineFact::ToolCall(call) if call.id == "one-tool"))).count(), 0, "late update revived a settled call");
    assert!(client.inbox.iter().any(|msg| matches!(fact(msg), Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(), TimelineFact::ToolCall(call) if call.id == "title-only" && call.capability == e_runtime::agent::ToolCapability::Generic))));
    assert!(
        matches!(fact(&result), Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(), TimelineFact::ToolResult { state:e_runtime::agent::ActivityState::Failure, execution_metrics:Some(metrics), .. } if metrics.exit_code == Some(7))),
        "sparse completion lost the exit code"
    );
    client.answer("allowed-once").await;
    client.finish("end_turn").await;
    let stale = client
        .act(Action::DecideApproval {
            key,
            decision: ApprovalDecision::Approve,
        })
        .await;
    assert!(client.reply(stale).await.is_some());
    assert_eq!(client.binding, Some(original));

    let cancelled = client.submit("cancel").await;
    client.answer("before-cancel").await;
    assert_eq!(client.reply(cancelled).await, None);
    let interrupt = client.act(Action::Interrupt).await;
    assert_eq!(client.reply(interrupt).await, None);
    let held = client.submit("not-dispatched").await;
    assert!(client.reply(held).await.unwrap().contains("teardown"));
    fs::write(cwd.join("release-cancel"), "").unwrap();
    if !client.finish_cancellation().await {
        stop_server(&mut server).await;
        return;
    }
    assert!(!client.inbox.iter().any(|msg| matches!(fact(msg), Some(TimelineFact::AssistantMessage { text, .. }) if text.contains("stale-output"))));
    let after = client.submit("replacement").await;
    client.answer("answer-replacement").await;
    assert_eq!(client.reply(after).await, None);
    client.finish("end_turn").await;
    assert_ne!(client.binding, Some(original));
    let before_refresh = client.binding;
    let save = client
        .act(Action::SavePrompts {
            edit: Box::new(e_runtime::prompt::Edit {
                before: Default::default(),
                after: e_runtime::prompt::Settings {
                    common: "ACP_NEW_GUIDANCE".into(),
                    ..Default::default()
                },
                sections: vec![],
            }),
        })
        .await;
    assert_eq!(client.reply(save).await, None);
    let refreshed = client.submit("refreshed").await;
    assert_eq!(client.reply(refreshed).await, None);
    client.answer("answer-refreshed").await;
    client.finish("end_turn").await;
    assert_ne!(client.binding, before_refresh);
    let lines = fs::read_to_string(&trace).unwrap();
    assert_eq!(
        lines.lines().collect::<Vec<_>>(),
        [
            "launch",
            "first",
            "recovery",
            "approval",
            "cancel",
            "launch",
            "replacement",
            "launch",
            "refreshed"
        ]
    );
    let target = AttachTarget::Existing {
        conversation: client.conversation.clone(),
        cursor: None,
    };
    stop_server(&mut server).await;
    let (mut reopened, mut server) = Client::connect(cwd, cwd, None, Some(target)).await;
    let mut snapshot = None;
    loop {
        let history = reopened
            .receive_until(|msg| matches!(msg, ServerMessage::History { .. }))
            .await;
        let encoded = serde_json::to_string(&history).unwrap();
        assert!(!encoded.contains("Fixture review") && !encoded.contains("Fixture command"));
        assert!(!encoded.contains("Public thought"));
        let ServerMessage::History { entries, before } = history else {
            unreachable!()
        };
        snapshot = snapshot.or_else(|| {
            entries.into_iter().find_map(|entry| match entry.fact {
                HistoryFact::ToolSnapshot {
                    facts, snapshot, ..
                } if facts.shell.as_deref() == Some("pwsh")
                    && facts.operation == Some(Operation::Command) =>
                {
                    Some(snapshot)
                }
                _ => None,
            })
        });
        let Some(before) = before else { break };
        reopened
            .connection
            .send(&ClientMessage::Older { before })
            .await
            .unwrap();
    }
    let snapshot = snapshot.expect("reopen lost the DSH command observation");
    let facts = snapshot
        .load(&cwd.join("state"), &reopened.conversation)
        .unwrap();
    assert!(
        matches!(&facts[..], [TimelineFact::ToolCall(call), TimelineFact::ToolResult { .. }]
        if call.metadata.as_ref().unwrap().availability == Some(OperandAvailability::Present))
    );
    assert!(serde_json::to_string(&facts)
        .unwrap()
        .contains("exact-request"));
    assert_eq!(
        fs::read_to_string(trace).unwrap(),
        lines,
        "a cold reopen must not activate DSH"
    );
    stop_server(&mut server).await;
}

async fn stop_server(server: &mut Child) {
    #[cfg(windows)]
    server.kill().await.unwrap();
    #[cfg(unix)]
    {
        let pid = i32::try_from(server.id().unwrap()).unwrap();
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        assert!(timeout(Duration::from_secs(8), server.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
    }
}

async fn live_rejoin() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let (mut first, mut server) = Client::start(cwd, cwd, None).await;
    let sent = first.submit("reattach").await;
    assert_eq!(first.reply(sent).await, None);
    first.answer("answer-before-detach").await;
    let binding = first.binding;
    let conversation = first.conversation.clone();
    first.connection.send(&ClientMessage::Detach).await.unwrap();
    drop(first);
    let mut connection = Endpoint::new(cwd.join("state"))
        .unwrap()
        .connect()
        .await
        .unwrap();
    connection
        .send(&ClientMessage::Attach {
            target: AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: None,
            },
        })
        .await
        .unwrap();
    let ServerMessage::Attached {
        binding: restored,
        control,
        ..
    } = connection.recv().await.unwrap().unwrap()
    else {
        panic!("Could not reopen running DSH conversation");
    };
    let mut rejoined = Client {
        connection,
        binding: restored,
        generation: control.generation,
        next_id: 1,
        inbox: vec![],
        conversation,
    };
    if restored.is_none() {
        rejoined
            .receive_until(|msg| {
                matches!(
                    msg,
                    ServerMessage::Update {
                        update: Update::Binding(Some(_)),
                        ..
                    }
                )
            })
            .await;
    }
    assert_eq!(rejoined.binding, binding);
    fs::write(cwd.join("reattached"), "").unwrap();
    rejoined.answer("answer-after-rejoin").await;
    rejoined.finish("end_turn").await;
    assert_eq!(rejoined.binding, binding);
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nreattach\n"
    );
    stop_server(&mut server).await;
}

async fn unconfirmed(input: &str) {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let (mut client, mut server) = Client::start(cwd, cwd, None).await;
    let prompt = client.submit(input).await;
    client.answer("before-failure").await;
    assert_eq!(client.reply(prompt).await, None);
    if input == "unowned-cancel" {
        let cancel = client.act(Action::Interrupt).await;
        assert_eq!(client.reply(cancel).await, None);
    }
    client
        .receive_until(|msg| {
            matches!(
                msg,
                ServerMessage::Update {
                    update: Update::Binding(None),
                    ..
                }
            )
        })
        .await;
    assert!(!client
        .inbox
        .iter()
        .any(|msg| ended(msg, "end_turn") || ended(msg, "cancelled")));
    let next = client.submit("after-loss").await;
    assert_eq!(client.reply(next).await, None);
    client.answer("answer-after-loss").await;
    client.finish("end_turn").await;
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        format!("launch\n{input}\nlaunch\nafter-loss\n")
    );
    stop_server(&mut server).await;
}

async fn slow_cursor_start() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    fs::write(cwd.join("slow-start"), []).unwrap();
    fs::write(cwd.join("cursor-fixture"), []).unwrap();
    let target = AttachTarget::NewCursor {
        cwd: Some(cwd.to_owned()),
        executable: Some(std::env::current_exe().unwrap()),
        route: None,
    };
    let (mut client, mut server) = Client::connect(cwd, cwd, None, Some(target)).await;
    let input = client
        .act(Action::Submit {
            text: "first".into(),
            route: Route {
                backend: BackendId::Cursor,
                model: None,
            },
            delivery: PromptDelivery::Asap,
        })
        .await;
    assert_eq!(client.reply(input).await, None);
    let terminal = client
        .receive_until(|msg| {
            matches!(
                msg,
                ServerMessage::Update {
                    update: Update::Failure(_)
                        | Update::Agent(AgentEvent::Session(SessionEvent::Status(
                            AgentStatus::Idle
                        ))),
                    ..
                }
            )
        })
        .await;
    assert!(
        matches!(
            terminal,
            ServerMessage::Update {
                update: Update::Agent(_),
                ..
            }
        ),
        "{}",
        serde_json::to_string(&terminal).unwrap()
    );
    assert!(client.inbox.iter().any(|msg| matches!(msg, ServerMessage::Update {
        update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))), ..
    } if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text == "answer-first"))));
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nfirst\n"
    );
    stop_server(&mut server).await;
}

async fn startup_failures() {
    for (case, expected, update) in [
        ("incompatible", "ACP v1", true),
        ("no-profile", "--profile acp", true),
        ("auth", "authentication", false),
        ("session-error", "-32603", false),
        ("missing-launcher", "not usable", true),
    ] {
        println!("DSH startup rejection: {case}");
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path();
        fs::write(cwd.join(case), "").unwrap();
        let target = AttachTarget::NewDsh {
            cwd: Some(cwd.to_owned()),
            executable: (case == "missing-launcher").then(|| cwd.join("not-installed.exe")),
        };
        let (mut client, mut server) = Client::connect(cwd, cwd, None, Some(target)).await;
        let prompt = client.submit("do-not-send").await;
        assert_eq!(client.reply(prompt).await, None);
        let ServerMessage::Update {
            update: Update::Failure(error),
            ..
        } = client
            .receive_until(|msg| {
                matches!(
                    msg,
                    ServerMessage::Update {
                        update: Update::Failure(_),
                        ..
                    }
                )
            })
            .await
        else {
            unreachable!()
        };
        assert!(error.contains(expected), "{case}: {error}");
        assert_eq!(
            error.contains("npm install -g @deepseek-ai/dsh"),
            update,
            "{case}: {error}"
        );
        assert!(!error.contains("private-provider-detail"));
        assert_eq!(client.binding, None);
        if case == "missing-launcher" {
            assert!(!cwd.join("acp-fixture.log").exists());
        } else {
            assert_eq!(
                fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
                "launch\n"
            );
        }
        stop_server(&mut server).await;
    }
}

async fn tool_replay() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path();
    fs::write(cwd.join("tool-wire-replay"), []).unwrap();
    let (mut client, mut server) = Client::start(cwd, cwd, None).await;
    observed_tool_turns(&mut client, cwd).await;
    let request = client.submit("preview-tools").await;
    for (id, operand, detail) in [
        ("write", "sample.js", "const before = 1;"),
        ("edit", "sample.js", "const after = 2;"),
        ("glob", "**/*.js", "**/*.js"),
        ("grep", "needle", "needle"),
        ("todo_write", "1/2", "verify changes"),
        ("alias", "resolve_model_alias", "e-agent"),
    ] {
        let msg = client
            .receive_until(|msg| {
                matches!(fact(msg),
            Some(TimelineFact::ToolSnapshot { fact, .. }) if matches!(fact.as_ref(),
                TimelineFact::ToolCall(call) if call.id == id))
            })
            .await;
        let Some(TimelineFact::ToolSnapshot { fact, snapshot }) = fact(&msg) else {
            unreachable!()
        };
        let TimelineFact::ToolCall(call) = fact.as_ref() else {
            unreachable!()
        };
        assert!(call.summary.contains(operand), "{call:?}");
        assert!(!call.label.contains("mcp__"));
        let preview = snapshot
            .load(&cwd.join("state"), &client.conversation)
            .unwrap();
        let body = serde_json::to_string(&preview).unwrap();
        assert!(
            body.contains(detail) && !body.contains("review-only"),
            "{body}"
        );
    }
    assert_eq!(client.reply(request).await, None);
    client.finish("end_turn").await;
    assert_eq!(
        fs::read_to_string(cwd.join("acp-fixture.log")).unwrap(),
        "launch\nprobe-first\nprobe-second\npreview-tools\n"
    );
    stop_server(&mut server).await;
}

// Shared outcome: observe tool identity, result, answer and settlement in order
// through the real service, whether the stdio peer replays or runs DSH itself.
async fn observed_read_turn(client: &mut Client, root: &Path) {
    use e_runtime::agent::ActivityState;
    let request = client.submit("probe-first").await;
    let mut tool = None;
    let mut finished = false;
    loop {
        let msg = client.receive().await;
        assert!(
            !serde_json::to_string(&msg)
                .unwrap()
                .contains("synthetic replay sample"),
            "raw tool output reached the frontend stream"
        );
        let timeline = match fact(&msg) {
            Some(TimelineFact::ToolSnapshot { fact, .. }) => Some(fact.as_ref()),
            other => other,
        };
        match timeline {
            Some(TimelineFact::ToolCall(call)) => {
                assert_eq!(call.capability, e_runtime::agent::ToolCapability::Read);
                assert!(call
                    .metadata
                    .as_ref()
                    .and_then(|m| m.operand.as_deref())
                    .is_some_and(|path| path.ends_with("sample.txt")));
                assert_eq!(tool.get_or_insert_with(|| call.id.clone()), &call.id);
            }
            Some(TimelineFact::ToolResult {
                activity_id, state, ..
            }) => {
                assert_eq!(Some(activity_id), tool.as_ref());
                assert_eq!(*state, ActivityState::Success);
                let Some(TimelineFact::ToolSnapshot { snapshot, .. }) = fact(&msg) else {
                    panic!("missing read preview");
                };
                let preview = snapshot
                    .load(&root.join("state"), &client.conversation)
                    .unwrap();
                assert!(preview.iter().any(|fact| matches!(fact,
                    TimelineFact::ToolResult { output, .. } if output.contains("synthetic replay sample")
                )));
                assert!(!finished, "duplicate tool result");
                finished = true;
            }
            Some(TimelineFact::AssistantMessage { text, .. }) if !text.is_empty() => {
                assert!(finished, "answer preceded the owned tool result");
                assert_eq!(text, "reply probe-first");
                break;
            }
            Some(TimelineFact::TurnEnd { .. }) => panic!("settled before the answer"),
            _ => {
                assert!(!matches!(
                    msg,
                    ServerMessage::Update {
                        update: Update::Failure(_),
                        ..
                    }
                ));
                client.inbox.push(msg);
            }
        }
    }
    assert_eq!(client.reply(request).await, None);
    client.finish("end_turn").await;
}

async fn observed_tool_turns(client: &mut Client, root: &Path) {
    observed_read_turn(client, root).await;
    let binding = client.binding.expect("live binding after first turn");
    let request = client.submit("probe-second").await;
    assert_eq!(client.reply(request).await, None);
    client.answer("reply probe-second").await;
    client.finish("end_turn").await;
    assert_eq!(client.binding, Some(binding));
}

async fn native(flag: &str) {
    let parity = flag == "--native-parity";
    let models = flag == "--native-models";
    let tools = flag == "--native-tools";
    let root = tempfile::tempdir().unwrap();
    let launcher =
        std::env::var_os("E_TEST_DSH_LAUNCHER").expect("set E_TEST_DSH_LAUNCHER to DSH lib/bin.js");
    let probe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/probe-dsh-acp.py");
    let mut fixture = Command::new("python")
        .arg(probe)
        .arg(launcher)
        .arg("--serve-fixture")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut fixture_out = BufReader::new(fixture.stdout.take().unwrap()).lines();
    let mut config: Value =
        serde_json::from_str(&fixture_out.next_line().await.unwrap().unwrap()).unwrap();
    config["parity"] = json!(parity || tools);
    let cwd = Path::new(config["cwd"].as_str().unwrap());
    if tools {
        fs::write(cwd.join("sample.txt"), "synthetic replay sample\n").unwrap();
        let (mut client, mut server) = Client::start(root.path(), cwd, Some(&config)).await;
        observed_tool_turns(&mut client, root.path()).await;
        stop_server(&mut server).await;
        drop(fixture.stdin.take());
        assert!(fixture.wait().await.unwrap().success());
        return;
    }
    let desktop = tempfile::tempdir().unwrap();
    if models {
        let home = cwd.join("home");
        fs::create_dir(&home).unwrap();
        let model = |id: &str, name: &str| json!({"id":id,"name":name,"contextWindow":256000,"maxTokens":32000,"reasoningEfforts":{"low":"low","high":"high"}});
        // JSON is also YAML, so no extra test-side parser or template substitutions.
        let patches = json!([
            {"id":"llm-pi-ai","config":{"providers":{"fixture":{
                "baseURL":config["baseUrl"],"apiKeyEnv":"DEEPSEEK_API_KEY","api":"anthropic-messages",
                "models":[model("route-alpha", "Route Alpha"), model("route-beta", "Route Beta")]
            }}}},
            {"id":"acp","config":{"provider":"fixture","model":"route-alpha"}}
        ]);
        fs::write(home.join("cordis.patch.yml"), patches.to_string()).unwrap();
    }
    let (mut client, mut server) =
        Client::connect(desktop.path(), cwd, Some(&config), Some(new_dsh(cwd))).await;
    if models {
        let providers = discover(desktop.path(), cwd).await;
        assert!(
            providers.iter().any(|provider| provider.id == "fixture"
                && provider
                    .models
                    .iter()
                    .any(|model| model.id == "route-beta" && model.name == "Route Beta")),
            "the isolated ACP session did not produce the configured route"
        );
        assert!(
            !cwd.join("home/profiles").exists(),
            "discovery touched the native profile"
        );
        for (model, effort) in [("route-beta", "high"), ("route-alpha", "low")] {
            println!("Select {model} with {effort} effort");
            let expected = ModelSelection {
                provider: "fixture".into(),
                model: model.into(),
                reasoning_effort: Some(effort.into()),
            };
            let id = client
                .act(Action::Submit {
                    text: format!("probe-{model}"),
                    route: Route {
                        backend: BackendId::Dsh,
                        model: Some(expected.clone()),
                    },
                    delivery: PromptDelivery::Asap,
                })
                .await;
            assert_eq!(client.reply(id).await, None);
            client.receive_until(|msg| matches!(msg, ServerMessage::Update { update: Update::Route(route), .. } if route.model.as_ref() == Some(&expected))).await;
            println!("Confirmed {model}/{effort}");
            client.answer(&format!("reply probe-{model}")).await;
            client.finish("end_turn").await;
            println!("Settled {model}/{effort}");
        }
        stop_server(&mut server).await;
        drop(fixture.stdin.take());
        assert!(fixture.wait().await.unwrap().success());
        return;
    }
    for input in ["probe-first", "probe-second"] {
        let id = client.submit(input).await;
        assert_eq!(client.reply(id).await, None);
        client.answer(&format!("reply {input}")).await;
        client.finish("end_turn").await;
    }
    if parity {
        use e_runtime::shared_session::{BtwState, NativeControl};
        let ask = client
            .act(Action::Btw {
                question: "probe-side".into(),
            })
            .await;
        assert_eq!(client.reply(ask).await, None);
        let ServerMessage::Update{update:Update::Btw{exchange,..},..}=client.receive_until(|m|matches!(m,ServerMessage::Update{update:Update::Btw{exchange,..},..} if exchange.state!=BtwState::Pending)).await else{unreachable!()};
        assert_eq!(
            exchange.state,
            BtwState::Answered("reply probe-side".into())
        );
        let old = client.binding;
        let compact = client
            .act(Action::NativeControl {
                control: NativeControl::Compact {
                    instructions: String::new(),
                },
            })
            .await;
        assert_eq!(client.reply(compact).await, None);
        let id = client.submit("probe-history").await;
        assert_eq!(client.reply(id).await, None);
        client.receive_until(|m|{
            if let ServerMessage::Update{update:Update::Failure(reason),..}=m {panic!("{reason}");}
            assert!(!matches!(m,ServerMessage::Update{update:Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval{..})),..}),"DSH requested interactive approval; not granted");
            matches!(fact(m),Some(TimelineFact::AssistantMessage{text,..}) if text.contains("reply probe-history"))
        }).await;
        client.finish("end_turn").await;
        assert_ne!(old, client.binding);
        stop_server(&mut server).await;
        drop(fixture.stdin.take());
        assert!(fixture.wait().await.unwrap().success());
        println!(
            "Installed DSH ACP: side question, local handoff and model-facing search/read verified"
        );
        return;
    }
    stop_server(&mut server).await;
    let (mut client, mut server) = Client::start(root.path(), cwd, Some(&config)).await;
    for (input, reply) in [
        ("probe-first", "reply probe-first"),
        ("probe-second", "reply probe-second"),
    ] {
        let id = client.submit(input).await;
        client.answer(reply).await;
        assert_eq!(client.reply(id).await, None);
        client.finish("end_turn").await;
    }
    let parent = client.submit("probe-parent").await;
    fixture
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"wait-child\n")
        .await
        .unwrap();
    assert_eq!(
        fixture_out.next_line().await.unwrap().as_deref(),
        Some("true")
    );
    assert!(
        timeout(
            Duration::from_millis(400),
            client.receive_until(|msg| ended(msg, "end_turn"))
        )
        .await
        .is_err(),
        "DSH reported success while its native child was blocked"
    );
    fixture
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"release-child\n")
        .await
        .unwrap();
    assert_eq!(client.reply(parent).await, None);
    client.finish("end_turn").await;

    if cfg!(windows) {
        let approve = client.submit("probe-approval").await;
        let key = client
            .approval(
                "Write-Output approval-fixture-only",
                ApprovalReason::ManualPolicy,
            )
            .await
            .key;
        assert!(client.inbox.iter().any(|message| match fact(message) {
            Some(TimelineFact::ToolSnapshot { fact, snapshot }) => matches!(fact.as_ref(), TimelineFact::ToolCall(call)
                if call.id == "toolu_probe_approval" && call.label == "pwsh"
                    && call.metadata.as_ref().and_then(|m| m.availability) == Some(OperandAvailability::Present)
                    && serde_json::to_string(call).unwrap().contains("Write-Output approval-fixture-only")
                    && snapshot.raw_call.is_none()),
            _ => false,
        }), "the installed CLI did not project the pwsh command");
        let decision = client
            .act(Action::DecideApproval {
                key,
                decision: ApprovalDecision::Deny,
            })
            .await;
        assert_eq!(client.reply(decision).await, None);
        assert_eq!(client.reply(approve).await, None);
        client.finish("end_turn").await;
    }

    if cfg!(unix) {
        managed_roundtrip(
            &mut client,
            root.path(),
            "probe-managed-parent",
            "reply probe-managed-child",
            "managed-result-consumed",
        )
        .await;
    }

    let old = client.binding;
    let cancel = client.submit("probe-cancel").await;
    client.ready_prompt().await;
    fixture
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"wait-slow\n")
        .await
        .unwrap();
    assert_eq!(
        fixture_out.next_line().await.unwrap().as_deref(),
        Some("true")
    );
    let interrupt = client.act(Action::Interrupt).await;
    assert_eq!(client.reply(interrupt).await, None);
    assert_eq!(client.reply(cancel).await, None);
    if !client.finish_cancellation().await {
        println!("Installed DSH ACP: natural settlement and delegation verified; cancellation held without claiming descendant teardown");
        stop_server(&mut server).await;
        drop(fixture.stdin.take());
        assert!(fixture.wait().await.unwrap().success());
        return;
    }
    assert!(client.binding.is_none());
    let replacement = client.submit("probe-recovery").await;
    client.answer("reply probe-recovery").await;
    assert_eq!(client.reply(replacement).await, None);
    client.finish("end_turn").await;
    assert_ne!(client.binding, old);
    timeout(
        Duration::from_secs(20),
        managed_roundtrip(
            &mut client,
            root.path(),
            "probe-managed-parent",
            "reply probe-managed-child",
            "managed-result-consumed",
        ),
    )
    .await
    .expect("managed round-trip did not settle");
    client.inbox.clear();
    timeout(
        Duration::from_secs(22),
        retire_with_pending_result(
            &mut client,
            root.path(),
            fixture.stdin.as_mut().unwrap(),
            &mut fixture_out,
        ),
    )
    .await
    .expect("managed result did not follow the next user send after cancellation");
    println!("Installed DSH ACP: natural settlement, approval, managed round-trip and recovery of an unsent result verified");
    stop_server(&mut server).await;
    drop(fixture.stdin.take());
    assert!(fixture.wait().await.unwrap().success());
}

async fn retire_with_pending_result(
    client: &mut Client,
    state_root: &Path,
    fixture_in: &mut tokio::process::ChildStdin,
    fixture_out: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
) {
    let input = client.submit("probe-managed-retire").await;
    loop {
        let msg = client.receive().await;
        match msg {
            ServerMessage::Update {
                update:
                    Update::ChildSettled {
                        succeeded: true, ..
                    },
                ..
            } => break,
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => panic!("{message}"),
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        label,
                        review: Some(review),
                        ..
                    })),
                ..
            } => {
                assert!(
                    label.contains("e_delegate")
                        && review
                            .fields
                            .iter()
                            .any(|field| field.value.contains("probe-managed-child")),
                    "unexpected approval: {label}"
                );
                client
                    .act(Action::DecideApproval {
                        key: review.key,
                        decision: ApprovalDecision::Approve,
                    })
                    .await;
            }
            msg if ended(&msg, "end_turn") => panic!("parent completed before cancellation"),
            msg => client.inbox.push(msg),
        }
    }
    assert_eq!(client.reply(input).await, None);
    fixture_in.write_all(b"wait-retiring\n").await.unwrap();
    assert_eq!(
        fixture_out.next_line().await.unwrap().as_deref(),
        Some("true")
    );
    let interrupt = client.act(Action::Interrupt).await;
    assert_eq!(client.reply(interrupt).await, None);
    client.finish("cancelled").await;
    assert!(client.binding.is_none());
    let tasks = Store::read_task_list(
        state_root.join("state"),
        ConversationId::parse(&client.conversation).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(tasks.len(), 2, "{tasks:?}");
    let pending = tasks
        .iter()
        .find(|task| {
            task.child_state == TaskChildState::Completed
                && task.delivery_state == TaskDeliveryState::Pending
        })
        .expect("unsent completion");
    let send = client.submit("probe-return-once").await;
    assert_eq!(client.reply(send).await, None);
    client
        .answer(&format!("managed-recovered-{}", pending.id.as_str()))
        .await;
    client.finish("end_turn").await;
    let after = Store::read_task_list(
        state_root.join("state"),
        ConversationId::parse(&client.conversation).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(after.len(), 2);
    assert!(
        after
            .iter()
            .all(|t| t.delivery_state == TaskDeliveryState::Consumed),
        "{after:?}"
    );
}

async fn managed_live() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("workspace");
    fs::create_dir(&cwd).unwrap();
    let base = std::env::var("DEEPSEEK_BASE_URL")
        .expect("set DEEPSEEK_BASE_URL to the authorized live Messages endpoint base");
    assert!(
        url::Url::parse(&base).is_ok_and(|url| url.scheme() == "https"),
        "live probe requires HTTPS"
    );
    let config = json!({"baseUrl":base,"live":true});
    let (mut client, mut server) = Client::start(root.path(), &cwd, Some(&config)).await;
    managed_roundtrip(&mut client, root.path(),
        "Compatibility check. Say you are starting, then call the MCP e_delegate tool exactly once with agent dsh, label Probe, and prompt 'Reply with only DSH_CHILD_TEST_OK. Do not use tools or touch files.'. End the turn. When the application sends the result, repeat the returned marker. Do not use other tools or touch files.",
        "DSH_CHILD_TEST_OK", "DSH_CHILD_TEST_OK").await;
    stop_server(&mut server).await;
    println!("Live DSH parent and child through e-server: managed result confirmed");
}

async fn managed_roundtrip(
    client: &mut Client,
    state_root: &Path,
    input: &str,
    expected: &str,
    acknowledgement: &str,
) {
    let managed_binding = client.binding;
    let managed = client.submit(input).await;
    let mut approved = false;
    loop {
        match client.receive().await {
            ServerMessage::Update {
                update:
                    Update::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        label,
                        review: Some(review),
                        ..
                    })),
                ..
            } => {
                assert!(
                    !approved
                        && label.contains("e_delegate")
                        && review.fields.iter().any(|field| field
                            .value
                            .contains(expected.trim_start_matches("reply "))),
                    "unexpected approval: {label} {review:?}"
                );
                approved = true;
                client
                    .act(Action::DecideApproval {
                        key: review.key,
                        decision: ApprovalDecision::Approve,
                    })
                    .await;
            }
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            } => panic!("{message}"),
            ServerMessage::Update {
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
                ..
            } if matches!(&record.fact, TimelineFact::AssistantMessage { text, .. } if text.contains(acknowledgement)) => {
                break
            }
            msg => client.inbox.push(msg),
        }
    }
    assert_eq!(client.reply(managed).await, None);
    client.finish("end_turn").await;
    client.finish("end_turn").await;
    if managed_binding.is_some() {
        assert_eq!(client.binding, managed_binding);
    }
    let tasks = Store::read_task_list(
        state_root.join("state"),
        ConversationId::parse(&client.conversation).unwrap(),
    )
    .await
    .unwrap();
    assert!(
        matches!(tasks.as_slice(), [task] if task.child_state == TaskChildState::Completed
        && task.delivery_state == TaskDeliveryState::Consumed
        && task.result_summary.as_deref().is_some_and(|text| text.trim() == expected)),
        "{tasks:?}"
    );
}

fn route_options(model: &str, effort: &str) -> Value {
    let value = |id: &str| json!(["fixture", id]).to_string();
    json!([
        {"type":"select","id":"model","category":"model","currentValue":value(model),
          "options":[{"group":"fixture","name":"Fixture","options":[
              {"value":value("default"),"name":"Default Model"},
              {"value":value("family/selected"),"name":"Selected Model"}]}]},
        {"type":"select","id":"reasoning_effort","category":"thought_level","currentValue":effort,
          "options":[{"value":"","name":"Provider default"},{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"max","name":"Max"}]}
    ])
}

fn peer() {
    if std::env::args().nth(3).as_deref() == Some("--dump-config") {
        println!(
            "{}",
            json!([{"name":"@deepseek-ai/dsh-llm-pi-ai","config":{"providers":{"fixture":{"models":[{"id":"family/selected","contextWindow":64000,"reasoningEfforts":{"low":"low"}}]}}}}])
        );
        return;
    }
    let agy = std::env::args().nth(1).as_deref() == Some("acp");
    if !agy {
        assert_eq!(
            std::env::args().skip(1).collect::<Vec<_>>(),
            ["--profile", "acp"]
        );
    }
    let cwd = std::env::current_dir().unwrap();
    let mut trace = OpenOptions::new()
        .create(true)
        .append(true)
        .open("acp-fixture.log")
        .unwrap();
    writeln!(trace, "launch").unwrap();
    let mut session = None;
    let hold_session = cwd.join("hold-session-new").exists();
    let probe = cwd.join("profiles/acp/cordis.patch.yml").exists();
    if probe {
        assert_eq!(cwd, Path::new(&std::env::var_os("DSH_HOME").unwrap()));
        fs::write(cwd.join("profiles/acp/cordis.yml"), "generated by CLI").unwrap();
    }
    let routed = probe || cwd.join("model-selection").exists();
    let cursor = cwd.join("cursor-fixture").exists();
    let mut model = "default";
    let mut effort = "";
    let mut cancelled = None;
    let mut lines = std::io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = req["id"].clone();
        let params = &req["params"];
        let reply = |id: Value, result: Value| out(json!({"id":id,"result":result}));
        let update = |update: Value| {
            out(json!({"method":"session/update","params":{"sessionId":session,"update":update}}))
        };
        let message = |text: &str| {
            update(
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
            )
        };
        match req["method"].as_str() {
            Some("initialize") => {
                out(json!({"method":"extension/ready","params":{}}));
                if fs::remove_file(cwd.join("slow-start")).is_ok() {
                    std::thread::sleep(Duration::from_secs(32));
                }
                assert_eq!(params["protocolVersion"], 1);
                if cwd.join("no-profile").exists() {
                    return;
                }
                let version = if cwd.join("incompatible").exists() {
                    2
                } else {
                    1
                };
                reply(
                    id,
                    json!({"protocolVersion":version,"agentCapabilities":{"mcpCapabilities":{"http":!cursor}},
                        "authMethods": if cursor { json!([{"id":"cursor_login"}]) } else { json!([]) }}),
                );
            }
            Some("session/new") => {
                if cwd.join("auth").exists() || cwd.join("session-error").exists() {
                    let code = if cwd.join("auth").exists() {
                        -32000
                    } else {
                        -32603
                    };
                    out(json!({"id":id,"error":{"code":code,"message":"private-provider-detail"}}));
                    continue;
                }
                assert_eq!(
                    Path::new(params["cwd"].as_str().unwrap())
                        .canonicalize()
                        .unwrap(),
                    cwd.canonicalize().unwrap()
                );
                let servers = params["mcpServers"].as_array().unwrap();
                assert!(matches!(servers.as_slice(), [] | [_]));
                if probe {
                    assert!(servers.is_empty());
                }
                if hold_session {
                    fs::write(cwd.join("session-new-held"), "ready").unwrap();
                    let deadline = std::time::Instant::now() + Duration::from_secs(20);
                    while !cwd.join("release-session-new").exists() {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "test did not release session/new"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                session = Some(format!("fixture-{}", std::process::id()));
                reply(
                    id,
                    if cursor {
                        json!({"sessionId":session,"configOptions":[{
                            "id":"model", "category":"model", "type":"select", "currentValue":"fixture-model",
                            "options":[{"value":"fixture-model"}]
                        }]})
                    } else if routed {
                        json!({"sessionId":session,"configOptions":route_options(model, effort)})
                    } else {
                        json!({"sessionId":session})
                    },
                );
            }
            Some("cursor/list_available_models") if cursor => {
                reply(
                    id,
                    json!({"models":[{"value":"fixture-model","configOptions":[]}]}),
                );
            }
            Some("session/set_config_option") if routed => {
                assert_eq!(params["sessionId"], json!(session));
                match params["configId"].as_str() {
                    Some("model") => {
                        assert_eq!(
                            params["value"],
                            json!(["fixture", "family/selected"]).to_string()
                        );
                        model = "family/selected";
                        effort = "";
                    }
                    Some("reasoning_effort") => match params["value"].as_str() {
                        Some("low") => effort = "low",
                        Some("high") => effort = "high",
                        Some("") => effort = "",
                        Some("max") => (), // Deliberately acknowledge a different effort.
                        _ => panic!("unexpected effort"),
                    },
                    _ => panic!("unexpected option"),
                }
                reply(id, json!({"configOptions":route_options(model, effort)}));
            }
            Some("session/prompt") => {
                assert_eq!(params["sessionId"], json!(session));
                update(json!({"sessionUpdate":"future_progress"}));
                let input = params["prompt"][0]["text"].as_str().unwrap();
                let input = input
                    .split_once("<user_request>\n")
                    .and_then(|(_, text)| text.strip_suffix("\n</user_request>"))
                    .unwrap_or(input);
                if routed {
                    let text = input.lines().next().unwrap();
                    let expected = match text {
                        "route-first" | "route-refused" => ("family/selected", "high"),
                        "route-second" => ("family/selected", "low"),
                        "route-effort-default" => ("family/selected", ""),
                        "route-default" => ("default", ""),
                        _ => panic!("unconfirmed route reached native prompt"),
                    };
                    assert_eq!((model, effort), expected);
                    writeln!(trace, "{text}").unwrap();
                    message(text);
                    let reason = if text == "route-refused" {
                        "refusal"
                    } else {
                        "end_turn"
                    };
                    reply(id, json!({"stopReason":reason}));
                    continue;
                }
                let input = if input.starts_with("cancel-early\n") {
                    assert!(!agy && input.contains("answer-first"));
                    "cancel-early"
                } else if input.starts_with("to-dsh\n") {
                    assert!(
                        !agy && input.contains("answer-first") && !input.contains("cancel-early")
                    );
                    "to-dsh"
                } else if input.starts_with("back\n") {
                    assert!(
                        agy && input.contains("answer-to-dsh")
                            && input.contains("answer-follow-up")
                    );
                    "back"
                } else if input.starts_with("after-loss\n") {
                    assert!(
                        input.contains("<historical-reference>")
                            && input.contains("before-failure")
                    );
                    "after-loss"
                } else if input.starts_with("replacement\n") {
                    assert!(
                        input.contains("<historical-reference>") && input.contains("answer-first")
                    );
                    "replacement"
                } else if input.starts_with("refreshed\n") {
                    assert!(params["prompt"][0]["text"]
                        .as_str()
                        .unwrap()
                        .contains("ACP_NEW_GUIDANCE"));
                    assert!(
                        input.contains("<historical-reference>")
                            && input.contains("answer-replacement")
                    );
                    assert!(!input.contains("ACP_NEW_GUIDANCE"));
                    "refreshed"
                } else {
                    input
                };
                writeln!(trace, "{input}").unwrap();
                if cwd.join("tool-wire-replay").exists() {
                    if input == "preview-tools" {
                        for (tool, mut args) in [
                            (
                                "write",
                                json!({"file_path":"sample.js","content":"const before = 1;"}),
                            ),
                            (
                                "edit",
                                json!({"file_path":"sample.js","old_string":"const before = 1;","new_string":"const after = 2;"}),
                            ),
                            ("glob", json!({"pattern":"**/*.js"})),
                            ("grep", json!({"pattern":"needle","path":"src"})),
                            (
                                "todo_write",
                                json!({"todos":[{"content":"implement","status":"completed"},{"content":"verify changes","status":"pending"}]}),
                            ),
                            ("alias", json!({"letter":"a"})),
                        ] {
                            args["justification"] = json!("review-only");
                            let title = if tool == "alias" {
                                "mcp__e-agent__resolve_model_alias"
                            } else {
                                tool
                            };
                            update(
                                json!({"sessionUpdate":"tool_call","toolCallId":tool,"kind":"other","status":"in_progress","title":title,"rawInput":args}),
                            );
                            update(
                                json!({"sessionUpdate":"tool_call_update","toolCallId":tool,"status":"completed","content":[{"type":"content","content":{"type":"text","text":"done"}}]}),
                            );
                        }
                        message("done");
                        reply(id, json!({"stopReason":"end_turn"}));
                        continue;
                    }
                    // DSH 0.2.2-rc.5 loopback capture. Only opaque identities
                    // and the temporary absolute file path were scrubbed.
                    let turns: Vec<Vec<Value>> =
                        serde_json::from_str(include_str!("read-0.2.2-rc.5.json")).unwrap();
                    let turn = match input {
                        "probe-first" => 0,
                        "probe-second" => 1,
                        _ => panic!("unexpected replay input"),
                    };
                    for frame in &turns[turn] {
                        update(frame.clone());
                    }
                    reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                }
                match input {
                    "queue-source" => {
                        message("working");
                        let until = std::time::Instant::now() + Duration::from_secs(10);
                        while !cwd.join("release-queue").exists() {
                            assert!(std::time::Instant::now() < until, "queue was not released");
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        message("progress");
                    }
                    "queue-asap" | "queue-after" | "first" | "replacement" | "refreshed"
                    | "to-dsh" | "follow-up" | "back" | "after-loss" => {
                        message(&format!("answer-{input}"))
                    }
                    "recovery" => {
                        let raw = json!({"command":"pwd","cwd":cwd});
                        let mut ask = |tool: Value, expected: Value| {
                            out(
                                json!({"id":tool["toolCallId"],"method":"session/request_permission","params":{"sessionId":session,"toolCall":tool,"options":[{"kind":"allow_once","optionId":"yes"}]}}),
                            );
                            let answer: Value =
                                serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                            assert_eq!(answer["id"], tool["toolCallId"]);
                            assert_eq!(answer["result"]["outcome"], expected, "{answer}");
                        };
                        for status in ["completed", "failed", "cancelled"] {
                            for initial in [true, false] {
                                let tool = format!("{status}-{initial}");
                                update(
                                    json!({"sessionUpdate":"tool_call","title":"Shell","kind":"execute","toolCallId":tool,"status":if initial {status} else {"pending"},"rawInput":raw}),
                                );
                                if !initial {
                                    update(
                                        json!({"sessionUpdate":"tool_call_update","toolCallId":tool,"status":status}),
                                    );
                                }
                                if !initial {
                                    update(
                                        json!({"sessionUpdate":"tool_call","title":"Shell","kind":"execute","toolCallId":tool,"status":"pending","rawInput":raw}),
                                    );
                                }
                                ask(
                                    json!({"toolCallId":tool,"status":"pending","rawInput":raw}),
                                    json!({"outcome":"cancelled"}),
                                );
                            }
                        }
                        update(
                            json!({"sessionUpdate":"tool_call","title":"Shell","kind":"execute","toolCallId":"live"}),
                        );
                        ask(
                            json!({"toolCallId":"live","rawInput":raw}),
                            json!({"outcome":"selected","optionId":"yes"}),
                        );
                        ask(
                            json!({"toolCallId":"live","rawInput":raw}),
                            json!({"outcome":"cancelled"}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"live","status":"completed"}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call","title":"Shell","kind":"execute","toolCallId":"split","rawInput":{"command":"pwd"}}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"split","rawInput":{"cwd":cwd}}),
                        );
                        ask(
                            json!({"toolCallId":"split"}),
                            json!({"outcome":"selected","optionId":"yes"}),
                        );
                        update(
                            json!({"sessionUpdate":"tool_call_update","toolCallId":"split","status":"completed"}),
                        );
                        for (tool, callback, outcome) in [
                            (
                                "changed-native",
                                json!({"kind":"future_tool_kind","title":"Other native operation","rawInput":{"command":"different","cwd":cwd.join("elsewhere")}}),
                                json!({"outcome":"selected","optionId":"yes"}),
                            ),
                            (
                                "internal-conflict",
                                json!({"kind":"execute","rawInput":{"CommandLine":"one","command":"another"}}),
                                json!({"outcome":"cancelled"}),
                            ),
                        ] {
                            update(
                                json!({"sessionUpdate":"tool_call","title":"Shell","kind":"execute","toolCallId":tool,"status":"pending","rawInput":raw}),
                            );
                            let mut callback = callback;
                            callback["toolCallId"] = json!(tool);
                            ask(callback, outcome);
                            update(
                                json!({"sessionUpdate":"tool_call_update","toolCallId":tool,"status":"completed"}),
                            );
                        }
                        message("recovered");
                    }
                    "approval" => {
                        for text in ["Public thought one", "Public thought two"] {
                            update(
                                json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":text}}),
                            );
                        }
                        update(
                            json!({"sessionUpdate":"tool_call","title":"pwsh","kind":"other","toolCallId":"one-tool","status":"in_progress","rawInput":{"command":"exact-request","description":"Fixture command","workdir":cwd,"sandbox_permissions":"danger-full-access","justification":"Fixture review"}}),
                        );
                        out(
                            json!({"id":"ask-once","method":"session/request_permission","params":{"sessionId":session,"toolCall":{"toolCallId":"one-tool"},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}),
                        );
                        cancelled = Some((id, input.into()));
                        continue;
                    }
                    "cancel-early" => {
                        if cwd.join("dispatch-tree").exists() {
                            dispatch::spawn_descendant();
                        }
                        cancelled = Some((id, input.into()));
                        continue;
                    }
                    "reattach" => {
                        message("answer-before-detach");
                        while !cwd.join("reattached").exists() {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        message("answer-after-rejoin");
                    }
                    "cancel" | "unowned-cancel" => {
                        message(if input == "cancel" {
                            "before-cancel"
                        } else {
                            "before-failure"
                        });
                        cancelled = Some((id, input.into()));
                        continue;
                    }
                    "process-death" => {
                        message("before-failure");
                        return;
                    }
                    _ => panic!("unexpected or replayed DSH prompt: {input}"),
                }
                reply(id, json!({"stopReason":"end_turn"}));
            }
            Some("session/cancel") => {
                if hold_session {
                    writeln!(trace, "session/cancel").unwrap();
                }
                assert_eq!(params["sessionId"], json!(session));
                let (prompt, input): (Value, String) = cancelled.take().unwrap();
                if input == "unowned-cancel" {
                    reply(json!(999), json!({"stopReason":"cancelled"}));
                } else {
                    message("stale-output-before-reply");
                    while !cwd.join("release-cancel").exists() {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    reply(prompt, json!({"stopReason":"cancelled"}));
                    message("stale-output-after-reply");
                }
            }
            None if id == "ask-once" => {
                let outcome = &req["result"]["outcome"];
                assert_eq!(outcome["outcome"], "selected");
                let answer = match outcome["optionId"].as_str() {
                    Some("yes") => "allowed-once",
                    Some("no") => "rejected-once",
                    _ => panic!("invalid one-time decision: {outcome}"),
                };
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"one-tool","status":"failed"}),
                );
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"one-tool","title":"late-replacement","kind":"read","locations":[{"path":"late-path"}]}),
                );
                update(
                    json!({"sessionUpdate":"tool_call","toolCallId":"title-only","title":"pwsh","kind":"other","status":"completed"}),
                );
                update(
                    json!({"sessionUpdate":"tool_call","title":"command","toolCallId":"sparse-exit","kind":"execute"}),
                );
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"sparse-exit","status":"in_progress","rawOutput":{"exitCode":7}}),
                );
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"sparse-exit","status":"completed"}),
                );
                message(answer);
                reply(
                    cancelled.take().unwrap().0,
                    json!({"stopReason":"end_turn"}),
                );
            }
            _ => panic!("unexpected DSH request {req}"),
        }
    }
}

fn out(mut frame: Value) {
    frame["jsonrpc"] = json!("2.0");
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{frame}").unwrap();
    stdout.flush().unwrap();
}
