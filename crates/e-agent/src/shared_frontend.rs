use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{bail, Context};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use e_agent::storage::{resolve_state_root, ConversationId, Store, TaskId};
use e_runtime::{
    agent::{InteractionEvent, ModelSelection, TimelineEvent},
    local_ipc::{Endpoint, Reader, Writer},
    mcp::{McpEvent, McpRequest},
    prompt_queue::{PendingPrompt, PromptDelivery, SharedQueueRow},
    shared_session::{
        cancellable_submission, Action, AttachMode, AttachTarget, BranchChoice, BranchContinuation,
        BranchPoint, ChildDecision, ChildTaskStatus, ClientMessage, Control, Cursor, HistoryEntry,
        HistoryFact, Route, ServerMessage, Submission, SubmissionPhase, SubmissionProgress, Update,
    },
    AgentEvent, BackendId, Binding, PromptInput,
};
use e_tui::{
    display::ActivityState,
    input::InputState,
    key_mapping::Action as KeyAction,
    model_picker::{ModelRouteIntent, ModelRouteTarget},
    profile::PhaseTimers,
    runtime::{
        animation_active, animation_interval, execute_ui_actions, route_terminal_event,
        state::{AppTaskAction, LocalTranscriptEntry},
        tick_spinners, wait_for_deadline, AgentRequestPort, DirtyReason, FrameScheduler,
        ProductionTerminalEvents, RuntimeController, RuntimeState, RuntimeUiState,
        TerminalEventPort, TerminalFocus, TerminalOwner, TerminalRoute, TerminalUiState,
    },
    ui::{Presentation, RenderOverlays, TerminalSize},
    AgentRequest, Config, EffectResult, FrontendKind, InteractionModel, Theme, ThemeFile, UiAction,
};

use crate::{frontend_config as config, resume_picker::Picker, task_view};

mod child_decisions;
mod herdr;
mod models;
mod private_drafts;
mod private_effects;
mod shell;
mod workspace;
use child_decisions::ChildDecisions;
use private_drafts::{Drafts, CHECKPOINT_INTERVAL};
use private_effects::{FileOpener, PrivatePorts};
use shell::{LocalShell, PendingShell};

#[cfg(test)]
#[test]
fn queue_acknowledgment_preserves_a_newer_composer() {
    let mut interaction = InteractionModel::new(&Config::default());
    interaction
        .input
        .restore_text("new draft\nsecond line".into());
    let mut pending = Pending {
        id: 1,
        prompt: Some(PromptInput::text("accepted text")),
        draft_unchanged: true,
        confirming_recovery: false,
        dismissed_task: None,
        shell: None,
    };
    pending.acknowledge_prompt(&mut interaction);
    assert_eq!(interaction.input.buf, "new draft\nsecond line");
    assert_eq!(
        interaction.input.history.last().map(String::as_str),
        Some("accepted text")
    );
    pending.prompt = Some(PromptInput::text("new draft\nsecond line"));
    pending.acknowledge_prompt(&mut interaction);
    assert!(interaction.input.buf.is_empty());
}

#[cfg(test)]
#[tokio::test]
async fn shared_send_animates_until_admission_or_failure_without_claiming_a_run() {
    let mut client = Client::detached(
        ConversationId::random().unwrap(),
        PathBuf::from("."),
        BackendId::Pi,
        PathBuf::from("."),
        None,
        Config::default(),
        Vec::new(),
    );
    let mut entry = Submission {
        id: 1,
        text: "hello".into(),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        delivery: PromptDelivery::Asap,
        record: None,
        phase: SubmissionPhase::Queued,
        agent_transition: false,
        display: None,
    };
    let check = |client: &mut Client, entries, active| {
        client.install_submissions(entries);
        let state = client.state.lock().unwrap();
        assert!(state.is_agent_idle());
        assert_eq!(animation_active(&state, Instant::now()), active);
    };
    check(&mut client, vec![entry.clone()], false);
    entry.phase = SubmissionPhase::Preparing;
    entry.display = Some(e_runtime::shared_session::SubmissionDisplay {
        progress: SubmissionProgress::Starting,
        notice: None,
        failure: None,
    });
    check(&mut client, vec![entry.clone()], true);
    client.binding = Some(Binding {
        instance: 1,
        epoch: 1,
    });
    entry.display.as_mut().unwrap().progress = SubmissionProgress::Sending;
    check(&mut client, vec![entry.clone()], true);
    entry.phase = SubmissionPhase::Dispatched;
    check(&mut client, vec![entry.clone()], true);
    check(&mut client, vec![], false);
    entry.id = 2;
    check(&mut client, vec![entry.clone()], true);
    entry.phase = SubmissionPhase::Uncertain;
    entry.display.as_mut().unwrap().failure = Some("lost connection".into());
    check(&mut client, vec![entry], false);
    client.project(AgentEvent::Session(e_runtime::agent::SessionEvent::Status(
        e_runtime::agent::AgentStatus::Running,
    )));
    client
        .inbound(ServerMessage::Update {
            sequence: 1,
            update: Update::Binding(None),
        })
        .await
        .unwrap();
    let state = client.state.lock().unwrap();
    assert!(state.is_agent_idle() && !animation_active(&state, Instant::now()));
}

#[cfg(test)]
#[tokio::test]
async fn restored_answer_only_animates_new_text() {
    use e_runtime::agent::{TimelineFact, TimelineRecord};
    let mut client = Client::detached(
        ConversationId::random().unwrap(),
        PathBuf::from("."),
        BackendId::Pi,
        PathBuf::from("."),
        None,
        Config::default(),
        Vec::new(),
    );
    let chunk = |sequence, text: &str| {
        AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
            sequence: Some(sequence),
            time_ms: None,
            surface: None,
            source_sequences: vec![],
            fact: TimelineFact::AssistantChunk {
                text: text.into(),
                reasoning: String::new(),
                turn: Some(1),
                step: Some(1),
                usage: None,
            },
        }))
    };
    client
        .apply_preamble(
            HistoryPage {
                before: None,
                entries: vec![],
            },
            vec![chunk(1, "restored answer")],
        )
        .await
        .unwrap();
    assert!(client
        .state
        .lock()
        .unwrap()
        .render
        .transcript_reveals
        .is_empty());
    client.project(chunk(2, " and new text"));
    let state = client.state.lock().unwrap();
    let track = state.render.transcript_reveals.values().next().unwrap();
    assert_eq!(track.revealed(), "restored answer".len());
}

#[cfg(test)]
#[test]
fn saved_history_retains_message_cards_and_settled_tool_rows() {
    use e_tui::display::{CardRole, DisplayItem, TranscriptFormat};

    let mut state = RuntimeState::default();
    let long_prompt = "**prompt** ".repeat(30);
    let mut prepend = |first, facts: Vec<_>| {
        let page = facts
            .into_iter()
            .enumerate()
            .map(|(offset, fact)| {
                history_entry(HistoryEntry {
                    sequence: first + offset as u64,
                    fact,
                })
            })
            .collect::<Vec<_>>();
        state.prepend_local_transcript(&page);
    };
    prepend(
        5,
        vec![
            HistoryFact::User("new prompt".into()),
            HistoryFact::Tool {
                tool: "File".into(),
                summary: "src/lib.rs · Completed".into(),
            },
            HistoryFact::Assistant("**new answer**".into()),
            HistoryFact::Notice("pi -> codex".into()),
        ],
    );
    prepend(
        1,
        vec![
            HistoryFact::User(long_prompt.clone()),
            HistoryFact::Tool {
                tool: "Command".into(),
                summary: "cargo check · Failed".into(),
            },
            HistoryFact::Tool {
                tool: "native tool".into(),
                summary: "Cancelled".into(),
            },
            HistoryFact::Assistant("**older answer**".into()),
        ],
    );
    let items = state
        .transcript
        .nodes()
        .iter()
        .map(|node| &node.item)
        .collect::<Vec<_>>();
    assert!(
        matches!(items.as_slice(), [
            DisplayItem::Card(old_user), DisplayItem::Activity(failed), DisplayItem::Activity(cancelled),
            DisplayItem::Block(old_answer), DisplayItem::Card(new_user), DisplayItem::Activity(success),
            DisplayItem::Block(new_answer), DisplayItem::Block(notice),
        ] if old_user.role == CardRole::User && old_user.content == long_prompt && old_user.copy_source == long_prompt
            && new_user.role == CardRole::User && new_user.content == "new prompt"
            && failed.state == ActivityState::Failure && failed.label == "Command" && failed.summary.contains("cargo check")
            && cancelled.state == ActivityState::Cancelled
            && success.state == ActivityState::Success && success.label == "File" && success.summary.contains("src/lib.rs")
            && old_answer.format == TranscriptFormat::Markdown && old_answer.content == "**older answer**"
            && new_answer.format == TranscriptFormat::Markdown && new_answer.content == "**new answer**"
            && notice.format == TranscriptFormat::CenteredNotice && notice.content == "pi -> codex"
        ),
        "unexpected restored transcript: {items:?}"
    );
    assert_eq!(
        state.latest_completed_assistant_markdown(),
        Some("**new answer**")
    );
}

