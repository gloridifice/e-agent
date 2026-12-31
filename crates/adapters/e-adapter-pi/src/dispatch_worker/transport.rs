use std::collections::VecDeque;

use e_agent_adapter::{
    jsonl::gap,
    process::{OwnedProcess, ProcessError},
};
use e_agent_kernel::timing::{startup_budget, startup_stage, StartupStage};
use e_runtime::{Capabilities, DispatchEndpoint, Support};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::ChildStdout,
    sync::mpsc,
};

use super::*;
use crate::{
    adapter::notice::Notices, companion::Assets, framing::JsonlDecoder, process::launch_command,
};

pub(super) async fn run(
    mut endpoint: DispatchEndpoint,
    table: Arc<Features<Pi>>,
    mut launch: PiLaunchOptions,
    compaction_path: Option<std::path::PathBuf>,
    seed: Option<e_runtime::side::SideSessionSeed>,
) -> Result<()> {
    let now = std::time::Instant::now();
    let startup = startup_budget(BackendId::Pi, now);
    let (assets, seed) = tokio::select! {
        biased;
        _ = endpoint.shutdown.wait_for(|b| *b) => return Ok(()),
        init = tokio::time::timeout(startup_stage(BackendId::Pi, StartupStage::Initialize, startup, now), async {
            let seed = if let Some(seed) = seed { Some(prepare_seed(&mut launch, seed).await?) } else { None };
            Ok::<_, RuntimeError>((setup(&mut launch).await?, seed))
        }) => init.map_err(|_| startup_error("launch timed out"))??,
    };
    let (mut child, guidance, tag) = assets;
    let (Some(mut input), Some(output), Some(mut stderr)) =
        (child.take_stdin(), child.take_stdout(), child.take_stderr())
    else {
        return child
            .close()
            .await
            .map_err(|_| cleanup())
            .and(Err(startup_error("missing process pipes")));
    };
    let stderr_task =
        tokio::spawn(async move { tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await });
    let mut reader = Reader::new(output);
    let local = local::Local::new();
    let profile = Profile {
        local: local.clone(),
        compaction_path,
        assets: tag.as_ref(),
        seed,
    };
    let mut stage = String::from("initialization");
    let initialized = tokio::select! {
        biased;
        _ = endpoint.shutdown.wait_for(|b| *b) => Ok(None),
        init = tokio::time::timeout(startup_stage(BackendId::Pi, StartupStage::Control, startup, std::time::Instant::now()),
            initialize(&endpoint.events, &launch, &mut input, &mut reader, profile, &mut stage)) => {
            let mode = if launch.session.is_some() { "resume" } else { "launch" };
            init.unwrap_or_else(|_| Err(startup_error("RPC timed out"))).map(Some).map_err(|mut error| {
                if error.kind == RuntimeErrorKind::Transport {
                    error.message = format!("Pi {mode} ({stage}): {}", error.message);
                }
                error
            })
        },
    };
    let exit = child.exit_signal();
    let close: Cleanup = Box::pin(async move {
        let (closed, locals) = tokio::join!(child.close(), local.close());
        stderr_task.abort();
        let _ = stderr_task.await;
        drop((guidance, tag));
        closed.map_err(|_| cleanup())?;
        locals.map_err(|_| cleanup())
    });
    let mut state = match initialized {
        Ok(Some(state)) => state,
        other => {
            drop(input);
            drop(reader);
            close.await?;
            return other.map(|_| ());
        }
    };
    let permission_tag = state.review.tag().map(str::to_owned);
    let deadlines = state.reverse.deadlines();
    Driver::new(BackendId::Pi, endpoint, table, state)
        .with_exit(exit)
        .run(
            input,
            |incoming| async move {
                tokio::select! {
                    result = reader.pump(incoming.clone(), permission_tag) => result,
                    result = extension_deadlines(incoming.clone(), deadlines) => result,
                }
            },
            close,
            budget,
        )
        .await
}

