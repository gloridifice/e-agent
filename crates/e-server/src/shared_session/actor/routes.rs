use super::*;
use e_runtime::agent::{TimelineFact, ToolCapability};

pub(super) struct Switching {
    submission: u64,
    pub(super) deadline: Instant,
    source: Binding,
    route: Route,
    worker: RuntimeHandle,
    plan: activation::Plan,
    attached: Option<AttachedSession>,
    catalog: Option<CatalogEvent>,
    commands: Option<CatalogEvent>,
    skills: Option<CatalogEvent>,
    mcp_available: bool,
    continuation: Option<NativeContinuation>,
    snapshot: bool,
}

pub(super) async fn receive(candidate: &mut Option<Switching>) -> Option<RuntimeEvent> {
    match candidate {
        Some(candidate) => candidate.worker.recv().await,
        None => std::future::pending().await,
    }
}

pub(super) fn observed_collaboration(event: &RuntimeEventKind) -> bool {
    let collaboration = |record: &e_runtime::agent::TimelineRecord| {
        matches!(super::snapshot::metadata(record), TimelineFact::ToolCall(tool) if matches!(&tool.capability,
            ToolCapability::Custom { namespace, name } if namespace == "codex" && name == "collaboration"))
    };
    match event {
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
            records, ..
        })) => records.iter().any(collaboration),
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
            collaboration(record)
        }
        _ => false,
    }
}

impl Actor {
    pub(super) fn publish_confirmed_route(
        &mut self,
        route: Route,
        using_backend_default: bool,
    ) -> anyhow::Result<()> {
        self.backend = route.backend;
        self.using_backend_default = using_backend_default;
        self.send_model.clone_from(&route.model);
        self.live_model.clone_from(&route.model);
        self.broadcast(Update::Route(route))
    }

    pub(super) fn switch_idle(&self) -> anyhow::Result<()> {
        ensure!(
            self.backend != BackendId::Dsh,
            "Attached DSH does not participate in route switching"
        );
        ensure!(self.queue.is_empty(), "Wait for pending submissions");
        self.settled_binding().map_err(anyhow::Error::msg)
    }

