use super::*;
use e_agent_kernel::{
    recovery::{LaunchIntent as Intent, Recovery},
    timing::Readiness,
};
use e_runtime::{
    session_diagnostics::{Owner, Phase as Diagnostic, Scope, Span},
    RuntimeError,
};

#[cfg(test)]
mod tests;

fn cleanup_unconfirmed(error: &RuntimeError) -> bool {
    error.kind == RuntimeErrorKind::CleanupUnconfirmed
}

fn require_cleanup(result: Result<(), RuntimeError>) -> Result<(), RuntimeError> {
    match result {
        Err(error) if cleanup_unconfirmed(&error) => Err(error),
        _ => Ok(()),
    }
}

pub(super) struct Bindings {
    state: State,
    recovery: Recovery,
}

mod state;
use state::{Active, Detached, State};

struct Candidate {
    source: Binding,
    submission: u64,
    pending: Preparation,
}

pub(super) struct Preparation {
    worker: RuntimeHandle,
    plan: activation::Plan,
    route: Route,
    readiness: Readiness,
    attached: Option<AttachedSession>,
    catalog: Option<CatalogEvent>,
    commands: Option<CatalogEvent>,
    skills: Option<CatalogEvent>,
    mcp_available: bool,
    steering: bool,
    continuation: Option<NativeContinuation>,
    snapshot: bool,
    collaboration: bool,
    fence: PreparationFence,
    timing: PreparationTiming,
}

#[derive(Clone, Copy)]
pub(super) struct PreparationFence {
    pub launch: activation::Launch,
    pub retried: bool,
    pub controller: Option<(u64, u64)>,
    pub permission: e_runtime::PermissionLevel,
    pub started: Instant,
}

pub(super) struct PreparationTiming {
    owner: Owner,
    handoff: Option<Span>,
    readiness: Option<Span>,
}

impl PreparationTiming {
    pub fn new(switching: bool) -> Self {
        let owner = Owner::new(Scope::Binding);
        Self {
            handoff: switching.then(|| owner.span(Diagnostic::HandoffPrepare)),
            readiness: None,
            owner,
        }
    }

    pub fn fail(&mut self) {
        if let Some(span) = self.handoff.take() {
            span.finish(false);
        }
        if let Some(span) = self.readiness.take() {
            span.finish(false);
        }
    }
}

pub(super) struct Ready {
    pub worker: RuntimeHandle,
    pub idle: Option<watch::Receiver<bool>>,
    pub log: LiveTranscript,
    pub notice: Option<String>,
    pub bridge: Option<crate::delegation::Bridge>,
    pub aliases: Option<crate::model_aliases::Snapshot>,
    pub route: Route,
    pub requested_model: Option<ModelSelection>,
    pub attached: AttachedSession,
    pub catalog: Option<CatalogEvent>,
    pub commands: Option<CatalogEvent>,
    pub skills: Option<CatalogEvent>,
    pub mcp_available: bool,
    pub steering: bool,
    pub collaboration: bool,
    pub timing: Owner,
    pub fence: PreparationFence,
}

impl Preparation {
    pub(super) fn new(
        worker: RuntimeHandle,
        plan: activation::Plan,
        route: Route,
        fence: PreparationFence,
        mut timing: PreparationTiming,
    ) -> Self {
        timing.readiness = Some(timing.owner.span(Diagnostic::Readiness));
        Self {
            worker,
            plan,
            readiness: Readiness::new(route.backend, Instant::now().into_std()),
            route,
            attached: None,
            catalog: None,
            commands: None,
            skills: None,
            mcp_available: false,
            steering: false,
            continuation: None,
            snapshot: false,
            collaboration: false,
            fence,
            timing,
        }
    }