async fn extension_deadlines(
    incoming: mpsc::Sender<Incoming<Pi>>,
    mut deadlines: tokio::sync::watch::Receiver<Option<Instant>>,
) -> Result<()> {
    let mut due = None;
    loop {
        tokio::select! {
            changed = deadlines.changed() => {
                if changed.is_err() { return Ok(()); }
                due = *deadlines.borrow_and_update();
            },
            _ = async { tokio::time::sleep_until(due.unwrap()).await }, if due.is_some() => {
                due = None;
                let tick=RpcRecord{kind:String::new(),fields:Default::default()};
                incoming.send(Incoming::Notification(vec![Selector::ExtensionDeadline], tick)).await.map_err(|_|transport_error())?;
            }
        }
    }
}

fn startup_error(message: &'static str) -> RuntimeError {
    RuntimeError::new(RuntimeErrorKind::Transport, message)
}

fn cleanup() -> RuntimeError {
    RuntimeError::new(
        RuntimeErrorKind::CleanupUnconfirmed,
        "Could not verify the Pi process tree teardown",
    )
}

async fn setup(
    launch: &mut PiLaunchOptions,
) -> Result<(OwnedProcess, Option<tempfile::TempDir>, Option<Assets>)> {
    let assets = if launch.execution == ExecutionBoundary::Native
        && (!launch.delegated_child || launch.shared_extension_ui)
    {
        let assets = tokio::task::spawn_blocking(Assets::materialize)
            .await
            .map_err(|_| startup_error("Pi companion setup stopped"))?
            .map_err(|_| startup_error("Pi companion setup failed"))?;
        if launch.shared_extension_ui {
            launch
                .extension_paths
                .push(assets.directory().join("pie-permission.mjs"));
        }
        if !launch.delegated_child {
            if launch.shared_extension_ui && launch.app_bridge.is_none() {
                launch
                    .extension_paths
                    .push(assets.directory().join("pie-steering-companion.mjs"));
            }
            launch
                .extension_paths
                .push(assets.directory().join("pie-companion.mjs"));
        }
        Some(assets)
    } else {
        None
    };
    let (command, guidance) = launch_command(launch)
        .await
        .map_err(|_| startup_error("Pi launch command preparation failed"))?;
    let process = OwnedProcess::spawn(command).map_err(|error| match error {
        ProcessError::Spawn(_) => startup_error("Pi process launch failed"),
        ProcessError::Own(_) => cleanup(),
    })?;
    Ok((process, guidance, assets))
}

enum Seed {
    Saved(crate::session_index::SavedSession),
    Empty(Option<String>),
}

async fn prepare_seed(
    launch: &mut PiLaunchOptions,
    seed: e_runtime::side::SideSessionSeed,
) -> Result<Seed> {
    let cwd = launch.cwd.clone();
    let directory = launch
        .session_dir
        .clone()
        .unwrap_or_else(|| crate::session_index::project_session_root(&cwd));
    let persisted = tokio::task::spawn_blocking(move || {
        if std::path::Path::new(&seed.workspace)
            .canonicalize()
            .ok()
            .zip(cwd.canonicalize().ok())
            .is_none_or(|(a, b)| a != b)
        {
            return Err(rejected("Pi side candidate workspace changed"));
        }
        let prepared = if let Some(reference) = seed.session_id {
            Seed::Saved(
                crate::session_index::verify_local_session(&directory, &cwd, &reference)
                    .ok_or_else(|| rejected("Pi side candidate no longer verifies"))?,
            )
        } else {
            let parent = seed
                .parent_session_id
                .map(|path| {
                    crate::session_index::verify_local_session(&directory, &cwd, &path)
                        .and_then(|session| session.path.to_str().map(str::to_owned))
                        .ok_or_else(|| rejected("Pi side parent no longer verifies"))
                })
                .transpose()?;
            Seed::Empty(parent)
        };
        Ok((prepared, seed.model))
    })
    .await
    .map_err(|_| uncertain())??;
    let (prepared, model) = persisted;
    if let Seed::Saved(session) = &prepared {
        launch.session = Some(session.path.to_str().ok_or_else(stale)?.to_owned());
    }
    if model.is_some() {
        launch.initial_route = model;
    }
    Ok(prepared)
}