const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);

fn timing_enabled() -> bool {
    std::env::var("EAGENT_TIMING").as_deref() == Ok("1")
}

pub async fn fresh(
    requested: Option<BackendId>,
    args: Vec<String>,
    state_dir: Option<PathBuf>,
    scratch: bool,
) -> anyhow::Result<()> {
    let mut phases = PhaseTimers::buffered(timing_enabled());
    let target = fresh_target(
        requested,
        args,
        state_dir.clone(),
        scratch,
        std::env::current_dir()?,
        BackendId::Pi,
        None,
    )
    .await?;
    phases.mark("resolve startup target");
    run(target, state_dir, phases).await
}

async fn fresh_target(
    requested: Option<BackendId>,
    args: Vec<String>,
    state_dir: Option<PathBuf>,
    scratch: bool,
    default_cwd: PathBuf,
    fallback_backend: BackendId,
    inherited_executable: Option<&(BackendId, PathBuf)>,
) -> anyhow::Result<AttachTarget> {
    if scratch && args.iter().any(|arg| arg == "--cwd") {
        bail!("e new chooses its own workspace; --cwd cannot be supplied");
    }
    let required = requested.or_else(|| match args.as_slice() {
        [] => None,
        [flag, _] if flag == "--cwd" => None,
        _ => Some(BackendId::Pi),
    });
    let store = e_agent::storage::Store::open(state_dir.clone()).await?;
    let config = config::load();
    let preferred = crate::startup_model::choose(&store, &config, required).await?;
    let backend = preferred
        .as_ref()
        .map(|m| m.backend)
        .or(requested)
        .unwrap_or(fallback_backend);
    let route = if let Some(model) = preferred {
        let effort = if config.has_route_effort(backend, &model.provider, &model.model) {
            store
                .detached_model_catalogs()
                .await?
                .into_iter()
                .find(|(agent, _)| *agent == backend)
                .and_then(|(_, providers)| providers.into_iter().find(|p| p.id == model.provider))
                .and_then(|p| p.models.into_iter().find(|m| m.id == model.model))
                .and_then(|m| config.route_effort(backend, &model.provider, &m))
        } else {
            None
        };
        Some(e_runtime::agent::ModelSelection {
            provider: model.provider,
            model: model.model,
            reasoning_effort: effort,
        })
    } else {
        None
    };
    if backend == BackendId::Dsh {
        return Ok(AttachTarget::NewDsh {
            cwd: (!scratch).then_some(default_cwd),
            url: crate::dsh::parse_url(args)?,
            mode: config.default_mode,
        });
    }
    let (mut cwd, mut executable, mut project_approval) = (None, None, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let target = match (backend, arg.as_str()) {
            (BackendId::Pi, "--approve" | "--no-approve") => {
                project_approval = Some(arg == "--approve");
                continue;
            }
            (_, "--cwd") => &mut cwd,
            (BackendId::Codex | BackendId::Antigravity, "--executable")
            | (BackendId::Pi, "--pi") => &mut executable,
            _ => bail!("unsupported shared {} option `{arg}`", backend.name()),
        };
        if target.is_some() {
            bail!("{arg} may only be supplied once");
        }
        *target = Some(PathBuf::from(
            args.next()
                .with_context(|| format!("{arg} requires a path"))?,
        ));
    }
    let cwd = if scratch {
        None
    } else {
        let path = match cwd {
            Some(path) => std::path::absolute(path)?,
            None => default_cwd,
        };
        anyhow::ensure!(
            path.is_dir(),
            "the workspace directory does not exist: {}",
            path.display()
        );
        Some(path)
    };
    let executable_env = match backend {
        BackendId::Pi => "EAGENT_PI_EXECUTABLE",
        BackendId::Codex => "EAGENT_CODEX_EXECUTABLE",
        BackendId::Antigravity => "EAGENT_ANTIGRAVITY_EXECUTABLE",
        _ => bail!("Unsupported shared-session backend"),
    };
    let executable = executable
        .or_else(|| {
            inherited_executable
                .filter(|(agent, _)| *agent == backend)
                .map(|(_, path)| path.clone())
        })
        .or_else(|| std::env::var_os(executable_env).map(PathBuf::from));
    if executable.as_ref().is_some_and(|path| !path.is_absolute()) {
        bail!(
            "the shared {} executable must be an absolute path",
            backend.name()
        );
    }
    let target = match backend {
        BackendId::Pi => AttachTarget::NewPi {
            project_approval,
            cwd,
            executable,
            route,
        },
        BackendId::Antigravity => AttachTarget::NewAntigravity {
            cwd,
            executable,
            route,
        },
        BackendId::Codex => AttachTarget::NewCodex {
            cwd,
            executable,
            route,
        },
        _ => bail!("Unsupported shared-session backend"),
    };
    Ok(target)
}

pub async fn resume(id: ConversationId, state_dir: Option<PathBuf>) -> anyhow::Result<()> {
    run(
        AttachTarget::Existing {
            conversation: id.as_str().to_owned(),
            cursor: None,
        },
        state_dir,
        PhaseTimers::buffered(timing_enabled()),
    )
    .await
}

struct Attachment {
    state_root: PathBuf,
    reader: Reader,
    writer: Writer,
    worktree_discovery_us: Option<u64>,
    conversation: String,
    backend: BackendId,
    route: Option<ModelSelection>,
    cwd: PathBuf,
    title: String,
    seed_draft: Option<String>,
    stream: String,
    sequence: u64,
    control: Control,
    binding: Option<Binding>,
    page: Option<HistoryPage>,
    events: Vec<AgentEvent>,
    children: Vec<ChildDecision>,
    child_tasks: Vec<ChildTaskStatus>,
    submissions: Vec<Submission>,
    branch: Option<BranchResult>,
}

struct BranchResult {
    conversation: String,
    editor: Option<String>,
    continuation: BranchContinuation,
}

struct HistoryPage {
    before: Option<u64>,
    entries: Vec<HistoryEntry>,
}

async fn attach(endpoint: &Endpoint, target: AttachTarget) -> anyhow::Result<Attachment> {
    attach_timed(endpoint, target, &mut PhaseTimers::default()).await
}

async fn attach_timed(
    endpoint: &Endpoint,
    target: AttachTarget,
    phases: &mut PhaseTimers,
) -> anyhow::Result<Attachment> {
    let (mut reader, mut writer) = endpoint
        .connect_or_launch()
        .await
        .context("connect to shared e-server")?
        .split();
    phases.mark("IPC connect/launch and handshake");
    send(&mut writer, ClientMessage::Attach { target }).await?;
    tokio::time::timeout(ATTACH_TIMEOUT, async {
        let ServerMessage::Attached {
            conversation,
            backend,
            route,
            cwd,
            title,
            seed_draft,
            stream,
            mode,
            sequence,
            control,
            binding,
            before,
            worktree_discovery_us,
        } = receive_initial(&mut reader).await?
        else {
            bail!("Expected shared session attachment");
        };
        let mut events = Vec::new();
        let mut children = None;
        let mut child_tasks = None;
        let mut submissions = None;
        let page = if matches!(mode, AttachMode::Resume) {
            None
        } else {
            let ServerMessage::History {
                before: page_before,
                entries,
            } = receive_initial(&mut reader).await?
            else {
                bail!("Expected initial shared session history");
            };
            anyhow::ensure!(before == page_before, "Mismatched initial history cursor");
            if let AttachMode::Snapshot {
                durable_through,
                state_events,
            } = mode
            {
                anyhow::ensure!(
                    entries
                        .iter()
                        .all(|entry| entry.sequence <= durable_through),
                    "History crosses the snapshot watermark"
                );
                for _ in 0..state_events {
                    match receive_initial(&mut reader).await? {
                        ServerMessage::SnapshotEvent { event } => events.push(event),
                        ServerMessage::SnapshotChildDecisions { decisions }
                            if binding.is_some() && children.is_none() =>
                        {
                            children = Some(decisions)
                        }
                        ServerMessage::SnapshotChildTasks { tasks } if child_tasks.is_none() => {
                            child_tasks = Some(tasks);
                        }
                        ServerMessage::SnapshotSubmissions { entries } if submissions.is_none() => {
                            submissions = Some(entries);
                        }
                        _ => bail!("Expected shared session snapshot state"),
                    }
                }
            }
            Some(HistoryPage { before, entries })
        };
        Ok(Attachment {
            state_root: endpoint.state_dir().to_owned(),
            reader,
            writer,
            worktree_discovery_us,
            conversation,
            backend,
            route,
            cwd,
            title,
            seed_draft,
            stream,
            sequence,
            control,
            binding,
            page,
            events,
            children: children.unwrap_or_default(),
            child_tasks: child_tasks.unwrap_or_default(),
            submissions: submissions.unwrap_or_default(),
            branch: None,
        })
    })
    .await
    .context("timed out attaching to the shared session")?
}

