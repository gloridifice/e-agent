use std::collections::HashSet;

use e_agent_kernel::turn::{Evidence, Fence, Settlement, Turn};
use e_runtime::agent::{InteractionEvent, TimelineEvent, TimelineFact};

use super::*;

pub(super) const PROMPT: Handler<Pi, Prompt> = Handler {
    start: prompt,
    register: register_prompt,
};
pub(super) const COMMAND: Handler<Pi, Command> = Handler {
    start: command,
    register: register_command,
};
pub(super) const NEW: Handler<Pi, NewInput> = Handler {
    start: new_input,
    register: |h| {
        h.response(response);
        h.observe(observe_new);
        transfer_hooks(h);
    },
};
pub(super) const INTERRUPT: Handler<Pi, Interrupt> = Handler {
    start: interrupt,
    register: |hooks| {
        hooks.response(stop_response);
    },
};

pub(super) struct State {
    current: Option<Run>,
    allowed_commands: HashSet<String>,
    skills: HashSet<String>,
    routed: Option<(Slot, Effects)>,
    setup: Option<Setup>,
    bridge: bool,
    callbacks: HashSet<String>,
}

pub(super) struct Domain<'a> {
    pub run: &'a mut State,
    pub projector: &'a mut PiAdapter,
    pub review: &'a mut review::State,
    pub reverse: &'a mut reverse::State,
    pub mcp: &'a mut mcp::State,
    pub execution: ExecutionBoundary,
    pub steering: &'a steering::State,
}

struct Setup {
    key: Attempt,
    reply: Option<RpcRecord>,
}

struct Run {
    key: Attempt,
    slot: Slot,
    session: String,
    display_session: String,
    request: String,
    record: Option<u64>,
    text: String,
    command: bool,
    skill: Option<(String, String)>,
    command_failed: bool,
    dispatched: bool,
    response: Option<Admission>,
    started: bool,
    echo: bool,
    burst_ended: bool,
    ended: Option<Vec<Fact>>,
    aborted: bool,
    local_fence: bool,
    stop: Option<Stop>,
    native: Option<Callback>,
    retry: bool,
    stopping_at_end: bool,
    qualified_end: bool,
    checkpoint: Option<RpcRecord>,
}

struct Stop {
    key: Attempt,
    verified: bool,
    abort: bool,
    acknowledged: bool,
    writer_check: Arc<tokio::sync::Notify>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Started,
    Local,
    Rejected,
}

impl State {
    pub fn new(catalog: &[Value], bridge: bool) -> Self {
        let mut state = Self {
            current: None,
            allowed_commands: HashSet::new(),
            skills: HashSet::new(),
            routed: None,
            setup: None,
            bridge,
            callbacks: HashSet::new(),
        };
        state.refresh_commands(catalog);
        state
    }
    pub fn refresh_commands(&mut self, catalog: &[Value]) {
        self.allowed_commands = commands(catalog);
        self.skills = catalog
            .iter()
            .filter(|entry| entry["source"] == "skill")
            .filter_map(|entry| entry["name"].as_str())
            .map(|name| name.strip_prefix("skill:").unwrap_or(name))
            .take(1024)
            .map(str::to_owned)
            .collect();
    }
    pub fn permits(&self, key: Attempt, session: &str) -> bool {
        self.setup.as_ref().is_some_and(|setup| setup.key == key)
            || self
                .current
                .as_ref()
                .is_some_and(|run| run.key == key && run.session == session && run.stop.is_none())
    }
    pub fn native_ended(&self, target: Target) -> bool {
        self.current.as_ref().is_some_and(|run| {
            run.ended.is_some()
                && (run.key.run.map(Target::Run) == Some(target)
                    || target == Target::Prompt(run.key.operation))
        })
    }
    pub fn permits_stop(&self, key: Attempt, session: &str, step: u64) -> bool {
        let Some(stop) = self
            .current
            .as_ref()
            .filter(|run| run.session == session)
            .and_then(|run| run.stop.as_ref())
            .filter(|stop| stop.key == key)
        else {
            return false;
        };
        if step == 1 {
            stop.writer_check.notify_one();
        }
        true
    }
    pub fn steering_target(&self, key: Attempt) -> bool {
        self.current.as_ref().is_some_and(|run| {
            run.key.run == key.run
                && run.echo
                && run.started
                && !run.burst_ended
                && run.ended.is_none()
                && run.stop.is_none()
        })
    }
    pub fn withdrawal_target(&self, key: Attempt) -> bool {
        self.current
            .as_ref()
            .is_some_and(|run| run.key.run == key.run && run.echo && run.stop.is_none())
    }
    pub fn stopped(&self, key: Attempt) -> bool {
        self.current.as_ref().is_some_and(|run| {
            run.key.run == key.run
                && run.ended.is_some()
                && run.stop.as_ref().is_some_and(|s| s.verified)
        })
    }
    pub fn ended(&self, key: Attempt) -> bool {
        self.current
            .as_ref()
            .is_some_and(|run| run.key.run == key.run && run.ended.is_some())
    }
}

pub(super) fn commands(commands: &[Value]) -> HashSet<String> {
    commands
        .iter()
        .filter(|command| command["source"] == "extension")
        .filter_map(|command| command["name"].as_str())
        .filter(|name| {
            !name.starts_with('_')
                && !matches!(
                    *name,
                    "compact" | "mcp" | "reload" | "fork" | "clone" | "side" | "subagent"
                )
                && !e_runtime::agent::is_provider_login_command(name)
        })
        .take(1024)
        .map(str::to_owned)
        .collect()
}