async fn seed_empty(
    output: &mut tokio::process::ChildStdin,
    reader: &mut Reader,
    parent_session: Option<String>,
    projector: &mut PiAdapter,
) -> Result<Vec<AgentEvent>> {
    let command = RpcCommand::NewChildSession {
        id: "seed-new".into(),
        parent_session,
    };
    let mut frame = serde_json::to_vec(&command).map_err(|_| transport_error())?;
    frame.push(b'\n');
    output
        .write_all(&frame)
        .await
        .map_err(|_| transport_error())?;
    output.flush().await.map_err(|_| transport_error())?;
    let mut events = Vec::new();
    loop {
        let record = reader.startup_record().await?;
        if record.kind == "response" {
            if record.string("id") != Some("seed-new")
                || record.string("command") != Some("new_session")
            {
                reader.startup_gap = true;
                continue;
            }
            if record.bool("success") != Some(true)
                || record
                    .field("data")
                    .is_none_or(|data| data["cancelled"] != false)
            {
                return Err(transport_error());
            }
            return Ok(events);
        }
        match classify_notice(&record, None) {
            Selector::Notice => {
                reader.startup_notice(&record);
                continue;
            }
            Selector::ExtensionRequest
            | Selector::ToolRequest
            | Selector::BackgroundApproval
            | Selector::McpUi => {
                reader.refuse_startup(output, &record).await?;
                continue;
            }
            Selector::Ignored => continue,
            Selector::Stream if record.kind == "extension_ui_request" => {
                reader.early_ui(projector, record, &mut events);
                continue;
            }
            Selector::Stream if events.len() < 32 => {}
            Selector::Stream => {
                reader.startup_gap = true;
                continue;
            }
            _ => return Err(transport_error()),
        }
        let output = projector.record(record);
        events.extend(output.events);
    }
}

struct Profile<'a> {
    local: Arc<local::Local>,
    compaction_path: Option<std::path::PathBuf>,
    assets: Option<&'a Assets>,
    seed: Option<Seed>,
}

