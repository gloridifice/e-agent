use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use crate::{
    backends::pi::{process::PiLaunchOptions, session_worker::PiFactory},
    storage::{
        Conversation, RecordContent, RunOutcome, TaskChildState as State, TaskId, TaskTranscript,
        MAX_SUMMARY_BYTES,
    },
};
use anyhow::Context;
use e_runtime::{
    agent::{
        ActivityState, AgentStatus, CatalogEvent, InteractionEvent, ModelSelection, SessionEvent,
        TimelineEvent, TimelineFact,
    },
    delegation_guidance::format_child_task_prompt,
    AgentEvent, AgentRequest, BackendId, Binding, CommandEnvelope, ExecutionBoundary, OperationId,
    PromptInput, RuntimeCommand, RuntimeErrorKind, RuntimeEventKind, RuntimeHandle,
};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};

use super::{truncate, ChildActivity, ChildEvent, NativeLaunch};

pub enum Launch {
    Pi {
        options: Box<PiLaunchOptions>,
        compaction_path: std::path::PathBuf,
        retry: bool,
    },
    Native(NativeLaunch, Option<ModelSelection>),
}

impl Launch {
    pub(crate) fn backend(&self) -> BackendId {
        match self {
            Self::Pi { .. } => BackendId::Pi,
            Self::Native(launch, _) => launch.backend,
        }
    }

    pub(crate) fn cwd(&self) -> &std::path::Path {
        match self {
            Self::Pi { options, .. } => &options.cwd,
            Self::Native(launch, _) => &launch.cwd,
        }
    }

    pub(crate) fn executable_available(&self) -> bool {
        match self {
            Self::Pi { options, .. } => options.locate_executable().is_some(),
            Self::Native(launch, _) => launch.locate_executable().is_some(),
        }
    }

    pub(crate) fn route(&self) -> Option<&ModelSelection> {
        match self {
            Self::Pi { options, .. } => options.initial_route.as_ref(),
            Self::Native(_, route) => route.as_ref(),
        }
    }

    pub(crate) fn open(
        self,
        binding: Binding,
        conversation: Option<&str>,
    ) -> anyhow::Result<RuntimeHandle> {
        match self {
            Self::Pi {
                mut options,
                compaction_path,
                retry,
            } => {
                if options.delegated_child {
                    let executable = options
                        .locate_executable()
                        .context(super::missing_executable(BackendId::Pi))?;
                    options.executable = std::path::absolute(executable)?
                        .into_os_string()
                        .into_string()
                        .ok()
                        .context("Pi executable path must be UTF-8")?;
                }
                Ok(PiFactory::open_session(
                    binding,
                    *options,
                    Some(compaction_path),
                    retry,
                ))
            }
            Self::Native(launch, route) => {
                let policy = conversation.map_or(e_runtime::LaunchPolicy::NativeDefault, |id| {
                    crate::permissions::registry::launch(launch.backend, id)
                });
                launch.open(binding, None, route, policy, None, Vec::new())
            }
        }
    }
}

pub(super) struct Ports {
    pub cancel: watch::Receiver<bool>,
    pub replies: mpsc::Receiver<AgentRequest>,
    pub events: mpsc::Sender<Box<ChildEvent>>,
    pub activity: std::sync::Arc<ChildActivity>,
}

struct Input {
    prompt: String,
    brief: String,
    route: Option<ModelSelection>,
    backend: BackendId,
    workspace: std::path::PathBuf,
    execution: ExecutionBoundary,
    shared_pi: bool,
}

const PROMPT: OperationId = OperationId(1);
const INTERRUPT: OperationId = OperationId(2);

struct Outcome(State, Option<String>, Option<String>);

impl Outcome {
    fn failed(reason: impl Into<String>) -> Self {
        Self(State::Failed, None, Some(reason.into()))
    }

    fn uncertain(reason: impl Into<String>) -> Self {
        Self(State::Uncertain, None, Some(reason.into()))
    }
}

