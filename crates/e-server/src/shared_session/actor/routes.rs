use super::super::continuation::{unsafe_suffix, StaleContinuation};
use super::super::diagnostics::ContinuationReason;
use super::*;
use activation::Launch;
use bindings::{Preparation, PreparationFence, PreparationTiming};
use e_runtime::session_diagnostics::Phase as Diagnostic;

#[derive(Debug)]
struct ScopeChanged;

impl std::fmt::Display for ScopeChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Prompt scope changed during startup; nothing was sent")
    }
}

impl std::error::Error for ScopeChanged {}

fn retry_reason(error: &anyhow::Error, fence: PreparationFence) -> Option<ContinuationReason> {
    if fence.retried {
        return None;
    }
    if error.is::<ScopeChanged>() {
        Some(ContinuationReason::IncompatibleScope)
    } else if fence.launch == Launch::Continue && error.is::<StaleContinuation>() {
        Some(
            if error
                .downcast_ref::<crate::storage::Error>()
                .is_some_and(unsafe_suffix)
            {
                ContinuationReason::UnsafeSuffix
            } else {
                ContinuationReason::StaleHead
            },
        )
    } else {
        None
    }
}

impl Actor {
    pub(super) fn publish_confirmed_route(
        &mut self,
        route: Route,
        requested: Option<&ModelSelection>,
    ) -> anyhow::Result<()> {
        self.backend = route.backend;
        if self.backend == BackendId::Omp {
            self.update_subscriptions(SubscriptionSet::require_local_control);
        }
        self.using_backend_default = requested.is_none();
        self.using_assignment_default = false;
        self.using_explicit_acp_effort = matches!(route.backend, BackendId::Dsh | BackendId::Omp)
            && requested.is_some_and(|model| model.reasoning_effort.is_some());
        self.send_model.clone_from(&route.model);
        self.live_model.clone_from(&route.model);
        self.broadcast(Update::Route(route))
    }

    pub(super) fn acp_default_reset(&self, route: &Route) -> bool {
        self.backend == route.backend
            && matches!(route.backend, BackendId::Dsh | BackendId::Omp)
            && ((route.model.is_none() && !self.using_backend_default)
                || (route.backend == BackendId::Omp
                    && self.using_explicit_acp_effort
                    && route
                        .model
                        .as_ref()
                        .is_some_and(|model| model.reasoning_effort.is_none())))
    }

    pub(super) fn log_continuation(
        &self,
        backend: BackendId,
        switching: bool,
        reason: ContinuationReason,
        started: Instant,
    ) {
        if let Some(registry) = self.registry.upgrade() {
            let handoff_bytes = if matches!(
                reason,
                ContinuationReason::VerifiedResume
                    | ContinuationReason::NoVerifiedCandidate
                    | ContinuationReason::ForcedFresh
                    | ContinuationReason::Unsupported
            ) {
                self.log.as_ref().map_or(0, LiveTranscript::handoff_bytes)
            } else {
                0
            };
            registry.log_continuation(backend, switching, reason, started.elapsed(), handoff_bytes);
        }
    }

    pub(super) fn continuation_launch(&self, fresh: bool) -> Launch {
        if fresh || self.temporary || self.bot.is_some() || self.assignment.is_some() {
            Launch::Fresh
        } else {
            Launch::Continue
        }
    }