async fn initialize(
    events: &e_runtime::RuntimeEventSender,
    launch: &PiLaunchOptions,
    output: &mut tokio::process::ChildStdin,
    reader: &mut Reader,
    profile: Profile<'_>,
    stage: &mut String,
) -> Result<State> {
    let permission_tag = profile
        .assets
        .filter(|_| launch.shared_extension_ui)
        .map(|assets| assets.1.as_str());
    let session_root = launch
        .session_dir
        .clone()
        .unwrap_or_else(|| crate::session_index::project_session_root(&launch.cwd));
    let mut projector = PiAdapter::new(&launch.cwd, &session_root);
    projector.shared_extension_ui = launch.shared_extension_ui;
    let mut startup_events = if let Some(Seed::Empty(parent)) = &profile.seed {
        seed_empty(output, reader, parent.clone(), &mut projector).await?
    } else {
        Vec::new()
    };
    let shared_resume = launch.app_bridge.is_some() && launch.session.is_some();
    let mut continuation = None;
    let mut message_count = None;
    let mut permission_session = None;
    let mut bridge_session = None;
    let mut trust = None;
    let mut session = None;
    let mut steering_available = false;
    let mut text_available = false;
    let mut branch_available = false;
    let mut reload = refresh::State::new(&[], false, false);
    let mut mcp = mcp::State::default();
    let mut foreground = foreground::State::new(&[], launch.app_bridge.is_some());
    for command in projector.startup_commands() {
        let value = serde_json::to_value(command).map_err(|_| transport_error())?;
        let kind = value["type"].as_str().ok_or_else(transport_error)?;
        kind.clone_into(stage);
        let id = value["id"].as_str().ok_or_else(transport_error)?;
        let mut frame = serde_json::to_vec(&value).map_err(|_| transport_error())?;
        frame.push(b'\n');
        output
            .write_all(&frame)
            .await
            .map_err(|_| startup_error("RPC write failed"))?;
        output
            .flush()
            .await
            .map_err(|_| startup_error("RPC flush failed"))?;
        let record = loop {
            let record = reader.startup_record().await?;
            if record.kind == "response" {
                if record.string("command") != Some(kind) || record.string("id") != Some(id) {
                    reader.startup_gap = true;
                    continue;
                }
                if record.bool("success") != Some(true) {
                    return Err(startup_error("RPC did not report success"));
                }
                break record;
            }
            if record.kind == "extension_ui_request"
                && record.string("method") == Some("setStatus")
                && permission_tag.is_some_and(|tag| {
                    record
                        .string("statusKey")
                        .and_then(|key| key.strip_suffix("-trust"))
                        == Some(tag)
                })
            {
                let report = record
                    .string("statusText")
                    .filter(|text| text.len() <= 512)
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .ok_or_else(transport_error)?;
                let identity = report["session"].as_str().ok_or_else(transport_error)?;
                let trusted = report["trusted"].as_bool().ok_or_else(transport_error)?;
                if trust.replace((identity.to_owned(), trusted)).is_some() {
                    return Err(startup_error("ambiguous project trust report"));
                }
                continue;
            }
            // Launch extensions can emit UI updates before RPC starts.
            // These do not qualify startup or grant decision authority.
            match classify_notice(&record, permission_tag) {
                selected @ (Selector::PermissionReady | Selector::BridgeReady) => {
                    let native = record
                        .string("statusText")
                        .filter(|native| native.len() <= 256)
                        .ok_or_else(transport_error)?;
                    let session = if selected == Selector::PermissionReady {
                        &mut permission_session
                    } else {
                        &mut bridge_session
                    };
                    if session
                        .as_deref()
                        .is_some_and(|previous| previous != native)
                    {
                        return Err(startup_error("conflicting extension readiness"));
                    }
                    *session = Some(native.to_owned());
                    continue;
                }
                Selector::Notice => {
                    reader.startup_notice(&record);
                    continue;
                }
                Selector::ExtensionRequest
                | Selector::ToolRequest
                | Selector::BackgroundApproval
                | Selector::McpUi => {
                    reader.refuse_startup(output, &record).await?;
                    continue;
                }
                Selector::Ignored => continue,
                Selector::Stream if record.kind == "extension_ui_request" => {
                    reader.early_ui(&mut projector, record, &mut startup_events);
                    continue;
                }
                Selector::Stream if startup_events.len() < 48 => {}
                Selector::Stream => {
                    reader.startup_gap = true;
                    continue;
                }
                _ => return Err(startup_error("unexpected activity before readiness")),
            }
            let projection = projector.record(record);
            startup_events.extend(projection.events);
        };
        let data = record
            .field("data")
            .ok_or_else(|| startup_error("missing RPC data"))?;
        match kind {
            "get_state" => {
                let id = data["sessionId"]
                    .as_str()
                    .filter(|id| {
                        !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
                    })
                    .ok_or_else(transport_error)?;
                if !route::native_idle(data)
                    || (launch.execution == ExecutionBoundary::ReadOnly || launch.delegated_child)
                        && !data["sessionFile"].is_null()
                    || launch
                        .initial_route
                        .as_ref()
                        .is_some_and(|expected| !route::same_selection(data, expected))
                {
                    return Err(rejected(
                        "Pi did not confirm the requested idle launch profile",
                    ));
                }
                match &profile.seed {
                    Some(Seed::Empty(_)) if data["messageCount"].as_u64() != Some(0) => {
                        return Err(uncertain())
                    }
                    Some(Seed::Saved(saved)) => {
                        let reported = data["sessionFile"]
                            .as_str()
                            .map(std::path::PathBuf::from)
                            .ok_or_else(uncertain)?;
                        let expected = saved.path.clone();
                        if saved.id != id
                            || !tokio::task::spawn_blocking(move || {
                                reported
                                    .canonicalize()
                                    .ok()
                                    .zip(expected.canonicalize().ok())
                                    .is_some_and(|(a, b)| a == b)
                            })
                            .await
                            .map_err(|_| uncertain())?
                        {
                            return Err(uncertain());
                        }
                    }
                    _ => {}
                }
                if shared_resume {
                    message_count = data["messageCount"].as_u64();
                    continuation =
                        data["sessionFile"]
                            .as_str()
                            .map(|path| e_runtime::NativeContinuation {
                                backend: BackendId::Pi,
                                source_id: id.to_owned(),
                                resume_ref: path.to_owned(),
                            });
                }
                session = Some(id.to_owned());
            }
            "get_commands" => {
                let commands = data["commands"].as_array().ok_or_else(transport_error)?;
                steering_available = permission_tag.is_some()
                    && !launch.delegated_child
                    && commands.iter().any(|entry| {
                        entry["source"] == "extension" && entry["name"] == steering::COMMAND
                    });
                text_available = launch.execution == ExecutionBoundary::Native
                    && !launch.delegated_child
                    && commands.iter().any(|entry| {
                        entry["source"] == "extension" && entry["name"] == text::COMMAND
                    });
                branch_available = commands.iter().any(|entry| {
                    entry["source"] == "extension" && entry["name"] == crate::side::COMMAND
                });
                foreground.refresh_commands(commands);
                reload = refresh::State::new(
                    commands,
                    permission_tag.is_some(),
                    launch.app_bridge.is_some(),
                );
                mcp = mcp::State::new(
                    commands,
                    launch.execution == ExecutionBoundary::Native && !launch.delegated_child,
                );
            }
            "get_messages" => {
                let messages = data["messages"]
                    .as_array()
                    .ok_or_else(|| startup_error("invalid message list"))?;
                if shared_resume {
                    if message_count.is_some_and(|count| count != messages.len() as u64) {
                        return Err(startup_error("message count changed before readiness"));
                    }
                    let loaded = launch.expected_projection.is_some_and(|expected| {
                        crate::continuation::loaded_projection(messages) == Some(expected)
                    });
                    if !loaded {
                        continuation = None;
                    }
                    startup_events.push(projector.shared_resume_snapshot(messages));
                    continue;
                }
            }
            "get_available_models" if !data["models"].is_array() => {
                return Err(startup_error("invalid model list"))
            }
            _ => {}
        }
        let projection = projector.record(record);
        startup_events.extend(projection.events);
    }
    "readiness".clone_into(stage);
    let session = session.ok_or_else(transport_error)?;
    if let Some((owner, trusted)) = trust {
        if owner != session || launch.project_trusted.set(trusted).is_err() {
            return Err(startup_error(
                "project trust report did not match this launch",
            ));
        }
    }
    if permission_tag.is_some() && permission_session.as_deref() != Some(&session) {
        return Err(rejected(
            "Pi did not confirm the permission hook in the attached session",
        ));
    }
    if launch.app_bridge.is_some() && bridge_session.as_deref() != Some(&session) {
        return Err(rejected(
            "Pi did not confirm the application bridge in the attached session",
        ));
    }
    if startup_events.len() > 64
        || startup_events
            .iter()
            .any(|event| serialized_bound(event) >= MAX_RECEIPT)
    {
        return Err(startup_error(
            "startup projection exceeds the bounded event budget",
        ));
    }
    if let Some(continuation) = continuation {
        events
            .send(None, RuntimeEventKind::Continuation(continuation))
            .await
            .map_err(|_| transport_error())?;
    }
    for event in startup_events {
        events
            .send(None, RuntimeEventKind::Agent(event))
            .await
            .map_err(|_| transport_error())?;
    }
    let support = |available| {
        if available {
            Support::Available {
                constraints: Vec::new(),
            }
        } else {
            Support::Unsupported
        }
    };
    events
        .send(
            None,
            RuntimeEventKind::Ready(Capabilities {
                execution: launch.execution,
                resume: support(launch.execution == ExecutionBoundary::Native),
                steering: support(steering_available),
                approvals: support(permission_tag.is_some()),
                ..Capabilities::default()
            }),
        )
        .await
        .map_err(|_| transport_error())?;
    Ok(State {
        wire: Wire {
            session,
            next_id: 0,
            last_checkpoint: None,
        },
        execution: launch.execution,
        shared: launch.shared_extension_ui,
        projector,
        local: profile.local,
        compact: compact::State::new(profile.compaction_path),
        refresh: reload,
        mcp,
        branch: branch::State::new(
            profile.assets.map(|assets| assets.directory().to_owned()),
            launch.cwd.clone(),
            branch_available,
        ),
        run: foreground,
        steering: steering::State::new(steering_available),
        review: review::State::new(permission_tag.map(str::to_owned)),
        reverse: reverse::State::default(),
        route: route::State::new(launch, session_root),
        text: text::State::new(text_available),
    })
}

