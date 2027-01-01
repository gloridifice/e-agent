mod mcp;
pub(crate) mod stdio;

use std::{io, time::Duration};

use super::{Catalog, Targets, LIMITS};

use crate::{
    backends::pi::process::{PiAppBridge, PiTool},
    storage::{RunId, TaskId},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const HEADER_LIMIT: usize = 4096;
// Eight 16 KiB prompts can expand sixfold when escaped as JSON.
const BODY_LIMIT: usize = 1024 * 1024;
const IO_LIMIT: Duration = Duration::from_secs(5);
const CONNECTIONS: usize = 8 + 2 * crate::storage::COMMAND_LIMIT as usize;

fn limit<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<e_runtime::ExecutionBoundary, D::Error> {
    let name = String::deserialize(de)?;
    LIMITS
        .into_iter()
        .find_map(|(key, value)| (name == key).then_some(value))
        .ok_or_else(|| serde::de::Error::custom("execution must be read_only or workspace_write"))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChildArgs {
    pub agent: String,
    #[serde(
        default,
        deserialize_with = "limit",
        serialize_with = "serialize_limit"
    )]
    pub execution: e_runtime::ExecutionBoundary,
    pub prompt: String,
    pub label: Option<String>,
    pub cwd: Option<String>,
    pub worktree: Option<String>,
    #[serde(default, deserialize_with = "supplied")]
    pub profile: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

fn serialize_limit<S: serde::Serializer>(
    value: &e_runtime::ExecutionBoundary,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    LIMITS
        .into_iter()
        .find_map(|(name, limit)| (*value == limit).then_some(name))
        .serialize(serializer)
}

#[derive(Deserialize)]
pub(super) struct Call {
    pub session_id: String,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HelpQuery {
    pub name: String,
    #[serde(
        default,
        deserialize_with = "supplied",
        skip_serializing_if = "Option::is_none"
    )]
    pub operation: Option<String>,
}

#[derive(Deserialize)]
#[serde(try_from = "Value")]
pub enum HelpRequest {
    Single(HelpQuery),
    Batch(Vec<HelpQuery>),
}

impl HelpRequest {
    pub(crate) fn queries(&self) -> &[HelpQuery] {
        match self {
            Self::Single(query) => std::slice::from_ref(query),
            Self::Batch(queries) => queries,
        }
    }
}

impl TryFrom<Value> for HelpRequest {
    type Error = &'static str;

