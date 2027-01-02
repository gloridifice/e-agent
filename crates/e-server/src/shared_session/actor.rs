use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Weak},
    time::Duration,
};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{
        AgentStatus, AttachedSession, CatalogEvent, InteractionEvent, ModelSelection, SessionEvent,
        TimelineEvent,
    },
    prompt_queue::PromptDelivery,
    shared_session::{
        Action, AttachMode, ClientMessage, Cursor, HistoryEntry, HistoryFact, Route, ServerMessage,
        Submission, SubmissionPhase, SubmissionProgress, Update,
    },
    AgentEvent, AgentRequest, ApprovalKey, BackendId, Binding, CommandEnvelope, NativeContinuation,
    OperationId, PromptInput, RuntimeCommand, RuntimeErrorKind, RuntimeEvent, RuntimeEventKind,
    RuntimeHandle,
};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

use crate::{
    live_transcript::{ordinary_provider_text, LiveTranscript},
    storage::{
        Conversation, ConversationId, GitCheckout, LocalRecord, RecordContent, RunOutcome, Store,
        TaskId, UsedModel, Watermark, DEFAULT_CONVERSATION_TITLE, MAX_TEXT_BYTES,
    },
    worktrees,
};

use super::{
    activation, codex, cursor, lifecycle, local_frontend::LocalFrontend, measure, pi, presence,
    remote::Scope, BranchLaunch, Command, Registry, Remote, Wire, HISTORY_REVIEW_PREFIX,
};

mod batches;
mod bindings;
mod bot;
pub(super) use bot::{BotControl, BotManage};
mod branches;
mod btw;
mod checkpoint;
mod chunks;
mod controls;
mod eligibility;
mod history_access;
mod memory;
mod observation;
mod observer;
#[cfg(feature = "lan")]
use super::ResourceAccess;
use observer::Omission;
mod mcp;
mod operations;
mod private;
mod records;
mod recovery;
mod remote;
mod reviews;
mod routes;
mod scheduler;
mod snapshot;
mod submissions;
mod subscriptions;
mod tasks;
mod text;
mod tool_preview;
pub(super) mod work;
mod workspace_trust;
use eligibility::Operation;
use operations::{Barrier, Operations};
use scheduler::Scheduler;
use snapshot::LiveState;
use subscriptions::SubscriptionSet;
pub(super) use tasks::Startup;
use tasks::Tasks;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const DETACHED_IDLE: Duration = Duration::from_secs(30);
const HISTORY_RETRY: Duration = Duration::from_secs(2);