struct Reader {
    stdout: ChildStdout,
    decoder: JsonlDecoder,
    buffered: VecDeque<Option<RpcRecord>>,
    startup_gap: bool,
    notices: Notices,
    startup_notices: Vec<Incoming<Pi>>,
    reverse_ids: std::collections::HashSet<String>,
}

impl Reader {
    fn new(stdout: ChildStdout) -> Self {
        Self {
            stdout,
            decoder: JsonlDecoder::new(MAX_FRAME),
            buffered: VecDeque::new(),
            notices: Notices::default(),
            startup_notices: Vec::new(),
            reverse_ids: Default::default(),
            startup_gap: false,
        }
    }

    fn display_notice(&mut self, record: &RpcRecord) -> Option<Incoming<Pi>> {
        if let Some(TimelineFact::Custom {
            namespace,
            kind,
            summary: Some(summary),
        }) = self.notices.project(record)
        {
            Some(Incoming::DisplayNotice {
                namespace,
                kind,
                summary,
            })
        } else {
            None
        }
    }

    fn startup_notice(&mut self, record: &RpcRecord) {
        if self.startup_notices.len() >= 16 {
            self.startup_gap = true;
            return;
        }
        if let Some(notice) = self.display_notice(record) {
            self.startup_notices.push(notice);
        }
    }

