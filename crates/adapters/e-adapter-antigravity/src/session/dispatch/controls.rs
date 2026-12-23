use e_runtime::agent::SessionSummary;

use super::*;

impl sdk::LocalCommandSnapshot for Antigravity {
    fn qualifies(command: &sdk::Command) -> bool {
        command.images.is_empty()
            && command.line.strip_prefix("/mode").is_some_and(|suffix| {
                suffix.is_empty() || suffix.starts_with(' ') && suffix.trim().is_empty()
            })
    }

    fn read_command(s: &State, operation: OperationId, _: sdk::Command) -> Fact {
        match s.session.read_mode(operation) {
            Ok(result) => agent(AgentEvent::Interaction(result)),
            Err(e) => Fact::Refused(Refusal::Failed(e)),
        }
    }
}

pub(super) struct Setter {
    pub owner: Attempt,
    pub target: String,
    field: Field,
    method: &'static str,
    noticed: Option<String>,
}

pub(super) struct Listing {
    pub owner: Attempt,
    page: Option<Vec<SessionSummary>>,
    next: Option<String>,
    rejected: Option<RuntimeError>,
}

pub(super) fn model_get(
    ctx: Context,
    lease: Lease<sdk::ModelGet>,
    _: sdk::ModelGet,
) -> sdk::Workflow {
    Box::pin(async move {
        match ctx.read(|s| s.session.catalog.models()) {
            Ok(models) => lease.finish(agent(AgentEvent::Catalog(models))),
            Err(e) => lease.fail(e),
        }
    })
}

pub(super) fn ping(ctx: Context, lease: Lease<sdk::Ping>, _: sdk::Ping) -> sdk::Workflow {
    Box::pin(async move {
        match ctx.read(|s| s.session.status()) {
            Ok(status) => lease.finish(agent(AgentEvent::Session(SessionEvent::Status(status)))),
            Err(e) => lease.fail(e),
        }
    })
}

pub(super) fn model_set(
    ctx: Context,
    mut lease: Lease<sdk::ModelSet>,
    sdk::ModelSet(target): sdk::ModelSet,
) -> sdk::Workflow {
    Box::pin(async move {
        let result = select(&ctx, &mut lease, target).await;
        match result {
            Ok(route) => lease.finish(Fact::RouteConfirmed(route)),
            Err(e) if e.kind == RuntimeErrorKind::Uncertain => {
                lease.finish(Fact::Refused(Refusal::Uncertain(e)))
            }
            Err(e) => lease.fail(e),
        }
    })
}

async fn select(
    ctx: &Context,
    lease: &mut Lease<sdk::ModelSet>,
    target: ModelSelection,
) -> sdk::Result<ModelSelection> {
    if target.provider != PROVIDER {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "The route does not belong to Antigravity",
        ));
    }
    if target.reasoning_effort.is_some() && !ctx.read(|s| s.session.catalog.effort.is_some())? {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Antigravity did not advertise independent effort for this route",
        ));
    }
    let first = route_frame(lease, Field::Model, &target.model)?;
    let changed = first.is_some();
    if let Some(frame) = first {
        lease.exchange(frame).await?;
    }
    if let Some(effort) = &target.reasoning_effort {
        let next = route_frame(lease, Field::Effort, effort).map_err(|e| if changed { error(RuntimeErrorKind::Uncertain, "Antigravity changed model without confirming the requested reasoning effort; no input was sent") } else { e })?;
        if let Some(frame) = next {
            lease.exchange(frame).await?;
        }
    }
    ctx.read(|s| {
        s.session
            .catalog
            .route()
            .filter(|_| s.session.catalog.confirms(&target))
    })?
    .ok_or_else(uncertain)
}

fn route_frame(
    lease: &Lease<sdk::ModelSet>,
    field: Field,
    target: &str,
) -> sdk::Result<Option<Out>> {
    lease.transition(|d| {
        let Domain::Route(session, id, next, setter) = d else {
            return Err(uncertain());
        };
        make_setter(session, id, next, setter, lease.key(), field, target)
    })?
}

fn make_setter(
    session: &Session,
    id: &Arc<str>,
    next: &mut u64,
    setter: &mut Option<Setter>,
    owner: Attempt,
    field: Field,
    target: &str,
) -> sdk::Result<Option<Out>> {
    let selection = session.catalog.get(field).ok_or_else(|| {
        error(
            RuntimeErrorKind::Rejected,
            "Antigravity did not advertise that native setting",
        )
    })?;
    if selection.current == target {
        return Ok(None);
    }
    let (method, params) = selection.mutation(id, target, field)?;
    let (frame, _) = request(id, next, method, params, CONTROL_LIMIT)?;
    *setter = Some(Setter {
        owner,
        field,
        method,
        target: target.into(),
        noticed: None,
    });
    Ok(Some(frame))
}

