mod returns;
mod session;
#[cfg(test)]
mod tests;
mod watches;
mod writes;
use super::work::Outcome;

use crate::{delegation::command, storage::RunId};
use std::path::PathBuf;
use tokio::sync::watch;

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{
        timeline::{ContentBlock, LifecycleOutcome, TurnStop},
        AgentStatus, InteractionEvent, ModelSelection, SessionEvent, TimelineEvent, TimelineFact,
    },
    shared_session::{
        ChildDecision, ChildResponse, ChildReview, ChildTaskStatus, Route, TaskReturn, Update,
    },
    AgentEvent, AgentRequest, BackendId, Binding, ExecutionBoundary, OperationId, PromptInput,
};
use serde_json::{json, Value};

use crate::{
    backends::pi::process::PiLaunchOptions,
    delegation::{
        self, Action, Bridge, Caller, ChildArgs, ChildLaunch, ChildTask, Delegation, Launch,
        NativeDelivery, NativeLaunch, Parent, PendingInteraction, Progress, Request, Response,
        Targets,
    },
    model_aliases::Snapshot,
    storage::{
        AppTask, Conversation, ReturnEvidence, TaskChildState, TaskId, DELEGATION_BATCH_LIMIT,
    },
    worktrees,
};

use super::{activation, scheduler::Delivery, Actor};

pub type Startup = Option<Result<Value, String>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingResult {
    Job,
    Watch,
}

#[derive(Default)]
pub(super) struct Tasks {
    start_reply: Option<watch::Sender<Startup>>,
    launches: std::collections::HashMap<TaskId, (RunId, watch::Receiver<Startup>)>,
    limits: std::collections::HashMap<TaskId, (String, ExecutionBoundary)>,
    pub coordinator: Delegation,
    pub(super) watches: watches::Watches,
    pending_result: Option<PendingResult>,
    offer_retry: Option<tokio::time::Instant>,
    pub decisions: Vec<ChildDecision>,
    displays: TaskDisplays,
    pending_steer: Option<NativeDelivery>,
    delivery: Option<NativeDelivery>,
    callback: Option<CallbackObservation>,
    writes: writes::CallbackWrites,
    pub bridge: Option<(Binding, Bridge)>,
    awaiting_run: Option<AwaitingRun>,
    pub aliases: Option<Snapshot>,
    pub(super) receiver_deadline: Option<tokio::time::Instant>,
    pub(super) callbacks_paused: bool,
    stopping: std::collections::HashSet<String>,
    user_cancelled: std::collections::HashSet<TaskId>,
    started: bool,
}

struct ChildDisplay {
    status: ChildTaskStatus,
    tracked: Option<PathBuf>,
}

struct AwaitingRun {
    owner: e_runtime::operation::Attempt,
    deadline: tokio::time::Instant,
    request: Request,
}

#[derive(Default)]
struct TaskDisplays {
    rows: Vec<ChildTaskStatus>,
    // A ledger result can be offered before the actor joins its finished job.
    // Keep that row only for the terminal frontend's settlement update.
    joined_later: std::collections::HashSet<String>,
}

impl TaskDisplays {
    fn remove_callback(&mut self, id: &TaskId) -> Option<ChildTaskStatus> {
        let i = self.rows.iter().position(|row| row.task == id.as_str())?;
        if self.rows[i].returning() {
            Some(self.rows.remove(i))
        } else {
            self.joined_later
                .insert(id.as_str().into())
                .then(|| self.rows[i].clone())
        }
    }

    fn entered(&mut self, previews: &[delegation::CallbackPreview]) -> Vec<TaskReturn> {
        let Some(lead) = previews.first() else {
            return Vec::new();
        };
        previews
            .iter()
            .filter_map(|preview| {
                let row = self.remove_callback(&preview.id)?;
                Some(TaskReturn {
                    task: row.task,
                    batch: Some(lead.id.as_str().into()),
                    label: row.label,
                    succeeded: preview.succeeded,
                    first_line: preview.first_line.clone(),
                    command_log: row.command_log,
                })
            })
            .collect()
    }
}

struct CallbackObservation {
    batch: TaskId,
    visible: bool,
    failed: bool,
    pi_completed: bool,
}

impl CallbackObservation {
    // True only on the first visible activity. A tool draft is not a call.
    fn observe(&mut self, event: &AgentEvent) -> bool {
        let fact = match event {
            AgentEvent::Interaction(InteractionEvent::Error { .. }) => {
                self.failed = true;
                return false;
            }
            AgentEvent::Timeline(TimelineEvent::Append(record)) => match &record.fact {
                TimelineFact::ToolSnapshot { fact, .. } => fact.as_ref(),
                fact => fact,
            },
            _ => return false,
        };
        let visible = match fact {
            TimelineFact::AssistantChunk {
                text, reasoning, ..
            } => !text.trim().is_empty() || !reasoning.trim().is_empty(),
            TimelineFact::AssistantMessage {
                text,
                reasoning,
                content,
                ..
            } => {
                !text.trim().is_empty()
                    || !reasoning.trim().is_empty()
                    || content.iter().any(|part| match part {
                        ContentBlock::Text(text) | ContentBlock::Reasoning(text) => {
                            !text.trim().is_empty()
                        }
                        ContentBlock::Image { .. } => true,
                        ContentBlock::Custom { .. } => false,
                    })
            }
            TimelineFact::ToolCall(_)
            | TimelineFact::ToolResult { .. }
            | TimelineFact::SubagentStarted { .. } => true,
            TimelineFact::TurnEnd {
                reason,
                error_message,
                error_code,
            } => {
                let reason = reason.as_deref();
                self.failed |= error_message.is_some()
                    || error_code.is_some()
                    || reason.is_some_and(|reason| {
                        reason == "error" || TurnStop::from_reason(reason).is_some()
                    });
                self.pi_completed = reason == Some("stop");
                false
            }
            TimelineFact::ResponseMetrics {
                outcome: Some(LifecycleOutcome::Failure | LifecycleOutcome::Cancelled),
                ..
            } => {
                self.failed = true;
                false
            }
            _ => false,
        };
        visible && self.activity()
    }

    fn activity(&mut self) -> bool {
        !std::mem::replace(&mut self.visible, true)
    }
}

impl Tasks {
    pub(super) fn snapshot(&self) -> Vec<ChildTaskStatus> {
        self.displays
            .rows
            .iter()
            .filter(|row| !self.displays.joined_later.contains(&row.task))
            .cloned()
            .collect()
    }

    pub(super) fn await_start(&mut self, reply: watch::Sender<Startup>) {
        self.start_reply = Some(reply);
    }

    pub(super) fn entered_steer(&self) -> bool {
        self.pending_steer.is_none()
            && self
                .delivery
                .as_ref()
                .is_some_and(|delivery| delivery.steered)
    }

    pub(super) fn delivering(&self) -> bool {
        self.pending_steer.is_some()
            || self.delivery.is_some()
            || self.coordinator.awaiting_receipt()
    }

    pub(super) fn real_work(&self) -> bool {
        self.in_progress() || self.pending_result.is_some()
    }

    pub(super) fn in_progress(&self) -> bool {
        self.delivering()
            || self.coordinator.has_live_children()
            || self.writes.repairing_producers()
            || self.watches.ready()
    }

    pub(super) fn watch_callback(&self) -> bool {
        self.coordinator.watch_callback()
            || self
                .delivery
                .as_ref()
                .is_some_and(|d| d.watch() && d.active_callback().is_some())
    }

    fn can_wake(&self, local_controller: bool) -> bool {
        !self.callbacks_paused
            && match self.pending_result {
                None => false,
                Some(PendingResult::Watch) => local_controller,
                Some(PendingResult::Job) => true,
            }
    }

    pub(super) fn holds_shutdown(&self, local_controller: bool, held: bool) -> bool {
        (!held && self.can_wake(local_controller)) || self.in_progress() || self.writes.settling()
    }

    pub(super) fn has_callback_work(&self) -> bool {
        self.watches.waiting()
            || self.pending_result.is_some()
            || self.coordinator.has_live_children()
            || !self.displays.rows.is_empty()
    }

    pub(super) fn has_owned_jobs(&self) -> bool {
        self.writes.settling()
            || self.writes.repairing_producers()
            || self.pending_result.is_some()
            || self
                .bridge
                .as_ref()
                .is_some_and(|(_, bridge)| self.coordinator.has_jobs_for(bridge.task_epoch()))
    }

    async fn refresh_results(
        &mut self,
        lease: &Conversation,
        parent: &Parent,
    ) -> anyhow::Result<()> {
        let page = lease
            .ready_returns(
                Some(parent.destination(true)),
                true,
                0,
                None,
                crate::storage::WATCH_LIMIT as usize + 1,
            )
            .await?;
        self.pending_result = if page
            .rows
            .iter()
            .any(|r| r.task.target_agent != crate::storage::WATCH_TARGET)
        {
            Some(PendingResult::Job)
        } else if !page.rows.is_empty() {
            Some(PendingResult::Watch)
        } else {
            None
        };
        if self.pending_result.is_none() {
            self.offer_retry = None;
            self.receiver_deadline = None;
        }
        Ok(())
    }

