use super::*;

pub(super) const RELOAD: Handler<Pi, Reload> = Handler {
    start: reload,
    register: |hooks| {
        hooks.handle(Selector::PermissionReady, notice);
        hooks.handle(Selector::BridgeReady, notice);
        hooks.handle(Selector::ReloadError, notice);
        hooks.response(route::response);
    },
};

pub(super) struct State {
    pub(super) available: bool,
    pub(super) required: Vec<&'static str>,
    permission: bool,
    bridge: bool,
    loading: Option<Attempt>,
    hooked: bool,
    bridged: bool,
    failed: bool,
}

impl State {
    pub fn new(commands: &[Value], permission: bool, bridge: bool) -> Self {
        let required = [
            crate::adapter::RELOAD_COMMAND,
            steering::COMMAND,
            text::COMMAND,
            crate::side::COMMAND,
            mcp::GET,
            mcp::SAVE,
            mcp::OPEN,
        ]
        .into_iter()
        .filter(|name| command(commands, name))
        .collect::<Vec<_>>();
        Self {
            available: required.contains(&crate::adapter::RELOAD_COMMAND),
            required,
            permission,
            bridge,
            loading: None,
            hooked: false,
            bridged: false,
            failed: false,
        }
    }
}

pub(super) fn command(catalog: &[Value], name: &str) -> bool {
    catalog
        .iter()
        .any(|entry| entry["source"] == "extension" && entry["name"] == name)
}

fn notice(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let session = d.wire.session.clone();
    let domain = route::route_domain(d)?;
    let state = domain.refresh;
    let key = state
        .loading
        .filter(|key| view.committed(*key))
        .ok_or_else(uncertain)?;
    let record = record.ok_or_else(uncertain)?;
    if record.kind == "extension_error" {
        state.failed = true;
    } else {
        if record.string("statusText") != Some(session.as_str()) {
            return Err(uncertain());
        }
        let key = record.string("statusKey").ok_or_else(uncertain)?;
        if key.ends_with("-ready") && state.permission && !state.hooked {
            state.hooked = true;
        } else if key.ends_with("-bridge") && state.bridge && !state.bridged {
            state.bridged = true;
        } else {
            return Err(uncertain());
        }
    }
    if view
        .active(Slot::Reload)
        .chain(view.active(Slot::McpSave))
        .all(|owner| owner != key)
    {
        return Err(uncertain());
    }
    Ok(vec![])
}

fn reload(_: Context<Pi>, mut lease: OpLease<Pi, Reload>, _: Reload) -> Workflow {
    Box::pin(async move {
        let result = execute(&mut lease, true)
            .await
            .map(|()| Fact::evidence(RuntimeEventKind::NativeControlFinished));
        route::terminal(lease, result)
    })
}

pub(super) async fn execute<Q>(lease: &mut OpLease<Pi, Q>, report_acceptance: bool) -> Result<()> {
    let key = lease.key();
    let session = lease.transition(|d| d.wire.session.clone())?;
    lease.transition(|d| {
        let d = route::route_domain(d)?;
        if !d.refresh.available {
            return Err(rejected("Pi resource reload companion is unavailable"));
        }
        d.refresh.loading = Some(key);
        d.refresh.hooked = false;
        d.refresh.bridged = false;
        d.refresh.failed = false;
        Ok(())
    })??;
    let reply = route::call(
        lease,
        RpcCommand::Prompt {
            id: None,
            message: format!("/{}", crate::adapter::RELOAD_COMMAND),
            streaming_behavior: None,
        },
    )
    .await?;
    let failed = lease.transition(|d| {
        let state = route::route_domain(d)?.refresh;
        state.loading = None;
        if state.hooked != state.permission || state.bridged != state.bridge {
            return Err(uncertain());
        }
        Ok(state.failed)
    })??;
    if !handled(&reply) || failed {
        return Err(uncertain());
    }
    if report_acceptance {
        lease.project(Fact::ControlAccepted)?;
    }
    let reply = route::call(lease, RpcCommand::GetState { id: None }).await?;
    let data = current_state(&reply, &session)
        .filter(|data| route::native_idle(data))
        .ok_or_else(uncertain)?;
    let commands = route::call(lease, RpcCommand::GetCommands { id: None }).await?;
    let models = route::call(lease, RpcCommand::GetAvailableModels { id: None }).await?;
    if models
        .field("data")
        .filter(|_| models.bool("success") == Some(true))
        .and_then(|data| data["models"].as_array())
        .is_none()
    {
        return Err(uncertain());
    }
    let events = lease.transition(|d| {
        let catalog = commands
            .field("data")
            .filter(|_| commands.bool("success") == Some(true))
            .and_then(|d| d["commands"].as_array())
            .ok_or_else(uncertain)?;
        let d = route::route_domain(d)?;
        if !d.refresh.required.iter().all(|name| command(catalog, name))
            || d.mcp.available && !command(catalog, "mcp")
        {
            return Err(uncertain());
        }
        d.run.refresh_commands(catalog);
        let mut events = d.projector.dispatch_state(data);
        for response in [commands, models] {
            let output = d.projector.record(response);
            if !output.commands.is_empty() {
                return Err(uncertain());
            }
            events.extend(output.events);
        }
        Ok(events)
    })??;
    for event in events {
        lease.project(agent(event))?;
    }
    lease.project(agent(AgentEvent::Mcp(
        e_runtime::mcp::McpEvent::ReloadRequired(false),
    )))?;
    Ok(())
}