struct Actor {
    store: Store,
    registry: Weak<Registry>,
    id: ConversationId,
    instance: u64,
    epoch: u64,
    operation: u64,
    batch_sequence: u64,
    observer: observer::Observation,
    private: Option<private::Pending>,
    stop_attempt: Option<OperationId>,
    lease: Option<Conversation>,
    catalogued: bool,
    resources: super::ResourceStore,
    backend: BackendId,
    cwd: PathBuf,
    owned_scratch: Option<PathBuf>,
    temporary: bool,
    pi_approval: Option<(PathBuf, bool)>,
    checkout: Option<GitCheckout>,
    previous_workspace: Option<PathBuf>,
    executable: Option<(BackendId, PathBuf)>,
    send_model: Option<ModelSelection>,
    using_backend_default: bool,
    using_assignment_default: bool,
    using_explicit_acp_effort: bool,
    scheduler: Scheduler,
    prompts: Arc<crate::prompts::Authority>,
    compacted_binding: Option<Binding>,
    applied_prompts: crate::prompts::Key,
    memory: memory::State,
    preparing_prompts: crate::prompts::Key,
    operations: Operations,
    title: String,
    text: text::Jobs,
    btw: btw::Jobs,
    native_compaction: Option<e_runtime::NativeCompaction>,
    history_access: history_access::Access,
    seed_draft: Option<String>,
    worktree_discovery_us: Option<u64>,
    worktree_counts: watch::Receiver<crate::storage::tracking::Counts>,
    bindings: bindings::Bindings,
    selected_workspace: Option<((u64, u64), cursor::SelectedWorkspace)>,
    workspace_trust: Option<workspace_trust::Pending>,
    steering: bool,
    native_children_unverified: bool,
    dsh_recovery: recovery::DshRecovery,
    reported_recovery: Option<e_runtime::shared_session::RecoveryState>,
    log: Option<LiveTranscript>,
    retired_history: Option<Box<recovery::RetiredHistory>>,
    status: AgentStatus,
    live_model: Option<ModelSelection>,
    models: Vec<e_runtime::agent::ModelProvider>,
    policy: Arc<crate::permissions::Policy>,
    review: Option<reviews::Review>,
    approval: Option<ApprovalKey>,
    question: Option<(String, Vec<e_runtime::agent::Question>)>,
    follow_up_question: Option<reviews::FollowUpQuestion>,
    pi_decision_ids: HashSet<String>,
    subscriptions: SubscriptionSet,
    previews: Option<tool_preview::Writer>,
    live: LiveState,
    chunks: chunks::Buffer,
    tasks: Tasks,
    work: work::Work,
    bot: Option<bot::Coordinator>,
    assigned_target: bool,
    assignment: Option<bot::Assignment>,
    last_assignment: Option<(String, e_runtime::bot::TaskState)>,
    last_intervention: Option<Instant>,
    assignment_input: Option<bool>,
    management: Option<watch::Sender<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AcpCancellation {
    Requested,
    Matched,
}

enum Event {
    FlushChunks,
    Permissions,
    Worktrees,
    Deadline,
    DetachedDeadline,
    SwitchDeadline,
    ReservationEnd,
    RouteControlDeadline,
    NativeControlDeadline,
    McpDeadline,
    TextDeadline,
    PrivateDeadline,
    Btw(btw::Completion),
    HistoryAccessDeadline,
    HistoryRetry,
    RecordDeadline,
    Observation,
    BotResults,
    HandoffDeadline,
    Candidate(Option<RuntimeEvent>),
    Command(Option<Command>),
    Bridge(Binding, crate::delegation::Request),
    BridgeDeadline,
    Task(crate::delegation::Progress),
    Watch(TaskId, Option<work::End>),
    PiIdle,
    Health,
    ReaderGap,
    Native(Option<RuntimeEvent>),
    PreviewFailed(Binding),
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    store: Store,
    id: ConversationId,
    instance: u64,
    new: Option<activation::New>,
    branch: BranchLaunch,
    registry: Weak<Registry>,
    mut commands: mpsc::Receiver<Command>,
    bot_results: Arc<tokio::sync::Notify>,
    presence: presence::Publisher,
    activity: lifecycle::Activity,
) {
    let opened_actor =
        match Actor::open(store.clone(), id, instance, new, branch, registry.clone()).await {
            Ok(actor) => actor,
            Err(error) => {
                commands.close();
                while let Some(command) = commands.recv().await {
                    match command {
                        Command::BotControl(control) => control.reject(&error),
                        Command::Join { reply, .. } => {
                            let _ = reply.send(Err(error.to_string()));
                        }
                        Command::Start {
                            reply, assignment, ..
                        } => {
                            if let Some(task) = assignment {
                                bot::finish(
                                    &store,
                                    &registry,
                                    *task,
                                    e_runtime::bot::TaskState::Failed,
                                    &error.to_string(),
                                )
                                .await;
                            }
                            reply.send_replace(Some(Err(error.to_string())));
                        }
                        _ => {}
                    }
                }
                return;
            }
        };
    // Keep the long-lived event loop out of the startup future on small Windows stacks.
    Box::pin(serve(
        opened_actor,
        commands,
        bot_results,
        presence,
        activity,
    ))
    .await;
}

async fn serve(
    mut actor: Actor,
    mut commands: mpsc::Receiver<Command>,
    bot_results: Arc<tokio::sync::Notify>,
    mut presence: presence::Publisher,
    activity: lifecycle::Activity,
) {
    let mut stop = activity.stop_signal();
    let mut publisher = actor
        .registry
        .upgrade()
        .filter(|_| actor.bot.is_none())
        .map(|registry| {
            super::activity::Publisher::new(
                registry.activity.clone(),
                actor.id.clone(),
                actor.subscriptions.stream().into(),
            )
        });
    let mut listed = actor.catalogued;
    presence.observe(actor.observation());
    let mut detached_deadline = None;
    let mut history_retry = None;
    let mut count = actor.worktree_count();
    let mut permission_changes = crate::permissions::subscribe();
    loop {
        actor.publish_observation();
        let _ = actor.publish_recovery();
        let result = actor.publish_work(&presence.work).await;
        let state = actor.activity();
        if let Some(publisher) = &mut publisher {
            if actor.catalogued || actor.assigned_target {
                publisher.alerts(actor.alert_decisions(), result);
                publisher.publish(&actor.cwd, actor.catalogued && !actor.temporary, state);
            }
        }
        if actor.catalogued && !listed {
            listed = true;
            if let Some(registry) = actor.registry.upgrade() {
                registry.catalog_changed(&actor.cwd);
            }
        }
        if presence.publish_target(actor.assignment_target(state)) {
            if let Some(registry) = actor.registry.upgrade() {
                registry.catalog_changed.send_replace(());
            }
        }
        presence.publish(
            actor
                .lease
                .is_some()
                .then(|| actor.subscriptions.presence()),
        );
        // Neither a quiet worker nor continuous progress should strand queued input.
        if actor.history_pending() {
            history_retry.get_or_insert_with(|| Instant::now() + HISTORY_RETRY);
        } else {
            history_retry = None;
        }
        let handoff_deadline = actor.scheduler.interrupt_deadline();
        actor.tasks.coordinator.suspend_receipts(
            actor.bindings.link_held(),
            &mut actor.tasks.receiver_deadline,
        );
        let receiver_deadline = actor.tasks.receiver_deadline;
        let bot_deadline = actor.bot_deadline();
        // Sample the Pi watch version before evaluating the actor's idle fence.
        let pi_fence = actor.bindings.idle().cloned().map(|mut fence| {
            fence.borrow_and_update();
            fence
        });
        let idle = !actor.subscriptions.reserved() && actor.shutdown_idle();
        if idle && actor.subscriptions.can_retire() {
            let grace = if actor.temporary {
                Duration::from_millis(250)
            } else {
                DETACHED_IDLE
            };
            detached_deadline.get_or_insert_with(|| Instant::now() + grace);
        } else {
            detached_deadline = None;
        }
        activity.report(idle, pi_fence.filter(|_| idle));
        let event = tokio::select! {
            _ = async { let _ = stop.wait_for(|stop| *stop).await; } => break,
            _ = until(detached_deadline) => Event::DetachedDeadline,
            _ = actor.subscriptions.reservation_end() => Event::ReservationEnd,
            event = actor.operations.deadline() => event,
            _ = until(actor.text.deadline()) => Event::TextDeadline,
            _ = until(actor.chunks.deadline()) => Event::FlushChunks,
            _ = until(actor.private.as_ref().and_then(private::Pending::deadline)) => Event::PrivateDeadline,
            Some(result) = actor.btw.next() => Event::Btw(result),
            _ = until(handoff_deadline) => Event::HandoffDeadline,
            _ = until(actor.history_access.deadline()) => Event::HistoryAccessDeadline,
            _ = until(history_retry) => Event::HistoryRetry,
            event = actor.bindings.next() => event,
            command = commands.recv() => Event::Command(command),
            _ = bot_results.notified() => Event::BotResults,
            _ = async {
                match actor.bot.as_ref().and_then(|bot| bot.blocked.as_ref()) {
                    Some(sender) => sender.ordinary_writable().await,
                    None => std::future::pending().await,
                }
            } => Event::BotResults,
            _ = presence.observation_requested() => Event::Observation,
            Ok(()) = actor.worktree_counts.changed() => Event::Worktrees,
            Ok(()) = permission_changes.changed() => Event::Permissions,
            _ = until(actor.tasks.admission_deadline()) => Event::BridgeDeadline,
            // A detached actor can have no other wakeup after a failed local write.
            _ = tokio::time::sleep(HISTORY_RETRY), if actor.tasks.repairing_returns() => Event::BridgeDeadline,
            _ = until(bot_deadline) => Event::BridgeDeadline,
            (binding, request) = tasks::receive(&mut actor.tasks.bridge) => Event::Bridge(binding, request),
            progress = actor.tasks.coordinator.next(receiver_deadline) => Event::Task(progress),
            (id, end) = actor.tasks.watches.next() => Event::Watch(id, end),
            Some(binding) = tool_preview::failure(&mut actor.previews) => Event::PreviewFailed(binding),
        };
        if !activity.begin() {
            break;
        }
        if matches!(
            event,
            Event::Command(_) | Event::ReservationEnd | Event::FlushChunks
        ) || actor
            .chunks
            .deadline()
            .is_some_and(|due| Instant::now() >= due)
        {
            actor.flush_chunks();
        }
        actor.update_subscriptions(SubscriptionSet::expire);
        match event {
            Event::FlushChunks => (),
            Event::PreviewFailed(binding) => {
                if actor.binding() == Some(binding) {
                    actor.preview_omission();
                }
                continue;
            }
            Event::ReservationEnd => (),
            Event::Observation => presence.observe(actor.observation()),
            Event::Btw(result) => actor.finish_btw(result).await,
            Event::Permissions => {
                if let Err(error) = actor.refresh_permissions().await {
                    let _ = actor.broadcast(Update::Failure(error.to_string()));
                }
            }
            Event::DetachedDeadline => {
                if actor.shutdown_idle()
                    && actor
                        .registry
                        .upgrade()
                        .is_none_or(|registry| registry.retire_if_detached(&actor.id))
                {
                    break;
                }
                detached_deadline = None;
                continue;
            }
            Event::Deadline | Event::SwitchDeadline if actor.workspace_trust.is_some() => {
                actor
                    .fail_workspace_trust("Cursor startup timed out; the message was not sent")
                    .await;
            }
            Event::Deadline => {
                actor
                    .retire("Timed out waiting for native readiness; nothing was sent")
                    .await
            }
            Event::SwitchDeadline => {
                actor
                    .fail_candidate("Native route confirmation timed out")
                    .await
            }
            Event::RouteControlDeadline => {
                actor.fail_route_control("Native route confirmation timed out", true)
            }
            Event::RecordDeadline => {
                if actor.record_timeout().is_err() {
                    actor.omission(Omission::Display);
                }
            }
            Event::TextDeadline => actor.expire_text(),
            Event::PrivateDeadline => actor.expire_private(),
            Event::McpDeadline => {
                if let Some(owner) = actor.operations.mcp_mut() {
                    owner.deadline = None;
                    actor.omission(Omission::Delivery);
                }
            }
            Event::NativeControlDeadline => {
                if actor
                    .control_unconfirmed("Native control settlement timed out")
                    .is_err()
                {
                    actor.omission(Omission::Display);
                }
            }
            Event::HistoryAccessDeadline => actor.expire_history_access(),
            Event::HistoryRetry => {
                history_retry = None;
                let _ = actor.reconcile_history().await;
            }
            Event::HandoffDeadline => actor.fail_handoff(
                "Source interrupt settlement timed out; target was not started",
                true,
            ),
            Event::Candidate(event) => Box::pin(actor.candidate_event(event)).await,
            Event::Command(Some(Command::SessionCreated(id))) => {
                let _ = actor.broadcast(Update::SessionCreated(id));
            }
            Event::Command(Some(Command::BotManage(request))) => {
                actor.manage_session(*request, &commands).await
            }
            Event::Command(Some(Command::BotControl(control))) => {
                actor.control_assignment(*control).await
            }
            Event::BotResults => actor.bot_results_changed(),
            Event::Command(Some(Command::Start {
                assignment,
                local_origin,
                prompt,
                title,
                route,
                reply,
            })) => {
                let result = async {
                    ensure!(
                        actor.lease.is_none() && actor.scheduler.is_empty(),
                        "Session already started"
                    );
                    if title.is_some() {
                        actor.rename(title).await?;
                    }
                    if let Some(task) = &assignment {
                        actor.reserve_lease().await?;
                        actor
                            .lease
                            .as_ref()
                            .expect("reserved target")
                            .save_assignment_target(TaskId::parse(&task.id)?)
                            .await?;
                    }
                    actor
                        .submit_independent(prompt, route, local_origin)
                        .await?;
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                match result {
                    Ok(()) => {
                        if let Some(task) = assignment {
                            actor.track_assignment(*task);
                        }
                        actor.tasks.await_start(reply);
                    }
                    Err(error) => {
                        if let Some(task) = assignment {
                            bot::finish(
                                &actor.store,
                                &actor.registry,
                                *task,
                                e_runtime::bot::TaskState::Failed,
                                &error.to_string(),
                            )
                            .await;
                        }
                        reply.send_replace(Some(Err(error.to_string())));
                        break;
                    }
                }
            }
            Event::Command(Some(Command::Join {
                client,
                selected_workspace,
                remote,
                frontend,
                cursor,
                out,
                reply,
            })) => {
                let joined = actor
                    .join(client, remote, frontend, cursor, out)
                    .await
                    .map_err(|err| err.to_string());
                let failed = joined.is_err();
                if reply.send(joined).is_err() || failed {
                    actor.update_subscriptions(|peers| peers.leave(client, failed));
                } else if let Some(workspace) = selected_workspace {
                    actor.selected_workspace =
                        Some(((client, actor.subscriptions.generation()), workspace));
                }
            }
            #[cfg(any(feature = "lan", test))]
            Event::Command(Some(Command::ReleaseRemote { link, done })) => {
                actor.update_subscriptions(|peers| peers.release(&link));
                let _ = done.send(());
            }
            Event::Command(Some(Command::Leave {
                client,
                explicit,
                attachment,
            })) => {
                if explicit
                    && actor
                        .subscriptions
                        .owner()
                        .is_some_and(|(id, _)| id == client)
                {
                    actor.invalidate_bot_grants("controller_detached");
                }
                actor.update_subscriptions(|peers| peers.leave(client, explicit));
                drop(attachment);
            }
            Event::Command(Some(Command::Message { client, message })) => {
                Box::pin(actor.message(client, message, None)).await
            }
            #[cfg(feature = "lan")]
            Event::Command(Some(Command::Files {
                client,
                message,
                files,
            })) => Box::pin(actor.message(client, message, Some(files))).await,
            #[cfg(feature = "lan")]
            Event::Command(Some(Command::Resources {
                client,
                upload,
                reply,
            })) => {
                if let Ok(owner) = actor.remote_resources(client, upload).await {
                    let _ = reply.send(owner);
                }
            }
            Event::Command(None) => break,
            Event::Bridge(binding, request) => actor.bridge_request(binding, request).await,
            Event::BridgeDeadline => {}
            Event::Watch(id, end) => actor.tasks.watches.finish(id, end),
            Event::Task(
                crate::delegation::Progress::ReceiptExpired
                | crate::delegation::Progress::ReceiverRegistrationExpired,
            ) if actor.bindings.link_held() => (),
            Event::Task(progress) => {
                let receiver_expired = matches!(
                    progress,
                    crate::delegation::Progress::ReceiverRegistrationExpired
                );
                if actor.task_progress(progress).await.is_err() {
                    if receiver_expired
                        && actor.assignment.is_some()
                        && actor.scheduler.foreground().is_none()
                    {
                        actor
                            .retire("Assignment callback receiver registration timed out")
                            .await;
                    } else {
                        let _ = actor.sync_child_decisions();
                        actor.omission(Omission::Delivery);
                    }
                }
            }
            Event::PiIdle => detached_deadline = None,
            Event::Health => {
                if actor.bindings.link_held()
                    || actor.bindings.health().is_some_and(|health| {
                        health.missing_evidence
                            || health
                                .gap
                                .is_some_and(|gap| gap != e_runtime::ObservationGap::Display)
                    })
                {
                    let _ = actor.invalidate_native_head(true).await;
                }
                if !actor.bindings.link_held() && actor.reconsider().is_err() {
                    actor.omission(Omission::Decision);
                }
            }
            Event::ReaderGap => {
                let _ = actor.invalidate_native_head(true).await;
                actor.omission(Omission::Display);
            }
            Event::Worktrees => {
                let next = actor.worktree_count();
                if count != next {
                    count = next;
                    let _ = actor.broadcast(Update::WorktreeCount(count));
                }
            }
            Event::Native(Some(event)) => {
                let preparing = actor.bindings.starting();
                if let Err(error) = actor.native(event).await {
                    if preparing && actor.workspace_trust.is_some() {
                        actor.fail_workspace_trust(&error.to_string()).await;
                    } else if preparing || actor.bindings.cleanup_unconfirmed() {
                        actor.retire(&error.to_string()).await;
                    } else {
                        actor.omission(Omission::Delivery);
                    }
                }
            }
            Event::Native(None) if actor.bindings.starting() && actor.workspace_trust.is_some() => {
                actor
                    .fail_workspace_trust(
                        "Cursor disconnected during startup; the message was not sent",
                    )
                    .await;
            }
            Event::Native(None) => {
                actor
                    .retire(e_runtime::shared_session::RecoveryState::DISCONNECTED)
                    .await
            }
        }
        actor.advance_bridge().await;
        if commands.is_empty() || bot_deadline.is_some_and(|d| Instant::now() >= d) {
            actor.advance_bot_call().await;
        }
        actor.expire_history_access();
        if (actor.bindings.switching() || actor.bindings.link_held())
            && actor.tasks.repairing_returns()
        {
            actor.reconcile_callback_writes().await;
        }
        actor.advance_assignment().await;
        actor.advance_workspace_trust().await;
        if actor.bindings.switching() && !actor.owns_switch() {
            actor
                .fail_candidate("Source binding changed while preparing the route")
                .await;
        }
        if actor.bindings.switching() || actor.bindings.link_held() {
            continue;
        }
        if let Err(_error) = async {
            actor.settle_control().await?;
            actor.advance_native_checkpoint().await;
            actor.maybe_summarize();
            actor.advance_mcp().await?;
            actor.advance_record().await?;
            if actor.scheduler.interrupt_after_steer && !actor.steering_in_flight() {
                actor.scheduler.interrupt_after_steer = false;
                if actor.status != AgentStatus::Idle {
                    match actor.act(Action::Interrupt).await {
                        Err(error) => actor.broadcast(Update::Failure(error.to_string()))?,
                        Ok(Some(_)) => actor.user_interrupt_requested(),
                        Ok(None) => (),
                    }
                }
            }
            if let Err(error) = actor.offer_task_result().await {
                if actor.assignment.is_some() || actor.bot.is_some() {
                    return Err(error);
                }
                actor.hold_returns();
                let _ = actor.broadcast(Update::Failure(format!(
                    "Callback delivery is held. Inspect pending results before sending again: {error}"
                )));
            }
            actor.offer_bot_result(&commands).await?;
            actor.dispatch_queued().await
        }
        .await
        {
            actor.omission(Omission::Delivery);
        }
        actor.advance_assignment().await;
    }
    actor
        .abandon_assignment("Service stopped before confirmed settlement")
        .await;
    drop(publisher);
    if presence.publish_target(None) {
        if let Some(registry) = actor.registry.upgrade() {
            registry.catalog_changed.send_replace(());
        }
    }
    drop(presence);
    actor.btw.stop();
    actor.stop_worker().await;
    if actor.reconcile_history().await.is_err() {
        eprintln!("Could not save a native receipt before shutdown");
    }
    while let Some(result) = actor.btw.next().await {
        actor.finish_btw(result).await;
    }
    if let Err(error) = actor.stop_tasks().await {
        eprintln!("Could not reconcile shared tasks: {error}");
    }
    if let Some(writer) = actor.previews.take() {
        writer.finish().await;
    }
    if let Some(lease) = actor.lease {
        let _ = lease.discard_if_empty().await;
    }
    if let Some(path) = actor.owned_scratch {
        if let Err(error) = actor.store.clean_scratch_workspace(path).await {
            eprintln!("Could not clean shared scratch workspace: {error}");
        }
    }
}

async fn until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn idle_changed(idle: &mut Option<watch::Receiver<bool>>) {
    if let Some(idle) = idle {
        if idle.changed().await.is_ok() {
            return;
        }
    }
    std::future::pending().await
}

async fn discover_worktree(
    cwd: &std::path::Path,
    timing: &mut Option<u64>,
) -> anyhow::Result<Option<GitCheckout>> {
    let start = Instant::now();
    let checkout = worktrees::discover(cwd).await?;
    *timing = Some(start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
    Ok(checkout)
}

fn validate_prompt(text: &str) -> anyhow::Result<()> {
    ensure!(
        !text.trim().is_empty()
            && !text.trim_start().starts_with('!')
            && text.len() <= MAX_TEXT_BYTES
            && ordinary_provider_text(text).len() <= MAX_TEXT_BYTES,
        "Send a bounded ordinary text prompt"
    );
    Ok(())
}

impl Actor {
    async fn open(
        store: Store,
        id: ConversationId,
        instance: u64,
        new: Option<activation::New>,
        branch: BranchLaunch,
        registry: Weak<Registry>,
    ) -> anyhow::Result<Self> {
        let bot = if new.is_none() && store.bot(id.clone()).await?.is_some() {
            Some(bot::Coordinator::default())
        } else {
            None
        };
        let assigned_target =
            new.is_none() && bot.is_none() && store.bot_task_for(id.clone()).await?.is_some();
        let mut owned_scratch = None;
        let mut temporary = false;
        let mut pi_approval = branch.pi_approval;
        let mut worktree_discovery_us = None;
        let (
            lease,
            backend,
            cwd,
            checkout,
            previous_workspace,
            executable,
            route,
            title,
            seed_draft,
        ) = if let Some(new) = new {
            let cwd = match new.cwd {
                Some(path) => path,
                None => {
                    let path = store.create_scratch_workspace().await?;
                    owned_scratch = Some(path.clone());
                    path
                }
            };
            ensure!(
                cwd.is_absolute() && cwd.is_dir(),
                "The workspace must be an existing absolute directory"
            );
            store.check_ordinary_workspace(cwd.clone()).await?;
            if let Some(approve) = new.project_approval {
                pi_approval = Some((cwd.canonicalize()?, approve));
            }
            let checkout =
                if owned_scratch.is_some() || store.is_scratch_workspace(cwd.clone()).await? {
                    None
                } else {
                    discover_worktree(&cwd, &mut worktree_discovery_us).await?
                };
            (
                None,
                new.backend,
                cwd,
                checkout,
                None,
                new.executable.map(|path| (new.backend, path)),
                new.route,
                DEFAULT_CONVERSATION_TITLE.to_owned(),
                None,
            )
        } else {
            let lease = store.acquire(id.clone()).await?;
            temporary = lease.temporary().await?;
            let mut info = lease.info().await?;
            let draft = lease.draft().await?;
            let decoded: Option<SavedDraft> =
                draft.as_deref().map(serde_json::from_str).transpose()?;
            let selected: Option<Route> = lease
                .shared_route()
                .await?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            let bindings = lease.bindings().await?;
            let legacy_backend = decoded
                .as_ref()
                .map(|draft| draft.agent.as_str())
                .or_else(|| {
                    bindings
                        .iter()
                        .find(|binding| Some(&binding.id) == info.active_binding.as_ref())
                        .map(|binding| binding.agent_instance.as_str())
                });
            let backend = selected
                .as_ref()
                .map(|route| route.backend)
                .or_else(|| legacy_backend.and_then(BackendId::from_name))
                .context("The saved conversation has no recognized backend")?;
            let route = match selected {
                Some(route) => route.model,
                None => decoded.and_then(|draft| {
                    draft.route.map(|route| ModelSelection {
                        provider: route.provider,
                        model: route.model,
                        reasoning_effort: route.effort,
                    })
                }),
            };
            lease.recover_tasks().await?;
            if !temporary
                && info.checkout.is_none()
                && !store.is_scratch_workspace(info.workspace.clone()).await?
            {
                if let Some(checkout) =
                    discover_worktree(&info.workspace, &mut worktree_discovery_us).await?
                {
                    lease.remember_project(&checkout).await?;
                    info.checkout = Some(checkout);
                }
            }
            (
                Some(lease),
                backend,
                info.workspace,
                info.checkout,
                info.previous_workspace,
                branch.executable,
                route,
                info.title,
                draft,
            )
        };
        let bindings = bindings::Bindings::open(lease.as_ref()).await?;
        let dsh_recovery: recovery::DshRecovery =
            if backend == BackendId::Dsh && bindings.awaiting_send() {
                Box::new(recovery::Held)
            } else {
                Box::new(recovery::Normal)
            };
        if let Some(lease) = &lease {
            lease.interrupt_orphaned_btw().await?;
        }
        let (initial_history, initial_before) = page(lease.as_ref(), None).await?;
        let worktree_counts = store.tracking.subscribe();
        store.refresh_worktrees(&id);
        let mut actor = Self {
            policy: crate::permissions::Policy::session(id.as_str()),
            review: None,
            worktree_counts,
            store,
            prompts: registry
                .upgrade()
                .and_then(|r| r.prompts.get().cloned())
                .unwrap_or_default(),
            compacted_binding: None,
            applied_prompts: Default::default(),
            memory: Default::default(),
            preparing_prompts: Default::default(),
            registry,
            id,
            instance,
            epoch: 0,
            owned_scratch,
            temporary,
            pi_approval,
            operation: 0,
            batch_sequence: 0,
            private: None,
            stop_attempt: None,
            text: text::Jobs::load(lease.as_ref()).await?,
            btw: btw::Jobs::default(),
            native_compaction: None,
            history_access: Default::default(),
            resources: Default::default(),
            catalogued: lease.is_some(),
            lease,
            backend,
            cwd,
            checkout,
            previous_workspace,
            executable,
            using_backend_default: route.is_none(),
            using_assignment_default: false,
            using_explicit_acp_effort: false,
            send_model: route,
            scheduler: Scheduler::default(),
            operations: Operations::default(),
            title,
            seed_draft,
            worktree_discovery_us,
            bindings,
            selected_workspace: None,
            workspace_trust: None,
            steering: false,
            native_children_unverified: false,
            dsh_recovery,
            reported_recovery: None,
            observer: Default::default(),
            log: None,
            retired_history: None,
            status: AgentStatus::Idle,
            live_model: None,
            models: Vec::new(),
            approval: None,
            question: None,
            follow_up_question: None,
            pi_decision_ids: HashSet::new(),
            previews: None,
            subscriptions: SubscriptionSet::new(
                ConversationId::random()?.as_str().to_owned(),
                initial_history,
                initial_before,
            ),
            live: LiveState::default(),
            chunks: Default::default(),
            tasks: Tasks::default(),
            work: work::Work::default(),
            bot,
            assigned_target,
            assignment: None,
            last_assignment: None,
            last_intervention: None,
            assignment_input: None,
            management: None,
        };
        actor.restore_returns().await?;
        Ok(actor)
    }

    fn mark_intervention(&mut self) {
        self.last_intervention = Some(Instant::now());
        self.management = None;
    }

    fn update_subscriptions<T>(&mut self, apply: impl FnOnce(&mut SubscriptionSet) -> T) -> T {
        let owner = self.subscriptions.owner();
        let view = self.assignment_view();
        let controller = self.bot_controller();
        let result = apply(&mut self.subscriptions);
        let overflow = self.subscriptions.take_overflow();
        if overflow > 0 {
            if let Some(registry) = self.registry.upgrade() {
                registry.log_subscription_overflow(self.backend, overflow);
            }
        }
        if self.subscriptions.owner() != owner {
            self.mark_intervention();
            self.assignment_input = None;
            self.bot_controller_changed(controller);
            self.operations.controller_changed();
            self.invalidate_private("Controller changed");
            self.invalidate_answer(false);
            if self.subscriptions.owner().is_none() {
                self.preserve_assignment_view(view);
            }
        }
        result
    }

    fn worktree_count(&self) -> u32 {
        self.worktree_counts
            .borrow()
            .get(self.id.as_str())
            .copied()
            .unwrap_or(0)
    }

    async fn join(
        &mut self,
        client: u64,
        remote: Option<Remote>,
        frontend: Option<LocalFrontend>,
        cursor: Option<Cursor>,
        out: mpsc::Sender<Wire>,
    ) -> anyhow::Result<super::Joined> {
        use subscriptions::{Join, Start};
        if let Some(visitor) = &remote {
            ensure!(
                self.backend != BackendId::Omp || !visitor.creating,
                "OMP requires local control"
            );
            ensure!(
                self.bot.is_none() && !self.temporary && visitor.scope.workspace == self.cwd,
                "Workspace unavailable"
            );
            visitor.scope.check(None).await?;
            self.restore_prompt_boundaries().await?;
            if visitor.creating {
                visitor.scope.created(self.id.as_str())?;
            }
        }
        let view = self.assignment_view();
        let returning = frontend
            .as_ref()
            .is_some_and(|f| self.returning_bot_controller(f));
        let Join {
            stream,
            sequence,
            replay_through,
            control,
            start,
        } = self.update_subscriptions(|peers| {
            peers.prepare(client, cursor.as_ref(), remote.as_ref(), returning)
        })?;
        let reviewing = self.approval.is_some() || self.history_access.reviewing();
        let (before, mode, binding, mut initial) = match start {
            Start::Resume { before } => {
                let before = match (before, &self.lease) {
                    (Some(sequence), Some(lease)) => {
                        let before =
                            Watermark::from_sequence(sequence).context("Invalid history cursor")?;
                        ensure!(
                            before <= lease.watermark().await?,
                            "History cursor exceeds durable records"
                        );
                        Some(before)
                    }
                    (Some(_), None) => anyhow::bail!("Invalid history cursor"),
                    (None, _) => None,
                };
                (before, AttachMode::Resume, None, Vec::new())
            }
            Start::Initial { history, before } => {
                (before, AttachMode::Initial, None, vec![history])
            }
            Start::Snapshot => {
                let durable = match &self.lease {
                    Some(lease) => lease.watermark().await?,
                    None => Watermark::default(),
                };
                let (mut history, before) = page(self.lease.as_ref(), None).await?;
                if let Some(notice) = self
                    .scheduler
                    .head()
                    .and_then(|head| head.display.as_ref()?.notice.as_ref())
                {
                    if let Some(ServerMessage::History { entries, .. }) = Arc::get_mut(&mut history)
                    {
                        entries.retain(|entry| entry.sequence != notice.sequence);
                    }
                }
                let mut state = self.live.events(
                    reviewing,
                    self.question.is_some() || self.follow_up_question.is_some(),
                );
                state.push(Arc::new(ServerMessage::SnapshotEvent {
                    event: self.recovery_state().event(),
                }));
                let health = self.observation_status();
                if health != e_runtime::shared_session::ObservationStatus::Clear {
                    state.push(Arc::new(ServerMessage::SnapshotEvent {
                        event: health.event(),
                    }));
                }
                if !self.tasks.decisions.is_empty() {
                    let children = ServerMessage::SnapshotChildDecisions {
                        decisions: self.tasks.decisions.clone(),
                    };
                    measure(&children)?;
                    state.push(Arc::new(children));
                }
                let child_tasks = self.tasks.snapshot();
                if !child_tasks.is_empty() || self.tasks.callbacks_paused {
                    let tasks = ServerMessage::SnapshotChildTasks {
                        tasks: child_tasks,
                        callbacks_paused: self.tasks.callbacks_paused,
                    };
                    measure(&tasks)?;
                    state.push(Arc::new(tasks));
                }
                if !self.scheduler.is_empty() {
                    let queue = ServerMessage::SnapshotSubmissions {
                        entries: self.submission_projection(),
                    };
                    measure(&queue)?;
                    state.push(Arc::new(queue));
                }
                ensure!(
                    state.len() <= e_runtime::shared_session::MAX_SNAPSHOT_FRAMES,
                    "snapshot exceeds session frame count"
                );
                let mode = AttachMode::Snapshot {
                    durable_through: durable.sequence(),
                    state_events: state.len(),
                };
                let mut initial = vec![history];
                initial.extend(state);
                (before, mode, self.binding(), initial)
            }
        };
        let attached = ServerMessage::Attached {
            conversation: self.id.as_str().into(),
            backend: self.backend,
            route: self.send_model.clone(),
            cwd: self.cwd.clone(),
            title: self.title.clone(),
            seed_draft: if remote.is_none() && cursor.is_none() {
                self.seed_draft.clone()
            } else {
                None
            },
            stream,
            mode,
            sequence,
            replay_through,
            control,
            binding,
            before: before.map(Watermark::sequence),
            worktree_discovery_us: if remote.is_none() {
                self.worktree_discovery_us.take()
            } else {
                None
            },
            worktree_count: self.worktree_count(),
            permissions: crate::permissions::current(self.id.as_str()),
        };
        measure(&attached)?;
        initial.insert(0, Arc::new(attached));
        let approval = self.live.pending_approval().filter(|_| reviewing);
        self.subscriptions.replay(
            client,
            sequence,
            approval,
            &self.tasks.decisions,
            &mut initial,
        );
        if control.controller {
            if let Some(registration) = &frontend {
                self.prompts.publish(&registration.registration)?;
            }
        }
        let visitor = remote.as_ref().map(|_| self.resources.clone());
        self.subscriptions
            .register(client, remote, frontend, out, before);
        if control.controller && visitor.is_none() {
            self.preserve_assignment_view(view);
            self.revalidate_bot_controller(client);
        }
        Ok(super::Joined { initial, visitor })
    }

    fn broadcast(&mut self, update: Update) -> anyhow::Result<()> {
        if let Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) = update {
            if self.chunks.append(&record) {
                if self.chunks.full() {
                    self.flush_chunks();
                }
                return Ok(());
            }
            self.flush_chunks();
            if chunks::eligible(&record) {
                self.chunks.start(record);
                return Ok(());
            }
            return self.publish_update(chunks::update(record));
        }
        self.flush_chunks();
        self.publish_update(update)
    }

    fn flush_chunks(&mut self) {
        if let Some(record) = self.chunks.take() {
            // Timeline updates use the optional display failure path in publish_update.
            let _ = self.publish_update(chunks::update(record));
        }
    }

    fn publish_update(&mut self, update: Update) -> anyhow::Result<()> {
        #[cfg(feature = "acceptance")]
        match &update {
            Update::Failure(_) => crate::acceptance::voxel("failure", ()),
            Update::Notice(_) | Update::ContextRecovery(_) => {
                crate::acceptance::voxel("notice", ())
            }
            Update::Permissions(p) => crate::acceptance::voxel("permissions", p),
            Update::Route(r) => crate::acceptance::voxel("route", (self.binding(), r)),
            Update::Binding(b) => crate::acceptance::voxel("binding", b),
            Update::SubmissionEcho { submission, .. } => {
                crate::acceptance::voxel("submission_echo", submission)
            }
            Update::ChildDecisions(d) if !d.is_empty() => {
                crate::acceptance::voxel("decision", "child")
            }
            _ => (),
        }
        if self.catalogued && matches!(update, Update::Title(_)) {
            if let Some(registry) = self.registry.upgrade() {
                registry.catalog_changed(&self.cwd);
            }
        }
        // A dropped display frame can still change the native context.
        self.live.context.observe(&update);
        let optional = matches!(
            &update,
            Update::Agent(AgentEvent::Timeline(_) | AgentEvent::Catalog(_))
        );
        let (wire, size) = match self.update_subscriptions(|peers| peers.broadcast(update)) {
            Err(_) if optional => {
                self.omission(Omission::Display);
                return Ok(());
            }
            result => result?,
        };
        if let ServerMessage::Update { update, .. } = wire.as_ref() {
            self.live.observe(self.backend, update, size);
        }
        Ok(())
    }

    fn direct(&mut self, client: u64, message: Wire) {
        self.flush_chunks();
        #[cfg(feature = "acceptance")]
        match message.as_ref() {
            ServerMessage::WorkspaceTrustRequired { .. } => {
                crate::acceptance::voxel("decision", "cursor_trust")
            }
            ServerMessage::WithdrawalRequired { .. } => {
                crate::acceptance::voxel("decision", "withdrawal")
            }
            ServerMessage::Error { .. } | ServerMessage::Reply { error: Some(_), .. } => {
                crate::acceptance::voxel("private_error", ())
            }
            _ => (),
        }
        self.update_subscriptions(|peers| peers.direct(client, message));
    }

    async fn message(
        &mut self,
        client: u64,
        message: ClientMessage,
        files: Option<anyhow::Result<crate::remote_resources::PendingSubmission>>,
    ) {
        match message {
            ClientMessage::Act {
                generation,
                id,
                binding,
                mut action,
            } => {
                let mut private_reply = None;
                let mut pending = false;
                let result = async {
                    self.subscriptions.fence(client, id, generation)?;
                    ensure!(
                        self.subscriptions.owns(client, generation),
                        "Observer cannot modify this conversation"
                    );
                    ensure!(binding == self.binding(), "Stale native binding");
                    if let Some(scope) = self.subscriptions.scope(client) {
                        ensure!(
                            self.permits_remote(&action),
                            "Action unavailable to remote controllers"
                        );
                        match &mut action {
                            Action::Submit { route, .. } => {
                                *route = scope.catalog.route(route).await?
                            }
                            Action::AnswerQuestions { session_id, .. }
                            | Action::CancelQuestions { session_id, .. } => {
                                let native = self
                                    .log
                                    .as_ref()
                                    .map(LiveTranscript::session)
                                    .filter(|id| {
                                        super::remote::projected_session_id(id) == *session_id
                                    })
                                    .context(reviews::STALE_QUESTION)?;
                                *session_id = native.to_owned();
                            }
                            _ => (),
                        }
                        scope.check(None).await?;
                        ensure!(
                            self.subscriptions.owns_live(client, generation),
                            "Remote link closed"
                        );
                    }
                    if matches!(&action, Action::SwitchWorkspace { selector } if selector.is_empty()) {
                        self.store.refresh_worktrees(&self.id);
                        return Ok(());
                    }
                    if let Action::StopAssignment { task } = &action {
                        self.check_assignment_stop(task)?;
                        if self.waiting_on_assignment_children() {
                            self.mark_intervention();
                            self.user_interrupt_requested();
                            return Ok(());
                        }
                        action = Action::Interrupt;
                    }
                    let edited = match &action {
                        Action::EditQueuedPrompt { submission, .. } => Some(*submission),
                        _ => None,
                    };
                    let intervention = !matches!(action, Action::BranchChoices);
                    let takeover = matches!(
                        action,
                        Action::Submit { .. }
                            | Action::SubmitRecord { .. }
                            | Action::EditQueuedPrompt { .. }
                            | Action::RemoveQueuedPrompt { .. }
                            | Action::CancelQueuedPrompt { .. }
                            | Action::WithdrawAfterTurn { .. }
                            | Action::WithdrawAsap { .. }
                    );
                    if !matches!(
                        action,
                        Action::Submit { .. }
                            | Action::SubmitRecord { .. }
                            | Action::EditQueuedPrompt { .. }
                            | Action::RemoveQueuedPrompt { .. }
                            | Action::CancelQueuedPrompt { .. }
                            | Action::WithdrawAsap { .. }
                            | Action::WithdrawAfterTurn { .. }
                            | Action::DiscardCallback { .. }
                            | Action::DecideWorkspaceTrust { .. }
                            | Action::ForceEnd
                            | Action::StopAll
                            | Action::StopMain
                            | Action::SavePrompts { .. }
                            | Action::SetPermissionLevel { .. }
                            | Action::SetSessionPermission { .. }
                    ) {
                        ensure!(
                            !self.bindings.switching() && self.operations.route().is_none(),
                            "Wait for native route preparation"
                        );
                    }
                    let action_result = match action {
                        Action::DecideApproval { key, decision }
                            if key.request_id.starts_with(HISTORY_REVIEW_PREFIX) =>
                        {
                            self.decide_history_access(key, decision).await
                        }
                        Action::SavePrompts { edit } => {
                            let kind = self
                                .subscriptions
                                .frontend()
                                .context("No active frontend registration")?;
                            self.prompts.clone().save(kind, edit).await
                        }
                        Action::SetPermissionLevel { level } => {
                            crate::permissions::save(None, Some(level))
                        }
                        Action::SetSessionPermission { level } => {
                            crate::permissions::save(Some(self.id.as_str()), level)
                        }
                        Action::Rename { title } => self.rename(title).await,
                        Action::Btw { question } => self.start_btw(question).await,
                        Action::Submit {
                            text,
                            route,
                            delivery,
                        } => {
                            if let Some(files) = files {
                                self.submit_files(files?, (client, generation), route, delivery)
                                    .await?;
                            } else {
                                self.submit_ordinary(
                                    Some((client, generation)),
                                    text,
                                    route,
                                    delivery,
                                )
                                .await?;
                            }
                            Ok(())
                        }
                        Action::AnswerQuestions {
                            session_id,
                            request_id,
                            answers,
                        } if self.matches_follow_up(&session_id, &request_id) => {
                            self.answer_follow_up((client, generation), answers).await
                        }
                        Action::DecideWorkspaceTrust { key, trust } => {
                            self.decide_workspace_trust((client, generation), key, trust)
                                .await
                        }
                        Action::SubmitRecord {
                            text,
                            state,
                            restore_route,
                            delivery,
                        } => self.submit_record(text, state, restore_route, delivery),
                        Action::EditQueuedPrompt {
                            submission,
                            expected,
                            text,
                        } => {
                            self.edit_submission(client, submission, expected, text)
                                .await
                        }
                        Action::RemoveQueuedPrompt {
                            submission,
                            expected,
                        } => {
                            let expected = if self.subscriptions.scope(client).is_some() {
                                let current = self
                                    .scheduler
                                    .ordinary(submission)
                                    .context("missing queued prompt")?;
                                ensure!(
                                    super::remote::projected_prompt(
                                        &current.text,
                                        self.resources.get()
                                    ) == expected,
                                    "queue entry changed"
                                );
                                current.text.clone()
                            } else {
                                expected
                            };
                            self.scheduler.remove_waiting(submission, &expected)?;
                            self.publish_queue()
                        }
                        Action::WithdrawAfterTurn { submission } => {
                            self.scheduler
                                .target(submission, PromptDelivery::AfterTurn)?;
                            self.cancel_submission(submission).await
                        }
                        Action::WithdrawAsap {
                            submission,
                            confirmation,
                        } => {
                            self.scheduler.target(submission, PromptDelivery::Asap)?;
                            if self.scheduler.foreground().is_some()
                                && self.scheduler.steer().is_some()
                                && self.scheduler.head().is_some_and(|h| h.id == submission)
                            {
                                self.withdraw((client, generation), id, submission, confirmation)?;
                                pending = true;
                                Ok(())
                            } else {
                                ensure!(
                                    confirmation.is_none(),
                                    "Steering queue changed. Confirm again."
                                );
                                self.cancel_submission(submission).await
                            }
                        }
                        Action::CancelQueuedPrompt { submission } => {
                            ensure!(
                                !self
                                    .scheduler
                                    .head()
                                    .is_some_and(|head| head.id == submission
                                        && self.scheduler.steer().is_some()),
                                "No matching cancellable submission"
                            );
                            self.cancel_submission(submission).await
                        }
                        Action::StopAll => self.stop_all().await,
                        Action::ForceEnd => self.force_end().await,
                        Action::Interrupt | Action::StopMain => {
                            // No native event can release a callback until this actor action returns.
                            let stopping = matches!(action, Action::StopMain);
                            let interrupt = self.act(action).await;
                            if matches!(interrupt, Ok(Some(_)))
                                || (stopping
                                    && interrupt.is_ok()
                                    && self.waiting_on_assignment_children())
                            {
                                self.user_interrupt_requested();
                            }
                            // Send first: candidate shutdown can wait or fail. Still discard
                            // queued input if the active worker rejected interruption.
                            let cleanup = if stopping {
                                self.discard_main_input().await
                            } else {
                                Ok(())
                            };
                            if interrupt?.is_some()
                                && (self.tasks.has_callback_work() || self.bot_has_work().await?)
                            {
                                self.set_callbacks_paused(true)?;
                            }
                            cleanup
                        }
                        Action::NativeControl { control } => {
                            self.native_control((client, generation), id, control)
                                .await?;
                            pending = true;
                            Ok(())
                        }
                        Action::Mcp { request } => self.mcp_request(client, request).await,
                        Action::AcquireLocalShell => {
                            self.require_no_local_shell()?;
                            ensure!(
                                !self.bindings.starting(),
                                "Wait for native startup to settle"
                            );
                            self.operations.acquire_shell(client, generation, id)
                        }
                        Action::BranchChoices => {
                            private_reply = Some(self.branch_choices(id).await?);
                            Ok(())
                        }
                        Action::Branch { point } => {
                            private_reply = Some(self.branch(id, point).await?);
                            Ok(())
                        }
                        Action::SwitchWorkspace { selector } => {
                            self.require_no_local_shell()?;
                            self.switch_workspace(&selector).await
                        }
                        action => self.act(action).await.map(|_| ()),
                    };
                    if intervention && action_result.is_ok() {
                        self.mark_intervention();
                        if takeover {
                            self.intervene_assignment(edited).await;
                        }
                    }
                    action_result
                }
                .await;
                if pending {
                    return;
                }
                if let Some(reply) = private_reply {
                    self.direct(client, Arc::new(reply));
                } else {
                    self.reply(client, id, result.err().map(|error| error.to_string()));
                }
            }
            ClientMessage::TakeControl { generation, id } => {
                let result = self
                    .subscriptions
                    .fence(client, id, generation)
                    .and_then(|()| self.require_no_local_shell())
                    .and_then(|()| {
                        ensure!(
                            self.backend != BackendId::Omp || !self.subscriptions.remote(client),
                            "OMP requires local control"
                        );
                        if let Some(registration) = self.subscriptions.registration(client) {
                            self.prompts.publish(registration)?;
                        }
                        self.update_subscriptions(|peers| peers.take_control(client))?;
                        self.invalidate_bot_grants("controller_takeover");
                        Ok(())
                    });
                self.direct(
                    client,
                    Arc::new(ServerMessage::Reply {
                        id,
                        error: result.err().map(|error| error.to_string()),
                    }),
                );
            }
            ClientMessage::SvgPalette { palette } => {
                self.subscriptions.set_svg_palette(client, palette);
            }
            ClientMessage::AssignmentInput {
                generation,
                pending,
            } => {
                if self.bot.is_none()
                    && !self.subscriptions.remote(client)
                    && self.subscriptions.owns_live(client, generation)
                {
                    let previous = self.assignment_input.replace(pending);
                    if previous.unwrap_or(false) != pending {
                        self.mark_intervention();
                    }
                }
            }
            ClientMessage::ReleaseLocalShell { generation, hold } => {
                self.operations.release_shell(client, generation, hold);
            }
            ClientMessage::Older { before } => {
                let Some(cursor) = self.subscriptions.older(client, before) else {
                    return;
                };
                match page(self.lease.as_ref(), Some(cursor)).await {
                    Ok((message, next)) => {
                        self.update_subscriptions(|peers| peers.deliver_page(client, message, next))
                    }
                    Err(error) => self.direct(
                        client,
                        Arc::new(ServerMessage::HistoryUnavailable {
                            before,
                            busy: matches!(
                                error.downcast_ref::<crate::storage::Error>(),
                                Some(crate::storage::Error::Busy)
                            ),
                        }),
                    ),
                }
            }
            _ => (),
        }
    }

    fn require_no_local_shell(&self) -> anyhow::Result<()> {
        self.facts().check(Operation::Enqueue)?;
        Ok(())
    }

    fn binding(&self) -> Option<Binding> {
        self.log
            .as_ref()
            .and_then(|_| self.bindings.worker().map(RuntimeHandle::binding))
    }

    fn reply(&mut self, client: u64, id: u64, error: Option<String>) {
        self.direct(client, Arc::new(ServerMessage::Reply { id, error }));
    }

    fn owns_prompt(&self, operation: Option<OperationId>) -> bool {
        operation.is_some() && self.scheduler.prompt() == operation
    }

    fn verified_idle(&self) -> bool {
        self.facts().check(Operation::Idle).is_ok()
    }

    fn shutdown_idle(&self) -> bool {
        !self.history_holds_shutdown()
            && self.btw.is_empty()
            && self.facts().check(Operation::Shutdown).is_ok()
    }

    async fn cache_live_models(&self) {
        if matches!(self.backend, BackendId::Claude | BackendId::Cursor) && !self.models.is_empty()
        {
            let _ = self
                .store
                .save_detached_model_catalog(self.backend, &self.models)
                .await;
        }
    }

    fn executable_for(&self, backend: BackendId) -> Option<PathBuf> {
        self.executable
            .as_ref()
            .filter(|(owner, _)| *owner == backend)
            .map(|(_, path)| path.clone())
    }

    async fn switch_workspace(&mut self, selector: &str) -> anyhow::Result<()> {
        ensure!(selector.len() <= 4096, "Worktree selector is too long");
        let project = &self
            .checkout
            .as_ref()
            .context("This conversation has no saved Git project")?
            .project;
        self.store.refresh_worktrees(&self.id);
        let target = worktrees::resolve(project, selector).await?;
        if worktrees::same_path(&self.cwd, &target) {
            return Ok(());
        }
        let unsettled = match &self.lease {
            Some(lease) => {
                !lease.unsettled(None).await?.is_empty() || lease.has_unsettled_tasks().await?
            }
            None => false,
        };
        self.facts().check(Operation::Worktree {
            unsettled: unsettled || self.retired_history.is_some(),
        })?;
        if let Some(lease) = &self.lease {
            lease.switch_workspace(&self.cwd, &target).await?;
        }
        self.stop_worker().await;
        self.tasks.coordinator.retire_parent();
        self.pi_approval = None;
        self.log = None;
        self.live_model = None;
        self.status = AgentStatus::Idle;
        self.pi_decision_ids.clear();
        self.update_subscriptions(SubscriptionSet::workspace_changed);
        self.resources = Default::default();
        self.previous_workspace = Some(std::mem::replace(&mut self.cwd, target.clone()));
        self.memory = Default::default();
        self.checkout.as_mut().expect("validated checkout").root = target.clone();
        self.broadcast(Update::Binding(None))?;
        self.broadcast(Update::Workspace(target))?;
        self.broadcast(Update::Route(Route {
            backend: self.backend,
            model: self.send_model.clone(),
        }))
    }

    fn antigravity_work_unconfirmed(&self) -> bool {
        self.backend == BackendId::Antigravity && self.live.settlement_unconfirmed()
    }

    fn can_interrupt_before_echo(&self) -> bool {
        self.scheduler.only_dispatched_prompt()
    }

    async fn stop_all(&mut self) -> anyhow::Result<()> {
        let retirement = self
            .retire_bot_scope(crate::storage::BotRetirement::StopAll)
            .await;
        self.invalidate_private("Stopped all work");
        self.withdraw_history_access("cancelled");
        if self.scheduler.discard_waiting_tail() {
            self.publish_queue()?;
        }
        if self.waiting_on_assignment_children() {
            self.user_interrupt_requested();
        }
        self.bindings.stop_unreachable();
        let children = self.stop_children().await.and(retirement);
        if let Some(control) = self.operations.route_mut() {
            let waiting = control.submission.take().or_else(|| {
                self.scheduler
                    .head()
                    .filter(|head| self.scheduler.editable(head.id))
                    .map(|head| head.id)
            });
            if let Some(id) = waiting {
                self.scheduler.remove(id);
                self.broadcast(Update::Agent(AgentEvent::Session(
                    SessionEvent::ControlPending(true),
                )))?;
                self.publish_queue()?;
            }
            return children;
        }
        if let Some(head) = self
            .scheduler
            .head()
            .filter(|_| self.operations.record().is_none())
        {
            if !self.scheduler.retain_on_stop() {
                self.cancel_submission(head.id).await?;
            }
        }
        if self.steering_in_flight() {
            self.scheduler.interrupt_after_steer = true;
            return children;
        }
        if self.scheduler.interrupt_operation().is_some() {
            return children;
        }
        let interrupt = self.status != AgentStatus::Idle
            || self.can_interrupt_before_echo()
            || self.antigravity_work_unconfirmed()
            || self.operations.record().is_some()
            || self.operations.control().is_some();
        if interrupt && self.act(Action::Interrupt).await?.is_some() {
            self.user_interrupt_requested();
        }
        children
    }

    async fn act(&mut self, action: Action) -> anyhow::Result<Option<OperationId>> {
        let request = match action {
            Action::StopAll
            | Action::StopAssignment { .. }
            | Action::ForceEnd
            | Action::SavePrompts { .. }
            | Action::SetPermissionLevel { .. }
            | Action::SetSessionPermission { .. }
            | Action::Rename { .. }
            | Action::Btw { .. }
            | Action::AcquireLocalShell
            | Action::Branch { .. }
            | Action::BranchChoices
            | Action::Mcp { .. }
            | Action::Submit { .. }
            | Action::SubmitRecord { .. }
            | Action::DecideWorkspaceTrust { .. }
            | Action::EditQueuedPrompt { .. }
            | Action::RemoveQueuedPrompt { .. }
            | Action::CancelQueuedPrompt { .. }
            | Action::WithdrawAsap { .. }
            | Action::WithdrawAfterTurn { .. }
            | Action::SwitchWorkspace { .. } => {
                unreachable!("handled by the session owner")
            }
            Action::NativeControl { .. } => unreachable!("private control owner"),
            Action::DelegateCodex { brief } => {
                ensure!(
                    self.backend == BackendId::Codex,
                    "This action is unsupported without a Codex parent"
                );
                self.start_child("codex", brief).await?;
                return Ok(None);
            }
            Action::Delegate { agent, brief } => {
                ensure!(
                    matches!(self.backend, BackendId::Pi | BackendId::Codex),
                    "Controller delegation is unsupported for this parent"
                );
                self.start_child(&agent, brief).await?;
                return Ok(None);
            }
            Action::CancelChild { task } => {
                self.cancel_child(&task).await?;
                return Ok(None);
            }
            Action::DiscardCallback { task } => {
                self.discard_queued_callback(&task).await?;
                return Ok(None);
            }
            Action::ResumeCallbacks => {
                ensure!(
                    self.tasks.callbacks_paused,
                    "Background wake-ups are not paused"
                );
                self.set_callbacks_paused(false)?;
                return Ok(None);
            }
            Action::DismissTask { task } => {
                self.lease
                    .as_ref()
                    .context("No saved application tasks")?
                    .dismiss_task(TaskId::parse(&task)?)
                    .await?;
                return Ok(None);
            }
            Action::RespondToChild { task, response } => {
                self.answer_child(&task, response)?;
                return Ok(None);
            }
            Action::Interrupt | Action::StopMain => {
                let stopping = matches!(action, Action::StopMain);
                self.invalidate_private("Native action interrupted");
                self.invalidate_answer(true);
                self.withdraw_history_access("cancelled");
                if self.bindings.stop_unreachable() {
                    let operation = self.next_operation()?;
                    self.stop_attempt = Some(operation);
                    return Ok(Some(operation));
                }
                if stopping
                    && (self.scheduler.interrupt_operation().is_some()
                        || self.operations.cancellation().is_some())
                {
                    return Ok(None);
                }
                ensure!(
                    self.operations.mcp().is_none(),
                    "Close or cancel the MCP operation before interrupting"
                );
                if self.operations.record().is_some() {
                    self.cancel_record().await?;
                    return Ok(None);
                }
                if self.operations.control().is_some() {
                    self.reconcile_control().await?;
                    return Ok(None);
                }
                ensure!(
                    (stopping || !self.steering_in_flight())
                        && self.scheduler.interrupt_operation().is_none(),
                    "Wait for outstanding native input or interruption"
                );
                let in_flight = self.steering_in_flight() || self.scheduler.prompt().is_some();
                if stopping
                    && !in_flight
                    && self.status == AgentStatus::Idle
                    && !self.antigravity_work_unconfirmed()
                {
                    return Ok(None);
                }
                if self.backend == BackendId::Dsh {
                    ensure!(
                        self.operations.cancellation().is_none(),
                        "ACP cancellation is already pending"
                    );
                    ensure!(
                        stopping
                            || self.can_interrupt_before_echo()
                            || self.status != AgentStatus::Idle,
                        "No active native work to interrupt"
                    );
                    let operation = self.dispatch(AgentRequest::Interrupt).await?;
                    self.operations
                        .start(Barrier::Cancellation(AcpCancellation::Requested))?;
                    return Ok(Some(operation));
                }
                if self.antigravity_work_unconfirmed()
                    && (self.scheduler.is_empty() || (stopping && !in_flight))
                {
                    self.stop_unsettled_antigravity().await?;
                    return Ok(None);
                }
                let before_echo = self.can_interrupt_before_echo() || (stopping && in_flight);
                ensure!(
                    stopping || self.scheduler.is_empty() || before_echo,
                    "Cancel waiting prompts before interrupting; use Force End if native work remains held"
                );
                ensure!(
                    before_echo || self.status != AgentStatus::Idle,
                    "No active native work to interrupt"
                );
                AgentRequest::Interrupt
            }
            Action::DecideApproval { key, decision } => {
                ensure!(
                    self.operations.cancellation().is_none()
                        && self.approval.as_ref() == Some(&key)
                        && self.binding() == Some(key.binding),
                    reviews::STALE_APPROVAL
                );
                self.reply_decision(AgentRequest::DecideApproval { key, decision }, false)?;
                return Ok(None);
            }
            Action::AnswerConfirmation {
                session_id,
                request_id,
                allow,
            } => {
                ensure!(
                    self.matches_session(&session_id)
                        && self
                            .approval
                            .as_ref()
                            .is_some_and(|key| key.request_id == request_id
                                && self.binding() == Some(key.binding)),
                    reviews::STALE_CONFIRMATION
                );
                self.reply_decision(
                    AgentRequest::ApprovalAnswer {
                        id: request_id,
                        allow,
                    },
                    false,
                )?;
                return Ok(None);
            }
            Action::AnswerQuestions {
                session_id,
                request_id,
                answers,
            } => {
                let questions = self.pending_questions(&session_id, &request_id)?;
                crate::questions::validate(questions, &answers)?;
                self.reply_decision(
                    AgentRequest::AnswerQuestions {
                        request_id,
                        answers,
                    },
                    false,
                )?;
                return Ok(None);
            }
            Action::CancelQuestions {
                session_id,
                request_id,
            } => {
                if self.matches_follow_up(&session_id, &request_id) {
                    self.resolve_follow_up("cancelled")?;
                    return Ok(None);
                }
                self.pending_questions(&session_id, &request_id)?;
                self.reply_decision(AgentRequest::CancelQuestions { request_id }, false)?;
                return Ok(None);
            }
        };
        self.dispatch(request).await.map(Some)
    }

    async fn refresh_permissions(&mut self) -> anyhow::Result<()> {
        let permissions = crate::permissions::current(self.id.as_str());
        if self
            .log
            .as_ref()
            .is_some_and(|log| !log.native_permission_matches(permissions.effective()))
        {
            if self.invalidate_native_head(true).await.is_err() {
                self.omission(Omission::History);
            }
        }
        self.broadcast(Update::Permissions(permissions))?;
        self.refresh_history_access().await?;
        self.sync_child_decisions()?;
        self.reconsider()
    }

    fn matches_session(&self, session_id: &str) -> bool {
        self.log
            .as_ref()
            .is_some_and(|log| log.session() == session_id)
    }

    fn pending_questions(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> anyhow::Result<&[e_runtime::agent::Question]> {
        self.question
            .as_ref()
            .filter(|(id, _)| id == request_id && self.matches_session(session_id))
            .map(|(_, questions)| questions.as_slice())
            .context(reviews::STALE_QUESTION)
    }

    fn register_pi_decision(&mut self, id: &str) -> anyhow::Result<()> {
        ensure!(
            self.approval.is_none()
                && self.question.is_none()
                && self.pi_decision_ids.len() < 4096
                && self.pi_decision_ids.insert(id.into()),
            "Pi sent an overlapping, repeated, or excessive extension decision"
        );
        Ok(())
    }

    fn withdraw_approval(&mut self) -> anyhow::Result<()> {
        if let Some(key) = self.approval.take() {
            self.broadcast(Update::Agent(AgentEvent::Interaction(
                InteractionEvent::ApprovalWithdrawn { key },
            )))?;
        }
        Ok(())
    }

    fn withdraw_question(&mut self, outcome: &str) -> anyhow::Result<()> {
        if let Some((request_id, _)) = self.question.take() {
            self.broadcast(Update::Agent(AgentEvent::Interaction(
                InteractionEvent::QuestionResolved {
                    request_id,
                    outcome: outcome.into(),
                },
            )))?;
        }
        Ok(())
    }

    fn next_operation(&mut self) -> anyhow::Result<OperationId> {
        self.operation = self
            .operation
            .checked_add(1)
            .context("Native operation IDs exhausted")?;
        Ok(OperationId(self.operation))
    }

    fn allocate_binding(&mut self) -> anyhow::Result<Binding> {
        self.epoch = self
            .epoch
            .checked_add(1)
            .filter(|epoch| *epoch < 1 << 31)
            .context("Binding epochs exhausted")?;
        Ok(Binding {
            instance: self.instance,
            epoch: self.epoch,
        })
    }

    async fn reserve_lease(&mut self) -> anyhow::Result<()> {
        if self.lease.is_none() {
            let lease = self
                .store
                .create_provisional(
                    self.id.clone(),
                    self.cwd.clone(),
                    self.checkout.clone(),
                    self.previous_workspace.as_deref(),
                )
                .await?;
            if self.text.manual || self.title != DEFAULT_CONVERSATION_TITLE {
                lease
                    .save_title(self.title.clone(), self.text.manual)
                    .await?;
            }
            self.lease = Some(lease);
        }
        Ok(())
    }

    fn bot_id(&self) -> Option<&str> {
        self.bot.as_ref().map(|_| self.id.as_str())
    }

    async fn prompt_inputs(&mut self) -> anyhow::Result<crate::prompts::Inputs> {
        self.memory.project = self.qualify_memory_project().await;
        self.memory.preparing = self.wants_memory();
        let mut inputs = self
            .prompts
            .binding_inputs(
                self.scheduler.head_frontend(),
                self.previous_workspace.is_some(),
                &self.store,
                self.bot_id(),
            )
            .await?;
        inputs.memory = self.memory.preparing;
        Ok(inputs)
    }

    async fn activate(&mut self, route: Route, fresh: bool, retried: bool) -> anyhow::Result<()> {
        self.require_no_local_shell()?;
        self.reserve_lease().await?;
        let lease = self.lease.as_ref().expect("lease reserved");
        ensure!(
            lease.unsettled(None).await?.is_empty(),
            "Unsettled input; inspect history pending and do not replay uncertain work"
        );
        if route.backend == BackendId::Dsh && lease.has_unsettled_tasks().await? {
            ensure!(
                self.scheduler.controller_send_at_head()
                    && self.tasks.decisions.is_empty()
                    && !self.tasks.delivering(),
                "Unsettled application tasks or results; inspect history tasks"
            );
        }
        let launch = self.continuation_launch(fresh || self.bindings.fresh());
        let pending = self.prepare_binding(route, launch, false, retried).await?;
        self.bindings.start(pending);
        Ok(())
    }

    async fn dispatch(&mut self, request: AgentRequest) -> anyhow::Result<OperationId> {
        Box::pin(self.dispatch_native(request, false, None))
            .await?
            .context("Unexpected deferred input")
    }

    fn can_steer(&self) -> bool {
        self.steering
            && !self.needs_refresh()
            && self
                .scheduler
                .foreground()
                .is_some_and(|owner| owner.run.is_some())
            && self.log.as_ref().is_some_and(LiveTranscript::can_steer)
    }

    async fn dispatch_native(
        &mut self,
        mut request: AgentRequest,
        task_result: bool,
        bot_offer: Option<(crate::storage::BotOffer, &mpsc::Receiver<Command>)>,
    ) -> anyhow::Result<Option<OperationId>> {
        ensure!(
            !self.bindings.cleanup_unconfirmed(),
            "Native process cleanup could not be verified"
        );
        let stopping = matches!(request, AgentRequest::Interrupt);
        let target = match &request {
            AgentRequest::Interrupt
                if self.scheduler.prompt().is_some() && self.operations.record().is_none() =>
            {
                e_runtime::operation::Target::Prompt(self.scheduler.prompt().unwrap())
            }
            AgentRequest::Interrupt | AgentRequest::Steer { .. } => {
                e_runtime::operation::Target::Run(
                    self.scheduler
                        .foreground()
                        .and_then(|k| k.run)
                        .context("No owned native run")?,
                )
            }
            _ => Default::default(),
        };
        let is_input = matches!(request, AgentRequest::Input { .. });
        let trust_send = is_input && self.workspace_trust.is_some();
        if trust_send {
            self.verify_workspace_trust()?;
        }
        let sample = if (is_input && !task_result)
            || (self.bot.is_some() && is_input)
            || (!task_result && matches!(request, AgentRequest::Steer { .. }) && self.memory_run())
        {
            self.memory_reference().await
        } else {
            None
        };
        let memory_origin = self
            .scheduler
            .memory_origin()
            .filter(|_| {
                is_input && !task_result && self.binding_has_memory() && self.wants_memory()
            })
            .zip(self.memory_authorization());
        let reference = if is_input && self.bot.is_some() {
            let mut reference = self.bot_reference().await?;
            if let Some(sample) = &sample {
                reference.push_str("\n\n");
                reference.push_str(sample);
            }
            Some(reference)
        } else {
            None
        };
        let returns = if is_input && !task_result && reference.is_none() {
            self.return_context(false)
                .await?
                .map(|ctx| {
                    let destination = self.return_destination(ctx.watches)?;
                    Ok::<_, anyhow::Error>((ctx, destination))
                })
                .transpose()?
        } else {
            None
        };
        let local_only = returns.as_ref().is_some_and(|(ctx, _)| ctx.has_watch)
            || (task_result && self.tasks.reserved_watch(is_input));
        let ordinary_callback = task_result && self.bot.is_none() && self.assignment.is_none();
        let watch_ready = |actor: &Self| -> anyhow::Result<bool> {
            let authorized = !local_only || actor.local_controller();
            ensure!(
                authorized || ordinary_callback,
                "Local controller disconnected before delivery of pending watches"
            );
            Ok(authorized)
        };
        if !watch_ready(self)? {
            return Ok(None);
        }
        let log = self
            .log
            .as_mut()
            .context("Wait for a confirmed application binding")?;
        let sender = self
            .bindings
            .worker()
            .context("No active worker")?
            .command_sender();
        self.operation = self
            .operation
            .checked_add(1)
            .context("Native operation IDs exhausted")?;
        let operation = OperationId(self.operation);
        if is_input {
            ensure!(log.switch_ready(), "Previous native input is not settled");
        }
        let permit = match sender.try_reserve(e_runtime::Lane::of_agent(&request)) {
            Err(e_runtime::SubmitError::Full) if ordinary_callback => {
                self.defer_callback_offer(Omission::Delivery);
                return Ok(None);
            }
            Err(e_runtime::SubmitError::Full) if bot_offer.is_some() => {
                self.bot.as_mut().context("Bot retired")?.blocked = Some(sender.clone());
                return Ok(None);
            }
            result => result?,
        };
        if stopping {
            // The operation's head was invalidated before input; never delay Stop on storage.
            if self.backend == BackendId::Pi {
                log.discard_pi_run_proof();
            } else {
                log.disable_native_proof();
            }
        } else if matches!(
            request.unwrapped(),
            AgentRequest::Input { .. }
                | AgentRequest::Steer { .. }
                | AgentRequest::Command { .. }
                | AgentRequest::Attach { .. }
                | AgentRequest::NewInput { .. }
        ) {
            if matches!(
                request.unwrapped(),
                AgentRequest::Attach { .. } | AgentRequest::NewInput { .. }
            ) {
                log.disable_native_proof();
            } else if matches!(
                request,
                AgentRequest::Record { .. } | AgentRequest::Command { .. }
            ) {
                log.discard_pi_run_proof();
            } else if self.backend == BackendId::Pi && is_input {
                pi::recheck_head(self.lease.as_ref().expect("active lease"), &self.cwd, log).await;
            }
            log.invalidate_native_head().await?;
        }
        let mut claim = None;
        if let Some(reference) = reference {
            claim = log
                .prepare_bot_input(
                    operation,
                    &mut request,
                    &reference,
                    bot_offer.as_ref().map(|(offer, _)| offer.clone()),
                )
                .await?;
        } else if task_result {
            // Steered results are reserved in the task ledger, never as user inputs.
            if is_input {
                if let Err(error) = log.prepare_task_result(operation, &mut request).await {
                    if ordinary_callback && log.owns(Some(operation)) {
                        ensure!(
                            self.withdraw_unwritten(operation, true).await?,
                            "Conflicting callback input fence"
                        );
                    }
                    return Err(error.into());
                }
            }
        } else if let AgentRequest::Steer { prompt } = &mut request {
            log.prepare_steer(operation, prompt, sample.as_deref())
                .await?;
        } else if let Some(bundle) = returns {
            log.prepare_return_input(
                operation,
                &mut request,
                bundle,
                &CatalogEvent::Models {
                    providers: self.models.clone(),
                    current: self.live_model.clone(),
                },
                sample.as_deref(),
            )
            .await?;
        } else {
            log.before_send(operation, &mut request, Vec::new(), sample.as_deref())
                .await?;
        }
        if let Some((_, commands)) = bot_offer {
            let claim = claim.context("Bot delivery was not fenced")?;
            // The actor did not process another command, but its peer or Pi fence may have changed during IO.
            if !commands.is_empty()
                || !self.local_controller()
                || (self.backend == BackendId::Pi && !self.bindings.idle_confirmed())
            {
                self.log
                    .as_mut()
                    .context("Bot binding retired")?
                    .withdraw_bot_input(operation, claim, permit)
                    .await?;
                return Ok(None);
            }
        }
        let sent = (|| {
            if !watch_ready(self)? {
                return Ok(None);
            }
            if trust_send {
                self.verify_workspace_trust()?;
            }
            ensure!(
                sample.is_none() || self.wants_memory(),
                "Project memory authority changed before dispatch"
            );
            if !stopping && self.bindings.link_held() {
                if ordinary_callback {
                    return Ok(None);
                }
                anyhow::bail!("Native link is unavailable; nothing was sent");
            }
            ensure!(!sender.is_closed(), "Native request queue is unavailable");
            permit
                .submit(
                    CommandEnvelope {
                        operation,
                        command: RuntimeCommand::Agent(request),
                    },
                    target,
                    None,
                    None,
                )
                .map_err(|_| anyhow::anyhow!("Invalid native request scope"))?;
            Ok(Some(operation))
        })();
        if !matches!(sent, Ok(Some(_))) {
            let withdrawn = self.withdraw_unwritten(operation, task_result).await?;
            ensure!(
                !ordinary_callback || !is_input || withdrawn,
                "Conflicting callback input fence"
            );
            return sent;
        }
        if is_input {
            self.bot_dispatched(operation, task_result);
            self.memory.run =
                memory_origin
                    .zip(self.binding())
                    .map(|((origin, authorization), binding)| memory::Run {
                        authorization,
                        operation,
                        binding,
                        generation: self.subscriptions.generation(),
                        origin,
                    });
        }
        if stopping {
            self.invalidate_bot_grants("bot_stopping");
            self.stop_attempt = Some(operation);
        }
        if trust_send {
            self.clear_workspace_trust();
        }
        Ok(Some(operation))
    }

    async fn native(&mut self, event: RuntimeEvent) -> anyhow::Result<()> {
        let binding = event.binding;
        let preparing = self.bindings.starting();
        let result = self.apply_native(event).await;
        if result.is_err() && !preparing && self.binding() == Some(binding) {
            let _ = self.invalidate_native_head(true).await;
        }
        if let Some(writer) = &mut self.previews {
            writer.end_transition();
        }
        self.bindings.applied(binding);
        result
    }

    async fn apply_native(&mut self, event: RuntimeEvent) -> anyhow::Result<()> {
        if self
            .bindings
            .worker()
            .is_none_or(|worker| worker.binding() != event.binding)
        {
            return Ok(());
        }
        if let RuntimeEventKind::NativeContextSeal(seal) = event.kind {
            if !self.bindings.starting() && self.backend == BackendId::Codex {
                if let Some(op) = event.operation.filter(|op| {
                    self.log
                        .as_mut()
                        .is_some_and(|log| log.finish_deferred_proof(*op, seal))
                }) {
                    self.publish_settled_native_head(Some(op)).await;
                }
            }
            return Ok(());
        }
        if let RuntimeEventKind::Operations(batch) = event.kind {
            if batch.sequence <= self.batch_sequence {
                return Ok(());
            }
            ensure!(
                !self.bindings.starting() && event.operation.is_none(),
                "Unexpected operation batch before readiness"
            );
            self.subscriptions.begin_transition();
            let result = self.reduce_batch(event.binding, batch).await;
            let discarded = self.discard_unadmitted_returns();
            self.update_subscriptions(SubscriptionSet::flush_transition);
            return result.and(discarded);
        }
        let result = self
            .evidence_event(event.binding, event.operation, event.kind)
            .await;
        result.and(self.discard_unadmitted_returns())
    }

    async fn evidence_event(
        &mut self,
        binding: Binding,
        operation: Option<OperationId>,
        kind: RuntimeEventKind,
    ) -> anyhow::Result<()> {
        if self
            .log
            .as_mut()
            .is_some_and(|log| log.is_history_tool_event(&kind))
        {
            return Ok(());
        }
        let kind = tool_preview::prepare(
            self,
            RuntimeEvent {
                binding,
                operation,
                kind,
            },
        )
        .kind;
        #[cfg(feature = "acceptance")]
        crate::acceptance::native_fact(binding, operation, &kind);
        match &kind {
            RuntimeEventKind::Agent(AgentEvent::Interaction(
                InteractionEvent::Approval { .. } | InteractionEvent::Question { .. },
            )) => {
                self.withdraw_history_review("superseded");
            }
            RuntimeEventKind::Error(error)
                if error.kind == RuntimeErrorKind::CleanupUnconfirmed =>
            {
                self.bindings.mark_cleanup_unconfirmed();
                return Err(error.clone().into());
            }
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::ExtensionStatus {
                key,
                ..
            })) if key == e_runtime::shared_session::RecoveryState::KEY
                || key == e_runtime::shared_session::ObservationStatus::KEY =>
            {
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::GeneratedText { id, text }) => {
                self.finish_text(*id, text.clone()).await;
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Compacted { summary }) => {
                if self.backend != BackendId::Pi {
                    self.text.compacted(summary);
                }
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Title(_))) => return Ok(()),
            _ => {}
        }
        if self.bindings.starting() {
            let event = RuntimeEvent {
                binding,
                operation,
                kind,
            };
            if matches!(event.kind, RuntimeEventKind::WorkspaceTrustRequired) {
                return self.review_workspace_trust(event);
            }
            ensure!(
                self.owns_workspace_trust(),
                "Cursor workspace trust expired; the message was not sent"
            );
            return Box::pin(self.advance_startup(event)).await;
        }
        if self.backend == BackendId::Codex {
            self.native_children_unverified |= codex::observed_collaboration(&kind);
        }
        match kind {
            RuntimeEventKind::NativeCompaction(_) if self.compacted_binding == Some(binding) => {}
            RuntimeEventKind::NativeCompaction(evidence) => {
                if self
                    .invalidate_native_head(self.backend != BackendId::Pi)
                    .await
                    .is_err()
                {
                    self.omission(Omission::History);
                }
                if self.backend == BackendId::Pi {
                    if let Some(log) = &mut self.log {
                        log.pi_compaction = evidence.identity;
                    }
                }
                self.native_compaction = Some(evidence);
            }
            RuntimeEventKind::NativeControlFinished => {}
            RuntimeEventKind::PromptCancelled {
                request_id,
                session_id,
            } => {
                if self
                    .log
                    .as_ref()
                    .is_some_and(|log| log.matches(operation, &request_id, &session_id))
                {
                    if self.backend == BackendId::Dsh {
                        self.operations.match_cancellation()?;
                    } else if self
                        .log
                        .as_mut()
                        .unwrap()
                        .settle_unobserved_cancellation(operation, &request_id, &session_id)
                        .await?
                        && self.owns_prompt(operation)
                    {
                        self.cancel_unadmitted()?;
                    }
                }
            }
            RuntimeEventKind::NativeInputAnchor(anchor) => {
                if let Some(log) = &mut self.log {
                    log.anchor_input(operation, anchor);
                }
            }
            RuntimeEventKind::CallbackInput { task, receipt } if self.backend == BackendId::Pi => {
                self.observe_pi_callback(&task, &receipt).await?;
            }
            RuntimeEventKind::PiRunAborted if self.backend == BackendId::Pi => {
                if let Some(log) = &mut self.log {
                    log.discard_pi_run_proof();
                    let _ = log.invalidate_native_head().await;
                }
                self.fail_callback_display();
            }
            RuntimeEventKind::SteerUnresolved | RuntimeEventKind::SteerSkipped => {
                let skipped = matches!(kind, RuntimeEventKind::SteerSkipped);
                let steer = self
                    .scheduler
                    .steer()
                    .filter(|steer| Some(*steer) == operation)
                    .context("Unexpected steering settlement")?;
                let id = self
                    .scheduler
                    .head()
                    .map(|head| head.id)
                    .filter(|id| skipped || Some(*id) == self.scheduler.discarded)
                    .context("The agent settled without confirming steering consumption")?;
                let log = self.log.as_mut().context("No steering transcript")?;
                if skipped {
                    log.skip_steer(steer).await?;
                } else {
                    log.leave_steer_uncertain(steer)?;
                }
                self.scheduler.finish_flight();
                self.scheduler.remove(id);
                self.publish_queue()?;
                self.broadcast(Update::Notice(
                    if skipped {
                        "Pi did not confirm Steering. This message was skipped and will not be resent."
                    } else {
                        "Steering consumption is unknown. The message was not resent."
                    }.into(),
                ))?;
            }
            RuntimeEventKind::SteerDeferred => {
                let steer = self
                    .scheduler
                    .steer()
                    .filter(|steer| Some(*steer) == operation)
                    .context("Unexpected deferred steering operation")?;
                ensure!(
                    self.log
                        .as_mut()
                        .context("No steering transcript")?
                        .rejection(Some(steer), RuntimeErrorKind::Rejected)
                        .await?
                        .is_some(),
                    "No matching deferred steering delivery"
                );
                self.scheduler.defer_steer(None)?;
                self.publish_queue()?;
            }
            RuntimeEventKind::SteerConsumed(mut record) => {
                let steer = self
                    .scheduler
                    .steer()
                    .filter(|steer| Some(*steer) == operation)
                    .context("Unexpected native steering consumption")?;
                let log = self.log.as_mut().context("No steering transcript")?;
                log.redact_steering_echo(steer, &mut record);
                log.consume_steer(steer).await?;
                let head = self
                    .scheduler
                    .head()
                    .context("Missing steering submission")?;
                let submission = head.id;
                if self.scheduler.cancelling() && self.scheduler.discarded != Some(submission) {
                    self.broadcast(Update::Notice(
                        "The agent already consumed this message before it could be withdrawn."
                            .into(),
                    ))?;
                }
                self.begin_submission(scheduler::Change::Dispatch, SubmissionProgress::Sending)?;
                if let (
                    Some(head),
                    e_runtime::agent::TimelineFact::UserMessage { text, content, .. },
                ) = (self.scheduler.head(), &mut record.fact)
                {
                    if *text != head.text && ordinary_provider_text(&head.text).as_ref() == text {
                        text.clone_from(&head.text);
                        content.clear();
                    }
                }
                self.seal_callback_sequence();
                self.broadcast(Update::SubmissionEcho { submission, record })?;
                self.scheduler.admitted();
                self.scheduler.finish_flight();
                self.consumed_submission()?;
            }
            RuntimeEventKind::Agent(AgentEvent::Mcp(mcp)) => self.observe_mcp(binding, mcp)?,
            RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Error {
                code,
                message,
            })) if code == crate::backends::REVIEW_DECLINED
                && matches!(
                    self.backend,
                    BackendId::Codex
                        | BackendId::Antigravity
                        | BackendId::Claude
                        | BackendId::Cursor
                        | BackendId::Omp
                        | BackendId::Dsh
                ) =>
            {
                return self.broadcast(Update::Notice(message));
            }
            RuntimeEventKind::Agent(mut event) => {
                let is_pi = self.backend == BackendId::Pi;
                let bundle_echo = self.log.as_ref().is_some_and(|log| log.return_echo(&event));
                if bundle_echo && !is_pi {
                    return Ok(());
                }
                self.observe_record(&event).await?;
                if matches!(
                    event,
                    AgentEvent::Interaction(InteractionEvent::PromptStateCaptured { .. })
                ) {
                    return Ok(());
                }
                match &event {
                    AgentEvent::Interaction(InteractionEvent::Error { code, .. })
                        if is_pi
                            && code
                                == crate::backends::pi::adapter::UNSUPPORTED_SHARED_DECISION =>
                    {
                        self.omission(Omission::Decision);
                        return Ok(());
                    }
                    AgentEvent::Session(SessionEvent::Attached(_)) => {
                        let _ = self.invalidate_native_head(true).await;
                        self.omission(Omission::Display);
                        return Ok(());
                    }
                    AgentEvent::Session(SessionEvent::List { .. })
                    | AgentEvent::Timeline(
                        TimelineEvent::Snapshot { .. } | TimelineEvent::History { .. },
                    ) => {
                        self.omission(Omission::Display);
                        return Ok(());
                    }
                    AgentEvent::Session(SessionEvent::Status(status)) => {
                        self.status = status.clone();
                    }
                    AgentEvent::Catalog(CatalogEvent::Models { current, providers }) => {
                        self.live_model.clone_from(current);
                        if *providers != self.models {
                            self.models.clone_from(providers);
                            self.cache_live_models().await;
                        }
                    }
                    // Unowned decisions and local/private controls are not shared.
                    AgentEvent::Interaction(
                        InteractionEvent::Approval { .. }
                        | InteractionEvent::Question { .. }
                        | InteractionEvent::SetEditorText { .. },
                    ) => return Ok(()),
                    _ => (),
                }
                let mut cancelled_without_admission = false;
                let mut acp_settled = false;
                if self.backend == BackendId::Dsh {
                    match &event {
                        AgentEvent::Interaction(InteractionEvent::PromptSettlement {
                            request_id,
                            session_id,
                            confirmed: true,
                        }) if self.operations.cancellation().is_some()
                            && self.log.as_ref().is_some_and(|log| {
                                log.matches(operation, request_id, session_id)
                            }) =>
                        {
                            ensure!(
                                self.operations.cancellation() == Some(AcpCancellation::Matched),
                                "ACP prompt ended without confirming cancellation"
                            );
                            acp_settled = true;
                            cancelled_without_admission = self
                                .log
                                .as_mut()
                                .context("Missing ACP transcript")?
                                .settle_unobserved_cancellation(operation, request_id, session_id)
                                .await?;
                        }
                        AgentEvent::Timeline(TimelineEvent::Append(record))
                            if self.operations.cancellation().is_some()
                                && !matches!(
                                    record.fact,
                                    e_runtime::agent::TimelineFact::UserMessage { .. }
                                )
                                && !(self.operations.cancellation()
                                    == Some(AcpCancellation::Matched)
                                    && matches!(
                                        record.fact,
                                        e_runtime::agent::TimelineFact::TurnEnd { .. }
                                    )) =>
                        {
                            return Ok(());
                        }
                        _ => (),
                    }
                }
                let awaiting_admission =
                    self.owns_prompt(operation) || (is_pi && self.scheduler.prompt().is_some());
                let pi_finished = is_pi
                    && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                    if matches!(record.fact, e_runtime::agent::TimelineFact::RunFinished));
                if pi_finished {
                    self.withdraw_approval()?;
                    self.withdraw_question("retired")?;
                }
                let owned_task_event = match &event {
                    // Pi has already retired its transcript input at RunFinished.
                    AgentEvent::Interaction(InteractionEvent::PromptSettlement { .. })
                        if is_pi && self.tasks.owns_delivery(operation) =>
                    {
                        self.scheduler
                            .foreground()
                            .is_some_and(|owner| Some(owner.operation) == operation)
                    }
                    AgentEvent::Interaction(
                        InteractionEvent::PromptAdmission {
                            request_id,
                            session_id,
                            ..
                        }
                        | InteractionEvent::PromptSettlement {
                            request_id,
                            session_id,
                            ..
                        },
                    ) if self.tasks.owns_delivery(operation) => self
                        .log
                        .as_ref()
                        .is_some_and(|log| log.matches(operation, request_id, session_id)),
                    _ => true,
                };
                let awaiting_bot = self.bot_wake(operation)
                    && self
                        .log
                        .as_ref()
                        .is_some_and(|log| log.owns(operation) && !log.admitted());
                let mut admitted = false;
                let mut recovery = None;
                let mut handled_locally = false;
                let mut record_echo = false;
                if let AgentEvent::Timeline(TimelineEvent::Append(record)) = &mut event {
                    use e_runtime::agent::TimelineFact;
                    if matches!(
                        record.fact,
                        TimelineFact::AssistantMessage { .. } | TimelineFact::TurnEnd { .. }
                    ) {
                        record.time_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()
                            .and_then(|duration| duration.as_millis().try_into().ok());
                    }
                }
                if let Some(log) = &mut self.log {
                    if is_pi
                        && log.pi_rejection(&event).await?.is_some()
                        && self.operations.record().is_none()
                    {
                        if self.tasks.owns_delivery(operation) {
                            return self.finish_task_delivery(false).await;
                        }
                        if self.bot_wake(operation) {
                            return self.broadcast(Update::Failure("Pi rejected a Bot result; inspect status. It will not be replayed.".into()));
                        }
                        self.scheduler.finish_flight();
                        self.fail_submission("Pi rejected the prompt", false);
                        return Ok(());
                    }
                    if is_pi {
                        handled_locally = log
                            .pi_handled_input(self.scheduler.prompt(), operation, &event)
                            .await?;
                    } else {
                        log.original_echo(&mut event);
                    }
                    let model = self
                        .live_model
                        .as_ref()
                        .filter(|model| {
                            [&model.provider, &model.model].iter().all(|id| {
                                !id.trim().is_empty()
                                    && id.len() <= 256
                                    && !id.chars().any(char::is_control)
                            })
                        })
                        .map(|model| UsedModel {
                            backend: self.backend,
                            provider: model.provider.clone(),
                            model: model.model.clone(),
                        });
                    if matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record)) if matches!(record.fact, e_runtime::agent::TimelineFact::RunFinished))
                    {
                        self.work.main_run |= !self.tasks.owns_delivery(operation)
                            && self.native_compaction.is_none();
                        let outcome = log.run_outcome();
                        self.work.finish_run(outcome);
                        self.store.refresh_worktrees(&self.id);
                    }
                    log.link_tool_preview(&mut event);
                    recovery = log.observe(operation, &event, model).await?;
                    admitted = awaiting_admission && log.admitted();
                    if is_pi {
                        log.original_echo(&mut event);
                        record_echo = self.operations.record().is_some()
                            && self
                                .scheduler
                                .echo_operation()
                                .is_some_and(|operation| log.owns(Some(operation)));
                        if pi_finished {
                            ensure!(
                                !awaiting_admission || self.operations.record().is_some(),
                                "Pi settled without confirming prompt admission"
                            );
                        }
                    }
                }
                if matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record)) if matches!(record.fact, e_runtime::agent::TimelineFact::RunFinished))
                    && self
                        .log
                        .as_ref()
                        .is_some_and(LiveTranscript::last_run_failed)
                {
                    self.hold_returns();
                }
                if awaiting_bot
                    && self
                        .log
                        .as_ref()
                        .is_some_and(|log| log.owns(operation) && log.admitted())
                {
                    if let Some(registry) = self.registry.upgrade() {
                        registry.catalog_changed.send_replace(());
                    }
                }
                if pi_finished {
                    if self.tasks.coordinator.awaiting_receipt() {
                        self.settle_pi_callback().await?;
                    } else {
                        self.save_pi_head(None).await;
                    }
                } else if is_pi
                    && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                    if matches!(record.fact, e_runtime::agent::TimelineFact::RunStarted))
                {
                    self.tasks.coordinator.start_pi_followup();
                }
                if let AgentEvent::Timeline(TimelineEvent::Append(record)) = &mut event {
                    if let e_runtime::agent::TimelineFact::ToolSnapshot { snapshot, .. } =
                        &mut record.fact
                    {
                        snapshot.raw_call = None;
                    }
                }
                if !self.tasks.owns_delivery(operation)
                    && matches!(&event, AgentEvent::Timeline(TimelineEvent::Append(record))
                        if matches!(record.fact, e_runtime::agent::TimelineFact::UserMessage { .. }))
                {
                    self.seal_callback_sequence();
                }
                if owned_task_event {
                    self.observe_task_result(operation, &event).await?;
                }
                if let Some(log) = &mut self.log {
                    log.attach_assistant_source(&mut event);
                }
                if !bundle_echo || admitted {
                    self.broadcast_submission_event(
                        operation,
                        is_pi && (admitted || record_echo),
                        event,
                    )?;
                }
                if let Some(recovery) = recovery {
                    self.broadcast(Update::ContextRecovery(recovery))?;
                }
                if acp_settled
                    && self.log.as_ref().is_some_and(LiveTranscript::switch_ready)
                    && self.operations.cancellation() == Some(AcpCancellation::Matched)
                {
                    if cancelled_without_admission && self.owns_prompt(operation) {
                        self.cancel_unadmitted()?;
                    }
                    self.retire_cancelled_acp().await?;
                }
                if handled_locally {
                    self.scheduler.finish_flight();
                    self.scheduler.clear_echo();
                    self.consumed_submission()?;
                } else if admitted {
                    self.scheduler.admitted_controller_input();
                    self.publish_input_returns().await?;
                    self.catalogued = true;
                    self.scheduler.admitted();
                    self.scheduler.finish_flight();
                    self.record_consumed();
                    if self.operations.record().is_none() {
                        if !self
                            .scheduler
                            .head()
                            .is_some_and(|head| Some(head.id) == self.scheduler.discarded)
                        {
                            self.set_callbacks_paused(false)?;
                        }
                        self.consumed_submission()?;
                    }
                }
            }
            RuntimeEventKind::Operations(_) => {
                anyhow::bail!("Nested operation batch")
            }
            RuntimeEventKind::Error(_) => {
                let _ = self.invalidate_native_head(true).await;
                self.omission(Omission::Delivery);
            }
            _ => (),
        }
        Ok(())
    }

    async fn stop_worker(&mut self) {
        if let Err(error) = self
            .retire_bot_scope(crate::storage::BotRetirement::BindingEnded)
            .await
        {
            let _ = self.broadcast(Update::Failure(error.to_string()));
        }
        self.withdraw_history_access("retired");
        self.clear_workspace_trust();
        self.text.reset_binding();
        self.tasks.bridge = None;
        let _ = self.resolve_follow_up("retired");
        self.reset_dispatch();
        self.scheduler.clear_echo();
        let diagnostics = self
            .bindings
            .worker()
            .map(RuntimeHandle::dispatch_diagnostics);
        let health = self
            .bindings
            .worker()
            .map(RuntimeHandle::observation_health);
        if let Err(error) = self.bindings.stop().await {
            let _ = self.broadcast(Update::Failure(error.to_string()));
        }
        self.reset_observation(health.map(|signal| *signal.borrow()));
        if let Some(fault) = diagnostics.as_ref().and_then(|d| d.get()) {
            if let Some(registry) = self.registry.upgrade() {
                let task = self.assignment.as_ref().and_then(|job| job.task_id());
                registry.log_dispatch_failure(self.backend, task.as_ref(), *fault);
            }
        }
        self.tasks.aliases = None;
    }

    async fn stop_unsettled_antigravity(&mut self) -> anyhow::Result<()> {
        ensure!(
            !self.bindings.cleanup_unconfirmed(),
            "Local Antigravity worker cleanup could not be verified; this binding remains held"
        );
        if let Err(error) = self.bindings.stop_active().await {
            return Err(error).context(
                "Local Antigravity worker cleanup could not be verified; this binding remains held",
            );
        }
        self.finish_task_delivery(false).await?;
        self.mark_failed_binding().await?;
        self.retire_cancelled_acp().await?;
        self.bindings.require_send();
        self.broadcast(Update::Notice(
            "Stopped the local Antigravity worker. Native completion was not confirmed; the input was not replayed. Send a new message to continue with this history.".into(),
        ))
    }

    async fn retire_cancelled_acp(&mut self) -> anyhow::Result<()> {
        self.scheduler.finish_flight();
        self.withdraw_approval()?;
        self.discard_unadmitted_returns()?;
        self.retire_returns().await?;
        self.hold_returns();
        self.retire_transcript();
        self.stop_worker().await;
        self.live_model = None;
        self.status = AgentStatus::Idle;
        self.operations.retire_cancellation();
        self.broadcast(Update::Binding(None))?;
        self.broadcast(Update::Agent(AgentEvent::Session(SessionEvent::Status(
            AgentStatus::Idle,
        ))))
    }

    async fn retire(&mut self, error: &str) {
        if self.scheduler.foreground().is_some()
            || self.tasks.delivering()
            || self.tasks.coordinator.has_live_children()
            || self.log.as_ref().is_some_and(|log| !log.switch_ready())
        {
            self.work.note(work::Outcome::Uncertain);
        } else {
            self.work.note(work::Outcome::Failed);
        }
        self.native_compaction = None;
        self.finish_start(Some(error));
        if let Err(error) = self.mark_failed_binding().await {
            let _ = self.broadcast(Update::Failure(format!(
                "Could not retire failed native binding: {error}"
            )));
        }
        let _ = self.clear_mcp(Some(error));
        if let Some(record) = self.operations.take_record() {
            self.fail_submission(
                "Native Record retired; its body was not replayed",
                record.may_have_run(),
            );
            let _ = self.broadcast(Update::Agent(AgentEvent::Session(
                SessionEvent::ControlPending(false),
            )));
        }
        if self.operations.take_control().is_some() {
            let _ = self.broadcast(Update::Agent(AgentEvent::Session(
                SessionEvent::ControlPending(false),
            )));
        }
        self.fail_candidate("Source native binding retired before route confirmation")
            .await;
        if self
            .operations
            .route()
            .is_some_and(|control| control.submission.is_none())
        {
            self.operations.take_route();
        } else {
            self.fail_route_control(error, true);
        }
        if self.scheduler.finish_flight() {
            self.fail_submission(
                &format!("Native consumption is unknown; input was not retried: {error}"),
                true,
            );
        } else if self.scheduler.interrupt_operation().is_some() {
            self.fail_handoff(
                "Source interrupt settlement is unknown; target was not started",
                true,
            );
        } else if self
            .scheduler
            .head()
            .is_some_and(|_| self.scheduler.preparing())
        {
            self.fail_submission(&format!("Prompt was not sent: {error}"), false);
        }
        self.scheduler.settle_interrupt();
        self.scheduler.interrupt_after_steer = false;
        let message = if self.backend == BackendId::Dsh
            && self.log.as_ref().is_some_and(|log| !log.switch_ready())
        {
            if error == e_runtime::shared_session::RecoveryState::DISCONNECTED {
                e_runtime::agent::dsh_notice::DISCONNECTED.into()
            } else {
                format!("Native DSH settlement was not confirmed; the prompt will not be retried: {error}")
            }
        } else {
            error.into()
        };
        let _ = self.broadcast(Update::Failure(message));
        let _ = self.withdraw_approval();
        let _ = self.withdraw_question("retired");
        let _ = self.resolve_follow_up("retired");
        self.pi_decision_ids.clear();
        if self.backend == BackendId::Dsh {
            self.operations.retire_cancellation();
        }
        let owned_dsh = self.backend == BackendId::Dsh
            && self.log.is_some()
            && self.bindings.worker().is_some();
        self.retire_transcript();
        self.live_model = None;
        self.status = AgentStatus::Idle;
        self.stop_worker().await;
        if owned_dsh && !self.bindings.cleanup_unconfirmed() {
            if let Some(next) = self.dsh_recovery.verified() {
                self.dsh_recovery = next;
            }
        }
        self.bindings.require_send();
        self.hold_returns();
        let retirement = if self.bot.is_some() || self.assignment.is_some() {
            self.stop_tasks().await
        } else {
            self.retire_parent_returns().await
        };
        if let Err(error) = retirement {
            let _ = self.broadcast(Update::Failure(format!(
                "Could not reconcile shared tasks: {error}"
            )));
        }
        self.retire_assignment(error).await;
        let _ = self.broadcast(Update::Binding(None));
        let _ = self.broadcast(Update::Route(Route {
            backend: self.backend,
            model: self.send_model.clone(),
        }));
        let _ = self.publish_queue();
    }
}

