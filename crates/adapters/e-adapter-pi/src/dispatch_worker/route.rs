use e_agent_kernel::timing::route_confirmation_budget;
use e_runtime::agent::{AsapQueueOperation, InteractionEvent, ModelSelection};

use super::*;

pub(super) const MODELS: Handler<Pi, ModelGet> = Handler {
    start: models,
    register,
};
pub(super) const SET_MODEL: Handler<Pi, ModelSet> = Handler {
    start: set_model,
    register,
};
pub(super) const PING: Handler<Pi, Ping> = Handler {
    start: ping,
    register,
};
pub(super) const CAPTURE: Handler<Pi, Capture> = Handler {
    start: capture,
    register,
};
pub(super) const CLEAR: Handler<Pi, ClearAsap> = Handler {
    start: clear,
    register,
};
pub(super) const ATTACH: Handler<Pi, Attach> = Handler {
    start: attach,
    register,
};

#[derive(Default)]
pub(super) struct State {
    replies: std::collections::HashMap<Attempt, RpcRecord>,
    verifying: Option<(Attempt, ModelSelection)>,
    attachment_root: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

impl State {
    pub fn new(launch: &PiLaunchOptions, root: std::path::PathBuf) -> Self {
        Self {
            attachment_root: (!launch.shared_extension_ui
                && !launch.delegated_child
                && launch.execution == ExecutionBoundary::Native)
                .then(|| (root, launch.cwd.clone())),
            ..Self::default()
        }
    }

    pub fn can_attach(&self) -> bool {
        self.attachment_root.is_some()
    }
}

pub(super) struct Domain<'a> {
    pub state: &'a mut State,
    pub projector: &'a mut PiAdapter,
    pub compact: &'a mut compact::State,
    pub run: &'a mut foreground::State,
    pub refresh: &'a mut refresh::State,
    pub mcp: &'a mut mcp::State,
    pub reverse: &'a mut reverse::State,
}

fn register(hooks: &mut Hooks<Pi>) {
    hooks.response(response);
}

pub(super) fn response(
    domain: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Route(route) = domain.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    let record = record.ok_or_else(uncertain)?;
    if route
        .state
        .replies
        .insert(step.key, record.clone())
        .is_some()
    {
        return Err(uncertain());
    }
    let mut effects = vec![Effect::Prove(step)];
    effects.extend(route.mcp.closing(step.key, record));
    if let Some((key, expected)) = &route.state.verifying {
        if *key == step.key
            && view.restoration(step.key).is_some()
            && current_state(record, &domain.wire.session).is_some_and(|data| {
                (native_idle(data)
                    || route.compact.owns_selection(step.key)
                        && data["isStreaming"] == false
                        && data["isCompacting"] == true)
                    && same_selection(data, expected)
            })
        {
            effects.push(Effect::Restored(step.key));
        }
    }
    Ok(effects)
}

