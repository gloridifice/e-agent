use std::collections::{HashMap, VecDeque};

use e_agent_kernel::timing::startup_budget;
use e_runtime::{
    agent::*, delegation_guidance::codex_additional_context, ApprovalField, ApprovalKey, BackendId,
    Capabilities, LaunchRequest, NativeCompaction, NativeContinuation, OperationId, PromptInput,
    PromptPart, RuntimeError, RuntimeErrorKind::*, RuntimeEventKind, RuntimeEventSender, Support,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::time::{timeout_at, Duration, Instant};

use super::{
    catalog, continuation, history,
    interaction::{self, Kind},
    policy::Sandbox,
    protocol::{
        self, fault, uncertain, Delta, Page, Thread, ThreadReply, ThreadStatus, Turn, TurnReply,
        TurnStatus,
    },
    same_workspace,
    wire::{decode_value, rejection, Frame, Id, Wire, MAX_OUTBOUND_FRAME, RPC_TIMEOUT},
};

pub(super) mod dispatch;

fn compaction_item(item: &Value) -> Option<&str> {
    (item["type"] == "contextCompaction")
        .then(|| item["id"].as_str())
        .flatten()
        .filter(|id| protocol::valid_id(id))
}

const MAX_ITEMS: usize = 512;
const RETIRED_TURNS: usize = 32;
const MAX_BUFFERED_TOOLS: usize = 16;
const TOOL_TAIL_BYTES: usize = 32 * 1024;

struct Actor {
    output: RuntimeEventSender,
    thread: String,
    cwd: String,
    current: Option<ModelSelection>,
    models: Vec<ModelProvider>,
    shared_steering: bool,
    live_turn_policy: bool,
    local_environment: bool,
    sandbox: Option<Sandbox>,
    system_guidance: Vec<String>,
    managed_full: bool,
    command_approvals: bool,
    continuity: Option<continuation::Live>,
    stale: bool,
}

#[derive(Default)]
struct RetryState {
    episode: u64,
    attempt: u64,
    active: bool,
    final_reason: Option<String>,
}

struct Item {
    step: u64,
    state: ItemState,
    tool: Option<e_runtime::tool_observation::ToolInvocation>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemState {
    Observed,
    Started,
    Completed,
}

#[derive(Deserialize)]
struct ThreadRead {
    thread: Thread,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resolved {
    thread_id: String,
    request_id: Id,
}

impl Actor {
    fn new(output: RuntimeEventSender, command_approvals: bool, shared_steering: bool) -> Self {
        Self {
            output,
            thread: String::new(),
            cwd: String::new(),
            current: None,
            models: Vec::new(),
            shared_steering,
            managed_full: false,
            local_environment: false,
            sandbox: None,
            system_guidance: Vec::new(),
            live_turn_policy: false,
            command_approvals,
            continuity: None,
            stale: false,
        }
    }

    fn startup_proof<T>(
        &mut self,
        result: Result<T, continuation::StartError>,
    ) -> Result<T, RuntimeError> {
        match result {
            Ok(value) => Ok(value),
            Err(continuation::StartError::Failed(error)) => Err(error),
            Err(continuation::StartError::Stale) => {
                self.stale = true;
                Err(RuntimeError::new(
                    Rejected,
                    "Codex candidate no longer matches its saved proof",
                ))
            }
        }
    }

    async fn start(
        &mut self,
        wire: &mut Wire,
        launch: &LaunchRequest,
        factory: &crate::CodexFactory,
    ) -> Result<(), RuntimeError> {
        use e_runtime::LaunchPolicy;

        let full_access = launch.policy == LaunchPolicy::FullAccess;
        let shared = factory.shared_context.as_ref();
        let verified_resume = shared.is_some_and(|context| context.expected.is_some());
        if let Some(reference) = launch.continuation.as_ref().filter(|_| verified_resume) {
            wire.guard_resume(
                &reference.resume_ref,
                launch.host_mcp.as_ref().map(|host| host.name.as_str()),
            );
        }
        // Both thread/settings/update and additionalContext require experimentalApi.
        let initialized = wire
            .initialize(self.shared_steering || !launch.system_guidance.is_empty())
            .await?;
        let cwd = launch.cwd.to_str().ok_or_else(|| {
            RuntimeError::new(Rejected, "Codex requires a Unicode workspace path")
        })?;
        let mut params = json!({});
        let mut continuity_profile = None;
        let managed = if launch.execution != e_runtime::ExecutionBoundary::Native {
            let config = wire
                .exchange("config/read", json!({"cwd":cwd,"includeLayers":false}))
                .await?;
            self.sandbox = Some(Sandbox::configure_thread(
                launch.execution,
                cwd,
                &config,
                &mut params,
            )?);
            None
        } else if let LaunchPolicy::Managed(source) = &launch.policy {
            let config = wire
                .exchange("config/read", json!({"cwd":cwd,"includeLayers":false}))
                .await?;
            let requirements = wire
                .exchange("configRequirements/read", Value::Null)
                .await?;
            let level = source.level();
            let policy = super::policy::ManagedPolicy::from_config(
                &config,
                &requirements,
                level == e_runtime::PermissionLevel::Full,
            )?;
            if let Some(context) = shared.filter(|_| {
                launch
                    .initial_route
                    .as_ref()
                    .is_none_or(|route| config["config"]["model_provider"] == route.provider)
            }) {
                continuity_profile = continuation::Profile::identify(
                    wire,
                    &initialized,
                    &config,
                    &requirements,
                    &launch.cwd,
                    context.scope,
                    verified_resume,
                )
                .await?;
            }
            if verified_resume && continuity_profile.is_none() {
                if !wire.guarded_startup_clean() {
                    return Err(uncertain(
                        "Codex candidate emitted work during qualification",
                    ));
                }
                return self.startup_proof(Err(continuation::StartError::Stale));
            }
            Some((policy, level))
        } else {
            None
        };
        if self.sandbox.is_none() {
            if let Some((policy, _)) = &managed {
                policy.configure(&mut params);
            } else if full_access {
                // Standalone FullAccess has no service broker to consume reviews.
                params["sandbox"] = json!("danger-full-access");
                params["approvalPolicy"] = json!("never");
            }
            self.system_guidance.clone_from(&launch.system_guidance);
            if factory.delegated_child || launch.host_mcp.is_some() {
                params["config"]["agents.enabled"] = json!(false);
                params["config"]["features.multi_agent"] = json!(false);
                params["config"]["features.multi_agent_v2"] = json!(false);
            }
            #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
            if let Some(url) = e_agent_adapter::acceptance::playwright_url(&launch.cwd) {
                let key = format!(
                    "mcp_servers.{}",
                    e_agent_adapter::acceptance::PLAYWRIGHT_SERVER
                );
                params["config"][key] = json!({"url":url,"tool_timeout_sec":60});
            }
            if let Some(mcp) = &launch.host_mcp {
                params["config"]["mcp_servers.e-agent"] = json!({
                    "url": mcp.url,
                    "tool_timeout_sec": 30,
                    "http_headers": {"Authorization": format!("Bearer {}", mcp.bearer_token)},
                    "omit_tools_from": ["code_mode", "deferred"]
                });
            }
        }
        let profile = match &factory.profile {
            Some(name) => Some(name.load().await?),
            None => None,
        };
        if launch.continuation.is_none() && (profile.is_some() || launch.initial_route.is_some()) {
            params["allowProviderModelFallback"] = json!(false);
        }
        if let Some(profile) = &profile {
            profile.configure(&mut params);
        } else if let Some(route) = &launch.initial_route {
            params["model"] = json!(route.model);
            params["modelProvider"] = json!(route.provider);
            if let Some(effort) = &route.reasoning_effort {
                params["config"]["model_reasoning_effort"] = json!(effort);
            }
        }
        let mut previous = None;
        let method = if let Some(reference) = &launch.continuation {
            if verified_resume {
                let profile = continuity_profile
                    .as_ref()
                    .ok_or_else(|| fault("Codex shared candidate requires a managed parent"))?;
                let expected = shared
                    .and_then(|context| context.expected.as_ref())
                    .expect("verified resume");
                let head = continuation::preflight(
                    wire,
                    profile,
                    &reference.resume_ref,
                    &launch.cwd,
                    expected,
                    launch.initial_route.as_ref(),
                )
                .await;
                if !wire.guarded_startup_clean() {
                    return Err(uncertain("Codex candidate emitted work during preflight"));
                }
                previous = Some(self.startup_proof(head)?);
                params["cwd"] = json!(cwd);
            } else {
                let candidate = read_thread(wire, &reference.resume_ref).await?;
                if !same_workspace(&launch.cwd, std::path::Path::new(&candidate.cwd)).await {
                    return Err(RuntimeError::new(
                        Rejected,
                        "Codex continuation belongs to a different workspace",
                    ));
                }
                if !matches!(
                    candidate.status,
                    ThreadStatus::Idle | ThreadStatus::NotLoaded
                ) {
                    return Err(RuntimeError::new(
                        Rejected,
                        "Codex continuation is not idle",
                    ));
                }
            }
            params["threadId"] = json!(reference.resume_ref);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            if continuity_profile.is_some() {
                params["historyMode"] = json!("paginated");
                params["allowProviderModelFallback"] = json!(false);
            }
            params["cwd"] = json!(cwd);
            "thread/start"
        };
        let reply = wire.exchange(method, params).await.map_err(|error| {
            if error.kind == Transport {
                uncertain("Codex could not confirm the new or resumed thread")
            } else {
                error
            }
        })?;
        if let Some(policy) = &mut self.sandbox {
            policy.confirm_thread(&reply).await?;
        } else if let Some((policy, level)) = managed {
            let confirmed = policy.confirm(&reply);
            policy.trace_start(launch.binding, level, confirmed.is_ok());
            confirmed?;
            self.live_turn_policy = policy.restriction.is_none();
            self.managed_full = policy.full;
            self.command_approvals &= policy.reviews_allowed();
        } else if full_access
            && (reply["sandbox"]["type"] != "dangerFullAccess"
                || reply["approvalPolicy"] != "never")
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex did not confirm full access and no approval prompts",
            ));
        }
        let environments = &reply["thread"]["environments"];
        self.local_environment = match environments.as_array().map(Vec::as_slice) {
            Some([env]) if env["environmentId"] == "local" => match env["cwd"].as_str() {
                Some(cwd) => same_workspace(&launch.cwd, cwd.as_ref()).await,
                None => false,
            },
            _ => false,
        };
        if !self.local_environment && !environments.is_null() {
            if self.sandbox.is_some() {
                return Err(RuntimeError::new(
                    Rejected,
                    "Bounded Codex execution requires a single local workspace",
                ));
            }
            self.command_approvals = false;
        }
        let raw_proof_reply = continuity_profile.is_some().then(|| reply.clone());
        let reply: ThreadReply = decode_value(reply)?;
        if launch
            .continuation
            .as_ref()
            .is_some_and(|c| c.resume_ref != reply.thread.id)
            || !protocol::valid_id(&reply.thread.id)
        {
            return Err(fault("Codex attached an unexpected native thread"));
        }
        if !same_workspace(&launch.cwd, std::path::Path::new(&reply.cwd)).await
            || !same_workspace(&launch.cwd, std::path::Path::new(&reply.thread.cwd)).await
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex attached a thread in a different workspace",
            ));
        }
        if self.sandbox.is_some() {
            let servers = wire
                .exchange(
                    "mcpServerStatus/list",
                    json!({"threadId":reply.thread.id,"limit":1,"detail":"toolsAndAuthOnly"}),
                )
                .await?;
            if !servers["data"].as_array().is_some_and(Vec::is_empty)
                || !servers["nextCursor"].is_null()
            {
                return Err(RuntimeError::new(
                    Rejected,
                    "Bounded Codex execution requires a thread without MCP servers",
                ));
            }
        }
        let current = reply.current();
        if !protocol::valid_id(&current.provider) || !protocol::valid_id(&current.model) {
            return Err(fault("Codex reported an invalid native model route"));
        }
        if profile.as_ref().is_some_and(|p| !p.confirms(&current))
            || launch.initial_route.as_ref().is_some_and(|requested| {
                requested.provider != current.provider
                    || requested.model != current.model
                    || (requested.reasoning_effort.is_some()
                        && requested.reasoning_effort != current.reasoning_effort)
            })
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex did not confirm the requested provider, model and effort",
            ));
        }
        // model/list sees the process catalog, not a thread-local provider definition.
        let models = if profile.as_ref().is_some_and(|p| p.thread_only()) {
            None
        } else {
            Some(catalog::live_models(wire, &current.provider).await?)
        };
        if let Some(effort) = launch
            .initial_route
            .as_ref()
            .and_then(|route| route.reasoning_effort.as_ref())
        {
            let qualified = models.iter().flat_map(|p| &p.models).any(|model| {
                model.id == current.model
                    && model.reasoning.as_ref().is_some_and(|reasoning| {
                        reasoning.efforts.iter().any(|choice| &choice.id == effort)
                    })
            });
            if !qualified {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex does not advertise that effort for the requested route",
                ));
            }
        }
        if let (Some(mut profile), Some(raw), Some(host)) = (
            continuity_profile,
            raw_proof_reply,
            launch.host_mcp.as_ref(),
        ) {
            let confirmed = profile.attachment(wire, &raw, host, &launch.cwd).await;
            let confirmed = if verified_resume {
                confirmed?
            } else {
                confirmed.unwrap_or(false)
            };
            if verified_resume && !confirmed {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex did not confirm the local environment and new tool endpoint",
                ));
            }
            if confirmed && (verified_resume || wire.guarded_startup_clean()) {
                if let Some(head) = previous.as_ref() {
                    let confirmed = continuation::confirm_resume(
                        wire,
                        &profile,
                        &reply.thread.id,
                        &launch.cwd,
                        head,
                        raw["itemsRevision"].as_str(),
                    )
                    .await;
                    if !wire.guarded_startup_clean() {
                        return Err(uncertain("Codex candidate emitted work during attachment"));
                    }
                    self.startup_proof(confirmed)?;
                    if shared.and_then(|scope| scope.expected)
                        != Some(head.seal(&profile, &reply.thread.id))
                    {
                        return self.startup_proof(Err(continuation::StartError::Stale));
                    }
                }
                self.continuity = Some(continuation::Live {
                    profile: std::sync::Arc::new(profile),
                    head: previous,
                });
            }
        }
        self.thread = reply.thread.id.clone();
        self.cwd.clone_from(&reply.thread.cwd);
        self.models = models.into_iter().collect();
        self.current = Some(current);
        let (records, truncated) = if launch.continuation.is_some() && !verified_resume {
            match history::snapshot(wire, &self.thread).await {
                Ok(snapshot) => snapshot,
                Err(error) if error.kind == Rejected => (Vec::new(), true),
                Err(error) => return Err(error),
            }
        } else {
            (Vec::new(), false)
        };
        // Empty newly-created threads may not yet have a persisted rollout for thread/read.
        let status = if launch.continuation.is_some() && !verified_resume {
            let thread = read_thread(wire, &self.thread).await?;
            if !same_workspace(&launch.cwd, std::path::Path::new(&thread.cwd)).await {
                return Err(RuntimeError::new(
                    Rejected,
                    "Codex continuation no longer belongs to the requested workspace",
                ));
            }
            thread.status
        } else {
            reply.thread.status
        };
        if !matches!(status, ThreadStatus::Idle | ThreadStatus::NotLoaded) {
            return Err(RuntimeError::new(
                Rejected,
                "Codex thread did not reach an idle attachment",
            ));
        }
        self.send(
            None,
            AgentEvent::Session(SessionEvent::Attached(reply.attached(MAX_OUTBOUND_FRAME))),
        )
        .await?;
        self.send(
            None,
            AgentEvent::Timeline(TimelineEvent::Snapshot { records, truncated }),
        )
        .await?;
        self.catalog(None).await?;
        if self.sandbox.is_none() {
            self.output
                .send(
                    None,
                    RuntimeEventKind::Continuation(NativeContinuation {
                        backend: BackendId::Codex,
                        resume_ref: self.thread.clone(),
                        source_id: self.thread.clone(),
                    }),
                )
                .await?;
        }
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        let persistent = self.sandbox.is_none();
        Capabilities {
            execution: self
                .sandbox
                .as_ref()
                .map(|s| s.execution)
                .unwrap_or_default(),
            full_access: self.managed_full,
            resume: if persistent {
                available("Exact thread and verified workspace; persisted native thread required")
            } else {
                Support::Unsupported
            },
            history_export: if persistent {
                available("Idle persisted branch; bounded finalized text only")
            } else {
                Support::Unsupported
            },
            approvals: if self.command_approvals && persistent {
                available("Explicit one-time commands and patches; supported permissions for this turn only")
            } else {
                unqualified("Complete review is disabled for this binding")
            },
            questions: if persistent {
                available("Non-secret questions only")
            } else {
                Support::Unsupported
            },
            steering: if self.shared_steering && persistent {
                available("Only on a correlated active turn after SteeringAvailable")
            } else {
                Support::Unsupported
            },
            host_tools: unqualified("Dynamic registration and callbacks are unqualified"),
            native_child_observation: unqualified(
                "Native-child liveness and identity have not been qualified",
            ),
            ..Capabilities::default()
        }
    }

    async fn send(
        &self,
        operation: Option<OperationId>,
        event: AgentEvent,
    ) -> Result<(), RuntimeError> {
        self.output
            .send(operation, RuntimeEventKind::Agent(event))
            .await
    }
    async fn catalog(&self, operation: Option<OperationId>) -> Result<(), RuntimeError> {
        self.send(
            operation,
            AgentEvent::Catalog(CatalogEvent::Models {
                providers: self.models.clone(),
                current: self.current.clone(),
            }),
        )
        .await
    }
}