    pub(super) fn reserved_watch(&self, input: bool) -> bool {
        let delivery = if input {
            &self.delivery
        } else {
            &self.pending_steer
        };
        delivery.as_ref().is_some_and(NativeDelivery::watch)
    }

    fn reservation(&mut self, mode: Delivery) -> &mut Option<NativeDelivery> {
        match mode {
            Delivery::Input => &mut self.delivery,
            Delivery::Steer => &mut self.pending_steer,
        }
    }

    async fn offer(
        &mut self,
        lease: &Conversation,
        parent: &Parent,
        backend: BackendId,
        mode: Delivery,
        watches: bool,
    ) -> anyhow::Result<Option<PromptInput>> {
        ensure!(
            self.reservation(mode).is_none(),
            "Callback already reserved"
        );
        let Some((delivery, prompt)) = NativeDelivery::begin(
            lease,
            parent.destination(watches),
            &self.displays.rows,
            self.bridge.is_some(),
            backend,
            match mode {
                Delivery::Steer => crate::storage::ReturnMode::Steer,
                Delivery::Input => crate::storage::ReturnMode::Idle,
            },
        )
        .await?
        else {
            self.pending_result = None;
            return Ok(None);
        };
        *self.reservation(mode) = Some(delivery);
        Ok(Some(prompt))
    }

    pub(super) fn admission_deadline(&self) -> Option<tokio::time::Instant> {
        self.awaiting_run.as_ref().map(|wait| wait.deadline)
    }

    pub(super) fn owns_delivery(&self, operation: Option<OperationId>) -> bool {
        self.delivery
            .as_ref()
            .is_some_and(|delivery| delivery.owns(operation))
    }

    fn command_callback(&self) -> Option<&TaskId> {
        self.coordinator.command_callback().or_else(|| {
            self.delivery
                .as_ref()
                .filter(|delivery| delivery.active_callback().is_some())
                .and_then(NativeDelivery::command_callback)
        })
    }

    pub(super) fn active_callback(&self) -> Option<&TaskId> {
        self.coordinator.active_callback().or_else(|| {
            self.delivery
                .as_ref()
                .and_then(NativeDelivery::active_callback)
        })
    }

    pub(super) fn replace_parent(
        &mut self,
        binding: Binding,
        bridge: Option<Bridge>,
        aliases: Option<Snapshot>,
    ) {
        self.launches.clear();
        self.limits.clear();
        self.bridge = bridge.map(|bridge| (binding, bridge));
        self.aliases = aliases;
        self.offer_retry = None;
        self.pending_result = None;
        self.receiver_deadline = None;
    }
}

pub(super) async fn receive(bridge: &mut Option<(Binding, Bridge)>) -> (Binding, Request) {
    match bridge {
        Some((binding, endpoint)) => (*binding, endpoint.recv().await),
        None => std::future::pending().await,
    }
}

impl Actor {
    pub(super) fn finish_start(&mut self, error: Option<&str>) {
        let Some(reply) = self.tasks.start_reply.take() else {
            return;
        };
        let status = if let Some(reason) = error {
            Err(format!("Session {}: {reason}", self.id.as_str()))
        } else {
            Ok(
                json!({"conversation":self.id.as_str(),"workspace":self.cwd,"agent":self.backend.name(),"route":self.live_model,"submitted":true}),
            )
        };
        reply.send_replace(Some(status));
    }

    async fn start_independent(
        &mut self,
        parent: &Parent,
        caller: &Caller,
        action: Action,
    ) -> anyhow::Result<watch::Receiver<Startup>> {
        let plan = match self
            .tasks
            .prepare_session(self.backend, &self.cwd, parent, caller, action)
            .await?
        {
            session::Launch::Existing(monitor) => return Ok(monitor),
            session::Launch::New(plan) => plan,
        };
        #[cfg(feature = "acceptance")]
        crate::acceptance::session(&plan.cwd, &plan.route)?;
        let new = activation::New {
            backend: plan.route.backend,
            cwd: Some(plan.cwd),
            executable: self.executable_for(plan.route.backend),
            route: plan.route.model,
            project_approval: None,
        };
        let registry = self.registry.upgrade().context("Session service stopped")?;
        let monitor = registry.start_independent(
            &self.id,
            new,
            plan.prompt,
            plan.title,
            None,
            self.local_controller(),
        )?;
        self.tasks
            .remember_session(plan.key, plan.run, monitor.clone());
        Ok(monitor)
    }

    fn task_parent(&self) -> anyhow::Result<Parent> {
        let (_, endpoint) = self
            .tasks
            .bridge
            .as_ref()
            .context("Send an ordinary message to attach the parent first")?;
        let (binding, run) = self.log.as_ref().expect("committed binding").task_parent();
        Ok(Parent {
            binding,
            epoch: endpoint.task_epoch(),
            run,
        })
    }

    pub(super) async fn start_child(&mut self, agent: &str, brief: String) -> anyhow::Result<()> {
        ensure!(
            self.bot.is_none(),
            "Workspace Bot requires e_bot assignments"
        );
        ensure!(
            self.assignment.is_none(),
            "Wait for the assigned session to finish before starting manual tasks"
        );
        ensure!(
            !self.operations.busy(),
            "Wait for native resource controls to settle"
        );
        let parent = self.task_parent()?;
        ensure!(
            !self.tasks.coordinator.awaiting_receipt(),
            "Wait for the Pi result follow-up to settle before delegating"
        );
        let targets = Targets;
        ensure!(
            !brief.trim_start().starts_with("--"),
            "Use /delegate <{}> <brief>; manual launch options are unavailable",
            targets.names().join("|")
        );
        let backend = targets.resolve(agent)?;
        let (cwd, _) = self.child_workspace(None, None).await?;
        let task = ChildTask::new(TaskId::random()?, None, brief)?;
        self.admit_child(
            &parent,
            self.child_launch(backend, cwd, None, ExecutionBoundary::Native)?,
            task,
            None,
        )
        .await?;
        Ok(())
    }

    pub(super) fn child_launch(
        &self,
        backend: BackendId,
        cwd: PathBuf,
        route: Option<ModelSelection>,
        execution: ExecutionBoundary,
    ) -> anyhow::Result<Launch> {
        let executable = self.executable_for(backend);
        if backend == BackendId::Pi {
            // Start from native defaults, not the interactive parent's launch options.
            let mut options = PiLaunchOptions::for_cwd(cwd);
            if let Some(path) = executable {
                ensure!(
                    path.is_absolute(),
                    "Configure an absolute native Pi executable path"
                );
                options.executable = path
                    .into_os_string()
                    .into_string()
                    .ok()
                    .context("Pi executable path must be UTF-8")?;
            }
            options.execution = execution;
            options.initial_route = route;
            options.shared_extension_ui = true;
            options.delegated_child = true;
            return Ok(Launch::Pi {
                options: Box::new(options),
                compaction_path: crate::model_aliases::config_dir().join("compaction-model.json"),
            });
        }
        let mut native = NativeLaunch::defaults(backend, cwd);
        native.execution = execution;
        native.delegated_child = true;
        if executable.is_some() {
            native = native.with_executable(executable);
        }
        Ok(Launch::Native(native, route))
    }

    async fn child_workspace(
        &self,
        cwd: Option<String>,
        worktree: Option<String>,
    ) -> anyhow::Result<(PathBuf, Option<String>)> {
        ensure!(
            cwd.is_none() || worktree.is_none(),
            "Specify worktree or cwd, not both"
        );
        let selector = if let Some(cwd) = cwd {
            ensure!(!cwd.trim().is_empty(), "Specify an existing worktree path");
            Some(
                std::path::absolute(self.cwd.join(cwd))?
                    .into_os_string()
                    .into_string()
                    .ok()
                    .context("Worktree path must be UTF-8")?,
            )
        } else {
            worktree
        };
        if let Some(selector) = selector {
            let (path, branch) =
                worktrees::delegated(&self.cwd, self.checkout.as_ref(), &selector).await?;
            if !worktrees::same_path(&path, &self.cwd) {
                self.store.check_ordinary_workspace(path.clone()).await?;
            }
            return Ok((path, branch));
        }
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        Ok((self.cwd.clone(), None))
    }

    async fn admit_child(
        &mut self,
        parent: &Parent,
        launch: Launch,
        task: ChildTask,
        worktree_branch: Option<String>,
    ) -> anyhow::Result<Value> {
        let (child, display) = self.prepare_child(launch, task, worktree_branch)?;
        #[cfg(feature = "acceptance")]
        crate::acceptance::children(std::slice::from_ref(&child))?;
        let lease = self.lease.as_ref().expect("committed lease");
        let (result, started) = self.tasks.coordinator.start(lease, parent, child).await?;
        if started {
            self.present_children(vec![display])?;
        }
        Ok(result)
    }