fn register_prompt(hooks: &mut Hooks<Pi>) {
    hooks.native_run(qualify_callback);
    hooks.handle(Selector::CallbackStart, callback_start);
    hooks.handle(Selector::CallbackFailed, callback_failed);
    hooks.handle(Selector::CallbackMessage, |d, view, msg| {
        routed(d, view, msg, callback_message)
    });
    hooks.handle(Selector::Run, |d, view, msg| {
        routed(d, view, msg, run_notice)
    });
    hooks.handle(Selector::Stream, |d, view, msg| {
        routed(d, view, msg, stream)
    });
    hooks.handle(Selector::ToolRequest, |d, view, msg| {
        routed(d, view, msg, tool_request)
    });
    hooks.handle(Selector::ExtensionRequest, |d, view, msg| {
        routed(d, view, msg, extension_request)
    });
    hooks.handle(Selector::ExtensionDeadline, |d, _, _| {
        let DomainState::Foreground(domain) = d.feature else {
            return Err(uncertain());
        };
        Ok(domain.reverse.expire())
    });
    hooks.handle(Selector::Ignored, ignore);
    hooks.response(response);
    hooks.observe(settlement_observer);
    transfer_hooks(hooks);
}

fn register_command(hooks: &mut Hooks<Pi>) {
    hooks.response(response);
    hooks.observe(observe_command);
    transfer_hooks(hooks);
}

fn ignore(_: super::Domain<'_>, _: &View<'_, Pi>, _: Option<&RpcRecord>) -> Result<Effects> {
    Ok(Vec::new())
}

fn prompt(_: Context<Pi>, lease: OpLease<Pi, Prompt>, Prompt(input): Prompt) -> Workflow {
    Box::pin(async move {
        let (text, skill) = match input_body(&lease, input) {
            Ok(body) => body,
            Err(error) => return lease.fail(error),
        };
        start(lease, text, false, skill, Slot::Prompt).await
    })
}

fn command(
    _: Context<Pi>,
    lease: OpLease<Pi, Command>,
    Command { line, images }: Command,
) -> Workflow {
    Box::pin(async move {
        if !images.is_empty() {
            return lease.fail(stale());
        }
        let prompt = e_runtime::PromptInput::text(line);
        if prompt.skill_invocation().is_some() {
            let (text, skill) = match input_body(&lease, prompt) {
                Ok(body) => body,
                Err(error) => return lease.fail(error),
            };
            start(lease, text, false, skill, Slot::Command).await
        } else if let Some(line) = prompt
            .plain_text()
            .filter(|line| command_name(line).is_some())
        {
            start(lease, line.to_owned(), true, None, Slot::Command).await
        } else {
            lease.fail(stale())
        }
    })
}

type Skill = (String, String);

fn input_body<Q>(
    lease: &OpLease<Pi, Q>,
    input: e_runtime::PromptInput,
) -> Result<(String, Option<Skill>)> {
    if let Some((name, body)) = input.skill_invocation() {
        let advertised = lease.transition(|d| matches!(d.feature, DomainState::Foreground(domain) if domain.run.skills.contains(name) && domain.execution == ExecutionBoundary::Native))?;
        if !advertised {
            return Err(rejected("Pi did not advertise this skill"));
        }
        let message = if body.is_empty() {
            format!("/skill:{name}")
        } else {
            format!("/skill:{name} {body}")
        };
        return Ok((message, Some((name.to_owned(), body.to_owned()))));
    }
    input
        .plain_text()
        .filter(|text| !text.trim().is_empty() && !text.trim_start().starts_with(['/', '!']))
        .map(|text| (text.to_owned(), None))
        .ok_or_else(|| rejected("Pi dispatch requires ordinary text or a qualified skill"))
}

fn new_input(
    _: Context<Pi>,
    mut lease: OpLease<Pi, NewInput>,
    NewInput(_, prompt): NewInput,
) -> Workflow {
    Box::pin(async move {
        let (text, skill) = match input_body(&lease, prompt) {
            Ok(body) => body,
            Err(error) => return lease.fail(error),
        };
        if let Err(error) = create_session(&mut lease).await {
            return route::terminal(lease, Err(error));
        }
        start(lease, text, false, skill, Slot::NewInput).await
    })
}

async fn create_session(lease: &mut OpLease<Pi, NewInput>) -> Result<()> {
    let old = lease.transition(|d| {
        let DomainState::Foreground(domain) = d.feature else {
            return Err(uncertain());
        };
        domain.run.setup = Some(Setup {
            key: lease.key(),
            reply: None,
        });
        Ok(d.wire.session.clone())
    })??;
    let state = setup_call(lease, RpcCommand::GetState { id: None }).await?;
    let baseline = current_state(&state, &old)
        .filter(|data| route::native_idle(data))
        .and_then(route::selection)
        .ok_or_else(uncertain)?;
    let reply = setup_call(lease, RpcCommand::NewSession { id: None }).await?;
    if reply.bool("success") != Some(true)
        || reply
            .field("data")
            .is_none_or(|data| data["cancelled"] != false)
    {
        return Err(uncertain());
    }
    let reply = setup_call(lease, RpcCommand::GetState { id: None }).await?;
    let data = reply
        .field("data")
        .filter(|_| reply.bool("success") == Some(true))
        .ok_or_else(uncertain)?;
    let session = data["sessionId"]
        .as_str()
        .filter(|id| *id != old && reverse::identity(id))
        .ok_or_else(uncertain)?
        .to_owned();
    if !route::native_idle(data) || data["messageCount"].as_u64() != Some(0) {
        return Err(uncertain());
    }
    lease.transition(|d| d.wire.session = session.clone())?;
    if !route::same_selection(data, &baseline) {
        for command in [
            RpcCommand::SetModel {
                id: None,
                provider: baseline.provider.clone(),
                model_id: baseline.model.clone(),
            },
            RpcCommand::SetThinkingLevel {
                id: None,
                level: baseline.reasoning_effort.clone().ok_or_else(uncertain)?,
            },
        ] {
            if setup_call(lease, command).await?.bool("success") != Some(true) {
                return Err(uncertain());
            }
        }
    }
    let reply = setup_call(lease, RpcCommand::GetState { id: None }).await?;
    let data = current_state(&reply, &session)
        .filter(|data| {
            route::native_idle(data)
                && route::same_selection(data, &baseline)
                && data["messageCount"].as_u64() == Some(0)
        })
        .ok_or_else(uncertain)?;
    let events = lease.transition(|d| {
        let DomainState::Foreground(domain) = d.feature else {
            return Err(uncertain());
        };
        domain.run.setup = None;
        Ok(domain.projector.dispatch_attachment(data))
    })??;
    for event in events {
        lease.project(agent(event))?;
    }
    Ok(())
}