    fn early_ui(
        &mut self,
        projector: &mut PiAdapter,
        record: RpcRecord,
        events: &mut Vec<AgentEvent>,
    ) {
        if record.string("method") == Some("notify") {
            self.startup_notice(&record);
            return;
        }
        for event in projector.record(record).events {
            let AgentEvent::Session(
                status @ (SessionEvent::Title(_)
                | SessionEvent::FastMode(_)
                | SessionEvent::Delegation { .. }),
            ) = &event
            else {
                continue;
            };
            if serialized_bound(&event) >= MAX_RECEIPT {
                self.startup_gap = true;
                continue;
            }
            if let Some(old) = events.iter_mut().find(|e| matches!(e, AgentEvent::Session(previous) if std::mem::discriminant(previous) == std::mem::discriminant(status))) {
                *old = event;
            } else { events.push(event); }
        }
    }

    fn claim_request(&mut self, record: &RpcRecord) -> bool {
        reverse::refusal_id(record).is_ok_and(|id| {
            self.reverse_ids.len() < 65536 && self.reverse_ids.insert(id.to_owned())
        })
    }

    async fn refuse_startup(
        &mut self,
        input: &mut tokio::process::ChildStdin,
        record: &RpcRecord,
    ) -> Result<()> {
        if !self.claim_request(record) {
            self.startup_gap = true;
            return Ok(());
        }
        let id = reverse::refusal_id(record)?;
        let frame =
            reverse::encode_refusal(id.to_owned(), record.string("method") == Some("confirm"))?;
        input
            .write_all(&frame)
            .await
            .map_err(|_| transport_error())?;
        input.flush().await.map_err(|_| transport_error())
    }