    fn prepare_child(
        &mut self,
        launch: Launch,
        task: ChildTask,
        worktree_branch: Option<String>,
    ) -> anyhow::Result<(ChildLaunch, ChildDisplay)> {
        let tracked = worktree_branch.as_ref().map(|_| launch.cwd().to_owned());
        let backend = launch.backend();
        ensure!(
            launch.executable_available(),
            "{}",
            delegation::missing_executable(backend)
        );
        let label = task.label().to_owned();
        let model = launch.route().map(|route| route.model.clone());
        let binding = self.allocate_binding()?;
        let callback =
            self.callback_policy(&label, backend, model.clone(), worktree_branch.clone());
        let status = ChildTaskStatus {
            watch_target: None,
            worktree_branch,
            command_log: None,
            task: task.id().as_str().into(),
            label,
            backend,
            model,
            started_unix_ms: delegation::unix_ms(),
            retrying: false,
            command: false,
            finished_unix_ms: None,
        };
        Ok((
            ChildLaunch {
                launch,
                binding,
                task,
                callback,
            },
            ChildDisplay { status, tracked },
        ))
    }

    fn present_children(&mut self, displays: Vec<ChildDisplay>) -> anyhow::Result<()> {
        self.tasks.started = true;
        let statuses: Vec<_> = displays
            .into_iter()
            .map(|display| {
                if let Some(path) = display.tracked {
                    self.store.adopt_worktree(&self.id, path);
                }
                display.status
            })
            .collect();
        self.tasks.displays.rows.extend(statuses.iter().cloned());
        for status in statuses {
            self.broadcast(Update::ChildTask(status))?;
        }
        Ok(())
    }

    fn delegation_scope(&self, parent: &Parent) -> anyhow::Result<String> {
        Ok(if let Some(callback) = self.tasks.active_callback() {
            format!("callback:{}", callback.as_str())
        } else {
            parent
                .run
                .as_ref()
                .context("No active parent run")?
                .as_str()
                .to_owned()
        })
    }

    async fn resolve_child_launch(
        &self,
        targets: Targets,
        args: &ChildArgs,
    ) -> anyhow::Result<(Launch, Option<String>)> {
        let backend = targets.resolve_child(&args.agent, args.execution)?;
        #[cfg(feature = "acceptance")]
        ensure!(
            !crate::acceptance::active() || args.model.is_some() || backend == BackendId::Dsh,
            "Acceptance requires explicit child models"
        );
        let (cwd, branch) = self
            .child_workspace(args.cwd.clone(), args.worktree.clone())
            .await?;
        let launch = if let Some(name) = &args.profile {
            ensure!(
                backend == BackendId::Codex && self.local_controller() && self.assignment.is_none(),
                "Profiles require a local Codex delegation outside Bot assignments"
            );
            ensure!(
                args.model.is_none() && args.reasoning_effort.is_none(),
                "Specify a profile or model and effort, not both"
            );
            let mut launch = self.child_launch(backend, cwd, None, args.execution)?;
            let Launch::Native(native, _) = &mut launch else {
                anyhow::bail!("Expected a native Codex child");
            };
            native.codex_profile = Some(crate::backends::codex::CodexProfile::named(name.clone())?);
            launch
        } else {
            let route = child_route(
                self.backend,
                self.live_model.as_ref().or(self.send_model.as_ref()),
                backend,
                args.model.as_deref(),
                args.reasoning_effort.clone(),
            )?;
            self.child_launch(backend, cwd, route, args.execution)?
        };
        Ok((launch, branch))
    }

    async fn admit_child_batch(
        &mut self,
        parent: &Parent,
        caller: &Caller,
        call_id: &str,
        tasks: Vec<ChildArgs>,
        reply: &tokio::sync::oneshot::Sender<Response>,
    ) -> anyhow::Result<Value> {
        ensure!(
            (2..=DELEGATION_BATCH_LIMIT).contains(&tasks.len()),
            "Provide 2–{DELEGATION_BATCH_LIMIT} delegation tasks in one call"
        );
        let scope = self.delegation_scope(parent)?;
        let (_, bridge) = self.tasks.bridge.as_ref().context("Task bridge retired")?;
        let batch = bridge.scoped_id(&format!("delegate_batch:{scope}"), caller, call_id)?;
        let targets = bridge.targets;
        let ids = tasks
            .iter()
            .enumerate()
            .map(|(i, args)| Bridge::batch_member_id(&batch, i, args))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let lease = self.lease.as_ref().expect("task lease").clone();
        let accepted = lease.batch_members(batch.clone()).await?;
        if accepted.is_empty() {
            let mut children = Vec::with_capacity(tasks.len());
            let mut displays = Vec::with_capacity(tasks.len());
            for (index, (args, id)) in tasks.into_iter().zip(ids.iter().cloned()).enumerate() {
                let (child, display) = async {
                    let (launch, branch) = self.resolve_child_launch(targets, &args).await?;
                    let task = ChildTask::new(id, args.label, args.prompt)?;
                    self.prepare_child(launch, task, branch)
                }
                .await
                .map_err(|error| anyhow::anyhow!("Delegation task {}: {error}", index + 1))?;
                children.push(child);
                displays.push(display);
            }
            ensure!(
                !reply.is_closed(),
                "Delegation batch caller disconnected before admission"
            );
            #[cfg(feature = "acceptance")]
            crate::acceptance::children(&children)?;
            self.tasks
                .coordinator
                .start_batch(&lease, parent, batch.clone(), children)
                .await?;
            self.present_children(displays)?;
        } else {
            ensure!(
                accepted == ids,
                "Application tool call identity was already used with another batch"
            );
        }
        Ok(
            json!({"batch_id":batch, "task_ids":ids, "next":"Continue or end your turn without polling. One callback arrives after all members settle."}),
        )
    }

    fn command_log(&self, id: &TaskId) -> PathBuf {
        command::log_path(&self.store.root, &self.id, id)
    }

    async fn owned_task(&self, parent: &Parent, id: &str) -> anyhow::Result<AppTask> {
        let task = delegation::lookup(self.lease.as_ref().expect("committed lease"), id).await?;
        ensure!(
            parent.owns(&task),
            "Application task belongs to a different parent binding"
        );
        Ok(task)
    }

    pub(super) async fn discard_queued_callback(&mut self, task: &str) -> anyhow::Result<()> {
        let task = TaskId::parse(task)?;
        let lease = self.lease.as_ref().context("No saved application tasks")?;
        let discarded = lease.discard_pending_callback(task).await?;
        ensure!(
            !discarded.is_empty(),
            "Callback is no longer queued and cannot be discarded"
        );
        self.refresh_returns().await?;
        self.discard_callbacks(discarded)
    }

    pub(super) async fn stop_assignment_children(
        &mut self,
        ids: Vec<TaskId>,
    ) -> anyhow::Result<()> {
        self.tasks.receiver_deadline = None;
        let parent = self.task_parent()?;
        let lease = self
            .lease
            .as_ref()
            .context("Missing assignment lease")?
            .clone();
        let mut retired = Vec::new();
        for id in ids {
            if self.tasks.stopping.contains(id.as_str()) {
                continue;
            }
            let Some(row) = self
                .tasks
                .displays
                .rows
                .iter()
                .find(|r| r.task == id.as_str())
            else {
                continue;
            };
            self.owned_task(&parent, id.as_str()).await?;
            if row.returning() {
                self.tasks.writes.retire_producer(&id);
                lease.retire_task_result(id.clone()).await?;
                retired.push(id);
            } else {
                self.tasks.coordinator.stop_job(&id)?;
                self.tasks.stopping.insert(id.as_str().into());
            }
        }
        if !retired.is_empty() {
            self.tasks.refresh_results(&lease, &parent).await?;
            self.discard_callbacks(retired)?;
        }
        self.sync_child_decisions()
    }

    pub(super) async fn stop_children(&mut self) -> anyhow::Result<()> {
        self.suppress_returns().await?;
        self.close_watches(true).await?;
        let mut result = Ok(());
        for row in self
            .tasks
            .displays
            .rows
            .iter()
            .filter(|row| !row.returning())
        {
            let id = TaskId::parse(&row.task)?;
            match self.tasks.coordinator.stop_job(&id) {
                Ok(()) => {
                    self.tasks.user_cancelled.insert(id);
                    self.tasks.stopping.insert(row.task.clone());
                }
                Err(error) => result = Err(error),
            }
        }
        self.sync_child_decisions().and(result)
    }

    pub(super) async fn cancel_child(&mut self, task: &str) -> anyhow::Result<()> {
        if self
            .tasks
            .displays
            .rows
            .iter()
            .any(|row| row.task == task && row.watch_target.is_some())
        {
            return self.unwatch(task, true).await;
        }
        // Controller cancellation follows the conversation, not the parent worker's lifetime.
        let lease = self.lease.as_ref().context("No saved application tasks")?;
        let task = delegation::lookup(lease, task).await?;
        self.tasks.coordinator.cancel(lease, &task).await?;
        if self
            .tasks
            .displays
            .rows
            .iter()
            .any(|row| row.task == task.id.as_str() && !row.returning())
        {
            self.tasks.user_cancelled.insert(task.id);
        }
        self.sync_child_decisions()
    }