async fn setup_call(lease: &mut OpLease<Pi, NewInput>, command: RpcCommand) -> Result<RpcRecord> {
    let frame = lease.transition(|d| d.wire.frame(command, Duration::from_secs(12)))??;
    lease.exchange(frame).await?;
    lease.transition(|d| {
        let DomainState::Foreground(domain) = d.feature else {
            return Err(uncertain());
        };
        domain
            .run
            .setup
            .as_mut()
            .and_then(|setup| setup.reply.take())
            .ok_or_else(uncertain)
    })?
}

fn command_name(line: &str) -> Option<&str> {
    line.strip_prefix('/')?.split(' ').next().filter(|name| {
        !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

async fn start<Q>(
    mut lease: OpLease<Pi, Q>,
    text: String,
    command: bool,
    skill: Option<(String, String)>,
    slot: Slot,
) -> Finish {
    let key = lease.key();
    let record = lease.record();
    let frame = lease.transition(|d| {
        let DomainState::Foreground(domain) = d.feature else {
            return Err(stale());
        };
        if command
            && !command_name(&text).is_some_and(|name| domain.run.allowed_commands.contains(name))
        {
            return Err(rejected(
                "Pi command is not an eligible live extension command",
            ));
        }
        let frame = d.wire.frame(
            RpcCommand::Prompt {
                id: None,
                message: text.clone(),
                streaming_behavior: None,
            },
            Duration::from_secs(30),
        )?;
        let display_session = domain
            .projector
            .tip_availability()
            .attached_session
            .ok_or_else(stale)?;
        domain.run.current = Some(Run {
            key,
            slot,
            session: d.wire.session.clone(),
            display_session,
            request: frame.rpc.as_ref().ok_or_else(stale)?.wire_id.clone(),
            record,
            text,
            command,
            skill,
            command_failed: false,
            dispatched: false,
            response: None,
            started: false,
            echo: false,
            burst_ended: false,
            ended: None,
            aborted: false,
            local_fence: false,
            stop: None,
            native: None,
            retry: false,
            stopping_at_end: false,
            qualified_end: domain.execution != ExecutionBoundary::Native,
            checkpoint: None,
        });
        Ok(frame)
    });
    let frame = match frame.and_then(|frame| frame) {
        Ok(frame) => frame,
        Err(error) => return lease.fail(error),
    };
    if let Err(error) = lease.exchange(frame).await {
        return lease.fail(error);
    }
    let response = lease.transition(|d| -> Option<_> {
        let DomainState::Foreground(domain) = d.feature else {
            return None;
        };
        domain
            .run
            .current
            .as_ref()
            .filter(|run| run.key == key)?
            .response
    });
    match response {
        Ok(Some(Admission::Started)) => match qualify_end(&mut lease).await {
            Ok(()) => lease.handoff(),
            Err(error) => lease.fail(error),
        },
        Ok(Some(Admission::Local)) => {
            let frame = lease.transition(|d| {
                d.wire
                    .frame(RpcCommand::GetState { id: None }, Duration::from_secs(15))
            });
            let frame = match frame.and_then(|frame| frame) {
                Ok(frame) => frame,
                Err(error) => return lease.fail(error),
            };
            if let Err(error) = lease.exchange(frame).await {
                return lease.fail(error);
            }
            // Its response hook owns the settlement transition and the receipt.
            lease.handoff()
        }
        Ok(Some(Admission::Rejected)) => lease.fail(rejected("Pi rejected input before admission")),
        _ => lease.fail(uncertain()),
    }
}

async fn qualify_end<Q>(lease: &mut OpLease<Pi, Q>) -> Result<()> {
    let key = lease.key();
    let needs_read = lease
        .wait_for(|state| {
            state
                .run
                .current
                .as_ref()
                .filter(|run| run.key == key && run.ended.is_some())
                .map(|run| !run.qualified_end && !run.stopping_at_end)
        })
        .await?;
    if !needs_read {
        return Ok(());
    }
    let (record, location) = lease.transition(|d| {
        let DomainState::Foreground(domain) = d.feature else {
            return Err(uncertain());
        };
        let run = domain
            .run
            .current
            .as_mut()
            .filter(|run| run.key == key)
            .ok_or_else(uncertain)?;
        Ok((
            run.checkpoint.take(),
            domain.projector.compaction_location(),
        ))
    })??;
    if let Some(record) = record {
        if let Some(crate::checkpoint::Completion::Current(evidence)) =
            crate::checkpoint::completed(&record, location).await
        {
            lease.transition(|d| {
                let DomainState::Foreground(domain) = d.feature else {
                    return Err(uncertain());
                };
                let pending = domain
                    .run
                    .current
                    .as_mut()
                    .filter(|run| run.key == key)
                    .and_then(|run| run.ended.as_mut())
                    .ok_or_else(uncertain)?;
                if let Some(fact) = d.wire.checkpoint(evidence) {
                    pending.insert(0, fact);
                }
                Ok(())
            })??;
        }
    }
    let frame = lease.transition(|d| {
        d.wire.frame(
            RpcCommand::GetSessionStats { id: None },
            Duration::from_secs(12),
        )
    })??;
    lease.exchange(frame).await
}

fn response(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    let record = record.ok_or_else(uncertain)?;
    if let Some(setup) = domain
        .run
        .setup
        .as_mut()
        .filter(|setup| setup.key == step.key)
    {
        if record.string("command") == Some("new_session")
            && record.bool("success") == Some(true)
            && record
                .field("data")
                .is_some_and(|data| data["cancelled"] == true)
            && !view.stopping()
        {
            domain.run.setup = None;
            return Ok(vec![Effect::RejectedBeforeAdmission(
                step,
                rejected("Pi cancelled the new session"),
            )]);
        }
        if setup.reply.replace(record.clone()).is_some() {
            return Err(uncertain());
        }
        return Ok(vec![Effect::Prove(step)]);
    }
    let run = domain
        .run
        .current
        .as_mut()
        .filter(|run| run.key == step.key)
        .ok_or_else(uncertain)?;
    let mut effects = vec![Effect::Prove(step)];
    run.dispatched(&mut effects);
    match record.string("command") {
        Some("prompt") if run.response.is_none() => {
            let response = match (
                record.bool("success"),
                record
                    .field("data")
                    .and_then(|data| data["disposition"].as_str()),
            ) {
                (Some(false), _) if !run.started && !run.echo => Admission::Rejected,
                (Some(true), Some("handled")) if !run.started && !run.echo => Admission::Local,
                (Some(true), Some("started")) if !run.command => Admission::Started,
                _ => return Err(uncertain()),
            };
            run.response = Some(response);
            if response == Admission::Rejected && !view.stopping() {
                effects.retain(|effect| !matches!(effect, Effect::Prove(_)));
                effects.push(Effect::RejectedBeforeAdmission(
                    step,
                    rejected("Pi rejected input before admission"),
                ));
            } else if response == Admission::Local {
                effects.push(Effect::Project(run.key, run.admission(false)));
            }
        }
        Some("get_session_stats") if run.ended.is_some() && !run.stopping_at_end => {
            if domain.execution == ExecutionBoundary::Native {
                let data = record.field("data").filter(|data| {
                    record.bool("success") == Some(true)
                        && data["sessionId"].as_str() == Some(&run.session)
                });
                if let Some(data) = data {
                    let usd = data["cost"]
                        .as_f64()
                        .filter(|usd| usd.is_finite() && *usd >= 0.0);
                    let end = run.ended.as_mut().ok_or_else(uncertain)?;
                    end.insert(
                        0,
                        agent(AgentEvent::Session(SessionEvent::Cost {
                            session_id: run.display_session.clone(),
                            usd,
                        })),
                    );
                }
            }
            run.qualified_end = true;
        }
        Some("get_state") if run.response == Some(Admission::Local) => {
            let data = current_state(record, &run.session)
                .filter(|data| route::native_idle(data))
                .ok_or_else(uncertain)?;
            run.local_fence = true;
            run.qualified_end = true;
            let mut end = domain
                .projector
                .dispatch_state(data)
                .into_iter()
                .filter(|event| !matches!(event, AgentEvent::Session(SessionEvent::Status(_))))
                .map(agent)
                .collect::<Vec<_>>();
            end.push(idle());
            run.ended = Some(end);
            run.terminal(view, domain.steering, &mut effects)?;
        }
        _ => return Err(uncertain()),
    }
    Ok(effects)
}

fn run_notice(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    let run = owned_run(domain.run, view)?;
    if run.command {
        return Err(uncertain());
    }
    let mut effects = vec![];
    if run.native.is_none() {
        run.dispatched(&mut effects);
    }
    match record.kind.as_str() {
        "agent_start" if run.ended.is_none() && (!run.started || run.burst_ended) => {
            if !run.started {
                effects.extend(project(domain.projector, run.key, record)?);
            }
            run.started = true;
            run.burst_ended = false;
            if run.echo && domain.steering.available() {
                effects.push(Effect::Ready(run.key, Condition::Steering, true));
            }
        }
        "message_end" if run.native.is_none() && !run.echo && run.ended.is_none() => {
            let message = record.field("message").ok_or_else(uncertain)?;
            if !run.matches_echo(message) {
                return Err(uncertain());
            }
            run.echo = true;
            effects.push(Effect::Admit(run.key));
            effects.push(Effect::ForegroundDeadline(
                view.step(run.key).ok_or_else(uncertain)?,
                None,
            ));
            if let Some(timestamp) = message["timestamp"].as_u64() {
                effects.push(Effect::Project(
                    run.key,
                    Fact::evidence(RuntimeEventKind::NativeInputAnchor(format!(
                        "pi:{timestamp}"
                    ))),
                ));
            }
            effects.extend(project(domain.projector, run.key, record)?);
            effects.push(Effect::Project(run.key, run.admission(true)));
            if run.started && !run.burst_ended && domain.steering.available() {
                effects.push(Effect::Ready(run.key, Condition::Steering, true));
            }
        }
        "agent_end" if run.started && run.ended.is_none() => {
            run.burst_ended = true;
            effects.push(Effect::Ready(run.key, Condition::Steering, false));
        }
        "agent_settled" if run.started && run.ended.is_none() => {
            run.aborted = record.bool("aborted") == Some(true);
            run.stopping_at_end = view.stopping();
            if !run.echo && !(run.aborted && run.stop.is_some()) {
                return Err(uncertain());
            }
            run.burst_ended = true;
            if run.retry {
                effects.push(Effect::RetryDeadline(
                    view.step(run.key).ok_or_else(uncertain)?,
                    None,
                ));
                effects.push(Effect::Project(
                    run.key,
                    Fact::evidence(RuntimeEventKind::Retrying(false)),
                ));
                run.retry = false;
            }
            effects.push(Effect::Ready(run.key, Condition::Steering, false));
            effects.extend(domain.review.retire(run.key));
            effects.extend(domain.reverse.retire(run.key));
            let facts = project(domain.projector, run.key, record)?
                .into_iter()
                .map(|effect| match effect {
                    Effect::Project(_, fact) => fact,
                    _ => unreachable!(),
                });
            let mut end = Vec::new();
            if run.aborted {
                end.push(Fact::evidence(RuntimeEventKind::PiRunAborted));
            }
            end.extend(facts);
            run.ended = Some(end);
        }
        "message_end"
            if record
                .field("message")
                .is_some_and(|message| run.matches_echo(message)) =>
        {
            // A repeated initial echo is not another delivery.
        }
        _ => return Err(uncertain()),
    }
    Ok(effects)
}

#[derive(serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Callback {
    task_id: String,
    receipt: String,
    session: String,
}

impl Callback {
    fn valid(&self, session: &str) -> bool {
        self.session == session
            && [&self.task_id, &self.receipt].iter().all(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
    }

    fn marker(record: &RpcRecord) -> Option<Self> {
        let text = record
            .string("statusText")
            .filter(|text| text.len() <= 1024)?;
        serde_json::from_str(text).ok()
    }
}

fn qualify_callback(state: &super::State, record: &RpcRecord) -> bool {
    state.run.bridge
        && record.kind == "extension_ui_request"
        && record.string("method") == Some("setStatus")
        && state.review.tag().is_some_and(|tag| {
            record
                .string("statusKey")
                .and_then(|key| key.strip_suffix("-callback"))
                == Some(tag)
        })
        && Callback::marker(record).is_some_and(|callback| {
            callback.valid(&state.wire.session)
                && !state.run.callbacks.contains(&callback.receipt)
                && !state
                    .run
                    .current
                    .as_ref()
                    .is_some_and(|run| run.native.as_ref() == Some(&callback))
        })
}

fn callback_start(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let callback = record
        .and_then(Callback::marker)
        .filter(|callback| callback.valid(&d.wire.session))
        .ok_or_else(uncertain)?;
    if domain.run.callbacks.contains(&callback.receipt)
        || domain
            .run
            .current
            .as_ref()
            .is_some_and(|run| run.native.as_ref() == Some(&callback))
    {
        return Ok(vec![]);
    }
    let key = view
        .foreground()
        .filter(|key| view.step(*key).is_some_and(|step| step.number == 0) && view.committed(*key))
        .ok_or_else(uncertain)?;
    if !domain.run.bridge || domain.run.callbacks.len() >= 65536 {
        return Err(uncertain());
    }
    domain.run.current = Some(Run {
        key,
        slot: Slot::Prompt,
        session: d.wire.session.clone(),
        display_session: String::new(),
        request: String::new(),
        record: None,
        text: String::new(),
        command: false,
        skill: None,
        command_failed: false,
        dispatched: true,
        response: Some(Admission::Started),
        started: false,
        echo: false,
        burst_ended: false,
        ended: None,
        aborted: false,
        local_fence: false,
        stop: None,
        native: Some(callback),
        retry: false,
        stopping_at_end: false,
        qualified_end: true,
        checkpoint: None,
    });
    Ok(vec![Effect::ForegroundDeadline(
        view.step(key).ok_or_else(uncertain)?,
        Some(Instant::now() + Duration::from_secs(330)),
    )])
}

fn callback_failed(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let callback = record
        .and_then(Callback::marker)
        .filter(|callback| callback.valid(&d.wire.session))
        .ok_or_else(uncertain)?;
    let Some(run) =
        domain.run.current.as_ref().filter(|run| {
            view.foreground() == Some(run.key) && run.native.as_ref() == Some(&callback)
        })
    else {
        return Ok(vec![]);
    };
    Ok(vec![Effect::Terminal(
        run.key,
        Fact::Refused(Refusal::Uncertain(uncertain())),
    )])
}

fn callback_message(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    let callback: Callback = serde_json::from_value(
        record
            .field("message")
            .and_then(|msg| msg.get("details"))
            .ok_or_else(uncertain)?
            .clone(),
    )
    .map_err(|_| uncertain())?;
    if !domain.run.bridge || !callback.valid(&d.wire.session) {
        return Err(uncertain());
    }
    if domain.run.callbacks.contains(&callback.receipt) || record.kind != "message_start" {
        return Ok(vec![]);
    }
    let run = owned_run(domain.run, view)?;
    if !run.started
        || run.ended.is_some()
        || run
            .native
            .as_ref()
            .is_some_and(|expected| expected != &callback && !run.echo)
    {
        return Err(uncertain());
    }
    let (key, original) = (run.key, run.native.as_ref() == Some(&callback));
    if original {
        run.echo = true;
    }
    if domain.run.callbacks.len() >= 65536 {
        return Err(uncertain());
    }
    domain.run.callbacks.insert(callback.receipt.clone());
    let mut effects = vec![Effect::Project(
        key,
        Fact::evidence(RuntimeEventKind::CallbackInput {
            task: callback.task_id,
            receipt: callback.receipt,
        }),
    )];
    if original {
        effects.push(Effect::ForegroundDeadline(
            view.step(key).ok_or_else(uncertain)?,
            None,
        ));
        if domain.steering.available() {
            effects.push(Effect::Ready(key, Condition::Steering, true));
        }
    }
    Ok(effects)
}

fn echo_text(message: &Value) -> Option<&str> {
    if message["role"] != "user" {
        return None;
    }
    if let Some(text) = message["content"].as_str() {
        return Some(text);
    }
    match message["content"].as_array().map(Vec::as_slice) {
        Some([part]) if part["type"] == "text" => part["text"].as_str(),
        _ => None,
    }
}

fn owned_run<'a>(state: &'a mut State, view: &View<'_, Pi>) -> Result<&'a mut Run> {
    let key = view
        .foreground()
        .filter(|key| view.committed(*key))
        .ok_or_else(uncertain)?;
    state
        .current
        .as_mut()
        .filter(|run| run.key == key)
        .ok_or_else(uncertain)
}

fn stream(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    if domain.review.background_tool(record) || domain.mcp.notice(record) {
        return Ok(vec![]);
    }
    let passive = matches!(
        record.kind.as_str(),
        "extension_ui_request" | "queue_update"
    );
    let Ok(run) = owned_run(domain.run, view) else {
        if !passive {
            return Err(uncertain());
        }
        // The ledger accepts only stable binding observations without an owner.
        let output = domain.projector.record(record.clone());
        if !output.commands.is_empty() {
            return Err(uncertain());
        }
        return Ok(output
            .events
            .into_iter()
            .filter(|event| {
                matches!(
                    event,
                    AgentEvent::Session(
                        SessionEvent::Title(_) | SessionEvent::ExtensionStatus { .. }
                    )
                )
            })
            .map(|event| Effect::Binding(Box::new(RuntimeEventKind::Agent(event))))
            .collect());
    };
    if run.command {
        if record.kind == "extension_error"
            && record.string("event") == Some("command")
            && record
                .string("extensionPath")
                .and_then(|path| path.strip_prefix("command:"))
                == command_name(&run.text)
        {
            run.command_failed = true;
            return Ok(vec![]);
        }
        return if passive {
            Ok(vec![])
        } else {
            Err(uncertain())
        };
    }
    if run.ended.is_some() {
        return if passive {
            Ok(vec![])
        } else {
            Err(uncertain())
        };
    }
    let mut effects = Vec::new();
    if record.kind == "tool_execution_end" {
        effects.extend(domain.review.tool_finished(run.key, record));
    }
    match record.kind.as_str() {
        "auto_retry_start" => {
            let ms = record
                .field("delayMs")
                .and_then(Value::as_u64)
                .filter(|ms| *ms <= i32::MAX as u64)
                .ok_or_else(uncertain)?;
            run.retry = true;
            effects.push(Effect::RetryDeadline(
                view.step(run.key).ok_or_else(uncertain)?,
                Some(Instant::now() + Duration::from_millis(ms) + Duration::from_secs(30)),
            ));
            effects.push(Effect::Project(
                run.key,
                Fact::evidence(RuntimeEventKind::Retrying(true)),
            ));
        }
        "turn_start" | "auto_retry_end" if run.retry => {
            run.retry = false;
            effects.push(Effect::RetryDeadline(
                view.step(run.key).ok_or_else(uncertain)?,
                None,
            ));
            effects.push(Effect::Project(
                run.key,
                Fact::evidence(RuntimeEventKind::Retrying(false)),
            ));
        }
        "compaction_end"
            if record.bool("aborted") == Some(false) && record.field("result").is_some() =>
        {
            run.checkpoint = Some(record.clone());
        }
        _ => {}
    }
    effects.extend(project(domain.projector, run.key, record)?);
    Ok(effects)
}

fn project(projector: &mut PiAdapter, key: Attempt, record: &RpcRecord) -> Result<Effects> {
    let projection = projector.record(record.clone());
    if !projection.commands.is_empty() {
        return Err(uncertain());
    }
    let mut payload = match record.kind.as_str() {
        "tool_execution_start" => record.field("args"),
        "tool_execution_end" => record.field("result"),
        _ => None,
    }
    .filter(|value| !value.is_null() && json_heap(value) < MAX_RECEIPT)
    .cloned();
    Ok(projection
        .events
        .into_iter()
        .map(|event| {
            let fact = match event {
                AgentEvent::Timeline(TimelineEvent::Append(record))
                    if payload.is_some()
                        && matches!(
                            record.fact,
                            TimelineFact::ToolCall(_) | TimelineFact::ToolResult { .. }
                        ) =>
                {
                    let payload = payload.take().unwrap();
                    if serialized_bound(&record)
                        .saturating_add(json_heap(&payload))
                        .saturating_add(size_of::<Projection>())
                        >= MAX_RECEIPT
                    {
                        agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
                    } else {
                        Fact::evidence(RuntimeEventKind::CapturedTool { record, payload })
                    }
                }
                other => agent(other),
            };
            Effect::Project(key, fact)
        })
        .collect())
}

fn tool_request(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    let Ok(run) = owned_run(domain.run, view) else {
        return domain.reverse.refuse(record);
    };
    if domain.reverse.tracks(record.string("id")) {
        return Err(uncertain());
    }
    if !run.echo || !run.started || view.stopping() || run.ended.is_some() {
        return domain.reverse.refuse(record);
    }
    match domain.review.open(run.key, &run.session, record) {
        Ok(effects) => Ok(effects),
        Err(_) if !domain.review.tracks(record.string("id")) => domain.reverse.refuse(record),
        Err(error) => Err(error),
    }
}

fn extension_request(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    let record = record.ok_or_else(uncertain)?;
    let shared = domain.projector.shared_extension_ui;
    let decline = |reverse: &mut reverse::State| {
        if shared {
            Err(uncertain())
        } else {
            reverse.refuse(record)
        }
    };
    let Ok(run) = owned_run(domain.run, view) else {
        return decline(domain.reverse);
    };
    if domain.review.tracks(record.string("id")) {
        return Err(uncertain());
    }
    if crate::side::is_chooser(record)
        || (!run.started && (shared || !run.command))
        || view.stopping()
        || run.ended.is_some()
    {
        return decline(domain.reverse);
    }
    let display_session = domain
        .projector
        .tip_availability()
        .attached_session
        .ok_or_else(uncertain)?;
    domain.reverse.open(
        run.key,
        &run.session,
        &display_session,
        record,
        domain.projector.shared_extension_ui,
    )
}

// Pi has one untagged stream for all foreground intents. Normalize it once;
// observers attribute the normalized facts to the admitted slot in this frame.
fn routed(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
    handle: Reducer<Pi>,
) -> Result<Effects> {
    let DomainState::Foreground(domain) = d.feature else {
        return Err(uncertain());
    };
    domain.run.routed = None;
    let slot = domain
        .run
        .current
        .as_ref()
        .filter(|run| Some(run.key) == view.foreground())
        .map_or(Slot::Prompt, |run| run.slot);
    let fx = handle(
        super::Domain {
            wire: d.wire,
            feature: DomainState::Foreground(Domain {
                run: domain.run,
                projector: domain.projector,
                review: domain.review,
                reverse: domain.reverse,
                mcp: domain.mcp,
                execution: domain.execution,
                steering: domain.steering,
            }),
        },
        view,
        record,
    )?;
    if slot == Slot::Prompt {
        return Ok(fx);
    }
    let (immediate, attributed) = fx
        .into_iter()
        .partition(|fx| matches!(fx, Effect::RefuseReverse { .. } | Effect::Binding(_)));
    domain.run.routed = Some((slot, attributed));
    Ok(immediate)
}

fn observe_command(
    state: &super::State,
    view: &View<'_, Pi>,
    record: &RpcRecord,
) -> Result<Effects> {
    observe_owned(Slot::Command, state, view, record)
}
fn observe_new(state: &super::State, view: &View<'_, Pi>, record: &RpcRecord) -> Result<Effects> {
    observe_owned(Slot::NewInput, state, view, record)
}
fn settlement_observer(
    state: &super::State,
    view: &View<'_, Pi>,
    record: &RpcRecord,
) -> Result<Effects> {
    observe_owned(Slot::Prompt, state, view, record)
}
fn observe_owned(
    slot: Slot,
    state: &super::State,
    view: &View<'_, Pi>,
    record: &RpcRecord,
) -> Result<Effects> {
    let Some(run) = state
        .run
        .current
        .as_ref()
        .filter(|run| run.slot == slot && view.active(slot).any(|key| key == run.key))
    else {
        return Ok(vec![]);
    };
    let mut effects = Vec::new();
    if slot != Slot::Prompt
        && matches!(view.cause, Cause::Native)
        && matches!(
            transport::classify_notice(record, state.review.tag())?,
            Selector::Run
                | Selector::Stream
                | Selector::ToolRequest
                | Selector::ExtensionRequest
                | Selector::CallbackMessage
        )
    {
        if let Some((owner, routed)) = &state.run.routed {
            if *owner != slot {
                return Err(uncertain());
            }
            for effect in routed {
                effects.push(match effect {
                    Effect::Project(key, fact) => Effect::Project(*key, fact.clone()),
                    Effect::Admit(key) => Effect::Admit(*key),
                    Effect::Open(key) => Effect::Open(key.clone()),
                    Effect::Close(key) => Effect::Close(key.clone()),
                    Effect::Ready(key, condition, ready) => Effect::Ready(*key, *condition, *ready),
                    Effect::ForegroundDeadline(step, due) => {
                        Effect::ForegroundDeadline(*step, *due)
                    }
                    Effect::RetryDeadline(step, due) => Effect::RetryDeadline(*step, *due),
                    _ => return Err(uncertain()),
                });
            }
        }
    }
    if run.response != Some(Admission::Local) {
        run.terminal(view, &state.steering, &mut effects)?;
    }
    Ok(effects)
}

impl Run {
    fn matches_echo(&self, message: &Value) -> bool {
        echo_text(message).is_some_and(|text| match &self.skill {
            Some((name, body)) => PiAdapter::dispatch_skill_echo(text, name, body),
            None => text == self.text,
        })
    }
    fn dispatched(&mut self, effects: &mut Effects) {
        if std::mem::replace(&mut self.dispatched, true) {
            return;
        }
        effects.push(Effect::Project(
            self.key,
            agent(AgentEvent::Interaction(
                InteractionEvent::PromptDispatched {
                    record_id: self.record,
                    request_id: self.request.clone(),
                    session_id: self.display_session.clone(),
                },
            )),
        ));
    }
    fn admission(&self, expects_run: bool) -> Fact {
        agent(AgentEvent::Interaction(InteractionEvent::PromptAdmission {
            request_id: self.request.clone(),
            session_id: self.display_session.clone(),
            expects_run,
        }))
    }
    fn terminal(
        &self,
        view: &View<'_, Pi>,
        steering: &steering::State,
        effects: &mut Effects,
    ) -> Result<()> {
        let stop = self.stop.as_ref().filter(|stop| view.committed(stop.key));
        let stopped = stop.is_some_and(|stop| stop.verified);
        if view.stopping() && !stopped
            || self.response.is_none()
            || self.ended.is_some() && !self.qualified_end && !self.stopping_at_end
            || !steering.linked_ready(view, self.key, stopped && self.ended.is_some())
        {
            return Ok(());
        }
        let mut turn = Turn::new(Fence::Receipt);
        let settled = match self.response {
            Some(Admission::Started) if self.echo && self.ended.is_some() => {
                turn.observe(Evidence::Admission);
                turn.observe(Evidence::Receipt { confirmed: true })
            }
            Some(Admission::Local) if self.local_fence => {
                turn.observe(Evidence::LocalInput);
                turn.observe(Evidence::Receipt { confirmed: true })
            }
            Some(Admission::Started)
                if !self.echo && self.aborted && self.ended.is_some() && stopped =>
            {
                turn.observe(Evidence::CancelledBeforeAdmission)
            }
            Some(Admission::Rejected) if stopped => {
                turn.observe(Evidence::CancelledBeforeAdmission)
            }
            _ => return Ok(()),
        };
        effects.push(Effect::Candidate(self.key, settled, Vec::new()));
        if self.command_failed {
            effects.push(Effect::Terminal(
                self.key,
                Fact::Refused(Refusal::Failed(rejected("Pi extension command failed"))),
            ));
            return Ok(());
        }
        if settled == Settlement::CancelledBeforeAdmission {
            effects.push(Effect::Project(
                self.key,
                Fact::evidence(RuntimeEventKind::PromptCancelled {
                    request_id: self.request.clone(),
                    session_id: self.display_session.clone(),
                }),
            ));
        }
        if let Some(end) = &self.ended {
            effects.extend(
                end.iter()
                    .cloned()
                    .map(|fact| Effect::Project(self.key, fact)),
            );
        } else {
            effects.push(Effect::Project(self.key, idle()));
        }
        if self.native.is_some() {
            effects.push(Effect::Terminal(
                self.key,
                Fact::evidence(RuntimeEventKind::NativeControlFinished),
            ));
            return Ok(());
        }
        effects.push(Effect::Terminal(
            self.key,
            agent(AgentEvent::Interaction(
                InteractionEvent::PromptSettlement {
                    request_id: self.request.clone(),
                    session_id: self.display_session.clone(),
                    confirmed: true,
                },
            )),
        ));
        Ok(())
    }
}

fn interrupt(context: Context<Pi>, mut lease: OpLease<Pi, Interrupt>, _: Interrupt) -> Workflow {
    Box::pin(async move {
        let result = async {
            let key = lease.key();
            if context.read(|state| state.compact.is_target(key))? {
                return compact::interrupt(&mut lease).await;
            }
            lease
                .wait_for(|state| {
                    state
                        .run
                        .current
                        .as_ref()
                        .filter(|run| {
                            run.key.run == key.run
                                && (run.started
                                    || run.response.is_some_and(|response| {
                                        matches!(response, Admission::Started | Admission::Rejected)
                                    }))
                        })
                        .map(|_| ())
                })
                .await?;
            let writer_check = Arc::new(tokio::sync::Notify::new());
            let (frame, abort, refusal) = lease.transition(|d| {
                let DomainState::Stop(state, _, reverse) = d.feature else {
                    return Err(stale());
                };
                let run = state
                    .current
                    .as_mut()
                    .filter(|run| run.key.run == key.run && run.session == d.wire.session)
                    .ok_or_else(stale)?;
                let abort = run.ended.is_none() && run.response != Some(Admission::Rejected);
                let refusal = if abort {
                    reverse.stop_refusal(run.key, &run.session)?
                } else {
                    None
                };
                run.stop = Some(Stop {
                    key,
                    verified: false,
                    abort,
                    acknowledged: false,
                    writer_check: writer_check.clone(),
                });
                let command = if abort {
                    RpcCommand::Abort { id: None }
                } else {
                    RpcCommand::GetState { id: None }
                };
                Ok((
                    d.wire.frame(command, Duration::from_secs(30))?,
                    abort,
                    refusal,
                ))
            })??;
            if let Some(token) = refusal {
                let deadline = frame.deadline;
                {
                    let exchange = lease.exchange(frame);
                    tokio::pin!(exchange);
                    tokio::select! {
                        biased;
                        result = &mut exchange => result?,
                        _ = writer_check.notified() => {},
                    }
                }
                lease.refuse_reverse(token, deadline).await?;
                lease
                    .wait_for(|state| {
                        state
                            .run
                            .current
                            .as_ref()?
                            .stop
                            .as_ref()
                            .filter(|stop| stop.key == key && stop.acknowledged)
                            .map(|_| ())
                    })
                    .await?;
            } else {
                lease.exchange(frame).await?;
            }
            if abort {
                let frame = lease.transition(|d| {
                    d.wire
                        .frame(RpcCommand::GetState { id: None }, Duration::from_secs(30))
                })??;
                lease.exchange(frame).await?;
            }
            lease
                .wait_for(|state| {
                    state
                        .run
                        .current
                        .as_ref()
                        .filter(|run| {
                            run.key.run == key.run
                                && run
                                    .stop
                                    .as_ref()
                                    .is_some_and(|stop| stop.key == key && stop.verified)
                                && (run.ended.is_some()
                                    || run.response == Some(Admission::Rejected))
                        })
                        .map(|_| ())
                })
                .await
        }
        .await;
        match result {
            Ok(()) => lease.finish(Fact::evidence(RuntimeEventKind::NativeControlFinished)),
            Err(error) => lease.fail(error),
        }
    })
}

fn stop_response(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Stop(state, compact, _) = d.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    let record = record.ok_or_else(uncertain)?;
    if compact.permits_stop(step.key) {
        return compact::stop_response(compact, &d.wire.session, step, record);
    }
    let run = state
        .current
        .as_mut()
        .filter(|run| run.key.run == step.key.run && run.session == d.wire.session)
        .ok_or_else(uncertain)?;
    let stop = run
        .stop
        .as_mut()
        .filter(|stop| stop.key == step.key)
        .ok_or_else(uncertain)?;
    match (
        step.number,
        record.string("command"),
        record.bool("success"),
    ) {
        (1, Some("abort"), Some(true)) if stop.abort => stop.acknowledged = true,
        (step, Some("get_state"), Some(true))
            if step == if stop.abort { 2 } else { 1 }
                && current_state(record, &run.session).is_some_and(route::native_idle) =>
        {
            stop.verified = true
        }
        _ => return Err(uncertain()),
    }
    Ok(vec![Effect::Prove(step)])
}
