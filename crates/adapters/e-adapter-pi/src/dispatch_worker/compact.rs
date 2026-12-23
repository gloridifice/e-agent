use std::path::PathBuf;

use e_agent_kernel::turn::Settlement;
use e_runtime::{agent::ModelSelection, CompactionModel};

use super::*;
use crate::{checkpoint, compaction_store};

pub(super) const COMPACT: Handler<Pi, Compact> = Handler {
    start: compact,
    register: |hooks| {
        hooks.handle(Selector::ManualCompaction, notice);
        hooks.response(response);
    },
};
pub(super) const ROUTE: Handler<Pi, CompactionRoute> = Handler {
    start: persist,
    register: |_| {},
};

#[derive(Default)]
pub(super) struct State {
    path: Option<PathBuf>,
    pub(super) active: Option<Pending>,
}
pub(super) struct Pending {
    key: Attempt,
    stage: Stage,
    start: bool,
    end: Option<RpcRecord>,
    finished: bool,
    reply: Option<RpcRecord>,
    original: Option<ModelSelection>,
    restore: Option<ModelSelection>,
    stop: Option<Stop>,
}
struct Stop {
    key: Attempt,
    phase: StopPhase,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum StopPhase {
    Waiting,
    Aborting,
    Verify,
    Verified,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Capture,
    Override,
    Compact,
    Finalize,
    RestoreModel,
    RestoreEffort,
    Verify,
}
impl Pending {
    fn can_abort(&self) -> bool {
        self.stage == Stage::Compact && self.start && self.end.is_none()
    }

    fn can_finalize(&self) -> bool {
        self.end.is_some()
            || matches!(
                self.stage,
                Stage::Finalize | Stage::RestoreModel | Stage::RestoreEffort | Stage::Verify
            )
    }
}

pub(super) struct Domain<'a> {
    pub state: &'a mut State,
    pub projector: &'a mut PiAdapter,
    pub local: &'a Arc<local::Local>,
}

impl State {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path, active: None }
    }
    pub fn selection_window(&self, owner: OperationId, target: Target) -> bool {
        self.active.as_ref().is_some_and(|p| {
            p.key.operation == owner
                && p.key.run.map(Target::Run) == Some(target)
                && p.original.is_some()
                && p.can_abort()
                && p.stop.is_none()
        })
    }
    pub fn owns_selection(&self, key: Attempt) -> bool {
        self.active
            .as_ref()
            .is_some_and(|p| key.run == p.key.run && p.original.is_some())
    }
    pub fn confirm_selection(&mut self, key: Attempt, route: &ModelSelection) {
        if let Some(p) = self
            .active
            .as_mut()
            .filter(|p| key.run == p.key.run && p.original.is_some())
        {
            p.restore = Some(route.clone());
        }
    }
    pub fn is_target(&self, key: Attempt) -> bool {
        self.active.as_ref().is_some_and(|p| key.run == p.key.run)
    }
    pub fn finished(&self, target: Target) -> bool {
        self.active
            .as_ref()
            .is_some_and(|p| p.finished && p.key.run.map(Target::Run) == Some(target))
    }
    pub fn permits_stop(&self, key: Attempt) -> bool {
        self.active
            .as_ref()
            .is_some_and(|p| p.stop.as_ref().is_some_and(|stop| stop.key == key))
    }
    pub fn permit_recovery(
        &self,
        step: Step,
        baseline: &ModelSelection,
        session: &str,
        bytes: &[u8],
    ) -> bool {
        let Some(p) = self
            .active
            .as_ref()
            .filter(|p| p.key == step.key && p.original.as_ref() == Some(baseline))
        else {
            return false;
        };
        let Some(target) = &p.restore else {
            return false;
        };
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return false;
        };
        let method = match p.stage {
            Stage::RestoreModel
                if value["provider"].as_str() == Some(&target.provider)
                    && value["modelId"].as_str() == Some(&target.model) =>
            {
                "set_model"
            }
            Stage::RestoreEffort
                if value["level"].as_str() == target.reasoning_effort.as_deref() =>
            {
                "set_thinking_level"
            }
            Stage::Verify => "get_state",
            _ => return false,
        };
        value["type"] == method
            && value["id"].as_str().is_some_and(|id| {
                id.strip_prefix("e-dispatch/")
                    .and_then(|id| id.rsplit_once('/'))
                    .and_then(|(prefix, _)| prefix.rsplit_once('/'))
                    == Some((session, method))
            })
    }
}

fn confirmed_idle(data: &Value) -> bool {
    data["isStreaming"] == false
        && data["isCompacting"] == false
        && data["pendingMessageCount"].as_u64() == Some(0)
}

