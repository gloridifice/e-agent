use crate::{
    backends::pi::process::{PiLaunchOptions, ProjectTrust},
    delegation::{Launch, NativeLaunch},
};
use e_runtime::{
    agent::{
        AgentStatus, CatalogEvent, InteractionEvent, ModelProvider, ModelSelection, SessionEvent,
    },
    shared_session::Route,
    AgentEvent, AgentRequest, BackendId, Binding, CommandEnvelope, OperationId, RuntimeCommand,
    RuntimeEventKind,
};
use std::{path::Path, time::Duration};

pub struct Observation {
    pub providers: Vec<ModelProvider>,
    pub current: Option<ModelSelection>,
    pub switched: Option<ModelSelection>,
}

/// Only model controls are sent. Trust and interactive requests stop the check.
pub async fn inspect_session(
    cwd: &Path,
    route: Route,
    mut switch_to: Option<ModelSelection>,
) -> Result<Observation, &'static str> {
    let launch = if route.backend == BackendId::Pi {
        let mut options = PiLaunchOptions::for_cwd(cwd);
        options.trust = ProjectTrust::Reject;
        options.session_dir = Some(cwd.join("sessions"));
        options.initial_route = route.model;
        Launch::Pi {
            options: Box::new(options),
            compaction_path: cwd.join("compact.json"),
            retry: false,
        }
    } else {
        Launch::Native(
            NativeLaunch::defaults(route.backend, cwd.into()),
            route.model,
        )
    };
    let mut worker = launch
        .open(
            Binding {
                instance: 1,
                epoch: 1,
            },
            None,
        )
        .map_err(|_| "launch")?;
    let startup = tokio::time::timeout(Duration::from_secs(35), async {
        let mut directory = None;
        let mut idle = false;
        let mut switching = false;
        let operation = OperationId(1);
        while let Some(event) = worker.recv().await {
            if event.binding != worker.binding() {
                continue;
            }
            match event.kind {
                RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                    providers,
                    current,
                })) if !switching => {
                    directory = Some(Observation {
                        providers,
                        current,
                        switched: None,
                    })
                }
                RuntimeEventKind::Agent(AgentEvent::Catalog(CatalogEvent::Models {
                    current,
                    ..
                })) if event.operation == Some(operation) => {
                    let mut observed = directory.ok_or("missing catalog")?;
                    observed.switched = current;
                    return Ok(observed);
                }
                RuntimeEventKind::Agent(AgentEvent::Session(SessionEvent::Attached(session))) => {
                    idle = session.status == AgentStatus::Idle
                }
                RuntimeEventKind::Ready(_) if idle && !switching => {
                    let Some(target) = switch_to.take() else {
                        return directory.ok_or("missing catalog");
                    };
                    worker
                        .command_sender()
                        .try_send(CommandEnvelope {
                            operation,
                            command: RuntimeCommand::Agent(AgentRequest::ModelSet {
                                provider: target.provider,
                                model: target.model,
                                reasoning_effort: target.reasoning_effort,
                            }),
                        })
                        .map_err(|_| "model control unavailable")?;
                    switching = true;
                }
                RuntimeEventKind::Ready(_) => return Err("not idle"),
                RuntimeEventKind::WorkspaceTrustRequired => return Err("workspace trust required"),
                RuntimeEventKind::Agent(AgentEvent::Interaction(
                    InteractionEvent::Approval { .. } | InteractionEvent::Question { .. },
                )) => return Err("interactive startup"),
                RuntimeEventKind::Error(_) if switching => return Err("model switch rejected"),
                RuntimeEventKind::Error(_) => return Err("adapter startup rejected"),
                _ => {}
            }
        }
        Err("closed before ready")
    })
    .await;
    worker.shutdown().await.map_err(|_| "cleanup unconfirmed")?;
    startup.unwrap_or(Err("startup timeout"))
}