pub struct ChildOutcome {
    pub state: State,
    pub first_line: Option<String>,
}

pub(super) async fn run(
    lease: Conversation,
    task: TaskId,
    binding: Binding,
    launch: Launch,
    brief: String,
    ports: Ports,
    transcript: TaskTranscript,
) -> anyhow::Result<ChildOutcome> {
    let input = Input {
        prompt: format_child_task_prompt(&launch.cwd().to_string_lossy(), &brief),
        brief,
        route: launch.route().cloned(),
        backend: launch.backend(),
        workspace: launch.cwd().to_owned(),
        execution: match &launch {
            Launch::Pi { options, .. } => options.execution,
            Launch::Native(native, _) => native.execution,
        },
        shared_pi: matches!(&launch, Launch::Pi { options, .. } if options.delegated_child),
    };
    let mut phase = State::Queued;
    let outcome = if *ports.cancel.borrow() {
        Outcome(State::Cancelled, None, None)
    } else {
        match launch.open(binding, Some(lease.id().as_str())) {
            Ok(mut child) => {
                let activity = ports.activity.clone();
                let outcome = execute(
                    &mut child,
                    &lease,
                    &task,
                    &mut phase,
                    input,
                    ports,
                    &transcript,
                )
                .await;
                activity.set_retry(false);
                let cleanup = child.shutdown().await;
                let outcome = outcome?;
                match (outcome.0, cleanup) {
                    (State::Completed | State::Cancelled, Err(_)) => {
                        Outcome::uncertain("Could not confirm child process cleanup")
                    }
                    _ => outcome,
                }
            }
            Err(error) => Outcome::failed(error.to_string()),
        }
    };
    let Outcome(state, result, reason) = outcome;
    let recorded = match state {
        State::Completed => Some(RunOutcome::Completed),
        State::Failed => Some(RunOutcome::Failed),
        State::Cancelled => Some(RunOutcome::Interrupted),
        _ => None,
    };
    if let Some(outcome) = recorded {
        let _ = transcript
            .append(RecordContent::RunOutcome { outcome })
            .await;
    }
    let first_line = result
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| {
            text.split(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'])
                .next()
        })
        .map(|line| {
            line.chars()
                .map(|c| {
                    if c.is_control()
                        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    {
                        ' '
                    } else {
                        c
                    }
                })
                .collect::<String>()
        });
    super::delivery::SessionCallback {
        state,
        result,
        reason,
    }
    .enqueue(&lease, task, phase)
    .await?;
    Ok(ChildOutcome { state, first_line })
}