fn item_entry<'a>(items: &'a mut HashMap<String, Item>, id: &str) -> Option<&'a mut Item> {
    debug_assert!(protocol::valid_id(id));
    let step = items.len() as u64 + 1;
    match items.entry(id.into()) {
        std::collections::hash_map::Entry::Occupied(entry) => Some(entry.into_mut()),
        std::collections::hash_map::Entry::Vacant(entry) if step <= MAX_ITEMS as u64 => {
            Some(entry.insert(Item {
                step,
                state: ItemState::Observed,
                tool: None,
            }))
        }
        _ => None,
    }
}

fn collect_tail(
    items: &HashMap<String, Item>,
    output: &mut HashMap<String, (String, bool)>,
    delta: &Delta,
) {
    if !items
        .get(&delta.item_id)
        .is_some_and(|item| item.state == ItemState::Started)
        || output.len() >= MAX_BUFFERED_TOOLS && !output.contains_key(&delta.item_id)
    {
        return;
    }
    let (tail, truncated) = output.entry(delta.item_id.clone()).or_default();
    let (text, dropped) = protocol::text_tail(&delta.delta, TOOL_TAIL_BYTES);
    let remove = tail.ceil_char_boundary((tail.len() + text.len()).saturating_sub(TOOL_TAIL_BYTES));
    tail.drain(..remove);
    tail.push_str(text);
    *truncated |= dropped || remove != 0;
}