pub(super) fn route_reply(
    d: Domain<'_>,
    view: &View<'_>,
    message: Option<&Message>,
) -> sdk::Result<Effects> {
    let (Domain::Route(session, _, _, setter), Cause::Response(step), Some(Message::Reply(reply))) =
        (d, view.cause, message)
    else {
        return Err(uncertain());
    };
    Ok(
        apply_reply(session, setter, step, reply).unwrap_or_else(|e| {
            vec![Effect::Terminal(
                step.key,
                Fact::Refused(Refusal::Uncertain(e)),
            )]
        }),
    )
}

pub(super) fn apply_reply(
    session: &mut Session,
    setter: &mut Option<Setter>,
    step: Step,
    reply: &Result<Value, RpcError>,
) -> sdk::Result<Effects> {
    let expected = setter
        .take()
        .filter(|r| r.owner == step.key)
        .ok_or_else(uncertain)?;
    let reply = reply.as_ref().map_err(|_| uncertain())?;
    session
        .catalog
        .apply_mutation(expected.field, expected.method, &expected.target, reply)?;
    if expected.noticed.is_some_and(|seen| {
        session
            .catalog
            .get(expected.field)
            .is_none_or(|c| c.current != seen)
    }) {
        return Err(uncertain());
    }
    if expected.field == Field::Mode {
        session.native_auto = expected.target == "auto";
    }
    Ok(vec![
        binding(AgentEvent::Catalog(session.catalog.models())),
        Effect::Prove(step),
    ])
}

pub(super) fn mode_for_prompt(session: &Session) -> Option<&'static str> {
    let level = session.permissions_source.as_ref()?.level();
    let mode = session.catalog.mode.as_ref();
    let auto = level == PermissionLevel::Automatic
        && mode.is_some_and(|m| {
            m.offers("auto")
                && m.offers("default")
                && matches!(m.current.as_str(), "auto" | "default")
        });
    let desired = if auto {
        "auto"
    } else if session.native_auto
        || mode.is_some_and(|m| matches!(m.current.as_str(), "auto" | "auto_edit" | "yolo"))
    {
        "default"
    } else {
        return None;
    };
    (mode.is_none_or(|m| m.current != desired)).then_some(desired)
}

pub(super) async fn prepare_mode(
    ctx: &Context,
    lease: &mut Lease<sdk::Prompt>,
) -> sdk::Result<bool> {
    let mut changed = false;
    for _ in 0..2 {
        let Some(target) = ctx.read(|s| mode_for_prompt(&s.session))? else {
            return Ok(changed);
        };
        let frame = lease.transition(|domain| {
            let Domain::Foreground(s) = domain else {
                return Err(uncertain());
            };
            make_setter(
                &s.session,
                &s.identity,
                &mut s.next_id,
                &mut s.setter,
                lease.key(),
                Field::Mode,
                target,
            )
        })??;
        if let Some(frame) = frame {
            lease.exchange(frame).await?;
            changed = true;
        }
    }
    if ctx.read(|s| mode_for_prompt(&s.session).is_some())? {
        return Err(uncertain());
    }
    Ok(changed)
}

pub(super) fn notice(
    session: &mut Session,
    setter: Option<&mut Setter>,
    update: &Value,
) -> sdk::Result<Effects> {
    let mut observed = session.catalog.clone();
    if update["sessionUpdate"] == "config_option_update" {
        observed.apply_config(update["configOptions"].as_array().ok_or_else(uncertain)?);
    } else {
        let current = update["currentModeId"]
            .as_str()
            .filter(|id| wire::valid_id(id))
            .ok_or_else(uncertain)?;
        if let Some(mode) = observed.mode.as_mut() {
            mode.current = current.into();
        }
    }
    let before = session.catalog.route();
    let after = observed.route();
    if before.is_some() && after.is_none() {
        return Err(uncertain());
    }
    if let Some(setter) = setter {
        if before != after && setter.field == Field::Mode {
            return Err(uncertain());
        }
        let previous = session.catalog.get(setter.field).map(|v| &v.current);
        let reported = observed.get(setter.field).map(|v| &v.current);
        if previous != reported {
            let Some(current) = reported.filter(|v| *v == &setter.target) else {
                return Err(uncertain());
            };
            setter.noticed = Some(current.clone());
        }
        // A settings notification during the setter is information only. The
        // correlated reply is the only source of the setter's applied catalog.
        return Ok(vec![]);
    }
    if before.is_some() && before != after {
        return Err(uncertain());
    }
    session.catalog = observed;
    Ok(vec![binding(AgentEvent::Catalog(session.catalog.models()))])
}