fn history_content(fact: &TimelineFact) -> Option<RecordContent> {
    if let TimelineFact::ToolSnapshot { fact, .. } = fact {
        return history_content(fact);
    }
    if matches!(fact, TimelineFact::ToolCall(_)) {
        Some(RecordContent::ToolSummary {
            facts: e_runtime::shared_session::ToolFacts {
                status: e_runtime::shared_session::ToolStatus::Started,
                ..Default::default()
            },
            tool: "native tool".into(),
            summary: "Started".into(),
            preview: None,
        })
    } else {
        crate::live_transcript::finalized_content(fact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_runtime::agent::{ToolActivity, ToolCapability, ToolReference};
    use serde_json::json;

    #[test]
    fn delegated_history_projects_only_safe_fields() {
        let records: Vec<_> = [
            TimelineFact::ToolCall(ToolActivity {
                metadata: None,
                id: "raw-tool-id".into(),
                capability: ToolCapability::Command,
                label: "raw-label".into(),
                summary: "raw-args".into(),
                state: ActivityState::Running,
                reference: Some(ToolReference::Text {
                    text: "raw-tool-data".into(),
                }),
                items: vec![],
                preview: None,
            }),
            TimelineFact::ToolResult {
                activity_id: "raw-tool-id".into(),
                output: "raw-output".into(),
                state: ActivityState::Success,
                output_truncated: false,
                execution_metrics: None,
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: vec![],
            },
            TimelineFact::AssistantChunk {
                text: "draft".into(),
                reasoning: "hidden-draft".into(),
                turn: None,
                step: None,
                usage: None,
            },
            TimelineFact::AssistantMessage {
                saved_sequence: None,
                text: "Final answer".into(),
                reasoning: "hidden-final".into(),
                content: vec![],
                turn: None,
                step: None,
                usage: None,
            },
            TimelineFact::TurnEnd {
                reason: Some("completed".into()),
                error_message: Some("raw-error".into()),
                error_code: None,
            },
        ]
        .iter()
        .filter_map(history_content)
        .collect();
        use e_runtime::shared_session::{ToolFacts, ToolStatus};
        for (record, status) in records
            .iter()
            .zip([ToolStatus::Started, ToolStatus::Completed])
        {
            let RecordContent::ToolSummary { facts, preview, .. } = record else {
                panic!("expected a child tool summary")
            };
            assert_eq!(
                facts,
                &ToolFacts {
                    status,
                    ..Default::default()
                }
            );
            assert!(preview.is_none());
        }
        assert_eq!(
            json!(records),
            json!([
                {"kind":"tool_summary", "tool":"native tool", "summary":"Started"},
                {"kind":"tool_summary", "tool":"native tool", "summary":"Completed"},
                {"kind":"assistant", "text":"Final answer"},
            ])
        );
    }
}

fn settled(reason: Option<&str>, answer: String, phase: State) -> Outcome {
    match reason {
        Some("completed" | "end_turn" | "stop") => Outcome(State::Completed, Some(answer), None),
        Some("interrupted" | "cancelled" | "aborted") if phase == State::Cancelling => {
            Outcome(State::Cancelled, None, None)
        }
        Some(_) => Outcome::failed("Child turn did not complete successfully"),
        None => Outcome::uncertain("Child settlement did not include a turn outcome"),
    }
}

pub(crate) async fn confirm_launch(
    child: &mut RuntimeHandle,
    execution: ExecutionBoundary,
    shared_pi: bool,
    workspace: &std::path::Path,
    route: Option<&ModelSelection>,
) -> Result<(bool, Option<ModelSelection>), String> {
    let mut current = None;
    let mut idle_attachment = false;
    let mut fresh_snapshot = false;
    while let Some(event) = child.recv().await {
        if event.binding != child.binding() {
            continue;
        }
        match event.kind {
            RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                current: model,
                ..
            })) => current = model,
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(attached)))
                if shared_pi =>
            {
                idle_attachment = attached.status == AgentStatus::Idle
                    && attached.workspace.as_deref().is_some_and(|path| {
                        crate::worktrees::same_path(std::path::Path::new(path), workspace)
                    });
            }
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
                records,
                truncated,
                ..
            })) if shared_pi => {
                fresh_snapshot = !truncated
                    && !records.iter().any(|record| {
                        matches!(
                            record.fact,
                            TimelineFact::UserMessage { .. }
                                | TimelineFact::AssistantMessage { .. }
                                | TimelineFact::ToolCall(_)
                                | TimelineFact::ToolResult { .. }
                        )
                    });
            }
            RuntimeEventKind::Ready(capabilities) => {
                let narrowed = execution == ExecutionBoundary::WorkspaceWrite
                    && capabilities.execution == ExecutionBoundary::ReadOnly;
                if execution != ExecutionBoundary::Native
                    && execution != capabilities.execution
                    && !narrowed
                {
                    return Err(
                        "Child did not confirm the execution limit; no task was sent".into(),
                    );
                }
                if shared_pi && !(idle_attachment && fresh_snapshot) {
                    return Err("Pi did not confirm a fresh idle child in the selected workspace; no task was sent".into());
                }
                if let Some(expected) = route {
                    if !current.as_ref().is_some_and(|actual| {
                        actual.provider == expected.provider
                            && actual.model == expected.model
                            && expected.reasoning_effort.as_ref().is_none_or(|effort| {
                                actual.reasoning_effort.as_ref() == Some(effort)
                            })
                    }) {
                        return Err("The child did not confirm the requested model and effort; no task was sent".into());
                    }
                }
                return Ok((narrowed, current));
            }
            RuntimeEventKind::WorkspaceTrustRequired => {
                return Err("Workspace trust required; no input was sent".into())
            }
            RuntimeEventKind::Agent(AgentEvent::Interaction(
                InteractionEvent::Approval { .. } | InteractionEvent::Question { .. },
            )) => return Err("Interactive startup is not supported".into()),
            RuntimeEventKind::Error(error) => return Err(error.message),
            _ => {}
        }
    }
    Err("Worker closed before child readiness".into())
}