fn project_fact(capture: bool, item: &Value, fact: TimelineFact) -> RuntimeEventKind {
    let payload = capture
        .then(|| match &fact {
            TimelineFact::ToolCall(_) => item.get("arguments").or_else(|| {
                (item["type"] == "commandExecution")
                    .then(|| item.get("command"))
                    .flatten()
            }),
            TimelineFact::ToolResult { .. } if item["type"] != "imageGeneration" => item
                .get("result")
                .filter(|v| !v.is_null())
                .or_else(|| item.get("aggregatedOutput"))
                .or_else(|| item.get("contentItems")),
            _ => None,
        })
        .flatten()
        .filter(|v| !v.is_null());
    let record = history::record(fact);
    match payload {
        Some(payload) => RuntimeEventKind::CapturedTool {
            record,
            payload: payload.clone(),
        },
        None => RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
    }
}

fn prompt_parts(prompt: PromptInput) -> Result<Vec<Value>, RuntimeError> {
    if prompt.is_empty() || prompt.parts.len() > 64 {
        return Err(RuntimeError::new(
            Rejected,
            "Codex requires a non-empty, bounded prompt",
        ));
    }
    let mut parts = Vec::new();
    let mut bytes = 0;
    for part in prompt.parts {
        let PromptPart::Text(text) = part else {
            return Err(unsupported("Codex image submission is not qualified"));
        };
        bytes += text.len();
        if bytes > MAX_OUTBOUND_FRAME / 2 {
            return Err(RuntimeError::new(
                Rejected,
                "Codex prompt exceeds its byte limit",
            ));
        }
        if parts.is_empty() && text.trim_start().starts_with('/') {
            return Err(unsupported(
                "Native slash commands are not supported by this Codex adapter",
            ));
        }
        parts.push(json!({"type":"text","text":text,"textElements":[]}));
    }
    Ok(parts)
}

