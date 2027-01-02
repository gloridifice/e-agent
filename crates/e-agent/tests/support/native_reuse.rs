//! One service driver for both installed-native loopbacks. The peer mode only
//! records and forwards JSONL; the installed CLI owns all native state.
use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command as StdCommand, ExitCode, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use e_runtime::{
    agent::{AgentStatus, ModelSelection, SessionEvent, TimelineEvent, TimelineFact},
    local_ipc::{Connection, Endpoint},
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, AttachTarget, ClientMessage, Control, Cursor, HistoryFact, Route,
        ServerMessage, Update,
    },
    AgentEvent, BackendId, Binding,
};
use e_server::storage::{ConversationId, Store};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const LIMIT: Duration = Duration::from_secs(45);

pub fn run_fixture(backend: &str) {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../e-agent/tests/support/native-reuse.mjs");
    let case = env::args().nth(2).unwrap_or_else(|| "reuse".into());
    let status = StdCommand::new("node")
        .arg(fixture)
        .arg(backend)
        .arg(env::current_exe().unwrap())
        .arg(case)
        .status()
        .expect("Node.js is required for the installed native loopback");
    assert!(
        status.success(),
        "native continuation acceptance failed: {status}"
    );
}

pub fn proxy() -> ExitCode {
    let mut native = StdCommand::new(env::var_os("E_TEST_REUSE_NATIVE").unwrap());
    if let Some(script) = env::var_os("E_TEST_REUSE_DSH_SCRIPT") {
        native.arg(script);
    }
    native
        .args(env::args_os().skip(1))
        .env_remove("E_TEST_REUSE_PROXY");
    if env::args().nth(1).as_deref() == Some("--version") {
        return exit(native.status().unwrap());
    }
    let root = root();
    let wire = root
        .join("wire")
        .join(format!("{}.jsonl", std::process::id()));
    let log = Arc::new(Mutex::new(File::create_new(wire).unwrap()));
    let mut child = native
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(File::create(root.join(format!("native-{}.stderr", std::process::id()))).unwrap())
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let incoming = log.clone();
    std::thread::spawn(move || forward(io::stdin().lock(), input, "send", &incoming));
    forward(BufReader::new(output), io::stdout().lock(), "recv", &log);
    exit(child.wait().unwrap())
}

fn forward(mut from: impl BufRead, mut to: impl Write, direction: &str, log: &Mutex<File>) {
    let mut line = Vec::new();
    loop {
        line.clear();
        if from.read_until(b'\n', &mut line).unwrap() == 0 {
            return;
        }
        let mut frame: Value = serde_json::from_slice(&line).expect("native JSONL");
        redact_bearers(&mut frame);
        writeln!(log.lock().unwrap(), "{}", json!([direction, frame])).unwrap();
        if to.write_all(&line).and_then(|()| to.flush()).is_err() {
            return;
        }
    }
}

// The independent wire check needs to compare endpoints, not retain their authority.
fn redact_bearers(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(redact_bearers),
        Value::Object(fields) => fields.values_mut().for_each(redact_bearers),
        Value::String(text) if text.starts_with("Bearer ") => {
            let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
            *text = format!("Bearer sha256:{digest:02x?}");
        }
        _ => {}
    }
}

