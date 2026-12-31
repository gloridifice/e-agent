use super::*;
use bindings::{Preparation, PreparationTiming};
use e_runtime::session_diagnostics::Phase as Diagnostic;

impl Actor {
    pub(super) fn publish_confirmed_route(
        &mut self,
        route: Route,
        requested: Option<&ModelSelection>,
    ) -> anyhow::Result<()> {
        self.backend = route.backend;
        self.using_backend_default = requested.is_none();
        self.using_assignment_default = false;
        self.using_explicit_dsh_effort = route.backend == BackendId::Dsh
            && requested.is_some_and(|model| model.reasoning_effort.is_some());
        self.send_model.clone_from(&route.model);
        self.live_model.clone_from(&route.model);
        self.broadcast(Update::Route(route))
    }

    pub(super) fn dsh_default_reset(&self, route: &Route) -> bool {
        self.backend == BackendId::Dsh
            && route.backend == BackendId::Dsh
            && route.model.is_none()
            && !self.using_backend_default
    }

    pub(super) async fn begin_switch(
        &mut self,
        route: Route,
        submission: u64,
        fresh: bool,
    ) -> anyhow::Result<()> {
        let source = self.binding().context("No committed source binding")?;
        let refresh = route.backend == self.backend;
        if refresh {
            ensure!(
                self.needs_refresh() || self.dsh_default_reset(&route),
                "No eligible binding refresh"
            );
            self.facts().check(Operation::Refresh(source))?;
        } else {
            self.facts().check(Operation::Handoff(source))?;
        }
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        let binding = self.allocate_binding()?;
        let prompts = self.prompt_inputs().await?;
        let lease = self.lease.as_ref().context("Missing source lease")?;
        ensure!(
            lease.unsettled(None).await?.is_empty(),
            "Unsettled input; inspect history pending and do not replay uncertain work"
        );
        let mut timing = PreparationTiming::new(true);
        self.preparing_prompts = prompts.key;
        let prepared = activation::Plan::open(
            route.backend,
            lease,
            &self.cwd,
            self.executable_for(route.backend),
            route.model.clone(),
            binding,
            prompts,
            self.pi_approval.as_ref().and_then(|(owner, approve)| {
                (self.cwd.canonicalize().as_ref().ok() == Some(owner)).then_some(*approve)
            }),
            if refresh {
                activation::Launch::Refresh
            } else if fresh || route.backend != BackendId::Pi {
                activation::Launch::Fresh
            } else {
                activation::Launch::Continue
            },
        )
        .await;
        let (plan, worker) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                timing.fail();
                return Err(error);
            }
        };
        self.bindings.prepare_switch(
            source,
            submission,
            Preparation::new(worker, plan, route, timing),
        );
        Ok(())
    }

    pub(super) fn owns_switch(&self) -> bool {
        self.bindings.reservation().is_some_and(|(source, id)| {
            self.binding() == Some(source)
                && self
                    .scheduler
                    .head()
                    .is_some_and(|head| head.id == id && head.phase == SubmissionPhase::Preparing)
        })
    }

    pub(super) async fn fail_candidate(&mut self, reason: &str) {
        if self.bindings.switching() {
            self.hold_failed_workspace_trust();
            match self.bindings.end_preparation(true).await {
                Ok(()) => self.fail_submission(reason, false),
                Err(error) => self.fail_submission(&format!("{reason}; {error}"), false),
            }
        }
    }

    pub(super) async fn candidate_event(&mut self, event: Option<RuntimeEvent>) {
        let result = self.advance_candidate(event).await;
        if let Err(error) = result {
            self.fail_candidate(&error.to_string()).await;
        }
    }

    async fn advance_candidate(&mut self, event: Option<RuntimeEvent>) -> anyhow::Result<()> {
        let event = event.context("Candidate disconnected before route confirmation")?;
        if matches!(event.kind, RuntimeEventKind::WorkspaceTrustRequired) {
            return self.review_workspace_trust(event);
        }
        ensure!(
            self.owns_workspace_trust(),
            "Cursor workspace trust expired; the message was not sent"
        );
        if !self.bindings.observe(event)? {
            return Ok(());
        }
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        // Drain the bounded source suffix, then recheck ownership and actual barriers.
        for _ in 0..e_runtime::EVENT_CAPACITY {
            let Some(source_event) = self.bindings.pending_source_event()? else {
                break;
            };
            if self.native(source_event).await.is_err() {
                self.omission(Omission::Delivery);
                anyhow::bail!("Source activity could not be reconciled before handoff");
            }
        }
        ensure!(
            self.owns_switch(),
            "Source binding or submission changed while preparing the route"
        );
        let (source, _) = self.bindings.reservation().expect("validated reservation");
        let head = self.scheduler.head().expect("owned candidate");
        let refresh = head.route.backend == self.backend;
        self.facts().check(if refresh {
            Operation::Refresh(source)
        } else {
            Operation::Handoff(source)
        })?;
        self.verify_workspace_trust()?;
        if self.stale_preparation() {
            let (route, id) = (head.route.clone(), head.id);
            let retry = async {
                self.bindings.cancel_preparation().await?;
                self.begin_switch(route, id, true).await
            }
            .await;
            if let Err(error) = retry {
                self.fail_submission(&error.to_string(), false);
            }
            return Ok(());
        }
        match self.commit_prepared_input().await {
            Err(error) if error.is::<pi::StaleContinuation>() => {
                let head = self.scheduler.head().expect("owned candidate");
                let (route, submission) = (head.route.clone(), head.id);
                if let Err(error) = self.begin_switch(route, submission, true).await {
                    self.fail_submission(&error.to_string(), false);
                }
            }
            Err(error) => {
                self.hold_failed_workspace_trust();
                self.fail_submission(&error.to_string(), false);
            }
            Ok(ready) => {
                // From this point the durable binding is the destination. Never roll back to the source.
                if let Err(error) = self.install_binding(ready).await {
                    self.retire(&error.to_string()).await;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn commit_prepared_input(&mut self) -> anyhow::Result<bindings::Ready> {
        use crate::live_transcript::{ordinary_provider_text, ReturnContext};
        let head = self.scheduler.head().context("Missing submission")?;
        let returns = match self.return_context(true).await {
            Ok(returns) => returns,
            Err(error) => {
                self.bindings.end_preparation(true).await?;
                return Err(error);
            }
        };
        let memory = if self.memory.preparing {
            self.sample_project_memory().await
        } else {
            None
        };
        let provider = crate::live_transcript::add_memory(
            ordinary_provider_text(&head.text),
            memory.as_deref(),
        );
        let combined = returns
            .as_ref()
            .map(|bundle| bundle.provider_text(&provider));
        let result = self
            .bindings
            .commit_preparation(
                self.lease.as_ref().context("Missing route lease")?,
                combined.as_deref().unwrap_or(&provider),
            )
            .await;
        result.map_err(|error| {
            if combined.is_some()
                && matches!(
                    error.downcast_ref::<crate::storage::Error>(),
                    Some(
                        crate::storage::Error::ContextModelBudget
                            | crate::storage::Error::ContextTransportCapacity
                    )
                )
            {
                error.context(ReturnContext::TOO_LARGE)
            } else {
                error
            }
        })
    }

    pub(super) async fn install_binding(&mut self, ready: bindings::Ready) -> anyhow::Result<()> {
        self.retire_bot_scope(crate::storage::BotRetirement::BindingEnded)
            .await?;
        let binding = ready.worker.binding();
        let switching = self.binding().is_some();
        let refresh = switching && ready.route.backend == self.backend;
        let retire = switching.then(|| ready.timing.span(Diagnostic::HandoffRetire));
        let retired = self.bindings.install(ready.worker, ready.idle).await;
        if let Some(span) = retire {
            span.finish(retired.is_ok());
        }
        self.resolve_follow_up("retired")?;
        self.reset_dispatch();
        if switching {
            let ordinary = self.bot.is_none() && self.assignment.is_none();
            if !ordinary {
                self.close_watches(false).await?;
                self.set_callbacks_paused(false)?;
            }
            self.retire_returns().await?;
            if ordinary && self.tasks.has_callback_work() {
                self.scheduler.await_handoff();
            }
        }
        self.memory.applied = self.memory.preparing;
        self.memory.run = None;
        self.log = Some(ready.log);
        self.tasks
            .replace_parent(binding, ready.bridge, ready.aliases);
        self.refresh_returns().await?;
        self.pi_decision_ids.clear();
        self.steering = ready.steering;
        self.native_children_unverified = ready.collaboration;
        self.models = match &ready.catalog {
            Some(CatalogEvent::Models { providers, .. }) => providers.clone(),
            _ => Vec::new(),
        };
        if switching {
            self.text.reset_binding();
            self.live = LiveState::default();
        }
        self.publish_confirmed_route(ready.route, ready.requested_model.as_ref())?;
        self.using_assignment_default = self.scheduler.head().is_some_and(|head| {
            self.assignment_default(head) && head.route.model == ready.requested_model
        });
        retired?;
        let settings_changed = self.applied_prompts != self.preparing_prompts;
        self.compacted_binding = None;
        self.applied_prompts = self.preparing_prompts;
        self.cache_live_models().await;
        self.broadcast(Update::Binding(Some(binding)))?;
        self.broadcast(Update::Agent(AgentEvent::Session(SessionEvent::Attached(
            ready.attached,
        ))))?;
        self.set_pi_mcp_available(ready.mcp_available)?;
        let notice = if refresh && settings_changed && !self.stale_preparation() {
            Some(e_runtime::prompt::REFRESH_NOTICE.to_owned())
        } else {
            ready.notice
        };
        self.submission_ready(notice).await?;
        for catalog in [ready.catalog, ready.commands, ready.skills]
            .into_iter()
            .flatten()
        {
            self.broadcast(Update::Agent(AgentEvent::Catalog(catalog)))?;
        }
        Ok(())
    }
}