#[derive(serde::Deserialize)]
struct SavedDraft {
    agent: String,
    route: Option<SavedRoute>,
}
#[derive(serde::Deserialize)]
struct SavedRoute {
    provider: String,
    model: String,
    effort: Option<String>,
}

async fn page(
    lease: Option<&Conversation>,
    before: Option<Watermark>,
) -> anyhow::Result<(Wire, Option<Watermark>)> {
    let mut next = None;
    let mut entries = Vec::new();
    if let Some(lease) = lease {
        let page = lease.recent_records(before).await?;
        next = page.next_after;
        // Budget the largest cursor before selecting the newest suffix.
        let mut bytes = measure(&ServerMessage::History {
            before: Some(u64::MAX),
            entries: Vec::new(),
        })?;
        let mut encoded = Vec::new();
        for (sequence, entry) in page.entries.into_iter().rev() {
            let fact = match entry {
                LocalRecord::CenteredNotice(text) => HistoryFact::Notice(text),
                LocalRecord::Captured(record) => match record.content {
                    RecordContent::BotDispatch { link } => HistoryFact::BotDispatch(link),
                    RecordContent::Btw { exchange } => HistoryFact::Btw(exchange),
                    RecordContent::CallbackBatch { rows } => HistoryFact::CallbackBatch(rows),
                    RecordContent::CallbackSilent { .. } => HistoryFact::CallbackSilent,
                    RecordContent::User { text } => HistoryFact::User(text),
                    RecordContent::Assistant {
                        text,
                        completed_unix_ms,
                    } => HistoryFact::Assistant {
                        text,
                        completed_unix_ms,
                        interrupted: false,
                    },
                    RecordContent::InterruptedReply {
                        text,
                        interrupted_unix_ms,
                    } => HistoryFact::Assistant {
                        text,
                        completed_unix_ms: Some(interrupted_unix_ms),
                        interrupted: true,
                    },
                    RecordContent::RunOutcome {
                        outcome: RunOutcome::Interrupted,
                    } => HistoryFact::Notice("Interrupted".into()),
                    RecordContent::RunOutcome {
                        outcome: RunOutcome::Failed,
                    } => HistoryFact::Notice("Turn failed".into()),
                    RecordContent::ToolSummary {
                        tool,
                        summary,
                        facts,
                        preview,
                    } => match preview {
                        Some((tool, mut snapshot)) => {
                            snapshot.raw_call = None;
                            HistoryFact::ToolSnapshot {
                                tool,
                                summary,
                                facts,
                                snapshot: *snapshot,
                            }
                        }
                        None => HistoryFact::Tool {
                            tool,
                            summary,
                            facts,
                        },
                    },
                    _ => continue,
                },
            };
            let entry = HistoryEntry {
                sequence: sequence.sequence(),
                fact,
            };
            encoded.clear();
            serde_json::to_writer(&mut encoded, &entry)?;
            bytes += encoded.len() + usize::from(!entries.is_empty());
            if bytes > e_runtime::local_ipc::MAX_FRAME_BYTES {
                let oldest: &HistoryEntry = entries
                    .last()
                    .context("History record exceeds local IPC frame limit")?;
                next = Watermark::from_sequence(oldest.sequence);
                break;
            }
            entries.push(entry);
        }
        entries.reverse();
    }
    let message = ServerMessage::History {
        before: next.map(Watermark::sequence),
        entries,
    };
    Ok((Arc::new(message), next))
}

#[cfg(test)]
mod history_tests;
