use super::*;
use e_runtime::{bot::SessionLink, shared_session::RecoveryState};

pub(super) struct Permit {
    pub(super) turn: watch::Receiver<()>,
    pub(super) controller: mpsc::WeakSender<Wire>,
}

impl Permit {
    pub(super) fn live(&self) -> bool {
        self.turn.has_changed().is_ok()
            && self
                .controller
                .upgrade()
                .is_some_and(|out| !out.is_closed())
    }
}

pub(in crate::shared_session) struct BotManage {
    owner: ConversationId,
    target: ConversationId,
    cwd: PathBuf,
    previous: Option<Task>,
    dispatch: Option<String>,
    recover: bool,
    issued: Instant,
    permit: Permit,
    reply: oneshot::Sender<anyhow::Result<Option<Managed>>>,
}

// A management receipt is not a task, an admission, or a result. The target owns revocation.
#[derive(Clone)]
pub(super) struct Managed {
    pub(super) id: TaskId,
    pub(super) link: SessionLink,
    pub(super) previous: Option<Task>,
    valid: watch::Receiver<()>,
}

impl Managed {
    pub(super) fn valid(&self) -> bool {
        self.valid.has_changed().is_ok()
    }

    pub(super) fn issued_by(&self, actor: &Actor) -> bool {
        self.link.target == actor.id.as_str()
            && self.link.cwd == actor.cwd
            && actor
                .management
                .as_ref()
                .is_some_and(|sender| self.valid.same_channel(&sender.subscribe()))
    }

    pub(super) fn first_task(&self, key: &TaskId) -> Task {
        Task {
            id: key.as_str().into(),
            owner: self.link.owner.clone(),
            target: self.link.target.clone(),
            cwd: self.link.cwd.clone(),
            title: self.link.title.clone(),
            route: self.link.route.clone(),
            work: self.previous.as_ref().and_then(|t| t.work.clone()),
            role: self.previous.as_ref().and_then(|t| t.role.clone()),
            state: TaskState::Running,
            delivered: false,
            user_cancelled: false,
            summary: String::new(),
        }
    }

    pub(super) fn status(&self) -> Value {
        json!({"conversation":self.link.target, "management_id":self.id.as_str(),
            "previous_task_id":self.previous.as_ref().map(|t| &t.id),
            "previous_state":self.previous.as_ref().map(|t| t.state), "route":self.link.route,
            "queued":false,"next":"Temporary management only. For separately authorized work use follow_up with management_id, a new brief and an enabled route. Never replay unknown input."})
    }
}

impl Actor {
    pub(super) fn require_user_turn(&self) -> anyhow::Result<()> {
        ensure!(
            self.log
                .as_ref()
                .is_some_and(LiveTranscript::ordinary_admitted)
                && !self.tasks.delivering()
                && self.bot.as_ref().is_some_and(|b| b.wake.is_none()),
            "Management requires an admitted local user turn, not a callback"
        );
        Ok(())
    }

    pub(super) async fn request_management(
        &mut self,
        request: BotRequest,
        issued: Instant,
        permit: Permit,
        caller: &mut oneshot::Sender<Response>,
    ) -> anyhow::Result<Value> {
        let (conversation, confirmed, task_id, dispatch, recover) = match request {
            BotRequest::Takeover {
                conversation,
                user_confirmed,
                task_id,
                dispatch_id,
            } => (conversation, user_confirmed, task_id, dispatch_id, false),
            BotRequest::Recover {
                conversation,
                user_confirmed,
                task_id,
            } => (conversation, user_confirmed, task_id, None, true),
            _ => unreachable!(),
        };
        ensure!(
            confirmed,
            "Explicit user consent to this operation is required"
        );
        self.require_user_turn()?;
        let target = ConversationId::parse(&conversation)?;
        ensure!(target != self.id, "Cannot manage the coordinator");
        let cwd = self
            .store
            .bot_management_target(self.id.clone(), target.clone())
            .await?;
        let previous = self.store.bot_task_for(target.clone()).await?;
        ensure!(
            previous.as_ref().map(|t| &t.id) == task_id.as_ref()
                && previous
                    .as_ref()
                    .is_none_or(|t| t.owner == self.id.as_str() && t.cwd == cwd),
            "Assignment changed or unavailable; include its latest task_id if assigned"
        );
        let running = previous
            .as_ref()
            .is_some_and(|t| t.state == TaskState::Running);
        ensure!(running || dispatch.is_none(), "No running dispatch");
        ensure!(!running || !recover, "Cannot recover running work");
        let needs_receipt = previous
            .as_ref()
            .is_none_or(|t| t.state == TaskState::Uncertain);
        let bot = self.bot.as_mut().context("Bot retired")?;
        bot.managed.retain(Managed::valid);
        ensure!(
            !needs_receipt
                || bot.managed.len() < 32
                || bot.managed.iter().any(|m| m.link.target == conversation),
            "Too many pending management handles"
        );
        let registry = self.registry.upgrade().context("Service stopped")?;
        let tx = tokio::time::timeout(
            Duration::from_secs(5),
            registry.assignment_session(target.clone(), !running),
        )
        .await
        .context("Target retiring; wait for safe idle")??;
        ensure!(
            self.bot_turn() && permit.live() && !caller.is_closed(),
            "Bot controller retired"
        );
        let guidance = previous
            .as_ref()
            .and_then(|task| self.bot.as_ref()?.guidance(task));
        let (reply, result) = oneshot::channel();
        let command = BotManage {
            owner: self.id.clone(),
            target,
            cwd,
            previous,
            dispatch: dispatch.clone(),
            recover,
            issued,
            permit,
            reply,
        };
        tx.try_send(Command::BotManage(Box::new(command)))
            .map_err(|_| anyhow::anyhow!("Target busy or retired"))?;
        let managed = tokio::select! {
            biased;
            result = result => result.context("Management not confirmed; inspect the session, do not replay")??,
            _ = caller.closed() => anyhow::bail!("Bot caller disconnected"),
            _ = tokio::time::sleep(Duration::from_secs(5)) => anyhow::bail!("Management not confirmed; inspect the session, do not replay"),
        };
        let mut response = if let Some(managed) = managed {
            ensure!(
                self.bot_turn() && managed.valid(),
                "Management changed; inspect the session"
            );
            let response = managed.status();
            self.bot.as_mut().unwrap().managed.push(managed);
            response
        } else {
            json!({"conversation":conversation, "task_id":task_id,"dispatch_id":dispatch,"queued":false,
                "next": guidance.unwrap_or("Control only. No work was sent or stopped. Use a separate authorized follow_up or stop.")})
        };
        response["operation"] = json!(if recover { "recover" } else { "takeover" });
        Ok(response)
    }