    fn observe(&mut self, event: RuntimeEvent) -> anyhow::Result<bool> {
        if event.binding != self.worker.binding() || event.operation.is_some() {
            return Ok(false);
        }
        let backend = self.route.backend;
        if backend == BackendId::Codex {
            self.collaboration |= codex::observed_collaboration(&event.kind);
        }
        match event.kind {
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(attached))) => {
                if let Some(previous) = &self.attached {
                    ensure!(previous == &attached, "Ambiguous native startup attachment");
                } else {
                    self.attached = Some(attached);
                }
            }
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
                records,
                truncated,
            })) => {
                ensure!(!self.snapshot, "Ambiguous native startup snapshot");
                self.plan.validate_snapshot(&records, truncated)?;
                self.snapshot = true;
            }
            RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Models { .. })) => {
                self.catalog = Some(catalog)
            }
            RuntimeEventKind::StaleContinuation
                if self.fence.launch == activation::Launch::Continue
                    && matches!(backend, BackendId::Pi | BackendId::Codex | BackendId::Dsh) =>
            {
                return Err(super::super::continuation::StaleContinuation.into());
            }
            RuntimeEventKind::Continuation(continuation) => {
                if let Some(previous) = &self.continuation {
                    ensure!(previous == &continuation, "Ambiguous native continuation");
                } else {
                    self.continuation = Some(continuation);
                }
            }
            RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Commands(_)))
                if backend == BackendId::Pi =>
            {
                self.commands = Some(catalog)
            }
            RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Skills(_)))
                if backend == BackendId::Pi =>
            {
                self.skills = Some(catalog)
            }
            RuntimeEventKind::Agent(AgentEvent::Mcp(e_runtime::mcp::McpEvent::Available(
                available,
            ))) if backend == BackendId::Pi => self.mcp_available = available,
            RuntimeEventKind::Agent(
                AgentEvent::Session(
                    SessionEvent::Cost { .. }
                    | SessionEvent::Delegation { .. }
                    | SessionEvent::FastMode(_)
                    | SessionEvent::ExtensionStatus { .. }
                    | SessionEvent::Status(AgentStatus::Idle | AgentStatus::Custom(_))
                    | SessionEvent::Title(_),
                )
                | AgentEvent::Catalog(_)
                | AgentEvent::Mcp(_),
            ) => {}
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                if matches!(
                    record.fact,
                    e_runtime::agent::TimelineFact::Custom { .. }
                        | e_runtime::agent::TimelineFact::Audit { .. }
                        | e_runtime::agent::TimelineFact::SessionTitle { .. }
                ) => {}
            RuntimeEventKind::Ready(capabilities) => {
                ensure!(
                    self.readiness.is_live(Instant::now().into_std()),
                    "Native readiness is outside the startup window"
                );
                ensure!(
                    self.attached.is_some(),
                    "Native readiness omitted attachment"
                );
                ensure!(
                    self.snapshot || !self.plan.requires_snapshot(),
                    "Native readiness omitted its startup snapshot"
                );
                if let Some(span) = self.timing.readiness.take() {
                    span.finish(true);
                }
                self.steering =
                    matches!(capabilities.steering, e_runtime::Support::Available { .. });
                if let activation::Plan::Antigravity(plan, _) = &mut self.plan {
                    plan.history_tools = matches!(
                        capabilities.host_tools,
                        e_runtime::Support::Available { .. }
                    );
                }
                return Ok(true);
            }
            RuntimeEventKind::Error(error) => return Err(error.into()),
            _ => anyhow::bail!("Native worker emitted unexpected work before readiness"),
        }
        Ok(false)
    }

    async fn commit(mut self, lease: &Conversation, input: &str) -> anyhow::Result<Ready> {
        let attached = self.attached.expect("qualified attachment");
        let route = Route {
            backend: self.route.backend,
            model: match &self.catalog {
                Some(CatalogEvent::Models { current, .. }) => current.clone(),
                _ => None,
            },
        };
        let idle = self.plan.pi_idle();
        let commit = self.timing.handoff.take().map(|preparation| {
            preparation.finish(true);
            self.timing.owner.span(Diagnostic::HandoffCommit)
        });
        let result = match serde_json::to_string(&route) {
            Ok(saved) => {
                Box::pin(self.plan.commit(
                    lease,
                    &attached,
                    route.model.as_ref(),
                    self.continuation,
                    Some(saved),
                    crate::history::context::Input::new(input, self.catalog.as_ref()),
                ))
                .await
            }
            Err(error) => Err(error.into()),
        };
        if let Some(span) = commit {
            span.finish(result.is_ok());
        }
        let (mut log, notice, bridge, aliases) = match result {
            Ok(committed) => committed,
            Err(error) => {
                let cleanup = self.worker.shutdown().await;
                if error.is::<super::super::continuation::StaleContinuation>() {
                    cleanup?;
                } else {
                    require_cleanup(cleanup)?;
                }
                return Err(error);
            }
        };
        log.set_native_permission(self.fence.permission);
        Ok(Ready {
            worker: self.worker,
            idle,
            log,
            notice,
            bridge,
            aliases,
            route,
            requested_model: self.route.model,
            attached,
            catalog: self.catalog,
            commands: self.commands,
            skills: self.skills,
            mcp_available: self.mcp_available,
            steering: self.steering,
            collaboration: self.collaboration,
            timing: self.timing.owner,
            fence: self.fence,
        })
    }
}