    pub(super) async fn advance_bridge(&mut self) {
        let Some(wait) = self.tasks.awaiting_run.take() else {
            return;
        };
        if wait.request.reply.is_closed() {
            return;
        }
        let owner = wait.owner;
        if self.scheduler.foreground() == Some(owner)
            && self.operations.cancellation().is_none()
            && self.binding() == Some(owner.binding)
            && tokio::time::Instant::now() < wait.deadline
        {
            if let Some(log) = &self.log {
                if log.admitted_prompt() == Some(owner.operation)
                    || self.bot_turn()
                    || (self.assignment.is_some()
                        && self.tasks.owns_delivery(Some(owner.operation))
                        && self.tasks.active_callback().is_some())
                {
                    self.bridge_request(owner.binding, wait.request).await;
                    return;
                }
                if log.awaiting_admission(owner.operation) {
                    self.tasks.awaiting_run = Some(wait);
                    return;
                }
            }
        }
        let _ = wait.request.reply.send(Response::run_pending());
    }

    pub(super) async fn bridge_request(&mut self, binding: Binding, request: Request) {
        self.bridge_request_at(binding, request, tokio::time::Instant::now())
            .await;
    }

    pub(super) async fn bridge_request_at(
        &mut self,
        binding: Binding,
        request: Request,
        issued: tokio::time::Instant,
    ) {
        if request.reply.is_closed() && !matches!(request.action, Action::Receipt { .. }) {
            return;
        }
        let caller_matches = self.operations.cancellation().is_none()
            && match (&request.caller, self.backend) {
                (Caller::Mcp, backend) => {
                    self.tasks.bridge.as_ref().is_some_and(|(owner, bridge)| {
                        *owner == binding && bridge.owns_mcp(backend)
                    })
                }
                (Caller::Pi { session_id }, BackendId::Pi) => self.matches_session(session_id),
                _ => false,
            };
        let parent = match self.task_parent() {
            Ok(parent) if caller_matches && self.binding() == Some(binding) => parent,
            _ => {
                if matches!(request.action, Action::Bot { .. }) {
                    self.reject_inactive_bot(request);
                    return;
                }
                let _ = request.reply.send(Response::error(
                    403,
                    "Parent binding or session is no longer active",
                ));
                return;
            }
        };
        let Request {
            caller,
            action,
            reply,
        } = request;
        let managed = matches!(
            action,
            Action::Delegate { .. }
                | Action::DelegateBatch { .. }
                | Action::Status { .. }
                | Action::Cancel { .. }
        );
        let independent = matches!(
            action,
            Action::SpawnSession { .. }
                | Action::Command { .. }
                | Action::CommandStatus { .. }
                | Action::CommandCancel { .. }
                | Action::CommandWatch { .. }
                | Action::CommandOutput { .. }
        );
        if (self.bot.is_some() && managed)
            || (matches!(action, Action::DelegateBatch { .. }) && self.last_assignment.is_some())
            || (independent && (self.bot.is_some() || self.last_assignment.is_some()))
        {
            let _ = reply.send(Response::error(
                403,
                "Tool unavailable for this project role",
            ));
            return;
        }
        if matches!(action, Action::Receive) && matches!(caller, Caller::Pi { .. }) {
            self.tasks.coordinator.register_receiver(reply);
            return;
        }
        if matches!(caller, Caller::Pi { .. }) {
            match action {
                Action::CommandWatch { task_id } => {
                    match TaskId::parse(&task_id)
                        .map_err(anyhow::Error::from)
                        .and_then(|id| self.tasks.coordinator.watch_command(&id, parent.epoch))
                    {
                        Ok(mut rx) => {
                            tokio::spawn(async move {
                                let _ = rx.wait_for(|v| *v).await;
                                let _ = reply.send(Response::ok(json!({"cancel":true})));
                            });
                        }
                        Err(error) => {
                            let _ = reply.send(Response::error(409, error));
                        }
                    }
                    return;
                }
                Action::CommandOutput {
                    task_id,
                    output,
                    replace,
                    finished,
                    exit_code,
                } => {
                    let result = async {
                        let id = TaskId::parse(&task_id)?;
                        let task = self.owned_task(&parent, &task_id).await?;
                        ensure!(task.target_agent == "command", "Not a command");
                        self.tasks
                            .coordinator
                            .pi_output(&id, output, replace, finished, exit_code)
                            .await
                    }
                    .await;
                    let _ = reply.send(match result {
                        Ok(()) => Response::ok(json!({})),
                        Err(err) => Response::error(409, err),
                    });
                    return;
                }
                _ => {}
            }
        }
        let log = self.log.as_ref().expect("owned parent binding");
        let ordinary_run = self.tasks.delivery.is_none()
            && !self.tasks.coordinator.awaiting_receipt()
            && log.ordinary_admitted();
        let memory = matches!(action, Action::Memory { .. })
            || matches!(&action, Action::ToolHelp { name, .. } if name == "e_memory");
        let allowed = match &action {
            _ if memory && self.bot.is_some() => self.bot_turn(),
            _ if memory => ordinary_run,
            Action::Bot { .. } => self.bot_turn(),
            Action::Capabilities
            | Action::Svg {}
            | Action::ToolHelp { .. }
            | Action::WorkspaceConfigHelp {}
            | Action::Receipt { .. }
            | Action::RefreshAliases => true,
            Action::Delegate { .. }
            | Action::DelegateBatch { .. }
            | Action::Status { .. }
            | Action::Cancel { .. } => ordinary_run || self.tasks.active_callback().is_some(),
            Action::SpawnSession { .. } => ordinary_run,
            Action::SessionList(_)
            | Action::SessionStatus { .. }
            | Action::SessionSearch { .. }
            | Action::SessionRead { .. }
            | Action::SessionWatch { .. }
            | Action::SessionUnwatch { .. }
            | Action::SessionWatches {} => {
                ordinary_run
                    || self.tasks.watch_callback()
                    || (!self.tasks.coordinator.awaiting_receipt() && log.admitted())
            }
            Action::Command { .. }
            | Action::CommandStatus { .. }
            | Action::CommandCancel { .. }
                if self.tasks.watch_callback() && !ordinary_run =>
            {
                false
            }
            Action::Command { .. }
            | Action::CommandStatus { .. }
            | Action::CommandCancel { .. }
                if self.tasks.command_callback().is_some() =>
            {
                true
            }
            _ => !self.tasks.coordinator.awaiting_receipt() && log.admitted(),
        };
        if !allowed {
            if matches!(action, Action::Bot { .. }) || (memory && self.bot.is_some()) {
                self.defer_bot_call(
                    binding,
                    issued,
                    Request {
                        caller,
                        action,
                        reply,
                    },
                );
                return;
            }
            // The first MCP call can beat the same prompt's admission on stdout.
            // Wait for that exact run, never treating the call itself as proof.
            if let Some(owner) = self.scheduler.foreground().filter(|owner| {
                matches!(caller, Caller::Mcp)
                    && self.tasks.awaiting_run.is_none()
                    && owner.binding == binding
                    && ((!self.tasks.delivering()
                        && (self.scheduler.prompt() == Some(owner.operation)
                            || self.bot_wake(Some(owner.operation))))
                        || (self.assignment.is_some()
                            && managed
                            && self.tasks.owns_delivery(Some(owner.operation))))
                    && log.awaiting_admission(owner.operation)
            }) {
                self.tasks.awaiting_run = Some(AwaitingRun {
                    owner,
                    deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
                    request: Request {
                        caller,
                        action,
                        reply,
                    },
                });
                return;
            }
            let _ = reply.send(Response::run_pending());
            return;
        }
        if managed && self.last_assignment.is_some() {
            let callback = self.tasks.active_callback();
            if !self
                .assignment
                .as_ref()
                .is_some_and(|job| job.permits_task(&parent, callback, &action))
            {
                let _ = reply.send(Response::error(403, "No matching assignment or child task"));
                return;
            }
        }
        if matches!(
            action,
            Action::SessionList(_)
                | Action::SessionStatus { .. }
                | Action::SessionWatch { .. }
                | Action::SessionUnwatch { .. }
                | Action::SessionWatches {}
                | Action::SessionSearch { .. }
                | Action::SessionRead { .. }
        ) && !self.local_controller()
        {
            let _ = reply.send(Response::error(
                403,
                "Cross-session observation requires a live local controller",
            ));
            return;
        }
        if let Err(error) = self.check_project_observation(&action).await {
            let _ = reply.send(Response::error(403, error));
            return;
        }
        if let Action::Bot { call_id, request } = action {
            self.bot_request(&parent, &caller, &call_id, request, reply, issued)
                .await;
            return;
        }
        if !matches!(action, Action::Receipt { .. } | Action::RefreshAliases)
            && self.tasks.active_callback().is_some()
            && self
                .tasks
                .callback
                .as_mut()
                .is_some_and(CallbackObservation::activity)
        {
            self.update_callback_silence(None).await;
        }
        if matches!(action, Action::SpawnSession { .. }) {
            match self.start_independent(&parent, &caller, action).await {
                Ok(monitor) => session::reply_to_launch(monitor, reply),
                Err(error) => {
                    let _ = reply.send(Response::error(409, error));
                }
            }
            return;
        }
        let action = match action {
            Action::SessionRead {
                conversation_id,
                read,
            } if read.grant.is_some()
                || matches!(
                    read.field,
                    Some(
                        crate::storage::context::Field::Arguments
                            | crate::storage::context::Field::Result
                    )
                ) =>
            {
                self.history_snapshot_request(&parent, Some(conversation_id), read, reply)
                    .await;
                return;
            }

            Action::HistoryRead(read)
                if read.grant.is_some()
                    || matches!(
                        read.field,
                        Some(
                            crate::storage::context::Field::Arguments
                                | crate::storage::context::Field::Result
                        )
                    ) =>
            {
                self.history_snapshot_request(&parent, None, read, reply)
                    .await;
                return;
            }
            action => action,
        };
        #[cfg(feature = "acceptance")]
        let tool = crate::acceptance::tool(&action);
        let result = match action {
            Action::DelegateBatch { tasks, call_id } => {
                self.admit_child_batch(&parent, &caller, &call_id, tasks, &reply)
                    .await
            }
            action => self.bridge_action(&parent, &caller, action).await,
        };
        let response = match result {
            Ok(body) => {
                #[cfg(feature = "acceptance")]
                if let Some(tool) = tool {
                    let _ = crate::acceptance::observed(tool);
                }
                Response::ok(body)
            }
            Err(error) => Response::error(409, error),
        };
        let _ = reply.send(response);
    }