async fn execute(
    child: &mut RuntimeHandle,
    lease: &Conversation,
    task: &TaskId,
    phase: &mut State,
    Input {
        prompt,
        brief,
        route,
        backend,
        workspace,
        execution,
        shared_pi,
    }: Input,
    Ports {
        mut cancel,
        mut replies,
        events,
        activity,
    }: Ports,
    transcript: &TaskTranscript,
) -> anyhow::Result<Outcome> {
    let startup = timeout(
        Duration::from_secs(30),
        confirm_launch(child, execution, shared_pi, &workspace, route.as_ref()),
    );
    let (narrowed, current) = tokio::select! {
        biased;
        _ = cancel.wait_for(|value| *value) => return Ok(Outcome(State::Cancelled, None, None)),
        ready = startup => match ready {
            Ok(Ok(confirmed)) => confirmed,
            Ok(Err(reason)) => return Ok(Outcome::failed(reason)),
            Err(_) => return Ok(Outcome::failed("Child startup timed out")),
        }
    };
    if let (None, Some(actual)) = (route, current) {
        let _ = activity.model.set(truncate(&actual.model, 256).to_owned());
        activity.changed.notify_one();
    }
    let finish = |reason: Option<&str>, answer: String, phase| {
        let answer = if narrowed {
            let notice = "Execution narrowed from workspace_write to read_only.\n";
            format!(
                "{notice}{}",
                truncate(&answer, MAX_SUMMARY_BYTES - notice.len())
            )
        } else {
            answer
        };
        settled(reason, answer, phase)
    };
    lease
        .transition_task_child(task.clone(), State::Queued, State::Running, None, None)
        .await?;
    *phase = State::Running;
    let send = child.command_sender();
    if send
        .try_send(CommandEnvelope {
            operation: PROMPT,
            command: RuntimeCommand::Agent(AgentRequest::Input {
                prompt: PromptInput::text(prompt),
            }),
        })
        .is_err()
    {
        return Ok(Outcome::failed("Worker closed before child submission"));
    }

    let mut cancellation_deadline = None;
    let mut dispatched = false;
    let mut brief = Some(brief);
    let mut outcome = None;
    let mut answer = String::new();
    let mut reply_op = INTERRUPT.0;
    let pi = backend == BackendId::Pi;
    let mut pi_run_finished = false;
    let mut pi_dispatch = None;
    let mut handled_locally = false;
    let mut pi_decision_ids = HashSet::new();
    let mut pi_retries = HashSet::new();
    let mut observed = crate::storage::tracking::Commands::default();
    loop {
        tokio::select! {
            event = child.recv() => {
                let Some(event) = event else { return Ok(Outcome::uncertain("Worker closed without confirming child settlement")); };
                if event.binding != child.binding() { continue; }
                match event.kind {
                    RuntimeEventKind::Error(error) if matches!(error.kind, RuntimeErrorKind::Transport | RuntimeErrorKind::Uncertain | RuntimeErrorKind::Cancelled | RuntimeErrorKind::CleanupUnconfirmed) => return Ok(Outcome::uncertain(error.message)),
                    RuntimeEventKind::Error(error) if event.operation == Some(PROMPT) && (error.kind == RuntimeErrorKind::Rejected || !dispatched) => return Ok(Outcome::failed(error.message)),
                    RuntimeEventKind::Retrying(active) if event.operation == Some(PROMPT) && *phase == State::Running => activity.set_retry(active),
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptDispatched { request_id, session_id, .. }))
                        if event.operation == Some(PROMPT) || (pi && request_id.starts_with("pie-prompt-")) => {
                            dispatched = true;
                            if pi { pi_dispatch = Some((request_id, session_id)); }
                            if let Some(text) = brief.take() {
                                let _ = transcript.append(RecordContent::User { text }).await;
                            }
                        },
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission { request_id, session_id, expects_run: false }))
                        if pi_dispatch.as_ref().is_some_and(|(id, session)| *id == request_id && *session == session_id) => {
                            handled_locally = true;
                        }
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement { request_id, session_id, confirmed }))
                        if handled_locally && pi_dispatch.as_ref().is_some_and(|(id, session)| *id == request_id && *session == session_id) => {
                            return Ok(if confirmed {
                                Outcome::failed("Pi handled the delegated prompt locally without starting a model turn")
                            } else {
                                Outcome::uncertain("Pi did not confirm local prompt settlement")
                            });
                        }
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptRejected { .. })) if pi => return Ok(Outcome::failed("Pi rejected the delegated prompt")),
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error { code, message }))
                        if pi && code == "input-failed" => return Ok(Outcome::failed(message)),
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval {
                        id, label, reason, capability, review: None,
                    })) if shared_pi => {
                        if pi_decision_ids.len() >= 4096 || !pi_decision_ids.insert(id.clone()) {
                            return Ok(Outcome::uncertain("Repeated Pi child confirmation"));
                        }
                        let key = e_runtime::ApprovalKey { binding: event.binding, request_id: id.clone() };
                        let Some(review) = crate::backends::pi::permission::Handler::child_review(key, &label, &reason) else {
                            return Ok(Outcome::uncertain("Invalid Pi child confirmation"));
                        };
                        let interaction = InteractionEvent::Approval { id, label, reason, capability, review: Some(review) };
                        events.send(Box::new(ChildEvent { binding: event.binding, interaction })).await.context("Cannot relay Pi confirmation")?;
                    }
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error { code, .. }))
                        if shared_pi && code == crate::backends::pi::adapter::UNSUPPORTED_SHARED_DECISION => {
                        return Ok(Outcome::uncertain("Pi requested an unsupported child interaction; no answer was sent"));
                    }
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Approval { review: None, .. })) if !pi => {
                        return Ok(Outcome::uncertain("The native runtime sent an approval without a review"));
                    }
                    RuntimeEventKind::Agent(AgentEvent::Interaction(interaction @ InteractionEvent::Error { .. }))
                        if !pi && matches!(&interaction, InteractionEvent::Error { code, .. } if code == crate::backends::REVIEW_DECLINED) => {
                        events.send(Box::new(ChildEvent { binding: event.binding, interaction })).await.context("Cannot report child refusal")?;
                    }
                    RuntimeEventKind::Agent(AgentEvent::Interaction(interaction @ (
                        InteractionEvent::Approval { .. } | InteractionEvent::ApprovalWithdrawn { .. } |
                        InteractionEvent::Question { .. } | InteractionEvent::QuestionResolved { .. }
                    ))) => {
                        if let InteractionEvent::Question { request_id, .. } = &interaction {
                            if shared_pi && (pi_decision_ids.len() >= 4096 || !pi_decision_ids.insert(request_id.clone())) {
                                return Ok(Outcome::uncertain("Pi sent a repeated or excessive child decision; no answer was sent"));
                            }
                        }
                        if events.send(Box::new(ChildEvent { binding: event.binding, interaction })).await.is_err() {
                            return Ok(Outcome::uncertain("Could not relay the child interaction"));
                        }
                    }
                    RuntimeEventKind::CapturedTool { record, .. } | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) if (pi && dispatched) || event.operation == Some(PROMPT) => {
                        observed.observe(&record.fact, &workspace, lease.store(), lease.id(), Some(task));
                        if let Some(content) = history_content(&record.fact) {
                            let _ = transcript.append(content).await;
                        }
                        match record.fact {
                        TimelineFact::RunStarted if pi => { pi_run_finished = false; outcome = None; answer.clear(); }
                        TimelineFact::RunFinished if pi => pi_run_finished = true,
                        TimelineFact::RetryScheduled { id, .. } | TimelineFact::RetryStarted { id, .. }
                        | TimelineFact::RetryProgress { id, state: ActivityState::Waiting | ActivityState::Running, .. } if pi && *phase == State::Running => {
                            pi_retries.insert(id);
                            activity.set_retry(true);
                        }
                        TimelineFact::RetryFinished { id, .. } | TimelineFact::RetryPaused { id, .. }
                        | TimelineFact::RetryProgress { id, state: ActivityState::Success | ActivityState::Failure | ActivityState::Cancelled, .. } if pi && *phase == State::Running => {
                            pi_retries.remove(&id);
                            activity.set_retry(!pi_retries.is_empty());
                        }
                        TimelineFact::AssistantChunk { text, reasoning, .. } if !pi && (!text.is_empty() || !reasoning.is_empty()) => activity.set_retry(false),
                        TimelineFact::ToolCall(_) if !pi => {
                            if backend == BackendId::Dsh { answer.clear(); }
                            activity.set_retry(false);
                        }
                        TimelineFact::AssistantMessage { text, .. } => {
                            if !pi { activity.set_retry(false); }
                            if backend == BackendId::Dsh {
                                answer.push_str(truncate(&text, MAX_SUMMARY_BYTES - answer.len()));
                            } else if !text.trim().is_empty() {
                                answer = truncate(&text, MAX_SUMMARY_BYTES).into();
                            }
                        },
                        TimelineFact::TurnEnd { reason, .. } => outcome = reason,
                        _ => {}
                        }
                    },
                    RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptSettlement { confirmed, .. })) if event.operation == Some(PROMPT) => {
                        return Ok(if confirmed {
                            finish(outcome.as_deref(), answer, *phase)
                        } else {
                            Outcome::uncertain("The native runtime did not confirm child settlement")
                        });
                    }
                    RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))) if pi && pi_run_finished => {
                        return Ok(finish(outcome.as_deref(), answer, *phase));
                    }
                    _ => {}
                }
                continue;
            }
            Some(reply) = replies.recv() => {
                let reply = match reply {
                    AgentRequest::DecideApproval { key, decision } if shared_pi => {
                        crate::permissions::registry::registered(e_runtime::BackendId::Pi).answer(key, decision)
                    }
                    other => other,
                };
                reply_op += 1;
                if send.try_send(CommandEnvelope { operation: OperationId(reply_op), command: RuntimeCommand::Agent(reply) }).is_err() {
                    return Ok(Outcome::uncertain("Could not answer the child interaction"));
                }
                continue;
            }
            _ = async { let _ = cancel.wait_for(|value| *value).await; }, if *phase == State::Running => {}
            _ = e_runtime::wait_for_deadline(cancellation_deadline) => {
                return Ok(Outcome::uncertain("Worker did not confirm child settlement after interruption"));
            }
        }
        activity.set_retry(false);
        lease
            .transition_task_child(task.clone(), State::Running, State::Cancelling, None, None)
            .await?;
        *phase = State::Cancelling;
        cancellation_deadline = Some(Instant::now() + Duration::from_secs(25));
        if send
            .try_send(CommandEnvelope {
                operation: INTERRUPT,
                command: RuntimeCommand::Agent(AgentRequest::Interrupt),
            })
            .is_err()
        {
            return Ok(Outcome::uncertain("Could not send the child interrupt"));
        }
    }
}