pub(super) fn list(
    _: Context,
    mut lease: Lease<sdk::ListSessions>,
    _: sdk::ListSessions,
) -> sdk::Workflow {
    Box::pin(async move {
        match fetch_list(&mut lease).await {
            Ok(sessions) => lease.finish(agent(AgentEvent::Session(SessionEvent::List {
                sessions,
                titles_pending: false,
            }))),
            Err(e) => lease.fail(e),
        }
    })
}

async fn fetch_list(lease: &mut Lease<sdk::ListSessions>) -> sdk::Result<Vec<SessionSummary>> {
    let mut sessions = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen = HashSet::new();
    for _ in 0..4 {
        let frame = lease.transition(|d| {
            let Domain::List(session, identity, next, listing) = d else {
                return Err(uncertain());
            };
            let params = cursor.as_ref().map_or_else(
                || json!({"cwd":session.cwd}),
                |c| json!({"cwd":session.cwd,"cursor":c}),
            );
            let (frame, _) = request(identity, next, "session/list", params, CONTROL_LIMIT)?;
            *listing = Some(Listing {
                owner: lease.key(),
                page: None,
                next: None,
                rejected: None,
            });
            Ok(frame)
        })??;
        lease.exchange(frame).await?;
        let page = lease.transition(|d| {
            let Domain::List(_, _, _, listing) = d else {
                return Err(uncertain());
            };
            listing.take().ok_or_else(uncertain)
        })??;
        if let Some(e) = page.rejected {
            return Err(e);
        }
        sessions.extend(page.page.ok_or_else(uncertain)?);
        if sessions.len() > 256 {
            return Err(list_limit());
        }
        let Some(next) = page.next else {
            return Ok(sessions);
        };
        if !seen.insert(next.clone()) {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Antigravity repeated its native session-list cursor",
            ));
        }
        cursor = Some(next);
    }
    Err(list_limit())
}

fn list_limit() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "Antigravity listing exceeds the application bound",
    )
}

pub(super) fn list_reply(
    d: Domain<'_>,
    view: &View<'_>,
    msg: Option<&Message>,
) -> sdk::Result<Effects> {
    let (
        Domain::List(session, _, _, listening),
        Cause::Response(step),
        Some(Message::Reply(result)),
    ) = (d, view.cause, msg)
    else {
        return Err(uncertain());
    };
    let listing = listening
        .as_mut()
        .filter(|pending| pending.owner == step.key)
        .ok_or_else(uncertain)?;
    let page = result
        .as_ref()
        .map_err(|e| {
            error(
                RuntimeErrorKind::Rejected,
                format!("Antigravity session listing failed (RPC {})", e.code),
            )
        })
        .and_then(|value| parse_page(session, value));
    match page {
        Ok((entries, next)) => {
            listing.page = Some(entries);
            listing.next = next;
        }
        Err(e) => listing.rejected = Some(e),
    }
    Ok(vec![Effect::Prove(step)])
}

fn parse_page(
    session: &Session,
    value: &Value,
) -> sdk::Result<(Vec<SessionSummary>, Option<String>)> {
    let invalid = || {
        error(
            RuntimeErrorKind::Rejected,
            "Malformed Antigravity session list",
        )
    };
    let entries = value["sessions"].as_array().ok_or_else(invalid)?;
    if entries.len() > 256 {
        return Err(list_limit());
    }
    let mut page = Vec::with_capacity(entries.len());
    for entry in entries {
        let id = entry["sessionId"]
            .as_str()
            .filter(|id| wire::valid_id(id))
            .ok_or_else(invalid)?;
        page.push(SessionSummary {
            id: id.into(),
            title: bounded(entry["title"].as_str().unwrap_or(id), 1024),
            live: id == session.id,
            created_at: 0,
            modified_at: None,
        });
    }
    let next = match value.get("nextCursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(next)) if wire::valid_id(next) => Some(next.clone()),
        _ => return Err(invalid()),
    };
    Ok((page, next))
}
