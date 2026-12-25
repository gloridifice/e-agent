use e_runtime::mcp::{McpEvent, McpOperation, McpPatch, McpSnapshot};
use serde::Deserialize;
use serde_json::json;

use super::*;
use crate::protocol::{ExtensionUiResponse, MCP_SIGN_IN_INPUT, MCP_SIGN_IN_NOTICE};

pub(super) use crate::protocol::MCP_GET as GET;
pub(super) use crate::protocol::MCP_OPEN as OPEN;
pub(super) use crate::protocol::MCP_SAVE as SAVE;
const ACTION_TIMEOUT: Duration = Duration::from_secs(300);
const EXCHANGE_TIMEOUT: Duration = e_agent_kernel::timing::CONTROL_TIMEOUT;
pub(super) const CATALOG: Handler<Pi, McpGet> = Handler {
    start: get,
    register: |hooks| {
        hooks.handle(Selector::McpControl, control);
        hooks.response(route::response);
    },
};
pub(super) const STORE: Handler<Pi, McpSave> = Handler {
    start: save,
    register: |hooks| hooks.response(route::response),
};
pub(super) const ACTION: Handler<Pi, McpAction> = Handler {
    start: action,
    register: |hooks| {
        hooks.handle(Selector::McpUi, oauth_input);
        hooks.handle(Selector::McpUrl, oauth_url);
        hooks.response(route::response);
        hooks.on_timeout(expiration);
    },
};
pub(super) const CONTINUE: Handler<Pi, Continuation> = Handler {
    start: continuation,
    register: |hooks| {
        hooks.response(route::response);
        hooks.on_timeout(expiration);
    },
};

#[derive(Default)]
pub(super) struct State {
    pub available: bool,
    pending: Option<Pending>,
    status: Option<(Vec<String>, String)>,
    action: Option<Action>,
    browser: Option<Pending>,
    retired: std::collections::VecDeque<DecisionKey>,
}
struct Pending {
    id: String,
    kind: &'static str,
    reply: Option<Control>,
}
struct Action {
    owner: Attempt,
    id: String,
    server: String,
    operation: McpOperation,
    prompt: Option<String>,
    url: Option<String>,
    expires: Instant,
    answer: Option<Attempt>,
    answer_written: bool,
    browser: Option<Attempt>,
    result: Option<bool>,
    completed: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Control {
    protocol: u64,
    id: String,
    session_id: String,
    kind: String,
    success: bool,
    #[serde(default)]
    saved: bool,
    snapshot: Option<McpSnapshot>,
}

impl State {
    pub fn new(commands: &[Value], parent: bool) -> Self {
        Self {
            available: parent
                && ["mcp", GET, SAVE, OPEN, crate::adapter::RELOAD_COMMAND]
                    .iter()
                    .all(|name| refresh::command(commands, name)),
            ..Self::default()
        }
    }

    pub fn tracks(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| {
            self.action.as_ref().and_then(|a| a.prompt.as_deref()) == Some(id)
                || self.retired.iter().any(|key| key.request == id)
        })
    }

    pub fn matches(&self, key: &DecisionKey) -> bool {
        self.action.as_ref().is_some_and(|a| {
            a.owner == key.owner
                && a.operation == McpOperation::Login
                && a.awaiting_decision()
                && match key.kind {
                    DecisionKind::Mcp => a.prompt.as_deref() == Some(&key.request),
                    DecisionKind::McpOpenUrl => a.id == key.request && a.url.is_some(),
                    _ => false,
                }
        })
    }
    pub fn permits(&self, key: Attempt) -> bool {
        self.action.as_ref().is_some_and(|a| {
            a.awaiting_decision()
                && (a.answer == Some(key) && a.prompt.is_some()
                    || a.browser == Some(key) && a.url.is_some())
        })
    }
    pub fn written(
        &mut self,
        key: &DecisionKey,
    ) -> Result<Vec<e_runtime::agent::InteractionEvent>> {
        if let Some(action) = self.action.as_mut().filter(|a| {
            key.kind == DecisionKind::Mcp
                && a.owner == key.owner
                && a.prompt.as_deref() == Some(&key.request)
        }) {
            action.answer_written = true;
        } else if let Some(index) = self.retired.iter().position(|retired| retired == key) {
            self.retired.remove(index);
        } else {
            return Err(uncertain());
        }
        Ok(vec![])
    }
    pub fn closing(&mut self, owner: Attempt, record: &RpcRecord) -> Effects {
        let Some(action) = self
            .action
            .as_mut()
            .filter(|a| a.owner == owner && record.string("command") == Some("prompt"))
        else {
            return vec![];
        };
        action.completed = true;
        let mut effects = Vec::new();
        if let Some(prompt) = action.prompt.take() {
            let key = action.key(DecisionKind::Mcp, prompt);
            if action.answer.is_some() && !action.answer_written {
                if self.retired.len() >= e_runtime::CONTROL_CAPACITY {
                    self.retired.pop_front();
                }
                self.retired.push_back(key.clone());
            }
            effects.push(Effect::Close(key));
        }
        if action.operation == McpOperation::Login {
            action.url = None;
            effects.push(Effect::Close(
                action.key(DecisionKind::McpOpenUrl, action.id.clone()),
            ));
        }
        effects
    }

