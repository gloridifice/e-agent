use super::*;
use crate::wire::Exchange;
use e_agent_adapter::dispatch::{
    Compact, ListSessions, McpGet, McpReload, ModelGet, ModelSet, Ping,
};
use e_agent_kernel::turn::Settlement;
use e_runtime::{
    mcp::{McpEvent, McpRequest},
    HistoryExportRequest,
};

pub(super) struct Route {
    pub target: Option<Selection>,
    pub current: Option<ModelSelection>,
    pub models: Vec<ModelProvider>,
}

pub(super) struct Selection {
    pub key: Attempt,
    desired: ModelSelection,
    observed: Option<ModelSelection>,
    ack: bool,
}

#[derive(Default)]
pub(super) struct Readback(Option<(sdk::Step, ValueOrError)>);

pub(super) fn model_get(_: Context, lease: Lease<ModelGet>, _: ModelGet) -> sdk::Workflow {
    Box::pin(async move {
        let result = lease.transition(|domain| {
            let Domain::Route(_, route) = domain else {
                unreachable!()
            };
            catalog_fact(route)
        });
        match result {
            Ok(fact) => lease.finish(fact),
            Err(error) => lease.fail(error),
        }
    })
}

fn catalog_fact(route: &Route) -> Fact {
    agent(AgentEvent::Catalog(CatalogEvent::Models {
        providers: route.models.clone(),
        current: route.current.clone(),
    }))
}

pub(super) fn ping(_: Context, lease: Lease<Ping>, _: Ping) -> sdk::Workflow {
    Box::pin(async move { lease.finish(interaction(InteractionEvent::Heartbeat)) })
}

pub(super) fn model_set(
    _: Context,
    lease: Lease<ModelSet>,
    ModelSet(target): ModelSet,
) -> sdk::Workflow {
    Box::pin(async move {
        let key = lease.key();
        let result = lease
            .transition(|domain| {
                let Domain::Route(session, route) = domain else {
                    unreachable!()
                };
                if route
                    .current
                    .as_ref()
                    .is_none_or(|current| current.provider != target.provider)
                    || !route.models.iter().any(|provider| {
                        provider.id == target.provider
                            && provider.models.iter().any(|model| {
                                model.id == target.model
                                    && target.reasoning_effort.as_ref().is_none_or(|effort| {
                                        model.reasoning.as_ref().is_some_and(|levels| {
                                            levels.efforts.iter().any(|choice| &choice.id == effort)
                                        })
                                    })
                            })
                    })
                {
                    return Err(blocked(
                        "Codex cannot confirm that provider, model or reasoning effort",
                    ));
                }
                let mut params = json!({"threadId":&*session.thread,"model":target.model});
                if let Some(effort) = &target.reasoning_effort {
                    params["effort"] = json!(effort);
                }
                let frame = native_frame(
                    session.thread.clone(),
                    key,
                    1,
                    "thread/settings/update",
                    params,
                )?;
                route.target = Some(Selection {
                    key,
                    desired: target,
                    observed: None,
                    ack: false,
                });
                Ok(frame)
            })
            .and_then(|r| r);
        match result {
            Ok(frame) => lease.stage_and_transfer(frame).await,
            Err(error) => lease.fail(error),
        }
    })
}

pub(super) fn register_route(h: &mut Hooks) {
    transfer_hooks(h);
    h.handle(Selector::Settings, settings);
    h.response(route_response);
}