async fn reconnect(
    endpoint: &Endpoint,
    conversation: String,
    cursor: Cursor,
) -> anyhow::Result<Attachment> {
    let attempt = || {
        attach(
            endpoint,
            AttachTarget::Existing {
                conversation: conversation.clone(),
                cursor: Some(cursor.clone()),
            },
        )
    };
    for delay in [250, 1000] {
        if let Ok(attachment) = attempt().await {
            return Ok(attachment);
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    attempt().await
}

async fn run(
    target: AttachTarget,
    state_dir: Option<PathBuf>,
    mut phases: PhaseTimers,
) -> anyhow::Result<()> {
    let endpoint = Endpoint::new(resolve_state_root(state_dir)?)?;
    phases.mark("resolve private IPC endpoint");
    let executable = match &target {
        AttachTarget::NewPi { executable, .. } => {
            executable.clone().map(|path| (BackendId::Pi, path))
        }
        AttachTarget::NewCodex { executable, .. } => {
            executable.clone().map(|path| (BackendId::Codex, path))
        }
        AttachTarget::NewAntigravity { executable, .. } => executable
            .clone()
            .map(|path| (BackendId::Antigravity, path)),
        _ => None,
    };
    let attached = attach_timed(&endpoint, target, &mut phases).await?;
    phases.mark("IPC attach and initial snapshot");
    if timing_enabled() {
        let elapsed = attached.worktree_discovery_us.map_or_else(
            || "not run".into(),
            |us| format!("{:.2} ms", us as f64 / 1000.0),
        );
        eprintln!("[e timing] worktree discovery (within attach): {elapsed}");
    }
    let (config, themes) = private_effects::load_config();
    let (mut drafts, warning) = match Drafts::from_env(endpoint.state_dir()) {
        Ok(drafts) => (drafts, None),
        Err(error) => (
            None,
            Some(format!("Private drafts are memory-only: {error}")),
        ),
    };
    let mut private_inputs = HashMap::new();
    let (client, reader) = new_client(
        attached,
        config,
        themes,
        drafts.as_mut(),
        &mut private_inputs,
    )
    .await?;
    if let Some(warning) = warning {
        client.notice(warning);
    }
    phases.mark("frontend configuration and state");
    let reporter = herdr::Reporter::from_env();
    let result = workspace::run(
        (client, reader),
        &endpoint,
        &mut phases,
        executable,
        &mut drafts,
        &mut private_inputs,
        reporter.as_ref(),
    )
    .await;
    if let Some(reporter) = reporter {
        reporter.shutdown().await;
    }
    phases.flush();
    result
}

async fn new_client(
    attached: Attachment,
    config: Config,
    themes: Vec<ThemeFile>,
    drafts: Option<&mut Drafts>,
    private_inputs: &mut HashMap<ConversationId, InputState>,
) -> anyhow::Result<(Client, Reader)> {
    let Attachment {
        state_root,
        reader,
        writer,
        conversation,
        backend,
        route,
        cwd,
        title,
        seed_draft,
        stream,
        sequence,
        control,
        binding,
        page,
        events,
        children,
        child_tasks,
        submissions,
        ..
    } = attached;
    let page = page.context("Cannot resume an uncached stream")?;
    let mut client = Client::detached(
        ConversationId::parse(&conversation)?,
        state_root,
        backend,
        cwd,
        route,
        config,
        themes,
    );
    client.binding = binding;
    client.stream = stream;
    client.sequence = sequence;
    client.control = control;
    client.writer = Some(writer);
    {
        let mut state = client.state.lock().unwrap();
        state.session.session_title = Some(title);
        if binding.is_some() {
            state.pending_backend = None;
            state.set_pending_model_route(None);
        }
    }
    client.apply_preamble(page, events).await?;
    client.install_submissions(submissions);
    let mut input = std::mem::replace(
        &mut client.state.lock().unwrap().interaction.input,
        e_tui::input::InputState::new(&client.config),
    );
    if let Some(mut previous) = private_inputs.remove(&client.conversation) {
        private_effects::refresh_input_config(&mut previous, &client.config);
        input = previous;
    } else {
        let legacy = seed_draft.as_deref();
        let restored = match drafts {
            Some(drafts) => drafts.restore(&mut input, &client.conversation, legacy),
            None => private_drafts::restore_legacy(&mut input, &client.conversation, legacy),
        };
        if let Err(error) = restored {
            client.error(format!("Could not restore the private draft: {error}"));
        }
    }
    {
        let mut state = client.state.lock().unwrap();
        state.interaction.input = input;
        client.children.replace(children, &mut state);
        project_child_tasks(&mut state, child_tasks);
    }
    client.notice(format!(
        "Shared {} session {conversation} · {} · F12: take control",
        backend.name(),
        role(control)
    ));
    Ok((client, reader))
}

fn project_child_tasks(state: &mut RuntimeState, tasks: impl IntoIterator<Item = ChildTaskStatus>) {
    let now = Instant::now();
    for task in tasks {
        state.session.start_app_task(task.task.clone(), task.label);
        state.set_app_task_retrying(&task.task, task.retrying, now);
    }
}

async fn receive_initial(reader: &mut Reader) -> anyhow::Result<ServerMessage> {
    match reader
        .recv()
        .await?
        .context("e-server disconnected during attach")?
    {
        ServerMessage::Error { message } => bail!("Shared session attach failed: {message}"),
        message => Ok(message),
    }
}

async fn send(writer: &mut Writer, message: ClientMessage) -> anyhow::Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, writer.send(&message))
        .await
        .context("timed out writing to e-server")??;
    Ok(())
}

fn frontend(backend: BackendId) -> FrontendKind {
    match backend {
        BackendId::Codex => FrontendKind::Codex,
        BackendId::Pi => FrontendKind::Pi,
        BackendId::Antigravity => FrontendKind::Antigravity,
        BackendId::Dsh => FrontendKind::Dsh,
    }
}

fn route_intent(backend: BackendId, model: Option<ModelSelection>) -> ModelRouteIntent {
    ModelRouteIntent {
        backend,
        target: model.map_or(ModelRouteTarget::BackendDefault, ModelRouteTarget::Exact),
    }
}

fn role(control: Control) -> &'static str {
    if control.controller {
        "controller"
    } else {
        "observer"
    }
}

fn queue_projection(entries: &[Submission]) -> Vec<PendingPrompt> {
    entries
        .iter()
        .filter(|entry| entry.display.is_none())
        .map(|entry| {
            let mut row = PendingPrompt::new(PromptInput::text(entry.text.clone()), entry.delivery);
            row.shared = Some(SharedQueueRow {
                transition: entry.agent_transition.then_some(entry.route.backend),
            });
            row
        })
        .collect()
}

struct Pending {
    id: u64,
    prompt: Option<PromptInput>,
    draft_unchanged: bool,
    confirming_recovery: bool,
    dismissed_task: Option<String>,
    shell: Option<PendingShell>,
}

impl Pending {
    fn acknowledge_prompt(&self, interaction: &mut InteractionModel) {
        let Some(prompt) = &self.prompt else {
            return;
        };
        if self.draft_unchanged && interaction.input.composer_matches(prompt) {
            interaction.input.clear_after_first_send();
            interaction.scroll = Default::default();
        } else if let Some(text) = prompt.plain_text() {
            interaction.input.push_history(text.to_owned());
        }
    }
}

struct Client {
    conversation: ConversationId,
    state_root: PathBuf,
    backend: BackendId,
    route: Option<ModelSelection>,
    selection: Option<ModelRouteIntent>,
    cwd: PathBuf,
    switching: bool,
    state: Arc<Mutex<RuntimeState>>,
    config: Config,
    themes: Vec<ThemeFile>,
    theme: Theme,
    file_opener: FileOpener,
    shell: LocalShell,
    stream: String,
    sequence: u64,
    control: Control,
    binding: Option<Binding>,
    before: Option<u64>,
    next_id: u64,
    pending: Option<Pending>,
    branch_reply: Option<tokio::sync::oneshot::Sender<anyhow::Result<BranchResult>>>,
    choosing_branch: bool,
    branch_choices: Option<anyhow::Result<Vec<BranchChoice>>>,
    mcp_replies: HashMap<u64, String>,
    mcp_summaries: HashMap<BackendId, String>,
    question: Option<AgentEvent>,
    children: ChildDecisions,
    queued: Vec<Submission>,
    writer: Option<Writer>,
}

