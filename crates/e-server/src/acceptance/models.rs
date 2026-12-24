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
}

fn open(cwd: &Path, route: Route) -> anyhow::Result<RuntimeHandle> {
    let binding = Binding {
        instance: 1,
        epoch: 1,
    };
    let launch = match route.backend {
        BackendId::Pi => {
            let mut options = PiLaunchOptions::for_cwd(cwd);
            options.trust = ProjectTrust::Reject;
            options.session_dir = Some(cwd.join("sessions"));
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

/// Only model controls are sent. Trust and interactive requests stop the check.
pub async fn inspect_session(
    cwd: &Path,
    route: Route,
    switch_to: Option<ModelSelection>,
) -> Result<Observation, &'static str> {
    let pi = route.backend == BackendId::Pi;
    let mut worker = open(cwd, route).map_err(|_| "launch")?;
    let startup =
        tokio::time::timeout(Duration::from_secs(35), observe(&mut worker, pi, switch_to)).await;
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
                        Fact::Refused(_) => return Err("model control refused"),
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
                if waiting == Some(OperationId(3)) {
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
            }
            RuntimeEventKind::WorkspaceTrustRequired => return Err("workspace trust required"),
            RuntimeEventKind::Agent(AgentEvent::Interaction(
                InteractionEvent::Approval { .. } | InteractionEvent::Question { .. },
            )) => return Err("interactive startup"),
            RuntimeEventKind::Error(_) if waiting.is_some() => return Err("model switch rejected"),
            RuntimeEventKind::Error(e) => {
                if std::env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("voxel") {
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