    async fn bridge_action(
        &mut self,
        parent: &Parent,
        caller: &Caller,
        action: Action,
    ) -> anyhow::Result<Value> {
        let (_, bridge) = self.tasks.bridge.as_ref().context("Task bridge retired")?;
        match action {
            Action::WorkspaceConfigHelp {} => Ok(json!({
                "path": ".eagent/actions.toml",
                "reference": include_str!("workspace_actions.txt"),
            })),
            Action::Svg {} => Ok(delegation::svg::guide(self.subscriptions.svg_palette())),
            Action::ToolHelp { name, operation } => {
                if name == "e_memory" {
                    ensure!(
                        self.memory_run(),
                        "Project memory is unavailable on this turn"
                    );
                }
                bridge.catalog().help(&name, operation.as_deref())
            }
            Action::Memory { request, call_id } => {
                let key = if request.is_edit() && self.bot.is_some() {
                    Some(bridge.task_id(
                        parent.run.as_ref().context("Missing admitted run")?,
                        caller,
                        &call_id,
                    )?)
                } else {
                    None
                };
                self.memory_action(request, key).await
            }
            Action::SessionList(list) => Ok(crate::storage::Inspection::new(Some(
                self.store.root.clone(),
            ))
            .session_list(
                self.id.clone(),
                self.cwd.to_string_lossy().into_owned(),
                list,
            )
            .await?),
            Action::SessionWatch {
                conversation_id,
                purpose,
            } => self.session_watch(parent, conversation_id, purpose).await,
            Action::SessionUnwatch { watch_id } => {
                self.owned_task(parent, &watch_id).await?;
                self.unwatch(&watch_id, true).await?;
                Ok(json!({"watch_id":watch_id, "status":"cancelled"}))
            }
            Action::SessionWatches {} => self.session_watches().await,
            Action::SessionStatus { conversation_id } => {
                self.observe_session(conversation_id).await
            }
            Action::SessionSearch {
                conversation_id,
                search,
            } => Ok(
                crate::storage::Inspection::new(Some(self.store.root.clone()))
                    .session_search(conversation_id, search)
                    .await?,
            ),
            Action::SessionRead {
                conversation_id,
                read,
            } => Ok(
                crate::storage::Inspection::new(Some(self.store.root.clone()))
                    .session_read(conversation_id, read)
                    .await?,
            ),
            Action::ResolveModelAlias { letter } => {
                ensure!(
                    matches!(caller, Caller::Mcp),
                    "Use the Pi companion for alias lookup"
                );
                let (agent, model, thinking) = crate::model_aliases::resolve(letter).await?;
                Ok(json!({"agent":agent,"model":model,"thinking":thinking}))
            }
            Action::HistorySearch(search) => Ok(self
                .lease
                .as_ref()
                .expect("committed lease")
                .agent_history_search(parent.binding.clone(), search)
                .await?),
            Action::HistoryRead(read) => Ok(self
                .lease
                .as_ref()
                .expect("committed lease")
                .agent_history_read(parent.binding.clone(), read)
                .await?),
            Action::RefreshAliases => {
                self.tasks
                    .aliases
                    .as_mut()
                    .context("No active Pi alias snapshot")?
                    .refresh()
                    .await?;
                Ok(json!({}))
            }
            Action::Capabilities
                if self.bot.is_some()
                    || (self.last_assignment.is_some() && self.assignment.is_none()) =>
            {
                Ok(
                    json!({"targets":[],"session_targets":[],"workspace_bot":self.bot.is_some(), "observation":bridge.catalog().names_with_prefix("e_session_"), "watch_limit":crate::storage::WATCH_LIMIT}),
                )
            }
            Action::Capabilities => {
                let lease = self.lease.as_ref().expect("committed lease");
                let mut result = bridge.targets.capabilities(
                    self.backend,
                    lease.active_task_count().await?,
                    |backend| {
                        Ok(self
                            .child_launch(
                                backend,
                                self.cwd.clone(),
                                None,
                                ExecutionBoundary::Native,
                            )?
                            .executable_available())
                    },
                );
                result["model_alias"] = json!("resolve_model_alias");
                result["history"] = json!(bridge.catalog().names_with_prefix("e_history_"));
                if self.assignment.is_some() {
                    return self.assignment_capabilities(result).await;
                }
                if self.backend == BackendId::Pi {
                    result["commands"] = json!({"active":lease.active_commands().await?,"limit":crate::storage::COMMAND_LIMIT});
                }
                result["delegate_batch_limit"] = json!(DELEGATION_BATCH_LIMIT);
                result["session_targets"] = json!(Targets::SESSIONS.map(BackendId::name));
                result["observation"] = json!(bridge.catalog().names_with_prefix("e_session_"));
                result["watch_limit"] = json!(crate::storage::WATCH_LIMIT);
                Ok(result)
            }
            Action::Command {
                command,
                cwd,
                timeout,
                label,
                call_id,
            } => {
                ensure!(
                    self.backend == BackendId::Pi,
                    "Background commands require native Pi Bash; use your native command tool instead"
                );
                let id = if let Some(callback) = self.tasks.command_callback() {
                    bridge.scoped_id(&format!("command:{}", callback.as_str()), caller, &call_id)?
                } else {
                    bridge.task_id(
                        parent.run.as_ref().context("No active run")?,
                        caller,
                        &call_id,
                    )?
                };
                let cwd = self.cwd.join(cwd.unwrap_or_default()).canonicalize()?;
                ensure!(cwd.is_dir(), "Command directory does not exist");
                let label =
                    delegation::task_label(&id, Some(label.unwrap_or_else(|| "Command".into())))?;
                #[cfg(feature = "acceptance")]
                crate::acceptance::command(&cwd, &command, timeout.unwrap_or(3600))?;
                let callback = self.callback_policy(&label, self.backend, None, None);
                let spec = command::Spec {
                    id: id.clone(),
                    command,
                    cwd,
                    timeout: timeout.unwrap_or(3600),
                    log: self.command_log(&id),
                };
                let (mut result, started) = self
                    .tasks
                    .coordinator
                    .start_command(
                        self.lease.as_ref().expect("task lease"),
                        parent,
                        spec,
                        callback,
                    )
                    .await?;
                if started {
                    let status = ChildTaskStatus {
                        watch_target: None,
                        task: id.as_str().into(),
                        label,
                        backend: self.backend,
                        model: None,
                        worktree_branch: None,
                        command_log: Some(self.command_log(&id)),
                        started_unix_ms: delegation::unix_ms(),
                        retrying: false,
                        command: true,
                        finished_unix_ms: None,
                    };
                    self.tasks.started = true;
                    self.tasks.displays.rows.push(status.clone());
                    self.broadcast(Update::ChildTask(status))?;
                    if self.backend == BackendId::Pi {
                        result["execute"] = json!(true);
                    }
                }
                Ok(result)
            }
            Action::CommandStatus { task_id, offset } => {
                let task = self.owned_task(parent, &task_id).await?;
                ensure!(task.target_agent == "command", "Not a command");
                let mut result = delegation::status(&task);
                result["log"] = delegation::command_log(&self.store.root, &task, offset).await?;
                Ok(result)
            }
            Action::CommandCancel { task_id } => {
                let task = self.owned_task(parent, &task_id).await?;
                ensure!(task.target_agent == "command", "Not a command");
                self.tasks
                    .coordinator
                    .cancel(self.lease.as_ref().expect("task lease"), &task)
                    .await
            }
            Action::Bot { .. }
            | Action::SpawnSession { .. }
            | Action::DelegateBatch { .. }
            | Action::CommandWatch { .. }
            | Action::CommandOutput { .. } => anyhow::bail!("Invalid bridge action"),
            Action::Delegate {
                agent,
                execution,
                prompt,
                label,
                cwd,
                worktree,
                profile,
                model,
                reasoning_effort,
                call_id,
            } => {
                let args = ChildArgs {
                    agent,
                    execution,
                    prompt,
                    label,
                    cwd,
                    worktree,
                    profile,
                    model,
                    reasoning_effort,
                };
                let (launch, branch) = self.resolve_child_launch(bridge.targets, &args).await?;
                let scope = self.delegation_scope(parent)?;
                let id = bridge.scoped_id(&scope, caller, &call_id)?;
                self.tasks.limits.retain(|_, (owner, _)| owner == &scope);
                ensure!(
                    self.tasks
                        .limits
                        .get(&id)
                        .is_none_or(|(_, original)| *original == execution),
                    "Application tool call identity was already used with another execution limit"
                );
                let assigned_route = if let Some(job) = &self.assignment {
                    ensure!(args.model.is_some(), "Specify an exact enabled agent, provider/model-id and effort from e_capabilities");
                    let selection = Route {
                        backend: launch.backend(),
                        model: launch.route().cloned(),
                    };
                    job.check_child_route(&id, &selection)?;
                    self.require_enabled_route(&selection).await?;
                    Some(selection)
                } else {
                    None
                };
                let result = self
                    .admit_child(
                        parent,
                        launch,
                        ChildTask::new(id.clone(), args.label, args.prompt)?,
                        branch,
                    )
                    .await?;
                if let (Some(job), Some(route)) = (&mut self.assignment, assigned_route) {
                    job.track_child(id.clone(), route);
                }
                self.tasks.limits.insert(id, (scope, execution));
                Ok(result)
            }
            Action::Status { task_id } => {
                let task = self.owned_task(parent, &task_id).await?;
                ensure!(
                    task.target_agent != crate::storage::WATCH_TARGET,
                    "Use e_session_watches"
                );
                Ok(delegation::status(&task))
            }
            Action::Cancel { task_id } => {
                let task = self.owned_task(parent, &task_id).await?;
                ensure!(
                    task.target_agent != crate::storage::WATCH_TARGET,
                    "Use e_session_unwatch"
                );
                let result = self
                    .tasks
                    .coordinator
                    .cancel(self.lease.as_ref().expect("committed lease"), &task)
                    .await?;
                self.sync_child_decisions()?;
                Ok(result)
            }
            Action::Receipt { task_id, receipt } if matches!(caller, Caller::Pi { .. }) => {
                let task = TaskId::parse(&task_id)?;
                let receipt = self.tasks.coordinator.receipt(&task, &receipt)?;
                let consumed = self.finish_pi_callback(receipt).await?;
                let status = if consumed { "consumed" } else { "accepted" };
                Ok(json!({"task_id": task, "status":status}))
            }
            Action::Receive | Action::Receipt { .. } => {
                anyhow::bail!("Result receipts are available only to Pi parents")
            }
        }
    }