pub(super) fn route_domain(domain: super::Domain<'_>) -> Result<Domain<'_>> {
    match domain.feature {
        DomainState::Route(route) => Ok(route),
        _ => Err(uncertain()),
    }
}

pub(super) async fn call<Q>(lease: &mut OpLease<Pi, Q>, command: RpcCommand) -> Result<RpcRecord> {
    call_until(lease, command, Duration::from_secs(12)).await
}

pub(super) async fn call_until<Q>(
    lease: &mut OpLease<Pi, Q>,
    command: RpcCommand,
    deadline: Duration,
) -> Result<RpcRecord> {
    let frame = lease.transition(|d| d.wire.frame(command, deadline))??;
    lease.exchange(frame).await?;
    let key = lease.key();
    lease.transition(|d| {
        route_domain(d)?
            .state
            .replies
            .remove(&key)
            .ok_or_else(uncertain)
    })?
}

pub(super) async fn state<Q>(lease: &mut OpLease<Pi, Q>) -> Result<Value> {
    let (session, nested) = lease.transition(|d| {
        let session = d.wire.session.clone();
        route_domain(d).map(|route| (session, route.compact.owns_selection(lease.key())))
    })??;
    let reply = call(lease, RpcCommand::GetState { id: None }).await?;
    current_state(&reply, &session)
        .filter(|data| {
            native_idle(data)
                || nested && data["isStreaming"] == false && data["isCompacting"] == true
        })
        .cloned()
        .ok_or_else(uncertain)
}

pub(super) fn native_idle(data: &Value) -> bool {
    data["isStreaming"] == false
        && data.get("isCompacting").is_none_or(|value| value == false)
        && data
            .get("pendingMessageCount")
            .is_none_or(|value| value.as_u64() == Some(0))
}

pub(super) fn selection(data: &Value) -> Option<ModelSelection> {
    Some(ModelSelection {
        provider: data["model"]["provider"]
            .as_str()
            .filter(|s| !s.is_empty())?
            .to_owned(),
        model: data["model"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())?
            .to_owned(),
        reasoning_effort: Some(data["thinkingLevel"].as_str()?.to_owned()),
    })
}

pub(super) fn same_selection(data: &Value, want: &ModelSelection) -> bool {
    selection(data).is_some_and(|actual| {
        actual.provider == want.provider
            && actual.model == want.model
            && want
                .reasoning_effort
                .as_ref()
                .is_none_or(|effort| Some(effort) == actual.reasoning_effort.as_ref())
    })
}

fn publish_state<Q>(lease: &OpLease<Pi, Q>, data: &Value) -> Result<()> {
    let catalog = lease
        .transition(|d| Ok::<_, RuntimeError>(route_domain(d)?.projector.dispatch_state(data)))??;
    for event in catalog {
        if !matches!(event, AgentEvent::Session(SessionEvent::Status(_))) {
            lease.project(agent(event))?;
        }
    }
    Ok(())
}

pub(super) fn terminal<Q>(lease: OpLease<Pi, Q>, result: Result<Fact>) -> Finish {
    match result {
        Ok(fact) => lease.finish(fact),
        Err(error) if error.kind == RuntimeErrorKind::Uncertain => {
            lease.finish(Fact::Refused(Refusal::Uncertain(error)))
        }
        Err(error) => lease.fail(error),
    }
}

fn ping(_: Context<Pi>, mut lease: OpLease<Pi, Ping>, _: Ping) -> Workflow {
    Box::pin(async move {
        let result = state(&mut lease)
            .await
            .map(|_| agent(AgentEvent::Interaction(InteractionEvent::Heartbeat)));
        terminal(lease, result)
    })
}

fn models(_: Context<Pi>, mut lease: OpLease<Pi, ModelGet>, _: ModelGet) -> Workflow {
    Box::pin(async move {
        let result = async {
            let data = state(&mut lease).await?;
            let reply = call(&mut lease, RpcCommand::GetAvailableModels { id: None }).await?;
            if reply.bool("success") != Some(true)
                || reply
                    .field("data")
                    .and_then(|d| d["models"].as_array())
                    .is_none()
            {
                return Err(rejected("Pi model catalog request failed"));
            }
            // Apply the confirmed selection and produce exactly one catalog with the new list.
            let event = lease.transition(|d| {
                let domain = route_domain(d)?;
                domain.projector.dispatch_state(&data);
                let normalized = domain.projector.record(reply);
                if !normalized.commands.is_empty() || normalized.events.len() != 1 {
                    return Err(uncertain());
                }
                Ok(agent(normalized.events.into_iter().next().unwrap()))
            })??;
            Ok(event)
        }
        .await;
        terminal(lease, result)
    })
}

fn capture(
    _: Context<Pi>,
    mut lease: OpLease<Pi, Capture>,
    Capture(record_id): Capture,
) -> Workflow {
    Box::pin(async move {
        let result = async {
            let data = state(&mut lease).await?;
            let actual =
                selection(&data).ok_or_else(|| rejected("Pi did not report a Record route"))?;
            let session_id = lease.transition(|d| {
                route_domain(d)?
                    .projector
                    .tip_availability()
                    .attached_session
                    .ok_or_else(stale)
            })??;
            Ok(agent(AgentEvent::Interaction(
                InteractionEvent::PromptStateCaptured {
                    record_id,
                    session_id,
                    result: Ok(actual),
                },
            )))
        }
        .await;
        terminal(lease, result)
    })
}

fn set_model(
    _: Context<Pi>,
    mut lease: OpLease<Pi, ModelSet>,
    ModelSet(want): ModelSet,
) -> Workflow {
    Box::pin(async move {
        let result = select(&mut lease, want).await;
        terminal(lease, result)
    })
}

async fn select(lease: &mut OpLease<Pi, ModelSet>, want: ModelSelection) -> Result<Fact> {
    if want.provider.is_empty()
        || want.model.is_empty()
        || want.reasoning_effort.as_deref().is_some_and(|effort| {
            !matches!(
                effort,
                "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        })
    {
        return Err(stale());
    }
    let baseline_data = state(lease).await?;
    let baseline = selection(&baseline_data).ok_or_else(uncertain)?;
    if same_selection(&baseline_data, &want) {
        confirm_nested(lease, &baseline)?;
        return Ok(Fact::RouteConfirmed(baseline));
    }
    let now = std::time::Instant::now();
    lease.restore_before_write(Restoration {
        baseline: baseline.clone(),
        deadline: route_confirmation_budget(BackendId::Pi, now)
            .deadline()
            .into(),
    })?;
    let changed = apply(lease, &baseline, &want).await?;
    if changed {
        let data = verify(lease, &want).await?;
        if same_selection(&data, &want) {
            let confirmed = selection(&data).ok_or_else(uncertain)?;
            confirm_nested(lease, &confirmed)?;
            publish_state(lease, &data)?;
            return Ok(Fact::RouteConfirmed(confirmed));
        }
    }
    // Never let a successful first setter plus a failed second setter release a prompt.
    let current = state(lease).await?;
    if !same_selection(&current, &baseline) {
        let actual = selection(&current).ok_or_else(uncertain)?;
        if !apply(lease, &actual, &baseline).await? {
            return Err(uncertain());
        }
    }
    let data = verify(lease, &baseline).await?;
    if !same_selection(&data, &baseline) {
        return Err(uncertain());
    }
    publish_state(lease, &data)?;
    Err(rejected(
        "Pi did not apply the requested route; prior route restored",
    ))
}

fn confirm_nested(lease: &OpLease<Pi, ModelSet>, confirmed: &ModelSelection) -> Result<()> {
    lease.transition(|d| {
        route_domain(d)?
            .compact
            .confirm_selection(lease.key(), confirmed);
        Ok(())
    })?
}

async fn apply(
    lease: &mut OpLease<Pi, ModelSet>,
    from: &ModelSelection,
    to: &ModelSelection,
) -> Result<bool> {
    let switching = from.provider != to.provider || from.model != to.model;
    if switching
        && call(
            lease,
            RpcCommand::SetModel {
                id: None,
                provider: to.provider.clone(),
                model_id: to.model.clone(),
            },
        )
        .await?
        .bool("success")
            != Some(true)
    {
        return Ok(false);
    }
    if let Some(level) = to
        .reasoning_effort
        .as_ref()
        .filter(|_| switching || from.reasoning_effort != to.reasoning_effort)
    {
        if call(
            lease,
            RpcCommand::SetThinkingLevel {
                id: None,
                level: level.clone(),
            },
        )
        .await?
        .bool("success")
            != Some(true)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn verify(lease: &mut OpLease<Pi, ModelSet>, expected: &ModelSelection) -> Result<Value> {
    let key = lease.key();
    lease.transition(|d| {
        route_domain(d)?.state.verifying = Some((key, expected.clone()));
        Ok::<_, RuntimeError>(())
    })??;
    let result = state(lease).await;
    lease.transition(|d| {
        route_domain(d)?.state.verifying = None;
        Ok::<_, RuntimeError>(())
    })??;
    result
}

fn clear(_: Context<Pi>, mut lease: OpLease<Pi, ClearAsap>, _: ClearAsap) -> Workflow {
    Box::pin(async move {
        let result = async {
            if call(&mut lease, RpcCommand::ClearQueue { id: None })
                .await?
                .bool("success")
                != Some(true)
            {
                return Err(rejected("Pi refused whole-queue clear"));
            }
            let _ = state(&mut lease).await?;
            let session_id = lease.transition(|d| {
                route_domain(d)?
                    .projector
                    .tip_availability()
                    .attached_session
                    .ok_or_else(stale)
            })??;
            Ok(agent(AgentEvent::Interaction(
                InteractionEvent::AsapQueue {
                    session_id,
                    prompts: Vec::new(),
                    operation: Some(AsapQueueOperation::Clear),
                    error: None,
                },
            )))
        }
        .await;
        terminal(lease, result)
    })
}

fn attach(_: Context<Pi>, mut lease: OpLease<Pi, Attach>, Attach(reference): Attach) -> Workflow {
    Box::pin(async move {
        let result = async {
            let (root, cwd) = lease.transition(|d| {
                route_domain(d)?
                    .state
                    .attachment_root
                    .clone()
                    .ok_or_else(stale)
            })??;
            let verified = tokio::task::spawn_blocking(move || {
                crate::session_index::verify_local_session(&root, &cwd, &reference)
            })
            .await
            .map_err(|_| stale())?
            .ok_or_else(|| rejected("Pi session is not a saved session in this workspace"))?;
            let reference = verified.path.to_str().ok_or_else(stale)?.to_owned();
            let switched = call(
                &mut lease,
                RpcCommand::SwitchSession {
                    id: None,
                    session_path: reference.clone(),
                },
            )
            .await?;
            match (
                switched.bool("success"),
                switched
                    .field("data")
                    .and_then(|d| d["cancelled"].as_bool()),
            ) {
                (Some(true), Some(false)) => {}
                (Some(true), Some(true)) => return Err(rejected("Pi session switch cancelled")),
                _ => return Err(uncertain()),
            }
            let attached = call(&mut lease, RpcCommand::GetState { id: None }).await?;
            let data = current_state(&attached, &verified.id)
                .filter(|data| native_idle(data))
                .ok_or_else(uncertain)?
                .clone();
            let file =
                std::path::PathBuf::from(data["sessionFile"].as_str().ok_or_else(uncertain)?);
            let id = verified.id.clone();
            let verified_dispatch = tokio::task::spawn_blocking(move || {
                file.canonicalize()
                    .ok()
                    .zip(verified.path.canonicalize().ok())
                    .is_some_and(|(file, expected)| {
                        file == expected
                            && crate::session_index::read_saved_session(&file).is_ok_and(|saved| {
                                saved.id == verified.id
                                    && saved
                                        .cwd
                                        .canonicalize()
                                        .ok()
                                        .zip(verified.cwd.canonicalize().ok())
                                        .is_some_and(|(actual, cwd)| actual == cwd)
                            })
                    })
            })
            .await
            .map_err(|_| uncertain())?;
            if !verified_dispatch {
                return Err(uncertain());
            }
            lease.transition(|d| d.wire.session = id)?;
            let snapshot = call(&mut lease, RpcCommand::GetMessages { id: None }).await?;
            if snapshot.bool("success") != Some(true)
                || snapshot
                    .field("data")
                    .and_then(|d| d["messages"].as_array())
                    .is_none()
            {
                return Err(uncertain());
            }
            let events = lease.transition(|d| {
                let domain = route_domain(d)?;
                let mut events = domain.projector.dispatch_attachment(&data);
                let snapshot = domain.projector.record(snapshot);
                if !snapshot.commands.is_empty() {
                    return Err(uncertain());
                }
                events.extend(snapshot.events);
                Ok(events)
            })??;
            for event in events {
                lease.project(agent(event))?;
            }
            Ok(idle())
        }
        .await;
        terminal(lease, result)
    })
}
