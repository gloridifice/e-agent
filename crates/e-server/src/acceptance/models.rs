use crate::{
    backends::{
        codex::CodexFactory,
        pi::process::{PiLaunchOptions, ProjectTrust},
    },
    delegation::{Launch, NativeLaunch},
};
use e_runtime::{
    agent::{
        AgentStatus, CatalogEvent, InteractionEvent, ModelProvider, ModelSelection, SessionEvent,
    },
    shared_session::Route,
    AgentEvent, AgentRequest, BackendId, Binding, CommandEnvelope, OperationId, RuntimeCommand,
    RuntimeErrorKind, RuntimeEventKind, RuntimeHandle,
};
use std::{path::Path, time::Duration};

pub struct Observation {
    pub providers: Vec<ModelProvider>,
    pub current: Option<ModelSelection>,
    pub switched: Option<ModelSelection>,
    pub application_tools: bool,
    pub playwright_tools: bool,
}

type BridgeReceiver = tokio::sync::oneshot::Receiver<Option<crate::delegation::Bridge>>;

fn open(
    cwd: &Path,
    route: Route,
    _bridge: &mut Option<BridgeReceiver>,
) -> anyhow::Result<RuntimeHandle> {
    let binding = Binding {
        instance: 1,
        epoch: 1,
    };
    let launch = match route.backend {
        BackendId::Pi => {
            let mut options = PiLaunchOptions::for_cwd(cwd);
            options.trust = ProjectTrust::Reject;
            options.session_dir = Some(cwd.join("sessions"));
            #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
            if e_agent_adapter::acceptance::pi_mcp_extension(cwd).is_some() {
                options.shared_extension_ui = true;
                options.session_dir = cwd.parent().map(|p| p.join("sessions"));
            }
            options.initial_route = route.model;
            Launch::Pi {
                options: Box::new(options),
                compaction_path: cwd.join("compact.json"),
            }
        }
        BackendId::Codex => {
            // A child-only Codex factory deliberately rejects shared thread/settings/update.
            let factory = std::env::var_os("EAGENT_CODEX_EXECUTABLE")
                .map(|p| CodexFactory::new(p.into()))
                .unwrap_or_default()
                .with_approval_review()
                .with_shared_steering();
            return Ok(factory.open_dispatch(e_runtime::LaunchRequest {
                binding,
                cwd: cwd.into(),
                initial_route: route.model,
                continuation: None,
                execution: e_runtime::ExecutionBoundary::Native,
                policy: e_runtime::LaunchPolicy::NativeDefault,
                host_tools: Vec::new(),
                host_mcp: None,
                system_guidance: Vec::new(),
            })?);
        }
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        BackendId::Claude if e_agent_adapter::acceptance::playwright_url(cwd).is_some() => {
            let (parent, bridge) = e_agent_adapter::mcp::ParentMcp::new(
                std::sync::Arc::new(|_| Ok(Vec::new())),
                || crate::delegation::Bridge::shared_mcp(BackendId::Claude, false, false),
            );
            *_bridge = Some(bridge);
            return Ok(crate::backends::claude::ClaudeFactory { executable: None }
                .open_dispatch_with_parent(
                    e_runtime::LaunchRequest {
                        binding,
                        cwd: cwd.into(),
                        initial_route: route.model,
                        continuation: None,
                        execution: e_runtime::ExecutionBoundary::Native,
                        policy: e_runtime::LaunchPolicy::NativeDefault,
                        host_tools: Vec::new(),
                        host_mcp: None,
                        system_guidance: Vec::new(),
                    },
                    Some((parent, |mcp| {
                        let mut helper = crate::delegation::mcp_stdio::helper(mcp)?;
                        helper.command = std::env::current_exe()?
                            .with_file_name("e-server.exe")
                            .to_string_lossy()
                            .into_owned();
                        Ok(helper)
                    })),
                )?);
        }
        backend => Launch::Native(NativeLaunch::defaults(backend, cwd.into()), route.model),
    };
    launch.open(binding, None)
}

fn control(worker: &RuntimeHandle, id: u64, request: AgentRequest) -> Result<(), &'static str> {
    worker
        .command_sender()
        .try_send(CommandEnvelope {
            operation: OperationId(id),
            command: RuntimeCommand::Agent(request),
        })
        .map_err(|_| "model control unavailable")
}

