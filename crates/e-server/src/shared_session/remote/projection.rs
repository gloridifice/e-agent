//! Rebuild the visitor's view without changing the shared replay or history cursors.
use super::*;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, CatalogEvent, ModelSelection},
    shared_session::{
        AttachMode, ChildTaskStatus, Route, Submission, SubmissionDisplay, TaskReturn,
    },
    tool_observation::sensitive,
};

mod decisions;
pub(in crate::shared_session) use decisions::{visible_questions, visible_review};
#[cfg(test)]
mod tests;
mod timeline;

type Receipts<'a> = Option<&'a crate::remote_resources::ConversationResources>;

pub(in crate::shared_session) fn project(message: Wire, receipts: Receipts<'_>) -> Option<Wire> {
    use ServerMessage as M;
    Some(Arc::new(match message.as_ref() {
        M::Attached {
            conversation,
            backend,
            route,
            title,
            stream,
            mode,
            sequence,
            replay_through,
            control,
            binding,
            before,
            worktree_count,
            permissions,
            ..
        } => M::Attached {
            permissions: effective_only(*permissions),
            conversation: conversation.clone(),
            backend: *backend,
            route: selection(route),
            cwd: Default::default(),
            title: text(title),
            seed_draft: None,
            stream: stream.clone(),
            mode: match mode {
                AttachMode::Initial => AttachMode::Initial,
                AttachMode::Resume => AttachMode::Resume,
                AttachMode::Snapshot {
                    durable_through,
                    state_events,
                } => AttachMode::Snapshot {
                    durable_through: *durable_through,
                    state_events: *state_events,
                },
            },
            sequence: *sequence,
            replay_through: *replay_through,
            control: *control,
            binding: *binding,
            before: *before,
            worktree_discovery_us: None,
            worktree_count: *worktree_count,
        },
        M::Update { sequence, update } => M::Update {
            sequence: *sequence,
            update: live(update, receipts, *sequence),
        },
        M::SnapshotEvent { event } => M::SnapshotEvent {
            event: agent(event, receipts, None),
        },
        M::SnapshotChildDecisions { decisions } => M::SnapshotChildDecisions {
            decisions: decisions::children(decisions),
        },
        M::SnapshotChildTasks {
            tasks,
            callbacks_paused,
        } => M::SnapshotChildTasks {
            tasks: tasks.iter().map(child).collect(),
            callbacks_paused: *callbacks_paused,
        },
        M::SnapshotSubmissions { entries } => M::SnapshotSubmissions {
            entries: queue(entries, receipts),
        },
        M::HistoryUnavailable { before, busy } => M::HistoryUnavailable {
            before: *before,
            busy: *busy,
        },
        M::History { before, entries } => M::History {
            before: *before,
            entries: entries
                .iter()
                .map(|entry| timeline::history(entry, receipts))
                .collect(),
        },
        M::WithdrawalRequired { id, review } => M::WithdrawalRequired {
            id: *id,
            review: *review,
        },
        M::Reply { id, error } => M::Reply {
            id: *id,
            error: failure(error),
        },
        M::Error { .. } => M::Error {
            message: "Remote session unavailable".into(),
        },
        M::Mcp { .. }
        | M::BranchChoices { .. }
        | M::Branched { .. }
        | M::WorkspaceTrustRequired { .. }
        | M::WorkspaceTrustWithdrawn { .. } => return None,
    }))
}

fn failure(error: &Option<String>) -> Option<String> {
    error.as_ref().map(|_| "Remote operation failed".into())
}

fn parts<'a>(value: &'a str, receipts: Receipts<'_>) -> (&'a str, Option<&'a str>) {
    if !value.contains("Attachments:\n[#") {
        return (value, None);
    }
    if let Some(len) = receipts.and_then(|store| store.body_len(value)) {
        if len == value.len() {
            return (value, None);
        }
        if len == 0 {
            return ("[Attachments]", Some(value));
        }
        if let Some((body, rest)) = value.split_at_checked(len) {
            if let Some(mapping) = rest.strip_prefix("\n\n") {
                return (body, Some(mapping));
            }
        }
    }
    // Local clients and older transcripts have no host upload receipt.
    legacy_parts(value)
}

fn appendix(value: &str) -> Option<(&str, &str)> {
    match value.rfind("\n\nAttachments:\n[#") {
        Some(at) => Some((&value[..at], &value[at + 2..])),
        None if value.starts_with("Attachments:\n[#") => Some(("", value)),
        None => None,
    }
}