    pub(super) fn settled_binding(&self) -> Result<(), &'static str> {
        if !self.verified_idle() || self.local_shell.is_some() {
            return Err("Wait for native input, decisions and the local shell to settle");
        }
        if self.native_children_unverified {
            return Err("Cannot verify that native collaboration is settled");
        }
        if !self.tasks.decisions.is_empty() {
            return Err("The source binding still owns a pending child decision");
        }
        if self.tasks.delivery.is_some() || self.tasks.coordinator.awaiting_receipt() {
            return Err("Wait for the in-flight child result receipt");
        }
        Ok(())
    }

    pub(super) async fn begin_switch(
        &mut self,
        route: Route,
        submission: u64,
    ) -> anyhow::Result<()> {
        let source = self.binding().context("No committed source binding")?;
        ensure!(
            route.backend != self.backend
                && self.backend != BackendId::Dsh
                && route.backend != BackendId::Dsh,
            "Only supported cross-agent handoffs prepare a candidate"
        );
        self.settled_binding().map_err(anyhow::Error::msg)?;
        ensure!(
            worktrees::available(&self.cwd, self.checkout.as_ref()).await?,
            "Saved workspace is unavailable or changed"
        );
        let binding = self.allocate_binding()?;
        let lease = self.lease.as_ref().context("Missing source lease")?;
        ensure!(
            lease.unsettled(None).await?.is_empty(),
            "Unsettled input; inspect history pending and do not replay uncertain work"
        );
        let (plan, worker) = activation::Plan::open(
            route.backend,
            lease,
            &self.cwd,
            self.executable_for(route.backend),
            route.model.clone(),
            binding,
            self.previous_workspace.is_some(),
            None,
            None,
            true,
            self.chart_guidance(),
        )
        .await?;
        self.switching = Some(Switching {
            submission,
            deadline: Instant::now() + STARTUP_TIMEOUT,
            source,
            route,
            worker,
            plan,
            attached: None,
            catalog: None,
            commands: None,
            skills: None,
            mcp_available: false,
            continuation: None,
            snapshot: false,
        });
        Ok(())
    }

    pub(super) fn owns_switch(&self, candidate: &Switching) -> bool {
        self.binding() == Some(candidate.source)
            && self.queue.first().is_some_and(|head| {
                head.id == candidate.submission && head.phase == SubmissionPhase::Preparing
            })
    }

    pub(super) fn fail_candidate(&mut self, reason: &str) {
        if self.switching.take().is_some() {
            self.fail_submission(reason, false);
        }
    }

    pub(super) async fn candidate_event(&mut self, event: Option<RuntimeEvent>) {
        let result = self.advance_candidate(event).await;
        if let Err(error) = result {
            self.fail_candidate(&error.to_string());
        }
    }

    async fn advance_candidate(&mut self, event: Option<RuntimeEvent>) -> anyhow::Result<()> {
        let event = event.context("Candidate disconnected before route confirmation")?;
        let candidate = self.switching.as_mut().expect("candidate is active");
        ensure!(
            event.binding == candidate.worker.binding(),
            "Unexpected candidate binding"
        );
        ensure!(
            event.operation.is_none(),
            "Candidate emitted an unsolicited native operation"
        );
        let capabilities = match event.kind {
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(attached))) => {
                ensure!(
                    candidate.attached.replace(attached).is_none(),
                    "Ambiguous candidate attachment"
                );
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
                records,
                truncated,
            })) => {
                ensure!(!candidate.snapshot, "Ambiguous candidate snapshot");
                candidate.plan.validate_snapshot(&records, truncated)?;
                candidate.snapshot = true;
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Models { .. })) => {
                candidate.catalog = Some(catalog);
                return Ok(());
            }
            RuntimeEventKind::Continuation(continuation) => {
                ensure!(
                    candidate.continuation.replace(continuation).is_none(),
                    "Ambiguous candidate continuation"
                );
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Commands(_)))
                if candidate.route.backend == BackendId::Pi =>
            {
                candidate.commands = Some(catalog);
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Catalog(catalog @ CatalogEvent::Skills(_)))
                if candidate.route.backend == BackendId::Pi =>
            {
                candidate.skills = Some(catalog);
                return Ok(());
            }
            RuntimeEventKind::Agent(AgentEvent::Mcp(e_runtime::mcp::McpEvent::Available(
                available,
            ))) if candidate.route.backend == BackendId::Pi => {
                candidate.mcp_available = available;
                return Ok(());
            }
            RuntimeEventKind::Agent(
                AgentEvent::Session(
                    SessionEvent::Cost { .. }
                    | SessionEvent::Delegation { .. }
                    | SessionEvent::FastMode(_),
                )
                | AgentEvent::Mcp(_),
            ) if candidate.route.backend == BackendId::Pi => return Ok(()),
            RuntimeEventKind::Ready(capabilities) => capabilities,
            RuntimeEventKind::Error(error) => return Err(error.into()),
            _ => anyhow::bail!("Candidate emitted unexpected work before readiness"),
        };

        // A simultaneously ready source event must not be hidden by candidate readiness.
        match self
            .worker
            .as_mut()
            .context("Source native binding retired")?
            .try_recv()
        {
            Ok(source_event) => {
                if let Err(error) = self.native(source_event).await {
                    self.retire(&error.to_string()).await;
                }
                anyhow::bail!("Source emitted native activity while preparing the route");
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {
                anyhow::bail!("Source worker disconnected")
            }
            Err(mpsc::error::TryRecvError::Empty) => {}
        }
        let candidate = self.switching.as_ref().expect("candidate is active");
        ensure!(
            self.owns_switch(candidate),
            "Source binding or submission changed while preparing the route"
        );
        self.settled_binding().map_err(anyhow::Error::msg)?;
        ensure!(
            candidate.snapshot || !candidate.plan.requires_snapshot(),
            "Candidate readiness omitted its startup snapshot"
        );
        let candidate = self.switching.take().expect("candidate is active");
        let result: anyhow::Result<()> = async {
            let attached = candidate
                .attached
                .context("Candidate readiness omitted attachment")?;
            let catalog = candidate.catalog;
            let model = match &catalog {
                Some(CatalogEvent::Models { current, .. }) => current.clone(),
                _ => None,
            };
            let pi_idle = candidate.plan.pi_idle();
            let route = Route {
                backend: candidate.route.backend,
                model,
            };
            let (log, notice, bridge, aliases) = candidate
                .plan
                .commit(
                    self.lease.as_ref().context("Missing source lease")?,
                    &attached,
                    route.model.as_ref(),
                    candidate.continuation,
                    Some(serde_json::to_string(&route)?),
                )
                .await?;

            let binding = candidate.worker.binding();
            self.worker = Some(candidate.worker);
            self.models = match &catalog {
                Some(CatalogEvent::Models { providers, .. }) => providers.clone(),
                _ => Vec::new(),
            };
            self.log = Some(log);
            self.pi_idle = pi_idle;
            self.pi_decision_ids.clear();
            self.native_children_unverified = false;
            self.can_review = matches!(capabilities.approvals, Support::Available { .. });
            self.tasks.replace_parent(binding, bridge, aliases);
            self.live = LiveState::default();
            self.publish_confirmed_route(route, candidate.route.model.is_none())?;
            self.broadcast(Update::Binding(Some(binding)))?;
            self.broadcast(Update::Agent(AgentEvent::Session(SessionEvent::Attached(
                attached,
            ))))?;
            self.set_pi_mcp_available(candidate.mcp_available)?;
            self.submission_ready(notice).await?;
            for catalog in [catalog, candidate.commands, candidate.skills]
                .into_iter()
                .flatten()
            {
                self.broadcast(Update::Agent(AgentEvent::Catalog(catalog)))?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            self.fail_submission(&error.to_string(), false);
        }
        Ok(())
    }
}