    fn try_from(mut args: Value) -> Result<Self, Self::Error> {
        const INVALID: &str = "Provide name and optional operation, or a nonempty tools array";
        let query = |value: Value| {
            if !value.is_object() {
                return Err(INVALID);
            }
            let item: HelpQuery = serde_json::from_value(value).map_err(|_| INVALID)?;
            if item.name.is_empty() || item.operation.as_deref() == Some("") {
                return Err(INVALID);
            }
            Ok(item)
        };
        let fields = args.as_object_mut().ok_or(INVALID)?;
        let Some(tools) = fields.remove("tools") else {
            return query(args).map(Self::Single);
        };
        let Value::Array(items) = tools else {
            return Err(INVALID);
        };
        if !fields.is_empty() || items.is_empty() {
            return Err(INVALID);
        }
        items
            .into_iter()
            .map(query)
            .collect::<Result<_, _>>()
            .map(Self::Batch)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    WorkspaceConfigHelp {},
    Svg {},
    ToolHelp(HelpRequest),
    Bot {
        call_id: String,
        request: BotRequest,
    },
    Memory {
        call_id: String,
        request: e_runtime::project_memory::Operation,
    },
    RefreshAliases,
    ResolveModelAlias {
        letter: char,
    },
    SessionList(crate::storage::observation::List),
    SessionWatch {
        conversation_id: crate::storage::ConversationId,
        purpose: String,
    },
    SessionUnwatch {
        watch_id: String,
    },
    SessionWatches {},
    SessionStatus {
        conversation_id: crate::storage::ConversationId,
    },
    SessionSearch {
        conversation_id: crate::storage::ConversationId,
        search: crate::storage::context::Search,
    },
    SessionRead {
        conversation_id: crate::storage::ConversationId,
        read: crate::storage::context::Read,
    },
    HistorySearch(crate::storage::context::Search),
    HistoryRead(crate::storage::context::Read),
    Command {
        command: String,
        cwd: Option<String>,
        timeout: Option<u64>,
        label: Option<String>,
        call_id: String,
    },
    CommandStatus {
        task_id: String,
        offset: Option<u64>,
    },
    CommandCancel {
        task_id: String,
    },
    CommandWatch {
        task_id: String,
    },
    CommandOutput {
        task_id: String,
        output: String,
        #[serde(default)]
        replace: bool,
        finished: bool,
        exit_code: Option<i32>,
    },
    SpawnSession {
        workspace: String,
        agent: Option<String>,
        model: String,
        reasoning_effort: Option<String>,
        title: Option<String>,
        prompt: String,
        call_id: String,
    },
    Delegate {
        agent: String,
        #[serde(default, deserialize_with = "limit")]
        execution: e_runtime::ExecutionBoundary,
        prompt: String,
        label: Option<String>,
        cwd: Option<String>,
        worktree: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        profile: Option<String>,
        model: Option<String>,
        reasoning_effort: Option<String>,
        call_id: String,
    },
    DelegateBatch {
        tasks: Vec<ChildArgs>,
        call_id: String,
    },
    Status {
        task_id: String,
    },
    Cancel {
        task_id: String,
    },
    Receive,
    Receipt {
        task_id: String,
        receipt: String,
    },
}

fn supplied<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum BotRequest {
    Launch {
        agent: String,
        provider: String,
        model: String,
        reasoning_effort: Option<String>,
        workspace: Option<String>,
        work: Option<String>,
        role: Option<String>,
        title: String,
        prompt: String,
    },
    Status {
        task_id: Option<String>,
        conversation: Option<String>,
        work: Option<String>,
        role: Option<String>,
    },
    Takeover {
        conversation: String,
        user_confirmed: bool,
        #[serde(default, deserialize_with = "supplied")]
        task_id: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        dispatch_id: Option<String>,
    },
    Recover {
        conversation: String,
        user_confirmed: bool,
        #[serde(default, deserialize_with = "supplied")]
        task_id: Option<String>,
    },
    FollowUp {
        #[serde(default, deserialize_with = "supplied")]
        task_id: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        management_id: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        dispatch_id: Option<String>,
        prompt: String,
        #[serde(default, deserialize_with = "supplied")]
        agent: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        provider: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        model: Option<String>,
        #[serde(default, deserialize_with = "supplied")]
        reasoning_effort: Option<String>,
    },
    Stop {
        task_id: String,
        #[serde(default, deserialize_with = "supplied")]
        dispatch_id: Option<String>,
    },
}

// Never forward serde diagnostics: even an unknown field name can contain private input.
fn bot_argument_error(args: &Value) -> &'static str {
    match args["operation"].as_str() {
        Some("follow_up") if args.get("work").is_some() || args.get("role").is_some() => {
            e_runtime::bot::FOLLOW_UP_LABEL_ERROR
        }
        Some("takeover") => "takeover requires conversation and user_confirmed: true; include the latest task_id and current dispatch_id when applicable. No prompt.",
        Some("recover") => "recover requires conversation and user_confirmed: true; include the latest task_id if assigned. No prompt.",
        Some("follow_up") => "follow_up requires task_id or management_id and a new prompt; optional dispatch_id and complete agent/provider/model route with authorized reasoning_effort only. Omit unused fields, never send null.",
        Some("launch") => "launch requires agent, provider, model, title and prompt strings; optional reasoning_effort, workspace, work and role only.",
        Some("status") => "status accepts no fields or one filter: task_id, conversation, or work with optional role (strings).",
        Some("stop") => "stop requires task_id and accepts only optional dispatch_id (strings).",
        _ => "Provide operation: launch, status, takeover, recover, follow_up or stop.",
    }
}

pub enum Caller {
    Pi { session_id: String },
    Mcp,
}

pub struct Request {
    pub caller: Caller,
    pub action: Action,
    pub reply: oneshot::Sender<Response>,
}

pub struct Response(u16, Value);

impl Response {
    pub fn ok(body: Value) -> Self {
        Self(200, body)
    }

    pub fn error(code: u16, reason: impl std::fmt::Display) -> Self {
        Self(code, json!({"error": reason.to_string()}))
    }