    async fn startup_record(&mut self) -> Result<RpcRecord> {
        loop {
            if let Some(record) = self.next().await? {
                return Ok(record);
            }
            self.startup_gap = true;
        }
    }

    async fn next(&mut self) -> Result<Option<RpcRecord>> {
        loop {
            if let Some(record) = self.buffered.pop_front() {
                return Ok(record);
            }
            let mut chunk = [0; 8192];
            let read = self
                .stdout
                .read(&mut chunk)
                .await
                .map_err(|_| transport_error())?;
            if read == 0 {
                if self.decoder.finish().is_some() {
                    return Ok(None);
                }
                return Err(transport_error());
            }
            self.buffered
                .extend(self.decoder.push(&chunk[..read]).into_iter().map(|record| {
                    record
                        .ok()
                        .and_then(|value| RpcRecord::from_value(value).ok())
                }));
        }
    }

    async fn pump(
        mut self,
        incoming: mpsc::Sender<Incoming<Pi>>,
        permission_tag: Option<String>,
    ) -> Result<()> {
        if self.startup_gap {
            incoming.send(gap()).await.map_err(|_| transport_error())?;
        }
        // Replay only bounded display notices after Ready, never as startup evidence.
        for notice in std::mem::take(&mut self.startup_notices) {
            incoming.send(notice).await.map_err(|_| transport_error())?;
        }
        loop {
            let Some(record) = self.next().await? else {
                incoming.send(gap()).await.map_err(|_| transport_error())?;
                continue;
            };
            let msg = if record.kind == "response" {
                match response_id(&record) {
                    Some(id) => Incoming::Response(id, record),
                    None => gap(),
                }
            } else {
                let key = classify_notice(&record, permission_tag.as_deref());
                match key {
                    Selector::Ignored => continue,
                    Selector::Notice => {
                        let Some(notice) = self.display_notice(&record) else {
                            continue;
                        };
                        notice
                    }
                    Selector::ToolRequest
                    | Selector::BackgroundApproval
                    | Selector::ExtensionRequest
                    | Selector::McpUi => {
                        if self.claim_request(&record) {
                            Incoming::Reverse(vec![key], record)
                        } else {
                            gap()
                        }
                    }
                    _ => Incoming::Notification(vec![key], record),
                }
            };
            incoming.send(msg).await.map_err(|_| transport_error())?;
        }
    }
}

fn response_id(record: &RpcRecord) -> Option<RpcId> {
    let id = record.string("id")?.strip_prefix("e-dispatch/")?;
    let mut fields = id.rsplitn(3, '/');
    fields.next()?.parse::<u64>().ok()?;
    let method = fields.next()?;
    let session = fields.next().filter(|s| !s.is_empty() && s.len() <= 256)?;
    if method != record.string("command")? || method.len() > 128 {
        return None;
    }
    record.bool("success")?;
    Some(RpcId {
        wire_id: record.string("id")?.to_owned(),
        session: session.to_owned(),
    })
}