    pub(super) fn answer_child(
        &mut self,
        task: &str,
        response: ChildResponse,
    ) -> anyhow::Result<()> {
        ensure!(
            self.operations.cancellation().is_none(),
            "The session is stopping"
        );
        let task = TaskId::parse(task)?;
        let request = match response {
            ChildResponse::Approval { key, decision } => {
                AgentRequest::DecideApproval { key, decision }
            }
            ChildResponse::Answers {
                request_id,
                answers,
            } => AgentRequest::AnswerQuestions {
                request_id,
                answers,
            },
            ChildResponse::CancelQuestions { request_id } => {
                AgentRequest::CancelQuestions { request_id }
            }
        };
        self.tasks
            .coordinator
            .answer_child(&task, &request, false)?;
        self.sync_child_decisions()
    }

    pub(super) fn sync_child_decisions(&mut self) -> anyhow::Result<()> {
        let active = self.operations.cancellation().is_none();
        let broker = self.policy.broker();
        let decide = |operation: Option<&e_runtime::ToolOperation>| broker.decide(operation);
        if active {
            let answers: Vec<_> = self
                .tasks
                .coordinator
                .live_interactions()
                .filter_map(|(task, pending)| {
                    let PendingInteraction::Approval {
                        review: Some(review),
                        ..
                    } = pending
                    else {
                        return None;
                    };
                    decide(review.automation.as_ref())
                        .ok()
                        .map(|decision| (task.clone(), review.key.clone(), decision))
                })
                .collect();
            for (task, key, decision) in answers {
                self.tasks.coordinator.answer_child(
                    &task,
                    &AgentRequest::DecideApproval { key, decision },
                    true,
                )?;
            }
        }
        let decisions: Vec<_> = self
            .tasks
            .coordinator
            .live_interactions()
            .filter(|_| active)
            .map(|(task, pending)| {
                let review = match pending {
                    PendingInteraction::Approval {
                        review: Some(review),
                        label,
                        reason,
                        ..
                    } => ChildReview::Approval {
                        label: label.clone(),
                        reason: reason.clone(),
                        review: e_runtime::ApprovalReview {
                            policy_reason: decide(review.automation.as_ref()).err(),
                            ..review.clone()
                        },
                    },
                    PendingInteraction::Questions {
                        id,
                        session_id,
                        questions,
                        ..
                    } => ChildReview::Questions {
                        request_id: id.clone(),
                        session_id: session_id.clone(),
                        questions: questions.clone(),
                    },
                    PendingInteraction::Approval { review: None, .. } => {
                        anyhow::bail!("Child approval did not include a review")
                    }
                };
                Ok(ChildDecision {
                    task: task.as_str().into(),
                    review,
                })
            })
            .collect::<anyhow::Result<_>>()?;
        if decisions != self.tasks.decisions {
            self.broadcast(Update::ChildDecisions(decisions.clone()))?;
            self.tasks.decisions = decisions;
        }
        Ok(())
    }

    fn sync_child_activity(&mut self) -> anyhow::Result<()> {
        let mut changes = Vec::new();
        for (task, retrying, model) in self.tasks.coordinator.activity_statuses() {
            if let Some(status) = self.tasks.displays.rows.iter_mut().find(|status| {
                status.task == task.as_str()
                    && !self.tasks.displays.joined_later.contains(&status.task)
            }) {
                if status.retrying == retrying && (model.is_none() || status.model.is_some()) {
                    continue;
                }
                if let Some(model) = model {
                    status.model = Some(model.into());
                }
                status.retrying = retrying;
                changes.push(status.clone());
            }
        }
        for status in changes {
            self.broadcast(Update::ChildTask(status))?;
        }
        Ok(())
    }

    fn settle_child_status(
        &mut self,
        task: &TaskId,
        succeeded: bool,
        first_line: Option<String>,
        finished_unix_ms: Option<u64>,
    ) -> anyhow::Result<()> {
        let displays = &mut self.tasks.displays;
        if let Some(index) = displays
            .rows
            .iter()
            .position(|status| status.task == task.as_str())
        {
            let already_left = displays.joined_later.remove(task.as_str());
            let status = if finished_unix_ms.is_some() && !already_left {
                let row = &mut displays.rows[index];
                row.finished_unix_ms = finished_unix_ms;
                row.retrying = false;
                row.clone()
            } else {
                displays.rows.remove(index)
            };
            self.broadcast(Update::ChildSettled {
                task: status.task,
                label: status.label,
                succeeded,
                first_line,
                finished_unix_ms: status.finished_unix_ms,
            })?;
        }
        Ok(())
    }

    async fn publish_callbacks(&mut self, rows: Vec<TaskReturn>) -> anyhow::Result<()> {
        let Some(lead) = rows.first().and_then(|row| row.batch.as_deref()) else {
            return Ok(());
        };
        if self.bot.is_some() {
            return self.broadcast(Update::CallbackDiscarded(
                rows.into_iter().map(|row| row.task).collect(),
            ));
        }
        self.tasks.callback = Some(CallbackObservation {
            batch: TaskId::parse(lead)?,
            visible: false,
            failed: false,
            pi_completed: false,
        });
        self.save_callback_batch(&rows).await;
        self.broadcast(Update::CallbackEntered(rows))
    }

    async fn finish_callback_display(&mut self, consumed: bool) {
        if let Some(callback) = self.tasks.callback.take().filter(|callback| {
            consumed
                && !callback.visible
                && !callback.failed
                && (self.backend != BackendId::Pi || callback.pi_completed)
        }) {
            self.update_callback_silence(Some(callback.batch)).await;
        }
    }

    pub(super) fn fail_callback_display(&mut self) {
        if let Some(callback) = &mut self.tasks.callback {
            callback.failed = true;
        }
    }

    fn discard_callbacks(&mut self, ids: Vec<TaskId>) -> anyhow::Result<()> {
        let rows: Vec<_> = ids
            .iter()
            .filter_map(|id| self.tasks.displays.remove_callback(id))
            .map(|row| row.task)
            .collect();
        if !rows.is_empty() {
            self.broadcast(Update::CallbackDiscarded(rows))?;
        }
        Ok(())
    }

    pub(super) fn discard_returning(&mut self) -> anyhow::Result<()> {
        let mut discarded = Vec::new();
        self.tasks.displays.rows.retain(|row| {
            if row.returning() {
                discarded.push(row.task.clone());
            }
            !row.returning()
        });
        if !discarded.is_empty() {
            self.broadcast(Update::CallbackDiscarded(discarded))?;
        }
        Ok(())
    }