    pub fn run_pending() -> Self {
        Self(
            403,
            json!({"error": "Application tools require an active parent run", "code": "parent_run_pending"}),
        )
    }
}

pub struct Bridge {
    pub url: String,
    pub mcp_url: String,
    token: String,
    server: JoinHandle<()>,
    requests: mpsc::Receiver<Request>,
    scope: Scope,
    pub(crate) targets: Targets,
    task_epoch: u64,
    inventory: std::sync::Arc<mcp::Inventory>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    DefaultRunner,
    SharedMcp(e_runtime::BackendId, bool, bool),
    SharedPi(bool, bool),
}

impl Scope {
    fn catalog(self, pi_runner: bool) -> &'static Catalog {
        match self {
            Self::DefaultRunner => Catalog::runner(pi_runner),
            Self::SharedMcp(backend, bot, memory) => Catalog::parent(backend, bot, memory),
            Self::SharedPi(bot, memory) => Catalog::parent(e_runtime::BackendId::Pi, bot, memory),
        }
    }

    fn bot(self) -> bool {
        matches!(self, Self::SharedMcp(_, true, _) | Self::SharedPi(true, _))
    }
}

impl Bridge {
    pub async fn start() -> io::Result<Self> {
        Self::open(Scope::DefaultRunner).await
    }

    pub(crate) async fn shared_mcp(
        backend: e_runtime::BackendId,
        bot: bool,
        memory: bool,
    ) -> io::Result<Self> {
        use e_runtime::BackendId::*;
        if !matches!(backend, Codex | Antigravity | Omp | Dsh | Claude | Cursor) {
            return Err(io::Error::other("No qualified application MCP transport"));
        }
        Self::open(Scope::SharedMcp(backend, bot, memory)).await
    }

    pub(crate) fn owns_mcp(&self, backend: e_runtime::BackendId) -> bool {
        matches!(self.scope, Scope::SharedMcp(owner, _, _) if owner == backend)
    }

    pub(crate) async fn shared_pi(bot: bool, memory: bool) -> io::Result<Self> {
        Self::open(Scope::SharedPi(bot, memory)).await
    }

    pub(crate) fn has_memory(&self) -> bool {
        matches!(
            self.scope,
            Scope::SharedPi(_, true) | Scope::SharedMcp(_, _, true)
        )
    }