impl Client {
    fn detached(
        conversation: ConversationId,
        state_root: PathBuf,
        backend: BackendId,
        cwd: PathBuf,
        route: Option<ModelSelection>,
        config: Config,
        themes: Vec<ThemeFile>,
    ) -> Self {
        let images_enabled = config.images_enabled();
        let config = config
            .for_backend(backend.name())
            .with_startup_image_display(images_enabled);
        let theme = config.theme();
        let mut state = RuntimeState::default();
        state.application_conversation = true;
        state.frontend = frontend(backend);
        state.pending_backend = Some(backend);
        state.set_pending_model_route(Some(route_intent(backend, route.clone())));
        state.tui.config = config.clone();
        state.tui.interaction = InteractionModel::new(&config);
        state.interaction.input.history_limit = config.history_limit.max(1);
        state.session.session_cwd = Some(cwd.to_string_lossy().into_owned());
        let shell = LocalShell::default();
        state.shell.name = shell.runner.name();
        Self {
            conversation,
            state_root,
            backend,
            route,
            selection: None,
            cwd,
            switching: false,
            state: Arc::new(Mutex::new(state)),
            config,
            themes,
            theme,
            file_opener: FileOpener::default(),
            shell,
            stream: String::new(),
            sequence: 0,
            control: Control {
                controller: false,
                generation: 0,
            },
            binding: None,
            before: None,
            next_id: 1,
            pending: None,
            branch_reply: None,
            choosing_branch: false,
            branch_choices: None,
            mcp_replies: HashMap::new(),
            mcp_summaries: HashMap::new(),
            question: None,
            children: ChildDecisions::default(),
            queued: Vec::new(),
            writer: None,
        }
    }

    fn checkpoint_draft(&self, drafts: Option<&mut Drafts>) -> anyhow::Result<()> {
        if let Some(drafts) = drafts.filter(|_| !self.stream.is_empty()) {
            let composer = self
                .state
                .lock()
                .unwrap()
                .interaction
                .input
                .saved_composer(self.conversation.as_str());
            drafts.checkpoint(&self.conversation, composer)?;
        }
        Ok(())
    }

    fn try_checkpoint_draft(&self, drafts: Option<&mut Drafts>) {
        if let Err(error) = self.checkpoint_draft(drafts) {
            self.error(format!("Could not save the private draft: {error}"));
        }
    }

    fn reopen_target(&self, target: &str) -> anyhow::Result<Option<AttachTarget>> {
        let id = ConversationId::parse(target)?;
        if id == self.conversation {
            return Ok(None);
        }
        anyhow::ensure!(!self.switching, "Already reopening a conversation");
        anyhow::ensure!(
            !self.local_shell_busy(),
            "Wait for the local shell to finish"
        );
        anyhow::ensure!(
            self.pending.is_none(),
            "Wait for e-server to acknowledge the previous request"
        );
        Ok(Some(AttachTarget::Existing {
            conversation: target.to_owned(),
            cursor: None,
        }))
    }

    fn cursor(&self) -> Cursor {
        Cursor {
            stream: self.stream.clone(),
            sequence: self.sequence,
            before: self.before,
        }
    }

