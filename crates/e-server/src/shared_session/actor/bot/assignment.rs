use super::*;
use crate::storage::{BotPriorSuccess, Conversation, TaskChildState, TaskDeliveryState};
use std::collections::HashMap;
use TaskState::*;

#[cfg(test)]
mod tests;

pub(in crate::shared_session::actor) struct Assignment {
    task: Task,
    submission: u64,
    run: Option<RunId>,
    dispatch: String,
    generation: u64,
    // A passive view can advance the follow-up fence, never the Bot's stop authority.
    initial_generation: u64,
    intervened: bool,
    queued: Option<(u64, String)>,
    stopping: Option<StopSource>,
    settled: Option<(TaskState, String)>,
    children: HashMap<TaskId, AssignedChild>,
}

pub(in crate::shared_session::actor) struct AssignmentView {
    generation: u64,
    attached: bool,
    last_intervention: Option<Instant>,
}

struct AssignedChild {
    route: Route,
    // A receipt alone does not prove entry into a correlated callback run.
    entered: bool,
}

impl Assignment {
    pub(in crate::shared_session::actor) fn task_id(&self) -> Option<TaskId> {
        TaskId::parse(&self.task.id).ok()
    }

    pub(in crate::shared_session::actor) fn permits_task(
        &self,
        parent: &Parent,
        callback: Option<&TaskId>,
        action: &Tool,
    ) -> bool {
        if !self.permits_children(parent, callback) {
            return false;
        }
        match action {
            Tool::Delegate { .. } => true,
            Tool::Status { task_id } | Tool::Cancel { task_id } => {
                TaskId::parse(task_id).is_ok_and(|id| self.children.contains_key(&id))
            }
            _ => false,
        }
    }

    pub(in crate::shared_session::actor) fn permits_children(
        &self,
        parent: &Parent,
        callback: Option<&TaskId>,
    ) -> bool {
        self.run.is_some()
            && self.run == parent.run
            && self.stopping.is_none()
            && !self.intervened
            && callback.is_none_or(|id| self.children.contains_key(id))
    }

    pub(in crate::shared_session::actor) fn check_child_route(
        &self,
        id: &TaskId,
        route: &Route,
    ) -> anyhow::Result<()> {
        ensure!(
            self.children
                .get(id)
                .is_none_or(|child| &child.route == route),
            "Task call already used for a different model route"
        );
        Ok(())
    }

    pub(in crate::shared_session::actor) fn track_child(&mut self, id: TaskId, route: Route) {
        self.children.entry(id).or_insert(AssignedChild {
            route,
            entered: false,
        });
    }

    pub(in crate::shared_session::actor) fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    pub(in crate::shared_session::actor) fn callback_run(&mut self, id: &TaskId, run: RunId) {
        if let Some(child) = self.children.get_mut(id) {
            if !child.entered {
                child.entered = true;
                self.run = Some(run);
                self.settled = None;
            }
        }
    }

    async fn checkpoint(
        &self,
        lease: &Conversation,
        run: &RunId,
        summary: &str,
    ) -> crate::storage::Result<()> {
        let prior = BotPriorSuccess {
            dispatch_id: TaskId::parse(&self.dispatch)?,
            run: run.clone(),
            summary: assignment_summary(summary),
        };
        lease
            .save_bot_prior_success(TaskId::parse(&self.task.id)?, prior)
            .await
    }

    async fn child_outcome(&self, lease: &Conversation, parent: TaskState) -> TaskState {
        let mut failed = false;
        let mut cancelled = false;
        let mut consumed = true;
        for (id, child) in &self.children {
            let Ok(Some(task)) = lease.task(id.clone()).await else {
                return Uncertain;
            };
            match task.child_state {
                TaskChildState::Completed => (),
                TaskChildState::Failed => failed = true,
                TaskChildState::Cancelled => cancelled = true,
                _ => return Uncertain,
            }
            consumed &= child.entered && task.delivery_state == TaskDeliveryState::Consumed;
        }
        match parent {
            Completed if cancelled && self.stopping.is_some() => Stopped,
            Completed if !consumed => Uncertain,
            Completed if failed || cancelled => Failed,
            _ => parent,
        }
    }
}

#[derive(PartialEq)]
enum StopSource {
    User,
    Bot,
}