fn prompt_params(thread: &str, parts: Vec<Value>, guidance: &[String]) -> Value {
    let mut params = json!({"threadId":thread,"input":parts});
    if !guidance.is_empty() {
        let context = codex_additional_context(guidance)
            .into_iter()
            .map(|(key, value)| (key, json!({"kind":"application", "value":value})))
            .collect::<serde_json::Map<_, _>>();
        params["additionalContext"] = Value::Object(context);
    }
    params
}

fn configure_turn(
    params: &mut Value,
    sandbox: Option<&Sandbox>,
    level: Option<e_runtime::PermissionLevel>,
) {
    use e_runtime::PermissionLevel::*;
    if let Some(sandbox) = sandbox {
        sandbox.configure_turn(params);
    } else if let Some(level) = level {
        params["approvalPolicy"] = json!(super::policy::MANAGED_APPROVAL);
        params["approvalsReviewer"] = json!(if level == Automatic {
            "auto_review"
        } else {
            "user"
        });
        params["sandboxPolicy"] = if level == Full {
            json!({"type":"dangerFullAccess"})
        } else {
            json!({"type":"readOnly","networkAccess":false})
        };
    }
}

async fn read_thread(
    wire: &mut impl super::wire::Exchange,
    thread: &str,
) -> Result<Thread, RuntimeError> {
    let result: ThreadRead = decode_value(
        wire.exchange(
            "thread/read",
            json!({"threadId":thread,"includeTurns":false}),
        )
        .await?,
    )?;
    if result.thread.id != thread {
        return Err(fault("Codex read returned a different thread"));
    }
    Ok(result.thread)
}

fn unsupported(message: &'static str) -> RuntimeError {
    RuntimeError::new(Unsupported, message)
}
fn available(constraint: &str) -> Support {
    Support::Available {
        constraints: vec![constraint.into()],
    }
}
fn unqualified(message: &'static str) -> Support {
    Support::Unavailable(message.into())
}