/// Read-only inspection and explicit model controls; no prompt or trust approval.
pub async fn inspect_session(
    cwd: &Path,
    route: Route,
    switch_to: Option<ModelSelection>,
) -> Result<Observation, &'static str> {
    let pi = route.backend == BackendId::Pi;
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    let codex_mcp = (route.backend == BackendId::Codex
        && e_agent_adapter::acceptance::playwright_url(cwd).is_some())
    .then_some(e_agent_adapter::acceptance::PLAYWRIGHT_SERVER);
    #[cfg(not(all(windows, debug_assertions, feature = "acceptance")))]
    let codex_mcp = None;
    let mut bridge = None;
    let mut worker = open(cwd, route, &mut bridge).map_err(|_| "launch")?;
    let mut startup = tokio::time::timeout(
        Duration::from_secs(35),
        observe(&mut worker, pi, switch_to, cwd, codex_mcp),
    )
    .await;
    let bridge = bridge.as_mut().and_then(|r| r.try_recv().ok().flatten());
    if let Ok(Ok(observed)) = &mut startup {
        observed.application_tools = bridge.as_ref().is_some_and(|b| b.listed());
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        if pi && e_agent_adapter::acceptance::pi_mcp_extension(cwd).is_some() {
            if let Some(parent) = cwd.parent() {
                let listed = parent.join("pi-mcp-listed");
                // Pi starts MCP in the background, independently of native model readiness.
                let _ = tokio::time::timeout(Duration::from_secs(10), async {
                    while !listed.is_file() {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                })
                .await;
            }
        }
    }
    if let Err(err) = worker.shutdown().await {
        if err.kind == RuntimeErrorKind::CleanupUnconfirmed {
            return Err("cleanup unconfirmed");
        }
        if matches!(startup, Ok(Ok(_))) {
            return Err("worker failed on shutdown");
        }
    }
    startup.unwrap_or(Err("startup timeout"))
}