    pub(in crate::shared_session::actor) async fn manage_session(
        &mut self,
        request: BotManage,
        pending: bool,
        commands: &mpsc::Receiver<Command>,
    ) {
        let result = if pending || !commands.is_empty() {
            Err(anyhow::anyhow!(
                "Target has pending updates; inspect it before taking control"
            ))
        } else {
            self.apply_management(&request, commands).await
        };
        let _ = request.reply.send(result);
    }

    async fn apply_management(
        &mut self,
        request: &BotManage,
        commands: &mpsc::Receiver<Command>,
    ) -> anyhow::Result<Option<Managed>> {
        // Yield to a controller message that arrived during the project and lease checks.
        let live = || request.permit.live() && !request.reply.is_closed() && commands.is_empty();
        ensure!(
            live()
                && self.bot.is_none()
                && !self.temporary
                && self.owned_scratch.is_none()
                && self.id == request.target
                && self.cwd == request.cwd
                && self.id != request.owner,
            "Management target or controller changed"
        );
        ensure!(
            self.last_intervention
                .is_none_or(|changed| changed < request.issued),
            "Controller intervened during management"
        );
        self.check_assignment_barriers(false)?;
        ensure!(
            self.scheduler.is_empty()
                && self.private.is_none()
                && self.workspace_trust.is_none()
                && self.btw.is_empty(),
            "Wait for queued work and decisions to settle"
        );
        let lease = self.lease.as_ref().context("Missing target lease")?;
        ensure!(
            self.store
                .bot_management_target(request.owner.clone(), self.id.clone())
                .await?
                == self.cwd,
            "Project session changed"
        );
        let latest = self.store.bot_task_for(self.id.clone()).await?;
        ensure!(
            latest == request.previous
                && latest
                    .as_ref()
                    .is_none_or(|t| t.owner == request.owner.as_str() && t.cwd == self.cwd),
            "Assignment changed before management"
        );
        self.require_no_assignment_draft().await?;
        let state = self.recovery_state();
        let uncertain = latest
            .as_ref()
            .is_some_and(|t| t.state == TaskState::Uncertain);
        ensure!(
            matches!(state, RecoveryState::Ready | RecoveryState::FreshSend),
            "Controller action or verified cleanup required"
        );
        let needs_recovery = uncertain || state == RecoveryState::FreshSend;
        ensure!(
            !needs_recovery || request.recover,
            "Recovery required. With explicit user consent use recover; no input will be sent"
        );
        ensure!(
            needs_recovery || !request.recover,
            "No recovery hold. Use takeover only if the user authorized control transfer"
        );
        let receipt_id = if latest.is_none() || uncertain {
            Some(TaskId::random()?)
        } else {
            None
        };
        if self.assignment.is_some() {
            ensure!(!request.recover, "Cannot recover running work");
            self.check_running_transfer(latest.as_ref(), request.dispatch.as_deref())?;
        } else {
            ensure!(
                latest
                    .as_ref()
                    .is_none_or(|t| t.state != TaskState::Running)
                    && self.shutdown_idle()
                    && self.status == AgentStatus::Idle
                    && self.scheduler.foreground.is_none()
                    && !lease.has_unsettled_tasks().await?,
                "Wait for safe idle and settled tasks"
            );
            let unsettled = lease.unsettled(None).await?;
            if state == RecoveryState::FreshSend {
                ensure!(
                    self.dsh_recovery != recovery::DshRecovery::CleanupVerified,
                    "DSH recovery requires direct controller review"
                );
                ensure!(
                    self.log.is_none() && live(),
                    "Management no longer authorized"
                );
                self.retire_recovery_binding(unsettled.first().map(|d| d.binding.clone()))
                    .await?;
                self.bindings.confirm_send();
                self.dsh_recovery = recovery::DshRecovery::Normal;
            } else {
                ensure!(
                    unsettled.is_empty(),
                    "Unsettled native work requires controller review"
                );
            }
        }
        ensure!(live(), "Management no longer authorized");
        self.update_subscriptions(|peers| peers.take_local_control(None))?;
        self.mark_intervention();
        self.transfer_running_assignment();
        let Some(id) = receipt_id else {
            return Ok(None);
        };
        let (cancel, valid) = watch::channel(());
        let link = match &latest {
            Some(task) => task.into(),
            None => SessionLink {
                owner: request.owner.as_str().into(),
                target: self.id.as_str().into(),
                cwd: self.cwd.clone(),
                title: bounded(&self.title, 256),
                route: Route {
                    backend: self.backend,
                    model: self.send_model.clone(),
                },
            },
        };
        self.management = Some(cancel);
        Ok(Some(Managed {
            id,
            link,
            previous: latest,
            valid,
        }))
    }
}

#[cfg(test)]
mod tests;