    pub(super) async fn observe_pi_callback(
        &mut self,
        task: &str,
        receipt: &str,
    ) -> anyhow::Result<()> {
        let rows = self
            .tasks
            .displays
            .entered(self.tasks.coordinator.enter_pi_callback(task, receipt));
        self.observe_assignment_callback();
        self.publish_callbacks(rows).await
    }

    pub(super) async fn settle_pi_callback(&mut self) -> anyhow::Result<()> {
        let receipt = self.tasks.coordinator.settle_pi_followup();
        self.finish_pi_callback(receipt).await?;
        Ok(())
    }

    async fn finish_pi_callback(
        &mut self,
        receipt: Option<delegation::CallbackReceipt>,
    ) -> anyhow::Result<bool> {
        let Some(receipt) = receipt else {
            return Ok(false);
        };
        let consumed = matches!(receipt.evidence, ReturnEvidence::Consumed);
        if matches!(receipt.evidence, ReturnEvidence::Unknown) {
            self.hold_returns();
        }
        let committed = self.commit_callback(receipt).await?;
        self.finish_callback_display(consumed).await;
        Ok(consumed && committed)
    }

    pub(super) async fn reconcile_batch_displays(&mut self, member: &TaskId) -> anyhow::Result<()> {
        let abandoned = self
            .lease
            .as_ref()
            .expect("task lease")
            .unreconciled_batch_members(member.clone())
            .await?;
        self.discard_callbacks(abandoned)
    }

    async fn lost_batch_member(&mut self, task: TaskId, stopped: bool) -> anyhow::Result<()> {
        let lease = self.lease.as_ref().expect("task lease").clone();
        let write = delegation::TerminalWrite::lost_child(lease.clone(), task.clone());
        let persisted = write.retry().await.is_ok();
        if !persisted {
            self.tasks.writes.defer_producer(write, stopped, true);
            self.omission(super::Omission::History);
        }
        let state = if persisted {
            lease.task(task.clone()).await?.map(|row| row.child_state)
        } else {
            None
        };
        let completed = state == Some(TaskChildState::Completed);
        match state {
            Some(TaskChildState::Completed) => self.work.note(Outcome::Completed),
            Some(TaskChildState::Failed | TaskChildState::Cancelled) => {
                self.work.note(Outcome::Failed)
            }
            _ => {
                self.work.note(Outcome::Uncertain);
                self.broadcast(Update::Failure(format!(
                    "Child {} settlement is uncertain. Inspect history tasks.",
                    &task.as_str()[..8]
                )))?;
            }
        }
        self.settle_child_status(&task, completed, None, (!stopped).then(delegation::unix_ms))?;
        if persisted && !stopped {
            self.reconcile_batch_displays(&task).await?;
            self.refresh_returns().await?;
        }
        self.finish_task_progress().await
    }

    pub(super) async fn task_progress(&mut self, progress: Progress) -> anyhow::Result<()> {
        match progress {
            Progress::Interaction(event) => {
                self.sync_child_activity()?;
                if let Some(message) = self.tasks.coordinator.interact(*event) {
                    self.broadcast(Update::Notice(message))?;
                }
            }
            Progress::Child(Ok((task, backend, result))) => {
                let grouped = self.tasks.coordinator.settled(&task);
                let stopped = self.tasks.stopping.remove(task.as_str());
                let user_cancelled = self.tasks.user_cancelled.remove(&task);
                let outcome = match result {
                    Ok(outcome) => outcome,
                    Err(_) if grouped => return self.lost_batch_member(task, stopped).await,
                    Err(error) => {
                        self.settle_child_status(&task, false, None, None)?;
                        return Err(error);
                    }
                };
                if let (Some(fault), Some(registry)) =
                    (outcome.dispatch_failure, self.registry.upgrade())
                {
                    registry.log_dispatch_failure(backend, Some(&task), fault);
                }
                let confirmed = matches!(
                    outcome.state,
                    TaskChildState::Completed | TaskChildState::Failed | TaskChildState::Cancelled
                );
                self.work.note(match outcome.state {
                    TaskChildState::Completed => Outcome::Completed,
                    TaskChildState::Cancelled if user_cancelled => Outcome::UserInterrupted,
                    TaskChildState::Failed | TaskChildState::Cancelled => Outcome::Failed,
                    _ => Outcome::Uncertain,
                });
                let pending = outcome.pending_write.is_some();
                if let Some(write) = outcome.pending_write {
                    self.tasks.writes.defer_producer(*write, stopped, grouped);
                    self.omission(super::Omission::History);
                }
                self.settle_child_status(
                    &task,
                    outcome.state == TaskChildState::Completed,
                    outcome.first_line,
                    ((confirmed || grouped) && !stopped).then_some(outcome.finished_unix_ms),
                )?;
                if !confirmed {
                    self.broadcast(Update::Failure(format!(
                        "{} Settlement is uncertain. Inspect history tasks.",
                        delegation::label(&task, backend.name())
                    )))?;
                }
                if (confirmed || grouped) && !pending {
                    if grouped && !stopped {
                        self.reconcile_batch_displays(&task).await?;
                    }
                    if stopped {
                        self.lease
                            .as_ref()
                            .expect("task lease")
                            .retire_task_result(task)
                            .await?;
                    } else {
                        self.refresh_returns().await?;
                    }
                }
            }
            Progress::Child(Err(error)) => {
                if let Some((task, grouped)) = self.tasks.coordinator.lost_child(error.id()) {
                    let stopped = self.tasks.stopping.remove(task.as_str());
                    self.tasks.user_cancelled.remove(&task);
                    if grouped {
                        return self.lost_batch_member(task, stopped).await;
                    }
                    self.settle_child_status(&task, false, None, None)?;
                }
                self.work.note(Outcome::Uncertain);
                return Err(error.into());
            }
            Progress::ReceiverRegistrationExpired => {
                self.tasks.receiver_deadline = None;
                if self.assignment.is_some() {
                    anyhow::bail!("Assignment callback receiver registration timed out")
                }
            }
            Progress::ReceiptExpired => {
                self.work.note(Outcome::Uncertain);
                let receipt = self.tasks.coordinator.finish_pi_offer(true);
                self.finish_pi_callback(receipt).await?;
                return self.broadcast(Update::Failure("Pi did not confirm a child result. Inspect history tasks; results are not replayed.".into()));
            }
            Progress::ActivityChanged => return self.sync_child_activity(),
        }
        self.finish_task_progress().await
    }

    async fn finish_task_progress(&mut self) -> anyhow::Result<()> {
        if self.tasks.callbacks_paused
            && !self.tasks.has_callback_work()
            && !self.bot_has_work().await?
        {
            self.set_callbacks_paused(false)?;
        }
        self.sync_child_decisions()
    }

    pub(super) fn set_callbacks_paused(&mut self, paused: bool) -> anyhow::Result<()> {
        if self.tasks.callbacks_paused != paused {
            self.tasks.callbacks_paused = paused;
            self.broadcast(Update::CallbacksPaused(paused))?;
        }
        Ok(())
    }

    pub(super) async fn release_idle_callback(&mut self) -> anyhow::Result<()> {
        self.release_reservation(Delivery::Input, ReturnEvidence::Unwritten)
            .await
    }

    pub(super) async fn release_callback(
        &mut self,
        evidence: ReturnEvidence,
    ) -> anyhow::Result<()> {
        self.release_reservation(Delivery::Steer, evidence).await
    }

    async fn release_reservation(
        &mut self,
        mode: Delivery,
        evidence: ReturnEvidence,
    ) -> anyhow::Result<()> {
        let delivery = self
            .tasks
            .reservation(mode)
            .take()
            .context("Missing callback reservation")?;
        self.commit_callback(delivery.release(evidence)?).await?;
        Ok(())
    }

    pub(super) async fn enter_steered_callback(&mut self) -> anyhow::Result<()> {
        let parent = self
            .scheduler
            .foreground()
            .context("Missing callback run")?;
        let pending = self
            .tasks
            .pending_steer
            .take()
            .context("Missing callback reservation")?;
        let previews = pending.steer_into(parent.operation, &mut self.tasks.delivery)?;
        let rows = self.tasks.displays.entered(previews);
        self.publish_callbacks(rows).await
    }

    pub(super) fn defer_callback_offer(&mut self, reason: super::Omission) {
        self.omission(reason);
        self.tasks.offer_retry = Some(tokio::time::Instant::now() + super::HISTORY_RETRY);
    }

    // Only before handoff: the next pass must select and claim again, never replay a prompt.
    fn defer_unwritten_offer(&mut self, error: anyhow::Error) -> anyhow::Result<()> {
        use crate::storage::Error;
        if self.bot.is_none()
            && self.assignment.is_none()
            && matches!(
                error.downcast_ref(),
                Some(Error::Busy | Error::Io(_) | Error::Sqlite(_))
            )
        {
            self.defer_callback_offer(super::Omission::History);
            Ok(())
        } else {
            Err(error)
        }
    }