// Local editors receive the full prompt. Carry the visitor's boundary only
// across an unchanged appendix, never onto newly supplied local paths.
pub(in crate::shared_session) fn retained_body_len(
    current: &str,
    replacement: &str,
    receipts: Receipts<'_>,
) -> Option<usize> {
    let (before, appendix_before) = appendix(current)?;
    let (after, appendix_after) = appendix(replacement)?;
    if appendix_before != appendix_after {
        return None;
    }
    match receipts?.body_len(current)? {
        n if n == current.len() => Some(replacement.len()),
        n if n == before.len() => Some(after.len()),
        _ => None,
    }
}

fn legacy_parts(value: &str) -> (&str, Option<&str>) {
    let Some((body, suffix)) = appendix(value) else {
        return (value, None);
    };
    let mapping = suffix.lines().skip(1).all(|line| {
        line.strip_prefix("[#")
            .and_then(|row| row.split_once("] "))
            .is_some_and(|(index, path)| {
                index.parse::<u64>().is_ok() && serde_json::from_str::<String>(path).is_ok()
            })
    });
    if mapping {
        (
            if body.is_empty() {
                "[Attachments]"
            } else {
                body
            },
            Some(suffix),
        )
    } else {
        (value, None)
    }
}

pub(in crate::shared_session) fn prompt(value: &str, receipts: Receipts<'_>) -> String {
    parts(value, receipts).0.to_owned()
}

// Arbitrary output and titles can quote multiple prompts or truncate a mapping.
fn text(value: &str) -> String {
    if value.starts_with("Attachments:\n[#") {
        return "[Attachments]".into();
    }
    value
        .split_once("\n\nAttachments:\n[#")
        .map_or(value, |(body, _)| body)
        .to_owned()
}

pub(in crate::shared_session) fn expand_edit(
    current: &str,
    expected: &mut String,
    replacement: &mut String,
    receipts: Receipts<'_>,
) -> anyhow::Result<()> {
    let (body, mapping) = parts(current, receipts);
    anyhow::ensure!(body == expected, "queue entry changed");
    if let Some(mapping) = mapping {
        *expected = current.to_owned();
        replacement.push_str("\n\n");
        replacement.push_str(mapping);
    }
    Ok(())
}

fn valid_part(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && !value.chars().any(char::is_control)
        && !sensitive(value)
        && !value.contains('\\')
        && !value.starts_with('/')
}

fn selection(model: &Option<ModelSelection>) -> Option<ModelSelection> {
    let ModelSelection {
        provider,
        model,
        reasoning_effort,
    } = model.as_ref()?;
    (valid_part(provider)
        && valid_part(model)
        && reasoning_effort.as_deref().is_none_or(valid_part))
    .then(|| ModelSelection {
        provider: provider.clone(),
        model: model.clone(),
        reasoning_effort: reasoning_effort.clone(),
    })
}

fn route(value: &Route) -> Route {
    Route {
        backend: value.backend,
        model: selection(&value.model),
    }
}

fn queue(entries: &[Submission], receipts: Receipts<'_>) -> Vec<Submission> {
    entries
        .iter()
        .map(|entry| Submission {
            id: entry.id,
            route: route(&entry.route),
            delivery: entry.delivery,
            text: if entry.record.is_some() {
                "[Local command]".into()
            } else {
                prompt(&entry.text, receipts)
            },
            record: None,
            phase: entry.phase,
            agent_transition: entry.agent_transition,
            display: entry.display.as_ref().map(|display| SubmissionDisplay {
                progress: display.progress,
                notice: None,
                failure: failure(&display.failure),
            }),
        })
        .collect()
}

fn child(task: &ChildTaskStatus) -> ChildTaskStatus {
    ChildTaskStatus {
        group: task.group.clone(),
        watch_target: None,
        task: task.task.clone(),
        label: "Task".into(),
        backend: task.backend,
        model: None,
        started_unix_ms: task.started_unix_ms,
        retrying: task.retrying,
        command: task.command,
        finished_unix_ms: task.finished_unix_ms,
        command_log: None,
        worktree_branch: None,
    }
}

fn effective_only(permissions: e_runtime::Permissions) -> e_runtime::Permissions {
    e_runtime::Permissions {
        global: permissions.effective(),
        session: None,
    }
}