    async fn apply_preamble(
        &mut self,
        page: HistoryPage,
        events: Vec<AgentEvent>,
    ) -> anyhow::Result<()> {
        self.history(page.before, page.entries)?;
        for event in events {
            use e_runtime::agent::TimelineFact;
            let restored_answer = matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                if matches!(record.fact, TimelineFact::AssistantChunk { .. } | TimelineFact::AssistantMessage { .. }));
            if restored_answer {
                self.state.lock().unwrap().replaying = true;
            }
            let actions = self.project(event);
            if restored_answer {
                self.state.lock().unwrap().replaying = false;
            }
            self.effects(actions).await?;
        }
        Ok(())
    }

    async fn install_new_side(&mut self, attached: Attachment) -> anyhow::Result<Reader> {
        self.conversation = ConversationId::parse(&attached.conversation)?;
        self.cwd = attached.cwd;
        self.binding = attached.binding;
        self.install_route(Route {
            backend: attached.backend,
            model: attached.route,
        });
        self.state.lock().unwrap().session.session_cwd =
            Some(self.cwd.to_string_lossy().into_owned());
        let page = attached
            .page
            .context("Side attachment omitted its initial history")?;
        self.apply_preamble(page, attached.events).await?;
        self.state.lock().unwrap().session.session_title = Some(attached.title);
        self.control = attached.control;
        self.stream = attached.stream;
        self.sequence = attached.sequence;
        self.writer = Some(attached.writer);
        if let Some(branch) = attached.branch {
            let mut state = self.state.lock().unwrap();
            let untouched = state.interaction.input.buf.is_empty()
                && state.interaction.input.history.is_empty()
                && state.interaction.queue.is_empty();
            if let Some(editor) = branch.editor.filter(|_| untouched) {
                state.interaction.input.restore_text(editor);
            }
            drop(state);
            self.notice(match branch.continuation {
                BranchContinuation::Native => "Side conversation inherited native context",
                BranchContinuation::HistoryHandoff => "Side conversation copied e history; the next send starts a fresh agent with a history reference",
                BranchContinuation::FreshWithoutHistory => "Side conversation copied e history; DSH starts fresh and does not inherit that context",
                BranchContinuation::HistoryOnly => "Side conversation copied e history only; this branch is read-only on the current backend",
            });
        } else {
            self.notice(format!(
                "Shared Pi side session {}",
                self.conversation.as_str()
            ));
        }
        Ok(attached.reader)
    }

    async fn install_reconnect(&mut self, attached: Attachment) -> anyhow::Result<Reader> {
        let Attachment {
            reader,
            writer,
            conversation,
            backend,
            route,
            cwd,
            title,
            stream,
            sequence,
            control,
            binding,
            page,
            events,
            children,
            child_tasks,
            submissions,
            ..
        } = attached;
        anyhow::ensure!(
            conversation == self.conversation.as_str(),
            "Reconnected to a different conversation"
        );
        self.cwd = cwd;
        if let Some(page) = page {
            self.binding = binding;
            self.install_route(Route {
                backend,
                model: route,
            });
            self.queued.clear();
            self.question = None;
            let history_view = {
                let mut state = self.state.lock().unwrap();
                let reading = state.reading.take();
                let preview_fullscreen = state.preview.fullscreen;
                let history_view = state.history_page.take();
                state.reset_transcript();
                state.reading = reading;
                state.preview.fullscreen = preview_fullscreen;
                state.catalogs = Default::default();
                state.session.session_id = None;
                state.session.status = Default::default();
                state.session.provider = None;
                state.session.model = None;
                state.session.session_cwd = Some(self.cwd.to_string_lossy().into_owned());
                state.session.session_title = Some(title);
                state.pending_backend = binding.is_none().then_some(self.backend);
                state.starting_backend = false;
                state.interaction.approval = None;
                if state.interaction.question.take().is_some() {
                    state.interaction.input_page = None;
                }
                history_view
            };
            self.apply_preamble(page, events).await?;
            self.install_submissions(submissions);
            let mut state = self.state.lock().unwrap();
            state.history_page = history_view;
            self.children = ChildDecisions::default();
            self.children.replace(children, &mut state);
            project_child_tasks(&mut state, child_tasks);
        } else {
            anyhow::ensure!(
                stream == self.stream && sequence == self.sequence,
                "Reconnect returned the wrong stream cursor"
            );
        }
        self.stream = stream;
        self.sequence = sequence;
        self.control = control;
        self.next_id = 1;
        self.writer = Some(writer);
        Ok(reader)
    }

    async fn send_connected(&mut self, message: ClientMessage) {
        if let Some(writer) = &mut self.writer {
            if let Err(error) = send(writer, message).await {
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::InvalidInput)
                {
                    let mut message = error.to_string();
                    if let Some(pending) = self.pending.take() {
                        message = self.recover_draft(pending, message);
                    }
                    self.error(message);
                } else {
                    self.writer = None;
                }
            }
        }
    }

    async fn terminal(
        &mut self,
        event: Event,
        size: TerminalSize,
        presentation: &Presentation,
        state_dir: &Path,
        drafts: Option<&mut Drafts>,
    ) -> anyhow::Result<bool> {
        if let Event::Key(key) = &event {
            if key.kind != KeyEventKind::Release
                && key.modifiers == KeyModifiers::NONE
                && key.code == KeyCode::F(12)
            {
                if !self.control.controller {
                    self.request(None, None).await?;
                }
                return Ok(false);
            }
            if key.kind == KeyEventKind::Press
                && self
                    .config
                    .key_mapping
                    .resolve_global(e_tui::key_mapping::Scope::Global, key)
                    == Some(e_tui::key_mapping::Action::QuitConversation)
            {
                return Ok(true);
            }
        }
        let (mut interaction, focus) = {
            let mut state = self.state.lock().unwrap();
            let interaction = std::mem::take(&mut state.interaction);
            let review = interaction
                .approval
                .as_ref()
                .is_some_and(|card| card.review.is_some());
            let focus = TerminalFocus {
                help_visible: interaction.help_visible,
                input_page_open: interaction.input_page.is_some() && !review,
                approval_open: interaction.approval.is_some(),
                reading_view_open: state.reading.is_some(),
                history_view_open: state.history_page.is_some(),
            };
            (interaction, focus)
        };
        let route = route_terminal_event(event, focus, &self.config.key_mapping);
        let (mapped, compacting) = if let TerminalRoute::Ordinary(ref key) = route {
            let state = self.state.lock().unwrap();
            let idle = state.is_fully_idle();
            (
                state
                    .mcp
                    .is_none()
                    .then(|| {
                        self.config
                            .key_mapping
                            .resolve(interaction.input.key_scope(idle), key)
                    })
                    .flatten(),
                state.is_compacting(),
            )
        } else {
            (None, false)
        };
        if mapped == Some(KeyAction::CancelOrInterrupt) {
            if self.local_shell_busy() {
                self.state.lock().unwrap().interaction = interaction;
                self.cancel_local_shell();
                return Ok(false);
            }
            if !self.queued.is_empty() {
                self.state.lock().unwrap().interaction = interaction;
                if let Some(submission) = cancellable_submission(&self.queued) {
                    self.request(Some(Action::CancelQueuedPrompt { submission }), None)
                        .await?;
                } else if self
                    .queued
                    .first()
                    .is_some_and(|head| head.record.is_some())
                {
                    self.request(Some(Action::Interrupt), None).await?;
                } else if !self
                    .queued
                    .first()
                    .is_some_and(|head| head.phase == SubmissionPhase::CancellingSteer)
                {
                    self.error("No queued submission can be cancelled before native settlement");
                }
                return Ok(false);
            }
        }
        let approval = interaction.approval.clone();
        let state = Arc::clone(&self.state);
        let mut actions = RuntimeController::apply_terminal_route(
            route,
            size,
            Instant::now(),
            &state,
            presentation.selection_frame(),
            &mut self.terminal_ui(&mut interaction),
        );
        interaction.input.history_limit = self.config.history_limit.max(1);
        let answered_question = actions.iter().any(|action| {
            matches!(
                action,
                UiAction::Agent(
                    AgentRequest::AnswerQuestions { .. } | AgentRequest::CancelQuestions { .. }
                )
            )
        });
        if actions.iter().any(|action| {
            matches!(
                action,
                UiAction::Agent(
                    AgentRequest::DecideApproval { .. } | AgentRequest::ApprovalAnswer { .. }
                )
            )
        }) {
            interaction.approval = approval;
        }
        let (prompt, record, task, model, worktree) = {
            let mut state = self.state.lock().unwrap();
            state.pending_backend = self.binding.is_none().then_some(self.backend);
            state.interaction = interaction;
            (
                state.first_send.take(),
                state.first_record.take(),
                state.app_task_action.take(),
                state.take_model_route_intent(),
                state.worktree_command.take(),
            )
        };
        if answered_question {
            let needs_restore = self.state.lock().unwrap().interaction.input_page.is_none();
            if needs_restore {
                if let Some(event) = self.question.clone() {
                    actions.extend(self.project(event));
                }
            }
        }
        if let Some(selector) = worktree {
            if selector.is_empty() {
                match e_server::worktrees::discover(&self.cwd).await {
                    Ok(Some(checkout)) => match e_server::worktrees::describe(
                        &checkout.project,
                        &checkout.root,
                        &self.cwd,
                    )
                    .await
                    {
                        Ok(message) => self.notice(message),
                        Err(error) => self.error(error.to_string()),
                    },
                    Ok(None) => self.error("This conversation has no Git project"),
                    Err(error) => self.error(error.to_string()),
                }
            } else {
                let selector = selector
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(&selector)
                    .to_owned();
                self.request(Some(Action::SwitchWorkspace { selector }), None)
                    .await?;
            }
        }
        if let Some(task) = task {
            self.task_command(task, state_dir).await?;
        }
        if let Some(selection) = model {
            if (selection.backend == BackendId::Dsh) != (self.backend == BackendId::Dsh) {
                self.error("Shared DSH does not participate in routed handoffs");
            } else if self.backend == BackendId::Dsh
                && matches!(selection.target, ModelRouteTarget::Exact(_))
            {
                self.error("Shared DSH does not support model or effort selection");
            } else {
                self.state
                    .lock()
                    .unwrap()
                    .set_pending_model_route(Some(selection.clone()));
                self.selection = Some(selection);
            }
        }
        if record.is_some() || prompt.is_some() {
            self.try_checkpoint_draft(drafts);
        }
        if let Some(mut record) = record {
            if mapped == Some(KeyAction::SendAfterTurn) || compacting {
                record.delivery = PromptDelivery::AfterTurn;
            }
            let original = record.recovery_input();
            if let Some(text) = record.prompt.plain_text() {
                self.request(
                    Some(Action::SubmitRecord {
                        text: text.to_owned(),
                        state: record.prompt_state,
                        restore_route: record.restore_route,
                        delivery: record.delivery,
                    }),
                    Some(original),
                )
                .await?;
            } else {
                self.error("Native Records require text-only input");
            }
        }
        if let Some(prompt) = prompt {
            let delivery = if compacting || mapped == Some(KeyAction::SendAfterTurn) {
                PromptDelivery::AfterTurn
            } else {
                PromptDelivery::Asap
            };
            self.prompt(prompt, delivery).await?;
        }
        let quit = self.effects(actions).await?;
        if let Some(pending) = &mut self.pending {
            if let Some(prompt) = &pending.prompt {
                pending.draft_unchanged &= self
                    .state
                    .lock()
                    .unwrap()
                    .interaction
                    .input
                    .composer_matches(prompt);
            }
        }
        Ok(quit)
    }

    async fn task_command(&mut self, task: AppTaskAction, state_dir: &Path) -> anyhow::Result<()> {
        let result = match task {
            AppTaskAction::List => {
                Store::read_task_list(state_dir.to_owned(), self.conversation.clone())
                    .await
                    .map(|tasks| task_view::list(&tasks))
                    .map_err(Into::into)
            }
            AppTaskAction::Show(task) => {
                async {
                    let details = Store::read_task_details(
                        state_dir.to_owned(),
                        self.conversation.clone(),
                        TaskId::parse(&task)?,
                    )
                    .await?
                    .context("Application task not found in this conversation")?;
                    task_view::show(state_dir, details).await
                }
                .await
            }
            AppTaskAction::Dismiss(task) => {
                return self.request(Some(Action::DismissTask { task }), None).await;
            }
            AppTaskAction::Delegate { agent, prompt }
                if matches!(self.backend, BackendId::Pi | BackendId::Codex) =>
            {
                return self
                    .request(
                        Some(Action::Delegate {
                            agent,
                            brief: prompt,
                        }),
                        None,
                    )
                    .await;
            }
            AppTaskAction::Cancel(task)
                if matches!(self.backend, BackendId::Pi | BackendId::Codex) =>
            {
                return self.request(Some(Action::CancelChild { task }), None).await;
            }
            _ => Err(anyhow::anyhow!(
                "Manual delegation and task cancellation require a shared Pi or Codex binding"
            )),
        };
        match result {
            Ok(message) => self.notice(message),
            Err(error) => self.error(error.to_string()),
        }
        Ok(())
    }

    async fn inbound(&mut self, message: ServerMessage) -> anyhow::Result<bool> {
        match message {
            ServerMessage::Attached { .. }
            | ServerMessage::SnapshotEvent { .. }
            | ServerMessage::SnapshotChildDecisions { .. }
            | ServerMessage::SnapshotChildTasks { .. }
            | ServerMessage::SnapshotSubmissions { .. } => {
                bail!("Unexpected shared session attachment state")
            }
            ServerMessage::Refined { .. } => bail!("Unexpected desktop dictation reply"),
            ServerMessage::Error { message } => bail!("e-server: {message}"),
            ServerMessage::History { before, entries } => self.history(before, entries)?,
            ServerMessage::Mcp { binding, event } => {
                if self.binding == Some(binding) && self.control.controller {
                    self.apply_mcp(event);
                }
            }
            ServerMessage::BranchChoices { id, choices } => {
                anyhow::ensure!(
                    self.choosing_branch
                        && self
                            .pending
                            .as_ref()
                            .is_some_and(|request| request.id == id),
                    "Unexpected branch choices reply {id}"
                );
                self.pending = None;
                self.choosing_branch = false;
                self.branch_choices = Some(Ok(choices));
            }
            ServerMessage::Branched {
                id,
                conversation,
                editor,
                continuation,
            } => {
                anyhow::ensure!(
                    self.pending
                        .as_ref()
                        .is_some_and(|request| request.id == id),
                    "Unexpected side branch reply {id}"
                );
                self.pending = None;
                if let Some(reply) = self.branch_reply.take() {
                    let _ = reply.send(Ok(BranchResult {
                        conversation,
                        editor,
                        continuation,
                    }));
                }
            }
            ServerMessage::RecoveryRequired { id } => {
                let pending = self
                    .pending
                    .as_mut()
                    .filter(|pending| {
                        pending.id == id && pending.prompt.is_some() && !pending.confirming_recovery
                    })
                    .context("Unexpected recovery request")?;
                pending.confirming_recovery = true;
                self.state.lock().unwrap().starting_backend = false;
            }
            ServerMessage::Reply { id, error } => {
                if let Some(local_id) = self.mcp_replies.remove(&id) {
                    if let Some(error) = error {
                        self.apply_mcp(McpEvent::Finished {
                            id: local_id,
                            error: Some(error),
                        });
                    }
                    return Ok(false);
                }
                anyhow::ensure!(
                    self.pending
                        .as_ref()
                        .is_some_and(|request| request.id == id),
                    "Unexpected shared session Reply {id}"
                );
                let mut pending = self.pending.take().unwrap();
                if std::mem::take(&mut self.choosing_branch) {
                    self.branch_choices = Some(Err(anyhow::anyhow!(
                        error.unwrap_or_else(|| "Missing branch choices".into())
                    )));
                } else if let Some(reply) = self.branch_reply.take() {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        error.unwrap_or_else(|| "Missing side branch result".into())
                    )));
                } else if let Some(shell) = pending.shell.take() {
                    self.local_shell_reply(id, shell, error).await;
                } else if let Some(error) = error {
                    let message = self.recover_draft(pending, error);
                    self.error(message);
                } else if pending.prompt.is_some() {
                    let mut state = self.state.lock().unwrap();
                    pending.acknowledge_prompt(&mut state.interaction);
                } else if let Some(task) = pending.dismissed_task {
                    self.notice(format!("Application task {task} dismissed, not consumed."));
                }
            }
            ServerMessage::Update { sequence, update } => {
                anyhow::ensure!(self.sequence.checked_add(1) == Some(sequence), "Shared session update gap after {} (received {sequence}); reattach to resynchronize", self.sequence);
                self.sequence = sequence;
                match update {
                    Update::Control(control) => {
                        if self.control.controller != control.controller {
                            let message =
                                format!("Shared session: {} · F12: take control", role(control));
                            self.state
                                .lock()
                                .unwrap()
                                .interaction
                                .notice
                                .show(message.clone(), Instant::now());
                            self.notice(message);
                        }
                        if self.control.generation != control.generation {
                            if self.confirming_recovery() {
                                self.pending = None;
                            }
                            self.mcp_summaries.clear();
                            self.state.lock().unwrap().mcp = None;
                        }
                        self.control = control;
                    }
                    Update::Title(title) => {
                        let actions = self.project(AgentEvent::Session(
                            e_runtime::agent::SessionEvent::Title(title),
                        ));
                        return self.effects(actions).await;
                    }
                    Update::Workspace(cwd) => {
                        self.mcp_summaries.clear();
                        let previous = std::mem::replace(&mut self.cwd, cwd);
                        let next = self.cwd.to_string_lossy();
                        let mut state = self.state.lock().unwrap();
                        state.session.session_cwd = Some(next.to_string());
                        state.session.session_id = None;
                        state.catalogs = Default::default();
                        state.interaction.input.sync_path_workspace(&next);
                        state.preview.select(None);
                        state.preview.cache = Default::default();
                        state.push_system_message(format!(
                            "Workspace: {} → {next}",
                            previous.display()
                        ));
                    }
                    Update::Route(route) => self.install_route(route),
                    Update::Binding(binding) => {
                        let mut state = self.state.lock().unwrap();
                        if self.binding != binding {
                            self.mcp_summaries.clear();
                            state.mcp = None;
                            state.mcp_reload_required = false;
                            if binding.is_none() {
                                state.catalogs = Default::default();
                                state.retire_binding_projection();
                            }
                        }
                        self.binding = binding;
                        state.pending_backend = binding.is_none().then_some(self.backend);
                        state.session.native_control_pending = false;
                        state.set_pending_model_route(self.selection.clone().or_else(|| {
                            binding
                                .is_none()
                                .then(|| route_intent(self.backend, self.route.clone()))
                        }));
                        state.starting_backend = false;
                        if self.binding.is_none() {
                            self.children = ChildDecisions::default();
                            self.question = None;
                            state.interaction.approval = None;
                            if state.interaction.question.take().is_some() {
                                state.interaction.input_page = None;
                            }
                        }
                    }
                    Update::Agent(event) => {
                        let actions = self.project(event);
                        return self.effects(actions).await;
                    }
                    Update::ChildDecisions(decisions) => {
                        anyhow::ensure!(
                            self.binding.is_some(),
                            "Child decisions have no active parent binding"
                        );
                        self.children
                            .replace(decisions, &mut self.state.lock().unwrap());
                    }
                    Update::SessionCreated(id) => self.notice(format!("New session: {id}")),
                    Update::ChildTask(task) => {
                        project_child_tasks(&mut self.state.lock().unwrap(), [task]);
                    }
                    Update::ChildSettled {
                        task,
                        label,
                        succeeded,
                        first_line,
                    } => {
                        let mut state = self.state.lock().unwrap();
                        let slot = state
                            .session
                            .settle_app_task(&task, succeeded, Instant::now());
                        if let (true, Some(first_line)) = (succeeded, first_line) {
                            state.push_task_return(
                                &task,
                                label,
                                slot.unwrap_or_default(),
                                first_line,
                            );
                        }
                    }
                    Update::Submissions(entries) => self.install_submissions(entries),
                    Update::SubmissionEcho { .. } => {}
                    Update::Notice(message) => self.notice(message),
                    Update::Failure(message) => {
                        self.state.lock().unwrap().starting_backend = false;
                        self.error(message);
                    }
                }
            }
        }
        Ok(false)
    }

    fn install_submissions(&mut self, entries: Vec<Submission>) {
        let mut state = self.state.lock().unwrap();
        let language = state.config.language;
        for old in &self.queued {
            if old.display.as_ref().is_some_and(|display| {
                display.failure.is_none()
                    && (old.phase == SubmissionPhase::Waiting
                        || matches!(
                            display.progress,
                            SubmissionProgress::Starting | SubmissionProgress::Switching
                        ))
            }) && !entries.iter().any(|entry| entry.id == old.id)
            {
                state.set_routed_submission_notice(
                    old.id,
                    false,
                    Some(e_tui::i18n::tr(language, "transcript.submission_cancelled")),
                );
            }
        }
        for entry in &entries {
            let Some(display) = &entry.display else {
                continue;
            };
            state.show_routed_submission(entry.id, &entry.text);
            let failure = display.failure.as_ref().map(|reason| {
                e_tui::i18n::tr_args(
                    language,
                    "transcript.submission_failed",
                    &[("reason", reason.clone())],
                )
            });
            let main = if let Some(notice) = &display.notice {
                Some(notice.text.clone())
            } else if let Some(failure) = &failure {
                Some(failure.clone())
            } else {
                let key = match display.progress {
                    SubmissionProgress::Starting => Some("transcript.submission_starting"),
                    SubmissionProgress::Switching => Some("transcript.submission_switching"),
                    SubmissionProgress::Sending => None,
                };
                key.map(|key| {
                    e_tui::i18n::tr_args(
                        language,
                        key,
                        &[("agent", entry.route.backend.name().to_owned())],
                    )
                })
            };
            state.set_routed_submission_notice(entry.id, false, main);
            if display.notice.is_some() && failure.is_some() {
                state.set_routed_submission_notice(entry.id, true, failure);
            }
        }
        state.sending_submission = entries.first().is_some_and(|entry| {
            entry.record.is_none()
                && entry.display.as_ref().is_some_and(|display| {
                    display.progress == SubmissionProgress::Sending && display.failure.is_none()
                })
        });
        if self.backend != BackendId::Dsh {
            state.starting_backend = self.binding.is_none()
                && entries.iter().any(|entry| {
                    entry.display.as_ref().is_some_and(|display| {
                        display.progress == SubmissionProgress::Starting
                            && display.failure.is_none()
                    })
                });
        }
        self.queued = entries;
    }

    fn install_route(&mut self, route: Route) {
        let mut state = self.state.lock().unwrap();
        if self.backend != route.backend {
            self.backend = route.backend;
            self.config = self.config.for_backend(self.backend.name());
            state.tui.config = self.config.clone();
            state.frontend = frontend(self.backend);
            state.catalogs = Default::default();
        }
        state.pending_backend = self.binding.is_none().then_some(self.backend);
        self.route = route.model;
        state.set_pending_model_route(self.selection.clone().or_else(|| {
            self.binding
                .is_none()
                .then(|| route_intent(route.backend, self.route.clone()))
        }));
    }

    fn project(&mut self, mut event: AgentEvent) -> Vec<UiAction> {
        if let AgentEvent::Catalog(e_runtime::agent::CatalogEvent::Commands(commands)) = &mut event
        {
            commands.retain(|command| command.name != "side");
        }
        match &event {
            // The service owns history; a native snapshot is not an additional page.
            AgentEvent::Timeline(
                TimelineEvent::Snapshot { .. } | TimelineEvent::History { .. },
            ) => return Vec::new(),
            AgentEvent::Interaction(
                InteractionEvent::SetEditorText { .. } | InteractionEvent::AsapQueue { .. },
            ) => return Vec::new(),
            AgentEvent::Interaction(InteractionEvent::Question { .. }) => {
                self.question = Some(event.clone())
            }
            AgentEvent::Interaction(InteractionEvent::ApprovalWithdrawn { key })
                if self.backend == BackendId::Pi && self.binding == Some(key.binding) =>
            {
                let mut state = self.state.lock().unwrap();
                if state
                    .interaction
                    .approval
                    .as_ref()
                    .is_some_and(|card| card.review.is_none() && card.id == key.request_id)
                {
                    state.interaction.approval = None;
                }
            }
            AgentEvent::Interaction(InteractionEvent::QuestionResolved { request_id, .. }) => {
                if matches!(&self.question, Some(AgentEvent::Interaction(InteractionEvent::Question { request_id: id, .. })) if id == request_id)
                {
                    self.question = None;
                }
            }
            _ => {}
        }
        let mut interaction = std::mem::take(&mut self.state.lock().unwrap().interaction);
        let actions = RuntimeController::apply_agent(
            event.into(),
            &self.state,
            &mut RuntimeUiState {
                scroll: &mut interaction.scroll,
                input: &mut interaction.input,
                input_page: &mut interaction.input_page,
                approval: &mut interaction.approval,
                question: &mut interaction.question,
                queue: &mut interaction.queue,
            },
        );
        self.state.lock().unwrap().interaction = interaction;
        actions
    }

    fn history(&mut self, before: Option<u64>, entries: Vec<HistoryEntry>) -> anyhow::Result<()> {
        anyhow::ensure!(
            entries
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence),
            "Shared session history is out of order"
        );
        self.before = before;
        let entries = entries.into_iter().map(history_entry).collect::<Vec<_>>();
        let mut state = self.state.lock().unwrap();
        state.prepend_local_transcript(&entries);
        state.session.history_exhausted = before.is_none();
        state.session.history_loading = false;
        Ok(())
    }

    async fn prompt(
        &mut self,
        prompt: PromptInput,
        delivery: PromptDelivery,
    ) -> anyhow::Result<()> {
        let Some(text) = prompt
            .plain_text()
            .filter(|text| !text.trim().is_empty() && !text.trim_start().starts_with('/'))
        else {
            self.error("Only ordinary text prompts are supported in shared sessions");
            return Ok(());
        };
        let text = text.to_owned();
        let route = match &self.selection {
            Some(selection) => Route {
                backend: selection.backend,
                model: match &selection.target {
                    ModelRouteTarget::BackendDefault => None,
                    ModelRouteTarget::Exact(model) => Some(model.clone()),
                },
            },
            None => Route {
                backend: self.backend,
                model: if self.backend == BackendId::Dsh {
                    None
                } else {
                    self.route.clone()
                },
            },
        };
        let action = Action::Submit {
            text,
            route,
            delivery,
        };
        self.request(Some(action), Some(prompt)).await
    }

    fn confirming_recovery(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.confirming_recovery)
    }

    async fn confirm_recovery(&mut self, proceed: bool) -> anyhow::Result<()> {
        let pending = self.pending.take().context("No pending recovery")?;
        let action = Action::ConfirmRecovery {
            request: pending.id,
            proceed,
        };
        self.request(Some(action), pending.prompt.filter(|_| proceed))
            .await?;
        if let Some(next) = &mut self.pending {
            next.draft_unchanged = pending.draft_unchanged;
        }
        Ok(())
    }

    async fn request(
        &mut self,
        action: Option<Action>,
        prompt: Option<PromptInput>,
    ) -> anyhow::Result<()> {
        self.request_with_shell(action, prompt, None).await
    }

    async fn request_with_shell(
        &mut self,
        action: Option<Action>,
        prompt: Option<PromptInput>,
        shell: Option<PendingShell>,
    ) -> anyhow::Result<()> {
        let blocked = if self.switching {
            Some("Wait for the conversation to reopen; nothing was sent")
        } else if self.writer.is_none() {
            Some("Shared session is disconnected; nothing was sent")
        } else if action.is_some() && !self.control.controller {
            Some("Read-only observer. Press F12 to take control.")
        } else if self.pending.is_some() {
            Some("Wait for e-server to acknowledge the previous request")
        } else if shell.is_some() && self.shell.runner.is_running() {
            Some("A local shell command is still stopping")
        } else {
            None
        };
        if let Some(message) = blocked {
            if let Some(shell) = shell {
                self.finish_shell_admission(shell, Some(message.to_owned()));
            }
            self.error(message);
            return Ok(());
        }
        let id = self.next_id;
        self.next_id = id.checked_add(1).context("shared request ID exhausted")?;
        let generation = self.control.generation;
        let dismissed_task = match &action {
            Some(Action::DismissTask { task }) => Some(task.clone()),
            _ => None,
        };
        let message = match action {
            Some(action) => ClientMessage::Act {
                generation,
                id,
                binding: self.binding,
                action,
            },
            None => ClientMessage::TakeControl { generation, id },
        };
        if prompt.is_some() && self.binding.is_none() {
            self.state.lock().unwrap().starting_backend = true;
        }
        self.pending = Some(Pending {
            id,
            prompt,
            draft_unchanged: true,
            confirming_recovery: false,
            dismissed_task,
            shell,
        });
        self.send_connected(message).await;
        Ok(())
    }

    fn recover_draft(&self, pending: Pending, mut message: String) -> String {
        if let Some(shell) = pending.shell {
            self.finish_shell_admission(shell, Some("Shell was not started".to_owned()));
        }
        if let Some(prompt) = pending.prompt {
            let mut state = self.state.lock().unwrap();
            state.starting_backend = false;
            if let Some(text) = prompt.plain_text() {
                let input = &mut state.interaction.input;
                if input.history.last().is_none_or(|previous| previous != text) {
                    input.push_history(text.to_owned());
                }
                message.push_str(" Submitted text is in local prompt history.");
            }
        }
        message
    }

    fn terminal_ui<'a>(&'a mut self, interaction: &'a mut InteractionModel) -> TerminalUiState<'a> {
        TerminalUiState {
            scroll: &mut interaction.scroll,
            input: &mut interaction.input,
            input_page: &mut interaction.input_page,
            help_visible: &mut interaction.help_visible,
            help_scroll: &mut interaction.help_scroll,
            notice: &mut interaction.notice,
            mouse_selection: &mut interaction.mouse_selection,
            pane_resize: &mut interaction.pane_resize,
            approval: &mut interaction.approval,
            question: &mut interaction.question,
            queue: &mut interaction.queue,
            config: &mut self.config,
            themes: &mut self.themes,
            theme: &mut self.theme,
        }
    }

    async fn effects(&mut self, actions: Vec<UiAction>) -> anyhow::Result<bool> {
        let mut ports = PrivatePorts {
            frontend: frontend(self.backend),
            root: self.state_root.clone(),
            conversation: self.conversation.as_str().to_owned(),
            cwd: self.cwd.clone(),
        };
        let mut actions = VecDeque::from(actions);
        // This runner already schedules a frame for each input and update.
        let mut scheduler = FrameScheduler::new(Instant::now());
        while let Some(action) = actions.pop_front() {
            let action = match action {
                UiAction::StartShell(request) => {
                    self.acquire_local_shell(request).await?;
                    continue;
                }
                UiAction::CancelShell(id) => {
                    self.cancel_local_shell_id(&id);
                    continue;
                }
                action => action,
            };
            if let UiAction::FileOpener(action) = action {
                if let Err(error) = self.file_opener.open(action, &self.config, &self.cwd) {
                    self.error(error);
                }
                continue;
            }
            let execution =
                execute_ui_actions(vec![action], self, &mut scheduler, &mut ports).await;
            for result in execution.completed {
                match result {
                    EffectResult::ConfigReloaded { config, themes } => {
                        let config = config
                            .for_backend(self.backend.name())
                            .with_startup_image_display(self.config.images_enabled());
                        let state = Arc::clone(&self.state);
                        let mut interaction =
                            std::mem::take(&mut state.lock().unwrap().interaction);
                        RuntimeController::apply_reloaded_config(
                            config,
                            themes,
                            &state,
                            &mut self.terminal_ui(&mut interaction),
                        );
                        interaction.input.history_limit = self.config.history_limit.max(1);
                        state.lock().unwrap().interaction = interaction;
                    }
                    other => {
                        RuntimeController::apply_effect_result(other, &self.state, Instant::now());
                    }
                }
            }
            if let Some(message) = execution.fatal {
                bail!("{message}");
            }
            if execution.quit {
                return Ok(true);
            }
            if let Some(action) = RuntimeController::take_clipboard_paste_action(&self.state) {
                actions.push_front(action);
            }
        }
        Ok(false)
    }

    async fn agent_request(&mut self, request: AgentRequest) -> anyhow::Result<()> {
        if let Some(action) = self.children.answer(&request) {
            return self.request(Some(action), None).await;
        }
        let action = match request {
            AgentRequest::History { .. } => {
                if let Some(before) = self.before.filter(|_| self.writer.is_some()) {
                    self.send_connected(ClientMessage::Older { before }).await;
                } else {
                    self.state.lock().unwrap().session.history_loading = false;
                }
                return Ok(());
            }
            AgentRequest::ModelGet => return Ok(()),
            AgentRequest::Command { line, images }
                if images.is_empty() && line.split_whitespace().next() == Some("/rename") =>
            {
                let title = line.trim_start()["/rename".len()..].trim();
                Action::Rename {
                    title: (!title.is_empty()).then(|| title.to_owned()),
                }
            }
            AgentRequest::Command { line, images } => {
                use e_runtime::shared_session::NativeControl;
                if self.backend != BackendId::Pi || !images.is_empty() {
                    self.error("Native resource controls currently require an attached Pi session and text-only arguments");
                    return Ok(());
                }
                let mut words = line.split_whitespace();
                let control = match (words.next(), words.next()) {
                    (Some("/reload"), None) => NativeControl::Reload,
                    (Some("/compact"), Some("set-model")) => {
                        let Some((provider, model)) =
                            words.next().and_then(|route| route.split_once('/'))
                        else {
                            self.error("Usage: /compact set-model <provider/model>");
                            return Ok(());
                        };
                        if words.next().is_some() {
                            self.error("Usage: /compact set-model <provider/model>");
                            return Ok(());
                        }
                        NativeControl::SetCompactionModel {
                            provider: provider.into(),
                            model: model.into(),
                        }
                    }
                    (Some("/compact"), Some("unset-model")) if words.next().is_none() => {
                        NativeControl::ResetCompactionModel
                    }
                    (Some("/compact"), _) => NativeControl::Compact {
                        instructions: line
                            .trim_start()
                            .strip_prefix("/compact")
                            .unwrap_or_default()
                            .trim()
                            .into(),
                    },
                    _ => {
                        self.error("This native command has no session-service route yet");
                        return Ok(());
                    }
                };
                Action::NativeControl { control }
            }
            AgentRequest::Interrupt => Action::Interrupt,
            AgentRequest::DecideApproval { key, decision } => {
                Action::DecideApproval { key, decision }
            }
            AgentRequest::ApprovalAnswer { id, allow } if self.backend == BackendId::Pi => {
                let Some(session_id) = self.state.lock().unwrap().session.session_id.clone() else {
                    return Ok(());
                };
                Action::AnswerConfirmation {
                    session_id,
                    request_id: id,
                    allow,
                }
            }
            AgentRequest::AnswerQuestions {
                request_id,
                answers,
            } => {
                let Some(session_id) = self.pending_question_session(&request_id) else {
                    return Ok(());
                };
                Action::AnswerQuestions {
                    session_id,
                    request_id,
                    answers,
                }
            }
            AgentRequest::CancelQuestions { request_id } => {
                let Some(session_id) = self.pending_question_session(&request_id) else {
                    return Ok(());
                };
                Action::CancelQuestions {
                    session_id,
                    request_id,
                }
            }
            AgentRequest::Mcp(request) => return self.request_mcp(request).await,
            _ => {
                self.error(
                    "This native operation has no session-service route yet; nothing was sent",
                );
                return Ok(());
            }
        };
        self.request(Some(action), None).await
    }

    fn apply_mcp(&mut self, event: McpEvent) {
        let mut app = self.state.lock().unwrap();
        match event {
            McpEvent::ReloadRequired(required) => app.mcp_reload_required = required,
            McpEvent::Saved { message } => {
                if let Some(menu) = &mut app.mcp {
                    menu.notice = message;
                }
            }
            event => {
                if let Some(menu) = &mut app.mcp {
                    if let McpEvent::Snapshot { id, snapshot } = &event {
                        if menu.pending.as_ref() == Some(id) && !snapshot.servers.is_empty() {
                            let mut summary = snapshot
                                .servers
                                .iter()
                                .take(3)
                                .map(|server| {
                                    server
                                        .name
                                        .chars()
                                        .filter(|c| !c.is_control())
                                        .take(24)
                                        .collect::<String>()
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            if snapshot.servers.len() > 3 {
                                summary.push_str(&format!(" +{}", snapshot.servers.len() - 3));
                            }
                            self.mcp_summaries.insert(self.backend, summary);
                        } else if menu.pending.as_ref() == Some(id) {
                            self.mcp_summaries.remove(&self.backend);
                        }
                    }
                    menu.apply(event);
                }
            }
        }
    }

    async fn request_mcp(&mut self, request: McpRequest) -> anyhow::Result<()> {
        let local_id = request.id().to_owned();
        if let Some(menu) = &mut self.state.lock().unwrap().mcp {
            menu.other_summary = self
                .mcp_summaries
                .iter()
                .find(|(backend, _)| **backend != self.backend)
                .map(|(backend, summary)| (*backend, summary.clone()));
        }
        let blocked = if self.switching || self.binding.is_none() || self.writer.is_none() {
            Some("MCP management requires a connected, attached agent")
        } else if !self.control.controller {
            Some("Read-only observer. Press F12 to take control before managing MCP.")
        } else if self.mcp_replies.len() >= 4 {
            Some("Wait for the previous MCP request to be acknowledged")
        } else {
            None
        };
        if let Some(error) = blocked {
            self.apply_mcp(McpEvent::Finished {
                id: local_id,
                error: Some(error.into()),
            });
            return Ok(());
        }
        let id = self.next_id;
        self.next_id = id.checked_add(1).context("shared request ID exhausted")?;
        let message = ClientMessage::Act {
            generation: self.control.generation,
            id,
            binding: self.binding,
            action: Action::Mcp { request },
        };
        if send(
            self.writer.as_mut().expect("connected MCP request"),
            message,
        )
        .await
        .is_ok()
        {
            self.mcp_replies.insert(id, local_id);
        } else {
            self.writer = None;
        }
        Ok(())
    }

    fn pending_question_session(&self, request_id: &str) -> Option<String> {
        match self.question.as_ref()? {
            AgentEvent::Interaction(InteractionEvent::Question {
                request_id: id,
                session_id,
                ..
            }) if id == request_id => Some(session_id.clone()),
            _ => None,
        }
    }

    fn notice(&self, message: impl Into<String>) {
        self.state.lock().unwrap().push_system_message(message);
    }

    fn error(&self, message: impl Into<String>) {
        let message = message.into();
        let mut state = self.state.lock().unwrap();
        state
            .interaction
            .notice
            .show(message.clone(), Instant::now());
        state.push_error_message(message);
    }
}

impl AgentRequestPort for Client {
    async fn send_agent_request(&mut self, request: AgentRequest) -> Result<(), String> {
        self.agent_request(request)
            .await
            .map_err(|error| error.to_string())
    }
}

fn history_tool_state(summary: &str) -> ActivityState {
    let outcome = summary
        .rsplit_once(" · ")
        .map_or(summary, |(_, outcome)| outcome);
    match outcome {
        "Failed" => ActivityState::Failure,
        "Cancelled" => ActivityState::Cancelled,
        _ => ActivityState::Success,
    }
}

fn history_entry(entry: HistoryEntry) -> LocalTranscriptEntry {
    let HistoryEntry { sequence, fact } = entry;
    match fact {
        HistoryFact::User(text) => LocalTranscriptEntry::User { sequence, text },
        HistoryFact::Assistant(text) => LocalTranscriptEntry::Assistant { sequence, text },
        HistoryFact::Tool { tool, summary } => {
            let state = history_tool_state(&summary);
            LocalTranscriptEntry::Tool {
                sequence,
                label: tool,
                summary,
                state,
                snapshot: None,
            }
        }
        HistoryFact::ToolSnapshot {
            tool,
            summary,
            snapshot,
        } => LocalTranscriptEntry::Tool {
            sequence,
            state: history_tool_state(&summary),
            label: tool,
            summary,
            snapshot: Some(snapshot),
        },
        HistoryFact::Notice(text) => LocalTranscriptEntry::CenteredNotice(text),
    }
}
