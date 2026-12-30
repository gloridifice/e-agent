use e_runtime::operation::{DecisionKey, DecisionKind, Fact, Refusal, Revoker, Scope, Target};
use std::{collections::HashSet, sync::Arc, time::Instant};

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
    PromptInput, RuntimeCommand, RuntimeEventKind, RuntimeHandle,
};
use tokio::sync::{mpsc, watch};

use super::{truncate, ChildActivity, ChildEvent, NativeLaunch};

pub enum Launch {
    Pi {
        options: Box<PiLaunchOptions>,
        compaction_path: std::path::PathBuf,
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
                Ok(PiFactory::open_dispatch_with_compaction(
                    binding,
                    *options,
                    Some(compaction_path),
                )?)
            }
            Self::Native(mut launch, route) => {
                if launch.backend == BackendId::Codex
                    && launch.execution == ExecutionBoundary::Native
                {
                    launch.codex_policy =
                        conversation.map(|id| crate::permissions::Policy::session(id).snapshot());
                }
                let policy = conversation
                    .filter(|_| launch.codex_policy.is_none())
                    .map_or(e_runtime::LaunchPolicy::NativeDefault, |id| {
                        crate::permissions::registry::launch(launch.backend, id)
                    });
                launch.open(binding, None, route, policy, None, Vec::new())
            }
        }
    }
}

