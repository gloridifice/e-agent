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
pub(super) const INTERRUPT: Handler<Pi, Interrupt> = Handler {
    start: interrupt,
    register: |hooks| {
        hooks.response(stop_response);
    },
};

pub(super) struct State {
    current: Option<Run>,
    allowed_commands: HashSet<String>,
    bridge: bool,
    callbacks: HashSet<String>,
}

pub(super) struct Domain<'a> {
    pub run: &'a mut State,
    pub projector: &'a mut PiAdapter,
    pub review: &'a mut review::State,
    pub reverse: &'a mut reverse::State,
    pub steering: &'a steering::State,
}

struct Run {
    key: Attempt,
    session: String,
    display_session: String,
    request: String,
    record: Option<u64>,
    text: String,
    command: bool,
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
}

struct Stop {
    key: Attempt,
    verified: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Started,
    Local,
    Rejected,
}

impl State {
    pub fn new(allowed_commands: HashSet<String>, bridge: bool) -> Self {
        Self {
            current: None,
            allowed_commands,
            bridge,
            callbacks: HashSet::new(),
        }
    }
    pub fn permits(&self, key: Attempt, session: &str) -> bool {
        self.current
            .as_ref()
            .is_some_and(|run| run.key == key && run.session == session && run.stop.is_none())
    }
    pub fn permits_stop(&self, key: Attempt, session: &str, step: u64) -> bool {
        self.current.as_ref().is_some_and(|run| {
            run.session == session
                && run.stop.as_ref().is_some_and(|stop| stop.key == key)
                && (step != 1 || run.ended.is_none())
        })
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
    hooks.handle(Selector::CallbackMessage, callback_message);
    hooks.handle(Selector::Run, run_notice);
    hooks.handle(Selector::Stream, stream);
    hooks.handle(Selector::ToolRequest, tool_request);
    hooks.handle(Selector::ExtensionRequest, extension_request);
    hooks.handle(Selector::Ignored, ignore);
    hooks.response(response);
    hooks.observe(settlement_observer);
    transfer_hooks(hooks);
}

fn register_command(hooks: &mut Hooks<Pi>) {
    hooks.response(response);
}

fn ignore(_: super::Domain<'_>, _: &View<'_, Pi>, _: Option<&RpcRecord>) -> Result<Effects> {
    Ok(Vec::new())
}

fn prompt(_: Context<Pi>, lease: OpLease<Pi, Prompt>, Prompt(input): Prompt) -> Workflow {
    Box::pin(async move {
        let Some(text) = input
            .plain_text()
            .filter(|text| !text.trim().is_empty() && !text.trim_start().starts_with(['/', '!']))
        else {
            return lease.fail(rejected(
                "Pi dispatch requires ordinary text; use the qualified command path for controls",
            ));
        };
        start(lease, text.to_owned(), false).await
    })
}

fn command(
    _: Context<Pi>,
    lease: OpLease<Pi, Command>,
    Command { line, images }: Command,
) -> Workflow {
    Box::pin(async move {
        if !images.is_empty() || command_name(&line).is_none() {
            return lease.fail(stale());
        }
        start(lease, line, true).await
    })
}

fn command_name(line: &str) -> Option<&str> {
    line.strip_prefix('/')?.split(' ').next().filter(|name| {
        !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

async fn start<Q>(mut lease: OpLease<Pi, Q>, text: String, command: bool) -> Finish {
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
            session: d.wire.session.clone(),
            display_session,
            request: frame.rpc.as_ref().ok_or_else(stale)?.wire_id.clone(),
            record,
            text,
            command,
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
        Ok(Some(Admission::Started)) => lease.handoff(),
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
        Some("get_state") if run.response == Some(Admission::Local) => {
            let data = current_state(record, &run.session)
                .filter(|data| route::native_idle(data))
                .ok_or_else(uncertain)?;
            run.local_fence = true;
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
            if !matches_echo(message, &run.text) {
                return Err(uncertain());
            }
            run.echo = true;
            effects.push(Effect::Admit(run.key));
            effects.push(Effect::ForegroundDeadline(
                view.step(run.key).ok_or_else(uncertain)?,
                None,
            ));
            effects.push(Effect::Project(run.key, run.admission(true)));
            if let Some(timestamp) = message["timestamp"].as_u64() {
                effects.push(Effect::Project(
                    run.key,
                    Fact::evidence(RuntimeEventKind::NativeInputAnchor(format!(
                        "pi:{timestamp}"
                    ))),
                ));
            }
            effects.extend(project(domain.projector, run.key, record)?);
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
                .is_some_and(|message| matches_echo(message, &run.text)) =>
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
            callback.valid(&state.wire.session) && !state.run.callbacks.contains(&callback.receipt)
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
    if domain.run.callbacks.contains(&callback.receipt) {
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
        session: d.wire.session.clone(),
        display_session: String::new(),
        request: String::new(),
        record: None,
        text: String::new(),
        command: false,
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
    });
    Ok(vec![])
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
    if domain.run.callbacks.contains(&callback.receipt) || record.kind != "message_end" {
        return Ok(vec![]);
    }
    let run = owned_run(domain.run, view)?;
    if run.ended.is_some()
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
    if original && domain.steering.available() {
        effects.push(Effect::Ready(key, Condition::Steering, true));
    }
    Ok(effects)
}

fn matches_echo(message: &Value, expected: &str) -> bool {
    if message["role"] != "user" {
        return false;
    }
    if let Some(text) = message["content"].as_str() {
        return text == expected;
    }
    matches!(message["content"].as_array().map(Vec::as_slice), Some([part])
        if part["type"] == "text" && part["text"] == expected)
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
    let passive = matches!(
        record.kind.as_str(),
        "extension_ui_request" | "queue_update"
    );
    let Ok(run) = owned_run(domain.run, view) else {
        return if passive {
            Ok(vec![])
        } else {
            Err(uncertain())
        };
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
    .filter(|value| !value.is_null())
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
                    Fact::evidence(RuntimeEventKind::CapturedTool {
                        record,
                        payload: payload.take().unwrap(),
                    })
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
    let Ok(run) = owned_run(domain.run, view) else {
        return domain.reverse.refuse(record);
    };
    if !run.started
        || view.stopping()
        || run.ended.is_some()
        || run.command
        || domain.review.tracks(record.string("id"))
    {
        return domain.reverse.refuse(record);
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

fn settlement_observer(
    state: &super::State,
    view: &View<'_, Pi>,
    _: &RpcRecord,
) -> Result<Effects> {
    let Some(key) = view.active(Slot::Prompt).next() else {
        return Ok(vec![]);
    };
    let Some(run) = &state.run.current else {
        return Ok(vec![]);
    };
    if run.key != key {
        return Ok(vec![]);
    }
    let mut effects = Vec::new();
    run.terminal(view, &state.steering, &mut effects)?;
    Ok(effects)
}

impl Run {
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
        if stop.is_some() && !stopped
            || self.response.is_none()
            || !steering.linked_ready(view, self.key)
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
                                && (run.started || run.response == Some(Admission::Started))
                        })
                        .map(|_| ())
                })
                .await?;
            let frame = lease.transition(|d| {
                let DomainState::Stop(state, _) = d.feature else {
                    return Err(stale());
                };
                let run = state
                    .current
                    .as_mut()
                    .filter(|run| run.key.run == key.run && run.session == d.wire.session)
                    .ok_or_else(stale)?;
                run.stop = Some(Stop {
                    key,
                    verified: false,
                });
                d.wire
                    .frame(RpcCommand::Abort { id: None }, Duration::from_secs(30))
            })??;
            lease.exchange(frame).await?;
            let frame = lease.transition(|d| {
                d.wire
                    .frame(RpcCommand::GetState { id: None }, Duration::from_secs(30))
            })??;
            lease.exchange(frame).await?;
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
    let DomainState::Stop(state, compact) = d.feature else {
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
        (1, Some("abort"), Some(true)) => {}
        (2, Some("get_state"), Some(true))
            if current_state(record, &run.session).is_some_and(route::native_idle) =>
        {
            stop.verified = true
        }
        _ => return Err(uncertain()),
    }
    Ok(vec![Effect::Prove(step)])
}