impl Bindings {
    pub(super) async fn open(lease: Option<&Conversation>) -> anyhow::Result<Self> {
        let intent = match lease {
            Some(lease) if !lease.unsettled(None).await?.is_empty() => Intent::AwaitingSend,
            Some(lease) if lease.requires_fresh_binding().await? => Intent::Fresh,
            _ => Intent::Normal,
        };
        Ok(Self {
            state: Box::new(Detached(intent)),
            recovery: Recovery::default(),
        })
    }

    pub(super) fn cleanup_unconfirmed(&self) -> bool {
        self.recovery.cleanup_unconfirmed()
    }

    pub(super) fn mark_cleanup_unconfirmed(&mut self) {
        self.recovery.hold_cleanup();
    }

    pub(super) fn recovery_state(
        &self,
        other_cleanup_hold: bool,
        unresolved_work: bool,
    ) -> e_runtime::shared_session::RecoveryState {
        self.recovery
            .state(self.state.intent(), other_cleanup_hold, unresolved_work)
    }
    pub(super) fn starting(&self) -> bool {
        self.state.starting()
    }
    pub(super) fn switching(&self) -> bool {
        self.reservation().is_some()
    }
    pub(super) fn awaiting_send(&self) -> bool {
        matches!(self.state.intent(), Intent::AwaitingSend)
    }
    pub(super) fn require_send(&mut self) {
        assert!(self.worker().is_none());
        self.state = Box::new(Detached(Intent::AwaitingSend));
    }
    pub(super) fn fresh_after_retirement(&mut self) {
        assert!(self.worker().is_none());
        self.state = Box::new(Detached(Intent::Fresh));
        self.recovery = Recovery::default();
    }
    pub(super) fn confirm_send(&mut self) {
        self.state.confirm_send(&mut self.recovery);
    }
    pub(super) fn fresh(&self) -> bool {
        matches!(self.state.intent(), Intent::Fresh)
    }
    pub(super) fn worker(&self) -> Option<&RuntimeHandle> {
        self.state.worker()
    }
    pub(super) fn idle(&self) -> Option<&watch::Receiver<bool>> {
        self.state.active()?.idle.as_ref()
    }
    pub(super) fn idle_confirmed(&self) -> bool {
        self.idle()
            .is_some_and(|idle| idle.has_changed().is_ok() && *idle.borrow())
    }