pub(super) struct Ports {
    pub cancel: watch::Receiver<bool>,
    pub replies: mpsc::Receiver<(AgentRequest, bool)>,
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
    pub(crate) cleanup_verified: bool,
    pub(crate) finished_unix_ms: u64,
    pub(crate) pending_write: Option<Box<super::TerminalWrite>>,
    pub dispatch_failure: Option<e_runtime::operation::DispatchFailure>,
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
    let mut dispatch_failure = None;
    let mut cleanup_verified = true;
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
                cleanup_verified = !matches!(&cleanup, Err(error) if error.kind == e_runtime::RuntimeErrorKind::CleanupUnconfirmed);
                dispatch_failure = child.dispatch_diagnostics().get().copied();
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
    let finished_unix_ms = super::unix_ms();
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
    let first_line = super::delivery::first_line(result.as_deref());
    let pending_write = super::delivery::SessionCallback {
        state,
        result,
        reason,
    }
    .enqueue(&lease, task, phase)
    .await;
    Ok(ChildOutcome {
        cleanup_verified,
        finished_unix_ms,
        pending_write,
        state,
        first_line,
        dispatch_failure,
    })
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
        crate::live_transcript::finalized_content(fact, None)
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
    use e_agent_kernel::{
        timing,
        turn::{DetachedTurn, Settlement},
    };
    let budget = timing::startup_budget(backend, Instant::now());
    let startup = tokio::time::timeout_at(
        budget.deadline().into(),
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
    let mut prompt_operation = PROMPT;
    let mut turn = DetachedTurn::new(child.binding(), prompt_operation, backend);
    let mut brief = Some(brief);
    let mut outcome = None;
    let mut answer = String::new();
    let mut reply_op = INTERRUPT.0;
    let pi = backend == BackendId::Pi;
    let mut pi_decision_ids = HashSet::new();
    let mut pi_retries = HashSet::new();
    let mut observed = crate::storage::tracking::Commands::default();
    let binding = child.binding();
    let policy = crate::permissions::Policy::session(lease.id().as_str());
    let mut pending: Option<(DecisionKey, InteractionEvent)> = None;
    let mut answer_grant: Option<(OperationId, Arc<Revoker>, bool)> = None;
    let mut waiting_for_follow_up = false;
    let mut health = child.observation_health();
    enum InputEvent {
        Native(Option<e_runtime::RuntimeEvent>),
        Reply(AgentRequest, bool),
        Cancel,
    }
    loop {
        let link = *health.borrow_and_update();
        let writable = !link.write_closed
            && !link.quarantined
            && matches!(
                link.link,
                e_runtime::ObservationLink::Connected | e_runtime::ObservationLink::Restored
            );
        let event = tokio::select! {
            event = child.recv() => InputEvent::Native(event),
            Ok(()) = health.changed() => continue,
            Some((reply,automatic)) = replies.recv(), if writable && *phase==State::Running => InputEvent::Reply(reply,automatic),
            _ = async { let _ = cancel.wait_for(|value| *value).await; }, if *phase == State::Running => InputEvent::Cancel,
            _ = e_runtime::wait_for_deadline(cancellation_deadline) => {
                return Ok(Outcome::uncertain("Worker did not confirm child settlement after interruption"));
            }
        };
        match event {
            InputEvent::Native(event) => {
                let Some(event) = event else {
                    return Ok(Outcome::uncertain(
                        "Worker closed without confirming child settlement",
                    ));
                };
                if event.binding != child.binding() {
                    continue;
                }
                let facts = match turn.batch(event) {
                    Ok(f) => f,
                    Err(e) => return Ok(Outcome::uncertain(e.message)),
                };
                let mut complete = false;
                for p in facts {
                    let Some(key) = p.key else {
                        continue;
                    };
                    let kind = match p.fact {
                        Fact::Refused(Refusal::Uncertain(_)) => continue,
                        Fact::Refused(_)
                            if key.operation == prompt_operation && !turn.dispatched() =>
                        {
                            return Ok(if *phase == State::Cancelling {
                                Outcome(State::Cancelled, None, None)
                            } else {
                                Outcome::failed("Child prompt refused")
                            })
                        }
                        Fact::Refused(_)
                            if answer_grant
                                .as_ref()
                                .is_some_and(|(id, _, _)| *id == key.operation) =>
                        {
                            let (_, grant, automatic) = answer_grant.take().unwrap();
                            if let Some((_, interaction)) = &pending {
                                if automatic
                                    && !grant.revoked()
                                    && matches!(interaction,InteractionEvent::Approval{review:Some(r),..} if policy.broker().decide(r.automation.as_ref()).is_ok())
                                {
                                    return Ok(Outcome::uncertain("Child grant was not confirmed"));
                                }
                                events
                                    .send(Box::new(ChildEvent {
                                        binding,
                                        interaction: interaction.clone(),
                                    }))
                                    .await
                                    .context("Cannot restore pending decision")?;
                            }
                            continue;
                        }
                        Fact::Refused(_) | Fact::Detached => {
                            return Ok(Outcome::uncertain("Child operation not confirmed"))
                        }
                        Fact::Evidence(kind) => *kind,
                        _ => continue,
                    };
                    let operation = Some(key.operation);
                    let first_dispatch = !turn.dispatched();
                    match turn.observe_owned(key, &kind) {
                        Settlement::Run | Settlement::CancelledBeforeAdmission => complete = true,
                        Settlement::LocalInput => return Ok(Outcome::failed(
                            "Pi handled the delegated prompt locally without starting a model turn",
                        )),
                        Settlement::Held => continue,
                        Settlement::Pending => {}
                    }
                    if first_dispatch && turn.dispatched() {
                        if let Some(text) = brief.take() {
                            let _ = transcript.append(RecordContent::User { text }).await;
                        }
                    }
                    if let RuntimeEventKind::Agent(AgentEvent::Interaction(interaction)) = &kind {
                        let decision = match interaction {
                            InteractionEvent::Approval { id, review, .. } => Some((
                                if review.is_some() {
                                    DecisionKind::Tool
                                } else {
                                    DecisionKind::Confirmation
                                },
                                id,
                            )),
                            InteractionEvent::Question { request_id, .. } => {
                                Some((DecisionKind::Questions, request_id))
                            }
                            InteractionEvent::ApprovalWithdrawn { key: retired }
                                if pending.as_ref().is_some_and(|(d, _)| {
                                    crate::permissions::closes_approval(
                                        d,
                                        answer_grant.as_ref().map(|(op, _, _)| *op),
                                        key,
                                        retired,
                                    )
                                }) =>
                            {
                                pending = None;
                                answer_grant = None;
                                None
                            }
                            InteractionEvent::QuestionResolved { request_id, .. }
                                if pending.as_ref().is_some_and(|(d, _)| {
                                    d.owner == key
                                        && d.kind == DecisionKind::Questions
                                        && *request_id == d.request
                                }) =>
                            {
                                pending = None;
                                answer_grant = None;
                                None
                            }
                            InteractionEvent::ApprovalWithdrawn { .. }
                            | InteractionEvent::QuestionResolved { .. } => continue,
                            _ => None,
                        };
                        if let Some((kind, id)) = decision {
                            if turn.owner() != Some(key) || pending.is_some() {
                                continue;
                            }
                            pending = Some((
                                DecisionKey {
                                    owner: key,
                                    kind,
                                    request: id.clone(),
                                },
                                interaction.clone(),
                            ));
                        }
                    }
                    match kind {
                        RuntimeEventKind::Error(_) => continue,
                        RuntimeEventKind::Retrying(active)
                            if operation == Some(prompt_operation) && *phase == State::Running =>
                        {
                            activity.set_retry(active)
                        }
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::PromptRejected { .. },
                        )) if pi => return Ok(Outcome::failed("Pi rejected the delegated prompt")),
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::Error { code, message },
                        )) if pi && code == "input-failed" => return Ok(Outcome::failed(message)),
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::Approval {
                                id,
                                label,
                                reason,
                                capability,
                                review: None,
                            },
                        )) if shared_pi => {
                            if pi_decision_ids.len() >= 4096 || !pi_decision_ids.insert(id.clone())
                            {
                                pending = None;
                                continue;
                            }
                            let key = e_runtime::ApprovalKey {
                                binding,
                                request_id: id.clone(),
                            };
                            let Some(review) =
                                crate::backends::pi::child_review(key, &label, &reason)
                            else {
                                pending = None;
                                continue;
                            };
                            let interaction = InteractionEvent::Approval {
                                id,
                                label,
                                reason,
                                capability,
                                review: Some(review),
                            };
                            events
                                .send(Box::new(ChildEvent {
                                    binding,
                                    interaction,
                                }))
                                .await
                                .context("Cannot relay Pi confirmation")?;
                        }
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::Error { code, .. },
                        )) if shared_pi
                            && code
                                == crate::backends::pi::adapter::UNSUPPORTED_SHARED_DECISION =>
                        {
                            continue;
                        }
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::Approval { review: None, .. },
                        )) if !pi => {
                            pending = None;
                            continue;
                        }
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            interaction @ InteractionEvent::Error { .. },
                        )) if !pi
                            && matches!(&interaction, InteractionEvent::Error { code, .. } if code == crate::backends::REVIEW_DECLINED) =>
                        {
                            events
                                .send(Box::new(ChildEvent {
                                    binding,
                                    interaction,
                                }))
                                .await
                                .context("Cannot report child refusal")?;
                        }
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::Question {
                                follow_up: true, ..
                            },
                        )) => (), // Relay only after this turn settles.
                        RuntimeEventKind::Agent(AgentEvent::Interaction(
                            interaction @ (InteractionEvent::Approval { .. }
                            | InteractionEvent::ApprovalWithdrawn { .. }
                            | InteractionEvent::Question { .. }
                            | InteractionEvent::QuestionResolved { .. }),
                        )) => {
                            if let InteractionEvent::Question { request_id, .. } = &interaction {
                                if shared_pi
                                    && (pi_decision_ids.len() >= 4096
                                        || !pi_decision_ids.insert(request_id.clone()))
                                {
                                    pending = None;
                                    continue;
                                }
                            }
                            if events
                                .send(Box::new(ChildEvent {
                                    binding,
                                    interaction,
                                }))
                                .await
                                .is_err()
                            {
                                return Ok(Outcome::uncertain(
                                    "Could not relay the child interaction",
                                ));
                            }
                        }
                        RuntimeEventKind::CapturedTool { record, .. }
                        | RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(
                            record,
                        ))) if operation == Some(prompt_operation) => {
                            observed.observe(
                                &record.fact,
                                &workspace,
                                lease.store(),
                                lease.id(),
                                Some(task),
                            );
                            if let Some(content) = history_content(&record.fact) {
                                let _ = transcript.append(content).await;
                            }
                            match record.fact {
                                TimelineFact::RunStarted if pi => {
                                    outcome = None;
                                    answer.clear();
                                }
                                TimelineFact::RetryScheduled { id, .. }
                                | TimelineFact::RetryStarted { id, .. }
                                | TimelineFact::RetryProgress {
                                    id,
                                    state: ActivityState::Waiting | ActivityState::Running,
                                    ..
                                } if pi && *phase == State::Running => {
                                    pi_retries.insert(id);
                                    activity.set_retry(true);
                                }
                                TimelineFact::RetryFinished { id, .. }
                                | TimelineFact::RetryPaused { id, .. }
                                | TimelineFact::RetryProgress {
                                    id,
                                    state:
                                        ActivityState::Success
                                        | ActivityState::Failure
                                        | ActivityState::Cancelled,
                                    ..
                                } if pi && *phase == State::Running => {
                                    pi_retries.remove(&id);
                                    activity.set_retry(!pi_retries.is_empty());
                                }
                                TimelineFact::AssistantChunk {
                                    text, reasoning, ..
                                } if !pi && (!text.is_empty() || !reasoning.is_empty()) => {
                                    activity.set_retry(false)
                                }
                                TimelineFact::ToolCall(_) if !pi => {
                                    if backend == BackendId::Dsh {
                                        answer.clear();
                                    }
                                    activity.set_retry(false);
                                }
                                TimelineFact::AssistantMessage { text, .. } => {
                                    if !pi {
                                        activity.set_retry(false);
                                    }
                                    if backend == BackendId::Dsh {
                                        answer.push_str(truncate(
                                            &text,
                                            MAX_SUMMARY_BYTES - answer.len(),
                                        ));
                                    } else if !text.trim().is_empty() {
                                        answer = truncate(&text, MAX_SUMMARY_BYTES).into();
                                    }
                                }
                                TimelineFact::TurnEnd { reason, .. } => outcome = reason,
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if complete && !waiting_for_follow_up {
                    if let Some((
                        _,
                        interaction @ InteractionEvent::Question {
                            follow_up: true, ..
                        },
                    )) = &pending
                    {
                        events
                            .send(Box::new(ChildEvent {
                                binding,
                                interaction: interaction.clone(),
                            }))
                            .await
                            .context("Cannot relay the child follow-up question")?;
                        waiting_for_follow_up = true;
                    } else {
                        return Ok(finish(outcome.as_deref(), answer, *phase));
                    }
                }
                continue;
            }
            InputEvent::Reply(reply, automatic) => {
                let Some((key, interaction)) = pending.as_ref() else {
                    continue;
                };
                if *cancel.borrow() || answer_grant.is_some() {
                    continue;
                }
                reply_op += 1;
                let operation = OperationId(reply_op);
                if waiting_for_follow_up {
                    let (
                        InteractionEvent::Question { questions, .. },
                        AgentRequest::AnswerQuestions { answers, .. },
                    ) = (interaction, &reply)
                    else {
                        return Ok(Outcome::failed("Child questions cancelled"));
                    };
                    let text = crate::questions::follow_up(questions, answers);
                    send.try_send(CommandEnvelope {
                        operation,
                        command: RuntimeCommand::Agent(AgentRequest::Input {
                            prompt: PromptInput::text(text.clone()),
                        }),
                    })
                    .context("Could not submit child answers")?;
                    turn.next_prompt(operation, backend);
                    prompt_operation = operation;
                    brief = Some(text);
                    waiting_for_follow_up = false;
                    pending = None;
                    outcome = None;
                    answer.clear();
                    continue;
                }
                let (revoke, auth) =
                    Revoker::issue(binding, operation, Scope::Decision(key.clone()));
                let revoke = Arc::new(revoke);
                if automatic {
                    let (
                        InteractionEvent::Approval {
                            review: Some(review),
                            ..
                        },
                        AgentRequest::DecideApproval { decision, .. },
                    ) = (interaction, &reply)
                    else {
                        return Ok(Outcome::uncertain("Invalid automatic approval"));
                    };
                    if !policy.authorize(&revoke, review.automation.as_ref(), *decision) {
                        events
                            .send(Box::new(ChildEvent {
                                binding,
                                interaction: interaction.clone(),
                            }))
                            .await
                            .context("Cannot restore pending decision")?;
                        continue;
                    }
                }
                let reply = match reply {
                    AgentRequest::DecideApproval { key: k, decision }
                        if key.kind == DecisionKind::Confirmation
                            && !automatic
                            && k.binding == binding
                            && k.request_id == key.request =>
                    {
                        AgentRequest::ApprovalAnswer {
                            id: k.request_id,
                            allow: decision == e_runtime::ApprovalDecision::Approve,
                        }
                    }
                    other => other,
                };
                if send
                    .try_submit(
                        CommandEnvelope {
                            operation,
                            command: RuntimeCommand::Agent(reply),
                        },
                        Target::Run(key.owner.run.context("Missing child run")?),
                        Some(auth),
                        None,
                    )
                    .is_err()
                {
                    return Ok(Outcome::uncertain("Could not answer the child interaction"));
                }
                answer_grant = Some((operation, revoke, automatic));
                continue;
            }
            InputEvent::Cancel if waiting_for_follow_up => {
                return Ok(Outcome(State::Cancelled, None, None))
            }
            InputEvent::Cancel => {}
        }
        if let Some((_, revoke, _)) = answer_grant.take() {
            revoke.revoke();
        }
        activity.set_retry(false);
        lease
            .transition_task_child(task.clone(), State::Running, State::Cancelling, None, None)
            .await?;
        *phase = State::Cancelling;
        cancellation_deadline =
            Some(timing::stop_observation_budget(backend, Instant::now()).deadline());
        if send
            .try_interrupt(
                INTERRUPT,
                e_runtime::operation::Target::Prompt(prompt_operation),
            )
            .is_err()
        {
            return Ok(Outcome::uncertain("Could not send the child interrupt"));
        }
    }
}