    /// Native textual notices are evidence only under the exact current control. Do not forward URLs or native errors as transcript messages.
    pub fn notice(&mut self, record: &RpcRecord) -> bool {
        let Some(message) = record
            .string("message")
            .filter(|text| record.string("method") == Some("notify") && text.len() <= 16 * 1024)
        else {
            return false;
        };
        if let Some((names, status)) = &mut self.status {
            let lines = message
                .lines()
                .filter(|line| {
                    line.split_once(": ").is_some_and(|(name, value)| {
                        names.iter().any(|n| n == name) && status_value(value).is_some()
                    })
                })
                .collect::<Vec<_>>();
            if !lines.is_empty() || message.starts_with("No MCP servers configured.") {
                *status = lines.join("\n");
                return true;
            }
        }
        let Some(a) = &mut self.action else {
            return false;
        };
        let name = &a.server;
        let success = match a.operation {
            McpOperation::Login => {
                message.starts_with(&format!("Signed in to MCP server \"{name}\" ("))
            }
            McpOperation::Logout => {
                message == format!("Signed out of MCP server \"{name}\".")
                    || message == format!("No stored credentials for MCP server \"{name}\".")
            }
            McpOperation::Reconnect => {
                message.starts_with(&format!("Reconnected to MCP server \"{name}\" ("))
            }
        };
        if success {
            a.result = Some(true);
            return true;
        }
        if message == "Sign-in cancelled." || record.string("notifyType") == Some("error") {
            a.result = Some(false);
            return true;
        }
        false
    }
}
impl Action {
    fn key(&self, kind: DecisionKind, request: String) -> DecisionKey {
        DecisionKey {
            owner: self.owner,
            kind,
            request,
        }
    }

    fn awaiting_login(&self, view: &View<'_, Pi>) -> bool {
        self.operation == McpOperation::Login
            && self.awaiting_decision()
            && view.committed(self.owner)
    }

    fn awaiting_decision(&self) -> bool {
        !self.completed
            && !self.answer_written
            && self.result.is_none()
            && self.expires > Instant::now()
    }
}
fn valid_url(url: &str) -> bool {
    url.len() <= 4096
        && ["https://", "http://"].iter().any(|prefix| {
            url.strip_prefix(prefix).is_some_and(|rest| {
                !rest.is_empty()
                    && !rest.split('/').next().unwrap_or_default().contains('@')
                    && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
            })
        })
}
fn status_value(value: &str) -> Option<&'static str> {
    let (state, exposure) = value.rsplit_once(" (")?;
    if !matches!(exposure, "codemode)" | "deferred)" | "direct)" | "hidden)") {
        return None;
    }
    let state = state.split(',').next()?;
    match state {
        "connected" => Some("connected"),
        "starting" => Some("starting"),
        "disabled" => Some("disabled"),
        "disconnected" => Some("disconnected"),
        "failed" => Some("failed"),
        text if text.starts_with("needs sign-in") => Some("needs sign-in"),
        _ => None,
    }
}