    pub(super) fn start(&mut self, pending: Preparation) {
        self.state = self.state.start(pending);
    }
    pub(super) fn prepare_switch(
        &mut self,
        source: Binding,
        submission: u64,
        pending: Preparation,
    ) {
        self.state.prepare_switch(Candidate {
            source,
            submission,
            pending,
        });
    }
    pub(super) fn reservation(&self) -> Option<(Binding, u64)> {
        let c = self.state.active()?.candidate.as_ref()?;
        Some((c.source, c.submission))
    }
    pub(super) fn observe(&mut self, event: RuntimeEvent) -> anyhow::Result<bool> {
        self.state
            .preparation()
            .context("Native preparation retired")?
            .observe(event)
    }

    pub(super) fn preparation_fence(&mut self) -> Option<PreparationFence> {
        Some(self.state.preparation()?.fence)
    }

    pub(super) fn review_trust(&mut self, event: RuntimeEvent) -> anyhow::Result<String> {
        let pending = self
            .state
            .preparation()
            .context("No workspace trust preparation")?;
        ensure!(
            pending.worker.binding() == event.binding
                && event.operation.is_none()
                && pending.attached.is_none(),
            "Unexpected workspace trust request"
        );
        let activation::Plan::Cursor(plan) = &mut pending.plan else {
            anyhow::bail!("Workspace trust requires a Cursor preparation");
        };
        ensure!(
            pending.readiness.request_review(Instant::now().into_std()),
            "Unexpected workspace trust request"
        );
        plan.review_trust()
    }

    pub(super) async fn trust_workspace(
        &mut self,
        cwd: &std::path::Path,
    ) -> anyhow::Result<super::cursor::TrustProof> {
        let pending = self
            .state
            .preparation()
            .context("No workspace trust preparation")?;
        let activation::Plan::Cursor(plan) = &mut pending.plan else {
            anyhow::bail!("Workspace trust requires a Cursor preparation");
        };
        ensure!(
            pending
                .readiness
                .resume_after_review(pending.route.backend, Instant::now().into_std()),
            "No pending workspace trust decision"
        );
        let result = plan.trust(cwd).await;
        self.recovery.record_cleanup(result.as_ref().map(|_| ()));
        result.map_err(Into::into)
    }

    fn take_preparation(&mut self) -> Option<Preparation> {
        let current = std::mem::replace(&mut self.state, Box::new(Detached(Intent::Normal)));
        let (next, pending) = current.take();
        self.state = next;
        pending
    }
    pub(super) async fn commit_preparation(
        &mut self,
        lease: &Conversation,
        input: &str,
    ) -> anyhow::Result<Ready> {
        let pending = self
            .take_preparation()
            .context("No qualified native preparation")?;
        // Keep the six-way activation future out of the actor's nested event and handoff frames.
        let result = Box::pin(pending.commit(lease, input)).await;
        if result.as_ref().is_err_and(|error| {
            error
                .downcast_ref::<RuntimeError>()
                .is_some_and(cleanup_unconfirmed)
        }) {
            self.recovery.hold_cleanup();
        }
        result
    }

    pub(super) async fn cancel_preparation(&mut self) -> Result<(), RuntimeError> {
        self.end_preparation(false).await
    }

    pub(super) async fn end_preparation(&mut self, failed: bool) -> Result<(), RuntimeError> {
        require_cleanup(self.stop_preparation(failed).await)
    }

    pub(super) async fn discard_stale_preparation(&mut self) -> Result<(), RuntimeError> {
        self.stop_preparation(true).await
    }

    async fn stop_preparation(&mut self, failed: bool) -> Result<(), RuntimeError> {
        if let Some(mut pending) = self.take_preparation() {
            if failed {
                pending.timing.fail();
            }
            let result = pending.worker.shutdown().await;
            self.recovery.record_cleanup(result.as_ref().map(|_| ()));
            result?;
        }
        Ok(())
    }

    fn observe_cleanup(&mut self, result: Result<(), RuntimeError>) -> Result<(), RuntimeError> {
        self.recovery.record_cleanup(result.as_ref().map(|_| ()));
        require_cleanup(result)
    }