pub(super) fn classify_notice(record: &RpcRecord, tag: Option<&str>) -> Selector {
    if record.kind == "extension_ui_request" {
        return match record.string("method") {
            Some("confirm") if tag.is_some() && record.string("title") == tag => {
                Selector::ToolRequest
            }
            Some("confirm")
                if tag.is_some_and(|tag| {
                    record
                        .string("title")
                        .and_then(|title| title.strip_suffix("-background"))
                        == Some(tag)
                }) =>
            {
                Selector::BackgroundApproval
            }
            Some("setStatus") => match record.string("statusKey") {
                Some(key) if key == steering::COMMAND => Selector::SteerStatus,
                Some(key) if key == text::STATUS => Selector::PrivateText,
                Some("pie-side-v1") => Selector::BranchStatus,
                Some("pie-mcp-v1") => Selector::McpControl,
                Some(key) if tag.is_some_and(|tag| key.strip_suffix("-result") == Some(tag)) => {
                    Selector::ToolReceipt
                }
                Some(key) if tag.is_some_and(|tag| key.strip_suffix("-ready") == Some(tag)) => {
                    Selector::PermissionReady
                }
                Some(key) if tag.is_some_and(|tag| key.strip_suffix("-command") == Some(tag)) => {
                    Selector::BackgroundCommand
                }
                Some(key) if tag.is_some_and(|tag| key.strip_suffix("-bridge") == Some(tag)) => {
                    Selector::BridgeReady
                }
                Some(key) if tag.is_some_and(|tag| key.strip_suffix("-callback") == Some(tag)) => {
                    Selector::CallbackStart
                }
                Some(key)
                    if tag.is_some_and(|tag| key.strip_suffix("-callback-failed") == Some(tag)) =>
                {
                    Selector::CallbackFailed
                }
                _ => Selector::Stream,
            },
            Some("notify")
                if record
                    .string("message")
                    .is_some_and(|text| text.starts_with(protocol::MCP_SIGN_IN_NOTICE)) =>
            {
                Selector::McpUrl
            }
            Some("notify" | "setTitle" | "set_editor_text") => Selector::Stream,
            Some("setWidget") => Selector::Notice,
            Some("input")
                if record
                    .string("title")
                    .is_some_and(|title| title.starts_with(protocol::MCP_SIGN_IN_INPUT)) =>
            {
                Selector::McpUi
            }
            _ if protocol::expects_extension_reply(record) => Selector::ExtensionRequest,
            _ => Selector::Notice,
        };
    }
    match record.kind.as_str() {
        "message_start" | "message_update" | "message_end" => {
            let Some(message) = record.field("message") else {
                return Selector::Stream;
            };
            let finished = record.kind == "message_end";
            match message["role"].as_str() {
                Some("custom") if message["customType"] == steering::CUSTOM => {
                    Selector::SteerMessage
                }
                Some("custom") if message["customType"] == protocol::TASK_RESULT_TYPE => {
                    Selector::CallbackMessage
                }
                Some("user") if finished => Selector::Run,
                Some("user" | "assistant" | "toolResult") | None => Selector::Stream,
                Some(role) if role.trim().is_empty() => Selector::Stream,
                _ if finished => Selector::Notice,
                _ => Selector::Ignored,
            }
        }
        "agent_start" | "agent_end" | "agent_settled" => Selector::Run,
        "compaction_start" | "compaction_end" if record.string("reason") == Some("manual") => {
            Selector::ManualCompaction
        }
        "extension_error"
            if record.string("event") == Some("command")
                && record.string("extensionPath").is_some_and(|path| {
                    path.strip_prefix("command:") == Some(crate::adapter::RELOAD_COMMAND)
                }) =>
        {
            Selector::ReloadError
        }
        "turn_start"
        | "turn_end"
        | "tool_execution_start"
        | "tool_execution_end"
        | "compaction_start"
        | "compaction_end"
        | "auto_retry_start"
        | "auto_retry_end"
        | "queue_update"
        | "extension_error" => Selector::Stream,
        "entry_appended"
        | "thinking_level_changed"
        | "session_info_changed"
        | "tool_execution_update" => Selector::Ignored,
        _ => Selector::Notice,
    }
}