fn settings(domain: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> Result<sdk::Effects> {
    let (Domain::Route(session, route), Some(Message::Notice(_, params))) = (domain, msg) else {
        unreachable!()
    };
    if params["threadId"] != &*session.thread {
        return Ok(vec![]);
    }
    let settings = &params["threadSettings"];
    let Some(provider) = settings["modelProvider"]
        .as_str()
        .filter(|v| protocol::valid_id(v))
    else {
        return Err(fault("Invalid Codex settings provider"));
    };
    let Some(model) = settings["model"].as_str().filter(|v| protocol::valid_id(v)) else {
        return Err(fault("Invalid Codex settings model"));
    };
    let effort = match &settings["effort"] {
        Value::String(effort) if protocol::valid_id(effort) => Some(effort.clone()),
        Value::Null => None,
        _ => return Err(fault("Invalid Codex settings effort")),
    };
    let observed = ModelSelection {
        provider: provider.into(),
        model: model.into(),
        reasoning_effort: effort,
    };
    if let Some(target) = route
        .target
        .as_mut()
        .filter(|pending| view.committed(pending.key))
    {
        if observed.provider != target.desired.provider
            || observed.model != target.desired.model
            || target
                .desired
                .reasoning_effort
                .as_ref()
                .is_some_and(|effort| observed.reasoning_effort.as_ref() != Some(effort))
            || target
                .observed
                .as_ref()
                .is_some_and(|before| before != &observed)
        {
            return Err(uncertain(
                "Codex settings do not confirm the requested live route",
            ));
        }
        target.observed = Some(observed);
        return Ok(confirm_route(route));
    }
    if route.current.as_ref() != Some(&observed) {
        return Err(uncertain(
            "Codex changed the confirmed route outside an owned settings write",
        ));
    }
    Ok(vec![])
}

fn route_response(
    domain: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> Result<sdk::Effects> {
    let Domain::Route(_, route) = domain else {
        unreachable!()
    };
    let step = step(view)?;
    let pending = route
        .target
        .as_mut()
        .filter(|pending| pending.key == step.key)
        .ok_or_else(|| fault("Unowned Codex settings reply"))?;
    let mut effects = vec![Effect::Prove(step)];
    match reply(msg)? {
        Ok(_) => pending.ack = true,
        Err(code @ -32602..=-32600) if pending.observed.is_none() => {
            route.target = None;
            effects.push(terminal_error(
                step.key,
                rejection("thread/settings/update", *code),
            ));
            return Ok(effects);
        }
        Err(_) => {
            return Err(uncertain(
                "Codex settings may have changed without verified readback",
            ))
        }
    }
    effects.extend(confirm_route(route));
    Ok(effects)
}

fn confirm_route(route: &mut Route) -> sdk::Effects {
    let Some(target) = route
        .target
        .as_ref()
        .filter(|target| target.ack && target.observed.is_some())
    else {
        return vec![];
    };
    let key = target.key;
    let observed = route
        .target
        .take()
        .and_then(|p| p.observed)
        .expect("owned observed route");
    route.current = Some(observed.clone());
    vec![
        Effect::Project(key, catalog_fact(route)),
        Effect::Terminal(key, Fact::RouteConfirmed(observed)),
    ]
}

pub(super) fn register_read(h: &mut Hooks) {
    h.response(retain_reply);
}

fn retain_reply(
    domain: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> Result<sdk::Effects> {
    let Domain::Read(read) = domain else {
        unreachable!()
    };
    let step = step(view)?;
    read.0 = Some((step, reply(msg)?.clone()));
    Ok(vec![Effect::Prove(step)])
}

struct Client<'a, Q> {
    lease: &'a mut Lease<Q>,
    thread: Arc<str>,
    sequence: u32,
}

impl<'a, Q> Client<'a, Q> {
    fn new(lease: &'a mut Lease<Q>, thread: Arc<str>) -> Self {
        Self {
            lease,
            thread,
            sequence: 0,
        }
    }
}

impl<Q> Exchange for Client<'_, Q> {
    async fn exchange(&mut self, method: &'static str, params: Value) -> Result<Value> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| fault("Codex exchange identity exhausted"))?;
        let key = self.lease.key();
        self.lease
            .exchange(native_frame(
                self.thread.clone(),
                key,
                self.sequence,
                method,
                params,
            )?)
            .await?;
        let response = self.lease.transition(|domain| {
            let Domain::Read(read) = domain else {
                unreachable!()
            };
            read.0.take()
        })?;
        let (_, result) = response
            .filter(|(step, _)| step.key == key && step.number == u64::from(self.sequence))
            .ok_or_else(|| fault("Codex lost owned RPC readback"))?;
        result.map_err(|code| rejection(method, code))
    }
}

pub(super) fn mcp_get(ctx: Context, lease: Lease<McpGet>, McpGet(id): McpGet) -> sdk::Workflow {
    Box::pin(mcp(ctx, lease, McpRequest::Get { id }))
}

pub(super) fn mcp_reload(
    ctx: Context,
    lease: Lease<McpReload>,
    McpReload(id): McpReload,
) -> sdk::Workflow {
    Box::pin(mcp(ctx, lease, McpRequest::Reload { id }))
}

async fn mcp<Q>(ctx: Context, mut lease: Lease<Q>, request: McpRequest) -> sdk::Finish {
    if !protocol::valid_id(request.id()) {
        return lease.fail(blocked("Invalid Codex MCP request identity"));
    }
    let result = async {
        let thread = ctx.read(|s| s.session.thread.clone())?;
        let mut client = Client::new(&mut lease, thread.clone());
        let mut events = crate::mcp::request(&mut client, &thread, request).await?;
        let Some(last @ McpEvent::Finished { .. }) = events.pop() else {
            return Err(fault("Codex MCP workflow returned no completion"));
        };
        for event in events {
            lease.project(agent(AgentEvent::Mcp(event)))?;
        }
        Ok(agent(AgentEvent::Mcp(last)))
    }
    .await;
    finish(lease, result)
}

pub(super) fn list(ctx: Context, mut lease: Lease<ListSessions>, _: ListSessions) -> sdk::Workflow {
    Box::pin(async move {
        let result = async {
            let (thread, cwd) = ctx.read(|s| (s.session.thread.clone(), s.session.cwd.clone()))?;
            let mut client = Client::new(&mut lease, thread);
            let page: Page<Thread> = decode_value(
                client
                    .exchange(
                        "thread/list",
                        json!({"limit":100,"archived":false,"cwd":cwd}),
                    )
                    .await?,
            )?;
            if page.data.len() > 100 || page.next_cursor.is_some() {
                return Err(blocked(
                    "Codex session list exceeds its bounded discovery surface",
                ));
            }
            let sessions = page
                .data
                .into_iter()
                .filter(|thread| thread.cwd == cwd && protocol::valid_id(&thread.id))
                .map(|thread| SessionSummary {
                    id: thread.id,
                    title: protocol::label(
                        thread.name.as_deref().unwrap_or(&thread.preview),
                        "Codex thread",
                    ),
                    live: matches!(thread.status, ThreadStatus::Active),
                    created_at: thread.created_at,
                    modified_at: None,
                })
                .collect();
            Ok(agent(AgentEvent::Session(SessionEvent::List {
                sessions,
                titles_pending: false,
            })))
        }
        .await;
        finish(lease, result)
    })
}

pub(super) fn export(
    ctx: Context,
    mut lease: Lease<HistoryExportRequest>,
    request: HistoryExportRequest,
) -> sdk::Workflow {
    Box::pin(async move {
        let result = async {
            let (thread, cwd) = ctx.read(|s| (s.session.thread.clone(), s.session.cwd.clone()))?;
            let mut client = Client::new(&mut lease, thread.clone());
            export_scope(&mut client, &thread, &cwd).await?;
            let history = history::export(&mut client, &thread, request).await?;
            export_scope(&mut client, &thread, &cwd).await?;
            Ok(evidence(RuntimeEventKind::HistoryExport(history)))
        }
        .await;
        finish(lease, result)
    })
}

async fn export_scope(client: &mut impl Exchange, id: &str, cwd: &str) -> Result<()> {
    let thread = read_thread(client, id).await?;
    if !matches!(thread.status, ThreadStatus::Idle | ThreadStatus::NotLoaded)
        || !same_workspace(cwd.as_ref(), thread.cwd.as_ref()).await
    {
        return Err(blocked(
            "Codex history source is no longer idle in the attached workspace",
        ));
    }
    Ok(())
}

fn finish<Q>(lease: Lease<Q>, result: Result<Fact>) -> sdk::Finish {
    match result {
        Ok(fact) => lease.finish(fact),
        Err(error) => lease.fail(error),
    }
}

pub(super) struct Compaction {
    pub key: Attempt,
    turn: Option<String>,
    item: Option<String>,
    complete: Option<TurnStatus>,
    ack: bool,
}

pub(super) fn compact(
    ctx: Context,
    lease: Lease<Compact>,
    Compact(instructions): Compact,
) -> sdk::Workflow {
    Box::pin(async move {
        if !instructions.trim().is_empty() {
            return lease.fail(blocked("Codex only supports bare compaction"));
        }
        let key = lease.key();
        let result = (|| {
            let thread = ctx.read(|state| state.session.thread.clone())?;
            let frame = native_frame(
                thread.clone(),
                key,
                1,
                "thread/compact/start",
                json!({"threadId": &*thread}),
            )?;
            lease.transition(|domain| {
                let Domain::Compact(_, runs) = domain else {
                    unreachable!()
                };
                runs.compact = Some(Compaction {
                    key,
                    turn: None,
                    item: None,
                    complete: None,
                    ack: false,
                });
            })?;
            Ok(frame)
        })();
        match result {
            Ok(frame) => lease.stage_and_transfer(frame).await,
            Err(error) => lease.fail(error),
        }
    })
}

pub(super) fn register_compact(h: &mut Hooks) {
    transfer_hooks(h);
    h.response(compact_response);
    h.observe(compact_observer);
}

impl Compaction {
    pub(super) fn completed_turn(&self) -> Option<&str> {
        self.complete.and(self.turn.as_deref())
    }

    pub(super) fn notice(&mut self, method: &str, params: &Value) -> Result<()> {
        match method {
            "turn/started" | "turn/completed" => {
                let turn: ScopedTurn = decode_value(params.clone())?;
                if !protocol::valid_id(&turn.turn.id) {
                    return Err(fault("Invalid Codex compaction turn identity"));
                }
                if method == "turn/started"
                    && self.turn.is_none()
                    && turn.turn.status == TurnStatus::InProgress
                {
                    self.turn = Some(turn.turn.id);
                } else if method == "turn/completed"
                    && self.turn.as_ref() == Some(&turn.turn.id)
                    && turn.turn.status != TurnStatus::InProgress
                {
                    for item in &turn.turn.items {
                        self.item(item)?;
                    }
                    self.complete = Some(turn.turn.status);
                }
            }
            "item/completed"
                if self
                    .turn
                    .as_deref()
                    .is_some_and(|turn| params["turnId"] == turn) =>
            {
                self.item(&params["item"])?
            }
            _ => {}
        }
        Ok(())
    }

    fn item(&mut self, item: &Value) -> Result<()> {
        if let Some(id) = compaction_item(item) {
            if self.item.as_deref().is_some_and(|seen| seen != id) {
                return Err(uncertain("Codex reported conflicting compaction items"));
            }
            self.item = Some(id.into());
        }
        Ok(())
    }

    fn finish(&self, thread: &str) -> sdk::Effects {
        let key = self.key;
        let Some(status) = self.complete.filter(|_| self.ack) else {
            return vec![];
        };
        let mut effects = vec![Effect::Candidate(key, Settlement::Run, vec![])];
        let error = match (status, &self.turn, &self.item) {
            (TurnStatus::Completed, Some(turn), Some(item)) => {
                effects.push(Effect::Project(key, compact_evidence(thread, turn, item)));
                None
            }
            (TurnStatus::Completed, _, _) => {
                Some("Codex did not report a completed compaction item".into())
            }
            _ => Some("Codex compaction failed or was cancelled".into()),
        };
        effects.push(Effect::Project(
            key,
            timeline(TimelineFact::CompactionFinished {
                id: compact_label(key),
                model_name: None,
                error,
            }),
        ));
        effects.push(Effect::Terminal(
            key,
            evidence(RuntimeEventKind::NativeControlFinished),
        ));
        effects
    }
}

fn compact_label(key: Attempt) -> String {
    format!("codex-compact:{}", key.operation.0)
}

pub(super) fn compact_evidence(thread: &str, turn: &str, item: &str) -> Fact {
    let identity = Sha256::digest(format!("codex\0{thread}\0{turn}\0{item}"));
    evidence(RuntimeEventKind::NativeCompaction(NativeCompaction {
        identity: Some(identity.into()),
        reusable: None,
    }))
}

fn compact_response(
    domain: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> Result<sdk::Effects> {
    let Domain::Compact(session, runs) = domain else {
        unreachable!()
    };
    let step = step(view)?;
    let compact = runs
        .compact
        .as_mut()
        .filter(|p| p.key == step.key)
        .ok_or_else(|| fault("Unowned Codex compaction response"))?;
    let key = compact.key;
    let mut effects = vec![Effect::Prove(step)];
    match reply(msg)? {
        Ok(_) => {
            compact.ack = true;
            effects.extend([
                Effect::Project(key, Fact::ControlAccepted),
                Effect::Project(
                    key,
                    timeline(TimelineFact::CompactionStarted {
                        id: compact_label(key),
                        model_name: None,
                    }),
                ),
            ]);
            effects.extend(compact.finish(&session.thread));
        }
        Err(code @ -32602..=-32600) if compact.turn.is_none() => {
            runs.compact = None;
            return Ok(vec![Effect::RejectedBeforeAdmission(
                step,
                rejection("thread/compact/start", *code),
            )]);
        }
        Err(_) => return Err(uncertain("Codex did not qualify compaction completion")),
    }
    Ok(effects)
}

fn compact_observer(state: &State, view: &View<'_>, msg: &Message) -> Result<sdk::Effects> {
    let Message::Notice(method, _) = msg else {
        return Ok(vec![]);
    };
    if method != "turn/completed" {
        return Ok(vec![]);
    }
    Ok(state
        .runs
        .compact
        .as_ref()
        .filter(|c| view.committed(c.key))
        .map_or_else(Vec::new, |c| c.finish(&state.session.thread)))
}
