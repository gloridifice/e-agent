//! A single native DSH service reference and bridge connection.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use e_runtime::{
    agent::{CatalogEvent, InteractionEvent, SessionEvent, TimelineEvent},
    spawn_runtime, AgentEvent, AgentRequest, BackendId, Capabilities, LaunchPolicy, LaunchRequest,
    OperationId, RuntimeCommand, RuntimeEndpoint, RuntimeError, RuntimeErrorKind, RuntimeEventKind,
    RuntimeFactory, RuntimeHandle, Support,
};

use super::{
    bridge::prompt_state::PromptStateTransport,
    bridge_io::BridgeIo,
    dsh_env::BRIDGE_TOKEN_FILE,
    launcher,
    protocol::{ClientMessage, ServerMessage, WIRE_PROTOCOL_VERSION},
    setup,
    transport_port::BridgeTransportPort,
};

mod reviews;

pub struct DshFactory {
    pub url: String,
    pub default_mode: String,
    pub max_frame_bytes: usize,
    service_closed: Arc<AtomicBool>,
    shared: bool,
}

impl DshFactory {
    pub fn new(url: String, default_mode: String, max_frame_bytes: usize) -> Self {
        Self {
            url,
            default_mode,
            max_frame_bytes,
            service_closed: Arc::new(AtomicBool::new(false)),
            shared: false,
        }
    }

    pub(crate) fn shared(mut self) -> Self {
        self.shared = true;
        self
    }

    pub fn service_closed(&self) -> bool {
        self.service_closed.load(Ordering::Acquire)
    }
}

struct Service {
    native: launcher::DshSession,
    closed: Arc<AtomicBool>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.closed
            .store(launcher::release(&mut self.native), Ordering::Release);
    }
}

fn read_token(home: &Path) -> Result<String, RuntimeError> {
    let path = home.join(BRIDGE_TOKEN_FILE);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::read_to_string(&path) {
            Ok(raw) => return Ok(raw.trim().to_owned()),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            Err(error) => {
                return Err(transport(format!(
                "cannot read bridge token at {} ({error}) — is DSH running with the tui bridge?",
                path.display()
            )))
            }
        }
    }
}

fn transport(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new(RuntimeErrorKind::Transport, error.to_string())
}

impl RuntimeFactory for DshFactory {
    fn backend(&self) -> BackendId {
        BackendId::Dsh
    }

    fn open(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        let resume = match launch.continuation {
            Some(native) if native.backend == self.backend() && !native.resume_ref.is_empty() => {
                Some(native.resume_ref)
            }
            None => None,
            Some(_) => {
                return Err(RuntimeError::new(
                    RuntimeErrorKind::Rejected,
                    "invalid DSH continuation",
                ))
            }
        };
        if matches!(launch.policy, LaunchPolicy::ConstrainedChild { .. }) {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Unsupported,
                "DSH cannot enforce a constrained child policy",
            ));
        }
        if launch.initial_route.is_some() || !launch.host_tools.is_empty() {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Unsupported,
                "DSH does not support an initial route or host tools at launch",
            ));
        }
        let full_access = launch.policy == LaunchPolicy::FullAccess;
        let shared = self.shared;
        let url = self.url.clone();
        let mode = resume.is_none().then(|| self.default_mode.clone());
        let max_frame_bytes = self.max_frame_bytes;
        let closed = Arc::clone(&self.service_closed);
        Ok(spawn_runtime(launch.binding, |mut endpoint| async move {
            let startup_url = url.clone();
            // Acquisition cannot be cancelled mid-mutation: await its ownership
            // result, then release it instead of leaking a managed process.
            let (service, token) = tokio::task::spawn_blocking(move || {
                let home = launcher::dsh_home();
                setup::require_ready(&home).map_err(|error| {
                    RuntimeError::new(RuntimeErrorKind::Rejected, error.to_string())
                })?;
                let native = launcher::acquire_with_access(&startup_url, &home, full_access)
                    .map_err(transport)?;
                let service = Service { native, closed };
                let token = read_token(&home);
                Ok::<_, RuntimeError>((service, token))
            })
            .await
            .map_err(transport)??;
            let result = async {
                let hello = ClientMessage::Hello {
                    token: token?, resume_session_id: resume, cwd: Some(launch.cwd.to_string_lossy().into_owned()),
                    mode, protocol_version: WIRE_PROTOCOL_VERSION,
                };
                let mut bridge = tokio::select! {
                    biased;
                    _ = endpoint.shutdown.wait_for(|stop| *stop) => return Ok(()),
                    result = tokio::time::timeout(Duration::from_secs(15), BridgeIo::connect(&url, hello, max_frame_bytes)) => result.map_err(transport)?.map_err(transport)?,
                };
                let mut shutdown = endpoint.shutdown.clone();
                let result = tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|stop| *stop) => Ok(()),
                    result = run(&mut bridge, &mut endpoint, shared) => result,
                };
                bridge.close().await;
                result
            }.await;
            tokio::task::spawn_blocking(move || drop(service))
                .await
                .map_err(transport)?;
            result
        }))
    }
}