fn control(d: super::Domain<'_>, _: &View<'_, Pi>, record: Option<&RpcRecord>) -> Result<Effects> {
    let record = record.ok_or_else(uncertain)?;
    let text = record
        .string("statusText")
        .filter(|text| text.len() <= 256 * 1024)
        .ok_or_else(uncertain)?;
    let control = serde_json::from_str::<Control>(text).map_err(|_| uncertain())?;
    let session = d.wire.session.clone();
    let d = route::route_domain(d)?;
    let pending = if control.kind == "open" {
        &mut d.mcp.browser
    } else {
        &mut d.mcp.pending
    };
    if let Some(p) = pending.as_mut().filter(|p| {
        p.id == control.id
            && p.kind == control.kind
            && control.session_id == session
            && control.protocol == 1
    }) {
        if p.reply.replace(control).is_some() {
            return Err(uncertain());
        }
    }
    Ok(vec![])
}

fn oauth_input(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let d = route::route_domain(d)?;
    let record = record.ok_or_else(uncertain)?;
    let id = record
        .string("id")
        .filter(|id| reverse::identity(id))
        .ok_or_else(uncertain)?;
    if d.mcp
        .action
        .as_ref()
        .is_some_and(|a| a.prompt.as_deref() == Some(id))
        || d.mcp.retired.iter().any(|key| key.request == id)
    {
        return Err(uncertain());
    }
    let Some(action) = d.mcp.action.as_mut().filter(|a| a.awaiting_login(view)) else {
        return d.reverse.refuse(record);
    };
    let title = format!("{MCP_SIGN_IN_INPUT}{}\". If the browser cannot reach this machine, paste the URL it was redirected to.", action.server);
    if action.prompt.is_some() || record.string("title") != Some(title.as_str()) {
        return d.reverse.refuse(record);
    }
    action.prompt = Some(id.into());
    Ok(vec![
        Effect::Open(action.key(DecisionKind::Mcp, id.into())),
        Effect::Project(
            action.owner,
            fact(McpEvent::Prompt {
                id: action.id.clone(),
                prompt_id: id.into(),
                message: "Paste the MCP sign-in redirect URL".into(),
            }),
        ),
    ])
}

fn oauth_url(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let d = route::route_domain(d)?;
    let Some(action) = d.mcp.action.as_mut().filter(|a| a.awaiting_login(view)) else {
        return Ok(vec![]);
    };
    let prefix = format!("{MCP_SIGN_IN_NOTICE}{}\" in your browser:\n", action.server);
    let Some(url) = record
        .and_then(|r| r.string("message"))
        .and_then(|msg| msg.strip_prefix(&prefix))
        .filter(|url| valid_url(url))
    else {
        return Ok(vec![]);
    };
    if action.url.is_some() || action.browser.is_some() || action.answer.is_some() {
        return Ok(vec![]);
    }
    action.url = Some(url.to_owned());
    Ok(vec![
        Effect::Open(action.key(DecisionKind::McpOpenUrl, action.id.clone())),
        Effect::Project(
            action.owner,
            fact(McpEvent::Authorization {
                id: action.id.clone(),
                url: url.to_owned(),
            }),
        ),
    ])
}

fn fact(event: McpEvent) -> Fact {
    agent(AgentEvent::Mcp(event))
}
fn finished(id: String, result: Result<()>) -> Fact {
    fact(McpEvent::Finished {
        id,
        error: result.err().map(|e| e.message),
    })
}
fn complete<Q>(lease: OpLease<Pi, Q>, id: String, result: Result<()>) -> Finish {
    match result {
        Err(e) if e.kind == RuntimeErrorKind::Uncertain => route::terminal(lease, Err(e)),
        result => lease.finish(finished(id, result)),
    }
}
async fn exchange<Q>(
    lease: &mut OpLease<Pi, Q>,
    kind: &'static str,
    id: &str,
    args: Value,
) -> Result<Control> {
    if !reverse::identity(id) || id.len() > 128 {
        return Err(stale());
    }
    let session = lease.transition(|d| d.wire.session.clone())?;
    let mut args = args;
    args["id"] = json!(id);
    args["sessionId"] = json!(session);
    let deadline = lease.transition(|d| {
        let state = route::route_domain(d)?.mcp;
        if !state.available {
            return Err(rejected("Native Pi MCP controls are unavailable"));
        }
        let now = Instant::now();
        let mut deadline = now + EXCHANGE_TIMEOUT;
        let pending = if kind == "open" {
            deadline = deadline.min(state.action.as_ref().ok_or_else(stale)?.expires);
            &mut state.browser
        } else {
            &mut state.pending
        };
        if kind != "open" && pending.is_some() {
            return Err(uncertain());
        }
        *pending = Some(Pending {
            id: id.to_owned(),
            kind,
            reply: None,
        });
        Ok(deadline)
    })??;
    let response = route::call_until(
        lease,
        RpcCommand::Prompt {
            id: None,
            message: format!("/__pie_mcp_{kind}_v1 {args}"),
            streaming_behavior: None,
        },
        deadline.saturating_duration_since(Instant::now()),
    )
    .await;
    let reply = lease.transition(|d| {
        let state = route::route_domain(d)?.mcp;
        Ok::<_, RuntimeError>(
            if kind == "open" {
                state.browser.take()
            } else {
                state.pending.take()
            }
            .and_then(|p| p.reply),
        )
    })??;
    if !handled(&response?) {
        return Err(uncertain());
    }
    reply.ok_or_else(uncertain)
}