async fn observe(
    worker: &mut RuntimeHandle,
    pi: bool,
    mut switch_to: Option<ModelSelection>,
    cwd: &Path,
    codex_mcp: Option<&str>,
) -> Result<Observation, &'static str> {
    let mut directory = None;
    let mut session = None;
    let mut sequence = 0;
    let mut waiting = None;
    while let Some(event) = worker.recv().await {
        if event.binding != worker.binding() {
            continue;
        }
        match event.kind {
            RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                providers,
                current,
            })) if waiting.is_none() => {
                directory = Some(Observation {
                    providers,
                    current,
                    switched: None,
                    application_tools: false,
                    playwright_tools: false,
                });
                continue;
            }
            RuntimeEventKind::Operations(batch) => {
                use e_runtime::operation::Fact;
                let mut complete = false;
                for p in batch
                    .checked(event.binding, &mut sequence)
                    .map_err(|_| "invalid worker batch")?
                {
                    let id = p.key.map(|k| k.operation);
                    if matches!(
                        p.fact.as_evidence(),
                        Some(RuntimeEventKind::Agent(AgentEvent::Interaction(
                            InteractionEvent::Approval { .. } | InteractionEvent::Question { .. }
                        )))
                    ) {
                        return Err("interactive model control");
                    }
                    if id != waiting || id.is_none() {
                        continue;
                    }
                    match p.fact {
                        Fact::Refused(_) => return Err("idle native control refused"),
                        Fact::Evidence(kind) if id == Some(OperationId(4)) => {
                            use e_runtime::mcp::McpEvent;
                            match *kind {
                                RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Snapshot {
                                    id,
                                    snapshot,
                                })) if id == "voxel-idle-status" => {
                                    let name = codex_mcp.ok_or("unexpected MCP status")?;
                                    let local_name = format!("{name} [local]");
                                    directory
                                        .as_mut()
                                        .ok_or("missing catalog")?
                                        .playwright_tools = snapshot.servers.iter().any(|s| {
                                        (s.name == name || s.name == local_name)
                                            && s.tools.iter().any(|t| t.name == "browser_navigate")
                                    });
                                }
                                RuntimeEventKind::Agent(AgentEvent::Mcp(McpEvent::Finished {
                                    id,
                                    error,
                                })) if id == "voxel-idle-status" => {
                                    if error.is_some() {
                                        return Err("Codex native MCP status request failed");
                                    }
                                    complete = true;
                                }
                                _ => (),
                            }
                        }
                        Fact::RouteConfirmed(model) if id == Some(OperationId(3)) => {
                            directory.as_mut().ok_or("missing catalog")?.switched = Some(model);
                            complete = true;
                        }
                        Fact::Evidence(kind) if id == Some(OperationId(1)) => {
                            if let RuntimeEventKind::Agent(AgentEvent::Catalog(
                                CatalogEvent::Models { providers, current },
                            )) = *kind
                            {
                                directory = Some(Observation {
                                    providers,
                                    current,
                                    switched: None,
                                    application_tools: false,
                                    playwright_tools: false,
                                });
                                complete = true;
                            }
                        }
                        _ => (),
                    }
                }
                if !complete {
                    continue;
                }
                if matches!(waiting, Some(OperationId(3 | 4))) {
                    return directory.ok_or("missing catalog");
                }
            }
            RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(attached))) => {
                if attached.status != AgentStatus::Idle {
                    return Err("not idle");
                }
                session = Some(attached.id);
                continue;
            }
            RuntimeEventKind::Ready(_) => {
                if session.is_none() {
                    return Err("not attached");
                }
                if pi {
                    control(worker, 1, AgentRequest::ModelGet)?;
                    waiting = Some(OperationId(1));
                    continue;
                }
                if codex_mcp.is_some() {
                    control(
                        worker,
                        4,
                        AgentRequest::Mcp(e_runtime::mcp::McpRequest::Get {
                            id: "voxel-idle-status".into(),
                        }),
                    )?;
                    waiting = Some(OperationId(4));
                    continue;
                }
            }
            RuntimeEventKind::WorkspaceTrustRequired => return Err("workspace trust required"),
            RuntimeEventKind::Agent(AgentEvent::Interaction(
                InteractionEvent::Approval { .. } | InteractionEvent::Question { .. },
            )) => return Err("interactive startup"),
            RuntimeEventKind::Error(_) if waiting.is_some() => return Err("model switch rejected"),
            RuntimeEventKind::Error(e) => {
                if std::env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("voxel") {
                    if let Some((method, code)) = e
                        .message
                        .strip_prefix("Codex rejected ")
                        .and_then(|m| m.strip_suffix(')')?.split_once(" (code "))
                        .and_then(|(method, code)| Some((method, code.parse::<i64>().ok()?)))
                        .filter(|(method, _)| {
                            matches!(
                                *method,
                                "initialize"
                                    | "thread/start"
                                    | "model/list"
                                    | "config/read"
                                    | "configRequirements/read"
                            )
                        })
                    {
                        if let Some(root) = cwd.parent() {
                            let _ = std::fs::write(
                                root.join("startup.json"),
                                serde_json::json!({"method":method,"code":code}).to_string(),
                            );
                        }
                    }
                    return Err(match e.message.as_str() {
                        "Codex did not confirm the requested provider, model and effort" => {
                            "Codex native route mismatch"
                        }
                        "Codex does not advertise that effort for the requested route" => {
                            "Codex native effort unavailable"
                        }
                        "Codex attached a thread in a different workspace" => {
                            "Codex native workspace mismatch"
                        }
                        "Claude Code did not confirm concurrent Playwright MCP" => {
                            "Claude native status did not confirm concurrent Playwright MCP"
                        }
                        "Claude Code did not confirm the isolated application tool server; nothing was sent" => {
                            "Claude native status did not confirm the application MCP helper"
                        }
                        _ => match e.kind {
                            RuntimeErrorKind::Transport => "native startup transport failure",
                            RuntimeErrorKind::Rejected => "native startup rejected",
                            RuntimeErrorKind::Unsupported => "native startup unsupported",
                            _ => "adapter startup rejected",
                        },
                    });
                }
                return Err("adapter startup rejected");
            }
            _ => continue,
        }
        let Some(target) = switch_to.take() else {
            return directory.ok_or("missing catalog");
        };
        control(
            worker,
            3,
            AgentRequest::ModelSet {
                provider: target.provider,
                model: target.model,
                reasoning_effort: target.reasoning_effort,
            },
        )?;
        waiting = Some(OperationId(3));
    }
    Err("closed before ready")
}