    pub(super) fn health(&self) -> Option<e_runtime::ObservationHealth> {
        Some(self.state.active()?.reader.health())
    }
    pub(super) fn stop_unreachable(&self) -> bool {
        if !self.link_held() {
            return false;
        }
        if let Some(Active { worker, .. }) = self.state.active() {
            worker.request_shutdown();
            return true;
        }
        false
    }

    pub(super) fn link_held(&self) -> bool {
        self.health().is_some_and(|health| {
            health.write_closed
                || health.quarantined
                || !matches!(
                    health.link,
                    e_runtime::ObservationLink::Connected | e_runtime::ObservationLink::Restored
                )
        })
    }

    pub(super) fn pending_bytes(&self) -> usize {
        self.state.active().map_or(0, |a| a.reader.pending_bytes())
    }

    pub(super) fn applied(&mut self, binding: Binding) {
        if let Some(Active { worker, reader, .. }) = self.state.active_mut() {
            if worker.binding() == binding {
                reader.applied();
            }
        }
    }

    pub(super) fn pending_source_event(&mut self) -> anyhow::Result<Option<RuntimeEvent>> {
        let Some(Active { worker, reader, .. }) = self.state.active_mut() else {
            anyhow::bail!("Source native binding retired")
        };
        reader.pending_source(worker)
    }

    pub(super) async fn install(
        &mut self,
        worker: RuntimeHandle,
        idle: Option<watch::Receiver<bool>>,
    ) -> anyhow::Result<()> {
        let previous = std::mem::replace(
            &mut self.state,
            Box::new(Active {
                reader: Box::new(observer::Reader::new(&worker)),
                worker,
                idle,
                candidate: None,
            }),
        );
        if let Some(mut worker) = previous.retire() {
            if let Err(error) = worker.shutdown().await {
                let cleanup = cleanup_unconfirmed(&error);
                if cleanup {
                    self.recovery.hold_cleanup();
                }
                return Err(error).context(if cleanup {
                    "Retired source cleanup could not be verified; destination input was not sent"
                } else {
                    "Retired source settlement could not be confirmed; destination input was not sent"
                });
            }
        }
        Ok(())
    }

    pub(super) async fn stop_active(&mut self) -> anyhow::Result<()> {
        let Some(Active { worker, .. }) = self.state.active_mut() else {
            anyhow::bail!("No active worker")
        };
        let result = worker.shutdown().await;
        self.observe_cleanup(result)?;
        Ok(())
    }

    pub(super) async fn stop(&mut self) -> Result<(), RuntimeError> {
        let pending = self.cancel_preparation().await;
        let active = if let Some(Active { worker, .. }) = self.state.active_mut() {
            let result = worker.shutdown().await;
            self.state = Box::new(Detached(Intent::Normal));
            self.observe_cleanup(result)
        } else {
            Ok(())
        };
        pending.and(active)
    }

    pub(super) async fn next(&mut self) -> Event {
        if let Some(Active {
            worker,
            reader,
            idle,
            candidate,
        }) = self.state.active_mut()
        {
            return tokio::select! {
                event = reader.next(worker, !self.recovery.cleanup_unconfirmed()) => event,
                _ = idle_changed(idle) => Event::PiIdle,
                event = async {
                    let Some(candidate) = candidate else { return std::future::pending().await };
                    tokio::select! {
                        _ = e_runtime::wait_for_deadline(candidate.pending.readiness.deadline()) => Event::SwitchDeadline,
                        event = candidate.pending.worker.recv() => Event::Candidate(event),
                    }
                } => event,
            };
        }
        let Some(start) = self.state.preparation() else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = e_runtime::wait_for_deadline(start.readiness.deadline()) => Event::Deadline,
            event = start.worker.recv() => Event::Native(event),
        }
    }
}