async fn snapshot<Q>(lease: &mut OpLease<Pi, Q>, id: &str) -> Result<McpSnapshot> {
    let control = exchange(lease, "get", id, json!({})).await?;
    control
        .snapshot
        .filter(|_| control.success)
        .ok_or_else(|| rejected("Pi could not inspect MCP configuration"))
}

async fn publish<Q>(lease: &mut OpLease<Pi, Q>, id: &str, mut snapshot: McpSnapshot) -> Result<()> {
    let names = snapshot.servers.iter().map(|s| s.name.clone()).collect();
    lease.transition(|d| {
        route::route_domain(d)?.mcp.status = Some((names, String::new()));
        Ok(())
    })??;
    let response = route::call(
        lease,
        RpcCommand::Prompt {
            id: None,
            message: "/mcp".into(),
            streaming_behavior: None,
        },
    )
    .await?;
    let status = lease.transition(|d| {
        route::route_domain(d)?
            .mcp
            .status
            .take()
            .map(|(_, status)| status)
            .ok_or_else(uncertain)
    })??;
    if !handled(&response) {
        return Err(uncertain());
    }
    for (name, value) in status.lines().filter_map(|line| line.split_once(": ")) {
        if let Some(server) = snapshot
            .servers
            .iter_mut()
            .find(|server| server.name == name)
        {
            server.runtime_status = status_value(value).map(str::to_owned);
        }
    }
    let state = route::state(lease).await?;
    if !route::native_idle(&state) {
        return Err(uncertain());
    }
    lease.project(fact(McpEvent::Snapshot {
        id: id.to_owned(),
        snapshot,
    }))?;
    if !status.is_empty() {
        lease.project(fact(McpEvent::Status {
            id: id.to_owned(),
            message: status,
        }))?;
    }
    Ok(())
}

fn get(_: Context<Pi>, mut lease: OpLease<Pi, McpGet>, McpGet(id): McpGet) -> Workflow {
    Box::pin(async move {
        let result = async {
            let data = snapshot(&mut lease, &id).await?;
            publish(&mut lease, &id, data).await
        }
        .await;
        complete(lease, id, result)
    })
}
fn save(
    _: Context<Pi>,
    mut lease: OpLease<Pi, McpSave>,
    McpSave {
        id,
        server,
        revision,
        patch,
    }: McpSave,
) -> Workflow {
    Box::pin(async move {
        let result = async {
            let patch = match patch {
                McpPatch::Enabled(value) => json!({"enabled":value}),
                McpPatch::Exposure(value) => json!({"exposure":value}),
            };
            let saved = exchange(
                &mut lease,
                "save",
                &id,
                json!({"server":server,"revision":revision,"patch":patch}),
            )
            .await?;
            if !saved.saved {
                return Err(rejected("Pi did not save MCP configuration"));
            }
            lease.project(fact(McpEvent::ReloadRequired(true)))?;
            lease.project(fact(McpEvent::Saved {
                message: "MCP settings saved; reloading Pi resources".into(),
            }))?;
            refresh::execute(&mut lease, false).await?;
            let data = snapshot(&mut lease, &id).await?;
            publish(&mut lease, &id, data).await
        }
        .await;
        complete(lease, id, result)
    })
}