fn live(update: &Update, receipts: Receipts<'_>, sequence: u64) -> Update {
    match update {
        Update::Permissions(value) => Update::Permissions(effective_only(*value)),
        Update::Control(control) => Update::Control(*control),
        Update::Binding(binding) => Update::Binding(*binding),
        Update::Route(value) => Update::Route(route(value)),
        Update::Title(title) => Update::Title(text(title)),
        Update::Agent(event) => Update::Agent(agent(event, receipts, Some(sequence))),
        Update::SubmissionEcho { submission, record } => timeline::record(record, receipts)
            .map_or_else(
                || Update::Agent(heartbeat()),
                |record| Update::SubmissionEcho {
                    submission: *submission,
                    record,
                },
            ),
        Update::ChildDecisions(items) => Update::ChildDecisions(decisions::children(items)),
        Update::WorktreeCount(count) => Update::WorktreeCount(*count),
        Update::ChildTask(task) => Update::ChildTask(child(task)),
        Update::CallbacksPaused(paused) => Update::CallbacksPaused(*paused),
        Update::ChildSettled {
            task,
            succeeded,
            finished_unix_ms,
            ..
        } => Update::ChildSettled {
            task: task.clone(),
            label: "Task".into(),
            succeeded: *succeeded,
            first_line: None,
            finished_unix_ms: *finished_unix_ms,
        },
        Update::CallbackEntered(results) => Update::CallbackEntered(callback_rows(results)),
        Update::CallbackSilence { remove, add } => Update::CallbackSilence {
            remove: *remove,
            add: *add,
        },
        Update::CallbackDiscarded(tasks) => Update::CallbackDiscarded(tasks.clone()),
        Update::Submissions(entries) => Update::Submissions(queue(entries, receipts)),
        Update::Failure(_) => Update::Failure("Remote operation failed".into()),
        Update::BotDispatch { .. }
        | Update::Btw { .. }
        | Update::SessionCreated(_)
        | Update::Workspace(_)
        | Update::Notice(_) => Update::Agent(heartbeat()),
    }
}

fn callback_rows(results: &[TaskReturn]) -> Vec<TaskReturn> {
    results
        .iter()
        .map(|result| TaskReturn {
            redacted_command: result.command_log.is_some(),
            task: result.task.clone(),
            batch: result.batch.clone(),
            label: "Task".into(),
            succeeded: result.succeeded,
            first_line: None,
            command_log: None,
        })
        .collect()
}

fn heartbeat() -> AgentEvent {
    AgentEvent::Interaction(InteractionEvent::Heartbeat)
}

fn agent(event: &AgentEvent, receipts: Receipts<'_>, sequence: Option<u64>) -> AgentEvent {
    match event {
        AgentEvent::Timeline(event) => timeline::event(event, receipts, sequence),
        AgentEvent::Interaction(event) => decisions::interaction(event),
        AgentEvent::Session(event) => session(event),
        // The authorized directory, not a backend catalog, supplies selectable models.
        AgentEvent::Catalog(CatalogEvent::Models { current, .. }) => {
            AgentEvent::Catalog(CatalogEvent::Models {
                providers: Vec::new(),
                current: selection(current),
            })
        }
        AgentEvent::Catalog(CatalogEvent::Skills(_) | CatalogEvent::Commands(_))
        | AgentEvent::GeneratedText { .. }
        | AgentEvent::Compacted { .. }
        | AgentEvent::Mcp(_) => heartbeat(),
    }
}

fn status(status: &AgentStatus) -> AgentStatus {
    match status {
        AgentStatus::Custom(_) => AgentStatus::Waiting,
        AgentStatus::Idle | AgentStatus::Running | AgentStatus::Waiting | AgentStatus::Error => {
            status.clone()
        }
    }
}

// Pi can use the absolute native session file as its question correlation key.
pub(in crate::shared_session) fn session_id(id: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use sha2::{Digest, Sha256};
    if id.contains(['/', '\\']) || id.starts_with("remote:") || !valid_part(id) {
        format!(
            "remote:{}",
            URL_SAFE_NO_PAD.encode(Sha256::digest(id.as_bytes()))
        )
    } else {
        id.to_owned()
    }
}

fn session(event: &SessionEvent) -> AgentEvent {
    use SessionEvent as S;
    AgentEvent::Session(match event {
        S::Attached(value) => S::Attached(AttachedSession {
            id: session_id(&value.id),
            status: status(&value.status),
            provider: None,
            model: None,
            protocol_version: None,
            max_frame_bytes: None,
            mode: None,
            title: None,
            workspace: None,
        }),
        S::Status(value) => S::Status(status(value)),
        S::ControlPending(value) => S::ControlPending(*value),
        S::Title(_)
        | S::Cost { .. }
        | S::ExtensionStatus { .. }
        | S::FastMode(_)
        | S::Delegation { .. }
        | S::List { .. } => return heartbeat(),
    })
}