    pub(super) async fn prepare_binding(
        &mut self,
        route: Route,
        launch: Launch,
        switching: bool,
        retried: bool,
    ) -> anyhow::Result<Preparation> {
        let binding = self.allocate_binding()?;
        let prompts = self.prompt_inputs().await?;
        let lease = self.lease.as_ref().context("Missing preparation lease")?;
        let fence = PreparationFence {
            launch,
            retried,
            controller: self.subscriptions.owner(),
            permission: crate::permissions::current(self.id.as_str()).effective(),
            started: Instant::now(),
        };
        let mut timing = PreparationTiming::new(switching);
        self.preparing_prompts = prompts.key;
        let prepared = Box::pin(activation::Plan::open(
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
            launch,
        ))
        .await;
        let (plan, worker) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                timing.fail();
                return Err(error);
            }
        };
        Ok(Preparation::new(worker, plan, route, fence, timing))
    }

    pub(super) async fn begin_switch(
        &mut self,
        route: Route,
        submission: u64,
        fresh: bool,
        retried: bool,
    ) -> anyhow::Result<()> {
        let source = self.binding().context("No committed source binding")?;
        let refresh = route.backend == self.backend;
        if refresh {
            ensure!(
                retried || self.needs_refresh() || self.acp_default_reset(&route),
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
        let lease = self.lease.as_ref().context("Missing source lease")?;
        ensure!(
            lease.unsettled(None).await?.is_empty(),
            "Unsettled input; inspect history pending and do not replay uncertain work"
        );
        let launch = if refresh {
            Launch::Refresh
        } else {
            self.continuation_launch(fresh || self.compacted_binding == Some(source))
        };
        let pending = self.prepare_binding(route, launch, true, retried).await?;
        self.bindings.prepare_switch(source, submission, pending);
        Ok(())
    }

    pub(super) fn owns_switch(&self) -> bool {
        self.bindings.reservation().is_some_and(|(source, id)| {
            self.binding() == Some(source)
                && self
                    .scheduler
                    .head()
                    .is_some_and(|head| head.id == id && self.scheduler.preparing())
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

    pub(super) async fn advance_startup(&mut self, event: RuntimeEvent) -> anyhow::Result<()> {
        let fence = self
            .bindings
            .preparation_fence()
            .context("Startup retired")?;
        let submission = self
            .scheduler
            .head()
            .context("Startup submission retired")?
            .id;
        let result = async {
            if !self.bindings.observe(event)? {
                return Ok(None);
            }
            self.verify_workspace_trust()?;
            ensure!(
                worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
                "Saved workspace is unavailable or changed"
            );
            if self.stale_preparation() {
                return Err(ScopeChanged.into());
            }
            self.commit_prepared_input().await.map(Some)
        }
        .await;
        match result {
            Ok(Some(ready)) => self.install_binding(ready).await,
            Ok(None) => Ok(()),
            Err(error) => match retry_reason(&error, fence) {
                Some(reason) => {
                    Box::pin(self.retry_preparation(fence, None, submission, reason)).await
                }
                None => Err(error),
            },
        }
    }

    pub(super) async fn candidate_event(&mut self, event: Option<RuntimeEvent>) {
        let fence = self
            .bindings
            .preparation_fence()
            .zip(self.bindings.reservation());
        if let Err(error) = self.advance_candidate(event).await {
            let retry = fence.and_then(|(fence, (source, submission))| {
                retry_reason(&error, fence).map(|reason| (fence, source, submission, reason))
            });
            let result = if let Some((fence, source, submission, reason)) = retry {
                Box::pin(self.retry_preparation(fence, Some(source), submission, reason)).await
            } else {
                Err(error)
            };
            if let Err(error) = result {
                if self.bindings.switching() {
                    self.fail_candidate(&error.to_string()).await;
                } else {
                    self.hold_failed_workspace_trust();
                    self.fail_submission(&error.to_string(), false);
                }
            }
        }
    }

    async fn retry_preparation(
        &mut self,
        fence: PreparationFence,
        source: Option<Binding>,
        submission: u64,
        reason: ContinuationReason,
    ) -> anyhow::Result<()> {
        let backend = self
            .scheduler
            .head()
            .context("Startup submission retired")?
            .route
            .backend;
        if let Err(cleanup) = self.bindings.discard_stale_preparation().await {
            self.log_continuation(
                backend,
                source.is_some(),
                ContinuationReason::CleanupUnconfirmed,
                fence.started,
            );
            return Err(cleanup.into());
        }
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        let head = self
            .scheduler
            .head()
            .filter(|head| head.id == submission && self.scheduler.preparing())
            .context("Startup submission retired")?;
        let owns_preparation = self.subscriptions.owner() == fence.controller
            && fence.controller.is_none_or(|(client, generation)| {
                self.subscriptions.owns_live(client, generation)
            });
        // The ordinary queue survives local takeover. Refresh its unsent input, not the
        // previous controller's native continuation or workspace-trust authority.
        let refresh_accepted_prompt = fence.launch == Launch::Refresh
            && matches!(reason, ContinuationReason::IncompatibleScope)
            && head.record.is_none()
            && self.bot.is_none()
            && self.assignment.is_none()
            && self.workspace_trust.is_none()
            && self.memory.preparing == self.wants_memory()
            && self.local_controller();
        ensure!(
            !self.bindings.cleanup_unconfirmed()
                && self.binding() == source
                && (owns_preparation || refresh_accepted_prompt)
                && crate::permissions::current(self.id.as_str()).effective() == fence.permission,
            "Native startup was not retried; its preparation authority changed"
        );
        let route = head.route.clone();
        // A trust proof belongs to the discarded candidate, never its replacement.
        self.clear_workspace_trust();
        self.log_continuation(backend, source.is_some(), reason, fence.started);
        if source.is_some() {
            // A same-backend route still checks Refresh, even though native reuse is excluded.
            self.begin_switch(route, submission, true, true).await
        } else {
            self.activate(route, true, true).await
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
            return Err(ScopeChanged.into());
        }
        let ready = self.commit_prepared_input().await?;
        // From this point the durable binding is the destination. Never roll back to the source.
        if let Err(error) = self.install_binding(ready).await {
            self.retire(&error.to_string()).await;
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
        let fence = self
            .bindings
            .preparation_fence()
            .context("Preparation retired")?;
        ensure!(
            crate::permissions::current(self.id.as_str()).effective() == fence.permission,
            "Permission scope changed during startup; nothing was sent"
        );
        self.verify_workspace_trust()?;
        if self.stale_preparation() {
            return Err(ScopeChanged.into());
        }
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
        if retired.is_err() && self.bindings.cleanup_unconfirmed() {
            self.log_continuation(
                self.backend,
                switching,
                ContinuationReason::CleanupUnconfirmed,
                ready.fence.started,
            );
        }
        retired?;
        let reason = if self.log.as_ref().is_some_and(LiveTranscript::resumed) {
            ContinuationReason::VerifiedResume
        } else if ready.fence.launch != Launch::Continue {
            ContinuationReason::ForcedFresh
        } else if matches!(
            self.backend,
            BackendId::Pi | BackendId::Codex | BackendId::Dsh
        ) {
            ContinuationReason::NoVerifiedCandidate
        } else {
            ContinuationReason::Unsupported
        };
        self.log_continuation(self.backend, switching, reason, ready.fence.started);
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