    async fn open(scope: Scope) -> io::Result<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret)
            .map_err(|_| io::Error::other("Could not generate Pi bridge token"))?;
        let token: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
        // A persisted binding may resume after the IPC actor's counters reset.
        let task_epoch =
            (u64::from_le_bytes(secret[..8].try_into().unwrap()) & ((1 << 62) - 1)) | (1 << 62);
        let (send, requests) = mpsc::channel(CONNECTIONS);
        let auth = format!("Bearer {token}");
        let targets = Targets;
        let inventory = std::sync::Arc::new(mcp::Inventory::default());
        let observed = inventory.clone();
        let server = tokio::spawn(async move {
            let mut sockets = JoinSet::new();
            loop {
                tokio::select! {
                    result = listener.accept(), if sockets.len() < CONNECTIONS => {
                        let Ok((socket, _)) = result else { break };
                        sockets.spawn(serve(socket, send.clone(), auth.clone(), scope, observed.clone()));
                    }
                    _ = sockets.join_next(), if !sockets.is_empty() => {}
                }
            }
        });
        Ok(Self {
            url: format!("http://{address}/tasks"),
            mcp_url: format!("http://{address}/mcp"),
            token,
            server,
            requests,
            scope,
            targets,
            task_epoch,
            inventory,
        })
    }

    pub(crate) fn listed(&self) -> bool {
        self.inventory.confirmed()
    }

    pub(crate) fn tool_names(&self) -> impl Iterator<Item = String> {
        self.catalog()
            .tools()
            .iter()
            .map(|tool| tool.name.to_owned())
    }

    pub(crate) fn catalog(&self) -> &'static Catalog {
        self.scope.catalog(false)
    }

    pub(crate) fn task_epoch(&self) -> u64 {
        self.task_epoch
    }

    pub fn host_mcp(&self) -> e_runtime::HostMcpServer {
        e_runtime::HostMcpServer {
            name: "e-agent".into(),
            url: self.mcp_url.clone(),
            bearer_token: self.token.clone(),
        }
    }

    pub fn pi_launch(&self) -> PiAppBridge {
        let tools = self
            .scope
            .catalog(true)
            .tools()
            .iter()
            .map(|tool| PiTool {
                name: tool.name,
                description: tool.summary,
                parameters: tool.input_schema(),
                action: tool.action(),
            })
            .collect();
        PiAppBridge::new(
            self.url.clone(),
            self.token.clone(),
            matches!(self.scope, Scope::SharedPi(..)),
            tools,
        )
    }

    pub async fn recv(&mut self) -> Request {
        match self.requests.recv().await {
            Some(request) => request,
            None => std::future::pending().await,
        }
    }

    pub fn task_id(&self, run: &RunId, caller: &Caller, call_id: &str) -> anyhow::Result<TaskId> {
        self.scoped_id(run.as_str(), caller, call_id)
    }

    pub(crate) fn batch_member_id(
        batch: &TaskId,
        position: usize,
        args: &ChildArgs,
    ) -> anyhow::Result<TaskId> {
        let mut digest = Sha256::new();
        digest.update(batch.as_str().as_bytes());
        digest.update(position.to_le_bytes());
        digest.update(serde_json::to_vec(args)?);
        let id: String = digest.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(TaskId::parse(&id)?)
    }

    pub(crate) fn scoped_id(
        &self,
        scope: &str,
        caller: &Caller,
        call_id: &str,
    ) -> anyhow::Result<TaskId> {
        anyhow::ensure!(
            !call_id.is_empty() && call_id.len() <= 512,
            "Invalid application tool call identity"
        );
        let mut hash = Sha256::new();
        hash.update(self.token.as_bytes());
        hash.update(scope.as_bytes());
        hash.update(match caller {
            Caller::Pi { .. } => [0],
            Caller::Mcp => [1],
        });
        hash.update(call_id.as_bytes());
        let digest: String = hash.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(TaskId::parse(&digest)?)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn serve(
    mut socket: TcpStream,
    send: mpsc::Sender<Request>,
    auth: String,
    scope: Scope,
    inventory: std::sync::Arc<mcp::Inventory>,
) {
    let response = match timeout(IO_LIMIT, parse(&mut socket, &auth)).await {
        Ok(Ok((Route::Tasks, _)))
            if !matches!(scope, Scope::DefaultRunner | Scope::SharedPi(..)) =>
        {
            Response::error(403, "The companion route is available only to Pi parents")
        }
        Ok(Ok((Route::Tasks, body))) => match serde_json::from_slice::<Call>(&body) {
            Ok(Call {
                action: Action::Bot { .. },
                ..
            }) if !scope.bot() => Response::error(403, "Workspace Bot required"),
            Ok(Call {
                action: Action::Memory { .. },
                ..
            }) if scope.catalog(true).find("e_memory").is_none() => {
                Response::error(403, "Project memory is not registered")
            }
            Ok(Call {
                action: Action::ResolveModelAlias { .. },
                ..
            }) => Response::error(403, "Use the native companion alias lookup"),
            Ok(Call {
                action:
                    Action::ToolHelp(_)
                    | Action::DelegateBatch { .. }
                    | Action::WorkspaceConfigHelp {}
                    | Action::Svg {}
                    | Action::HistorySearch(_)
                    | Action::HistoryRead(_)
                    | Action::SessionList(_)
                    | Action::SessionStatus { .. }
                    | Action::SessionWatch { .. }
                    | Action::SessionUnwatch { .. }
                    | Action::SessionWatches { .. }
                    | Action::SessionSearch { .. }
                    | Action::SessionRead { .. },
                ..
            }) if !matches!(scope, Scope::SharedPi(..)) => {
                Response::error(403, "This tool requires a shared conversation binding")
            }
            Ok(Call { session_id, action }) => {
                match dispatch(&mut socket, &send, Caller::Pi { session_id }, action).await {
                    Some(response) => response,
                    None => return,
                }
            }
            Err(_) => {
                let reason = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .filter(|v| scope.bot() && v["action"] == "bot")
                    .map(|v| bot_argument_error(&v["request"]))
                    .unwrap_or("Invalid bridge request");
                Response::error(400, reason)
            }
        },
        Ok(Ok((Route::Mcp, _))) if matches!(scope, Scope::SharedPi(..)) => {
            Response::error(403, "MCP is not registered for shared Pi parents")
        }
        Ok(Ok((Route::Mcp, body))) => {
            match mcp::request(&mut socket, &send, &body, scope.catalog(false), &inventory).await {
                Some(response) => response,
                None => return,
            }
        }
        Ok(Err(code)) => Response::error(
            code,
            match code {
                401 => "Bearer token missing or invalid",
                413 => "Bridge request too large",
                _ => "Invalid bridge request",
            },
        ),
        Err(_) => return,
    };
    let body = if response.0 == 202 {
        String::new()
    } else {
        response.1.to_string()
    };
    let reason = match response.0 {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        _ => "Service Unavailable",
    };
    let extra = match response.0 {
        401 => "WWW-Authenticate: Bearer\r\n",
        405 => "Allow: POST\r\n",
        _ => "",
    };
    let head = format!("HTTP/1.1 {} {reason}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n", response.0, body.len());
    let _ = timeout(IO_LIMIT, async {
        socket.write_all(head.as_bytes()).await?;
        socket.write_all(body.as_bytes()).await
    })
    .await;
}

async fn dispatch(
    socket: &mut TcpStream,
    send: &mpsc::Sender<Request>,
    caller: Caller,
    action: Action,
) -> Option<Response> {
    let (reply, result) = oneshot::channel();
    if send
        .try_send(Request {
            caller,
            action,
            reply,
        })
        .is_err()
    {
        return Some(Response::error(503, "Application bridge unavailable"));
    }
    let mut extra = [0];
    tokio::select! {
        response = result => Some(response.unwrap_or_else(|_| Response::error(403, "Parent binding is no longer active"))),
        _ = socket.read(&mut extra) => None,
    }
}

#[derive(Clone, Copy)]
enum Route {
    Tasks,
    Mcp,
}

async fn parse(socket: &mut TcpStream, auth: &str) -> Result<(Route, Vec<u8>), u16> {
    let mut buffer = Vec::new();
    let mut chunk = [0; 1024];
    let end = loop {
        let n = socket.read(&mut chunk).await.map_err(|_| 400u16)?;
        if n == 0 {
            return Err(400);
        }
        let from = buffer.len().saturating_sub(3);
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(end) = buffer[from..]
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
        {
            break from + end + 4;
        }
        if buffer.len() >= HEADER_LIMIT {
            return Err(413);
        }
    };
    if end > HEADER_LIMIT {
        return Err(413);
    }
    let header = std::str::from_utf8(&buffer[..end - 4]).map_err(|_| 400u16)?;
    let mut lines = header.split("\r\n");
    let request_line = lines.next().ok_or(400u16)?;
    let mut bearer = None;
    let mut length = None;
    let mut origin = false;
    let mut transfer_encoding = false;
    for line in lines {
        let (key, value) = line.split_once(':').ok_or(400u16)?;
        if key.eq_ignore_ascii_case("authorization") {
            if bearer.replace(value.trim()).is_some() {
                return Err(401);
            }
        } else if key.eq_ignore_ascii_case("content-length") {
            if length.replace(value.trim()).is_some() {
                return Err(400);
            }
        } else if key.eq_ignore_ascii_case("transfer-encoding") {
            transfer_encoding = true;
        } else if key.eq_ignore_ascii_case("origin") {
            origin = true;
        }
    }
    if bearer != Some(auth) {
        return Err(401);
    }
    if origin {
        return Err(403);
    }
    let route = match request_line {
        "POST /tasks HTTP/1.1" => Route::Tasks,
        "POST /mcp HTTP/1.1" => Route::Mcp,
        "GET /mcp HTTP/1.1" | "DELETE /mcp HTTP/1.1" => return Err(405),
        _ => return Err(400),
    };
    if transfer_encoding {
        return Err(400);
    }
    let length = length.ok_or(400u16)?.parse::<usize>().map_err(|_| 400u16)?;
    if length > BODY_LIMIT {
        return Err(413);
    }
    let read = buffer.len();
    if read > end + length {
        return Err(400);
    }
    buffer.resize(end + length, 0);
    socket
        .read_exact(&mut buffer[read..])
        .await
        .map_err(|_| 400u16)?;
    Ok((route, buffer.split_off(end)))
}
