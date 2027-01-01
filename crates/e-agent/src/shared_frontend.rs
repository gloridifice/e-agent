use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{bail, Context};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use e_agent::storage::{resolve_state_root, ConversationId, Inspection, TaskId};
use e_runtime::{
    agent::{InteractionEvent, ModelSelection, TimelineEvent},
    local_ipc::Endpoint,
    mcp::{McpEvent, McpRequest},
    prompt_queue::{PendingPrompt, PromptDelivery, SharedQueueRow},
    session_client::{
        self, Advertisement, Delivery, HistoryPage, Intent, PendingWrite, RequestKey, ResumePoint,
        SessionClient,
    },
    shared_session::{
        cancellable_submission, Action, AttachTarget, BranchChoice, BranchContinuation,
        BranchPoint, ChildTaskStatus, ContextRecovery, Control, HistoryEntry, HistoryFact,
        RecoveryState, Route, ServerMessage, Submission, SubmissionPhase, SubmissionProgress,
        Update, WorkspaceTrustReview,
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
    ui::{Presentation, RenderOverlays, TerminalSize, WorkspaceTrustView},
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
    let text = "same draft\nsecond line";
    interaction.input.restore_text(text.into());
    let prompt = PromptInput::text(text);
    let pending = Pending {
        request: PendingRequest::Sent(1),
        prompt_edit: false,
        draft: interaction
            .input
            .take_submitted(&prompt, &Config::default()),
        prompt: Some(prompt),
        dismissed_task: None,
        shell: None,
    };
    assert!(interaction.input.buf.is_empty());
    interaction.input.paste(text);
    pending.acknowledge_prompt(&mut interaction);
    assert_eq!(interaction.input.buf, text);
    assert_eq!(interaction.input.history, [text]);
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
        assert!(state.ordinary_input());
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
    assert!(!client.state.lock().unwrap().ordinary_input());
    client
        .inbound(
            ServerMessage::Update {
                sequence: 1,
                update: Update::Binding(None),
            },
            None,
        )
        .unwrap();
    let state = client.state.lock().unwrap();
    assert!(state.ordinary_input());
    assert!(state.is_agent_idle() && !animation_active(&state, Instant::now()));
}

#[cfg(test)]
#[tokio::test]
async fn live_compaction_survives_transcript_replay_until_matching_catch_up() {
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
    let record = |fact| TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: vec![],
        fact,
    };
    let finish = |id: &str| {
        record(TimelineFact::AutoCompactionFinished {
            id: id.into(),
            error: None,
        })
    };
    client
        .apply_preamble(
            HistoryPage {
                before: None,
                entries: Vec::new(),
            },
            vec![AgentEvent::Timeline(TimelineEvent::Append(record(
                TimelineFact::AutoCompactionStarted { id: "live".into() },
            )))],
        )
        .await
        .unwrap();
    {
        let mut state = client.state.lock().unwrap();
        state.apply_snapshot(&[finish("live")], false);
        assert!(state.is_compacting() && !state.ordinary_input());
    }
    for (sequence, id) in [(1, "stale"), (2, "live")] {
        client
            .inbound(
                ServerMessage::Update {
                    sequence,
                    update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(finish(id)))),
                },
                None,
            )
            .unwrap();
        let state = client.state.lock().unwrap();
        assert_eq!(state.is_compacting(), sequence == 1);
        assert_eq!(state.ordinary_input(), sequence == 2);
    }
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
    use e_runtime::shared_session::{ToolFacts, ToolStatus};
    use e_tui::display::{CardRole, DisplayItem, TranscriptFormat};

    let mut state = RuntimeState::default();
    let long_prompt = "**prompt** ".repeat(30);
    let mut prepend = |first, facts: Vec<_>| {
        let page = facts
            .into_iter()
            .enumerate()
            .filter_map(|(offset, fact)| {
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
                summary: "src/lib.rs · Failed".into(),
                facts: ToolFacts {
                    status: ToolStatus::Completed,
                    ..Default::default()
                },
            },
            HistoryFact::Assistant {
                text: "**new answer**".into(),
                completed_unix_ms: None,
                interrupted: false,
            },
            HistoryFact::Notice("pi -> codex".into()),
        ],
    );
    prepend(
        1,
        vec![
            HistoryFact::User(long_prompt.clone()),
            HistoryFact::Tool {
                tool: "Command".into(),
                summary: "cargo check · Completed".into(),
                facts: ToolFacts {
                    status: ToolStatus::Failed,
                    ..Default::default()
                },
            },
            HistoryFact::Tool {
                tool: "native tool".into(),
                summary: "已取消".into(),
                facts: ToolFacts {
                    status: ToolStatus::Cancelled,
                    ..Default::default()
                },
            },
            HistoryFact::Assistant {
                text: "**older answer**".into(),
                completed_unix_ms: None,
                interrupted: false,
            },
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
    let inspection = Inspection::new(state_dir);
    let config = config::load();
    if let Some(id) = required.filter(|&id| !config.agents.contains(id)) {
        bail!("{} is disabled in config.toml [agents]", id.display_name());
    }
    let preferred = crate::startup_model::choose(&inspection, &config, required).await?;
    let backend = preferred
        .as_ref()
        .map(|m| m.backend)
        .or(required)
        .or_else(|| {
            config
                .agents
                .contains(fallback_backend)
                .then_some(fallback_backend)
        })
        .or_else(|| config.agents.iter().find(|id| *id != BackendId::Dsh))
        .or_else(|| config.agents.iter().next())
        .context(
            "No agents enabled. Enable an agent in desktop settings or config.toml [agents]",
        )?;
    let route = if let Some(model) = preferred {
        let effort = if config.has_route_effort(backend, &model.provider, &model.model) {
            inspection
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
    let (mut cwd, mut executable, mut project_approval) = (None, None, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let target = match (backend, arg.as_str()) {
            (BackendId::Pi, "--approve" | "--no-approve") => {
                project_approval = Some(arg == "--approve");
                continue;
            }
            (_, "--cwd") => &mut cwd,
            (
                BackendId::Codex
                | BackendId::Antigravity
                | BackendId::Claude
                | BackendId::Cursor
                | BackendId::Omp
                | BackendId::Dsh,
                "--executable",
            )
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
        BackendId::Claude => "EAGENT_CLAUDE_EXECUTABLE",
        BackendId::Cursor => "EAGENT_CURSOR_EXECUTABLE",
        BackendId::Omp => "EAGENT_OMP_ACP_EXECUTABLE",
        BackendId::Dsh => "EAGENT_DSH_ACP_EXECUTABLE",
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
        BackendId::Cursor => AttachTarget::NewCursor {
            cwd,
            executable,
            route,
        },
        BackendId::Omp => AttachTarget::NewOmp {
            cwd,
            executable,
            route,
        },
        BackendId::Antigravity => AttachTarget::NewAntigravity {
            cwd,
            executable,
            route,
        },
        BackendId::Claude => AttachTarget::NewClaude {
            cwd,
            executable,
            route,
        },
        BackendId::Codex => AttachTarget::NewCodex {
            cwd,
            executable,
            route,
        },
        BackendId::Dsh => AttachTarget::NewDsh { cwd, executable },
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
    fresh: bool,
    state_root: PathBuf,
    subscription: SessionClient,
    facts: session_client::Attachment,
    branch: Option<BranchResult>,
}

struct BranchResult {
    conversation: String,
    editor: Option<String>,
    continuation: BranchContinuation,
}

async fn attach(endpoint: &Endpoint, target: AttachTarget) -> anyhow::Result<Attachment> {
    attach_timed(endpoint, target, &mut PhaseTimers::default()).await
}

async fn attach_timed(
    endpoint: &Endpoint,
    target: AttachTarget,
    phases: &mut PhaseTimers,
) -> anyhow::Result<Attachment> {
    let connection = endpoint
        .connect_or_launch()
        .await
        .context("connect to shared e-server")?;
    phases.mark("IPC connect/launch and handshake");
    let fresh = !matches!(target, AttachTarget::Existing { .. });
    let (subscription, facts) = session_client::attach(
        connection,
        target,
        Advertisement::Prompts(
            e_runtime::prompt::Frontend::Tui,
            e_tui::custom_prompt::publish,
        ),
    )
    .await?;
    Ok(Attachment {
        fresh,
        state_root: endpoint.state_dir().to_owned(),
        subscription,
        facts,
        branch: None,
    })
}

async fn reconnect(endpoint: &Endpoint, resume: ResumePoint) -> anyhow::Result<Attachment> {
    let attempt = || async {
        let (subscription, facts) = resume
            .reconnect(
                endpoint.connect_or_launch().await?,
                Advertisement::Prompts(
                    e_runtime::prompt::Frontend::Tui,
                    e_tui::custom_prompt::publish,
                ),
            )
            .await?;
        Ok(Attachment {
            fresh: false,
            state_root: endpoint.state_dir().to_owned(),
            subscription,
            facts,
            branch: None,
        })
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
        AttachTarget::NewCursor { executable, .. } => {
            executable.clone().map(|path| (BackendId::Cursor, path))
        }
        AttachTarget::NewAntigravity { executable, .. } => executable
            .clone()
            .map(|path| (BackendId::Antigravity, path)),
        AttachTarget::NewClaude { executable, .. } => {
            executable.clone().map(|path| (BackendId::Claude, path))
        }
        _ => None,
    };
    let attached = attach_timed(&endpoint, target, &mut phases).await?;
    phases.mark("IPC attach and initial snapshot");
    if timing_enabled() {
        let elapsed = attached.facts.worktree_discovery_us.map_or_else(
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
    let client = new_client(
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
    let session = workspace::run(
        client,
        &endpoint,
        &mut phases,
        executable,
        &mut drafts,
        &mut private_inputs,
        reporter.as_ref(),
    );
    #[cfg(target_os = "linux")]
    let session = crate::effects::CLIPBOARD_OWNER.scope(Default::default(), session);
    let result = session.await;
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
) -> anyhow::Result<Client> {
    let Attachment {
        fresh,
        state_root,
        subscription,
        facts,
        ..
    } = attached;
    let session_client::Attachment {
        conversation,
        stream,
        backend,
        route,
        cwd,
        title,
        seed_draft,
        control,
        binding,
        page,
        events,
        children,
        child_tasks,
        callbacks_paused,
        worktree_count,
        submissions,
        ..
    } = facts;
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
    if fresh && binding.is_none() && matches!(backend, BackendId::Pi | BackendId::Codex) {
        client.startup_effort = client
            .route
            .as_ref()
            .filter(|model| model.reasoning_effort.is_none())
            .and_then(|model| {
                client
                    .config
                    .saved_route_effort(backend, &model.provider, &model.model)
                    .map(str::to_owned)
            });
    }
    client.show_permissions(facts.permissions);
    client.binding = binding;
    client.attached = true;
    client.control = control;
    client.subscription = Some(subscription);
    {
        let mut state = client.state.lock().unwrap();
        state.attach_projection(&conversation, &stream, binding);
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
        state.session.worktree_count = worktree_count;
        client.children.replace(children, &mut state);
        project_child_tasks(&mut state, child_tasks);
        if callbacks_paused {
            state.push_system_message(CALLBACKS_PAUSED);
        }
    }
    let language = client.config.language;
    client.notice(e_tui::i18n::tr_args(
        language,
        "controller.shared_attached",
        &[
            ("agent", backend.name().into()),
            ("conversation", conversation.to_string()),
            ("role", role(language, control)),
        ],
    ));
    Ok(client)
}

const CALLBACKS_PAUSED: &str =
    "Background wake-ups paused. Send a message or use /tasks resume to continue.";

fn project_child_tasks(state: &mut RuntimeState, tasks: impl IntoIterator<Item = ChildTaskStatus>) {
    let now = Instant::now();
    for task in tasks {
        if task.watch_target.is_some() {
            state.session.start_session_watch(&task, now);
            continue;
        }
        let returning = task.returning();
        let mut label = task.label;
        if let Some(branch) = task.worktree_branch {
            label.push_str(" ⑂ ");
            label.push_str(&branch);
        }
        state.session.start_app_task(task.task.clone(), label);
        if returning {
            state.session.queue_task_return(&task.task, now);
        } else {
            state.set_app_task_retrying(&task.task, task.retrying, now);
        }
    }
}

fn frontend(backend: BackendId) -> FrontendKind {
    backend.into()
}

fn route_intent(backend: BackendId, model: Option<ModelSelection>) -> ModelRouteIntent {
    ModelRouteIntent {
        backend,
        target: model.map_or(ModelRouteTarget::BackendDefault, ModelRouteTarget::Exact),
    }
}

fn role(language: e_tui::Language, control: Control) -> String {
    e_tui::i18n::tr(
        language,
        if control.controller {
            "controller.role_controller"
        } else {
            "controller.role_observer"
        },
    )
}

fn queue_projection(entries: &[Submission]) -> Vec<PendingPrompt> {
    entries
        .iter()
        .filter(|entry| entry.display.is_none())
        .map(|entry| {
            let visible = e_runtime::reply_citations::visible_text(&entry.text);
            let mut row =
                PendingPrompt::new(PromptInput::text(visible.into_owned()), entry.delivery);
            row.shared = Some(SharedQueueRow {
                transition: entry.agent_transition.then_some(entry.route.backend),
            });
            row
        })
        .collect()
}

enum PendingRequest {
    WaitingForModels {
        delivery: PromptDelivery,
        deadline: Instant,
    },
    Sent(u64),
}

struct Pending {
    request: PendingRequest,
    prompt_edit: bool,
    prompt: Option<PromptInput>,
    draft: Option<Box<InputState>>,
    dismissed_task: Option<String>,
    shell: Option<PendingShell>,
}

impl Pending {
    fn acknowledge_prompt(&self, interaction: &mut InteractionModel) {
        let Some(prompt) = &self.prompt else {
            return;
        };
        if self.draft.is_some() && interaction.input.buf.is_empty() {
            interaction.scroll = Default::default();
        }
        if let Some(text) = prompt.plain_text() {
            interaction.input.push_history(text.to_owned());
        }
    }
}

enum AfterCommit {
    Actions(Vec<UiAction>),
    Shell(RequestKey, PendingShell, Option<String>),
}

struct Client {
    diagnostics: e_runtime::session_diagnostics::Owner,
    conversation: ConversationId,
    state_root: PathBuf,
    backend: BackendId,
    route: Option<ModelSelection>,
    selection: Option<ModelRouteIntent>,
    startup_effort: Option<String>,
    cwd: PathBuf,
    switching: bool,
    state: Arc<Mutex<RuntimeState>>,
    config: Config,
    themes: Vec<ThemeFile>,
    theme: Theme,
    file_opener: FileOpener,
    shell: LocalShell,
    attached: bool,
    control: Control,
    binding: Option<Binding>,
    disconnected: Option<ResumePoint>,
    workspace_trust: Option<(WorkspaceTrustReview, WorkspaceTrustView)>,
    pending: Option<Pending>,
    branch_reply: Option<tokio::sync::oneshot::Sender<anyhow::Result<BranchResult>>>,
    choosing_branch: bool,
    branch_choices: Option<anyhow::Result<Vec<BranchChoice>>>,
    mcp_replies: HashMap<u64, String>,
    mcp_summaries: HashMap<BackendId, String>,
    question: Option<AgentEvent>,
    children: ChildDecisions,
    recovery: RecoveryState,
    queued: Vec<Submission>,
    subscription: Option<SessionClient>,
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
        state.catalogs.compaction = Some(backend.compaction());
        state.pending_backend = Some(backend);
        state.set_pending_model_route(Some(route_intent(backend, route.clone())));
        state.tui.config = config.clone();
        state.tui.interaction = InteractionModel::new(&config);
        state.interaction.input.history_limit = config.history_limit.max(1);
        state.session.session_cwd = Some(cwd.to_string_lossy().into_owned());
        let shell = LocalShell::default();
        state.shell.name = shell.runner.name();
        Self {
            diagnostics: e_runtime::session_diagnostics::Owner::new(
                e_runtime::session_diagnostics::Scope::View,
            ),
            conversation,
            state_root,
            backend,
            route,
            selection: None,
            startup_effort: None,
            cwd,
            switching: false,
            state: Arc::new(Mutex::new(state)),
            config,
            themes,
            theme,
            file_opener: FileOpener::default(),
            shell,
            attached: false,
            control: Control {
                controller: false,
                generation: 0,
            },
            binding: None,
            disconnected: None,
            workspace_trust: None,
            pending: None,
            branch_reply: None,
            choosing_branch: false,
            branch_choices: None,
            mcp_replies: HashMap::new(),
            mcp_summaries: HashMap::new(),
            question: None,
            children: ChildDecisions::default(),
            recovery: RecoveryState::Ready,
            queued: Vec::new(),
            subscription: None,
        }
    }

    fn checkpoint_draft(&self, drafts: Option<&mut Drafts>) -> anyhow::Result<()> {
        if let Some(drafts) = drafts.filter(|_| self.attached) {
            let state = self.state.lock().unwrap();
            let input = &state.interaction.input;
            let composer = self
                .pending
                .as_ref()
                .and_then(|pending| pending.draft.as_deref())
                .filter(|_| input.buf.is_empty())
                .unwrap_or(input)
                .saved_composer(self.conversation.as_str());
            drop(state);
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

    fn disconnect(&mut self) {
        self.startup_effort = None;
        self.workspace_trust = None;
        if let Some(subscription) = self.subscription.take() {
            let mut resume = subscription.resume_point();
            if self.state.lock().unwrap().interaction.approval.is_some() {
                resume.require_snapshot();
            }
            self.disconnected = Some(resume);
        }
    }

    async fn apply_preamble(
        &mut self,
        page: HistoryPage,
        events: Vec<AgentEvent>,
    ) -> anyhow::Result<()> {
        self.recovery = RecoveryState::Ready;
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

    async fn install_new_side(&mut self, attachment: Attachment) -> anyhow::Result<()> {
        let attached = attachment.facts;
        self.conversation = ConversationId::parse(&attached.conversation)?;
        self.cwd = attached.cwd;
        self.binding = attached.binding;
        self.install_route(Route {
            backend: attached.backend,
            model: attached.route,
        });
        {
            let mut state = self.state.lock().unwrap();
            state.attach_projection(&attached.conversation, &attached.stream, attached.binding);
            state.session.session_cwd = Some(self.cwd.to_string_lossy().into_owned());
        }
        let page = attached
            .page
            .context("Side attachment omitted its initial history")?;
        self.apply_preamble(page, attached.events).await?;
        self.state.lock().unwrap().session.session_title = Some(attached.title);
        self.control = attached.control;
        self.attached = true;
        self.subscription = Some(attachment.subscription);
        self.install_submissions(attached.submissions);
        {
            let mut state = self.state.lock().unwrap();
            self.children.replace(attached.children, &mut state);
            state.session.worktree_count = attached.worktree_count;
            project_child_tasks(&mut state, attached.child_tasks);
            if attached.callbacks_paused {
                state.push_system_message(CALLBACKS_PAUSED);
            }
        }
        if let Some(branch) = attachment.branch {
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
            });
        } else {
            self.notice(format!(
                "Shared Pi side session {}",
                self.conversation.as_str()
            ));
        }
        Ok(())
    }

    async fn install_reconnect(&mut self, attached: Attachment) -> anyhow::Result<()> {
        let session_client::Attachment {
            stream,
            backend,
            route,
            cwd,
            title,
            control,
            binding,
            page,
            events,
            children,
            child_tasks,
            callbacks_paused,
            worktree_count,
            submissions,
            ..
        } = attached.facts;
        self.show_permissions(attached.facts.permissions);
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
                let preview_fullscreen = state.preview.fullscreen;
                let history_view = state.history_page.take();
                state.reset_for_replacement();
                state.attach_projection(self.conversation.as_str(), &stream, binding);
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
            if callbacks_paused {
                state.push_system_message(CALLBACKS_PAUSED);
            }
        }
        self.state.lock().unwrap().session.worktree_count = worktree_count;
        self.control = control;
        self.subscription = Some(attached.subscription);
        Ok(())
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
            let idle = state.ordinary_input();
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
            if self.waiting_for_models() {
                self.state.lock().unwrap().interaction = interaction;
                self.cancel_unsent("Cancelled before model discovery finished; nothing was sent");
                return Ok(false);
            }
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
                    || (self.backend == BackendId::Claude
                        && matches!(self.queued.as_slice(), [head] if head.phase == SubmissionPhase::Dispatched))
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
        let old_policy = self.config.permissions;
        let was_settings = matches!(
            interaction.input_page.as_ref().map(|p| &p.page),
            Some(e_tui::input_page::InputPage::Settings(_))
        );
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
        let (prompt, record, btw, task, model, worktree) = {
            let mut state = self.state.lock().unwrap();
            state.pending_backend = self.binding.is_none().then_some(self.backend);
            state.interaction = interaction;
            (
                state.first_send.take(),
                state.first_record.take(),
                state.btw_question.take(),
                state.app_task_action.take(),
                state.take_model_route_intent(),
                state.worktree_command.take(),
            )
        };
        if old_policy != self.config.permissions {
            let policy = self.config.permissions;
            actions.retain(|a| !matches!(a, UiAction::PersistConfig(_)));
            self.show_permissions(old_policy);
            let action = if policy.session != old_policy.session {
                Action::SetSessionPermission {
                    level: policy.session,
                }
            } else {
                Action::SetPermissionLevel {
                    level: policy.global,
                }
            };
            self.request(Some(action), None).await?;
        } else if !was_settings
            && matches!(
                self.state
                    .lock()
                    .unwrap()
                    .interaction
                    .input_page
                    .as_ref()
                    .map(|p| &p.page),
                Some(e_tui::input_page::InputPage::Settings(_))
            )
        {
            match e_runtime::session_client::permission_level(&Endpoint::new(&self.state_root)?)
                .await
            {
                Ok(global) => self.show_permissions(e_runtime::Permissions {
                    global,
                    ..self.config.permissions
                }),
                Err(error) => self.error(error.to_string()),
            }
        }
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
                if self.control.controller
                    && self.pending.is_none()
                    && self.subscription.is_some()
                    && !self.switching
                    && !self.waiting_for_models()
                    && self.state.lock().unwrap().session.worktree_count > 0
                {
                    self.request(Some(Action::SwitchWorkspace { selector }), None)
                        .await?;
                }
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
            self.state
                .lock()
                .unwrap()
                .set_pending_model_route(Some(selection.clone()));
            if !self.waiting_for_models() {
                self.startup_effort = None;
            }
            self.selection = Some(selection);
        }
        let submitting =
            (record.is_some() || prompt.is_some() || btw.is_some()) && self.pending.is_none();
        if submitting {
            self.try_checkpoint_draft(drafts);
        }
        if let Some((question, original)) = btw {
            self.request(Some(Action::Btw { question }), Some(original))
                .await?;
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
        if let Some(pending) = self.pending.as_mut().filter(|_| submitting) {
            if let Some(prompt) = &pending.prompt {
                let mut state = self.state.lock().unwrap();
                pending.draft = state.interaction.input.take_submitted(prompt, &self.config);
            }
        }
        self.effects(actions).await
    }

    async fn task_command(&mut self, task: AppTaskAction, state_dir: &Path) -> anyhow::Result<()> {
        let inspection = Inspection::new(Some(state_dir.to_owned()));
        let result = match task {
            AppTaskAction::List => inspection
                .task_list(self.conversation.clone())
                .await
                .map(|tasks| task_view::list(&tasks))
                .map_err(Into::into),
            AppTaskAction::Show(task) => {
                async {
                    let details = inspection
                        .task_details(self.conversation.clone(), TaskId::parse(&task)?)
                        .await?
                        .context("Application task not found in this conversation")?;
                    task_view::show(state_dir, details).await
                }
                .await
            }
            AppTaskAction::Resume => {
                return self.request(Some(Action::ResumeCallbacks), None).await;
            }
            AppTaskAction::Discard(task) => {
                return self
                    .request(Some(Action::DiscardCallback { task }), None)
                    .await;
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
            AppTaskAction::Delegate { .. } => Err(anyhow::anyhow!(
                "Manual delegation requires a shared Pi or Codex binding"
            )),
            AppTaskAction::Cancel(task) => {
                return self.request(Some(Action::CancelChild { task }), None).await;
            }
        };
        match result {
            Ok(message) => self.notice(message),
            Err(error) => self.error(error.to_string()),
        }
        Ok(())
    }

    fn inbound(
        &mut self,
        message: ServerMessage,
        owner: Option<RequestKey>,
    ) -> anyhow::Result<Option<AfterCommit>> {
        match message {
            ServerMessage::Attached { .. }
            | ServerMessage::WithdrawalRequired { .. }
            | ServerMessage::SnapshotEvent { .. }
            | ServerMessage::SnapshotChildDecisions { .. }
            | ServerMessage::SnapshotChildTasks { .. }
            | ServerMessage::SnapshotSubmissions { .. } => {
                bail!("Unexpected shared session attachment state")
            }
            ServerMessage::Error { message } => bail!("e-server: {message}"),
            ServerMessage::History { before, entries } => self.history(before, entries)?,
            ServerMessage::HistoryUnavailable { .. } => {
                self.state.lock().unwrap().session.history_loading = false;
                self.notice(e_tui::i18n::tr(
                    self.config.language,
                    "transcript.history_unavailable",
                ));
            }
            ServerMessage::Mcp { event, .. } => self.apply_mcp(event),
            ServerMessage::BranchChoices { choices, .. } => {
                self.pending = None;
                self.choosing_branch = false;
                self.branch_choices = Some(Ok(choices));
            }
            ServerMessage::Branched {
                conversation,
                editor,
                continuation,
                ..
            } => {
                self.pending = None;
                if let Some(reply) = self.branch_reply.take() {
                    let _ = reply.send(Ok(BranchResult {
                        conversation,
                        editor,
                        continuation,
                    }));
                }
            }
            ServerMessage::WorkspaceTrustRequired { review } => {
                self.workspace_trust = Some((review, WorkspaceTrustView::default()));
            }
            ServerMessage::WorkspaceTrustWithdrawn { key } => {
                if self
                    .workspace_trust
                    .as_ref()
                    .is_some_and(|(review, _)| review.key == key)
                {
                    self.workspace_trust = None;
                }
            }
            ServerMessage::Reply { id, error } => {
                if let Some(local_id) = self.mcp_replies.remove(&id) {
                    if let Some(error) = error {
                        self.apply_mcp(McpEvent::Finished {
                            id: local_id,
                            error: Some(error),
                        });
                    }
                    return Ok(None);
                }
                anyhow::ensure!(
                    matches!(self.pending.as_ref().map(|p| &p.request), Some(PendingRequest::Sent(sent)) if *sent == id),
                    "unmatched frontend reply"
                );
                let mut pending = self.pending.take().context("missing frontend request")?;
                if pending.prompt_edit && error.is_none() {
                    self.notice(e_tui::i18n::tr(
                        self.config.language,
                        "command.custom_prompt.saved",
                    ));
                }
                if std::mem::take(&mut self.choosing_branch) {
                    self.branch_choices = Some(Err(anyhow::anyhow!(
                        error.unwrap_or_else(|| "Missing branch choices".into())
                    )));
                } else if let Some(reply) = self.branch_reply.take() {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        error.unwrap_or_else(|| "Missing side branch result".into())
                    )));
                } else if let Some(shell) = pending.shell.take() {
                    return Ok(Some(AfterCommit::Shell(
                        owner.context("missing shell owner")?,
                        shell,
                        error,
                    )));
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
            ServerMessage::Update { update, .. } => match update {
                Update::Control(control) => {
                    if self.control.controller != control.controller {
                        let language = self.config.language;
                        let message = e_tui::i18n::tr_args(
                            language,
                            "controller.shared_control",
                            &[("role", role(language, control))],
                        );
                        self.state
                            .lock()
                            .unwrap()
                            .interaction
                            .notice
                            .show(message.clone(), Instant::now());
                        self.notice(message);
                    }
                    if self.control.generation != control.generation {
                        self.workspace_trust = None;
                        self.cancel_unsent("Control changed; nothing was sent");
                        self.mcp_summaries.clear();
                        self.state.lock().unwrap().mcp = None;
                    }
                    self.control = control;
                }
                Update::BotDispatch { .. } => (),
                Update::Btw { sequence, exchange } => self
                    .state
                    .lock()
                    .unwrap()
                    .update_btw_exchange(sequence, &exchange),
                Update::WorktreeCount(count) => {
                    self.state.lock().unwrap().session.worktree_count = count;
                }
                Update::Title(title) => {
                    let actions = self.project(AgentEvent::Session(
                        e_runtime::agent::SessionEvent::Title(title),
                    ));
                    return Ok(Some(AfterCommit::Actions(actions)));
                }
                Update::Permissions(permissions) => self.show_permissions(permissions),
                Update::Workspace(cwd) => {
                    self.startup_effort = None;
                    self.cancel_unsent("Workspace changed; nothing was sent");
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
                    state
                        .push_system_message(format!("Workspace: {} → {next}", previous.display()));
                }
                Update::Route(route) => {
                    self.startup_effort = None;
                    if self.waiting_for_models() {
                        self.cancel_unsent("Route changed; nothing was sent");
                    }
                    self.install_route(route);
                }
                Update::Binding(binding) => {
                    if self.binding != binding {
                        self.startup_effort = None;
                        self.cancel_unsent("Binding changed; nothing was sent");
                    }
                    let mut state = self.state.lock().unwrap();
                    if self.binding != binding {
                        self.workspace_trust = None;
                        self.mcp_summaries.clear();
                        state.mcp = None;
                        state.mcp_reload_required = false;
                        if binding.is_none() {
                            state.catalogs = Default::default();
                        }
                        state.rebind_projection(binding);
                        self.question = None;
                        self.children.retire_parent(&mut state);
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
                }
                Update::Agent(event) => {
                    let actions = self.project(event);
                    return Ok(Some(AfterCommit::Actions(actions)));
                }
                Update::ChildDecisions(decisions) => {
                    self.children
                        .replace(decisions, &mut self.state.lock().unwrap());
                }
                Update::SessionCreated(id) => self.notice(format!("New session: {id}")),
                Update::CallbacksPaused(true) => self.notice(CALLBACKS_PAUSED),
                Update::CallbacksPaused(false) => self.notice("Background wake-ups resumed."),
                Update::ChildTask(task) => {
                    project_child_tasks(&mut self.state.lock().unwrap(), [task]);
                }
                Update::ChildSettled {
                    task,
                    succeeded,
                    finished_unix_ms,
                    ..
                } => {
                    let mut state = self.state.lock().unwrap();
                    if finished_unix_ms.is_some() {
                        state.session.queue_task_return(&task, Instant::now());
                    } else {
                        state
                            .session
                            .settle_app_task(&task, succeeded, Instant::now());
                    }
                }
                Update::CallbackEntered(rows) => {
                    let mut state = self.state.lock().unwrap();
                    state.push_callback_batch(&rows);
                    for row in rows {
                        state.session.remove_app_task(&row.task);
                    }
                }
                Update::CallbackSilence { remove, add } => {
                    self.state.lock().unwrap().callback_silence(remove, add)
                }
                Update::CallbackDiscarded(tasks) => {
                    let mut state = self.state.lock().unwrap();
                    for id in tasks {
                        state.session.remove_app_task(&id);
                    }
                }
                Update::Submissions(entries) => self.install_submissions(entries),
                Update::SubmissionEcho { submission, record } => {
                    self.state.lock().unwrap().routed_echo(submission, record);
                }
                Update::ContextRecovery(recovery) => {
                    use e_tui::i18n::{tr, tr_args};
                    let language = self.config.language;
                    self.notice(match recovery {
                        ContextRecovery::Summary => tr(language, "context.recovery.summary"),
                        ContextRecovery::Partial { turns: Some(turns) } => tr_args(
                            language,
                            "context.recovery.recent",
                            &[("count", turns.to_string())],
                        ),
                        ContextRecovery::Partial { turns: None } => {
                            tr(language, "context.recovery.partial")
                        }
                    });
                }
                Update::Notice(message)
                    if message == e_runtime::shared_session::LOCAL_COMPACT_NOTICE =>
                {
                    self.notice(e_tui::i18n::tr(
                        self.config.language,
                        "command.compact.local_saved",
                    ))
                }
                Update::Notice(message) => self.notice(message),
                Update::Failure(message) => {
                    self.state.lock().unwrap().starting_backend = false;
                    let message = match message.as_str() {
                        RecoveryState::DISCONNECTED => {
                            e_tui::i18n::tr(self.config.language, "recovery.disconnected")
                        }
                        e_runtime::agent::dsh_notice::DISCONNECTED => {
                            e_tui::i18n::tr(self.config.language, "recovery.dsh_disconnected")
                        }
                        _ => message,
                    };
                    self.error(message);
                }
            },
        }
        Ok(None)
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
                Some(if notice.text == e_runtime::prompt::REFRESH_NOTICE {
                    e_tui::i18n::tr(language, "transcript.prompt_refresh")
                } else {
                    notice.text.clone()
                })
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
        state.starting_backend = self.binding.is_none()
            && entries.iter().any(|entry| {
                entry.display.as_ref().is_some_and(|display| {
                    display.progress == SubmissionProgress::Starting && display.failure.is_none()
                })
            });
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
        state.catalogs.compaction = Some(self.backend.compaction());
        state.pending_backend = self.binding.is_none().then_some(self.backend);
        self.route = route.model;
        state.set_pending_model_route(self.selection.clone().or_else(|| {
            self.binding
                .is_none()
                .then(|| route_intent(route.backend, self.route.clone()))
        }));
    }

    fn project(&mut self, mut event: AgentEvent) -> Vec<UiAction> {
        if let AgentEvent::Timeline(TimelineEvent::Append(record)) = &mut event {
            if let e_runtime::agent::TimelineFact::UserMessage { text, .. } = &mut record.fact {
                if let std::borrow::Cow::Owned(display) =
                    e_runtime::reply_citations::visible_text(text)
                {
                    *text = display;
                }
            }
        }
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
            AgentEvent::Catalog(e_runtime::agent::CatalogEvent::Models { providers, .. })
                if matches!(self.backend, BackendId::Claude | BackendId::Cursor)
                    && !providers.is_empty() =>
            {
                self.state.lock().unwrap().publish_model_discovery(
                    self.backend,
                    e_tui::model_picker::ModelDiscovery::Cached {
                        providers: providers.clone(),
                        refresh_error: None,
                    },
                );
            }
            AgentEvent::Session(e_runtime::agent::SessionEvent::Attached(attached)) => {
                let mut state = self.state.lock().unwrap();
                if state
                    .session
                    .session_id
                    .as_ref()
                    .is_some_and(|id| id != &attached.id)
                {
                    self.question = None;
                    self.children.retire_parent(&mut state);
                }
            }
            AgentEvent::Session(e_runtime::agent::SessionEvent::ExtensionStatus { key, text })
                if key == RecoveryState::KEY =>
            {
                let recovery = RecoveryState::from_status(text.as_deref());
                if recovery != self.recovery && recovery != RecoveryState::Ready {
                    self.cancel_unsent("Recovery requires a new send; nothing was sent");
                }
                self.recovery = recovery;
            }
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
        let span = self
            .diagnostics
            .span(e_runtime::session_diagnostics::Phase::Projection);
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
        span.finish(true);
        actions
    }

    fn history(&mut self, before: Option<u64>, entries: Vec<HistoryEntry>) -> anyhow::Result<()> {
        let span = self
            .diagnostics
            .span(e_runtime::session_diagnostics::Phase::Projection);
        let entries = entries
            .into_iter()
            .filter_map(history_entry)
            .collect::<Vec<_>>();
        {
            let mut state = self.state.lock().unwrap();
            state.prepend_local_transcript(&entries);
            state.session.history_exhausted = before.is_none();
            state.session.history_loading = false;
        }
        e_runtime::session_diagnostics::count(
            e_runtime::session_diagnostics::Work::MaterializedItem,
            entries.len(),
        );
        span.finish(true);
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
                model: self.route.clone(),
            },
        };
        let action = Action::Submit {
            text,
            route,
            delivery,
        };
        self.request(Some(action), Some(prompt)).await
    }

    fn cancel_unsent(&mut self, message: &str) {
        if self.waiting_for_models() {
            let pending = self.pending.take().expect("pending prompt");
            self.notice(self.recover_draft(pending, message.into()));
        }
    }

    async fn continue_prompt(&mut self, intent: Intent, pending: Pending) -> anyhow::Result<()> {
        self.send_intent(intent, pending.prompt.clone(), None)
            .await?;
        if let Some(next) = &mut self.pending {
            next.draft = pending.draft;
        } else {
            self.notice(self.recover_draft(pending, "Submission cancelled.".into()));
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
        self.send_intent(
            action.map_or(Intent::TakeControl, Intent::Act),
            prompt,
            shell,
        )
        .await
    }

    async fn send_intent(
        &mut self,
        intent: Intent,
        prompt: Option<PromptInput>,
        shell: Option<PendingShell>,
    ) -> anyhow::Result<()> {
        let blocked = if self.switching {
            Some("Wait for the conversation to reopen; nothing was sent")
        } else if self.subscription.is_none() {
            Some("Shared session is disconnected; nothing was sent")
        } else if !matches!(intent, Intent::TakeControl) && !self.control.controller {
            Some("Read-only observer. Press F12 to take control.")
        } else if self.waiting_for_models() {
            Some("Wait for startup model discovery or cancel the pending send")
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
        let prompt_edit = matches!(intent, Intent::Act(Action::SavePrompts { .. }));
        let dismissed_task = match &intent {
            Intent::Act(Action::DismissTask { task }) => Some(task.clone()),
            _ => None,
        };
        let request = match intent {
            Intent::Act(Action::Submit { delivery, .. })
                if self.startup_effort.is_some() && self.selection.is_none() =>
            {
                self.notice("Checking startup model effort before sending…");
                PendingRequest::WaitingForModels {
                    delivery,
                    deadline: Instant::now()
                        + e_runtime::agent::MODEL_DISCOVERY_TIMEOUT
                        + Duration::from_secs(10),
                }
            }
            intent => {
                let subscription = self.subscription.as_mut().expect("connected request");
                let write = match PendingWrite::track(subscription.request(intent).await) {
                    Ok(write) => write,
                    Err(error) => {
                        if let Some(shell) = shell {
                            self.finish_shell_admission(shell, Some(error.to_string()));
                        }
                        self.error(format!("Request not sent: {error}"));
                        return Ok(());
                    }
                };
                if prompt.is_some() && self.binding.is_none() {
                    self.state.lock().unwrap().starting_backend = true;
                }
                if write.failure.is_some() {
                    self.disconnect();
                }
                PendingRequest::Sent(write.key.id())
            }
        };
        self.pending = Some(Pending {
            request,
            prompt_edit,
            prompt,
            draft: None,
            dismissed_task,
            shell,
        });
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
                if let Some(mut original) = pending
                    .draft
                    .filter(|_| input.buf.is_empty() && input.search.is_none())
                {
                    original.history = std::mem::take(&mut input.history);
                    private_effects::refresh_input_config(&mut original, &self.config);
                    *input = *original;
                    return message;
                }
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
            root: self.state_root.clone(),
            conversation: self.conversation.as_str().to_owned(),
            cwd: self.cwd.clone(),
        };
        let mut actions = VecDeque::from(actions);
        // This runner already schedules a frame for each input and update.
        let mut scheduler = FrameScheduler::new(Instant::now());
        while let Some(action) = actions.pop_front() {
            let action = match action {
                UiAction::SavePrompt(prompt) => {
                    let result = session_client::prompt_settings(
                        &Endpoint::new(&self.state_root)?,
                        e_runtime::prompt::Frontend::Tui,
                    )
                    .await
                    .and_then(|before| prompt.edit(before).map_err(std::io::Error::other));
                    match result {
                        Ok(edit) => {
                            self.request(
                                Some(Action::SavePrompts {
                                    edit: Box::new(edit),
                                }),
                                None,
                            )
                            .await?
                        }
                        Err(e) => self.error(e.to_string()),
                    }
                    continue;
                }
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
                        let mut config = config
                            .for_backend(self.backend.name())
                            .with_startup_image_display(self.config.images_enabled());
                        config.permissions = self.config.permissions;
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

    fn show_permissions(&mut self, permissions: e_runtime::Permissions) {
        self.config.permissions = permissions;
        self.state.lock().unwrap().tui.config.permissions = permissions;
    }

    async fn agent_request(&mut self, request: AgentRequest) -> anyhow::Result<()> {
        if let Some(action) = self.children.answer(&request) {
            return self.request(Some(action), None).await;
        }
        let action = match request {
            AgentRequest::History { .. } => {
                if let Some(subscription) = self.subscription.as_mut().filter(|s| s.can_page()) {
                    if subscription.older().await.is_err() {
                        self.disconnect();
                    }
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
                if !images.is_empty()
                    || (self.backend.compaction() != e_runtime::CompactionKind::NativeWithOptions
                        && line.trim() != "/compact")
                {
                    self.error(
                        "This native resource control is not available on the attached backend",
                    );
                    return Ok(());
                }
                let mut words = line.split_whitespace();
                let control = match (words.next(), words.next()) {
                    (Some("/reload"), None) => NativeControl::Reload,
                    (Some("/compact"), Some("set-model")) if self.backend == BackendId::Pi => {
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
        let blocked = if self.switching || self.binding.is_none() || self.subscription.is_none() {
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
        let result = self
            .subscription
            .as_mut()
            .expect("connected MCP request")
            .request(Intent::Act(Action::Mcp { request }))
            .await;
        match PendingWrite::track(result) {
            Ok(write) if write.failure.is_some() => self.disconnect(),
            Ok(write) => {
                self.mcp_replies.insert(write.key.id(), local_id);
            }
            Err(error) => self.apply_mcp(McpEvent::Finished {
                id: local_id,
                error: Some(error.to_string()),
            }),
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
            .show_error(message.clone(), Instant::now());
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

fn history_tool_state(status: e_runtime::shared_session::ToolStatus) -> ActivityState {
    use e_runtime::shared_session::ToolStatus;
    match status {
        ToolStatus::Started => ActivityState::RecordedStart,
        ToolStatus::Completed => ActivityState::Success,
        ToolStatus::Failed => ActivityState::Failure,
        ToolStatus::Cancelled => ActivityState::Cancelled,
        ToolStatus::Unknown => ActivityState::Unknown,
    }
}

fn history_entry(entry: HistoryEntry) -> Option<LocalTranscriptEntry> {
    let HistoryEntry { sequence, fact } = entry;
    Some(match fact {
        HistoryFact::BotDispatch(_)
        | HistoryFact::Assistant {
            interrupted: true, ..
        } => return None,
        HistoryFact::Btw(exchange) => LocalTranscriptEntry::Btw { sequence, exchange },
        HistoryFact::CallbackBatch(rows) => LocalTranscriptEntry::CallbackBatch(rows),
        HistoryFact::CallbackSilent => LocalTranscriptEntry::CallbackSilent(sequence),
        HistoryFact::User(text) => LocalTranscriptEntry::User {
            sequence,
            text: e_runtime::reply_citations::visible_text(&text).into_owned(),
        },
        HistoryFact::Assistant { text, .. } => LocalTranscriptEntry::Assistant { sequence, text },
        HistoryFact::Tool {
            tool,
            summary,
            facts,
        } => LocalTranscriptEntry::Tool {
            sequence,
            label: facts.display_label(&tool).to_owned(),
            summary,
            state: history_tool_state(facts.status),
            snapshot: None,
        },
        HistoryFact::ToolSnapshot {
            tool,
            summary,
            snapshot,
            facts,
        } => LocalTranscriptEntry::Tool {
            sequence,
            state: history_tool_state(facts.status),
            label: facts.display_label(&tool).to_owned(),
            summary,
            snapshot: Some(snapshot),
        },
        HistoryFact::Notice(text) => LocalTranscriptEntry::CenteredNotice { sequence, text },
    })
}