fn assignment_summary(detail: &str) -> String {
    let mut summary = bounded(detail, 4096);
    summary.retain(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    summary
}

pub(in crate::shared_session::actor) async fn finish(
    store: &Store,
    registry: &Weak<Registry>,
    mut task: Task,
    state: TaskState,
    detail: &str,
) {
    task.state = state;
    task.summary = assignment_summary(detail);
    match store
        .transition_bot_task(
            task.id.clone(),
            Running,
            state,
            task.summary.clone(),
            task.user_cancelled,
        )
        .await
    {
        Ok(true) => (),
        Ok(false) => return,
        Err(error) => {
            eprintln!("Could not settle Bot assignment: {error}");
            return;
        }
    }
    let Some(registry) = registry.upgrade() else {
        return;
    };
    registry.catalog_changed.send_replace(());
    let Ok(owner) = ConversationId::parse(&task.owner) else {
        return;
    };
    let wake = registry
        .sessions
        .lock()
        .unwrap()
        .entries
        .get(&owner)
        .filter(|s| !s.retiring)
        .map(|s| s.bot_results.clone());
    if let Some(wake) = wake {
        wake.notify_one();
    }
}

impl Actor {
    pub(in crate::shared_session::actor) async fn assignment_help(
        &self,
        mut result: Value,
    ) -> anyhow::Result<Value> {
        let choices = self.assignment_grants().await?;
        let enabled = routes(&choices, 64 * 1024, true);
        result["targets"]
            .as_array_mut()
            .context("Missing delegation targets")?
            .retain(|target| {
                enabled
                    .iter()
                    .any(|route| route["agent"] == target["agent"])
            });
        result["fields"]["agent"]["enum"] = result["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|target| target["agent"].clone())
            .collect::<Vec<_>>()
            .into();
        result["fields"]["model"]["required"] = json!(true);
        result["fields"].as_object_mut().unwrap().remove("profile");
        result["enabled_routes"] = Value::Array(enabled);
        Ok(result)
    }

    pub(in crate::shared_session::actor) fn track_assignment(&mut self, task: Task) {
        let submission = self.scheduler.head().expect("accepted Bot submission").id;
        self.last_assignment = Some((task.id.clone(), Running));
        self.assigned_target = true;
        let generation = self.subscriptions.generation();
        self.assignment = Some(Assignment {
            dispatch: task.id.clone(),
            generation,
            initial_generation: generation,
            intervened: false,
            task,
            submission,
            run: None,
            queued: None,
            stopping: None,
            settled: None,
            children: HashMap::new(),
        });
    }

    pub(in crate::shared_session::actor) fn assignment_view(&self) -> Option<AssignmentView> {
        let job = self.assignment.as_ref()?;
        let owner = self.subscriptions.owner();
        if job.generation != self.subscriptions.generation()
            || job.intervened
            || job.stopping.is_some()
            || self.assignment_input == Some(true)
            || self.seed_draft.is_some()
            || self.subscriptions.reserved()
            // Only a previous automatic grant can leave passively, not a pre-existing controller.
            || owner.is_some_and(|(id, _)| {
                job.generation == job.initial_generation || self.subscriptions.remote(id)
            })
        {
            return None;
        }
        Some(AssignmentView {
            generation: job.generation,
            attached: owner.is_some(),
            last_intervention: self.last_intervention,
        })
    }

    pub(in crate::shared_session::actor) fn preserve_assignment_view(
        &mut self,
        view: Option<AssignmentView>,
    ) {
        let (Some(view), Some(job)) = (view, &mut self.assignment) else {
            return;
        };
        // A local join may prune a closed viewer and grant control in the same prepare call.
        let steps = match (view.attached, self.subscriptions.owner()) {
            (false, None) => return,
            (true, Some(_)) => 2,
            _ => 1,
        };
        let generation = self.subscriptions.generation();
        if view.generation == job.generation
            && view.generation.checked_add(steps) == Some(generation)
            && !self.subscriptions.reserved()
        {
            job.generation = generation;
            self.last_intervention = view.last_intervention;
        }
    }

    pub(in crate::shared_session::actor) async fn intervene_assignment(
        &mut self,
        edited: Option<u64>,
    ) {
        let Some(job) = &mut self.assignment else {
            return;
        };
        job.intervened = true;
        if edited == job.queued.as_ref().map(|q| q.0) && edited.is_some() {
            // The edited waiting entry belongs to the controller now.
            job.queued = None;
        }
        if edited == Some(job.submission) && job.run.is_none() {
            self.complete_assignment(Stopped, "Controller replaced the waiting input")
                .await;
        }
    }

    pub(in crate::shared_session::actor) fn observe_assignment_admission(&mut self) {
        if let Some(job) = &mut self.assignment {
            if self
                .scheduler
                .head()
                .is_some_and(|entry| entry.id == job.submission)
            {
                job.run = self.log.as_ref().and_then(|log| log.task_parent().1);
            }
        } else if self.subscriptions.generation() != 0 {
            self.last_assignment = None;
        }
    }

    pub(in crate::shared_session::actor) fn assignment_default(&self, head: &Submission) -> bool {
        self.assignment
            .as_ref()
            .is_some_and(|job| job.submission == head.id)
            && head
                .route
                .model
                .as_ref()
                .is_some_and(|m| m.reasoning_effort.is_none())
    }

    pub(in crate::shared_session::actor) async fn check_assignment_dispatch(
        &self,
        head: &Submission,
    ) -> anyhow::Result<()> {
        let Some(job) = self
            .assignment
            .as_ref()
            .filter(|job| job.submission == head.id)
        else {
            return Ok(());
        };
        ensure!(
            !job.intervened
                && job.generation == self.subscriptions.generation()
                && !self.subscriptions.reserved()
                && job.task.route == head.route
                && head.route.model.is_some()
                && self.route_matches(head),
            "Assignment route not confirmed"
        );
        let effort = head
            .route
            .model
            .as_ref()
            .and_then(|m| m.reasoning_effort.as_ref());
        if effort.is_some() || !self.models.is_empty() {
            ensure!(
                e_runtime::bot::model_efforts(&self.models, &head.route)
                    .is_some_and(|levels| effort.is_none_or(|e| levels.contains(e))),
                "Assignment model or effort no longer supported by the live catalog"
            );
        }
        self.require_no_assignment_draft().await?;
        self.check_assignment_route(&job.task).await
    }

    pub(super) async fn require_no_assignment_draft(&self) -> anyhow::Result<()> {
        let lease = self.lease.as_ref().context("Missing target lease")?;
        ensure!(
            self.seed_draft.is_none() && !lease.has_private_checkpoint().await?,
            "Pending local input requires controller review"
        );
        Ok(())
    }

    async fn check_assignment_route(&self, task: &Task) -> anyhow::Result<()> {
        let owner = ConversationId::parse(&task.owner)?;
        ensure!(
            self.store.bot_same_project(owner, self.cwd.clone()).await?,
            "Project checkout changed"
        );
        ensure!(
            self.store.bot_task_for(self.id.clone()).await?.as_ref() == Some(task),
            "Assignment changed before dispatch"
        );
        self.require_enabled_route(&task.route).await
    }

    pub(in crate::shared_session::actor) async fn control_assignment(
        &mut self,
        control: BotControl,
    ) {
        let result = self.apply_control(&control).await;
        if let Err(error) = &result {
            self.log_bot_refusal(error);
        }
        let _ = control.reply.send(result);
    }

    pub(in crate::shared_session::actor) fn assignment_target(
        &self,
        activity: e_runtime::session_activity::Activity,
    ) -> Option<e_runtime::bot::Target> {
        use e_runtime::bot::{Stop, Target};
        if !self.assigned_target {
            return None;
        }
        let stop = self
            .assignment
            .as_ref()
            .filter(|job| self.assignment_stoppable(job))
            .map(|job| Stop {
                task: job.task.id.clone(),
                owner: job.task.owner.clone(),
                dispatch: job.dispatch.clone(),
            });
        Some(Target { activity, stop })
    }

    pub(in crate::shared_session::actor) fn user_interrupt_requested(&mut self) {
        self.work.user_stop = true;
        if let Some(job) = &mut self.assignment {
            if job.stopping.is_none()
                && (job.run.is_some()
                    || self.scheduler.head().is_some_and(|head| {
                        head.id == job.submission && self.scheduler.dispatched()
                    }))
            {
                job.stopping = Some(StopSource::User);
            }
        }
    }

    pub(in crate::shared_session::actor) fn check_assignment_stop(
        &self,
        stop: &e_runtime::bot::Stop,
    ) -> anyhow::Result<()> {
        ensure!(
            self.local_controller()
                && self.facts().check(Operation::SteerAfterCallback).is_ok()
                && self.scheduler.is_empty()
                && !self.operations.busy()
                && self.stop_attempt.is_none()
                && self.scheduler.interrupt_operation().is_none()
                && self
                    .assignment
                    .as_ref()
                    .is_some_and(|job| job.task.id == stop.task
                        && job.task.owner == stop.owner
                        && job.dispatch == stop.dispatch
                        && self.assignment_stoppable(job)),
            "Assignment changed. Review the target session before stopping."
        );
        Ok(())
    }

    pub(in crate::shared_session::actor) fn waiting_on_assignment_children(&self) -> bool {
        self.assignment
            .as_ref()
            .is_some_and(|job| job.has_children() && job.settled.is_some())
            && self.tasks.has_owned_jobs()
            && !self.tasks.delivering()
            && self.scheduler.foreground().is_none()
            && self.status == AgentStatus::Idle
    }

    fn assignment_stoppable(&self, job: &Assignment) -> bool {
        if job.intervened || job.stopping.is_some() {
            return false;
        }
        self.assignment_admission(job).is_ok()
            || self.waiting_on_assignment_children()
            || (self
                .tasks
                .active_callback()
                .is_some_and(|id| job.children.contains_key(id))
                && job.run.is_some()
                && self
                    .log
                    .as_ref()
                    .is_some_and(|log| log.task_parent().1 == job.run))
    }

    fn assignment_admission(&self, job: &Assignment) -> Result<(), &'static str> {
        let Some(log) = self.log.as_ref().filter(|log| log.ordinary_admitted()) else {
            return Err("Assignment run not admitted");
        };
        if job.run.is_none() || log.task_parent().1 != job.run {
            return Err("Assignment run not current");
        }
        if !self
            .scheduler
            .foreground()
            .is_some_and(|a| log.owns(Some(a.operation)))
        {
            return Err("Assignment foreground changed");
        }
        Ok(())
    }

    pub(super) fn check_assignment_barriers(&self, stopping: bool) -> anyhow::Result<()> {
        ensure!(
            self.assignment_input != Some(true),
            "Assignment has pending local input"
        );
        ensure!(
            self.subscriptions.frontend() != Some(e_runtime::prompt::Frontend::Desktop)
                || self.assignment_input == Some(false),
            "Wait for the local composer to synchronize"
        );
        ensure!(
            self.stop_attempt.is_none()
                && self.scheduler.interrupt_operation().is_none()
                && !self
                    .assignment
                    .as_ref()
                    .is_some_and(|job| job.stopping.is_some()),
            "Assignment stop pending"
        );
        ensure!(
            self.facts()
                .check(if stopping {
                    Operation::SteerAfterCallback
                } else {
                    Operation::Dispatch
                })
                .is_ok()
                && !self.operations.busy()
                && self.tasks.decisions.is_empty()
                && !self.native_children_unverified,
            "Wait for assignment work or decisions to settle"
        );
        Ok(())
    }

    pub(super) fn check_running_transfer(
        &self,
        latest: Option<&Task>,
        dispatch: Option<&str>,
    ) -> anyhow::Result<()> {
        let job = self.assignment.as_ref().context("Missing assignment")?;
        ensure!(
            latest == Some(&job.task)
                && dispatch == Some(job.dispatch.as_str())
                && job.queued.is_none()
                && !job.intervened
                && job.stopping.is_none(),
            "Running assignment or dispatch changed"
        );
        ensure!(
            self.assignment_stoppable(job),
            "No current admitted assignment"
        );
        Ok(())
    }

    pub(super) fn transfer_running_assignment(&mut self) {
        if let Some(job) = &mut self.assignment {
            job.generation = self.subscriptions.generation();
            job.initial_generation = job.generation;
        }
    }

    async fn apply_control(&mut self, control: &BotControl) -> anyhow::Result<Value> {
        let task = &control.task;
        ensure!(
            self.bot.is_none()
                && (self.assigned_target || control.managed.is_some())
                && !self.temporary
                && task.target == self.id.as_str()
                && task.cwd == self.cwd,
            "Assignment identity changed"
        );
        ensure!(
            !self.subscriptions.reserved(),
            "Assignment control reserved"
        );
        ensure!(
            self.subscriptions.owner().is_none() || self.local_controller(),
            "Assignment requires local control"
        );
        ensure!(
            self.last_intervention
                .is_none_or(|changed| changed < control.issued),
            "Assignment interrupted by controller"
        );
        use e_runtime::shared_session::RecoveryState;
        let recovery = match self.recovery_state() {
            RecoveryState::Ready => true,
            RecoveryState::FreshSend => {
                task.state == Failed
                    && self
                        .last_assignment
                        .as_ref()
                        .is_some_and(|(id, _)| id == &task.id)
                    && self.assignment.is_none()
                    && self.bindings.awaiting_send()
                    && self.log.is_none()
                    && self.dsh_recovery.automatic()
            }
            RecoveryState::NeedsEnd | RecoveryState::CleanupUnconfirmed => false,
        };
        self.check_assignment_barriers(control.prompt.is_none())?;
        let queued = self.assignment.as_ref().and_then(|job| job.queued.as_ref());
        let stopping_queued = control.prompt.is_none()
            && queued.is_some_and(|(id, _)| {
                self.scheduler.pending_count() == 1 && self.scheduler.ordinary(*id).is_some()
            });
        ensure!(
            queued.is_none() || stopping_queued,
            "Assignment follow-up already queued"
        );
        ensure!(
            (self.scheduler.is_empty() || stopping_queued) && recovery,
            "Wait for assignment work or decisions to settle"
        );
        let owner = ConversationId::parse(&task.owner)?;
        ensure!(
            self.store.bot_same_project(owner, self.cwd.clone()).await?,
            "Project checkout changed"
        );
        let latest = self.store.bot_task_for(self.id.clone()).await?;
        if let Some(managed) = &control.managed {
            ensure!(
                managed.issued_by(self)
                    && managed.link.owner == task.owner
                    && managed.previous == latest
                    && self.assignment.is_none()
                    && self.subscriptions.owner().is_none()
                    && control.prompt.is_some(),
                "Management expired or changed"
            );
        } else {
            let latest = latest.as_ref().context("Missing assignment")?;
            ensure!(
                latest.id == task.id
                    && latest.owner == task.owner
                    && latest.route == task.route
                    && latest.cwd == self.cwd
                    && latest.state == task.state
                    && latest.state != Uncertain,
                "Stale or uncertain assignment"
            );
        }
        if let Some(job) = &self.assignment {
            ensure!(
                control.route == task.route,
                "Wait for safe idle before changing the assignment route"
            );
            ensure!(
                task.state == Running
                    && self
                        .last_assignment
                        .as_ref()
                        .is_some_and(|(id, _)| id == &task.id)
                    && job.task.id == task.id,
                "Assignment identity changed"
            );
            ensure!(
                job.generation == self.subscriptions.generation()
                    && (control.prompt.is_some() || job.initial_generation == job.generation),
                "Assignment controller changed"
            );
            ensure!(
                job.dispatch == control.dispatch.as_ref().unwrap_or(&task.id).as_str(),
                "Assignment dispatch changed"
            );
            ensure!(!job.intervened, "Assignment interrupted by controller");
            if control.prompt.is_none() {
                ensure!(self.assignment_stoppable(job), "Assignment not stoppable");
            } else {
                self.assignment_admission(job).map_err(anyhow::Error::msg)?;
            }
        } else {
            ensure!(
                latest.as_ref().is_none_or(|t| t.state != Running)
                    && control.prompt.is_some()
                    && control.dispatch.is_none()
                    && self.shutdown_idle()
                    && self.status == AgentStatus::Idle
                    && self.scheduler.foreground().is_none()
                    && self.private.is_none()
                    && self.workspace_trust.is_none(),
                "Wait for safe idle; inspect the latest assignment before continuing"
            );
            let lease = self.lease.as_ref().context("Missing target lease")?;
            ensure!(
                lease.unsettled(None).await?.is_empty() && !lease.has_unsettled_tasks().await?,
                "Unsettled work requires controller review"
            );
        }
        let live = || control.permit.live() && !control.reply.is_closed();
        let Some(prompt) = &control.prompt else {
            ensure!(
                live() && self.assignment.is_some(),
                "No live assignment to stop"
            );
            if !self.waiting_on_assignment_children() {
                self.act(Action::StopMain)
                    .await?
                    .context("No owned work to interrupt")?;
            }
            let job = self.assignment.as_mut().unwrap();
            job.stopping = Some(StopSource::Bot);
            if let Some((id, _)) = job.queued.take() {
                self.scheduler.remove(id);
                self.publish_queue()?;
            }
            return Ok(json!({"task_id":task.id,"stop_requested":true}));
        };
        self.require_no_assignment_draft().await?;
        let mut next = task.clone();
        next.route = control.route.clone();
        self.require_enabled_route(&next.route).await?;
        ensure!(live(), "Bot turn retired");
        let continuing = self.assignment.is_some();
        if !continuing {
            next.id = control.key.as_str().into();
            next.summary.clear();
            next.state = Running;
            next.delivered = false;
            next.user_cancelled = false;
            let reserved = if let Some(managed) = &control.managed {
                let previous = managed
                    .previous
                    .as_ref()
                    .map(|t| TaskId::parse(&t.id))
                    .transpose()?;
                let reserved = self
                    .lease
                    .as_ref()
                    .context("Missing target lease")?
                    .assign_managed_target(next.clone(), previous, control.scope.clone())
                    .await?;
                self.management = None;
                reserved
            } else {
                self.store
                    .continue_bot_task(
                        next.clone(),
                        TaskId::parse(&task.id)?,
                        control.scope.clone(),
                    )
                    .await?
            };
            ensure!(reserved, "Duplicate follow-up");
            if let Some(registry) = self.registry.upgrade() {
                registry.catalog_changed.send_replace(());
            }
        }
        let result = async {
            ensure!(live(), "Bot turn retired");
            self.submit_independent(prompt.clone(), next.route.clone(), true)
                .await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            if !continuing {
                finish(
                    &self.store,
                    &self.registry,
                    next,
                    Failed,
                    &error.to_string(),
                )
                .await;
            }
            return Err(error);
        }
        let response = json!({"task_id":next.id,"dispatch_id":control.key.as_str(),"conversation":next.target,"route":next.route,"queued":true,"next":DISPATCH_NEXT});
        if let Some(job) = &mut self.assignment {
            job.queued = self
                .scheduler
                .head()
                .map(|s| (s.id, control.key.as_str().into()));
        } else {
            self.track_assignment(next);
        }
        Ok(response)
    }

    pub(in crate::shared_session::actor) async fn abandon_assignment(&mut self, message: &str) {
        self.complete_assignment(Uncertain, message).await;
    }

    pub(in crate::shared_session::actor) async fn retire_assignment(&mut self, error: &str) {
        if let Some(job) = &self.assignment {
            let uncertain = self.bindings.cleanup_unconfirmed()
                || job.run.is_some()
                || self.scheduler.ordinary(job.submission).is_none()
                || (self
                    .scheduler
                    .head()
                    .is_some_and(|s| s.id == job.submission)
                    && (self.scheduler.dispatched() || self.scheduler.uncertain()));
            if job.run.is_none() {
                self.scheduler.remove(job.submission);
                let _ = self.publish_queue();
            }
            self.complete_assignment(if uncertain { Uncertain } else { Failed }, error)
                .await;
        }
    }

    async fn complete_assignment(&mut self, state: TaskState, detail: &str) {
        let Some(mut job) = self.assignment.take() else {
            return;
        };
        // A successful final callback can still settle a failed child assignment.
        self.last_assignment = Some((job.task.id.clone(), state));
        job.task.user_cancelled =
            state == Stopped && job.run.is_some() && job.stopping == Some(StopSource::User);
        if let Some((id, _)) = job.queued {
            self.scheduler.remove(id);
            let _ = self.publish_queue();
        }
        finish(&self.store, &self.registry, job.task, state, detail).await;
    }

    pub(in crate::shared_session::actor) async fn advance_assignment(&mut self) {
        if let Some(bot) = &mut self.bot {
            if bot
                .wake
                .is_some_and(|op| self.log.as_ref().is_none_or(|log| !log.owns(Some(op))))
            {
                bot.wake = None;
            }
            if bot.turn.as_ref().is_some_and(|turn| {
                self.log
                    .as_ref()
                    .is_none_or(|log| !log.owns(Some(turn.operation)))
            }) {
                bot.turn = None;
            }
        }
        let Some(job) = &mut self.assignment else {
            return;
        };
        if job.intervened
            || job.stopping.is_some()
            || self.assignment_input == Some(true)
            || self.subscriptions.generation() != job.generation
        {
            if let Some((id, _)) = job.queued.take() {
                self.scheduler.remove(id);
                let _ = self.publish_queue();
            }
            let job = self.assignment.as_ref().unwrap();
            if job.run.is_none()
                && self.scheduler.ordinary(job.submission).is_some()
                && (self.scheduler.head().is_none_or(|s| s.id != job.submission)
                    || !(self.scheduler.dispatched() || self.scheduler.blocked()))
            {
                let id = job.submission;
                if let Some(route) = self
                    .operations
                    .route_mut()
                    .filter(|route| route.submission == Some(id))
                {
                    route.submission = None;
                }
                self.scheduler.remove(id);
                let _ = self.publish_queue();
                let _ = self.bindings.cancel_preparation().await;
                self.complete_assignment(Stopped, "Controller took over before dispatch")
                    .await;
                return;
            }
        }
        let job = self.assignment.as_mut().unwrap();
        let Some(run) = &job.run else {
            let id = job.submission;
            let entry = self.scheduler.ordinary(id);
            let state = if entry.is_none() {
                Stopped
            } else if self.scheduler.head().is_none_or(|s| s.id != id) || !self.scheduler.blocked()
            {
                return;
            } else if self.scheduler.uncertain() {
                Uncertain
            } else {
                Failed
            };
            let detail = entry
                .and_then(|s| s.display.as_ref()?.failure.clone())
                .unwrap_or_else(|| "Assignment did not enter a run".into());
            self.scheduler.remove(id);
            let _ = self.publish_queue();
            let outcome = if self.bindings.cleanup_unconfirmed() {
                Uncertain
            } else {
                state
            };
            self.complete_assignment(outcome, &detail).await;
            return;
        };
        if self.scheduler.foreground().is_some()
            || !self.log.as_ref().is_some_and(LiveTranscript::switch_ready)
        {
            return;
        }
        let Some(lease) = &self.lease else {
            self.abandon_assignment("Missing assignment lease").await;
            return;
        };
        let (parent_state, mut summary) = match job.settled.take() {
            Some(outcome) => outcome,
            None => run_outcome(lease, run).await,
        };
        if job.has_children() && (self.tasks.has_owned_jobs() || self.tasks.delivering()) {
            job.settled = Some((parent_state, summary));
            if !self.tasks.delivering() && (job.stopping.is_some() || parent_state != Completed) {
                let ids = job.children.keys().cloned().collect::<Vec<_>>();
                if let Err(error) = self.stop_assignment_children(ids).await {
                    self.retire(&error.to_string()).await;
                }
            }
            return;
        }
        let state = job.child_outcome(lease, parent_state).await;
        if state == Uncertain && job.has_children() {
            summary = "Could not confirm delegated work or callback delivery".into();
        } else if state == Failed && parent_state == Completed {
            summary = format!("A delegated task failed or was cancelled. {summary}");
        }
        if state == Completed {
            if let Some((id, dispatch)) = job
                .queued
                .as_ref()
                .filter(|(id, _)| self.scheduler.ordinary(*id).is_some())
            {
                if job.checkpoint(lease, run, &summary).await.is_err() {
                    self.complete_assignment(
                        Failed,
                        "Could not save the previous result; queued follow-up not sent",
                    )
                    .await;
                    return;
                }
                job.submission = *id;
                job.dispatch.clone_from(dispatch);
                job.queued = None;
                job.run = None;
                job.stopping = None;
                job.children.clear();
                return;
            }
        }
        if job.intervened {
            summary = "Controller intervened in the assigned run".into();
        }
        self.complete_assignment(state, &summary).await;
    }
}

// Only the durable outcome for this admitted run is authoritative, not idle or interrupt acknowledgement.
async fn run_outcome(lease: &Conversation, run: &RunId) -> (TaskState, String) {
    let mut state = Uncertain;
    let mut summary = String::new();
    if let Ok(page) = lease.recent_records(None).await {
        for (_, entry) in page.entries {
            let LocalRecord::Captured(record) = entry else {
                continue;
            };
            if record.run.as_ref() != Some(run) {
                continue;
            }
            match record.content {
                RecordContent::Assistant { text, .. } => summary = text,
                RecordContent::RunOutcome { outcome } => {
                    state = match outcome {
                        RunOutcome::Completed => Completed,
                        RunOutcome::Interrupted => Stopped,
                        RunOutcome::Failed => Failed,
                    }
                }
                _ => (),
            }
        }
    }
    (state, summary)
}