fn domain(d: super::Domain<'_>) -> Result<Domain<'_>> {
    match d.feature {
        DomainState::Compact(domain) => Ok(domain),
        _ => Err(uncertain()),
    }
}

fn persist(
    _: Context<Pi>,
    lease: OpLease<Pi, CompactionRoute>,
    CompactionRoute(route): CompactionRoute,
) -> Workflow {
    Box::pin(async move {
        let result = lease.transition(|d| {
            let d = domain(d)?;
            let path = d
                .state
                .path
                .clone()
                .ok_or_else(|| rejected("Pi compaction model storage is unavailable"))?;
            let route = route.map(|(provider, model)| CompactionModel {
                version: 1,
                provider,
                model,
            });
            if route.as_ref().is_some_and(|route| {
                !route.is_valid()
                    || !d
                        .projector
                        .dispatch_has_model(&route.provider, &route.model)
            }) {
                return Err(rejected("Unknown Pi compaction model"));
            }
            Ok((path, route, d.local.clone()))
        });
        let (path, route, local) = match result.and_then(|x| x) {
            Ok(x) => x,
            Err(error) => return lease.fail(error),
        };
        lease
            .persist_route(move || async move {
                local
                    .blocking(move || {
                        compaction_store::save(&path, route.as_ref()).map_err(|_| uncertain())?;
                        let confirmed = compaction_store::load(&path).map_err(|_| uncertain())?;
                        if confirmed != route {
                            return Err(uncertain());
                        }
                        Ok(())
                    })
                    .await
            })
            .await
    })
}

fn compact(
    _: Context<Pi>,
    mut lease: OpLease<Pi, Compact>,
    Compact(instructions): Compact,
) -> Workflow {
    Box::pin(async move {
        let result = execute(&mut lease, instructions).await;
        route::terminal(lease, result)
    })
}

async fn execute(lease: &mut OpLease<Pi, Compact>, instructions: String) -> Result<Fact> {
    if instructions.len() > 64 * 1024 {
        return Err(rejected(
            "Pi compaction instructions exceed the dispatch limit",
        ));
    }
    let path = lease.transition(|d| domain(d).map(|d| d.state.path.clone()))??;
    let target = tokio::task::spawn_blocking(move || {
        path.map(|path| compaction_store::load(&path))
            .transpose()
            .map(Option::flatten)
    })
    .await
    .map_err(|_| stale())?
    .map_err(|_| rejected("Cannot read Pi compaction model"))?;
    let key = lease.key();
    lease.transition(|d| {
        let d = domain(d)?;
        if target
            .as_ref()
            .is_some_and(|want| !d.projector.dispatch_has_model(&want.provider, &want.model))
        {
            return Err(rejected("Configured Pi compaction model is unavailable"));
        }
        d.state.active = Some(Pending {
            key,
            stage: Stage::Capture,
            start: false,
            end: None,
            finished: false,
            reply: None,
            original: None,
            restore: None,
            stop: None,
        });
        Ok(())
    })??;
    let session = lease.transition(|d| d.wire.session.clone())?;
    let snapshot = call(
        lease,
        Stage::Capture,
        RpcCommand::GetState { id: None },
        false,
    )
    .await?;
    let snapshot = current_state(&snapshot, &session)
        .filter(|data| confirmed_idle(data))
        .ok_or_else(uncertain)?;
    let baseline = route::selection(snapshot).ok_or_else(uncertain)?;
    // Bare compaction still needs an owned state fence after an abort.
    lease.restore_before_write(Restoration {
        baseline: baseline.clone(),
        deadline: Instant::now() + Duration::from_secs(330),
    })?;
    lease.transition(|d| {
        let p = domain(d)?.state.active.as_mut().ok_or_else(uncertain)?;
        p.original = Some(baseline.clone());
        p.restore = Some(baseline.clone());
        Ok(())
    })??;
    let mut selected = true;
    let configured = target.is_some();
    if let Some(want) = target {
        if want.provider != baseline.provider || want.model != baseline.model {
            let reply = call(
                lease,
                Stage::Override,
                RpcCommand::SetModel {
                    id: None,
                    provider: want.provider.clone(),
                    model_id: want.model.clone(),
                },
                false,
            )
            .await?;
            selected = reply.bool("success") == Some(true);
            if selected {
                let data = call(
                    lease,
                    Stage::Override,
                    RpcCommand::GetState { id: None },
                    false,
                )
                .await?;
                selected = current_state(&data, &session).is_some_and(|data| {
                    confirmed_idle(data)
                        && data["model"]["provider"] == want.provider
                        && data["model"]["id"] == want.model
                });
            }
        }
        if selected {
            lease.selection_window(true)?;
        }
    }
    let compacted = if selected {
        let reply = call(
            lease,
            Stage::Compact,
            RpcCommand::Compact {
                id: None,
                custom_instructions: (!instructions.trim().is_empty()).then_some(instructions),
            },
            false,
        )
        .await?;
        reply.bool("success") == Some(true)
    } else {
        false
    };
    lease.selection_window(false)?;
    let (location, end) = lease.transition(|d| {
        let d = domain(d)?;
        let p = d.state.active.as_mut().ok_or_else(uncertain)?;
        p.stage = Stage::Finalize;
        Ok((d.projector.compaction_location(), p.end.take()))
    })??;
    let completion = if compacted {
        if let Some(end) = end {
            checkpoint::completed(&end, location).await
        } else {
            return Err(uncertain());
        }
    } else {
        None
    };
    lease.wait_for_recovery().await?;
    lease
        .wait_for(|state| {
            state
                .compact
                .active
                .as_ref()
                .filter(|p| {
                    p.key == key
                        && p.stop
                            .as_ref()
                            .is_none_or(|stop| stop.phase != StopPhase::Aborting)
                })
                .map(|_| ())
        })
        .await?;
    if configured {
        let route = lease.transition(|d| {
            domain(d)?
                .state
                .active
                .as_ref()
                .and_then(|p| p.restore.clone())
                .ok_or_else(uncertain)
        })??;
        for (stage, command) in [
            (
                Stage::RestoreModel,
                RpcCommand::SetModel {
                    id: None,
                    provider: route.provider,
                    model_id: route.model,
                },
            ),
            (
                Stage::RestoreEffort,
                RpcCommand::SetThinkingLevel {
                    id: None,
                    level: route.reasoning_effort.ok_or_else(uncertain)?,
                },
            ),
        ] {
            if call(lease, stage, command, true).await?.bool("success") != Some(true) {
                return Err(uncertain());
            }
        }
    }
    let verify = call(
        lease,
        Stage::Verify,
        RpcCommand::GetState { id: None },
        true,
    )
    .await?;
    if verify.bool("success") == Some(false) {
        lease.project(Fact::ControlUnconfirmed)?;
        lease
            .wait_for(|state| {
                state
                    .compact
                    .active
                    .as_ref()
                    .filter(|p| p.key == key && p.stop.is_some())
                    .map(|_| ())
            })
            .await?;
        call(
            lease,
            Stage::Verify,
            RpcCommand::GetState { id: None },
            true,
        )
        .await?;
    }
    lease
        .wait_for(|state| {
            state
                .compact
                .active
                .as_ref()
                .filter(|p| {
                    p.key == key
                        && p.stop
                            .as_ref()
                            .is_none_or(|stop| stop.phase == StopPhase::Verified)
                })
                .map(|_| ())
        })
        .await?;
    if let Some(checkpoint::Completion::Current(completion)) = completion {
        if let Some(fact) = lease.transition(|d| d.wire.checkpoint(completion))? {
            lease.project(fact)?;
        }
    }
    if compacted {
        Ok(Fact::evidence(RuntimeEventKind::NativeControlFinished))
    } else {
        Err(rejected("Pi compaction did not complete"))
    }
}

async fn call(
    lease: &mut OpLease<Pi, Compact>,
    stage: Stage,
    cmd: RpcCommand,
    recover: bool,
) -> Result<RpcRecord> {
    let frame = lease.transition(|d| {
        let frame = d.wire.frame(
            cmd,
            Duration::from_secs(if stage == Stage::Compact { 300 } else { 12 }),
        )?;
        domain(d)?
            .state
            .active
            .as_mut()
            .ok_or_else(uncertain)?
            .stage = stage;
        Ok(frame)
    })??;
    if recover {
        lease.recover(frame).await?;
    } else {
        lease.exchange(frame).await?;
    }
    lease.transition(|d| {
        domain(d)?
            .state
            .active
            .as_mut()
            .and_then(|p| p.reply.take())
            .ok_or_else(uncertain)
    })?
}

fn notice(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let d = domain(d)?;
    let p = d
        .state
        .active
        .as_mut()
        .filter(|p| p.stage == Stage::Compact && view.committed(p.key))
        .ok_or_else(uncertain)?;
    let record = record.ok_or_else(uncertain)?;
    match record.kind.as_str() {
        "compaction_start" if !p.start => p.start = true,
        "compaction_end" if p.start && p.end.is_none() => p.end = Some(record.clone()),
        _ => return Err(uncertain()),
    }
    let output = d.projector.record(record.clone());
    if !output.commands.is_empty() {
        return Err(uncertain());
    }
    let mut effects = Effects::new();
    if record.kind == "compaction_start" {
        effects.push(Effect::Project(p.key, Fact::ControlAccepted));
    }
    effects.extend(
        output
            .events
            .into_iter()
            .map(|event| Effect::Project(p.key, agent(event))),
    );
    Ok(effects)
}

fn response(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let session = d.wire.session.clone();
    let d = domain(d)?;
    let step = response_step(view)?;
    let p = d
        .state
        .active
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(uncertain)?;
    let record = record.ok_or_else(uncertain)?;
    let mut effects = vec![Effect::Prove(step)];
    if p.stage == Stage::Compact
        && record.bool("success") == Some(true)
        && p.end.as_ref().is_none_or(|end| {
            end.bool("aborted") != Some(false) || end.field("result") != record.field("data")
        })
    {
        return Err(uncertain());
    }
    if p.stage == Stage::Override && record.string("command") == Some("get_state") {
        if let Some(data) = current_state(record, &session) {
            d.projector.dispatch_state(data);
        }
    }
    if p.stage == Stage::Verify && !(record.bool("success") == Some(false) && !view.stopping()) {
        let data = current_state(record, &session)
            .filter(|data| confirmed_idle(data))
            .ok_or_else(uncertain)?;
        let expected = p.restore.as_ref().ok_or_else(uncertain)?;
        if !route::same_selection(data, expected) || view.restoration(p.key).is_none() {
            return Err(uncertain());
        }
        effects.push(Effect::Restored(p.key));
        effects.push(Effect::Candidate(p.key, Settlement::LocalInput, vec![]));
        effects.extend(
            d.projector
                .dispatch_state(data)
                .into_iter()
                .map(|event| Effect::Project(p.key, agent(event))),
        );
        p.finished = true;
        if view.stopping() && p.stop.is_none() {
            let key = view.active(Slot::Interrupt).next().ok_or_else(uncertain)?;
            p.stop = Some(Stop {
                key,
                phase: StopPhase::Waiting,
            });
        }
    }
    if p.reply.replace(record.clone()).is_some() {
        return Err(uncertain());
    }
    Ok(effects)
}

pub(super) async fn interrupt(lease: &mut OpLease<Pi, Interrupt>) -> Result<()> {
    let key = lease.key();
    lease.transition(|d| {
        let DomainState::Stop(_, state, _) = d.feature else {
            return Err(uncertain());
        };
        let p = state
            .active
            .as_mut()
            .filter(|p| p.key.run == key.run)
            .ok_or_else(uncertain)?;
        let stop = p.stop.get_or_insert(Stop {
            key,
            phase: StopPhase::Waiting,
        });
        if stop.key != key {
            return Err(uncertain());
        }
        Ok(())
    })??;
    // The committed compact RPC may report start after stop admission.
    lease
        .wait_for(|state| {
            state
                .compact
                .active
                .as_ref()
                .filter(|p| p.can_abort() || p.can_finalize())
                .map(|_| ())
        })
        .await?;
    let abort = lease.transition(|d| {
        let DomainState::Stop(_, state, _) = d.feature else {
            return Err(uncertain());
        };
        let p = state.active.as_mut().ok_or_else(uncertain)?;
        let abort = p.can_abort();
        let stop = p
            .stop
            .as_mut()
            .filter(|stop| stop.key == key)
            .ok_or_else(uncertain)?;
        stop.phase = if abort {
            StopPhase::Aborting
        } else {
            StopPhase::Verify
        };
        abort
            .then(|| {
                d.wire
                    .frame(RpcCommand::Abort { id: None }, Duration::from_secs(12))
            })
            .transpose()
    })??;
    if let Some(frame) = abort {
        lease.exchange(frame).await?;
    }
    lease
        .wait_for(|state| {
            state
                .compact
                .active
                .as_ref()
                .filter(|p| p.key.run == key.run && p.finished)
                .map(|_| ())
        })
        .await?;
    let frame = lease.transition(|d| {
        d.wire
            .frame(RpcCommand::GetState { id: None }, Duration::from_secs(12))
    })??;
    lease.exchange(frame).await?;
    Ok(())
}

pub(super) fn stop_response(
    state: &mut State,
    session: &str,
    step: Step,
    reply: &RpcRecord,
) -> Result<Effects> {
    let p = state.active.as_mut().ok_or_else(uncertain)?;
    let stop = p
        .stop
        .as_mut()
        .filter(|stop| stop.key == step.key)
        .ok_or_else(uncertain)?;
    match (stop.phase, reply.string("command")) {
        (StopPhase::Aborting, Some("abort")) if reply.bool("success") == Some(true) => {
            stop.phase = StopPhase::Verify;
        }
        (StopPhase::Verify, Some("get_state"))
            if p.finished
                && current_state(reply, session).is_some_and(|data| {
                    confirmed_idle(data)
                        && p.restore
                            .as_ref()
                            .is_some_and(|expected| route::same_selection(data, expected))
                }) =>
        {
            stop.phase = StopPhase::Verified;
        }
        _ => return Err(uncertain()),
    }
    Ok(vec![Effect::Prove(step)])
}