fn exit(status: std::process::ExitStatus) -> ExitCode {
    if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn root() -> PathBuf {
    let root = PathBuf::from(env::var_os("E_TEST_REUSE_ROOT").expect("run via native-reuse.mjs"));
    assert!(root.is_absolute() && root.join("wire").is_dir() && root.join("work").is_dir());
    root
}

fn prompt(step: u32) -> String {
    format!("NR_USER_{step:02}_MARKER")
}
fn answer(step: u32) -> String {
    format!("NR_REPLY_{step:02}_MARKER")
}

pub async fn drive(backend: BackendId, service: &Path) {
    let root = root();
    let cwd = root.join("work");
    // Do not let a Cargo-adjacent e-server initialize the real development home.
    let isolated = root.join(service.file_name().unwrap());
    fs::copy(service, &isolated).unwrap();
    let service = isolated.as_path();
    let endpoint = Endpoint::new(root.join("state")).unwrap();
    let mode = env::var("E_TEST_REUSE_CASE").unwrap();
    let first = match backend {
        BackendId::Codex => AttachTarget::NewCodex {
            cwd: Some(cwd.clone()),
            executable: None,
            route: None,
        },
        BackendId::Dsh => AttachTarget::NewDsh {
            cwd: Some(cwd.clone()),
            executable: None,
        },
        _ => unreachable!(),
    };
    assert!(matches!(
        mode.as_str(),
        "reuse" | "baseline" | "missing" | "truncated"
    ));
    let (mut worker, connection) = start(service, &endpoint).await;
    let mut client = Client::attach(connection, first, None, 0).await;
    client.turn(&endpoint, backend, 1).await;
    let conversation = client.conversation.clone();
    let saved = || AttachTarget::Existing {
        conversation: conversation.clone(),
        // Request an authoritative snapshot, not an Initial frame plus replay.
        cursor: Some(Cursor {
            stream: "unretained".into(),
            sequence: 0,
            before: None,
        }),
    };

    let last = if matches!(mode.as_str(), "missing" | "truncated") {
        client.detach().await;
        stop(&endpoint, &mut worker).await;
        {
            let store = Store::open(Some(endpoint.state_dir().to_owned()))
                .await
                .unwrap();
            let lease = store
                .acquire(ConversationId::parse(&conversation).unwrap())
                .await
                .unwrap();
            let binding = lease.info().await.unwrap().active_binding.unwrap();
            assert!(
                lease.native_context_seal(binding).await.unwrap().is_some(),
                "negative case requires a previously verified candidate"
            );
        }
        invalidate_native_history(&root, backend, &mode);
        let connection;
        (worker, connection) = start(service, &endpoint).await;
        client = Client::attach(connection, saved(), None, 1).await;
        client.turn(&endpoint, backend, 2).await;
        2
    } else {
        let live = client.binding;
        // Last detach can retire an idle worker. Attach the next controller first
        // so the live case cannot silently test a second cold activation.
        let successor = Client::attach(endpoint.connect().await.unwrap(), saved(), live, 1).await;
        client.detach().await;
        client = successor;
        client.turn(&endpoint, backend, 2).await;
        assert_eq!(
            client.binding, live,
            "reconnect unexpectedly replaced the live binding"
        );
        client.detach().await;
        stop(&endpoint, &mut worker).await;

        let connection;
        (worker, connection) = start(service, &endpoint).await;
        client = Client::attach(connection, saved(), None, 2).await;
        client.turn(&endpoint, backend, 3).await;
        let cold = client.binding;
        client.turn(&endpoint, BackendId::Pi, 4).await;
        let other = client.binding;
        assert_ne!(other, cold);
        client.turn(&endpoint, backend, 5).await;
        assert_ne!(client.binding, other);
        assert_ne!(
            client.binding, cold,
            "return must renew the worker binding, not keep an old live worker"
        );
        client.detach().await;
        stop(&endpoint, &mut worker).await;

        let connection;
        (worker, connection) = start(service, &endpoint).await;
        client = Client::attach(connection, saved(), None, 5).await;
        client.turn(&endpoint, backend, 6).await;
        if mode == "reuse" {
            client.turn(&endpoint, BackendId::Pi, 7).await;
            client.detach().await;
            stop(&endpoint, &mut worker).await;
            let connection;
            (worker, connection) = start(service, &endpoint).await;
            client = Client::attach(connection, saved(), None, 7).await;
            client.turn(&endpoint, BackendId::Pi, 8).await;
            8
        } else {
            6
        }
    };
    client.detach().await;
    // Read persisted rows via a new service process, without another native send.
    stop(&endpoint, &mut worker).await;
    let (mut worker, connection) = start(service, &endpoint).await;
    Client::attach(connection, saved(), None, last)
        .await
        .detach()
        .await;
    stop(&endpoint, &mut worker).await;
    if mode == "reuse" {
        let store = Store::open(Some(endpoint.state_dir().to_owned()))
            .await
            .unwrap();
        let lease = store
            .acquire(ConversationId::parse(&conversation).unwrap())
            .await
            .unwrap();
        let dir = lease.pi_session_dir().await.unwrap();
        let files: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .collect();
        assert_eq!(
            files.len(),
            2,
            "Pi must start fresh on return, not on restart"
        );
        let mut sessions: Vec<Vec<String>> = files
            .iter()
            .map(|path| {
                let data = fs::read_to_string(path).unwrap();
                let mut messages = data
                    .lines()
                    .map(|row| serde_json::from_str::<Value>(row).unwrap());
                assert_eq!(messages.next().unwrap()["type"], "session");
                messages
                    .filter(|e| e["message"]["role"] == "user")
                    .map(|entry| entry["message"]["content"].to_string())
                    .collect()
            })
            .collect();
        sessions.sort_by_key(Vec::len);
        assert_eq!(sessions[0].len(), 1);
        assert_eq!(sessions[1].len(), 2);
        for (text, step) in sessions.iter().flatten().zip([4, 7, 8]) {
            assert!(text.contains(&prompt(step)), "Pi native user entry {step}");
        }
    }
}

async fn start(service: &Path, endpoint: &Endpoint) -> (Child, Connection) {
    let mut child = Command::new(service)
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let connection = timeout(Duration::from_secs(12), async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "service exited before accepting IPC"
            );
            if let Ok(connection) = endpoint.connect().await {
                break connection;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("service did not accept IPC");
    (child, connection)
}

async fn stop(endpoint: &Endpoint, child: &mut Child) {
    let status = timeout(Duration::from_secs(15), child.wait())
        .await
        .expect("service did not exit gracefully after a settled detach")
        .unwrap();
    assert!(status.success(), "service shutdown: {status}");
    assert!(
        endpoint.try_lock_service().is_ok(),
        "service retained its endpoint lock"
    );
}

struct Client {
    connection: Connection,
    conversation: String,
    control: Control,
    binding: Option<Binding>,
}

impl Client {
    async fn attach(
        mut connection: Connection,
        target: AttachTarget,
        expected: Option<Binding>,
        turns: u32,
    ) -> Self {
        let wire = root().join("wire");
        let launches = || fs::read_dir(&wire).unwrap().count();
        let before_attach = launches();
        connection
            .send(&ClientMessage::Attach { target })
            .await
            .unwrap();
        let ServerMessage::Attached {
            conversation,
            mut control,
            binding,
            mode,
            ..
        } = frame(&mut connection).await
        else {
            panic!("expected a service attachment");
        };
        assert_eq!(binding, expected, "lazy open or live binding identity");
        assert_eq!(control.controller, expected.is_none());
        let ServerMessage::History {
            entries, before, ..
        } = frame(&mut connection).await
        else {
            panic!("missing history snapshot");
        };
        assert!(
            before.is_none(),
            "small acceptance transcript should fit in one page"
        );
        let dialogue: Vec<_> = entries
            .into_iter()
            .filter_map(|entry| match entry.fact {
                HistoryFact::User(text) | HistoryFact::Assistant { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            dialogue,
            (1..=turns)
                .flat_map(|step| [prompt(step), answer(step)])
                .collect::<Vec<_>>(),
            "history lost, duplicated or reordered dialogue"
        );
        if let AttachMode::Snapshot { state_events, .. } = mode {
            for _ in 0..state_events {
                frame(&mut connection).await;
            }
        }
        if !control.controller {
            connection
                .send(&ClientMessage::TakeControl {
                    generation: control.generation,
                    id: 1,
                })
                .await
                .unwrap();
            loop {
                match frame(&mut connection).await {
                    ServerMessage::Update {
                        update: Update::Control(current),
                        ..
                    } => control = current,
                    ServerMessage::Reply { id: 1, error: None } => break,
                    _ => {}
                }
            }
            assert!(control.controller, "live takeover was not confirmed");
        }
        sleep(Duration::from_millis(200)).await;
        assert_eq!(
            launches(),
            before_attach,
            "passive attach spawned a native worker"
        );
        Self {
            connection,
            conversation,
            control,
            binding,
        }
    }

    async fn detach(mut self) {
        self.connection.send(&ClientMessage::Detach).await.unwrap();
    }

    async fn turn(&mut self, endpoint: &Endpoint, backend: BackendId, step: u32) {
        let text = prompt(step);
        let expected = answer(step);
        let (provider, model, effort) = match backend {
            BackendId::Codex => ("offline", "gpt-5.5", None),
            BackendId::Dsh => ("deepseek-official", "deepseek-v4-flash", Some("low")),
            BackendId::Pi => ("acceptance", "reuse-pi", None),
            _ => unreachable!(),
        };
        self.connection
            .send(&ClientMessage::Act {
                id: u64::from(step),
                generation: self.control.generation,
                binding: self.binding,
                action: Action::Submit {
                    text: text.clone(),
                    route: Route {
                        backend,
                        model: Some(ModelSelection {
                            provider: provider.into(),
                            model: model.into(),
                            reasoning_effort: effort.map(str::to_owned),
                        }),
                    },
                    delivery: PromptDelivery::AfterTurn,
                },
            })
            .await
            .unwrap();
        timeout(LIMIT, async {
            let (mut ack, mut echo, mut reply, mut running, mut idle) = (false, false, false, false, false);
            while !(ack && echo && reply && idle) {
                match frame(&mut self.connection).await {
                    ServerMessage::Reply { id, error: None } if id == u64::from(step) => ack = true,
                    ServerMessage::Update { update, .. } => match update {
                        Update::Binding(binding) => self.binding = binding,
                        Update::SubmissionEcho { record, .. } => {
                            assert!(matches!(record.fact, TimelineFact::UserMessage { text: native, .. } if native == text));
                            assert!(!echo, "duplicate authored echo");
                            echo = true;
                        }
                        Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                            if let TimelineFact::AssistantMessage { text, .. } = record.fact {
                                if !text.is_empty() {
                                    assert_eq!(text.trim(), expected, "unexpected or replayed assistant message");
                                    assert!(!reply, "assistant message appeared twice");
                                    reply = true;
                                }
                            }
                        }
                        Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Running))) => running = true,
                        Update::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))) if running => idle = true,
                        _ => {}
                    },
                    _ => {}
                }
            }
        }).await.unwrap_or_else(|_| panic!("{backend:?} turn {step} did not settle"));
        assert!(self.binding.is_some());
        let pending = Store::inspect_pending(
            Some(endpoint.state_dir().to_owned()),
            ConversationId::parse(&self.conversation).unwrap(),
            None,
        )
        .await
        .unwrap();
        assert!(
            pending.is_empty(),
            "native idle did not durably settle turn {step}: {pending:?}"
        );
        if env::var("E_TEST_REUSE_CASE").unwrap() != "baseline" {
            // Idle is not a persistence fence. These cases require a published
            // candidate; dispatch_native separately covers interruption of proof.
            let sql = rusqlite::Connection::open_with_flags(
                endpoint.state_dir().join("history.sqlite3"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            timeout(Duration::from_secs(5), async {
                loop {
                    let sealed: bool = sql.query_row(
                        "SELECT EXISTS(SELECT 1 FROM conversations c JOIN bindings b ON c.active_binding = b.id
                         WHERE c.id = ?1 AND b.conversation = c.id AND b.covered_seq > 0
                           AND length(b.context_seal) = 32)",
                        [&self.conversation], |row| row.get(0),
                    ).unwrap();
                    if sealed { break; }
                    sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap_or_else(|_| panic!("{backend:?} turn {step} settled but did not publish a verified head"));
        }
        println!("{backend:?} turn {step}: acknowledged, answered and settled");
    }
}

async fn frame(connection: &mut Connection) -> ServerMessage {
    let message = timeout(LIMIT, connection.recv::<ServerMessage>())
        .await
        .expect("IPC timeout")
        .unwrap()
        .expect("IPC disconnected");
    match &message {
        ServerMessage::Error { message }
        | ServerMessage::Update {
            update: Update::Failure(message),
            ..
        }
        | ServerMessage::Reply {
            error: Some(message),
            ..
        } => panic!("service refused the loopback: {message}"),
        _ => message,
    }
}

fn invalidate_native_history(root: &Path, backend: BackendId, mode: &str) {
    fn collect(dir: &Path, predicate: &impl Fn(&Path) -> bool, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                collect(&entry.path(), predicate, found);
            } else if kind.is_file() && predicate(&entry.path()) {
                found.push(entry.path());
            }
        }
    }
    let mut files = Vec::new();
    match backend {
        BackendId::Codex => collect(
            &root.join("codex/sessions"),
            &|path| path.extension().is_some_and(|ext| ext == "jsonl"),
            &mut files,
        ),
        BackendId::Dsh => collect(
            &root.join("dsh"),
            &|path| {
                path.file_name()
                    .is_some_and(|name| name == "session.v4.jsonl.zstd")
            },
            &mut files,
        ),
        _ => unreachable!(),
    }
    assert_eq!(
        files.len(),
        1,
        "mark exactly one real native session unavailable: {files:?}"
    );
    let path = files.pop().unwrap();
    assert!(path.metadata().unwrap().len() > 16);
    fs::rename(&path, root.join("displaced-history")).unwrap();
    if mode == "truncated" {
        assert_eq!(backend, BackendId::Dsh);
        let original = fs::read(root.join("displaced-history")).unwrap();
        assert_eq!(
            &original[..4],
            &[0x28, 0xb5, 0x2f, 0xfd],
            "expected a native zstd frame"
        );
        fs::write(path, &original[..5]).unwrap();
    }
}