struct SharedPrompt {
    operation: OperationId,
    message_id: Option<String>,
    admission_deadline: Option<Instant>,
}

async fn run(
    bridge: &mut BridgeIo,
    endpoint: &mut RuntimeEndpoint,
    shared: bool,
) -> Result<(), RuntimeError> {
    let mut session = String::new();
    let (mut admits, mut settles) = (false, false);
    let mut prompt: Option<SharedPrompt> = None;
    let mut reviews = reviews::Reviews::default();
    let transport_port = PromptStateTransport::new(bridge.outbound.clone());
    let (mut attached, mut snapshot, mut commands, mut models, mut ready) =
        (false, false, false, false, false);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        tokio::select! {
            msg = bridge.inbound.recv() => {
                let msg = msg.ok_or_else(|| transport("bridge disconnected"))?;
                if shared {
                    match msg {
                        ServerMessage::Approval { id, call_id, tool_name, reason } => {
                            reviews.request(&endpoint.events, bridge, id, call_id, tool_name, reason).await?;
                            continue;
                        }
                        ServerMessage::ApprovalWithdrawn { id } => {
                            reviews.revoke(&endpoint.events, &id).await?;
                            continue;
                        }
                        ServerMessage::Status { ref status } if matches!(status.as_str(), "idle" | "error") => {
                            reviews.inactive(&endpoint.events).await?;
                        }
                        ServerMessage::Event { ref event } => {
                            reviews.observe(&endpoint.events, &event.kind).await?;
                        }
                        _ => {}
                    }
                    match &msg {
                        ServerMessage::Welcome { protocol_version, session_id, input_admission, input_settlement, .. } => {
                            if attached || *protocol_version != Some(WIRE_PROTOCOL_VERSION) || (*input_settlement && !*input_admission) {
                                return Err(transport("Incompatible shared DSH bridge; deploy the matching bridge and restart DSH"));
                            }
                            session.clone_from(session_id);
                            admits = *input_admission;
                            settles = *input_settlement;
                        }
                        ServerMessage::InputAdmitted { session_id, request_id, message_id }
                        | ServerMessage::InputSettled { session_id, request_id, message_id } => {
                            let Some(current) = prompt.as_mut().filter(|current| {
                                session_id == &session && *request_id == current.operation.0
                            }) else { continue; };
                            let operation = current.operation;
                            let request_id = request_id.to_string();
                            let session_id = session_id.clone();
                            let event = match msg {
                                ServerMessage::InputAdmitted { .. } if admits && current.message_id.is_none()
                                    && current.admission_deadline.is_some()
                                    && !message_id.is_empty() && message_id.len() <= 256
                                    && !message_id.chars().any(char::is_control) => {
                                    reviews.admit();
                                    current.message_id = Some(message_id.clone());
                                    current.admission_deadline = None;
                                    InteractionEvent::PromptAdmission { request_id, session_id, expects_run: true }
                                }
                                ServerMessage::InputSettled { .. } if settles && current.message_id.as_ref() == Some(message_id) => {
                                    reviews.clear(&endpoint.events).await?;
                                    prompt = None;
                                    InteractionEvent::PromptSettlement { request_id, session_id, confirmed: true }
                                }
                                _ => continue,
                            };
                            endpoint.events.send(Some(operation), RuntimeEventKind::Agent(AgentEvent::Interaction(event))).await?;
                            continue;
                        }
                        _ => {},
                    }
                }
                let Some(event) = transport_port.normalize(msg) else { continue };
                match &event {
                    AgentEvent::Session(SessionEvent::Attached(_)) => attached = true,
                    AgentEvent::Timeline(TimelineEvent::Snapshot { .. }) => snapshot = true,
                    AgentEvent::Catalog(CatalogEvent::Commands(_)) => commands = true,
                    AgentEvent::Catalog(CatalogEvent::Models { .. }) => models = true,
                    AgentEvent::Interaction(InteractionEvent::Error { code, message }) if code == "fatal" => return Err(transport(message)),
                    _ => {},
                }
                endpoint.events.send(None, RuntimeEventKind::Agent(event)).await?;
                if !ready && attached && snapshot && commands && models {
                    ready = true;
                    let available = || Support::Available { constraints: Vec::new() };
                    endpoint.events.send(None, RuntimeEventKind::Ready(Capabilities {
                        resume: available(), steering: available(), questions: available(), approvals: available(),
                        prompt_admission: if admits { available() } else { Support::Unsupported },
                        prompt_settlement: if settles { available() } else { Support::Unsupported },
                        ..Capabilities::default()
                    })).await?;
                }
            }
            request = endpoint.commands.recv(), if ready => {
                let Some(request) = request else { return Ok(()); };
                let result = match request.command {
                    RuntimeCommand::Agent(AgentRequest::Input { prompt: input }) if shared => {
                        if let Some(text) = input.plain_text().filter(|_| prompt.is_none() && request.operation.0 <= (1_u64 << 53) - 1) {
                            bridge.outbound.send(ClientMessage::SharedInput { session_id: session.clone(), request_id: request.operation.0, text: text.into() })
                                .await.map_err(|_| transport("bridge outbound channel closed"))?;
                            prompt = Some(SharedPrompt {
                                operation: request.operation, message_id: None,
                                admission_deadline: admits.then(|| Instant::now() + Duration::from_secs(10)),
                            });
                            endpoint.events.send(Some(request.operation), RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::PromptDispatched {
                                request_id: request.operation.0.to_string(), session_id: session.clone(), record_id: None,
                            }))).await?;
                            Ok(())
                        } else {
                            Err(RuntimeError::new(RuntimeErrorKind::Rejected, "Shared DSH input requires ordinary text and no unresolved input"))
                        }
                    }
                    RuntimeCommand::Agent(AgentRequest::DecideApproval { key, decision }) if shared => {
                        reviews.decide(&endpoint.events, bridge, key, decision).await?;
                        Ok(())
                    }
                    RuntimeCommand::Agent(AgentRequest::ApprovalAnswer { .. }) if shared => Err(RuntimeError::new(RuntimeErrorKind::Rejected, "Shared DSH approvals require a binding-owned decision")),
                    RuntimeCommand::Agent(request) => transport_port.send_request(request).await.map_err(|error| RuntimeError::new(RuntimeErrorKind::Rejected, error)),
                    RuntimeCommand::CancelSteer => Err(RuntimeError::new(RuntimeErrorKind::Unsupported, "DSH cannot withdraw native steering")),
                    RuntimeCommand::HostToolResponse(_) => Err(RuntimeError::new(RuntimeErrorKind::Unsupported, "DSH does not expose application host tools")),
                    RuntimeCommand::ExportHistory(_) => Err(RuntimeError::new(RuntimeErrorKind::Unsupported, "DSH does not expose native history export")),
                    RuntimeCommand::PrepareBranch { .. } => Err(RuntimeError::new(RuntimeErrorKind::Unsupported, "DSH does not expose native branches")),
                };
                if let Err(error) = result {
                    endpoint.events.send(Some(request.operation), RuntimeEventKind::Error(error)).await?;
                }
            }
            _ = e_runtime::wait_for_deadline(prompt.as_ref().and_then(|p| p.admission_deadline)) => {
                let current = prompt.as_mut().expect("admission deadline");
                current.admission_deadline = None;
                endpoint.events.send(Some(current.operation), RuntimeEventKind::Error(RuntimeError::new(
                    RuntimeErrorKind::Uncertain, "Native DSH admission was not confirmed; the prompt will not be retried",
                ))).await?;
            }
            _ = e_runtime::wait_for_deadline((!ready).then_some(deadline)) => return Err(transport("DSH did not finish bridge initialization")),
        }
    }
}