    pub(super) async fn offer_task_result(&mut self) -> anyhow::Result<()> {
        if self.scheduler.foreground().is_none() || self.tasks.repairing_returns() {
            self.reconcile_callback_writes().await;
        }
        let watches = self.local_controller();
        if self.tasks.offer_retry.is_some()
            || self.tasks.writes.releasing()
            || self.scheduler.awaiting_user()
            || !self.tasks.stopping.is_empty()
            || !self.tasks.can_wake(watches)
        {
            return Ok(());
        }
        let Some(mode) = self.callback_dispatch() else {
            return Ok(());
        };
        let parent = self.task_parent()?;
        let lease = self.lease.as_ref().expect("committed lease");
        if mode == Delivery::Input && self.backend == BackendId::Pi && self.bot.is_none() {
            if self.tasks.coordinator.can_offer() {
                self.tasks.receiver_deadline = None;
                let subscriptions = &self.subscriptions;
                let unsent = self
                    .tasks
                    .coordinator
                    .offer(
                        lease,
                        parent.destination(watches),
                        &self.tasks.displays.rows,
                        |watch| {
                            self.bindings.idle_confirmed()
                                && (!watch || subscriptions.local_controller_channel().is_some())
                                && !self.bindings.link_held()
                        },
                    )
                    .await;
                match unsent {
                    Err(error) => return self.defer_unwritten_offer(error),
                    Ok(Some(release)) => {
                        self.commit_callback(release).await?;
                    }
                    Ok(None) => {
                        if let Err(error) = self.refresh_returns().await {
                            if self.assignment.is_some() {
                                return Err(error);
                            }
                            self.omission(super::Omission::History);
                        }
                    }
                }
            } else if self.assignment.is_some() {
                self.tasks.receiver_deadline.get_or_insert_with(|| {
                    tokio::time::Instant::now() + std::time::Duration::from_secs(60)
                });
            }
            return Ok(());
        }
        let prompt = match self
            .tasks
            .offer(lease, &parent, self.backend, mode, watches)
            .await
        {
            Ok(Some(prompt)) => prompt,
            Ok(None) => return Ok(()),
            Err(error) => return self.defer_unwritten_offer(error),
        };
        let sent = async {
            self.refresh_returns().await?;
            self.dispatch_delivery(mode, prompt, None).await
        }
        .await;
        match sent {
            Ok(None) => {
                self.release_reservation(mode, ReturnEvidence::Unwritten)
                    .await?
            }
            Ok(Some(operation)) => {
                if mode == Delivery::Steer {
                    self.scheduler.steering_callback(operation);
                }
                self.tasks
                    .reservation(mode)
                    .as_mut()
                    .expect("reserved delivery")
                    .dispatched(operation);
            }
            Err(error) => {
                self.release_reservation(mode, ReturnEvidence::Unwritten)
                    .await?;
                return self.defer_unwritten_offer(error);
            }
        }
        Ok(())
    }

    fn observe_assignment_callback(&mut self) {
        if let (Some(job), Some(id)) = (&mut self.assignment, self.tasks.active_callback()) {
            if let Some(run) = self.log.as_ref().and_then(|log| log.task_parent().1) {
                job.callback_run(id, run);
            }
        }
    }

    pub(super) async fn observe_task_result(
        &mut self,
        operation: Option<OperationId>,
        event: &AgentEvent,
    ) -> anyhow::Result<()> {
        if matches!(
            event,
            AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle))
        ) {
            self.reconcile_callback_writes().await;
        }
        if let Some(delivery) = self.tasks.delivery.as_mut() {
            let rows = self
                .tasks
                .displays
                .entered(delivery.enter(operation, event));
            self.publish_callbacks(rows).await?;
        }
        self.observe_assignment_callback();
        let callback_event = self.tasks.owns_delivery(operation)
            || self.tasks.coordinator.active_callback().is_some();
        if callback_event
            && self
                .tasks
                .callback
                .as_mut()
                .is_some_and(|callback| callback.observe(event))
        {
            self.update_callback_silence(None).await;
        }
        let settled = self.log.as_ref().is_some_and(|log| log.native_settled());
        if let Some(consumed) = self
            .tasks
            .delivery
            .as_mut()
            .and_then(|delivery| delivery.observe(self.backend, operation, event, settled))
        {
            self.finish_task_delivery(consumed).await?;
        }
        Ok(())
    }

    pub(super) async fn skip_callback_steer(&mut self) -> anyhow::Result<()> {
        let pending = self
            .tasks
            .pending_steer
            .take()
            .context("Missing callback reservation")?;
        self.scheduler.callback_steer = None;
        self.commit_callback(pending.finish(false)).await?;
        self.broadcast(Update::Notice("Pi did not confirm Steering. Result delivery was skipped. Inspect history tasks; results will not be replayed.".into()))
    }

    pub(super) async fn fail_callback_steer(&mut self) -> anyhow::Result<()> {
        self.scheduler.callback_steer = None;
        let pending = self
            .tasks
            .pending_steer
            .take()
            .context("Missing callback reservation")?;
        self.settle_delivery(pending, false).await
    }

    pub(super) async fn finish_task_delivery(&mut self, consumed: bool) -> anyhow::Result<()> {
        if let Some(delivery) = self.tasks.delivery.take() {
            self.settle_delivery(delivery, consumed).await?;
            self.finish_callback_display(consumed).await;
        }
        Ok(())
    }

    async fn settle_delivery(
        &mut self,
        delivery: NativeDelivery,
        consumed: bool,
    ) -> anyhow::Result<()> {
        // An unresolved offer before entry has no failed run to gate subsequent returns.
        if !consumed && delivery.active_callback().is_none() {
            self.hold_returns();
        }
        self.commit_callback(delivery.finish(consumed)).await?;
        if !consumed {
            self.work.note(Outcome::Uncertain);
            let message = if self.bot.is_some() {
                "The last request could not be confirmed. It will not be retried.".into()
            } else {
                format!("{} did not confirm a child result. Inspect history tasks; results are not replayed.", self.backend.name())
            };
            self.broadcast(Update::Failure(message))?;
        }
        Ok(())
    }

    pub(super) async fn stop_tasks(&mut self) -> anyhow::Result<()> {
        self.reconcile_producers(true).await;
        self.reconcile_callback_writes().await;
        if self.tasks.started {
            self.lease
                .as_ref()
                .expect("task lease")
                .suppress_returns(true)
                .await?;
            if !self.tasks.coordinator.shutdown().await {
                self.bindings.mark_cleanup_unconfirmed();
            }
            if !self.tasks.decisions.is_empty() {
                self.broadcast(Update::ChildDecisions(Vec::new()))?;
            }
            self.discard_returning()?;
            for status in std::mem::take(&mut self.tasks.displays.rows) {
                self.broadcast(Update::ChildSettled {
                    task: status.task,
                    label: status.label,
                    succeeded: false,
                    first_line: None,
                    finished_unix_ms: None,
                })?;
            }
            self.tasks = Tasks::default();
            self.lease
                .as_ref()
                .expect("committed lease")
                .recover_tasks()
                .await?;
        }
        Ok(())
    }
}

fn child_route(
    parent: BackendId,
    current: Option<&ModelSelection>,
    target: BackendId,
    explicit: Option<&str>,
    reasoning_effort: Option<String>,
) -> anyhow::Result<Option<ModelSelection>> {
    if target == BackendId::Dsh {
        ensure!(
            explicit.is_none() && reasoning_effort.is_none(),
            "DSH managed children use the native default model"
        );
        return Ok(None);
    }
    let (provider, model) = if let Some(id) = explicit {
        id.split_once('/')
            .context("Use an exact provider/model-id")?
    } else if let Some(route) = current.filter(|_| target == parent) {
        (route.provider.as_str(), route.model.as_str())
    } else {
        ensure!(
            reasoning_effort.is_none(),
            "Specify a model when setting reasoning effort"
        );
        return Ok(None);
    };
    ensure!(
        valid_route_part(provider) && valid_route_part(model),
        "Use an exact provider/model-id"
    );
    ensure!(
        reasoning_effort.as_deref().is_none_or(valid_route_part),
        "Use an exact native reasoning effort"
    );
    Ok(Some(ModelSelection {
        provider: provider.into(),
        model: model.into(),
        reasoning_effort,
    }))
}

#[test]
fn managed_child_inherits_only_the_matching_parent_model() -> anyhow::Result<()> {
    use BackendId::{Codex, Pi};
    let parent = ModelSelection {
        provider: "local".into(),
        model: "family/model".into(),
        reasoning_effort: Some("high".into()),
    };
    let resolve = |target, explicit| child_route(Pi, Some(&parent), target, explicit, None);
    let inherited = resolve(Pi, None)?.unwrap();
    assert_eq!(inherited.provider, "local");
    assert_eq!(inherited.model, "family/model");
    assert_eq!(inherited.reasoning_effort, None);
    assert_eq!(
        resolve(Pi, Some("other/override"))?.unwrap().model,
        "override"
    );
    assert_eq!(resolve(Codex, None)?, None);
    assert_eq!(child_route(Pi, None, Pi, None, None)?, None);
    Ok(())
}

fn valid_route_part(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.starts_with('-')
        && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}
