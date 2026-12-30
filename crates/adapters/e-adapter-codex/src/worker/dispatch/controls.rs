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
    pub drifted: bool,
}

impl Route {
    pub(super) fn blocks(&self, slot: Slot) -> bool {
        self.drifted && matches!(slot, Slot::Prompt | Slot::Steer | Slot::Compact)
    }
}

pub(super) struct Selection {
    pub key: Attempt,
    desired: ModelSelection,
    observed: Option<ModelSelection>,
    ack: bool,
}

#[derive(Default)]
pub(super) struct Readback(Option<(sdk::Step, ValueOrError)>);

impl sdk::LocalSnapshot<ModelGet> for Codex {
    fn snapshot(state: &State) -> Fact {
        catalog_fact(&state.route)
    }
}

fn catalog_fact(route: &Route) -> Fact {
    agent(AgentEvent::Catalog(CatalogEvent::Models {
        providers: route.models.clone(),
        current: if route.drifted {
            None
        } else {
            route.current.clone()
        },
    }))
}

impl sdk::LocalSnapshot<Ping> for Codex {
    fn snapshot(_: &State) -> Fact {
        interaction(InteractionEvent::Heartbeat)
    }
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

pub(super) fn settings_update(settings: &Value) -> Option<ModelSelection> {
    let id = |field: &str| {
        settings[field]
            .as_str()
            .filter(|s| protocol::valid_id(s))
            .map(str::to_owned)
    };
    Some(ModelSelection {
        provider: id("modelProvider")?,
        model: id("model")?,
        reasoning_effort: if settings["effort"].is_null() {
            None
        } else {
            Some(id("effort")?)
        },
    })
}

fn settings(domain: Domain<'_>, view: &View<'_>, msg: Option<&Message>) -> Result<sdk::Effects> {
    let (Domain::Route(_, route), Some(Message::Settings(observed))) = (domain, msg) else {
        unreachable!()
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
                .is_some_and(|before| before != observed)
        {
            return Ok(vec![unconfirmed_route(route)]);
        }
        target.observed = Some(observed.clone());
        return Ok(confirm_route(route));
    }
    if let Some(current) = &route.current {
        route.drifted = current != observed;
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
        Ok(_) => {
            pending.ack = true;
            effects.extend(confirm_route(route));
        }
        Err(code @ -32602..=-32600) if pending.observed.is_none() => {
            route.target = None;
            effects.push(terminal_error(
                step.key,
                rejection("thread/settings/update", *code),
            ));
        }
        Err(_) => effects.push(unconfirmed_route(route)),
    }
    Ok(effects)
}

fn unconfirmed_route(route: &mut Route) -> Effect {
    let target = route.target.take().expect("owned settings write");
    route.current = None;
    Effect::Terminal(
        target.key,
        Fact::Refused(Refusal::Uncertain(uncertain(
            "Codex settings do not confirm the requested live route",
        ))),
    )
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
    route.drifted = false;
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
                .filter(|thread| {
                    e_agent_adapter::path::equivalent(&thread.cwd, &cwd)
                        && protocol::valid_id(&thread.id)
                })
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

    pub(super) fn notice(&mut self, notice: &Notice) -> Result<()> {
        match notice {
            Notice::Turn(turn) if turn.status == TurnStatus::InProgress => {
                self.turn.get_or_insert_with(|| turn.id.clone());
            }
            Notice::Turn(turn) if self.turn.as_ref() == Some(&turn.id) => {
                for item in &turn.items {
                    self.item(item)?;
                }
                self.complete = Some(turn.status);
            }
            Notice::Item {
                native,
                item,
                completed: true,
            } if self.turn.as_ref() == Some(native) => self.item(item)?,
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
    if !matches!(msg, Message::Notice(Notice::Turn(turn)) if turn.status != TurnStatus::InProgress)
    {
        return Ok(vec![]);
    }
    Ok(state
        .runs
        .compact
        .as_ref()
        .filter(|c| view.committed(c.key))
        .map_or_else(Vec::new, |c| c.finish(&state.session.thread)))
}