fn action(
    _: Context<Pi>,
    mut lease: OpLease<Pi, McpAction>,
    McpAction(id, server, operation): McpAction,
) -> Workflow {
    Box::pin(async move {
        let result = async {
            if server.is_empty()
                || server.len() > 128
                || !server
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(stale());
            }
            if !snapshot(&mut lease, &id)
                .await?
                .servers
                .iter()
                .any(|candidate| candidate.name == server && candidate.enabled)
            {
                return Err(rejected("No enabled Pi MCP server matches the request"));
            }
            let deadline = Instant::now() + ACTION_TIMEOUT;
            lease.transition(|d| {
                route::route_domain(d)?.mcp.action = Some(Action {
                    owner: lease.key(),
                    id: id.clone(),
                    server: server.clone(),
                    operation,
                    prompt: None,
                    url: None,
                    expires: deadline,
                    answer: None,
                    answer_written: false,
                    browser: None,
                    result: None,
                    completed: false,
                });
                Ok(())
            })??;
            let action = match operation {
                McpOperation::Login => "login",
                McpOperation::Logout => "logout",
                McpOperation::Reconnect => "reconnect",
            };
            let response = route::call_until(
                &mut lease,
                RpcCommand::Prompt {
                    id: None,
                    message: format!("/mcp {action} {server}"),
                    streaming_behavior: None,
                },
                deadline.saturating_duration_since(Instant::now()),
            )
            .await?;
            let result = lease.transition(|d| {
                route::route_domain(d)?
                    .mcp
                    .action
                    .take()
                    .map(|a| a.result)
                    .ok_or_else(uncertain)
            })??;
            if !handled(&response) {
                return Err(uncertain());
            }
            let data = snapshot(&mut lease, &id).await?;
            publish(&mut lease, &id, data).await?;
            if result == Some(true) {
                Ok(())
            } else {
                Err(rejected("Pi did not confirm the requested MCP action"))
            }
        }
        .await;
        complete(lease, id, result)
    })
}

fn continuation(
    _: Context<Pi>,
    mut lease: OpLease<Pi, Continuation>,
    continuation: Continuation,
) -> Workflow {
    Box::pin(async move {
        let key = match lease.decision() {
            Ok(key) => key,
            Err(error) => return lease.fail(error),
        };
        let pending = lease.transition(|d| {
            let d = route::route_domain(d)?;
            if !d.mcp.matches(&key) {
                return Err(stale());
            }
            let action = d.mcp.action.as_mut().ok_or_else(stale)?;
            let attempt = lease.key();
            let response = match &continuation {
                Continuation::OpenUrl(id, url)
                    if key.kind == DecisionKind::McpOpenUrl
                        && *id == action.id
                        && action.url.as_ref() == Some(url) =>
                {
                    None
                }
                Continuation::Reply(id, prompt, url)
                    if key.kind == DecisionKind::Mcp
                        && *id == action.id
                        && action.prompt.as_ref() == Some(prompt)
                        && valid_url(url) =>
                {
                    Some(reverse::encode(
                        prompt.clone(),
                        ExtensionUiResponse::Value { value: url.clone() },
                    )?)
                }
                Continuation::Cancel(id) if key.kind == DecisionKind::Mcp && *id == action.id => {
                    Some(reverse::encode(
                        action.prompt.clone().ok_or_else(stale)?,
                        ExtensionUiResponse::Cancelled { cancelled: true },
                    )?)
                }
                _ => return Err(stale()),
            };
            if response.is_some() {
                action.answer = Some(attempt);
            } else {
                action.browser = Some(attempt);
            }
            Ok((
                response,
                action.expires.min(Instant::now() + Duration::from_secs(10)),
            ))
        });
        match pending.and_then(|p| p) {
            Ok((Some(bytes), deadline)) => lease.reply_once(bytes, deadline).await,
            Ok((None, _)) => {
                let Continuation::OpenUrl(id, url) = continuation else {
                    return lease.fail(stale());
                };
                let browser_id = format!("open-{}", lease.key().operation.0);
                let result = exchange(&mut lease, "open", &browser_id, json!({"url": url}))
                    .await
                    .map(|opened| {
                        fact(McpEvent::Notice {
                            id,
                            message: if opened.success {
                                "Browser launch requested."
                            } else {
                                "Unable to open the browser."
                            }
                            .into(),
                        })
                    });
                route::terminal(lease, result)
            }
            Err(error) => lease.fail(error),
        }
    })
}
